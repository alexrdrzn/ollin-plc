//! Spike A program generator.
//!
//! Builds the P1–P4 test programs as a small intermediate representation and
//! emits them in three forms:
//!
//! - WAT with big-endian access to I, Q and M, as the Ollin compiler would
//!   emit it under ABI 0003 (variants W and WF);
//! - WAT with little-endian access to I, Q and M (variant WL), to isolate the
//!   cost of the big-endian accesses;
//! - equivalent native Rust (variant N, the reference), in both byte orders.
//!
//! Generation is deterministic (fixed seed), so every build produces the same
//! programs on the host and on the target.

pub mod ir;
pub mod layout;
pub mod native;
pub mod programs;
pub mod wat;

pub use ir::Program;

/// Byte order used for W, D and REAL accesses to the I, Q and M areas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endian {
    Big,
    Little,
}

impl Endian {
    pub fn suffix(self) -> &'static str {
        match self {
            Endian::Big => "be",
            Endian::Little => "le",
        }
    }
}
