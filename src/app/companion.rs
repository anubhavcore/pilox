//! The app's Mochi routing: the real state reduced
//! to `mochi::Signals`, the layers' surfaces on the shared graphics device, the pointer on Mochi
//! (hover look, poke, agent focus, Focus Mode on the right click, the deferred hover-open) and the `--demo`
//! steps. Mochi itself only animates through composition; nothing here starts the frame clock.

use windows::Win32::Foundation::LPARAM;

use crate::intent::{self, Button, IslandState, MochiIntent, PillHit};
use crate::log;
use crate::modules::agents::hook;
use crate::platform::system::Battery;
use crate::platform::window;
use crate::render::mochi::{self, Moment, Signals};
use crate::worker::{Job, P8Job};

use super::{App, TIMER_OPEN};

/// One shot: a moment (a failure, the charger, a file dropped) or a poke has been shown.
pub(super) const TIMER_MOCHI: usize = 45;
const MOMENT_MS: u32 = 5500;

/// The agent whose terminal a click on Mochi brings forward: the one that drives the mood,
/// needing input first, then finished (while still unseen), then thinking or running. Pure.
pub fn focus_agent<'a>(
    sessions: impl IntoIterator<Item = (&'a hook::State, u32)> + Clone,
    done_unseen: bool,
) -> Option<u32> {
    let first = |want: &dyn Fn(&hook::State) -> bool| {
        sessions
            .clone()
            .into_iter()
            .find(|(s, _)| want(s))
            .map(|(_, pid)| pid)
    };
    first(&|s| s.needs())
        .or_else(|| {
            done_unseen
                .then(|| first(&|s| *s == hook::State::Done))
                .flatten()
        })
        .or_else(|| first(&|s| matches!(s, hook::State::Thinking | hook::State::Running(_))))
}

/// `--demo --scenario mochi` steps.
pub const STEP_POKE: u8 = 1;
pub const STEP_AGENT_BUSY: u8 = 2;
pub const STEP_AGENT_NEEDS: u8 = 3;
pub const STEP_AGENT_END: u8 = 4;
pub const STEP_HOVER: u8 = 5;
pub const STEP_LEAVE: u8 = 6;
/// The Settings switch flipped (not saved): off releases Mochi, on rebuilds it.
pub const STEP_TOGGLE: u8 = 7;
/// The right-click intent on Mochi (a 25 min Focus session starts, or the running one ends).
pub const STEP_SPRINT: u8 = 8;
/// The left-click intent on Mochi (focus the agent, or poke).
pub const STEP_CLICK: u8 = 9;
/// The pointer enters the pill (a finished agent or Focus session counts as seen).
pub const STEP_SEEN: u8 = 10;
/// A low battery off the charger (Sleepy), then the real reading back.
pub const STEP_BATTERY_LOW: u8 = 11;
pub const STEP_BATTERY_REAL: u8 = 12;

/// `--demo --scenario mochi` (ms, step): poke, an agent thinking (Focused), needing input
/// (Excited), ended (Calm), the hover look on and off, a poke, the switch off and on again;
/// then a Focus session cut to 2 s that runs out (Excited until seen), one started and ended,
/// a click
/// while an agent needs input (focus intent), and the low battery (Sleepy).
pub const DEMO_MOCHI_STEPS: [(u64, u8); 20] = [
    (3_000, STEP_POKE),
    (5_000, STEP_AGENT_BUSY),
    (7_000, STEP_AGENT_NEEDS),
    (14_000, STEP_AGENT_END),
    (15_000, STEP_HOVER),
    (16_000, STEP_POKE),
    (17_500, STEP_LEAVE),
    (19_000, STEP_POKE),
    (20_000, STEP_TOGGLE),
    (21_000, STEP_TOGGLE),
    (23_000, STEP_SPRINT),
    (28_000, STEP_SEEN),
    (29_000, STEP_SPRINT),
    (30_500, STEP_SPRINT),
    (32_000, STEP_AGENT_NEEDS),
    (33_000, STEP_CLICK),
    (34_000, STEP_AGENT_END),
    (35_000, STEP_CLICK),
    (36_000, STEP_BATTERY_LOW),
    (39_000, STEP_BATTERY_REAL),
];

impl App {
    pub(super) fn mochi_signals(&self) -> Signals {
        let sessions = &self.modules.agents.sessions;
        Signals {
            dragging: self.modules.shelf.dragging,
            moment: self.mochi_moment,
            in_call: self.modules.mic.call_since.is_some(),
            agent_types: sessions
                .iter()
                .any(|s| matches!(s.state, hook::State::Running(_))),
            away: self.mochi_away,
            late: self.mochi_late,
            agent_needs: self.pending_ask.is_some() || sessions.iter().any(|s| s.state.needs()),
            agent_done: self.agent_done_unseen
                && sessions.iter().any(|s| s.state == hook::State::Done),
            agent_busy: sessions.iter().any(|s| s.state.busy()),
            recording: self.modules.capture.recording() || self.rec_clock().active,
            // Mochi's focus inputs follow Focus Mode (paused still counts as in focus).
            sprint_running: self.modules.focus.focus.active(),
            sprint_done: self.modules.focus.focus.done_unseen,
            battery_low: mochi::battery_low(self.battery.map(Battery::level)),
            media_playing: self.modules.media.playing(),
        }
    }

    /// The pill's ring: the newest working agent's progress while the pill can show it (its
    /// loop stops with the pill). Never from the tick.
    fn agent_ring_sync(&mut self) {
        let pill = matches!(self.state, IslandState::Compact | IslandState::Peek);
        let p = self
            .modules
            .agents
            .sessions
            .iter()
            .find(|s| s.state.busy())
            .filter(|_| pill)
            .and_then(|s| s.progress());
        let was = self.content.agent_ring.on();
        let motion = self.motion_on();
        let c = &mut self.content;
        if let Err(e) = c.agent_ring.set(&c.agent_motion, p, motion) {
            log!("agent ring: {:?}", e.code());
        }
        if was != self.content.agent_ring.on() {
            self.fit_pill();
            self.render_frame();
        }
    }

    /// Builds or releases Mochi to match the setting, then hands it the current mood, hover,
    /// visibility and motion (a no-op inside Mochi when none changed). Never from the tick.
    pub(super) fn mochi_sync(&mut self) {
        self.reveal_sync();
        self.agent_ring_sync();
        self.lens_sync();
        let on = self.settings.mochi;
        match self.content.set_mochi(on) {
            Ok(true) => {
                log!("mochi: {}", if on { "on" } else { "off" });
                self.fit_pill();
                // The bars, their loopback and the lyric line go or come back with the pill.
                self.update_media_activity();
                self.update_lyric();
                if on {
                    self.mochi_request_faces();
                } else {
                    self.mochi_released();
                }
                // Place it now (and the hit region): the tick may not run until the next
                // animation.
                self.render_frame();
            }
            Ok(false) => {}
            Err(e) => {
                log!("mochi: build failed {:?}", e.code());
                return;
            }
        }
        if !on {
            self.mochi_hover = false;
            return;
        }
        let mood = self
            .opts
            .mochi
            .unwrap_or_else(|| mochi::mood(self.mochi_signals()));
        let shown = matches!(self.state, IslandState::Compact | IslandState::Peek);
        let hover = (self.mochi_hover || self.mochi_poked) && shown;
        let motion = self.motion_on();
        if let Some(m) = self.content.mochi.as_mut() {
            if self.mochi_mood != Some(mood) {
                self.mochi_mood = Some(mood);
                log!("mochi: mood={mood:?}");
            }
            if let Err(e) = m.set(mood, hover, shown, motion) {
                log!("mochi: set {:?}", e.code());
            }
        }
    }

    /// Mochi's faces live on the graphics device (or wait for it).
    pub(super) fn mochi_needs_device(&self) -> bool {
        self.mochi_px != 0 || self.mochi_pending.is_some()
    }

    /// Asks T2 for the faces at the current DPI (Mochi built, or a DPI change), once per size.
    pub(super) fn mochi_request_faces(&mut self) {
        if self.content.mochi.is_none() {
            return;
        }
        let px = mochi::sprite_px(self.layout.scale);
        if self.mochi_px == px || self.mochi_decoding == px {
            return;
        }
        self.mochi_decoding = px;
        self.worker.send(Job::MochiSprites(px));
    }

    /// T2 decoded the faces: upload them when the device is there, else ask for it.
    pub(super) fn on_mochi_sprites(&mut self, px: u32, faces: Vec<Vec<u8>>) {
        if self.mochi_decoding == px {
            self.mochi_decoding = 0;
        }
        if self.content.mochi.is_none() || px != mochi::sprite_px(self.layout.scale) {
            // Switched off, or the DPI changed again while T2 decoded.
            return;
        }
        self.mochi_pending = Some((px, faces));
        self.mochi_upload();
    }

    /// Uploads the pending faces into new surfaces on the graphics device (requested when
    /// missing; `attach_device` and `request_device` call back here).
    pub(super) fn mochi_upload(&mut self) {
        if self.mochi_pending.is_none() {
            return;
        }
        let Some(art) = self.artwork.as_ref() else {
            self.request_device();
            return;
        };
        let Some((px, faces)) = self.mochi_pending.take() else {
            return;
        };
        let Some(m) = self.content.mochi.as_mut() else {
            return;
        };
        let surfaces: windows::core::Result<Vec<_>> = faces
            .iter()
            .enumerate()
            .map(|(i, f)| art.new_surface(mochi::layer_px(i, px), f))
            .collect();
        match surfaces.and_then(|s| m.attach(s)) {
            Ok(()) => {
                self.mochi_px = px;
                log!("mochi: faces {px} px");
            }
            Err(e) => log!("mochi: faces failed {:?}", e.code()),
        }
    }

    /// Mochi was switched off (its surfaces went with it): the graphics device goes too unless
    /// artwork, thumbnails or the photo frame use it. T2 trims the WARP device it keeps.
    fn mochi_released(&mut self) {
        self.mochi_px = 0;
        self.mochi_decoding = 0;
        self.mochi_pending = None;
        let others = self.art_live
            || self.badge_live
            || self.thumbs.live
            || self.thumbs.dirty
            || self.wdata.photo_live
            || self.dock_needs_device();
        if others {
            return;
        }
        if let Some(art) = self.artwork.take() {
            drop(art);
            self.worker.send(Job::ReleaseArtworkDevice);
            log!("mochi: graphics device released");
        }
    }

    /// What the pointer at `lparam` (proxy client px) is over on the resting pill.
    fn pill_hit_at(&self, lparam: LPARAM) -> PillHit {
        let f = self.island.frame(self.mode, &self.layout);
        let (x, y) = intent::client_point(lparam.0);
        let s = if f.scale > 0.0 { f.scale } else { 1.0 };
        let p = ((x as f32 - f.x0) / s, (y as f32 - f.y0) / s);
        intent::pill_hit(self.state, self.content.mochi.is_some(), f.w / s, p)
    }

    /// Pointer moved over the proxy: the hover look follows Mochi.
    pub(super) fn mochi_pointer(&mut self, lparam: LPARAM) {
        let over = self.pill_hit_at(lparam) == PillHit::Poke;
        self.mochi_set_hover(over);
        if self.content.mochi.is_some()
            && matches!(self.state, IslandState::Compact | IslandState::Peek)
        {
            let f = self.island.frame(self.mode, &self.layout);
            let (x, y) = intent::client_point(lparam.0);
            let s = f.scale.max(0.1);
            // From the middle of the face.
            let d = (
                (x as f32 - (f.x0 + f.w * 0.5)) / s,
                (y as f32 - f.y0) / s - mochi::BODY_H * 0.45,
            );
            self.mochi_look(Some(d));
        }
    }

    /// The eyes follow the pointer, or let go of it.
    pub(super) fn mochi_look(&mut self, d: Option<(f32, f32)>) {
        if let Some(m) = &mut self.content.mochi {
            if let Err(e) = m.look(d) {
                log!("mochi: look {:?}", e.code());
            }
        }
    }

    /// Something just happened: Mochi shows it for a few seconds.
    pub(super) fn mochi_moment(&mut self, m: Moment) {
        if !self.settings.mochi {
            return;
        }
        self.mochi_moment = Some(m);
        window::set_timer(&self.proxy, TIMER_MOCHI, MOMENT_MS);
        log!("mochi: moment {m:?}");
        self.mochi_sync();
    }

    /// The moment or the poke is over.
    pub(super) fn on_mochi_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_MOCHI);
        self.mochi_moment = None;
        self.mochi_poked = false;
        self.mochi_sync();
    }

    /// The clock turned a minute (only while the pill shows it): the hour and how long the PC
    /// has been left alone. Mochi has no timer of its own for them.
    pub(super) fn mochi_minute(&mut self, hour: u16) {
        if !self.settings.mochi {
            return;
        }
        let now = (
            mochi::away(crate::platform::system::idle_ms()),
            mochi::late(hour),
        );
        if now != (self.mochi_away, self.mochi_late) {
            (self.mochi_away, self.mochi_late) = now;
            self.mochi_sync();
        }
    }

    pub(super) fn mochi_set_hover(&mut self, on: bool) {
        if on != self.mochi_hover {
            self.mochi_hover = on;
            if !on {
                self.mochi_open_deferred = false;
            }
            self.mochi_sync();
        }
    }

    /// The hover-open timer fired. True when it waits once more because the pointer rests on
    /// Mochi (the timer stays armed, so leaving the pill still cancels it).
    pub(super) fn mochi_defers_open(&mut self) -> bool {
        let first = !std::mem::take(&mut self.mochi_open_deferred);
        if first
            && intent::defer_open(self.state, self.mochi_hover)
            && window::set_timer(&self.proxy, TIMER_OPEN, intent::PET_OPEN_DELAY_MS)
        {
            self.mochi_open_deferred = true;
            return true;
        }
        false
    }

    /// The agent a left click on Mochi would focus.
    fn mochi_agent(&self) -> Option<u32> {
        focus_agent(
            self.modules
                .agents
                .sessions
                .iter()
                .map(|s| (&s.state, s.pid)),
            self.agent_done_unseen,
        )
    }

    /// Primary-button release: a click on Mochi focuses an agent or pokes, and does not
    /// expand. True when it was on Mochi.
    pub(super) fn mochi_click(&mut self, lparam: LPARAM) -> bool {
        let hit = self.pill_hit_at(lparam);
        self.mochi_act(intent::mochi_intent(Button::Left, hit, self.mochi_agent()))
    }

    /// Right-button release on the proxy. True when it was on Mochi (Focus toggled).
    pub(super) fn mochi_right_click(&mut self, lparam: LPARAM) -> bool {
        let hit = self.pill_hit_at(lparam);
        self.mochi_act(intent::mochi_intent(Button::Right, hit, None))
    }

    /// Runs a Mochi intent (pointer or `--demo`). False for none.
    fn mochi_act(&mut self, i: Option<MochiIntent>) -> bool {
        let Some(i) = i else {
            return false;
        };
        match i {
            MochiIntent::Poke => self.mochi_poke(),
            MochiIntent::Focus(pid) => {
                log!("mochi: focus agent");
                // A demo session has no process (pid 0): the intent is logged, nothing focused.
                if pid != 0 {
                    self.worker.send(Job::P8(P8Job::AgentFocus(pid)));
                }
                self.mochi_poke();
            }
            MochiIntent::Sprint => self.focus_mochi(),
        }
        // A click on Mochi is a look at it: a finished agent or session is no longer news.
        self.mochi_seen();
        true
    }

    /// The poke: squish and the happy face.
    pub(super) fn mochi_poke(&mut self) {
        if self.content.mochi.is_none() {
            return;
        }
        log!("mochi: poke");
        self.mochi_away = false;
        self.mochi_poked = true;
        let ms = if self.mochi_moment.is_some() {
            MOMENT_MS
        } else {
            mochi::POKE_MS
        };
        window::set_timer(&self.proxy, TIMER_MOCHI, ms);
        self.mochi_sync();
        // After the pose: the squish replaces its small pop.
        if let Some(m) = self.content.mochi.as_ref().filter(|_| self.motion_on()) {
            if let Err(e) = m.poke() {
                log!("mochi: poke {:?}", e.code());
            }
        }
    }

    /// The owner looked at the pill or the Agents tab: a finished agent or Focus session is
    /// no longer news.
    pub(super) fn mochi_seen(&mut self) {
        let done = self.modules.focus.focus.done_unseen;
        if self.agent_done_unseen || done || self.mochi_away {
            self.mochi_away = false;
            self.agent_done_unseen = false;
            self.modules.focus.focus.done_unseen = false;
            self.mochi_sync();
        }
    }

    pub(super) fn demo_mochi(&mut self, step: u8) {
        match step {
            STEP_POKE => self.mochi_poke(),
            STEP_AGENT_BUSY => self.demo_agent_line("thinking", ""),
            STEP_AGENT_NEEDS => self.demo_agent_line("needs_input", ""),
            STEP_AGENT_END => self.demo_agent_line("ended", ""),
            STEP_HOVER => self.mochi_set_hover(true),
            STEP_LEAVE => {
                self.mochi_set_hover(false);
                self.mochi_look(None);
            }
            STEP_TOGGLE => {
                self.settings.mochi = !self.settings.mochi;
                if let Err(e) = self.apply_settings(false) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            STEP_SPRINT => {
                let i = intent::mochi_intent(Button::Right, PillHit::Poke, None);
                self.mochi_act(i);
                // A scripted run cannot wait 25 minutes: the session ends 2 s later.
                if self.modules.focus.focus.running() {
                    self.demo_focus(super::focus::STEP_SHORTEN);
                }
            }
            STEP_CLICK => {
                let i = intent::mochi_intent(Button::Left, PillHit::Poke, self.mochi_agent());
                self.mochi_act(i);
            }
            STEP_SEEN => self.mochi_seen(),
            STEP_BATTERY_LOW => {
                self.battery = Some(Battery {
                    percent: 15,
                    ac: false,
                    charging: false,
                    secs_left: None,
                });
                log!("mochi: demo battery 15% on battery");
                self.mochi_sync();
            }
            STEP_BATTERY_REAL => {
                self.battery = crate::platform::system::battery();
                self.mochi_sync();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hook::State;

    #[test]
    fn click_focuses_the_agent_that_drives_the_mood() {
        let running = State::Running("Bash".into());
        let s = [
            (State::Thinking, 1),
            (State::Done, 2),
            (State::NeedsInput, 3),
            (running.clone(), 4),
        ];
        let it = || s.iter().map(|(st, p)| (st, *p));
        assert_eq!(focus_agent(it(), true), Some(3), "needs input first");
        let s2 = [(State::Thinking, 1), (State::Done, 2)];
        let it2 = || s2.iter().map(|(st, p)| (st, *p));
        assert_eq!(focus_agent(it2(), true), Some(2), "then the unseen finish");
        assert_eq!(
            focus_agent(it2(), false),
            Some(1),
            "a seen finish drives nothing"
        );
        let s3 = [(State::Done, 2), (running, 4)];
        assert_eq!(
            focus_agent(s3.iter().map(|(st, p)| (st, *p)), false),
            Some(4)
        );
        let none: [(State, u32); 1] = [(State::Done, 9)];
        assert_eq!(
            focus_agent(none.iter().map(|(st, p)| (st, *p)), false),
            None
        );
    }

    #[test]
    fn demo_steps_are_in_order() {
        assert!(DEMO_MOCHI_STEPS.windows(2).all(|w| w[0].0 < w[1].0));
        // The demo session (cut to 2 s) runs out before the step that marks it seen.
        let start = DEMO_MOCHI_STEPS[10];
        let seen = DEMO_MOCHI_STEPS[11];
        assert_eq!((start.1, seen.1), (STEP_SPRINT, STEP_SEEN));
        assert!(start.0 + 2_000 + 500 < seen.0);
    }
}
