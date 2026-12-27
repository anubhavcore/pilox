//! Auto-hide wiring (Step 7e): feeds `intent::reveal` from the pointer, the foreground, the
//! game guard, the island state and the peek sources, and carries out its answer: the root's
//! tuck spring, the proxy region (strip, outline or nothing) and the clock timer. No new window,
//! hook or repeating timer: the dwell is TrackMouseEvent's hover and the peek one SetTimer shot.

use crate::intent::reveal::{HitRegion, RevealInput, DWELL_MS, PEEK_MS, STRIP_H_DIP, STRIP_W_DIP};
use crate::intent::{self, IslandState};
use crate::log;
use crate::platform::window;

use super::{App, TIMER_CLOCK};

/// The peek hold's one-shot timer (killed when it fires).
pub(super) const TIMER_PEEK: usize = 41;

/// `--scenario reveal` steps.
pub const STEP_STRIP_HOVER: u8 = 1;
pub const STEP_LEAVE: u8 = 2;
pub const STEP_PEEK: u8 = 3;
pub const STEP_PEEK_HOVER: u8 = 4;
/// The quick pass: a leave with no dwell first.
pub const STEP_PASS: u8 = 5;

/// Tucked at rest, dwell reveal and leave tuck, a quick pass, a peek that tucks itself, a peek
/// held by hover until the leave.
pub const DEMO_REVEAL_STEPS: [(u64, u8); 9] = [
    (6_500, STEP_STRIP_HOVER),
    (8_500, STEP_LEAVE),
    (10_500, STEP_PASS),
    (12_000, STEP_PEEK),
    // The peek expired at 14.5 s and tucked.
    (16_000, STEP_PEEK),
    (17_000, STEP_PEEK_HOVER),
    // Still revealed after the 18.5 s expiry: the pointer is on it.
    (20_000, STEP_LEAVE),
    (22_000, STEP_STRIP_HOVER),
    (24_000, STEP_LEAVE),
];

/// The tucked strip `[left, top, right, bottom]` in proxy client pixels: top centre, y = 0.
/// Pure.
pub fn strip_rect(width_px: i32, scale: f32) -> [i32; 4] {
    let half = (STRIP_W_DIP * 0.5 * scale).round() as i32;
    let h = (STRIP_H_DIP * scale).round().max(1.0) as i32;
    let cx = width_px / 2;
    [cx - half, 0, cx + half, h]
}

impl App {
    /// Feeds one input and carries out the result. Never from the tick.
    pub(super) fn reveal_input(&mut self, input: RevealInput) {
        let was = self.reveal.tucked();
        let step = self.reveal.step(input);
        self.reveal = step.reveal;
        if step.arm_peek && !window::set_timer(&self.proxy, TIMER_PEEK, PEEK_MS) {
            log!("SetTimer peek failed");
        }
        let tucked = self.reveal.tucked();
        self.reveal_apply();
        if tucked != was {
            log!(
                "reveal: {} ({input:?})",
                if tucked { "tucked" } else { "revealed" }
            );
            if tucked {
                // The waveform and the minute label keep running while the pill slides away;
                // they stop once the slide has settled (`reveal_settled`).
                self.reveal_settled();
            } else {
                if self.state != IslandState::Hidden {
                    self.refresh_clock();
                }
                self.update_media_activity();
                self.lens_sync();
            }
        }
    }

    /// The tuck slide finished (WM_APP_SETTLED, or at once when it was snapped): the minute
    /// timer and the waveform stop. A re-reveal before the settle leaves the spring heading to
    /// 0, so nothing stops. One-shot by construction: no timer of its own.
    pub(super) fn reveal_settled(&mut self) {
        if !self.island.tuck_settled() {
            return;
        }
        window::kill_timer(&self.proxy, TIMER_CLOCK);
        self.update_media_activity();
        self.lens_sync();
    }

    /// Retargets the tuck spring (animated once the island is on screen, snapped before) and
    /// rewrites the region now; the tick keeps it current while the spring moves.
    fn reveal_apply(&mut self) {
        let tucked = self.reveal.tucked();
        if self.shown && self.motion_on() {
            if self.island.set_tucked(tucked) {
                self.start_animation();
            }
        } else {
            self.island.snap_tucked(tucked);
        }
        self.render_frame();
    }

    /// The signals the reveal follows that live elsewhere: the visibility setting, the island
    /// state, an agent waiting on the owner, and the start of a recording or a Focus session
    /// (a peek). Called from `mochi_sync`, which every one of them already reaches.
    pub(super) fn reveal_sync(&mut self) {
        let mode = self.settings.island_visibility;
        if mode != self.reveal.mode {
            self.reveal_input(RevealInput::Mode(mode));
        }
        let busy = intent::busy(self.state);
        if busy != self.reveal.busy {
            self.reveal_input(RevealInput::Busy(busy));
        }
        let sig = self.mochi_signals();
        if sig.agent_needs != self.reveal.hold {
            self.reveal_input(RevealInput::Hold(sig.agent_needs));
        }
        let started = (sig.recording, sig.sprint_running);
        let (rec, sprint) = self.reveal_started;
        self.reveal_started = started;
        let output = started.0 && !rec && self.peek_ok(crate::modules::focus::PeekKind::Output);
        if output || (started.1 && !sprint) {
            self.reveal_input(RevealInput::PeekStart);
        }
    }

    /// An alert (track change, HUD, reminder, agent) just showed: a peek with its own hold.
    pub(super) fn reveal_peek(&mut self) {
        self.reveal_input(RevealInput::PeekStart);
    }

    /// The game guard's view of the foreground: the desktop in front (Over apps) and whether a
    /// fullscreen application hides the island.
    pub(super) fn reveal_foreground(&mut self, desktop: bool, fullscreen: bool) {
        if desktop != self.reveal.desktop {
            self.reveal_input(RevealInput::Desktop(desktop));
        }
        if fullscreen != self.reveal.fullscreen {
            self.reveal_input(RevealInput::Fullscreen(fullscreen));
        }
    }

    /// WM_MOUSEMOVE on the proxy while tucked (the pointer is on the strip): arm the dwell once.
    /// True when the move belongs to the strip and the island must not see it.
    pub(super) fn reveal_strip_move(&mut self) -> bool {
        if self.reveal.region() != HitRegion::Strip {
            return false;
        }
        if self.dwell.on_move() {
            window::track_mouse_hover(self.proxy.hwnd(), DWELL_MS);
        }
        true
    }

    /// WM_MOUSEHOVER on the proxy.
    pub(super) fn reveal_hover(&mut self) {
        let i = self.dwell.on_hover();
        if self.reveal.region() == HitRegion::Strip {
            log!("input: strip dwell");
            self.reveal_input(i);
        }
    }

    /// WM_MOUSELEAVE on the proxy (after the island's own leave handling).
    pub(super) fn reveal_leave(&mut self) {
        let i = self.dwell.on_leave();
        self.reveal_input(i);
    }

    /// The pointer entered the revealed island.
    pub(super) fn reveal_enter(&mut self) {
        self.reveal_input(RevealInput::PointerEnter);
    }

    /// The region for `render_frame` when it is not the island outline; `None` while revealed.
    /// Allocation-free (tick path).
    pub(super) fn reveal_region(&mut self) -> Option<()> {
        let rect = match self.reveal.region() {
            HitRegion::Full => {
                self.strip_applied = None;
                return None;
            }
            HitRegion::Strip => strip_rect(self.layout.width, self.layout.scale),
            HitRegion::Empty => [0, 0, 0, 0],
        };
        if self.strip_applied != Some(rect) {
            if window::set_rects_region(&self.proxy, &[rect]) {
                self.strip_applied = Some(rect);
            }
            // Revealing again rebuilds the outline region.
            self.island.invalidate_region();
        }
        Some(())
    }

    /// `--scenario reveal`: the inputs the pointer and the peek sources would give.
    pub(super) fn demo_reveal(&mut self, step: u8) {
        match step {
            STEP_STRIP_HOVER => {
                log!("demo: strip dwell");
                self.reveal_hover();
            }
            STEP_LEAVE => {
                log!("demo: pointer leave");
                self.reveal_leave();
            }
            STEP_PASS => {
                // A move over the strip, then the leave before the hover timer.
                log!("demo: quick pass");
                let _ = self.dwell.on_move();
                self.reveal_leave();
            }
            STEP_PEEK => {
                log!("demo: peek");
                self.reveal_peek();
            }
            STEP_PEEK_HOVER => {
                log!("demo: pointer on the peek");
                self.reveal_enter();
            }
            _ => {}
        }
        log!(
            "demo: reveal {} region {:?}",
            if self.reveal.tucked() {
                "tucked"
            } else {
                "revealed"
            },
            self.reveal.region()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_is_160_by_2_dip_at_the_top_centre() {
        assert_eq!(strip_rect(780, 1.0), [310, 0, 470, 2]);
        assert_eq!(strip_rect(1170, 1.5), [465, 0, 705, 3]);
        let r = strip_rect(780, 0.5);
        assert!(r[3] >= 1, "never zero pixels high");
    }

    #[test]
    fn demo_steps_are_ordered() {
        assert!(DEMO_REVEAL_STEPS.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
