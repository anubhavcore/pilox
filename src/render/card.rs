//! Expanded card layout (UI_SPEC §3): tab strip, divider, active dot, view areas, and
//! hit-testing. Pure functions over DIPs in card-local coordinates (origin at the card's
//! top-left), unit tested; the proxy window only supplies the pointer position.

use std::sync::atomic::{AtomicBool, Ordering};

/// Card width (UI_SPEC §2, Expanded).
pub const CARD_W: f32 = 420.0;
pub const STRIP_H: f32 = 32.0;
pub const ICON: f32 = 16.0;
pub const PITCH: f32 = 25.0;
pub const ICON_TOP: f32 = 8.0;
pub const DOT: f32 = 3.0;
/// Gap between the icon's bottom and the dot's top.
pub const DOT_GAP: f32 = 5.0;
pub const DIVIDER_W: f32 = 1.0;
pub const DIVIDER_H: f32 = 14.0;
pub const PAD: f32 = 12.0;
/// Top of every view's content: the strip, its active dot and a 6 DIP breath.
pub const VIEW_TOP: f32 = STRIP_H + 6.0;
pub const TILE_GAP: f32 = 8.0;
pub const TILE_RADIUS: f32 = 14.0;
/// Minimum pointer target (UI_SPEC §6).
pub const MIN_TARGET: f32 = 28.0;
/// Horizontal shift of a view during a tab switch (UI_SPEC §5).
pub const VIEW_SHIFT: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Music,
    /// Pinned sites of the web drawer (UI_SPEC §4 "Web").
    Web,
    Notifications,
    /// AI agent sessions (UI_SPEC tab 4).
    Agents,
    Shelf,
    Clipboard,
    /// Calendar, reminder button, PC stats and date (UI_SPEC §4); holds the reminder field.
    Widgets,
    Controls,
    /// PC Deck: the phone page's QR code and state (UI_SPEC tab 10).
    Deck,
    /// OBS link, REC / LIVE, chat drawer, export and call (UI_SPEC §3 tab 11).
    Stream,
    /// Focus Mode (Step 9d): the ring, presets, the custom stepper and the session controls.
    Focus,
}

/// Strip order of UI_SPEC 3 (Music, Web, Notifications, Agents, Shelf, Clipboard, Widgets,
/// Controls, Deck, Stream, then Focus); the gear after the divider opens the Settings window.
pub const TABS: [Tab; 11] = [
    Tab::Music,
    Tab::Web,
    Tab::Notifications,
    Tab::Agents,
    Tab::Shelf,
    Tab::Clipboard,
    Tab::Widgets,
    Tab::Controls,
    Tab::Deck,
    Tab::Stream,
    Tab::Focus,
];
pub const TAB_COUNT: usize = TABS.len();

impl Tab {
    pub fn index(self) -> usize {
        match self {
            Tab::Music => 0,
            Tab::Web => 1,
            Tab::Notifications => 2,
            Tab::Agents => 3,
            Tab::Shelf => 4,
            Tab::Clipboard => 5,
            Tab::Widgets => 6,
            Tab::Controls => 7,
            Tab::Deck => 8,
            Tab::Stream => 9,
            Tab::Focus => 10,
        }
    }

    /// Card height while this view is shown (UI_SPEC §2 and §4: 150 for Music, up to 300).
    pub fn view_height(self) -> f32 {
        match self {
            Tab::Music => super::media_view::MUSIC_H,
            Tab::Web => super::web_view::WEB_H,
            Tab::Stream => super::stream_view::STREAM_H,
            Tab::Focus => super::focus_view::FOCUS_H,
            Tab::Notifications => super::notif_view::NOTIF_H,
            Tab::Agents => super::agents_view::AGENTS_H,
            Tab::Deck => super::deck_view::DECK_H,
            Tab::Controls => super::controls_view::CONTROLS_H,
            Tab::Shelf => super::data_view::SHELF_H,
            Tab::Clipboard => super::data_view::CLIP_H,
            Tab::Widgets => super::widgets_view::WIDGETS_H,
        }
    }

    /// Next shown tab in strip order (`dir` > 0) or previous, wrapping.
    pub fn step(self, dir: i32) -> Tab {
        self.step_in(dir, notifications())
    }

    fn step_in(self, dir: i32, notif: bool) -> Tab {
        let n = TABS.len() as i32;
        let next = |t: Tab| TABS[(t.index() as i32 + dir.signum()).rem_euclid(n) as usize];
        let t = next(self);
        if Slot::Tab(t).shown(notif) {
            t
        } else {
            next(t)
        }
    }
}

/// Whether this Pilox can read other apps' notifications (it has a package identity): without
/// it their tab is not there at all. Set once, before the card is built.
static NOTIFICATIONS: AtomicBool = AtomicBool::new(false);

pub fn set_notifications(on: bool) {
    NOTIFICATIONS.store(on, Ordering::Relaxed);
}

pub fn notifications() -> bool {
    NOTIFICATIONS.load(Ordering::Relaxed)
}

/// One slot of the strip: module tabs, the divider, then the gear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Tab(Tab),
    Divider,
    /// Opens the standalone Settings window (Step 5b); not a tab, it has no view.
    Gear,
}

impl Slot {
    fn shown(self, notif: bool) -> bool {
        notif || self != Slot::Tab(Tab::Notifications)
    }
}

/// Every slot: the modules, the divider, then the gear. `shown` ones close up.
pub const STRIP: [Slot; 13] = [
    Slot::Tab(Tab::Music),
    Slot::Tab(Tab::Web),
    Slot::Tab(Tab::Notifications),
    Slot::Tab(Tab::Agents),
    Slot::Tab(Tab::Shelf),
    Slot::Tab(Tab::Clipboard),
    Slot::Tab(Tab::Widgets),
    Slot::Tab(Tab::Controls),
    Slot::Tab(Tab::Deck),
    Slot::Tab(Tab::Stream),
    Slot::Tab(Tab::Focus),
    Slot::Divider,
    Slot::Gear,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
}

/// Centre x of a slot among the shown ones; the group is centred on the card. A hidden slot
/// is at the first one's place. Pure.
fn slot_x_in(slot: Slot, notif: bool) -> f32 {
    let shown = || STRIP.iter().filter(|s| s.shown(notif));
    let i = shown().position(|s| *s == slot).unwrap_or(0);
    let mid = shown().count().saturating_sub(1) as f32 * 0.5;
    CARD_W * 0.5 + (i as f32 - mid) * PITCH
}

fn slot_x(slot: Slot) -> f32 {
    slot_x_in(slot, notifications())
}

pub fn tab_center_x(tab: Tab) -> f32 {
    slot_x(Slot::Tab(tab))
}

fn icon_box(cx: f32) -> Rect {
    Rect {
        x: cx - ICON * 0.5,
        y: ICON_TOP,
        w: ICON,
        h: ICON,
    }
}

pub fn icon_rect(tab: Tab) -> Rect {
    icon_box(tab_center_x(tab))
}

/// The gear's icon box, right of the divider.
pub fn gear_rect() -> Rect {
    icon_box(slot_x(Slot::Gear))
}

pub fn divider_rect() -> Rect {
    Rect {
        x: slot_x(Slot::Divider) - DIVIDER_W * 0.5,
        y: ICON_TOP + (ICON - DIVIDER_H) * 0.5,
        w: DIVIDER_W,
        h: DIVIDER_H,
    }
}

/// Top-left of the active dot when centred under the icon at `center_x`.
pub fn dot_origin(center_x: f32) -> (f32, f32) {
    (center_x - DOT * 0.5, ICON_TOP + ICON + DOT_GAP)
}

/// A pointer target of at least 28x28 DIP centred on an icon box.
fn target_of(icon: Rect) -> Rect {
    let (cx, cy) = icon.center();
    let s = MIN_TARGET.max(ICON);
    Rect {
        x: cx - s * 0.5,
        y: cy - s * 0.5,
        w: s,
        h: s,
    }
}

/// Pointer target of a tab: at least 28x28 DIP, centred on the icon.
pub fn tab_target(tab: Tab) -> Rect {
    target_of(icon_rect(tab))
}

/// The gear is under a card-local point: its target, minus the part nearer to the last tab
/// (the targets overlap by 3 DIP when one pitch apart). Pure.
pub fn gear_hit(p: (f32, f32)) -> bool {
    target_of(gear_rect()).contains(p) && hit_test(p).is_none()
}

/// What a card-local point hits. Targets may overlap when tabs sit one pitch apart (28 > 25);
/// the nearest icon centre wins.
pub fn hit_test(p: (f32, f32)) -> Option<Tab> {
    let mut best: Option<(Tab, f32)> = None;
    for tab in TABS {
        let r = tab_target(tab);
        if r.contains(p) && Slot::Tab(tab).shown(notifications()) {
            let (cx, cy) = r.center();
            let d = (p.0 - cx).powi(2) + (p.1 - cy).powi(2);
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((tab, d));
            }
        }
    }
    best.map(|(t, _)| t)
}

/// Converts a proxy client point (physical px) to card-local DIPs. `island_x_px`/`island_y_px`
/// is the body's top-left in the window, `body_w` the current body width in DIPs; the card
/// content is centred in the body.
pub fn card_point(client: (i32, i32), island: (f32, f32), body_w: f32, scale: f32) -> (f32, f32) {
    let s = if scale > 0.0 { scale } else { 1.0 };
    let x = (client.0 as f32 - island.0) / s - (body_w - CARD_W) * 0.5;
    let y = (client.1 as f32 - island.1) / s;
    (x, y)
}

/// Strongest pull of a hovered tab glyph towards the pointer, DIP (ARCHITECTURE §8.4).
pub const MAGNET_MAX: f32 = 6.0;

/// Offset of a hovered glyph: `clamp((pointer - centre) * 0.25, ±6 DIP)` per axis. Pure.
pub fn magnet_pull(pointer: (f32, f32), centre: (f32, f32)) -> (f32, f32) {
    let f = |p: f32, c: f32| {
        let d = (p - c) * 0.25;
        if d.is_finite() {
            d.clamp(-MAGNET_MAX, MAGNET_MAX)
        } else {
            0.0
        }
    };
    (f(pointer.0, centre.0), f(pointer.1, centre.1))
}

/// Icon opacity (UI_SPEC §3): active 100 %, hovered 85 %, inactive 55 %; a hidden tab 0.
pub fn icon_opacity(tab: Tab, active: Tab, hovered: Option<Tab>) -> f32 {
    if !Slot::Tab(tab).shown(notifications()) {
        0.0
    } else if tab == active {
        1.0
    } else if hovered == Some(tab) {
        0.85
    } else {
        0.55
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_is_centred_with_the_spec_pitch_with_or_without_notifications() {
        for (notif, count) in [(true, 13), (false, 12)] {
            let xs: Vec<f32> = STRIP
                .iter()
                .filter(|s| s.shown(notif))
                .map(|&s| slot_x_in(s, notif))
                .collect();
            assert_eq!(xs.len(), count);
            assert!(((xs[0] + xs[count - 1]) * 0.5 - CARD_W * 0.5).abs() < 1e-4);
            assert!(xs.windows(2).all(|w| (w[1] - w[0] - PITCH).abs() < 1e-4));
        }
        // The divider separates the module tabs from the gear, which is last and not a tab.
        assert_eq!(STRIP[STRIP.len() - 1], Slot::Gear);
        assert_eq!(STRIP[STRIP.len() - 2], Slot::Divider);
        assert_eq!(STRIP.len(), TABS.len() + 2);
    }

    #[test]
    fn icon_divider_and_dot_geometry() {
        let r = icon_rect(Tab::Music);
        assert_eq!((r.w, r.h, r.y), (16.0, 16.0, 8.0));
        let d = divider_rect();
        assert_eq!((d.w, d.h), (1.0, 14.0));
        assert!(
            (d.center().1 - r.center().1).abs() < 1e-4,
            "divider centred on the icons"
        );
        let (dx, dy) = dot_origin(tab_center_x(Tab::Music));
        assert!((dx + DOT * 0.5 - r.center().0).abs() < 1e-4);
        assert_eq!(dy, r.y + r.h + 5.0);
        assert!(dy + DOT <= STRIP_H, "dot stays inside the 32 DIP strip");
    }

    /// Tests run without a package identity, like the plain exe.
    fn shown_tabs() -> impl Iterator<Item = Tab> {
        TABS.into_iter().filter(|t| *t != Tab::Notifications)
    }

    #[test]
    fn hit_test_finds_each_tab_and_nothing_else() {
        for tab in shown_tabs() {
            let (cx, cy) = icon_rect(tab).center();
            assert_eq!(hit_test((cx, cy)), Some(tab));
            // Edges of the 28x28 target still hit (horizontally a neighbour one pitch away is
            // nearer past the midpoint); just outside does not.
            assert_eq!(hit_test((cx, cy + 13.9)), Some(tab));
            assert_eq!(hit_test((cx - 12.0, cy - 13.9)), Some(tab));
            assert_eq!(hit_test((cx, cy + 14.5)), None);
        }
        assert_eq!(
            hit_test((slot_x(Slot::Divider), 16.0)),
            None,
            "divider is not a target"
        );
        assert_eq!(hit_test((5.0, 5.0)), None);
        assert_eq!(hit_test((CARD_W / 2.0, 120.0)), None);
        assert_eq!(hit_test((f32::NAN, 16.0)), None);
    }

    #[test]
    fn overlapping_targets_resolve_to_the_nearest_centre() {
        // Two tabs one pitch apart have 3 DIP of overlap; a point just right of the midpoint
        // belongs to the right one. Simulated with the target rects directly.
        let a = Rect {
            x: 0.0,
            y: 0.0,
            w: 28.0,
            h: 28.0,
        };
        let b = Rect {
            x: 25.0,
            y: 0.0,
            w: 28.0,
            h: 28.0,
        };
        let p = (26.6, 14.0);
        assert!(a.contains(p) && b.contains(p));
        let da = (p.0 - a.center().0).abs();
        let db = (p.0 - b.center().0).abs();
        assert!(db < da);
    }

    #[test]
    fn the_gear_is_a_target_but_not_a_tab() {
        let (cx, cy) = gear_rect().center();
        assert!(gear_hit((cx, cy)));
        assert_eq!(hit_test((cx, cy)), None);
        assert!(gear_hit((cx + 13.0, cy - 13.0)));
        assert!(!gear_hit((cx, cy + 14.5)));
        // The last tab keeps its own centre; the divider between them is nobody's.
        let (sx, sy) = icon_rect(Tab::Focus).center();
        assert!(!gear_hit((sx, sy)));
        assert!(!gear_hit(divider_rect().center()));
        assert!((cx - tab_center_x(Tab::Focus) - 2.0 * PITCH).abs() < 1e-4);
        assert_eq!(Tab::Music.view_height(), 150.0);
    }

    #[test]
    fn magnetic_pull_is_a_quarter_of_the_offset_clamped_to_6() {
        assert_eq!(magnet_pull((10.0, 10.0), (10.0, 10.0)), (0.0, 0.0));
        assert_eq!(magnet_pull((14.0, 6.0), (10.0, 10.0)), (1.0, -1.0));
        assert_eq!(magnet_pull((100.0, -100.0), (10.0, 10.0)), (6.0, -6.0));
        assert_eq!(magnet_pull((f32::NAN, 0.0), (0.0, 0.0)), (0.0, 0.0));
    }

    #[test]
    fn tab_stepping_wraps() {
        assert_eq!(Tab::Music.step(1), Tab::Web);
        assert_eq!(Tab::Controls.step(1), Tab::Deck);
        assert_eq!(Tab::Web.step_in(1, true), Tab::Notifications);
        assert_eq!(Tab::Notifications.step_in(1, true), Tab::Agents);
        assert_eq!(Tab::Agents.step_in(-1, true), Tab::Notifications);
        // Without an identity the tab is passed over.
        assert_eq!(Tab::Web.step(1), Tab::Agents);
        assert_eq!(Tab::Agents.step(-1), Tab::Web);
        assert_eq!(Tab::Deck.step(1), Tab::Stream);
        assert_eq!(Tab::Stream.step(1), Tab::Focus);
        // The gear is not a tab: stepping wraps Focus -> Music.
        assert_eq!(Tab::Focus.step(1), Tab::Music);
        assert_eq!(Tab::Music.step(-1), Tab::Focus);
        for (i, t) in TABS.iter().enumerate() {
            assert_eq!(t.index(), i);
        }
        assert_eq!(Tab::Music.step(0), Tab::Music);
    }

    #[test]
    fn client_points_map_to_card_coordinates() {
        // Body 420 wide at (180, 0) px in the window, 150 % scale.
        let p = card_point((180 + 315, 24), (180.0, 0.0), CARD_W, 1.5);
        assert!((p.0 - 210.0).abs() < 1e-4 && (p.1 - 16.0).abs() < 1e-4);
        // While the body is narrower than the card, content stays centred.
        let p = card_point((180 + 150, 24), (180.0, 0.0), 200.0, 1.5);
        assert!((p.0 - (100.0 + 110.0)).abs() < 1e-4);
        assert_eq!(card_point((0, 0), (0.0, 0.0), CARD_W, 0.0), (0.0, 0.0));
    }

    #[test]
    fn icon_opacities_follow_the_spec() {
        assert_eq!(icon_opacity(Tab::Music, Tab::Music, None), 1.0);
        assert_eq!(icon_opacity(Tab::Music, Tab::Music, Some(Tab::Music)), 1.0);
        assert_eq!(
            icon_opacity(Tab::Stream, Tab::Music, Some(Tab::Stream)),
            0.85
        );
        assert_eq!(icon_opacity(Tab::Stream, Tab::Music, None), 0.55);
        assert_eq!(icon_opacity(Tab::Notifications, Tab::Music, None), 0.0);
    }
}
