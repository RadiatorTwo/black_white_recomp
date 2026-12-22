//! The landscape on the GPU. The game's function for a block of land (0x874aa0) computes 17x17
//! corners (position, haze, colours), clips every triangle at the picture's edges, projects,
//! leaves out the ones facing away and hands Direct3D the finished corners, for several passes
//! over the same block (ground, detail, coast). Here the block's cells lie in a GL buffer as the
//! game keeps them, a vertex shader computes the corners and GL clips.
//!
//! The game's function still runs, for its materials and states. `patch` leads it through the
//! place of a second version of its loops that never runs here (0x7a1800, for processors with
//! SSE) to our `block`, and past its loops. With no corners made (their count 0, its loops over
//! them do nothing) its DrawIndexedPrimitive calls come to `draw`, which tells the pass by where
//! it was called from.

use super::d3d::{self, OwnProgram, Pipe, Render};
use super::mem;
use crate::game::Title;
use crate::image::Image;
use crate::rt::{Cpu, EAX, EDI, EDX, ESI, ESP};
use super::gl_thread::Context;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// The guest function `block` stands for (a lone `ret`, put there by `patch`).
pub const HOOK: u32 = 0x7a_1860;
pub const HOOK_ISLE: u32 = place(HOOK, Title::CreatureIsle);
/// The same for `shade`.
pub const SHADE: u32 = 0x7a_1940;
pub const SHADE_ISLE: u32 = place(SHADE, Title::CreatureIsle);

/// Where the running program has what lies at `a` in the main game. The addresses here are the
/// main game's; the add-on has the same code and tables, moved by as much within each of these
/// parts (every address used here was compared, instruction by instruction).
pub(super) const fn place(a: u32, title: Title) -> u32 {
    if matches!(title, Title::BlackWhite) {
        return a;
    }
    a + match a {
        0x7a_1800..=0x7a_19ff => 0x1_8110,
        0x80_a9cb..=0x80_aa42 => 0x1_ccf0,
        0x82_f810 => 0x1_d3d0,
        0x84_ba90..=0x84_c3bf => 0x1_d970,
        0x85_6d40..=0x85_b243 => 0x1_ed30,
        0x87_4aa0..=0x87_92df => 0x1_f120,
        0x8a_a398 => 0x2_afec,
        0x8a_b270..=0x8a_b418 => 0x2_b078,
        0x8c_f1c0 => 0x2_d84c,
        0x8d_151c => 0x2_e288,
        0x9a_3c14..=0x9a_3c18 => 0x7_0368,
        0xc3_720c..=0xc3_7d8c => 0x7_3580,
        0xc3_86ec => 0x7_35f0,
        0xc3_9264 => 0x7_35c4,
        0xe4_37e0..=0xe8_39f4 => 0x8_8920,
        0xe9_a130..=0xea_9eb8 => 0x8_4960,
        0xec_a628..=0xed_d90c => 0x8_4980,
        0xf0_3140..=0xf0_5180 => 0x8_4a60,
        0xfa_92dc => 0x8_4a68,
        0xfa_9398..=0xfa_a7e0 => 0x8_4a6c,
        _ => panic!("no address of the add-on"),
    }
}

/// `place` in the running program.
pub(super) fn at(a: u32) -> u32 {
    place(a, super::title())
}

/// The game's arrays for a block's corners and triangles, and their counts.
const VERTS: u32 = 0xe4_37e0;
const INDICES: u32 = 0xea_5de0;
const COAST_INDICES: u32 = 0xea_1de0;
const INDEX_COUNT: u32 = 0xea_9ea4;
const VERT_COUNT: u32 = 0xea_9ea8;

/// A block has 17 x 17 cells of 8 bytes (blue, green, red, light; height, -, flags).
const SIDE: usize = 17;
const CELLS: usize = SIDE * SIDE;
const CELL_BYTES: usize = CELLS * 8;

/// Lead the block function through `block`; false if the code there is not the one we know.
pub fn patch(img: &mut Image, title: Title) -> bool {
    let at = |a: u32| place(a, title);
    let mut fld = vec![0xd9, 0x05];
    fld.extend(at(0x8a_a398).to_le_bytes());
    let mut count = vec![0xa1];
    count.extend(at(INDEX_COUNT).to_le_bytes());
    let known: [(u32, &[u8]); 6] = [
        // je past the call of the SSE version
        (0x87_4ab5, &[0x74, 0x0c, 0xe8]),
        (0x87_4ac3, &[0x8b, 0x8a, 0x30, 0x09, 0x00, 0x00]),
        (0x87_5349, &count),
        // fld [0x8aa398] in the last pass's function
        (0x87_90f3, &fld),
        // a creature's shadow on the block: before its loops, and after them
        (0x87_8432, &[0x8b, 0x82, 0x1c, 0x09, 0x00, 0x00]),
        (0x87_860f, &count),
    ];
    if known.iter().any(|(a, b)| img.read(at(*a), b.len()).as_deref() != Some(b)) {
        return false;
    }
    let rel = |from: u32, to: u32| at(to).wrapping_sub(at(from) + 4).to_le_bytes();
    let (first, last) = (0x7a_1800u32, 0x7a_1820u32);
    let mut code = vec![0x8b, 0xfa, 0xe8]; // mov edi, edx; call HOOK
    code.extend(rel(first + 3, HOOK));
    code.extend([0x8b, 0x55, 0xf8, 0x85, 0xc0, 0x0f, 0x84]); // mov edx, [ebp-8]; test eax, eax; je
    code.extend(rel(first + 14, 0x87_4ac3)); // the game's loops
    code.push(0xe9);
    code.extend(rel(first + 19, 0x87_5349)); // past them
    img.write(at(first), &code);
    let mut code = vec![0x66, 0x83, 0x3d]; // cmp word [VERT_COUNT], 0
    code.extend(at(VERT_COUNT).to_le_bytes());
    code.extend([0, 0x75, 11]); // jne
    code.extend([0x53, 0x55, 0x56, 0x8b, 0xf1, 0x57, 0xe9]); // its pushes, mov esi, ecx; jmp
    code.extend(rel(last + 17, 0x87_923b));
    code.extend(&fld);
    code.push(0xe9); // the instruction replaced; jmp
    code.extend(rel(last + 28, 0x87_90f9));
    img.write(at(last), &code);
    img.write(at(HOOK), &[0xc3]);
    // the shadow in esi, the block in edx, the height it lies at in st(0)
    let shade = 0x7a_1948u32;
    let mut code = vec![0xd9, 0x15]; // fst [INDICES]
    code.extend(at(INDICES).to_le_bytes());
    code.push(0xe8); // call SHADE
    code.extend(rel(shade + 7, SHADE));
    code.extend([0x85, 0xc0, 0x74, 7, 0xdd, 0xd8, 0xe9]); // test eax, eax; je; fstp st(0); jmp
    code.extend(rel(shade + 18, 0x87_860f)); // past its loops
    code.extend([0x8b, 0x82, 0x1c, 0x09, 0x00, 0x00, 0xe9]); // the instruction replaced; jmp
    code.extend(rel(shade + 29, 0x87_8438));
    img.write(at(shade), &code);
    img.write(at(SHADE), &[0xc3]);
    let mut jump = vec![0xe9];
    jump.extend(rel(0x87_8433, shade));
    jump.push(0x90);
    img.write(at(0x87_8432), &jump);
    let mut jump = vec![0x90, 0x90, 0xe9];
    jump.extend(rel(0x87_4ab8, first));
    img.write(at(0x87_4ab5), &jump);
    let mut jump = vec![0xe9];
    jump.extend(rel(0x87_90f4, last));
    jump.push(0x90);
    img.write(at(0x87_90f3), &jump);
    true
}

/// The torches' light burning as steadily as the hand's; false if the code there is not the one we
/// know. The game shakes them: every 30 ms (0x823460) it moves each torch's light on the ground by
/// up to half a unit and changes its glow's size by up to 0.1 of 3, at random, so every light in a
/// village flickered 33 times a second. The random ranges are 0 now (the numbers are still drawn:
/// the game's other random events stay as they were).
///
/// And the light's edge: a corner takes the torch's step (0..47) only where that is brighter than
/// the night (0x8229b0). The colour table (0x869850) has the night's colour at step
/// `green * 48 / 256` of the night's colour, but the comparison takes the green from the table's
/// last entry, which is already brightened (by 255/200): 16 instead of 12, a hard edge of four
/// steps. It reads the night's colour itself now.
pub fn steady_torches(img: &mut Image, title: Title) -> bool {
    // the first push of a range, the comparison, the green of the table's last entry, the green
    // of the night's colour
    let (shake, code, table, night) = match title {
        Title::BlackWhite => (0x82_34ebu32, 0x82_2b15u32, 0xed_dd09u32, 0xfa_26a5u32),
        Title::CreatureIsle => (0x84_06ab, 0x83_fcd5, 0xf6_2689, 0x102_710d),
    };
    let push = |v: f32| [&[0x68], &v.to_le_bytes()[..]].concat();
    let ranges = [(0, 0.5), (5, -0.5), (28, 0.5), (36, -0.5), (49, 0.1), (54, -0.1)];
    let load = |from: u32| [&[0xa0], &from.to_le_bytes()[..]].concat(); // mov al, [from]
    if img.read(code, 5) != Some(load(table)) || ranges.iter().any(|(o, v)| img.read(shake + o, 5) != Some(push(*v))) {
        return false;
    }
    for (o, _) in ranges {
        img.write(shake + o, &push(0.0));
    }
    img.write(code, &load(night));
    true
}

/// Whether the blocks are drawn here. `BW_LAND=cpu`: by the game's own loops; `alt`: by turns,
/// changing with every report of `BW_SAMPLE` (to compare the two in one run).
static ON: AtomicBool = AtomicBool::new(true);

fn choice() -> &'static str {
    static C: OnceLock<String> = OnceLock::new();
    C.get_or_init(|| std::env::var("BW_LAND").unwrap_or_default())
}

/// A report of the profiler: what it measured, and the change for the next one (`alt`).
pub fn report() -> &'static str {
    let was = ON.load(Relaxed);
    if choice() == "alt" {
        ON.store(!was, Relaxed);
    }
    if was && choice() != "cpu" { "land: gpu" } else { "land: cpu" }
}

thread_local! {
    static BLOCK: Cell<Block> = const { Cell::new(NO_BLOCK) };
    /// The shadow `shade` took, and the height it lies at.
    static SHADOW: Cell<(u32, f32)> = const { Cell::new((0, 0.0)) };
}

const NO_BLOCK: Block = Block { at: 0, ready: false, slot: 0, first: 0, count: 0 };

/// The block being drawn: its address, and once `ready` its cells' place in the buffer and its
/// triangles'.
#[derive(Clone, Copy)]
struct Block {
    at: u32,
    ready: bool,
    slot: usize,
    first: usize,
    count: usize,
}

/// A block of land (edi) is to be drawn: eax 1 if we do it. For the game there are no corners
/// and one triangle, whose corner is not transparent (else it leaves out the coast's pass).
pub fn block(c: &mut Cpu) {
    c.r[ESP] += 4;
    if choice() == "cpu" || !ON.load(Relaxed) {
        BLOCK.set(NO_BLOCK);
        c.r[EAX] = 0;
        return;
    }
    let m = mem();
    m.wr32(at(INDEX_COUNT), 3);
    m.wr16(at(VERT_COUNT), 0);
    m.wr32(at(INDICES), 0);
    m.wr16(at(INDICES) + 4, 0);
    m.wr32(at(VERTS) + 0x10, 0xff00_0000);
    BLOCK.set(Block { at: c.r[EDI], ready: false, slot: 0, first: 0, count: 0 });
    c.r[EAX] = 1;
}

/// A creature's shadow (esi) is to be drawn on the block (edx) just drawn (0x878350, which draws the
/// block's triangles once more with the shadow's texture): eax 1 if we do it. Its own loops need the
/// corners the block's left behind, and we left none.
pub fn shade(c: &mut Cpu) {
    c.r[ESP] += 4;
    c.r[EAX] = (BLOCK.get().at == c.r[EDX]) as u32;
    if c.r[EAX] != 0 {
        let m = mem();
        SHADOW.set((c.r[ESI], f32::from_bits(m.rd32(at(INDICES)))));
        m.wr32(at(INDEX_COUNT), 3);
        m.wr16(at(VERT_COUNT), 0);
    }
}

/// A DrawIndexedPrimitive call of the device (`n` vertices at `verts`): true if it is one of a
/// block's passes, which is drawn then. `from`: where the game's function that made it (0x82f810)
/// was called from.
pub fn draw(verts: u32, n: u32, idx: u32, from: u32) -> bool {
    if verts != at(VERTS) || n != 0 || (idx != at(INDICES) && idx != at(COAST_INDICES)) {
        return false;
    }
    // the place in the main game's code
    let pass = match from.wrapping_sub(at(0x87_4aa0) - 0x87_4aa0) {
        0x87_9073 => Pass::Under,
        0x87_5574 => Pass::Detail,
        0x87_5627 => Pass::Ground,
        0x87_5810 => Pass::Fading,
        0x87_5b9d => Pass::Coast,
        0x87_92cb => Pass::Over,
        0x87_86c0 => Pass::Shadow,
        _ => return false,
    };
    d3d::draw_land(pass);
    super::sample::DRAWS.fetch_add(1, Relaxed);
    true
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pass {
    /// before the ground, with a matrix for its texture (0x878f70)
    Under,
    /// the detail texture alone
    Detail,
    Ground,
    /// the detail texture over the ground, fading out with the distance
    Fading,
    Coast,
    /// after everything, with a matrix, without haze (0x8790f0)
    Over,
    /// a creature's shadow (`shade`)
    Shadow,
}

/// A value that changes evenly over the block: per column, per row, at the first corner.
#[derive(Clone, Copy)]
struct Flat([f32; 3]);

impl Flat {
    fn scale(self, k: f32) -> Flat {
        Flat(self.0.map(|v| v * k))
    }
    fn plus(self, d: f32) -> Flat {
        Flat([self.0[0], self.0[1], self.0[2] + d])
    }
    fn add(self, o: Flat) -> Flat {
        Flat([0, 1, 2].map(|k| self.0[k] + o.0[k]))
    }
}

const VS: &str = r#"
#extension GL_ARB_cull_distance : enable
// the blocks' cells: blue, green, red, light; height, -, flags
uniform usamplerBuffer cells;
// five a pass of a block: see `pass` in Land::pass_of; then the block's place in `cells`, the
// texture's slot, the alpha test (function, 8 bits of reference)
uniform samplerBuffer rows;
layout(std140) uniform Light { uvec4 light[64]; };
uniform vec2 size;
uniform vec2 origin;
// see Land::world
uniform vec4 world[8];
invariant gl_Position;
flat out vec4 bounds;
flat out int slot;
flat out int alpha_func;
flat out float alpha_ref;
centroid out vec4 diffuse;
centroid out vec4 specular;
centroid out vec2 uv;
centroid out float eye;
#ifdef GL_ARB_cull_distance
out float gl_CullDistance[1];
#endif

vec4 argb(uint v) {
    return vec4(v >> 16 & 255u, v >> 8 & 255u, v & 255u, v >> 24);
}

void main() {
    // each pass of a block has its own 289 corners: which it is, and which of its corners
    int row = 5 * (gl_VertexID / 289);
    int n = gl_VertexID % 289;
    vec4 pass[4];
    for (int k = 0; k < 4; k++) pass[k] = texelFetch(rows, row + k);
    vec4 info = texelFetch(rows, row + 4);
    slot = int(info.y);
    int test = int(info.z);
    alpha_func = test >> 8;
    alpha_ref = float(test & 255);
    uvec2 c = texelFetch(cells, int(info.x) * 289 + n).xy;
    uvec4 bgrl = uvec4(c.x, c.x >> 8, c.x >> 16, c.x >> 24) & 255u;
    uvec4 cell = uvec4(c.y & 255u);
    vec3 at = vec3(n % 17, n / 17, 1.0);
    // up to 3 the land is the sea's height
    float height = cell.x > 3u ? float(cell.x) * world[3].w : 0.0;
    vec4 p = vec4(pass[0].x + at.y * world[4].x, height, pass[0].y + at.x * world[4].x, 1.0);
    vec3 v = vec3(dot(world[0], p), dot(world[1], p), dot(world[2], p));

    // the colours, 0...255 as the game's
    vec4 dif = argb(light[bgrl.w >> 2][bgrl.w & 3u]);
    vec4 spe = vec4(bgrl.zyx, pass[0].z != 0.0 && cell.x <= 1u ? 0.0 : 255.0);
    if (pass[0].w != 0.0) {
        vec4 haze = world[7];
        if (pass[0].w != 2.0) {
            float t = (clamp(v.z, world[4].y, world[4].z) - world[4].y) / world[4].w;
            haze = vec4(roundEven(world[5].rgb * t), 256.0 - trunc(world[5].w * t));
        }
        spe.rgb = min(spe.rgb + haze.rgb, 255.0);
        if (haze.w < 256.0) dif.rgb = floor(dif.rgb * haze.w / 256.0);
    }
    float d = dot(pass[3].xyz, at);
    float end = pass[2].w;
    if (pass[1].w == 1.0) {
        if (d > end) dif.a = 0.0;
        else if (d > -end) dif.a = clamp(roundEven((end - d) * pass[3].w), 0.0, 255.0);
    } else if (pass[1].w == 2.0) {
        if (d >= end) dif = vec4(vec3(255.0), spe.a);
        else if (d > -end && spe.a != 0.0) dif = vec4(vec3(255.0), clamp(roundEven(255.0 - (end - d) * pass[3].w), 0.0, 255.0));
        else dif = vec4(0.0);
    } else if (pass[1].w == 3.0) {
        // a shadow: none on the sea
        dif = vec4(cell.x > 1u ? 255.0 : 0.0);
        spe = vec4(0.0);
    }
#ifdef GL_ARB_cull_distance
    // only behind what casts it: as in the game a triangle is left out if all its corners are
    // before that. Not gl_ClipDistance: with it on, the depths are no longer exactly those of the
    // land below, and the shadow flickers.
    gl_CullDistance[0] = pass[1].w == 3.0 ? d - end : 1.0;
#endif

    // on the screen x = (v.x / v.z + 1) * half the width, as the device's shader takes it from
    // there (its offsets included), times v.z
    vec2 half_size = world[3].xy;
    vec2 screen = vec2(v.x + v.z, v.z - v.y) * half_size + (world[6].xy - origin + 0.5 - 1.0 / 64.0) * v.z;
    vec2 q = screen / size * 2.0 - v.z;
    float near = world[3].z;
    gl_Position = vec4(q.x, -q.y, v.z - 2.0 * near, v.z);
    eye = v.z / near;
    diffuse = dif / 255.0;
    specular = spe / 255.0;
    uv = vec2(dot(pass[1].xyz, at), dot(pass[2].xyz, at)) + world[6].zw;
    bounds = vec4(-1e30, -1e30, 1e30, 1e30);
}
"#;

/// A block's cells as last put in the buffer, and its triangles made since its flags changed:
/// (what they depend on, first, count).
struct Slot {
    n: usize,
    cells: Box<[u8; CELL_BYTES]>,
    lists: Vec<(u32, usize, usize)>,
}

/// Blocks the buffer has room for (the whole land is 32 x 32), and 16-bit indices.
const SLOTS: usize = 1024;
const ROOM: usize = 4 << 20;

/// Vec4s of a pass, and passes the buffer of them has room for.
const ROW: usize = 5;
const ROWS: usize = 1 << 13;
/// The texture units of the cells and of the passes (behind the textures', see `d3d::many_program`).
const CELLS_UNIT: u32 = 15;
const ROWS_UNIT: u32 = 16;

/// The GL side of the land, and the passes of blocks waiting to be drawn together.
pub struct Land {
    prog: OwnProgram,
    world: Option<glow::UniformLocation>,
    /// what it has, and what the waiting ones need
    world_is: [f32; 32],
    world_next: [f32; 32],
    /// the 256 colours of the light
    light: glow::Buffer,
    light_is: Vec<u8>,
    vao: glow::VertexArray,
    cells: glow::Buffer,
    indices: glow::Buffer,
    slots: HashMap<u32, Slot>,
    /// indices used
    used: usize,
    /// the passes' buffer, written on and on (new storage when full), and where the next goes
    rows: glow::Buffer,
    row_at: usize,
    /// what waits: the state it is drawn with, the passes, the blocks' places, their triangles
    pipe: Option<Pipe>,
    waiting: Vec<[f32; 4 * ROW]>,
    places: Vec<usize>,
    counts: Vec<i32>,
    starts: Vec<usize>,
}

impl Land {
    pub fn new(gl: &Context) -> Land {
        let prog = d3d::many_program(gl, VS, false);
        unsafe {
            // the shader's two buffers stay bound to texture units nothing else uses
            gl.use_program(Some(prog.prog));
            let fetched = |unit: u32, name: &str, format: u32, bytes: usize| {
                let b = gl.create_buffer().expect("GL buffer");
                gl.bind_buffer(glow::TEXTURE_BUFFER, Some(b));
                gl.buffer_data_size(glow::TEXTURE_BUFFER, bytes as i32, glow::DYNAMIC_DRAW);
                let t = gl.create_texture().expect("GL texture");
                gl.active_texture(glow::TEXTURE0 + unit);
                gl.bind_texture(glow::TEXTURE_BUFFER, Some(t));
                gl.tex_buffer(glow::TEXTURE_BUFFER, format, Some(b));
                gl.uniform_1_i32(gl.get_uniform_location(prog.prog, name).as_ref(), unit as i32);
                b
            };
            let cells = fetched(CELLS_UNIT, "cells", glow::RG32UI, SLOTS * CELL_BYTES);
            let rows = fetched(ROWS_UNIT, "rows", glow::RGBA32F, ROWS * ROW * 16);
            gl.active_texture(glow::TEXTURE0);
            // the program in use is another now
            super::gl::TOUCHED.store(true, Relaxed);
            let light = gl.create_buffer().expect("GL buffer");
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(light));
            gl.buffer_data_size(glow::UNIFORM_BUFFER, 1024, glow::DYNAMIC_DRAW);
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, 0, Some(light));
            if let Some(k) = gl.get_uniform_block_index(prog.prog, "Light") {
                gl.uniform_block_binding(prog.prog, k, 0);
            }
            let vao = gl.create_vertex_array().expect("GL vertex array");
            gl.bind_vertex_array(Some(vao));
            let indices = gl.create_buffer().expect("GL buffer");
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(indices));
            gl.buffer_data_size(glow::ELEMENT_ARRAY_BUFFER, (ROOM * 2) as i32, glow::DYNAMIC_DRAW);
            gl.bind_vertex_array(None);
            let at = |n: &str| gl.get_uniform_location(prog.prog, n);
            Land {
                world: at("world"),
                prog,
                world_is: [f32::NAN; 32],
                world_next: [0.0; 32],
                light,
                light_is: Vec::new(),
                vao,
                cells,
                indices,
                slots: HashMap::new(),
                used: 0,
                rows,
                row_at: 0,
                pipe: None,
                waiting: Vec::new(),
                places: Vec::new(),
                counts: Vec::new(),
                starts: Vec::new(),
            }
        }
    }

    /// Queue a pass of the block being drawn: it joins the waiting ones when their state is its.
    /// `state`: the device's, with the block's texture; `test`: its alpha test.
    pub(super) fn queue(&mut self, r: &mut Render, gl: &Context, pipe: Pipe, state: &Pipe, test: (u32, u32), pass: Pass) {
        let mut b = BLOCK.get();
        if !b.ready {
            self.load(r, gl, &mut b);
            BLOCK.set(b);
        }
        if b.count == 0 {
            return;
        }
        let world = Land::world();
        if self.pipe != Some(pipe) || self.world_next != world || self.waiting.len() == ROWS {
            self.flush(r, gl);
        }
        let slot = r.slot(gl, state).unwrap_or_else(|| {
            self.flush(r, gl);
            r.slot(gl, state).expect("no draw waits")
        });
        (self.pipe, self.world_next) = (Some(pipe), world);
        let mut row = [0.0; 4 * ROW];
        row[..16].copy_from_slice(&Land::pass_of(b.at, pass));
        row[16..19].copy_from_slice(&[b.slot as f32, slot as f32, (test.0 << 8 | test.1) as f32]);
        self.waiting.push(row);
        self.places.push(b.slot);
        self.counts.push(b.count as i32);
        self.starts.push(2 * b.first);
    }

    /// Draw the waiting passes.
    pub(super) fn flush(&mut self, r: &mut Render, gl: &Context) {
        let Some(pipe) = self.pipe.take() else { return };
        let n = self.waiting.len();
        // the triangles are in the order that faces the viewer, clockwise: the game leaves the
        // others out itself
        r.apply(gl, self.prog.prog, &self.prog.u, &pipe);
        unsafe {
            if self.world_is != self.world_next {
                gl.uniform_4_f32_slice(self.world.as_ref(), &self.world_next);
                self.world_is = self.world_next;
            }
            gl.bind_buffer(glow::TEXTURE_BUFFER, Some(self.rows));
            if self.row_at + n > ROWS {
                // full: new storage (the driver keeps the old one while the GPU still reads it)
                gl.buffer_data_size(glow::TEXTURE_BUFFER, (ROWS * ROW * 16) as i32, glow::DYNAMIC_DRAW);
                self.row_at = 0;
            }
            let rows = self.waiting.as_flattened();
            let bytes = std::slice::from_raw_parts(rows.as_ptr() as *const u8, size_of_val(rows));
            gl.buffer_sub_data_u8_slice(glow::TEXTURE_BUFFER, (self.row_at * ROW * 16) as i32, bytes);
            let bases: Vec<i32> = (0..n).map(|k| ((self.row_at + k) * CELLS) as i32).collect();
            gl.bind_vertex_array(Some(self.vao));
            gl.multi_draw(&self.counts, &self.starts, &bases);
            gl.bind_vertex_array(None);
        }
        self.row_at += n;
        self.waiting.clear();
        self.places.clear();
        self.counts.clear();
        self.starts.clear();
        r.free_slots();
        super::sample::BATCHES.fetch_add(1, Relaxed);
    }

    /// What is the same for (nearly) all blocks of a picture.
    fn world() -> [f32; 32] {
        let m = mem();
        let f = |a: u32| f32::from_bits(m.rd32(a));
        let i = |a: u32| m.rd32(a) as i32;

        // the camera's matrix by rows; half the screen, near plane, height of a step; distance of
        // two corners, haze from, to and over; its colour and strength; what 0x82f810 adds to the
        // corners (the screen, the texture); the haze where it is the same everywhere
        let mut w = [0.0f32; 32];
        for k in 0..3 {
            for c in 0..4 {
                w[4 * k + c] = f(at(0xea_9e40) + 4 * k as u32 + 12 * c as u32);
            }
        }
        let strength = i(at(0xc3_7228));
        w[12..16].copy_from_slice(&[f(at(0xe8_39f0)), f(at(0xe8_39f4)), f(at(0xe8_39e0)), f(at(0xc3_720c))]);
        w[16..20].copy_from_slice(&[f(at(0x8a_b414)), f(at(0xc3_7220)), f(at(0xc3_7224)), f(at(0xe9_b6dc))]);
        w[20..24].copy_from_slice(&[f(at(0xc3_7214)), f(at(0xc3_7218)), f(at(0xc3_721c)), (256 - strength) as f32]);
        if i(at(0xfa_9398)) != 0 {
            (w[24], w[25]) = (f(at(0xfa_939c)), f(at(0xfa_93a0)));
        }
        if i(at(0xec_a628)) != 0 && m.rd8(m.rd32(at(0xec_a64c)) + 5) & 0x10 == 0 {
            (w[26], w[27]) = (f(at(0xec_a62c)), f(at(0xec_a630)));
        }
        let haze = m.rd32(at(0xe9_b6d8));
        w[28..32].copy_from_slice(&[(haze >> 16 & 255) as f32, (haze >> 8 & 255) as f32, (haze & 255) as f32, strength as f32]);
        w
    }

    /// A pass of the block at `block`: its place, whether the sea has no light, its haze; its
    /// texture's coordinates (each per column, per row, at the first corner) with how it fades and
    /// to where; the distance it fades by, and how fast.
    fn pass_of(block: u32, pass: Pass) -> [f32; 16] {
        let m = mem();
        let f = |a: u32| f32::from_bits(m.rd32(a));
        let i = |a: u32| m.rd32(a) as i32;
        let of = |k: u32| f(block + k);

        // the texture's coordinates and the distance the pass fades by
        let kind = i(block + 0x938);
        let (step, detail, shift) = (f(at(0x8a_b3d8)), f(at(0x9a_3c18)), f(at(0x9a_3c14)));
        let (du, dv) = (of(0x9c4), of(0x9c8));
        let (col, row) = (Flat([step, 0.0, 0.0]), Flat([0.0, step, 0.0]));
        let fine = |u: Flat, v: Flat| (u.scale(detail).plus(du + shift), v.scale(detail).plus(dv + shift));
        let (u, v) = if kind == 1 { fine(col, row) } else { (col, row) };
        let by = |u: Flat, v: Flat, k: u32| {
            let turn = |a: u32| u.scale(of(k + a)).add(v.scale(of(k + 0x18 + a))).plus(of(k + 0x24 + a));
            (turn(0), turn(8))
        };
        // from a line on the land (constants at `k`: slopes and a point of it)
        let away = |u: Flat, v: Flat, k: u32| {
            let x = v.scale(f(at(0x8d_151c))).plus(of(0x90c)).plus(-f(k + 0xc)).scale(f(k + 8));
            let z = u.scale(f(at(0x8d_151c))).plus(of(0x910)).plus(-f(k + 0x14)).scale(f(k));
            x.add(z.scale(-1.0))
        };
        let none = Flat([0.0; 3]);
        let whole = f(at(0x8a_b270));
        let (uv, d, mode, end, slope) = match pass {
            Pass::Under => (by(u, v, 0x958), none, 0.0, 0.0, 0.0),
            Pass::Ground => ((u, v), none, 0.0, 0.0, 0.0),
            Pass::Detail => (fine(u, v), none, 0.0, 0.0, 0.0),
            Pass::Fading => (fine(u, v), away(u, v, at(0xe9_c508)), 1.0, f(at(0xe9_c52c)), whole / f(at(0xe9_c528))),
            Pass::Coast => {
                let (mut u, mut v) = if kind == 2 { fine(u, v) } else { (u, v) };
                if matches!(kind, 1 | 2) {
                    (u, v) = (u.plus(-du).scale(f(at(0x8a_b418))), v.plus(-dv).scale(f(at(0x8a_b418))));
                }
                let k = f(at(0x8c_f1c0));
                ((u.scale(k), v.scale(k)), away(u, v, at(0xe9_c530)), 2.0, f(at(0xe9_c554)), whole / f(at(0xe9_c550)))
            }
            Pass::Over => (by(col, row, 0x988), none, 0.0, 0.0, 0.0),
            Pass::Shadow => {
                let (s, height) = SHADOW.get();
                let s = |k: u32| f(s + k);
                // where the corners are on the land, and where the light throws them (0x878491)
                let (x, z) = (Flat([0.0, f(at(0x8a_b414)), of(0x90c)]), Flat([f(at(0x8a_b414)), 0.0, of(0x910)]));
                let far = (s(0x18) - s(0x448)) / (height - s(0x448));
                let thrown = |p: Flat, light: u32, from: u32, to: u32| p.plus(-s(light)).scale(far).plus(s(light) - s(from)).scale(1.0 / (s(to) - s(from)));
                ((thrown(x, 0x444, 0x1c, 0x20), thrown(z, 0x44c, 0x24, 0x28)), x.scale(s(0x450)).add(z.scale(s(0x458))), 3.0, s(0x440), 0.0)
            }
        };
        let ([a0, a1, a2], [b0, b1, b2], [d0, d1, d2]) = (uv.0.0, uv.1.0, d.0);
        // the last pass makes its corners anew: no haze, nothing transparent
        let (sea, haze) = if matches!(pass, Pass::Over | Pass::Shadow) { (0, 0) } else { (i(block + 0x928), i(block + 0x940)) };
        let p: [[f32; 4]; 4] = [
            [of(0x90c), of(0x910), (sea != 0) as i32 as f32, haze as f32],
            [a0, a1, a2, mode],
            [b0, b1, b2, end],
            [d0, d1, d2, slope],
        ];
        p.as_flattened().try_into().unwrap()
    }

    /// Bring the block's cells, its triangles and the light into the buffers where they changed.
    fn load(&mut self, r: &mut Render, gl: &Context, b: &mut Block) {
        let m = mem();
        let light = m.slice(at(0xed_d90c), 1024);
        if self.light_is != light {
            self.flush(r, gl);
            unsafe {
                gl.bind_buffer(glow::UNIFORM_BUFFER, Some(self.light));
                gl.buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 0, light);
            }
            self.light_is = light.to_vec();
        }
        let cells: &[u8] = m.slice(b.at, CELL_BYTES);
        if self.slots.len() == SLOTS && !self.slots.contains_key(&b.at) {
            self.flush(r, gl);
            self.slots.clear();
            self.used = 0;
        }
        // waiting passes of this block need its cells as they were
        if self.slots.get(&b.at).is_some_and(|s| self.places.contains(&s.n) && s.cells[..] != *cells) {
            self.flush(r, gl);
        }
        let n = self.slots.len();
        let mut new = false;
        let s = self.slots.entry(b.at).or_insert_with(|| {
            new = true;
            Slot { n, cells: Box::new([0; CELL_BYTES]), lists: Vec::new() }
        });
        if new || s.cells[..] != *cells {
            if s.cells.chunks(8).zip(cells.chunks(8)).any(|(a, b)| a[6..] != b[6..]) {
                s.lists.clear();
            }
            s.cells.copy_from_slice(cells);
            unsafe {
                gl.bind_buffer(glow::TEXTURE_BUFFER, Some(self.cells));
                gl.buffer_sub_data_u8_slice(glow::TEXTURE_BUFFER, (s.n * CELL_BYTES) as i32, cells);
            }
        }
        b.slot = s.n;
        b.ready = true;

        let (lod, edges) = (m.rd32(b.at + 0x930).min(4), m.rd32(b.at + 0x93c));
        let (holes, mirror) = (m.rd32(b.at + 0x934) == 0, m.rd32(at(0xfa_92dc)) != 0);
        let key = lod | (holes as u32) << 4 | (mirror as u32) << 5 | edges << 8;
        if let Some(l) = s.lists.iter().find(|l| l.0 == key) {
            (b.first, b.count) = (l.1, l.2);
            return;
        }
        let trim = [0, 1, 2, 3, 4].map(|k| m.rd32(at(0xe9_a130) + 24 * edges + 4 * k));
        let seam: Vec<u16> = match seam(lod, edges).filter(|_| trim[0] != 0) {
            Some((list, n)) => (0..3 * n).map(|k| m.rd16(at(list) + 2 * k)).collect(),
            None => Vec::new(),
        };
        let list = triangles(&s.cells[..], lod, [trim[1], trim[2], trim[3], trim[4]], holes, mirror, &seam);
        if self.used + list.len() > ROOM {
            self.flush(r, gl);
            // full: every block's triangles are made again when it is drawn
            self.used = 0;
            self.slots.values_mut().for_each(|s| s.lists.clear());
        }
        (b.first, b.count) = (self.used, list.len());
        self.slots.get_mut(&b.at).unwrap().lists.push((key, b.first, b.count));
        self.used += list.len();
        let bytes: Vec<u8> = list.iter().flat_map(|i| i.to_le_bytes()).collect();
        unsafe {
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.indices));
            gl.buffer_sub_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, (b.first * 2) as i32, &bytes);
            gl.bind_vertex_array(None);
        }
    }
}

/// The game's triangles along the edges to coarser neighbours (`edges`: a bit a side): address
/// and count (0x876f26).
fn seam(lod: u32, edges: u32) -> Option<(u32, u32)> {
    let bit = |b: u32| edges & b != 0;
    let of = |corner4: u32, corner2: u32, side: u32, long: u32, short: u32| {
        if bit(4) { (corner4, long) } else if bit(2) { (corner2, long) } else { (side, short) }
    };
    Some(match lod {
        0 if bit(1) => of(0xc3_7584, 0xc3_7470, 0xc3_7230, 46, 24),
        0 if bit(8) => of(0xc3_77ac, 0xc3_7698, 0xc3_72c0, 46, 24),
        0 if bit(4) => (0xc3_73e0, 24),
        0 if bit(2) => (0xc3_7350, 24),
        1 if bit(1) => of(0xc3_7a64, 0xc3_79e0, 0xc3_78c0, 22, 12),
        1 if bit(8) => of(0xc3_7b6c, 0xc3_7ae8, 0xc3_7908, 22, 12),
        1 if bit(4) => (0xc3_7998, 12),
        1 if bit(2) => (0xc3_7950, 12),
        _ => return None,
    })
}

/// A block's triangles as the game lists them (0x876910), as corners of the 17 x 17: two a cell,
/// split by its flag 0x80, none where 0x200 is set (`holes`); `lod` halves the corners each time;
/// `trim`: rows and columns left out at the start and end, where `seam` (corners of the halved
/// grid) takes their place; `mirror` (the picture in the water) turns them round.
fn triangles(cells: &[u8], lod: u32, trim: [u32; 4], holes: bool, mirror: bool, seam: &[u16]) -> Vec<u16> {
    let n = 16usize >> lod;
    let side = n + 1;
    let [r0, r1, c0, c1] = if lod < 2 { trim.map(|t| t as usize) } else { [0; 4] };
    let full = |i: usize| ((i / side << lod) * SIDE + (i % side << lod)) as u16;
    let mut list = Vec::with_capacity(6 * n * n + seam.len());
    let mut at = (r0 != 0) as usize * side + (c0 != 0) as usize;
    let skip = if c0 != 0 || c1 != 0 { 2 } else { 1 };
    // the game counts the flags' cells from the block's first one on, whatever is left out and
    // however coarse
    let mut cell = 0;
    for _ in r0..n.saturating_sub(r1) {
        for _ in c0..n.saturating_sub(c1) {
            let flags = cells.get(8 * cell + 6..8 * cell + 8).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
            if !(holes && flags & 0x200 != 0) {
                let (a, d) = (at, at + side + 1);
                let (b, c) = if mirror { (at + side, at + 1) } else { (at + 1, at + side) };
                list.extend(if flags & 0x80 != 0 { [b, d, c, b, c, a] } else { [a, b, d, a, d, c] }.map(full));
            }
            at += 1;
            cell += 1;
        }
        at += skip;
        cell += 1;
    }
    for t in seam.chunks_exact(3) {
        let (b, c) = if mirror { (t[2], t[1]) } else { (t[1], t[2]) };
        list.extend([t[0], b, c].map(|i| full(i as usize)));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_block() {
        let mut cells = vec![0u8; CELL_BYTES];
        cells[6] = 0x80;
        cells[8 + 7] = 0x02;
        let l = triangles(&cells, 0, [0; 4], true, false, &[]);
        assert_eq!(l.len(), 6 * 255);
        assert_eq!(l[..6], [1, 18, 17, 1, 17, 0]);
        assert_eq!(l[6..12], [2, 3, 20, 2, 20, 19]);
        assert_eq!(triangles(&cells, 0, [0; 4], false, false, &[]).len(), 6 * 256);
        assert_eq!(triangles(&cells, 0, [0; 4], true, true, &[])[..6], [17, 18, 1, 17, 1, 0]);
    }

    #[test]
    fn coarse() {
        let cells = vec![0u8; CELL_BYTES];
        let l = triangles(&cells, 2, [0; 4], true, false, &[]);
        assert_eq!(l.len(), 6 * 16);
        // the last corner is the block's
        assert_eq!(l.iter().max(), Some(&288));
        assert_eq!(l[..6], [0, 4, 72, 0, 72, 68]);
        // the first row left out, a seam there
        let l = triangles(&cells, 1, [1, 0, 0, 0], true, false, &[0, 1, 9]);
        assert_eq!(l.len(), 6 * 56 + 3);
        assert_eq!(l[0], 34);
        assert_eq!(l[6 * 56..], [0, 2, 34]);
        // the last column
        let l = triangles(&cells, 0, [0, 0, 0, 1], true, false, &[]);
        assert_eq!((l.len(), l[6 * 15]), (6 * 240, 17));
    }
}
