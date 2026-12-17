//! Native Rust backend: the reference (variant N).
//!
//! Emits, per byte order, a module with the access helpers and one
//! `init_pN` / `run_pN` pair per program. Each function operates on the same
//! memory image the WASM module uses, so the results can be compared byte by
//! byte.

use std::fmt::Write;

use crate::ir::*;
use crate::layout::*;
use crate::Endian;

/// Emits a Rust module (`pub mod be` or `pub mod le`) for all `programs`.
pub fn emit(programs: &[Program], endian: Endian) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "pub mod {} {{", endian.suffix());
    out.push_str("#![allow(clippy::all, unused_parens, unused_variables, dead_code)]\n");
    out.push_str("use super::Mem;\n");
    out.push_str(&helpers(endian));
    for p in programs {
        let mut e = Emitter { out: String::new() };
        e.function(&format!("init_{}", p.id), &p.init, true);
        e.function(&format!("run_{}", p.id), &p.body, false);
        out.push_str(&e.out);
    }
    out.push_str("}\n");
    out
}

fn helpers(endian: Endian) -> String {
    let (from, to) = match endian {
        Endian::Big => ("from_be_bytes", "to_be_bytes"),
        Endian::Little => ("from_le_bytes", "to_le_bytes"),
    };
    format!(
        r#"
const SYS: usize = {SYS};
const MEM_SIZE: usize = {MEM_SIZE};
const NOW: usize = {SYS_NOW_US};
const CYCLE: usize = {SYS_CYCLE_COUNT};
const DIAG_COUNT: usize = {SYS_DIAG_COUNT};
const LAST_DIAG: usize = {SYS_LAST_DIAG};

#[inline(always)] fn bit(m: &Mem, a: usize, b: u32) -> u32 {{ (m[a] as u32 >> b) & 1 }}
#[inline(always)] fn coil(m: &mut Mem, a: usize, b: u32, v: u32) {{ m[a] = (m[a] & !(1u8 << b)) | ((v as u8) << b); }}
#[inline(always)] fn ri(m: &Mem, a: usize) -> i32 {{ i16::{from}([m[a], m[a + 1]]) as i32 }}
#[inline(always)] fn rd(m: &Mem, a: usize) -> i32 {{ i32::{from}([m[a], m[a + 1], m[a + 2], m[a + 3]]) }}
#[inline(always)] fn rr(m: &Mem, a: usize) -> f32 {{ f32::from_bits(rd(m, a) as u32) }}
#[inline(always)] fn wi(m: &mut Mem, a: usize, v: i32) {{ m[a..a + 2].copy_from_slice(&(v as i16).{to}()); }}
#[inline(always)] fn wd(m: &mut Mem, a: usize, v: i32) {{ m[a..a + 4].copy_from_slice(&v.{to}()); }}
#[inline(always)] fn wr(m: &mut Mem, a: usize, v: f32) {{ wd(m, a, v.to_bits() as i32) }}
#[inline(always)] fn cyc16(m: &Mem) -> i32 {{ i16::from_le_bytes([m[CYCLE], m[CYCLE + 1]]) as i32 }}
#[inline(always)] fn cyc32(m: &Mem) -> i32 {{ i32::from_le_bytes([m[CYCLE], m[CYCLE + 1], m[CYCLE + 2], m[CYCLE + 3]]) }}
#[inline(always)] fn le32(m: &Mem, a: usize) -> u32 {{ u32::from_le_bytes([m[a], m[a + 1], m[a + 2], m[a + 3]]) }}
#[inline(always)] fn le64(m: &Mem, a: usize) -> u64 {{
    u64::from_le_bytes([m[a], m[a + 1], m[a + 2], m[a + 3], m[a + 4], m[a + 5], m[a + 6], m[a + 7]])
}}

#[inline(never)]
fn diag(m: &mut Mem) {{
    let n = le32(m, DIAG_COUNT).wrapping_add(1);
    m[DIAG_COUNT..DIAG_COUNT + 4].copy_from_slice(&n.to_le_bytes());
    m[LAST_DIAG..LAST_DIAG + 4].copy_from_slice(&{DIAG_DIV_ZERO}u32.to_le_bytes());
}}

#[inline(always)]
fn div_chk(m: &mut Mem, a: i32, b: i32, rem: bool) -> i32 {{
    if b == 0 {{
        diag(m);
        0
    }} else if b == -1 {{
        if rem {{ 0 }} else {{ a.wrapping_neg() }}
    }} else if rem {{
        a % b
    }} else {{
        a / b
    }}
}}

fn ton(m: &mut Mem, p: usize, input: u32, pt: u32) -> u32 {{
    m[p] = input as u8;
    m[p + 4..p + 8].copy_from_slice(&pt.to_le_bytes());
    if input != 0 {{
        if m[p + 2] == 0 {{
            m[p + 2] = 1;
            let now = le64(m, NOW);
            m[p + 16..p + 24].copy_from_slice(&now.to_le_bytes());
        }}
        let mut et = le64(m, NOW).wrapping_sub(le64(m, p + 16));
        if et >= pt as u64 {{
            et = pt as u64;
        }}
        m[p + 8..p + 12].copy_from_slice(&(et as u32).to_le_bytes());
        m[p + 1] = (et >= pt as u64) as u8;
    }} else {{
        m[p + 2] = 0;
        m[p + 8..p + 12].copy_from_slice(&0u32.to_le_bytes());
        m[p + 1] = 0;
    }}
    m[p + 1] as u32
}}

fn ctu(m: &mut Mem, p: usize, cu: u32, r: u32, pv: i32) -> u32 {{
    let mut cv = i16::from_le_bytes([m[p + 6], m[p + 7]]) as i32;
    if r != 0 {{
        cv = 0;
    }} else if cu != 0 && m[p + 1] == 0 && cv < 32767 {{
        cv += 1;
    }}
    m[p] = cu as u8;
    m[p + 1] = cu as u8;
    m[p + 3] = r as u8;
    m[p + 4..p + 6].copy_from_slice(&(pv as i16).to_le_bytes());
    m[p + 6..p + 8].copy_from_slice(&(cv as i16).to_le_bytes());
    let q = (cv >= pv) as u32;
    m[p + 2] = q as u8;
    q
}}
"#
    )
}

struct Emitter {
    out: String,
}

fn operand(ty: Ty, o: Operand) -> String {
    match (ty, o) {
        (Ty::Int, Operand::Var(n)) => format!("ri(m, {})", M + n),
        (Ty::Dint, Operand::Var(n)) => format!("rd(m, {})", M + n),
        (Ty::Real, Operand::Var(n)) => format!("rr(m, {})", M + n),
        (Ty::Int | Ty::Dint, Operand::Int(v)) => format!("({v}i32)"),
        (Ty::Real, Operand::Real(v)) => format!("({}f32)", f32_lit(v)),
        (Ty::Int, Operand::Cycle) => "cyc16(m)".into(),
        (Ty::Dint, Operand::Cycle) => "cyc32(m)".into(),
        (ty, o) => panic!("operand {o:?} is not valid for {ty:?}"),
    }
}

fn bexpr(e: &BExpr) -> String {
    match e {
        BExpr::Bit(b) => format!("bit(m, {}, {})", b.addr(), b.bit),
        BExpr::Not(x) => format!("({} ^ 1)", bexpr(x)),
        BExpr::And(xs) => format!("({})", xs.iter().map(bexpr).collect::<Vec<_>>().join(" & ")),
        BExpr::Or(xs) => format!("({})", xs.iter().map(bexpr).collect::<Vec<_>>().join(" | ")),
        BExpr::Cmp(ty, op, a, b) => {
            let op = match op {
                CmpOp::Eq => "==",
                CmpOp::Ne => "!=",
                CmpOp::Gt => ">",
                CmpOp::Ge => ">=",
                CmpOp::Lt => "<",
                CmpOp::Le => "<=",
            };
            format!("(({} {op} {}) as u32)", operand(*ty, *a), operand(*ty, *b))
        }
    }
}

fn store(ty: Ty, n: u32, v: &str) -> String {
    let f = match ty {
        Ty::Int => "wi",
        Ty::Dint => "wd",
        Ty::Real => "wr",
    };
    format!("{{ let v = {v}; {f}(m, {}, v); }}", M + n)
}

impl Emitter {
    fn line(&mut self, s: &str) {
        self.out.push_str("    ");
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn function(&mut self, name: &str, stmts: &[Stmt], init: bool) {
        let _ = writeln!(self.out, "\npub fn {name}(m: &mut Mem) {{");
        if init {
            self.line("m[SYS..MEM_SIZE].fill(0);");
        }
        for s in stmts {
            self.stmt(s);
        }
        self.out.push_str("}\n");
    }

    fn stmt(&mut self, s: &Stmt) {
        let line = match s {
            Stmt::Coil(b, e) => {
                format!("{{ let v = {}; coil(m, {}, {}, v); }}", bexpr(e), b.addr(), b.bit)
            }
            Stmt::Set { ty, dst, value } => store(*ty, *dst, &operand(*ty, *value)),
            Stmt::RealLin { dst, a, ca, b, cb, k } => store(
                Ty::Real,
                *dst,
                &format!(
                    "{} * {}f32 + {} * {}f32 + ({}f32)",
                    operand(Ty::Real, *a),
                    f32_lit(*ca),
                    operand(Ty::Real, *b),
                    f32_lit(*cb),
                    f32_lit(*k)
                ),
            ),
            Stmt::Arith { ty, dst, op, a, b } => {
                let (a, b) = (operand(*ty, *a), operand(*ty, *b));
                let v = match (ty, op) {
                    (Ty::Real, ArOp::Add) => format!("{a} + {b}"),
                    (Ty::Real, ArOp::Sub) => format!("{a} - {b}"),
                    (Ty::Real, ArOp::Mul) => format!("{a} * {b}"),
                    (Ty::Real, _) => panic!("REAL {op:?} is not supported"),
                    (_, ArOp::Add) => format!("{a}.wrapping_add({b})"),
                    (_, ArOp::Sub) => format!("{a}.wrapping_sub({b})"),
                    (_, ArOp::Mul) => format!("{a}.wrapping_mul({b})"),
                    (_, ArOp::Div) => format!("{{ let a = {a}; let b = {b}; div_chk(m, a, b, false) }}"),
                    (_, ArOp::Mod) => format!("{{ let a = {a}; let b = {b}; div_chk(m, a, b, true) }}"),
                };
                store(*ty, *dst, &v)
            }
            Stmt::Ton { inst, input, pt_us, q } => format!(
                "{{ let v = {}; let q = ton(m, {inst}, v, {pt_us}); coil(m, {}, {}, q); }}",
                bexpr(input),
                q.addr(),
                q.bit
            ),
            Stmt::Ctu { inst, cu, r, pv, q } => format!(
                "{{ let cu = {}; let r = {}; let q = ctu(m, {inst}, cu, r, {pv}); coil(m, {}, {}, q); }}",
                bexpr(cu),
                bexpr(r),
                q.addr(),
                q.bit
            ),
        };
        self.line(&line);
    }
}
