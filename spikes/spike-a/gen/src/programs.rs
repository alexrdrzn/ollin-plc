//! The four Spike A programs (see `docs/spikes/spike-a-wasm-esp32s3.md` §4).
//!
//! M area allocation (byte offsets inside M):
//!
//! | Bytes      | Use                                  |
//! |------------|--------------------------------------|
//! | 0–124      | P1 coils (1000 bits)                 |
//! | 256–511    | INT variables (128 × MW)             |
//! | 512–767    | DINT variables (64 × MD)             |
//! | 768–1023   | REAL variables (64 × MD)             |
//! | 1024–1087  | Comparison results (512 bits)        |
//! | 1200–1215  | TON Q outputs                        |
//! | 1216–1231  | CTU Q outputs                        |
//! | 1300–1339  | P4 coils (320 bits)                  |

use crate::ir::*;
use crate::layout::{CTU_SIZE, STATIC, TON_SIZE};

const SEED: u64 = 0x0011_1A2B_5EED_0003;

const P1_COILS: u32 = 0;
const INT_VARS: (u32, u32) = (256, 128);
const DINT_VARS: (u32, u32) = (512, 64);
const REAL_VARS: (u32, u32) = (768, 64);
const CMP_COILS: u32 = 1024 * 8;
const CMP_COILS_LEN: u32 = 512;
const TON_Q: u32 = 1200 * 8;
const CTU_Q: u32 = 1216 * 8;
const P4_COILS: u32 = 1300 * 8;

const TON_BASE: u32 = STATIC;
const CTU_BASE: u32 = STATIC + 100 * TON_SIZE;
const DI_TON_BASE: u32 = CTU_BASE + 100 * CTU_SIZE;

/// Deterministic xorshift64* generator, so that every build emits the same programs.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `0..n`.
    pub fn below(&mut self, n: u32) -> u32 {
        (((self.next_u64() >> 32) * n as u64) >> 32) as u32
    }

    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + self.below((hi - lo) as u32) as i32
    }

    /// True with probability `pct` percent.
    pub fn chance(&mut self, pct: u32) -> bool {
        self.below(100) < pct
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u32) as usize]
    }
}

pub fn all() -> Vec<Program> {
    vec![p1(), p2(), p3(), p4()]
}

/// P1: 1000 rungs of AND/OR contacts driving coils in M; the last four copy
/// I0.0–I0.3 to Q0.0–Q0.3 so the LEDs follow the push buttons.
pub fn p1() -> Program {
    let mut rng = Rng::new(SEED ^ 1);
    let mut pool: Vec<Bit> = (0..16)
        .map(|i| Bit::new(Area::I, i / 8, (i % 8) as u8))
        .collect();
    pool.extend((0..996).map(|i| Bit::m(P1_COILS + i)));
    let mut body = bool_rungs(&mut rng, 996, P1_COILS, &pool);
    for k in 0..4 {
        body.push(Stmt::Coil(
            Bit::new(Area::Q, 0, k),
            BExpr::Bit(Bit::new(Area::I, 0, k)),
        ));
    }
    Program {
        id: "p1",
        description: "1000 rungs AND/OR -> coils in M",
        init: vec![],
        body,
    }
}

/// P2: 500 INT/DINT/REAL operations and comparisons on MW and MD.
pub fn p2() -> Program {
    let mut rng = Rng::new(SEED ^ 2);
    Program {
        id: "p2",
        description: "500 INT/DINT/REAL operations on MW/MD",
        init: arith_init(&mut rng),
        body: arith(&mut rng, 500),
    }
}

/// P3: 100 TON + 100 CTU instances.
pub fn p3() -> Program {
    Program {
        id: "p3",
        description: "100 TON + 100 CTU",
        init: vec![],
        body: timers(100, 100),
    }
}

/// P4: "typical machine": ~500 statements mixing P1–P3, with real I/O.
/// Q0.k turns on after I0.k has been held for 500 ms.
pub fn p4() -> Program {
    let mut rng = Rng::new(SEED ^ 4);
    let mut body = timers(40, 40);

    let mut pool: Vec<Bit> = (0..4).map(|i| Bit::new(Area::I, 0, i)).collect();
    pool.extend((0..40).map(|i| Bit::m(TON_Q + i)));
    pool.extend((0..40).map(|i| Bit::m(CTU_Q + i)));
    pool.extend((0..64).map(|i| Bit::m(CMP_COILS + i)));
    pool.extend((0..300).map(|i| Bit::m(P4_COILS + i)));

    let init = arith_init(&mut rng);
    let arith_part = arith(&mut rng, 100);
    let bool_part = bool_rungs(&mut rng, 300, P4_COILS, &pool);
    // Interleave arithmetic and logic as a real program would.
    let mut a = arith_part.into_iter();
    for (n, rung) in bool_part.into_iter().enumerate() {
        body.push(rung);
        if n % 3 == 0 {
            body.extend(a.next());
        }
    }
    body.extend(a);

    for k in 0..4u8 {
        body.push(Stmt::Ton {
            inst: DI_TON_BASE + k as u32 * TON_SIZE,
            input: BExpr::Bit(Bit::new(Area::I, 0, k)),
            pt_us: 500_000,
            q: Bit::new(Area::Q, 0, k),
        });
    }
    Program {
        id: "p4",
        description: "typical machine: ~500 statements mixing P1-P3 + real DI/DO",
        init,
        body,
    }
}

fn contact(rng: &mut Rng, pool: &[Bit]) -> BExpr {
    let c = BExpr::Bit(rng.pick(pool));
    if rng.chance(30) {
        BExpr::Not(Box::new(c))
    } else {
        c
    }
}

/// `n` random rungs writing consecutive coils starting at bit `first_coil` of M.
fn bool_rungs(rng: &mut Rng, n: u32, first_coil: u32, pool: &[Bit]) -> Vec<Stmt> {
    (0..n)
        .map(|i| {
            let coil = Bit::m(first_coil + i);
            let expr = match rng.below(4) {
                // A AND B [AND C [AND D]]
                0 | 1 => BExpr::And((0..2 + rng.below(3)).map(|_| contact(rng, pool)).collect()),
                // (A AND B) OR (C AND D)
                2 => BExpr::Or(
                    (0..2)
                        .map(|_| BExpr::And((0..2).map(|_| contact(rng, pool)).collect()))
                        .collect(),
                ),
                // Seal-in: (start OR self) AND NOT stop
                _ => BExpr::And(vec![
                    BExpr::Or(vec![contact(rng, pool), BExpr::Bit(coil)]),
                    BExpr::Not(Box::new(BExpr::Bit(rng.pick(pool)))),
                ]),
            };
            Stmt::Coil(coil, expr)
        })
        .collect()
}

fn var(rng: &mut Rng, ty: Ty) -> u32 {
    let (base, count) = match ty {
        Ty::Int => INT_VARS,
        Ty::Dint => DINT_VARS,
        Ty::Real => REAL_VARS,
    };
    let size = if ty == Ty::Int { 2 } else { 4 };
    base + rng.below(count) * size
}

fn int_operand(rng: &mut Rng, ty: Ty) -> Operand {
    match rng.below(20) {
        0 => Operand::Cycle,
        1..=4 => Operand::Int(match ty {
            Ty::Int => rng.range(-300, 300),
            _ => rng.range(-50_000, 50_000),
        }),
        _ => Operand::Var(var(rng, ty)),
    }
}

fn real_operand(rng: &mut Rng) -> Operand {
    if rng.chance(15) {
        Operand::Real(rng.range(-256, 256) as f32 / 16.0)
    } else {
        Operand::Var(var(rng, Ty::Real))
    }
}

fn operand(rng: &mut Rng, ty: Ty) -> Operand {
    if ty == Ty::Real {
        real_operand(rng)
    } else {
        int_operand(rng, ty)
    }
}

/// Cold-start values for every INT, DINT and REAL variable.
fn arith_init(rng: &mut Rng) -> Vec<Stmt> {
    let mut init = Vec::new();
    for i in 0..INT_VARS.1 {
        let value = Operand::Int(rng.range(-1000, 1000));
        init.push(Stmt::Set {
            ty: Ty::Int,
            dst: INT_VARS.0 + 2 * i,
            value,
        });
    }
    for i in 0..DINT_VARS.1 {
        let value = Operand::Int(rng.range(-100_000, 100_000));
        init.push(Stmt::Set {
            ty: Ty::Dint,
            dst: DINT_VARS.0 + 4 * i,
            value,
        });
    }
    for i in 0..REAL_VARS.1 {
        let value = Operand::Real(rng.range(-1600, 1600) as f32 / 16.0);
        init.push(Stmt::Set {
            ty: Ty::Real,
            dst: REAL_VARS.0 + 4 * i,
            value,
        });
    }
    init
}

/// `n` random arithmetic statements and comparisons.
fn arith(rng: &mut Rng, n: u32) -> Vec<Stmt> {
    const COEF: [f32; 8] = [-0.5, -0.375, -0.25, -0.125, 0.125, 0.25, 0.375, 0.5];
    let mut cmp_coil = 0;
    (0..n)
        .map(|_| match rng.below(100) {
            0..=54 => {
                let ty = if rng.chance(55) { Ty::Int } else { Ty::Dint };
                let op = match rng.below(10) {
                    0 => ArOp::Div,
                    1 => ArOp::Mod,
                    2..=4 => ArOp::Mul,
                    5..=7 => ArOp::Add,
                    _ => ArOp::Sub,
                };
                let b = if matches!(op, ArOp::Div | ArOp::Mod) && rng.chance(70) {
                    // Most real divisions are by a non-zero scale factor.
                    let d = rng.range(1, 100);
                    Operand::Int(if rng.chance(50) { d } else { -d })
                } else {
                    operand(rng, ty)
                };
                Stmt::Arith {
                    ty,
                    dst: var(rng, ty),
                    op,
                    a: operand(rng, ty),
                    b,
                }
            }
            55..=74 => Stmt::RealLin {
                dst: var(rng, Ty::Real),
                a: real_operand(rng),
                ca: rng.pick(&COEF),
                b: real_operand(rng),
                cb: rng.pick(&COEF),
                k: rng.range(-64, 64) as f32 / 8.0,
            },
            _ => {
                let ty = rng.pick(&[Ty::Int, Ty::Dint, Ty::Real]);
                let op = rng.pick(&[
                    CmpOp::Eq,
                    CmpOp::Ne,
                    CmpOp::Gt,
                    CmpOp::Ge,
                    CmpOp::Lt,
                    CmpOp::Le,
                ]);
                let coil = Bit::m(CMP_COILS + cmp_coil % CMP_COILS_LEN);
                cmp_coil += 1;
                Stmt::Coil(
                    coil,
                    BExpr::Cmp(ty, op, Operand::Var(var(rng, ty)), operand(rng, ty)),
                )
            }
        })
        .collect()
}

/// `n_ton` TON and `n_ctu` CTU instances. The first half of the TONs are
/// self-resetting oscillators; the second half follow the first half (or a
/// push button). Each CTU counts pulses of a TON and resets itself on reaching PV.
fn timers(n_ton: u32, n_ctu: u32) -> Vec<Stmt> {
    let half = n_ton / 2;
    let mut body = Vec::new();
    for i in 0..n_ton {
        let q = Bit::m(TON_Q + i);
        let (input, pt_ms) = if i < half {
            (BExpr::Not(Box::new(BExpr::Bit(q))), 10 + i * 7)
        } else {
            let input = BExpr::Or(vec![
                BExpr::Bit(Bit::m(TON_Q + i - half)),
                BExpr::Bit(Bit::new(Area::I, 0, (i % 4) as u8)),
            ]);
            (input, 5 * (i % 10 + 1))
        };
        body.push(Stmt::Ton {
            inst: TON_BASE + i * TON_SIZE,
            input,
            pt_us: pt_ms * 1000,
            q,
        });
    }
    for j in 0..n_ctu {
        let q = Bit::m(CTU_Q + j);
        body.push(Stmt::Ctu {
            inst: CTU_BASE + j * CTU_SIZE,
            cu: BExpr::Bit(Bit::m(TON_Q + j % n_ton)),
            r: BExpr::Bit(q),
            pv: 2 + (j % 7) as i16,
            q,
        });
    }
    body
}
