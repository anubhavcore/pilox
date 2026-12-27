//! Reminders and overlay alerts (ARCHITECTURE §9.10). A phrase ("in 20m stretch", "at 5pm",
//! "tomorrow 9:00 standup") goes through `grammar`, its absolute due time is resolved through
//! the local-time API (`platform::time::due_utc`, exact across a daylight-saving change), T2
//! stores the row, and exactly one thread-pool timer is armed for the soonest one. The timer
//! object exists only while a reminder is pending. Due: an Alert with Snooze 5/15/60 and Done.
//! Reminder text is never logged.

pub mod grammar;

use windows::core::Result;

use super::{Ctx, Module, ModuleId};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::timer::OneShot;
use crate::store::db::{DoneRow, ReminderRow};
use crate::worker::Job;

/// Rows the Reminders view lists (ARCHITECTURE §4 rule 3: the view holds no more).
pub const VIEW_ROWS: usize = 3;
/// Rows T2 sends of each store (timed reminders, untimed to-do items): the desktop
/// Reminders sheet's scrolling list holds this many of each; capped.
pub const LIST_ROWS: usize = 24;
/// Snooze choices of the alert, minutes.
pub const SNOOZE_MIN: [u32; 3] = [5, 15, 60];
/// A due reminder's alert stays this long; unanswered, it comes back after the first snooze.
pub const ALERT_MS: u32 = 30_000;
/// Label for a phrase that is only a time ("in 20m").
pub const DEFAULT_TEXT: &str = "Reminder";
/// A timer that fires this much early still counts as due (pool timers are not early in
/// practice; this only guards against clock adjustments).
const EARLY_TOLERANCE: i64 = 5_000_000;
pub const TICKS_PER_MS: i64 = 10_000;

pub enum ReminderEvent {
    /// T2's answer after a load or a change: the soonest reminders (the first is the next due,
    /// at most `LIST_ROWS`), how many are pending in all, and the local day number of every
    /// pending reminder (the Calendar card's marks; sorted, at most `db::REMINDERS_MAX`).
    State(Vec<ReminderRow>, usize, Vec<i64>),
    /// T2's completed rows after a load or a change of either store.
    History(History),
    /// The thread-pool timer fired.
    Due,
    /// T2 refused a new reminder (`db::REMINDERS_MAX` pending) or the store failed.
    Refused,
}

impl std::fmt::Debug for ReminderEvent {
    // No reminder text in the log (docs/RULES.md §7).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReminderEvent::State(r, n, days) => {
                write!(f, "State({}/{n}, {} days)", r.len(), days.len())
            }
            ReminderEvent::History(h) => {
                write!(f, "History({} today, {} days)", h.rows.len(), h.days.len())
            }
            ReminderEvent::Due => f.write_str("Due"),
            ReminderEvent::Refused => f.write_str("Refused"),
        }
    }
}

/// The completed rows of both stores (the desktop Reminders card's ticked rows and its two
/// weeks of completion dots), read by T2.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    /// Rows completed on the local day `today`, newest first (at most `db::DONE_ROWS`). A row
    /// with a due time is a reminder, one without a to-do item.
    pub rows: Vec<DoneRow>,
    /// T2's local day number when it read them: once the day has passed they are not today's.
    pub today: i64,
    /// Local day numbers with at least one completion in the last `db::DONE_KEEP_DAYS`,
    /// sorted (at most `db::DONE_KEEP_DAYS + 1`).
    pub days: Vec<i64>,
}

/// T2 work (store access).
pub enum ReminderJob {
    Load,
    Add {
        due: i64,
        text: String,
    },
    Snooze {
        id: i64,
        due: i64,
    },
    Done {
        id: i64,
    },
    /// A completed reminder ticked again: pending once more.
    Undo {
        id: i64,
    },
}

fn timer_fired() {
    post_event(AppEvent::Reminders(ReminderEvent::Due));
}

/// What a submitted phrase becomes. Pure (the due time is resolved by the caller).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Submit {
    Add {
        when: grammar::When,
        text: String,
    },
    /// No time phrase: the hint stays.
    NoTime,
    Empty,
}

pub fn submit(input: &str) -> Submit {
    if input.trim().is_empty() {
        return Submit::Empty;
    }
    match grammar::parse(input) {
        Some(r) => Submit::Add {
            when: r.when,
            text: if r.text.trim().is_empty() {
                DEFAULT_TEXT.to_owned()
            } else {
                r.text
            },
        },
        None => Submit::NoTime,
    }
}

/// An alert button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertAction {
    Snooze(u32),
    Done,
}

pub struct RemindersModule {
    /// The soonest reminders, at most `VIEW_ROWS` (the first is the one the timer is for).
    pub upcoming: Vec<ReminderRow>,
    /// The soonest `LIST_ROWS` for the desktop card and sheet, and the pending total.
    pub listed: Vec<ReminderRow>,
    pub total: usize,
    /// The local day number of every pending reminder, sorted (the Calendar card's marks).
    /// Capped by the store: at most `db::REMINDERS_MAX`.
    pub days: Vec<i64>,
    /// Completed rows of both stores (capped in `History`).
    pub history: History,
    /// Exists only while a reminder is pending.
    timer: Option<OneShot>,
    /// The reminder whose alert is showing.
    pub firing: Option<ReminderRow>,
    /// One is due and the island is busy: it is shown when the island is at rest again.
    pub waits: bool,
}

impl RemindersModule {
    pub fn new() -> Self {
        Self {
            upcoming: Vec::new(),
            listed: Vec::new(),
            total: 0,
            days: Vec::new(),
            history: History::default(),
            timer: None,
            firing: None,
            waits: false,
        }
    }

    #[cfg(test)]
    pub fn timer_armed(&self) -> bool {
        self.timer.is_some()
    }

    /// T2's state: re-arms the one timer for the soonest reminder, or drops it.
    pub fn on_state(&mut self, mut rows: Vec<ReminderRow>, total: usize, now: i64) {
        rows.truncate(LIST_ROWS);
        self.total = total.max(rows.len());
        self.listed = rows.clone();
        rows.truncate(VIEW_ROWS);
        match rows.first() {
            Some(next) => {
                if self.timer.is_none() {
                    match OneShot::new(timer_fired) {
                        Ok(t) => self.timer = Some(t),
                        Err(e) => log!("reminders: timer failed {:?}", e.code()),
                    }
                }
                if let Some(t) = &self.timer {
                    t.arm_at(next.due);
                    log!(
                        "reminders: timer armed in {} ms (pending {})",
                        (next.due - now) / TICKS_PER_MS,
                        rows.len()
                    );
                }
            }
            None => {
                if self.timer.take().is_some() {
                    log!("reminders: timer cleared");
                }
            }
        }
        self.upcoming = rows;
    }

    /// The timer fired, or the island is at rest again: the soonest reminder when it is due.
    /// `free`: the island can show it now; else it waits, because the timer fires only once.
    pub fn on_due(&mut self, now: i64, free: bool) -> Option<ReminderRow> {
        if self.firing.is_some() {
            // It is up already (a change of the list armed the timer again); its answer moves
            // on to the next one.
            return None;
        }
        self.waits = !free;
        if !free {
            log!("reminders: due, the island is busy");
            return None;
        }
        let next = self.upcoming.first()?;
        if next.due - EARLY_TOLERANCE > now {
            // A clock change moved it: re-arm for the same absolute time.
            if let Some(t) = &self.timer {
                t.arm_at(next.due);
            }
            return None;
        }
        log!("reminders: due late_ms={}", (now - next.due) / TICKS_PER_MS);
        self.firing = Some(next.clone());
        self.firing.clone()
    }

    /// The alert left the island without an answer (the card was opened, a game started, an
    /// agent's request took its place): it comes back.
    pub fn interrupted(&mut self) {
        self.waits |= self.firing.take().is_some();
    }

    /// An alert button (or the alert timing out: the first snooze).
    pub fn act(&mut self, a: AlertAction, now: i64, ctx: &Ctx) {
        let Some(r) = self.firing.take() else {
            return;
        };
        let job = match a {
            AlertAction::Snooze(min) => ReminderJob::Snooze {
                id: r.id,
                due: now + i64::from(min) * 60 * 1000 * TICKS_PER_MS,
            },
            AlertAction::Done => ReminderJob::Done { id: r.id },
        };
        log!("reminders: {a:?}");
        ctx.worker.send(Job::Reminders(job));
    }

    /// Completes a listed reminder (the Done mark in the view).
    pub fn done(&mut self, id: i64, ctx: &Ctx) {
        ctx.worker.send(Job::Reminders(ReminderJob::Done { id }));
    }
}

impl Module for RemindersModule {
    fn id(&self) -> ModuleId {
        ModuleId::Reminders
    }

    fn start(&mut self, ctx: &Ctx) -> Result<()> {
        ctx.worker.send(Job::Reminders(ReminderJob::Load));
        Ok(())
    }

    fn on_event(&mut self, _ev: &AppEvent, _ctx: &Ctx) {}

    fn stop(&mut self, _ctx: &Ctx) {
        self.timer = None;
        self.upcoming.clear();
        self.listed.clear();
        self.history = History::default();
        self.firing = None;
        self.waits = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_become_reminders_or_hints() {
        assert_eq!(submit("   "), Submit::Empty);
        assert_eq!(submit("buy milk"), Submit::NoTime);
        assert_eq!(
            submit("in 20m"),
            Submit::Add {
                when: grammar::When::In { secs: 1200 },
                text: DEFAULT_TEXT.into()
            }
        );
        assert_eq!(
            submit("tea in 5s"),
            Submit::Add {
                when: grammar::When::In { secs: 5 },
                text: "tea".into()
            }
        );
    }

    #[test]
    fn the_timer_exists_only_while_something_is_pending() {
        let mut m = RemindersModule::new();
        assert!(!m.timer_armed());
        let row = |id, due| ReminderRow {
            id,
            due,
            first: due,
            text: "x".into(),
        };
        m.on_state(vec![row(1, 50_000_000), row(2, 90_000_000)], 2, 0);
        assert!(m.timer_armed());
        assert_eq!(m.on_due(10_000_000, true), None, "early: not due");
        let fired = m.on_due(50_000_000, true).expect("due");
        assert_eq!(fired.id, 1);
        m.on_state(Vec::new(), 0, 60_000_000);
        assert!(!m.timer_armed());
        let n = LIST_ROWS as i64 + 4;
        let many: Vec<_> = (0..n).map(|i| row(i, i)).collect();
        m.on_state(many, n as usize, 0);
        assert_eq!(m.upcoming.len(), VIEW_ROWS);
        assert_eq!(m.listed.len(), LIST_ROWS);
        assert_eq!(m.total, n as usize);
    }

    #[test]
    fn a_due_reminder_waits_for_the_island() {
        let mut m = RemindersModule::new();
        let row = |id, due| ReminderRow {
            id,
            due,
            first: due,
            text: "x".into(),
        };
        let now = 50_000_000;
        m.on_state(vec![row(1, now), row(2, 2 * now)], 2, 0);
        // The card is open, or a film runs: nothing shows, nothing is lost.
        assert_eq!(m.on_due(now, false), None);
        assert!(m.waits && m.firing.is_none());
        assert_eq!(m.on_due(now + 1, true).map(|r| r.id), Some(1));
        assert!(!m.waits);
        // The timer fires again while its alert is up: not a second time.
        assert_eq!(m.on_due(now + 2, true), None);
        assert_eq!(m.on_due(now + 2, false), None);
        assert!(!m.waits);
        // The owner opens the card over the alert: it comes back.
        m.interrupted();
        assert!(m.waits && m.firing.is_none());
        // Ticked on the phone meanwhile: the next one is not due, so none shows.
        m.on_state(vec![row(2, 2 * now)], 1, now);
        assert_eq!(m.on_due(now + 3, true), None);
        assert!(!m.waits);
        m.interrupted();
        assert!(!m.waits, "no alert was up");
    }

    #[test]
    fn debug_hides_text() {
        let s = format!(
            "{:?}",
            ReminderEvent::State(
                vec![ReminderRow {
                    id: 1,
                    due: 2,
                    first: 2,
                    text: "secret".into()
                }],
                1,
                vec![20_000]
            )
        );
        assert_eq!(s, "State(1/1, 1 days)");
        let h = ReminderEvent::History(History {
            rows: vec![DoneRow {
                id: 1,
                due: None,
                text: "secret".into(),
                done: 3,
            }],
            today: 9,
            days: vec![9],
        });
        assert_eq!(format!("{h:?}"), "History(1 today, 1 days)");
    }
}
