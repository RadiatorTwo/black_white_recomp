//! The models on the GPU: trees, houses, stones, villagers' parts. The game draws a part of a
//! model (a mesh of one material) with a function that computes its corners (position, light,
//! haze), clips every triangle at the picture's edges, projects, leaves out the ones facing away
//! and hands Direct3D the finished corners. Three of them only differ in the light: 0x856d40 (one
//! colour for the whole mesh, ~180 of ~300 draws a picture), 0x84ba90 and 0x85ab10 (lit, the
//! second without clipping). A fourth, 0x859530, is lit and moves each corner first by an offset of its
//! own (houses standing on uneven land). Here a mesh's corners lie in a GL buffer as the game keeps them, a
//! vertex shader computes the rest and GL clips.
//!
//! Most meshes are tiny (a tree far away is two triangles) and come in long rows with the same
//! texture: such a row is one GL draw. Its vertices are only pairs of numbers, the corner in the
//! buffer of corners and the place of the mesh's own data (matrix, colour) in another one; the
//! shader fetches both itself. That needs no more than OpenGL 3.3 and keeps the game's order.
//!
//! The texture is the mesh's own too (`Render::slot`), so a row goes on across textures.
//!
//! The game's functions still run, for their materials and states. `patch` leads them through
//! stubs (in the place of a dead function, as `land` does) to `flat`, `lit` or `placed`, and past their
//! loops. Their DrawIndexedPrimitive call then comes without corners to `draw`.

use super::d3d::{self, AddrHash, Alpha, OwnProgram, Pipe, Render};
use super::land::{at, place};
use super::mem;
use crate::game::Title;
use crate::image::Image;
use crate::rt::{Cpu, EAX, EBP, ECX, ESP};
use super::gl_thread::Context;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// The guest functions `flat`, `lit` and `placed` stand for (a lone `ret` each, put there by `patch`).
pub const FLAT: u32 = 0x7a_1868;
pub const FLAT_ISLE: u32 = place(FLAT, Title::CreatureIsle);
pub const LIT: u32 = 0x7a_186c;
pub const LIT_ISLE: u32 = place(LIT, Title::CreatureIsle);
pub const PLACED: u32 = 0x7a_18f8;
pub const PLACED_ISLE: u32 = place(PLACED, Title::CreatureIsle);

/// The game's arrays for a mesh's corners and triangles, and their counts.
const VERTS: u32 = 0xe4_37e0;
const INDICES: u32 = 0xea_5de0;
const INDEX_COUNT: u32 = 0xea_9ea4;
const VERT_COUNT: u32 = 0xea_9ea8;
/// The colour (ARGB) meshes are drawn with.
const COLOUR: u32 = 0xc3_7d8c;
/// What the functions draw with (a pointer), and what that usually is.
const DRAWS_WITH: u32 = 0xc3_86ec;
const PLAIN_DRAW: u32 = 0x82_f810;
/// The model being drawn (its first byte, bit 0: each part of a mesh has a bone's matrix).
const MODEL: u32 = 0xfa_93bc;
/// Where the corners' offsets for the next mesh are (`placed`).
const OFFSETS: u32 = 0xf0_5180;

/// Bytes of a corner in the game: position, texture coordinates, normal (floats).
const CORNER: usize = 32;
/// Parts with a matrix each a mesh may have here (more: the game's own loops).
const PARTS: usize = 256;

/// Lead the four functions through `flat`, `lit` and `placed`; false if the code there is not the one we
/// know.
pub fn patch(img: &mut Image, title: Title) -> bool {
    let at = |a: u32| place(a, title);
    let with = |op: &[u8], a: u32| [op, &at(a).to_le_bytes()[..]].concat();
    let model_edx = with(&[0x8b, 0x15], MODEL); // mov edx, [MODEL]
    let model_ecx = with(&[0x8b, 0x0d], MODEL);
    let mesh = with(&[0x89, 0x2d], 0xf0_517c); // mov [0xf0517c], ebp
    // (where it is led away, the instruction there), and where it goes on
    let known: [(u32, &[u8]); 8] = [
        (0x85_6d4c, &mesh),
        (0x84_babe, &model_edx),
        (0x85_ab47, &model_ecx),
        (0x85_7340, &[0x85, 0xc9, 0x0f, 0x84]),
        (0x84_c25e, &[0x85, 0xc0, 0x0f, 0x84]),
        (0x85_b195, &[0x85, 0xc9, 0x0f, 0x84]),
        (0x85_955d, &[0x85, 0xc0, 0x0f, 0x84, 0xb9, 0x02, 0x00, 0x00]),
        (0x85_9c43, &[0x85, 0xc0, 0x0f, 0x84]),
    ];
    if known.iter().any(|(a, b)| img.read(at(*a), b.len()).as_deref() != Some(b)) {
        return false;
    }
    // a call or jump (`op`) at the end of `code`, which lies at `from`
    let go = |code: &mut Vec<u8>, from: u32, op: u8, to: u32| {
        code.push(op);
        let next = at(from) + code.len() as u32 + 4;
        code.extend(at(to).wrapping_sub(next).to_le_bytes());
    };

    // the flat one, its mesh in ebp
    let first = 0x7a_1870;
    let mut code = vec![0x8b, 0xcd]; // mov ecx, ebp
    go(&mut code, first, 0xe8, FLAT);
    code.extend([0x85, 0xc0, 0x74, 11]); // test eax, eax; je
    code.extend([0x56, 0x57, 0x8b, 0xf5, 0x8b, 0xc8]); // its pushes; mov esi, ebp; mov ecx, eax
    go(&mut code, first, 0xe9, 0x85_7340);
    code.extend(&mesh);
    code.extend(with(&[0xa1], MODEL)); // mov eax, [MODEL], as before
    go(&mut code, first, 0xe9, 0x85_6d52);
    img.write(at(first), &code);

    // the lit ones, the mesh in ebx, its colour in eax (kept in esi, which they load later)
    let second = 0x7a_18a0;
    let mut code = vec![0x8b, 0xf0, 0x8b, 0xcb]; // mov esi, eax; mov ecx, ebx
    go(&mut code, second, 0xe8, LIT);
    code.extend([0x85, 0xc0, 0x74, 5]);
    go(&mut code, second, 0xe9, 0x84_c25e);
    code.extend([0x8b, 0xc6]); // mov eax, esi
    code.extend(&model_edx);
    go(&mut code, second, 0xe9, 0x84_bac4);
    img.write(at(second), &code);

    let third = 0x7a_18d0;
    let mut code = vec![0x8b, 0xf0, 0x8b, 0xcb];
    go(&mut code, third, 0xe8, LIT);
    code.extend([0x85, 0xc0, 0x74, 7, 0x8b, 0xc8]); // mov ecx, eax
    go(&mut code, third, 0xe9, 0x85_b195);
    code.extend([0x8b, 0xc6]);
    code.extend(&model_ecx);
    go(&mut code, third, 0xe9, 0x85_ab4d);
    img.write(at(third), &code);

    // the one with offsets, the mesh in esi, eax what kind they are
    let fourth = 0x7a_1900;
    let mut code = vec![0x50, 0x8b, 0xce]; // push eax; mov ecx, esi
    go(&mut code, fourth, 0xe8, PLACED);
    code.extend([0x85, 0xc0, 0x74, 6, 0x59]); // test eax, eax; je; pop ecx
    go(&mut code, fourth, 0xe9, 0x85_9c43);
    code.extend([0x58, 0x85, 0xc0, 0x0f]); // pop eax; test eax, eax; je, as before
    go(&mut code, fourth, 0x84, 0x85_981e);
    go(&mut code, fourth, 0xe9, 0x85_9565);
    img.write(at(fourth), &code);

    for a in [FLAT, LIT, PLACED] {
        img.write(at(a), &[0xc3]);
    }
    for (from, to) in [(0x85_6d4c, first), (0x84_babe, second), (0x85_ab47, third), (0x85_955d, fourth)] {
        let mut jump = Vec::new();
        go(&mut jump, from, 0xe9, to);
        jump.push(0x90);
        img.write(at(from), &jump);
    }
    true
}

/// Whether the models are drawn here. `BW_MODELS=cpu`: by the game's own loops; `alt`: by turns,
/// changing with every report of `BW_SAMPLE` (to compare the two in one run).
static ON: AtomicBool = AtomicBool::new(true);

fn choice() -> &'static str {
    static C: OnceLock<String> = OnceLock::new();
    C.get_or_init(|| std::env::var("BW_MODELS").unwrap_or_default())
}

/// A report of the profiler: what it measured, and the change for the next one (`alt`).
pub fn report() -> &'static str {
    let was = ON.load(Relaxed);
    if choice() == "alt" {
        ON.store(!was, Relaxed);
    }
    if was && choice() != "cpu" { "models: gpu" } else { "models: cpu" }
}

/// A mesh whose function runs, to be drawn when its DrawIndexedPrimitive comes.
#[derive(Clone, Copy)]
pub struct Mesh {
    at: u32,
    colour: u32,
    lit: bool,
    /// its corners' offsets and the bytes of each: 4 (y), 12 (x, y, z), 0: none
    offsets: u32,
    each: u32,
}

impl Mesh {
    /// Does each of its parts have a bone's matrix?
    fn skinned(&self) -> bool {
        let m = mem();
        self.each == 0 && m.rd8(m.rd32(at(MODEL))) & 1 != 0
    }
}

thread_local! {
    static MESH: Cell<Option<Mesh>> = const { Cell::new(None) };
}

/// A mesh (ecx) of one colour is to be drawn: eax its count of indices if we do it, else 0.
pub fn flat(c: &mut Cpu) {
    // the stack at the function's start: past this call's return address, its two pushes and its
    // 0x1c bytes
    let entry = c.r[ESP] + 0x28;
    c.r[ESP] += 4;
    let m = mem();
    let from = m.rd32(entry);
    // 0x857400 passes the mesh on, with 0x28 more bytes on the stack
    let entry = if from == at(0x85_741c) { entry + 0x28 } else { entry };
    c.r[EAX] = take(Mesh { at: c.r[ECX], colour: m.rd32(at(COLOUR)), lit: false, offsets: 0, each: 0 }, entry);
}

/// The same for a lit mesh, its colour in eax.
pub fn lit(c: &mut Cpu) {
    c.r[ESP] += 4;
    c.r[EAX] = take(Mesh { at: c.r[ECX], colour: c.r[EAX], lit: true, offsets: 0, each: 0 }, c.r[EBP] + 4);
}

/// The same for a lit mesh with an offset for each corner: eax 0 if they are heights only.
pub fn placed(c: &mut Cpu) {
    c.r[ESP] += 4;
    let m = mem();
    let mesh = Mesh { at: c.r[ECX], colour: m.rd32(at(COLOUR)), lit: true, offsets: m.rd32(at(OFFSETS)), each: if c.r[EAX] != 0 { 12 } else { 4 } };
    // its return address: past the kind pushed, its four pushes and its 0x20 bytes
    c.r[EAX] = take(mesh, c.r[ESP] + 0x34);
    if c.r[EAX] != 0 {
        // the next mesh's follow
        m.wr32(at(OFFSETS), mesh.offsets + mesh.each * m.rd32(mesh.at + 0x10));
    }
}

/// Take a mesh; `entry`: the stack at the start of the function that draws it.
fn take(mesh: Mesh, entry: u32) -> u32 {
    let m = mem();
    MESH.set(None);
    if choice() == "cpu" || !ON.load(Relaxed) || m.rd32(at(DRAWS_WITH)) != at(PLAIN_DRAW) {
        return 0;
    }
    // near the hand 0x809e50 looks through the finished triangles for the one under it (0x8589b0)
    // when its [esp+20h] says so
    let from = m.rd32(entry);
    if (from == at(0x80_aa1c) || from == at(0x80_a9df)) && m.rd8(entry + 0x24) != 0 {
        return 0;
    }
    let (corners, triangles) = (m.rd32(mesh.at + 0x10) as i32, m.rd32(mesh.at + 0x18) as i32);
    let parts = m.rd32(mesh.at + 0x20) as i32;
    if !(1..=0xffff).contains(&corners) || !(1..=0xffff).contains(&triangles) || (mesh.skinned() && !(1..=PARTS as i32).contains(&parts)) {
        return 0;
    }
    let count = 3 * triangles as u32;
    m.wr32(at(0xf0_517c), mesh.at);
    m.wr32(at(0xea_9eb8), m.rd8(mesh.at + 5) as u32 & 1);
    m.wr32(at(INDEX_COUNT), count);
    m.wr16(at(VERT_COUNT), 0);
    MESH.set(Some(mesh));
    count
}

/// A DrawIndexedPrimitive call of the device without corners: true if it is a mesh's we took,
/// which is drawn then.
pub fn draw(verts: u32, idx: u32) -> bool {
    if verts != at(VERTS) || idx != at(INDICES) {
        return false;
    }
    let Some(mesh) = MESH.take() else { return false };
    // the game leaves out the triangles facing away itself, unless the mesh has two sides
    d3d::draw_model(mem().rd8(mesh.at + 5) & 1 == 0, mesh);
    super::sample::DRAWS.fetch_add(1, Relaxed);
    true
}

/// Vec4s of a mesh's data before its parts, and of a part.
const HEAD: usize = 5;
const PART: usize = 4;

const VS: &str = r#"
// the corner and where the mesh's data are; for a mesh drawn alone `alone` has the second
layout(location = 0) in uvec2 pull;
uniform int alone;
// three a corner: position and part; texture coordinates and normal
uniform samplerBuffer corners;
// see Models::data_of
uniform samplerBuffer meshes;
uniform vec2 size;
uniform vec2 origin;
invariant gl_Position;
flat out vec4 bounds;
centroid out vec4 diffuse;
centroid out vec4 specular;
centroid out vec2 uv;
centroid out float eye;
flat out int slot;
flat out ivec3 alpha_op;
flat out int alpha_func;
flat out float alpha_ref;

void main() {
    int c = 3 * (alone >= 0 ? gl_VertexID : int(pull.x));
    int m = alone >= 0 ? alone : int(pull.y);
    vec4 half_near = texelFetch(meshes, m);
    vec4 offsets = texelFetch(meshes, m + 1);
    vec4 dif = texelFetch(meshes, m + 2);
    vec4 light = texelFetch(meshes, m + 4);
    vec4 p = texelFetch(corners, c);
    vec4 q = texelFetch(corners, c + 1);
    int op = int(half_near.w);
    slot = (op >> 18) - 1;
    alpha_op = ivec3(op >> 12 & 63, op >> 6 & 63, op & 63);
    int test = int(light.w);
    alpha_func = test >> 8;
    alpha_ref = float(test & 255);
    int k = m + 5 + 4 * int(p.w * light.z);
    p.w = 1.0;
    vec3 v = vec3(dot(texelFetch(meshes, k), p), dot(texelFetch(meshes, k + 1), p), dot(texelFetch(meshes, k + 2), p));

    // the light in the game's whole numbers: 0...255, the surroundings' at least
    if (light.x != 0.0) {
        vec3 normal = vec3(q.zw, texelFetch(corners, c + 2).x);
        int low = int(light.y);
        int l = int(roundEven(dot(texelFetch(meshes, k + 3).xyz, normal) * 255.0));
        l = l < 0 ? low : ((255 - low) * l >> 8) + low;
        dif.rgb = vec3((ivec3(dif.rgb) * l >> 8) & 255);
    }

    // on the screen x = (v.x / v.z + 1) * half the width, as the device's shader takes it from
    // there (its offsets included), times v.z
    vec2 screen = vec2(v.x + v.z, v.z - v.y) * half_near.xy + (offsets.xy - origin + 0.5 - 1.0 / 64.0) * v.z;
    vec2 at = screen / size * 2.0 - v.z;
    gl_Position = vec4(at.x, -at.y, v.z - 2.0 * half_near.z, v.z);
    eye = v.z / half_near.z;
    diffuse = dif / 255.0;
    specular = texelFetch(meshes, m + 3) / 255.0;
    uv = q.xy + offsets.zw;
    bounds = vec4(-1e30, -1e30, 1e30, 1e30);
}
"#;

/// A mesh as last put in the buffers: the game's corners, triangles and parts, and where they are.
struct Slot {
    corners: Vec<u8>,
    triangles: Vec<u8>,
    parts: Vec<u8>,
    offsets: Vec<u8>,
    first: usize,
    first_index: usize,
}

/// Corners and 16-bit indices the buffers have room for.
const ROOM: usize = 1 << 18;
const INDEX_ROOM: usize = 1 << 21;
/// Vec4s the buffer of the meshes' data has room for (as many as every GL allows), and pairs of
/// numbers the buffer of the rows has room for.
const DATA_ROOM: usize = 1 << 16;
const PULL_ROOM: usize = 1 << 19;
/// A mesh with more indices is drawn alone, from the buffer of indices.
const LARGE: usize = 300;

/// The GL side of the models, and those waiting to be drawn together.
pub struct Models {
    prog: OwnProgram,
    alone: Option<glow::UniformLocation>,
    alone_is: i32,
    /// for rows, and for meshes drawn alone
    row: glow::VertexArray,
    single: glow::VertexArray,
    corners: glow::Buffer,
    data: glow::Buffer,
    pulls: glow::Buffer,
    slots: HashMap<u32, Slot, AddrHash>,
    /// corners and indices used
    used: (usize, usize),
    /// where the next go in the buffers of data (vec4s) and of rows (pairs): both are written on
    /// and on, and get new storage when full
    data_at: usize,
    pull_at: usize,
    /// what waits: the state it is drawn with, the meshes' data, their corners
    pipe: Option<Pipe>,
    waiting: Vec<f32>,
    rows: Vec<[u32; 2]>,
}

fn bytes_of<T: Copy>(v: &[T]) -> &[u8] {
    // f32 and [u32; 2]: no padding
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, size_of_val(v)) }
}

impl Models {
    pub fn new(gl: &Context) -> Models {
        let prog = d3d::many_program(gl, VS, true);
        unsafe {
            // the shader's two buffers stay bound to texture units nothing else uses
            gl.use_program(Some(prog.prog));
            let fetched = |unit: u32, name: &str, vec4s: usize| {
                let b = gl.create_buffer().expect("GL buffer");
                gl.bind_buffer(glow::TEXTURE_BUFFER, Some(b));
                gl.buffer_data_size(glow::TEXTURE_BUFFER, (vec4s * 16) as i32, glow::DYNAMIC_DRAW);
                let t = gl.create_texture().expect("GL texture");
                gl.active_texture(glow::TEXTURE0 + unit);
                gl.bind_texture(glow::TEXTURE_BUFFER, Some(t));
                gl.tex_buffer(glow::TEXTURE_BUFFER, glow::RGBA32F, Some(b));
                gl.uniform_1_i32(gl.get_uniform_location(prog.prog, name).as_ref(), unit as i32);
                b
            };
            let corners = fetched(1, "corners", 3 * ROOM);
            let data = fetched(2, "meshes", DATA_ROOM);
            gl.active_texture(glow::TEXTURE0);
            // the program in use is another now
            super::gl::TOUCHED.store(true, Relaxed);

            let row = gl.create_vertex_array().expect("GL vertex array");
            gl.bind_vertex_array(Some(row));
            let pulls = gl.create_buffer().expect("GL buffer");
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(pulls));
            gl.buffer_data_size(glow::ARRAY_BUFFER, (PULL_ROOM * 8) as i32, glow::STREAM_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_i32(0, 2, glow::UNSIGNED_INT, 8, 0);
            let single = gl.create_vertex_array().expect("GL vertex array");
            gl.bind_vertex_array(Some(single));
            let indices = gl.create_buffer().expect("GL buffer");
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(indices));
            gl.buffer_data_size(glow::ELEMENT_ARRAY_BUFFER, (INDEX_ROOM * 2) as i32, glow::DYNAMIC_DRAW);
            gl.bind_vertex_array(None);
            Models {
                alone: gl.get_uniform_location(prog.prog, "alone"),
                alone_is: 0,
                prog,
                row,
                single,
                corners,
                data,
                pulls,
                slots: HashMap::default(),
                used: (0, 0),
                data_at: 0,
                pull_at: 0,
                pipe: None,
                waiting: Vec::new(),
                rows: Vec::new(),
            }
        }
    }

    /// Queue a mesh to be drawn with `pipe`: it joins the waiting ones when their state is its.
    /// `state`: the device's, with the mesh's texture.
    pub(super) fn queue(&mut self, r: &mut Render, gl: &Context, pipe: Pipe, state: &Pipe, mesh: Mesh, alpha: Alpha) {
        if self.pipe != Some(pipe) {
            self.flush(r, gl);
            self.pipe = Some(pipe);
        }
        let skinned = mesh.skinned();
        let parts = if skinned { mem().rd32(mesh.at + 0x20) as usize } else { 1 };
        let (key, first, first_index, count) = self.load(r, gl, &mesh, skinned);
        let need = HEAD + PART * parts;
        if count > LARGE || self.rows.len() + count > PULL_ROOM || self.data_at + self.waiting.len() / 4 + need > DATA_ROOM {
            self.flush(r, gl);
            self.pipe = Some(pipe);
        }
        let slot = r.slot(gl, state).unwrap_or_else(|| {
            self.flush(r, gl);
            self.pipe = Some(pipe);
            r.slot(gl, state).expect("no draw waits")
        });
        if self.data_at + need > DATA_ROOM {
            // full: new storage (the driver keeps the old one while the GPU still reads it)
            unsafe {
                gl.bind_buffer(glow::TEXTURE_BUFFER, Some(self.data));
                gl.buffer_data_size(glow::TEXTURE_BUFFER, (DATA_ROOM * 16) as i32, glow::DYNAMIC_DRAW);
            }
            self.data_at = 0;
        }
        let at = self.data_at + self.waiting.len() / 4;
        self.data_of(mesh, alpha, slot, skinned, parts);
        if count <= LARGE {
            let list = self.slots[&key].triangles.chunks_exact(2);
            self.rows.extend(list.map(|i| [first as u32 + u16::from_le_bytes([i[0], i[1]]) as u32, at as u32]));
            return;
        }
        self.start(r, gl, &pipe, at as i32);
        unsafe {
            gl.bind_vertex_array(Some(self.single));
            gl.draw_elements_base_vertex(glow::TRIANGLES, count as i32, glow::UNSIGNED_SHORT, (first_index * 2) as i32, first as i32);
            gl.bind_vertex_array(None);
        }
    }

    /// Draw the waiting meshes.
    pub(super) fn flush(&mut self, r: &mut Render, gl: &Context) {
        let Some(pipe) = self.pipe.take() else { return };
        if self.rows.is_empty() {
            r.free_slots();
            return;
        }
        self.start(r, gl, &pipe, -1);
        unsafe {
            gl.bind_vertex_array(Some(self.row));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.pulls));
            if self.pull_at + self.rows.len() > PULL_ROOM {
                gl.buffer_data_size(glow::ARRAY_BUFFER, (PULL_ROOM * 8) as i32, glow::STREAM_DRAW);
                self.pull_at = 0;
            }
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, (self.pull_at * 8) as i32, bytes_of(&self.rows));
            gl.draw_arrays(glow::TRIANGLES, self.pull_at as i32, self.rows.len() as i32);
            gl.bind_vertex_array(None);
        }
        self.pull_at += self.rows.len();
        self.rows.clear();
        r.free_slots();
    }

    /// Set GL up for a draw with `pipe`, the waiting data brought to their buffer.
    fn start(&mut self, r: &mut Render, gl: &Context, pipe: &Pipe, alone: i32) {
        r.apply(gl, self.prog.prog, &self.prog.u, pipe);
        unsafe {
            if self.alone_is != alone {
                gl.uniform_1_i32(self.alone.as_ref(), alone);
                self.alone_is = alone;
            }
            gl.bind_buffer(glow::TEXTURE_BUFFER, Some(self.data));
            gl.buffer_sub_data_u8_slice(glow::TEXTURE_BUFFER, (self.data_at * 16) as i32, bytes_of(&self.waiting));
        }
        self.data_at += self.waiting.len() / 4;
        self.waiting.clear();
        super::sample::BATCHES.fetch_add(1, Relaxed);
    }

    /// Add a mesh's data to the waiting ones: half the screen, near plane, the texture's slot + 1
    /// and the alpha operation (6 bits each); what 0x82f810 adds to the corners (the screen, the
    /// texture); the colour; the haze; whether there is light, the surroundings', whether each part
    /// has a matrix, the alpha test (function, 8 bits of reference); then for each part its matrix
    /// by rows and the light's direction as the part sees it.
    fn data_of(&mut self, mesh: Mesh, alpha: Alpha, slot: i32, skinned: bool, parts: usize) {
        let m = mem();
        let f = |a: u32| f32::from_bits(m.rd32(a));
        let i = |a: u32| m.rd32(a) as i32;
        let start = self.waiting.len();
        self.waiting.resize(start + 4 * (HEAD + PART * parts), 0.0);
        let u = &mut self.waiting[start..];
        let op = alpha.op.iter().fold((slot + 1) as u32, |all, v| all << 6 | v & 63);
        u[..4].copy_from_slice(&[f(at(0xe8_39f0)), f(at(0xe8_39f4)), f(at(0xe8_39e0)), op as f32]);
        if i(at(0xfa_9398)) != 0 {
            (u[4], u[5]) = (f(at(0xfa_939c)), f(at(0xfa_93a0)));
        }
        if i(at(0xec_a628)) != 0 && m.rd8(m.rd32(at(0xec_a64c)) + 5) & 0x10 == 0 {
            (u[6], u[7]) = (f(at(0xec_a62c)), f(at(0xec_a630)));
        }
        let argb = |v: u32| [16, 8, 0, 24].map(|s| (v >> s & 255) as f32);
        u[8..12].copy_from_slice(&argb(mesh.colour));
        u[12..16].copy_from_slice(&argb(m.rd32(at(0xe9_fe2c))));
        u[16..20].copy_from_slice(&[mesh.lit as i32 as f32, i(at(0xc3_9264)) as f32, skinned as i32 as f32, (alpha.func << 8 | alpha.reference) as f32]);
        for (k, p) in u[4 * HEAD..].chunks_exact_mut(4 * PART).enumerate() {
            let matrix = if skinned {
                let bone = m.rd16(m.rd32(mesh.at + 0x24) + 4 * k as u32 + 2) as u32;
                m.rd32(at(0xe9_fe48)) + 48 * bone
            } else {
                m.rd32(at(0xea_9ea0))
            };
            let a: [f32; 12] = std::array::from_fn(|n| f(matrix + 4 * n as u32));
            for row in 0..3 {
                for col in 0..4 {
                    p[4 * row + col] = a[row + 3 * col];
                }
            }
            if mesh.lit {
                let v = |a: u32| [f(at(a)), f(at(a) + 4), f(at(a) + 8)];
                let light = if skinned { seen_from(&a, v(0xea_9e80)) } else { v(0xf0_3140) };
                p[12..15].copy_from_slice(&light);
            }
        }
    }

    /// Bring a mesh into the buffers if it is new or changed: its key in `slots`, first corner,
    /// first index and count of indices.
    fn load(&mut self, r: &mut Render, gl: &Context, from: &Mesh, skinned: bool) -> (u32, usize, usize, usize) {
        let m = mem();
        let mesh = from.at;
        // one mesh with other offsets is another (two under one key only take each other's place)
        let key = mesh ^ from.offsets.wrapping_mul(0x9e37_79b1);
        let (n, count) = (m.rd32(mesh + 0x10) as usize, 3 * m.rd32(mesh + 0x18) as usize);
        let corners: &[u8] = m.slice(m.rd32(mesh + 0x14), n * CORNER);
        let triangles: &[u8] = m.slice(m.rd32(mesh + 0x1c), count * 2);
        let parts: &[u8] = if skinned { m.slice(m.rd32(mesh + 0x24), 4 * m.rd32(mesh + 0x20) as usize) } else { &[] };
        let offsets: &[u8] = if from.each != 0 { m.slice(from.offsets, n * from.each as usize) } else { &[] };
        // where it was, if it is as large as it was
        let mut place = None;
        if let Some(s) = self.slots.get(&key) {
            if s.corners == corners && s.triangles == triangles && s.parts == parts && s.offsets == offsets {
                return (key, s.first, s.first_index, count);
            }
            if s.corners.len() == corners.len() && s.triangles.len() == triangles.len() {
                place = Some((s.first, s.first_index));
            }
        }
        let full = self.used.0 + n > ROOM || self.used.1 + count > INDEX_ROOM;
        if place.is_some() || full {
            // waiting meshes may use what is written over
            let pipe = self.pipe;
            self.flush(r, gl);
            self.pipe = pipe;
        }
        let (first, first_index) = place.unwrap_or_else(|| {
            if full {
                // every mesh is brought again when it is drawn
                self.slots.clear();
                self.used = (0, 0);
            }
            let at = self.used;
            self.used = (at.0 + n, at.1 + count);
            at
        });
        let mut texels: Vec<f32> = Vec::with_capacity(12 * n);
        let float = |b: &[u8], k: usize| f32::from_le_bytes(b[4 * k..4 * k + 4].try_into().unwrap());
        for (i, (c, part)) in corners.chunks_exact(CORNER).zip(parts_of(parts, n)).enumerate() {
            let mut c: [f32; 8] = std::array::from_fn(|k| float(c, k));
            match from.each {
                4 => c[1] += float(offsets, i),
                12 => (0..3).for_each(|k| c[k] += float(offsets, 3 * i + k)),
                _ => {}
            }
            texels.extend([c[0], c[1], c[2], part as f32, c[3], c[4], c[5], c[6], c[7], 0.0, 0.0, 0.0]);
        }
        unsafe {
            gl.bind_buffer(glow::TEXTURE_BUFFER, Some(self.corners));
            gl.buffer_sub_data_u8_slice(glow::TEXTURE_BUFFER, (first * 48) as i32, bytes_of(&texels));
            gl.bind_vertex_array(Some(self.single));
            gl.buffer_sub_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, (first_index * 2) as i32, triangles);
            gl.bind_vertex_array(None);
        }
        self.slots.insert(
            key,
            Slot { corners: corners.to_vec(), triangles: triangles.to_vec(), parts: parts.to_vec(), offsets: offsets.to_vec(), first, first_index },
        );
        (key, first, first_index, count)
    }
}

/// The part each of `n` corners belongs to; `parts`: a mesh's list of them (corners, bone; u16).
fn parts_of(parts: &[u8], n: usize) -> Vec<u32> {
    let mut of = Vec::with_capacity(n);
    for (k, p) in parts.chunks_exact(4).enumerate() {
        of.extend(std::iter::repeat_n(k as u32, u16::from_le_bytes([p[0], p[1]]) as usize));
    }
    of.resize(n, 0);
    of
}

/// The direction of a light at `light` as something with the matrix `a` (rows, then its place)
/// sees it: through the inverse of the matrix, one long.
fn seen_from(a: &[f32; 12], light: [f32; 3]) -> [f32; 3] {
    let row = |k: usize| [a[3 * k], a[3 * k + 1], a[3 * k + 2]];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let d = std::array::from_fn(|k| light[k] - a[9 + k]);
    let (x, y, z) = (row(0), row(1), row(2));
    let v = [dot(d, cross(y, z)), dot(d, cross(z, x)), dot(d, cross(x, y))];
    let long = dot(v, v).sqrt().copysign(dot(x, cross(y, z)));
    if long == 0.0 { [0.0; 3] } else { v.map(|c| c / long) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts() {
        let list = [2, 0, 7, 0, 1, 0, 3, 0];
        assert_eq!(parts_of(&list, 4), [0, 0, 1, 0]);
        assert_eq!(parts_of(&list, 2), [0, 0]);
        assert_eq!(parts_of(&[], 2), [0, 0]);
    }

    #[test]
    fn light() {
        // turned a quarter about z (its x is y outside), twice as large, at (1, 2, 3)
        let a = [0.0, 2.0, 0.0, -2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 1.0, 2.0, 3.0];
        assert_eq!(seen_from(&a, [1.0, 12.0, 3.0]), [1.0, 0.0, 0.0]);
        assert_eq!(seen_from(&a, [-4.0, 2.0, 3.0]), [0.0, 1.0, 0.0]);
        // mirrored
        let a = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0];
        assert_eq!(seen_from(&a, [0.0, 0.0, 5.0]), [0.0, 0.0, -1.0]);
    }
}
