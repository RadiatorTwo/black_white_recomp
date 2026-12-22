//! OpenGL on a thread of its own. The driver's part of a picture took a quarter of the game's main
//! thread; here the main thread only writes down what is to be done (`Context`, with the calls of
//! glow that we use, by the same names), with a copy of the data, and the GL thread does it, while
//! the game goes on. What asks GL for something (`ask`: a new name, a shader's state, pixels read
//! back) waits until all before it is done; in a picture of the world nothing asks.
//!
//! The swaps: with vsync or a limit of pictures the main thread waits for the GL thread before
//! the swap's turn and until the swap is done (`Context::swap`), so the pace (`frame_limit.rs`)
//! is as if there were one thread. Without either it is at most a picture ahead.
//!
//! `BW_GL_THREAD=0`: everything on the main thread, as before (for comparing; the default where
//! it is not Windows, not tried there).

use glow::HasContext;
use glutin::context::{NotCurrentContext, NotCurrentGlContext, PossiblyCurrentContext};
use glutin::surface::{GlSurface, Surface, SwapInterval, WindowSurface};
use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Data in a batch: where it starts (in words of 8 bytes) and its length in items.
#[derive(Clone, Copy)]
struct At {
    at: u32,
    n: u32,
}

/// What to do, in order, and the data for it.
#[derive(Default)]
struct Batch {
    cmds: Vec<Cmd>,
    data: Vec<u64>,
}

impl Batch {
    fn put<T: Copy>(&mut self, v: &[T]) -> At {
        const { assert!(align_of::<T>() <= 8) };
        let (at, bytes) = (self.data.len(), size_of_val(v));
        let words = bytes.div_ceil(8);
        self.data.reserve(words);
        // SAFETY: the room is reserved; the last word, written in part, is set first
        unsafe {
            let to = self.data.as_mut_ptr().add(at);
            if words > 0 {
                *to.add(words - 1) = 0;
            }
            std::ptr::copy_nonoverlapping(v.as_ptr() as *const u8, to as *mut u8, bytes);
            self.data.set_len(at + words);
        }
        At { at: at as u32, n: v.len() as u32 }
    }
}

/// The items `put` stored (the same type).
fn get<T: Copy>(data: &[u64], a: At) -> &[T] {
    let words = &data[a.at as usize..][..(a.n as usize * size_of::<T>()).div_ceil(8)];
    // SAFETY: within `words`, aligned to 8, written by `put` as items of this type
    unsafe { std::slice::from_raw_parts(words.as_ptr() as *const T, a.n as usize) }
}

/// A question to GL: run on its thread while the asking one waits.
struct Ask(*mut dyn FnMut(&glow::Context));
// SAFETY: `Context::ask` waits until it has run, and what it captures is only used there
unsafe impl Send for Ask {}

/// GL calls by glow's names: with plain values, with a uniform's place and values, with a
/// uniform's place and a list.
macro_rules! calls {
    (
        plain { $($p:ident($($pa:ident: $pt:ty),*);)* }
        uniform { $($u:ident($($ua:ident: $ut:ty),*);)* }
        list { $($l:ident($lt:ty);)* }
    ) => {
        #[allow(non_camel_case_types)]
        enum Cmd {
            $($p($($pt),*),)*
            $($u(glow::UniformLocation, $($ut),*),)*
            $($l(glow::UniformLocation, At),)*
            BufferSub(u32, i32, At),
            BufferData(u32, At, u32),
            Image([i32; 8], Option<At>),
            MultiDraw(At, At, At),
            Hold { tex: glow::Texture, still: glow::Texture, copy: [glow::Framebuffer; 2] },
            Resize(u32, u32),
            Swap { vsync: u32, queue: bool },
            Ask(Ask),
        }

        #[allow(clippy::too_many_arguments, clippy::missing_safety_doc)]
        impl Context {
            $(pub unsafe fn $p(&self, $($pa: $pt),*) {
                self.push(Cmd::$p($($pa),*));
            })*
            // (GL ignores a uniform the program does not have)
            $(pub unsafe fn $u(&self, at: Option<&glow::UniformLocation>, $($ua: $ut),*) {
                if let Some(&at) = at {
                    self.push(Cmd::$u(at, $($ua),*));
                }
            })*
            $(pub unsafe fn $l(&self, at: Option<&glow::UniformLocation>, v: &[$lt]) {
                if let Some(&at) = at {
                    self.push_with(|b| Cmd::$l(at, b.put(v)));
                }
            })*
        }

        impl Side {
            /// Do one of a batch's commands.
            unsafe fn run(&mut self, cmd: Cmd, data: &[u64]) {
                let gl = &self.gl;
                unsafe {
                    match cmd {
                        $(Cmd::$p($($pa),*) => gl.$p($($pa),*),)*
                        $(Cmd::$u(at, $($ua),*) => gl.$u(Some(&at), $($ua),*),)*
                        $(Cmd::$l(at, v) => gl.$l(Some(&at), get(data, v)),)*
                        Cmd::BufferSub(target, offset, v) => gl.buffer_sub_data_u8_slice(target, offset, get(data, v)),
                        Cmd::BufferData(target, v, usage) => gl.buffer_data_u8_slice(target, get(data, v), usage),
                        Cmd::Image([target, level, internal, w, h, border, format, ty], v) => gl.tex_image_2d(
                            target as u32, level, internal, w, h, border, format as u32, ty as u32,
                            glow::PixelUnpackData::Slice(v.map(|v| get(data, v))),
                        ),
                        Cmd::MultiDraw(counts, starts, bases) => self.multi_draw(get(data, counts), get(data, starts), get(data, bases)),
                        Cmd::Hold { tex, still, copy } => self.hold(tex, still, copy),
                        Cmd::Resize(w, h) => {
                            if let (Some(w), Some(h)) = (NonZeroU32::new(w), NonZeroU32::new(h)) {
                                self.surface.resize(&self.context, w, h);
                            }
                        }
                        Cmd::Swap { vsync, queue } => self.swap(vsync, queue),
                        Cmd::Ask(f) => (*f.0)(gl),
                    }
                }
            }
        }
    };
}

calls! {
    plain {
        active_texture(unit: u32);
        attach_shader(program: glow::Program, shader: glow::Shader);
        bind_buffer(target: u32, buffer: Option<glow::Buffer>);
        bind_buffer_base(target: u32, index: u32, buffer: Option<glow::Buffer>);
        bind_framebuffer(target: u32, framebuffer: Option<glow::Framebuffer>);
        bind_renderbuffer(target: u32, renderbuffer: Option<glow::Renderbuffer>);
        bind_sampler(unit: u32, sampler: Option<glow::Sampler>);
        bind_texture(target: u32, texture: Option<glow::Texture>);
        bind_vertex_array(vao: Option<glow::VertexArray>);
        blend_func(src: u32, dst: u32);
        blit_framebuffer(sx0: i32, sy0: i32, sx1: i32, sy1: i32, dx0: i32, dy0: i32, dx1: i32, dy1: i32, mask: u32, filter: u32);
        buffer_data_size(target: u32, size: i32, usage: u32);
        clear(mask: u32);
        clear_color(r: f32, g: f32, b: f32, a: f32);
        clear_depth_f32(depth: f32);
        color_mask(r: bool, g: bool, b: bool, a: bool);
        compile_shader(shader: glow::Shader);
        cull_face(value: u32);
        depth_func(func: u32);
        depth_mask(value: bool);
        disable(parameter: u32);
        draw_arrays(mode: u32, first: i32, count: i32);
        draw_elements(mode: u32, count: i32, ty: u32, offset: i32);
        draw_elements_base_vertex(mode: u32, count: i32, ty: u32, offset: i32, base: i32);
        enable(parameter: u32);
        enable_vertex_attrib_array(index: u32);
        framebuffer_renderbuffer(target: u32, attachment: u32, renderbuffer_target: u32, renderbuffer: Option<glow::Renderbuffer>);
        framebuffer_texture_2d(target: u32, attachment: u32, texture_target: u32, texture: Option<glow::Texture>, level: i32);
        generate_mipmap(target: u32);
        link_program(program: glow::Program);
        renderbuffer_storage(target: u32, internal: u32, w: i32, h: i32);
        renderbuffer_storage_multisample(target: u32, samples: i32, internal: u32, w: i32, h: i32);
        sampler_parameter_f32(sampler: glow::Sampler, name: u32, value: f32);
        sampler_parameter_i32(sampler: glow::Sampler, name: u32, value: i32);
        scissor(x: i32, y: i32, w: i32, h: i32);
        tex_buffer(target: u32, internal: u32, buffer: Option<glow::Buffer>);
        tex_parameter_f32(target: u32, parameter: u32, value: f32);
        tex_parameter_i32(target: u32, parameter: u32, value: i32);
        uniform_block_binding(program: glow::Program, index: u32, binding: u32);
        use_program(program: Option<glow::Program>);
        vertex_attrib_pointer_f32(index: u32, size: i32, ty: u32, normalized: bool, stride: i32, offset: i32);
        vertex_attrib_pointer_i32(index: u32, size: i32, ty: u32, stride: i32, offset: i32);
        viewport(x: i32, y: i32, w: i32, h: i32);
    }
    uniform {
        uniform_1_f32(x: f32);
        uniform_1_i32(x: i32);
        uniform_2_f32(x: f32, y: f32);
        uniform_4_f32(x: f32, y: f32, z: f32, w: f32);
    }
    list {
        uniform_1_i32_slice(i32);
        uniform_2_f32_slice(f32);
        uniform_3_f32_slice(f32);
        uniform_3_i32_slice(i32);
        uniform_4_f32_slice(f32);
    }
}

/// Calls whose answer the caller waits for.
macro_rules! asks {
    ($($a:ident($($p:ident: $t:ty),*) -> $r:ty;)*) => {
        #[allow(clippy::missing_safety_doc)]
        impl Context {
            $(pub unsafe fn $a(&self, $($p: $t),*) -> $r {
                self.ask(|gl| unsafe { gl.$a($($p),*) })
            })*
        }
    };
}

asks! {
    shader_source(shader: glow::Shader, source: &str) -> ();
    create_buffer() -> Result<glow::Buffer, String>;
    create_framebuffer() -> Result<glow::Framebuffer, String>;
    create_program() -> Result<glow::Program, String>;
    create_renderbuffer() -> Result<glow::Renderbuffer, String>;
    create_sampler() -> Result<glow::Sampler, String>;
    create_shader(kind: u32) -> Result<glow::Shader, String>;
    create_vertex_array() -> Result<glow::VertexArray, String>;
    get_parameter_f32(parameter: u32) -> f32;
    get_parameter_i32(parameter: u32) -> i32;
    get_program_info_log(program: glow::Program) -> String;
    get_program_link_status(program: glow::Program) -> bool;
    get_shader_compile_status(shader: glow::Shader) -> bool;
    get_shader_info_log(shader: glow::Shader) -> String;
    get_uniform_block_index(program: glow::Program, name: &str) -> Option<u32>;
    get_uniform_location(program: glow::Program, name: &str) -> Option<glow::UniformLocation>;
}

/// A batch goes to the GL thread at this many commands or words of data, so it starts early.
const CMDS: usize = 192;
const WORDS: usize = 32 << 10;

/// Texture names are made this many at a time (the game makes new ones in the middle of a picture).
const NAMES: usize = 32;

/// The main thread's side.
pub struct Context {
    batch: RefCell<Batch>,
    link: Link,
    /// texture names made and not used yet
    names: RefCell<Vec<glow::Texture>>,
    /// the batch the last swap was in (`Shared::sent`)
    swapped: Cell<u64>,
}

enum Link {
    /// no thread: done by the caller
    Here(Box<RefCell<Side>>),
    Thread(Arc<Shared>),
}

/// The GL side: the context, current on the thread that has this.
struct Side {
    gl: glow::Context,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    /// glMultiDrawElementsBaseVertex (OpenGL 3.2; glow does not have it), 0: not found
    multi: usize,
    /// the swap interval in effect (0: no vsync)
    vsync: u32,
    /// after the last swap, with a picture kept ready (`gl::set_queue`)
    fence: Option<glow::Fence>,
}

struct Shared {
    queue: Mutex<Queue>,
    /// there is a batch to do; one is done
    work: Condvar,
    ready: Condvar,
    /// batches handed over, and done
    sent: AtomicU64,
    done: AtomicU64,
    /// the program ends: no batch is started any more (`stop`), and the thread knows
    closing: AtomicBool,
    closed: AtomicBool,
}

#[derive(Default)]
struct Queue {
    waiting: std::collections::VecDeque<Batch>,
    /// done ones, to be used again (their room is kept)
    free: Vec<Batch>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Time the GL thread worked, and in the swaps (ns), for `BW_SAMPLE`.
static WORKED: AtomicU64 = AtomicU64::new(0);
static SWAPPED: AtomicU64 = AtomicU64::new(0);
/// Questions to GL (`ask`), each a wait of the main thread.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// How long a thread looks for something to do, or for the other to be done, before it sleeps: a
/// sleeping one takes some 10 us (and the other a system call) to wake.
const SPIN: Duration = Duration::from_micros(40);

fn lock(q: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    q.lock().unwrap_or_else(|e| e.into_inner())
}

/// Look for `f` for a while; whether it came.
fn spin(f: impl Fn() -> bool) -> bool {
    let t = Instant::now();
    loop {
        for _ in 0..32 {
            if f() {
                return true;
            }
            std::hint::spin_loop();
        }
        if t.elapsed() > SPIN {
            return false;
        }
    }
}

/// Values another thread takes over whole.
struct Handed<T>(T);
// SAFETY: a context not current anywhere and a surface nobody else uses (glutin marks them for one
// thread because a current context is)
unsafe impl<T> Send for Handed<T> {}
impl<T> Handed<T> {
    fn take(self) -> T {
        self.0
    }
}

fn wanted() -> bool {
    match std::env::var("BW_GL_THREAD") {
        Ok(v) => v != "0",
        Err(_) => cfg!(windows),
    }
}

impl Context {
    /// GL for a window's surface: the context becomes current on the GL thread.
    pub fn new(context: NotCurrentContext, surface: Surface<WindowSurface>) -> Context {
        let link = if wanted() {
            let shared = Arc::new(Shared {
                queue: Mutex::default(),
                work: Condvar::new(),
                ready: Condvar::new(),
                sent: AtomicU64::new(0),
                done: AtomicU64::new(0),
                closing: AtomicBool::new(false),
                closed: AtomicBool::new(false),
            });
            let (s, both) = (shared.clone(), Handed((context, surface)));
            std::thread::Builder::new()
                .name("gl".into())
                .spawn(move || {
                    let (context, surface) = both.take();
                    s.serve(Side::new(context, surface))
                })
                .expect("cannot start the GL thread");
            let _ = SHARED.set(shared.clone());
            Link::Thread(shared)
        } else {
            Link::Here(Box::new(RefCell::new(Side::new(context, surface))))
        };
        Context { batch: RefCell::default(), link, names: RefCell::default(), swapped: Cell::new(0) }
    }

    fn push(&self, cmd: Cmd) {
        self.push_with(|_| cmd);
    }

    fn push_with(&self, cmd: impl FnOnce(&mut Batch) -> Cmd) {
        let mut b = self.batch.borrow_mut();
        let c = cmd(&mut b);
        b.cmds.push(c);
        if b.cmds.len() >= CMDS || b.data.len() >= WORDS {
            drop(b);
            self.submit();
        }
    }

    /// Hand over what was written down so far.
    pub fn submit(&self) {
        let mut b = self.batch.borrow_mut();
        if b.cmds.is_empty() {
            return;
        }
        match &self.link {
            Link::Here(side) => {
                side.borrow_mut().batch(&mut b);
            }
            Link::Thread(s) => {
                let mut q = lock(&s.queue);
                let next = q.free.pop().unwrap_or_default();
                q.waiting.push_back(std::mem::replace(&mut *b, next));
                s.sent.fetch_add(1, Ordering::Release);
                drop(q);
                s.work.notify_one();
            }
        }
    }

    /// Wait until the batches up to `n` (`Shared::sent`) are done.
    fn wait(&self, n: u64) {
        let Link::Thread(s) = &self.link else { return };
        let done = || s.done.load(Ordering::Acquire) >= n;
        if spin(done) {
            return;
        }
        let mut q = lock(&s.queue);
        while !done() {
            let (g, late) = s.ready.wait_timeout(q, Duration::from_millis(20)).unwrap_or_else(|e| e.into_inner());
            q = g;
            if late.timed_out() {
                drop(q);
                answer_windows();
                q = lock(&s.queue);
            }
        }
    }

    /// Everything so far is done when this returns.
    pub fn sync(&self) {
        self.submit();
        if let Link::Thread(s) = &self.link {
            self.wait(s.sent.load(Ordering::Relaxed));
        }
    }

    /// GL's answer to `f`, after everything before it.
    fn ask<R>(&self, f: impl FnOnce(&glow::Context) -> R) -> R {
        let (mut f, mut out) = (Some(f), None);
        let mut run = |gl: &glow::Context| out = f.take().map(|f| f(gl));
        let p: *mut (dyn FnMut(&glow::Context) + '_) = &mut run;
        // SAFETY: only the lifetime changes; it is used before `sync` returns
        let p = unsafe { std::mem::transmute::<*mut (dyn FnMut(&glow::Context) + '_), *mut (dyn FnMut(&glow::Context) + 'static)>(p) };
        self.batch.borrow_mut().cmds.push(Cmd::Ask(Ask(p)));
        ASKED.fetch_add(1, Ordering::Relaxed);
        self.sync();
        out.expect("GL's thread did not answer")
    }

    /// A new texture's name.
    pub unsafe fn create_texture(&self) -> Result<glow::Texture, String> {
        let mut names = self.names.borrow_mut();
        if names.is_empty() {
            *names = self.ask(|gl| (0..NAMES).map(|_| unsafe { gl.create_texture() }).collect::<Result<_, _>>())?;
        }
        Ok(names.pop().unwrap())
    }

    pub unsafe fn buffer_sub_data_u8_slice(&self, target: u32, offset: i32, v: &[u8]) {
        self.push_with(|b| Cmd::BufferSub(target, offset, b.put(v)));
    }

    pub unsafe fn buffer_data_u8_slice(&self, target: u32, v: &[u8], usage: u32) {
        self.push_with(|b| Cmd::BufferData(target, b.put(v), usage));
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn tex_image_2d(&self, target: u32, level: i32, internal: i32, w: i32, h: i32, border: i32, format: u32, ty: u32, px: glow::PixelUnpackData) {
        let px = match px {
            glow::PixelUnpackData::Slice(px) => px,
            glow::PixelUnpackData::BufferOffset(_) => unreachable!("no pixels from GL's buffers"),
        };
        self.push_with(|b| Cmd::Image([target as i32, level, internal, w, h, border, format as i32, ty as i32], px.map(|p| b.put(p))));
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn read_pixels(&self, x: i32, y: i32, w: i32, h: i32, format: u32, ty: u32, px: glow::PixelPackData) {
        self.ask(|gl| unsafe { gl.read_pixels(x, y, w, h, format, ty, px) })
    }

    /// Draw several lists of triangles as one: of each its count of 16-bit indices, where they
    /// start in the buffer (bytes), and what is added to them.
    pub fn multi_draw(&self, counts: &[i32], starts: &[usize], bases: &[i32]) {
        self.push_with(|b| Cmd::MultiDraw(b.put(counts), b.put(starts), b.put(bases)));
    }

    /// Copy `tex`'s picture into `still`, which gets its size.
    pub fn hold(&self, tex: glow::Texture, still: glow::Texture, copy: [glow::Framebuffer; 2]) {
        self.push(Cmd::Hold { tex, still, copy });
    }

    pub fn resize(&self, w: u32, h: u32) {
        self.push(Cmd::Resize(w, h));
    }

    /// Show what was drawn into the window. `paced`: at its turn, and shown when this returns;
    /// else once the picture before it is.
    pub fn swap(&self, vsync: u32, queue: bool, paced: bool) {
        if paced {
            self.sync();
        }
        super::frame_limit::before_swap();
        self.push(Cmd::Swap { vsync, queue });
        self.submit();
        let Link::Thread(s) = &self.link else { return };
        let this = s.sent.load(Ordering::Relaxed);
        let before = self.swapped.replace(this);
        self.wait(if paced { this } else { before });
    }
}

impl Shared {
    /// The GL thread: the batches in their order, until the program ends.
    fn serve(&self, mut side: Side) {
        loop {
            let there = || self.sent.load(Ordering::Acquire) > self.done.load(Ordering::Relaxed) || self.closing.load(Ordering::Relaxed);
            spin(there);
            let mut q = lock(&self.queue);
            let mut b = loop {
                if self.closing.load(Ordering::Relaxed) {
                    drop(q);
                    self.closed.store(true, Ordering::Release);
                    loop {
                        std::thread::park();
                    }
                }
                match q.waiting.pop_front() {
                    Some(b) => break b,
                    None => q = self.work.wait(q).unwrap_or_else(|e| e.into_inner()),
                }
            };
            drop(q);
            side.batch(&mut b);
            let mut q = lock(&self.queue);
            q.free.push(b);
            self.done.fetch_add(1, Ordering::Release);
            drop(q);
            self.ready.notify_all();
        }
    }
}

/// Before the program ends: the GL thread is out of the driver (one ended inside it may hold a
/// lock the driver wants when it is unloaded). Not waited for long.
pub fn stop() {
    let Some(s) = SHARED.get() else { return };
    if std::thread::current().name() == Some("gl") {
        return;
    }
    s.closing.store(true, Ordering::Relaxed);
    let t = Instant::now();
    while !s.closed.load(Ordering::Acquire) && t.elapsed() < Duration::from_millis(300) {
        s.work.notify_all();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The time of the GL thread since the last call, a picture: for `BW_SAMPLE`.
pub fn report(pictures: usize) -> String {
    let ms = |t: &AtomicU64| t.swap(0, Ordering::Relaxed) as f64 / 1e6 / pictures.max(1) as f64;
    let swaps = ms(&SWAPPED);
    let asked = ASKED.swap(0, Ordering::Relaxed) as f64 / pictures.max(1) as f64;
    format!("GL {:.2} ms a picture and {swaps:.2} in the swap, {asked:.2} questions", ms(&WORKED) - swaps)
}

/// The driver may send the window a message in a swap (its thread is waiting for the GL
/// thread here): let it be answered.
fn answer_windows() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, PM_NOREMOVE, PeekMessageW};
        let mut m: MSG = std::mem::zeroed();
        PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }
}

impl Side {
    fn new(context: NotCurrentContext, surface: Surface<WindowSurface>) -> Side {
        use glutin::display::{GetGlDisplay, GlDisplay};
        let context = context.make_current(&surface).expect("cannot make the GL context current");
        // no vsync until `frame_limit` asks for it
        let _ = surface.set_swap_interval(&context, SwapInterval::DontWait);
        let display = surface.display();
        let gl = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        let multi = display.get_proc_address(c"glMultiDrawElementsBaseVertex") as usize;
        Side { gl, surface, context, multi, vsync: 0, fence: None }
    }

    /// Do all of `b`, and empty it.
    fn batch(&mut self, b: &mut Batch) {
        let t = Instant::now();
        for c in b.cmds.drain(..) {
            unsafe { self.run(c, &b.data) };
        }
        b.data.clear();
        WORKED.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }

    fn multi_draw(&self, counts: &[i32], starts: &[usize], bases: &[i32]) {
        type Draw = unsafe extern "system" fn(u32, *const i32, u32, *const usize, i32, *const i32);
        let n = counts.len().min(starts.len()).min(bases.len());
        if self.multi != 0 {
            unsafe {
                let f: Draw = std::mem::transmute(self.multi);
                f(glow::TRIANGLES, counts.as_ptr(), glow::UNSIGNED_SHORT, starts.as_ptr(), n as i32, bases.as_ptr());
            }
        } else {
            (0..n).for_each(|k| unsafe {
                self.gl.draw_elements_base_vertex(glow::TRIANGLES, counts[k], glow::UNSIGNED_SHORT, starts[k] as i32, bases[k]);
            });
        }
    }

    fn hold(&self, tex: glow::Texture, still: glow::Texture, copy: [glow::Framebuffer; 2]) {
        let gl = &self.gl;
        unsafe {
            let size = |t| {
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                [glow::TEXTURE_WIDTH, glow::TEXTURE_HEIGHT].map(|p| gl.get_tex_level_parameter_i32(glow::TEXTURE_2D, 0, p))
            };
            let [w, h] = size(tex);
            if size(still) != [w, h] {
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(copy[0]));
            gl.framebuffer_texture_2d(glow::READ_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(copy[1]));
            gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(still), 0);
            gl.disable(glow::SCISSOR_TEST);
            gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
    }

    fn swap(&mut self, vsync: u32, queue: bool) {
        let t = Instant::now();
        if vsync != self.vsync {
            self.vsync = vsync;
            let interval = NonZeroU32::new(vsync).map_or(SwapInterval::DontWait, SwapInterval::Wait);
            let _ = self.surface.set_swap_interval(&self.context, interval);
        }
        // one picture ready ahead of the screen and no more: the swap before this one is done
        if let Some(f) = self.fence.take() {
            unsafe {
                self.gl.client_wait_sync(f, glow::SYNC_FLUSH_COMMANDS_BIT, 100_000_000);
                self.gl.delete_sync(f);
            }
        }
        let _ = self.surface.swap_buffers(&self.context);
        if vsync != 0 {
            if queue {
                self.fence = unsafe { self.gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) }.ok();
            } else {
                unsafe { self.gl.finish() };
            }
        }
        SWAPPED.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_comes_back() {
        let mut b = Batch::default();
        let a = b.put(&[1u8, 2, 3]);
        let c = b.put(&[1.5f32, 2.5, 3.5]);
        let e = b.put::<i32>(&[]);
        let d = b.put(&[7usize, 8]);
        assert_eq!(get::<u8>(&b.data, a), [1, 2, 3]);
        assert_eq!(get::<f32>(&b.data, c), [1.5, 2.5, 3.5]);
        assert_eq!(get::<i32>(&b.data, e), []);
        assert_eq!(get::<usize>(&b.data, d), [7, 8]);
    }
}
