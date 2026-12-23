//! x87 code as a compiler of 1999 writes it (floats in memory, compares with fnstsw and
//! `test ah`, values kept on the stack over branches and calls, functions returning in ST0,
//! integer conversions) under Direct3D's control word (24 bits, to nearest) and others: the
//! registers held in values (`lift::X87_CACHE`) give, bit for bit, what the FPU's registers in
//! memory and `rt_fpu_round` give for every operation. Needs no game files.

mod common;

use common::{Guest, Rng, SCRATCH, Snippet, TEXT};
use iced_x86::IcedError;
use iced_x86::code_asm::*;
use std::cell::RefCell;

#[derive(Clone, Copy, Debug)]
enum Op {
    /// fld dword [in + 4 j]
    Load(u32),
    /// fld qword of the doubles
    LoadD(u32),
    /// fild dword / word of the integers
    LoadI(u32),
    LoadW(u32),
    One,
    Zero,
    Dup(u32),
    Xch(u32),
    /// 0 add, 1 sub, 2 subr, 3 mul, 4 div, 5 divr with a float in memory
    Mem(u32, u32),
    /// the same with a double in memory
    MemD(u32, u32),
    /// st(0) op= st(i), or st(i) op= st(0)
    St(u32, u32, bool),
    /// st(i) op= st(0), pop
    StP(u32, u32),
    Chs,
    Abs,
    /// fabs, fsqrt
    Root,
    Store(u32),
    StorePop(u32),
    StoreD(u32),
    PopTo(u32),
    /// fcom dword [in + 4 j]; fnstsw ax; test ah, mask; jcc over a store of st(0): the masks and
    /// jumps compilers use
    If(u32, u32, u32),
    /// the same with st(i), and the loser replaced (min and max)
    Pick(u32, u32),
    /// fcom st(i); fnstsw ax; sahf; jcc
    Sahf(u32, u32),
    /// one value more on one way, taken off again later
    Uneven(u32),
    /// a call: 0 returns a float, 1 a double, 2 nothing (it uses the stack itself), 3 takes st(0)
    /// and returns another
    Call(u32),
    /// fist of a copy
    Int(u32),
    /// a branch that depends on the pass
    Turn(u32),
    /// fnstsw word [out]
    Status(u32),
    /// fldcw of control word j
    Cw(u32),
}

const FLOATS: u32 = 0;
const DOUBLES: u32 = 128;
const INTS: u32 = 256;
const CWS: u32 = 320;
const OUT: u32 = 512;

thread_local! {
    static PROG: RefCell<Vec<Op>> = const { RefCell::new(Vec::new()) };
}

fn sti(i: u32) -> AsmRegisterSt {
    [st0, st1, st2, st3, st4, st5, st6, st7][i as usize]
}

fn at(k: u64) -> u64 {
    TEXT as u64 + 16 * k
}

/// 0: st0 = [ebx] * [ebx + 4]
fn ret_float(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.fld(dword_ptr(ebx))?;
    a.fmul(dword_ptr(ebx + 4))?;
    a.ret()
}

/// 1: st0 = the double at [ebx + DOUBLES], as it is
fn ret_double(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.fld(qword_ptr(ebx + DOUBLES))?;
    a.ret()
}

/// 2: [ebx + 8] += [ebx + 12] (halved, so that it stays finite)
fn no_result(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.fld(dword_ptr(ebx + 8))?;
    a.fadd(dword_ptr(ebx + 12))?;
    a.fstp(dword_ptr(ebx + 8))?;
    a.ret()
}

/// 3: st0 = |st0| + [ebx]
fn on_top(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.fabs()?;
    a.fadd(dword_ptr(ebx))?;
    a.ret()
}

fn jump(a: &mut CodeAssembler, k: u32, l: CodeLabel) -> Result<(), IcedError> {
    match k {
        0 => a.jz(l),
        1 => a.jnz(l),
        2 => a.jp(l),
        _ => a.jnp(l),
    }
}

/// too long to be inlined: called with ebx, the data; edi, the passes left
fn prog(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.push(ebx)?;
    a.push(edi)?;
    a.mov(ebx, dword_ptr(esp + 12))?;
    a.mov(edi, 3u32)?;
    a.fld(dword_ptr(ebx))?;
    a.fld(dword_ptr(ebx + 4))?;
    let mut top = a.create_label();
    a.set_label(&mut top)?;
    let ops = PROG.with_borrow(|p| p.clone());
    for op in ops {
        match op {
            Op::Load(j) => a.fld(dword_ptr(ebx + FLOATS + 4 * j))?,
            Op::LoadD(j) => a.fld(qword_ptr(ebx + DOUBLES + 8 * j))?,
            Op::LoadI(j) => a.fild(dword_ptr(ebx + INTS + 4 * j))?,
            Op::LoadW(j) => a.fild(word_ptr(ebx + INTS + 4 * j))?,
            Op::One => a.fld1()?,
            Op::Zero => a.fldz()?,
            Op::Dup(i) => a.fld(sti(i))?,
            Op::Xch(i) => a.fxch(st0, sti(i))?,
            Op::Mem(k, j) => {
                let m = dword_ptr(ebx + FLOATS + 4 * j);
                match k {
                    0 => a.fadd(m)?,
                    1 => a.fsub(m)?,
                    2 => a.fsubr(m)?,
                    3 => a.fmul(m)?,
                    4 => a.fdiv(m)?,
                    _ => a.fdivr(m)?,
                }
            }
            Op::MemD(k, j) => {
                let m = qword_ptr(ebx + DOUBLES + 8 * j);
                match k {
                    0 => a.fadd(m)?,
                    1 => a.fsub(m)?,
                    2 => a.fsubr(m)?,
                    3 => a.fmul(m)?,
                    4 => a.fdiv(m)?,
                    _ => a.fdivr(m)?,
                }
            }
            Op::St(k, i, to_i) => {
                let (d, s) = if to_i { (sti(i), st0) } else { (st0, sti(i)) };
                match k {
                    0 => a.fadd_2(d, s)?,
                    1 => a.fsub_2(d, s)?,
                    2 => a.fsubr_2(d, s)?,
                    3 => a.fmul_2(d, s)?,
                    4 => a.fdiv_2(d, s)?,
                    _ => a.fdivr_2(d, s)?,
                }
            }
            Op::StP(k, i) => match k {
                0 => a.faddp(sti(i), st0)?,
                1 => a.fsubp(sti(i), st0)?,
                2 => a.fsubrp(sti(i), st0)?,
                3 => a.fmulp(sti(i), st0)?,
                4 => a.fdivp(sti(i), st0)?,
                _ => a.fdivrp(sti(i), st0)?,
            },
            Op::Chs => a.fchs()?,
            Op::Abs => a.fabs()?,
            Op::Root => {
                a.fabs()?;
                a.fsqrt()?;
            }
            Op::Store(j) => a.fst(dword_ptr(ebx + OUT + 4 * j))?,
            Op::StorePop(j) => a.fstp(dword_ptr(ebx + OUT + 4 * j))?,
            Op::StoreD(j) => a.fst(qword_ptr(ebx + OUT + 128 + 8 * j))?,
            Op::PopTo(i) => a.fstp(sti(i))?,
            Op::If(j, mask, jcc) => {
                let mut l = a.create_label();
                a.fcom(dword_ptr(ebx + FLOATS + 4 * j))?;
                a.fnstsw(ax)?;
                a.test(ah, mask as i32)?;
                jump(a, jcc, l)?;
                a.fst(dword_ptr(ebx + OUT + 4 * j))?;
                a.fchs()?;
                a.set_label(&mut l)?;
            }
            Op::Pick(i, mask) => {
                let mut l = a.create_label();
                a.fcom_2(st0, sti(i))?;
                a.fnstsw(ax)?;
                a.test(ah, mask as i32)?;
                a.jz(l)?;
                a.fstp(st0)?;
                a.fld(dword_ptr(ebx + 4 * i))?;
                a.set_label(&mut l)?;
            }
            Op::Sahf(i, jcc) => {
                let mut l = a.create_label();
                a.fcom_2(st0, sti(i))?;
                a.fnstsw(ax)?;
                a.sahf()?;
                match jcc {
                    0 => a.jb(l)?,
                    1 => a.jbe(l)?,
                    2 => a.je(l)?,
                    _ => a.jp(l)?,
                }
                a.fadd(dword_ptr(ebx + 4 * i))?;
                a.set_label(&mut l)?;
            }
            Op::Uneven(j) => {
                let (mut l1, mut l2) = (a.create_label(), a.create_label());
                a.test(edi, 1u32)?;
                a.jz(l1)?;
                a.fld(dword_ptr(ebx + 4 * j))?;
                a.fmul_2(st0, st1)?;
                a.set_label(&mut l1)?;
                a.fadd_2(st1, st0)?;
                a.test(edi, 1u32)?;
                a.jz(l2)?;
                a.fstp(dword_ptr(ebx + OUT + 4 * j))?;
                a.set_label(&mut l2)?;
            }
            Op::Call(k) => a.call(at(k as u64))?,
            Op::Int(j) => {
                a.fld(st0)?;
                a.fistp(dword_ptr(ebx + OUT + 64 + 4 * j))?;
            }
            Op::Turn(j) => {
                let mut l = a.create_label();
                a.test(edi, 2u32)?;
                a.jnz(l)?;
                a.fmul(dword_ptr(ebx + 4 * j))?;
                a.fxch(st0, st1)?;
                a.set_label(&mut l)?;
            }
            Op::Status(j) => a.fnstsw(word_ptr(ebx + OUT + 256 + 2 * j))?,
            Op::Cw(j) => a.fldcw(word_ptr(ebx + CWS + 2 * j))?,
        }
    }
    a.dec(edi)?;
    a.jnz(top)?;
    a.fstp(dword_ptr(ebx + OUT + 300))?;
    a.fstp(qword_ptr(ebx + OUT + 304))?;
    a.pop(edi)?;
    a.pop(ebx)?;
    a.ret()
}

/// (data, cw): `prog` under that control word
fn start(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.push(ebx)?;
    a.mov(ebx, dword_ptr(esp + 8))?;
    a.fldcw(word_ptr(esp + 12))?;
    a.push(ebx)?;
    a.call(at(4))?;
    a.add(esp, 4)?;
    a.pop(ebx)?;
    a.ret()
}

/// A random program that starts and ends with two registers on the stack.
fn random_ops(rng: &mut Rng, cws: bool) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut depth = 2u32;
    let r = |rng: &mut Rng, n: u32| (rng.next() % n as u64) as u32;
    const MASKS: [u32; 7] = [1, 0x41, 0x40, 0x44, 5, 4, 0x45];
    for _ in 0..(10 + r(rng, 50)) {
        // three registers free: a call's own, and `Uneven`'s
        let room = depth < 5;
        let op = match r(rng, 30) {
            0..=2 if room => Op::Load(r(rng, 16)),
            3 if room => match r(rng, 6) {
                0 => Op::LoadD(r(rng, 8)),
                1 => Op::LoadI(r(rng, 8)),
                2 => Op::LoadW(r(rng, 8)),
                3 => Op::One,
                4 => Op::Zero,
                _ => Op::Dup(r(rng, depth)),
            },
            4 if depth > 1 => Op::Xch(1 + r(rng, depth - 1)),
            5..=8 => Op::Mem(r(rng, 6), r(rng, 16)),
            9 => Op::MemD(r(rng, 6), r(rng, 8)),
            10 | 11 => Op::St(r(rng, 6), r(rng, depth), r(rng, 2) == 0),
            12..=14 if depth > 2 => Op::StP(r(rng, 6), 1 + r(rng, depth - 1)),
            15 => Op::Chs,
            16 => Op::Abs,
            17 => Op::Root,
            18 => Op::Store(r(rng, 16)),
            19 | 20 if depth > 2 => Op::StorePop(r(rng, 16)),
            21 => Op::StoreD(r(rng, 8)),
            22 if depth > 2 => Op::PopTo(r(rng, depth)),
            23 | 24 => Op::If(r(rng, 16), MASKS[r(rng, 7) as usize], r(rng, 4)),
            25 => Op::Pick(r(rng, depth), MASKS[r(rng, 3) as usize]),
            26 => match r(rng, 3) {
                0 => Op::Sahf(r(rng, depth), r(rng, 4)),
                1 => Op::Status(r(rng, 8)),
                _ => Op::Int(r(rng, 8)),
            },
            27 if room => Op::Uneven(r(rng, 16)),
            28 if room => Op::Call(r(rng, 4)),
            29 if depth > 1 => {
                if cws && r(rng, 2) == 0 {
                    Op::Cw(r(rng, 4))
                } else {
                    Op::Turn(r(rng, 16))
                }
            }
            _ => continue,
        };
        match op {
            Op::Load(_) | Op::LoadD(_) | Op::LoadI(_) | Op::LoadW(_) | Op::One | Op::Zero | Op::Dup(_) => depth += 1,
            Op::Call(0 | 1) => depth += 1,
            Op::StP(..) | Op::StorePop(_) | Op::PopTo(_) => depth -= 1,
            _ => {}
        }
        ops.push(op);
    }
    while depth > 2 {
        ops.push(Op::StorePop(r(rng, 16)));
        depth -= 1;
    }
    ops
}

const SNIPPETS: [(&str, Snippet); 6] =
    [("ret_float", ret_float), ("ret_double", ret_double), ("no_result", no_result), ("on_top", on_top), ("prog", prog), ("start", start)];

/// The data after each control word's run, and TOP.
fn run(rng: &mut Rng, ops: &[Op], cached: bool) -> Vec<(Vec<u8>, u32)> {
    black_white_recomp::lift::X87_CACHE.store(cached, std::sync::atomic::Ordering::Relaxed);
    PROG.with_borrow_mut(|p| *p = ops.to_vec());
    let g = Guest::new(&SNIPPETS);
    let m = &g.mem;
    let mut out = Vec::new();
    for cw in [0x7fu32, 0x7f, 0x27f, 0xc7f, 0x7f] {
        m.slice(SCRATCH, 0x400).fill(0);
        // everyday numbers in some runs, every kind in the others
        let tame = rng.next() % 2 == 0;
        for k in 0..32 {
            let x = if tame { ((rng.next() % 20001) as f32 - 10000.0) / 64.0 } else { rng.f64() as f32 };
            m.wr32(SCRATCH + FLOATS + 4 * k, x.to_bits());
        }
        for k in 0..16 {
            let x = match rng.next() % 3 {
                0 => 0.1 * (rng.next() % 100) as f64,
                1 => (rng.next() % 1000) as f64,
                _ if tame => 1.0 / 3.0,
                _ => rng.f64(),
            };
            m.slice(SCRATCH + DOUBLES + 8 * k, 8).copy_from_slice(&x.to_le_bytes());
        }
        for k in 0..8 {
            m.wr32(SCRATCH + INTS + 4 * k, (rng.next() as i32 >> (rng.next() % 32)) as u32);
        }
        for (j, w) in [0x7fu16, 0x27f, 0x7f, 0xe7f].iter().enumerate() {
            m.slice(SCRATCH + CWS + 2 * j as u32, 2).copy_from_slice(&w.to_le_bytes());
        }
        let cpu = g.call(5, &[SCRATCH, cw]);
        out.push((m.slice(SCRATCH, 0x400).to_vec(), cpu.top));
    }
    out
}

/// Equal, but for which NaN (see `x87_cache`): in the floats, and in the doubles stored.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.chunks(4).zip(b.chunks(4)).enumerate().all(|(k, (x, y))| {
        let f = |c: &[u8]| f32::from_le_bytes(c.try_into().unwrap());
        let d = |c: &[u8]| f64::from_le_bytes(c.try_into().unwrap());
        let at = (k & !1) * 4..(k & !1) * 4 + 8;
        x == y || (f(x).is_nan() && f(y).is_nan()) || (d(&a[at.clone()]).is_nan() && d(&b[at]).is_nan())
    })
}

#[test]
fn x87_float() {
    let mut rng = Rng(0x0fed_cba9_8765_4321);
    for n in 0..1500 {
        let ops = random_ops(&mut rng, n % 3 == 0);
        let seed = rng.next();
        let a = run(&mut Rng(seed), &ops, false);
        let b = run(&mut Rng(seed), &ops, true);
        for (k, (a, b)) in a.iter().zip(&b).enumerate() {
            assert_eq!(a.1, b.1, "program {n}, run {k}: TOP: {ops:?}");
            if !same(&a.0, &b.0) {
                let w: Vec<_> = (0..256)
                    .filter(|j| a.0[4 * j..4 * j + 4] != b.0[4 * j..4 * j + 4])
                    .map(|j| (4 * j, u32::from_le_bytes(a.0[4 * j..4 * j + 4].try_into().unwrap()), u32::from_le_bytes(b.0[4 * j..4 * j + 4].try_into().unwrap())))
                    .collect();
                panic!("program {n}, run {k} differs with the cache at {w:x?}: {ops:?}");
            }
        }
    }
}
