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
    /// The milliseconds the game's last step took (int, 0 while it is paused).
    pub picture_ms: u32,
    /// The C runtime's `_ftol`.
    pub ftol: u32,
    /// `timestep`: the calls of `_ftol` that make a step of a picture's time (smoke, mist twice,
    /// particles), and the two places that divide it by 16 (snow on objects, on fields).
    pub age_steps: [u32; 4],
    pub snow_steps: [u32; 2],
    /// `throw`: the loop that moves the hand while it throws; the time passed and the time the loop
    /// has reached (two words, ms); its numbers (pull, damping, highest speed).
    pub throw_loop: u32,
    pub throw_clock: u32,
    pub throw_spring: [u32; 3],
    /// The game object's pointer and the camera's pointer in it (`camera`).
    pub game: u32,
    pub camera: u32,
    /// The picture's camera: its place, then the point it looks at (six floats).
    pub camera_view: u32,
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
    picture_ms: 0xea_9ec0,
    ftol: 0x7a_1400,
    age_steps: [0x7f_8fe0, 0x7f_a3ca, 0x7f_a608, 0x5e_5150],
    snow_steps: [0x63_b5fa, 0x7f_79ee],
    throw_loop: 0x5b_43fc,
    throw_clock: 0xd1_3f50,
    throw_spring: [0xbf_0198, 0xbf_019c, 0xc3_71fc],
    game: 0xd0_195c,
    camera: 0x25_02c0,
    camera_view: 0xea_1db8,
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
    picture_ms: 0xf2_e820,
    ftol: 0x7b_9510,
    age_steps: [0x81_5c50, 0x81_703a, 0x81_7278, 0x5f_ce80],
    snow_steps: [0x65_163a, 0x81_465e],
    throw_loop: 0x5c_990e,
    throw_clock: 0xd9_21c8,
    throw_spring: [0xc6_0cc8, 0xc6_0ccc, 0xca_a77c],
    game: 0xd7_b614,
    camera: 0x24_c400,
    camera_view: 0xf2_6718,
};

/// The running program's addresses.
pub fn fixed() -> &'static Fixed {
    Fixed::of(super::title())
}

impl Fixed {
    pub fn of(title: Title) -> &'static Fixed {
        match title {
            Title::BlackWhite => &BLACK_WHITE,
            Title::CreatureIsle => &CREATURE_ISLE,
        }
    }
}
