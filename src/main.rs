//! Black & White recompiled: compiles the player's runblack.exe and its DLLs and runs them.
//!
//!     black_white_recomp [game folder]
//!
//! Without a path: `game_files/BlackWhite` (made by `examples/install.rs`) in the current folder.
//!
//! A release build is a Windows program without a console window: until the game's window
//! opens, a small window (`splash`) shows what happens; messages go to the console it was
//! started from, else to black_white.log next to the program.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use black_white_recomp::discover::{Code, Program};
use black_white_recomp::game::Game;
use black_white_recomp::jit::compile_cached;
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
    std::process::exit(code as i32);
}

fn run() -> u32 {
    splash::show();
    splash::status("Loading the game...");
    let dir = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "game_files/BlackWhite".into()));
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
    let game = match Game::load(&dir) {
        Ok(g) => g,
        Err(e) => {
            splash::fail(&format!("The game files are not in {}:\n{e}\n\nInstall them with the launcher.", dir.display()));
            std::process::exit(2);
        }
    };
    splash::status("Compiling the game (the first start takes a while)...");
    let t = Instant::now();
    let mut code = Code::new(&game.all);
    let ranges = game.functions(&mut code);
    let prog = Program::build(&mut code, &ranges);
    let smc = Smc::find(&prog, &mut code);
    let found = t.elapsed().as_millis();
    // the machine code is kept in the game folder, for this program and these files
    let cache = dir.join("compiled.bin");
    let key = cache_key(&game);
    let compiled = compile_cached(&prog, &smc, &mut code, black_white_recomp::platform::HOOKS, key.map(|k| (cache.as_path(), k)));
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
    splash::status("Starting the game...");
    let code = black_white_recomp::platform::run_game(&game, dir);
    drop(compiled);
    code
}

/// What the compiled code depends on: this program (any change to the recompiler) and the
/// game's two files. None when our own file cannot be read.
fn cache_key(game: &Game) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let own = std::fs::read(std::env::current_exe().ok()?).ok()?;
    let mut h = Sha256::new();
    h.update(&own);
    h.update(&game.all.data);
    Some(h.finalize().into())
}
