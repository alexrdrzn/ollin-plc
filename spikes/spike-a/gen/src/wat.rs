//! WAT backend: emits a module as the Ollin compiler would under ABI 0003.
//!
//! I, Q and M accesses wider than a byte are big-endian (D07), so they are
//! emitted as byte loads/stores plus shifts. With [`Endian::Little`] the native
//! WASM loads/stores are used instead (variant WL).

use std::fmt::Write;

use crate::ir::*;
use crate::layout::*;
use crate::Endian;

/// Maximum statements per generated function (see `Emitter::module`).
pub const STMTS_PER_FUNC: usize = 50;

pub fn emit(p: &Program, endian: Endian) -> String {
    let mut e = Emitter {
        out: String::new(),
        endian,
    };
    e.module(p);
    e.out
}

struct Emitter {
    out: String,
    endian: Endian,
}

fn c(v: impl std::fmt::Display) -> String {
    format!("(i32.const {v})")
}

impl Emitter {
    fn line(&mut self, s: &str) {
        self.out.push_str("    ");
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn module(&mut self, p: &Program) {
        let _ = writeln!(
            self.out,
            ";; Spike A {}: {} ({:?} endian I/Q/M)",
            p.id, p.description, self.endian
        );
        self.out.push_str("(module\n");
        self.out.push_str("  (memory (export \"memory\") 1)\n");
        let _ = writeln!(
            self.out,
            "  (data (i32.const {HEADER}) \"{}\\{:02x}\\{:02x}\")",
            std::str::from_utf8(MAGIC).unwrap(),
            ABI_VERSION[0],
            ABI_VERSION[1]
        );
        if p.uses_fbs() {
            self.out.push_str(FB_FUNCS);
        }

        self.out
            .push_str("  (func (export \"ollin_init\") (param $mode i32) (result i32)\n");
        self.out
            .push_str("    (local $t i32) (local $a i32) (local $b i32)\n");
        let _ = writeln!(
            self.out,
            "    (memory.fill (i32.const {SYS}) (i32.const 0) (i32.const {}))",
            MEM_SIZE as u32 - SYS
        );
        for s in &p.init {
            self.stmt(s);
        }
        self.out.push_str("    (i32.const 0))\n");

        // The body is split into functions of at most STMTS_PER_FUNC statements,
        // as a compiler emitting one function per POU (or per network) would.
        // One huge function would make wasmi allocate its whole translated code
        // as a single contiguous block (~96 KB for P4), which does not fit in the
        // internal RAM of a board without PSRAM.
        let parts: Vec<&[Stmt]> = p.body.chunks(STMTS_PER_FUNC).collect();
        for (k, part) in parts.iter().enumerate() {
            let _ = writeln!(self.out, "  (func $part{k}");
            self.out
                .push_str("    (local $t i32) (local $a i32) (local $b i32)\n");
            for s in *part {
                self.stmt(s);
            }
            self.out.push_str("  )\n");
        }
        self.out
            .push_str("  (func (export \"ollin_run_task\") (param $task i32) (result i32)\n");
        for k in 0..parts.len() {
            let _ = writeln!(self.out, "    (call $part{k})");
        }
        self.out.push_str("    (i32.const 0))\n");
        self.out.push_str(")\n");
    }

    // ---- loads -------------------------------------------------------------

    fn load_be(&self, addr: u32, bytes: u32) -> String {
        let mut e = format!("(i32.load8_u {})", c(addr));
        for k in 1..bytes {
            e = format!(
                "(i32.or (i32.shl {e} (i32.const 8)) (i32.load8_u {}))",
                c(addr + k)
            );
        }
        e
    }

    fn operand(&self, ty: Ty, o: Operand) -> String {
        match (ty, o) {
            (Ty::Int, Operand::Var(n)) => match self.endian {
                Endian::Big => format!(
                    "(i32.shr_s (i32.shl {} (i32.const 16)) (i32.const 16))",
                    self.load_be(M + n, 2)
                ),
                Endian::Little => format!("(i32.load16_s {})", c(M + n)),
            },
            (Ty::Dint, Operand::Var(n)) => match self.endian {
                Endian::Big => self.load_be(M + n, 4),
                Endian::Little => format!("(i32.load {})", c(M + n)),
            },
            (Ty::Real, Operand::Var(n)) => match self.endian {
                Endian::Big => format!("(f32.reinterpret_i32 {})", self.load_be(M + n, 4)),
                Endian::Little => format!("(f32.load {})", c(M + n)),
            },
            (Ty::Int | Ty::Dint, Operand::Int(v)) => c(v),
            (Ty::Real, Operand::Real(v)) => format!("(f32.const {})", f32_lit(v)),
            (Ty::Int, Operand::Cycle) => format!("(i32.load16_s {})", c(SYS_CYCLE_COUNT)),
            (Ty::Dint, Operand::Cycle) => format!("(i32.load {})", c(SYS_CYCLE_COUNT)),
            (ty, o) => panic!("operand {o:?} is not valid for {ty:?}"),
        }
    }

    fn bexpr(&self, e: &BExpr) -> String {
        match e {
            BExpr::Bit(b) => {
                let load = format!("(i32.load8_u {})", c(b.addr()));
                if b.bit == 0 {
                    format!("(i32.and {load} (i32.const 1))")
                } else {
                    format!(
                        "(i32.and (i32.shr_u {load} (i32.const {})) (i32.const 1))",
                        b.bit
                    )
                }
            }
            BExpr::Not(x) => format!("(i32.eqz {})", self.bexpr(x)),
            BExpr::And(xs) => self.fold("i32.and", xs),
            BExpr::Or(xs) => self.fold("i32.or", xs),
            BExpr::Cmp(ty, op, a, b) => {
                let (pfx, sfx) = if *ty == Ty::Real {
                    ("f32", "")
                } else {
                    ("i32", "_s")
                };
                let name = match op {
                    CmpOp::Eq => "eq".to_string(),
                    CmpOp::Ne => "ne".to_string(),
                    CmpOp::Gt => format!("gt{sfx}"),
                    CmpOp::Ge => format!("ge{sfx}"),
                    CmpOp::Lt => format!("lt{sfx}"),
                    CmpOp::Le => format!("le{sfx}"),
                };
                format!(
                    "({pfx}.{name} {} {})",
                    self.operand(*ty, *a),
                    self.operand(*ty, *b)
                )
            }
        }
    }

    fn fold(&self, op: &str, xs: &[BExpr]) -> String {
        let mut it = xs.iter();
        let mut e = self.bexpr(it.next().expect("empty AND/OR"));
        for x in it {
            e = format!("({op} {e} {})", self.bexpr(x));
        }
        e
    }

    // ---- stores ------------------------------------------------------------

    /// Writes the 0/1 value of `value` to `bit`.
    fn coil(&mut self, bit: Bit, value: &str) {
        let a = bit.addr();
        let mask = !(1u8 << bit.bit);
        let shifted = if bit.bit == 0 {
            value.to_string()
        } else {
            format!("(i32.shl {value} (i32.const {}))", bit.bit)
        };
        self.line(&format!(
            "(i32.store8 {} (i32.or (i32.and (i32.load8_u {}) (i32.const {mask})) {shifted}))",
            c(a),
            c(a)
        ));
    }

    /// Stores the i32 in `$t` as INT or DINT/REAL bits at `M + n`.
    fn store_t(&mut self, ty: Ty, n: u32) {
        let a = M + n;
        match (self.endian, ty) {
            (Endian::Little, Ty::Int) => {
                self.line(&format!("(i32.store16 {} (local.get $t))", c(a)))
            }
            (Endian::Little, _) => self.line(&format!("(i32.store {} (local.get $t))", c(a))),
            (Endian::Big, ty) => {
                let bytes = if ty == Ty::Int { 2 } else { 4 };
                for k in 0..bytes {
                    let shift = 8 * (bytes - 1 - k);
                    let v = if shift == 0 {
                        "(local.get $t)".to_string()
                    } else {
                        format!("(i32.shr_u (local.get $t) (i32.const {shift}))")
                    };
                    self.line(&format!("(i32.store8 {} {v})", c(a + k)));
                }
            }
        }
    }

    fn set_t(&mut self, ty: Ty, value: String) {
        if ty == Ty::Real {
            self.line(&format!("(local.set $t (i32.reinterpret_f32 {value}))"));
        } else {
            self.line(&format!("(local.set $t {value})"));
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Coil(bit, e) => {
                let v = self.bexpr(e);
                self.coil(*bit, &v);
            }
            Stmt::Set { ty, dst, value } => {
                let v = self.operand(*ty, *value);
                self.set_t(*ty, v);
                self.store_t(*ty, *dst);
            }
            Stmt::RealLin {
                dst,
                a,
                ca,
                b,
                cb,
                k,
            } => {
                let v = format!(
                    "(f32.add (f32.add (f32.mul {} (f32.const {})) (f32.mul {} (f32.const {}))) (f32.const {}))",
                    self.operand(Ty::Real, *a),
                    f32_lit(*ca),
                    self.operand(Ty::Real, *b),
                    f32_lit(*cb),
                    f32_lit(*k)
                );
                self.set_t(Ty::Real, v);
                self.store_t(Ty::Real, *dst);
            }
            Stmt::Arith { ty, dst, op, a, b } => {
                let (a, b) = (self.operand(*ty, *a), self.operand(*ty, *b));
                match (ty, op) {
                    (Ty::Real, ArOp::Add | ArOp::Sub | ArOp::Mul) => {
                        let name = match op {
                            ArOp::Add => "add",
                            ArOp::Sub => "sub",
                            _ => "mul",
                        };
                        self.set_t(Ty::Real, format!("(f32.{name} {a} {b})"));
                    }
                    (Ty::Real, _) => panic!("REAL {op:?} is not supported"),
                    (_, ArOp::Add) => self.set_t(*ty, format!("(i32.add {a} {b})")),
                    (_, ArOp::Sub) => self.set_t(*ty, format!("(i32.sub {a} {b})")),
                    (_, ArOp::Mul) => self.set_t(*ty, format!("(i32.mul {a} {b})")),
                    (_, ArOp::Div | ArOp::Mod) => {
                        // ABI 0003 §6: x / 0 = 0 plus a diagnostic, never a trap.
                        // x / -1 is computed as a negation, because i32.div_s traps
                        // on MIN / -1.
                        let (neg, wop) = if *op == ArOp::Div {
                            ("(i32.sub (i32.const 0) (local.get $a))", "i32.div_s")
                        } else {
                            ("(i32.const 0)", "i32.rem_s")
                        };
                        self.line(&format!("(local.set $a {a})"));
                        self.line(&format!("(local.set $b {b})"));
                        self.line(&format!(
                            "(if (i32.eqz (local.get $b)) (then (local.set $t (i32.const 0)) \
                             (i32.store {cnt} (i32.add (i32.load {cnt}) (i32.const 1))) \
                             (i32.store {last} (i32.const {DIAG_DIV_ZERO}))) \
                             (else (if (i32.eq (local.get $b) (i32.const -1)) (then (local.set $t {neg})) \
                             (else (local.set $t ({wop} (local.get $a) (local.get $b)))))))",
                            cnt = c(SYS_DIAG_COUNT),
                            last = c(SYS_LAST_DIAG),
                        ));
                    }
                }
                self.store_t(*ty, *dst);
            }
            Stmt::Ton {
                inst,
                input,
                pt_us,
                q,
            } => {
                let v = format!("(call $ton {} {} {})", c(inst), self.bexpr(input), c(pt_us));
                self.coil(*q, &v);
            }
            Stmt::Ctu { inst, cu, r, pv, q } => {
                let v = format!(
                    "(call $ctu {} {} {} {})",
                    c(inst),
                    self.bexpr(cu),
                    self.bexpr(r),
                    c(pv)
                );
                self.coil(*q, &v);
            }
        }
    }
}

/// TON and CTU as the standard library would provide them. Instance data in
/// STATIC is little-endian (layout in `layout::TON_SIZE` / `CTU_SIZE`).
const FB_FUNCS: &str = concat!(
    "  (func $ton (param $p i32) (param $in i32) (param $pt i32) (result i32)\n",
    "    (local $et i64)\n",
    "    (i32.store8 offset=0 (local.get $p) (local.get $in))\n",
    "    (i32.store offset=4 (local.get $p) (local.get $pt))\n",
    "    (if (local.get $in)\n",
    "      (then\n",
    "        (if (i32.eqz (i32.load8_u offset=2 (local.get $p)))\n",
    "          (then\n",
    "            (i32.store8 offset=2 (local.get $p) (i32.const 1))\n",
    "            (i64.store offset=16 (local.get $p) (i64.load (i32.const 64)))))\n",
    "        (local.set $et (i64.sub (i64.load (i32.const 64)) (i64.load offset=16 (local.get $p))))\n",
    "        (if (i64.ge_u (local.get $et) (i64.extend_i32_u (local.get $pt)))\n",
    "          (then (local.set $et (i64.extend_i32_u (local.get $pt)))))\n",
    "        (i32.store offset=8 (local.get $p) (i32.wrap_i64 (local.get $et)))\n",
    "        (i32.store8 offset=1 (local.get $p)\n",
    "          (i64.ge_u (local.get $et) (i64.extend_i32_u (local.get $pt)))))\n",
    "      (else\n",
    "        (i32.store8 offset=2 (local.get $p) (i32.const 0))\n",
    "        (i32.store offset=8 (local.get $p) (i32.const 0))\n",
    "        (i32.store8 offset=1 (local.get $p) (i32.const 0))))\n",
    "    (i32.load8_u offset=1 (local.get $p)))\n",
    "  (func $ctu (param $p i32) (param $cu i32) (param $r i32) (param $pv i32) (result i32)\n",
    "    (local $cv i32) (local $q i32)\n",
    "    (local.set $cv (i32.load16_s offset=6 (local.get $p)))\n",
    "    (if (local.get $r)\n",
    "      (then (local.set $cv (i32.const 0)))\n",
    "      (else\n",
    "        (if (i32.and (local.get $cu) (i32.eqz (i32.load8_u offset=1 (local.get $p))))\n",
    "          (then\n",
    "            (if (i32.lt_s (local.get $cv) (i32.const 32767))\n",
    "              (then (local.set $cv (i32.add (local.get $cv) (i32.const 1)))))))))\n",
    "    (i32.store8 offset=0 (local.get $p) (local.get $cu))\n",
    "    (i32.store8 offset=1 (local.get $p) (local.get $cu))\n",
    "    (i32.store8 offset=3 (local.get $p) (local.get $r))\n",
    "    (i32.store16 offset=4 (local.get $p) (local.get $pv))\n",
    "    (i32.store16 offset=6 (local.get $p) (local.get $cv))\n",
    "    (local.set $q (i32.ge_s (local.get $cv) (local.get $pv)))\n",
    "    (i32.store8 offset=2 (local.get $p) (local.get $q))\n",
    "    (local.get $q))\n",
);

#[cfg(test)]
mod tests {
    #[test]
    fn sys_now_offset_matches_fb_funcs() {
        // FB_FUNCS hard-codes the SYS `now_us` offset.
        assert_eq!(crate::layout::SYS_NOW_US, 64);
    }
}
