//! Intermediate representation shared by the WAT and native backends.
//!
//! It covers only what the spike programs need: bit logic, INT/DINT/REAL
//! arithmetic and comparisons on the M area, and TON/CTU instances.

use crate::layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    I,
    Q,
    M,
}

impl Area {
    pub fn base(self) -> u32 {
        match self {
            Area::I => layout::I,
            Area::Q => layout::Q,
            Area::M => layout::M,
        }
    }
}

/// A bit in I, Q or M (`M4.3` is `Bit { area: M, byte: 4, bit: 3 }`).
#[derive(Clone, Copy, Debug)]
pub struct Bit {
    pub area: Area,
    pub byte: u32,
    pub bit: u8,
}

impl Bit {
    pub fn new(area: Area, byte: u32, bit: u8) -> Self {
        assert!(bit < 8);
        Bit { area, byte, bit }
    }

    pub fn m(index: u32) -> Self {
        Bit::new(Area::M, index / 8, (index % 8) as u8)
    }

    pub fn addr(self) -> u32 {
        self.area.base() + self.byte
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    /// 16-bit signed (`MW`).
    Int,
    /// 32-bit signed (`MD`).
    Dint,
    /// 32-bit IEEE float (`MD`).
    Real,
}

/// Arithmetic operand.
#[derive(Clone, Copy, Debug)]
pub enum Operand {
    /// Variable in the M area, at byte offset `M + n`, typed by the context.
    Var(u32),
    Int(i32),
    Real(f32),
    /// Low bits of SYS `cycle_count` (INT or DINT only).
    Cycle,
}

#[derive(Clone, Copy, Debug)]
pub enum CmpOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArOp {
    Add,
    Sub,
    Mul,
    /// Checked: division by zero gives 0 and records a diagnostic (ABI 0003 §6).
    Div,
    /// Checked, as `Div`.
    Mod,
}

#[derive(Clone, Debug)]
pub enum BExpr {
    Bit(Bit),
    Not(Box<BExpr>),
    And(Vec<BExpr>),
    Or(Vec<BExpr>),
    Cmp(Ty, CmpOp, Operand, Operand),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    /// `coil := expr`.
    Coil(Bit, BExpr),
    /// `dst := a op b` (INT and DINT; REAL only Add/Sub/Mul).
    Arith {
        ty: Ty,
        dst: u32,
        op: ArOp,
        a: Operand,
        b: Operand,
    },
    /// `dst := a * ca + b * cb + k` on REAL; with |ca| + |cb| < 1 the values
    /// stay bounded and never reach infinity or NaN.
    RealLin {
        dst: u32,
        a: Operand,
        ca: f32,
        b: Operand,
        cb: f32,
        k: f32,
    },
    /// `dst := value` (used by the cold-start initialisation).
    Set { ty: Ty, dst: u32, value: Operand },
    /// TON instance at absolute `inst`; its Q output is copied to `q`.
    Ton {
        inst: u32,
        input: BExpr,
        pt_us: u32,
        q: Bit,
    },
    /// CTU instance at absolute `inst`; its Q output is copied to `q`.
    Ctu {
        inst: u32,
        cu: BExpr,
        r: BExpr,
        pv: i16,
        q: Bit,
    },
}

#[derive(Clone, Debug)]
pub struct Program {
    /// Lower-case identifier: `p1`, `p2`…
    pub id: &'static str,
    pub description: &'static str,
    /// Run by `ollin_init` after zeroing the memory.
    pub init: Vec<Stmt>,
    /// Run by `ollin_run_task(0)`.
    pub body: Vec<Stmt>,
}

impl Program {
    pub fn uses_fbs(&self) -> bool {
        self.body
            .iter()
            .any(|s| matches!(s, Stmt::Ton { .. } | Stmt::Ctu { .. }))
    }
}

/// Formats an f32 so that both WAT and Rust parse it back to the same value.
pub fn f32_lit(v: f32) -> String {
    let s = format!("{v:?}");
    debug_assert_eq!(s.parse::<f32>().unwrap().to_bits(), v.to_bits());
    s
}
