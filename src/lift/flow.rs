//! What is known about a function before its code is made: where each x87 register lies at every
//! instruction, which registers and flags the `Cpu` does not have yet, which flags anybody reads.
//!
//! - The x87 stack: a compiler's code has the same depth at an instruction whichever way it was
//!   reached. So ST(k) is a fixed "place" (relative to `Lifter::base`), and the places are
//!   variables over the whole function (`x87.rs`). Where the ways do differ, `Lifter::conform`
//!   settles it on the way.
//! - `Known` is only what is assumed at an instruction; `Lifter::edge` compares it with what is
//!   so where a jump is made. A wrong guess here costs time, not correctness. The flags are the
//!   exception: what `live` leaves out is not computed.

use crate::discover::{Code, Func, Program, direct_target};
use iced_x86::{
    FlowControl, Instruction, InstructionInfoFactory, MemorySize, Mnemonic, OpAccess, OpKind, Register,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

/// A set of what an instruction reads or writes: CF, PF, ZF, SF, OF (bits 0 to 4), the x87
/// condition codes (bit 5), the registers eax..edi (bits 8 to 15).
pub const ALL_FLAGS: u16 = 0x3f;
pub const CC: u16 = 0x20;
pub const REGS: u16 = 0xff00;
pub const ALL: u16 = ALL_FLAGS | REGS;

/// `Known::mt`: the `Cpu`'s TOP is out of date.
pub const NO_TOP: u8 = 0xff;

/// The state before an instruction. Places are numbered 0 to 7: place p is the physical register
/// (base + p) & 7.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Known {
    /// ST(0)'s place
    pub d: u8,
    /// the place the `Cpu`'s TOP stands for, or `NO_TOP`
    pub mt: u8,
    /// places whose variable holds the register's value; the others are read from the `Cpu` when
    /// they are needed
    pub ok: u8,
    /// of those, the ones whose value the `Cpu` may lack
    pub st: u8,
    /// places with a float's value, held as one (`Lifter::stf`); for one not in `ok` it is what
    /// the `Cpu`'s is expected to be, tested when it is read
    pub f: u8,
    /// registers and flags the `Cpu` may lack
    pub regs: u8,
    pub flags: u8,
    /// the control word is known to say 24 bits, to nearest
    pub near: bool,
}

impl Known {
    pub fn place(&self, k: u32) -> u8 {
        (self.d + k as u8) & 7
    }
    /// ST(0) popped: what it held is gone (`keep`: it may be read again, `Steps::keep`).
    pub fn pop(&mut self, keep: bool) {
        if !keep {
            let p = !(1 << self.place(0));
            self.ok &= p;
            self.st &= p;
            self.f &= p;
        }
        self.d = (self.d + 1) & 7;
    }
    /// Both ways' state in one; false if nothing changed. The depths are the same.
    fn meet(&mut self, o: &Known) -> bool {
        let ok = self.ok & o.ok;
        let new = Known {
            d: self.d,
            mt: if self.mt == o.mt { self.mt } else { NO_TOP },
            ok,
            st: (self.st | o.st) & ok,
            f: self.f & o.f,
            regs: self.regs | o.regs,
            flags: self.flags | o.flags,
            near: self.near & o.near,
        };
        let changed = new != *self;
        *self = new;
        changed
    }
}

/// Where an instruction leaves the function.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Out {
    No,
    Ret,
    /// to another function
    To(u32),
    /// through a register or memory, or a trap
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Other,
    /// a call of the function there, or of what a pointer says
    Call(Option<u32>),
    /// a call of `_ftol` (`is_ftol`)
    Ftol,
}

pub struct Step {
    pub i: Instruction,
    pub kind: Kind,
    /// flags and registers read, and those wholly written
    pub uses: u16,
    pub defs: u16,
    /// registers written, in part too
    pub regs: u8,
    /// the steps that may follow (`Steps::tables` has a table's)
    pub succ: [Option<usize>; 2],
    pub out: Out,
    /// `fld qword` and the like of a constant that is a float's value: that float
    pub single: Option<f32>,
}

pub struct Steps {
    pub v: Vec<Step>,
    pub at: HashMap<u32, usize>,
    /// a jump table's targets
    pub tables: HashMap<u32, Vec<u32>>,
    /// has x87 instructions
    pub x87: bool,
    /// has `fdecstp`: a popped register may be read again
    pub keep: bool,
    /// has a branch whose target the game rewrites: every instruction may be reached from it
    pub any: bool,
}

/// The C runtime's `_ftol` as Intel's compiler wrote it (0x7a1400): with SSE `cvttsd2si`, without
/// it a rounding to nearest corrected afterwards. A quarter of all calls in the world.
pub fn is_ftol(code: &mut Code, f: &Func) -> bool {
    use Mnemonic::*;
    const WAY: [Mnemonic; 9] = [Mov, Lea, And, Test, Je, Fstp, Movsd, Cvttsd2si, Ret];
    let mut a = f.entry;
    WAY.iter().all(|&m| {
        let Some(i) = code.at(a) else { return false };
        a = i.next_ip32();
        i.mnemonic() == m
            && (m != Cvttsd2si || i.op0_register() == Register::EAX)
            && (m != Ret || i.op_count() == 0)
            && (m != Fstp || i.memory_size() == MemorySize::Float64)
    })
}

fn flag_set(bits: u32) -> u16 {
    use iced_x86::RflagsBits as R;
    [R::CF, R::PF, R::ZF, R::SF, R::OF]
        .iter()
        .enumerate()
        .filter(|(_, b)| bits & **b != 0)
        .fold(0, |s, (k, _)| s | 1 << k)
}

/// The flags an instruction reads and writes. A shift or rotate by a count that may be 0, and a
/// repeated comparison (cmps, scas), may leave the flags it sets (reads them too).
fn flags_of(i: &Instruction) -> (u16, u16) {
    use Mnemonic::*;
    let mut uses = flag_set(i.rflags_read());
    let mut defs = flag_set(i.rflags_modified());
    let m = i.mnemonic();
    if matches!(m, Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr | Shld | Shrd) {
        let last = i.op_count() - 1;
        let sure = matches!(i.op_kind(last), OpKind::Immediate8) && i.immediate8() & 0x1f != 0;
        if !sure {
            uses |= defs;
        }
    }
    // comparing with ecx 0 compares nothing and leaves them too (`xor eax, eax; repe cmpsb`)
    if matches!(m, Cmpsb | Cmpsw | Cmpsd | Scasb | Scasw | Scasd) && (i.has_repe_prefix() || i.has_repne_prefix()) {
        uses |= defs;
    }
    match m {
        Fcom | Fcomp | Fucom | Fucomp | Ficom | Ficomp | Fcompp | Fucompp | Ftst | Fninit => defs |= CC,
        Fnstsw | Fnstenv | Fnsave => uses |= CC,
        // what goes to `rt_x87`: it may keep them
        _ if super::x87::is_x87(m) && super::x87::is_helper(i) => uses |= CC,
        _ => {}
    }
    (uses, defs)
}

impl Steps {
    pub fn new(f: &Func, code: &mut Code, smc: &crate::smc::Smc, ftols: &HashSet<u32>, info: &mut InstructionInfoFactory) -> Steps {
        let has = |a: u32| f.ins.contains(&a);
        let mut s = Steps {
            v: Vec::with_capacity(f.ins.len()),
            at: HashMap::with_capacity(f.ins.len()),
            tables: HashMap::new(),
            x87: false,
            keep: false,
            any: false,
        };
        let index: HashMap<u32, usize> = f.ins.iter().enumerate().map(|(k, &a)| (a, k)).collect();
        for &a in &f.ins {
            let i = code.at(a).unwrap();
            let next = i.next_ip32();
            let (mut uses, mut defs) = flags_of(&i);
            let on = |t: u32| if has(t) { (Some(t), Out::No) } else { (None, Out::To(t)) };
            let mut kind = Kind::Other;
            let rewritten = smc.imm.contains_key(&a);
            let target = direct_target(&i);
            let (mut succ, mut out) = match i.flow_control() {
                FlowControl::Next => {
                    let (n, o) = on(next);
                    ([n, None], o)
                }
                FlowControl::Call | FlowControl::IndirectCall => {
                    let t = target.filter(|_| !rewritten);
                    kind = if t.is_some_and(|t| ftols.contains(&t)) { Kind::Ftol } else { Kind::Call(t) };
                    let (n, o) = on(next);
                    ([n, None], o)
                }
                FlowControl::ConditionalBranch | FlowControl::UnconditionalBranch if rewritten => {
                    s.any = true;
                    let n = (i.flow_control() == FlowControl::ConditionalBranch).then(|| on(next).0).flatten();
                    ([n, None], Out::Unknown)
                }
                FlowControl::ConditionalBranch => {
                    let (t, o) = on(target.unwrap_or(next));
                    let (n, o2) = on(next);
                    ([n, t], if o != Out::No { o } else { o2 })
                }
                FlowControl::UnconditionalBranch => match target {
                    Some(t) => {
                        let (t, o) = on(t);
                        ([t, None], o)
                    }
                    None => ([None, None], Out::Unknown),
                },
                FlowControl::IndirectBranch => {
                    if let Some(t) = f.tables.get(&a) {
                        let mut t = t.clone();
                        t.sort_unstable();
                        t.dedup();
                        s.tables.insert(a, t);
                    }
                    ([None, None], Out::Unknown)
                }
                FlowControl::Return => ([None, None], Out::Ret),
                _ => {
                    uses = ALL;
                    ([None, None], Out::Unknown)
                }
            };
            if super::unsupported(&i).is_some() {
                // reported when it runs, and the function left
                uses = ALL;
                (succ, out) = ([None, None], Out::Unknown);
            }
            if out == Out::Unknown {
                uses |= ALL;
            }
            let mut regs = 0u8;
            for u in info.info(&i).used_registers() {
                use OpAccess::*;
                let r = u.register();
                if !r.full_register32().is_gpr32() {
                    continue;
                }
                let k = super::gpr(r);
                if matches!(u.access(), Read | CondRead | ReadWrite | ReadCondWrite) {
                    uses |= 0x100 << k;
                }
                if matches!(u.access(), Write | CondWrite | ReadWrite | ReadCondWrite) {
                    regs |= 1 << k;
                }
                if u.access() == Write && r.is_gpr32() {
                    defs |= 0x100 << k;
                }
            }
            match kind {
                // (`Analysis` adds what a direct call's function reads)
                Kind::Call(None) => uses |= REGS,
                // eax the integer, edx its upper half, ecx rubbish
                Kind::Ftol => {
                    regs |= 7;
                    defs |= 0x700 | (ALL_FLAGS & !CC);
                }
                _ => {}
            }
            let m = i.mnemonic();
            s.x87 |= super::x87::is_x87(m) || kind == Kind::Ftol;
            s.keep |= m == Mnemonic::Fdecstp;
            let single = Some(()).filter(|_| {
                super::x87::is_x87(m)
                    && i.op_count() > 0
                    && i.op0_kind() == OpKind::Memory
                    && i.memory_size() == MemorySize::Float64
                    && i.memory_base() == Register::None
                    && i.memory_index() == Register::None
                    && !smc.disp.contains_key(&a)
            });
            let single = single.and_then(|_| {
                let at = i.memory_displacement32();
                let s = code.img.sections.iter().find(|s| s.va <= at && at + 8 <= s.va + s.vsize)?;
                if s.name != ".rdata" {
                    return None;
                }
                let x = f64::from_le_bytes(code.img.read(at, 8)?.try_into().ok()?);
                (((x as f32) as f64).to_bits() == x.to_bits() && !x.is_nan()).then_some(x as f32)
            });
            s.at.insert(a, s.v.len());
            let at = |t: u32| index[&t];
            s.v.push(Step { i, kind, uses, defs, regs, succ: succ.map(|t| t.map(at)), out, single });
        }
        s
    }

    pub fn get(&self, a: u32) -> Option<&Step> {
        self.at.get(&a).map(|&k| &self.v[k])
    }

    fn successors(&self, s: &Step, mut to: impl FnMut(usize)) {
        s.succ.iter().flatten().for_each(|&t| to(t));
        if !self.tables.is_empty()
            && let Some(t) = self.tables.get(&s.i.ip32())
        {
            t.iter().filter_map(|t| self.at.get(t)).for_each(|&t| to(t));
        }
    }
}

/// What a function does as its callers see it.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Summary {
    /// flags and registers it reads that its caller set (or keeps for it)
    pub entry: u16,
    /// flags and registers its callers may read after it
    pub ret: u16,
    /// how far ST(0)'s place moves: 7 (-1) for one that returns a float
    pub net: u8,
    /// what it returns in ST(0) may be a float's value (guessed; tested where it matters)
    pub single: bool,
}

/// The whole program's functions, for lifting any of them.
pub struct Analysis {
    pub steps: BTreeMap<u32, Rc<Steps>>,
    pub sums: HashMap<u32, Summary>,
}

impl Analysis {
    pub fn new(prog: &Program, code: &mut Code, smc: &crate::smc::Smc, hooked: &HashSet<u32>) -> Analysis {
        let mut info = InstructionInfoFactory::new();
        let ftols: HashSet<u32> =
            prog.fns.iter().filter(|(a, f)| !hooked.contains(a) && is_ftol(code, f)).map(|(&a, _)| a).collect();
        let steps: BTreeMap<u32, Rc<Steps>> =
            prog.fns.iter().map(|(&a, f)| (a, Rc::new(Steps::new(f, code, smc, &ftols, &mut info)))).collect();
        let mut an = Analysis { steps, sums: HashMap::new() };
        an.sums = prog.fns.keys().map(|&a| (a, Summary { single: true, ..Default::default() })).collect();
        an.live(prog, hooked);
        an.x87(prog);
        an
    }

    /// Liveness over calls and returns: what a function reads before it writes it, what is read
    /// after a direct call of it. Compiled code passes no flags; hand-written code (the C
    /// runtime's long arithmetic and maths) may, by direct calls. Through a pointer, and from the
    /// host, none are expected. Registers: all may be read after a return (ecx only where a
    /// direct call's code does: no calling convention returns anything there).
    fn live(&mut self, prog: &Program, hooked: &HashSet<u32>) {
        const ECX: u16 = 0x200;
        let mut callers: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&a, s) in &self.steps {
            for x in &s.v {
                if let (Kind::Call(Some(t)), _) | (_, Out::To(t)) = (x.kind, x.out) {
                    callers.entry(t).or_default().push(a);
                }
            }
        }
        callers.values_mut().for_each(|c| c.dedup());
        for (a, e) in &mut self.sums {
            e.ret = if callers.contains_key(a) { REGS & !ECX } else { REGS };
            // a hook is the host's: it may read any register
            e.entry = if hooked.contains(a) { REGS } else { 0 };
        }
        let mut work: Vec<u32> = prog.fns.keys().copied().collect();
        let mut queued: HashSet<u32> = work.iter().copied().collect();
        while let Some(a) = work.pop() {
            queued.remove(&a);
            let s = self.steps[&a].clone();
            let ret = self.sums[&a].ret;
            let (into, out) = live(&s, ret, &self.sums);
            let mut again = |t: u32| {
                if queued.insert(t) {
                    work.push(t);
                }
            };
            for (k, x) in s.v.iter().enumerate() {
                let (t, l) = match (x.kind, x.out) {
                    (Kind::Call(Some(t)), _) => (t, out[k]),
                    (_, Out::To(t)) => (t, ret),
                    _ => continue,
                };
                if let Some(e) = self.sums.get_mut(&t)
                    && e.ret & l != l
                {
                    e.ret |= l;
                    again(t);
                }
            }
            let first = s.at.get(&a).map_or(ALL, |&k| into[k]);
            let e = self.sums.get_mut(&a).unwrap();
            if e.entry | first != e.entry {
                e.entry |= first;
                callers.get(&a).into_iter().flatten().for_each(|&c| again(c));
            }
        }
    }

    /// How each function leaves the x87 stack: a few rounds, as they call each other.
    fn x87(&mut self, prog: &Program) {
        for _ in 0..6 {
            let mut changed = false;
            for (&a, f) in &prog.fns {
                let s = &self.steps[&a];
                let calls = |s: &Steps| {
                    s.v.iter().any(|s| match (s.kind, s.out) {
                        (Kind::Call(Some(t)), _) | (_, Out::To(t)) => self.sums.get(&t).is_some_and(|c| c.net != 0),
                        _ => false,
                    })
                };
                if !s.x87 && !calls(s) {
                    continue;
                }
                let flow = flow(s, f.entry, Known::default(), true, &self.sums, &HashMap::new());
                let Some(r) = flow.ret else { continue };
                let e = self.sums.get_mut(&a).unwrap();
                let new = Summary { net: r.d, single: r.f & 1 << r.d != 0, ..*e };
                changed |= new != *e;
                *e = new;
            }
            if !changed {
                break;
            }
        }
    }
}

/// What is live before and after each step: read by a later one before it is written. Flags were
/// computed after every instruction that sets them, where only a branch reads a few: in loops
/// each became a block parameter Cranelift keeps, all computed in every pass (parity by popcnt,
/// sign, overflow). `ret`: what is read after the function returns.
pub fn live(s: &Steps, ret: u16, sums: &HashMap<u32, Summary>) -> (Vec<u16>, Vec<u16>) {
    let sum = |t: u32| sums.get(&t).map_or(ALL, |c| c.entry);
    let own: Vec<(u16, u16)> = s
        .v
        .iter()
        .map(|x| {
            let mut uses = x.uses;
            match x.out {
                Out::Ret => uses |= ret,
                Out::To(t) => uses |= ret | sum(t),
                _ => {}
            }
            if let Kind::Call(Some(t)) = x.kind {
                uses |= sum(t);
            }
            (uses, x.defs)
        })
        .collect();
    let mut into = vec![0u16; s.v.len()];
    let mut out = vec![0u16; s.v.len()];
    loop {
        let mut changed = false;
        for k in (0..s.v.len()).rev() {
            let mut o = 0;
            s.successors(&s.v[k], |t| o |= into[t]);
            let l = own[k].0 | (o & !own[k].1);
            if (o, l) != (out[k], into[k]) {
                (out[k], into[k]) = (o, l);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (into, out)
}

/// What `flow` found.
#[derive(Default, Clone)]
pub struct Flow {
    /// the state before each step
    pub at: Vec<Option<Known>>,
    /// the state after its returns
    pub ret: Option<Known>,
    /// the depths differ somewhere
    pub conflict: bool,
    /// something in it depends on the control word
    pub modes: bool,
}

/// A function lifted into its caller, as `flow` needs it.
pub struct Inner {
    pub entry: u32,
    pub steps: Rc<Steps>,
}

/// The state before every step of a function, from `start` at its entry. `modes`: results are
/// floats, as under Direct3D's control word (`Lifter::near`); else every register is a double.
/// `inner`: the calls lifted in place, by their address.
pub fn flow(s: &Steps, entry: u32, start: Known, modes: bool, sums: &HashMap<u32, Summary>, inner: &HashMap<u32, Rc<Inner>>) -> Flow {
    let mut fl = Flow { at: vec![None; s.v.len()], ..Default::default() };
    let mut work: Vec<(usize, Known)> = s.at.get(&entry).map(|&k| (k, start)).into_iter().collect();
    let mut seed = 0;
    loop {
        while let Some((n, k)) = work.pop() {
            let step = &s.v[n];
            let k = match &mut fl.at[n] {
                new @ None => {
                    *new = Some(k);
                    k
                }
                Some(old) if old.d != k.d => {
                    fl.conflict = true;
                    continue;
                }
                Some(old) => {
                    if !old.meet(&k) {
                        continue;
                    }
                    *old
                }
            };
            let mut sim = Sim { k, keep: s.keep, modes, needs: false };
            match inner.get(&step.i.ip32()) {
                Some(c) => {
                    let f = flow(&c.steps, c.entry, at_inner(k), modes, sums, &HashMap::new());
                    sim.needs |= f.modes;
                    fl.conflict |= f.conflict;
                    match f.ret {
                        Some(r) => sim.k = r,
                        None => continue,
                    }
                }
                None => sim.step(s, step, sums),
            }
            fl.modes |= sim.needs;
            if step.out == Out::Ret {
                match &mut fl.ret {
                    None => fl.ret = Some(sim.k),
                    Some(r) if r.d != sim.k.d => fl.conflict = true,
                    Some(r) => {
                        r.meet(&sim.k);
                    }
                }
            }
            s.successors(step, |t| work.push((t, sim.k)));
        }
        // code nothing here leads to
        while seed < s.v.len() && fl.at[seed].is_some() {
            seed += 1;
        }
        if seed == s.v.len() {
            break;
        }
        work.push((seed, Known::default()));
    }
    fl
}

/// The state at the entry of a function lifted in place: its return address was pushed.
pub fn at_inner(k: Known) -> Known {
    Known { regs: k.regs | 1 << super::ESP, ..k }
}

/// Follows what one instruction does to the state, as the lifter's code for it will.
struct Sim {
    k: Known,
    keep: bool,
    modes: bool,
    needs: bool,
}

impl Sim {
    fn read(&mut self, k: u32) -> bool {
        let p = self.k.place(k);
        self.k.ok |= 1 << p;
        self.k.f & 1 << p != 0
    }
    fn write(&mut self, k: u32, single: bool) {
        let p = self.k.place(k);
        self.k.ok |= 1 << p;
        self.k.st |= 1 << p;
        self.k.f = self.k.f & !(1 << p) | ((single && self.modes) as u8) << p;
    }
    fn push(&mut self, single: bool) {
        self.k.d = (self.k.d + 7) & 7;
        self.write(0, single);
    }
    fn pop(&mut self) {
        self.k.pop(self.keep);
    }
    /// The result depends on the control word: known from here on (`Lifter::near`).
    fn needs(&mut self) {
        self.needs = true;
        self.k.near = self.modes;
    }

    fn step(&mut self, all: &Steps, s: &Step, sums: &HashMap<u32, Summary>) {
        self.k.regs |= s.regs;
        self.k.flags |= (s.defs & ALL_FLAGS) as u8;
        match s.kind {
            Kind::Ftol => {
                self.read(0);
                self.pop();
            }
            Kind::Call(t) => {
                let (net, single) = effect(all, s, t, self.k.d, sums);
                self.k = after_call(self.k, net, single && self.modes);
            }
            Kind::Other if super::x87::is_x87(s.i.mnemonic()) => self.x87(s),
            Kind::Other => {}
        }
    }

    fn x87(&mut self, s: &Step) {
        use Mnemonic::*;
        let i = &s.i;
        let m = i.mnemonic();
        let sti = |k: u32| i.op_register(k).number() as u32 - Register::ST0.number() as u32;
        let mem0 = i.op_count() > 0 && i.op0_kind() == OpKind::Memory;
        let size = i.memory_size();
        if super::x87::is_helper(i) {
            self.k = super::x87::after_helper(m, self.k);
            return;
        }
        match m {
            Fld if mem0 => self.push(size == MemorySize::Float32 || s.single.is_some()),
            Fld => {
                let f = self.read(sti(0));
                self.push(f);
            }
            Fild => self.push(size == MemorySize::Int16),
            Fld1 | Fldz => self.push(true),
            Fldpi | Fldl2e | Fldl2t | Fldlg2 | Fldln2 => self.push(false),
            Fst | Fstp => {
                let f = self.read(0);
                if !mem0 {
                    if sti(0) != 0 {
                        self.write(sti(0), f);
                    }
                } else if size == MemorySize::Float32 && !f {
                    self.needs();
                }
                if m == Fstp {
                    self.pop();
                }
            }
            Fist | Fistp | Fisttp => {
                self.read(0);
                self.needs();
                if m != Fist {
                    self.pop();
                }
            }
            Fxch => {
                let (a, b) = (self.read(0), self.read(sti(1)));
                self.write(0, b);
                self.write(sti(1), a);
            }
            Fadd | Faddp | Fiadd | Fsub | Fsubp | Fisub | Fsubr | Fsubrp | Fisubr | Fmul | Fmulp | Fimul | Fdiv
            | Fdivp | Fidiv | Fdivr | Fdivrp | Fidivr => {
                let dst = if mem0 {
                    0
                } else if i.op_count() == 0 {
                    1
                } else {
                    sti(0)
                };
                self.read(0);
                if !mem0 && i.op_count() > 1 {
                    self.read(sti(1));
                }
                self.read(dst);
                self.write(dst, true);
                self.needs();
                if matches!(m, Faddp | Fsubp | Fsubrp | Fmulp | Fdivp | Fdivrp) {
                    self.pop();
                }
            }
            Fchs | Fabs => {
                let f = self.read(0);
                self.write(0, f);
            }
            Frndint => {
                let f = self.read(0);
                self.write(0, f);
                self.needs();
            }
            Fsqrt => {
                self.read(0);
                self.write(0, true);
                self.needs();
            }
            Fcom | Fcomp | Fucom | Fucomp | Ficom | Ficomp | Fcompp | Fucompp | Ftst | Fcomi | Fcomip | Fucomi
            | Fucomip => {
                self.read(0);
                if m != Ftst && !mem0 && i.op_count() == 0 {
                    self.read(1);
                }
                if !mem0 && i.op_count() > 0 {
                    self.read(sti(i.op_count() - 1));
                }
                match m {
                    Fcompp | Fucompp => {
                        self.pop();
                        self.pop();
                    }
                    Fcomp | Fucomp | Ficomp | Fcomip | Fucomip => self.pop(),
                    _ => {}
                }
            }
            Fninit => {
                self.k = Known { ok: 0, st: 0, f: 0, mt: self.k.d, near: false, ..self.k };
            }
            Fldcw => self.k.near = false,
            Fincstp => self.k.d = (self.k.d + 1) & 7,
            Fdecstp => self.k.d = (self.k.d + 7) & 7,
            _ => {}
        }
    }
}

/// The state after a call that is not lifted in place: everything is in the `Cpu`, and a value
/// returned in ST(0) is read at once.
pub fn after_call(k: Known, net: u8, single: bool) -> Known {
    let d = (k.d + net) & 7;
    let (ok, f) = match net {
        7 => (1 << d, k.f & !(1 << d) | (single as u8) << d),
        1 => (0, k.f & !(1 << k.d)),
        0 => (0, k.f),
        _ => (0, 0),
    };
    Known { d, mt: d, ok, st: 0, f, regs: 0, flags: 0, near: false }
}

/// How the call `s` moves ST(0)'s place, and whether what it returns there is taken as a float.
/// Through a pointer, or from the host, it is guessed from the code behind it: something that
/// reads ST(0) while the function has nothing on the stack (`d` 0).
pub fn effect(all: &Steps, s: &Step, t: Option<u32>, d: u8, sums: &HashMap<u32, Summary>) -> (u8, bool) {
    use Mnemonic::*;
    if let Some(c) = t.and_then(|t| sums.get(&t)) {
        return (c.net, c.single);
    }
    if d != 0 {
        return (0, true);
    }
    let mut at = all.at.get(&s.i.next_ip32()).copied();
    for _ in 0..16 {
        let Some(n) = at.map(|k| &all.v[k]) else { break };
        let i = &n.i;
        let m = i.mnemonic();
        if super::x87::is_x87(m) {
            let sti = |k: u32| i.op_register(k) == Register::ST0;
            let reads = match m {
                Fld => i.op0_kind() != OpKind::Memory,
                Fild | Fld1 | Fldz | Fldpi | Fldl2e | Fldl2t | Fldlg2 | Fldln2 | Fninit | Fnstcw | Fldcw | Fnclex | Fnstsw => false,
                // `fstp st(0)`: a result nobody wants
                Fstp if i.op0_kind() != OpKind::Memory => sti(0),
                _ => true,
            };
            return (if reads { 7 } else { 0 }, true);
        }
        match n.succ {
            [t @ Some(_), None] if n.kind == Kind::Other => at = t,
            _ => break,
        }
    }
    (0, true)
}
