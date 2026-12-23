//! The camera's place for tests: F11 writes where it stands and what it looks at as a line into
//! `camera.txt` in the main game's folder, `BW_INPUT`'s `camera` puts it there again.
//!
//! The game's camera object keeps six numbers that glide to their targets (the point looked at at
//! +88h, the place at +118h, 30h bytes each). They are set as the script commands
//! SET_CAMERA_FOCUS (0x4612b0) and SET_CAMERA_POSITION (0x461370) do it, without a glide.

use super::fixed::fixed;
use super::{log, mem};
use std::io::Write;
use std::path::PathBuf;

/// The key that saves the place (VK_F11; unbound in the game's defaults).
pub const KEY: u8 = 0x7a;

/// The place (x, height, z), then the point looked at.
pub type Place = [f32; 6];

const FOCUS: u32 = 0x88;
const EYE: u32 = 0x118;
const GLIDE: u32 = 0x30;

fn file() -> PathBuf {
    super::game_dir().join("camera.txt")
}

/// Add the camera's place to the file.
pub fn save() {
    let m = mem();
    // the picture's camera: the place, then the point looked at
    let place: Place = std::array::from_fn(|k| f32::from_bits(m.rd32(fixed().camera_view + 4 * k as u32)));
    let line = place.map(|v| format!("{v:.3}")).join(",");
    let done = std::fs::OpenOptions::new().create(true).append(true).open(file()).and_then(|mut f| writeln!(f, "{line}"));
    match done {
        Ok(()) => log!("camera: {line} -> {}", file().display()),
        Err(e) => log!("camera: {line}, not saved: {e}"),
    }
}

/// Six numbers with commas between.
fn parse(s: &str) -> Option<Place> {
    let v: Vec<f32> = s.split(',').map(|n| n.trim().parse().ok()).collect::<Option<_>>()?;
    v.try_into().ok().filter(|p: &Place| p.iter().all(|n| n.is_finite()))
}

/// Where the camera is to go: a place of the file (from 1), its last one, or six numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Goal {
    Line(usize),
    Last,
    At(Place),
}

impl Goal {
    /// What stands behind `camera@` (nothing: the last place).
    pub fn parse(s: &str) -> Option<Goal> {
        match s {
            "" => Some(Goal::Last),
            _ => parse(s).map(Goal::At).or_else(|| s.parse().ok().filter(|&n| n > 0).map(Goal::Line)),
        }
    }

    fn place(self, text: &str) -> Option<Place> {
        let mut places = text.lines().filter_map(parse);
        match self {
            Goal::Line(n) => places.nth(n - 1),
            Goal::Last => places.last(),
            Goal::At(p) => Some(p),
        }
    }
}

/// Put the camera there at once; nothing outside a world (no camera).
pub fn go(goal: Goal) {
    // the file as it is now: the place may have been saved in this run
    let Some(place) = goal.place(&std::fs::read_to_string(file()).unwrap_or_default()) else {
        log!("camera: no such place in {}: {goal:?}", file().display());
        return;
    };
    let m = mem();
    let game = m.rd32(fixed().game);
    let camera = if game == 0 { 0 } else { m.rd32(game + fixed().camera) };
    if camera == 0 {
        log!("camera: there is none yet");
        return;
    }
    for (k, v) in place.iter().enumerate() {
        let k = k as u32;
        let at = camera + if k < 3 { EYE + k * GLIDE } else { FOCUS + (k - 3) * GLIDE };
        for o in (0..GLIDE).step_by(4) {
            // the value, where it glides to and where it came from; no speed, no time left
            m.wr32(at + o, if matches!(o, 0 | 4 | 0x1c) { v.to_bits() } else { 0 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_of_the_file() {
        let text = "1,2,3,4,5,6\n# a note\n-1.5, 2,3,4,5,6\n";
        let place = |s| Goal::parse(s).and_then(|g| g.place(text));
        assert_eq!(place("1"), Some([1.0, 2.0, 3.0, 4.0, 5.0, 6.0]));
        assert_eq!(place(""), Some([-1.5, 2.0, 3.0, 4.0, 5.0, 6.0]));
        assert_eq!(place("6,5,4,3,2,1"), Some([6.0, 5.0, 4.0, 3.0, 2.0, 1.0]));
        assert_eq!(place("3"), None);
        assert_eq!(Goal::parse("0"), None);
        assert_eq!(Goal::parse("1,2,3"), None);
    }
}
