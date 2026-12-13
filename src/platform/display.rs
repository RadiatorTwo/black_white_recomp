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

use super::{advapi32, window};
use std::sync::atomic::{AtomicU32, Ordering};

/// The chosen size as w << 16 | h, 0 for the window's; u32::MAX until read from the registry.
static CHOSEN: AtomicU32 = AtomicU32::new(u32::MAX);

fn packed() -> u32 {
    let v = CHOSEN.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v;
    }
    let v = advapi32::value("", "RenderSize").and_then(|(_, d)| Some(u32::from_le_bytes(d.get(..4)?.try_into().ok()?))).unwrap_or(0);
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
    let (w, h) = chosen().unwrap_or_else(|| window::start_size(fullscreen()));
    (w.max(640) & !1, h.max(480) & !1)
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
