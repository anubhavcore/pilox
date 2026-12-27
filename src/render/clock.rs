//! T1 frame clock (ARCHITECTURE §3, §6.3).
//!
//! While nothing animates T1 is parked on an auto-reset event. While animating it waits on the
//! compositor clock and posts at most one WM_APP_TICK at a time to T0 (`tick_pending`
//! coalescing), so a slow frame drops ticks instead of queueing them.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use windows::core::Result;

use crate::event::WM_APP_TICK;
use crate::platform::compclock::CompositorClock;
use crate::platform::window::post_message;
use crate::platform::{qpc_frequency, qpc_now, Event, Wait};

/// Upper bound on one compositor-clock wait so a quit request is noticed promptly.
const CLOCK_WAIT_MS: u32 = 100;
/// Frame pacing used when the compositor clock misbehaves.
const FALLBACK_WAIT_MS: u32 = 4;
/// A compositor-clock wait shorter than this is not a real frame.
const MIN_FRAME_US: i64 = 1000;

/// Detects a compositor clock that fails or returns without waiting, so T1 cannot spin.
/// Pure state machine, unit tested.
#[derive(Default)]
pub struct SpinGuard {
    streak: u8,
    fallback: bool,
}

impl SpinGuard {
    /// Records one compositor-clock wait. Two bad waits in a row switch to the fallback.
    pub fn observe(&mut self, failed: bool, elapsed_us: i64) {
        if failed || elapsed_us < MIN_FRAME_US {
            self.streak = self.streak.saturating_add(1);
            if self.streak >= 2 {
                self.fallback = true;
            }
        } else {
            self.streak = 0;
        }
    }

    pub fn fallback(&self) -> bool {
        self.fallback
    }

    /// Called when the clock parks; the next animation tries the compositor clock again.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

struct Shared {
    animating: AtomicBool,
    tick_pending: AtomicBool,
    quit: AtomicBool,
    wake: Event,
    target_hwnd: isize,
    /// QPC time of the last tick post (slow-frame diagnostic: how long T0 took to pick it up).
    posted_at: AtomicI64,
    /// Longest gap between two compositor-clock wake-ups since T0 last took it, QPC ticks.
    wake_gap_max: AtomicI64,
}

/// T0's handle on the clock thread. Dropping it stops and joins T1.
pub struct FrameClock {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl FrameClock {
    /// `target_hwnd` receives WM_APP_TICK.
    pub fn start(target_hwnd: isize) -> Result<Self> {
        let shared = Arc::new(Shared {
            animating: AtomicBool::new(false),
            tick_pending: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            wake: Event::new(false)?,
            target_hwnd,
            posted_at: AtomicI64::new(0),
            wake_gap_max: AtomicI64::new(0),
        });
        let s = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("pilox-clock".into())
            .stack_size(64 * 1024)
            .spawn(move || run(&s))
            .map_err(|_| crate::platform::spawn_error())?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Called by T0 when a spring is retargeted. Returns true if the clock was parked.
    pub fn start_animating(&self) -> bool {
        let was = self.shared.animating.swap(true, Ordering::AcqRel);
        if !was {
            self.shared.wake.set();
        }
        !was
    }

    /// Called from the tick when every spring rests; T1 parks after its current wait.
    pub fn stop_animating(&self) {
        self.shared.animating.store(false, Ordering::Release);
    }

    /// Called at the top of the tick so the next compositor frame can post again. Returns the
    /// QPC time at which the tick being handled was posted.
    pub fn tick_consumed(&self) -> i64 {
        let posted = self.shared.posted_at.load(Ordering::Acquire);
        self.shared.tick_pending.store(false, Ordering::Release);
        posted
    }

    /// T1's longest gap between two wake-ups since the last call (QPC ticks), then zeroed.
    pub fn take_wake_gap(&self) -> i64 {
        self.shared.wake_gap_max.swap(0, Ordering::AcqRel)
    }
}

impl Drop for FrameClock {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Release);
        self.shared.wake.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(s: &Shared) {
    // Measured: at normal priority, with other applications busy,
    // this thread woke up to 12 ms late a few times per soak and T0 never did.
    if !crate::platform::raise_current_thread(crate::platform::FrameThread::Clock) {
        crate::log!("clock: thread priority not raised");
    }
    let clock = CompositorClock::find();
    let mut boosted = false;
    let mut guard = SpinGuard::default();
    // QPC time of the previous wake-up while animating; 0 after a park.
    let mut last_wake = 0i64;
    let us_per_tick = 1_000_000.0 / qpc_frequency() as f64;
    while !s.quit.load(Ordering::Acquire) {
        if !s.animating.load(Ordering::Acquire) {
            if boosted {
                clock.boost(false);
                boosted = false;
            }
            guard.reset();
            last_wake = 0;
            if let Wait::Failed = s.wake.wait(None) {
                return;
            }
            continue;
        }
        if guard.fallback() {
            // `wake` is only set by quit while animating, so this is a plain 4 ms pause.
            if let Wait::Failed = s.wake.wait(Some(FALLBACK_WAIT_MS)) {
                return;
            }
        } else {
            if !boosted {
                // Switched off again when parking.
                clock.boost(true);
                boosted = true;
            }
            let t0 = qpc_now();
            let ok = clock.wait(CLOCK_WAIT_MS);
            let elapsed_us = ((qpc_now() - t0) as f64 * us_per_tick) as i64;
            guard.observe(!ok, elapsed_us);
        }
        let now = qpc_now();
        if last_wake != 0 {
            s.wake_gap_max.fetch_max(now - last_wake, Ordering::AcqRel);
        }
        last_wake = now;
        // A failed post must clear the flag, or no tick would ever be posted again.
        if s.animating.load(Ordering::Acquire) && !s.tick_pending.swap(true, Ordering::AcqRel) {
            s.posted_at.store(now, Ordering::Release);
            if !post_message(s.target_hwnd, WM_APP_TICK, 0, 0) {
                s.tick_pending.store(false, Ordering::Release);
            }
        }
    }
    if boosted {
        clock.boost(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_frames_never_fall_back() {
        let mut g = SpinGuard::default();
        for _ in 0..1000 {
            g.observe(false, 6_944);
        }
        assert!(!g.fallback());
    }

    #[test]
    fn one_short_wait_is_tolerated() {
        let mut g = SpinGuard::default();
        g.observe(false, 10);
        g.observe(false, 6_944);
        g.observe(false, 10);
        g.observe(false, 6_944);
        assert!(!g.fallback());
    }

    #[test]
    fn two_short_waits_in_a_row_fall_back() {
        let mut g = SpinGuard::default();
        g.observe(false, 999);
        g.observe(false, 0);
        assert!(g.fallback());
        // Stays in fallback for the rest of the animation even if the clock recovers.
        g.observe(false, 6_944);
        assert!(g.fallback());
        g.reset();
        assert!(!g.fallback());
    }

    #[test]
    fn errors_count_like_short_waits() {
        let mut g = SpinGuard::default();
        g.observe(true, 100_000);
        assert!(!g.fallback());
        g.observe(true, 100_000);
        assert!(g.fallback());
        let mut h = SpinGuard::default();
        h.observe(true, 6_944);
        h.observe(false, 5);
        assert!(h.fallback());
    }
}
