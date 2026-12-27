//! Auto-hide (Step 7e): whether the island is tucked above the screen edge or revealed, and what
//! the proxy window's hit region is. Pure; the app feeds it inputs and applies `region()`.
//!
//! The island state machine (`super::decide`) keeps running underneath: a tucked island rests
//! as Compact, and any state other than Compact or Hidden (card open, alert, drawer, game strip)
//! counts as `busy` and keeps it revealed. The game guard's Hidden state still hides both
//! windows; `fullscreen` only makes sure nothing here reveals over it.

use serde::{Deserialize, Serialize};

/// Settings › Island › Visibility.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum IslandVisibility {
    /// Tucked unless hovered at the top edge or peeking.
    #[default]
    AutoHide,
    /// Revealed while the desktop is in front, tucked while an app has focus.
    OverApps,
    /// The pre-7e island: always shown.
    Always,
}

impl IslandVisibility {
    pub const ALL: [IslandVisibility; 3] = [Self::AutoHide, Self::OverApps, Self::Always];
    pub const LABELS: [&'static str; 3] = ["Auto-hide", "On desktop", "Always"];

    pub fn id(self) -> &'static str {
        match self {
            Self::AutoHide => "autohide",
            Self::OverApps => "overapps",
            Self::Always => "always",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&v| v == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL[i.min(Self::ALL.len() - 1)]
    }
}

/// Unknown text (a hand-edited file) falls back to the default instead of failing the file.
impl From<String> for IslandVisibility {
    fn from(s: String) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.id() == s)
            .unwrap_or_default()
    }
}

impl From<IslandVisibility> for String {
    fn from(v: IslandVisibility) -> Self {
        v.id().to_owned()
    }
}

/// The proxy window's hit region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitRegion {
    /// `STRIP_W_DIP` x `STRIP_H_DIP` at the top centre: the dwell target of a tucked island.
    Strip,
    /// The island outline (the pre-7e region).
    Full,
    /// Nothing takes the pointer (fullscreen guard).
    Empty,
}

/// Tucked hover strip, DIP.
pub const STRIP_W_DIP: f32 = 160.0;
pub const STRIP_H_DIP: f32 = 2.0;
/// The pointer rests this long on the strip before the island reveals (TrackMouseEvent hover).
pub const DWELL_MS: u32 = 130;
/// A peek (track change, HUD, recording start, agent alert) holds the island this long.
pub const PEEK_MS: u32 = 2500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevealInput {
    Mode(IslandVisibility),
    /// The desktop (or no window) is in front.
    Desktop(bool),
    /// A fullscreen application the island must not show over.
    Fullscreen(bool),
    /// The dwell on the tucked strip fired (WM_MOUSEHOVER).
    StripHover,
    /// The pointer entered the revealed island.
    PointerEnter,
    /// The pointer left the proxy (WM_MOUSELEAVE), strip or island.
    PointerLeave,
    PeekStart,
    /// The one-shot peek timer fired.
    PeekExpired,
    /// Something needs the owner (an agent's pending permission): stays revealed.
    Hold(bool),
    /// A live lyric line is showing in the pill (Step 8b): stays revealed like `Hold`.
    Lyrics(bool),
    /// The island is not at rest (card, alert, drawer, game strip).
    Busy(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reveal {
    pub mode: IslandVisibility,
    pub desktop: bool,
    pub fullscreen: bool,
    pub hovered: bool,
    pub peek: bool,
    pub hold: bool,
    pub lyrics: bool,
    pub busy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RevealStep {
    pub reveal: Reveal,
    /// (Re)arm the one-shot peek timer.
    pub arm_peek: bool,
}

impl Reveal {
    pub fn region(&self) -> HitRegion {
        if self.fullscreen {
            return HitRegion::Empty;
        }
        let shown = match self.mode {
            IslandVisibility::Always => true,
            IslandVisibility::OverApps => self.desktop,
            IslandVisibility::AutoHide => false,
        };
        if shown || self.hovered || self.peek || self.hold || self.lyrics || self.busy {
            HitRegion::Full
        } else {
            HitRegion::Strip
        }
    }

    pub fn tucked(&self) -> bool {
        self.region() != HitRegion::Full
    }

    pub fn step(self, input: RevealInput) -> RevealStep {
        let mut r = self;
        let mut arm_peek = false;
        match input {
            RevealInput::Mode(m) => r.mode = m,
            RevealInput::Desktop(d) => r.desktop = d,
            RevealInput::Fullscreen(f) => {
                r.fullscreen = f;
                if f {
                    r.hovered = false;
                    r.peek = false;
                }
            }
            RevealInput::StripHover => {
                if self.region() == HitRegion::Strip {
                    r.hovered = true;
                }
            }
            RevealInput::PointerEnter => {
                // Over the strip the dwell decides; only a revealed island takes the pointer.
                if self.region() == HitRegion::Full {
                    r.hovered = true;
                }
            }
            RevealInput::PointerLeave => r.hovered = false,
            RevealInput::PeekStart => {
                if !self.fullscreen {
                    r.peek = true;
                    arm_peek = true;
                }
            }
            RevealInput::PeekExpired => r.peek = false,
            RevealInput::Hold(h) => r.hold = h,
            RevealInput::Lyrics(l) => r.lyrics = l,
            RevealInput::Busy(b) => r.busy = b,
        }
        RevealStep {
            reveal: r,
            arm_peek,
        }
    }
}

/// The TrackMouseEvent hover arm on the tucked strip: armed once per pass, so repeated moves
/// never restart the system's hover timer. Pure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dwell {
    armed: bool,
}

impl Dwell {
    /// WM_MOUSEMOVE over the strip: true when TrackMouseEvent(HOVER | LEAVE) must be called.
    pub fn on_move(&mut self) -> bool {
        !std::mem::replace(&mut self.armed, true)
    }

    /// WM_MOUSEHOVER.
    pub fn on_hover(&mut self) -> RevealInput {
        self.armed = false;
        RevealInput::StripHover
    }

    /// WM_MOUSELEAVE.
    pub fn on_leave(&mut self) -> RevealInput {
        self.armed = false;
        RevealInput::PointerLeave
    }
}

#[cfg(test)]
mod tests {
    use super::IslandVisibility::*;
    use super::*;

    fn run(start: Reveal, inputs: &[RevealInput]) -> Reveal {
        inputs.iter().fold(start, |r, &i| r.step(i).reveal)
    }

    fn mode(m: IslandVisibility) -> Reveal {
        Reveal {
            mode: m,
            ..Reveal::default()
        }
    }

    /// Step 8: a pending permission request is a Hold plus the Alert state (busy) and its peek;
    /// the app feeds exactly these inputs (`reveal_sync`, `reveal_peek`).
    #[test]
    fn a_pending_permission_holds_the_island_down_until_it_clears() {
        let tucked = mode(AutoHide);
        let pending = [
            RevealInput::Hold(true),
            RevealInput::Busy(true),
            RevealInput::PeekStart,
        ];
        let held = run(tucked, &pending);
        assert_eq!(
            held.region(),
            HitRegion::Full,
            "revealed, the whole card clickable"
        );
        // The peek's own timer runs out: still held.
        let held = run(held, &[RevealInput::PeekExpired]);
        assert!(!held.tucked());
        // The pointer passes over and leaves: still held.
        assert!(!run(
            held,
            &[RevealInput::PointerEnter, RevealInput::PointerLeave]
        )
        .tucked());
        // Answered (Allow / Deny / Dismiss): the card clears, the island leaves Alert.
        let answered = run(held, &[RevealInput::Hold(false), RevealInput::Busy(false)]);
        assert!(answered.tucked(), "tucks back");
        assert_eq!(answered.region(), HitRegion::Strip);
        // AskGone (answered in the terminal) takes the same path, even before the peek ran out.
        let gone = run(
            tucked,
            &pending
                .iter()
                .copied()
                .chain([RevealInput::Hold(false), RevealInput::Busy(false)])
                .collect::<Vec<_>>(),
        );
        assert!(!gone.tucked(), "the alert's own peek still runs");
        assert!(
            run(gone, &[RevealInput::PeekExpired]).tucked(),
            "then it tucks"
        );
        // A fullscreen game: the guard wins over the hold.
        assert_eq!(
            run(held, &[RevealInput::Fullscreen(true)]).region(),
            HitRegion::Empty
        );
    }

    #[test]
    fn always_is_the_pre_7e_island() {
        let r = mode(Always);
        assert_eq!(r.region(), HitRegion::Full);
        assert_eq!(
            run(r, &[RevealInput::PointerLeave]).region(),
            HitRegion::Full
        );
        assert_eq!(
            run(r, &[RevealInput::Desktop(false)]).region(),
            HitRegion::Full
        );
    }

    #[test]
    fn auto_hide_rests_tucked_on_the_strip() {
        let r = mode(AutoHide);
        assert!(r.tucked());
        assert_eq!(r.region(), HitRegion::Strip);
        // The desktop in front changes nothing in Auto-hide.
        assert_eq!(
            run(r, &[RevealInput::Desktop(true)]).region(),
            HitRegion::Strip
        );
    }

    #[test]
    fn over_apps_follows_the_foreground() {
        let r = mode(OverApps);
        assert_eq!(
            run(r, &[RevealInput::Desktop(true)]).region(),
            HitRegion::Full
        );
        let app = run(
            r,
            &[RevealInput::Desktop(true), RevealInput::Desktop(false)],
        );
        assert_eq!(app.region(), HitRegion::Strip);
        // Still hover- and peek-revealable over an app.
        assert!(!run(app, &[RevealInput::StripHover]).tucked());
        assert!(!run(app, &[RevealInput::PeekStart]).tucked());
    }

    #[test]
    fn dwell_reveals_and_leave_tucks() {
        let r = run(mode(AutoHide), &[RevealInput::StripHover]);
        assert_eq!(r.region(), HitRegion::Full);
        let r = run(r, &[RevealInput::PointerEnter, RevealInput::PointerLeave]);
        assert_eq!(r.region(), HitRegion::Strip);
    }

    #[test]
    fn quick_pass_does_not_reveal() {
        // Leave arrives before the hover timer: no StripHover, still tucked.
        let mut d = Dwell::default();
        assert!(d.on_move());
        assert!(
            !d.on_move(),
            "repeated moves must not re-arm the hover timer"
        );
        let r = run(mode(AutoHide), &[d.on_leave()]);
        assert!(r.tucked());
        // The next pass arms again.
        assert!(d.on_move());
        assert_eq!(d.on_hover(), RevealInput::StripHover);
        assert!(d.on_move());
    }

    #[test]
    fn pointer_enter_over_the_strip_is_ignored() {
        // Only the dwell reveals; a move over the strip is not an island hover.
        assert!(run(mode(AutoHide), &[RevealInput::PointerEnter]).tucked());
    }

    #[test]
    fn peek_holds_then_tucks() {
        let s = mode(AutoHide).step(RevealInput::PeekStart);
        assert!(s.arm_peek);
        assert!(!s.reveal.tucked());
        assert!(run(s.reveal, &[RevealInput::PeekExpired]).tucked());
    }

    #[test]
    fn hover_during_peek_keeps_it_open_until_leave() {
        let r = run(
            mode(AutoHide),
            &[
                RevealInput::PeekStart,
                RevealInput::PointerEnter,
                RevealInput::PeekExpired,
            ],
        );
        assert!(!r.tucked(), "the pointer is still on the island");
        assert!(run(r, &[RevealInput::PointerLeave]).tucked());
        // Leaving during the peek: it stays until the peek ends.
        let r = run(
            mode(AutoHide),
            &[
                RevealInput::PeekStart,
                RevealInput::PointerEnter,
                RevealInput::PointerLeave,
            ],
        );
        assert!(!r.tucked());
        assert!(run(r, &[RevealInput::PeekExpired]).tucked());
    }

    #[test]
    fn busy_and_hold_keep_it_revealed() {
        let r = run(mode(AutoHide), &[RevealInput::Busy(true)]);
        assert!(!r.tucked());
        assert!(!run(r, &[RevealInput::PointerLeave]).tucked());
        assert!(run(r, &[RevealInput::Busy(false)]).tucked());
        let r = run(mode(AutoHide), &[RevealInput::Hold(true)]);
        assert!(!r.tucked());
        assert!(run(r, &[RevealInput::Hold(false)]).tucked());
    }

    #[test]
    fn a_live_lyric_holds_the_island_until_it_clears_but_never_over_fullscreen() {
        let r = run(mode(AutoHide), &[RevealInput::Lyrics(true)]);
        assert_eq!(r.region(), HitRegion::Full);
        assert!(!run(r, &[RevealInput::PointerLeave]).tucked());
        assert!(run(r, &[RevealInput::Lyrics(false)]).tucked());
        let full = run(r, &[RevealInput::Fullscreen(true)]);
        assert_eq!(
            full.region(),
            HitRegion::Empty,
            "fullscreen wins over lyrics"
        );
        let back = run(full, &[RevealInput::Fullscreen(false)]);
        assert_eq!(
            back.region(),
            HitRegion::Full,
            "the hold returns after fullscreen"
        );
    }

    #[test]
    fn fullscreen_guard_wins() {
        for m in IslandVisibility::ALL {
            let r = run(
                mode(m),
                &[
                    RevealInput::Desktop(true),
                    RevealInput::StripHover,
                    RevealInput::Fullscreen(true),
                ],
            );
            assert_eq!(r.region(), HitRegion::Empty, "{m:?}");
            assert!(r.tucked());
            let s = r.step(RevealInput::PeekStart);
            assert!(!s.arm_peek, "peeks are suppressed");
            assert_eq!(s.reveal.region(), HitRegion::Empty);
            assert_eq!(
                run(r, &[RevealInput::StripHover]).region(),
                HitRegion::Empty
            );
        }
        let back = run(
            mode(AutoHide),
            &[
                RevealInput::Fullscreen(true),
                RevealInput::Fullscreen(false),
            ],
        );
        assert_eq!(back.region(), HitRegion::Strip);
    }

    #[test]
    fn visibility_round_trips_and_defaults() {
        assert_eq!(IslandVisibility::default(), AutoHide);
        for (i, v) in IslandVisibility::ALL.into_iter().enumerate() {
            assert_eq!(v.index(), i);
            assert_eq!(IslandVisibility::from_index(i), v);
            assert_eq!(IslandVisibility::from(String::from(v)), v);
        }
        assert_eq!(IslandVisibility::from("nope".to_owned()), AutoHide);
        assert_eq!(IslandVisibility::from_index(9), Always);
    }
}
