//! The launcher's settings file and the backups of the game's saves (after recomp_kit's
//! launcher). Backups go into a folder next to the launcher; a restore backs up what it
//! replaces first, so it can be undone.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The launcher's settings, next to it.
pub const SETTINGS_FILE: &str = "launcher.cfg";
/// The backups' folder, next to the launcher.
pub const BACKUP_DIR: &str = "backups";
/// What a backup holds of the game folder: the registry (the game's settings) and the
/// players' profiles with their saved games and pictures and their creatures' minds, the
/// add-on's too.
pub const SAVES: [&str; 5] =
    ["registry.txt", "Profiles", "Scripts/CreatureMind", "CreatureIsle/Profiles", "CreatureIsle/Scripts/CreatureMind"];

/// The files the player chose: the CD image and the two patches, the add-on's image and patch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub image: String,
    pub patch120: String,
    pub patch142: String,
    pub isle_image: String,
    pub patch124: String,
}

impl Settings {
    /// Unknown lines are left out.
    pub fn parse(s: &str) -> Settings {
        let mut r = Settings::default();
        for line in s.lines() {
            let Some((key, v)) = line.split_once('=') else { continue };
            let v = v.trim_end_matches('\r').to_string();
            match key {
                "image" => r.image = v,
                "patch120" => r.patch120 = v,
                "patch142" => r.patch142 = v,
                "isle_image" => r.isle_image = v,
                "patch124" => r.patch124 = v,
                _ => {}
            }
        }
        r
    }

    pub fn to_text(&self) -> String {
        // a value cannot hold a line break
        let clean = |s: &str| s.replace(['\r', '\n'], " ");
        format!(
            "image={}\npatch120={}\npatch142={}\nisle_image={}\npatch124={}\n",
            clean(&self.image),
            clean(&self.patch120),
            clean(&self.patch142),
            clean(&self.isle_image),
            clean(&self.patch124)
        )
    }

    /// The settings in `dir` (the defaults when there are none).
    pub fn load(dir: &Path) -> Settings {
        std::fs::read_to_string(dir.join(SETTINGS_FILE)).map(|s| Settings::parse(&s)).unwrap_or_default()
    }

    /// Written through a temporary file: whole or unchanged.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let tmp = dir.join(format!("{SETTINGS_FILE}.tmp"));
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, dir.join(SETTINGS_FILE)).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

fn err(kind: std::io::ErrorKind, text: &str) -> std::io::Error {
    std::io::Error::new(kind, text)
}

/// Copy the file or folder `from` to `to`; a file through a temporary one, so it is whole or
/// unchanged.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy(&e.path(), &to.join(e.file_name()))?;
        }
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = to.with_extension("launcher-tmp");
    std::fs::copy(from, &tmp)?;
    std::fs::rename(&tmp, to).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A backup's name as `backup` makes it: nothing that could leave the backups' folder.
pub fn valid_name(name: &str) -> bool {
    name.strip_prefix("backup-")
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '-'))
}

/// Copy `entries` (files or folders) of the game folder `game` into a new folder of `root`
/// (`backup-<seconds>`). Fails with `UnexpectedEof` when there is none of them.
pub fn backup(game: &Path, root: &Path, entries: &[&str]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut dir = None;
    for n in 0..1000u32 {
        let p = root.join(if n == 0 { format!("backup-{secs}") } else { format!("backup-{secs}-{n}") });
        match std::fs::create_dir(&p) {
            Ok(()) => {
                dir = Some(p);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let dir = dir.ok_or_else(|| err(std::io::ErrorKind::Other, "cannot make a backup folder"))?;
    let copied = || -> std::io::Result<usize> {
        let mut n = 0;
        for name in entries {
            let from = game.join(name);
            if from.exists() {
                copy(&from, &dir.join(name))?;
                n += 1;
            }
        }
        Ok(n)
    };
    match copied() {
        Ok(0) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(err(std::io::ErrorKind::UnexpectedEof, "there are no saves or settings to back up"))
        }
        Ok(_) => Ok(dir),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

/// The backups in `root`, newest first.
pub fn list(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .collect();
    let key = |name: &str| {
        let mut parts = name.trim_start_matches("backup-").split('-');
        let secs = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let seq = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        (secs, seq)
    };
    names.sort_by_key(|n| std::cmp::Reverse(key(n)));
    names
}

/// Put backup `name`'s entries back into `game`, after backing up the ones there. Returns how
/// many were restored.
pub fn restore(root: &Path, name: &str, game: &Path, entries: &[&str]) -> std::io::Result<usize> {
    if !valid_name(name) {
        return Err(err(std::io::ErrorKind::InvalidInput, "not a backup's name"));
    }
    let from = root.join(name);
    if !entries.iter().any(|f| from.join(f).exists()) {
        return Err(err(std::io::ErrorKind::NotFound, "the backup holds no files"));
    }
    if !game.is_dir() {
        return Err(err(std::io::ErrorKind::NotFound, "the game is not installed"));
    }
    match backup(game, root, entries) {
        Err(e) if e.kind() != std::io::ErrorKind::UnexpectedEof => return Err(e),
        _ => {}
    }
    let mut restored = 0;
    for f in entries {
        let src = from.join(f);
        if src.exists() {
            copy(&src, &game.join(f))?;
            restored += 1;
        }
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("bw-launcher-{tag}-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn settings_survive_a_save_and_load() {
        let dir = temp("settings");
        assert_eq!(Settings::load(&dir), Settings::default());
        let s = Settings {
            image: r"C:\Games\Black & White (Germany).cue".into(),
            patch120: "a.exe".into(),
            patch142: r"C:\Patch1.42".into(),
            isle_image: "isle.cue".into(),
            patch124: "b.exe".into(),
        };
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        let s = Settings { image: "a\npatch120=b".into(), ..Default::default() };
        assert_eq!(Settings::parse(&s.to_text()).patch120, "");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn profiles_are_backed_up_and_restored_with_their_folders() {
        let root = temp("saves");
        let (game, backups) = (root.join("game"), root.join("backups"));
        let save = game.join("Profiles").join("_A").join("Saved Games").join("20");
        std::fs::create_dir_all(&save).unwrap();
        std::fs::write(save.join("20.sav"), "old").unwrap();
        std::fs::write(game.join("registry.txt"), "reg").unwrap();
        let mind = game.join("CreatureIsle").join("Scripts").join("CreatureMind");
        std::fs::create_dir_all(&mind).unwrap();
        std::fs::write(mind.join("C1.erc"), "mind").unwrap();
        let first = backup(&game, &backups, &SAVES).unwrap();
        std::fs::write(save.join("20.sav"), "new").unwrap();
        let name = first.file_name().unwrap().to_str().unwrap().to_string();
        std::fs::remove_file(mind.join("C1.erc")).unwrap();
        assert_eq!(restore(&backups, &name, &game, &SAVES).unwrap(), 3);
        assert_eq!(std::fs::read_to_string(mind.join("C1.erc")).unwrap(), "mind");
        assert_eq!(std::fs::read_to_string(save.join("20.sav")).unwrap(), "old");
        let all = list(&backups);
        assert_eq!(all.len(), 2);
        let kept = all.iter().find(|n| **n != name).unwrap();
        let kept = backups.join(kept).join("Profiles/_A/Saved Games/20/20.sav");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "new");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nothing_to_back_up_and_bad_names_are_refused() {
        let root = temp("refuse");
        let game = root.join("game");
        std::fs::create_dir_all(&game).unwrap();
        assert!(backup(&game, &root.join("backups"), &SAVES).is_err());
        assert!(list(&root.join("backups")).is_empty());
        for bad in ["", "backup-", "../backup-1", "backup-1/..", "backup-x", "other"] {
            assert!(!valid_name(bad), "{bad:?}");
            assert!(restore(&root, bad, &game, &SAVES).is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
