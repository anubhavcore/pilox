//! System HUD and quick controls (ARCHITECTURE §9.8). T0 keeps the last known system state
//! (volume, brightness, radios, power mode, batteries, Night Light, Focus) for the Controls view
//! and turns changes into HUD alerts (1.6 s, repeats coalesced by the app). Everything slow or
//! blocking runs in `backend` on T2. Nothing polls: values arrive from OS callbacks or are read
//! when the Controls view opens or an audio device changes.

pub mod backend;
pub mod plan;

use std::sync::atomic::{AtomicU16, Ordering};

use windows::core::Result;

use super::{Ctx, Module, ModuleId};
use crate::event::AppEvent;
use crate::platform::brightness::Level;
use crate::platform::endpoint::VolumeState;
use crate::platform::power::PowerMode;
use crate::platform::radios::{RadioStates, RadioTile};
use crate::worker::Job;

/// HUD alert time (ARCHITECTURE §9.8).
pub const ALERT_MS: u32 = 1600;
/// Volume changes smaller than this (rounding noise of the endpoint) do not raise an alert.
const VOLUME_EPS: f32 = 0.004;

/// Values read on demand (T2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemReads {
    pub headset: Option<u8>,
    pub night_light: Option<bool>,
    pub focus: Option<bool>,
    pub ddc_brightness: Option<Level>,
}

#[derive(Debug)]
pub enum HudEvent {
    RadioSignal,
    PowerSignal,
    Brightness(Option<Level>),
    Radios(RadioStates),
    Power(Option<PowerMode>),
    Extras(SystemReads),
    /// Switching a radio was refused (the radio access setting or the radio): its Settings
    /// page opened, the tile shows the real state again.
    RadioRefused(RadioTile),
    /// A slider drag ended (or a trim): its writer was dropped and the level read back once.
    BrightnessSettled(Option<Level>),
    /// A direct switch finished: the state read back afterwards (None when unreadable).
    Toggled(plan::Toggle, Option<bool>),
}

/// The latest brightness a slider drag asked for and T2 has not written yet; `EMPTY` when
/// none. Latest wins: intermediate levels are overwritten here, never queued.
static BRIGHTNESS_SLOT: AtomicU16 = AtomicU16::new(EMPTY);
const EMPTY: u16 = u16::MAX;

/// Stores `level` as the one to write; true when the slot was empty, so the caller must wake
/// T2 (otherwise a wake is already queued and will pick this level up).
fn offer_brightness(level: Level) -> bool {
    BRIGHTNESS_SLOT.swap(u16::from(level), Ordering::AcqRel) == EMPTY
}

/// T2: the level to write next, emptying the slot.
pub fn take_brightness() -> Option<Level> {
    let v = BRIGHTNESS_SLOT.swap(EMPTY, Ordering::AcqRel);
    (v != EMPTY).then(|| v.min(100) as Level)
}

/// What an alert shows.
#[derive(Clone, Debug, PartialEq)]
pub enum HudAlert {
    Volume {
        level: f32,
        muted: bool,
    },
    Brightness(Level),
    Mic {
        muted: bool,
    },
    /// A line of text with the glyph that says what it is about.
    Text(Note, String),
}

/// What a text alert is about; it picks the glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    Done,
    /// An agent waits for the owner.
    Ask,
    Bell,
    Copy,
    Camera,
    Phone,
    Info,
    Warn,
    Headphones,
    Charging,
    Calendar,
}

/// "WH-1000XM5 · 80%". Pure.
pub fn with_level(what: &str, level: Option<u8>) -> String {
    match level {
        Some(l) => format!("{what} \u{00B7} {l}%"),
        None => what.to_owned(),
    }
}

/// The alert a volume change raises; none for the first reading or a change below noise. Pure.
pub fn volume_alert(prev: Option<VolumeState>, new: Option<VolumeState>) -> Option<HudAlert> {
    let (p, n) = (prev?, new?);
    if p.muted != n.muted || (p.scalar - n.scalar).abs() >= VOLUME_EPS {
        Some(HudAlert::Volume {
            level: n.scalar,
            muted: n.muted,
        })
    } else {
        None
    }
}

/// The alert a brightness change raises; none for the first reading. Pure.
pub fn brightness_alert(prev: Option<Level>, new: Option<Level>) -> Option<HudAlert> {
    match (prev, new) {
        (Some(p), Some(n)) if p != n => Some(HudAlert::Brightness(n)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HudState {
    pub volume: Option<VolumeState>,
    pub brightness: Option<Level>,
    pub radios: RadioStates,
    pub power: Option<PowerMode>,
    pub reads: SystemReads,
}

pub struct HudModule {
    pub state: HudState,
    /// Radio switches not reported yet: [Wi-Fi, Bluetooth].
    pub pending: [Option<plan::Pending>; 2],
    /// Direct switches T2 has not finished, in `Toggle::slot` order.
    pub toggles: [Option<plan::Pending>; 1],
    /// A slider drag wrote brightness and its writer has not been released yet: WMI echoes
    /// of the intermediate levels are ignored until the read-back settles it.
    brightness_session: bool,
}

fn radio_slot(t: RadioTile) -> usize {
    match t {
        RadioTile::Wifi => 0,
        RadioTile::Bluetooth => 1,
    }
}

impl HudModule {
    pub fn new() -> Self {
        Self {
            state: HudState::default(),
            pending: [None, None],
            toggles: [None; 1],
            brightness_session: false,
        }
    }

    /// A Controls tile click: runs its plan (radios, direct switches and Settings pages
    /// through T2) and returns it; `Plan::Mic` is the app's to run (the mic module owns the
    /// endpoint).
    pub fn click(&mut self, ctx: &Ctx, tile: plan::Tile, battery: bool) -> plan::Plan {
        let states = [self.state.reads.night_light];
        let p = plan::plan(
            tile,
            self.state.radios,
            self.pending,
            self.toggles,
            states,
            battery,
        );
        match p {
            plan::Plan::Toggle(t, on) => {
                self.toggles[t.slot()] = Some(plan::Pending {
                    on,
                    since: std::time::Instant::now(),
                });
                ctx.worker.send(Job::Hud(backend::Job::Toggle(t, on)));
            }
            plan::Plan::Radio(t, on) => {
                self.pending[radio_slot(t)] = Some(plan::Pending {
                    on,
                    since: std::time::Instant::now(),
                });
                ctx.worker.send(Job::Hud(backend::Job::SetRadio(t, on)));
            }
            plan::Plan::Settings(uri) => {
                ctx.worker.send(Job::Hud(backend::Job::OpenSettings {
                    intent: plan::intent_name(tile),
                    uri,
                }));
            }
            plan::Plan::Mic | plan::Plan::Wait => {}
        }
        p
    }

    /// Night Light set from a phone's System tab (Remote Phase 5B): the same T2 switch as the
    /// Controls tile, to a state rather than a flip.
    pub fn set_night_light(&mut self, ctx: &Ctx, on: bool) {
        let t = plan::Toggle::NightLight;
        self.toggles[t.slot()] = Some(plan::Pending {
            on,
            since: std::time::Instant::now(),
        });
        ctx.worker.send(Job::Hud(backend::Job::Toggle(t, on)));
    }

    /// Clears the pending switches the radios have reported (or that waited too long).
    pub fn settle_pending(&mut self) {
        let now = std::time::Instant::now();
        let r = self.state.radios;
        self.pending[0] = plan::settle(self.pending[0], r.wifi, now);
        self.pending[1] = plan::settle(self.pending[1], r.bluetooth, now);
        // T2 always reports a direct switch; this only guards against a lost report.
        for t in &mut self.toggles {
            *t = plan::settle(*t, None, now);
        }
    }

    /// A render-volume reading; returns the alert it raises.
    pub fn on_volume(&mut self, v: Option<VolumeState>) -> Option<HudAlert> {
        let alert = volume_alert(self.state.volume, v);
        self.state.volume = v;
        alert
    }

    /// Returns the alert the event raises, if any.
    pub fn on_hud(&mut self, ev: HudEvent, ctx: &Ctx) -> Option<HudAlert> {
        match ev {
            HudEvent::RadioSignal => {
                ctx.worker.send(Job::Hud(backend::Job::ReadRadios));
                None
            }
            HudEvent::PowerSignal => {
                ctx.worker.send(Job::Hud(backend::Job::ReadPower));
                None
            }
            // The echo of a level the drag already moved past: the slider keeps the pointer's.
            HudEvent::Brightness(_) if self.brightness_session => None,
            HudEvent::BrightnessSettled(b) => {
                self.brightness_session = false;
                if b.is_some() {
                    self.state.brightness = b;
                }
                None
            }
            HudEvent::Toggled(t, state) => {
                self.toggles[t.slot()] = None;
                match t {
                    plan::Toggle::NightLight => self.state.reads.night_light = state,
                }
                None
            }
            HudEvent::Brightness(b) => {
                let alert = brightness_alert(self.state.brightness, b);
                if b.is_some() {
                    self.state.brightness = b;
                }
                alert
            }
            HudEvent::Radios(r) => {
                self.state.radios = r;
                self.settle_pending();
                None
            }
            HudEvent::RadioRefused(t) => {
                self.pending[radio_slot(t)] = None;
                None
            }
            HudEvent::Power(p) => {
                self.state.power = p;
                None
            }
            HudEvent::Extras(r) => {
                if self.state.brightness.is_none() {
                    self.state.brightness = r.ddc_brightness;
                }
                self.state.reads = r;
                None
            }
        }
    }

    /// The Controls view opened: refresh what has no change event.
    pub fn controls_opened(&self, ctx: &Ctx) {
        ctx.worker.send(Job::Hud(backend::Job::ReadExtras));
    }

    /// A slider move: latest level wins (`BRIGHTNESS_SLOT`), so a fast drag never builds a
    /// backlog on T2.
    pub fn set_brightness(&mut self, ctx: &Ctx, level: Level) {
        self.state.brightness = Some(level);
        self.brightness_session = true;
        if offer_brightness(level) {
            ctx.worker.send(Job::Hud(backend::Job::BrightnessWake));
        }
    }

    /// The brightness drag ended (or a trim arrived): T2 releases its writer and reads the
    /// level back once. Nothing to do when no drag wrote since the last release.
    pub fn brightness_drag_end(&self, ctx: &Ctx) {
        if self.brightness_session {
            ctx.worker.send(Job::Hud(backend::Job::BrightnessEnd));
        }
    }

    pub fn set_power(&self, ctx: &Ctx, mode: PowerMode) {
        ctx.worker.send(Job::Hud(backend::Job::SetPower(mode)));
    }
}

impl Module for HudModule {
    fn id(&self) -> ModuleId {
        ModuleId::Hud
    }

    fn start(&mut self, ctx: &Ctx) -> Result<()> {
        ctx.worker.send(Job::Hud(backend::Job::Start));
        Ok(())
    }

    fn on_event(&mut self, ev: &AppEvent, ctx: &Ctx) {
        // A headset connecting or leaving is an audio device change: its battery is read then,
        // never on a timer.
        if matches!(ev, AppEvent::AudioDevices) {
            ctx.worker.send(Job::Hud(backend::Job::ReadExtras));
        }
        if matches!(ev, AppEvent::Trim) {
            self.brightness_drag_end(ctx);
        }
    }

    fn stop(&mut self, ctx: &Ctx) {
        ctx.worker.send(Job::Hud(backend::Job::Stop));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(scalar: f32, muted: bool) -> Option<VolumeState> {
        Some(VolumeState { scalar, muted })
    }

    #[test]
    fn volume_alerts_only_on_real_changes() {
        assert_eq!(volume_alert(None, v(0.5, false)), None, "first reading");
        assert_eq!(volume_alert(v(0.5, false), v(0.502, false)), None, "noise");
        assert_eq!(
            volume_alert(v(0.5, false), v(0.52, false)),
            Some(HudAlert::Volume {
                level: 0.52,
                muted: false
            })
        );
        assert_eq!(
            volume_alert(v(0.5, false), v(0.5, true)),
            Some(HudAlert::Volume {
                level: 0.5,
                muted: true
            })
        );
        assert_eq!(volume_alert(v(0.5, false), None), None, "device gone");
    }

    #[test]
    fn brightness_slot_keeps_only_the_latest_level() {
        assert_eq!(take_brightness(), None);
        assert!(offer_brightness(10), "empty slot: wake T2");
        assert!(!offer_brightness(20), "wake already queued");
        assert!(!offer_brightness(30));
        assert_eq!(take_brightness(), Some(30), "intermediate levels dropped");
        assert_eq!(take_brightness(), None);
        assert!(offer_brightness(40), "drained: the next move wakes again");
        assert_eq!(take_brightness(), Some(40));
    }

    #[test]
    fn brightness_alerts_only_on_change() {
        assert_eq!(brightness_alert(None, Some(40)), None);
        assert_eq!(brightness_alert(Some(40), Some(40)), None);
        assert_eq!(
            brightness_alert(Some(40), Some(55)),
            Some(HudAlert::Brightness(55))
        );
        assert_eq!(brightness_alert(Some(40), None), None);
    }
}
