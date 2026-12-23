//! Throwing at a high frame rate, in both games. While the button is held to throw, the hand
//! follows the mouse like a weight on a spring (0x5b43fc), and what it holds leaves with the
//! spring's speed (0x5d4db0). The game works the spring out in steps of 10 ms until they reach the
//! time that has passed, but at least one step a picture: with pictures shorter than 10 ms the
//! spring's time ran ahead (480 pictures a second: 4.8 times as fast), so to the spring the same
//! movement of the mouse was that much slower, and a stone fell down where it should have flown.
//!
//! Here the steps are the time that has passed: 10 ms at most, the last one what is left of it, so
//! the hand also moves in every picture.

use super::fixed::{Fixed, fixed};
use super::mem;
use crate::game::Title;
use crate::image::Image;
use crate::rt::{Cpu, ESI, ESP};

/// The guest function `follow` stands for (a lone `ret`, put there by `patch`), in the place of
/// code that never runs (`land::patch`).
pub const FOLLOW: u32 = 0x7a_19a4;
pub const FOLLOW_ISLE: u32 = super::land::place(FOLLOW, Title::CreatureIsle);

/// The game's spring: its pull for each unit of distance, its damping, the highest speed.
const PULL: f32 = 260.0;
const DAMPING: f32 = 40.0;
const FASTEST: f32 = 124.0;
/// The game's step in ms.
const STEP: i32 = 10;

/// The length of the game's loop in bytes.
const LOOP: u32 = 0x1de;

type Vector = [f32; 3];

/// The hand at `pos` with the speed `v` (a second) follows `to` for `ms`.
fn spring(pos: &mut Vector, v: &mut Vector, to: Vector, mut ms: i32) {
    while ms > 0 {
        let step = ms.min(STEP);
        ms -= step;
        let dt = step as f32 / 1000.0;
        for k in 0..3 {
            v[k] += ((to[k] - pos[k]) * PULL - v[k] * DAMPING) * dt;
        }
        let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if speed > FASTEST {
            *v = v.map(|x| x * (FASTEST / speed));
        }
        for k in 0..3 {
            pos[k] += v[k] * dt;
        }
    }
}

fn vector(at: u32) -> Vector {
    std::array::from_fn(|k| f32::from_bits(mem().rd32(at + 4 * k as u32)))
}

fn set_vector(at: u32, v: Vector) {
    for (k, x) in v.into_iter().enumerate() {
        mem().wr32(at + 4 * k as u32, x.to_bits());
    }
}

/// The game's loop. esi: the hand's state (its hand at +4, the spring's speed at +108h); the place
/// to go to at esp+2Ch.
pub fn follow(c: &mut Cpu) {
    c.r[ESP] += 4;
    let m = mem();
    let (at, speed_at) = (m.rd32(c.r[ESI] + 4) + 0x78, c.r[ESI] + 0x108);
    // the time that has passed (counted by the game just before) and how far the spring is
    let clock = fixed().throw_clock;
    let now = m.rd32(clock);
    let (mut pos, mut v) = (vector(at), vector(speed_at));
    spring(&mut pos, &mut v, vector(c.r[ESP] + 0x2c), now.wrapping_sub(m.rd32(clock + 4)) as i32);
    set_vector(at, pos);
    set_vector(speed_at, v);
    m.wr32(clock + 4, now);
}

/// Put `follow` in the loop's place; false if the code there is not the one we know.
pub fn patch(img: &mut Image, title: Title) -> bool {
    let f = Fixed::of(title);
    let (from, clock) = (f.throw_loop, f.throw_clock);
    let load = |op: &[u8], a: u32| [op, &a.to_le_bytes()[..]].concat();
    // mov edx, [clock+4]; fld [esp+2Ch]; add edx, 10; mov [clock+4], edx
    let start = [load(&[0x8b, 0x15], clock + 4), vec![0xd9, 0x44, 0x24, 0x2c, 0x83, 0xc2, STEP as u8], load(&[0x89, 0x15], clock + 4)].concat();
    // mov ecx, [clock+4]; cmp ecx, [clock]; jb to the start
    let end = [load(&[0x8b, 0x0d], clock + 4), load(&[0x3b, 0x0d], clock), load(&[0x0f, 0x82], LOOP.wrapping_neg())].concat();
    let number = |a: u32| img.read(a, 4).map(|b| f32::from_le_bytes(b.try_into().unwrap()));
    let known = img.read(from, start.len()) == Some(start)
        && img.read(from + LOOP - end.len() as u32, end.len()) == Some(end)
        && f.throw_spring.map(number) == [Some(PULL), Some(DAMPING), Some(FASTEST)];
    if !known {
        return false;
    }
    let to = super::land::place(FOLLOW, title);
    img.write(to, &[0xc3]);
    // call follow; jmp past the loop
    img.write(from, &load(&[0xe8], to.wrapping_sub(from + 5)));
    img.write(from + 5, &load(&[0xe9], LOOP - 10));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hand's speed after the mouse pulled it 30 units in 240 ms, in pictures of `ms`.
    fn thrown(ms: i32) -> f32 {
        let (mut pos, mut v) = ([0.0; 3], [0.0; 3]);
        for t in (ms..=240).step_by(ms as usize) {
            spring(&mut pos, &mut v, [0.0, 0.0, t as f32 / 8.0], ms);
        }
        v[2]
    }

    #[test]
    fn a_throw_is_as_fast_at_any_rate() {
        // 125 units a second; at 10 ms the game's own steps, one a picture
        let game = thrown(10);
        assert!(game > 85.0, "{game}");
        for ms in [1, 2, 3, 4, 5, 8, 12, 16, 20, 30, 40] {
            let got = thrown(ms);
            assert!((got - game).abs() < game * 0.06, "{ms} ms: {got}, not {game}");
        }
    }

    #[test]
    fn no_faster_than_the_game_allows_and_still_without_time() {
        let (mut pos, mut v) = ([0.0; 3], [0.0; 3]);
        spring(&mut pos, &mut v, [0.0, 500.0, 500.0], 100);
        assert!((v[1].hypot(v[2]) - FASTEST).abs() < 0.01);
        let before = (pos, v);
        spring(&mut pos, &mut v, [0.0, 0.0, 0.0], 0);
        assert_eq!((pos, v), before);
    }
}
