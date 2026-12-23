//! The C runtime's `_ftol` is recognized and made in place (`flow::is_ftol`): it gives the number
//! truncated, as a function that is not recognized does, under any control word. Needs no game
//! files.

mod common;

use common::{Guest, Rng, SCRATCH, Snippet, TEXT, dbl};
use iced_x86::IcedError;
use iced_x86::code_asm::*;

/// Begins as `is_ftol` expects it (its SSE way), the other way is this test's own: truncated by
/// the control word. The flag that chooses at SCRATCH + 0xff0
fn ftol(a: &mut CodeAssembler) -> Result<(), IcedError> {
    let mut x87 = a.create_label();
    a.mov(eax, dword_ptr(SCRATCH + 0xff0))?;
    a.lea(ecx, dword_ptr(esp - 24))?;
    a.and(ecx, -8)?;
    a.test(eax, eax)?;
    a.je(x87)?;
    a.fstp(qword_ptr(ecx))?;
    a.movsd_2(xmm0, qword_ptr(ecx))?;
    a.cvttsd2si(eax, xmm0)?;
    a.ret()?;
    a.set_label(&mut x87)?;
    a.fnstcw(word_ptr(SCRATCH + 0xfe0))?;
    a.movzx(eax, word_ptr(SCRATCH + 0xfe0))?;
    a.or(eax, 0xc00)?;
    a.mov(dword_ptr(SCRATCH + 0xfe4), eax)?;
    a.fldcw(word_ptr(SCRATCH + 0xfe4))?;
    a.fistp(qword_ptr(SCRATCH + 0xfe8))?;
    a.fldcw(word_ptr(SCRATCH + 0xfe0))?;
    a.mov(eax, dword_ptr(SCRATCH + 0xfe8))?;
    a.ret()
}

/// the same, not recognized
fn own_code(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.nop()?;
    ftol(a)
}

/// (x: f64, cw: u16) under the control word, the double as it is; 1 below it must stay
fn with_double(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.fldcw(word_ptr(esp + 12))?;
    a.fld1()?;
    a.fld(qword_ptr(esp + 4))?;
    a.call(TEXT as u64)?;
    a.fstp(dword_ptr(SCRATCH))?;
    a.ret()
}

/// (x: f32, cw)
fn with_float(a: &mut CodeAssembler) -> Result<(), IcedError> {
    a.fldcw(word_ptr(esp + 8))?;
    a.fld1()?;
    a.fld(dword_ptr(esp + 4))?;
    a.call(TEXT as u64)?;
    a.fstp(dword_ptr(SCRATCH))?;
    a.ret()
}

#[test]
fn as_its_own_code() {
    let made: [(&str, Snippet); 3] = [("ftol", ftol), ("with_double", with_double), ("with_float", with_float)];
    let own: [(&str, Snippet); 3] = [("ftol", own_code), ("with_double", with_double), ("with_float", with_float)];
    // (its SSE instructions are not lifted: reported, never run)
    let (made, own) = (Guest::incomplete(&made), Guest::incomplete(&own));
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for n in 0..60_000 {
        let x = match n % 4 {
            0 => rng.f64(),
            1 => (rng.next() % 2_000_001) as f64 / 1000.0 - 1000.0,
            2 => (rng.next() as i64 >> (rng.next() % 64)) as f64,
            _ => (rng.next() as i64 >> (rng.next() % 64)) as f64 / 8.0,
        };
        for cw in [0x7f, 0x27f, 0xe7f] {
            for g in [&made, &own] {
                g.mem.wr32(SCRATCH + 0xff0, 0);
                g.mem.wr32(SCRATCH, 0);
            }
            let f = x as f32;
            for (k, args, v) in [(1, vec![dbl(x)[0], dbl(x)[1], cw], x), (2, vec![f.to_bits(), cw], f as f64)] {
                let (a, b) = (made.call(k, &args), own.call(k, &args));
                assert_eq!(made.mem.rd32(SCRATCH), 1f32.to_bits());
                assert_eq!(a.top, b.top);
                if v.abs() < 9e18 {
                    assert_eq!(a.r[0], b.r[0], "{v:e} under {cw:#x}");
                    assert_eq!(a.r[0], v.trunc() as i64 as u32, "{v:e} truncated");
                }
            }
        }
    }
}
