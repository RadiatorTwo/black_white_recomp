//! Lionhead's DLLs (or parts of them) done by the host instead of being recompiled.
//!
//! LHDialogLib.dll: the EXE imports only its two `LHEditBox` functions (a modal text input
//! box), and the DLL needs the debug MFC (MFC42D.DLL, MSVCRTD.DLL). Until a call shows what
//! the game wants them for, they report themselves and return 0 (cancelled).

use super::{Import, cstr, arg, log};
use crate::image::Image;
use crate::rt::Cpu;

/// Milliseconds a sound started again while it plays is faded out in (20 in the original).
const FADE_MS: u8 = 5;

/// LHaudiodllR.dll fades such a sound out before it cuts it off, and the game's main thread
/// sleeps meanwhile (QSWaveMixSetPanRate 20, volume 0, Sleep 20): pictures of
/// 25-39 ms. Fade and sleep are made shorter, in the three places it does so. The number of places
/// changed: 3, or 0 for an unknown DLL. Found by their code: the add-on's DLL is another version.
pub fn shorten_fades(dll: &mut Image) -> usize {
    let Some((va, n)) = dll.sections.iter().find(|s| s.name == ".text").map(|s| (s.va, s.vsize as usize)) else { return 0 };
    let Some(code) = dll.read(va, n) else { return 0 };
    // push 20; push 0; push reg; push reg; call reg
    let fade = |c: &[u8]| c.starts_with(&[0x6a, 20, 0x6a, 0]) && c[4] & 0xf8 == 0x50 && c[5] & 0xf8 == 0x50 && c[6] == 0xff && c[7] & 0xf8 == 0xd0;
    // push 20; call [Sleep]
    let sleep = |c: &[u8]| c.starts_with(&[0x6a, 20, 0xff, 0x15]);
    let places: Vec<(usize, usize)> = (0..code.len().saturating_sub(0x30))
        .filter(|&k| fade(&code[k..k + 8]))
        .filter_map(|k| (k + 8..k + 0x28).find(|&j| sleep(&code[j..])).map(|j| (k, j)))
        .collect();
    if places.len() != 3 {
        return 0;
    }
    for &(fade, sleep) in &places {
        dll.write(va + fade as u32 + 1, &[FADE_MS]);
        dll.write(va + sleep as u32 + 1, &[FADE_MS]);
    }
    places.len()
}

/// `int LHEditBox(const char *title, const char *prompt, const char *text, int size, char *out)`
fn edit_box(c: &mut Cpu) -> u32 {
    log!("LHEditBox({:?}, {:?}, {:?}): cancelled (not implemented yet)", cstr(arg(c, 0)), cstr(arg(c, 1)), cstr(arg(c, 2)));
    0
}

/// `int LHEditBox(const char *title, x, y, w, h, const char *text, int size, char *out)`
fn edit_box_at(c: &mut Cpu) -> u32 {
    log!("LHEditBox({:?} at {}, {}): cancelled (not implemented yet)", cstr(arg(c, 0)), arg(c, 1), arg(c, 2));
    0
}

pub const DIALOG_IMPORTS: &[Import] = &[
    ("?LHEditBox@@YAHPBD00HPAD@Z", -1, edit_box),
    ("?LHEditBox@@YAHPBDKKKK0HPAD@Z", -1, edit_box_at),
];

/// DSETUP.dll #11, DirectXSetupGetVersion(&version, &revision): DirectX 7.0a.
fn directx_setup_get_version(c: &mut Cpu) -> u32 {
    let m = super::mem();
    if arg(c, 0) != 0 {
        m.wr32(arg(c, 0), 0x0004_0007);
    }
    if arg(c, 1) != 0 {
        m.wr32(arg(c, 1), 700);
    }
    1
}

pub const DSETUP_IMPORTS: &[Import] = &[("#11", 2, directx_setup_get_version), ("DirectXSetupGetVersion", 2, directx_setup_get_version)];
