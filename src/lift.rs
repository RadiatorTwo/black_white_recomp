//! Lifting: one x86 function -> one Cranelift function.
//!
//! Registers and flags live in Cranelift variables (SSA), loaded from the `Cpu` struct on
//! entry and after calls; before calls, returns and jumps out of the function those that changed
//! and may be read there are stored back (`flow.rs` finds out which). A jump inside the function
//! is a jump, a jump into another function is a tail call (`return_call`, tail calling
//! convention), so loops that span functions do not grow the host stack.
//!
//! What is where before an instruction is `Known`. Each block is made for one such state
//! (`Lifter::want`); a jump from another state goes over a small block that settles the difference
//! (`Lifter::edge`, `conform`). A function whose floating point depends on the FPU's control word
//! has two copies of its code, one for Direct3D's and one for any (`x87.rs`).

use crate::discover::{Func, Program, direct_target};
use crate::rt::{Cpu, EAX, EDX, ESP};
use crate::smc::{Field, Smc};
use cranelift_codegen::ir::{
    self, AliasRegionData, Block, FuncRef, GlobalValue, InstBuilder, MemFlagsData, SigRef, Type, Value,
    condcodes::IntCC, types::*,
};
use cranelift_codegen::isa::TargetFrontendConfig;
use cranelift_frontend::{FunctionBuilder, Switch, Variable};
use flow::{ALL, Analysis, CC, Flow, Inner, Kind, Known, NO_TOP, Out, Step, Steps};
use iced_x86::{ConditionCode, FlowControl, Instruction, Mnemonic, OpKind, Register};
use std::collections::{HashMap, HashSet};
use std::mem::offset_of;
use std::rc::Rc;

pub mod flow;
mod mmx;
mod x87;

/// Whether the x87 registers are kept in Cranelift values (off: each instruction leaves them in
/// `Cpu::st`, and all arithmetic is `rt_fpu_round`'s; for tests comparing the two).
pub static X87_CACHE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The guest memory's base when it is at `rt::FIXED_BASE` (0: read from `Cpu::mem`, as in the
/// tests, which reserve memory per guest): a constant in the code, folded into the accesses'
/// displacement. Part of the compiled code's cache key.
pub static FIXED_BASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Host helpers and the guest function signature, imported into each function.
pub struct Refs {
    pub lookup: FuncRef,
    pub unimpl: FuncRef,
    pub trap: FuncRef,
    pub string: FuncRef,
    pub cpuid: FuncRef,
    pub rdtsc: FuncRef,
    pub x87: FuncRef,
    pub fpu_round: FuncRef,
    pub yield_: FuncRef,
    /// the address of `rt::POLL`, a symbol (not a constant: the code is cached, and the
    /// program's statics move from run to run)
    pub poll: GlobalValue,
    /// the address of `rt::DIRECT`
    pub direct: GlobalValue,
    pub guest_sig: SigRef,
}

const TRAP_DIV0: i64 = 0;
const TRAP_INT: i64 = 1;

fn gpr_ok(r: Register) -> bool {
    r == Register::None || r.is_gpr32()
}

/// Why an instruction cannot be lifted yet, if it cannot. Checked before any code is
/// emitted, so an unsupported instruction becomes a clean call to `rt_unimpl`.
pub fn unsupported(i: &Instruction) -> Option<String> {
    use Mnemonic::*;
    for k in 0..i.op_count() {
        match i.op_kind(k) {
            OpKind::Register => {
                let r = i.op_register(k);
                // segment registers: push/pop and mov (Watcom's start-up and "push ds; pop es"):
                // flat selectors, writes dropped
                let seg = r.is_segment_register()
                    && matches!(i.mnemonic(), Mnemonic::Push | Mnemonic::Pop | Mnemonic::Mov);
                if !(r.is_gpr8() || r.is_gpr16() || r.is_gpr32() || r.is_st() || r.is_mm() || seg) {
                    return Some(format!("register {r:?}"));
                }
            }
            OpKind::Memory => {
                // xlat's operand is [ebx + al] (lifted by itself)
                if i.mnemonic() != Xlatb && (!gpr_ok(i.memory_base()) || !gpr_ok(i.memory_index()))
                {
                    return Some("16-bit addressing".into());
                }
                if !matches!(
                    i.memory_segment(),
                    Register::DS | Register::SS | Register::ES | Register::CS | Register::FS
                ) {
                    return Some(format!("segment {:?}", i.memory_segment()));
                }
            }
            OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
            | OpKind::Immediate8_2nd
            | OpKind::NearBranch32
            | OpKind::NearBranch16
            | OpKind::MemorySegSI
            | OpKind::MemorySegESI
            | OpKind::MemoryESDI
            | OpKind::MemoryESEDI => {}
            k => return Some(format!("operand {k:?}")),
        }
    }
    let m = i.mnemonic();
    if x87::is_x87(m) {
        return x87::unsupported(i);
    }
    let ok = match m {
        Mov | Movzx | Movsx | Lea | Add | Adc | Sub | Sbb | Cmp | And | Or | Xor | Test | Inc
        | Dec | Neg | Not | Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr | Push | Pop | Pushad
        | Popad | Pusha | Popa | Pushfd | Popfd | Pushf | Popf | Lahf | Sahf | Clc | Stc | Cmc
        | Cld | Std | Xchg | Bt | Bts | Btr | Btc | Cdq | Cwde | Cbw | Cwd | Xlatb | Div | Idiv
        | Leave | Nop | Wait | Pause | Cli | Sti | Cpuid | Rdtsc | Movsb | Movsw | Movsd
        | Stosb | Stosw | Stosd | Lodsb | Lodsw | Lodsd | Scasb | Scasw | Scasd | Cmpsb | Cmpsw
        | Cmpsd | Jmp | Call | Ret | Loop | Loope | Loopne | Jecxz | Jcxz | Int3 | Hlt | Ud2
        | Int | Into | Emms | In | Out => true,
        // port input without rep (the gameport)
        Insb | Insw | Insd => !(i.has_rep_prefix() || i.has_repe_prefix() || i.has_repne_prefix()),
        // xmm operands are refused above
        Movd | Movq | Movntq => true,
        _ if mmx::is_mmx(m) => true,
        Bswap => i.op0_register().is_gpr32(),
        // far pointers: the offset only (flat segments; Watcom's printf, %n)
        Les | Lds => i.op0_register().is_gpr32(),
        Aam => i.immediate8() != 0,
        Bsf | Bsr => op_size(i, 0) == 4,
        // 16 bits too (QMixer's plain mixing: `tests/word.rs`)
        Shld | Shrd | Imul => true,
        Mul => i.op_count() == 1,
        Enter => i.immediate8_2nd() == 0,
        _ => {
            i.condition_code() != ConditionCode::None
                && (i.is_jcc_short_or_near() || is_setcc(i) || is_cmovcc(i))
        }
    };
    // string instructions also exist as SSE (movsd/cmpsd xmm): only the string forms here
    let string = matches!(m, Movsd | Cmpsd)
        && !matches!(i.op0_kind(), OpKind::MemoryESEDI | OpKind::MemorySegESI);
    if ok && !string {
        None
    } else {
        Some(format!("{m:?}"))
    }
}

/// What a segment register reads as: Windows 9x's flat selectors.
fn selector(r: Register) -> i64 {
    match r {
        Register::CS => 0x1b,
        Register::FS => 0x3b,
        Register::GS => 0,
        _ => 0x23,
    }
}

pub fn is_setcc(i: &Instruction) -> bool {
    use Mnemonic::*;
    matches!(
        i.mnemonic(),
        Seto | Setno
            | Setb
            | Setae
            | Sete
            | Setne
            | Setbe
            | Seta
            | Sets
            | Setns
            | Setp
            | Setnp
            | Setl
            | Setge
            | Setle
            | Setg
    )
}

pub fn is_cmovcc(i: &Instruction) -> bool {
    use Mnemonic::*;
    matches!(
        i.mnemonic(),
        Cmovo
            | Cmovno
            | Cmovb
            | Cmovae
            | Cmove
            | Cmovne
            | Cmovbe
            | Cmova
            | Cmovs
            | Cmovns
            | Cmovp
            | Cmovnp
            | Cmovl
            | Cmovge
            | Cmovle
            | Cmovg
    )
}

fn op_size(i: &Instruction, k: u32) -> u32 {
    match i.op_kind(k) {
        OpKind::Register => i.op_register(k).size() as u32,
        OpKind::Memory => i.memory_size().size() as u32,
        OpKind::Immediate8 | OpKind::Immediate8_2nd => 1,
        OpKind::Immediate16 | OpKind::Immediate8to16 => 2,
        _ => 4,
    }
}

fn ty(size: u32) -> Type {
    match size {
        1 => I8,
        2 => I16,
        4 => I32,
        8 => I64,
        _ => panic!("operand size {size}"),
    }
}

/// The most instructions of a function inlined, and inlined into one function in all.
const INLINE_MAX: usize = 24;
/// The most instructions of a leaf function without loops inlined (`inlinable`).
const INLINE_LEAF_MAX: usize = 40;
const INLINE_BUDGET: usize = 600;

fn mf() -> MemFlagsData {
    MemFlagsData::new()
}

/// Which copy of a function's code, and where in it: the function or the call lifted in place
/// (`Lifter::frames`), whether the general one (`Lifter::general`), the guest address.
type At = (usize, bool, u32);

/// The code of one function: the one being lifted, or one lifted into it at a call: no state
/// stored and loaded around the call. POD's lighting called a 6-instruction function 31 million
/// times a second, ~100 host instructions per call around it.
struct Frame {
    entry: u32,
    steps: Rc<Steps>,
    /// what is live before and after each step (`flow::live`)
    into: Vec<u16>,
    out: Vec<u16>,
    /// the states expected, for 24 bits to nearest and in general
    flows: [Flow; 2],
    /// instructions reached otherwise than from the one before
    leaders: HashSet<u32>,
    /// targets of backward branches
    heads: HashSet<u32>,
    /// where its `ret` continues in the function (a call lifted in place)
    ret: Option<u32>,
}

/// A block that settles a difference of states on the way to `to`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Way {
    to: At,
    from: Known,
    /// from the general code back to the other, if the control word and the registers allow it
    back: bool,
}

/// What the last instruction that set the flags computed: a branch right behind it tests that
/// instead of the flags.
#[derive(Clone, Copy)]
enum Last {
    /// x - y (`cmp`, `sub`)
    Sub { x: Value, y: Value, r: Value },
    /// a result; `logic`: with CF and OF 0
    Value { r: Value, logic: bool },
    /// two floats compared: the flags when a > b, a < b, a == b, unordered; which are known
    Float { a: Value, b: Value, val: [u8; 4], known: u8 },
}

/// AH after `fnstsw ax`: what its bits `known` are when a > b, a < b, a == b, unordered.
#[derive(Clone, Copy)]
struct Ah {
    a: Value,
    b: Value,
    known: u8,
    val: [u8; 4],
}

pub struct Lifter<'a, 'f> {
    pub b: FunctionBuilder<'f>,
    f: &'a Func,
    prog: &'a Program,
    smc: &'a Smc,
    refs: &'a Refs,
    an: &'a Analysis,
    get_fn: &'a mut dyn FnMut(&mut ir::Function, u32) -> FuncRef,
    fns: HashMap<u32, FuncRef>,
    cpu: Value,
    mem: Value,
    /// how the `Cpu` is accessed, its x87 registers, and guest memory: none is another
    regs: MemFlagsData,
    slots: MemFlagsData,
    guest: MemFlagsData,
    r: [Variable; 8],
    cf: Variable,
    pf: Variable,
    zf: Variable,
    sf: Variable,
    of: Variable,
    /// x87: the physical register that is place 0 (TOP is `base` + ST(0)'s place)
    base: Variable,
    /// the places' values, as doubles and as floats (`Known::f` says which)
    std: [Variable; 8],
    stf: [Variable; 8],
    /// x87 status word (I16, TOP's bits not kept)
    fsw: Variable,
    cfg: TargetFrontendConfig,
    frames: Vec<Frame>,
    /// the frames of the calls lifted in place, by their address
    sites: HashMap<u32, usize>,
    blocks: HashMap<At, Block>,
    /// blocks to be made: the near code first, then the general one
    todo: [Vec<At>; 2],
    ways: HashMap<Way, Block>,
    ways_todo: Vec<Way>,
    /// blocks that leave the function towards an address
    exits: HashMap<(u32, Known), Block>,
    exits_todo: Vec<(u32, Known)>,
    /// instructions that could not be lifted (for statistics)
    missing: std::collections::BTreeMap<u32, String>,
    /// hooked functions (never inlined: their call goes to the hook)
    hooked: Option<&'a HashSet<u32>>,
    /// `X87_CACHE`
    cached: bool,

    // where we are
    frame: usize,
    general: bool,
    k: Known,
    /// the current instruction, and what is live after it: a flag no later instruction reads is
    /// not computed
    ip: u32,
    out: u16,
    /// `Steps::keep`
    keep_popped: bool,
    last: Option<Last>,
    /// the FPU's last compare
    status: Option<(Value, Value)>,
    ah: Option<Ah>,
}

/// Whether the instructions `ins` (a function, every jump inside it) can run in a loop: a
/// backward jump alone is no loop (_ftol jumps back into a part that returns).
fn has_cycle(ins: &[Instruction]) -> bool {
    let at: HashMap<u32, usize> = ins.iter().enumerate().map(|(k, i)| (i.ip32(), k)).collect();
    let next = |k: usize| -> Vec<usize> {
        let i = &ins[k];
        let mut v = Vec::new();
        match i.flow_control() {
            FlowControl::Return => {}
            FlowControl::UnconditionalBranch => v.extend(direct_target(i).and_then(|d| at.get(&d).copied())),
            FlowControl::ConditionalBranch => {
                v.extend(direct_target(i).and_then(|d| at.get(&d).copied()));
                v.extend(at.get(&i.next_ip32()).copied());
            }
            _ => v.extend(at.get(&i.next_ip32()).copied()),
        }
        v
    };
    // depth-first: 1 on the path, 2 done
    let mut state = vec![0u8; ins.len()];
    for s in 0..ins.len() {
        if state[s] != 0 {
            continue;
        }
        let mut stack = vec![(s, next(s), 0usize)];
        state[s] = 1;
        while let Some((k, succ, pos)) = stack.last_mut() {
            if *pos < succ.len() {
                let t = succ[*pos];
                *pos += 1;
                match state[t] {
                    1 => return true,
                    0 => {
                        state[t] = 1;
                        let n = next(t);
                        stack.push((t, n, 0));
                    }
                    _ => {}
                }
            } else {
                state[*k] = 2;
                stack.pop();
            }
        }
    }
    false
}

impl<'a, 'f> Lifter<'a, 'f> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mut b: FunctionBuilder<'f>,
        f: &'a Func,
        prog: &'a Program,
        smc: &'a Smc,
        an: &'a Analysis,
        refs: &'a Refs,
        get_fn: &'a mut dyn FnMut(&mut ir::Function, u32) -> FuncRef,
        cfg: TargetFrontendConfig,
    ) -> Self {
        assert!(smc.variants.is_empty(), "rewritten instructions are not lifted");
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let cpu = b.block_params(entry)[0];
        let mut region = |id: u32, description: &'static str| {
            let r = b.func.dfg.alias_regions.insert(AliasRegionData { user_id: id, description: description.into() });
            mf().with_alias_region(Some(r))
        };
        let regs = region(1, "cpu").with_notrap();
        let slots = region(2, "x87").with_notrap();
        let guest = region(3, "guest");
        let mem = match FIXED_BASE.load(std::sync::atomic::Ordering::Relaxed) {
            0 => b.ins().load(I64, regs, cpu, offset_of!(Cpu, mem) as i32),
            base => b.ins().iconst(I64, base as i64),
        };
        Lifter {
            f,
            prog,
            smc,
            refs,
            an,
            get_fn,
            fns: HashMap::new(),
            cpu,
            mem,
            regs,
            slots,
            guest,
            r: std::array::from_fn(|_| b.declare_var(I32)),
            cf: b.declare_var(I8),
            pf: b.declare_var(I8),
            zf: b.declare_var(I8),
            sf: b.declare_var(I8),
            of: b.declare_var(I8),
            base: b.declare_var(I32),
            std: std::array::from_fn(|_| b.declare_var(F64)),
            stf: std::array::from_fn(|_| b.declare_var(F32)),
            fsw: b.declare_var(I16),
            cfg,
            frames: Vec::new(),
            sites: HashMap::new(),
            blocks: HashMap::new(),
            todo: Default::default(),
            ways: HashMap::new(),
            ways_todo: Vec::new(),
            exits: HashMap::new(),
            exits_todo: Vec::new(),
            missing: Default::default(),
            hooked: None,
            cached: X87_CACHE.load(std::sync::atomic::Ordering::Relaxed),
            frame: 0,
            general: false,
            k: Known::default(),
            ip: f.entry,
            out: ALL,
            keep_popped: false,
            last: None,
            status: None,
            ah: None,
            b,
        }
    }

    /// The hooked functions' addresses: calls to them are never inlined.
    pub fn with_hooks(mut self, hooked: &'a HashSet<u32>) -> Self {
        self.hooked = Some(hooked);
        self
    }

    // ---- state -----------------------------------------------------------------------------
    fn flag_vars(&self) -> [(Variable, usize); 5] {
        [
            (self.cf, offset_of!(Cpu, cf)),
            (self.pf, offset_of!(Cpu, pf)),
            (self.zf, offset_of!(Cpu, zf)),
            (self.sf, offset_of!(Cpu, sf)),
            (self.of, offset_of!(Cpu, of)),
        ]
    }

    /// Registers read from the `Cpu` (what nothing reads later, Cranelift leaves out).
    fn load_regs(&mut self, set: u8) {
        for k in (0..8).filter(|k| set & 1 << k != 0) {
            let v = self.b.ins().load(I32, self.regs, self.cpu, (offset_of!(Cpu, r) + 4 * k) as i32);
            self.b.def_var(self.r[k], v);
        }
        self.k.regs &= !set;
        if set & 1 != 0 {
            self.ah = None;
        }
    }
    /// Registers written to the `Cpu`, those of the set it lacks.
    fn store_regs(&mut self, set: u8) {
        for k in (0..8).filter(|k| set & self.k.regs & 1 << k != 0) {
            let v = self.b.use_var(self.r[k]);
            self.b.ins().store(self.regs, v, self.cpu, (offset_of!(Cpu, r) + 4 * k) as i32);
        }
    }
    fn load_flags(&mut self) {
        for (var, off) in self.flag_vars() {
            let v = self.b.ins().load(I8, self.regs, self.cpu, off as i32);
            self.b.def_var(var, v);
        }
        self.k.flags &= CC as u8;
        self.last = None;
    }
    fn store_flags(&mut self, set: u8) {
        for (k, (var, off)) in self.flag_vars().into_iter().enumerate() {
            if set & self.k.flags & 1 << k != 0 {
                let v = self.b.use_var(var);
                self.b.ins().store(self.regs, v, self.cpu, off as i32);
            }
        }
    }

    /// Everything the `Cpu` lacks, of the registers and flags only what is `live`.
    fn sync(&mut self, live: u16) {
        self.store_places(self.k.st);
        self.store_top(self.k.d);
        self.store_regs((live >> 8) as u8);
        self.store_flags(live as u8);
        if live & CC != 0 {
            self.store_cc();
        }
        self.k.regs = 0;
        self.k.flags = 0;
    }
    /// The registers and flags read from the `Cpu`, ST(0) being the place `d`.
    fn reload(&mut self, d: u8) {
        self.load_regs(0xff);
        self.load_flags();
        self.load_top(d);
        self.load_cc();
    }

    fn reg(&mut self, k: usize) -> Value {
        self.b.use_var(self.r[k])
    }
    fn set_reg(&mut self, k: usize, v: Value) {
        self.b.def_var(self.r[k], v);
        self.k.regs |= 1 << k;
        if k == EAX {
            self.ah = None;
        }
    }
    fn iconst(&mut self, t: Type, v: i64) -> Value {
        self.b.ins().iconst(t, v)
    }
    fn flag(&mut self, v: Variable) -> Value {
        self.b.use_var(v)
    }
    /// The bit of a flag variable in a flag set.
    fn flag_bit(&self, var: Variable) -> u8 {
        [self.cf, self.pf, self.zf, self.sf, self.of].iter().position(|&v| v == var).map_or(0, |k| 1 << k)
    }
    /// A flag no later instruction reads is left as it was.
    fn set_flag(&mut self, var: Variable, v: Value) {
        self.last = None;
        let bit = self.flag_bit(var);
        if self.out as u8 & bit != 0 {
            self.b.def_var(var, v);
            self.k.flags |= bit;
        }
    }
    fn zero_flags(&mut self, vars: &[Variable]) {
        let z = self.iconst(I8, 0);
        for &v in vars {
            self.set_flag(v, z);
        }
    }
    /// The flags `known` after a and b were compared by the FPU: `val` when a > b, a < b, a == b,
    /// unordered.
    fn set_compared(&mut self, a: Value, b: Value, val: [u8; 4], known: u8) {
        for (var, _) in self.flag_vars() {
            let bit = self.flag_bit(var);
            if known & self.out as u8 & bit != 0 {
                let v = self.truth(a, b, val.map(|v| v & bit != 0));
                self.set_flag(var, v);
            }
        }
        self.last = Some(Last::Float { a, b, val, known });
    }

    // ---- memory ----------------------------------------------------------------------------
    fn host(&mut self, a: Value) -> Value {
        let a = self.b.ins().uextend(I64, a);
        self.b.ins().iadd(self.mem, a)
    }
    fn load(&mut self, a: Value, size: u32) -> Value {
        let p = self.host(a);
        self.b.ins().load(ty(size), self.guest, p, 0)
    }
    fn store(&mut self, a: Value, v: Value) {
        let p = self.host(a);
        self.b.ins().store(self.guest, v, p, 0);
    }

    /// The effective address of the instruction's memory operand (guest address, i32).
    fn addr(&mut self, i: &Instruction) -> Value {
        let mut a = match self.smc.disp.get(&i.ip32()) {
            Some(&f) => self.field(f, 4),
            None => self.iconst(I32, i.memory_displacement32() as i64),
        };
        if i.memory_base() != Register::None {
            let b = self.reg(gpr(i.memory_base()));
            a = self.b.ins().iadd(a, b);
        }
        if i.memory_index() != Register::None {
            let mut x = self.reg(gpr(i.memory_index()));
            let s = i.memory_index_scale();
            if s != 1 {
                x = self.b.ins().imul_imm_u(x, s as i64);
            }
            a = self.b.ins().iadd(a, x);
        }
        if i.memory_segment() == Register::FS {
            let fs = self
                .b
                .ins()
                .load(I32, mf(), self.cpu, offset_of!(Cpu, fs_base) as i32);
            a = self.b.ins().iadd(a, fs);
        }
        a
    }

    /// A code field the game rewrites, read from guest memory now; narrower fields are
    /// sign-extended like the CPU does.
    fn field(&mut self, f: Field, size: u32) -> Value {
        let a = self.iconst(I32, f.at as i64);
        let v = self.load(a, f.size);
        if f.size < size {
            self.b.ins().sextend(ty(size), v)
        } else if f.size > size {
            self.b.ins().ireduce(ty(size), v)
        } else {
            v
        }
    }

    /// The instruction's immediate when the game rewrites it (else None: use the decoded one).
    fn dyn_imm(&mut self, i: &Instruction, size: u32) -> Option<Value> {
        let f = *self.smc.imm.get(&i.ip32())?;
        Some(self.field(f, size))
    }

    // ---- operands --------------------------------------------------------------------------
    fn read_reg(&mut self, r: Register) -> Value {
        let k = gpr(r);
        let full = self.reg(k);
        match r.size() {
            4 => full,
            2 => self.b.ins().ireduce(I16, full),
            _ if matches!(r, Register::AH | Register::CH | Register::DH | Register::BH) => {
                let s = self.b.ins().ushr_imm_u(full, 8);
                self.b.ins().ireduce(I8, s)
            }
            _ => self.b.ins().ireduce(I8, full),
        }
    }

    fn write_reg(&mut self, r: Register, v: Value) {
        let k = gpr(r);
        let new = match r.size() {
            4 => v,
            2 => {
                let old = self.reg(k);
                let old = self.b.ins().band_imm_u(old, 0xffff_0000u32 as i64);
                let v = self.b.ins().uextend(I32, v);
                self.b.ins().bor(old, v)
            }
            _ if matches!(r, Register::AH | Register::CH | Register::DH | Register::BH) => {
                let old = self.reg(k);
                let old = self.b.ins().band_imm_u(old, !0xff00u32 as i64);
                let v = self.b.ins().uextend(I32, v);
                let v = self.b.ins().ishl_imm_u(v, 8);
                self.b.ins().bor(old, v)
            }
            _ => {
                let old = self.reg(k);
                let old = self.b.ins().band_imm_u(old, !0xffu32 as i64);
                let v = self.b.ins().uextend(I32, v);
                self.b.ins().bor(old, v)
            }
        };
        self.set_reg(k, new);
    }

    /// Operand `k` as a value of `size` bytes (immediates are cut to that size).
    fn rd(&mut self, i: &Instruction, k: u32, size: u32) -> Value {
        match i.op_kind(k) {
            OpKind::Register => self.read_reg(i.op_register(k)),
            OpKind::Memory => {
                let a = self.addr(i);
                self.load(a, size)
            }
            _ => {
                if let Some(v) = self.dyn_imm(i, size) {
                    return v;
                }
                let v = i.immediate(k);
                let v = if size >= 8 {
                    v
                } else {
                    v & ((1u64 << (8 * size)) - 1)
                };
                self.iconst(ty(size), v as i64)
            }
        }
    }

    fn wr(&mut self, i: &Instruction, k: u32, v: Value) {
        match i.op_kind(k) {
            OpKind::Register => self.write_reg(i.op_register(k), v),
            _ => {
                let a = self.addr(i);
                self.store(a, v)
            }
        }
    }

    fn push32(&mut self, v: Value) {
        let sp = self.reg(4);
        let sp = self.b.ins().iadd_imm_s(sp, -4);
        self.set_reg(4, sp);
        self.store(sp, v);
    }
    fn pop32(&mut self) -> Value {
        let sp = self.reg(4);
        let v = self.load(sp, 4);
        let sp = self.b.ins().iadd_imm_s(sp, 4);
        self.set_reg(4, sp);
        v
    }

    // ---- flags -----------------------------------------------------------------------------
    fn msb(&mut self, v: Value) -> Value {
        self.b.ins().icmp_imm_u(IntCC::SignedLessThan, v, 0)
    }

    fn set_zsp(&mut self, r: Value) {
        let live = |l: &Self, v: Variable| l.out as u8 & l.flag_bit(v) != 0;
        self.last = None;
        if live(self, self.zf) {
            let z = self.b.ins().icmp_imm_u(IntCC::Equal, r, 0);
            self.set_flag(self.zf, z);
        }
        if live(self, self.sf) {
            let s = self.msb(r);
            self.set_flag(self.sf, s);
        }
        if live(self, self.pf) {
            let lo = if self.b.func.dfg.value_type(r) == I8 { r } else { self.b.ins().ireduce(I8, r) };
            let n = self.b.ins().popcnt(lo);
            let n = self.b.ins().band_imm_u(n, 1);
            let p = self.b.ins().icmp_imm_u(IntCC::Equal, n, 0);
            self.set_flag(self.pf, p);
        }
    }

    fn cond(&mut self, cc: ConditionCode) -> Value {
        match self.cond2(cc) {
            (v, false) => v,
            (v, true) => self.b.ins().bxor_imm_u(v, 1),
        }
    }

    /// A condition as a value, and whether it is met when that is 0.
    fn cond2(&mut self, cc: ConditionCode) -> (Value, bool) {
        use ConditionCode as C;
        if let Some(v) = self.cond_last(cc) {
            return (v, false);
        }
        let (cf, pf, zf, sf, of) = (self.cf, self.pf, self.zf, self.sf, self.of);
        match cc {
            C::o | C::no => (self.flag(of), cc == C::no),
            C::b | C::ae => (self.flag(cf), cc == C::ae),
            C::e | C::ne => (self.flag(zf), cc == C::ne),
            C::s | C::ns => (self.flag(sf), cc == C::ns),
            C::p | C::np => (self.flag(pf), cc == C::np),
            C::be | C::a => {
                let (c, z) = (self.flag(cf), self.flag(zf));
                (self.b.ins().bor(c, z), cc == C::a)
            }
            C::l | C::ge => {
                let (s, o) = (self.flag(sf), self.flag(of));
                (self.b.ins().bxor(s, o), cc == C::ge)
            }
            C::le | C::g => {
                let (s, o, z) = (self.flag(sf), self.flag(of), self.flag(zf));
                let x = self.b.ins().bxor(s, o);
                (self.b.ins().bor(z, x), cc == C::g)
            }
            C::None => panic!("no condition"),
        }
    }

    /// A condition from what the instruction that set the flags computed (`Last`), if it can be.
    fn cond_last(&mut self, cc: ConditionCode) -> Option<Value> {
        use ConditionCode as C;
        match self.last? {
            Last::Sub { x, y, r } => {
                let c = match cc {
                    C::b => IntCC::UnsignedLessThan,
                    C::ae => IntCC::UnsignedGreaterThanOrEqual,
                    C::e => IntCC::Equal,
                    C::ne => IntCC::NotEqual,
                    C::be => IntCC::UnsignedLessThanOrEqual,
                    C::a => IntCC::UnsignedGreaterThan,
                    C::l => IntCC::SignedLessThan,
                    C::ge => IntCC::SignedGreaterThanOrEqual,
                    C::le => IntCC::SignedLessThanOrEqual,
                    C::g => IntCC::SignedGreaterThan,
                    C::s => return Some(self.msb(r)),
                    C::ns => return Some(self.b.ins().icmp_imm_u(IntCC::SignedGreaterThanOrEqual, r, 0)),
                    _ => return None,
                };
                Some(self.b.ins().icmp(c, x, y))
            }
            Last::Value { r, logic } => {
                let c = match cc {
                    C::e => IntCC::Equal,
                    C::ne => IntCC::NotEqual,
                    C::s => IntCC::SignedLessThan,
                    C::ns => IntCC::SignedGreaterThanOrEqual,
                    C::be if logic => IntCC::Equal,
                    C::a if logic => IntCC::NotEqual,
                    C::l if logic => IntCC::SignedLessThan,
                    C::ge if logic => IntCC::SignedGreaterThanOrEqual,
                    C::le if logic => IntCC::SignedLessThanOrEqual,
                    C::g if logic => IntCC::SignedGreaterThan,
                    _ => return None,
                };
                Some(self.b.ins().icmp_imm_u(c, r, 0))
            }
            Last::Float { a, b, val, known } => {
                let needs = match cc {
                    C::o | C::no => 16,
                    C::b | C::ae => 1,
                    C::e | C::ne => 4,
                    C::s | C::ns => 8,
                    C::p | C::np => 2,
                    C::be | C::a => 5,
                    C::l | C::ge => 24,
                    _ => 28,
                };
                if needs & !known != 0 {
                    return None;
                }
                let t = val.map(|v| {
                    let on = |bit: u8| v & bit != 0;
                    match cc {
                        C::o => on(16),
                        C::no => !on(16),
                        C::b => on(1),
                        C::ae => !on(1),
                        C::e => on(4),
                        C::ne => !on(4),
                        C::s => on(8),
                        C::ns => !on(8),
                        C::p => on(2),
                        C::np => !on(2),
                        C::be => on(1) || on(4),
                        C::a => !on(1) && !on(4),
                        C::l => on(8) != on(16),
                        C::ge => on(8) == on(16),
                        C::le => on(4) || on(8) != on(16),
                        _ => !on(4) && on(8) == on(16),
                    }
                });
                Some(self.truth(a, b, t))
            }
        }
    }

    // ---- control flow ------------------------------------------------------------------------
    fn guest_fn(&mut self, addr: u32) -> FuncRef {
        if let Some(&r) = self.fns.get(&addr) {
            return r;
        }
        let r = (self.get_fn)(self.b.func, addr);
        self.fns.insert(addr, r);
        r
    }

    /// Leave the function towards `tgt`: a tail call to a function, or through dispatch.
    fn exit_to(&mut self, tgt: Value, known: Option<u32>, live: u16) {
        self.sync(live);
        if let Some(t) = known.filter(|t| self.prog.fns.contains_key(t)) {
            let f = self.guest_fn(t);
            self.b.ins().return_call(f, &[self.cpu]);
        } else {
            let fp = self.lookup(tgt);
            self.b.ins().return_call_indirect(self.refs.guest_sig, fp, &[self.cpu]);
        }
    }

    /// The machine code for the guest address `tgt`: from `rt::DIRECT` here, `rt_lookup` for what
    /// is not in it.
    fn lookup(&mut self, tgt: Value) -> Value {
        let ptr = self.cfg.pointer_type();
        let (near, slow, on) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.append_block_param(on, ptr);
        self.b.set_cold_block(slow);
        // an address not a multiple of 16 has its low bits on top now: beyond the table
        let k = self.b.ins().rotr_imm_u(tgt, 4);
        let len = self.iconst(I32, crate::rt::DIRECT_LEN as i64);
        let within = self.b.ins().icmp(IntCC::UnsignedLessThan, k, len);
        self.b.ins().brif(within, near, &[], slow, &[]);
        self.b.switch_to_block(near);
        let at = self.b.ins().symbol_value(ptr, self.refs.direct);
        let k = self.b.ins().uextend(ptr, k);
        let k = self.b.ins().ishl_imm_u(k, 3);
        let at = self.b.ins().iadd(at, k);
        let p = self.b.ins().load(ptr, mf(), at, 0);
        self.b.ins().brif(p, on, &[p.into()], slow, &[]);
        self.b.switch_to_block(slow);
        let call = self.b.ins().call(self.refs.lookup, &[self.cpu, tgt]);
        let p = self.b.inst_results(call)[0];
        self.b.ins().jump(on, &[p.into()]);
        self.b.switch_to_block(on);
        self.b.block_params(on)[0]
    }

    /// The state the block at an instruction is made for.
    fn want(&self, (frame, general, a): At) -> Known {
        let fr = &self.frames[frame];
        let k = fr.flows[general as usize].at[fr.steps.at[&a]].unwrap_or_default();
        if self.cached {
            return k;
        }
        Known { mt: k.d, ok: 0, st: 0, f: 0, near: false, ..k }
    }

    /// The block at an instruction (made later if it is new).
    fn block(&mut self, at: At) -> Block {
        if let Some(&b) = self.blocks.get(&at) {
            return b;
        }
        let b = self.b.create_block();
        if at.1 && self.cached {
            self.b.set_cold_block(b);
        }
        self.blocks.insert(at, b);
        self.todo[at.1 as usize].push(at);
        b
    }

    /// Where a jump from here to the guest address `tgt` goes: the instruction's block, one that
    /// settles what differs on the way there, or one that leaves the function.
    fn edge(&mut self, tgt: u32) -> Block {
        let fr = &self.frames[self.frame];
        if fr.steps.at.contains_key(&tgt) {
            // a loop's next pass may go on with the floats' code
            if self.general && self.cached && fr.flows[0].modes && fr.heads.contains(&tgt) {
                return self.way(Way { to: (self.frame, false, tgt), from: self.k, back: true });
            }
            return self.edge_to(self.general, tgt);
        }
        let key = (tgt, self.k);
        if let Some(&b) = self.exits.get(&key) {
            return b;
        }
        let b = self.b.create_block();
        self.exits.insert(key, b);
        self.exits_todo.push(key);
        b
    }
    fn edge_to(&mut self, general: bool, tgt: u32) -> Block {
        let to = (self.frame, general, tgt);
        let (k, w) = (self.k, self.want(to));
        let fits = k.d == w.d
            && (w.mt == NO_TOP || w.mt == k.mt)
            && w.ok & !k.ok == 0
            && (k.f ^ w.f) & w.ok == 0
            && k.st & !w.st == 0
            && k.regs & !w.regs == 0
            && k.flags & !w.flags == 0
            && (k.near || !w.near);
        if fits {
            return self.block(to);
        }
        self.way(Way { to, from: self.k, back: false })
    }
    fn way(&mut self, w: Way) -> Block {
        if let Some(&b) = self.ways.get(&w) {
            return b;
        }
        let b = self.b.create_block();
        if self.cached && (w.to.1 || w.back) {
            self.b.set_cold_block(b);
        }
        self.ways.insert(w, b);
        self.ways_todo.push(w);
        b
    }

    /// Makes the state the one expected at `to`, and goes there. A register that is no float's
    /// value where one is expected, or another control word: to the general code there instead.
    fn conform(&mut self, to: At, back: bool) {
        let w = self.want(to);
        let tgt = to.2;
        if back {
            let fail = self.edge_to(true, tgt);
            self.test_near(fail);
        }
        if self.k.d != w.d {
            self.rebase(w.d);
        }
        self.store_places(self.k.st & !w.st);
        if w.mt != NO_TOP {
            self.store_top(w.mt);
        }
        self.store_regs(!w.regs);
        self.store_flags(!w.flags);
        if !w.flags & CC as u8 != 0 {
            self.store_cc();
        }
        self.k.regs &= w.regs;
        self.k.flags &= w.flags;
        if w.near && !self.k.near {
            let fail = self.edge_to(true, tgt);
            self.test_near(fail);
        }
        for p in (0..8).filter(|p| w.ok & 1 << p != 0) {
            let bit = 1u8 << p;
            if self.k.ok & bit == 0 {
                self.load_place(p);
            }
            match (self.k.f & bit != 0, w.f & bit != 0) {
                (true, false) => {
                    let v = self.b.use_var(self.stf[p as usize]);
                    let v = self.b.ins().fpromote(F64, v);
                    self.b.def_var(self.std[p as usize], v);
                    self.k.f &= !bit;
                }
                (false, true) => {
                    let fail = self.edge_to(true, tgt);
                    self.to_single(p, fail);
                }
                _ => {}
            }
        }
        let b = self.block(to);
        self.b.ins().jump(b, &[]);
    }

    fn goto(&mut self, tgt: u32) {
        let b = self.edge(tgt);
        self.b.ins().jump(b, &[]);
    }

    /// Whether the function at `t` may be lifted into its callers: small, not hooked, not
    /// rewritten at run time, no jump tables, every jump and fall-through inside itself (it
    /// leaves only by `ret`), apart from this function.
    fn inlinable(&self, t: u32) -> Option<Rc<Steps>> {
        let f = self.prog.fns.get(&t)?;
        let caller = self.f;
        if t == caller.entry
            || f.ins.len() > INLINE_LEAF_MAX
            || !f.tables.is_empty()
            || (f.lo < caller.hi && caller.lo < f.hi)
            || self.hooked.is_some_and(|h| h.contains(&t))
        {
            return None;
        }
        // over INLINE_MAX, up to INLINE_LEAF_MAX: only a leaf without loops
        // (BW_NO_LEAF_INLINE=1: none; A/B, the code cache does not know it)
        let leaf_only = f.ins.len() > INLINE_MAX;
        if leaf_only && crate::config::env("NO_LEAF_INLINE").is_some() {
            return None;
        }
        let steps = self.an.steps.get(&t)?;
        let mut rets = 0;
        for s in &steps.v {
            let a = s.i.ip32();
            if self.smc.imm.contains_key(&a)
                || self.smc.disp.contains_key(&a)
                || (leaf_only && matches!(s.kind, Kind::Call(_)))
            {
                return None;
            }
            match s.out {
                Out::No => {}
                Out::Ret => rets += 1,
                // an unsupported instruction becomes the same call to `rt_unimpl` as in its function
                Out::Unknown if unsupported(&s.i).is_some() => {}
                _ => return None,
            }
        }
        if rets == 0 || (leaf_only && has_cycle(&steps.v.iter().map(|s| s.i).collect::<Vec<_>>())) {
            return None;
        }
        Some(steps.clone())
    }

    /// `call t` with `t`'s code lifted here (`frames[site]`): the return address pushed as by the
    /// call, its `ret` a jump to the call's next instruction. The registers, flags and x87 stay in
    /// their variables (nothing stored, loaded or tested around it).
    fn inline_call(&mut self, i: &Instruction, site: usize) {
        let ret = self.iconst(I32, i.next_ip32() as i64);
        self.push32(ret);
        let t = self.frames[site].entry;
        self.count(t);
        let caller = std::mem::replace(&mut self.frame, site);
        let b = self.edge_to(self.general, t);
        self.frame = caller;
        self.b.ins().jump(b, &[]);
    }

    /// `BW_COUNT`: one call of the function at `t` more.
    fn count(&mut self, t: u32) {
        if crate::rt::count_file().is_some() {
            let at = self.iconst(self.cfg.pointer_type(), crate::rt::counter(t) as *const _ as i64);
            let n = self.b.ins().load(I32, mf(), at, 0);
            let n = self.b.ins().iadd_imm_u(n, 1);
            self.b.ins().store(mf(), n, at, 0);
        }
    }

    fn call_to(&mut self, step: &Step, tgt: Value, known: Option<u32>, live: u16) {
        let next = step.i.next_ip32();
        let ret = self.iconst(I32, next as i64);
        self.push32(ret);
        let steps = self.frames[self.frame].steps.clone();
        let (net, single) = flow::effect(&steps, step, known, self.k.d, &self.an.sums);
        let single = single && !self.general && self.cached;
        self.sync(live);
        if let Some(t) = known.filter(|t| self.prog.fns.contains_key(t)) {
            let f = self.guest_fn(t);
            self.b.ins().call(f, &[self.cpu]);
        } else {
            let fp = self.lookup(tgt);
            self.b.ins().call_indirect(self.refs.guest_sig, fp, &[self.cpu]);
        }
        // an event handler asked to stop: return all the way out
        let stop = self.b.ins().load(I32, self.regs, self.cpu, offset_of!(Cpu, stop) as i32);
        let (out, on) = (self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(out);
        self.b.ins().brif(stop, out, &[], on, &[]);
        self.b.switch_to_block(out);
        self.b.ins().return_(&[]);
        self.b.switch_to_block(on);
        self.k = flow::after_call(self.k, net, false);
        self.reload(self.k.d);
        if net == 7 {
            let d = self.k.d;
            self.load_place(d);
            if single && steps.at.contains_key(&next) {
                let fail = self.edge_to(true, next);
                self.to_single(d, fail);
            }
        }
    }

    fn trap(&mut self, addr: u32, kind: i64) {
        self.sync(ALL);
        let (a, k) = (self.iconst(I32, addr as i64), self.iconst(I32, kind));
        self.b.ins().call(self.refs.trap, &[self.cpu, a, k]);
        self.b.ins().return_(&[]);
    }

    /// movs (`copy`) or stos of one `size`-byte element, forwards or backwards (DF): a compiler's
    /// copy of a small structure is a row of them (Pandemonium: each a call to `rt_string`, 3 %
    /// of the game thread).
    fn move_one(&mut self, copy: bool, size: u32) {
        let df = self
            .b
            .ins()
            .load(I8, mf(), self.cpu, offset_of!(Cpu, df) as i32);
        let df = self.b.ins().uextend(I32, df);
        let back = self.b.ins().imul_imm_s(df, -2 * size as i64);
        let step = self.b.ins().iadd_imm_s(back, size as i64);
        let di = self.reg(7);
        let v = if copy {
            let si = self.reg(6);
            let v = self.load(si, size);
            let si = self.b.ins().iadd(si, step);
            self.set_reg(6, si);
            v
        } else {
            let a = self.reg(0);
            if size == 4 {
                a
            } else {
                self.b.ins().ireduce(ty(size), a)
            }
        };
        self.store(di, v);
        let di = self.b.ins().iadd(di, step);
        self.set_reg(7, di);
    }

    /// rep movs (`copy`) or rep stos of `size`-byte elements as a loop in the code, element by
    /// element as the CPU does (a copy onto a later part of its own source repeats a pattern).
    /// The game's memcpy and memset: ~22 million mostly short ones in two minutes of Recoil,
    /// each a call to `rt_string` with the state stored and loaded. Backwards (DF set) still
    /// goes there.
    fn rep_move(&mut self, copy: bool, size: u32, op: i64) {
        let (head, body, back, done) = (
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
        );
        self.b.set_cold_block(back);
        let df = self
            .b
            .ins()
            .load(I8, mf(), self.cpu, offset_of!(Cpu, df) as i32);
        self.b.ins().brif(df, back, &[], head, &[]);
        self.b.switch_to_block(back);
        // (this way only: what is known stays as it is on the other)
        let known = self.k;
        self.helper(self.refs.string, Some(op), 0b1100_0011);
        self.k = known;
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(head);
        let n = self.reg(1);
        self.b.ins().brif(n, body, &[], done, &[]);
        self.b.switch_to_block(body);
        let di = self.reg(7);
        let v = if copy {
            let si = self.reg(6);
            let v = self.load(si, size);
            let si = self.b.ins().iadd_imm_s(si, size as i64);
            self.set_reg(6, si);
            v
        } else {
            let a = self.reg(0);
            if size == 4 {
                a
            } else {
                self.b.ins().ireduce(ty(size), a)
            }
        };
        self.store(di, v);
        let di = self.b.ins().iadd_imm_s(di, size as i64);
        self.set_reg(7, di);
        let n = self.b.ins().iadd_imm_s(n, -1);
        self.set_reg(1, n);
        self.b.ins().jump(head, &[]);
        self.b.switch_to_block(done);
    }

    /// Run a host helper on the registers and flags in the `Cpu`; it changes those of the registers
    /// in `set`, and may the flags.
    fn helper(&mut self, f: FuncRef, extra: Option<i64>, set: u8) {
        self.store_regs(0xff);
        self.store_flags(0x1f);
        match extra {
            Some(x) => {
                let x = self.iconst(I32, x);
                self.b.ins().call(f, &[self.cpu, x])
            }
            None => self.b.ins().call(f, &[self.cpu]),
        };
        self.k.regs = 0;
        self.load_regs(set);
        self.load_flags();
    }

    // ---- the function ---------------------------------------------------------------------------
    /// The frame of a function's code, its states from those at its entry.
    fn new_frame(&self, entry: u32, steps: Rc<Steps>, start: [Known; 2], live: u16, ret: Option<u32>, inner: &HashMap<u32, Rc<Inner>>) -> Frame {
        let sums = &self.an.sums;
        let (mut into, mut out) = flow::live(&steps, live, sums);
        // BW_FLAGS_ALL=1: everything counts as read (to find a fault in `live`)
        if crate::config::env("FLAGS_ALL").is_some() {
            into.fill(ALL);
            out.fill(ALL);
        }
        let flows = [true, false].map(|near| flow::flow(&steps, entry, start[!near as usize], near, sums, inner));
        let mut leaders = HashSet::from([entry]);
        let mut heads = HashSet::new();
        for s in &steps.v {
            if let Some(t) = direct_target(&s.i).filter(|_| !matches!(s.kind, Kind::Call(_) | Kind::Ftol)) {
                leaders.insert(t);
                if t <= s.i.ip32() {
                    heads.insert(t);
                }
            }
        }
        leaders.extend(steps.tables.values().flatten());
        if steps.any {
            leaders.extend(steps.v.iter().map(|s| s.i.ip32()));
        }
        Frame { entry, steps, into, out, flows, leaders, heads, ret }
    }

    pub fn lift(mut self) -> Vec<String> {
        let entry = self.f.entry;
        let steps = self.an.steps[&entry].clone();
        // small functions called directly: lifted into this one
        let mut inner: HashMap<u32, Rc<Inner>> = HashMap::new();
        if crate::config::env("NO_INLINE").is_none() {
            let mut left = INLINE_BUDGET;
            let mut can: HashMap<u32, Option<Rc<Inner>>> = HashMap::new();
            for s in &steps.v {
                let Kind::Call(Some(t)) = s.kind else { continue };
                let c = can
                    .entry(t)
                    .or_insert_with(|| self.inlinable(t).map(|steps| Rc::new(Inner { entry: t, steps })));
                if let Some(c) = c.as_ref().filter(|c| c.steps.v.len() <= left) {
                    left -= c.steps.v.len();
                    inner.insert(s.i.ip32(), c.clone());
                }
            }
        }
        let live = self.an.sums[&entry].ret;
        let main = self.new_frame(entry, steps.clone(), [Known::default(); 2], live, None, &inner);
        self.frames.push(main);
        for (n, s) in steps.v.iter().enumerate() {
            let Some(c) = inner.get(&s.i.ip32()) else { continue };
            let start = [0, 1].map(|g| flow::at_inner(self.frames[0].flows[g].at[n].unwrap_or_default()));
            let live = self.frames[0].out[n];
            let fr = self.new_frame(c.entry, c.steps.clone(), start, live, Some(s.i.next_ip32()), &HashMap::new());
            self.sites.insert(s.i.ip32(), self.frames.len());
            self.frames.push(fr);
        }

        self.count(entry);
        self.general = !self.cached || crate::config::env("NO_NEAR24").is_some();
        self.reload(0);
        if steps.at.contains_key(&entry) {
            let b = self.edge_to(self.general, entry);
            self.b.ins().jump(b, &[]);
        } else {
            self.trap(entry, TRAP_INT);
        }
        loop {
            if let Some(at) = self.todo[0].pop() {
                self.run(at);
            } else if let Some(w) = self.ways_todo.pop() {
                self.start(self.ways[&w], w.to, w.from);
                // (while it is on its way it belongs to neither copy: a double may be one)
                self.general = w.back || w.to.1;
                self.conform(w.to, w.back);
            } else if let Some(at) = self.todo[1].pop() {
                self.run(at);
            } else if let Some(x @ (tgt, k)) = self.exits_todo.pop() {
                self.start(self.exits[&x], (0, true, tgt), k);
                let t = self.iconst(I32, tgt as i64);
                let live = live | self.an.sums.get(&tgt).map_or(ALL, |c| c.entry);
                self.exit_to(t, Some(tgt), live);
            } else {
                break;
            }
        }
        self.b.seal_all_blocks();
        self.b.finalize(self.cfg);
        self.missing.into_values().collect()
    }

    /// Makes a block's code from here on, in the state `k`.
    fn start(&mut self, b: Block, at: At, k: Known) {
        self.b.switch_to_block(b);
        (self.frame, self.general, self.ip) = at;
        self.keep_popped = self.frames[self.frame].steps.keep;
        self.k = k;
        (self.last, self.status, self.ah) = (None, None, None);
        self.b.set_srcloc(ir::SourceLoc::new(self.ip));
    }

    /// The instructions from a block's first one to one that has a block of its own, or a jump.
    fn run(&mut self, at: At) {
        self.start(self.blocks[&at], at, self.want(at));
        let steps = self.frames[self.frame].steps.clone();
        let mut n = steps.at[&at.2];
        if self.frames[self.frame].heads.contains(&at.2) {
            self.poll();
        }
        loop {
            let s = &steps.v[n];
            self.ip = s.i.ip32();
            self.out = self.frames[self.frame].out[n];
            let live = self.frames[self.frame].into[n];
            // the guest instruction of the code made from here (`jit::guest_at`: profiles by
            // instruction)
            self.b.set_srcloc(ir::SourceLoc::new(self.ip));
            let ends = match unsupported(&s.i) {
                Some(why) => {
                    // inlined: the callee's own (it lies on a path its function never takes here:
                    // the callee is counted for it, not every caller)
                    if self.frame == 0 {
                        self.missing.insert(self.ip, why);
                    }
                    self.sync(ALL);
                    let x = self.iconst(I32, self.ip as i64);
                    self.b.ins().call(self.refs.unimpl, &[self.cpu, x]);
                    self.b.ins().return_(&[]);
                    true
                }
                None => self.insn(s, live),
            };
            if ends {
                return;
            }
            if !self.cached {
                self.store_places(self.k.st);
                self.store_top(self.k.d);
                self.k.ok = 0;
            }
            let next = s.i.next_ip32();
            match steps.at.get(&next) {
                Some(&k)
                    if !self.frames[self.frame].leaders.contains(&next)
                        && !self.blocks.contains_key(&(self.frame, self.general, next)) =>
                {
                    n = k;
                }
                _ => {
                    self.goto(next);
                    return;
                }
            }
        }
    }

    /// At a loop head: let another guest thread run if one is waiting for its turn.
    fn poll(&mut self) {
        let ptr = self.cfg.pointer_type();
        let at = self.b.ins().symbol_value(ptr, self.refs.poll);
        let v = self.b.ins().load(I32, mf(), at, 0);
        let (slow, on) = (self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(slow);
        self.b.ins().brif(v, slow, &[], on, &[]);
        self.b.switch_to_block(slow);
        // the state stays in its variables: nothing reads a waiting thread's registers, and
        // storing them made every flag live at every loop head (all computed in each pass)
        self.b.ins().call(self.refs.yield_, &[self.cpu]);
        self.b.ins().jump(on, &[]);
        self.b.switch_to_block(on);
    }

    /// One instruction (`live`: before it); true if it ended its block (jump, return, trap).
    fn insn(&mut self, step: &Step, live: u16) -> bool {
        use Mnemonic::*;
        let i = &step.i;
        let m = i.mnemonic();
        match i.flow_control() {
            FlowControl::ConditionalBranch
            | FlowControl::UnconditionalBranch
            | FlowControl::IndirectBranch => {
                return self.jump_insn(step);
            }
            FlowControl::Call | FlowControl::IndirectCall => {
                match step.kind {
                    Kind::Ftol => self.ftol(),
                    Kind::Call(Some(t)) => {
                        if let (0, Some(&site)) = (self.frame, self.sites.get(&i.ip32())) {
                            self.inline_call(i, site);
                            return true;
                        }
                        let v = self.iconst(I32, t as i64);
                        self.call_to(step, v, Some(t), live);
                    }
                    _ => {
                        let v = if direct_target(i).is_some() { self.rel_target(i) } else { self.rd(i, 0, 4) };
                        self.call_to(step, v, None, live);
                    }
                }
                return false;
            }
            FlowControl::Return => {
                let n = if i.op_count() > 0 { i.immediate16() as i64 } else { 0 };
                let sp = self.reg(ESP);
                let sp = self.b.ins().iadd_imm_s(sp, 4 + n);
                self.set_reg(ESP, sp);
                // an inlined function's: on in its caller, the state in its variables
                if let Some(next) = self.frames[self.frame].ret {
                    self.frame = 0;
                    self.goto(next);
                    return true;
                }
                self.sync(live);
                self.b.ins().return_(&[]);
                return true;
            }
            _ => {}
        }
        if matches!(m, Int3 | Hlt | Ud2 | Int | Into) {
            self.trap(i.ip32(), TRAP_INT);
            return true;
        }
        if x87::is_x87(m) {
            self.x87(step);
            return false;
        }
        if is_setcc(i) {
            let c = self.cond(i.condition_code());
            self.wr(i, 0, c);
            return false;
        }
        if is_cmovcc(i) {
            let c = self.cond(i.condition_code());
            let n = op_size(i, 0);
            let (old, new) = (self.rd(i, 0, n), self.rd(i, 1, n));
            let v = self.b.ins().select(c, new, old);
            self.wr(i, 0, v);
            return false;
        }
        match m {
            Nop | Wait | Pause | Cli | Sti => {}
            Push | Pop
                if i.op0_kind() == OpKind::Register && i.op0_register().is_segment_register() =>
            {
                // a flat selector; what is popped is dropped
                if m == Push {
                    let v = self.iconst(I32, selector(i.op0_register()));
                    self.push32(v);
                } else {
                    self.pop32();
                }
            }
            Mov if i.op0_kind() == OpKind::Register && i.op0_register().is_segment_register() => {}
            Mov if i.op1_kind() == OpKind::Register && i.op1_register().is_segment_register() => {
                let n = op_size(i, 0);
                let v = self.iconst(ty(n), selector(i.op1_register()));
                self.wr(i, 0, v);
            }
            Mov => {
                let v = self.rd(i, 1, op_size(i, 0));
                self.wr(i, 0, v);
            }
            Movzx | Movsx => {
                let v = self.rd(i, 1, op_size(i, 1));
                let t = ty(op_size(i, 0));
                let v = if m == Movzx {
                    self.b.ins().uextend(t, v)
                } else {
                    self.b.ins().sextend(t, v)
                };
                self.wr(i, 0, v);
            }
            Lea => {
                let a = self.addr(i);
                let v = if op_size(i, 0) == 2 {
                    self.b.ins().ireduce(I16, a)
                } else {
                    a
                };
                self.wr(i, 0, v);
            }
            Add | Adc | Sub | Sbb | Cmp | And | Or | Xor | Test => self.alu(i, m),
            Inc | Dec => {
                let n = op_size(i, 0);
                let x = self.rd(i, 0, n);
                let r = if m == Inc {
                    self.b.ins().iadd_imm_s(x, 1)
                } else {
                    self.b.ins().iadd_imm_s(x, -1)
                };
                let min = (1u64 << (8 * n - 1)) as i64;
                let o = self
                    .b
                    .ins()
                    .icmp_imm_u(IntCC::Equal, if m == Inc { r } else { x }, min);
                self.set_flag(self.of, o);
                self.set_zsp(r);
                self.last = Some(Last::Value { r, logic: false });
                self.wr(i, 0, r);
            }
            Neg => {
                let n = op_size(i, 0);
                let x = self.rd(i, 0, n);
                let r = self.b.ins().ineg(x);
                let c = self.b.ins().icmp_imm_u(IntCC::NotEqual, x, 0);
                let o = self
                    .b
                    .ins()
                    .icmp_imm_u(IntCC::Equal, x, (1u64 << (8 * n - 1)) as i64);
                self.set_flag(self.cf, c);
                self.set_flag(self.of, o);
                self.set_zsp(r);
                self.wr(i, 0, r);
            }
            Not => {
                let x = self.rd(i, 0, op_size(i, 0));
                let r = self.b.ins().bnot(x);
                self.wr(i, 0, r);
            }
            Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr => self.shift(i, m),
            Shld | Shrd => self.shxd(i, m),
            Push => {
                let n = op_size(i, 0);
                if n == 2 && !matches!(i.op0_kind(), OpKind::Immediate8to16 | OpKind::Immediate16) {
                    let v = self.rd(i, 0, 2);
                    let sp = self.reg(4);
                    let sp = self.b.ins().iadd_imm_s(sp, -2);
                    self.set_reg(4, sp);
                    self.store(sp, v);
                } else {
                    let v = self.rd(i, 0, 4);
                    self.push32(v);
                }
            }
            Pop => {
                if op_size(i, 0) == 2 {
                    let sp = self.reg(4);
                    let v = self.load(sp, 2);
                    let sp2 = self.b.ins().iadd_imm_s(sp, 2);
                    self.set_reg(4, sp2);
                    self.wr(i, 0, v);
                } else {
                    let v = self.pop32();
                    self.wr(i, 0, v);
                }
            }
            Pushad => {
                let s = self.reg(4);
                for k in [0, 1, 2, 3] {
                    let v = self.reg(k);
                    self.push32(v);
                }
                self.push32(s);
                for k in [5, 6, 7] {
                    let v = self.reg(k);
                    self.push32(v);
                }
            }
            Popad => {
                for k in [7, 6, 5] {
                    let v = self.pop32();
                    self.set_reg(k, v);
                }
                let sp = self.reg(4);
                let sp = self.b.ins().iadd_imm_s(sp, 4); // the saved esp is skipped
                self.set_reg(4, sp);
                for k in [3, 2, 1, 0] {
                    let v = self.pop32();
                    self.set_reg(k, v);
                }
            }
            // the 16-bit forms: the low halves only, the upper halves are kept on popa
            Pusha => {
                let s = self.reg(4);
                for k in [0, 1, 2, 3, 4, 5, 6, 7] {
                    let v = if k == 4 { s } else { self.reg(k) };
                    let v = self.b.ins().ireduce(I16, v);
                    let sp = self.reg(4);
                    let sp = self.b.ins().iadd_imm_s(sp, -2);
                    self.set_reg(4, sp);
                    self.store(sp, v);
                }
            }
            Popa => {
                for k in [7, 6, 5, 4, 3, 2, 1, 0] {
                    let sp = self.reg(4);
                    if k != 4 {
                        let v = self.load(sp, 2);
                        let v = self.b.ins().uextend(I32, v);
                        let old = self.reg(k);
                        let hi = self.b.ins().band_imm_u(old, 0xffff_0000);
                        let v = self.b.ins().bor(hi, v);
                        self.set_reg(k, v);
                    }
                    let sp = self.b.ins().iadd_imm_s(sp, 2); // the saved sp is skipped
                    self.set_reg(4, sp);
                }
            }
            Pushfd | Pushf => {
                let df = self
                    .b
                    .ins()
                    .load(I8, mf(), self.cpu, offset_of!(Cpu, df) as i32);
                let mut v = self.iconst(I32, 0x202);
                for (var, bit) in [
                    (self.cf, 0),
                    (self.pf, 2),
                    (self.zf, 6),
                    (self.sf, 7),
                    (self.of, 11),
                ] {
                    let f = self.flag(var);
                    let f = self.b.ins().uextend(I32, f);
                    let f = self.b.ins().ishl_imm_u(f, bit);
                    v = self.b.ins().bor(v, f);
                }
                let d = self.b.ins().uextend(I32, df);
                let d = self.b.ins().ishl_imm_u(d, 10);
                v = self.b.ins().bor(v, d);
                if m == Pushf {
                    // 16 bits (Watcom's CPU check: whether div changed the flags)
                    let v = self.b.ins().ireduce(I16, v);
                    let sp = self.reg(4);
                    let sp = self.b.ins().iadd_imm_s(sp, -2);
                    self.set_reg(4, sp);
                    self.store(sp, v);
                } else {
                    for (field, bit) in [(offset_of!(Cpu, ac), 18), (offset_of!(Cpu, id), 21)] {
                        let f = self.b.ins().load(I8, mf(), self.cpu, field as i32);
                        let f = self.b.ins().uextend(I32, f);
                        let f = self.b.ins().ishl_imm_u(f, bit);
                        v = self.b.ins().bor(v, f);
                    }
                    self.push32(v);
                }
            }
            Popfd | Popf => {
                let v = if m == Popf {
                    let sp = self.reg(4);
                    let v = self.load(sp, 2);
                    let sp = self.b.ins().iadd_imm_s(sp, 2);
                    self.set_reg(4, sp);
                    self.b.ins().uextend(I32, v)
                } else {
                    self.pop32()
                };
                for (var, bit) in [
                    (self.cf, 0),
                    (self.pf, 2),
                    (self.zf, 6),
                    (self.sf, 7),
                    (self.of, 11),
                ] {
                    let f = self.bit8(v, bit);
                    self.set_flag(var, f);
                }
                let d = self.bit8(v, 10);
                self.b
                    .ins()
                    .store(mf(), d, self.cpu, offset_of!(Cpu, df) as i32);
                // AC and ID are in the upper half, which popf leaves
                if m == Popfd {
                    for (field, bit) in [(offset_of!(Cpu, ac), 18), (offset_of!(Cpu, id), 21)] {
                        let f = self.bit8(v, bit);
                        self.b.ins().store(mf(), f, self.cpu, field as i32);
                    }
                }
            }
            Lahf => {
                let mut v = self.iconst(I32, 0x200);
                for (var, bit) in [(self.cf, 8), (self.pf, 10), (self.zf, 14), (self.sf, 15)] {
                    let f = self.flag(var);
                    let f = self.b.ins().uextend(I32, f);
                    let f = self.b.ins().ishl_imm_u(f, bit);
                    v = self.b.ins().bor(v, f);
                }
                let a = self.reg(0);
                let a = self.b.ins().band_imm_u(a, !0xff00u32 as i64);
                let a = self.b.ins().bor(a, v);
                self.set_reg(0, a);
            }
            Sahf => {
                let a = self.reg(0);
                for (var, bit) in [(self.cf, 8), (self.pf, 10), (self.zf, 14), (self.sf, 15)] {
                    let f = self.bit8(a, bit);
                    self.set_flag(var, f);
                }
                // a compare's condition codes: C0 to CF, C2 to PF, C3 to ZF
                if let Some(ah) = self.ah.filter(|ah| ah.known & 0x45 == 0x45) {
                    let val = ah.val.map(|v| v & 1 | (v & 4) >> 1 | (v & 0x40) >> 4);
                    self.set_compared(ah.a, ah.b, val, 0b111);
                }
            }
            Clc | Stc => {
                let v = self.iconst(I8, (m == Stc) as i64);
                self.set_flag(self.cf, v);
            }
            Cmc => {
                let c = self.flag(self.cf);
                let c = self.b.ins().bxor_imm_u(c, 1);
                self.set_flag(self.cf, c);
            }
            Cld | Std => {
                let v = self.iconst(I8, (m == Std) as i64);
                self.b
                    .ins()
                    .store(mf(), v, self.cpu, offset_of!(Cpu, df) as i32);
            }
            Xchg => {
                let n = op_size(i, 0);
                let (x, y) = (self.rd(i, 0, n), self.rd(i, 1, n));
                self.wr(i, 0, y);
                self.wr(i, 1, x);
            }
            Bswap => {
                let x = self.rd(i, 0, 4);
                let v = self.b.ins().bswap(x);
                self.wr(i, 0, v);
            }
            Bsf | Bsr => {
                // the lowest/highest set bit's index; a zero source leaves the destination
                let x = self.rd(i, 1, 4);
                let old = self.rd(i, 0, 4);
                let n = if m == Bsf {
                    self.b.ins().ctz(x)
                } else {
                    let z = self.b.ins().clz(x);
                    let k = self.iconst(I32, 31);
                    self.b.ins().isub(k, z)
                };
                let zero = self.b.ins().icmp_imm_u(IntCC::Equal, x, 0);
                let v = self.b.ins().select(zero, old, n);
                self.wr(i, 0, v);
                self.set_flag(self.zf, zero);
            }
            Bt | Bts | Btr | Btc => self.bit_test(i, m),
            Cdq => {
                let a = self.reg(0);
                let v = self.b.ins().sshr_imm_u(a, 31);
                self.set_reg(2, v);
            }
            Cwde => {
                let a = self.read_reg(Register::AX);
                let v = self.b.ins().sextend(I32, a);
                self.set_reg(0, v);
            }
            Cbw => {
                let a = self.read_reg(Register::AL);
                let v = self.b.ins().sextend(I16, a);
                self.write_reg(Register::AX, v);
            }
            Cwd => {
                let a = self.read_reg(Register::AX);
                let v = self.b.ins().sshr_imm_u(a, 15);
                self.write_reg(Register::DX, v);
            }
            Les | Lds => {
                // the selector after the offset is dropped: segments are flat
                let v = self.rd(i, 1, 4);
                self.wr(i, 0, v);
            }
            Aam => {
                // ah = al / imm, al = al % imm (Watcom's number formatting)
                let al = self.read_reg(Register::AL);
                let n = self.b.ins().iconst(I8, i.immediate8() as i64);
                let q = self.b.ins().udiv(al, n);
                let r = self.b.ins().urem(al, n);
                self.write_reg(Register::AH, q);
                self.write_reg(Register::AL, r);
                self.set_zsp(r);
            }
            Xlatb => {
                let (b, al) = (self.reg(3), self.read_reg(Register::AL));
                let al = self.b.ins().uextend(I32, al);
                let a = self.b.ins().iadd(b, al);
                let v = self.load(a, 1);
                self.write_reg(Register::AL, v);
            }
            Mul | Imul if i.op_count() == 1 => self.mul1(i, m == Imul),
            Imul => {
                let n = op_size(i, 0);
                let (a, b) = if i.op_count() == 2 {
                    (self.rd(i, 0, n), self.rd(i, 1, n))
                } else {
                    (self.rd(i, 1, n), self.rd(i, 2, n))
                };
                let (a64, b64) = (self.b.ins().sextend(I64, a), self.b.ins().sextend(I64, b));
                let p = self.b.ins().imul(a64, b64);
                let r = self.b.ins().ireduce(ty(n), p);
                let back = self.b.ins().sextend(I64, r);
                let o = self.b.ins().icmp(IntCC::NotEqual, p, back);
                self.set_flag(self.cf, o);
                self.set_flag(self.of, o);
                self.wr(i, 0, r);
            }
            Div | Idiv => self.div(i, m == Idiv),
            Leave => {
                let bp = self.reg(5);
                self.set_reg(4, bp);
                let v = self.pop32();
                self.set_reg(5, v);
            }
            Enter => {
                let bp = self.reg(5);
                self.push32(bp);
                let sp = self.reg(4);
                self.set_reg(5, sp);
                let sp = self.b.ins().iadd_imm_s(sp, -(i.immediate16() as i64));
                self.set_reg(4, sp);
            }
            Movd | Movq | Movntq => self.mmx_move(i),
            Emms => {} // MMX and x87 registers are kept apart
            _ if mmx::is_mmx(m) => self.mmx(i),
            // hardware ports: the game polls the gameport (0x201); nothing is connected
            In => {
                let v = self.iconst(
                    ty(op_size(i, 0)),
                    -1i64 & ((1i64 << (8 * op_size(i, 0))) - 1),
                );
                self.wr(i, 0, v);
            }
            Out => {}
            Insb | Insw | Insd => {
                let n = i.memory_size().size() as u32;
                let v = self.iconst(ty(n), (1i64 << (8 * n)) - 1);
                let di = self.reg(7);
                self.store(di, v);
                let df = self
                    .b
                    .ins()
                    .load(I8, mf(), self.cpu, offset_of!(Cpu, df) as i32);
                let df = self.b.ins().uextend(I32, df);
                let step = self.b.ins().imul_imm_u(df, -2 * n as i64);
                let step = self.b.ins().iadd_imm_s(step, n as i64);
                let di = self.b.ins().iadd(di, step);
                self.set_reg(7, di);
            }
            Cpuid => self.helper(self.refs.cpuid, None, 0b1111),
            Rdtsc => self.helper(self.refs.rdtsc, None, 0b0101),
            _ => {
                let (kind, size) = match m {
                    Movsb => (0, 1),
                    Movsw => (0, 2),
                    Movsd => (0, 4),
                    Stosb => (1, 1),
                    Stosw => (1, 2),
                    Stosd => (1, 4),
                    Lodsb => (2, 1),
                    Lodsw => (2, 2),
                    Lodsd => (2, 4),
                    Scasb => (3, 1),
                    Scasw => (3, 2),
                    Scasd => (3, 4),
                    Cmpsb => (4, 1),
                    Cmpsw => (4, 2),
                    Cmpsd => (4, 4),
                    _ => panic!("{m:?} passed the support check but has no lifting"),
                };
                let rep = if i.has_repne_prefix() {
                    2
                } else if i.has_rep_prefix() || i.has_repe_prefix() {
                    1
                } else {
                    0
                };
                let op = kind | size << 4 | rep << 8;
                if rep == 1 && kind <= 1 {
                    self.rep_move(kind == 0, size as u32, op);
                } else if rep == 0 && kind <= 1 {
                    self.move_one(kind == 0, size as u32);
                } else {
                    self.helper(self.refs.string, Some(op), 0b1100_0011);
                }
            }
        }
        false
    }

    /// movd/movq/movntq between MMX registers (`Cpu::mm`), general registers and memory.
    fn mmx_move(&mut self, i: &Instruction) {
        let n = if i.mnemonic() == Mnemonic::Movd { 4 } else { 8 };
        let mm =
            |r: Register| (offset_of!(Cpu, mm) + 8 * (r.number() - Register::MM0.number())) as i32;
        let v = match i.op_kind(1) {
            OpKind::Register if i.op1_register().is_mm() => {
                let v = self.b.ins().load(I64, mf(), self.cpu, mm(i.op1_register()));
                if n == 4 {
                    self.b.ins().ireduce(I32, v)
                } else {
                    v
                }
            }
            _ => self.rd(i, 1, n),
        };
        match i.op_kind(0) {
            OpKind::Register if i.op0_register().is_mm() => {
                let v = if n == 4 {
                    self.b.ins().uextend(I64, v)
                } else {
                    v
                };
                self.b.ins().store(mf(), v, self.cpu, mm(i.op0_register()));
            }
            _ => self.wr(i, 0, v),
        }
    }

    fn bit8(&mut self, v: Value, bit: i64) -> Value {
        let s = self.b.ins().ushr_imm_u(v, bit);
        let s = self.b.ins().band_imm_u(s, 1);
        self.b.ins().ireduce(I8, s)
    }

    fn jump_insn(&mut self, step: &Step) -> bool {
        let i = &step.i;
        let next = i.next_ip32();
        if direct_target(i).is_some() && self.smc.imm.contains_key(&i.ip32()) {
            // a branch whose offset the game rewrites: the target is only known at run time
            let t = self.rel_target(i);
            let far = self.b.create_block();
            match self.branch_cond(i) {
                Some((c, not)) => {
                    let n = self.edge(next);
                    let (yes, no) = if not { (n, far) } else { (far, n) };
                    self.b.ins().brif(c, yes, &[], no, &[]);
                }
                None => {
                    self.b.ins().jump(far, &[]);
                }
            }
            self.b.switch_to_block(far);
            let all: Vec<u32> = self.frames[self.frame].steps.v.iter().map(|s| s.i.ip32()).collect();
            self.jump_table(t, &all);
            return true;
        }
        if let Some(t) = direct_target(i) {
            match self.branch_cond(i) {
                Some((c, not)) => {
                    let (t, n) = (self.edge(t), self.edge(next));
                    let (yes, no) = if not { (n, t) } else { (t, n) };
                    self.b.ins().brif(c, yes, &[], no, &[]);
                }
                None => self.goto(t),
            }
            return true;
        }
        // through a register or memory
        let t = self.rd(i, 0, 4);
        let steps = self.frames[self.frame].steps.clone();
        match steps.tables.get(&i.ip32()) {
            Some(targets) => self.jump_table(t, targets),
            // tail jump through a pointer (import thunks, function pointers)
            None => self.exit_to(t, None, ALL),
        }
        true
    }

    /// Jump to one of `targets`; to another address through dispatch.
    fn jump_table(&mut self, t: Value, targets: &[u32]) {
        let mut sw = Switch::new();
        for &a in targets {
            let b = self.edge(a);
            sw.set_entry(a as u128, b);
        }
        let other = self.b.create_block();
        sw.emit(&mut self.b, t, other);
        self.b.switch_to_block(other);
        self.exit_to(t, None, ALL);
    }

    /// next + the rewritten offset of a jump or call
    fn rel_target(&mut self, i: &Instruction) -> Value {
        let off = self.dyn_imm(i, 4).unwrap();
        self.b.ins().iadd_imm_s(off, i.next_ip32() as i64)
    }

    /// When a direct branch is taken (None: always; true: when the value is 0), updating ecx for
    /// loop.
    fn branch_cond(&mut self, i: &Instruction) -> Option<(Value, bool)> {
        use Mnemonic::*;
        Some(match i.mnemonic() {
            Jmp => return None,
            Loop | Loope | Loopne => {
                let c = self.reg(1);
                let c = self.b.ins().iadd_imm_s(c, -1);
                self.set_reg(1, c);
                let mut go = self.b.ins().icmp_imm_u(IntCC::NotEqual, c, 0);
                if i.mnemonic() != Loop {
                    let z = self.flag(self.zf);
                    let z = if i.mnemonic() == Loopne {
                        self.b.ins().bxor_imm_u(z, 1)
                    } else {
                        z
                    };
                    go = self.b.ins().band(go, z);
                }
                (go, false)
            }
            Jecxz | Jcxz => {
                let c = if i.mnemonic() == Jecxz {
                    self.reg(1)
                } else {
                    self.read_reg(Register::CX)
                };
                (self.b.ins().icmp_imm_u(IntCC::Equal, c, 0), false)
            }
            _ => self.cond2(i.condition_code()),
        })
    }

    fn alu(&mut self, i: &Instruction, m: Mnemonic) {
        use Mnemonic::*;
        let n = op_size(i, 0);
        if m == Xor
            && i.op0_kind() == OpKind::Register
            && i.op1_kind() == OpKind::Register
            && i.op0_register() == i.op1_register()
        {
            let z = self.iconst(ty(n), 0);
            self.wr(i, 0, z);
            self.zero_flags(&[self.cf, self.of, self.sf]);
            let one = self.iconst(I8, 1);
            self.set_flag(self.zf, one);
            self.set_flag(self.pf, one);
            self.last = Some(Last::Value { r: z, logic: true });
            return;
        }
        let (x, y) = (self.rd(i, 0, n), self.rd(i, 1, n));
        let r = match m {
            Add | Adc => {
                let mut r = self.b.ins().iadd(x, y);
                let cin = self.flag(self.cf);
                if m == Adc {
                    let c = if n == 1 {
                        cin
                    } else {
                        self.b.ins().uextend(ty(n), cin)
                    };
                    r = self.b.ins().iadd(r, c);
                    let le = self.b.ins().icmp(IntCC::UnsignedLessThanOrEqual, r, x);
                    let lt = self.b.ins().icmp(IntCC::UnsignedLessThan, r, x);
                    let c = self.b.ins().select(cin, le, lt);
                    self.set_flag(self.cf, c);
                } else {
                    let c = self.b.ins().icmp(IntCC::UnsignedLessThan, r, x);
                    self.set_flag(self.cf, c);
                }
                let (a, b) = (self.b.ins().bxor(x, r), self.b.ins().bxor(y, r));
                let t = self.b.ins().band(a, b);
                let o = self.msb(t);
                self.set_flag(self.of, o);
                r
            }
            Sub | Sbb | Cmp => {
                let mut r = self.b.ins().isub(x, y);
                let cin = self.flag(self.cf);
                if m == Sbb {
                    let c = if n == 1 {
                        cin
                    } else {
                        self.b.ins().uextend(ty(n), cin)
                    };
                    r = self.b.ins().isub(r, c);
                    let le = self.b.ins().icmp(IntCC::UnsignedLessThanOrEqual, x, y);
                    let lt = self.b.ins().icmp(IntCC::UnsignedLessThan, x, y);
                    let c = self.b.ins().select(cin, le, lt);
                    self.set_flag(self.cf, c);
                } else {
                    let c = self.b.ins().icmp(IntCC::UnsignedLessThan, x, y);
                    self.set_flag(self.cf, c);
                }
                let (a, b) = (self.b.ins().bxor(x, y), self.b.ins().bxor(x, r));
                let t = self.b.ins().band(a, b);
                let o = self.msb(t);
                self.set_flag(self.of, o);
                r
            }
            _ => {
                let r = match m {
                    And | Test => self.b.ins().band(x, y),
                    Or => self.b.ins().bor(x, y),
                    _ => self.b.ins().bxor(x, y),
                };
                self.zero_flags(&[self.cf, self.of]);
                r
            }
        };
        self.set_zsp(r);
        self.last = match m {
            Cmp | Sub => Some(Last::Sub { x, y, r }),
            And | Or | Xor | Test => Some(Last::Value { r, logic: true }),
            Add => Some(Last::Value { r, logic: false }),
            _ => None,
        };
        let ah = self.ah;
        if !matches!(m, Cmp | Test) {
            self.wr(i, 0, r);
        }
        if let Some(ah) = ah {
            self.compared_ah(i, m, ah);
        }
    }

    /// `test ah, n` and the like after `fnstsw ax`: the flags, for each way the FPU's last compare
    /// may have come out, so that the jump behind it is made from the compare itself.
    fn compared_ah(&mut self, i: &Instruction, m: Mnemonic, ah: Ah) {
        use Mnemonic::*;
        if i.op0_kind() != OpKind::Register || i.op1_kind() == OpKind::Register || i.op1_kind() == OpKind::Memory {
            return;
        }
        if self.smc.imm.contains_key(&i.ip32()) {
            return;
        }
        let n = i.immediate(1) as u32;
        let n = match i.op0_register() {
            Register::AH if m != Test || n & 0xff == n => n & 0xff,
            // test ax, 4100h
            Register::AX | Register::EAX if m == Test && n & 0xffff_00ff == 0 => n >> 8,
            _ => return,
        } as u8;
        let flags = |v: u8, cf: bool, of: bool, high: bool| {
            // PF is of the lowest byte: 0 where AH is not it
            let parity = high || v.count_ones() % 2 == 0;
            cf as u8 | (parity as u8) << 1 | ((v == 0) as u8) << 2 | ((v >> 7) & (!high) as u8) << 3 | (of as u8) << 4
        };
        let high = i.op0_register() != Register::AH;
        match m {
            Test | And if n & !ah.known == 0 => {
                let val = ah.val.map(|v| flags(v & n, false, false, high));
                self.set_compared(ah.a, ah.b, val, 0x1f);
                if m == And {
                    self.ah = Some(Ah { known: 0xff, val: ah.val.map(|v| v & n), ..ah });
                }
            }
            Cmp if ah.known == 0xff => {
                let val = ah.val.map(|v| {
                    let r = v.wrapping_sub(n);
                    flags(r, v < n, (v ^ n) & (v ^ r) & 0x80 != 0, false)
                });
                self.set_compared(ah.a, ah.b, val, 0x1f);
            }
            _ => {}
        }
    }

    /// Shifts and rotates. A count of 0 (after masking to 5 bits) changes nothing, flags
    /// included, so computed results are selected by `k != 0`.
    fn shift(&mut self, i: &Instruction, m: Mnemonic) {
        use Mnemonic::*;
        let n = op_size(i, 0);
        let w = 8 * n as i64;
        let t = ty(n);
        let k = match i.op1_kind() {
            OpKind::Register => {
                let c = self.read_reg(i.op1_register());
                let c = self.b.ins().uextend(I32, c);
                self.b.ins().band_imm_u(c, 31)
            }
            _ if self.smc.imm.contains_key(&i.ip32()) => {
                let c = self.dyn_imm(i, 4).unwrap();
                self.b.ins().band_imm_u(c, 31)
            }
            _ => {
                let c = (i.immediate(1) & 31) as i64;
                if c == 0 {
                    return;
                }
                self.iconst(I32, c)
            }
        };
        let x = self.rd(i, 0, n);
        let xz = if n == 4 {
            x
        } else {
            self.b.ins().uextend(I32, x)
        };
        let xs = if n == 4 {
            x
        } else {
            self.b.ins().sextend(I32, x)
        };
        let k1 = self.b.ins().iadd_imm_s(k, -1);
        let one32 = |l: &mut Self, v: Value| {
            let v = l.b.ins().band_imm_u(v, 1);
            l.b.ins().ireduce(I8, v)
        };
        let reduce = |l: &mut Self, v: Value| if n == 4 { v } else { l.b.ins().ireduce(t, v) };
        let (r, cf, of, zsp) = match m {
            Shl | Sal => {
                let r32 = self.b.ins().ishl(xz, k);
                let r = reduce(self, r32);
                let wk = self.iconst(I32, w);
                let wk = self.b.ins().isub(wk, k);
                let c = self.b.ins().ushr(xz, wk);
                let mut c = one32(self, c);
                if n != 4 {
                    let fits = self
                        .b
                        .ins()
                        .icmp_imm_u(IntCC::UnsignedLessThanOrEqual, k, w);
                    let z = self.iconst(I8, 0);
                    c = self.b.ins().select(fits, c, z);
                }
                let s = self.msb(r);
                let o = self.b.ins().bxor(s, c);
                (r, c, o, true)
            }
            Shr => {
                let r32 = self.b.ins().ushr(xz, k);
                let r = reduce(self, r32);
                let c = self.b.ins().ushr(xz, k1);
                let c = one32(self, c);
                let o = self.msb(x);
                (r, c, o, true)
            }
            Sar => {
                let r32 = self.b.ins().sshr(xs, k);
                let r = reduce(self, r32);
                let c = self.b.ins().sshr(xs, k1);
                let c = one32(self, c);
                let o = self.iconst(I8, 0);
                (r, c, o, true)
            }
            Rcl | Rcr => {
                // rotate the (w+1)-bit value CF:x in 64 bits
                let cin = self.flag(self.cf);
                let cin = self.b.ins().uextend(I64, cin);
                let cin = self.b.ins().ishl_imm_u(cin, w);
                let x64 = self.b.ins().uextend(I64, xz);
                let v = self.b.ins().bor(cin, x64);
                let k64 = self.b.ins().uextend(I64, k);
                let kk = self.b.ins().urem_imm_u(k64, w + 1);
                let inv = self.iconst(I64, w + 1);
                let inv = self.b.ins().isub(inv, kk);
                let (a, b) = if m == Rcl {
                    (self.b.ins().ishl(v, kk), self.b.ins().ushr(v, inv))
                } else {
                    (self.b.ins().ushr(v, kk), self.b.ins().ishl(v, inv))
                };
                let v = self.b.ins().bor(a, b);
                let r = self.b.ins().ireduce(t, v);
                let c = self.b.ins().ushr_imm_u(v, w);
                let c = self.b.ins().band_imm_u(c, 1);
                let c = self.b.ins().ireduce(I8, c);
                let s = self.msb(r);
                let o = if m == Rcl {
                    self.b.ins().bxor(s, c)
                } else {
                    let r2 = self.b.ins().ushr_imm_u(r, w - 2);
                    let r2 = self.b.ins().band_imm_u(r2, 1);
                    let b2 = if n == 1 {
                        r2
                    } else {
                        self.b.ins().ireduce(I8, r2)
                    };
                    self.b.ins().bxor(s, b2)
                };
                (r, c, o, false)
            }
            _ => {
                let kk = self.b.ins().band_imm_u(k, w - 1);
                let kk = if n == 4 {
                    kk
                } else {
                    self.b.ins().ireduce(t, kk)
                };
                let r = if m == Rol {
                    self.b.ins().rotl(x, kk)
                } else {
                    self.b.ins().rotr(x, kk)
                };
                let s = self.msb(r);
                if m == Rol {
                    let lo = self.b.ins().band_imm_u(r, 1);
                    let c = if n == 1 {
                        lo
                    } else {
                        self.b.ins().ireduce(I8, lo)
                    };
                    let o = self.b.ins().bxor(s, c);
                    (r, c, o, false)
                } else {
                    let r2 = self.b.ins().ushr_imm_u(r, w - 2);
                    let r2 = self.b.ins().band_imm_u(r2, 1);
                    let b2 = if n == 1 {
                        r2
                    } else {
                        self.b.ins().ireduce(I8, r2)
                    };
                    let o = self.b.ins().bxor(s, b2);
                    (r, s, o, false)
                }
            }
        };
        let nz = self.b.ins().icmp_imm_u(IntCC::NotEqual, k, 0);
        let pick = |l: &mut Self, new: Value, old: Value| l.b.ins().select(nz, new, old);
        let r = pick(self, r, x);
        self.wr(i, 0, r);
        let old_cf = self.flag(self.cf);
        let v = pick(self, cf, old_cf);
        self.set_flag(self.cf, v);
        let old_of = self.flag(self.of);
        let v = pick(self, of, old_of);
        self.set_flag(self.of, v);
        if zsp {
            let (oz, os, op) = (self.flag(self.zf), self.flag(self.sf), self.flag(self.pf));
            self.set_zsp(r);
            let (nzf, nsf, npf) = (self.flag(self.zf), self.flag(self.sf), self.flag(self.pf));
            let v = pick(self, nzf, oz);
            self.set_flag(self.zf, v);
            let v = pick(self, nsf, os);
            self.set_flag(self.sf, v);
            let v = pick(self, npf, op);
            self.set_flag(self.pf, v);
        }
    }

    fn shxd(&mut self, i: &Instruction, m: Mnemonic) {
        let k = match i.op_kind(2) {
            OpKind::Register => {
                let c = self.read_reg(i.op_register(2));
                let c = self.b.ins().uextend(I32, c);
                self.b.ins().band_imm_u(c, 31)
            }
            _ if self.smc.imm.contains_key(&i.ip32()) => {
                let c = self.dyn_imm(i, 4).unwrap();
                self.b.ins().band_imm_u(c, 31)
            }
            _ => {
                let c = (i.immediate(2) & 31) as i64;
                if c == 0 {
                    return;
                }
                self.iconst(I32, c)
            }
        };
        let n = op_size(i, 0);
        let (x, y) = (self.rd(i, 0, n), self.rd(i, 1, n));
        let c32 = self.iconst(I32, 32);
        let inv = self.b.ins().isub(c32, k);
        let (r, c) = if n == 2 {
            // 16 bits (QMixer's plain mixing): the pair as one dword, shifted as a whole
            // (counts above 16 are undefined on the CPU)
            let (x32, y32) = (self.b.ins().uextend(I32, x), self.b.ins().uextend(I32, y));
            if m == Mnemonic::Shld {
                let hi = self.b.ins().ishl_imm_u(x32, 16);
                let t = self.b.ins().bor(hi, y32);
                let s = self.b.ins().ishl(t, k);
                let s = self.b.ins().ushr_imm_u(s, 16);
                (self.b.ins().ireduce(I16, s), self.b.ins().ushr(t, inv))
            } else {
                let hi = self.b.ins().ishl_imm_u(y32, 16);
                let t = self.b.ins().bor(hi, x32);
                let s = self.b.ins().ushr(t, k);
                let k1 = self.b.ins().iadd_imm_s(k, -1);
                (self.b.ins().ireduce(I16, s), self.b.ins().ushr(t, k1))
            }
        } else if m == Mnemonic::Shld {
            let (a, b) = (self.b.ins().ishl(x, k), self.b.ins().ushr(y, inv));
            let c = self.b.ins().ushr(x, inv);
            (self.b.ins().bor(a, b), c)
        } else {
            let (a, b) = (self.b.ins().ushr(x, k), self.b.ins().ishl(y, inv));
            let k1 = self.b.ins().iadd_imm_s(k, -1);
            let c = self.b.ins().ushr(x, k1);
            (self.b.ins().bor(a, b), c)
        };
        let c = self.b.ins().band_imm_u(c, 1);
        let c = self.b.ins().ireduce(I8, c);
        let nz = self.b.ins().icmp_imm_u(IntCC::NotEqual, k, 0);
        let r = self.b.ins().select(nz, r, x);
        self.wr(i, 0, r);
        let old = [
            self.flag(self.cf),
            self.flag(self.of),
            self.flag(self.zf),
            self.flag(self.sf),
            self.flag(self.pf),
        ];
        self.set_flag(self.cf, c);
        let z = self.iconst(I8, 0);
        self.set_flag(self.of, z);
        self.set_zsp(r);
        for (var, o) in [self.cf, self.of, self.zf, self.sf, self.pf]
            .into_iter()
            .zip(old)
        {
            let new = self.flag(var);
            let v = self.b.ins().select(nz, new, o);
            self.set_flag(var, v);
        }
    }

    fn bit_test(&mut self, i: &Instruction, m: Mnemonic) {
        use Mnemonic::*;
        let update = |l: &mut Self, x: Value, bit: Value| -> Option<Value> {
            match m {
                Bts => Some(l.b.ins().bor(x, bit)),
                Btr => {
                    let nb = l.b.ins().bnot(bit);
                    Some(l.b.ins().band(x, nb))
                }
                Btc => Some(l.b.ins().bxor(x, bit)),
                _ => None,
            }
        };
        if i.op0_kind() == OpKind::Memory && i.op1_kind() == OpKind::Register {
            // a register bit offset addresses a bit string: it can reach past the dword
            let nreg = self.read_reg(i.op1_register());
            let nv = if self.b.func.dfg.value_type(nreg) == I32 {
                nreg
            } else {
                self.b.ins().sextend(I32, nreg)
            };
            let base = self.addr(i);
            let word = self.b.ins().sshr_imm_u(nv, 5);
            let word = self.b.ins().ishl_imm_u(word, 2);
            let p = self.b.ins().iadd(base, word);
            let k = self.b.ins().band_imm_u(nv, 31);
            let x = self.load(p, 4);
            let one = self.iconst(I32, 1);
            let bit = self.b.ins().ishl(one, k);
            let c = self.b.ins().ushr(x, k);
            let c = self.b.ins().band_imm_u(c, 1);
            let c = self.b.ins().ireduce(I8, c);
            self.set_flag(self.cf, c);
            if let Some(v) = update(self, x, bit) {
                self.store(p, v);
            }
            return;
        }
        let n = op_size(i, 0);
        let x = self.rd(i, 0, n);
        let k = self.rd(i, 1, n);
        let k = self.b.ins().band_imm_u(k, 8 * n as i64 - 1);
        let one = self.iconst(ty(n), 1);
        let bit = self.b.ins().ishl(one, k);
        let c = self.b.ins().ushr(x, k);
        let c = self.b.ins().band_imm_u(c, 1);
        let c = if n == 1 {
            c
        } else {
            self.b.ins().ireduce(I8, c)
        };
        self.set_flag(self.cf, c);
        if let Some(v) = update(self, x, bit) {
            self.wr(i, 0, v);
        }
    }

    fn mul1(&mut self, i: &Instruction, signed: bool) {
        let n = op_size(i, 0);
        let v = self.rd(i, 0, n);
        if n == 1 {
            let a = self.read_reg(Register::AL);
            let ext = |l: &mut Self, x: Value| {
                if signed {
                    l.b.ins().sextend(I16, x)
                } else {
                    l.b.ins().uextend(I16, x)
                }
            };
            let (a, v) = (ext(self, a), ext(self, v));
            let p = self.b.ins().imul(a, v);
            self.write_reg(Register::AX, p);
            let lo = self.b.ins().ireduce(I8, p);
            let back = ext(self, lo);
            let o = self.b.ins().icmp(IntCC::NotEqual, p, back);
            self.set_flag(self.cf, o);
            self.set_flag(self.of, o);
        } else if n == 2 {
            // DX:AX = AX * r/m16 (QMixer's plain mixing)
            let a = self.read_reg(Register::AX);
            let ext = |l: &mut Self, x: Value| if signed { l.b.ins().sextend(I32, x) } else { l.b.ins().uextend(I32, x) };
            let (a, v) = (ext(self, a), ext(self, v));
            let p = self.b.ins().imul(a, v);
            let lo = self.b.ins().ireduce(I16, p);
            let hi = self.b.ins().ushr_imm_u(p, 16);
            let hi = self.b.ins().ireduce(I16, hi);
            self.write_reg(Register::AX, lo);
            self.write_reg(Register::DX, hi);
            let back = ext(self, lo);
            let o = self.b.ins().icmp(IntCC::NotEqual, p, back);
            self.set_flag(self.cf, o);
            self.set_flag(self.of, o);
        } else {
            let a = self.reg(0);
            let lo = self.b.ins().imul(a, v);
            let hi = if signed {
                self.b.ins().smulhi(a, v)
            } else {
                self.b.ins().umulhi(a, v)
            };
            self.set_reg(0, lo);
            self.set_reg(2, hi);
            let o = if signed {
                let s = self.b.ins().sshr_imm_u(lo, 31);
                self.b.ins().icmp(IntCC::NotEqual, hi, s)
            } else {
                self.b.ins().icmp_imm_u(IntCC::NotEqual, hi, 0)
            };
            self.set_flag(self.cf, o);
            self.set_flag(self.of, o);
        }
    }

    fn div(&mut self, i: &Instruction, signed: bool) {
        let n = op_size(i, 0);
        let d = self.rd(i, 0, n);
        // division by zero: the event handler reports it and may stop (the default one
        // exits); if it returns, the division goes on by 1. A PlayStation's division by zero
        // does not trap: ports from there may divide by a depth that is exactly 0 (Nuclear
        // Strike's projection), `Game::div_by_zero_goes_on`.
        let zero = self.b.ins().icmp_imm_u(IntCC::Equal, d, 0);
        let (bad, ok) = (self.b.create_block(), self.b.create_block());
        self.b.ins().brif(zero, bad, &[], ok, &[]);
        self.b.switch_to_block(bad);
        // the registers for the report only: flags, TOP and the x87 cache stay as they are
        self.store_regs(0xff);
        let (a, k) = (
            self.iconst(I32, i.ip32() as i64),
            self.iconst(I32, TRAP_DIV0),
        );
        self.b.ins().call(self.refs.trap, &[self.cpu, a, k]);
        let stop = self
            .b
            .ins()
            .load(I32, mf(), self.cpu, offset_of!(Cpu, stop) as i32);
        let out = self.b.create_block();
        self.b.ins().brif(stop, out, &[], ok, &[]);
        self.b.switch_to_block(out);
        self.b.ins().return_(&[]);
        self.b.switch_to_block(ok);
        let one = self.iconst(ty(n), 1);
        let d = self.b.ins().select(zero, one, d);
        let (wide, half) = match n {
            1 => (I16, I8),
            2 => (I32, I16),
            _ => (I64, I32),
        };
        let x = match n {
            1 => self.read_reg(Register::AX),
            _ => {
                let (hi, lo) = if n == 2 {
                    (self.read_reg(Register::DX), self.read_reg(Register::AX))
                } else {
                    (self.reg(2), self.reg(0))
                };
                let (hi, lo) = (
                    self.b.ins().uextend(wide, hi),
                    self.b.ins().uextend(wide, lo),
                );
                let hi = self.b.ins().ishl_imm_u(hi, 8 * n as i64);
                self.b.ins().bor(hi, lo)
            }
        };
        let dw = if signed {
            self.b.ins().sextend(wide, d)
        } else {
            self.b.ins().uextend(wide, d)
        };
        let (q, r) = if signed {
            (self.b.ins().sdiv(x, dw), self.b.ins().srem(x, dw))
        } else {
            (self.b.ins().udiv(x, dw), self.b.ins().urem(x, dw))
        };
        let (q, r) = (self.b.ins().ireduce(half, q), self.b.ins().ireduce(half, r));
        match n {
            1 => {
                self.write_reg(Register::AL, q);
                self.write_reg(Register::AH, r);
            }
            2 => {
                self.write_reg(Register::AX, q);
                self.write_reg(Register::DX, r);
            }
            _ => {
                self.set_reg(0, q);
                self.set_reg(2, r);
            }
        }
    }
}

/// eax..edi -> 0..7 for any size of the register
fn gpr(r: Register) -> usize {
    r.full_register32() as usize - Register::EAX as usize
}
