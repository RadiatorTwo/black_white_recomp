//! The game's display settings, as its F10 menu keeps them (`platform::display`): DWORD values
//! of the game's key in `registry.txt` in the game folder. Read and written straight in the
//! file each time, so nothing the game wrote meanwhile is lost; the other lines stay as they are.

use black_white_recomp::platform::advapi32::BW_KEY;
use std::path::Path;

const FILE: &str = "registry.txt";

/// A DWORD value of the game's key, None when it is not there.
pub fn get(dir: &Path, name: &str) -> Option<u32> {
    let text = std::fs::read_to_string(dir.join(FILE)).ok()?;
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if let Some(k) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = k.eq_ignore_ascii_case(BW_KEY);
        } else if inside
            && let Some((n, v)) = line.split_once('=')
            && n.trim().eq_ignore_ascii_case(name)
        {
            return u32::from_str_radix(v.trim().strip_prefix("dword:")?, 16).ok();
        }
    }
    None
}

/// Set a DWORD value of the game's key (the key and the file made if missing).
pub fn set(dir: &Path, name: &str, value: u32) -> std::io::Result<()> {
    let path = dir.join(FILE);
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let new = format!("{name} = dword:{value:08x}");
    let mut out: Vec<String> = Vec::new();
    let (mut inside, mut seen_key, mut done) = (false, false, false);
    for line in text.lines() {
        let t = line.trim();
        if let Some(k) = t.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            if inside && !done {
                out.push(new.clone());
                done = true;
            }
            inside = k.eq_ignore_ascii_case(BW_KEY);
            seen_key |= inside;
        } else if inside && t.split_once('=').is_some_and(|(n, _)| n.trim().eq_ignore_ascii_case(name)) {
            if !done {
                out.push(new.clone());
                done = true;
            }
            continue;
        }
        out.push(line.to_string());
    }
    if !done {
        if !seen_key {
            out.push(format!("[{BW_KEY}]"));
        }
        out.push(new);
    }
    let mut s = out.join("\n");
    s.push('\n');
    std::fs::write(path, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_set_in_the_game_key() {
        let dir = std::env::temp_dir().join(format!("bw-launcher-reg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(get(&dir, "Fullscreen"), None);
        set(&dir, "Fullscreen", 1).unwrap();
        assert_eq!(get(&dir, "Fullscreen"), Some(1));
        // another key before it and a value after stay; the value is replaced in place
        let other = "[HKEY_CURRENT_USER\\Software\\X]\nFullscreen = dword:00000005\n";
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        std::fs::write(dir.join(FILE), format!("{other}{text}Other = sz:a\n")).unwrap();
        set(&dir, "Fullscreen", 0).unwrap();
        set(&dir, "RenderSize", 1920 << 16 | 1080).unwrap();
        assert_eq!(get(&dir, "Fullscreen"), Some(0));
        assert_eq!(get(&dir, "RenderSize"), Some(1920 << 16 | 1080));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.starts_with(other));
        assert!(text.contains("Other = sz:a"));
        assert_eq!(text.matches("Fullscreen").count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
