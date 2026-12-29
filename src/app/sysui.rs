//! The app's Phase 4 routing (ARCHITECTURE §9.7, §9.8, §9.12, §9.14): HUD alerts, the Controls
//! view state, the mic toggle and call timer, the notification mirror and the tool overlays.
//! Every timer here is one-shot and exists only while what it feeds is visible.

use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::capture::{CaptureEvent, CaptureKind};
use crate::modules::hud::{self, HudAlert, HudEvent, Note};
use crate::modules::mic::MicEvent;
use crate::modules::notifications::{self, NotifEvent};
use crate::modules::Ctx;
use crate::platform::overlay::{ToolKind, ToolResult};
use crate::platform::{brightness, system, window};
use crate::render::card::Tab;
use crate::render::controls_view::{
    ControlTarget, ControlTile, ControlsState, TileState, SLIDER_INDEX,
};
use crate::render::island::{SLIDER_BRIGHTNESS, SLIDER_VOLUME};
use crate::render::notif_view::ROWS;

use super::{App, TIMER_ALERT, TIMER_CALL, TIMER_RADIO};

/// The call-timer label ticks once a second while the Controls view shows it.
const CALL_MS: u32 = 1000;
/// `--demo --scenario mic|tools` step codes (DEMO_MIC_STEPS, DEMO_TOOLS_STEPS).
pub const STEP_MIC_TOGGLE: u8 = 10;
pub const STEP_SNIP_OPEN: u8 = 20;
pub const STEP_SNIP_DONE: u8 = 21;
pub const STEP_EYE_OPEN: u8 = 30;
pub const STEP_EYE_DONE: u8 = 31;
/// `--demo --scenario capture` step codes (DEMO_CAPTURE_STEPS).
pub const STEP_SHOT: u8 = 40;
pub const STEP_REGION_OPEN: u8 = 41;
pub const STEP_REGION_DONE: u8 = 42;
pub const STEP_REGION_CANCEL: u8 = 43;
/// `--demo --scenario record` step codes (DEMO_RECORD_STEPS): the Record tile, the pill tap.
pub const STEP_REC_TOGGLE: u8 = 44;
pub const STEP_REC_TAP: u8 = 45;
/// `--demo --scenario hud`: the brightness HUD at 60 %, as a brightness key would raise it.
pub const STEP_HUD_BRIGHTNESS: u8 = 46;

/// Battery glyph for a level (Segoe Fluent Battery0..Battery10, charging variants). Pure.
pub fn battery_glyph(percent: u8, charging: bool) -> char {
    let step = u32::from(percent.min(100)) / 10;
    let code = match (charging, step) {
        (false, 10) => 0xE83F,
        (false, s) => 0xE850 + s,
        (true, 10) => 0xEA93,
        (true, s) => 0xE85A + s,
    };
    char::from_u32(code).unwrap_or('\u{E996}')
}

/// One shot after an audio device change (`audio_changed`).
pub(super) const TIMER_ARRIVAL: usize = 46;
const ARRIVAL_MS: u32 = 1500;
/// How long the headphones and charger pop-ups stay.
const CONNECT_MS: u32 = 2600;

impl App {
    fn sys_ctx(&self) -> Ctx<'_> {
        Ctx {
            worker: &self.worker,
        }
    }

    fn controls_visible(&self) -> bool {
        self.state == IslandState::Expanded && self.island.tab() == Tab::Controls
    }

    /// Shows a HUD alert over the resting pill; repeats while it shows only update it and
    /// re-arm its timer (ARCHITECTURE §9.8: repeats coalesced).
    pub(super) fn hud_alert(&mut self, a: HudAlert, ms: u32) {
        if !matches!(self.state, IslandState::Compact | IslandState::Alert) || self.hover.inside {
            return;
        }
        // A pending permission card is never replaced (Step 8): the alert is dropped.
        if self.pending_ask.is_some() {
            return;
        }
        // Nor is a reminder: this alert's short time would take it away unread.
        if self.modules.reminders.firing.is_some() {
            return;
        }
        let own = matches!(
            a,
            HudAlert::Volume { .. }
                | HudAlert::Brightness(_)
                | HudAlert::Mic { .. }
                | HudAlert::Text(Note::Headphones | Note::Charging, _)
        );
        if own && !self.peek_ok(crate::modules::focus::PeekKind::Hud) {
            return;
        }
        self.content.alert_agent = false;
        self.content.alert_reminder = false;
        self.event_card = None;
        // A new alert replaces an agent's: a click no longer focuses that agent.
        self.agent_alert = None;
        match &a {
            HudAlert::Volume { level, muted } => {
                log!(
                    "hud: alert volume {:.0}{}",
                    level * 100.0,
                    if *muted { " muted" } else { "" }
                )
            }
            HudAlert::Brightness(b) => log!("hud: alert brightness {b}"),
            HudAlert::Mic { muted } => log!("hud: alert mic muted={muted}"),
            HudAlert::Text(n, _) => {
                log!("hud: alert text");
                if *n == Note::Warn {
                    self.mochi_moment(crate::render::mochi::Moment::Oops);
                }
            }
        }
        let scale = self.layout.scale;
        if let Err(e) = self.content.hud.show(&self.shaper, &a, scale) {
            log!("hud view: {:?}", e.code());
        }
        self.content.alert_hud = true;
        self.fit_pill();
        self.alert_ms = ms;
        if self.state == IslandState::Alert {
            window::set_timer(&self.proxy, TIMER_ALERT, ms);
            self.start_animation();
        } else {
            self.apply_intent(Intent::Alert);
        }
    }

    pub(super) fn on_hud(&mut self, ev: HudEvent) {
        let alert = {
            let ctx = Ctx {
                worker: &self.worker,
            };
            self.modules.hud.on_hud(ev, &ctx)
        };
        let st = self.modules.hud.state;
        let level = st.brightness.map_or(0.0, |b| f32::from(b) / 100.0);
        if self.drag != Some(super::Drag::Slider(0))
            && self.island.set_slider(SLIDER_BRIGHTNESS, level, false)
        {
            self.start_animation();
        }
        if let Some(p) = st.power {
            if self.island.set_segment(p.index()) {
                self.start_animation();
            }
        }
        if let Some(a) = alert {
            self.hud_alert(a, hud::ALERT_MS);
        }
        self.refresh_controls();
    }

    /// The render volume changed: HUD alert and the Controls slider/label.
    pub(super) fn hud_volume(&mut self, v: Option<crate::platform::endpoint::VolumeState>) {
        if let Some(a) = self.modules.hud.on_volume(v) {
            self.hud_alert(a, hud::ALERT_MS);
        }
        self.refresh_controls();
    }

    pub(super) fn on_mic(&mut self, ev: MicEvent) {
        let u = {
            let ctx = Ctx {
                worker: &self.worker,
            };
            self.modules.mic.on_mic(ev, &ctx)
        };
        if let Some(muted) = u.alert {
            self.hud_alert(HudAlert::Mic { muted }, hud::ALERT_MS);
        }
        if u.changed {
            self.refresh_controls();
            self.draw_stream();
            self.update_call_timer();
            self.deck_publish_apps(false);
        }
    }

    pub(super) fn mic_toggle(&mut self) {
        let ctx = self.sys_ctx();
        self.modules.mic.toggle(&ctx);
    }

    pub(super) fn on_notifications(&mut self, ev: NotifEvent) {
        let toast = {
            let ctx = Ctx {
                worker: &self.worker,
            };
            self.modules.notifications.on_notif(ev, &ctx)
        };
        let toast = toast.filter(|_| self.peek_ok(crate::modules::focus::PeekKind::Notification));
        if let Some(t) = toast {
            log!("notifications: toast");
            let text = if t.app.is_empty() {
                t.title
            } else {
                format!("{}: {}", t.app, t.title)
            };
            self.hud_alert(HudAlert::Text(Note::Bell, text), notifications::ALERT_MS);
        }
        self.refresh_notifications();
        self.settings_refresh();
    }

    pub(super) fn refresh_notifications(&mut self) {
        let m = &self.modules.notifications;
        let newest: Vec<_> = m.archive.iter().rev().take(ROWS).collect();
        let availability = m.availability.clone();
        let r = self.content.notif.set(&self.shaper, &availability, &newest);
        if let Err(e) = r {
            log!("notifications view: {:?}", e.code());
        }
    }

    pub(super) fn open_tool(&mut self, kind: ToolKind) {
        self.modules.tools.open(kind);
    }

    pub(super) fn on_tool_done(&mut self, r: ToolResult) {
        let owner = self.proxy.hwnd();
        let alert = {
            let ctx = Ctx {
                worker: &self.worker,
            };
            self.modules.tools.done(r, owner, &ctx)
        };
        if let Some(a) = alert {
            self.hud_alert(a, hud::ALERT_MS);
        }
        // The overlay covered the screen: the shell may still report a full-screen
        // application for a moment, so game mode looks again once that has settled.
        self.settle_foreground();
    }

    /// Screenshot / Region tile (or `--demo`): one grab of the pill's monitor on T2. Every
    /// Pilox window is excluded from capture until the frame is back.
    pub(super) fn capture_start(&mut self, kind: CaptureKind) {
        let Some(monitor) = crate::platform::wgc::monitor_of(self.surface.raw()) else {
            log!("capture: no monitor for the pill");
            return;
        };
        let started = {
            let ctx = Ctx {
                worker: &self.worker,
            };
            self.modules.capture.begin(kind, monitor, &ctx)
        };
        if started {
            self.apply_capture_exclusion();
            self.draw_stream();
        }
    }

    /// The Record tile (or `--demo`): starts the native recording, or stops a running one.
    pub(super) fn record_toggle(&mut self) {
        if self.modules.capture.recording() {
            self.record_stop();
            return;
        }
        let Some(monitor) = crate::platform::wgc::monitor_of(self.surface.raw()) else {
            log!("record: no monitor for the pill");
            return;
        };
        if self
            .modules
            .capture
            .rec_start(monitor.0, self.settings.record_audio)
        {
            self.apply_capture_exclusion();
            self.draw_stream();
        }
    }

    fn record_stop(&mut self) {
        self.modules.capture.rec_stop();
        self.draw_stream();
    }

    /// A click on the resting pill (pointer or `--demo`): while recording it stops the
    /// recording instead of opening the card. True when it did.
    pub(super) fn pill_tap(&mut self) -> bool {
        if crate::intent::stops_recording(self.state, self.modules.capture.recording()) {
            self.record_stop();
            return true;
        }
        false
    }

    /// During a grab or a recording every Pilox window is left out of captures; afterwards the
    /// surface goes back to the owner's "exclude from capture" setting and the others to none.
    pub(super) fn apply_capture_exclusion(&mut self) {
        let grab = self.modules.capture.excluding();
        let surface = self.surface_excluded();
        for (w, on) in std::iter::once((Some(&self.surface), surface))
            .chain([
                (Some(&self.proxy), grab),
                (Some(&self.widget_win), grab || self.panes_excluded()),
            ])
            .chain(std::iter::once((
                self.dock.as_ref().map(|d| &d.window),
                grab || self.dock_excluded(),
            )))
            .chain(std::iter::once((
                self.settings_win.as_ref().map(|s| &s.window),
                self.settings_excluded(),
            )))
        {
            if let Some(w) = w {
                let on = on && !crate::platform::wgc::filmed();
                if let Err(e) = window::set_capture_excluded(w, on) {
                    log!("capture: display affinity refused {:?}", e.code());
                }
            }
        }
        self.applied_capture = Some(surface);
    }

    pub(super) fn on_capture(&mut self, ev: CaptureEvent) {
        let owner = self.proxy.hwnd();
        let snip = matches!(ev, CaptureEvent::Snip(_));
        let rec_done = matches!(
            ev,
            CaptureEvent::RecStopped { .. } | CaptureEvent::RecFailed(_)
        );
        let now = self.now_ms();
        let note = {
            let ctx = Ctx {
                worker: &self.worker,
            };
            match ev {
                CaptureEvent::Frame(r) => self.modules.capture.frame(r, owner, &ctx),
                CaptureEvent::Snip(r) => self.modules.capture.snip(r, owner, &ctx),
                ev => self.modules.capture.rec_event(&ev, now),
            }
        };
        if !snip {
            self.apply_capture_exclusion();
        }
        if let Some(n) = note {
            let bad = n.ends_with("failed") || n.ends_with("unavailable");
            let note = if bad { Note::Warn } else { Note::Camera };
            self.hud_alert(HudAlert::Text(note, n.to_owned()), hud::ALERT_MS);
        }
        if rec_done {
            // The encoder and capture stack paged in a lot; give the pages back.
            self.worker.send(crate::worker::Job::TrimWorkingSet);
        }
        self.refresh_rec();
        self.draw_stream();
        if snip {
            // The overlay covered the screen (as for the snip tool).
            self.settle_foreground();
        }
    }

    /// `--demo --scenario mic|tools`: the same intents the hotkeys fire, and the pointer's
    /// completion of a tool at fixed overlay-local pixels.
    pub(super) fn demo_system(&mut self, step: u8) {
        log!("demo system step {step}");

        match step {
            STEP_MIC_TOGGLE => self.mic_toggle(),
            STEP_SNIP_OPEN => self.open_tool(ToolKind::Snip),
            STEP_SNIP_DONE => self.modules.tools.demo_complete((100, 100), (300, 200)),
            STEP_EYE_OPEN => self.open_tool(ToolKind::Eyedropper),
            STEP_EYE_DONE => self.modules.tools.demo_complete((150, 150), (150, 150)),
            STEP_SHOT => self.capture_start(CaptureKind::Screen),
            STEP_REGION_OPEN => self.capture_start(CaptureKind::Region),
            STEP_REGION_DONE => self.modules.capture.demo_complete((100, 100), (300, 200)),
            STEP_REGION_CANCEL => self.modules.capture.demo_cancel(),
            STEP_REC_TOGGLE => self.record_toggle(),
            STEP_REC_TAP if !self.pill_tap() => log!("demo: pill tap did not stop a recording"),
            STEP_HUD_BRIGHTNESS => {
                if self.island.set_slider(SLIDER_BRIGHTNESS, 0.6, false) {
                    self.start_animation();
                }
                self.hud_alert(HudAlert::Brightness(60), hud::ALERT_MS);
            }
            _ => {}
        }
    }

    /// A click or press on the Controls view.
    pub(super) fn control_target(&mut self, t: ControlTarget) {
        match t {
            ControlTarget::Slider(i, level) => self.set_control_slider(i, level),
            ControlTarget::Tile(t) => self.control_tile(t),
            ControlTarget::Power(mode) => {
                if self.island.set_segment(mode.index()) {
                    self.start_animation();
                }
                let ctx = self.sys_ctx();
                self.modules.hud.set_power(&ctx, mode);
            }
        }
    }

    /// A tile click: every tile does something (Phase 9.1). Radios switch through T2 and show
    /// "Turning on…" at once; tiles with no supported API open their Settings page.
    pub(super) fn control_tile(&mut self, t: ControlTile) {
        use crate::modules::hud::plan::{intent_name, Plan, Tile, PENDING_MAX};
        let tile = match t {
            ControlTile::Wifi => Tile::Wifi,
            ControlTile::Bluetooth => Tile::Bluetooth,
            ControlTile::NightLight => Tile::NightLight,
            ControlTile::Focus => Tile::Focus,
            ControlTile::Mute => Tile::Mic,
            ControlTile::Battery => Tile::Battery,
        };
        let battery = self.battery.is_some();
        let plan = {
            let ctx = Ctx {
                worker: &self.worker,
            };
            self.modules.hud.click(&ctx, tile, battery)
        };
        match plan {
            Plan::Mic => self.mic_toggle(),
            Plan::Radio(..) | Plan::Toggle(..) => {
                self.refresh_controls();
                // One shot while a switch is pending: the tile stops waiting after
                // PENDING_MAX even if the radio never reports.
                window::set_timer(
                    &self.proxy,
                    TIMER_RADIO,
                    PENDING_MAX.as_millis() as u32 + 100,
                );
            }
            Plan::Wait => log!("control: {} still switching", intent_name(tile)),
            Plan::Settings(_) => {}
        }
    }

    /// The pending-radio timer: whatever the radios reported, the tiles show it now.
    pub(super) fn on_radio_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_RADIO);
        self.modules.hud.settle_pending();
        self.refresh_controls();
    }

    /// Slider 0 (brightness) or 1 (volume) under the pointer.
    pub(super) fn set_control_slider(&mut self, i: usize, level: f32) {
        match SLIDER_INDEX.get(i) {
            Some(&SLIDER_VOLUME) => self.set_volume(level),
            Some(&SLIDER_BRIGHTNESS) => {
                if self.modules.hud.state.brightness.is_none() {
                    return;
                }
                if self.island.set_slider(SLIDER_BRIGHTNESS, level, true) {
                    self.start_animation();
                }
                let ctx = Ctx {
                    worker: &self.worker,
                };
                self.modules
                    .hud
                    .set_brightness(&ctx, brightness::level_for(level));
            }
            _ => {}
        }
    }

    /// Rebuilds the Controls texts and fills from the current state (not from the tick).
    pub(super) fn refresh_controls(&mut self) {
        use crate::modules::hud::plan;
        let st = self.modules.hud.state;
        let r = st.radios;
        let pending = self.modules.hud.pending;
        let wifi = plan::radio_tile(r.wifi, pending[0]);
        let bluetooth = plan::radio_tile(r.bluetooth, pending[1]);
        let toggles = self.modules.hud.toggles;
        let night = plan::radio_tile(st.reads.night_light, toggles[0]);
        let focus = plan::radio_tile(st.reads.focus, None);
        let battery = self.battery.map(system::Battery::level);
        let (battery_glyph_c, battery_state) = match (battery, st.reads.headset) {
            (Some((p, c)), _) => (battery_glyph(p, c), plan::battery_label(battery)),
            (None, Some(h)) => ('\u{E7F6}', format!("Headset {h}%")),
            (None, None) => ('\u{E996}', plan::battery_label(None)),
        };
        let mic = &self.modules.mic;
        let mic_on = (mic.endpoints > 0).then_some(!mic.muted);
        let state = ControlsState {
            brightness: st.brightness,
            volume: st.volume.map(|v| {
                if v.muted {
                    0
                } else {
                    (v.scalar * 100.0).round() as u8
                }
            }),
            tiles: [
                TileState {
                    on: wifi.0,
                    glyph: if r.airplane() { '\u{E709}' } else { '\u{E701}' },
                    name: "Wi-Fi",
                    state: if r.airplane() && pending[0].is_none() {
                        "Airplane mode".to_owned()
                    } else {
                        wifi.1
                    },
                },
                TileState {
                    on: bluetooth.0,
                    glyph: '\u{E702}',
                    name: "Bluetooth",
                    state: bluetooth.1,
                },
                TileState {
                    on: night.0,
                    glyph: '\u{E708}',
                    name: "Night light",
                    state: night.1,
                },
                TileState {
                    on: focus.0,
                    glyph: '\u{E7ED}',
                    name: "Focus",
                    state: focus.1,
                },
                TileState {
                    on: mic_on,
                    glyph: if mic.muted { '\u{EC54}' } else { '\u{E720}' },
                    name: "Microphone",
                    state: mic.label(),
                },
                TileState {
                    // Full opacity like the other tiles, never accent-filled: a status tile.
                    on: Some(false),
                    glyph: battery_glyph_c,
                    name: "Battery",
                    state: battery_state,
                },
            ],
            power: st.power,
        };
        if let Err(e) = self.content.controls.set_state(&self.shaper, &state) {
            log!("controls view: {:?}", e.code());
        }
    }

    /// The Controls view became visible or hidden: refresh what has no event, run the call
    /// timer only while it is shown.
    pub(super) fn system_view_changed(&mut self, was_visible: bool) {
        let visible = self.controls_visible();
        if visible && !was_visible {
            let ctx = self.sys_ctx();
            self.modules.hud.controls_opened(&ctx);
            self.battery = system::battery();
            self.refresh_controls();
        }
        self.update_call_timer();
    }

    pub(super) fn update_call_timer(&mut self) {
        let stream = self.state == IslandState::Expanded && self.island.tab() == Tab::Stream;
        let want = (self.controls_visible() || stream) && self.modules.mic.call_since.is_some();
        if want && !self.call_timer {
            self.call_timer = window::set_timer(&self.proxy, TIMER_CALL, CALL_MS);
        } else if !want && self.call_timer {
            window::kill_timer(&self.proxy, TIMER_CALL);
            self.call_timer = false;
        }
    }

    pub(super) fn on_call_timer(&mut self) {
        self.call_timer = false;
        self.refresh_controls();
        self.draw_stream();
        self.update_call_timer();
    }

    /// The audio devices changed: once they settle (a headset brings two of them, and its
    /// battery a moment later), T2 looks for new headphones.
    pub(super) fn audio_changed(&mut self) {
        window::set_timer(&self.proxy, TIMER_ARRIVAL, ARRIVAL_MS);
    }

    pub(super) fn on_arrival_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_ARRIVAL);
        self.worker.send(crate::worker::Job::AudioArrivals);
    }

    pub(super) fn on_headphones(&mut self, name: &str, level: Option<u8>) {
        self.mochi_moment(crate::render::mochi::Moment::Listening);
        let text = hud::with_level(name, level);
        self.hud_alert(HudAlert::Text(Note::Headphones, text), CONNECT_MS);
    }

    /// WM_POWERBROADCAST power-status change: battery level, charger or time left.
    pub(super) fn on_battery_change(&mut self) {
        self.set_battery(system::battery());
    }

    /// Shows battery `b` (the real one, or the demo's). Entering or leaving low power turns
    /// the Battery card's surface, so the widgets re-sync then; otherwise only faces change.
    pub(super) fn set_battery(&mut self, b: Option<system::Battery>) {
        if b == self.battery {
            return;
        }
        let surface_turns = super::bento::power_alert(b) != super::bento::power_alert(self.battery);
        let was = self.battery.map(system::Battery::level);
        self.battery = b;
        self.wallpaper_rest(|r| r.on_battery = b.is_some_and(|b| !b.ac));
        if let (Some((_, false)), Some(now)) = (was, b.filter(|b| b.ac)) {
            self.mochi_moment(crate::render::mochi::Moment::Plugged);
            let what = if now.charging {
                "Charging"
            } else {
                "Plugged in"
            };
            let text = hud::with_level(what, Some(now.percent));
            self.hud_alert(HudAlert::Text(Note::Charging, text), CONNECT_MS);
        }
        self.refresh_controls();
        if surface_turns {
            self.sync_widgets();
        } else {
            self.refresh_widget_texts();
        }
        self.mochi_sync();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_glyphs_follow_level_and_charger() {
        assert_eq!(battery_glyph(0, false), '\u{E850}');
        assert_eq!(battery_glyph(57, false), '\u{E855}');
        assert_eq!(battery_glyph(100, false), '\u{E83F}');
        assert_eq!(battery_glyph(35, true), '\u{E85D}');
        assert_eq!(battery_glyph(100, true), '\u{EA93}');
    }
}
