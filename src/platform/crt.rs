//! C runtime functions of the game's two programs done by the host: they are called so often
//! that the recompiled code costs much of a frame.
//!
//! `__ftol` (0x4ae390 in the EXE, 0x10014210 in the DLL; 1.5 million calls a second in a
//! mission): st(0) to a 64-bit integer, truncated, popped, in edx:eax. The original switches
//! the FPU's rounding mode twice per call (fnstcw, fldcw), which is slow in recompiled x87.

use crate::rt::{Cpu, EAX, EDX, ESP};

pub const FTOL_EXE: u32 = 0x4ae390;
pub const FTOL_DLL: u32 = 0x1001_4210;

pub fn ftol(c: &mut Cpu) {
    let v = c.st(0);
    c.fpop();
    // out of range and NaN: the "integer indefinite" value fistp stores
    let i = if v.is_nan() || v >= 9.223_372_036_854_775_807e18 || v < -9.223_372_036_854_775_808e18 { i64::MIN } else { v.trunc() as i64 };
    c.r[EAX] = i as u32;
    c.r[EDX] = (i >> 32) as u32;
    // ret
    c.r[ESP] += 4;
}

/// `_chkstk` / `__alloca_probe` (eax: bytes of locals): makes room on the stack below the return
/// address and returns. Done by the host where the original returns with `jmp eax`, which the
/// recompiled code cannot follow (the return address is no function entry): patchw32.dll's.
pub fn chkstk(c: &mut Cpu) {
    let m = super::mem();
    let ret = m.rd32(c.r[ESP]);
    c.r[ESP] = c.r[ESP].wrapping_add(4).wrapping_sub(c.r[EAX]);
    c.r[EAX] = ret;
}

/// The bytes `_chkstk` starts with in Visual C++ 6's runtime that returns with `jmp eax`.
pub const CHKSTK_JMP: &[u8] = &[0x51, 0x8b, 0xcc, 0x83, 0xc1, 0x08, 0x3d, 0x00, 0x10, 0x00, 0x00];

/// `swprintf` in the two programs: the names and values over the villagers are written anew in
/// every picture (~0.18 of 2.7 ms in a village; most of it %.0f through an 80-bit conversion).
pub const SWPRINTF: u32 = 0x7c_647f;
pub const SWPRINTF_ISLE: u32 = 0x7d_e65f;

/// `int swprintf(wchar_t *to, const wchar_t *format, ...)`: what `wide_format` knows, the rest is
/// left to the original. `BW_SWPRINTF=check` runs that too and reports what differs, `=cpu` only it.
pub fn swprintf(c: &mut Cpu) {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    let mode = *MODE.get_or_init(|| match std::env::var("BW_SWPRINTF").as_deref() {
        Ok("cpu") => 0,
        Ok("check") => 2,
        _ => 1,
    });
    let m = super::mem();
    let sp = c.r[ESP];
    let (to, format) = (m.rd32(sp + 4), m.rd32(sp + 8));
    let mut out = Wide { at: [0; 1024], n: 0 };
    let known = mode != 0 && wide_format(&mut out, &|a| m.rd16(a), format, &|k| m.rd32(sp + 12 + 4 * k)).is_some();
    if !known || mode == 2 {
        let own = match super::title() {
            crate::game::Title::BlackWhite => SWPRINTF,
            crate::game::Title::CreatureIsle => SWPRINTF_ISLE,
        };
        crate::rt::call_original(c, own);
        if mode == 2 {
            let theirs: Vec<u16> = (0..c.r[EAX]).map(|k| m.rd16(to + 2 * k)).collect();
            let f: Vec<u16> = (0..).map(|k| m.rd16(format + 2 * k)).take_while(|&w| w != 0).collect();
            let (f, theirs) = (String::from_utf16_lossy(&f), String::from_utf16_lossy(&theirs));
            let ours = String::from_utf16_lossy(&out.at[..out.n]);
            let what = if !known { "left to the original" } else if ours == theirs { "same" } else { "DIFFERENT" };
            eprintln!("swprintf: {what}: {f:?} -> {theirs:?}{}", if what == "DIFFERENT" { format!(", ours {ours:?}") } else { String::new() });
        }
        return;
    }
    for (k, &w) in out.at[..out.n].iter().chain(&[0]).enumerate() {
        m.wr16(to + 2 * k as u32, w);
    }
    c.r[EAX] = out.n as u32;
    // ret
    c.r[ESP] += 4;
}

struct Wide {
    at: [u16; 1024],
    n: usize,
}

impl Wide {
    fn put(&mut self, w: u16) -> Option<()> {
        *self.at.get_mut(self.n)? = w;
        self.n += 1;
        Some(())
    }

    /// `s` with `width` characters at least, `left` of the spaces or behind them (or zeros after
    /// its sign).
    fn field(&mut self, s: &[u16], width: usize, left: bool, zeros: bool) -> Option<()> {
        let pad = width.saturating_sub(s.len());
        let sign = (zeros && s.first() == Some(&(b'-' as u16))) as usize;
        s[..sign].iter().try_for_each(|&w| self.put(w))?;
        if !left {
            (0..pad).try_for_each(|_| self.put(if zeros { b'0' } else { b' ' } as u16))?;
        }
        s[sign..].iter().try_for_each(|&w| self.put(w))?;
        if left {
            (0..pad).try_for_each(|_| self.put(b' ' as u16))?;
        }
        Some(())
    }
}

/// The digits of `v`, with a sign.
fn decimal(v: u64, minus: bool, to: &mut [u16; 24]) -> &[u16] {
    let (mut v, mut k) = (v, to.len());
    loop {
        k -= 1;
        to[k] = b'0' as u16 + (v % 10) as u16;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    if minus {
        k -= 1;
        to[k] = b'-' as u16;
    }
    &to[k..]
}

/// `v` as %.0f writes it: halves away from zero (Visual C++ 6 rounds its 17 decimal digits), where
/// it is below 2^53.
fn whole(v: f64) -> Option<u64> {
    let v = v.abs();
    // (exact: below 2^52 a half still has its bit, above it there is none)
    (v < 9_007_199_254_740_992.0).then(|| v.trunc() as u64 + (v - v.trunc() >= 0.5) as u64)
}

/// The text of `format` (read by `rd16`) with the arguments `arg` (words on the stack): %s (wide),
/// %c, %d, %i, %u, %.0f and %%, with a width and the flags `-` and `0`. None for anything else.
fn wide_format(out: &mut Wide, rd16: &dyn Fn(u32) -> u16, format: u32, arg: &dyn Fn(u32) -> u32) -> Option<()> {
    let (mut f, mut args) = (format, 0);
    let mut next = || {
        let w = rd16(f);
        f += 2;
        w
    };
    let is = |w: u16, b: u8| w == b as u16;
    let digit = |w: u16| (b'0' as u16..=b'9' as u16).contains(&w).then(|| (w - b'0' as u16) as usize);
    loop {
        let mut w = next();
        if w == 0 {
            return Some(());
        }
        if !is(w, b'%') {
            out.put(w)?;
            continue;
        }
        w = next();
        let (mut left, mut zeros, mut width, mut precision) = (false, false, 0, None);
        while is(w, b'-') || is(w, b'0') {
            left |= is(w, b'-');
            zeros |= is(w, b'0');
            w = next();
        }
        while let Some(d) = digit(w) {
            width = (width * 10 + d).min(1 << 16);
            w = next();
        }
        if is(w, b'.') {
            let mut p = 0;
            w = next();
            while let Some(d) = digit(w) {
                p = (p * 10 + d).min(1 << 16);
                w = next();
            }
            precision = Some(p);
        }
        if left && zeros {
            return None;
        }
        let mut digits = [0; 24];
        match (u8::try_from(w).ok()?, precision) {
            (b'%', None) if width == 0 && !left && !zeros => out.put(w)?,
            (b's', _) if !zeros => {
                let s = arg(args);
                if s == 0 {
                    return None;
                }
                args += 1;
                let most = precision.unwrap_or(usize::MAX).min(out.at.len());
                let n = (0..most).take_while(|&k| rd16(s + 2 * k as u32) != 0).count();
                let pad = width.saturating_sub(n);
                let spaces = |out: &mut Wide| (0..pad).try_for_each(|_| out.put(b' ' as u16));
                if !left {
                    spaces(out)?;
                }
                (0..n).try_for_each(|k| out.put(rd16(s + 2 * k as u32)))?;
                if left {
                    spaces(out)?;
                }
            }
            (b'c', None) if !zeros => {
                let w = arg(args) as u16;
                args += 1;
                out.field(&[(w != 0).then_some(w)?], width, left, false)?;
            }
            (b'd' | b'i', None) => {
                let v = arg(args) as i32;
                args += 1;
                out.field(decimal(v.unsigned_abs() as u64, v < 0, &mut digits), width, left, zeros)?;
            }
            (b'u', None) => {
                let v = arg(args);
                args += 1;
                out.field(decimal(v as u64, false, &mut digits), width, left, zeros)?;
            }
            (b'f', Some(0)) => {
                let v = f64::from_bits(arg(args) as u64 | (arg(args + 1) as u64) << 32);
                args += 2;
                // (a NaN is not below anything: left to the original)
                out.field(decimal(whole(v)?, v < 0.0, &mut digits), width, left, zeros)?;
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text for `format` with `args`; a %s takes the word 1000 + 100 k for `texts[k]`.
    fn text(format: &str, args: &[u32], texts: &[&str]) -> Option<String> {
        let mut mem = vec![0u16; 1000];
        for (at, s) in std::iter::once((0, format)).chain(texts.iter().enumerate().map(|(k, s)| (500 + 50 * k, *s))) {
            s.encode_utf16().enumerate().for_each(|(k, w)| mem[at + k] = w);
        }
        let mut out = Wide { at: [0; 1024], n: 0 };
        wide_format(&mut out, &|a| mem[a as usize / 2], 0, &|k| args[k as usize])?;
        Some(String::from_utf16(&out.at[..out.n]).unwrap())
    }

    fn double(v: f64) -> [u32; 2] {
        [v.to_bits() as u32, (v.to_bits() >> 32) as u32]
    }

    #[test]
    fn wide_texts() {
        let [a, b] = double(87.5);
        let [c, d] = double(100.0);
        assert_eq!(text("%s\n%s%d %s%.0f%%", &[1000, 1100, 26, 1200, a, b], &["Überlegt", "A:", "L:"]).unwrap(), "Überlegt\nA:26 L:88%");
        assert_eq!(text("%.0f%%", &[c, d], &[]).unwrap(), "100%");
        assert_eq!(text("[%5d|%-5d|%05d|%u]", &[-42i32 as u32, 7, -42i32 as u32, u32::MAX], &[]).unwrap(), "[  -42|7    |-0042|4294967295]");
        assert_eq!(text("[%4s|%-4s|%.2s|%c]", &[1000, 1000, 1100, 65], &["ab", "xyz"]).unwrap(), "[  ab|ab  |xy|A]");
        assert_eq!(text("%d", &[i32::MIN as u32], &[]).unwrap(), "-2147483648");
    }

    #[test]
    fn rounded_as_visual_c() {
        for (v, s) in [(0.5, "1"), (1.5, "2"), (2.5, "3"), (0.49999999999999994, "0"), (-0.4, "-0"), (-0.0, "0"), (-2.5, "-3"), (99.99, "100"), (4503599627370495.5, "4503599627370496")] {
            assert_eq!(text("%.0f", &double(v), &[]).unwrap(), s, "{v}");
        }
    }

    #[test]
    fn left_to_the_original() {
        assert!(text("%.2f", &double(1.0), &[]).is_none());
        assert!(text("%x", &[1], &[]).is_none());
        assert!(text("%s", &[0], &[]).is_none());
        assert!(text("%*d", &[1, 2], &[]).is_none());
        assert!(text("%ld", &[1], &[]).is_none());
        assert!(text("%.0f", &double(f64::NAN), &[]).is_none());
        assert!(text("%.0f", &double(1e300), &[]).is_none());
        assert!(text("%", &[], &[]).is_none());
    }
}
