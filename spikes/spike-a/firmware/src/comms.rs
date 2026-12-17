//! Communication load on core 0 (Spike A §6).
//!
//! The firmware keeps every interface up; the PC generates the traffic
//! (`tools/load.py`):
//!
//! | Port / interface        | Behaviour                                   |
//! |-------------------------|---------------------------------------------|
//! | TCP 5001 (WiFi and Eth) | Sink: reads and discards                    |
//! | TCP 5002 (WiFi and Eth) | Source: sends data until the peer closes    |
//! | ICMP                    | Answered by lwIP (ping flood)               |
//! | USB-Serial-JTAG         | Echo of everything received (S3)            |
//! | NVS                     | Periodic 256 B blob write + commit (S5)     |

use std::ffi::CString;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use esp_idf_svc::eth::{EspEth, EthConfiguration, EthDriver, SpiEth, SpiEthChipset};
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::gpio;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::hal::spi::{self, SpiDriver, SPI2};
use esp_idf_svc::hal::units::FromValueType;
use esp_idf_svc::hal::usb_serial::{self, UsbSerialDriver, USB_SERIAL};
use esp_idf_svc::ipv4::{self, ClientSettings, Mask, Subnet};
use esp_idf_svc::netif::{EspNetif, NetifConfiguration};
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::sys;
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi};
use log::{info, warn};

/// NVS write period in ms (0 = off). Set by `nvs` / `scen S5`.
pub static NVS_PERIOD_MS: AtomicU32 = AtomicU32::new(0);
/// NVS writes completed since boot.
pub static NVS_WRITES: AtomicU32 = AtomicU32::new(0);

/// Interface addresses, for `status`.
pub static NET: Mutex<NetStatus> = Mutex::new(NetStatus {
    wifi: String::new(),
    eth: String::new(),
});

pub struct NetStatus {
    pub wifi: String,
    pub eth: String,
}

// Build-time configuration (environment variables when running `cargo build`).
const WIFI_SSID: Option<&str> = option_env!("SPIKE_WIFI_SSID");
const WIFI_PASS: Option<&str> = option_env!("SPIKE_WIFI_PASS");
/// `a.b.c.d/nn` for a fixed address, or `dhcp`. Default: 192.168.7.2/24
/// (direct cable to a PC configured as 192.168.7.1/24).
const ETH_IP: Option<&str> = option_env!("SPIKE_ETH_IP");

pub struct EthPins {
    pub spi: SPI2<'static>,
    pub sclk: gpio::Gpio12<'static>,
    pub mosi: gpio::Gpio11<'static>,
    pub miso: gpio::Gpio13<'static>,
    pub cs: gpio::Gpio10<'static>,
    pub int: gpio::Gpio9<'static>,
    pub rst: gpio::Gpio14<'static>,
}

pub struct UsbPins {
    pub usb: USB_SERIAL<'static>,
    pub dm: gpio::Gpio19<'static>,
    pub dp: gpio::Gpio20<'static>,
}

/// Starts every load source. Must be called from a thread pinned to core 0,
/// so that the drivers' interrupts and tasks are created there.
pub fn start(
    modem: Modem<'static>,
    eth_pins: EthPins,
    usb_pins: UsbPins,
    sysloop: EspSystemEventLoop,
    nvs: EspDefaultNvsPartition,
) {
    // The TCP servers need the TCP/IP stack even if neither interface comes up
    // (W5500 missing, WiFi disabled). esp_netif_init is idempotent.
    if let Err(e) = sys::esp!(unsafe { sys::esp_netif_init() }) {
        warn!("esp_netif_init: {e}");
    }

    // QEMU does not emulate GP-SPI2: an SPI transaction to the W5500 never completes.
    let eth = if cfg!(spike_qemu) {
        Err(anyhow::anyhow!("not started under QEMU"))
    } else {
        start_eth(eth_pins, sysloop.clone())
    };
    match eth {
        Ok(eth) => {
            // The driver must live for the whole run.
            Box::leak(Box::new(eth));
        }
        Err(e) => {
            warn!("Ethernet (W5500) not started: {e}");
            NET.lock().unwrap().eth = format!("error: {e}");
        }
    }

    match (WIFI_SSID, WIFI_PASS) {
        (Some(ssid), pass) => {
            let ssid = ssid.to_string();
            let pass = pass.unwrap_or("").to_string();
            let nvs = nvs.clone();
            spawn("wifi", 6144, move || {
                wifi_task(modem, sysloop, nvs, &ssid, &pass)
            });
        }
        _ => {
            info!("WiFi disabled (build with SPIKE_WIFI_SSID and SPIKE_WIFI_PASS)");
            NET.lock().unwrap().wifi = "disabled at build time".into();
        }
    }

    spawn("tcp-sink", 4096, || serve(5001, sink));
    spawn("tcp-source", 4096, || serve(5002, source));
    spawn("usb-echo", 4096, move || usb_echo(usb_pins));
    spawn("nvs-writer", 4096, move || nvs_writer(nvs));
}

fn spawn(name: &str, stack: usize, f: impl FnOnce() + Send + 'static) {
    thread::Builder::new()
        .name(name.into())
        .stack_size(stack)
        .spawn(f)
        .unwrap_or_else(|e| panic!("spawn {name}: {e}"));
}

// ---- Ethernet -------------------------------------------------------------------

fn eth_netif() -> anyhow::Result<EspNetif> {
    let cfg = ETH_IP.unwrap_or("192.168.7.2/24");
    if cfg.eq_ignore_ascii_case("dhcp") {
        return Ok(EspNetif::new_with_conf(
            &NetifConfiguration::eth_default_client(),
        )?);
    }
    let (ip, mask) = cfg.split_once('/').unwrap_or((cfg, "24"));
    let ip = Ipv4Addr::from_str(ip)?;
    let mask: u8 = mask.parse()?;
    let o = ip.octets();
    let settings = ClientSettings {
        ip,
        subnet: Subnet {
            gateway: Ipv4Addr::new(o[0], o[1], o[2], 1),
            mask: Mask(mask),
        },
        dns: None,
        secondary_dns: None,
    };
    Ok(EspNetif::new_with_conf(&NetifConfiguration {
        ip_configuration: Some(ipv4::Configuration::Client(
            ipv4::ClientConfiguration::Fixed(settings),
        )),
        ..NetifConfiguration::eth_default_client()
    })?)
}

fn start_eth(
    p: EthPins,
    sysloop: EspSystemEventLoop,
) -> anyhow::Result<EspEth<'static, SpiEth<SpiDriver<'static>>>> {
    let spi = SpiDriver::new(
        p.spi,
        p.sclk,
        p.mosi,
        Some(p.miso),
        &spi::SpiDriverConfig::new().dma(spi::Dma::Auto(4096)),
    )?;
    let mut mac = [0u8; 6];
    sys::esp!(unsafe { sys::esp_read_mac(mac.as_mut_ptr(), sys::esp_mac_type_t_ESP_MAC_ETH) })?;
    let driver = EthDriver::new_spi(
        spi,
        p.int,
        Some(p.cs),
        Some(p.rst),
        SpiEthChipset::W5500,
        20.MHz().into(),
        Some(&mac),
        None,
        &EthConfiguration::default(),
        sysloop,
    )?;
    let mut eth = EspEth::wrap_all(driver, eth_netif()?)?;
    eth.start()?;
    let cfg = ETH_IP.unwrap_or("192.168.7.2/24");
    info!("Ethernet (W5500) started, {cfg}");
    NET.lock().unwrap().eth = cfg.to_string();
    Ok(eth)
}

// ---- WiFi -----------------------------------------------------------------------

fn wifi_task(
    modem: Modem<'static>,
    sysloop: EspSystemEventLoop,
    nvs: EspDefaultNvsPartition,
    ssid: &str,
    pass: &str,
) {
    let result = (|| -> anyhow::Result<()> {
        let mut wifi =
            BlockingWifi::wrap(EspWifi::new(modem, sysloop.clone(), Some(nvs))?, sysloop)?;
        wifi.set_configuration(&Configuration::Client(ClientConfiguration {
            ssid: ssid
                .try_into()
                .map_err(|_| anyhow::anyhow!("SSID too long"))?,
            password: pass
                .try_into()
                .map_err(|_| anyhow::anyhow!("password too long"))?,
            auth_method: if pass.is_empty() {
                AuthMethod::None
            } else {
                AuthMethod::WPA2Personal
            },
            ..Default::default()
        }))?;
        wifi.start()?;
        loop {
            if !wifi.is_connected()? {
                NET.lock().unwrap().wifi = format!("connecting to {ssid}…");
                match wifi.connect().and_then(|_| wifi.wait_netif_up()) {
                    Ok(()) => {
                        let ip = wifi.wifi().sta_netif().get_ip_info()?;
                        info!("WiFi connected: {}", ip.ip);
                        NET.lock().unwrap().wifi = format!("{} ({ssid})", ip.ip);
                    }
                    Err(e) => warn!("WiFi: {e}; retrying"),
                }
            }
            thread::sleep(Duration::from_secs(5));
        }
    })();
    if let Err(e) = result {
        warn!("WiFi stopped: {e}");
        NET.lock().unwrap().wifi = format!("error: {e}");
    }
}

// ---- TCP --------------------------------------------------------------------------

fn serve(port: u16, handler: fn(TcpStream)) {
    let listener = match TcpListener::bind(("0.0.0.0", port)) {
        Ok(l) => l,
        Err(e) => {
            warn!("TCP {port}: {e}");
            return;
        }
    };
    for stream in listener.incoming().flatten() {
        let _ = stream.set_nodelay(true);
        let peer = stream
            .peer_addr()
            .map(|a| a.to_string())
            .unwrap_or_default();
        info!("TCP {port}: connection from {peer}");
        spawn("tcp-conn", 4096, move || handler(stream));
    }
}

fn sink(mut s: TcpStream) {
    let mut buf = [0u8; 1460];
    while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
}

fn source(mut s: TcpStream) {
    let buf = [0x55u8; 1460];
    while s.write_all(&buf).is_ok() {}
}

// ---- USB-Serial-JTAG ------------------------------------------------------------------

fn usb_echo(p: UsbPins) {
    let config = usb_serial::config::Config::new()
        .tx_buffer_size(2048)
        .rx_buffer_size(2048);
    let mut usb = match UsbSerialDriver::new(p.usb, p.dm, p.dp, &config) {
        Ok(u) => u,
        Err(e) => {
            warn!("USB-Serial-JTAG: {e}");
            return;
        }
    };
    let mut buf = [0u8; 512];
    loop {
        match usb.read(&mut buf, 100) {
            Ok(n) if n > 0 => {
                let _ = usb.write(&buf[..n], 10);
            }
            _ => {}
        }
    }
}

// ---- NVS (S5) -----------------------------------------------------------------------

fn nvs_writer(_partition: EspDefaultNvsPartition) {
    // The partition handle keeps NVS initialised; the writes go through the C API
    // so that each one is an explicit set_blob + commit.
    let ns = CString::new("spike_a").unwrap();
    let key = CString::new("retain").unwrap();
    let mut handle: sys::nvs_handle_t = 0;
    if let Err(e) = sys::esp!(unsafe {
        sys::nvs_open(ns.as_ptr(), sys::nvs_open_mode_t_NVS_READWRITE, &mut handle)
    }) {
        warn!("NVS: {e}");
        return;
    }
    let mut blob = [0u8; 256];
    loop {
        let period = NVS_PERIOD_MS.load(Ordering::Relaxed);
        if period == 0 {
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        let n = NVS_WRITES.load(Ordering::Relaxed);
        blob[..4].copy_from_slice(&n.to_le_bytes());
        let ok = unsafe {
            sys::nvs_set_blob(handle, key.as_ptr(), blob.as_ptr() as *const _, blob.len())
                == sys::ESP_OK
                && sys::nvs_commit(handle) == sys::ESP_OK
        };
        if ok {
            NVS_WRITES.fetch_add(1, Ordering::Relaxed);
        } else {
            warn!("NVS write failed");
        }
        thread::sleep(Duration::from_millis(period as u64));
    }
}
