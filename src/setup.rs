//! Making the game folder without running any installer: the files of the InstallShield
//! cabinets on the CD image go where the setup puts them (the file groups below
//! `<TARGETDIR>`), the files beside the cabs that the groups list are copied from the disc;
//! then the official patch 1.20 (`patch_120`), then the unofficial v1.42 (without SafeDisc,
//! needs 1.20 first): its installer's files (`patch_nsis`) or a folder of them (`overlay`).

use crate::game::{ISLE_DIR, ISLE_EXE};
use crate::iscab::{self, Header, INVALID};
use crate::iso::{Entry, Iso};
use std::path::{Path, PathBuf};

/// Files written and their bytes.
#[derive(Default, Debug)]
pub struct Report {
    pub files: usize,
    pub bytes: u64,
}

impl Report {
    fn add(&mut self, r: Report) {
        self.files += r.files;
        self.bytes += r.bytes;
    }
}

/// `<TARGETDIR>\a\b` + `c\d` + `name` below `out`; None for other destinations (shared
/// InstallShield files, the setup's own support files).
fn target(out: &Path, dest: &str, dir: &str, name: &str) -> Option<PathBuf> {
    let rest = dest.strip_prefix("<TARGETDIR>")?;
    let mut p = out.to_path_buf();
    for part in rest.split('\\').chain(dir.split('\\')).chain([name]) {
        if !part.is_empty() {
            p.push(part);
        }
    }
    Some(p)
}

/// Put every file of `header`'s groups below `<TARGETDIR>` where the setup would, `data` giving
/// a file's contents.
fn install_groups(
    header: &Header,
    out: &Path,
    mut data: impl FnMut(&iscab::File) -> Result<Vec<u8>, String>,
    progress: &mut impl FnMut(&Path),
) -> Result<Report, String> {
    let mut report = Report::default();
    for g in &header.groups {
        for k in g.first..=g.last {
            let Some(f) = header.files.get(k as usize) else { continue };
            let Some(path) = target(out, &g.dest, &f.dir, &f.name) else { break };
            if f.flags & INVALID != 0 {
                continue;
            }
            let bytes = data(f)?;
            write(&path, &bytes)?;
            progress(&path);
            report.files += 1;
            report.bytes += bytes.len() as u64;
        }
    }
    Ok(report)
}

/// Unpack the game from the CD image `disc` into `out`, with the music the game plays from the
/// CD (`cd_audio`).
pub fn install(disc: &Path, out: &Path, mut progress: impl FnMut(&Path)) -> Result<Report, String> {
    let mut report = unpack(disc, out, &mut progress)?;
    report.add(cd_audio(disc, out, &mut progress)?);
    Ok(report)
}

/// The CD's folder `Audio` (the music of the world, the citadel, the scripts) into `out`: the
/// setup leaves it on the CD, where the game plays it from.
pub fn cd_audio(disc: &Path, out: &Path, progress: &mut impl FnMut(&Path)) -> Result<Report, String> {
    let mut iso = Iso::open(disc).ok_or_else(|| format!("{}: not a CD image", disc.display()))?;
    let root = iso.root();
    let mut report = Report::default();
    let audio = iso.get(&root, "Audio").ok_or_else(|| format!("{}: no folder Audio", disc.display()))?;
    let mut todo = vec![(audio, out.join("Audio"))];
    while let Some((dir, to)) = todo.pop() {
        for e in iso.list(&dir).map_err(|e| format!("{}: {e}", to.display()))? {
            let path = to.join(&e.name);
            if e.dir {
                todo.push((e, path));
                continue;
            }
            let bytes = iso.read_range(&e, 0, e.size as u64).map_err(|err| format!("{}: {err}", path.display()))?;
            write(&path, &bytes)?;
            progress(&path);
            report.add(Report { files: 1, bytes: bytes.len() as u64 });
        }
    }
    Ok(report)
}

/// The files of the CD image's InstallShield setup, into `out`.
fn unpack(disc: &Path, out: &Path, mut progress: impl FnMut(&Path)) -> Result<Report, String> {
    let mut iso = Iso::open(disc).ok_or_else(|| format!("{}: not a CD image", disc.display()))?;
    let root = iso.root();
    let whole = |iso: &mut Iso, name: &str| -> Result<Vec<u8>, String> {
        let (_, e) = iso.find(&root, name, 2).ok_or_else(|| format!("{name} not on the disc"))?;
        iso.read_range(&e, 0, e.size as u64).map_err(|err| format!("{name}: {err}"))
    };
    let header = Header::parse(&whole(&mut iso, "DATA1.HDR")?)?;
    let mut cabs: Vec<Option<Entry>> = Vec::new();
    install_groups(
        &header,
        out,
        |f| {
            if f.beside() {
                return whole(&mut iso, &f.name);
            }
            let v = f.volume as usize;
            if cabs.len() <= v {
                cabs.resize(v + 1, None);
            }
            if cabs[v].is_none() {
                let name = format!("DATA{v}.CAB");
                cabs[v] = Some(iso.find(&root, &name, 0).ok_or_else(|| format!("{name} not on the disc"))?.1);
            }
            let cab = cabs[v].as_ref().unwrap();
            let packed = iso.read_range(cab, f.offset, f.packed).map_err(|e| format!("{}: {e}", f.name))?;
            iscab::unpack(f, &packed)
        },
        &mut progress,
    )
}

/// Apply the official patch 1.20 (`black_white_patch_v1_20.exe`) to the installed game in
/// `out`, without its installer: the EXE holds a cabinet (`mscab`) with the InstallShield setup;
/// its files for the game folder are copied (InfoScriptPatch2.txt, LHLogR.dll) and its RTPatch
/// file is applied by the patch's own `patchw32.dll`, recompiled and run in a child process
/// (`rtpatch::child`; RTPatch ends with an exception our runtime cannot catch). Returns
/// RTPatch's report.
pub fn patch_120(exe: &Path, out: &Path, mut progress: impl FnMut(&Path)) -> Result<String, String> {
    let bytes = std::fs::read(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    let disk: std::collections::HashMap<String, Vec<u8>> = crate::mscab::files(&bytes)?
        .into_iter()
        .map(|(name, data)| (name.rsplit('\\').next().unwrap().to_ascii_lowercase(), data))
        .collect();
    let get = |name: &str| disk.get(name).ok_or_else(|| format!("{name} not in the patch"));
    let header = Header::parse(get("data1.hdr")?)?;
    let unpack = |f: &iscab::File| -> Result<Vec<u8>, String> {
        let cab = get(&format!("data{}.cab", f.volume))?;
        let packed = cab.get(f.offset as usize..(f.offset + f.packed) as usize).ok_or_else(|| format!("{}: cut", f.name))?;
        iscab::unpack(f, packed)
    };
    install_groups(&header, out, unpack, &mut progress)?;

    let file = |pred: &dyn Fn(&str) -> bool| header.files.iter().find(|f| f.flags & INVALID == 0 && pred(&f.name.to_ascii_lowercase()));
    let dll = file(&|n| n == "patchw32.dll").ok_or("patchw32.dll not in the patch")?;
    let rtp = file(&|n| n.ends_with(".rtp")).ok_or("no .rtp file in the patch")?;
    let (dll_path, rtp_path) = (out.join("~patchw32.dll"), out.join(&rtp.name));
    write(&dll_path, &unpack(dll)?)?;
    write(&rtp_path, &unpack(rtp)?)?;
    let run = std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .arg(crate::rtpatch::CHILD_ARG)
        .arg(&dll_path)
        .arg(&rtp.name)
        .arg(out)
        .output();
    let _ = std::fs::remove_file(&dll_path);
    let _ = std::fs::remove_file(&rtp_path);
    clear_read_only(out);
    let run = run.map_err(|e| format!("RTPatch: {e}"))?;
    let text = String::from_utf8_lossy(&run.stdout).into_owned();
    if !text.contains("Patch File Processing Complete") || text.contains("error ept") {
        return Err(format!("RTPatch failed:\n{text}{}", String::from_utf8_lossy(&run.stderr)));
    }
    Ok(text)
}

/// Install the add-on (Insel der Kreaturen / Creature Isle) into the main game's folder `out`:
/// the files of its CD image `disc` go to `CreatureIsle` below it (its setup's own folder; none
/// of the main game's files are touched), then the files of the unofficial patch 1.24
/// (`BWCIFanPatchInstaller.exe`) over them: its CreatureIsle.exe has no SafeDisc. The patches
/// 1.20 and 1.42 are the main game's only.
pub fn install_isle(disc: &Path, patch: &Path, out: &Path, progress: &mut impl FnMut(&Path)) -> Result<Report, String> {
    // looked at first: a wrong file must not leave half an installation
    let bytes = std::fs::read(patch).map_err(|e| format!("{}: {e}", patch.display()))?;
    let files = crate::nsis::files(&bytes).map_err(|e| format!("{}: {e}", patch.display()))?;
    if !files.iter().any(|(n, _)| n.eq_ignore_ascii_case(ISLE_EXE)) {
        return Err(format!("{}: not the Creature Isle patch 1.24 (no {ISLE_EXE} in it)", patch.display()));
    }
    if !groups(disc)?.iter().any(|d| d.to_ascii_lowercase().starts_with("<targetdir>\\creatureisle")) {
        return Err(format!("{}: not the Creature Isle CD", disc.display()));
    }
    let mut report = unpack(disc, out, &mut *progress)?;
    report.add(cd_audio(disc, &out.join(ISLE_DIR), progress)?);
    report.add(patch_nsis(patch, &out.join(ISLE_DIR), progress)?);
    // the setup's script makes this empty folder: the add-on keeps its creatures there, and
    // crashes when it cannot write them
    let minds = out.join(ISLE_DIR).join("Scripts").join("CreatureMind");
    std::fs::create_dir_all(&minds).map_err(|e| format!("{}: {e}", minds.display()))?;
    Ok(report)
}

/// The folders the file groups of a CD image's setup go to.
fn groups(disc: &Path) -> Result<Vec<String>, String> {
    let mut iso = Iso::open(disc).ok_or_else(|| format!("{}: no CD image", disc.display()))?;
    let root = iso.root();
    let (_, e) = iso.find(&root, "DATA1.HDR", 2).ok_or("DATA1.HDR not on the disc")?;
    let header = iso.read_range(&e, 0, e.size as u64).map_err(|err| format!("DATA1.HDR: {err}"))?;
    Ok(Header::parse(&header)?.groups.into_iter().map(|g| g.dest).collect())
}

/// Make every file below `dir` writable (RTPatch leaves the patched ones read-only).
fn clear_read_only(dir: &Path) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    for e in list.flatten() {
        let p = e.path();
        if p.is_dir() {
            clear_read_only(&p);
        } else if let Ok(md) = p.metadata() {
            let mut perm = md.permissions();
            if perm.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                let _ = std::fs::set_permissions(&p, perm);
            }
        }
    }
}

/// Put the files of the Nullsoft installer `exe` (the unofficial patch 1.42) over `out`,
/// without running it (`nsis`).
pub fn patch_nsis(exe: &Path, out: &Path, progress: &mut impl FnMut(&Path)) -> Result<Report, String> {
    let bytes = std::fs::read(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    let mut report = Report::default();
    for (name, data) in crate::nsis::files(&bytes).map_err(|e| format!("{}: {e}", exe.display()))? {
        let dst = name.split('\\').fold(out.to_path_buf(), |p, part| p.join(part));
        write(&dst, &data)?;
        progress(&dst);
        report.files += 1;
        report.bytes += data.len() as u64;
    }
    Ok(report)
}

/// Copy the folder `from` with everything in it over `out`.
pub fn overlay(from: &Path, out: &Path, progress: &mut impl FnMut(&Path)) -> Result<Report, String> {
    let mut report = Report::default();
    let list = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for e in list {
        let e = e.map_err(|e| e.to_string())?;
        let (src, dst) = (e.path(), out.join(e.file_name()));
        if src.is_dir() {
            let r = overlay(&src, &dst, progress)?;
            report.files += r.files;
            report.bytes += r.bytes;
        } else {
            let data = std::fs::read(&src).map_err(|e| format!("{}: {e}", src.display()))?;
            write(&dst, &data)?;
            progress(&dst);
            report.files += 1;
            report.bytes += data.len() as u64;
        }
    }
    Ok(report)
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
}
