//! VSync, display pace and the most pictures a second (from recomp_kit's `frame_limit.rs` and
//! `tween::Pacer`), three settings of the port's menu and the launcher, and the pace that keeps
//! to them (`pace`, at each of the game's Flips). Black & White takes its time step from the
//! clock (its world and its front end), so it may draw as many pictures as it can.
//!
//! Saved in the game's key: `VSync` (on by default), `DisplayPace` (on by default), `MaxFps`
//! (pictures a second, 0 unlimited, `DISPLAY` the display's refresh rate, the default).
//! `BW_MAX_FPS=<n>` overrides MaxFps (0 unlimited), `BW_VSYNC=0/1` VSync (tests).

use super::advapi32;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A setting that is on or off: REG_DWORD `name` (or the environment variable `env`), cached.
struct Switch {
    name: &'static str,
    env: &'static str,
    default: bool,
    /// 0 off, 1 on, 2 not read yet
    v: AtomicU8,
}

impl Switch {
    const fn new(name: &'static str, env: &'static str, default: bool) -> Switch {
        Switch { name, env, default, v: AtomicU8::new(2) }
    }

    fn get(&self) -> bool {
        match self.v.load(Ordering::Relaxed) {
            2 => {
                let v = match std::env::var(self.env).ok() {
                    Some(v) => v != "0",
                    None => advapi32::value("", self.name).and_then(|(_, d)| d.first().map(|&b| b != 0)).unwrap_or(self.default),
                };
                self.v.store(v as u8, Ordering::Relaxed);
                v
            }
            v => v != 0,
        }
    }

    fn set(&self, on: bool) {
        self.v.store(on as u8, Ordering::Relaxed);
        advapi32::set_value("", self.name, 4, &(on as u32).to_le_bytes());
    }
}

static VSYNC: Switch = Switch::new("VSync", "BW_VSYNC", true);

/// Pictures change at the display's refresh (no tearing).
pub fn vsync() -> bool {
    VSYNC.get()
}

pub fn set_vsync(on: bool) {
    VSYNC.set(on)
}

static DISPLAY_PACE: Switch = Switch::new("DisplayPace", "BW_DISPLAY_PACE", true);

/// With vsync each swap waits for its refresh and the pictures keep to the refreshes the swaps
/// show (`gl::swap_grid`) where the compositor's are another display's. Off: the pictures by
/// our clock alone there, a picture now and then a refresh early or late (a periodic stutter).
pub fn display_pace() -> bool {
    DISPLAY_PACE.get()
}

pub fn set_display_pace(on: bool) {
    DISPLAY_PACE.set(on)
}

/// `MaxFps` for the display's refresh rate: as many pictures a second as the display the window
/// is on shows (also without vsync), the default.
pub const DISPLAY: u32 = 1;

/// The menu's choices for the most pictures a second: `DISPLAY`, numbers, 0 unlimited (with
/// vsync: the display's refresh).
pub const CHOICES: [u32; 11] = [DISPLAY, 30, 60, 75, 90, 120, 144, 165, 240, 360, 0];

/// The setting `MaxFps`, `u32::MAX` until read.
static MAX_FPS: AtomicU32 = AtomicU32::new(u32::MAX);

/// The setting: the most pictures a second, `DISPLAY` the display's refresh rate, 0 unlimited.
pub fn max_fps() -> u32 {
    let v = MAX_FPS.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v;
    }
    let v = match std::env::var("BW_MAX_FPS").ok().and_then(|v| v.parse().ok()) {
        Some(v) => v,
        None => advapi32::value("", "MaxFps")
            .and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?)))
            .filter(|v| CHOICES.contains(v))
            .unwrap_or(DISPLAY),
    };
    MAX_FPS.store(v, Ordering::Relaxed);
    v
}

pub fn set_max_fps(v: u32) {
    MAX_FPS.store(v, Ordering::Relaxed);
    advapi32::set_value("", "MaxFps", 4, &v.to_le_bytes());
}

/// The choice's text in the menus.
pub fn max_fps_name(n: u32) -> String {
    match n {
        0 => "Unlimited".to_string(),
        DISPLAY => match super::window::refresh_hz() {
            Some(hz) => format!("Display ({} Hz)", hz.round()),
            None => "Display".to_string(),
        },
        n => n.to_string(),
    }
}

/// The shortest time between two pictures the setting allows (zero: unlimited; `DISPLAY` while
/// the display's rate is not known yet).
pub fn min_period() -> Duration {
    match max_fps() {
        0 => Duration::ZERO,
        DISPLAY => super::window::refresh_hz().map_or(Duration::ZERO, |hz| Duration::from_secs_f64(1.0 / hz)),
        f => Duration::from_secs(1) / f,
    }
}

static PACER: Pacer = Pacer::new();

/// At a Flip, before the picture is shown: vsync set as chosen, and the wait for this picture's
/// turn. With vsync the turns keep to the display's refreshes, a picture every n refreshes
/// (unlimited: every refresh); without, they come at the limit.
pub fn pace() {
    pace_now();
    *PACED.lock().unwrap() = Some(Instant::now());
}

fn pace_now() {
    let min = min_period();
    if !vsync() {
        super::gl::set_vsync(false);
        return PACER.pace(min);
    }
    super::gl::set_vsync(true);
    // the window's display's refreshes: the compositor's (only for the main display) or as
    // the swaps show them; else its rate alone
    let refresh = super::window::vblank().or_else(|| display_pace().then(super::gl::swap_grid).flatten());
    let every = refresh
        .map(|(_, every)| every)
        .or_else(|| super::window::refresh_hz().map(|hz| Duration::from_secs_f64(1.0 / hz)));
    let period = match every {
        // the fewest refreshes not shorter than the limit's period (a little shorter is fine:
        // 60 fps on a 60.01 Hz display)
        Some(every) if !every.is_zero() => every * (min.div_duration_f64(every) - 0.02).ceil().max(1.0) as u32,
        _ => min,
    };
    PACER.pace_on(period, refresh);
}

/// The pace of the pictures. A sleep may last a millisecond longer than asked: the last part
/// before the due time is spun.
struct Pacer {
    next: Mutex<Option<Instant>>,
}

impl Pacer {
    const fn new() -> Self {
        Pacer { next: Mutex::new(None) }
    }

    /// Wait for this swap's turn, the next `period` later (zero: unlimited, no wait).
    fn pace(&self, period: Duration) {
        if period.is_zero() {
            *self.next.lock().unwrap() = None;
            return;
        }
        let now = Instant::now();
        let at = self.next.lock().unwrap().filter(|&t| t > now);
        if let Some(t) = at {
            sleep_until(t);
        }
        // the next one: a period after this, or after now if the game fell behind
        *self.next.lock().unwrap() = Some(at.unwrap_or(now) + period);
    }

    /// As `pace`, each turn moved to the refreshes of the display (`refresh`: one of them and
    /// the time between two): halfway between two, so a picture a little early or late still
    /// makes the same refresh. A pace by its own clock alone drifts against the display's: a
    /// picture near a refresh went either way, a refresh early or late.
    fn pace_on(&self, period: Duration, refresh: Option<(Instant, Duration)>) {
        let Some((vblank, every)) = refresh.filter(|r| !r.1.is_zero() && !period.is_zero()) else {
            return self.pace(period);
        };
        let now = Instant::now();
        // behind (the game is slower than the limit): no wait, the swap waits for its refresh
        // anyway; waiting for a point of the grid first made it miss one more (a menu taking
        // 9 ms a picture on a 240 Hz display came at 58 a second instead of 110)
        let Some(want) = self.next.lock().unwrap().filter(|&t| t > now) else {
            *self.next.lock().unwrap() = Some(now + period);
            return;
        };
        // the grid: refreshes less half a refresh; the nearest point to the turn wanted, not
        // before now
        let half = every / 2;
        let grid = |t: Instant| -> Instant {
            let base = vblank + half;
            let k = if t >= base {
                ((t - base).as_secs_f64() / every.as_secs_f64()).round()
            } else {
                -((base - t).as_secs_f64() / every.as_secs_f64()).round()
            };
            let off = every.mul_f64(k.abs());
            if k >= 0.0 { base + off } else { base - off }
        };
        let mut at = grid(want);
        while at < now {
            at += every;
        }
        // the swap comes after the picture is shown (resolved, copied, the window drawn): leave
        // the time that takes, so the swap is at the grid's point (it was half a refresh late
        // on a 240 Hz display and waited one more: 60 fps came at 51)
        let cost = (*SHOW_COST.lock().unwrap()).min(half);
        sleep_until(at.checked_sub(cost).unwrap_or(at));
        *self.next.lock().unwrap() = Some(at + period);
    }
}

/// When `pace` returned, and how long showing the picture from there to the swap takes (the
/// longest lately, slowly forgotten).
static PACED: Mutex<Option<Instant>> = Mutex::new(None);
static SHOW_COST: Mutex<Duration> = Mutex::new(Duration::ZERO);

/// The window is about to swap (`gl::Gl::draw`): the time since `pace` is the cost of showing.
pub fn before_swap() {
    if let Some(t) = PACED.lock().unwrap().take() {
        let c = t.elapsed();
        let mut cost = SHOW_COST.lock().unwrap();
        *cost = c.max(cost.mul_f64(0.95));
    }
}

/// Wait until `t`: asleep up to 1.5 ms before it, the rest spun.
fn sleep_until(t: Instant) {
    const SPIN: Duration = Duration::from_micros(1500);
    let now = Instant::now();
    if t > now + SPIN {
        std::thread::sleep(t - now - SPIN);
    }
    while Instant::now() < t {
        std::hint::spin_loop();
    }
}
