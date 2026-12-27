//! T0 stall guard (Phase 9.1). Every T0 handler records its message, the app event it runs
//! and its start time in statics (`enter` / `leave`, a few atomic stores). A watchdog thread
//! reads them: it is parked on an event while T0 is idle (no periodic work), armed by the first
//! handler after a park, and wakes once a second only while handlers run. A handler still
//! running after `STALL_MS` is logged while it hangs (so a hang the owner ends with Task
//! Manager leaves its line in pilox.log); a handler that ran longer than `SLOW_MS` and returned
//! is logged when it returns. The panic hook names the handler a panic happened in.

use std::fmt::Write as _;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicU8, AtomicUsize};
use std::sync::OnceLock;
use std::thread::JoinHandle;

use crate::platform::{qpc_frequency, qpc_now, Event, Wait};

/// A handler running this long is reported while it runs (and again at 4x, 16x ...).
const STALL_MS: i64 = 2_000;
/// A handler that returns after this long is reported when it returns.
const SLOW_MS: i64 = 250;
/// The watchdog's wake period while handlers run.
const ARMED_WAKE_MS: u32 = 1_000;

/// qpc ticks at the start of the running handler; 0 while T0 waits for messages.
static START: AtomicI64 = AtomicI64::new(0);
static MSG: AtomicU32 = AtomicU32::new(0);
/// Counts handlers, so the watchdog reports one stall once per threshold.
static SEQ: AtomicU64 = AtomicU64::new(0);
/// The name of the app event the running handler dispatches, copied (at most `NAME` bytes;
/// empty for plain window messages). A copy, not a pointer: no `unsafe` outside platform/.
const NAME: usize = 24;
static EVENT: [AtomicU8; NAME] = [const { AtomicU8::new(0) }; NAME];
static EVENT_LEN: AtomicUsize = AtomicUsize::new(0);
/// True while the watchdog waits without a timeout: the next `enter` wakes it.
static PARKED: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);

struct Dog {
    wake: Event,
    freq: i64,
}

static DOG: OnceLock<Dog> = OnceLock::new();

/// The event name as ASCII (event kinds are ASCII identifiers; anything else reads as '?').
struct EventName;

impl std::fmt::Display for EventName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = EVENT_LEN.load(SeqCst).min(NAME);
        for b in &EVENT[..n] {
            let c = b.load(SeqCst);
            f.write_char(if c.is_ascii_graphic() {
                char::from(c)
            } else {
                '?'
            })?;
        }
        Ok(())
    }
}

fn event_name() -> EventName {
    EventName
}

/// T0, at the start of every window-procedure handler.
pub fn enter(msg: u32) {
    MSG.store(msg, SeqCst);
    EVENT_LEN.store(0, SeqCst);
    SEQ.fetch_add(1, SeqCst);
    START.store(qpc_now().max(1), SeqCst);
    if PARKED.swap(false, SeqCst) {
        if let Some(d) = DOG.get() {
            d.wake.set();
        }
    }
}

/// T0, when the handler dispatches an app event: names it in a stall report.
pub fn note_event(kind: &str) {
    let bytes = kind.as_bytes();
    let n = bytes.len().min(NAME);
    for (dst, &b) in EVENT.iter().zip(&bytes[..n]) {
        dst.store(b, SeqCst);
    }
    EVENT_LEN.store(n, SeqCst);
}

/// T0, when the handler returns. Logs a handler that took longer than `SLOW_MS`.
pub fn leave() {
    let start = START.swap(0, SeqCst);
    let Some(d) = DOG.get() else {
        return;
    };
    if start == 0 {
        return;
    }
    let ms = (qpc_now() - start) * 1000 / d.freq;
    if ms >= SLOW_MS {
        crate::log!(
            "t0 slow handler: msg=0x{:04X} event={} took_ms={ms}",
            MSG.load(SeqCst),
            event_name()
        );
    }
}

/// The running handler, for the panic hook: "T0 handler msg=0x8002 event=Hud running_ms=3".
pub struct Running;

impl std::fmt::Display for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let start = START.load(SeqCst);
        match DOG.get() {
            Some(d) if start != 0 => write!(
                f,
                "T0 handler msg=0x{:04X} event={} running_ms={}",
                MSG.load(SeqCst),
                event_name(),
                (qpc_now() - start) * 1000 / d.freq
            ),
            _ => f.write_str("T0 idle"),
        }
    }
}

/// Whether a handler `ms` into its run is reported now: at `STALL_MS`, then at 4x the last
/// report for the same handler (`reported` = (handler seq, threshold last reported)). Returns
/// the threshold reached. Pure.
fn stall_report(ms: i64, seq: u64, reported: (u64, i64)) -> Option<i64> {
    let threshold = if reported.0 == seq {
        reported.1 * 4
    } else {
        STALL_MS
    };
    (ms >= threshold).then_some(threshold)
}

fn run(d: &'static Dog) {
    let mut reported: (u64, i64) = (0, 0);
    loop {
        if QUIT.load(SeqCst) {
            return;
        }
        if START.load(SeqCst) == 0 {
            PARKED.store(true, SeqCst);
            // A handler that started between the check and the store finds PARKED false
            // only after this re-check, so it is never missed.
            if START.load(SeqCst) == 0 {
                if let Wait::Failed = d.wake.wait(None) {
                    return;
                }
                continue;
            }
            PARKED.store(false, SeqCst);
        }
        if let Wait::Failed = d.wake.wait(Some(ARMED_WAKE_MS)) {
            return;
        }
        let start = START.load(SeqCst);
        if start == 0 {
            continue;
        }
        let seq = SEQ.load(SeqCst);
        let ms = (qpc_now() - start) * 1000 / d.freq;
        if let Some(threshold) = stall_report(ms, seq, reported) {
            crate::log!(
                "t0 stall: msg=0x{:04X} event={} running_ms={ms} (T0 is not answering)",
                MSG.load(SeqCst),
                event_name()
            );
            reported = (seq, threshold);
        }
    }
}

/// Owns the watchdog thread; dropping it ends and joins the thread.
pub struct WatchdogGuard {
    thread: Option<JoinHandle<()>>,
}

impl Drop for WatchdogGuard {
    fn drop(&mut self) {
        QUIT.store(true, SeqCst);
        if let Some(d) = DOG.get() {
            d.wake.set();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts the watchdog. Call once, after the logger.
pub fn init() -> WatchdogGuard {
    let Ok(wake) = Event::new(false) else {
        return WatchdogGuard { thread: None };
    };
    let d = DOG.get_or_init(|| Dog {
        wake,
        freq: qpc_frequency(),
    });
    let thread = std::thread::Builder::new()
        .name("pilox-watchdog".into())
        .stack_size(64 * 1024)
        .spawn(move || run(d))
        .ok();
    WatchdogGuard { thread }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stall_is_reported_once_per_threshold() {
        assert_eq!(stall_report(500, 7, (0, 0)), None, "a busy handler");
        assert_eq!(stall_report(2_100, 7, (0, 0)), Some(STALL_MS));
        assert_eq!(stall_report(3_000, 7, (7, STALL_MS)), None, "already said");
        assert_eq!(stall_report(8_000, 7, (7, STALL_MS)), Some(4 * STALL_MS));
        assert_eq!(
            stall_report(2_000, 8, (7, 8_000)),
            Some(STALL_MS),
            "a new handler"
        );
    }

    #[test]
    fn the_event_name_is_copied_and_bounded() {
        note_event("Hud");
        assert_eq!(EventName.to_string(), "Hud");
        note_event("AVeryLongEventNameThatDoesNotFit");
        assert_eq!(EventName.to_string().len(), NAME);
    }
}
