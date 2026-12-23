//! The game's programs: runblack.exe (patch 1.42, without SafeDisc) and Lionhead's DLLs it
//! imports or loads, recompiled together. Most of the DLLs want 0x10000000: each gets its own
//! megabyte from there (moved by its relocations), binkw32 too; QMixer keeps its base.
//!
//! The add-on (Insel der Kreaturen / Creature Isle) is a program of its own in the folder
//! `CreatureIsle` below the game's: CreatureIsle.exe (unofficial patch 1.24, without SafeDisc)
//! with its own copies of the DLLs.

use crate::discover::Code;
use crate::image::Image;
use std::path::{Path, PathBuf};

pub const EXE: &str = "runblack.exe";
/// The add-on's program and its folder below the game's.
pub const ISLE_EXE: &str = "CreatureIsle.exe";
pub const ISLE_DIR: &str = "CreatureIsle";

/// Which of the two programs runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Title {
    BlackWhite,
    CreatureIsle,
}

impl Title {
    /// The program in `dir`: the add-on's folder has CreatureIsle.exe and no runblack.exe.
    pub fn of(dir: &Path) -> Title {
        if dir.join(ISLE_EXE).is_file() && !dir.join(EXE).is_file() { Title::CreatureIsle } else { Title::BlackWhite }
    }

    pub fn exe(self) -> &'static str {
        match self {
            Title::BlackWhite => EXE,
            Title::CreatureIsle => ISLE_EXE,
        }
    }

    /// The main game's folder, for the program in `dir`.
    pub fn root(self, dir: &Path) -> PathBuf {
        match self {
            Title::BlackWhite => dir.to_path_buf(),
            Title::CreatureIsle => dir.parent().unwrap_or(dir).to_path_buf(),
        }
    }
}

/// The DLLs, each with the base it is loaded at. Not here: LHDialogLib.dll (needs the debug
/// MFC; `platform::lionhead` does its two functions) and the system DLLs in the game folder.
pub const DLLS: [(&str, u32); 8] = [
    ("LHLogR.dll", 0x1000_0000),
    ("LHaudiodllR.dll", 0x1010_0000),
    ("LHMultiplayerR.dll", 0x1020_0000),
    ("IFC22.dll", 0x1040_0000),
    ("wearasr.dll", 0x1050_0000),
    ("Plug Ins/ScriptLibraryR.dll", 0x1060_0000),
    ("QMixer.dll", 0x1800_0000),
    // wants 0x30000000, inside the guest heap (0x20000000-0x70000000)
    ("binkw32.dll", 0x1070_0000),
];

pub struct Game {
    pub title: Title,
    pub exe: Image,
    /// in the order of `DLLS`
    pub dlls: Vec<Image>,
    /// all as one image, for finding and compiling the code
    pub all: Image,
}

impl Game {
    /// From the game's folder (made by `setup::install`), or the add-on's below it. The add-on
    /// has no binkw32.dll: that is the main game's.
    pub fn load(dir: &Path) -> std::io::Result<Game> {
        let title = Title::of(dir);
        let mut exe = Image::load(&dir.join(title.exe()))?;
        // SELFMOD is code in a data section (read/write, not executable): the pixel
        // converters, called from .text (0x7dda5b, 0x7de610), rewriting their own constants
        for s in exe.sections.iter_mut().filter(|s| s.name == "SELFMOD") {
            s.exec = true;
        }
        // the landscape drawn by the GPU
        if !crate::platform::land::patch(&mut exe, title) {
            eprintln!("warning: the landscape's code is not the known one: it stays on the CPU");
        }
        if !crate::platform::land::steady_torches(&mut exe, title) {
            eprintln!("warning: the torches' code is not the known one: their light on the ground flickers");
        }
        if !crate::platform::timestep::patch(&mut exe, title) {
            eprintln!("warning: the effects' code is not the known one: no smoke at a high frame rate");
        }
        if !crate::platform::throw::patch(&mut exe, title) {
            eprintln!("warning: the throwing hand's code is not the known one: weak throws at a high frame rate");
        }
        // and the models
        if !crate::platform::models::patch(&mut exe, title) {
            eprintln!("warning: the models' code is not the known one: they stay on the CPU");
        }
        let mut dlls = Vec::new();
        for (name, base) in DLLS {
            let own = dir.join(name);
            let mut dll = Image::load(&if own.is_file() { own } else { title.root(dir).join(name) })?;
            if dll.base != base {
                dll.rebase(base);
            }
            if name == "LHaudiodllR.dll" && crate::platform::lionhead::shorten_fades(&mut dll) == 0 {
                eprintln!("warning: LHaudiodllR.dll is not a known one: sounds started again stop the game for 20 ms");
            }
            dlls.push(dll);
        }
        let parts: Vec<&Image> = std::iter::once(&exe).chain(&dlls).collect();
        let all = Image::combine(&parts);
        Ok(Game { title, exe, dlls, all })
    }

    /// Where finding the functions starts: the entry points and the DLLs' exports.
    pub fn seeds(&self) -> Vec<(u32, String)> {
        let mut s = vec![(self.exe.entry, "entry".to_string())];
        for (dll, (name, _)) in self.dlls.iter().zip(DLLS) {
            let stem = name.rsplit('/').next().unwrap().trim_end_matches(".dll");
            s.push((dll.entry, format!("{stem}_DllMain")));
            s.extend(dll.exports());
        }
        s
    }

    /// Every function of the programs: sorted (start, end, name).
    pub fn functions(&self, code: &mut Code) -> Vec<(u32, u32, String)> {
        crate::discover::find_functions(code, &self.seeds())
    }
}
