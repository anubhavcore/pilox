//! The app's Focus routing (Step 9d): the session's two one-shot timers, the pill's countdown,
//! the Focus tab, the completion alert, Mochi's right click and the phone's commands. Both
//! timers exist only while a session runs: the deadline one-shot (fires even while the island
//! is tucked or hidden) and the label one-shot, re-armed each second only while the countdown
//! is on screen. With no session there is no timer at all (0 ms idle CPU).

use crate::intent::{IslandState, ALERT_TTL_MS};
use crate::log;
use crate::modules::focus::{self, PeekKind, Source, PRESETS};
use crate::modules::hud::{HudAlert, Note};
use crate::platform::{self, window};
use crate::render::card::Tab;
use crate::render::focus_view::{FocusShow, FocusTarget};

use super::App;

/// The deadline one-shot (the sprint's old id).
pub(super) const TIMER_FOCUS_END: usize = 40;
/// The countdown's next-second one-shot.
pub(super) const TIMER_FOCUS_LABEL: usize = 42;
/// The completion alert's text, and a break's.
pub const COMPLETE_TEXT: &str = "Focus complete";
pub const BREAK_OVER_TEXT: &str = "Break over";

/// A Focus command, from the island, Mochi, the phone or `--demo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusCmd {
    /// Minutes (clamped by the module).
    Start(u32),
    Pause,
    Resume,
    Extend,
    End,
    /// The island's stepper or a preset chip: the length Start will use.
    SetMinutes(u32),
    /// The desktop card after a completed session: a `BREAK_MINUTES` break, or no break.
    StartBreak,
    Dismiss,
}

/// A click on the Focus tab to a command. `custom`: the stepper's length. Pure.
pub fn focus_intent(t: FocusTarget, paused: bool, custom: u32) -> FocusCmd {
    match t {
        FocusTarget::Preset(i) => FocusCmd::SetMinutes(
            PRESETS
                .get(usize::from(i))
                .copied()
                .unwrap_or(focus::DEFAULT_MINUTES),
        ),
        FocusTarget::Minus => FocusCmd::SetMinutes(focus::step_minutes(custom, false)),
        FocusTarget::Plus => FocusCmd::SetMinutes(focus::step_minutes(custom, true)),
        FocusTarget::Start => FocusCmd::Start(custom),
        FocusTarget::PauseResume if paused => FocusCmd::Resume,
        FocusTarget::PauseResume => FocusCmd::Pause,
        FocusTarget::Extend => FocusCmd::Extend,
        FocusTarget::End => FocusCmd::End,
    }
}

/// Right click on Mochi: a session (running or paused) ends, otherwise a 25 min one starts.
/// Pure.
pub fn mochi_focus(active: bool) -> FocusCmd {
    if active {
        FocusCmd::End
    } else {
        FocusCmd::Start(focus::DEFAULT_MINUTES)
    }
}

/// `--demo --scenario focus` steps.
pub const STEP_TAB: u8 = 1;
pub const STEP_START: u8 = 2;
pub const STEP_COLLAPSE: u8 = 3;
pub const STEP_PAUSE: u8 = 4;
pub const STEP_EXTEND: u8 = 5;
/// The running session ends 2 s later (a scripted run cannot wait 25 minutes).
pub const STEP_SHORTEN: u8 = 6;
pub const STEP_MOCHI: u8 = 7;
pub const STEP_PLUS: u8 = 8;
const DEMO_END_MS: u64 = 2_000;

/// `--demo --scenario focus` (ms, step): the idle Focus tab (25 min chip), the stepper up and
/// back, Start (the running card), collapse (the pill counts), pause and resume, +5 min, the
/// session cut to 2 s (the completion alert at ~16.5 s), then Mochi's right click twice.
pub const DEMO_FOCUS_STEPS: [(u64, u8); 12] = [
    (1_000, STEP_TAB),
    (3_000, STEP_PLUS),
    (3_500, STEP_PLUS),
    (4_000, STEP_START),
    (7_000, STEP_COLLAPSE),
    (11_000, STEP_PAUSE),
    (12_500, STEP_PAUSE),
    (13_500, STEP_EXTEND),
    (14_500, STEP_SHORTEN),
    (20_000, STEP_MOCHI),
    (22_000, STEP_MOCHI),
    (23_000, STEP_COLLAPSE),
];

impl App {
    /// The countdown is on screen: the resting pill (not tucked away) or the Focus tab.
    fn focus_visible(&self) -> bool {
        let pill = matches!(
            self.state,
            IslandState::Compact | IslandState::Peek | IslandState::Alert
        ) && !self.island.tuck_settled();
        pill || (self.state == IslandState::Expanded && self.island.tab() == Tab::Focus)
    }

    /// In focus: ambient peeks stay quiet.
    pub(super) fn peek_ok(&self, kind: PeekKind) -> bool {
        let ok = focus::peek_allowed(kind, self.modules.focus.in_focus());
        if !ok {
            log!("focus: {kind:?} peek held back");
        }
        ok
    }

    /// The pill's countdown while a session runs or is paused (MIRROR, REC and LIVE win).
    pub(super) fn focus_pill_label(&self) -> Option<String> {
        let f = &self.modules.focus.focus;
        f.active().then(|| f.label(self.now_ms()))
    }

    /// Completes a due session, then sets both one-shots from the state and redraws the pill
    /// and the tab. Called on every Focus change, each timer and every view change.
    pub(super) fn focus_refresh(&mut self) {
        let now = self.now_ms();
        if self.modules.focus.focus.poll(now) {
            self.focus_completed();
        }
        let f = &self.modules.focus.focus;
        match f.deadline_in(now) {
            Some(ms) => {
                if !window::set_timer(&self.proxy, TIMER_FOCUS_END, ms) {
                    log!("SetTimer {TIMER_FOCUS_END} failed");
                }
            }
            None => window::kill_timer(&self.proxy, TIMER_FOCUS_END),
        }
        let next = if self.focus_visible() {
            f.next_label_in(now)
        } else {
            None
        };
        match next {
            Some(ms) => {
                if !self.focus_label_timer {
                    log!("focus: label timer on");
                }
                self.focus_label_timer = window::set_timer(&self.proxy, TIMER_FOCUS_LABEL, ms);
            }
            None => {
                if self.focus_label_timer {
                    window::kill_timer(&self.proxy, TIMER_FOCUS_LABEL);
                    self.focus_label_timer = false;
                    log!("focus: label timer off");
                }
            }
        }
        let on = f.active();
        let dim = f.paused();
        let changed = on != self.content.focus_on || dim != self.content.focus_dim;
        self.content.focus_on = on;
        self.content.focus_dim = dim;
        self.refresh_clock();
        // The desktop Timer card counts with the island (its own wake is the widget timer).
        if self.bento_timer_shown() {
            self.bento_refresh();
        }
        if changed {
            // The live lyric line yields the pill to the countdown, as it does to REC.
            self.update_lyric();
            self.render_frame();
        }
        self.draw_focus();
    }

    /// Either one-shot fired (and was killed by the dispatcher).
    pub(super) fn on_focus_timer(&mut self) {
        self.focus_refresh();
    }

    /// The island state or tab changed: the label one-shot follows where the time shows.
    pub(super) fn focus_view_changed(&mut self) {
        if self.modules.focus.focus.active() || self.content.focus_on {
            self.focus_refresh();
        } else {
            self.draw_focus();
        }
    }

    /// The session ran out: the alert (with its normal time to live), the optional sound;
    /// after a focus session Mochi stays excited until the owner looks.
    fn focus_completed(&mut self) {
        let brk = self.modules.focus.focus.brk;
        log!("focus: complete break={brk}");
        if self.peek_ok(PeekKind::FocusComplete) {
            let text = if brk { BREAK_OVER_TEXT } else { COMPLETE_TEXT };
            self.hud_alert(HudAlert::Text(Note::Done, text.to_owned()), ALERT_TTL_MS);
        }
        if self.settings.focus.sound && !platform::system::beep() {
            log!("focus: beep failed");
        }
    }

    /// Runs a command, then everything that follows a Focus change.
    pub(super) fn focus_cmd(&mut self, cmd: FocusCmd) {
        let now = self.now_ms();
        let m = &mut self.modules.focus;
        let changed = match cmd {
            FocusCmd::Start(min) => {
                m.focus.start(i64::from(min), now);
                true
            }
            FocusCmd::Pause => m.focus.pause(now),
            FocusCmd::Resume => m.focus.resume(now),
            FocusCmd::Extend => m.focus.extend(now),
            FocusCmd::End => m.focus.end(),
            FocusCmd::StartBreak => {
                m.focus.start_break(now);
                true
            }
            FocusCmd::Dismiss => m.focus.dismiss(),
            FocusCmd::SetMinutes(min) => {
                m.custom_minutes = focus::clamp_minutes(i64::from(min));
                self.draw_focus();
                return;
            }
        };
        log!("focus: {cmd:?} changed={changed}");
        if !changed {
            return;
        }
        self.focus_refresh();
        // The start of a session is a peek (reveal), Mochi's mood follows, the phone hears.
        self.mochi_sync();
        self.deck_publish(false);
    }

    pub(super) fn focus_target(&mut self, t: FocusTarget) {
        let m = &self.modules.focus;
        let cmd = focus_intent(t, m.focus.paused(), m.custom_minutes);
        self.focus_cmd(cmd);
    }

    /// Right click on Mochi.
    pub(super) fn focus_mochi(&mut self) {
        let cmd = mochi_focus(self.modules.focus.focus.active());
        self.focus_cmd(cmd);
    }

    /// Windows Focus as T2 last read it.
    pub(super) fn on_windows_focus(&mut self, on: bool) {
        if self.modules.focus.windows != on {
            self.modules.focus.windows = on;
            log!("focus: windows focus active={on}");
            self.draw_focus();
        }
    }

    /// The Focus tab's texts and ring, only while it can be seen (or about to be).
    pub(super) fn draw_focus(&mut self) {
        if !(self.state == IslandState::Expanded && self.island.tab() == Tab::Focus) {
            return;
        }
        let now = self.now_ms();
        let m = &self.modules.focus;
        let f = &m.focus;
        let active = f.active();
        let countdown = if active {
            f.label(now)
        } else {
            focus::format_secs(u64::from(m.custom_minutes) * 60)
        };
        let status = if f.paused() {
            "Paused"
        } else if active && f.brk {
            "Break"
        } else if active {
            "Focus"
        } else if m.windows {
            "Windows Focus"
        } else {
            "Ready"
        };
        let total = f.total_ms().div_ceil(60_000);
        let subtitle = match (f.paused(), m.windows) {
            (true, _) => format!("{total} min session \u{00B7} paused"),
            (false, true) => format!("{total} min session \u{00B7} Windows Focus on"),
            (false, false) => format!("{total} min session \u{00B7} peeks quiet"),
        };
        let left = active.then(|| 1.0 - f.progress(now));
        let show = FocusShow {
            active,
            paused: f.paused(),
            countdown: &countdown,
            status,
            subtitle: &subtitle,
            custom_minutes: m.custom_minutes,
            left,
        };
        self.draw(|c, s| c.focus.set(s, &show));
    }

    /// The phone's view: `moving` adds the seconds left; without it a running session reports
    /// its deadline instead, so the change key does not move every second.
    pub(super) fn focus_json(&self, moving: bool) -> serde_json::Value {
        use serde_json::json;
        let m = &self.modules.focus;
        let f = &m.focus;
        let now = self.now_ms();
        let source = f.source(m.windows).map(Source::name);
        let remaining = focus::shown_secs(f.remaining_ms(now));
        let mut v = json!({
            "active": f.active(),
            "paused": f.paused(),
            "total_secs": f.total_ms() / 1000,
            "source": source,
            "break": f.brk && f.active(),
            // The island's set length: what the phone's Start uses.
            "minutes": m.custom_minutes,
        });
        v["remaining_secs"] = match (moving, f.phase) {
            (false, focus::Phase::Running { end_ms, .. }) => json!({ "end": end_ms }),
            _ => json!(remaining),
        };
        v
    }

    pub(super) fn demo_focus(&mut self, step: u8) {
        log!("demo focus step {step}");
        match step {
            STEP_TAB => {
                self.select_tab(Tab::Focus);
                if self.state != IslandState::Expanded {
                    self.apply_intent(crate::intent::Intent::ToggleOpen);
                }
                self.draw_focus();
            }
            STEP_PLUS => self.focus_target(FocusTarget::Plus),
            STEP_START => {
                self.focus_target(FocusTarget::Preset(3));
                self.focus_target(FocusTarget::Start);
            }
            STEP_COLLAPSE => {
                if self.state == IslandState::Expanded {
                    self.apply_intent(crate::intent::Intent::ToggleOpen);
                }
            }
            STEP_PAUSE => self.focus_target(FocusTarget::PauseResume),
            STEP_EXTEND => self.focus_target(FocusTarget::Extend),
            STEP_SHORTEN => {
                let now = self.now_ms();
                if let focus::Phase::Running { end_ms, .. } = &mut self.modules.focus.focus.phase {
                    *end_ms = now + DEMO_END_MS;
                }
                self.focus_refresh();
            }
            STEP_MOCHI => self.focus_mochi(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_become_commands() {
        assert_eq!(
            focus_intent(FocusTarget::Preset(0), false, 25),
            FocusCmd::SetMinutes(5)
        );
        assert_eq!(
            focus_intent(FocusTarget::Preset(3), false, 7),
            FocusCmd::SetMinutes(25)
        );
        assert_eq!(
            focus_intent(FocusTarget::Preset(9), false, 7),
            FocusCmd::SetMinutes(focus::DEFAULT_MINUTES)
        );
        assert_eq!(
            focus_intent(FocusTarget::Plus, false, 25),
            FocusCmd::SetMinutes(30)
        );
        assert_eq!(
            focus_intent(FocusTarget::Minus, false, 1),
            FocusCmd::SetMinutes(1)
        );
        assert_eq!(
            focus_intent(FocusTarget::Plus, false, 180),
            FocusCmd::SetMinutes(180)
        );
        assert_eq!(
            focus_intent(FocusTarget::Start, false, 45),
            FocusCmd::Start(45)
        );
        assert_eq!(
            focus_intent(FocusTarget::PauseResume, false, 25),
            FocusCmd::Pause
        );
        assert_eq!(
            focus_intent(FocusTarget::PauseResume, true, 25),
            FocusCmd::Resume
        );
        assert_eq!(
            focus_intent(FocusTarget::Extend, true, 25),
            FocusCmd::Extend
        );
        assert_eq!(focus_intent(FocusTarget::End, false, 25), FocusCmd::End);
    }

    #[test]
    fn mochi_starts_25_or_ends() {
        assert_eq!(mochi_focus(false), FocusCmd::Start(25));
        assert_eq!(mochi_focus(true), FocusCmd::End);
    }

    #[test]
    fn demo_steps_are_in_order_and_complete_before_mochi() {
        assert!(DEMO_FOCUS_STEPS.windows(2).all(|w| w[0].0 < w[1].0));
        let cut = DEMO_FOCUS_STEPS
            .iter()
            .find(|s| s.1 == STEP_SHORTEN)
            .map(|s| s.0)
            .unwrap_or(0);
        let mochi = DEMO_FOCUS_STEPS
            .iter()
            .find(|s| s.1 == STEP_MOCHI)
            .map(|s| s.0)
            .unwrap_or(0);
        assert!(cut + DEMO_END_MS + u64::from(ALERT_TTL_MS) < mochi);
    }
}
