//! PLC cycle task (core 1, high priority), following ABI 0003 §5.
//!
//! ```text
//! wait (gptimer alarm or spin) → CYCLE toggles → read DI → I → SYS
//!   → EXEC high → ollin_run_task(0) → EXEC low → Q → DO → statistics
//! ```
//!
//! Commands arrive from the console through a channel and are applied
//! between cycles; text for the user goes back through another channel and
//! is printed on core 0.

use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, SyncSender};

use esp_idf_svc::hal::delay::BLOCK;
use esp_idf_svc::hal::task::notification::Notification;
use esp_idf_svc::hal::timer::{config::AlarmConfig, config::TimerConfig, TimerDriver};
use spike_a_core::{
    area_i, area_q, layout, native_le_reference, new_mem, wasm_size, write_sys, Fault, Plc,
    Program, Variant, FLAG_COLD_START, FLAG_FIRST_CYCLE,
};

use crate::io;
use crate::stats::{heap, Hist, MinMax};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitMode {
    /// Block on a notification from a gptimer alarm ISR (the normal mode).
    Timer,
    /// Busy-wait on `esp_timer_get_time` (no ISR or context-switch latency).
    Spin,
}

pub enum Cmd {
    Run(Option<Program>, Option<Variant>),
    Stop,
    Period(u32),
    Wait(WaitMode),
    Fuel(u64),
    Reset,
    ReportEvery(u32),
    Label(String),
    Status,
    Bench(u32),
    SelfTest(u32),
}

struct Settings {
    program: Program,
    variant: Variant,
    period_us: u32,
    wait: WaitMode,
    fuel: u64,
    report_s: u32,
    label: String,
}

struct Stats {
    // Window, reset at every report.
    exec: MinMax,
    period: MinMax,
    overruns: u32,
    fuel_max: u64,
    // Cumulative since load / `reset`.
    exec_hist: Hist,
    dev_hist: Hist,
    total: u64,
    total_overruns: u64,
    dev_max: u32,
    exec_max_cycles: u32,
}

impl Stats {
    fn new() -> Self {
        Stats {
            exec: MinMax::new(),
            period: MinMax::new(),
            overruns: 0,
            fuel_max: 0,
            exec_hist: Hist::new(2048),
            dev_hist: Hist::new(2048),
            total: 0,
            total_overruns: 0,
            dev_max: 0,
            exec_max_cycles: 0,
        }
    }

    fn reset_window(&mut self) {
        self.exec = MinMax::new();
        self.period = MinMax::new();
        self.overruns = 0;
        self.fuel_max = 0;
    }

    fn reset(&mut self) {
        self.reset_window();
        self.exec_hist.clear();
        self.dev_hist.clear();
        self.total = 0;
        self.total_overruns = 0;
        self.dev_max = 0;
        self.exec_max_cycles = 0;
    }
}

struct Cycle {
    out: SyncSender<String>,
    s: Settings,
    plc: Option<Plc>,
    timer: TimerDriver<'static>,
    notification: Notification,
    timer_running: bool,
    cpu_mhz: u32,
    stats: Stats,
    cycle_count: u64,
    last_start: Option<u64>,
    last_exec_us: u32,
    deadline: u64,
    next_report: u64,
    cycle_pin: bool,
}

pub fn run(rx: Receiver<Cmd>, out: SyncSender<String>) -> ! {
    let mut c = Cycle::new(out).expect("cycle task setup");
    loop {
        if c.plc.is_none() {
            match rx.recv() {
                Ok(cmd) => c.handle(cmd),
                Err(_) => loop {
                    std::thread::sleep(std::time::Duration::from_secs(3600));
                },
            }
            continue;
        }
        c.wait_next();
        c.one_cycle();
        while let Ok(cmd) = rx.try_recv() {
            c.handle(cmd);
        }
    }
}

impl Cycle {
    fn new(out: SyncSender<String>) -> Result<Self, esp_idf_svc::sys::EspError> {
        // Created on this thread, so the alarm interrupt is allocated on core 1.
        let mut timer = TimerDriver::new(&TimerConfig::default())?; // 1 MHz
        let notification = Notification::new();
        let notifier = notification.notifier();
        timer.subscribe(move |_| unsafe {
            notifier.notify_and_yield(NonZeroU32::MIN);
        })?;
        timer.enable()?;
        let cpu_mhz = unsafe { esp_idf_svc::sys::ets_get_cpu_frequency() }.max(1);
        Ok(Cycle {
            out,
            s: Settings {
                program: Program::P4,
                variant: Variant::W,
                period_us: 10_000,
                wait: WaitMode::Timer,
                fuel: 10_000_000,
                report_s: 5,
                label: "S0".into(),
            },
            plc: None,
            timer,
            notification,
            timer_running: false,
            cpu_mhz,
            stats: Stats::new(),
            cycle_count: 0,
            last_start: None,
            last_exec_us: 0,
            deadline: 0,
            next_report: 0,
            cycle_pin: false,
        })
    }

    fn say(&self, msg: String) {
        if self.plc.is_some() {
            // Running: never block the cycle; drop the message if the printer lags.
            let _ = self.out.try_send(msg);
        } else {
            let _ = self.out.send(msg);
        }
    }

    // ---- timing ---------------------------------------------------------------

    fn start_timing(&mut self) {
        self.stop_timer();
        let now = io::now_us();
        self.deadline = now + self.s.period_us as u64;
        self.next_report = now + self.s.report_s as u64 * 1_000_000;
        self.last_start = None;
        if self.s.wait == WaitMode::Timer {
            let alarm = AlarmConfig {
                alarm_count: self.s.period_us as u64,
                reload_count: 0,
                auto_reload_on_alarm: true,
                ..Default::default()
            };
            let ok = self.timer.set_alarm_action(Some(&alarm)).is_ok()
                && self.timer.set_raw_count(0).is_ok()
                && self.timer.start().is_ok();
            if !ok {
                self.say("ERROR: could not start the cycle timer".into());
            }
            self.timer_running = ok;
            // Discard a notification left over from a previous run.
            let _ = self.notification.wait(0);
        }
    }

    fn stop_timer(&mut self) {
        if self.timer_running {
            let _ = self.timer.stop();
            self.timer_running = false;
        }
    }

    #[inline]
    fn wait_next(&mut self) {
        match self.s.wait {
            WaitMode::Timer => {
                self.notification.wait(BLOCK);
            }
            WaitMode::Spin => {
                while io::now_us() < self.deadline {}
                let now = io::now_us();
                self.deadline += self.s.period_us as u64;
                if self.deadline <= now {
                    // Overrun: resynchronise instead of running back-to-back cycles.
                    self.deadline = now + self.s.period_us as u64;
                }
            }
        }
    }

    // ---- the cycle ------------------------------------------------------------

    #[inline]
    fn one_cycle(&mut self) {
        self.cycle_pin = !self.cycle_pin;
        if self.cycle_pin {
            io::set(io::CYCLE_MASK);
        } else {
            io::clear(io::CYCLE_MASK);
        }
        let start = io::now_us();

        let plc = self.plc.as_mut().unwrap();
        let di = io::read_di();
        let flags = if self.cycle_count == 0 {
            FLAG_FIRST_CYCLE | FLAG_COLD_START
        } else {
            0
        };
        {
            let m = plc.mem();
            write_sys(m, start, self.cycle_count, self.last_exec_us, flags);
            area_i(m)[0] = di;
        }

        io::set(io::EXEC_MASK);
        let c0 = io::ccount();
        let result = plc.run();
        let c1 = io::ccount();
        io::clear(io::EXEC_MASK);

        if let Err(fault) = result {
            self.fault(fault);
            return;
        }
        io::write_do(area_q(plc.mem())[0]);
        let fuel = plc.last_fuel_used();

        // Statistics (outside EXEC).
        let exec_cycles = c1.wrapping_sub(c0);
        let exec_us = exec_cycles / self.cpu_mhz;
        self.last_exec_us = exec_us;
        self.cycle_count += 1;
        let st = &mut self.stats;
        st.exec.add(exec_cycles);
        st.exec_hist.add(exec_us);
        st.exec_max_cycles = st.exec_max_cycles.max(exec_cycles);
        st.fuel_max = st.fuel_max.max(fuel);
        st.total += 1;
        if let Some(prev) = self.last_start {
            let period = (start - prev) as u32;
            st.period.add(period);
            let dev = period.abs_diff(self.s.period_us);
            st.dev_hist.add(dev);
            st.dev_max = st.dev_max.max(dev);
            if period > self.s.period_us + self.s.period_us / 2 {
                st.overruns += 1;
                st.total_overruns += 1;
            }
        }
        self.last_start = Some(start);

        if start >= self.next_report {
            self.next_report = start + self.s.report_s as u64 * 1_000_000;
            self.report();
        }
    }

    fn report(&mut self) {
        let st = &self.stats;
        let p99 = |h: &Hist| h.percentile(0.99).unwrap_or_else(|| "-".into());
        let fuel = if self.s.variant == Variant::WF {
            format!(" fuel={}", st.fuel_max)
        } else {
            String::new()
        };
        let msg = format!(
            "[{} {}/{} {}us {:?}] n={} exec={}us period={}us ovr={} | total n={} exec_p99={}us \
             exec_max={:.1}us dev_p99={}us dev_max={}us ovr={}{fuel} | {} | nvs={}",
            self.s.label,
            self.s.program.name(),
            self.s.variant.name(),
            self.s.period_us,
            self.s.wait,
            st.exec.n,
            st.exec.fmt(self.cpu_mhz as f64),
            st.period.fmt(1.0),
            st.overruns,
            st.total,
            p99(&st.exec_hist),
            st.exec_max_cycles as f64 / self.cpu_mhz as f64,
            p99(&st.dev_hist),
            st.dev_max,
            st.total_overruns,
            heap().fmt(),
            crate::comms::NVS_WRITES.load(Ordering::Relaxed),
        );
        self.stats.reset_window();
        self.say(msg);
    }

    fn fault(&mut self, fault: Fault) {
        io::outputs_off();
        let cycle = self.cycle_count;
        self.stop_timer();
        self.plc = None;
        self.say(format!(
            "STOP: {fault} in cycle {cycle}. Outputs off. Use `run` to restart."
        ));
    }

    // ---- commands ---------------------------------------------------------------

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Run(p, v) => {
                if let Some(p) = p {
                    self.s.program = p;
                }
                if let Some(v) = v {
                    self.s.variant = v;
                }
                self.load();
            }
            Cmd::Stop => {
                self.stop_timer();
                io::outputs_off();
                let was_running = self.plc.take().is_some();
                self.say(if was_running {
                    "Stopped. Outputs off.".into()
                } else {
                    "Already stopped.".into()
                });
            }
            Cmd::Period(us) => {
                self.s.period_us = us;
                if self.plc.is_some() {
                    self.stats.reset();
                    self.start_timing();
                }
                self.say(format!("period = {us} us (statistics reset)"));
            }
            Cmd::Wait(w) => {
                self.s.wait = w;
                if self.plc.is_some() {
                    self.stats.reset();
                    self.start_timing();
                }
                self.say(format!("wait = {w:?} (statistics reset)"));
            }
            Cmd::Fuel(f) => {
                self.s.fuel = f;
                if let Some(plc) = self.plc.as_mut() {
                    plc.fuel_budget = f;
                }
                self.say(format!("fuel budget = {f}"));
            }
            Cmd::Reset => {
                self.stats.reset();
                self.say("Statistics reset.".into());
            }
            Cmd::ReportEvery(s) => {
                self.s.report_s = s.max(1);
                self.next_report = io::now_us() + self.s.report_s as u64 * 1_000_000;
                self.say(format!("report every {} s", self.s.report_s));
            }
            Cmd::Label(l) => {
                self.s.label = l;
                self.stats.reset();
                self.say(format!("scenario = {} (statistics reset)", self.s.label));
            }
            Cmd::Status => {
                let state = if self.plc.is_some() { "RUN" } else { "STOP" };
                self.say(format!(
                    "{state} | {} {} | period {} us | wait {:?} | fuel {} | report {} s | scenario {} | \
                     cpu {} MHz | {}",
                    self.s.program.name(),
                    self.s.variant.name(),
                    self.s.period_us,
                    self.s.wait,
                    self.s.fuel,
                    self.s.report_s,
                    self.s.label,
                    self.cpu_mhz,
                    heap().fmt()
                ));
            }
            Cmd::Bench(n) => {
                let resume = self.pause();
                self.bench(n);
                self.resume(resume);
            }
            Cmd::SelfTest(n) => {
                let resume = self.pause();
                self.self_test(n);
                self.resume(resume);
            }
        }
    }

    /// Stops the running program (if any) for a bench/self-test; returns whether to resume.
    fn pause(&mut self) -> bool {
        self.stop_timer();
        io::outputs_off();
        self.plc.take().is_some()
    }

    fn resume(&mut self, resume: bool) {
        if resume {
            self.load();
        }
    }

    fn load(&mut self) {
        self.stop_timer();
        io::outputs_off();
        self.plc = None;
        let (p, v) = (self.s.program, self.s.variant);
        let before = heap();
        let t0 = io::now_us();
        let mut plc = match Plc::load(p, v, self.s.fuel) {
            Ok(plc) => plc,
            Err(e) => {
                self.say(format!("ERROR loading {} {}: {e}", p.name(), v.name()));
                return;
            }
        };
        let load_ms = (io::now_us() - t0) as f64 / 1000.0;
        if let Err(e) = plc.init() {
            self.say(format!(
                "ERROR in ollin_init of {} {}: {e}",
                p.name(),
                v.name()
            ));
            return;
        }
        let after = heap();
        self.say(format!(
            "Loaded {} {} ({}) | wasm {} B | load {:.1} ms | heap used: int {} B, psram {} B | {}",
            p.name(),
            v.name(),
            p.description(),
            wasm_size(p, v),
            load_ms,
            before.internal as isize - after.internal as isize,
            before.psram as isize - after.psram as isize,
            after.fmt()
        ));
        self.plc = Some(plc);
        self.stats.reset();
        self.cycle_count = 0;
        self.last_exec_us = 0;
        self.start_timing();
    }

    // ---- bench and self-test (core 1, with the cycle stopped) ----------------------

    /// Runs every program in every variant back to back and prints a table
    /// shaped like Spike A §9 (execution time only; no I/O wait).
    fn bench(&mut self, cycles: u32) {
        let cycles = cycles.max(10);
        self.say(format!(
            "Bench: {cycles} cycles per program and variant (µs: avg [min-max]; heap = internal + PSRAM used by the loaded program)"
        ));
        self.say(
            "| Program | N (µs) | W (µs) | WF (µs) | WL (µs) | W/N | WF/W | heap W (KB) |".into(),
        );
        self.say("|---|---|---|---|---|---|---|---|".into());
        for p in Program::ALL {
            let mut avg = [0f64; 4];
            let mut cells = Vec::new();
            let mut heap_w = String::from("-");
            for (k, v) in Variant::ALL.into_iter().enumerate() {
                let before = heap();
                let mut plc = match Plc::load(p, v, self.s.fuel) {
                    Ok(plc) => plc,
                    Err(e) => {
                        cells.push(format!("load error: {e}"));
                        continue;
                    }
                };
                let after = heap();
                if v == Variant::W {
                    heap_w = format!(
                        "{} + {}",
                        (before.internal as isize - after.internal as isize) / 1024,
                        (before.psram as isize - after.psram as isize) / 1024
                    );
                }
                let mut mm = MinMax::new();
                let r = (|| -> Result<(), Fault> {
                    plc.init()?;
                    for n in 0..(cycles + 20) as u64 {
                        let m = plc.mem();
                        write_sys(
                            m,
                            n * self.s.period_us as u64,
                            n,
                            0,
                            if n == 0 { 3 } else { 0 },
                        );
                        area_i(m)[0] = io::read_di();
                        let c0 = io::ccount();
                        plc.run()?;
                        let c1 = io::ccount();
                        if n >= 20 {
                            mm.add(c1.wrapping_sub(c0));
                        }
                    }
                    Ok(())
                })();
                drop(plc);
                match r {
                    Ok(()) => {
                        let mhz = self.cpu_mhz as f64;
                        avg[k] = mm.avg() as f64 / mhz;
                        cells.push(format!(
                            "{:.1} [{:.1}-{:.1}]",
                            avg[k],
                            mm.min as f64 / mhz,
                            mm.max as f64 / mhz
                        ));
                    }
                    Err(e) => cells.push(format!("fault: {e}")),
                }
            }
            let ratio = |a: f64, b: f64| {
                if a > 0.0 && b > 0.0 {
                    format!("{:.1}", a / b)
                } else {
                    "-".into()
                }
            };
            self.say(format!(
                "| {} | {} | {} | {} | {} |",
                p.name(),
                cells.join(" | "),
                ratio(avg[1], avg[0]),
                ratio(avg[2], avg[1]),
                heap_w
            ));
        }
        self.say(format!("Bench done. {}", heap().fmt()));
    }

    /// Checks on the target that W, WF and WL produce the same memory image as
    /// the native reference, cycle by cycle (the host check does the same on x86).
    fn self_test(&mut self, cycles: u32) {
        self.say(format!(
            "Self-test: {cycles} cycles per program and variant"
        ));
        let mut all_ok = true;
        for p in Program::ALL {
            for v in [Variant::W, Variant::WF, Variant::WL] {
                let r = self.compare(p, v, cycles as u64);
                all_ok &= r.is_ok();
                self.say(format!(
                    "  {} {}: {}",
                    p.name(),
                    v.name(),
                    r.unwrap_or_else(|e| format!("FAIL: {e}"))
                ));
            }
        }
        self.say(if all_ok {
            "Self-test OK.".into()
        } else {
            "Self-test FAILED.".into()
        });
    }

    fn compare(&self, p: Program, v: Variant, cycles: u64) -> Result<String, String> {
        let mut wasm = Plc::load(p, v, self.s.fuel).map_err(|e| format!("load: {e}"))?;
        let mut native_be = if v == Variant::WL {
            None
        } else {
            Some(Plc::load(p, Variant::N, 0).map_err(|e| format!("load N: {e}"))?)
        };
        let (le_init, le_run) = native_le_reference(p);
        let mut le = new_mem().ok_or("out of memory for the reference image")?;

        wasm.init().map_err(|e| e.to_string())?;
        match native_be.as_mut() {
            Some(n) => n.init().map_err(|e| e.to_string())?,
            None => le_init(&mut le),
        }
        for n in 0..cycles {
            let di = ((n / 7) & 0xF) as u8;
            let prepare = |m: &mut [u8]| {
                write_sys(m, n * 1000, n, 0, if n == 0 { 3 } else { 0 });
                area_i(m)[0] = di;
            };
            prepare(wasm.mem());
            wasm.run().map_err(|e| format!("cycle {n}: {e}"))?;
            let reference: &[u8] = match native_be.as_mut() {
                Some(nat) => {
                    prepare(nat.mem());
                    nat.run().map_err(|e| format!("N cycle {n}: {e}"))?;
                    nat.mem()
                }
                None => {
                    prepare(&mut le[..]);
                    le_run(&mut le);
                    &le[..]
                }
            };
            let from = layout::SYS as usize;
            if let Some(i) = (from..layout::MEM_SIZE).find(|&i| reference[i] != wasm.mem()[i]) {
                return Err(format!("cycle {n}: byte {i} differs"));
            }
        }
        Ok(format!("OK ({cycles} cycles)"))
    }
}
