//! Critical sections, in the game's own CRITICAL_SECTION as Windows keeps them. The C runtime
//! takes one for every byte it reads or writes (3.25 million a script file of a saved game), so
//! a free one costs no lock of ours and no change of thread: only the thread with the turn runs
//! guest code or gets here, that is all the protection its fields need.

use super::{Import, arg, lock, mem, turn_give, turn_take};
use super::kernel32::{thread_id, threads_so_far};
use crate::rt::Cpu;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

// fields: times entered, owner (thread id), and (Windows: its semaphore) the thread it is kept for
const COUNT: u32 = 8;
const OWNER: u32 = 12;
const KEPT: u32 = 16;

/// Threads waiting for any critical section; only changed with the turn.
static WAITING: AtomicU32 = AtomicU32::new(0);
/// Counts the times one was left while a thread waited.
static LEFT: Mutex<u64> = Mutex::new(0);
static FREED: Condvar = Condvar::new();

/// The thread in a field; what is no thread's id (never initialised) is nobody.
fn thread_at(p: u32) -> u32 {
    let t = mem().rd32(p);
    if t <= threads_so_far() { t } else { 0 }
}

pub fn enter(p: u32) {
    turn_take();
    let (m, me) = (mem(), thread_id());
    let mut lost = false;
    loop {
        let (owner, kept) = (thread_at(p + OWNER), thread_at(p + KEPT));
        if owner == me {
            m.wr32(p + COUNT, m.rd32(p + COUNT) + 1);
            return;
        }
        if owner == 0 && (kept == 0 || kept == me) {
            m.wr32(p + COUNT, 1);
            m.wr32(p + OWNER, me);
            if kept == me {
                m.wr32(p + KEPT, 0);
            }
            return;
        }
        // Another thread was faster after it had been left: the next time it is this one's, or a
        // thread that leaves it only to enter it again would keep it for good.
        if lost && kept == 0 {
            m.wr32(p + KEPT, me);
        }
        WAITING.fetch_add(1, Ordering::Relaxed);
        let before = *lock(&LEFT);
        turn_give();
        let mut left = lock(&LEFT);
        while *left == before {
            left = FREED.wait(left).unwrap_or_else(|e| e.into_inner());
        }
        drop(left);
        turn_take();
        WAITING.fetch_sub(1, Ordering::Relaxed);
        lost = true;
    }
}

pub fn leave(p: u32) {
    turn_take();
    let m = mem();
    let n = m.rd32(p + COUNT).saturating_sub(1);
    m.wr32(p + COUNT, n);
    if n == 0 {
        m.wr32(p + OWNER, 0);
        if WAITING.load(Ordering::Relaxed) != 0 {
            *lock(&LEFT) += 1;
            FREED.notify_all();
        }
    }
}

/// InitializeCriticalSection and DeleteCriticalSection.
fn clear(c: &mut Cpu) -> u32 {
    mem().slice(arg(c, 0), 24).fill(0);
    0
}

pub const IMPORTS: &[Import] = &[
    ("InitializeCriticalSection", 1, clear),
    ("DeleteCriticalSection", 1, clear),
    ("EnterCriticalSection", 1, |c| {
        enter(arg(c, 0));
        0
    }),
    ("LeaveCriticalSection", 1, |c| {
        leave(arg(c, 0));
        0
    }),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Threads that give up the turn inside and outside: never two at once, none left waiting.
    #[test]
    fn one_at_a_time() {
        crate::platform::reserve_memory();
        let (p, sum) = (0x2000_0000, 0x2000_0100);
        mem().map(p, p + 0x1000);
        mem().slice(p, 0x200).fill(0);
        let threads: Vec<_> = (0..4)
            .map(|k| {
                std::thread::spawn(move || {
                    turn_take();
                    for n in 0..5000 {
                        enter(p);
                        enter(p);
                        let v = mem().rd32(sum);
                        if (n + k) % 3 == 0 {
                            turn_give();
                            turn_take();
                        }
                        leave(p);
                        mem().wr32(sum, v + 1);
                        leave(p);
                        if n % 7 == 0 {
                            turn_give();
                            turn_take();
                        }
                    }
                    turn_give();
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(mem().rd32(sum), 20_000);
        assert_eq!((mem().rd32(p + COUNT), mem().rd32(p + OWNER), mem().rd32(p + KEPT)), (0, 0, 0));
        assert_eq!(WAITING.load(Ordering::Relaxed), 0);
    }
}
