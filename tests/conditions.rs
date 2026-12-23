//! A condition right behind the instruction that sets the flags is made from its operands
//! (`Lifter::cond_last`): it says what the flags say. Needs no game files.

mod common;

use common::{Guest, Rng, SCRATCH, Snippet};
use iced_x86::IcedError;
use iced_x86::code_asm::*;

/// (a, b): after the operation the flags (pushfd) at SCRATCH, the 16 conditions by setcc in the
/// bytes from SCRATCH + 4, by jumps from SCRATCH + 20
fn all(a: &mut CodeAssembler, op: fn(&mut CodeAssembler) -> Result<(), IcedError>) -> Result<(), IcedError> {
    let args = |a: &mut CodeAssembler| {
        a.mov(eax, dword_ptr(esp + 8))?;
        a.mov(ecx, dword_ptr(esp + 12))
    };
    a.push(ebx)?;
    args(a)?;
    op(a)?;
    a.pushfd()?;
    a.pop(edx)?;
    a.mov(dword_ptr(SCRATCH), edx)?;
    args(a)?;
    op(a)?;
    let at = |k: u32| byte_ptr(SCRATCH + 4 + k);
    a.seto(at(0))?;
    a.setno(at(1))?;
    a.setb(at(2))?;
    a.setae(at(3))?;
    a.sete(at(4))?;
    a.setne(at(5))?;
    a.setbe(at(6))?;
    a.seta(at(7))?;
    a.sets(at(8))?;
    a.setns(at(9))?;
    a.setp(at(10))?;
    a.setnp(at(11))?;
    a.setl(at(12))?;
    a.setge(at(13))?;
    a.setle(at(14))?;
    a.setg(at(15))?;
    for k in 0..16 {
        let mut l = a.create_label();
        a.mov(byte_ptr(SCRATCH + 20 + k), 1)?;
        args(a)?;
        op(a)?;
        match k {
            0 => a.jo(l)?,
            1 => a.jno(l)?,
            2 => a.jb(l)?,
            3 => a.jae(l)?,
            4 => a.je(l)?,
            5 => a.jne(l)?,
            6 => a.jbe(l)?,
            7 => a.ja(l)?,
            8 => a.js(l)?,
            9 => a.jns(l)?,
            10 => a.jp(l)?,
            11 => a.jnp(l)?,
            12 => a.jl(l)?,
            13 => a.jge(l)?,
            14 => a.jle(l)?,
            _ => a.jg(l)?,
        }
        a.mov(byte_ptr(SCRATCH + 20 + k), 0)?;
        a.set_label(&mut l)?;
        a.nop()?;
    }
    a.pop(ebx)?;
    a.ret()
}

macro_rules! ops {
    ($($name:ident $body:expr;)*) => {
        $(fn $name(a: &mut CodeAssembler) -> Result<(), IcedError> { all(a, $body) })*
        const SNIPPETS: &[(&str, Snippet)] = &[$((stringify!($name), $name)),*];
    };
}

ops! {
    cmp4 |a| a.cmp(eax, ecx);
    cmp2 |a| a.cmp(ax, cx);
    cmp1 |a| a.cmp(al, cl);
    cmp_same |a| a.cmp(eax, eax);
    cmp_high |a| a.cmp(ah, 0x40);
    sub4 |a| a.sub(eax, ecx);
    sub1 |a| a.sub(ah, cl);
    add4 |a| a.add(eax, ecx);
    add2 |a| a.add(ax, cx);
    test4 |a| a.test(eax, ecx);
    test1 |a| a.test(ah, 0x41);
    and4 |a| a.and(eax, ecx);
    or2 |a| a.or(ax, cx);
    xor1 |a| a.xor(al, cl);
    zero |a| a.xor(eax, eax);
    inc4 |a| { a.cmp(eax, ecx)?; a.inc(eax) };
    dec1 |a| { a.cmp(eax, ecx)?; a.dec(al) };
    neg4 |a| a.neg(eax);
    kept |a| { a.cmp(eax, ecx)?; a.mov(eax, 5)?; a.lea(ecx, dword_ptr(ecx + eax)) };
    adc4 |a| { a.cmp(eax, ecx)?; a.adc(eax, ecx) };
    sbb1 |a| { a.cmp(eax, ecx)?; a.sbb(al, cl) };
    shifted |a| { a.cmp(eax, ecx)?; a.shl(eax, cl) };
    shr3 |a| a.shr(eax, 3);
}

#[test]
fn as_the_flags_say() {
    let g = Guest::new(SNIPPETS);
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    const EDGE: [u32; 10] = [0, 1, 0x7f, 0x80, 0xff, 0x7fff, 0x8000, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff];
    for n in 0..4000u32 {
        let mut number = || match rng.next() % 3 {
            0 => EDGE[(rng.next() % 10) as usize],
            1 => (rng.next() % 256) as u32,
            _ => rng.next() as u32,
        };
        let x = number();
        let y = if n % 5 == 0 { x } else { number() };
        for (k, (name, _)) in SNIPPETS.iter().enumerate() {
            g.call(k, &[x, y]);
            let f = g.mem.rd32(SCRATCH);
            let on = |bit: u32| f >> bit & 1 != 0;
            let (c, p, z, s, o) = (on(0), on(2), on(6), on(7), on(11));
            let want = [o, c, z, c || z, s, p, s != o, z || s != o];
            for (j, w) in want.into_iter().enumerate() {
                for (not, w) in [(0, w), (1, !w)] {
                    let at = 2 * j as u32 + not;
                    assert_eq!(g.mem.rd8(SCRATCH + 4 + at) != 0, w, "{name} {x:#x} {y:#x}: set, condition {at}");
                    assert_eq!(g.mem.rd8(SCRATCH + 20 + at) != 0, w, "{name} {x:#x} {y:#x}: jump, condition {at}");
                }
            }
            if *name == "cmp4" {
                let (r, o) = (x as i32).overflowing_sub(y as i32);
                let want = (x < y, (r as u8).count_ones() % 2 == 0, x == y, r < 0, o);
                assert_eq!((c, p, z, s, on(11)), want, "cmp {x:#x} {y:#x}: flags");
            }
        }
    }
}
