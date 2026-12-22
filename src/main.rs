//! Black & White recompiled: compiles the player's runblack.exe and its DLLs and runs them.
//!
//!     black_white_recomp [--creature-isle] [game folder]
//!
//! Without a path: `game_files/BlackWhite` (made by `examples/install.rs`) in the current folder.
//! `--creature-isle` runs the add-on, in the folder `CreatureIsle` below the game's (that folder
//! itself as the game folder does too).
//!
//! A release build is a Windows program without a console window: until the game's window
//! opens, a small window (`splash`) shows what happens; messages go to the console it was
//! started from, else to black_white.log next to the program.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use black_white_recomp::discover::{Code, Program};
use black_white_recomp::game::{self, Game};
use black_white_recomp::jit::{self, compile_cached};
use black_white_recomp::smc::Smc;
use black_white_recomp::splash;
use std::path::PathBuf;
use std::time::Instant;

/// Without a console window of our own: messages to the console we were started from (or
/// wherever they were redirected), else to black_white.log next to the program.
#[cfg(windows)]
fn output() {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::*;
    unsafe {
        if !GetStdHandle(STD_ERROR_HANDLE).is_null() {
            return;
        }
        let out = if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            std::fs::OpenOptions::new().write(true).open("CONOUT$").ok()
        } else {
            let log = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("black_white.log")));
            log.and_then(|p| std::fs::File::create(p).ok())
        };
        if let Some(f) = out {
            let h = f.into_raw_handle();
            SetStdHandle(STD_OUTPUT_HANDLE, h as _);
            SetStdHandle(STD_ERROR_HANDLE, h as _);
        }
    }
}

#[cfg(not(windows))]
fn output() {}

fn main() {
    output();
    // a panic before the game's window opens is shown in the start window
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        hook(info);
        let msg = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied())
            .unwrap_or("unknown error");
        splash::fail(&format!("The game could not start:\n{msg}"));
    }));
    // guest calls nest on the host stack like the original's: run on a thread with a large one
    let code = std::thread::Builder::new().stack_size(256 << 20).spawn(run).unwrap().join().unwrap();
    black_white_recomp::platform::quit(code as i32);
}

fn run() -> u32 {
    splash::show();
    splash::status("Loading the game...");
    let (flags, paths): (Vec<String>, Vec<String>) = std::env::args().skip(1).partition(|a| a.starts_with("--"));
    let mut dir = PathBuf::from(paths.into_iter().next().unwrap_or_else(|| "game_files/BlackWhite".into()));
    if flags.iter().any(|f| f == "--creature-isle") {
        dir.push(game::ISLE_DIR);
    }
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
    let game = match Game::load(&dir) {
        Ok(g) => g,
        Err(e) => {
            splash::fail(&format!("The game files are not in {}:\n{e}\n\nInstall them with the launcher.", dir.display()));
            std::process::exit(2);
        }
    };
    // the guest memory first: at its fixed place the compiled code takes its base as a constant
    black_white_recomp::platform::reserve_memory();
    jit::on_progress(compile_progress);
    let t = Instant::now();
    splash::progress("Finding the game's functions...", 0.0);
    let mut code = Code::new(&game.all);
    let ranges = game.functions(&mut code);
    splash::progress("Decoding the game's functions...", 0.08);
    let prog = Program::build(&mut code, &ranges);
    let smc = Smc::find(&prog, &mut code, &Default::default());
    let found = t.elapsed().as_millis();
    // the machine code is kept in the game folder, for this program and these files
    let cache = dir.join("compiled.bin");
    let key = cache_key(&game);
    let compiled = compile_cached(&prog, &smc, &mut code, black_white_recomp::platform::hooks(game.title), key.map(|k| (cache.as_path(), k)));
    let st = &compiled.stats;
    if st.cached {
        eprintln!("compiled code of {} functions loaded in {} ms", st.functions, t.elapsed().as_millis());
    } else {
        eprintln!(
            "compiled {} functions in {} ms (finding them {found}, lifting {}, compiling {})",
            st.functions,
            t.elapsed().as_millis(),
            st.lift_ms,
            st.compile_ms
        );
    }
    splash::progress("Starting the game...", 1.0);
    let code = black_white_recomp::platform::run_game(&game, dir);
    drop(compiled);
    code
}

/// The start window's bar over the whole start: finding and decoding the functions take about
/// the first 16 %, lifting the next 22 %, compiling most of the rest (measured on first starts:
/// about 3.5, 5 and 8 to 19 s). Only compiling counts the functions: lifting goes through
/// the same ones before, and a count in both looked as if it started again.
fn compile_progress(step: jit::Step, done: usize, total: usize) {
    let part = done as f32 / total.max(1) as f32;
    let (text, fill) = match step {
        jit::Step::Lift => ("Translating the game's code...".to_string(), 0.16 + 0.22 * part),
        jit::Step::Compile => (format!("Compiling the game's code... {done} of {total} functions"), 0.38 + 0.59 * part),
        jit::Step::Link => ("Linking the compiled code...".to_string(), 0.97),
    };
    splash::progress(&text, fill);
}

/// What the compiled code depends on: this program (any change to the recompiler) and the
/// game's two files. None when our own file cannot be read.
fn cache_key(game: &Game) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let own = std::fs::read(std::env::current_exe().ok()?).ok()?;
    let mut h = Sha256::new();
    h.update(&own);
    h.update(&game.all.data);
    // code compiled with the memory's base as a constant only runs with the memory there
    h.update(black_white_recomp::lift::FIXED_BASE.load(std::sync::atomic::Ordering::Relaxed).to_le_bytes());
    Some(h.finalize().into())
}
