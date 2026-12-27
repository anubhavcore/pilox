//! T2 half of the notification mirror: the capability probe, the listener subscription and
//! the toast reads. The NotificationChanged handler only posts a signal (docs/RULES.md §3).

use windows::core::{Result, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds};

use super::{Availability, NotifEvent, Toast, TEXT_CAP};
use crate::event::{post_event, AppEvent};
use crate::log;

/// Toasts read per change at most.
const MAX_READ: u32 = 64;
/// Ids remembered to tell new toasts from old ones.
const SEEN_CAP: usize = 256;

pub enum Job {
    Start,
    Read,
    Stop,
}

fn post(ev: NotifEvent) {
    post_event(AppEvent::Notifications(ev));
}

struct Subscription {
    listener: UserNotificationListener,
    token: i64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.listener.RemoveNotificationChanged(self.token);
    }
}

#[derive(Default)]
pub struct Backend {
    sub: Option<Subscription>,
    /// Recently seen toast ids, newest last (cap SEEN_CAP).
    seen: Vec<u32>,
}

/// The probe: is the listener reachable, and is access granted? Never prompts.
pub fn probe() -> (Availability, Option<UserNotificationListener>) {
    let listener = match UserNotificationListener::Current() {
        Ok(l) => l,
        Err(e) => {
            return (
                Availability::Unavailable {
                    code: e.code().0,
                    message: e.message().trim().to_owned(),
                },
                None,
            )
        }
    };
    match listener.GetAccessStatus() {
        // Unpackaged processes can be told "Allowed" and still fail every read, so the probe
        // includes one read.
        Ok(UserNotificationListenerAccessStatus::Allowed) => {
            match listener
                .GetNotificationsAsync(NotificationKinds::Toast)
                .and_then(|op| op.join())
            {
                Ok(_) => (Availability::Allowed, Some(listener)),
                Err(e) => (
                    Availability::Unavailable {
                        code: e.code().0,
                        message: format!("access Allowed, read error: {}", e.message().trim()),
                    },
                    None,
                ),
            }
        }
        Ok(s) => (Availability::Denied(format!("{s:?}")), None),
        Err(e) => (
            Availability::Unavailable {
                code: e.code().0,
                message: e.message().trim().to_owned(),
            },
            None,
        ),
    }
}

fn clip(h: HSTRING) -> String {
    h.to_string_lossy().chars().take(TEXT_CAP).collect()
}

impl Backend {
    pub fn handle(&mut self, job: Job) {
        let r = match job {
            Job::Start => self.start(),
            Job::Read => self.read(),
            Job::Stop => {
                self.sub = None;
                self.seen.clear();
                Ok(())
            }
        };
        if let Err(e) = r {
            log!("notifications: listener call failed {:?}", e.code());
        }
    }

    fn start(&mut self) -> Result<()> {
        let (availability, listener) = probe();
        let Some(listener) = listener else {
            post(NotifEvent::Probe(availability));
            return Ok(());
        };
        // The mirror is event-driven (no polling): without the change event it is unavailable.
        let token = match listener.NotificationChanged(&TypedEventHandler::new(|_, _| {
            post(NotifEvent::Changed);
            Ok(())
        })) {
            Ok(t) => t,
            Err(e) => {
                post(NotifEvent::Probe(Availability::Unavailable {
                    code: e.code().0,
                    message: format!(
                        "access Allowed, read ok, NotificationChanged error: {}",
                        e.message().trim()
                    ),
                }));
                return Ok(());
            }
        };
        post(NotifEvent::Probe(availability));
        self.sub = Some(Subscription { listener, token });
        // Toasts already in the action centre are history, not news.
        self.collect(false)
    }

    fn read(&mut self) -> Result<()> {
        self.collect(true)
    }

    fn collect(&mut self, report: bool) -> Result<()> {
        let Some(sub) = &self.sub else {
            return Ok(());
        };
        let list = sub
            .listener
            .GetNotificationsAsync(NotificationKinds::Toast)?
            .join()?;
        let mut added = Vec::new();
        for i in 0..list.Size()?.min(MAX_READ) {
            let n = list.GetAt(i)?;
            let id = n.Id()?;
            if self.seen.contains(&id) {
                continue;
            }
            if self.seen.len() == SEEN_CAP {
                self.seen.remove(0);
            }
            self.seen.push(id);
            if !report {
                continue;
            }
            let app = n
                .AppInfo()
                .and_then(|a| a.DisplayInfo())
                .and_then(|d| d.DisplayName())
                .map(clip)
                .unwrap_or_default();
            let title = n
                .Notification()
                .and_then(|t| t.Visual())
                .and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric()?))
                .and_then(|b| b.GetTextElements())
                .and_then(|texts| texts.GetAt(0))
                .and_then(|t| t.Text())
                .map(clip)
                .unwrap_or_default();
            added.push(Toast { id, app, title });
        }
        if !added.is_empty() {
            post(NotifEvent::Added(added));
        }
        Ok(())
    }
}
