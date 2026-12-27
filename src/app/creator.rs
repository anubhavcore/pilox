//! The app's creator routing (Phase 7, ARCHITECTURE §9.9): the OBS link and its 30 s retry,
//! the REC / LIVE pill (the clock item shows the line with a red dot beside it) and its one-shot
//! aligned to the next second, the Stream tab, and the export watch. Every timer here is
//! one-shot and exists only while what it feeds is on screen or pending.

use crate::intent::IslandState;
use crate::log;
use crate::modules::capture::{CaptureKind, RecPhase};
use crate::modules::creator::backend::WatchSpec;
use crate::modules::creator::obs;
use crate::modules::creator::{
    self, next_tick_ms, pill_paused, AmeStatus, CreatorEvent, Link, ObsSignal,
};
use crate::modules::hud::{HudAlert, Note};
use crate::modules::webdrawer::Pane;
use crate::modules::Ctx;
use crate::platform::{self, window};
use crate::render::card::Tab;
use crate::render::stream_view::{Lit, StreamTarget, StreamTile, TileState};

use super::App;

pub(super) const TIMER_OBS_RETRY: usize = 18;
pub(super) const TIMER_REC: usize = 19;
pub(super) const TIMER_EXPORT_SETTLE: usize = 20;
/// The export alert stays up as long as a mirrored toast.
const EXPORT_ALERT_MS: u32 = 4000;

/// `--demo --scenario creator`: the fake OBS event stream, as the server would send it
/// (protocol.md shapes), fed through the same parser as the client thread.
const FAKE_OBS: [&str; 9] = [
    r#"{"op":0,"d":{"obsStudioVersion":"30.2.2","obsWebSocketVersion":"5.5.2","rpcVersion":1}}"#,
    r#"{"op":2,"d":{"negotiatedRpcVersion":1}}"#,
    r#"{"op":5,"d":{"eventType":"RecordStateChanged","eventIntent":64,"eventData":{"outputActive":false,"outputState":"OBS_WEBSOCKET_OUTPUT_STARTING","outputPath":null}}}"#,
    r#"{"op":5,"d":{"eventType":"RecordStateChanged","eventIntent":64,"eventData":{"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_STARTED","outputPath":null}}}"#,
    r#"{"op":5,"d":{"eventType":"StreamStateChanged","eventIntent":64,"eventData":{"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_STARTED"}}}"#,
    r#"{"op":5,"d":{"eventType":"RecordStateChanged","eventIntent":64,"eventData":{"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_PAUSED","outputPath":null}}}"#,
    r#"{"op":5,"d":{"eventType":"RecordStateChanged","eventIntent":64,"eventData":{"outputActive":true,"outputState":"OBS_WEBSOCKET_OUTPUT_RESUMED","outputPath":null}}}"#,
    r#"{"op":5,"d":{"eventType":"StreamStateChanged","eventIntent":64,"eventData":{"outputActive":false,"outputState":"OBS_WEBSOCKET_OUTPUT_STOPPED"}}}"#,
    r#"{"op":5,"d":{"eventType":"RecordStateChanged","eventIntent":64,"eventData":{"outputActive":false,"outputState":"OBS_WEBSOCKET_OUTPUT_STOPPED","outputPath":"C:\\x.mkv"}}}"#,
];
/// Demo step codes beyond the fake frames: open the Stream tab, collapse, click Export.
pub const STEP_STREAM_TAB: u8 = 20;
pub const STEP_COLLAPSE: u8 = 21;
pub const STEP_EXPORT: u8 = 22;

impl App {
    /// Monotonic milliseconds for the output clocks (and the agents' ages).
    pub(super) fn now_ms(&self) -> u64 {
        (platform::qpc_now() as f64 * 1000.0 / self.qpc_freq) as u64
    }

    /// Settings (load or a Stream-tab toggle) to the module; enabling probes at once.
    pub(super) fn creator_configure(&mut self) {
        let c = &self.settings.creator;
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules
            .creator
            .configure(c.enabled, c.obs_port, &c.obs_password, &ctx);
        if !self.modules.creator.enabled {
            window::kill_timer(&self.proxy, TIMER_OBS_RETRY);
        }
        self.refresh_rec();
        self.draw_stream();
    }

    pub(super) fn on_creator(&mut self, ev: CreatorEvent) {
        let now = self.now_ms();
        let u = self.modules.creator.on_event(ev, now);
        if u.retry {
            window::set_timer(&self.proxy, TIMER_OBS_RETRY, creator::RETRY_MS);
        }
        if u.settle {
            window::set_timer(&self.proxy, TIMER_EXPORT_SETTLE, creator::EXPORT_SETTLE_MS);
        }
        if let Some(s) = u.alert {
            window::kill_timer(&self.proxy, TIMER_EXPORT_SETTLE);
            let ctx = Ctx {
                worker: &self.worker,
            };
            self.modules.creator.finish_export(&ctx);
            let (note, text) = match s {
                AmeStatus::Done => (Note::Done, "Export finished"),
                AmeStatus::Failed => (Note::Warn, "Export failed"),
                AmeStatus::Cancelled => (Note::Warn, "Export cancelled"),
            };
            self.hud_alert(HudAlert::Text(note, text.to_owned()), EXPORT_ALERT_MS);
        }
        if u.redraw {
            self.refresh_rec();
            self.draw_stream();
        }
    }

    pub(super) fn on_obs_retry_timer(&mut self) {
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules.creator.probe(&ctx);
    }

    pub(super) fn on_export_settle_timer(&mut self) {
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules.creator.export_check(&ctx);
    }

    /// Where the REC / LIVE time is visible: the resting pill, or the Stream tab.
    fn rec_visible(&self) -> bool {
        matches!(
            self.state,
            IslandState::Compact | IslandState::Peek | IslandState::Alert
        ) || (self.state == IslandState::Expanded && self.island.tab() == Tab::Stream)
    }

    /// The recording clock the pill and the Record tile show: the native recorder's while it
    /// runs, otherwise OBS's.
    pub(super) fn rec_clock(&self) -> creator::OutputClock {
        if self.modules.capture.rec_clock.active {
            self.modules.capture.rec_clock
        } else {
            self.modules.creator.rec
        }
    }

    /// The pill's label and dot from the output clocks, and the second-aligned one-shot while
    /// a running time is visible. Called on every creator change and state change.
    pub(super) fn refresh_rec(&mut self) {
        let now = self.now_ms();
        let (rec, live) = (self.rec_clock(), self.modules.creator.live);
        let mirror = self.modules.deck.mirroring;
        let on = rec.active || live.active || mirror;
        let dim = !mirror && pill_paused(&rec, &live);
        let changed = on != self.content.rec_on || dim != self.content.rec_dim;
        self.content.rec_on = on;
        self.content.rec_dim = dim;
        self.refresh_clock();
        if changed {
            // The live lyric line yields the pill to REC and comes back after it.
            self.update_lyric();
            self.render_frame();
        }
        let next = if self.rec_visible() {
            next_tick_ms(&rec, &live, now)
        } else {
            None
        };
        match next {
            Some(ms) => {
                // `rec_timer` is the one-shot chain, not one arming: logged when it starts.
                if !self.rec_timer {
                    log!("rec: timer on");
                }
                self.rec_timer = window::set_timer(&self.proxy, TIMER_REC, ms);
            }
            None => {
                if self.rec_timer {
                    window::kill_timer(&self.proxy, TIMER_REC);
                    self.rec_timer = false;
                    log!("rec: timer off");
                }
            }
        }
    }

    /// The island state or tab changed: the one-shot follows where the time is visible.
    pub(super) fn creator_view_changed(&mut self) {
        self.refresh_rec();
        self.draw_stream();
    }

    pub(super) fn on_rec_timer(&mut self) {
        // The one-shot fired (and was killed); `refresh_rec` arms the next one.
        self.refresh_rec();
        if self.state == IslandState::Expanded && self.island.tab() == Tab::Stream {
            self.draw_stream();
        }
    }

    pub(super) fn draw_stream(&mut self) {
        if !(self.state == IslandState::Expanded && self.island.tab() == Tab::Stream) {
            return;
        }
        let now = self.now_ms();
        let rec = self.rec_clock();
        let native = self.modules.capture.rec_phase;
        let m = &self.modules.creator;
        let cfg = &self.settings.creator;
        let rec_state = if native == RecPhase::Starting {
            "Starting\u{2026}".to_owned()
        } else if native == RecPhase::Stopping {
            "Saving\u{2026}".to_owned()
        } else if rec.active {
            let t = creator::clock_label(rec.elapsed_ms(now));
            if rec.paused {
                format!("Paused {t}")
            } else {
                format!("REC {t}")
            }
        } else {
            "Ready".to_owned()
        };
        let live_state = if m.live.active {
            format!("LIVE {}", creator::clock_label(m.live.elapsed_ms(now)))
        } else {
            "Offline".to_owned()
        };
        let chat_open = self.modules.web.life.wanted(Pane::Chat);
        let chat_state = if chat_open {
            "Open".to_owned()
        } else if crate::modules::webdrawer::site_from_input(&cfg.chat_url).is_some() {
            "Closed".to_owned()
        } else {
            "Add a chat".to_owned()
        };
        let export = m.export;
        let grabbing = self.modules.capture.busy();
        let tiles = [
            TileState {
                lit: Lit::Off,
                glyph: '\u{E722}',
                name: "Screenshot",
                state: if grabbing {
                    "Capturing…"
                } else {
                    "Full screen"
                }
                .to_owned(),
            },
            TileState {
                lit: Lit::Off,
                glyph: '\u{E7A8}',
                name: "Region",
                state: "Drag to snip".to_owned(),
            },
            TileState {
                lit: if m.link == Link::Connected {
                    Lit::On
                } else {
                    Lit::Off
                },
                glyph: '\u{E714}',
                name: "OBS",
                state: m.link.label().to_owned(),
            },
            TileState {
                lit: if rec.running() || native != RecPhase::Off {
                    Lit::Live
                } else {
                    Lit::Off
                },
                glyph: '\u{E7C8}',
                name: "Recording",
                state: rec_state,
            },
            TileState {
                lit: if m.live.active { Lit::Live } else { Lit::Off },
                glyph: '\u{E93E}',
                name: "Streaming",
                state: live_state,
            },
            TileState {
                lit: if chat_open { Lit::On } else { Lit::Off },
                glyph: '\u{E8BD}',
                name: "Chat",
                state: chat_state,
            },
            TileState {
                lit: if export.tracking() { Lit::On } else { Lit::Off },
                glyph: '\u{E898}',
                name: "Export",
                state: export.label(!cfg.export_file.is_empty()),
            },
            TileState {
                lit: if self.modules.mic.call_since.is_some() {
                    Lit::On
                } else {
                    Lit::Off
                },
                glyph: '\u{E717}',
                name: "Call",
                state: match self.modules.mic.call_since {
                    Some(t) => format!(
                        "In call {}",
                        crate::modules::mic::call_label(t.elapsed().as_secs())
                    ),
                    None => "No call".to_owned(),
                },
            },
        ];
        let hint = self
            .stream_note
            .clone()
            .unwrap_or_else(|| stream_hint(m.link, cfg.obs_port));
        let field = (self.field == Some(super::more::Field::ChatUrl)
            && self.input_for == Some(super::data::InputFor::Field))
        .then(|| {
            if self.field_edit.text().is_empty() {
                super::more::Field::ChatUrl.placeholder().to_owned()
            } else {
                self.field_edit.with_caret()
            }
        });
        let r = self
            .content
            .stream
            .set(&self.shaper, &tiles, &hint, field.as_deref());
        if let Err(e) = r {
            log!("stream view: {:?}", e.code());
        }
    }

    /// The OBS link on or off (the Stream tab's tile or the Settings window).
    pub(super) fn creator_toggle(&mut self) {
        // A network egress switch (ARCHITECTURE §9.16, loopback only): user-flipped.
        self.settings.creator.enabled = !self.settings.creator.enabled;
        log!("settings: obs={}", self.settings.creator.enabled);
        if self.opts.demo.is_none() {
            self.worker
                .send(crate::worker::Job::SaveSettings(self.settings.to_json()));
        }
        self.creator_configure();
        self.settings_refresh();
    }

    /// A click on a Stream tile (pointer or demo).
    pub(super) fn stream_target(&mut self, t: StreamTarget) {
        match t.0 {
            StreamTile::Obs => self.creator_toggle(),
            StreamTile::Chat => {
                self.stream_note = None;
                if crate::modules::webdrawer::site_from_input(&self.settings.creator.chat_url)
                    .is_some()
                {
                    self.chat_toggle();
                } else {
                    // No chat address yet: the hint line becomes its field.
                    self.open_chat_field();
                }
            }
            StreamTile::Export => {
                let spec = (!self.modules.creator.export.tracking()
                    && !self.settings.creator.export_file.is_empty())
                .then(|| WatchSpec {
                    file: self.settings.creator.export_file.clone().into(),
                    ame_log: (!self.settings.creator.ame_log.is_empty())
                        .then(|| self.settings.creator.ame_log.clone().into()),
                });
                if spec.is_none() {
                    window::kill_timer(&self.proxy, TIMER_EXPORT_SETTLE);
                }
                let ctx = Ctx {
                    worker: &self.worker,
                };
                self.modules.creator.track_export(spec, &ctx);
                self.draw_stream();
            }
            StreamTile::Screenshot => self.capture_start(CaptureKind::Screen),
            StreamTile::Region => self.capture_start(CaptureKind::Region),
            StreamTile::Record => self.record_toggle(),
            StreamTile::Live | StreamTile::Call => {}
        }
    }

    /// `--demo --scenario creator`: frames 0..9 of the fake OBS stream, then the Stream tab.
    pub(super) fn demo_creator(&mut self, step: u8) {
        log!("demo creator step {step}");
        match step {
            STEP_STREAM_TAB => {
                self.select_tab(Tab::Stream);
                if self.state != IslandState::Expanded {
                    self.apply_intent(crate::intent::Intent::ToggleOpen);
                }
            }
            STEP_COLLAPSE => {
                if self.state == IslandState::Expanded {
                    self.apply_intent(crate::intent::Intent::ToggleOpen);
                }
            }
            STEP_EXPORT => self.stream_target(StreamTarget(StreamTile::Export)),
            i => {
                if let Some(frame) = FAKE_OBS.get(usize::from(i)) {
                    let sig = match obs::parse(frame) {
                        obs::ObsMsg::Identified => ObsSignal::Connected,
                        m => ObsSignal::Msg(m),
                    };
                    self.on_creator(CreatorEvent::Obs(sig));
                }
            }
        }
    }
}

/// The Stream tab's hint line, from the OBS link (not the setting: the demo's fake stream is
/// connected while the setting is off). Pure.
pub fn stream_hint(link: Link, port: u16) -> String {
    match link {
        Link::Off => "Click OBS to connect (Tools \u{203A} WebSocket Server in OBS)".to_owned(),
        Link::Waiting => format!("Waiting for OBS on 127.0.0.1:{port} \u{00B7} checked every 30 s"),
        Link::Connecting => format!("Connecting to OBS on 127.0.0.1:{port}\u{2026}"),
        Link::Connected => format!("Connected to OBS on 127.0.0.1:{port}"),
        Link::AuthFailed => {
            "OBS refused the password \u{00B7} set it in Settings \u{203A} Streaming".to_owned()
        }
    }
}

#[cfg(test)]
mod hint_tests {
    use super::*;

    #[test]
    fn the_hint_follows_the_link() {
        assert!(stream_hint(Link::Connected, 4455).starts_with("Connected"));
        assert!(stream_hint(Link::Off, 4455).starts_with("Click OBS"));
        assert!(stream_hint(Link::Waiting, 4466).contains("4466"));
        assert!(stream_hint(Link::AuthFailed, 1).contains("Settings"));
    }
}
