//! Whole-number steps by the time a picture took. Four effects of the game add a part of the
//! picture's milliseconds to an age or a limit and cut the fraction off every time, so with short
//! pictures nothing is left of it:
//! - the smoke of the houses (0x7f8e00), a kind of mist (0x7fa300): `ms * 0.255`, 0 above 255
//!   pictures a second: no puff grew older, so none ever started at the chimney (they are made below it);
//! - particles (0x5e5100): `ms * their speed`;
//! - the snow on objects (0x63b5d0) and fields (0x7f7960): changes by `ms / 16` at most, 0 above 62
//!   pictures a second.
//!
//! What is cut off is made up for: before cutting, a part of 1 is added that is another one in each
//! picture (`PART`), so that the steps come to the right sum over the pictures. For `ms * 0.255`
//! that is exactly the fraction the pictures before left over.

use super::fixed::{Fixed, fixed};
use super::mem;
use crate::game::Title;
use crate::image::Image;
use crate::rt::{Cpu, EAX, ESP};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The guest functions `step` and `ms` stand for (a lone `ret` each, put there by `patch`), in the
/// place of code that never runs (`land::patch`).
pub const STEP: u32 = 0x7a_1980;
pub const STEP_ISLE: u32 = super::land::place(STEP, Title::CreatureIsle);
pub const MS: u32 = 0x7a_1984;
pub const MS_ISLE: u32 = super::land::place(MS, Title::CreatureIsle);

/// The smoke's steps a millisecond.
const RATE: f64 = 0.255;

/// The part of 1 added in this picture (f32 bits).
static PART: AtomicU32 = AtomicU32::new(0);

/// The part for the picture after one of `ms`.
fn next_part(part: f32, ms: u32) -> f32 {
    // in thousandths, as the sum must not drift; 1 is never reached
    let k = (part as f64 * 1000.0).round() as u64 + ms as u64 * (RATE * 1000.0) as u64;
    (k % 1000) as f32 / 1000.0
}

/// The whole step for `x`.
fn whole(x: f32, part: f32) -> i32 {
    // 2.04 + 0.96 must be 3: the sum in f64 with a little on top, far below a thousandth
    if x > 0.0 { (x as f64 + part as f64 + 1e-5) as i32 } else { x as i32 }
}

/// The picture's milliseconds with a part of 16 on top, for the game to divide by 16.
fn sixteenths(ms: u32, part: f32) -> u32 {
    if ms == 0 { 0 } else { ms + (part * 16.0) as u32 }
}

/// A picture is done (`ddraw`'s Flip).
pub fn picture() {
    let ms = mem().rd32(fixed().picture_ms).min(10_000);
    PART.store(next_part(f32::from_bits(PART.load(Relaxed)), ms).to_bits(), Relaxed);
}

/// `_ftol` for a step: the number (f32) on the stack, the whole step in eax.
pub fn step(c: &mut Cpu) {
    c.r[ESP] += 4;
    let x = f32::from_bits(mem().rd32(c.r[ESP]));
    c.r[EAX] = whole(x, f32::from_bits(PART.load(Relaxed))) as u32;
}

/// eax: the picture's milliseconds, for a division by 16.
pub fn ms(c: &mut Cpu) {
    c.r[ESP] += 4;
    c.r[EAX] = sixteenths(mem().rd32(fixed().picture_ms), f32::from_bits(PART.load(Relaxed)));
}

/// Lead the places through `step` and `ms`; false if the code there is not the one we know.
pub fn patch(img: &mut Image, title: Title) -> bool {
    let f: &Fixed = Fixed::of(title);
    let at = |a: u32| super::land::place(a, title);
    let call = |from: u32, to: u32| [&[0xe8], &to.wrapping_sub(from + 5).to_le_bytes()[..]].concat();
    let load = |op: &[u8]| [op, &f.picture_ms.to_le_bytes()[..]].concat();
    let [snow, field] = f.snow_steps;
    let known = f.age_steps.iter().all(|&a| img.read(a, 5) == Some(call(a, f.ftol)))
        // mov edi, [ms]; sar edi, 4   and   mov eax, [ms]
        && img.read(snow, 9) == Some([load(&[0x8b, 0x3d]), vec![0xc1, 0xff, 4]].concat())
        && img.read(field, 5) == Some(load(&[0xa1]));
    if !known {
        return false;
    }
    img.write(at(STEP), &[0xc3]);
    img.write(at(MS), &[0xc3]);
    // push eax; fstp dword [esp]; call STEP; add esp, 4; ret
    let number = at(0x7a_1988);
    img.write(number, &[&[0x50, 0xd9, 0x1c, 0x24], &call(number + 4, at(STEP))[..], &[0x83, 0xc4, 4, 0xc3]].concat());
    // push eax; call MS; mov edi, eax; pop eax; ret
    let in_edi = at(0x7a_1998);
    img.write(in_edi, &[&[0x50], &call(in_edi + 1, at(MS))[..], &[0x8b, 0xf8, 0x58, 0xc3]].concat());
    for &a in &f.age_steps {
        img.write(a, &call(a, number));
    }
    img.write(snow, &[&call(snow, in_edi)[..], &[0x90]].concat());
    img.write(field, &call(field, at(MS)));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sum of the steps of pictures of `ms` over about 20 s.
    fn sum(ms: u32, step: impl Fn(f32) -> i32) -> i32 {
        let mut part = 0.0;
        (0..20_000 / ms)
            .map(|_| {
                let s = step(part);
                part = next_part(part, ms);
                s
            })
            .sum()
    }

    #[test]
    fn ages_come_to_the_same_at_any_rate() {
        for ms in 1..=50 {
            let time = (20_000 / ms * ms) as f64;
            let got = sum(ms, |p| whole((ms as f64 * 0.001) as f32 * 255.0, p));
            assert!((got as f64 - time * 0.255).abs() <= 1.0, "{ms} ms: {got}");
        }
    }

    #[test]
    fn other_speeds_and_the_snow_too() {
        for ms in 1..=20 {
            let time = (20_000 / ms * ms) as f64;
            for rate in [0.1f32, 0.3, 0.7] {
                let got = sum(ms, |p| whole(ms as f32 * rate, p)) as f64;
                let want = time * rate as f64;
                assert!((got - want).abs() < want * 0.05, "{ms} ms at {rate}: {got}, not {want}");
            }
            let got = sum(ms, |p| (sixteenths(ms, p) >> 4) as i32) as f64;
            assert!((got - time / 16.0).abs() < time / 16.0 * 0.12, "{ms} ms: snow {got}, not {}", time / 16.0);
        }
    }

    #[test]
    fn nothing_moves_while_the_time_stands_still() {
        assert_eq!(whole(0.0, 0.999), 0);
        assert_eq!(sixteenths(0, 0.999), 0);
        assert_eq!(next_part(0.51, 0), 0.51);
    }
}
