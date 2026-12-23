//! The display settings of the port's menu (`options.rs`, F10), kept in the game's key.
//!
//! Resolution: REG_DWORD `RenderSize` = width << 16 | height; 0 or none means Auto (the
//! window's size, fullscreen the display's). It is the game's own screen too: the game reads
//! its size from patch 1.42's setup key at start (`advapi32::open`, `game_size`) and draws its
//! 3D, HUD and menus at it, wide ones included. A window gets the chosen size; fullscreen, the
//! picture is scaled to the display (`draw_size`).
//!
//! Fullscreen (borderless, on the window's display) is REG_DWORD `Fullscreen` (default off):
//! the menu and Alt+Enter set it; the window starts that way.
//!
//! Colour depth is REG_DWORD `ColourDepth` (16 or 32, default 32): the game's ScreenD, read at
//! its start (`advapi32::open`); a change takes effect at the next start.
//!
//! Antialiasing (`d3d.rs`: Direct3D's framebuffer multisampled) is REG_DWORD `Antialiasing`,
//! the samples per pixel (0: off, default); `BW_MSAA=<samples>` overrides it.
//!
//! Smooth leaves (`smooth_leaves`: antialiasing also for what the alpha test cuts out) is
//! REG_DWORD `SmoothLeaves` (default on); `--smooth-leaves=0` or `=1` overrides it.
//!
//! Texture filter is REG_DWORD `TextureFilter` (`texture_filter`, default 16: anisotropic
//! 16x with mipmaps); `BW_TEXFILTER=<n>` overrides it.

use super::{advapi32, window};
use std::sync::atomic::{AtomicU32, Ordering};

/// The chosen size as w << 16 | h, 0 for the window's; u32::MAX until read from the registry.
static CHOSEN: AtomicU32 = AtomicU32::new(u32::MAX);

fn packed() -> u32 {
    let v = CHOSEN.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v;
    }
    // BW_WINDOW=<w>x<h> (tests) stands for the chosen size, the game's screen included
    let test = std::env::var("BW_WINDOW").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some(w.parse::<u32>().ok()? << 16 | h.parse::<u32>().ok()?)
    });
    let v = test
        .or_else(|| advapi32::value("", "RenderSize").and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?))))
        .unwrap_or(0);
    CHOSEN.store(v, Ordering::Relaxed);
    v
}

/// The chosen resolution, None for the window's size.
pub fn chosen() -> Option<(u32, u32)> {
    let v = packed();
    let (w, h) = (v >> 16, v & 0xffff);
    (w >= 320 && h >= 200).then_some((w, h))
}

/// Save the chosen resolution (the menu: the window takes the size itself).
pub fn remember_chosen(size: Option<(u32, u32)>) {
    let v = size.map_or(0, |(w, h)| w << 16 | h);
    CHOSEN.store(v, Ordering::Relaxed);
    advapi32::set_value("", "RenderSize", 4, &v.to_le_bytes());
}

/// The size Direct3D's pictures are made for: the window's; fullscreen, the chosen resolution
/// if there is one.
pub fn draw_size() -> (u32, u32) {
    match chosen() {
        Some(size) if window::is_fullscreen() => size,
        _ => window::window_size(),
    }
}

/// The game's screen (its ScreenW and ScreenH, read once at its start): the chosen resolution,
/// else the window's size (fullscreen the display's), even numbers as the game makes them.
pub fn game_size() -> (u32, u32) {
    screen_size(chosen().unwrap_or_else(|| window::start_size(fullscreen())))
}

/// A size as the game's screen takes it: at least 640x480, even numbers.
fn screen_size((w, h): (u32, u32)) -> (u32, u32) {
    (w.max(640) & !1, h.max(480) & !1)
}

/// A new game screen asked for by the menu (w << 16 | h, 0: none), set up after the game's
/// next Flip or at its next PeekMessageA (`apply_screen`), in its own thread between frames.
static PENDING: AtomicU32 = AtomicU32::new(0);

/// Ask for the game's screen to be set up again at the chosen size, or for Auto at `auto` (the
/// window's size, fullscreen the display's). The menu calls it inside the window's event
/// handling, so it must not ask the window itself (`game_size` does: "RefCell already
/// borrowed" when Left went past the smallest size to Auto).
pub fn request_screen(auto: (u32, u32)) {
    let (w, h) = screen_size(chosen().unwrap_or(auto));
    request_screen_at(w, h);
}

/// Ask for the game's screen at this size (BW_INPUT's `screen@w,h`).
pub fn request_screen_at(w: u32, h: u32) {
    PENDING.store(w << 16 | h, Ordering::Relaxed);
}

/// The game's screen at a new size, in the middle of a game.
///
/// Not the game's own SetMode (0x7ddc40, called at its start and by its config script's mode
/// command 0x7e8e20 case 1): around the same set-up it shuts the whole 3D engine down
/// (0x87fc60: "#CLOSE#", every texture released although 2044 objects and 163 materials still
/// use them) and starts it again (0x87fc50: "#OPEN#"). That is for a start with nothing loaded:
/// in a game the materials kept empty textures (read at 0 in 0x837df0); and LH3DTexture's Close
/// never clears its open flag 0xedd458, so its Open did not even make its staging surfaces
/// again. Our textures do not depend on the device, so the set-up and the engine's size are
/// enough: the textures, objects and materials stay as they are.
fn set_mode(c: &mut crate::rt::Cpu, w: u32, h: u32, depth: u32) -> u32 {
    let m = super::mem();
    let f = super::fixed::fixed();
    c.r[crate::rt::ECX] = f.display_object;
    let r = super::guest_call(c, f.set_up, &[w, h, depth]);
    if r == 3 {
        return r;
    }
    m.wr32(f.display_object + 4, 1);
    // the size the set-up took (as the engine's start 0x818c60 gets it, from 0x82b46b)
    let size = m.rd32(f.display_object + 8);
    c.r[crate::rt::ECX] = size & 0xffff;
    c.r[crate::rt::EDX] = size >> 16;
    super::guest_call(c, f.engine_size, &[]);
    // the screen rectangle the 2D drawer clips to (0x7e41b0), set after SetMode only at the
    // start (0x64314b): left, top 0, right width - 2, bottom height - 2
    m.wr32(f.screen_rect, 0);
    m.wr32(f.screen_rect + 4, 0);
    m.wr32(f.screen_rect + 8, (size & 0xffff) - 2);
    m.wr32(f.screen_rect + 12, (size >> 16) - 2);
    // the 2D drawing's screen size (0x842b40, also only at the start, 0x643119)
    m.wr32(f.screen_2d, size & 0xffff);
    m.wr32(f.screen_2d + 4, size >> 16);
    // the HUD's symbols in the bottom right corner get their place when they are made
    // (0x68aed0), and are made again only when their list differs from the last one (0x68aba0,
    // every frame): they stayed at the old corner
    m.wr32(f.hud_list, u32::MAX);
    // the buffers per screen row (height / 2 entries), made once for the start's height: a
    // taller screen drew past them (broken villagers' feet)
    super::guest_call(c, f.row_buffers_free, &[]);
    c.r[crate::rt::ECX] = size >> 16;
    super::guest_call(c, f.row_buffers, &[]);
    r
}

/// A screen asked for by the menu, set up now (called where the game polls its messages).
pub fn apply_screen(c: &mut crate::rt::Cpu) {
    let v = PENDING.swap(0, Ordering::Relaxed);
    if v == 0 {
        return;
    }
    let (w, h) = (v >> 16, v & 0xffff);
    super::log!("screen: {w}x{h}x{} without a restart", colour_depth());
    let saved = c.r;
    let ok = set_mode(c, w, h, colour_depth());
    c.r = saved;
    super::log!("screen: set up gave {ok:#x}");
}

/// The saved fullscreen choice.
pub fn fullscreen() -> bool {
    advapi32::value("", "Fullscreen").is_some_and(|(_, d)| d.first().is_some_and(|&b| b != 0))
}

/// Save the fullscreen choice (Alt+Enter and the menu: the window switches itself).
pub fn remember_fullscreen(on: bool) {
    advapi32::set_value("", "Fullscreen", 4, &(on as u32).to_le_bytes());
}

/// The colour depths offered.
pub const DEPTHS: [u32; 2] = [16, 32];

/// The game's colour depth (its ScreenD, read once at its start like ScreenW/ScreenH): 16 or
/// 32 bits. At 32 its screen and render target are X8R8G8B8, no 16-bit dithering or banding.
pub fn colour_depth() -> u32 {
    match advapi32::value("", "ColourDepth").and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?))) {
        Some(16) => 16,
        _ => 32,
    }
}

/// Save the colour depth; the game takes it at its next start.
pub fn set_colour_depth(bits: u32) {
    advapi32::set_value("", "ColourDepth", 4, &bits.to_le_bytes());
}

static MSAA: AtomicU32 = AtomicU32::new(u32::MAX);

/// The samples per pixel offered.
pub const MSAA_CHOICES: [u32; 4] = [0, 2, 4, 8];

/// The samples per pixel chosen (0 or 1: none).
pub fn msaa() -> u32 {
    let v = MSAA.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v;
    }
    let v = match std::env::var("BW_MSAA").ok().and_then(|v| v.parse().ok()) {
        Some(v) => v,
        None => advapi32::value("", "Antialiasing").and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?))).unwrap_or(0),
    };
    MSAA.store(v, Ordering::Relaxed);
    v
}

/// Save the antialiasing choice; used from the next picture on.
pub fn set_msaa(samples: u32) {
    advapi32::set_value("", "Antialiasing", 4, &samples.to_le_bytes());
    MSAA.store(samples, Ordering::Relaxed);
}

static SMOOTH_LEAVES: AtomicU32 = AtomicU32::new(u32::MAX);

/// Whether antialiasing also smooths what the alpha test cuts out of a triangle: leaves, fences
/// (`cut` in `d3d.rs`; nothing without antialiasing).
pub fn smooth_leaves() -> bool {
    let v = SMOOTH_LEAVES.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v != 0;
    }
    let on = match crate::config::arg("SMOOTH_LEAVES") {
        Some(v) => v != "0",
        None => advapi32::value("", "SmoothLeaves").is_none_or(|(_, d)| d.first().is_none_or(|&b| b != 0)),
    };
    SMOOTH_LEAVES.store(on as u32, Ordering::Relaxed);
    on
}

/// Save the choice; used from the next picture on.
pub fn set_smooth_leaves(on: bool) {
    advapi32::set_value("", "SmoothLeaves", 4, &(on as u32).to_le_bytes());
    SMOOTH_LEAVES.store(on as u32, Ordering::Relaxed);
    // `d3d.rs` sends its states again, this one too
    super::gl::TOUCHED.store(true, Ordering::Relaxed);
}

static TEXTURE_FILTER: AtomicU32 = AtomicU32::new(u32::MAX);

/// The texture filters offered: 0 the game's own (no mipmaps), 1 trilinear (mipmaps), 2 and
/// up anisotropic with that many samples (mipmaps too).
pub const TEXTURE_FILTERS: [u32; 6] = [0, 1, 2, 4, 8, 16];

/// The texture filter's name in the menus.
pub fn texture_filter_name(f: u32) -> String {
    match f {
        0 => "Original".into(),
        1 => "Trilinear".into(),
        n => format!("Anisotropic {n}x"),
    }
}

/// The texture filter chosen (REG_DWORD `TextureFilter`, default 16; `BW_TEXFILTER=<n>`
/// overrides it), used by `d3d.rs` where the game filters a texture linearly.
pub fn texture_filter() -> u32 {
    let v = TEXTURE_FILTER.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v;
    }
    let v = match std::env::var("BW_TEXFILTER").ok().and_then(|v| v.parse().ok()) {
        Some(v) => v,
        None => advapi32::value("", "TextureFilter").and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?))).unwrap_or(16),
    };
    TEXTURE_FILTER.store(v, Ordering::Relaxed);
    v
}

/// Save the texture filter; used from the next draw on.
pub fn set_texture_filter(f: u32) {
    advapi32::set_value("", "TextureFilter", 4, &f.to_le_bytes());
    TEXTURE_FILTER.store(f, Ordering::Relaxed);
}
