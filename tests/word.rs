//! 16-bit one-operand mul/imul and 16-bit shld/shrd (QMixer's plain mixing), checked against
//! the host CPU running the same instruction. Needs no game files.

#![cfg(target_arch = "x86_64")]

mod common;

use black_white_recomp::rt::{EAX, ECX, EDX};
use common::{Guest, Rng, Snippet};
use iced_x86::IcedError;
use iced_x86::code_asm::*;
use std::arch::asm;

/// (a, b): eax = a, edx = 0x5a5a0000 | anything, ax * cx; cl = CF
fn imul16(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.mov(eax, dword_ptr(esp + 4))?;
    a.mov(ecx, dword_ptr(esp + 8))?;
    a.mov(edx, 0x5a5a_1234u32)?;
    a.imul(cx)?;
    a.setc(cl)?;
    a.ret()
}

fn mul16(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.mov(eax, dword_ptr(esp + 4))?;
    a.mov(ecx, dword_ptr(esp + 8))?;
    a.mov(edx, 0x5a5a_1234u32)?;
    a.mul(cx)?;
    a.setc(cl)?;
    a.ret()
}

/// (a, b, count): shld ax, dx, cl; ch = CF
fn shld16(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.mov(eax, dword_ptr(esp + 4))?;
    a.mov(edx, dword_ptr(esp + 8))?;
    a.mov(ecx, dword_ptr(esp + 12))?;
    a.shld(ax, dx, cl)?;
    a.setc(ch)?;
    a.ret()
}

fn shrd16(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.mov(eax, dword_ptr(esp + 4))?;
    a.mov(edx, dword_ptr(esp + 8))?;
    a.mov(ecx, dword_ptr(esp + 12))?;
    a.shrd(ax, dx, cl)?;
    a.setc(ch)?;
    a.ret()
}

/// shrd with an immediate count, as QMixer has it (shrd ax, dx, 0Fh)
fn shrd16_15(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.mov(eax, dword_ptr(esp + 4))?;
    a.mov(edx, dword_ptr(esp + 8))?;
    a.shrd(ax, dx, 15)?;
    a.setc(ch)?;
    a.ret()
}

const SNIPPETS: [(&str, Snippet); 5] =
    [("imul16", imul16), ("mul16", mul16), ("shld16", shld16), ("shrd16", shrd16), ("shrd16_15", shrd16_15)];

/// The host's (ax, dx, CF) for imul/mul of ax and cx.
fn host_mul(signed: bool, a: u16, b: u16) -> (u16, u16, u8) {
    let (mut lo, mut hi, cf): (u16, u16, u8);
    lo = a;
    hi = 0x1234;
    unsafe {
        if signed {
            asm!("imul {b:x}", "setc {c}", b = in(reg) b, c = out(reg_byte) cf, inout("ax") lo, inout("dx") hi);
        } else {
            asm!("mul {b:x}", "setc {c}", b = in(reg) b, c = out(reg_byte) cf, inout("ax") lo, inout("dx") hi);
        }
    }
    (lo, hi, cf)
}

/// The host's (ax, CF) for shld/shrd ax, dx, cl.
fn host_shift(left: bool, a: u16, d: u16, n: u8) -> (u16, u8) {
    let (mut lo, cf): (u16, u8);
    lo = a;
    unsafe {
        if left {
            asm!("shld ax, dx, cl", "setc {c}", c = out(reg_byte) cf, inout("ax") lo, in("dx") d, in("cl") n);
        } else {
            asm!("shrd ax, dx, cl", "setc {c}", c = out(reg_byte) cf, inout("ax") lo, in("dx") d, in("cl") n);
        }
    }
    (lo, cf)
}

#[test]
fn word() {
    let g = Guest::new(&SNIPPETS);
    let mut rng = Rng(0x0bad_cafe_1234_5678);
    let edge = [0u16, 1, 0x7fff, 0x8000, 0xffff, 0x8001, 2];
    for k in 0..400 {
        let pick = |r: &mut Rng| if k % 3 == 0 { edge[(r.next() % edge.len() as u64) as usize] } else { r.next() as u16 };
        let (a, b) = (pick(&mut rng), pick(&mut rng));
        let high = 0xabcd_0000u32;
        for (s, signed) in [(0, true), (1, false)] {
            let cpu = g.call(s, &[high | a as u32, b as u32]);
            let (want_ax, want_dx, cf) = host_mul(signed, a, b);
            let what = if signed { "imul" } else { "mul" };
            assert_eq!(cpu.r[EAX], high | want_ax as u32, "{what} {a:#x} {b:#x}: ax");
            assert_eq!(cpu.r[EDX], 0x5a5a_0000 | want_dx as u32, "{what} {a:#x} {b:#x}: dx");
            assert_eq!(cpu.r[ECX] & 0xff, cf as u32, "{what} {a:#x} {b:#x}: CF");
        }
        // counts 1-16 (above 16 the result is undefined on the CPU)
        let n = 1 + (rng.next() % 16) as u8;
        for (s, left) in [(2, true), (3, false)] {
            let cpu = g.call(s, &[high | a as u32, b as u32, n as u32]);
            let (want_ax, cf) = host_shift(left, a, b, n);
            let what = if left { "shld" } else { "shrd" };
            assert_eq!(cpu.r[EAX], high | want_ax as u32, "{what} {a:#x} {b:#x} {n}: ax");
            assert_eq!(cpu.r[ECX] >> 8 & 0xff, cf as u32, "{what} {a:#x} {b:#x} {n}: CF");
        }
        let cpu = g.call(4, &[high | a as u32, b as u32]);
        let (want_ax, cf) = host_shift(false, a, b, 15);
        assert_eq!(cpu.r[EAX], high | want_ax as u32, "shrd {a:#x} {b:#x} 15: ax");
        assert_eq!(cpu.r[ECX] >> 8 & 0xff, cf as u32, "shrd {a:#x} {b:#x} 15: CF");
    }
}
