//! Logger: `%AppData%\Pilox\pilox.log`, rotated to `pilox.1.log` at 1 MB (2 MB total cap).
//!
//! Producers format into a stack buffer and push into a fixed 256-entry lock-free ring (no
//! allocation, no lock, no file IO on the calling thread). A dedicated flusher thread, parked on
//! an event, drains the ring to disk. The tick never logs.

use std::fmt::{self, Write as _};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU8, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::platform::{Event, Wait};

/// Hard cap on queued lines; lines pushed while full are counted and dropped.
const RING: usize = 256;
/// Maximum bytes per line, newline included; longer lines are truncated.
const LINE: usize = 240;
const ROTATE_AT: u64 = 1024 * 1024;

struct Slot {
    seq: AtomicUsize,
    len: AtomicU16,
    bytes: [AtomicU8; LINE],
}

impl Slot {
    const fn new(seq: usize) -> Self {
        Self {
            seq: AtomicUsize::new(seq),
            len: AtomicU16::new(0),
            bytes: [const { AtomicU8::new(0) }; LINE],
        }
    }
}

/// Bounded MPSC queue (Vyukov). Each slot's `seq` says whether it is free for the producer at
/// position `pos` (seq == pos) or full for the consumer (seq == pos + 1).
struct Ring {
    slots: [Slot; RING],
    head: AtomicUsize,
    tail: AtomicUsize,
    dropped: AtomicUsize,
}

const fn make_slots() -> [Slot; RING] {
    let mut slots = [const { Slot::new(0) }; RING];
    let mut i = 0;
    while i < RING {
        slots[i] = Slot::new(i);
        i += 1;
    }
    slots
}

static QUEUE: Ring = Ring {
    slots: make_slots(),
    head: AtomicUsize::new(0),
    tail: AtomicUsize::new(0),
    dropped: AtomicUsize::new(0),
};

impl Ring {
    fn push(&self, line: &[u8]) -> bool {
        let mut pos = self.head.load(Ordering::Relaxed);
        loop {
            let slot = &self.slots[pos % RING];
            let seq = slot.seq.load(Ordering::Acquire);
            let diff = seq as isize - pos as isize;
            if diff == 0 {
                match self.head.compare_exchange_weak(
                    pos,
                    pos + 1,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        let n = line.len().min(LINE);
                        for (dst, &b) in slot.bytes.iter().zip(&line[..n]) {
                            dst.store(b, Ordering::Relaxed);
                        }
                        slot.len.store(n as u16, Ordering::Relaxed);
                        slot.seq.store(pos + 1, Ordering::Release);
                        return true;
                    }
                    Err(actual) => pos = actual,
                }
            } else if diff < 0 {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                return false;
            } else {
                pos = self.head.load(Ordering::Relaxed);
            }
        }
    }

    /// Single consumer (the flusher thread, or the panic hook once the flusher is gone).
    fn pop_into(&self, out: &mut Vec<u8>) -> bool {
        let pos = self.tail.load(Ordering::Relaxed);
        let slot = &self.slots[pos % RING];
        if slot.seq.load(Ordering::Acquire) != pos + 1 {
            return false;
        }
        let n = usize::from(slot.len.load(Ordering::Relaxed));
        out.extend(slot.bytes[..n].iter().map(|b| b.load(Ordering::Relaxed)));
        slot.seq.store(pos + RING, Ordering::Release);
        self.tail.store(pos + 1, Ordering::Relaxed);
        true
    }

    fn is_empty(&self) -> bool {
        self.head.load(Ordering::Acquire) == self.tail.load(Ordering::Acquire)
    }
}

/// Fixed-size line formatter; truncates instead of allocating.
struct LineBuf {
    buf: [u8; LINE],
    len: usize,
}

impl fmt::Write for LineBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        // Keep one byte for the newline.
        let room = LINE - 1 - self.len;
        let n = s.len().min(room);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

struct Logger {
    wake: Event,
    quit: AtomicBool,
    start: Instant,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Formats and queues one line. Allocation-free and lock-free; never call it from the tick.
pub fn write(args: fmt::Arguments<'_>) {
    let Some(lg) = LOGGER.get() else {
        return;
    };
    let mut line = LineBuf {
        buf: [0; LINE],
        len: 0,
    };
    let t = lg.start.elapsed();
    let _ = write!(line, "[{:>9.3}] ", t.as_secs_f64());
    let _ = line.write_fmt(args);
    line.buf[line.len] = b'\n';
    line.len += 1;
    QUEUE.push(&line.buf[..line.len]);
    lg.wake.set();
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::diag::log::write(format_args!($($arg)*)) };
}

fn log_dir() -> Option<PathBuf> {
    crate::store::settings::data_dir()
}

struct Sink {
    dir: PathBuf,
    file: Option<File>,
    size: u64,
}

impl Sink {
    fn open(&mut self) {
        let path = self.dir.join("pilox.log");
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok();
        self.size = self
            .file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map_or(0, |m| m.len());
    }

    fn write(&mut self, bytes: &[u8]) {
        if self.file.is_none() {
            self.open();
        }
        if self.size + bytes.len() as u64 > ROTATE_AT {
            self.file = None;
            let _ = std::fs::rename(self.dir.join("pilox.log"), self.dir.join("pilox.1.log"));
            self.open();
        }
        if let Some(f) = self.file.as_mut() {
            if f.write_all(bytes).is_ok() {
                self.size += bytes.len() as u64;
            }
        }
    }

    fn drain(&mut self, buf: &mut Vec<u8>) {
        buf.clear();
        while QUEUE.pop_into(buf) {
            if buf.len() > 16 * 1024 {
                self.write(buf);
                buf.clear();
            }
        }
        let dropped = QUEUE.dropped.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            let _ = writeln!(buf, "[log] {dropped} lines dropped (ring full)");
        }
        if !buf.is_empty() {
            self.write(buf);
        }
    }
}

fn flusher(lg: &'static Logger) {
    let Some(dir) = log_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let mut sink = Sink {
        dir,
        file: None,
        size: 0,
    };
    let mut buf = Vec::with_capacity(4096);
    loop {
        let quit = lg.quit.load(Ordering::Acquire);
        sink.drain(&mut buf);
        if quit {
            return;
        }
        if let Wait::Failed = lg.wake.wait(None) {
            return;
        }
    }
}

/// Owns the flusher thread; dropping it flushes everything queued and joins the thread.
pub struct LogGuard {
    thread: Option<JoinHandle<()>>,
}

impl Drop for LogGuard {
    fn drop(&mut self) {
        if let Some(lg) = LOGGER.get() {
            lg.quit.store(true, Ordering::Release);
            lg.wake.set();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What a panic may say in the log. A message built at run time can quote the user's text (a
/// string cut at the wrong byte prints the string), so only one written in the source is kept.
/// Pure.
fn message(payload: &dyn std::any::Any) -> &'static str {
    payload
        .downcast_ref::<&'static str>()
        .copied()
        .unwrap_or("(message left out)")
}

/// Starts the flusher thread and installs the panic hook. Call once at startup.
pub fn init() -> LogGuard {
    let Ok(wake) = Event::new(false) else {
        return LogGuard { thread: None };
    };
    let lg = LOGGER.get_or_init(|| Logger {
        wake,
        quit: AtomicBool::new(false),
        start: Instant::now(),
    });
    let thread = std::thread::Builder::new()
        .name("pilox-log".into())
        .stack_size(128 * 1024)
        .spawn(move || flusher(lg))
        .ok();

    std::panic::set_hook(Box::new(|info| {
        let (file, line) = info.location().map_or(("?", 0), |l| (l.file(), l.line()));
        write(format_args!(
            "panic: {file}:{line} {} ({})",
            message(info.payload()),
            super::watchdog::Running
        ));
        crate::platform::appbar::give_taskbar_back();
        // Give the flusher a moment to persist the line; this is the crash path, not T0's
        // normal operation.
        let deadline = Instant::now() + Duration::from_millis(500);
        while !QUEUE.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::process::exit(101);
    }));
    LogGuard { thread }
}

#[cfg(test)]
mod tests {
    use super::message;

    #[test]
    fn a_panic_never_quotes_what_the_user_had() {
        let of = |f: fn()| {
            let p = std::panic::catch_unwind(f).expect_err("panics");
            message(p.as_ref())
        };
        assert_eq!(of(|| panic!("a plain reason")), "a plain reason");
        // Cutting a string inside a character quotes the string.
        let cut = of(|| {
            let private = String::from("caf\u{E9} secret");
            let _ = std::hint::black_box(&private[..4]);
        });
        assert_eq!(cut, "(message left out)");
    }
}
