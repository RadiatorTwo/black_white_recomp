//! The game's files with a buffer (`platform/file.rs`) against plain ones.

use black_white_recomp::platform::file::{GuestFile, flush_all, opened};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("bw_file_{}_{name}", std::process::id()))
}

fn plain(p: &Path) -> File {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(p).unwrap()
}

fn guest(p: &Path, write: bool) -> Arc<Mutex<GuestFile>> {
    let f = OpenOptions::new().read(true).write(write).open(p).unwrap();
    opened(f, p, write, "test", false)
}

#[test]
fn same_as_a_plain_file() {
    let (a, b) = (temp("a"), temp("b"));
    for p in [&a, &b] {
        std::fs::write(p, (0..200_000u32).map(|k| (k * 7 >> 3) as u8).collect::<Vec<_>>()).unwrap();
    }
    let (mut x, y) = (plain(&a), guest(&b, true));
    let mut y = y.lock().unwrap();
    let mut s = 12345u64;
    let mut rnd = |n: u64| {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (s >> 33) % n
    };
    for step in 0..60_000 {
        let n = if rnd(200) == 0 { rnd(150_000) } else { rnd(12) } as usize;
        // long runs of one kind, as the game's
        match if step % 100 < 90 { step / 100 % 2 } else { rnd(8) } {
            0 | 2 => {
                let (mut p, mut q) = (vec![0; n], vec![0; n]);
                let full = |f: &mut dyn Read, v: &mut [u8]| {
                    let mut got = 0;
                    while got < v.len() {
                        match f.read(&mut v[got..]).unwrap() {
                            0 => break,
                            k => got += k,
                        }
                    }
                    got
                };
                assert_eq!(full(&mut x, &mut p), full(&mut *y, &mut q), "step {step}");
                assert!(p == q, "step {step}");
            }
            1 | 3 => {
                let v: Vec<u8> = (0..n).map(|k| (k + step as usize) as u8).collect();
                x.write_all(&v).unwrap();
                y.write_all(&v).unwrap();
            }
            4 => {
                let to = SeekFrom::Start(rnd(250_000));
                assert_eq!(x.seek(to).unwrap(), y.seek(to).unwrap());
            }
            5 => {
                let to = SeekFrom::Current(rnd(2000) as i64 - 1000);
                assert_eq!(x.seek(to).ok(), y.seek(to).ok(), "step {step}");
            }
            6 => {
                let to = SeekFrom::End(-(rnd(3000) as i64));
                assert_eq!(x.seek(to).ok(), y.seek(to).ok(), "step {step}");
            }
            _ => {
                assert_eq!(x.metadata().unwrap().len(), y.metadata().unwrap().len());
                if rnd(20) == 0 {
                    let n = rnd(250_000);
                    x.set_len(n).unwrap();
                    y.set_len(n).unwrap();
                }
            }
        }
        assert_eq!(x.stream_position().unwrap(), y.stream_position().unwrap(), "step {step}");
    }
    y.flush().unwrap();
    assert!(std::fs::read(&a).unwrap() == std::fs::read(&b).unwrap());
    drop((x, y));
    let _ = (std::fs::remove_file(a), std::fs::remove_file(b));
}

#[test]
fn others_see_what_was_written() {
    let p = temp("c");
    std::fs::write(&p, b"").unwrap();
    let w = guest(&p, true);
    w.lock().unwrap().write_all(b"one").unwrap();
    // held back, then written before a look by name
    assert_eq!(std::fs::read(&p).unwrap(), b"");
    flush_all();
    assert_eq!(std::fs::read(&p).unwrap(), b"one");
    // a second handle: neither holds anything back
    w.lock().unwrap().write_all(b" two").unwrap();
    let r = guest(&p, false);
    let mut s = String::new();
    r.lock().unwrap().read_to_string(&mut s).unwrap();
    assert_eq!(s, "one two");
    w.lock().unwrap().write_all(b" three").unwrap();
    r.lock().unwrap().read_to_string(&mut s).unwrap();
    assert_eq!(s, "one two three");
    // a file opened for reading takes no writes
    assert!(r.lock().unwrap().write(b"x").is_err());
    drop((w, r));
    // closed: everything is there
    let w = guest(&p, true);
    w.lock().unwrap().write_all(b"ONE").unwrap();
    drop(w);
    assert_eq!(std::fs::read(&p).unwrap(), b"ONE two three");
    let _ = std::fs::remove_file(p);
}
