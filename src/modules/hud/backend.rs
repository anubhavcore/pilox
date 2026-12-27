//! T2 half of the system HUD and quick controls: radios, panel brightness (WMI) or DDC/CI,
//! the power-mode watch, and the on-demand reads (headset battery, Night Light, Focus). Event
//! handlers only post a signal or a value (docs/RULES.md §3); T0 asks for the reads.

use super::plan::Toggle;
use super::{HudEvent, SystemReads};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::brightness::{self, Level, PanelBrightness};
use crate::platform::power::{self, ModeWatch, PowerMode};
use crate::platform::radios::{RadioTile, RadioWatch};
use crate::platform::{self, btbattery, system};

pub enum Job {
    Start,
    ReadRadios,
    ReadPower,
    /// Headset battery, Night Light, Focus (read only), and DDC/CI brightness when there is no panel.
    ReadExtras,
    /// Write the level waiting in the brightness slot (latest wins; see `take_brightness`).
    BrightnessWake,
    /// The drag ended or a trim came: drop the writer, read the level back once.
    BrightnessEnd,
    /// Night Light, switched directly with the Settings page as fallback.
    Toggle(Toggle, bool),
    SetRadio(RadioTile, bool),
    SetPower(PowerMode),
    /// A tile with no supported API: its Settings page (`intent` names it in the log).
    OpenSettings {
        intent: &'static str,
        uri: &'static str,
    },
    Stop,
}

fn post(ev: HudEvent) {
    post_event(AppEvent::Hud(ev));
}

fn radio_sink() {
    post(HudEvent::RadioSignal);
}

fn brightness_sink(level: Level) {
    post(HudEvent::Brightness(Some(level)));
}

fn power_sink() {
    post(HudEvent::PowerSignal);
}

/// Field order is drop order: subscriptions go before nothing else depends on them.
#[derive(Default)]
pub struct Backend {
    radios: Option<RadioWatch>,
    panel: Option<PanelBrightness>,
    mode: Option<ModeWatch>,
    /// The last brightness outcome logged and when: a slider drag is one action, so it writes
    /// one line (again only when the outcome changes or after a pause).
    brightness_log: Option<(String, std::time::Instant)>,
    /// Warm only while a slider drag writes; dropped on drag end, trim and stop.
    writer: Option<Writer>,
}

/// A slider drag's cached brightness path.
enum Writer {
    Wmi(brightness::WmiWriter),
    Ddc(brightness::DdcWriter),
}

/// Reads a switched state until it shows `want` (the shell applies some switches a moment
/// later), at most ~1 s. T2 may block.
fn settle_read(want: bool, read: impl Fn() -> Option<bool>) -> Option<bool> {
    let mut state = read();
    for _ in 0..4 {
        if state == Some(want) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        state = read();
    }
    state
}

/// A slider drag sends a level per move; after this pause the next set logs again.
const BRIGHTNESS_LOG_PAUSE: std::time::Duration = std::time::Duration::from_millis(1500);

fn hr(e: &windows::core::Error) -> String {
    format!("0x{:08X}", e.code().0 as u32)
}

impl Backend {
    pub fn handle(&mut self, job: Job) {
        match job {
            Job::Start => self.start(),
            Job::ReadRadios => {
                if let Some(r) = &self.radios {
                    post(HudEvent::Radios(r.states()));
                }
            }
            Job::ReadPower => post(HudEvent::Power(power::current().ok())),
            Job::ReadExtras => {
                let ddc = if self.panel.is_none() {
                    brightness::ddc_read()
                } else {
                    None
                };
                post(HudEvent::Extras(SystemReads {
                    headset: btbattery::lowest(),
                    night_light: system::night_light(),
                    focus: system::focus_on(),
                    ddc_brightness: ddc,
                }));
            }
            Job::BrightnessWake => {
                while let Some(level) = super::take_brightness() {
                    self.write_brightness(level);
                }
            }
            Job::BrightnessEnd => {
                while let Some(level) = super::take_brightness() {
                    self.write_brightness(level);
                }
                self.writer = None;
                let level = match &self.panel {
                    Some(p) => p.read().ok().flatten(),
                    None => brightness::ddc_read(),
                };
                post(HudEvent::BrightnessSettled(level));
            }
            Job::Toggle(t, on) => self.toggle(t, on),
            Job::SetRadio(tile, on) => {
                let name = match tile {
                    RadioTile::Wifi => "wifi",
                    RadioTile::Bluetooth => "bluetooth",
                };
                let result = match &self.radios {
                    Some(r) => match r.set(tile, on) {
                        Ok(true) => Ok(()),
                        Ok(false) => Err("access denied".to_owned()),
                        Err(e) => Err(format!("hr={}", hr(&e))),
                    },
                    None => Err("no radio watch".to_owned()),
                };
                match result {
                    // The tile settles when the radio reports the new state (StateChanged).
                    Ok(()) => log!("control: {name} on={on} api=Radio.SetStateAsync allowed"),
                    Err(why) => {
                        let page = super::plan::radio_page(tile);
                        let opened = platform::appbar::shell_open(page);
                        log!(
                            "control: {name} on={on} api=Radio.SetStateAsync {why}; opened {page} ok={opened}"
                        );
                        post(HudEvent::RadioRefused(tile));
                    }
                }
                if let Some(r) = &self.radios {
                    post(HudEvent::Radios(r.states()));
                }
            }
            Job::SetPower(mode) => {
                let set = power::set(mode);
                let now = power::current().ok();
                match (&set, now) {
                    (Ok(()), Some(m)) if m == mode => log!(
                        "control: power-mode {} api=PowerSetActiveOverlayScheme ok",
                        mode.label()
                    ),
                    _ => {
                        // Read back differs (an OEM plan without overlays, or refused): the
                        // Power page is where the owner can change it.
                        let opened = platform::appbar::shell_open(super::plan::SETTINGS_POWER);
                        log!(
                            "control: power-mode {} api=PowerSetActiveOverlayScheme {} read-back={:?}; opened {} ok={opened}",
                            mode.label(),
                            match &set {
                                Ok(()) => "ok".to_owned(),
                                Err(e) => format!("hr={}", hr(e)),
                            },
                            now.map(PowerMode::label),
                            super::plan::SETTINGS_POWER
                        );
                    }
                }
                post(HudEvent::Power(now));
            }
            Job::OpenSettings { intent, uri } => {
                let ok = platform::appbar::shell_open(uri);
                log!("control: {intent} api=ShellExecute {uri} ok={ok}");
            }
            Job::Stop => {
                self.writer = None;
                self.mode = None;
                self.panel = None;
                self.radios = None;
            }
        }
    }

    /// One brightness write through the drag's warm writer, built on its first write: WMI for
    /// the internal panel; DDC/CI (dxva2) for an external monitor, or when the panel refuses.
    fn write_brightness(&mut self, level: Level) {
        if self.writer.is_none() {
            self.writer = match self.panel.as_ref().map(PanelBrightness::writer) {
                Some(Ok(Some(w))) => Some(Writer::Wmi(w)),
                _ => brightness::DdcWriter::open().map(Writer::Ddc),
            };
        }
        let outcome = match (&self.writer, &self.panel) {
            (Some(Writer::Wmi(w)), Some(p)) => match p.write(w, level) {
                Ok(()) => "api=WmiSetBrightness ok".to_owned(),
                Err(e) => match brightness::DdcWriter::open() {
                    Some(d) if d.write(level) => {
                        self.writer = Some(Writer::Ddc(d));
                        format!("api=WmiSetBrightness hr={} then api=DDC/CI ok", hr(&e))
                    }
                    _ => format!("api=WmiSetBrightness hr={} DDC/CI none", hr(&e)),
                },
            },
            (Some(Writer::Ddc(d)), _) if d.write(level) => "api=DDC/CI ok".to_owned(),
            (Some(Writer::Ddc(_)), _) => "api=DDC/CI failed".to_owned(),
            _ => "api=DDC/CI failed (no WMI panel either)".to_owned(),
        };
        let now = std::time::Instant::now();
        let quiet = self
            .brightness_log
            .as_ref()
            .is_some_and(|(o, at)| *o == outcome && now.duration_since(*at) < BRIGHTNESS_LOG_PAUSE);
        if !quiet {
            log!("control: brightness level={level} {outcome}");
        }
        self.brightness_log = Some((outcome, now));
    }

    /// Night Light (CloudStore blob, undocumented): read back, and its Settings page opens
    /// when the state did not change.
    fn toggle(&mut self, t: Toggle, on: bool) {
        let Toggle::NightLight = t;
        let how = match system::set_night_light(on) {
            Ok(()) => Ok("api=CloudStore blob written".to_owned()),
            Err(system::NightLightError::Write(code)) => {
                Err(format!("api=CloudStore blob write error={code}"))
            }
            Err(e) => Err(format!("api=CloudStore blob {e:?}")),
        };
        let state = settle_read(on, system::night_light);
        let (name, page) = ("night-light", super::plan::SETTINGS_NIGHT_LIGHT);
        match how {
            Ok(how) if state == Some(on) => log!("control: {name} on={on} {how} read-back ok"),
            how => {
                let opened = platform::appbar::shell_open(page);
                let how = how.unwrap_or_else(|e| e);
                log!(
                    "control: {name} on={on} {how} read-back={state:?}; opened {page} ok={opened}"
                );
            }
        }
        post(HudEvent::Toggled(t, state));
    }

    fn start(&mut self) {
        match RadioWatch::open(radio_sink) {
            Ok(r) => {
                post(HudEvent::Radios(r.states()));
                self.radios = Some(r);
            }
            Err(e) => log!("hud: radios unavailable {:?}", e.code()),
        }
        match PanelBrightness::open(brightness_sink) {
            Ok(Some(p)) => {
                post(HudEvent::Brightness(p.read().ok().flatten()));
                self.panel = Some(p);
            }
            Ok(None) => log!("hud: no WMI brightness panel"),
            Err(e) => log!("hud: brightness unavailable {:?}", e.code()),
        }
        match ModeWatch::register(power_sink) {
            Ok(m) => self.mode = Some(m),
            Err(e) => log!("hud: power mode watch unavailable {:?}", e.code()),
        }
        post(HudEvent::Power(power::current().ok()));
        log!(
            "hud: listeners radios={} brightness={} power={}",
            self.radios.is_some(),
            self.panel.is_some(),
            self.mode.is_some()
        );
    }
}
