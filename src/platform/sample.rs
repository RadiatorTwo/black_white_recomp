//! `BW_SAMPLE=1`: a sampling profiler for finding what is slow. A thread stops the game's
//! main thread 1000 times a second, reads where it is (its host instruction pointer), and
//! counts the recompiled guest function there, or the import being run, or the host helper (else
//! the module it is in and the first of our functions found on its stack: a driver, ntdll waiting);
//! the top of the list is logged every 2 s.
//! `BW_SAMPLE=tree` adds the tree of the guest functions' calls, each with all it calls: which
//! part of the game the time goes to.
//! With `BW_HITCH=<ms>` (`stats.rs`) each picture that took longer gets a list of its own.

use super::log;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The import being run (its thunk index + 1), 0 in guest code.
pub static IN_IMPORT: AtomicUsize = AtomicUsize::new(0);

/// The top of the sampled thread's stack.
static STACK_HI: AtomicUsize = AtomicUsize::new(0);

/// Pictures shown (Flips), for the pictures a second in the log.
pub static FLIPS: AtomicUsize = AtomicUsize::new(0);
/// Direct3D draw calls and the GL draws made of them, for the log.
pub static DRAWS: AtomicUsize = AtomicUsize::new(0);
pub static BATCHES: AtomicUsize = AtomicUsize::new(0);

/// Pictures shown so far, and the last one that took longer than `BW_HITCH`: its number and ms.
static PICTURE: AtomicUsize = AtomicUsize::new(0);
static LONG: std::sync::Mutex<(usize, f32)> = std::sync::Mutex::new((usize::MAX, 0.0));

/// A picture is shown (`stats.rs`); `long`: its time, if it was a long one.
pub fn picture(long: Option<f32>) {
    if let Some(ms) = long {
        *LONG.lock().unwrap() = (PICTURE.load(Ordering::Relaxed), ms);
    }
    PICTURE.fetch_add(1, Ordering::Relaxed);
}

#[cfg(windows)]
pub fn start() {
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, GetThreadContext};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME,
    };
    if std::env::var_os("BW_SAMPLE").is_none() {
        return;
    }
    let h = unsafe { OpenThread(THREAD_GET_CONTEXT | THREAD_SUSPEND_RESUME, 0, GetCurrentThreadId()) } as usize;
    // the sampled thread's stack ends here: the walk for our own frames stops before it
    let mut stack_lo = 0usize;
    let mut stack_hi = 0usize;
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut stack_lo, &mut stack_hi) };
    STACK_HI.store(stack_hi, Ordering::Relaxed);
    std::thread::spawn(move || {
        let Some(d) = crate::rt::DISPATCH.get() else {
            log!("sample: no compiled code, no samples");
            return;
        };
        log!("sample: started");
        let mut fns: Vec<(usize, u32)> = d.table.iter().map(|&(g, p)| (p, g)).collect();
        fns.sort_unstable();
        let lo = fns.first().map_or(0, |f| f.0);
        let hi = fns.last().map_or(0, |f| f.0) + 0x10000;
        let helpers: Vec<(usize, &str)> = {
            use crate::rt::*;
            let mut v = vec![
                (rt_lookup as *const () as usize, "rt_lookup"),
                (rt_x87 as *const () as usize, "rt_x87"),
                (rt_fpu_round as *const () as usize, "rt_fpu_round"),
                (rt_string as *const () as usize, "rt_string"),
                (rt_hook as *const () as usize, "rt_hook"),
                (rt_yield as *const () as usize, "rt_yield"),
            ];
            v.sort_unstable();
            v
        };
        let (exe_lo, exe_hi) = own_module();
        let mut counts: HashMap<String, u32> = HashMap::new();
        let mut insns: HashMap<u32, u32> = HashMap::new();
        let mut t = std::time::Instant::now();
        let mut tree = Tree::default();
        let mut stack_copy: Vec<usize> = Vec::with_capacity(1 << 16);
        let mut total = 0u32;
        let mut failed = 0u32;
        // the picture being made: its number, its samples and their tree
        let (mut at, mut own, mut own_tree) = (0usize, HashMap::<String, u32>::new(), Tree::default());
        loop {
            std::thread::sleep(std::time::Duration::from_millis(1));
            // GetThreadContext wants the CONTEXT 16-byte aligned (else error 998)
            #[repr(C, align(16))]
            struct Aligned(CONTEXT);
            let mut ctx = Aligned(unsafe { std::mem::zeroed() });
            let ctx = &mut ctx.0;
            ctx.ContextFlags = 0x0010_0001; // CONTEXT_CONTROL (AMD64)
            stack_copy.clear();
            let rip = unsafe {
                if SuspendThread(h as _) == u32::MAX {
                    log!("sample: SuspendThread failed ({}), no samples", std::io::Error::last_os_error());
                    return;
                }
                let ok = GetThreadContext(h as _, ctx);
                let imp = IN_IMPORT.load(Ordering::Relaxed);
                if ok != 0 && by_tree() && (stack_lo..stack_hi).contains(&(ctx.Rsp as usize)) {
                    // within the room reserved: the stopped thread may hold the heap's lock
                    let n = ((stack_hi - ctx.Rsp as usize) / 8).min(stack_copy.capacity());
                    std::ptr::copy_nonoverlapping(ctx.Rsp as *const usize, stack_copy.as_mut_ptr(), n);
                    stack_copy.set_len(n);
                }
                ResumeThread(h as _);
                if ok == 0 {
                    failed += 1;
                    if failed == 1 {
                        log!("sample: GetThreadContext failed ({})", std::io::Error::last_os_error());
                    }
                    continue;
                }
                (ctx.Rip as usize, imp)
            };
            let stack = ctx.Rsp as usize;
            let now = PICTURE.load(Ordering::Relaxed);
            if now != at {
                let (long, ms) = *LONG.lock().unwrap();
                if long == at {
                    let n: u32 = own.values().sum();
                    let mut v: Vec<_> = own.iter().collect();
                    v.sort_by_key(|e| std::cmp::Reverse(*e.1));
                    log!("hitch: picture {at}, {ms:.1} ms, {n} samples");
                    for (k, n) in v.iter().take(8) {
                        log!("hitch: {n:4} {k}");
                    }
                    own_tree.log("hitch", 0, n, 12);
                }
                at = now;
                own.clear();
                own_tree = Tree::default();
            }
            if by_tree() {
                let guest = |a: usize| (lo..hi).contains(&a).then(|| fns[fns.partition_point(|f| f.0 <= a).saturating_sub(1)].1);
                let mut path = frames(&stack_copy, stack, &guest);
                path.extend(guest(rip.0));
                tree.add(&path);
                own_tree.add(&path);
            }
            let deep = deep();
            let key = if rip.1 != 0 && deep {
                // BW_SAMPLE=deep: where in the import (our function, or a module and ours under it)
                let at = if (exe_lo..exe_hi).contains(&rip.0) { symbol(rip.0) } else { outside(rip.0, stack) };
                format!("import {} : {at}", super::thunk_name(rip.1 - 1))
            } else if rip.1 != 0 {
                format!("import {}", super::thunk_name(rip.1 - 1))
            } else if deep && (exe_lo..exe_hi).contains(&rip.0) {
                format!("host {}", symbol(rip.0))
            } else if (lo..hi).contains(&rip.0) {
                if by_insn() {
                    if let Some(g) = crate::jit::guest_at(rip.0) {
                        *insns.entry(g).or_default() += 1;
                    }
                }
                let k = fns.partition_point(|f| f.0 <= rip.0);
                let g = fns[k.saturating_sub(1)].1;
                format!("guest {}", crate::image::named(g))
            } else if let Some(&(a, n)) = helpers.iter().rev().find(|h| h.0 <= rip.0).filter(|h| rip.0 - h.0 < 0x4000) {
                let _ = a;
                format!("host {n}")
            } else {
                format!("host other {}", outside(rip.0, stack))
            };
            *own.entry(key.clone()).or_default() += 1;
            *counts.entry(key).or_default() += 1;
            total += 1;
            if t.elapsed().as_secs() >= 2 {
                let mut v: Vec<_> = counts.drain().collect();
                v.sort_by_key(|e| std::cmp::Reverse(e.1));
                let secs = t.elapsed().as_secs_f64();
                let flips = FLIPS.swap(0, Ordering::Relaxed);
                let per = |n: usize| n as f64 / flips.max(1) as f64;
                log!(
                    "sample: {total} samples, {:.1} pictures a second, {:.0} draws and {:.0} batches a picture, {}, {}, {}",
                    flips as f64 / secs,
                    per(DRAWS.swap(0, Ordering::Relaxed)),
                    per(BATCHES.swap(0, Ordering::Relaxed)),
                    super::land::report(),
                    super::models::report(),
                    super::shadows::report()
                );
                {
                    let held = std::mem::take(&mut *super::HELD_TIME.lock().unwrap());
                    let list: Vec<String> = held
                        .iter()
                        .map(|(a, d)| format!("{}: {:.1}%", if *a == 0 { "main".to_string() } else { crate::image::named(*a) }, 100.0 * d.as_secs_f64() / secs))
                        .collect();
                    // the main thread's own work, without the waits in Flip: comparable also where
                    // something limits the pictures (a driver's or an overlay's limit)
                    let main = held.iter().find(|h| *h.0 == 0).map_or(0.0, |h| h.1.as_secs_f64());
                    log!("sample: {:.2} ms of the game's main thread a picture, {}, the turn held by {}", 1000.0 * main / flips.max(1) as f64, super::gl_thread::report(flips), list.join(", "));
                }
                if by_insn() {
                    let mut ins: Vec<_> = insns.drain().collect();
                    ins.sort_by_key(|e| std::cmp::Reverse(e.1));
                    for (g, n) in ins.iter().take(40) {
                        log!("sample: insn {:5.1}% {g:#x}", 100.0 * *n as f64 / total as f64);
                    }
                }
                for (k, n) in v.iter().take(if deep { 120 } else { 25 }) {
                    log!("sample: {:5.1}% {k}", 100.0 * *n as f64 / total as f64);
                }
                if by_tree() {
                    std::mem::take(&mut tree).log("sample", 0, total, 100);
                }
                total = 0;
                t = std::time::Instant::now();
            }
        }
    });
}

/// The guest functions that wait for a callee, the outermost first. Compiled functions keep their
/// caller's rbp beside their return address: the chain of these is followed from the innermost
/// one found on the stack (`words`, from `at` on), so old values left on it do not count.
fn frames(words: &[usize], at: usize, guest: &dyn Fn(usize) -> Option<u32>) -> Vec<u32> {
    let end = at + 8 * words.len();
    let mut best = Vec::new();
    for k in 0..words.len().saturating_sub(1).min(4096) {
        let mut path = Vec::new();
        let mut k = k;
        while k + 1 < words.len()
            && let Some(g) = guest(words[k + 1])
        {
            path.push(g);
            let next = words[k];
            if next <= at + 8 * k || next >= end || next % 8 != 0 {
                break;
            }
            k = (next - at) / 8;
        }
        if path.len() > best.len() {
            best = path;
        }
        // a chain of this length is no accident
        if best.len() > 3 {
            break;
        }
    }
    best.reverse();
    best
}

/// Samples by the calls that led there: how many, and the callees'.
#[derive(Default)]
struct Tree {
    n: u32,
    calls: std::collections::BTreeMap<u32, Tree>,
}

impl Tree {
    fn add(&mut self, path: &[u32]) {
        self.n += 1;
        if let Some((first, rest)) = path.split_first() {
            self.calls.entry(*first).or_default().add(rest);
        }
    }

    /// Log all with at least one of `part` samples.
    fn log(&self, what: &str, depth: usize, total: u32, part: u32) {
        let mut v: Vec<_> = self.calls.iter().filter(|c| c.1.n * part >= total).collect();
        v.sort_by_key(|c| std::cmp::Reverse(c.1.n));
        for (g, t) in v {
            log!("{what}: tree {:5.1}% {:depth$}{}", 100.0 * t.n as f64 / total as f64, "", crate::image::named(*g));
            t.log(what, depth + 1, total, part);
        }
    }
}

/// Where host code outside the known helpers is: its module (a driver, ntdll waiting, ...) and
/// the first of our own functions found as return addresses on the stack (a guess: any value
/// on the stack that points into our code counts).
#[cfg(windows)]
fn outside(rip: usize, rsp: usize) -> String {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW};
    let module = |a: usize| {
        let mut h = std::ptr::null_mut();
        let mut buf = [0u16; 260];
        unsafe {
            // FROM_ADDRESS | UNCHANGED_REFCOUNT
            if GetModuleHandleExW(6, a as *const u16, &mut h) == 0 {
                return "?".to_string();
            }
            let n = GetModuleFileNameW(h, buf.as_mut_ptr(), 260) as usize;
            String::from_utf16_lossy(&buf[..n]).rsplit('\\').next().unwrap_or("?").to_string()
        }
    };
    let _ = GetModuleHandleW;
    let (lo, hi) = own_module();
    let mut ours = Vec::new();
    let top = STACK_HI.load(Ordering::Relaxed);
    for k in 0.. {
        if rsp + 8 * k + 8 > top {
            break;
        }
        let v = unsafe { *((rsp + 8 * k) as *const usize) };
        if (lo..hi).contains(&v) {
            ours.push(symbol(v));
            ours.dedup();
            if ours.len() == 3 {
                break;
            }
        }
    }
    let inside = if (rsp..top).is_empty() { " (stack pointer outside the thread's stack)" } else { "" };
    // a module without names (a graphics driver) is one entry, not one for each address
    let name = symbol(rip);
    let name = if name.starts_with("0x") { "" } else { &name };
    format!("[{} {name}]{inside} <- {}", module(rip), ours.join(" <- "))
}

/// Is the profiler on (`BW_SAMPLE`)?
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("BW_SAMPLE").is_some())
}

/// `BW_SAMPLE=deep`: imports and our own code by our function (from the PDB).
fn deep() -> bool {
    static DEEP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEEP.get_or_init(|| std::env::var("BW_SAMPLE").is_ok_and(|v| v.contains("deep")))
}

/// `BW_SAMPLE=insn` (or `deep,insn`): the hottest guest instructions too (`jit::guest_at`).
fn by_insn() -> bool {
    static INSN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *INSN.get_or_init(|| std::env::var("BW_SAMPLE").is_ok_and(|v| v.contains("insn")))
}

/// The tree of calls too (`BW_SAMPLE=tree`, also with others: `deep,tree`)?
fn by_tree() -> bool {
    static INSN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *INSN.get_or_init(|| std::env::var("BW_SAMPLE").is_ok_and(|v| v.contains("tree")))
}

/// Where our own program lies in memory.
#[cfg(windows)]
fn own_module() -> (usize, usize) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    unsafe {
        let base = GetModuleHandleW(std::ptr::null()) as usize;
        let nt = base + *((base + 0x3c) as *const u32) as usize;
        (base, base + *((nt + 0x50) as *const u32) as usize)
    }
}

/// The name of our function at `a` (from the PDB, by dbghelp).
#[cfg(windows)]
fn symbol(a: usize) -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::{SYMBOL_INFOW, SymFromAddrW, SymInitializeW};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    static NAMES: std::sync::Mutex<Option<HashMap<usize, String>>> = std::sync::Mutex::new(None);
    let mut names = NAMES.lock().unwrap();
    let names = names.get_or_insert_with(|| {
        let dir: Vec<u16> = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.to_string_lossy().into_owned()))
            .unwrap_or_default()
            .encode_utf16()
            .chain([0])
            .collect();
        if unsafe { SymInitializeW(GetCurrentProcess(), dir.as_ptr(), 1) } == 0 {
            log!("sample: SymInitialize failed ({})", std::io::Error::last_os_error());
        }
        HashMap::new()
    });
    names
        .entry(a)
        .or_insert_with(|| unsafe {
            let mut buf = vec![0u64; (size_of::<SYMBOL_INFOW>() + 512 * 2) / 8 + 1];
            let info = buf.as_mut_ptr() as *mut SYMBOL_INFOW;
            (*info).SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
            (*info).MaxNameLen = 500;
            let mut disp = 0u64;
            if SymFromAddrW(GetCurrentProcess(), a as u64, &mut disp, info) == 0 {
                return format!("{a:#x} ({})", std::io::Error::last_os_error());
            }
            let name = std::slice::from_raw_parts((*info).Name.as_ptr(), (*info).NameLen as usize);
            String::from_utf16_lossy(name)
        })
        .clone()
}

#[cfg(not(windows))]
pub fn start() {}
