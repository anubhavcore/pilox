//! Focus Mode (Step 9d): a Pilox focus session (presets and a custom length, pause, +5 min,
//! end, completion) and a read-only view of Windows Focus. Pure: times are the app's monotonic
//! milliseconds; the app owns the two one-shot timers (`app/focus.rs`) and asks this module
//! when they are due. While either focus is on, ambient peeks stay quiet (`peek_allowed`).

use windows::core::Result;

use crate::event::AppEvent;

use super::{Ctx, Module, ModuleId};

/// Shortest and longest session, minutes (and the cap a +5 min never passes).
pub const MIN_MINUTES: u32 = 1;
pub const MAX_MINUTES: u32 = 180;
/// The preset chips (island and phone), minutes.
pub const PRESETS: [u32; 4] = [5, 10, 20, 25];
/// Mochi's right click and the default custom length.
pub const DEFAULT_MINUTES: u32 = 25;
/// The +5 min button.
pub const EXTEND_MINUTES: u32 = 5;
/// The break the desktop card offers after a session ran to its end (a short Pomodoro break).
pub const BREAK_MINUTES: u32 = 5;
const MINUTE_MS: u64 = 60_000;
const MAX_MS: u64 = MAX_MINUTES as u64 * MINUTE_MS;

/// Any number of minutes to a valid length. Pure.
pub fn clamp_minutes(m: i64) -> u32 {
    m.clamp(i64::from(MIN_MINUTES), i64::from(MAX_MINUTES)) as u32
}

/// The custom stepper: one minute at a time up to 10, then fives (snapped to a multiple of
/// five), always within 1..=180. Pure.
pub fn step_minutes(m: u32, up: bool) -> u32 {
    let m = clamp_minutes(i64::from(m));
    let next = if up {
        if m < 10 {
            m + 1
        } else {
            (m / 5 + 1) * 5
        }
    } else if m <= 10 {
        m.saturating_sub(1)
    } else {
        (m - 1) / 5 * 5
    };
    clamp_minutes(i64::from(next))
}

/// Digits a typed length holds (180 is the longest).
pub const TYPED_DIGITS: usize = 3;

/// A typed length (the desktop card's field) as minutes, clamped to 1..=180; None for nothing
/// typed or a zero (no change). Pure.
pub fn typed_minutes(digits: &str) -> Option<u32> {
    let m: u32 = digits.parse().ok()?;
    (m > 0).then(|| clamp_minutes(i64::from(m)))
}

/// The lengths one stepper step below and above `m` (the desktop card's picker shows them);
/// None at either end of the range. Pure.
pub fn neighbours(m: u32) -> (Option<u32>, Option<u32>) {
    let m = clamp_minutes(i64::from(m));
    let down = step_minutes(m, false);
    let up = step_minutes(m, true);
    ((down < m).then_some(down), (up > m).then_some(up))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Running {
        end_ms: u64,
        total_ms: u64,
    },
    Paused {
        remaining_ms: u64,
        total_ms: u64,
    },
}

/// Who holds the focus the phone and the pill report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Pilox,
    Windows,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Pilox => "pilox",
            Source::Windows => "windows",
        }
    }
}

/// What asked for the island's attention (the peek policy's input).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeekKind {
    /// Ambient: the track changed.
    TrackChange,
    /// Ambient: a mirrored notification toast.
    Notification,
    /// An agent needs input or finished (its permission card is never held back).
    AgentAlert,
    /// REC, LIVE or MIRROR started.
    Output,
    /// Volume, brightness, mic: the owner's own action.
    Hud,
    /// A reminder the owner set came due.
    Reminder,
    FocusComplete,
}

/// While in focus (a Pilox session running or paused, or Windows Focus on), ambient peeks are
/// dropped; anything the owner asked for or must answer still shows. Pure.
pub fn peek_allowed(kind: PeekKind, in_focus: bool) -> bool {
    !in_focus || !matches!(kind, PeekKind::TrackChange | PeekKind::Notification)
}

/// `MM:SS` under an hour, `H:MM:SS` from an hour. Pure.
pub fn format_secs(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Whole seconds shown for `ms` left: rounded up, so a fresh 25 min reads 25:00 and 00:00
/// shows only at the end. Pure.
pub fn shown_secs(ms: u64) -> u64 {
    ms.div_ceil(1000)
}

#[derive(Debug, Default)]
pub struct Focus {
    pub phase: Phase,
    /// The last session ran to its end and the owner has not looked since (Mochi is excited).
    pub done_unseen: bool,
    /// The current (or last) session is a break: ambient peeks are not held back, and its end
    /// is no completion (nothing is offered after it).
    pub brk: bool,
    /// A focus session ran to its end: the desktop card offers a break until a session or a
    /// break starts, or the owner dismisses it. Unlike `done_unseen`, looking at the island
    /// does not clear it.
    pub break_due: bool,
}

impl Focus {
    /// Running or paused.
    pub fn active(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    pub fn paused(&self) -> bool {
        matches!(self.phase, Phase::Paused { .. })
    }

    pub fn remaining_ms(&self, now: u64) -> u64 {
        match self.phase {
            Phase::Idle => 0,
            Phase::Running { end_ms, .. } => end_ms.saturating_sub(now),
            Phase::Paused { remaining_ms, .. } => remaining_ms,
        }
    }

    pub fn total_ms(&self) -> u64 {
        match self.phase {
            Phase::Idle => 0,
            Phase::Running { total_ms, .. } | Phase::Paused { total_ms, .. } => total_ms,
        }
    }

    /// Elapsed share of the session, 0..=1 (0 while idle).
    pub fn progress(&self, now: u64) -> f32 {
        let total = self.total_ms();
        if total == 0 {
            return 0.0;
        }
        (1.0 - self.remaining_ms(now) as f32 / total as f32).clamp(0.0, 1.0)
    }

    /// Starts (or restarts) a session of `minutes`, clamped.
    pub fn start(&mut self, minutes: i64, now: u64) {
        let total_ms = u64::from(clamp_minutes(minutes)) * MINUTE_MS;
        self.phase = Phase::Running {
            end_ms: now + total_ms,
            total_ms,
        };
        self.done_unseen = false;
        self.brk = false;
        self.break_due = false;
    }

    /// Starts (or restarts) a `BREAK_MINUTES` break.
    pub fn start_break(&mut self, now: u64) {
        self.start(i64::from(BREAK_MINUTES), now);
        self.brk = true;
    }

    /// The offered break is declined. True when one was offered.
    pub fn dismiss(&mut self) -> bool {
        std::mem::take(&mut self.break_due)
    }

    /// True when it was running.
    pub fn pause(&mut self, now: u64) -> bool {
        if let Phase::Running { end_ms, total_ms } = self.phase {
            self.phase = Phase::Paused {
                remaining_ms: end_ms.saturating_sub(now),
                total_ms,
            };
            return true;
        }
        false
    }

    /// True when it was paused.
    pub fn resume(&mut self, now: u64) -> bool {
        if let Phase::Paused {
            remaining_ms,
            total_ms,
        } = self.phase
        {
            self.phase = Phase::Running {
                end_ms: now + remaining_ms,
                total_ms,
            };
            return true;
        }
        false
    }

    /// Adds five minutes, never past 180 min left; the total grows by what was added. True
    /// when something was added.
    pub fn extend(&mut self, now: u64) -> bool {
        let left = self.remaining_ms(now);
        let add = (EXTEND_MINUTES as u64 * MINUTE_MS).min(MAX_MS.saturating_sub(left));
        if add == 0 {
            return false;
        }
        match &mut self.phase {
            Phase::Idle => return false,
            Phase::Running { end_ms, total_ms } => {
                *end_ms = now.max(*end_ms) + add;
                *total_ms += add;
            }
            Phase::Paused {
                remaining_ms,
                total_ms,
            } => {
                *remaining_ms += add;
                *total_ms += add;
            }
        }
        true
    }

    /// Ends the session early (no completion). True when one was active.
    pub fn end(&mut self) -> bool {
        let was = self.active();
        self.phase = Phase::Idle;
        was
    }

    /// The deadline passed: the session completes (a focus session then offers a break). True
    /// on that transition only.
    pub fn poll(&mut self, now: u64) -> bool {
        if let Phase::Running { end_ms, .. } = self.phase {
            if now >= end_ms {
                self.phase = Phase::Idle;
                self.done_unseen = !self.brk;
                self.break_due = !self.brk;
                return true;
            }
        }
        false
    }

    /// Delay of the deadline one-shot (at least 1 ms), while running.
    pub fn deadline_in(&self, now: u64) -> Option<u32> {
        match self.phase {
            Phase::Running { end_ms, .. } => {
                Some(end_ms.saturating_sub(now).clamp(1, u64::from(u32::MAX)) as u32)
            }
            _ => None,
        }
    }

    /// Delay until the shown second changes, while running.
    pub fn next_label_in(&self, now: u64) -> Option<u32> {
        if !self.running() {
            return None;
        }
        let r = self.remaining_ms(now) % 1000;
        Some(if r == 0 { 1000 } else { r as u32 })
    }

    /// The countdown text.
    pub fn label(&self, now: u64) -> String {
        format_secs(shown_secs(self.remaining_ms(now)))
    }

    /// Who is in focus: a Pilox session wins over Windows Focus. Pure.
    pub fn source(&self, windows: bool) -> Option<Source> {
        if self.active() {
            Some(Source::Pilox)
        } else if windows {
            Some(Source::Windows)
        } else {
            None
        }
    }
}

/// The module: the session, the island's custom length and Windows Focus as last reported.
pub struct FocusModule {
    pub focus: Focus,
    /// The island stepper's length, minutes (1..=180).
    pub custom_minutes: u32,
    /// Windows Focus is on (read-only; false when the API is not available).
    pub windows: bool,
}

impl FocusModule {
    pub fn new() -> Self {
        Self {
            focus: Focus::default(),
            custom_minutes: DEFAULT_MINUTES,
            windows: false,
        }
    }

    /// Ambient peeks are quiet (not on a break).
    pub fn in_focus(&self) -> bool {
        (self.focus.active() && !self.focus.brk) || self.windows
    }
}

impl Default for FocusModule {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for FocusModule {
    fn id(&self) -> ModuleId {
        ModuleId::Focus
    }

    /// Subscribes to Windows Focus on T2 (non-fatal: unavailable means Pilox-only Focus).
    fn start(&mut self, ctx: &Ctx) -> Result<()> {
        ctx.worker.send(crate::worker::Job::FocusWatch);
        Ok(())
    }

    fn on_event(&mut self, _ev: &AppEvent, _ctx: &Ctx) {}

    fn stop(&mut self, _ctx: &Ctx) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: u64 = 60_000;

    #[test]
    fn minutes_clamp_to_1_through_180() {
        assert_eq!(clamp_minutes(0), 1);
        assert_eq!(clamp_minutes(-5), 1);
        assert_eq!(clamp_minutes(1), 1);
        assert_eq!(clamp_minutes(180), 180);
        assert_eq!(clamp_minutes(181), 180);
        assert_eq!(clamp_minutes(i64::MAX), 180);
        let mut f = Focus::default();
        f.start(999, 0);
        assert_eq!(f.total_ms(), 180 * M);
    }

    #[test]
    fn stepper_ones_then_fives_within_range() {
        assert_eq!(step_minutes(1, false), 1);
        assert_eq!(step_minutes(1, true), 2);
        assert_eq!(step_minutes(9, true), 10);
        assert_eq!(step_minutes(10, true), 15);
        assert_eq!(step_minutes(12, true), 15);
        assert_eq!(step_minutes(25, true), 30);
        assert_eq!(step_minutes(180, true), 180);
        assert_eq!(step_minutes(180, false), 175);
        assert_eq!(step_minutes(12, false), 10);
        assert_eq!(step_minutes(15, false), 10);
        assert_eq!(step_minutes(10, false), 9);
        assert_eq!(step_minutes(0, true), 2, "out of range is clamped first");
    }

    #[test]
    fn typed_lengths_clamp_and_ignore_nothing() {
        assert_eq!(typed_minutes("45"), Some(45));
        assert_eq!(typed_minutes("007"), Some(7));
        assert_eq!(typed_minutes("1"), Some(1));
        assert_eq!(typed_minutes("999"), Some(180));
        assert_eq!(typed_minutes(""), None);
        assert_eq!(typed_minutes("0"), None, "zero changes nothing");
        assert_eq!(typed_minutes("000"), None);
    }

    #[test]
    fn picker_neighbours_are_one_step_away() {
        assert_eq!(neighbours(25), (Some(20), Some(30)));
        assert_eq!(neighbours(10), (Some(9), Some(15)));
        assert_eq!(neighbours(12), (Some(10), Some(15)));
        assert_eq!(neighbours(1), (None, Some(2)));
        assert_eq!(neighbours(180), (Some(175), None));
        assert_eq!(neighbours(0), (None, Some(2)), "clamped first");
    }

    #[test]
    fn a_completed_session_offers_a_break_and_a_break_ends_quietly() {
        let mut f = Focus::default();
        f.start(25, 0);
        f.end();
        assert!(!f.break_due, "ending early offers no break");
        f.start(25, 0);
        assert!(f.poll(25 * M));
        assert!(f.break_due && f.done_unseen && !f.brk);
        f.done_unseen = false;
        assert!(f.break_due, "looking at the island keeps the offer");
        f.start_break(25 * M);
        assert!(f.running() && f.brk && !f.break_due);
        assert_eq!(f.total_ms(), u64::from(BREAK_MINUTES) * M);
        assert!(f.poll(30 * M), "a break completes");
        assert!(!f.active() && !f.break_due && !f.done_unseen);
        assert!(f.brk, "the last session stays known as a break");
        f.start(25, 0);
        assert!(!f.brk);
        f.poll(25 * M);
        assert!(f.dismiss());
        assert!(!f.dismiss(), "only once");
        assert!(!f.break_due);
        f.poll(25 * M);
        f.start(10, 0);
        assert!(!f.break_due, "a new session clears the offer");
    }

    #[test]
    fn pause_and_resume_keep_the_remaining_time() {
        let mut f = Focus::default();
        f.start(25, 1_000);
        assert!(f.running());
        assert_eq!(f.remaining_ms(1_000 + 90_500), 25 * M - 90_500);
        assert!(f.pause(1_000 + 90_500));
        assert!(!f.pause(5_000_000), "already paused");
        // Time passes while paused: nothing moves.
        assert_eq!(f.remaining_ms(9_999_999), 25 * M - 90_500);
        assert_eq!(f.deadline_in(9_999_999), None);
        assert_eq!(f.next_label_in(9_999_999), None);
        assert!(f.resume(10_000_000));
        assert!(!f.resume(10_000_000));
        assert_eq!(f.remaining_ms(10_000_000), 25 * M - 90_500);
        assert_eq!(f.deadline_in(10_000_000), Some((25 * M - 90_500) as u32));
        assert_eq!(f.total_ms(), 25 * M);
    }

    #[test]
    fn extend_adds_five_minutes_up_to_180_left() {
        let mut f = Focus::default();
        assert!(!f.extend(0), "nothing to extend while idle");
        f.start(10, 0);
        assert!(f.extend(60_000));
        assert_eq!(f.remaining_ms(60_000), 14 * M);
        assert_eq!(f.total_ms(), 15 * M);
        f.start(178, 0);
        assert!(f.extend(0));
        assert_eq!(f.remaining_ms(0), 180 * M, "capped at 180 left");
        assert_eq!(f.total_ms(), 180 * M);
        assert!(!f.extend(0), "already at the cap");
        // Paused sessions extend too, and the cap counts the time already gone.
        f.start(180, 0);
        f.pause(3 * M);
        assert!(f.extend(3 * M));
        assert_eq!(f.remaining_ms(0), 180 * M);
        assert_eq!(f.total_ms(), 183 * M);
        assert!((f.progress(0) - 3.0 / 183.0).abs() < 1e-4);
    }

    #[test]
    fn completion_happens_once_at_the_deadline() {
        let mut f = Focus::default();
        f.start(5, 0);
        assert!(!f.poll(5 * M - 1));
        assert_eq!(f.label(5 * M - 1), "00:01");
        assert!(f.poll(5 * M));
        assert!(!f.active() && f.done_unseen);
        assert!(!f.poll(5 * M + 1), "only the transition");
        assert_eq!(f.deadline_in(5 * M), None);
        f.start(5, 0);
        assert!(!f.done_unseen, "a new session clears the old completion");
        assert!(f.end());
        assert!(!f.end());
        assert!(!f.done_unseen, "ending early is not a completion");
        f.start(5, 0);
        f.pause(M);
        assert!(!f.poll(u64::MAX), "a paused session never completes");
    }

    #[test]
    fn labels_and_the_second_timer() {
        assert_eq!(format_secs(0), "00:00");
        assert_eq!(format_secs(59), "00:59");
        assert_eq!(format_secs(25 * 60), "25:00");
        assert_eq!(format_secs(3599), "59:59");
        assert_eq!(format_secs(3600), "1:00:00");
        assert_eq!(format_secs(3 * 3600), "3:00:00");
        assert_eq!(format_secs(3600 + 61), "1:01:01");
        let mut f = Focus::default();
        f.start(25, 0);
        assert_eq!(f.label(0), "25:00");
        assert_eq!(f.label(1), "25:00", "rounded up");
        assert_eq!(f.label(1_000), "24:59");
        assert_eq!(f.next_label_in(0), Some(1000));
        assert_eq!(f.next_label_in(250), Some(750));
        f.start(180, 0);
        assert_eq!(f.label(0), "3:00:00");
        assert_eq!(f.label(1), "3:00:00");
    }

    #[test]
    fn ambient_peeks_are_quiet_in_focus() {
        use PeekKind::*;
        let all = [
            TrackChange,
            Notification,
            AgentAlert,
            Output,
            Hud,
            Reminder,
            FocusComplete,
        ];
        for k in all {
            assert!(peek_allowed(k, false), "{k:?} outside focus");
            let ambient = matches!(k, TrackChange | Notification);
            assert_eq!(peek_allowed(k, true), !ambient, "{k:?} in focus");
        }
        // Windows Focus alone puts the island in focus, and is the reported source.
        let mut m = FocusModule::new();
        assert!(!m.in_focus());
        m.windows = true;
        assert!(m.in_focus());
        assert_eq!(m.focus.source(m.windows), Some(Source::Windows));
        m.focus.start(25, 0);
        assert_eq!(m.focus.source(m.windows), Some(Source::Pilox));
        m.focus.pause(1);
        m.windows = false;
        assert!(m.in_focus(), "paused still counts");
        m.focus.end();
        assert_eq!(m.focus.source(false), None);
        // A break holds nothing back.
        m.focus.start_break(0);
        assert!(!m.in_focus());
    }
}
