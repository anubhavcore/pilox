//! Global mic mute and call timer (ARCHITECTURE §9.7). Ctrl+Alt+M (or the Controls Mute tile,
//! or `--demo --scenario mic`) mutes every active capture endpoint and the next toggle restores
//! exactly what was there before. A capture session becoming active starts the call timer; all
//! sessions inactive stops it. The timer label ticks at 1 Hz only while it is visible (app).

pub mod backend;

use std::time::Instant;

use windows::core::Result;

use super::{Ctx, Module, ModuleId};
use crate::event::AppEvent;
use crate::worker::Job;

#[derive(Debug)]
pub enum MicEvent {
    /// Mute state after start, a device change or a toggle.
    State {
        muted: bool,
        endpoints: usize,
        /// The state answers a toggle (the app shows the HUD alert).
        toggled: bool,
    },
    /// A capture session appeared or changed state; T2 recounts.
    SessionSignal,
    /// Active capture sessions.
    Calls(usize),
}

/// What changed, for the app.
#[derive(Default)]
pub struct MicUpdate {
    /// Show the mute alert with this state.
    pub alert: Option<bool>,
    pub changed: bool,
}

/// "mm:ss" (or "h:mm:ss") of a call. Pure.
pub fn call_label(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub struct MicModule {
    pub muted: bool,
    pub endpoints: usize,
    pub call_since: Option<Instant>,
    /// A rescan is queued on T2; further session signals wait for its answer.
    rescan_pending: bool,
}

impl MicModule {
    pub fn new() -> Self {
        Self {
            muted: false,
            endpoints: 0,
            call_since: None,
            rescan_pending: false,
        }
    }

    pub fn toggle(&self, ctx: &Ctx) {
        ctx.worker.send(Job::Mic(backend::Job::Toggle));
    }

    pub fn on_mic(&mut self, ev: MicEvent, ctx: &Ctx) -> MicUpdate {
        let mut u = MicUpdate::default();
        match ev {
            MicEvent::State {
                muted,
                endpoints,
                toggled,
            } => {
                u.changed = muted != self.muted || endpoints != self.endpoints;
                self.muted = muted;
                self.endpoints = endpoints;
                if toggled {
                    u.alert = Some(muted);
                }
            }
            MicEvent::SessionSignal => {
                if !self.rescan_pending {
                    self.rescan_pending = true;
                    ctx.worker.send(Job::Mic(backend::Job::Rescan));
                }
            }
            MicEvent::Calls(n) => {
                self.rescan_pending = false;
                let active = n > 0;
                if active != self.call_since.is_some() {
                    self.call_since = active.then(Instant::now);
                    u.changed = true;
                    crate::log!(
                        "mic: call timer {}",
                        if active { "started" } else { "stopped" }
                    );
                }
            }
        }
        u
    }

    /// The Controls tile's state line.
    pub fn label(&self) -> String {
        match self.call_since {
            Some(t) => format!("In call {}", call_label(t.elapsed().as_secs())),
            None if self.endpoints == 0 => "None found".to_owned(),
            None if self.muted => "Muted".to_owned(),
            None => "On".to_owned(),
        }
    }
}

impl Module for MicModule {
    fn id(&self) -> ModuleId {
        ModuleId::Mic
    }

    fn start(&mut self, ctx: &Ctx) -> Result<()> {
        ctx.worker.send(Job::Mic(backend::Job::Start));
        Ok(())
    }

    fn on_event(&mut self, ev: &AppEvent, ctx: &Ctx) {
        if matches!(ev, AppEvent::AudioDevices) {
            ctx.worker.send(Job::Mic(backend::Job::Reopen));
        }
    }

    fn stop(&mut self, ctx: &Ctx) {
        self.call_since = None;
        ctx.worker.send(Job::Mic(backend::Job::Stop));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_labels() {
        assert_eq!(call_label(0), "00:00");
        assert_eq!(call_label(75), "01:15");
        assert_eq!(call_label(3600 + 62), "1:01:02");
    }
}
