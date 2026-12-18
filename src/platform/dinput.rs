//! DirectInput (5 and 7) for the keyboard and the mouse. Black & White is a mouse and keyboard
//! game: no joysticks or gamepads are offered (EnumDevices finds none).
//!
//! Keyboard and mouse are read by their state (GetDeviceState) from the window's input
//! (`user32`): the keyboard's 256 keys by DIK code, the mouse's movement and wheel (z, 120 a
//! notch: the game zooms by it) since the last read and its buttons. Buffered data
//! (GetDeviceData) is not offered yet.

use super::{Import, arg, free, mem};
use crate::rt::Cpu;
use std::sync::Mutex;

const DI_OK: u32 = 0;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_NOINTERFACE: u32 = 0x8000_4002;
const DIERR_DEVICENOTREG: u32 = 0x8004_0154;

/// A GUID as its 16 bytes in memory.
const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (d1.to_le_bytes(), d2.to_le_bytes(), d3.to_le_bytes());
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]]
}

const DI_D4: [u8; 8] = [0xbf, 0xc7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00];
const IID_IUNKNOWN: [u8; 16] = guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_IDIRECTINPUTA: [u8; 16] = guid(0x8952_1360, 0xaa8a, 0x11cf, DI_D4);
const IID_IDIRECTINPUTDEVICEA: [u8; 16] = guid(0x5944_e680, 0xc92e, 0x11cf, DI_D4);
const IID_IDIRECTINPUTDEVICE2A: [u8; 16] = guid(0x5944_e682, 0xc92e, 0x11cf, DI_D4);
const IID_IDIRECTINPUT7A: [u8; 16] = guid(0x9a4c_b684, 0x236d, 0x11d3, [0x8e, 0x9d, 0x00, 0xc0, 0x4f, 0x68, 0x44, 0xae]);
const IID_IDIRECTINPUTDEVICE7A: [u8; 16] = guid(0x57d7_c6bc, 0x2356, 0x11d3, [0x8e, 0x9d, 0x00, 0xc0, 0x4f, 0x68, 0x44, 0xae]);
const GUID_SYSMOUSE: [u8; 16] = guid(0x6f1d_2b60, 0xd5a0, 0x11cf, DI_D4);
const GUID_SYSKEYBOARD: [u8; 16] = guid(0x6f1d_2b61, 0xd5a0, 0x11cf, DI_D4);
/// the device number (+8) of the keyboard and the mouse
const KEYBOARD: u32 = 0x100;
const MOUSE: u32 = 0x101;

// ---- IDirectInputA ----------------------------------------------------------------------------
// object: vtable, references

fn guid_at(p: u32) -> [u8; 16] {
    mem().slice(p, 16).try_into().unwrap()
}

fn direct_input_create(c: &mut Cpu) -> u32 {
    let out = arg(c, 2);
    let o = super::com_new(DIRECT_INPUT, 4);
    mem().wr32(o + 4, 1);
    mem().wr32(out, o);
    DI_OK
}

/// DirectInputCreateEx(instance, version, IID_IDirectInput7A, out, outer)
fn direct_input_create_ex(c: &mut Cpu) -> u32 {
    let out = arg(c, 3);
    let o = super::com_new(DIRECT_INPUT7, 4);
    mem().wr32(o + 4, 1);
    mem().wr32(out, o);
    DI_OK
}

fn di_query(c: &mut Cpu) -> u32 {
    let (this, iid, out) = (arg(c, 0), guid_at(arg(c, 1)), arg(c, 2));
    if iid != IID_IUNKNOWN && iid != IID_IDIRECTINPUTA && iid != IID_IDIRECTINPUT7A {
        mem().wr32(out, 0);
        return E_NOINTERFACE;
    }
    add_ref(c);
    mem().wr32(out, this);
    DI_OK
}

/// AddRef and Release of both interfaces: the count is at +4.
fn add_ref(c: &mut Cpu) -> u32 {
    let o = arg(c, 0);
    let n = mem().rd32(o + 4) + 1;
    mem().wr32(o + 4, n);
    n
}

fn release(c: &mut Cpu) -> u32 {
    let o = arg(c, 0);
    let n = mem().rd32(o + 4).saturating_sub(1);
    mem().wr32(o + 4, n);
    if n == 0 {
        free(o);
    }
    n
}

fn create_device(c: &mut Cpu) -> u32 {
    let (g, out) = (guid_at(arg(c, 1)), arg(c, 2));
    new_device(g, out)
}

/// CreateDeviceEx(guid, iid, out, outer) of IDirectInput7A
fn create_device_ex(c: &mut Cpu) -> u32 {
    let (g, out) = (guid_at(arg(c, 1)), arg(c, 3));
    new_device(g, out)
}

/// The system keyboard or mouse; any other device is not there.
fn new_device(g: [u8; 16], out: u32) -> u32 {
    let n = match g {
        GUID_SYSKEYBOARD => KEYBOARD,
        GUID_SYSMOUSE => MOUSE,
        _ => {
            mem().wr32(out, 0);
            return DIERR_DEVICENOTREG;
        }
    };
    let d = super::com_new(DEVICE, DEVICE_SIZE);
    mem().wr32(d + 4, 1);
    mem().wr32(d + 8, n);
    mem().wr32(out, d);
    DI_OK
}

fn ok(_: &mut Cpu) -> u32 {
    DI_OK
}

fn not_impl(_: &mut Cpu) -> u32 {
    E_NOTIMPL
}

static DIRECT_INPUT7: &[Import] = &[
    ("IDirectInput7A::QueryInterface", 3, di_query),
    ("IDirectInput7A::AddRef", 1, add_ref),
    ("IDirectInput7A::Release", 1, release),
    ("IDirectInput7A::CreateDevice", 4, create_device),
    // no joysticks: nothing to enumerate
    ("IDirectInput7A::EnumDevices", 5, ok),
    ("IDirectInput7A::GetDeviceStatus", 2, ok),
    ("IDirectInput7A::RunControlPanel", 3, ok),
    ("IDirectInput7A::Initialize", 3, ok),
    ("IDirectInput7A::FindDevice", 4, not_impl),
    ("IDirectInput7A::CreateDeviceEx", 5, create_device_ex),
];

static DIRECT_INPUT: &[Import] = &[
    ("IDirectInputA::QueryInterface", 3, di_query),
    ("IDirectInputA::AddRef", 1, add_ref),
    ("IDirectInputA::Release", 1, release),
    ("IDirectInputA::CreateDevice", 4, create_device),
    ("IDirectInputA::EnumDevices", 5, ok),
    ("IDirectInputA::GetDeviceStatus", 2, ok),
    ("IDirectInputA::RunControlPanel", 3, ok),
    ("IDirectInputA::Initialize", 3, ok),
];

// ---- IDirectInputDevice2A ---------------------------------------------------------------------
// object: vtable, references, device (KEYBOARD or MOUSE)

const DEVICE_SIZE: u32 = 0xc;

fn dev_query(c: &mut Cpu) -> u32 {
    let (this, iid, out) = (arg(c, 0), guid_at(arg(c, 1)), arg(c, 2));
    if ![IID_IUNKNOWN, IID_IDIRECTINPUTDEVICEA, IID_IDIRECTINPUTDEVICE2A, IID_IDIRECTINPUTDEVICE7A].contains(&iid) {
        mem().wr32(out, 0);
        return E_NOINTERFACE;
    }
    add_ref(c);
    mem().wr32(out, this);
    DI_OK
}

/// GetDeviceData(object size, data, count, flags): no buffered data yet.
fn get_device_data(c: &mut Cpu) -> u32 {
    if arg(c, 3) != 0 {
        mem().wr32(arg(c, 3), 0);
    }
    DI_OK
}

/// The DIK code of a virtual key (0: none).
fn dik(vk: u8) -> u8 {
    const LETTERS: [u8; 26] =
        [0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c];
    const PAD: [u8; 10] = [0x52, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49];
    match vk {
        b'A'..=b'Z' => LETTERS[(vk - b'A') as usize],
        b'0' => 0x0b,
        b'1'..=b'9' => 2 + vk - b'1',
        0x60..=0x69 => PAD[(vk - 0x60) as usize],
        0x70..=0x79 => 0x3b + vk - 0x70,
        0x7a | 0x7b => 0x57 + vk - 0x7a,
        0x1b => 0x01,
        0x0d => 0x1c,
        0x20 => 0x39,
        0x09 => 0x0f,
        0x08 => 0x0e,
        // Shift, Ctrl and Alt by their halves: left, right
        0xa0 => 0x2a,
        0xa1 => 0x36,
        0xa2 => 0x1d,
        0xa3 => 0x9d,
        0xa4 => 0x38,
        0xa5 => 0xb8,
        0x25 => 0xcb,
        0x26 => 0xc8,
        0x27 => 0xcd,
        0x28 => 0xd0,
        0x2d => 0xd2,
        0x2e => 0xd3,
        0x24 => 0xc7,
        0x23 => 0xcf,
        0x21 => 0xc9,
        0x22 => 0xd1,
        _ => 0,
    }
}

/// The keyboard's state: 256 bytes by DIK code, 0x80 when down.
fn keyboard_state(out: u32, size: u32) -> u32 {
    let mut s = [0u8; 256];
    for vk in 1..=255u8 {
        let k = dik(vk);
        if k != 0 && super::user32::key_down(vk) {
            s[k as usize] = 0x80;
        }
    }
    let n = (size as usize).min(256);
    mem().slice(out, n).copy_from_slice(&s[..n]);
    DI_OK
}

/// The mouse's state (DIMOUSESTATE or DIMOUSESTATE2): movement since the last read, buttons.
fn mouse_state(out: u32, size: u32) -> u32 {
    static LAST: Mutex<Option<(i32, i32)>> = Mutex::new(None);
    let (x, y) = super::user32::mouse_pos();
    let (lx, ly) = LAST.lock().unwrap().replace((x, y)).unwrap_or((x, y));
    let m = mem();
    m.slice(out, size as usize).fill(0);
    m.wr32(out, (x - lx) as u32);
    m.wr32(out + 4, (y - ly) as u32);
    m.wr32(out + 8, super::user32::take_wheel() as u32);
    for (k, vk) in [1u8, 2, 4].into_iter().enumerate() {
        if 12 + k < size as usize && super::user32::key_down(vk) {
            m.wr8(out + 12 + k as u32, 0x80);
        }
    }
    DI_OK
}

/// Acquire: the mouse tells the game it has a wheel (`fixed::Fixed::has_wheel`).
///
/// The game's "the mouse has a wheel" flag (its input object 0xe85204, +0x44). The game sets it
/// only when DirectInput first reports a wheel turn (0x7e4810), but a profile's default keys
/// (0x46f890: wheel up and down, the middle button) need it earlier, at the name login: a new
/// profile got none of them. Set when the game acquires the mouse (0x7e48c0, at its start).
fn acquire(c: &mut Cpu) -> u32 {
    if mem().rd32(arg(c, 0) + 8) == MOUSE {
        mem().wr32(super::fixed::fixed().has_wheel, 1);
    }
    DI_OK
}

/// GetDeviceState(size, out): the keyboard or the mouse.
fn get_device_state(c: &mut Cpu) -> u32 {
    let (d, size, out) = (arg(c, 0), arg(c, 1), arg(c, 2));
    match mem().rd32(d + 8) {
        KEYBOARD => keyboard_state(out, size),
        _ => mouse_state(out, size),
    }
}

static DEVICE: &[Import] = &[
    ("IDirectInputDevice2A::QueryInterface", 3, dev_query),
    ("IDirectInputDevice2A::AddRef", 1, add_ref),
    ("IDirectInputDevice2A::Release", 1, release),
    ("IDirectInputDevice2A::GetCapabilities", 2, not_impl),
    ("IDirectInputDevice2A::EnumObjects", 4, ok),
    ("IDirectInputDevice2A::GetProperty", 3, not_impl),
    ("IDirectInputDevice2A::SetProperty", 3, ok),
    ("IDirectInputDevice2A::Acquire", 1, acquire),
    ("IDirectInputDevice2A::Unacquire", 1, ok),
    ("IDirectInputDevice2A::GetDeviceState", 3, get_device_state),
    ("IDirectInputDevice2A::GetDeviceData", 5, get_device_data),
    ("IDirectInputDevice2A::SetDataFormat", 2, ok),
    ("IDirectInputDevice2A::SetEventNotification", 2, ok),
    ("IDirectInputDevice2A::SetCooperativeLevel", 3, ok),
    ("IDirectInputDevice2A::GetObjectInfo", 4, not_impl),
    ("IDirectInputDevice2A::GetDeviceInfo", 2, not_impl),
    ("IDirectInputDevice2A::RunControlPanel", 3, ok),
    ("IDirectInputDevice2A::Initialize", 4, ok),
    ("IDirectInputDevice2A::CreateEffect", 5, not_impl),
    ("IDirectInputDevice2A::EnumEffects", 4, ok),
    ("IDirectInputDevice2A::GetEffectInfo", 3, not_impl),
    ("IDirectInputDevice2A::GetForceFeedbackState", 2, not_impl),
    ("IDirectInputDevice2A::SendForceFeedbackCommand", 2, not_impl),
    ("IDirectInputDevice2A::EnumCreatedEffectObjects", 4, ok),
    ("IDirectInputDevice2A::Escape", 2, not_impl),
    ("IDirectInputDevice2A::Poll", 1, ok),
    ("IDirectInputDevice2A::SendDeviceData", 5, not_impl),
    ("IDirectInputDevice7A::EnumEffectsInFile", 5, not_impl),
    ("IDirectInputDevice7A::WriteEffectToFile", 5, not_impl),
];

pub const IMPORTS: &[Import] = &[("DirectInputCreateA", 4, direct_input_create), ("DirectInputCreateEx", 5, direct_input_create_ex)];
