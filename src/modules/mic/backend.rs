//! T2 half of the mic module: every active capture endpoint (`platform::capture`), the global
//! mute toggle with exact restore, and the active-session count for the call timer.

use windows::Win32::Media::Audio::IMMDeviceEnumerator;

use super::MicEvent;
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::capture::{self, Capture};
use crate::platform::endpoint;

pub enum Job {
    Start,
    /// A capture session appeared or changed state.
    Rescan,
    /// An audio device changed: re-open the endpoint list.
    Reopen,
    Toggle,
    Stop,
}

fn post(ev: MicEvent) {
    post_event(AppEvent::Mic(ev));
}

fn session_sink() {
    post(MicEvent::SessionSignal);
}

/// Field order is drop order: the capture registrations go before the enumerator.
#[derive(Default)]
pub struct Backend {
    capture: Option<Capture>,
    en: Option<IMMDeviceEnumerator>,
    /// Mute states before the last global mute (restored by the next toggle).
    saved: Option<Vec<(String, bool)>>,
}

impl Backend {
    pub fn handle(&mut self, job: Job) {
        match job {
            Job::Start | Job::Reopen => self.open(),
            Job::Rescan => {
                if let Some(c) = self.capture.as_mut() {
                    post(MicEvent::Calls(c.rescan()));
                }
            }
            Job::Toggle => self.toggle(),
            Job::Stop => {
                self.capture = None;
                self.en = None;
            }
        }
    }

    fn open(&mut self) {
        self.capture = None;
        if self.en.is_none() {
            match endpoint::enumerator() {
                Ok(en) => self.en = Some(en),
                Err(e) => {
                    log!("mic: enumerator failed {:?}", e.code());
                    return;
                }
            }
        }
        let Some(en) = &self.en else {
            return;
        };
        match Capture::open(en, session_sink) {
            Ok(mut c) => {
                let states = c.mutes();
                post(MicEvent::State {
                    muted: capture::all_muted(&states),
                    endpoints: states.len(),
                    toggled: false,
                });
                let calls = c.rescan();
                log!(
                    "mic: listeners endpoints={} active_sessions={calls}",
                    states.len()
                );
                post(MicEvent::Calls(calls));
                self.capture = Some(c);
            }
            Err(e) => log!("mic: capture endpoints unavailable {:?}", e.code()),
        }
    }

    fn toggle(&mut self) {
        let Some(c) = &self.capture else {
            return;
        };
        if c.is_empty() {
            return;
        }
        let current = c.mutes();
        let (plan, saved) = capture::toggle_plan(&current, self.saved.as_deref());
        let set = c.set_mutes(&plan);
        self.saved = saved;
        let after = c.mutes();
        let muted = capture::all_muted(&after);
        match set {
            Ok(()) => log!(
                "control: microphone api=IAudioEndpointVolume::SetMute ok endpoints={} muted={muted}",
                after.len()
            ),
            Err(e) => log!(
                "control: microphone api=IAudioEndpointVolume::SetMute hr=0x{:08X} muted={muted}",
                e.code().0 as u32
            ),
        }
        post(MicEvent::State {
            muted,
            endpoints: after.len(),
            toggled: true,
        });
    }
}
