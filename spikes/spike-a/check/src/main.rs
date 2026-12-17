//! Spike A host check.
//!
//! 1. Equivalence: runs every program in N, W, WF and WL with the same inputs
//!    and verifies, cycle by cycle, that the memory images are identical
//!    (WL is compared with a little-endian native reference).
//! 2. Watchdog: verifies that WF stops a task that runs out of fuel.
//! 3. Host timings (only meaningful in `--release`): a first idea of the W/N
//!    ratio before measuring on the ESP32-S3.
//!
//! Usage: `cargo run --release [-- cycles]`

use std::time::Instant;

use spike_a_core::{
    area_i, diag_count, layout, native_le_reference, wasm_size, write_sys, Fault, Mem, Plc,
    Program, Variant, FLAG_COLD_START, FLAG_FIRST_CYCLE,
};

const CYCLE_US: u64 = 1_000;

/// Push-button pattern for cycle `n`: each of I0.0–I0.3 toggles at its own rate.
fn inputs(n: u64) -> u8 {
    ((n / 700) & 1 | ((n / 1100) & 1) << 1 | ((n / 230) & 1) << 2 | ((n / 3000) & 1) << 3) as u8
}

fn prepare(mem: &mut [u8], n: u64) {
    let flags = if n == 0 {
        FLAG_FIRST_CYCLE | FLAG_COLD_START
    } else {
        0
    };
    write_sys(mem, n * CYCLE_US, n, 0, flags);
    area_i(mem)[0] = inputs(n);
}

fn first_diff(a: &[u8], b: &[u8]) -> Option<usize> {
    let from = layout::SYS as usize;
    (from..a.len()).find(|&i| a[i] != b[i])
}

fn region(addr: usize) -> String {
    let a = addr as u32;
    let (name, base) = if a < layout::I {
        ("SYS", layout::SYS)
    } else if a < layout::Q {
        ("I", layout::I)
    } else if a < layout::M {
        ("Q", layout::Q)
    } else if a < layout::STATIC {
        ("M", layout::M)
    } else {
        ("STATIC", layout::STATIC)
    };
    format!("{name}+{}", a - base)
}

fn check_equivalence(program: Program, cycles: u64) -> Result<(), String> {
    let mut plcs: Vec<Plc> = Variant::ALL
        .iter()
        .map(|&v| Plc::load(program, v, 10_000_000).map_err(|e| format!("{}: load {e}", v.name())))
        .collect::<Result<_, _>>()?;
    let (le_init, le_run) = native_le_reference(program);
    let mut le: Box<Mem> = vec![0u8; layout::MEM_SIZE]
        .into_boxed_slice()
        .try_into()
        .unwrap();

    for p in plcs.iter_mut() {
        p.init()
            .map_err(|e| format!("{}: init {e}", p.variant.name()))?;
    }
    le_init(&mut le);

    let mut changed = vec![false; layout::MEM_SIZE];
    let mut q_seen = 0u8;
    let start = plcs[0].mem().to_vec();

    for n in 0..cycles {
        for p in plcs.iter_mut() {
            prepare(p.mem(), n);
            p.run()
                .map_err(|e| format!("{}: cycle {n}: {e}", p.variant.name()))?;
        }
        prepare(&mut le[..], n);
        le_run(&mut le);

        let reference = plcs[0].mem().to_vec();
        for p in plcs.iter_mut().skip(1) {
            let expected: &[u8] = if p.variant == Variant::WL {
                &le[..]
            } else {
                &reference
            };
            if let Some(i) = first_diff(expected, p.mem()) {
                return Err(format!(
                    "{} differs at cycle {n}, {} (expected {:#04x}, got {:#04x})",
                    p.variant.name(),
                    region(i),
                    expected[i],
                    p.mem()[i]
                ));
            }
        }
        for (i, (a, b)) in start.iter().zip(&reference).enumerate() {
            changed[i] |= a != b;
        }
        q_seen |= reference[layout::Q as usize];
    }

    let mem = plcs[0].mem().to_vec();
    let m_changed = changed[layout::M as usize..layout::STATIC as usize]
        .iter()
        .filter(|c| **c)
        .count();
    let s_changed = changed[layout::STATIC as usize..]
        .iter()
        .filter(|c| **c)
        .count();
    println!(
        "  {}: OK over {cycles} cycles | M bytes that changed: {m_changed}, STATIC: {s_changed}, \
         QB0 bits seen: {q_seen:#06b}, diag_count: {}",
        program.name(),
        diag_count(&mem)
    );
    Ok(())
}

fn check_watchdog() -> Result<(), String> {
    let mut plc = Plc::load(Program::P4, Variant::WF, 10_000_000).map_err(|e| e.to_string())?;
    plc.init().map_err(|e| e.to_string())?;
    prepare(plc.mem(), 0);
    plc.run().map_err(|e| e.to_string())?;
    let used = plc.last_fuel_used();
    plc.fuel_budget = used / 2;
    prepare(plc.mem(), 1);
    match plc.run() {
        Err(Fault::Watchdog) => {
            println!(
                "  P4 uses {used} fuel per cycle; with a budget of {} the watchdog fires: OK",
                used / 2
            );
            Ok(())
        }
        other => Err(format!("expected a watchdog fault, got {other:?}")),
    }
}

fn time(program: Program, variant: Variant, cycles: u64) -> f64 {
    let mut plc = Plc::load(program, variant, 10_000_000).unwrap();
    plc.init().unwrap();
    for n in 0..100 {
        prepare(plc.mem(), n);
        plc.run().unwrap();
    }
    let t = Instant::now();
    for n in 100..100 + cycles {
        prepare(plc.mem(), n);
        plc.run().unwrap();
    }
    t.elapsed().as_secs_f64() * 1e6 / cycles as f64
}

fn main() {
    let cycles: u64 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(5_000);
    let mut ok = true;

    println!("Equivalence N = W = WF, WL = N(little-endian):");
    for p in Program::ALL {
        if let Err(e) = check_equivalence(p, cycles) {
            println!("  {}: FAIL: {e}", p.name());
            ok = false;
        }
    }

    println!("Watchdog (fuel):");
    if let Err(e) = check_watchdog() {
        println!("  FAIL: {e}");
        ok = false;
    }

    println!("Module sizes (bytes): ");
    for p in Program::ALL {
        println!(
            "  {}: BE {:>7}  LE {:>7}   {}",
            p.name(),
            wasm_size(p, Variant::W),
            wasm_size(p, Variant::WL),
            p.description()
        );
    }

    if cfg!(debug_assertions) {
        println!("Host timings skipped (debug build; use --release).");
    } else {
        println!("Host timings, µs per cycle (x86, for reference only):");
        println!(
            "  {:<4} {:>9} {:>9} {:>9} {:>9} {:>7}",
            "", "N", "W", "WF", "WL", "W/N"
        );
        for p in Program::ALL {
            let t: Vec<f64> = Variant::ALL.iter().map(|&v| time(p, v, 2_000)).collect();
            println!(
                "  {:<4} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>7.1}",
                p.name(),
                t[0],
                t[1],
                t[2],
                t[3],
                t[1] / t[0]
            );
        }
    }

    if !ok {
        std::process::exit(1);
    }
}
