//! The frame display (from recomp_kit's `stats.rs`): frames a second and frame times, drawn by
//! us in the window's top left corner, so no overlay tool (RivaTuner) has to hook into our GL.
//! On or off with F12 (`KEY`, the game does not see it) or the F10 menu, saved as REG_DWORD
//! `ShowFps` (default off); `BW_STATS=0/1` overrides it. Counted are the pictures the game
//! shows (its Flips), not the window's repaints. The text is the last half second's: frames a
//! second and the mean frame time, then the longest and the 99th percentile frame time of the
//! last second. The graph goes by time, as RivaTuner's: one column per 1/60 s, 4 s across, a
//! fixed range of 0 to 20 ms. Each column shows the mean frame time of the frames ending in it
//! and the two columns before (50 ms), or, taller, a frame longer than a column that it lies
//! within (a hitch stays as tall as it was). Yellow above 8.3 ms (under 120 fps), red above
//! 16.7 ms (under 60 fps). Redrawn at most 60 times a second; not in BW_SHOT's pictures.

use super::advapi32;
use super::dialog::draw::glyph;
use super::kernel32::ms_since_start;
use super::log;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The key that shows and hides it (VK_F12; unbound in the game's defaults).
pub const KEY: u8 = 0x7b;

/// 0 off, 1 on, 2 not read yet.
static SHOW: AtomicU8 = AtomicU8::new(2);

pub fn on() -> bool {
    match SHOW.load(Ordering::Relaxed) {
        2 => {
            let v = match std::env::var("BW_STATS").ok() {
                Some(v) => v != "0",
                None => advapi32::value("", "ShowFps").is_some_and(|(_, d)| d.first().is_some_and(|&b| b != 0)),
            };
            SHOW.store(v as u8, Ordering::Relaxed);
            v
        }
        v => v != 0,
    }
}

/// Show or hide it, saved. Shown again, it starts anew (the frames while it was off were not
/// counted).
pub fn set(show: bool) {
    if show && !on() {
        *STATS.lock().unwrap() = Stats::new();
    }
    SHOW.store(show as u8, Ordering::Relaxed);
    advapi32::set_value("", "ShowFps", 4, &(show as u32).to_le_bytes());
}

pub fn toggle() {
    set(!on());
}

/// Columns of the graph, one pixel each: the picture's width.
pub const W: usize = 240;
const COL_MS: f32 = 1000.0 / 60.0;
/// The graph's fixed range: 0 to 20 ms.
const TOP_MS: f32 = 20.0;
const LINE: usize = 10;
const GRAPH: usize = 48;
/// The picture's height: two lines of text, a gap, the graph.
pub const H: usize = 2 * LINE + 2 + GRAPH;

struct Stats {
    start: Option<Instant>,
    last: Option<Instant>,
    /// frame times in ms of the last second, oldest first, and their sum
    times: VecDeque<f32>,
    total: f32,
    /// the graph's columns, oldest first; `col`: the number of columns made so far
    cols: VecDeque<Col>,
    col: u64,
    text: [String; 2],
    text_at: Option<Instant>,
    drawn: Option<Instant>,
}

impl Stats {
    const fn new() -> Stats {
        Stats {
            start: None,
            last: None,
            times: VecDeque::new(),
            total: 0.0,
            cols: VecDeque::new(),
            col: 0,
            text: [String::new(), String::new()],
            text_at: None,
            drawn: None,
        }
    }
}

/// A column of the graph: the frames ending in it (sum of their times, count), and the
/// longest frame it lies within.
#[derive(Clone, Copy, Default)]
struct Col {
    sum: f32,
    n: u32,
    long: f32,
}

static STATS: Mutex<Stats> = Mutex::new(Stats::new());

/// `BW_HITCH=<ms>`: every picture that took longer is logged, with the time it was shown.
fn hitch() {
    static MS: OnceLock<Option<f32>> = OnceLock::new();
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let Some(least) = *MS.get_or_init(|| std::env::var("BW_HITCH").ok()?.parse().ok()) else { return };
    let now = Instant::now();
    if let Some(t) = LAST.lock().unwrap().replace(now) {
        let ms = (now - t).as_secs_f32() * 1e3;
        let long = ms > least;
        if long {
            log!("hitch: {ms:.1} ms at {} ms", ms_since_start());
        }
        super::sample::picture(long.then_some(ms));
    }
}

/// A new picture is shown now.
pub fn picture() {
    hitch();
    if !on() {
        return;
    }
    let s = &mut *STATS.lock().unwrap();
    let now = Instant::now();
    let start = *s.start.get_or_insert(now);
    let col_of = |t: Instant| ((t - start).as_secs_f32() * 1000.0 / COL_MS) as u64;
    let c = col_of(now);
    while s.col <= c {
        s.cols.push_back(Col::default());
        s.col += 1;
        if s.cols.len() > W {
            s.cols.pop_front();
        }
    }
    let Some(t) = s.last.replace(now) else { return };
    let ms = (now - t).as_secs_f32() * 1000.0;
    s.times.push_back(ms);
    s.total += ms;
    while s.total - s.times[0] >= 1000.0 {
        s.total -= s.times.pop_front().unwrap();
    }
    // the column it ends in, and every column before it lasted
    let n = s.cols.len() as u64;
    let last = s.cols.back_mut().unwrap();
    last.sum += ms;
    last.n += 1;
    for k in col_of(t).max(s.col - n)..s.col - 1 {
        let i = (n - (s.col - k)) as usize;
        s.cols[i].long = s.cols[i].long.max(ms);
    }
}

/// The display's new pixels (ARGB words, W x H) when they are due.
pub fn pixels() -> Option<Vec<u32>> {
    let s = &mut *STATS.lock().unwrap();
    let now = Instant::now();
    if s.drawn.is_some_and(|d| now - d < Duration::from_millis(16)) {
        return None;
    }
    s.drawn = Some(now);
    if s.text_at.is_none_or(|d| now - d >= Duration::from_millis(500)) {
        s.text_at = Some(now);
        text_of(s);
    }
    Some(render(s))
}

/// The text: frames a second and mean over the last half second, longest and 99th percentile
/// over the last second.
fn text_of(s: &mut Stats) {
    let (mut sum, mut n) = (0.0, 0);
    for &t in s.times.iter().rev() {
        if sum >= 500.0 {
            break;
        }
        sum += t;
        n += 1;
    }
    if n == 0 {
        return;
    }
    let mut second: Vec<f32> = s.times.iter().copied().collect();
    second.sort_unstable_by(f32::total_cmp);
    let max = second[second.len() - 1];
    let p99 = second[((second.len() - 1) as f32 * 0.99).round() as usize];
    s.text[0] = format!("{:.0} fps  {:.2} ms", n as f32 * 1000.0 / sum, sum / n as f32);
    s.text[1] = format!("max {max:.2}  99% {p99:.2} ms");
}

fn render(s: &Stats) -> Vec<u32> {
    let mut px = vec![0xa000_0000u32; W * H];
    text(&mut px, 2, 1, &s.text[0], 0xffff_ffff);
    text(&mut px, 2, 1 + LINE, &s.text[1], 0xffc0_c0c0);
    let cols: Vec<Col> = s.cols.iter().copied().collect();
    let skip = W - cols.len();
    for (x, c) in cols.iter().enumerate() {
        // the mean of the frames ending in this column and the two before, or the hitch it
        // lies within
        let (sum, n) = cols[x.saturating_sub(2)..=x].iter().fold((0.0, 0), |(s, n), c| (s + c.sum, n + c.n));
        let t = if n == 0 { c.long } else { (sum / n as f32).max(c.long) };
        if t == 0.0 {
            continue;
        }
        let bar = ((t / TOP_MS).min(1.0) * GRAPH as f32).round().max(1.0) as usize;
        let (line, fill) = if t > 1000.0 / 60.0 {
            (0xffff_5050, 0x80c0_3030)
        } else if t > 1000.0 / 120.0 {
            (0xffff_e050, 0x80c0_a030)
        } else {
            (0xff60_ff60, 0x8030_a030)
        };
        for y in H - bar..H {
            px[y * W + x + skip] = if y == H - bar { line } else { fill };
        }
    }
    px
}

fn text(px: &mut [u32], x: usize, y: usize, s: &str, c: u32) {
    let mut x = x as i32;
    for ch in s.chars() {
        let Some((g, l, w)) = glyph(ch) else {
            x += 3;
            continue;
        };
        for (row, bits) in g.iter().enumerate() {
            for col in l..l + w {
                let px_x = x + col - l;
                if bits >> col & 1 != 0 && (0..W as i32).contains(&px_x) {
                    px[(y + row) * W + px_x as usize] = c;
                }
            }
        }
        x += w + 1;
    }
}
