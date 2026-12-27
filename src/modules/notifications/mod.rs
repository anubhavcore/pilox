//! Notification mirror (ARCHITECTURE §9.12). `UserNotificationListener` needs package identity;
//! the module first runs a capability probe on T2 and stays "unavailable, needs setup" unless
//! the listener is usable (packaging\ holds the sparse package and its documented registration
//! script). When it is usable: a toast added → its app name and title (never the body in the
//! log) → Alert for 4 s and a row in the archive (cap 200).

pub mod backend;

use std::collections::VecDeque;

use windows::core::Result;

use super::{Ctx, Module, ModuleId};
use crate::event::AppEvent;
use crate::log;
use crate::worker::Job;

/// Archive rows kept (ARCHITECTURE §4 rule 3).
pub const ARCHIVE_CAP: usize = 200;
/// Characters kept of an app name or title.
pub const TEXT_CAP: usize = 64;
/// Alert time for a mirrored toast.
pub const ALERT_MS: u32 = 4000;

/// What the probe found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    /// The probe has not answered yet.
    Probing,
    /// The listener cannot be used: the HRESULT and the system's message, verbatim.
    Unavailable {
        code: i32,
        message: String,
    },
    /// The listener exists but access is not granted (status as reported).
    Denied(String),
    Allowed,
}

impl Availability {
    /// Short state line for the Notifications view and Settings. Pure.
    pub fn label(&self) -> &'static str {
        match self {
            Availability::Probing => "Checking…",
            Availability::Unavailable { .. } => "Not available",
            Availability::Denied(_) => "Access not granted",
            Availability::Allowed => "On",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub id: u32,
    pub app: String,
    pub title: String,
}

pub enum NotifEvent {
    Probe(Availability),
    /// The listener reported a change; T2 reads the toast list.
    Changed,
    /// Toasts not seen before, newest last.
    Added(Vec<Toast>),
}

impl std::fmt::Debug for NotifEvent {
    // Variant names only: toast text never reaches the log (docs/RULES.md §7).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NotifEvent::Probe(_) => "Probe",
            NotifEvent::Changed => "Changed",
            NotifEvent::Added(_) => "Added",
        })
    }
}

/// Appends toasts to a capped archive, oldest dropped first. Pure.
pub fn archive_push(archive: &mut VecDeque<Toast>, new: Vec<Toast>) {
    for t in new {
        if archive.len() == ARCHIVE_CAP {
            archive.pop_front();
        }
        archive.push_back(t);
    }
}

pub struct NotificationsModule {
    pub availability: Availability,
    /// Newest last; cap ARCHIVE_CAP.
    pub archive: VecDeque<Toast>,
}

impl NotificationsModule {
    pub fn new() -> Self {
        Self {
            availability: Availability::Probing,
            archive: VecDeque::new(),
        }
    }

    /// Handles a module event; returns the toast to alert with, if any.
    pub fn on_notif(&mut self, ev: NotifEvent, ctx: &Ctx) -> Option<Toast> {
        match ev {
            NotifEvent::Probe(a) => {
                match &a {
                    Availability::Unavailable { code, message } => {
                        log!(
                            "notifications: probe unavailable 0x{:08X} {message}",
                            *code as u32
                        )
                    }
                    Availability::Denied(s) => log!("notifications: probe access {s}"),
                    Availability::Allowed => log!("notifications: probe allowed"),
                    Availability::Probing => {}
                }
                self.availability = a;
                None
            }
            NotifEvent::Changed => {
                if self.availability == Availability::Allowed {
                    ctx.worker.send(Job::Notifications(backend::Job::Read));
                }
                None
            }
            NotifEvent::Added(list) => {
                let last = list.last().cloned();
                archive_push(&mut self.archive, list);
                last
            }
        }
    }
}

impl Module for NotificationsModule {
    fn id(&self) -> ModuleId {
        ModuleId::Notifications
    }

    fn start(&mut self, ctx: &Ctx) -> Result<()> {
        ctx.worker.send(Job::Notifications(backend::Job::Start));
        Ok(())
    }

    fn on_event(&mut self, _ev: &AppEvent, _ctx: &Ctx) {}

    fn stop(&mut self, ctx: &Ctx) {
        self.archive.clear();
        ctx.worker.send(Job::Notifications(backend::Job::Stop));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_is_capped_oldest_first() {
        let mut a = VecDeque::new();
        let toast = |id| Toast {
            id,
            app: "App".into(),
            title: "T".into(),
        };
        archive_push(&mut a, (0..(ARCHIVE_CAP as u32 + 5)).map(toast).collect());
        assert_eq!(a.len(), ARCHIVE_CAP);
        assert_eq!(a.front().map(|t| t.id), Some(5));
        assert_eq!(a.back().map(|t| t.id), Some(ARCHIVE_CAP as u32 + 4));
    }

    #[test]
    fn debug_never_shows_toast_text() {
        let ev = NotifEvent::Added(vec![Toast {
            id: 1,
            app: "Mail".into(),
            title: "Secret".into(),
        }]);
        assert_eq!(format!("{ev:?}"), "Added");
    }

    #[test]
    fn labels() {
        assert_eq!(
            Availability::Unavailable {
                code: 1,
                message: String::new()
            }
            .label(),
            "Not available"
        );
        assert_eq!(Availability::Allowed.label(), "On");
    }
}
