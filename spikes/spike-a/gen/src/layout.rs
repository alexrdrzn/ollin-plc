//! Linear memory layout (ABI 0003 §2), sized for the `oubliq.devkit-s3`
//! descriptor: I = 128 B, Q = 128 B, M = 2048 B.
//!
//! All values are absolute offsets into the module's linear memory.

/// One WASM page.
pub const MEM_SIZE: usize = 65536;

pub const HEADER: u32 = 0;
pub const HEADER_LEN: u32 = 64;

pub const SYS: u32 = HEADER + HEADER_LEN;
pub const SYS_LEN: u32 = 256;

pub const I: u32 = SYS + SYS_LEN;
pub const I_LEN: u32 = 128;

pub const Q: u32 = I + I_LEN;
pub const Q_LEN: u32 = 128;

pub const M: u32 = Q + Q_LEN;
pub const M_LEN: u32 = 2048;

pub const STATIC: u32 = M + M_LEN;

// SYS fields (little-endian, ABI 0003 §4).
pub const SYS_NOW_US: u32 = SYS;
pub const SYS_CYCLE_COUNT: u32 = SYS + 8;
pub const SYS_LAST_CYCLE_US: u32 = SYS + 16;
pub const SYS_FLAGS: u32 = SYS + 20;
pub const SYS_RTC_UNIX_MS: u32 = SYS + 24;
pub const SYS_DIAG_COUNT: u32 = SYS + 32;
pub const SYS_LAST_DIAG: u32 = SYS + 36;

/// Diagnostic code written to `last_diag` on an integer division by zero.
pub const DIAG_DIV_ZERO: u32 = 1;

/// Header magic and ABI version (major, minor).
pub const MAGIC: &[u8; 4] = b"OLLN";
pub const ABI_VERSION: [u8; 2] = [1, 0];

// Function block instance layouts in STATIC (little-endian).

/// TON: in u8 @0, q u8 @1, running u8 @2, pt_us u32 @4, et_us u32 @8, start_us u64 @16.
pub const TON_SIZE: u32 = 24;
/// CTU: cu u8 @0, prev u8 @1, q u8 @2, r u8 @3, pv i16 @4, cv i16 @6.
pub const CTU_SIZE: u32 = 8;
