//! The Apps tab's per-app mixer on T2 (Remote Phase 4A): `platform::sessions` while a phone
//! has Apps open, nothing at all otherwise. Session callbacks post `MixerEvent::Signal`; T0
//! asks for one rescan at a time, so a burst of changes costs one read.

use std::collections::HashMap;

use windows::Win32::Media::Audio::IMMDeviceEnumerator;

use super::apps::{MixerApp, MAX_MIXER};
use super::DeckEvent;
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::sessions::RenderSessions;
use crate::platform::{endpoint, procs};

pub enum MixerJob {
    /// Open the default output's sessions (again after a device change) and list them.
    Start,
    Rescan,
    /// Percent.
    Volume(u32, u8),
    Mute(u32, bool),
    /// Release every session, registration and COM object.
    Stop,
}

#[derive(Debug)]
pub enum MixerEvent {
    /// A session appeared, changed or went away: T0 asks for a rescan.
    Signal,
    /// The apps making sound, at most `MAX_MIXER`, playing ones first.
    List(Vec<MixerApp>),
}

fn post(ev: MixerEvent) {
    post_event(AppEvent::Deck(DeckEvent::Mixer(ev)));
}

fn signal() {
    post(MixerEvent::Signal);
}

#[derive(Default)]
pub struct Backend {
    sessions: Option<RenderSessions>,
    en: Option<IMMDeviceEnumerator>,
    /// (name, executable path) per process, read once per process while the tab is open
    /// (at most `sessions::MAX_SESSIONS` entries: pruned to the listed processes).
    names: HashMap<u32, (String, String)>,
}

impl Backend {
    pub fn handle(&mut self, job: MixerJob) {
        match job {
            MixerJob::Start => self.start(),
            MixerJob::Rescan => {
                self.list();
            }
            MixerJob::Volume(pid, v) => {
                if let Some(s) = &self.sessions {
                    s.set_volume(pid, f32::from(v) / 100.0);
                }
            }
            MixerJob::Mute(pid, m) => {
                if let Some(s) = &self.sessions {
                    let n = s.set_mute(pid, m);
                    log!("mixer: mute={m} sessions={n}");
                }
            }
            MixerJob::Stop => {
                let was = self.sessions.is_some();
                self.sessions = None;
                self.en = None;
                self.names = HashMap::new();
                if was {
                    log!("mixer: stopped");
                }
            }
        }
    }

    fn start(&mut self) {
        self.sessions = None;
        if self.en.is_none() {
            match endpoint::enumerator() {
                Ok(en) => self.en = Some(en),
                Err(e) => {
                    log!("mixer: enumerator failed {:?}", e.code());
                    post(MixerEvent::List(Vec::new()));
                    return;
                }
            }
        }
        let Some(en) = &self.en else {
            return;
        };
        match RenderSessions::open(en, signal) {
            Ok(s) => {
                self.sessions = Some(s);
                let n = self.list();
                log!("mixer: started apps={n}");
            }
            Err(e) => {
                log!("mixer: no output sessions {:?}", e.code());
                post(MixerEvent::List(Vec::new()));
            }
        }
    }

    /// Reads the sessions and posts the list; how many apps it has.
    fn list(&mut self) -> usize {
        let Some(s) = self.sessions.as_mut() else {
            return 0;
        };
        let found = s.rescan();
        self.names
            .retain(|pid, _| found.iter().any(|a| a.pid == *pid));
        let mut out: Vec<MixerApp> = found
            .iter()
            .map(|a| {
                let (name, path) = self
                    .names
                    .entry(a.pid)
                    .or_insert_with(|| process_name(a.pid))
                    .clone();
                MixerApp {
                    pid: a.pid,
                    name,
                    path,
                    volume: (a.volume * 100.0).round().clamp(0.0, 100.0) as u8,
                    muted: a.muted,
                    active: a.active,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.active
                .cmp(&a.active)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out.truncate(MAX_MIXER);
        let n = out.len();
        post(MixerEvent::List(out));
        n
    }
}

/// A process's name for the mixer row (its FileDescription, else the executable's name) and
/// its executable path (the icon's source); "App" when Windows will not say.
fn process_name(pid: u32) -> (String, String) {
    let Some(path) = procs::image_path(pid) else {
        return ("App".to_owned(), String::new());
    };
    let stem = std::path::Path::new(&path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut name = procs::file_description(&path).unwrap_or(stem);
    if name.is_empty() {
        name = "App".to_owned();
    }
    let name: String = name.chars().take(40).collect();
    (name, path)
}
