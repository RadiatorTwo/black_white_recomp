//! VSync and the most pictures a second (from recomp_kit's `frame_limit.rs` and `tween::Pacer`),
//! two settings of the port's menu and the launcher, and the pace that keeps to them (`pace`, at
//! each of the game's Flips). Black & White takes its time step from the clock (its world and
//! its front end), so it may draw as many pictures as it can.
//!
//! Saved in the game's key: `VSync` (on by default), `MaxFps` (pictures a second, 0 unlimited,
//! `DISPLAY` the display's refresh rate, the default). `BW_MAX_FPS=<n>` overrides MaxFps
//! (0 unlimited), `BW_VSYNC=0/1` VSync (tests); `BW_PACE_LOG=1` logs how many refreshes the
//! pictures are apart.

use super::advapi32;
use super::vblank::Grid;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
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

/// Whether each picture has a turn (vsync, a limit): shown before the next one is begun
/// (`gl_thread::Context::swap`).
pub fn paced() -> bool {
    vsync() || !min_period().is_zero()
}

/// The time between two pictures on a display with a refresh `every`: the limit's (`limit`, zero
/// unlimited). In whole refreshes while that keeps near the limit (75 on 144 Hz: 72); else its own
/// time, each picture at the refresh next to its turn (always whole, 144 on 240 Hz was 120).
fn period_on(limit: Duration, every: Duration) -> Duration {
    let whole = every * (limit.div_duration_f64(every) - 0.02).ceil().max(1.0) as u32;
    let limit = limit.max(every);
    if whole.div_duration_f64(limit) > 1.05 { limit } else { whole }
}

/// Refreshes shorter than this may have a picture ready ahead (`gl::set_queue`: a refresh of
/// delay, below 100 Hz more than 10 ms).
const QUEUE_BELOW: Duration = Duration::from_millis(10);

static PACER: Pacer = Pacer::new();

/// At a Flip, before the picture is shown: vsync set as chosen, and the wait for this picture's
/// turn. With vsync each picture has a refresh of the display it is shown at (`vblank::grid`);
/// without, or where the refreshes are not known, they come by the clock.
pub fn pace() {
    let from = Instant::now();
    pace_now();
    let now = Instant::now();
    *PACED.lock().unwrap() = Some((now, now - from));
}

fn pace_now() {
    super::gl::set_vsync(vsync());
    let limit = min_period();
    if !vsync() {
        return PACER.pace(limit);
    }
    let Some(every) = super::window::refresh_hz().map(|hz| Duration::from_secs_f64(1.0 / hz)) else {
        super::gl::set_queue(false);
        return PACER.pace(limit);
    };
    let period = period_on(limit, every);
    let each = period.div_duration_f64(every) < 1.02;
    let queue = each && super::window::fills_display() && every < QUEUE_BELOW;
    super::gl::set_queue(queue);
    match super::vblank::grid() {
        Some(g) => PACER.pace_on(period.div_duration_f64(g.every()), &g, queue, UNPACED.swap(false, Ordering::Relaxed)),
        // a variable refresh, or not Windows: the swap holds back what is too fast
        None if each => PACER.reset(),
        None => PACER.pace(period),
    }
}

/// The pace of the pictures: by the clock (`pace`) or on the display's refreshes (`pace_on`). (The
/// kit's also says when the next picture will be shown, for games that draw pictures between
/// their logic's frames; Black & White does not.)
struct Pacer {
    next: Mutex<Option<Instant>>,
    turns: Mutex<Option<Turns>>,
}

impl Pacer {
    const fn new() -> Self {
        Pacer { next: Mutex::new(None), turns: Mutex::new(None) }
    }

    /// No wait here (the swaps pace): the next turns start anew.
    fn reset(&self) {
        *self.next.lock().unwrap() = None;
        *self.turns.lock().unwrap() = None;
    }

    /// Wait for this swap's turn, the next `period` later (zero: unlimited, no wait).
    fn pace(&self, period: Duration) {
        if period.is_zero() {
            return self.reset();
        }
        *self.turns.lock().unwrap() = None;
        let mut next = self.next.lock().unwrap();
        let (at, then) = clock_turn(*next, Instant::now(), period);
        *next = Some(then);
        drop(next);
        sleep_until(at);
    }

    /// Each picture has its refresh of the display (`grid`), `step` refreshes after the one
    /// before: this swap waits until only that refresh is ahead. `queue`: the driver keeps one
    /// ready (`gl::set_queue`).
    ///
    /// It waits here also where the swap itself waits (a picture each refresh in fullscreen): one
    /// held back by the driver comes here after its time, and one the driver lets through must
    /// not run ahead. Left to the driver, nothing paced after a pause in POD's race: it let the
    /// swaps through (0.2 ms, 8.1 ms before at 120 Hz; POD's issue #22).
    ///
    /// `unpaced`: pictures were shown without a turn since the last one (the port's menu). After a
    /// pause the driver still holds up to two of them, and with one more than it should each swap
    /// waited in the driver from then on (6.8 ms at 120 Hz, no wait here, the pictures 7.2 to
    /// 9.6 ms apart, until a hitch emptied it): the first turn comes when they are shown.
    fn pace_on(&self, step: f64, grid: &Grid, queue: bool, unpaced: bool) {
        *self.next.lock().unwrap() = None;
        let mut turns = self.turns.lock().unwrap();
        let mut now = grid.position(Instant::now());
        // (not where the game shows pictures both ways all the time)
        let paused = turns.is_none_or(|l| now > l.refresh as f64 + step + 3.0);
        if queue && unpaced && paused {
            now += 2.0;
        }
        let t = Turns::next(*turns, now, step, queue);
        *turns = Some(t);
        drop(turns);
        if queue {
            // right after its turn's refresh: it is shown at the next, so there is time to show it
            return sleep_until(grid.time(t.refresh as f64 + 0.1));
        }
        // the swap halfway from the refresh before: clear of both, a little early or late does
        // not matter. It comes after the picture is shown (resolved, copied, the window drawn, all
        // on this thread, unlike the kit's present thread): that time is left
        let cost = (*SHOW_COST.lock().unwrap()).min(grid.every() / 2);
        let at = grid.time(t.refresh as f64 - 0.5);
        sleep_until(at.checked_sub(cost).unwrap_or(at));
    }
}

/// The turn of the swap at `now` by the clock (not before it), and the next one `period` later.
/// The turns keep to the period on average: one that is late does not move the ones after it.
/// More than a period behind they start again from now, without a burst to catch up.
fn clock_turn(next: Option<Instant>, now: Instant, period: Duration) -> (Instant, Instant) {
    let want = next.filter(|&t| t + period > now).unwrap_or(now);
    (want.max(now), want + period)
}

/// The refreshes the pictures are shown at.
#[derive(Clone, Copy, Debug)]
struct Turns {
    /// the last picture's refresh
    refresh: i64,
    /// where it was wanted: a step that is no whole number of refreshes keeps its average
    want: f64,
}

impl Turns {
    /// The refresh of the picture after this one.
    fn after(&self, step: f64) -> i64 {
        ((self.want + step).round() as i64).max(self.refresh + 1)
    }

    /// The turn of the picture shown now (position `now`), after `last`. One too late for its
    /// refresh gets the next it can make; with `queue` the one the driver kept ready is shown
    /// meanwhile, so it may be a refresh late.
    fn next(last: Option<Turns>, now: f64, step: f64, queue: bool) -> Turns {
        // a tenth of a refresh to draw it into the window
        let soonest = (now + 0.1).floor() as i64 + 1 - queue as i64;
        let anew = Turns { refresh: soonest, want: soonest as f64 };
        // (far ahead: the grid was counted anew)
        let Some(l) = last.filter(|l| l.after(step) <= soonest + step.ceil() as i64 + 2) else {
            return anew;
        };
        let (refresh, want) = (l.after(step), l.want + step);
        if refresh >= soonest {
            Turns { refresh, want }
        } else if soonest as f64 - want < step {
            // the turns after it stay where they were
            Turns { refresh: soonest, want }
        } else {
            anew
        }
    }
}

/// When `pace` returned and how long it waited, and how long showing the picture from there to the swap takes (the
/// longest lately, slowly forgotten).
static PACED: Mutex<Option<(Instant, Duration)>> = Mutex::new(None);
static SHOW_COST: Mutex<Duration> = Mutex::new(Duration::ZERO);

/// A picture was shown without `pace` before it (the port's menu, the window drawn anew).
static UNPACED: AtomicBool = AtomicBool::new(false);

/// The window is about to swap (`gl::Gl::draw`): the time since `pace` is the cost of showing.
pub fn before_swap() {
    if let Some((t, waited)) = PACED.lock().unwrap().take() {
        let c = t.elapsed();
        let mut cost = SHOW_COST.lock().unwrap();
        *cost = c.max(cost.mul_f64(0.95));
        drop(cost);
        log_swap(waited, c);
    } else {
        UNPACED.store(true, Ordering::Relaxed);
    }
}

/// `BW_PACE_LOG=1`: every 2 s the pictures a second, how many refreshes their swaps are apart
/// (1, 2, .. 7, 8 or more), the shortest and the longest time between two of them, the mean wait
/// in the pace (none: the driver paces), the mean time from the pace to the swap, and whether the driver keeps a picture ready.
fn log_swap(waited: Duration, cost: Duration) {
    struct Log {
        since: Instant,
        last: Option<i64>,
        /// the last swap, and the shortest and longest time between two
        at: Option<Instant>,
        between: (Duration, Duration),
        n: u32,
        waited: Duration,
        cost: Duration,
        apart: [u32; 9],
    }
    const NONE: (Duration, Duration) = (Duration::MAX, Duration::ZERO);
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static LOG: Mutex<Option<Log>> = Mutex::new(None);
    if !*ON.get_or_init(|| std::env::var_os("BW_PACE_LOG").is_some_and(|v| v != "0")) {
        return;
    }
    let now = Instant::now();
    let refresh = super::vblank::grid().map(|g| g.position(now).floor() as i64);
    let mut log = LOG.lock().unwrap();
    let l = log.get_or_insert(Log { since: now, last: None, at: None, between: NONE, n: 0, waited: Duration::ZERO, cost: Duration::ZERO, apart: [0; 9] });
    l.n += 1;
    l.waited += waited;
    l.cost += cost;
    if let (Some(a), Some(b)) = (l.last, refresh) {
        l.apart[(b - a).clamp(0, 8) as usize] += 1;
    }
    l.last = refresh;
    if let Some(d) = l.at.replace(now).map(|at| now - at) {
        l.between = (l.between.0.min(d), l.between.1.max(d));
    }
    let t = now - l.since;
    if t >= Duration::from_secs(2) {
        eprintln!(
            "pace: {:.1} pictures a second, refreshes apart (0..8+) {:?}, {:.2} to {:.2} ms, waited {:.2} ms, to the swap {:.2} ms, grid {}, one kept ready {}",
            l.n as f64 / t.as_secs_f64(),
            l.apart,
            l.between.0.as_secs_f64() * 1000.0,
            l.between.1.as_secs_f64() * 1000.0,
            l.waited.as_secs_f64() * 1000.0 / l.n as f64,
            l.cost.as_secs_f64() * 1000.0 / l.n as f64,
            if refresh.is_some() { "yes" } else { "no" },
            if super::gl::queue() { "yes" } else { "no" }
        );
        *l = Log { since: now, last: refresh, at: Some(now), between: NONE, n: 0, waited: Duration::ZERO, cost: Duration::ZERO, apart: [0; 9] };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_on_a_display() {
        let fps = |limit: f64, hz: f64| {
            let d = |fps: f64| if fps == 0.0 { Duration::ZERO } else { Duration::from_secs_f64(1.0 / fps) };
            (1.0 / period_on(d(limit), d(hz)).as_secs_f64()).round()
        };
        // not a whole number of refreshes: the limit all the same
        assert_eq!(fps(144.0, 480.0), 144.0);
        assert_eq!(fps(144.0, 165.0), 144.0);
        assert_eq!(fps(120.0, 144.0), 120.0);
        // whole, or nearly
        assert_eq!(fps(240.0, 480.0), 240.0);
        assert_eq!(fps(60.0, 59.94), 60.0);
        assert_eq!(fps(75.0, 144.0), 72.0);
        // unlimited, or above the display: every refresh
        assert_eq!(fps(165.0, 165.0), 165.0);
        assert_eq!(fps(0.0, 480.0), 480.0);
        assert_eq!(fps(144.0, 60.0), 60.0);
    }

    /// The refreshes of `n` pictures, the k-th swapped `late(k)` refreshes after it could be.
    fn turns(n: usize, step: f64, queue: bool, late: impl Fn(usize) -> f64) -> Vec<i64> {
        let (mut last, mut now, mut out) = (None, 10.0, Vec::new());
        for k in 0..n {
            now += late(k);
            let t = Turns::next(last, now, step, queue);
            last = Some(t);
            out.push(t.refresh);
            // the swap returns, or its turn comes, just after the refresh before
            now = now.max(t.refresh as f64 - if queue { 0.0 } else { 0.5 });
        }
        out
    }

    fn steps(r: &[i64]) -> Vec<i64> {
        r.windows(2).map(|w| w[1] - w[0]).collect()
    }

    #[test]
    fn pictures_on_refreshes() {
        // every refresh, every second one
        assert!(steps(&turns(50, 1.0, false, |_| 0.3)).iter().all(|&s| s == 1));
        assert!(steps(&turns(50, 2.0, false, |_| 0.3)).iter().all(|&s| s == 2));
        // 144 on 240 Hz: one or two apart, 144 on average
        let r = turns(145, 240.0 / 144.0, false, |_| 0.3);
        assert!(steps(&r).iter().all(|&s| s == 1 || s == 2));
        assert_eq!(r[144] - r[0], 240);
    }

    #[test]
    fn late_pictures() {
        // every second refresh, one a refresh too late: only it is moved
        let r = turns(12, 2.0, false, |k| if k == 5 { 2.6 } else { 0.3 });
        assert_eq!(steps(&r), [2, 2, 2, 2, 3, 1, 2, 2, 2, 2, 2]);
        // every refresh with one ready: 1.5 refreshes for a picture are not seen
        let late = |k| if k == 5 { 1.5 } else { 0.3 };
        assert!(steps(&turns(12, 1.0, true, late)).iter().all(|&s| s == 1));
        // a hitch of ten refreshes: on from there, not in a burst
        let s = steps(&turns(12, 1.0, true, |k| if k == 5 { 10.0 } else { 0.3 }));
        assert!(s[4] >= 9 && s.iter().enumerate().all(|(k, &s)| k == 4 || s == 1), "{s:?}");
    }

    #[test]
    fn grid_counted_anew() {
        let last = Some(Turns { refresh: 5000, want: 5000.0 });
        assert_eq!(Turns::next(last, 3.2, 1.0, false).refresh, 4);
    }

    #[test]
    fn waits_for_its_refresh() {
        let every = Duration::from_micros(4167);
        let g = Grid::steady(Instant::now(), every);
        let p = Pacer::new();
        let mut last = None;
        for _ in 0..5 {
            p.pace_on(4.0, &g, false, false);
            let t = p.turns.lock().unwrap().unwrap();
            assert!(g.position(Instant::now()) >= t.refresh as f64 - 0.51);
            assert!(last.is_none_or(|l| t.refresh - l >= 4));
            last = Some(t.refresh);
        }
    }

    /// A picture each refresh in fullscreen, and a driver that holds no swap back: the pace alone
    /// keeps them a refresh apart, each right after its turn's refresh (one is kept ready).
    #[test]
    fn paces_what_the_driver_lets_through() {
        let g = Grid::steady(Instant::now(), Duration::from_micros(8333));
        let p = Pacer::new();
        let from = g.position(Instant::now());
        for _ in 0..6 {
            p.pace_on(1.0, &g, true, false);
            let t = p.turns.lock().unwrap().unwrap();
            assert!(g.position(Instant::now()) >= t.refresh as f64 + 0.09);
        }
        assert!(g.position(Instant::now()) - from > 4.9);
    }

    /// After a pause with pictures of the menu: the turns start when the driver has shown them.
    #[test]
    fn waits_for_what_the_driver_holds() {
        let g = Grid::steady(Instant::now(), Duration::from_micros(8333));
        // refreshes from the first picture after a pause to its turn
        let first = |unpaced| {
            let p = Pacer::new();
            let now = g.position(Instant::now());
            *p.turns.lock().unwrap() = Some(Turns { refresh: now as i64 - 100, want: now.floor() - 100.0 });
            p.pace_on(1.0, &g, true, unpaced);
            let waited = g.position(Instant::now()) - now;
            // the next one a refresh later
            let turn = p.turns.lock().unwrap().unwrap().refresh;
            p.pace_on(1.0, &g, true, true);
            assert_eq!(p.turns.lock().unwrap().unwrap().refresh, turn + 1);
            waited
        };
        assert!(first(true) > 1.0);
        assert!(first(false) < 1.0);
    }

    #[test]
    fn clock_turns() {
        let (t0, p) = (Instant::now(), Duration::from_millis(10));
        assert_eq!(clock_turn(None, t0, p), (t0, t0 + p));
        // on time: a period later
        assert_eq!(clock_turn(Some(t0 + p), t0 + p / 2, p), (t0 + p, t0 + 2 * p));
        // half a period late: at once, the next where it was
        let late = t0 + p * 3 / 2;
        assert_eq!(clock_turn(Some(t0 + p), late, p), (late, t0 + 2 * p));
        // a second later: at once, the next a period after it
        let t = t0 + Duration::from_secs(1);
        assert_eq!(clock_turn(Some(t0 + p), t, p), (t, t + p));
    }
}
