//! Makes the game folder from the CD image and the patches:
//! `cargo run --release --example install -- [image.bin] [patch 1.20 exe] [patch 1.42] [out]`
//! (defaults: `Black & White (Germany).bin`, `black_white_patch_v1_20.exe`,
//! `black_white_patch_v1_42.exe`, `game_files/BlackWhite`; patch 1.42 is its installer or a
//! folder of its installed files; `-` for a patch skips it: `- -` leaves the disc's files only).
//!
//! The add-on, into the game folder made before:
//! `cargo run --release --example install -- --creature-isle [image.bin] [patch 1.24] [game folder]`
//! (defaults: `Black & White - Insel der Kreaturen (Germany).bin`, `BWCIFanPatchInstaller.exe`,
//! `game_files/BlackWhite`).

use black_white_recomp::{rtpatch, setup};
use std::path::PathBuf;

fn main() {
    rtpatch::child_if_asked();
    let mut args = std::env::args().skip(1).peekable();
    if args.next_if(|a| a == "--creature-isle").is_some() {
        return isle(args);
    }
    let disc = PathBuf::from(args.next().unwrap_or("Black & White (Germany).bin".into()));
    let p120 = PathBuf::from(args.next().unwrap_or("black_white_patch_v1_20.exe".into()));
    let patch = PathBuf::from(args.next().unwrap_or("black_white_patch_v1_42.exe".into()));
    let out = PathBuf::from(args.next().unwrap_or("game_files/BlackWhite".into()));
    let mut shown = 0;
    let mut progress = |_: &std::path::Path| {
        shown += 1;
        if shown % 100 == 0 {
            eprintln!("{shown} files");
        }
    };
    let r = setup::install(&disc, &out, &mut progress).unwrap_or_else(|e| panic!("{e}"));
    println!("disc: {} files, {} bytes", r.files, r.bytes);
    if p120.as_os_str() != "-" {
        let report = setup::patch_120(&p120, &out, &mut progress).unwrap_or_else(|e| panic!("{e}"));
        let summary: Vec<&str> = report.lines().filter(|l| l.contains("....")).map(str::trim).collect();
        println!("patch 1.20: {}", summary.join("; "));
    }
    if patch.as_os_str() != "-" {
        let r = if patch.is_dir() { setup::overlay(&patch, &out, &mut progress) } else { setup::patch_nsis(&patch, &out, &mut progress) };
        let r = r.unwrap_or_else(|e| panic!("{e}"));
        println!("patch 1.42: {} files, {} bytes", r.files, r.bytes);
    }
}

fn isle(mut args: impl Iterator<Item = String>) {
    let mut next = |default: &str| PathBuf::from(args.next().unwrap_or(default.into()));
    let disc = next("Black & White - Insel der Kreaturen (Germany).bin");
    let patch = next("BWCIFanPatchInstaller.exe");
    let out = next("game_files/BlackWhite");
    let r = setup::install_isle(&disc, &patch, &out, &mut |_: &std::path::Path| {}).unwrap_or_else(|e| panic!("{e}"));
    println!("Creature Isle: {} files, {} bytes", r.files, r.bytes);
}
