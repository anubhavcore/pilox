//! Pure island state decisions (UI_SPEC §2, ARCHITECTURE §5.4). Input messages and `--demo` are
//! translated into an `Intent`; `decide` returns the next state and what to do with the two
//! one-shot hover timers. No OS calls, fully unit tested.

pub mod reveal;

/// Island states (ARCHITECTURE §5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandState {
    Hidden,
    Compact,
    Peek,
    Expanded,
    /// A module alert (Phase 3: track change) shown for `ALERT_TTL_MS`, then back to Compact.
    Alert,
    /// The slim telemetry strip over a borderless fullscreen game (UI_SPEC §2).
    GameStrip,
    /// The header bar of an open web drawer; the drawer window hangs below it (UI_SPEC §4).
    Drawer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    PointerEnter,
    PointerLeave,
    /// Primary-button release on the island outside any interactive element.
    Click,
    /// The 120 ms rest timer fired.
    OpenTimer,
    /// The 250 ms leave timer fired.
    CloseTimer,
    /// Ctrl+Alt+N (or `--demo`).
    ToggleOpen,
    /// Ctrl+Alt+H.
    ToggleHidden,
    /// A module wants to show an alert.
    Alert,
    /// The alert's one-shot ttl timer fired.
    AlertTimer,
    /// A borderless fullscreen game is in front and the setting asks for the strip.
    GameStrip,
    /// A fullscreen application the island must not show over.
    GameHide,
    /// The fullscreen application left.
    GameEnd,
    /// A pinned site was chosen: the card becomes the drawer's header.
    DrawerOpen,
    /// The header was clicked (or the drawer failed): back to rest.
    DrawerClose,
}

/// The island is away from its resting pill (card, alert, drawer, game strip): auto-hide keeps
/// it revealed (`reveal::RevealInput::Busy`).
pub fn busy(state: IslandState) -> bool {
    !matches!(state, IslandState::Compact | IslandState::Hidden)
}

/// How long an alert stays up.
pub const ALERT_TTL_MS: u32 = 3000;

/// The pointer must rest on the pill this long before the card opens.
pub const OPEN_DELAY_MS: u32 = 120;
/// The card closes this long after the pointer left it.
pub const CLOSE_DELAY_MS: u32 = 250;

/// Pointer tracking plus which one-shot timers are armed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hover {
    pub inside: bool,
    pub open_armed: bool,
    pub close_armed: bool,
    /// Game mode: the island rests as the strip instead of the compact pill.
    pub strip: bool,
    /// An alert that waits for the owner (an agent's permission card, Step 8): it stays up
    /// with no ttl, and the pointer on it neither peeks nor opens the card.
    pub held: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerOp {
    Keep,
    Arm,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub state: IslandState,
    pub hover: Hover,
    pub open: TimerOp,
    pub close: TimerOp,
}

/// What a primary-button release on the proxy means. `hit` is the card element under the
/// pointer (only meaningful while Expanded).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClickAction {
    Island(Intent),
    SelectTab(crate::render::card::Tab),
    /// A target of the visible view (only passed while that view is shown).
    View(ViewTarget),
    Nothing,
}

/// A pointer target inside the visible view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewTarget {
    /// A Music-view control.
    Media(crate::modules::media::Control),
    /// The gear right of the strip's divider: opens (or focuses) the Settings window.
    Gear,
    /// A Controls-view slider, tile or power segment.
    Controls(crate::render::controls_view::ControlTarget),
    Clip(crate::render::data_view::ClipTarget),
    Shelf(crate::render::data_view::ShelfTarget),
    Remind(crate::render::data_view::RemindTarget),
    Widgets(crate::render::widgets_view::WidgetsTarget),
    Web(crate::render::web_view::WebTarget),
    Stream(crate::render::stream_view::StreamTarget),
    Focus(crate::render::focus_view::FocusTarget),
    Agents(crate::render::agents_view::AgentsTarget),
    Deck(crate::render::deck_view::DeckTarget),
    /// The Notifications view's Settings button (shown while notifications cannot be read).
    NotifSettings,
}

pub fn click_action(
    state: IslandState,
    hit: Option<crate::render::card::Tab>,
    target: Option<ViewTarget>,
) -> ClickAction {
    match (state, hit, target) {
        (IslandState::Expanded, Some(tab), _) => ClickAction::SelectTab(tab),
        (IslandState::Expanded, None, Some(t)) => ClickAction::View(t),
        (IslandState::Expanded | IslandState::Hidden, _, _) => ClickAction::Nothing,
        (IslandState::Drawer, _, _) => ClickAction::Island(Intent::DrawerClose),
        (
            IslandState::Compact | IslandState::Peek | IslandState::Alert | IslandState::GameStrip,
            _,
            _,
        ) => ClickAction::Island(Intent::Click),
    }
}

/// A click on the resting pill while Pilox records (the pill shows REC) stops the recording
/// instead of opening the card. Pure.
pub fn stops_recording(state: IslandState, recording: bool) -> bool {
    recording && matches!(state, IslandState::Compact | IslandState::Peek)
}

/// What a pointer on the resting pill means: Mochi's slot pokes it, anywhere else expands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillHit {
    Poke,
    Expand,
}

/// Mochi is drawn and takes the pointer: Compact or Peek with the companion on. The proxy's
/// hit region adds Mochi's body (the part below the pill) only then. Pure.
pub fn mochi_takes_pointer(state: IslandState, mochi: bool) -> bool {
    mochi && matches!(state, IslandState::Compact | IslandState::Peek)
}

/// `p` is pill-local DIP (body top-left) on a pill `w` DIP wide. Mochi's whole body box takes the pointer, the part
/// that hangs below the pill included. Pure.
pub fn pill_hit(state: IslandState, mochi: bool, w: f32, p: (f32, f32)) -> PillHit {
    use crate::render::mochi::{BODY_H, SLOT};
    if !mochi_takes_pointer(state, mochi) {
        return PillHit::Expand;
    }
    let inside = (p.0 - w * 0.5).abs() <= SLOT * 0.5 && (0.0..=BODY_H).contains(&p.1);
    if inside {
        PillHit::Poke
    } else {
        PillHit::Expand
    }
}

/// Which button released over the pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// What a click on Mochi does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MochiIntent {
    /// Squish and the happy face.
    Poke,
    /// Bring the terminal of the agent (process id) that drives Mochi's mood forward.
    Focus(u32),
    /// Start or cancel the focus sprint.
    Sprint,
}

/// A click translated: on Mochi, the left button focuses the agent that drives the mood (its
/// pid, when there is one) or pokes, the right button toggles the sprint; anywhere else
/// nothing (the pill's own handling runs). Pure.
pub fn mochi_intent(button: Button, hit: PillHit, agent: Option<u32>) -> Option<MochiIntent> {
    if hit != PillHit::Poke {
        return None;
    }
    Some(match (button, agent) {
        (Button::Right, _) => MochiIntent::Sprint,
        (Button::Left, Some(pid)) => MochiIntent::Focus(pid),
        (Button::Left, None) => MochiIntent::Poke,
    })
}

/// How much longer the pointer rests on Mochi before the card opens: Mochi fills the pill, so
/// resting there has to open it, but a quick click still pokes first.
pub const PET_OPEN_DELAY_MS: u32 = 450;

/// The hover-open timer fired while the pointer rests on Mochi: the card waits once more. Pure.
pub fn defer_open(state: IslandState, over_mochi: bool) -> bool {
    over_mochi && matches!(state, IslandState::Compact | IslandState::Peek)
}

/// Tab whose icon shows the hover opacity: only while the card is open.
pub fn hover_tab(
    state: IslandState,
    hit: Option<crate::render::card::Tab>,
) -> Option<crate::render::card::Tab> {
    if state == IslandState::Expanded {
        hit
    } else {
        None
    }
}

/// Client coordinates from a mouse message lParam (signed 16-bit words: GET_X/Y_LPARAM).
pub fn client_point(lparam: isize) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

pub fn decide(state: IslandState, hover: Hover, intent: Intent) -> Decision {
    use IslandState::*;
    let mut d = Decision {
        state,
        hover,
        open: TimerOp::Keep,
        close: TimerOp::Keep,
    };
    let cancel_open = |d: &mut Decision| {
        if d.hover.open_armed {
            d.open = TimerOp::Cancel;
            d.hover.open_armed = false;
        }
    };
    let cancel_close = |d: &mut Decision| {
        if d.hover.close_armed {
            d.close = TimerOp::Cancel;
            d.hover.close_armed = false;
        }
    };
    // Where the island rests: the strip in game mode, the compact pill otherwise.
    let rest = if hover.strip { GameStrip } else { Compact };
    match intent {
        Intent::PointerEnter => {
            d.hover.inside = true;
            cancel_close(&mut d);
            if state == Alert && hover.held {
                // The pointer is on its way to the card's buttons.
            } else if matches!(state, Compact | Peek | Alert | GameStrip) {
                d.state = Peek;
                if !d.hover.open_armed {
                    d.open = TimerOp::Arm;
                    d.hover.open_armed = true;
                }
            }
        }
        Intent::PointerLeave => {
            d.hover.inside = false;
            cancel_open(&mut d);
            if matches!(state, Peek | Expanded) && !d.hover.close_armed {
                d.close = TimerOp::Arm;
                d.hover.close_armed = true;
            }
        }
        Intent::Click => {
            if matches!(state, Compact | Peek | Alert | GameStrip)
                && !(state == Alert && hover.held)
            {
                d.state = Expanded;
                cancel_open(&mut d);
                cancel_close(&mut d);
            }
        }
        Intent::OpenTimer => {
            d.hover.open_armed = false;
            if d.hover.inside
                && matches!(state, Compact | Peek | Alert | GameStrip)
                && !(state == Alert && hover.held)
            {
                d.state = Expanded;
            }
        }
        Intent::CloseTimer => {
            d.hover.close_armed = false;
            if !d.hover.inside && matches!(state, Peek | Expanded) {
                d.state = rest;
            }
        }
        Intent::ToggleOpen => {
            cancel_open(&mut d);
            cancel_close(&mut d);
            d.state = match state {
                Expanded | Drawer if d.hover.inside => Peek,
                Expanded | Drawer => rest,
                Hidden | Compact | Peek | Alert | GameStrip => Expanded,
            };
        }
        Intent::DrawerOpen => {
            if state != Hidden {
                cancel_open(&mut d);
                cancel_close(&mut d);
                d.state = Drawer;
            }
        }
        Intent::DrawerClose => {
            if state == Drawer {
                // The pointer that clicked the header is still over it: a peek, with no rest
                // timer (the card must not reopen by itself), closing when the pointer leaves.
                d.state = if d.hover.inside { Peek } else { rest };
            }
        }
        Intent::ToggleHidden => {
            cancel_open(&mut d);
            cancel_close(&mut d);
            d.hover.inside = false;
            d.state = if state == Hidden { rest } else { Hidden };
        }
        Intent::Alert => {
            // Never over an open card, a peek the pointer is in, or a hidden island.
            if state == Compact && !d.hover.inside {
                d.state = Alert;
            } else if hover.held && matches!(state, Compact | Peek) {
                // A held alert also takes over a peek: the pointer is already where the
                // buttons will be.
                cancel_open(&mut d);
                cancel_close(&mut d);
                d.state = Alert;
            }
        }
        Intent::AlertTimer => {
            if state == Alert && !hover.held {
                // Released under the pointer (a held card was answered): a peek that closes
                // when the pointer leaves, never the card.
                d.state = if d.hover.inside && !d.hover.strip {
                    Peek
                } else {
                    rest
                };
            }
        }
        Intent::GameStrip => {
            d.hover.strip = true;
            if matches!(state, Compact | Alert) {
                cancel_open(&mut d);
                d.state = GameStrip;
            }
        }
        Intent::GameHide => {
            cancel_open(&mut d);
            cancel_close(&mut d);
            d.hover.inside = false;
            d.hover.strip = false;
            d.state = Hidden;
        }
        Intent::GameEnd => {
            d.hover.strip = false;
            if state == GameStrip {
                d.state = Compact;
            }
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::IslandState::*;
    use super::*;

    fn run(start: IslandState, intents: &[Intent]) -> Decision {
        let mut d = Decision {
            state: start,
            hover: Hover::default(),
            open: TimerOp::Keep,
            close: TimerOp::Keep,
        };
        for &i in intents {
            d = decide(d.state, d.hover, i);
        }
        d
    }

    #[test]
    fn mochi_slot_pokes_and_the_rest_of_the_pill_expands() {
        // The body box in a 76 DIP pill: x 18..58, y 0..44 (8 DIP below the 36 DIP pill).
        let pill_hit = |s, on, p| super::pill_hit(s, on, 76.0, p);
        assert_eq!(pill_hit(Compact, true, (38.0, 18.0)), PillHit::Poke);
        assert_eq!(pill_hit(Compact, true, (18.0, 0.0)), PillHit::Poke);
        assert_eq!(pill_hit(Compact, true, (58.0, 44.0)), PillHit::Poke);
        assert_eq!(pill_hit(Compact, true, (26.0, 41.0)), PillHit::Poke);
        assert_eq!(pill_hit(Compact, true, (17.0, 18.0)), PillHit::Expand);
        assert_eq!(pill_hit(Compact, true, (59.0, 18.0)), PillHit::Expand);
        assert_eq!(pill_hit(Compact, true, (26.0, 45.0)), PillHit::Expand);
        assert_eq!(pill_hit(Compact, true, (70.0, 18.0)), PillHit::Expand);
        assert_eq!(pill_hit(Peek, true, (26.0, 42.0)), PillHit::Poke);
        // Off, or not shown (card, alert, strip, drawer): every click expands as before.
        assert_eq!(pill_hit(Compact, false, (26.0, 18.0)), PillHit::Expand);
        for s in [Expanded, Alert, GameStrip, Drawer, Hidden] {
            assert_eq!(pill_hit(s, true, (26.0, 18.0)), PillHit::Expand, "{s:?}");
        }
        assert!(defer_open(Peek, true));
        assert!(!defer_open(Peek, false));
        assert!(!defer_open(Expanded, true));
    }

    #[test]
    fn mochi_region_only_while_mochi_is_drawn() {
        assert!(mochi_takes_pointer(Compact, true));
        assert!(mochi_takes_pointer(Peek, true));
        assert!(!mochi_takes_pointer(Compact, false));
        for s in [Expanded, Alert, GameStrip, Drawer, Hidden] {
            assert!(!mochi_takes_pointer(s, true), "{s:?}");
        }
    }

    #[test]
    fn clicks_on_mochi_poke_focus_or_toggle_the_sprint() {
        use MochiIntent::*;
        let on = PillHit::Poke;
        assert_eq!(mochi_intent(Button::Left, on, None), Some(Poke));
        assert_eq!(mochi_intent(Button::Left, on, Some(42)), Some(Focus(42)));
        assert_eq!(mochi_intent(Button::Right, on, Some(42)), Some(Sprint));
        assert_eq!(mochi_intent(Button::Right, on, None), Some(Sprint));
        for b in [Button::Left, Button::Right] {
            assert_eq!(mochi_intent(b, PillHit::Expand, Some(1)), None);
        }
    }

    #[test]
    fn enter_peeks_and_arms_the_rest_timer_only() {
        let d = decide(Compact, Hover::default(), Intent::PointerEnter);
        assert_eq!(d.state, Peek);
        assert_eq!(d.open, TimerOp::Arm);
        assert_eq!(d.close, TimerOp::Keep);
        assert!(d.hover.inside && d.hover.open_armed && !d.hover.close_armed);
    }

    #[test]
    fn resting_120ms_opens_the_card() {
        let d = run(Compact, &[Intent::PointerEnter, Intent::OpenTimer]);
        assert_eq!(d.state, Expanded);
        assert!(!d.hover.open_armed);
    }

    #[test]
    fn crossing_the_pill_does_not_open_it() {
        let d = run(Compact, &[Intent::PointerEnter, Intent::PointerLeave]);
        assert_eq!(d.open, TimerOp::Cancel);
        assert_eq!(d.close, TimerOp::Arm);
        assert_eq!(d.state, Peek);
        // A rest timer that still fires after the leave (already queued) must not open it.
        let late = decide(d.state, d.hover, Intent::OpenTimer);
        assert_eq!(late.state, Peek);
        let closed = decide(late.state, late.hover, Intent::CloseTimer);
        assert_eq!(closed.state, Compact);
    }

    #[test]
    fn leaving_the_card_closes_after_the_delay() {
        let d = run(
            Compact,
            &[
                Intent::PointerEnter,
                Intent::OpenTimer,
                Intent::PointerLeave,
            ],
        );
        assert_eq!(d.state, Expanded, "must not close on leave itself");
        assert_eq!(d.close, TimerOp::Arm);
        let d = decide(d.state, d.hover, Intent::CloseTimer);
        assert_eq!(d.state, Compact);
        assert!(!d.hover.close_armed);
    }

    #[test]
    fn returning_within_250ms_cancels_the_close() {
        let d = run(
            Compact,
            &[
                Intent::PointerEnter,
                Intent::OpenTimer,
                Intent::PointerLeave,
                Intent::PointerEnter,
            ],
        );
        assert_eq!(d.close, TimerOp::Cancel);
        assert_eq!(d.open, TimerOp::Keep, "already open: no rest timer");
        assert_eq!(d.state, Expanded);
        // A close timer message already in the queue is ignored while the pointer is inside.
        let d = decide(d.state, d.hover, Intent::CloseTimer);
        assert_eq!(d.state, Expanded);
    }

    #[test]
    fn click_opens_immediately_and_cancels_the_rest_timer() {
        let d = run(Compact, &[Intent::PointerEnter, Intent::Click]);
        assert_eq!(d.state, Expanded);
        assert_eq!(d.open, TimerOp::Cancel);
        assert!(!d.hover.open_armed);
        // Clicking an open card is the card's business, not a state change.
        let d = decide(d.state, d.hover, Intent::Click);
        assert_eq!(d.state, Expanded);
        assert_eq!((d.open, d.close), (TimerOp::Keep, TimerOp::Keep));
    }

    #[test]
    fn hotkey_toggles_and_respects_the_pointer() {
        assert_eq!(run(Compact, &[Intent::ToggleOpen]).state, Expanded);
        assert_eq!(
            run(Compact, &[Intent::ToggleOpen, Intent::ToggleOpen]).state,
            Compact
        );
        let inside = run(
            Compact,
            &[Intent::PointerEnter, Intent::ToggleOpen, Intent::ToggleOpen],
        );
        assert_eq!(inside.state, Peek);
        assert!(!inside.hover.open_armed && !inside.hover.close_armed);
    }

    #[test]
    fn hotkey_open_does_not_arm_a_close_timer() {
        let d = run(Compact, &[Intent::ToggleOpen]);
        assert!(!d.hover.close_armed);
        assert_eq!(d.close, TimerOp::Keep);
    }

    #[test]
    fn hide_cancels_timers_and_ignores_pointer() {
        let d = run(Compact, &[Intent::PointerEnter, Intent::ToggleHidden]);
        assert_eq!(d.state, Hidden);
        assert_eq!(d.open, TimerOp::Cancel);
        assert!(!d.hover.inside);
        let d2 = decide(d.state, d.hover, Intent::PointerEnter);
        assert_eq!(d2.state, Hidden);
        assert_eq!(d2.open, TimerOp::Keep);
        let shown = decide(d.state, d.hover, Intent::ToggleHidden);
        assert_eq!(shown.state, Compact);
    }

    #[test]
    fn a_pill_tap_stops_only_a_running_recording() {
        assert!(stops_recording(Compact, true));
        assert!(stops_recording(Peek, true));
        assert!(!stops_recording(Compact, false));
        assert!(!stops_recording(Expanded, true));
        assert!(!stops_recording(Hidden, true));
        assert!(!stops_recording(Drawer, true));
    }

    #[test]
    fn clicks_and_hover_translate_by_state() {
        use crate::modules::media::Control;
        use crate::render::card::Tab;
        assert_eq!(
            click_action(Compact, None, None),
            ClickAction::Island(Intent::Click)
        );
        assert_eq!(
            click_action(Peek, Some(Tab::Stream), None),
            ClickAction::Island(Intent::Click)
        );
        assert_eq!(
            click_action(Alert, None, Some(ViewTarget::Media(Control::Next))),
            ClickAction::Island(Intent::Click)
        );
        assert_eq!(
            click_action(
                Expanded,
                Some(Tab::Stream),
                Some(ViewTarget::Media(Control::Next))
            ),
            ClickAction::SelectTab(Tab::Stream)
        );
        assert_eq!(
            click_action(
                Expanded,
                None,
                Some(ViewTarget::Media(Control::Scrub(0.25)))
            ),
            ClickAction::View(ViewTarget::Media(Control::Scrub(0.25)))
        );
        assert_eq!(click_action(Expanded, None, None), ClickAction::Nothing);
        assert_eq!(
            click_action(Expanded, None, Some(ViewTarget::Gear)),
            ClickAction::View(ViewTarget::Gear)
        );
        // The gear only acts on the open card, like every other target.
        assert_eq!(
            click_action(Compact, None, Some(ViewTarget::Gear)),
            ClickAction::Island(Intent::Click)
        );
        assert_eq!(
            click_action(Hidden, None, Some(ViewTarget::Media(Control::Next))),
            ClickAction::Nothing
        );
        assert_eq!(hover_tab(Expanded, Some(Tab::Music)), Some(Tab::Music));
        assert_eq!(hover_tab(Peek, Some(Tab::Music)), None);
    }

    #[test]
    fn alerts_show_only_over_a_resting_pill_and_expire() {
        let d = run(Compact, &[Intent::Alert]);
        assert_eq!(d.state, Alert);
        assert_eq!(decide(d.state, d.hover, Intent::AlertTimer).state, Compact);
        for start in [Expanded, Hidden] {
            assert_eq!(run(start, &[Intent::Alert]).state, start);
        }
        assert_eq!(
            run(Compact, &[Intent::PointerEnter, Intent::Alert]).state,
            Peek
        );
        // Pointer over an alert peeks and arms the rest timer; a late ttl does nothing.
        let p = run(Compact, &[Intent::Alert, Intent::PointerEnter]);
        assert_eq!((p.state, p.open), (Peek, TimerOp::Arm));
        assert_eq!(decide(p.state, p.hover, Intent::AlertTimer).state, Peek);
        assert_eq!(
            run(Compact, &[Intent::Alert, Intent::ToggleOpen]).state,
            Expanded
        );
        assert_eq!(
            run(Compact, &[Intent::Alert, Intent::Click]).state,
            Expanded
        );
    }

    #[test]
    fn game_mode_rests_in_the_strip_and_leaves_it() {
        let d = run(Compact, &[Intent::GameStrip]);
        assert_eq!(d.state, GameStrip);
        assert!(d.hover.strip);
        // The card opens over the strip and closes back into it.
        let open = decide(d.state, d.hover, Intent::ToggleOpen);
        assert_eq!(open.state, Expanded);
        assert_eq!(
            decide(open.state, open.hover, Intent::ToggleOpen).state,
            GameStrip
        );
        // Pointer: peek, rest, leave and close all come back to the strip.
        let p = run(
            Compact,
            &[
                Intent::GameStrip,
                Intent::PointerEnter,
                Intent::PointerLeave,
                Intent::CloseTimer,
            ],
        );
        assert_eq!(p.state, GameStrip);
        // No alerts over the strip.
        assert_eq!(decide(d.state, d.hover, Intent::Alert).state, GameStrip);
        // An open card stays open when the game starts and rests in the strip afterwards.
        let e = run(Compact, &[Intent::ToggleOpen, Intent::GameStrip]);
        assert_eq!(e.state, Expanded);
        assert_eq!(
            decide(e.state, e.hover, Intent::ToggleOpen).state,
            GameStrip
        );
        let end = decide(d.state, d.hover, Intent::GameEnd);
        assert_eq!((end.state, end.hover.strip), (Compact, false));
        // Exclusive fullscreen hides; the game leaving does not show a user-hidden island.
        let h = run(Compact, &[Intent::PointerEnter, Intent::GameHide]);
        assert_eq!(h.state, Hidden);
        assert_eq!(h.open, TimerOp::Cancel);
        assert_eq!(
            decide(Hidden, Hover::default(), Intent::GameEnd).state,
            Hidden
        );
        assert_eq!(
            click_action(GameStrip, None, None),
            ClickAction::Island(Intent::Click)
        );
    }

    #[test]
    fn drawer_header_opens_from_the_card_and_closes_by_click_or_hotkey() {
        let d = run(
            Compact,
            &[Intent::PointerEnter, Intent::Click, Intent::DrawerOpen],
        );
        assert_eq!(d.state, Drawer);
        assert!(!d.hover.open_armed && !d.hover.close_armed);
        // Leaving or re-entering the header changes nothing; no alert covers it.
        for i in [
            Intent::PointerLeave,
            Intent::CloseTimer,
            Intent::PointerEnter,
            Intent::OpenTimer,
            Intent::Alert,
        ] {
            assert_eq!(decide(Drawer, d.hover, i).state, Drawer, "{i:?}");
        }
        assert_eq!(
            decide(Drawer, d.hover, Intent::PointerLeave).close,
            TimerOp::Keep
        );
        assert_eq!(
            click_action(Drawer, None, None),
            ClickAction::Island(Intent::DrawerClose)
        );
        // Closed by a click: a peek under the pointer, with no rest timer to reopen the card.
        let c = decide(Drawer, d.hover, Intent::DrawerClose);
        assert_eq!((c.state, c.open), (Peek, TimerOp::Keep));
        let gone = run(
            Compact,
            &[Intent::ToggleOpen, Intent::DrawerOpen, Intent::DrawerClose],
        );
        assert_eq!(gone.state, Compact);
        assert_eq!(
            run(Compact, &[Intent::DrawerOpen, Intent::ToggleOpen]).state,
            Compact
        );
        assert_eq!(
            run(Compact, &[Intent::DrawerOpen, Intent::ToggleHidden]).state,
            Hidden
        );
        assert_eq!(run(Hidden, &[Intent::DrawerOpen]).state, Hidden);
        assert_eq!(
            decide(Compact, Hover::default(), Intent::DrawerClose).state,
            Compact
        );
        // In game mode the drawer closes back into the strip.
        let g = run(Compact, &[Intent::GameStrip, Intent::DrawerOpen]);
        assert_eq!(g.state, Drawer);
        assert_eq!(
            decide(g.state, g.hover, Intent::DrawerClose).state,
            GameStrip
        );
    }

    #[test]
    fn lparam_points_are_sign_extended() {
        assert_eq!(client_point(0x0018_0140), (320, 24));
        assert_eq!(client_point(0xFFFE_FFFF), (-1, -2));
        assert_eq!(client_point(0), (0, 0));
    }

    #[test]
    fn timers_are_never_armed_twice() {
        // Every Arm must find the timer disarmed: replay random-ish sequences and check.
        let all = [
            Intent::PointerEnter,
            Intent::PointerLeave,
            Intent::Click,
            Intent::OpenTimer,
            Intent::CloseTimer,
            Intent::ToggleOpen,
            Intent::ToggleHidden,
            Intent::Alert,
            Intent::AlertTimer,
            Intent::GameStrip,
            Intent::GameHide,
            Intent::GameEnd,
            Intent::DrawerOpen,
            Intent::DrawerClose,
        ];
        let mut seed = 0x2545_f491_u32;
        let mut d = run(Compact, &[]);
        for _ in 0..20_000 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let i = all[(seed % all.len() as u32) as usize];
            let n = decide(d.state, d.hover, i);
            if n.open == TimerOp::Arm {
                assert!(!d.hover.open_armed, "open armed twice by {i:?}");
            }
            if n.close == TimerOp::Arm {
                assert!(!d.hover.close_armed, "close armed twice by {i:?}");
            }
            if n.open == TimerOp::Cancel {
                assert!(d.hover.open_armed);
            }
            if n.close == TimerOp::Cancel {
                assert!(d.hover.close_armed);
            }
            assert!(!(n.hover.open_armed && n.hover.close_armed));
            assert!(!n.hover.open_armed || n.hover.inside);
            assert!(!n.hover.close_armed || !n.hover.inside);
            d = n;
        }
    }

    #[test]
    fn a_held_alert_waits_for_the_owner() {
        let held = Hover {
            held: true,
            ..Hover::default()
        };
        let d = decide(Compact, held, Intent::Alert);
        assert_eq!(d.state, Alert);
        // The pointer on the card: no peek, no open timer.
        let e = decide(Alert, d.hover, Intent::PointerEnter);
        assert_eq!((e.state, e.open), (Alert, TimerOp::Keep));
        assert!(e.hover.inside);
        assert_eq!(decide(Alert, e.hover, Intent::OpenTimer).state, Alert);
        assert_eq!(decide(Alert, e.hover, Intent::Click).state, Alert);
        assert_eq!(
            decide(Alert, e.hover, Intent::AlertTimer).state,
            Alert,
            "no ttl"
        );
        assert_eq!(decide(Alert, e.hover, Intent::PointerLeave).state, Alert);
        // Answered under the pointer: a peek, not the card.
        let mut free = e.hover;
        free.held = false;
        assert_eq!(decide(Alert, free, Intent::AlertTimer).state, Peek);
        free.inside = false;
        assert_eq!(decide(Alert, free, Intent::AlertTimer).state, Compact);
        // A held alert takes over a peek the pointer is in.
        let p = run(Compact, &[Intent::PointerEnter]);
        let mut h = p.hover;
        h.held = true;
        let a = decide(p.state, h, Intent::Alert);
        assert_eq!((a.state, a.open), (Alert, TimerOp::Cancel));
        // Never over an open card.
        assert_eq!(decide(Expanded, held, Intent::Alert).state, Expanded);
    }
}
