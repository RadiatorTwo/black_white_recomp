//! The addresses inside the game's EXE we use ourselves, for each of the two programs: the
//! add-on (CreatureIsle.exe) is the same source compiled again, with everything elsewhere. Its
//! addresses were found by the same code (bytes compared, addresses left out; each once).

use crate::game::Title;

pub struct Fixed {
    /// The display object, its width and height at +8 (two words).
    pub display_object: u32,
    /// The display object's set-up (thiscall, width, height, depth; 3 is failure): the surfaces
    /// and the Direct3D device made again at the new size.
    pub set_up: u32,
    /// The 3D engine's screen size (ecx width, edx height): width, height, halves, aspect,
    /// projection.
    pub engine_size: u32,
    /// Buffers per screen row: made for a height (ecx) and freed (what the engine's restore and
    /// release do, 0x82b512, 0x82b5c1).
    pub row_buffers: u32,
    pub row_buffers_free: u32,
    /// The display object's screen rectangle (left, top, right, bottom).
    pub screen_rect: u32,
    /// The 2D drawing's screen width and height.
    pub screen_2d: u32,
    /// The HUD's symbols in the bottom right corner as last made (24 entries of 16 bytes).
    pub hud_list: u32,
    /// The input object's "the mouse has a wheel" flag (`dinput::acquire`).
    pub has_wheel: u32,
}

static BLACK_WHITE: Fixed = Fixed {
    display_object: 0xe8_5050,
    set_up: 0x7d_dcb0,
    engine_size: 0x81_9030,
    row_buffers: 0x87_92e0,
    row_buffers_free: 0x87_94a0,
    screen_rect: 0xe8_5098,
    screen_2d: 0xef_6530,
    hud_list: 0xd4_e940,
    has_wheel: 0xe8_5248,
};

static CREATURE_ISLE: Fixed = Fixed {
    display_object: 0xf0_d9b8,
    set_up: 0x7f_aef0,
    engine_size: 0x83_6220,
    row_buffers: 0x89_8400,
    row_buffers_free: 0x89_85c0,
    screen_rect: 0xf0_da00,
    screen_2d: 0xf7_aeb0,
    hud_list: 0xdc_fd28,
    has_wheel: 0xf0_dbb0,
};

/// The running program's addresses.
pub fn fixed() -> &'static Fixed {
    match super::title() {
        Title::BlackWhite => &BLACK_WHITE,
        Title::CreatureIsle => &CREATURE_ISLE,
    }
}
