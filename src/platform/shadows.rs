//! The creatures' shadows on the GPU. The game draws a creature's outline as seen from its light in
//! software into a texture of 32x32 each picture (0x806f60): it moves the corners into a mask of
//! 128x64 points and their extent to the shadow (0x850900, on the CPU still: the game places the
//! shadow by it), fills every triangle (0x87fad0) and turns each 4x2 points of the mask into a
//! texel by how many of them are set (0x880fc0).
//!
//! Here `fill` only keeps the triangles, and `finish` marks the texture's pixels instead of making
//! them: the first row, which the game never writes, says whose they are. The mark goes with the
//! pixels through the game's copies to the surface Direct3D draws with, and there (`marked`, from
//! `Render::texture`) GL draws the triangles into the mask and the mask into the texture.

use super::d3d::AddrHash;
use super::land::at;
use super::{guest_call, mem, title};
use crate::game::Title;
use crate::rt::{Cpu, EAX, ECX, EDX, ESP, call_original};
use glow::HasContext;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// The game's functions `fill` and `finish` replace.
pub const FILL: u32 = 0x87_fad0;
pub const FILL_ISLE: u32 = 0x89_ec10;
pub const FINISH: u32 = 0x88_0fc0;
pub const FINISH_ISLE: u32 = 0x8a_0100;

/// Where 0x806f60 calls the first from: for the object, and for what it carries.
const OBJECT: u32 = 0x80_7428;
const CARRIED: u32 = 0x80_7573;
/// The corners in the mask (a pointer), the object being drawn, the model being drawn.
const CORNERS: u32 = 0xe9_ce04;
const THING: u32 = 0xea_1ae8;
const MODEL: u32 = 0xfa_93bc;
/// The mask's width and height, and the texel for each 8 points of it (u16).
const WIDTH: u32 = 0xc3_9b08;
const TEXELS: u32 = 0xfa_95c4;

/// The mask's size, the texture's.
const MASK: (i32, i32) = (128, 64);
const SIDE: i32 = 32;

/// `at` with the addresses only used here.
fn here(a: u32) -> u32 {
    match (title(), a) {
        (Title::CreatureIsle, OBJECT | CARRIED) => a + 0x1_ccf0,
        (Title::CreatureIsle, WIDTH) => 0xca_d0cc,
        _ => at(a),
    }
}

/// Whether the shadows are drawn here. `BW_SHADOWS=cpu`: by the game's own code; `alt`: by turns,
/// changing with every report of `BW_SAMPLE` (to compare the two in one run).
static ON: AtomicBool = AtomicBool::new(true);

fn choice() -> &'static str {
    static C: OnceLock<String> = OnceLock::new();
    C.get_or_init(|| std::env::var("BW_SHADOWS").unwrap_or_default())
}

/// A report of the profiler: what it measured, and the change for the next one (`alt`).
pub fn report() -> &'static str {
    let was = ON.load(Relaxed);
    if choice() == "alt" {
        ON.store(!was, Relaxed);
    }
    if was && choice() != "cpu" { "shadows: gpu" } else { "shadows: cpu" }
}

/// An outline: its corners (x, y in the mask, 1: only every other line is filled) and the triangles
/// seen from one side and from both; the texels for 0...8 points.
#[derive(Default)]
pub struct Outline {
    corners: Vec<[f32; 3]>,
    one_side: Vec<u32>,
    both_sides: Vec<u32>,
    levels: [u16; 9],
}

/// The shadow being made.
#[derive(Default)]
struct Now {
    outline: Outline,
    /// the calls of `FILL` left out (ecx, edx, its arguments), should the game have to do them
    calls: Vec<[u32; 5]>,
    /// the game does this one
    cpu: bool,
}

thread_local! {
    static NOW: RefCell<Now> = RefCell::new(Now::default());
    /// the outlines by where the game keeps their pixels
    static MADE: RefCell<HashMap<u32, Outline, AddrHash>> = RefCell::new(HashMap::default());
}

/// Outlines kept (textures freed since leave theirs behind).
const KEPT: usize = 64;

/// The mark: three words nothing else begins with, then where the pixels are.
const MARK: [u32; 3] = [0x5ad0_57a1, 0x0ff5_e7ed, 0xb1ac_c0de];

/// Fill the triangles of a model (ecx) in the mask at edx; arguments: 32, the corners, the shadow.
pub fn fill(c: &mut Cpu) {
    let m = mem();
    let sp = c.r[ESP];
    let (from, corners, shadow) = (m.rd32(sp), m.rd32(sp + 8), m.rd32(sp + 12));
    if from != here(OBJECT) && from != here(CARRIED) {
        return call_original(c, function(FILL));
    }
    let cpu = NOW.with_borrow_mut(|n| {
        // the first model of a shadow
        if from == here(OBJECT) && corners == m.rd32(at(CORNERS)) {
            *n = Now::default();
        }
        if by_itself(sp + 16) {
            *n = Now { cpu: true, ..Now::default() };
        }
        if n.calls.is_empty() {
            n.cpu |= choice() == "cpu" || !ON.load(Relaxed);
        }
        n.cpu
    });
    if cpu {
        return call_original(c, function(FILL));
    }
    let model = c.r[ECX];
    let call = [model, c.r[EDX], m.rd32(sp + 4), corners, shadow];
    m.wr32(at(MODEL), model);
    // does the object have two sides?
    let thing = m.rd32(at(THING));
    let method = if title() == Title::CreatureIsle { 0x1fc } else { 0x1f8 };
    c.r[ECX] = thing;
    let two = guest_call(c, m.rd32(m.rd32(thing) + method), &[]) != 0;
    NOW.with_borrow_mut(|n| {
        n.calls.push(call);
        n.outline.add(model, corners, two, m.rd32(shadow + 0x3c) != 0);
    });
    c.r[ESP] = sp + 16;
}

/// Has 0x806f60 (its stack at `sp`) had one of the two draw itself into a picture of its own? That
/// one is joined with the texture's pixels: the game makes them.
fn by_itself(sp: u32) -> bool {
    mem().rd32(sp + 0x80) != 0
}

/// `FILL` or `FINISH` in the running program.
fn function(a: u32) -> u32 {
    if title() == Title::CreatureIsle { a + 0x1_f140 } else { a }
}

/// Make the pixels (at edx, argument: bytes a row) of the shadow at ecx from its mask.
pub fn finish(c: &mut Cpu) {
    let m = mem();
    let (sp, shadow, pixels) = (c.r[ESP], c.r[ECX], c.r[EDX]);
    let mut now = NOW.take();
    let size = (m.rd32(here(WIDTH)) as i32, m.rd32(here(WIDTH) + 4) as i32);
    if now.calls.is_empty() || by_itself(sp + 8) || size != MASK {
        for [model, mask, a, b, d] in now.calls {
            (c.r[ECX], c.r[EDX]) = (model, mask);
            guest_original(c, function(FILL), &[a, b, d]);
        }
        if is_marked(pixels) {
            m.slice(pixels, 16).fill(0);
        }
        (c.r[ECX], c.r[EDX]) = (shadow, pixels);
        return call_original(c, function(FINISH));
    }
    // the game fades the finished texels, the same for all of them
    let fade = m.rd32(shadow + 0x10);
    now.outline.levels = std::array::from_fn(|n| faded(m.rd16(at(TEXELS) + 2 * ((1 << n) - 1)), fade));
    for (k, v) in MARK.into_iter().chain([pixels]).enumerate() {
        m.wr32(pixels + 4 * k as u32, v);
    }
    MADE.with_borrow_mut(|made| {
        if made.len() >= KEPT && !made.contains_key(&pixels) {
            made.clear();
        }
        made.insert(pixels, now.outline);
    });
    c.r[EAX] = 0;
    c.r[ESP] = sp + 8;
}

/// Run the original of a hooked function that takes its arguments off the stack.
fn guest_original(c: &mut Cpu, f: u32, args: &[u32]) {
    let sp = c.r[ESP];
    for &a in args.iter().rev().chain([&0]) {
        c.r[ESP] -= 4;
        mem().wr32(c.r[ESP], a);
    }
    call_original(c, f);
    c.r[ESP] = sp;
}

/// A texel as 0x80769a leaves it.
fn faded(v: u16, fade: u32) -> u16 {
    if fade == 0xff { v } else { (v as i32).wrapping_mul(fade as i32).wrapping_div(255) as u16 & 0xf000 }
}

fn is_marked(pixels: u32) -> bool {
    let m = mem();
    (0..3).all(|k| m.rd32(pixels + 4 * k as u32) == MARK[k])
}

/// A surface's pixels carry the mark of a shadow: whose outline to draw.
pub fn marked(pixels: u32) -> Option<u32> {
    is_marked(pixels).then(|| mem().rd32(pixels + 12))
}

impl Outline {
    /// Add a model's meshes; their corners lie one after the other at `corners`.
    fn add(&mut self, model: u32, mut corners: u32, two: bool, half: bool) {
        let m = mem();
        for k in 0..m.rd32(model + 4) {
            let mesh = m.rd32(m.rd32(model + 8) + 4 * k);
            let (n, triangles) = (m.rd32(mesh + 0x10), m.rd32(mesh + 0x18) as usize);
            let first = self.corners.len() as u32;
            let float = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
            // the game's lines begin and end at whole y
            let points = m.slice(corners, 8 * n as usize).chunks_exact(8);
            self.corners.extend(points.map(|p| [float(&p[..4]), float(&p[4..]).trunc(), half as u32 as f32]));
            let list = m.slice(m.rd32(mesh + 0x1c), 6 * triangles).chunks_exact(2);
            let to = if two || m.rd8(mesh + 5) & 1 != 0 { &mut self.both_sides } else { &mut self.one_side };
            to.extend(list.map(|i| first + u16::from_le_bytes([i[0], i[1]]) as u32));
            corners += 8 * n;
        }
    }
}

/// The game fills points from the whole x left of an edge to the one left of the other, on lines at
/// whole y, the last one not: moved so that GL, which goes by the points' middles, takes the same.
const FILL_VS: &str = r#"
layout(location = 0) in vec3 corner;
flat out int half_lines;
void main() {
    half_lines = int(corner.z);
    vec2 at = corner.xy + vec2(-0.5, 0.5 - 1.0 / 64.0);
    gl_Position = vec4(at / vec2(64.0, 32.0) - 1.0, 0.0, 1.0);
}
"#;

const FILL_FS: &str = r#"
flat in int half_lines;
out vec4 color;
void main() {
    if (half_lines != 0 && (int(gl_FragCoord.y) & 1) == 0) discard;
    color = vec4(1.0);
}
"#;

const TEXELS_VS: &str = r#"
void main() {
    gl_Position = vec4(vec2(gl_VertexID & 1, gl_VertexID >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
"#;

const TEXELS_FS: &str = r#"
uniform sampler2D mask;
// for 0...8 points, and the edge's
uniform vec4 levels[10];
out vec4 color;
void main() {
    ivec2 t = ivec2(gl_FragCoord.xy);
    int n = 0;
    for (int k = 0; k < 8; k++) n += int(texelFetch(mask, t * ivec2(4, 2) + ivec2(k & 3, k >> 2), 0).r > 0.5);
    bool edge = min(t.x, t.y) == 0 || max(t.x, t.y) == 31;
    color = levels[edge ? 9 : n];
}
"#;

/// The GL side.
pub struct Shadows {
    fill: glow::Program,
    texels: glow::Program,
    levels: Option<glow::UniformLocation>,
    mask: glow::Texture,
    mask_fbo: glow::Framebuffer,
    texture_fbo: glow::Framebuffer,
    vao: glow::VertexArray,
    corners: glow::Buffer,
}

fn bytes_of<T: Copy>(v: &[T]) -> &[u8] {
    // u32 and [f32; 3]: no padding
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, size_of_val(v)) }
}

impl Shadows {
    pub fn new(gl: &glow::Context) -> Shadows {
        let (fill, texels) = (super::gl::compile(gl, FILL_VS, FILL_FS), super::gl::compile(gl, TEXELS_VS, TEXELS_FS));
        let mask = super::gl::texture(gl, false);
        super::gl::upload(gl, mask, &vec![0; (MASK.0 * MASK.1) as usize], MASK.0 as u32, MASK.1 as u32);
        unsafe {
            let mask_fbo = gl.create_framebuffer().expect("GL framebuffer");
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(mask_fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(mask), 0);
            let vao = gl.create_vertex_array().expect("GL vertex array");
            gl.bind_vertex_array(Some(vao));
            let corners = gl.create_buffer().expect("GL buffer");
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(corners));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 12, 0);
            let indices = gl.create_buffer().expect("GL buffer");
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(indices));
            gl.bind_vertex_array(None);
            Shadows {
                levels: gl.get_uniform_location(texels, "levels"),
                fill,
                texels,
                mask,
                mask_fbo,
                texture_fbo: gl.create_framebuffer().expect("GL framebuffer"),
                vao,
                corners,
            }
        }
    }

    /// Draw the outline of the pixels at `whose` into `tex` (32x32, RGBA); `rgba`: a texel's colour,
    /// `edge`: the texel around it. GL is left with another framebuffer, program and texture (unit 0),
    /// without scissor, blending, depth test and culling.
    pub fn draw(&self, gl: &glow::Context, tex: glow::Texture, whose: u32, edge: u16, rgba: impl Fn(u16) -> [f32; 4]) {
        MADE.with_borrow(|made| {
            let none = Outline::default();
            let o = made.get(&whose).unwrap_or(&none);
            let levels: Vec<[f32; 4]> = o.levels.iter().chain([&edge]).map(|&v| rgba(v)).collect();
            unsafe {
                gl.disable(glow::SCISSOR_TEST);
                gl.disable(glow::BLEND);
                gl.disable(glow::DEPTH_TEST);
                gl.enable(glow::CULL_FACE);
                gl.cull_face(glow::FRONT);
                gl.color_mask(true, true, true, true);

                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.mask_fbo));
                gl.viewport(0, 0, MASK.0, MASK.1);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.use_program(Some(self.fill));
                gl.bind_vertex_array(Some(self.vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.corners));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes_of(&o.corners), glow::STREAM_DRAW);
                let (one, both) = (o.one_side.len(), o.both_sides.len());
                gl.buffer_data_size(glow::ELEMENT_ARRAY_BUFFER, 4 * (one + both) as i32, glow::STREAM_DRAW);
                gl.buffer_sub_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, 0, bytes_of(&o.one_side));
                gl.buffer_sub_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, 4 * one as i32, bytes_of(&o.both_sides));
                if one != 0 {
                    gl.draw_elements(glow::TRIANGLES, one as i32, glow::UNSIGNED_INT, 0);
                }
                gl.disable(glow::CULL_FACE);
                if both != 0 {
                    gl.draw_elements(glow::TRIANGLES, both as i32, glow::UNSIGNED_INT, 4 * one as i32);
                }

                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.texture_fbo));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
                gl.viewport(0, 0, SIDE, SIDE);
                gl.use_program(Some(self.texels));
                gl.uniform_4_f32_slice(self.levels.as_ref(), levels.as_flattened());
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.mask));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.bind_vertex_array(None);
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fading() {
        assert_eq!(faded(0x8000, 0xff), 0x8000);
        assert_eq!(faded(0x8000, 0x80), 0x4000);
        assert_eq!(faded(0x7000, 0x80), 0x3000);
        assert_eq!(faded(0x8000, 0), 0);
    }
}
