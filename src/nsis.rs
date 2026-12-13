//! Nullsoft installers (NSIS 3, ANSI, zlib), as the unofficial patch 1.42 comes
//! (`black_white_patch_v1_42.exe`, NSIS 3.04): the files it puts into the install folder,
//! read from its script instead of running it.
//!
//! Layout: the EXE stub, then at a multiple of 512 the first header (`flags`, 0xdeadbeef,
//! `NullsoftInst`, header size, data size), then the header as `[u32 length | 0x80000000 when
//! compressed][raw deflate]`, then the data blocks, each in that same form; a file's data is
//! named by its offset after the header. The header starts with `flags` and 8 blocks
//! `(offset, count)`: pages, sections, entries, strings, ... Entries are 7 u32: an opcode and
//! 6 parameters. Strings are ANSI, with `1` (language string), `2` (shell folder), `3`
//! (variable) followed by 2 bytes of 7 bits each, and `4` escaping the next byte.

const SIG: &[u8] = b"\xef\xbe\xad\xdeNullsoftInst";
const BLOCK_ENTRIES: usize = 2;
const BLOCK_STRINGS: usize = 3;
const BLOCK_LANGTABLES: usize = 4;
const EW_CREATEDIR: u32 = 11;
const EW_EXTRACTFILE: u32 = 20;
/// `$TEMP` and `$PLUGINSDIR`: the installer's own files (plug-ins, bitmaps) go there.
const VAR_TEMP: u16 = 25;
const VAR_PLUGINSDIR: u16 = 26;

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

/// A string part: text, or a variable / shell folder / language string by number.
#[derive(Debug, PartialEq)]
enum Part {
    Text(String),
    Var(u16),
    Other,
}

fn string(strings: &[u8], at: usize) -> Option<Vec<Part>> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut i = at;
    loop {
        match *strings.get(i)? {
            0 => break,
            c @ 1..=3 => {
                let (a, b) = (*strings.get(i + 1)?, *strings.get(i + 2)?);
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                parts.push(if c == 3 { Part::Var(a as u16 & 0x7f | (b as u16 & 0x7f) << 7) } else { Part::Other });
                i += 3;
            }
            4 => {
                text.push(*strings.get(i + 1)? as char);
                i += 2;
            }
            c => {
                text.push(c as char);
                i += 1;
            }
        }
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    Some(parts)
}

/// `[u32 length | 0x80000000 when compressed][data]` at `at`.
fn block(d: &[u8], at: usize) -> Result<Vec<u8>, String> {
    let n = u32_at(d, at).ok_or("cut installer")?;
    let raw = d.get(at + 4..at + 4 + (n & 0x7fff_ffff) as usize).ok_or("cut installer")?;
    if n & 0x8000_0000 == 0 {
        return Ok(raw.to_vec());
    }
    miniz_oxide::inflate::decompress_to_vec(raw).map_err(|e| format!("inflate: {e:?} (only zlib installers are supported)"))
}

/// The files the installer `exe` puts below its install folder: (path relative to it with `\`,
/// contents), in script order, a later file of the same path replacing an earlier one.
pub fn files(exe: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let first = (0..exe.len().saturating_sub(28))
        .step_by(512)
        .find(|&o| exe.get(o + 4..o + 20) == Some(SIG))
        .ok_or("no Nullsoft installer found")?;
    if u32_at(exe, first + 28).is_none_or(|n| n & 0x8000_0000 == 0) {
        return Err("solid or uncompressed Nullsoft installers are not supported".into());
    }
    let header = block(exe, first + 28)?;
    let data = first + 28 + 4 + (u32_at(exe, first + 28).unwrap() & 0x7fff_ffff) as usize;
    let blk = |k: usize| -> Result<(usize, usize), String> {
        Ok((u32_at(&header, 4 + 8 * k).ok_or("cut header")? as usize, u32_at(&header, 8 + 8 * k).ok_or("cut header")? as usize))
    };
    let (entries, count) = blk(BLOCK_ENTRIES)?;
    let strings = header.get(blk(BLOCK_STRINGS)?.0..blk(BLOCK_LANGTABLES)?.0).ok_or("cut header")?;
    let s = |at: u32| string(strings, at as usize).ok_or_else(|| format!("bad string {at}"));

    // SetOutPath (CreateDirectory with its second parameter 1) sets the folder for the files
    // after it; one below $TEMP or $PLUGINSDIR is the installer's own.
    let mut dir: Option<String> = None;
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    for k in 0..count {
        let e: Vec<u32> = (0..7).map(|i| u32_at(&header, entries + 28 * k + 4 * i)).collect::<Option<_>>().ok_or("cut header")?;
        match e[0] {
            EW_CREATEDIR if e[2] == 1 => {
                dir = match s(e[1])?.as_slice() {
                    [Part::Var(v)] if *v != VAR_TEMP && *v != VAR_PLUGINSDIR => Some(String::new()),
                    [Part::Var(v), Part::Text(t)] if *v != VAR_TEMP && *v != VAR_PLUGINSDIR => Some(t.trim_start_matches('\\').to_string()),
                    _ => None,
                }
            }
            EW_EXTRACTFILE => {
                let name = s(e[2])?;
                let (Some(dir), [Part::Text(name)]) = (&dir, name.as_slice()) else { continue };
                let path = if dir.is_empty() { name.clone() } else { format!("{dir}\\{name}") };
                let bytes = block(exe, data + e[3] as usize).map_err(|err| format!("{path}: {err}"))?;
                out.retain(|(p, _)| !p.eq_ignore_ascii_case(&path));
                out.push((path, bytes));
            }
            _ => {}
        }
    }
    if out.is_empty() {
        return Err("the installer puts no files into its install folder".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings() {
        let t = b"\0\x03\x9f\x80\\Data\0a\x04\x03b\0";
        assert_eq!(string(t, 1), Some(vec![Part::Var(31), Part::Text("\\Data".into())]));
        assert_eq!(string(t, 10), Some(vec![Part::Text("a\x03b".into())]));
    }
}
