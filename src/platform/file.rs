//! The files the game has open. It reads and writes them in tiny pieces (InfoScript2.txt: 884,380
//! reads of two bytes, a saved game: 98,014 writes of five), each a call into Windows of its own:
//! a buffer a file takes them together. Nobody can tell: what is still to be written goes out
//! before anything looks at files by name (`host_path` calls `flush_all`) and before the program
//! ends (`flush_at_exit`), and a file open twice, once of it for writing, has no buffer.

use super::log;
use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, TryLockError, Weak};
use std::time::{Duration, Instant};

/// The buffer's size, and how much is read after a jump (the next read may jump again).
const SIZE: usize = 0x10000;
const FIRST: usize = 0x1000;

pub struct GuestFile {
    f: File,
    writable: bool,
    /// the game's position in the file (the system's own is set before each access)
    pos: u64,
    /// the file's bytes from `at` on: read ahead, or (`dirty`) still to be written
    buf: Vec<u8>,
    at: u64,
    dirty: bool,
    /// open more than once and written to: no buffer
    shared: bool,
    /// `BW_TRACE_FILES`: what was done to the file, logged when it is closed
    stats: Option<Box<Stats>>,
}

struct Stats {
    name: String,
    opened: Instant,
    /// the game's calls and bytes
    reads: (u32, u64),
    writes: (u32, u64),
    /// the system's calls and their time
    system: (u32, Duration),
}

/// Files with something still to be written.
static DIRTY: AtomicUsize = AtomicUsize::new(0);

struct Open {
    path: PathBuf,
    writable: bool,
    file: Weak<Mutex<GuestFile>>,
}

static OPEN: Mutex<Vec<Open>> = Mutex::new(Vec::new());

/// The file `f`, just opened at `path` (`name` to the game).
pub fn opened(f: File, path: &Path, writable: bool, name: &str, traced: bool) -> Arc<Mutex<GuestFile>> {
    let path = path.canonicalize().unwrap_or_else(|_| path.into());
    let stats = traced.then(|| {
        Box::new(Stats { name: name.into(), opened: Instant::now(), reads: (0, 0), writes: (0, 0), system: (0, Duration::ZERO) })
    });
    let file = Arc::new(Mutex::new(GuestFile { f, writable, pos: 0, buf: Vec::new(), at: 0, dirty: false, shared: false, stats }));
    let mut open = OPEN.lock().unwrap();
    open.retain(|o| o.file.strong_count() > 0);
    let same: Vec<_> = open.iter().filter(|o| o.path == path).collect();
    if same.iter().any(|o| o.writable) || writable && !same.is_empty() {
        for o in same.iter().filter_map(|o| o.file.upgrade()).chain([file.clone()]) {
            o.lock().unwrap().share();
        }
    }
    open.push(Open { path, writable, file: Arc::downgrade(&file) });
    file
}

/// Write what the files' buffers still hold. Not with a file locked.
pub fn flush_all() {
    if DIRTY.load(Ordering::Relaxed) == 0 {
        return;
    }
    let files: Vec<_> = OPEN.lock().unwrap().iter().filter_map(|o| o.file.upgrade()).collect();
    for f in files {
        f.lock().unwrap().flush_logged();
    }
}

/// The same when the program ends, perhaps in the middle of something: a locked file is left out.
pub fn flush_at_exit() {
    let files: Vec<_> = match OPEN.try_lock() {
        Ok(open) => open.iter().filter_map(|o| o.file.upgrade()).collect(),
        Err(_) => return,
    };
    for f in files {
        match f.try_lock() {
            Ok(mut f) => f.flush_logged(),
            Err(TryLockError::Poisoned(e)) => e.into_inner().flush_logged(),
            Err(TryLockError::WouldBlock) => {}
        }
    }
}

impl GuestFile {
    /// Its length and times, with everything written.
    pub fn metadata(&mut self) -> io::Result<Metadata> {
        self.flush()?;
        self.f.metadata()
    }

    pub fn set_len(&mut self, n: u64) -> io::Result<()> {
        self.flush()?;
        self.buf.clear();
        self.f.set_len(n)
    }

    fn share(&mut self) {
        self.flush_logged();
        self.buf.clear();
        self.shared = true;
    }

    fn flush_logged(&mut self) {
        let n = self.buf.len();
        if let Err(e) = self.flush() {
            log!("cannot write the last {n} bytes of a file: {e}");
        }
    }

    /// One access of the system's at `at`.
    fn system<T>(&mut self, at: u64, what: impl FnOnce(&mut File, &mut Vec<u8>) -> io::Result<T>) -> io::Result<T> {
        let t0 = self.stats.is_some().then(Instant::now);
        self.f.seek(SeekFrom::Start(at))?;
        let r = what(&mut self.f, &mut self.buf);
        if let (Some(s), Some(t0)) = (&mut self.stats, t0) {
            s.system = (s.system.0 + 1, s.system.1 + t0.elapsed());
        }
        r
    }

    /// The buffered bytes from the position on.
    fn ahead(&self) -> &[u8] {
        let k = self.pos.checked_sub(self.at).map_or(usize::MAX, |k| k as usize);
        self.buf.get(k..).unwrap_or(&[])
    }

    fn read_some(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.flush()?;
        if out.is_empty() {
            return Ok(0);
        }
        if self.ahead().is_empty() {
            let at = self.pos;
            if self.shared || out.len() >= SIZE {
                let n = self.system(at, |f, _| f.read(out))?;
                self.pos += n as u64;
                return Ok(n);
            }
            let on = !self.buf.is_empty() && at == self.at + self.buf.len() as u64;
            let want = if on { SIZE } else { FIRST.max(out.len()) };
            self.buf.resize(want, 0);
            let got = self.system(at, |f, buf| f.read(buf));
            self.buf.truncate(*got.as_ref().unwrap_or(&0));
            self.at = at;
            got?;
        }
        let have = self.ahead();
        let n = have.len().min(out.len());
        out[..n].copy_from_slice(&have[..n]);
        self.pos += n as u64;
        Ok(n)
    }

    fn write_some(&mut self, data: &[u8]) -> io::Result<usize> {
        if !self.writable {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if !self.dirty {
            self.buf.clear();
        } else if self.pos != self.at + self.buf.len() as u64 || self.buf.len() + data.len() > SIZE {
            self.flush()?;
        }
        if self.shared || data.len() >= SIZE {
            let n = self.system(self.pos, |f, _| f.write(data))?;
            self.pos += n as u64;
            return Ok(n);
        }
        if !data.is_empty() {
            if !self.dirty {
                self.at = self.pos;
                self.dirty = true;
                DIRTY.fetch_add(1, Ordering::Relaxed);
            }
            self.buf.extend_from_slice(data);
            self.pos += data.len() as u64;
        }
        Ok(data.len())
    }
}

impl Read for GuestFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let r = self.read_some(out);
        if let (Some(s), Ok(n)) = (&mut self.stats, &r) {
            s.reads = (s.reads.0 + 1, s.reads.1 + *n as u64);
        }
        r
    }
}

impl Write for GuestFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let r = self.write_some(data);
        if let (Some(s), Ok(n)) = (&mut self.stats, &r) {
            s.writes = (s.writes.0 + 1, s.writes.1 + *n as u64);
        }
        r
    }

    /// What the buffer holds goes to the system. If that fails it is lost, as a failed write is.
    fn flush(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        self.dirty = false;
        DIRTY.fetch_sub(1, Ordering::Relaxed);
        let r = self.system(self.at, |f, buf| f.write_all(buf));
        self.buf.clear();
        r
    }
}

impl Seek for GuestFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.metadata()?.len().checked_add_signed(d),
        };
        self.pos = to.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

impl Drop for GuestFile {
    fn drop(&mut self) {
        self.flush_logged();
        if let Some(s) = &self.stats {
            let ms = |d: Duration| d.as_secs_f64() * 1e3;
            log!(
                "closed {} at {} ms after {:.1} ms: {} reads ({} bytes), {} writes ({} bytes), {} by the system ({:.1} ms)",
                s.name,
                super::kernel32::ms_since_start(),
                ms(s.opened.elapsed()),
                s.reads.0,
                s.reads.1,
                s.writes.0,
                s.writes.1,
                s.system.0,
                ms(s.system.1)
            );
        }
    }
}
