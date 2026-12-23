//! The x87 FPU. The registers are doubles in `Cpu::st` (the game never needs the 64 bits of the
//! mantissa: it sets 53 or 24 bits); in a function they are Cranelift variables by their place
//! relative to `Lifter::base` (`flow.rs`), read from the `Cpu` when first needed and written back
//! where others look at them. Things that are rare or need libm (transcendental functions, 80-bit
//! memory operands) go to `rt_x87`.
//!
//! Direct3D sets 24 bits, to nearest, and Black & White runs under that nearly always: what the
//! FPU computes there from floats is what SSE's float instructions compute, but for its wider
//! exponent. So a function is lifted twice where the control word matters (`Lifter::general`):
//! - near: the control word is that one (tested once, `Lifter::near`), registers with a float's
//!   value are floats and results are made with float instructions; a result the FPU would hold but
//!   a float cannot (too small, too large) continues in the other one, at the same instruction
//!   (`Lifter::deopt`). Only a sum beyond the largest float is not looked for (infinite here).
//! - general: any control word, all registers doubles; 53 or 64 bits to nearest are the double
//!   operations, everything else `rt_fpu_round`.
//!
//! The exact integer of a fild qword (`Cpu::st_int`) stays in memory and does not move with fxch
//! or fld st(i): a fistp qword finds it only in the register fild loaded it into (it checks the
//! double's bits, so a moved value gives the rounded one: integers beyond 2^53).

use super::flow::{CC, Known, NO_TOP, Step};
use super::{Lifter, ty};
use crate::rt::{Cpu, FpuOp, X87};
use cranelift_codegen::ir::{BlockArg, InstBuilder, MemFlagsData, Value, condcodes::FloatCC, condcodes::IntCC, types::*};
use iced_x86::{Instruction, MemorySize, Mnemonic, OpKind, Register};
use std::mem::offset_of;

const C0: i64 = 0x100;
const C2: i64 = 0x400;
const C3: i64 = 0x4000;

pub fn is_x87(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Fld | Fst
            | Fstp
            | Fild
            | Fist
            | Fistp
            | Fisttp
            | Fxch
            | Fadd
            | Faddp
            | Fiadd
            | Fsub
            | Fsubp
            | Fisub
            | Fsubr
            | Fsubrp
            | Fisubr
            | Fmul
            | Fmulp
            | Fimul
            | Fdiv
            | Fdivp
            | Fidiv
            | Fdivr
            | Fdivrp
            | Fidivr
            | Fchs
            | Fabs
            | Fsqrt
            | Frndint
            | Fld1
            | Fldz
            | Fldpi
            | Fldl2e
            | Fldl2t
            | Fldlg2
            | Fldln2
            | Fcom
            | Fcomp
            | Fcompp
            | Fucom
            | Fucomp
            | Fucompp
            | Ficom
            | Ficomp
            | Ftst
            | Fcomi
            | Fcomip
            | Fucomi
            | Fucomip
            | Fnstsw
            | Fnstcw
            | Fldcw
            | Fnclex
            | Fninit
            | Ffree
            | Fincstp
            | Fdecstp
            | Fnop
            | Fxam
            | Fsin
            | Fcos
            | Fsincos
            | Fptan
            | Fpatan
            | F2xm1
            | Fyl2x
            | Fyl2xp1
            | Fscale
            | Fprem
            | Fprem1
            | Fxtract
            | Fnstenv
            | Fldenv
            | Fnsave
            | Frstor
    )
}

/// Why an x87 instruction cannot be lifted, if it cannot (operand forms the game never uses).
pub fn unsupported(i: &Instruction) -> Option<String> {
    use MemorySize::*;
    if i.op_kind(0) == OpKind::Memory || i.op_kind(1) == OpKind::Memory {
        let ok = matches!(
            i.memory_size(),
            Float32 | Float64 | Float80 | Int16 | Int32 | Int64 | UInt16 | FpuEnv28 | FpuState108
        );
        if !ok {
            return Some(format!("{:?} {:?}", i.mnemonic(), i.memory_size()));
        }
    }
    None
}

/// Whether an x87 instruction is left to `rt_x87`.
pub fn is_helper(i: &Instruction) -> bool {
    use Mnemonic::*;
    match i.mnemonic() {
        Fld | Fstp => i.op0_kind() == OpKind::Memory && i.memory_size() == MemorySize::Float80,
        Fxam | Fsin | Fcos | Fsincos | Fptan | Fpatan | F2xm1 | Fyl2x | Fyl2xp1 | Fscale | Fprem | Fprem1
        | Fxtract | Fnstenv | Fldenv | Fnsave | Frstor => true,
        _ => false,
    }
}

/// The state after `rt_x87` (the registers and TOP in the `Cpu`).
pub fn after_helper(m: Mnemonic, k: Known) -> Known {
    use Mnemonic::*;
    let d = match m {
        Fld | Fsincos | Fptan | Fxtract => k.d + 7,
        Fstp | Fpatan | Fyl2x | Fyl2xp1 => k.d + 1,
        _ => k.d,
    } & 7;
    // what it may have computed is a double; the others are what they were
    let changed = match m {
        Fxam | Fnstenv => 0,
        Fldenv | Fnsave | Frstor => 0xff,
        _ => 1 << k.place(7) | 1 << k.d | 1 << k.place(1),
    };
    let f = k.f & !changed;
    Known { d, mt: d, ok: 0, st: 0, f, near: false, ..k }
}

/// An x87 register's value: a float where it is one's (never in the general code), or a double.
#[derive(Clone, Copy)]
pub enum V {
    S(Value),
    D(Value),
}

/// A condition on how a and b compare: true if a > b, a < b, a == b, unordered.
pub type Truth = [bool; 4];

impl Lifter<'_, '_> {
    // ---- the register stack --------------------------------------------------------------
    /// TOP as (base + place) & 7 (I32).
    fn physical(&mut self, place: u8) -> Value {
        let b = self.b.use_var(self.base);
        let t = if place == 0 { b } else { self.b.ins().iadd_imm_s(b, place as i64) };
        self.b.ins().band_imm_u(t, 7)
    }
    /// Host pointer to a place's physical register, as a byte offset into the 8-entry arrays.
    fn slot(&mut self, place: u8) -> Value {
        let t = self.physical(place);
        let t = self.b.ins().uextend(I64, t);
        let t = self.b.ins().ishl_imm_u(t, 3);
        self.b.ins().iadd(self.cpu, t)
    }
    /// A place's value as a double (its variable is valid).
    fn place_double(&mut self, p: u8) -> Value {
        if self.k.f & 1 << p != 0 {
            let v = self.b.use_var(self.stf[p as usize]);
            self.b.ins().fpromote(F64, v)
        } else {
            self.b.use_var(self.std[p as usize])
        }
    }
    /// The registers of `set` written to the `Cpu`.
    pub(super) fn store_places(&mut self, set: u8) {
        for p in (0..8).filter(|p| set & 1 << p != 0) {
            let v = self.place_double(p);
            let at = self.slot(p);
            self.b.ins().store(self.slots, v, at, offset_of!(Cpu, st) as i32);
        }
        self.k.st &= !set;
    }
    /// The `Cpu`'s TOP made to stand for a place.
    pub(super) fn store_top(&mut self, place: u8) {
        if self.k.mt != place {
            let t = self.physical(place);
            self.b.ins().store(self.regs, t, self.cpu, offset_of!(Cpu, top) as i32);
            self.k.mt = place;
        }
    }
    /// TOP read anew: `place` is ST(0).
    pub(super) fn load_top(&mut self, place: u8) {
        let t = self.b.ins().load(I32, self.regs, self.cpu, offset_of!(Cpu, top) as i32);
        let t = if place == 0 { t } else { self.b.ins().iadd_imm_s(t, -(place as i64)) };
        self.b.def_var(self.base, t);
    }
    /// The base moved so that ST(0) is the place `d`.
    pub(super) fn rebase(&mut self, d: u8) {
        self.store_places(self.k.st);
        self.store_top(self.k.d);
        let by = (d + 8 - self.k.d) & 7;
        let b = self.b.use_var(self.base);
        let b = self.b.ins().iadd_imm_s(b, -(by as i64));
        self.b.def_var(self.base, b);
        self.k = Known { d, mt: d, ok: 0, st: 0, f: self.k.f.rotate_left(by as u32), ..self.k };
    }
    /// Whether a double is a float's value (or NaN), and that float.
    pub(super) fn as_single(&mut self, v: Value) -> (Value, Value) {
        let f = self.b.ins().fdemote(F32, v);
        let back = self.b.ins().fpromote(F64, f);
        (self.b.ins().fcmp(FloatCC::UnorderedOrEqual, back, v), f)
    }
    /// A place read from the `Cpu` into its variable as a double.
    pub(super) fn load_place(&mut self, p: u8) -> Value {
        let at = self.slot(p);
        let v = self.b.ins().load(F64, self.slots, at, offset_of!(Cpu, st) as i32);
        self.b.def_var(self.std[p as usize], v);
        self.k.ok |= 1 << p;
        self.k.f &= !(1 << p);
        v
    }
    /// A place holding a double's variable now holds the float's, if it is a float's value; else on
    /// at `fail` (made for the state with the double).
    pub(super) fn to_single(&mut self, p: u8, fail: cranelift_codegen::ir::Block) -> Value {
        let v = self.b.use_var(self.std[p as usize]);
        let (is, f) = self.as_single(v);
        let on = self.b.create_block();
        self.b.ins().brif(is, on, &[], fail, &[]);
        self.b.switch_to_block(on);
        self.b.def_var(self.stf[p as usize], f);
        self.k.f |= 1 << p;
        f
    }

    /// ST(k). An instruction reads all it needs before it changes anything: the reading may leave
    /// for the general code (`deopt`).
    fn st(&mut self, k: u32) -> V {
        let p = self.k.place(k);
        let single = self.k.f & 1 << p != 0;
        if self.k.ok & 1 << p == 0 {
            let v = self.load_place(p);
            if !single {
                return V::D(v);
            }
            let fail = self.deopt();
            return V::S(self.to_single(p, fail));
        }
        if single { V::S(self.b.use_var(self.stf[p as usize])) } else { V::D(self.b.use_var(self.std[p as usize])) }
    }
    fn set_st(&mut self, k: u32, v: V) {
        let p = self.k.place(k);
        let bit = 1 << p;
        match v {
            V::S(v) if !self.general => {
                self.b.def_var(self.stf[p as usize], v);
                self.k.f |= bit;
            }
            v => {
                let v = self.double(v);
                self.b.def_var(self.std[p as usize], v);
                self.k.f &= !bit;
            }
        }
        self.k.ok |= bit;
        self.k.st |= bit;
    }
    fn double(&mut self, v: V) -> Value {
        match v {
            V::S(v) => self.b.ins().fpromote(F64, v),
            V::D(v) => v,
        }
    }
    fn fpush(&mut self, v: V) {
        self.k.d = (self.k.d + 7) & 7;
        self.set_st(0, v);
    }
    fn fpop(&mut self) {
        self.k.pop(self.keep_popped);
    }

    // ---- the control word ------------------------------------------------------------------
    /// The control word (I32).
    fn fcw(&mut self) -> Value {
        let cw = self.b.ins().load(I16, self.regs, self.cpu, offset_of!(Cpu, fcw) as i32);
        self.b.ins().uextend(I32, cw)
    }
    fn set_fcw(&mut self, cw: Value) {
        self.b.ins().store(self.regs, cw, self.cpu, offset_of!(Cpu, fcw) as i32);
        self.k.near = false;
    }
    /// 24 bits to nearest from here on, else on at `fail`.
    pub(super) fn test_near(&mut self, fail: cranelift_codegen::ir::Block) {
        let cw = self.fcw();
        let other = self.b.ins().band_imm_u(cw, 0xf00);
        let on = self.b.create_block();
        self.b.ins().brif(other, fail, &[], on, &[]);
        self.b.switch_to_block(on);
        self.k.near = true;
    }
    /// In the code for 24 bits to nearest: the control word is tested where it is not known, before
    /// the first instruction whose result depends on it.
    fn near(&mut self) {
        if !self.k.near {
            let fail = self.deopt();
            self.test_near(fail);
        }
    }
    /// To the general code, which does the current instruction (nothing of it done yet).
    fn deopt(&mut self) -> cranelift_codegen::ir::Block {
        self.edge_to(true, self.ip)
    }

    // ---- memory operands -------------------------------------------------------------------
    /// The memory operand (float or integer, by its size).
    fn fmem(&mut self, s: &Step) -> V {
        let a = self.addr(&s.i);
        match s.i.memory_size() {
            MemorySize::Float32 => V::S(self.load_t(a, F32)),
            MemorySize::Float64 => {
                let v = self.load_t(a, F64);
                // a constant that is a float's value
                if s.single.is_some() && !self.general { V::S(self.b.ins().fdemote(F32, v)) } else { V::D(v) }
            }
            MemorySize::Int16 => {
                let v = self.load(a, 2);
                let v = self.b.ins().sextend(I32, v);
                V::S(self.b.ins().fcvt_from_sint(F32, v))
            }
            MemorySize::Int32 => {
                let v = self.load(a, 4);
                V::D(self.b.ins().fcvt_from_sint(F64, v))
            }
            MemorySize::Int64 => {
                let v = self.load(a, 8);
                V::D(self.b.ins().fcvt_from_sint(F64, v))
            }
            s => panic!("x87 memory operand {s:?}"),
        }
    }

    fn load_t(&mut self, a: Value, t: cranelift_codegen::ir::Type) -> Value {
        let p = self.host(a);
        self.b.ins().load(t, self.guest, p, 0)
    }

    /// Run `rt_x87` with the FPU's state in the `Cpu`.
    fn x87_helper(&mut self, m: Mnemonic, op: X87, addr: Option<Value>) {
        self.store_places(self.k.st);
        self.store_top(self.k.d);
        self.store_cc();
        let op = self.iconst(I32, op as i64);
        let a = addr.unwrap_or_else(|| self.iconst(I32, 0));
        self.b.ins().call(self.refs.x87, &[self.cpu, op, a]);
        self.k = after_helper(m, self.k);
        self.load_top(self.k.d);
        self.load_cc();
    }
    pub(super) fn store_cc(&mut self) {
        if self.k.flags & CC as u8 != 0 {
            let sw = self.b.use_var(self.fsw);
            self.b.ins().store(self.regs, sw, self.cpu, offset_of!(Cpu, fsw) as i32);
            self.k.flags &= !(CC as u8);
        }
    }
    pub(super) fn load_cc(&mut self) {
        let sw = self.b.ins().load(I16, self.regs, self.cpu, offset_of!(Cpu, fsw) as i32);
        self.b.def_var(self.fsw, sw);
        self.status = None;
    }

    // ---- conversions -----------------------------------------------------------------------
    /// Round to an integer as the control word's rounding mode says.
    fn round_rc(&mut self, v: Value) -> Value {
        if !self.general {
            return self.b.ins().nearest(v);
        }
        let cw = self.fcw();
        let rc = self.b.ins().ushr_imm_u(cw, 10);
        let rc = self.b.ins().band_imm_u(rc, 3);
        let near = self.b.ins().nearest(v);
        let down = self.b.ins().floor(v);
        let up = self.b.ins().ceil(v);
        let trunc = self.b.ins().trunc(v);
        let (is1, is2, is3) = (
            self.b.ins().icmp_imm_u(IntCC::Equal, rc, 1),
            self.b.ins().icmp_imm_u(IntCC::Equal, rc, 2),
            self.b.ins().icmp_imm_u(IntCC::Equal, rc, 3),
        );
        let r = self.b.ins().select(is1, down, near);
        let r = self.b.ins().select(is2, up, r);
        self.b.ins().select(is3, trunc, r)
    }

    /// A register as a `size`-byte integer, rounded by the control word (`truncate` for fisttp);
    /// out of range or NaN gives the "integer indefinite" (the smallest integer).
    fn to_int(&mut self, v: V, size: u32, truncate: bool) -> Value {
        let v = match v {
            V::S(v) | V::D(v) => v,
        };
        let r = if truncate { self.b.ins().trunc(v) } else { self.round_rc(v) };
        // (NaN gives 0, beyond the range its end)
        let x = self.b.ins().fcvt_to_sint_sat(I64, r);
        let min = self.iconst(ty(size), (1u64 << (8 * size - 1)) as i64);
        let number = self.b.ins().fcmp(FloatCC::Ordered, v, v);
        if size == 8 {
            let below = self.b.ins().icmp_imm_s(IntCC::NotEqual, x, i64::MAX);
            let fits = self.b.ins().band(below, number);
            return self.b.ins().select(fits, x, min);
        }
        let n = self.b.ins().ireduce(ty(size), x);
        let back = self.b.ins().sextend(I64, n);
        let same = self.b.ins().icmp(IntCC::Equal, back, x);
        let fits = self.b.ins().band(same, number);
        self.b.ins().select(fits, n, min)
    }

    /// A call of the C runtime's `_ftol` (`flow::is_ftol`): ST(0) truncated to a 64-bit integer,
    /// popped; eax its lower half, edx the upper one of ST(0) rounded by the control word (as it
    /// leaves it: only the lower half is corrected), ecx rubbish.
    pub(super) fn ftol(&mut self) {
        let (V::S(v) | V::D(v)) = self.st(0);
        let edx = self.out & 0x400 != 0;
        if edx && !self.general {
            self.near();
        }
        let whole = |l: &mut Self, v: Value| {
            // beyond the range or NaN: the smallest integer, whose lower half is 0
            let x = l.b.ins().fcvt_to_sint_sat(I64, v);
            let min = l.iconst(I64, i64::MIN);
            let end = l.b.ins().icmp_imm_s(IntCC::Equal, x, i64::MAX);
            l.b.ins().select(end, min, x)
        };
        let x = whole(self, v);
        let lo = self.b.ins().ireduce(I32, x);
        self.set_reg(super::EAX, lo);
        if edx {
            let r = self.round_rc(v);
            let x = whole(self, r);
            let min = self.iconst(I64, i64::MIN);
            let nan = self.b.ins().fcmp(FloatCC::Unordered, v, v);
            let x = self.b.ins().select(nan, min, x);
            let hi = self.b.ins().ushr_imm_u(x, 32);
            let hi = self.b.ins().ireduce(I32, hi);
            self.set_reg(super::EDX, hi);
        }
        self.fpop();
    }

    // ---- arithmetic ------------------------------------------------------------------------
    /// x op y as the FPU rounds it.
    fn arith(&mut self, op: FpuOp, x: V, y: V) -> V {
        if self.general {
            let (x, y) = (self.double(x), self.double(y));
            return V::D(self.arith_general(op, x, y));
        }
        self.near();
        V::S(match (x, y) {
            (V::S(x), V::S(y)) => self.arith_floats(op, x, y),
            _ => {
                let (x, y) = (self.double(x), self.double(y));
                self.arith_near(op, x, y)
            }
        })
    }

    fn operation(&mut self, op: FpuOp, x: Value, y: Value) -> Value {
        match op {
            FpuOp::Add => self.b.ins().fadd(x, y),
            FpuOp::Sub => self.b.ins().fsub(x, y),
            FpuOp::Mul => self.b.ins().fmul(x, y),
            FpuOp::Div => self.b.ins().fdiv(x, y),
            FpuOp::Sqrt => self.b.ins().sqrt(x),
            FpuOp::Round => x,
        }
    }

    /// Under any control word: 53 or 64 bits to nearest are the double operation (64 is taken as
    /// 53), the others `rt_fpu_round`'s.
    fn arith_general(&mut self, op: FpuOp, x: Value, y: Value) -> Value {
        let cw = self.fcw();
        let (slow, done) = (self.b.create_block(), self.b.create_block());
        self.b.append_block_param(done, F64);
        if self.cached {
            let fast = self.operation(op, x, y);
            let m = self.b.ins().band_imm_u(cw, 0xe00);
            let usual = self.b.ins().icmp_imm_u(IntCC::Equal, m, 0x200);
            self.b.set_cold_block(slow);
            self.b.ins().brif(usual, done, &[fast.into()], slow, &[]);
        } else {
            self.b.ins().jump(slow, &[]);
        }
        self.b.switch_to_block(slow);
        let r = self.round_call(op, x, y, cw);
        self.b.ins().jump(done, &[r.into()]);
        self.b.switch_to_block(done);
        self.b.block_params(done)[0]
    }
    fn round_call(&mut self, op: FpuOp, x: Value, y: Value, cw: Value) -> Value {
        let o = self.iconst(I32, op as i64);
        let call = self.b.ins().call(self.refs.fpu_round, &[o, x, y, cw]);
        self.b.inst_results(call)[0]
    }

    /// A float's normal number above the smallest one (what was rounded up to that one may have
    /// been below it, where the FPU keeps more bits).
    fn normal(&mut self, r: Value) -> Value {
        let bits = self.b.ins().bitcast(I32, MemFlagsData::new(), r);
        let mag = self.b.ins().band_imm_u(bits, 0x7fff_ffff);
        let from = self.b.ins().iadd_imm_s(mag, -0x0080_0001);
        self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, from, 0x7f80_0000 - 0x0080_0001)
    }

    /// Two floats, 24 bits to nearest: the float operation, if the result is a float's (a sum too
    /// small for one is exact).
    fn arith_floats(&mut self, op: FpuOp, x: Value, y: Value) -> Value {
        let r = self.operation(op, x, y);
        if matches!(op, FpuOp::Add | FpuOp::Sub | FpuOp::Sqrt) {
            return r;
        }
        let (rare, on) = (self.b.create_block(), self.b.create_block());
        let fail = self.deopt();
        self.b.set_cold_block(rare);
        let ok = self.normal(r);
        self.b.ins().brif(ok, on, &[], rare, &[]);
        // zero, infinite, NaN, or too small: a float's value too?
        self.b.switch_to_block(rare);
        let (xd, yd) = (self.b.ins().fpromote(F64, x), self.b.ins().fpromote(F64, y));
        let wide = self.operation(op, xd, yd);
        let back = self.b.ins().fpromote(F64, r);
        let same = self.b.ins().fcmp(FloatCC::UnorderedOrEqual, back, wide);
        self.b.ins().brif(same, on, &[], fail, &[]);
        self.b.switch_to_block(on);
        r
    }

    /// A double among the operands: the double operation rounded to a float is the FPU's result
    /// unless the double lies in the middle between two floats (it may have been rounded there).
    fn arith_near(&mut self, op: FpuOp, x: Value, y: Value) -> Value {
        const HALF: i64 = 1 << 28;
        let wide = self.operation(op, x, y);
        let r = self.b.ins().fdemote(F32, wide);
        let (rare, call, on) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.append_block_param(on, F32);
        let fail = self.deopt();
        self.b.set_cold_block(rare);
        self.b.set_cold_block(call);
        let bits = self.b.ins().bitcast(I64, MemFlagsData::new(), wide);
        let low = self.b.ins().band_imm_u(bits, 2 * HALF - 1);
        let not_mid = self.b.ins().icmp_imm_u(IntCC::NotEqual, low, HALF);
        let normal = self.normal(r);
        let ok = self.b.ins().band(not_mid, normal);
        self.b.ins().brif(ok, on, &[r.into()], rare, &[]);
        self.b.switch_to_block(rare);
        // an exact zero
        let f0 = self.b.ins().f64const(0.0);
        let zero = self.b.ins().fcmp(FloatCC::Equal, wide, f0);
        let exact = match op {
            FpuOp::Mul => {
                let (a, b) = (self.b.ins().fcmp(FloatCC::Equal, x, f0), self.b.ins().fcmp(FloatCC::Equal, y, f0));
                self.b.ins().bor(a, b)
            }
            FpuOp::Div => self.b.ins().fcmp(FloatCC::Equal, x, f0),
            _ => zero,
        };
        let zero = self.b.ins().band(zero, exact);
        self.b.ins().brif(zero, on, &[r.into()], call, &[]);
        self.b.switch_to_block(call);
        let cw = self.iconst(I32, 0x7f);
        let v = self.round_call(op, x, y, cw);
        let (is, f) = self.as_single(v);
        self.b.ins().brif(is, on, &[f.into()], fail, &[] as &[BlockArg]);
        self.b.switch_to_block(on);
        self.b.block_params(on)[0]
    }

    /// A register as the float a store makes of it (24 bits and a float's range whatever the
    /// precision; the rounding is the control word's).
    fn stored(&mut self, v: V) -> Value {
        let v = match v {
            V::S(v) => return v,
            V::D(v) => v,
        };
        if !self.general {
            self.near();
            return self.b.ins().fdemote(F32, v);
        }
        let cw = self.fcw();
        let near = self.b.ins().fdemote(F32, v);
        let (slow, done) = (self.b.create_block(), self.b.create_block());
        self.b.append_block_param(done, F32);
        self.b.set_cold_block(slow);
        let rc = self.b.ins().band_imm_u(cw, 0xc00);
        self.b.ins().brif(rc, slow, &[], done, &[near.into()]);
        self.b.switch_to_block(slow);
        let r = self.round_call(FpuOp::Round, v, v, cw);
        let r = self.b.ins().fdemote(F32, r);
        self.b.ins().jump(done, &[r.into()]);
        self.b.switch_to_block(done);
        self.b.block_params(done)[0]
    }

    // ---- comparisons -----------------------------------------------------------------------
    /// Whether a and b compare as `t` says.
    pub(super) fn truth(&mut self, a: Value, b: Value, t: Truth) -> Value {
        use FloatCC::*;
        let cc = match t {
            [false, false, false, false] => return self.iconst(I8, 0),
            [true, true, true, true] => return self.iconst(I8, 1),
            [true, true, true, false] => Ordered,
            [false, false, false, true] => Unordered,
            [false, false, true, false] => Equal,
            [true, true, false, true] => NotEqual,
            [true, true, false, false] => OrderedNotEqual,
            [false, false, true, true] => UnorderedOrEqual,
            [false, true, false, false] => LessThan,
            [false, true, true, false] => LessThanOrEqual,
            [true, false, false, false] => GreaterThan,
            [true, false, true, false] => GreaterThanOrEqual,
            [false, true, false, true] => UnorderedOrLessThan,
            [false, true, true, true] => UnorderedOrLessThanOrEqual,
            [true, false, false, true] => UnorderedOrGreaterThan,
            [true, false, true, true] => UnorderedOrGreaterThanOrEqual,
        };
        self.b.ins().fcmp(cc, a, b)
    }

    /// Both as floats, or both as doubles.
    fn alike(&mut self, a: V, b: V) -> (Value, Value) {
        match (a, b) {
            (V::S(a), V::S(b)) => (a, b),
            _ => (self.double(a), self.double(b)),
        }
    }

    /// fcom and friends: C3 C2 C0 = 000 (a > b), 001 (a < b), 100 (equal), 111 (unordered).
    fn compare_fsw(&mut self, a: Value, b: Value) {
        self.status = Some((a, b));
        if self.out & CC == 0 {
            return;
        }
        let bit = |l: &mut Self, t: Truth, mask: i64| {
            let c = l.truth(a, b, t);
            let c = l.b.ins().uextend(I16, c);
            l.b.ins().ishl_imm_u(c, mask.trailing_zeros() as i64)
        };
        let c0 = bit(self, [false, true, false, true], C0);
        let c2 = bit(self, [false, false, false, true], C2);
        let c3 = bit(self, [false, false, true, true], C3);
        let sw = self.b.use_var(self.fsw);
        let sw = self.b.ins().band_imm_u(sw, 0xffff & !(C0 | C2 | C3 | 0x200));
        let sw = self.b.ins().bor(sw, c0);
        let sw = self.b.ins().bor(sw, c2);
        let sw = self.b.ins().bor(sw, c3);
        self.set_fsw(sw);
    }
    fn set_fsw(&mut self, v: Value) {
        self.b.def_var(self.fsw, v);
        self.k.flags |= CC as u8;
    }

    // ---- instructions ----------------------------------------------------------------------
    pub(super) fn x87(&mut self, step: &Step) {
        use Mnemonic::*;
        let i = &step.i;
        let m = i.mnemonic();
        let sti = |k: u32| i.op_register(k).number() as u32 - Register::ST0.number() as u32;
        let mem0 = i.op_count() > 0 && i.op0_kind() == OpKind::Memory;
        if is_helper(i) {
            let op = match m {
                Fld => X87::LoadF80,
                Fstp => X87::StoreF80,
                Fnstenv => X87::Fnstenv,
                Fldenv => X87::Fldenv,
                Fnsave => X87::Fnsave,
                Frstor => X87::Frstor,
                Fxam => X87::Fxam,
                Fsin => X87::Fsin,
                Fcos => X87::Fcos,
                Fsincos => X87::Fsincos,
                Fptan => X87::Fptan,
                Fpatan => X87::Fpatan,
                F2xm1 => X87::F2xm1,
                Fyl2x => X87::Fyl2x,
                Fyl2xp1 => X87::Fyl2xp1,
                Fscale => X87::Fscale,
                Fprem => X87::Fprem,
                Fprem1 => X87::Fprem1,
                _ => X87::Fxtract,
            };
            let a = mem0.then(|| self.addr(i));
            self.x87_helper(m, op, a);
            return;
        }
        match m {
            Fld | Fild if mem0 => {
                let v = self.fmem(step);
                self.fpush(v);
                if let (MemorySize::Int64, V::D(v)) = (i.memory_size(), v) {
                    // remember the integer: fistp qword of this double gives it back
                    let a = self.addr(i);
                    let x = self.load(a, 8);
                    let p = self.slot(self.k.d);
                    self.b.ins().store(self.slots, x, p, offset_of!(Cpu, st_int) as i32);
                    let bits = self.b.ins().bitcast(I64, MemFlagsData::new(), v);
                    self.b.ins().store(self.slots, bits, p, offset_of!(Cpu, st_int_of) as i32);
                }
            }
            Fld => {
                let v = self.st(sti(0));
                self.fpush(v);
            }
            Fst | Fstp => {
                let v = self.st(0);
                if mem0 {
                    let v = if i.memory_size() == MemorySize::Float32 { self.stored(v) } else { self.double(v) };
                    let a = self.addr(i);
                    self.store(a, v);
                } else if sti(0) != 0 {
                    self.set_st(sti(0), v);
                }
                if m == Fstp {
                    self.fpop();
                }
            }
            Fist | Fistp | Fisttp => {
                let n = i.memory_size().size() as u32;
                let v = self.st(0);
                if !self.general {
                    self.near();
                }
                let mut x = self.to_int(v, n, m == Fisttp);
                if let (8, V::D(v)) = (n, v) {
                    // the exact integer, if this double came from a fild qword
                    let p = self.slot(self.k.d);
                    let bits = self.b.ins().bitcast(I64, MemFlagsData::new(), v);
                    let of = self.b.ins().load(I64, self.slots, p, offset_of!(Cpu, st_int_of) as i32);
                    let exact = self.b.ins().load(I64, self.slots, p, offset_of!(Cpu, st_int) as i32);
                    let same = self.b.ins().icmp(IntCC::Equal, bits, of);
                    x = self.b.ins().select(same, exact, x);
                }
                let a = self.addr(i);
                self.store(a, x);
                if m != Fist {
                    self.fpop();
                }
            }
            Fxch => {
                let k = sti(1);
                let (a, b) = (self.st(0), self.st(k));
                self.set_st(0, b);
                self.set_st(k, a);
            }
            Fadd | Faddp | Fiadd | Fsub | Fsubp | Fisub | Fsubr | Fsubrp | Fisubr | Fmul | Fmulp | Fimul | Fdiv
            | Fdivp | Fidiv | Fdivr | Fdivrp | Fidivr => {
                // dst = dst op src (or src op dst for the reversed forms); without operands
                // (faddp) st(1), st(0)
                let dst = match i.op_count() {
                    0 => 1,
                    _ if mem0 => 0,
                    _ => sti(0),
                };
                let d = self.st(dst);
                let src = match i.op_count() {
                    0 => self.st(0),
                    _ if mem0 => self.fmem(step),
                    _ => self.st(sti(1)),
                };
                let rev = matches!(m, Fsubr | Fsubrp | Fisubr | Fdivr | Fdivrp | Fidivr);
                let (x, y) = if rev { (src, d) } else { (d, src) };
                let op = match m {
                    Fadd | Faddp | Fiadd => FpuOp::Add,
                    Fsub | Fsubp | Fisub | Fsubr | Fsubrp | Fisubr => FpuOp::Sub,
                    Fmul | Fmulp | Fimul => FpuOp::Mul,
                    _ => FpuOp::Div,
                };
                let r = self.arith(op, x, y);
                self.set_st(dst, r);
                if matches!(m, Faddp | Fsubp | Fsubrp | Fmulp | Fdivp | Fdivrp) {
                    self.fpop();
                }
            }
            Fsqrt => {
                let v = self.st(0);
                let r = self.arith(FpuOp::Sqrt, v, v);
                self.set_st(0, r);
            }
            Fchs | Fabs | Frndint => {
                let v = self.st(0);
                if m == Frndint && !self.general {
                    self.near();
                }
                let mut op = |v: Value| match m {
                    Fchs => self.b.ins().fneg(v),
                    Fabs => self.b.ins().fabs(v),
                    _ => self.round_rc(v),
                };
                let r = match v {
                    V::S(v) => V::S(op(v)),
                    V::D(v) => V::D(op(v)),
                };
                self.set_st(0, r);
            }
            Fld1 | Fldz => {
                let v = self.b.ins().f32const(if m == Fld1 { 1.0 } else { 0.0 });
                self.fpush(V::S(v));
            }
            Fldpi | Fldl2e | Fldl2t | Fldlg2 | Fldln2 => {
                use std::f64::consts::*;
                let v = self.b.ins().f64const(match m {
                    Fldpi => PI,
                    Fldl2e => LOG2_E,
                    Fldl2t => LOG2_10,
                    Fldlg2 => LOG10_2,
                    _ => LN_2,
                });
                self.fpush(V::D(v));
            }
            Fcom | Fcomp | Fucom | Fucomp | Ficom | Ficomp | Fcompp | Fucompp | Ftst => {
                let a = self.st(0);
                let b = if m == Ftst {
                    V::S(self.b.ins().f32const(0.0))
                } else if mem0 {
                    self.fmem(step)
                } else if i.op_count() == 0 {
                    self.st(1)
                } else {
                    self.st(sti(i.op_count() - 1))
                };
                let (a, b) = self.alike(a, b);
                self.compare_fsw(a, b);
                let pops = match m {
                    Fcompp | Fucompp => 2,
                    Fcomp | Fucomp | Ficomp => 1,
                    _ => 0,
                };
                for _ in 0..pops {
                    self.fpop();
                }
            }
            Fcomi | Fcomip | Fucomi | Fucomip => {
                // ZF, PF, CF as an unsigned integer compare sets them (all three if unordered)
                let (a, b) = (self.st(0), self.st(sti(1)));
                let (a, b) = self.alike(a, b);
                self.set_compared(a, b, [0, 1, 4, 7], 0x1f);
                if matches!(m, Fcomip | Fucomip) {
                    self.fpop();
                }
            }
            Fnstsw => {
                let sw = self.b.use_var(self.fsw);
                let sw = self.b.ins().band_imm_u(sw, 0xffff & !0x3800);
                let t = self.physical(self.k.d);
                let t = self.b.ins().ireduce(I16, t);
                let t = self.b.ins().ishl_imm_u(t, 11);
                let v = self.b.ins().bor(sw, t);
                self.wr(i, 0, v);
                if let (false, Some((a, b))) = (mem0, self.status) {
                    // AH: C0, C2, C3 and C1 (0) are known
                    self.ah = Some(super::Ah { a, b, known: 0x47, val: [0, 1, 0x40, 0x45] });
                }
            }
            Fnstcw => {
                let v = self.b.ins().load(I16, self.regs, self.cpu, offset_of!(Cpu, fcw) as i32);
                self.wr(i, 0, v);
            }
            Fldcw => {
                let v = self.rd(i, 0, 2);
                self.set_fcw(v);
            }
            Fnclex => {
                let sw = self.b.use_var(self.fsw);
                let sw = self.b.ins().band_imm_u(sw, 0x7f00);
                self.set_fsw(sw);
            }
            Fninit => {
                let cw = self.iconst(I16, 0x37f);
                self.set_fcw(cw);
                let z = self.iconst(I16, 0);
                self.set_fsw(z);
                self.status = None;
                let b = self.iconst(I32, (8 - self.k.d as i64) & 7);
                self.b.def_var(self.base, b);
                self.k = Known { ok: 0, st: 0, f: 0, mt: NO_TOP, ..self.k };
                self.store_top(self.k.d);
            }
            Fincstp => self.k.d = (self.k.d + 1) & 7,
            Fdecstp => self.k.d = (self.k.d + 7) & 7,
            _ => {} // ffree, fnop
        }
    }
}
