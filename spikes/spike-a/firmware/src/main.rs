//! Spike A firmware: wasmi on ESP32-S3 (see `docs/spikes/spike-a-wasm-esp32s3.md`).
//!
//! - Core 1: PLC cycle task with high priority (`cycle`).
//! - Core 0: WiFi, Ethernet (W5500), USB-Serial-JTAG, NVS writer, console and
//!   report printing (`comms`).
//!
//! The console is on UART0 (the DevKitC-1 "UART" connector, 115200 8N1).

#![feature(asm_experimental_arch)]

mod comms;
mod cycle;
mod io;
mod stats;

use std::io::{BufRead, Write};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::gpio::AnyIOPin;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::task::thread::ThreadSpawnConfiguration;
use esp_idf_svc::hal::uart::{config::Config as UartConfig, UartDriver};
use esp_idf_svc::io::vfs::BlockingStdIo;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::sys;
use spike_a_core::{Program, Variant};

use cycle::{Cmd, WaitMode};

/// QEMU only (`--cfg spike_qemu` plus `-Wl,--wrap=adc_calc_hw_calibration_code`):
/// QEMU does not emulate the ADC, and its boot-time self-calibration would
/// wait forever. Never enabled in builds for the board.
#[cfg(spike_qemu)]
#[no_mangle]
extern "C" fn __wrap_adc_calc_hw_calibration_code(_unit: u32, _atten: u32) {}

/// FreeRTOS priority of the cycle task (above WiFi, lwIP and Ethernet).
const CYCLE_PRIORITY: u8 = 20;
/// Stack of the cycle task, in internal RAM.
const CYCLE_STACK: usize = 32 * 1024;

const HELP: &str = "\
Commands:
  run [P1|P2|P3|P4] [N|W|WF|WL]   load and start (default: current selection)
  stop                            stop; outputs off
  period <us>                     cycle period (default 10000)
  wait timer|spin                 wait for the period with a gptimer ISR or busy-wait
  fuel <n>                        WF fuel budget per cycle (watchdog)
  scen S0..S5                     scenario label; S5 also starts NVS writes every 100 ms
  nvs off|<ms>                    NVS writes (256 B + commit) every <ms>
  report <s>                      report interval (default 5)
  reset                           reset cumulative statistics
  bench [cycles]                  all programs x variants, execution time table (default 1000)
  selftest [cycles]               W/WF/WL vs native reference on the target (default 300)
  extmem <bytes>                  malloc() requests >= bytes go to PSRAM (if present)
  status                          settings, heap and network
  help";

fn main() -> anyhow::Result<()> {
    sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    let p = Peripherals::take()?;
    let sysloop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;

    // Blocking console on UART0 (TX GPIO43, RX GPIO44).
    let uart = UartDriver::new(
        p.uart0,
        p.pins.gpio43,
        p.pins.gpio44,
        Option::<AnyIOPin>::None,
        Option::<AnyIOPin>::None,
        &UartConfig::default(),
    )?;
    // Never dropped: its drop glue references the USB-Serial-JTAG VFS, which is
    // not linked because USB is not a console here.
    std::mem::forget(BlockingStdIo::uart(uart)?);

    io::init()?;

    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (out_tx, out_rx) = mpsc::sync_channel::<String>(32);

    // Cycle task on core 1.
    ThreadSpawnConfiguration {
        name: Some(c"plc-cycle"),
        stack_size: CYCLE_STACK,
        priority: CYCLE_PRIORITY,
        pin_to_core: Some(Core::Core1),
        ..Default::default()
    }
    .set()?;
    // The stack size given to `Builder` is the one that counts: std overrides
    // the one in ThreadSpawnConfiguration. Compiling a module (wasmi) needs room.
    thread::Builder::new()
        .name("plc-cycle".into())
        .stack_size(CYCLE_STACK)
        .spawn(move || cycle::run(cmd_rx, out_tx))?;

    // Everything else on core 0.
    ThreadSpawnConfiguration {
        name: None,
        stack_size: 6 * 1024,
        priority: 5,
        pin_to_core: Some(Core::Core0),
        ..Default::default()
    }
    .set()?;
    thread::Builder::new()
        .name("printer".into())
        .stack_size(4096)
        .spawn(move || {
            for line in out_rx {
                println!("{line}");
            }
        })?;

    comms::start(
        p.modem,
        comms::EthPins {
            spi: p.spi2,
            sclk: p.pins.gpio12,
            mosi: p.pins.gpio11,
            miso: p.pins.gpio13,
            cs: p.pins.gpio10,
            int: p.pins.gpio9,
            rst: p.pins.gpio14,
        },
        comms::UsbPins {
            usb: p.usb_serial,
            dm: p.pins.gpio19,
            dp: p.pins.gpio20,
        },
        sysloop,
        nvs,
    );

    println!("\nSpike A · wasmi on ESP32-S3. Type `help`.");
    // Start with the native variant: it allocates nothing, so a board whose RAM
    // cannot hold a wasmi program still boots into a usable console.
    cmd_tx.send(Cmd::Run(Some(Program::P4), Some(Variant::N)))?;

    let stdin = std::io::stdin();
    let mut line = String::new();
    loop {
        print!("> ");
        let _ = std::io::stdout().flush();
        line.clear();
        if stdin.lock().read_line(&mut line).is_err() {
            continue;
        }
        match parse(line.trim()) {
            Ok(Some(cmd)) => cmd_tx.send(cmd)?,
            Ok(None) => {}
            Err(e) => println!("{e}"),
        }
    }
}

/// Parses a console line. Commands that do not concern the cycle task are
/// executed here and return `None`.
fn parse(line: &str) -> Result<Option<Cmd>, String> {
    let mut words = line.split_whitespace();
    let Some(cmd) = words.next() else {
        return Ok(None);
    };
    let args: Vec<&str> = words.collect();
    let num = |i: usize| -> Result<u64, String> {
        args.get(i)
            .ok_or("missing number")?
            .parse::<u64>()
            .map_err(|_| format!("not a number: {}", args[i]))
    };
    let opt_num = |i: usize, default: u64| -> Result<u64, String> {
        if args.len() > i {
            num(i)
        } else {
            Ok(default)
        }
    };
    Ok(Some(match cmd.to_ascii_lowercase().as_str() {
        "help" | "?" => {
            println!("{HELP}");
            return Ok(None);
        }
        "run" | "start" => {
            let mut program = None;
            let mut variant = None;
            for a in &args {
                if let Some(p) = Program::parse(a) {
                    program = Some(p);
                } else if let Some(v) = Variant::parse(a) {
                    variant = Some(v);
                } else {
                    return Err(format!("unknown program or variant: {a}"));
                }
            }
            Cmd::Run(program, variant)
        }
        "stop" => Cmd::Stop,
        "period" => {
            let us = num(0)?;
            if !(100..=1_000_000).contains(&us) {
                return Err("period must be 100..1000000 us".into());
            }
            Cmd::Period(us as u32)
        }
        "wait" => match args.first().map(|s| s.to_ascii_lowercase()) {
            Some(w) if w == "timer" => Cmd::Wait(WaitMode::Timer),
            Some(w) if w == "spin" => Cmd::Wait(WaitMode::Spin),
            _ => return Err("wait timer|spin".into()),
        },
        "fuel" => Cmd::Fuel(num(0)?),
        "reset" => Cmd::Reset,
        "report" => Cmd::ReportEvery(num(0)? as u32),
        "scen" => {
            let s = args.first().ok_or("scen S0..S5")?.to_ascii_uppercase();
            if !matches!(s.as_str(), "S0" | "S1" | "S2" | "S3" | "S4" | "S5") {
                return Err("scen S0..S5".into());
            }
            let nvs = if s == "S5" { 100 } else { 0 };
            comms::NVS_PERIOD_MS.store(nvs, Ordering::Relaxed);
            println!(
                "NVS writes: {}",
                if nvs > 0 { "every 100 ms" } else { "off" }
            );
            Cmd::Label(s)
        }
        "nvs" => {
            let ms = match args.first() {
                Some(a) if a.eq_ignore_ascii_case("off") => 0,
                _ => num(0)? as u32,
            };
            comms::NVS_PERIOD_MS.store(ms, Ordering::Relaxed);
            println!(
                "NVS writes: {}",
                if ms > 0 {
                    format!("every {ms} ms")
                } else {
                    "off".into()
                }
            );
            return Ok(None);
        }
        "extmem" => {
            let limit = num(0)? as usize;
            unsafe { sys::heap_caps_malloc_extmem_enable(limit) };
            println!("malloc() requests >= {limit} B go to PSRAM (applies to the next load)");
            return Ok(None);
        }
        "bench" => Cmd::Bench(opt_num(0, 1000)? as u32),
        "selftest" => Cmd::SelfTest(opt_num(0, 300)? as u32),
        "status" => {
            let net = comms::NET.lock().unwrap();
            println!(
                "WiFi: {} | Ethernet: {} | NVS writes: {} (every {} ms)",
                net.wifi,
                net.eth,
                comms::NVS_WRITES.load(Ordering::Relaxed),
                comms::NVS_PERIOD_MS.load(Ordering::Relaxed)
            );
            Cmd::Status
        }
        other => return Err(format!("unknown command `{other}`; type `help`")),
    }))
}
