//! Spike A core: loads one of the P1–P4 programs in one of the N/W/WF/WL
//! variants and runs it on a memory image laid out as ABI 0003 prescribes.
//!
//! The same code runs on the host (`spike-a-check`) and on the ESP32-S3
//! firmware, so the host check validates exactly what the board executes.

use std::fmt;

pub use spike_a_gen::layout;

/// A program's linear memory (one WASM page).
pub type Mem = [u8; layout::MEM_SIZE];

/// Generated native programs (variant N), in both byte orders.
pub mod native {
    pub use super::Mem;
    include!(concat!(env!("OUT_DIR"), "/native.rs"));
}

macro_rules! wasm {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".wasm"))
    };
}

static WASM_BE: [&[u8]; 4] = [
    wasm!("p1_be"),
    wasm!("p2_be"),
    wasm!("p3_be"),
    wasm!("p4_be"),
];
static WASM_LE: [&[u8]; 4] = [
    wasm!("p1_le"),
    wasm!("p2_le"),
    wasm!("p3_le"),
    wasm!("p4_le"),
];

type NativeFn = fn(&mut Mem);
/// `(init, run)` of a native program.
pub type NativeProgram = (NativeFn, NativeFn);

static NATIVE_BE: [NativeProgram; 4] = [
    (native::be::init_p1, native::be::run_p1),
    (native::be::init_p2, native::be::run_p2),
    (native::be::init_p3, native::be::run_p3),
    (native::be::init_p4, native::be::run_p4),
];
static NATIVE_LE: [NativeProgram; 4] = [
    (native::le::init_p1, native::le::run_p1),
    (native::le::init_p2, native::le::run_p2),
    (native::le::init_p3, native::le::run_p3),
    (native::le::init_p4, native::le::run_p4),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    P1,
    P2,
    P3,
    P4,
}

impl Program {
    pub const ALL: [Program; 4] = [Program::P1, Program::P2, Program::P3, Program::P4];

    fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        ["P1", "P2", "P3", "P4"][self.index()]
    }

    pub fn description(self) -> &'static str {
        [
            "1000 rungs AND/OR",
            "500 INT/DINT/REAL ops",
            "100 TON + 100 CTU",
            "typical machine (~500)",
        ][self.index()]
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(s))
    }
}

/// Execution variant (Spike A §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Native Rust, big-endian I/Q/M (reference).
    N,
    /// wasmi, no fuel.
    W,
    /// wasmi with fuel metering (watchdog).
    WF,
    /// wasmi, little-endian I/Q/M.
    WL,
}

impl Variant {
    pub const ALL: [Variant; 4] = [Variant::N, Variant::W, Variant::WF, Variant::WL];

    pub fn name(self) -> &'static str {
        match self {
            Variant::N => "N",
            Variant::W => "W",
            Variant::WF => "WF",
            Variant::WL => "WL",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|v| v.name().eq_ignore_ascii_case(s))
    }

    pub fn is_wasm(self) -> bool {
        self != Variant::N
    }
}

/// Native little-endian reference (init, run): the expected result of WL.
/// Only used to verify WL; the firmware's N variant is big-endian.
pub fn native_le_reference(program: Program) -> NativeProgram {
    NATIVE_LE[program.index()]
}

/// Size of the `.wasm` module a variant executes (0 for N).
pub fn wasm_size(program: Program, variant: Variant) -> usize {
    match variant {
        Variant::N => 0,
        Variant::WL => WASM_LE[program.index()].len(),
        _ => WASM_BE[program.index()].len(),
    }
}

/// Runtime error that sends the PLC to STOP (ABI 0003 §6).
#[derive(Debug)]
pub enum Fault {
    /// Fuel exhausted: the task exceeded its watchdog.
    Watchdog,
    /// Unexpected WASM trap.
    Trap(String),
    /// `ollin_init` / `ollin_run_task` returned a non-zero code.
    Code(i32),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::Watchdog => write!(f, "watchdog (out of fuel)"),
            Fault::Trap(t) => write!(f, "trap: {t}"),
            Fault::Code(c) => write!(f, "error code {c}"),
        }
    }
}

impl From<wasmi::Error> for Fault {
    fn from(e: wasmi::Error) -> Self {
        match e.as_trap_code() {
            Some(wasmi::TrapCode::OutOfFuel) => Fault::Watchdog,
            _ => Fault::Trap(e.to_string()),
        }
    }
}

#[derive(Debug)]
pub struct LoadError(pub String);

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<wasmi::Error> for LoadError {
    fn from(e: wasmi::Error) -> Self {
        LoadError(e.to_string())
    }
}

#[allow(clippy::large_enum_variant)] // one per loaded program
enum Exec {
    Native {
        mem: Box<Mem>,
        init: NativeFn,
        run: NativeFn,
    },
    Wasm {
        store: wasmi::Store<()>,
        memory: wasmi::Memory,
        init: wasmi::TypedFunc<i32, i32>,
        run: wasmi::TypedFunc<i32, i32>,
    },
}

/// A loaded program ready to run.
pub struct Plc {
    pub program: Program,
    pub variant: Variant,
    /// Fuel given to each `ollin_run_task` call in WF.
    pub fuel_budget: u64,
    last_fuel_used: u64,
    exec: Exec,
}

/// A zeroed memory image, or `None` if there is not enough heap. Built on the
/// heap (a 64 KiB array would not fit on an ESP32 task stack) and fallibly, so
/// that running out of RAM is reported instead of aborting.
pub fn new_mem() -> Option<Box<Mem>> {
    let mut v = Vec::new();
    v.try_reserve_exact(layout::MEM_SIZE).ok()?;
    v.resize(layout::MEM_SIZE, 0u8);
    v.into_boxed_slice().try_into().ok()
}

impl Plc {
    /// Loads `program` in `variant`. For wasm variants this compiles and
    /// validates the module eagerly, so its memory cost is paid here and not
    /// in the first cycle.
    pub fn load(program: Program, variant: Variant, fuel_budget: u64) -> Result<Self, LoadError> {
        let i = program.index();
        let exec = match variant {
            Variant::N => {
                let mut mem = new_mem().ok_or_else(|| LoadError("out of memory".into()))?;
                mem[..4].copy_from_slice(layout::MAGIC);
                mem[4..6].copy_from_slice(&layout::ABI_VERSION);
                let (init, run) = NATIVE_BE[i];
                Exec::Native { mem, init, run }
            }
            _ => {
                let mut config = wasmi::Config::default();
                config
                    .consume_fuel(variant == Variant::WF)
                    .compilation_mode(wasmi::CompilationMode::Eager);
                let engine = wasmi::Engine::new(&config);
                let bytes = if variant == Variant::WL {
                    WASM_LE[i]
                } else {
                    WASM_BE[i]
                };
                let module = wasmi::Module::new(&engine, bytes)?;
                let mut store = wasmi::Store::new(&engine, ());
                if variant == Variant::WF {
                    store.set_fuel(fuel_budget)?;
                }
                let linker = wasmi::Linker::<()>::new(&engine);
                let instance = linker.instantiate_and_start(&mut store, &module)?;
                let memory = instance
                    .get_memory(&store, "memory")
                    .ok_or_else(|| LoadError("module does not export `memory`".into()))?;
                if memory.data(&store).len() < layout::MEM_SIZE {
                    return Err(LoadError("memory is smaller than one page".into()));
                }
                let init = instance.get_typed_func::<i32, i32>(&store, "ollin_init")?;
                let run = instance.get_typed_func::<i32, i32>(&store, "ollin_run_task")?;
                Exec::Wasm {
                    store,
                    memory,
                    init,
                    run,
                }
            }
        };
        Ok(Plc {
            program,
            variant,
            fuel_budget,
            last_fuel_used: 0,
            exec,
        })
    }

    /// The program's linear memory.
    #[inline]
    pub fn mem(&mut self) -> &mut [u8] {
        match &mut self.exec {
            Exec::Native { mem, .. } => &mut mem[..],
            Exec::Wasm { store, memory, .. } => memory.data_mut(store),
        }
    }

    /// Cold start (`ollin_init(0)`).
    pub fn init(&mut self) -> Result<(), Fault> {
        match &mut self.exec {
            Exec::Native { mem, init, .. } => {
                init(mem);
                Ok(())
            }
            Exec::Wasm { store, init, .. } => {
                if self.variant == Variant::WF {
                    store.set_fuel(u64::MAX / 2).map_err(Fault::from)?;
                }
                match init.call(&mut *store, 0)? {
                    0 => Ok(()),
                    c => Err(Fault::Code(c)),
                }
            }
        }
    }

    /// One execution of task 0 (`ollin_run_task(0)`).
    #[inline]
    pub fn run(&mut self) -> Result<(), Fault> {
        match &mut self.exec {
            Exec::Native { mem, run, .. } => {
                run(mem);
                Ok(())
            }
            Exec::Wasm { store, run, .. } => {
                let metered = self.variant == Variant::WF;
                if metered {
                    store.set_fuel(self.fuel_budget)?;
                }
                let r = run.call(&mut *store, 0);
                if metered {
                    self.last_fuel_used = self.fuel_budget - store.get_fuel().unwrap_or(0);
                }
                match r? {
                    0 => Ok(()),
                    c => Err(Fault::Code(c)),
                }
            }
        }
    }

    /// Fuel consumed by the last `run` (WF only).
    pub fn last_fuel_used(&self) -> u64 {
        self.last_fuel_used
    }
}

/// Writes the SYS fields the host prepares before each task (ABI 0003 §4, step 4).
#[inline]
pub fn write_sys(mem: &mut [u8], now_us: u64, cycle_count: u64, last_cycle_us: u32, flags: u32) {
    let s = layout::SYS as usize;
    mem[s..s + 8].copy_from_slice(&now_us.to_le_bytes());
    mem[s + 8..s + 16].copy_from_slice(&cycle_count.to_le_bytes());
    mem[s + 16..s + 20].copy_from_slice(&last_cycle_us.to_le_bytes());
    mem[s + 20..s + 24].copy_from_slice(&flags.to_le_bytes());
}

/// SYS flag: first cycle after start-up.
pub const FLAG_FIRST_CYCLE: u32 = 1;
/// SYS flag: cold start.
pub const FLAG_COLD_START: u32 = 2;

pub fn area_i(mem: &mut [u8]) -> &mut [u8] {
    &mut mem[layout::I as usize..(layout::I + layout::I_LEN) as usize]
}

pub fn area_q(mem: &[u8]) -> &[u8] {
    &mem[layout::Q as usize..(layout::Q + layout::Q_LEN) as usize]
}

/// Diagnostics counter the program increments (SYS `diag_count`).
pub fn diag_count(mem: &[u8]) -> u32 {
    let a = layout::SYS_DIAG_COUNT as usize;
    u32::from_le_bytes(mem[a..a + 4].try_into().unwrap())
}
