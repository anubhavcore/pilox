//! Island motion state: the shape springs, content opacity, the view cross-fade and the tab
//! indicator, reduced every frame to a `Frame` of plain numbers. Pure and allocation-free; the
//! scene and the proxy region consume the `Frame`.

use windows::Win32::Foundation::POINT;

use super::card::{self, Tab, CARD_W, TAB_COUNT, VIEW_SHIFT};
use super::shape::{self, Mode, Outline, EAR_DIP, REGION_POINTS};
use super::spring::{
    Spring, SpringParams, COLLAPSE, CONTENT, EXPAND, MAGNET, REST_DIP, REST_OPACITY, REVEAL,
};
use super::tuck::Tuck;
use crate::platform::monitor::Layout;

pub use crate::intent::IslandState;

/// Gap between the monitor edge and the island in Floating mode (ARCHITECTURE §5.2).
pub const FLOAT_GAP_DIP: f32 = 8.0;
/// Level sliders (0..=1) shared by every view that shows them (UI_SPEC §5: they follow the
/// pointer directly and catch up on MAGNET when set by a key or by the system).
pub const SLIDERS: usize = 2;
pub const SLIDER_VOLUME: usize = 0;
pub const SLIDER_BRIGHTNESS: usize = 1;
/// Sliders rest within this fraction of their target.
const REST_LEVEL: f32 = 0.001;

/// Target `{width, height, radius, content_opacity}` in DIPs (UI_SPEC §2 table).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub content: f32,
}

/// The resting pill around the clock alone, DIP; its content widens it (`Fit::rest`).
pub const REST_W: f32 = 76.0;
/// A hovered pill is this much wider than the resting one, DIP.
const PEEK_GROW: f32 = 16.0;

pub fn target(state: IslandState, tab: Tab) -> Target {
    match state {
        IslandState::Hidden | IslandState::Compact => Target {
            width: REST_W,
            height: 36.0,
            radius: 18.0,
            content: 0.0,
        },
        IslandState::Peek => Target {
            width: REST_W + PEEK_GROW,
            height: 40.0,
            radius: 20.0,
            content: 0.0,
        },
        IslandState::Expanded => Target {
            width: CARD_W,
            height: tab.view_height(),
            radius: 28.0,
            content: 1.0,
        },
        IslandState::Alert => Target {
            width: 300.0,
            height: 44.0,
            radius: 22.0,
            content: 0.0,
        },
        IslandState::GameStrip => Target {
            width: 360.0,
            height: 28.0,
            radius: 14.0,
            content: 0.0,
        },
        IslandState::Drawer => Target {
            width: super::web_view::DRAWER_W,
            height: super::web_view::HEADER_H,
            radius: super::web_view::HEADER_H * 0.5,
            content: 0.0,
        },
    }
}

/// Content narrower or wider than the last by less than this (DIP) keeps the pill's width: no
/// jitter.
pub const FIT_DEADBAND: f32 = 2.0;

/// The widths the pill's content asks for, DIP.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// Compact (and Peek, plus its growth): the clock with whatever stands beside it.
    pub rest: f32,
    /// The Alert shape around its text, card or level bar: width and height.
    pub alert: (f32, f32),
    /// A live lyric line (Step 8b): Compact and Peek only, so an alert over it never inherits
    /// its width.
    pub lyric: Option<f32>,
}

impl Default for Fit {
    fn default() -> Self {
        Self {
            rest: REST_W,
            alert: (300.0, 44.0),
            lyric: None,
        }
    }
}

/// The shape target with the content's widths applied. Pure.
pub fn shape_target(state: IslandState, tab: Tab, fit: &Fit) -> Target {
    let mut t = target(state, tab);
    let lyric = fit.lyric.unwrap_or(0.0);
    match state {
        IslandState::Hidden | IslandState::Compact => t.width = fit.rest.max(lyric),
        IslandState::Peek => t.width = (fit.rest + PEEK_GROW).max(lyric),
        IslandState::Alert => (t.width, t.height) = fit.alert,
        IslandState::Expanded | IslandState::GameStrip | IslandState::Drawer => {}
    }
    t
}

pub use super::shape::smoothstep;

/// One frame of the island, physical pixels unless noted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub mode: Mode,
    pub scale: f32,
    /// Body top-left inside the window.
    pub x0: f32,
    pub y0: f32,
    pub w: f32,
    pub h: f32,
    /// Corner cuts, physical pixels.
    pub corners: Outline,
    pub ear: f32,
    pub pill_opacity: f32,
    /// Alert text over the clock, 0..=1.
    pub alert: f32,
    pub card_opacity: f32,
    pub view_opacity: [f32; TAB_COUNT],
    /// Horizontal view offsets, DIP.
    pub view_shift: [f32; TAB_COUNT],
    /// Centre x of the active-tab dot, card-local DIP.
    pub dot_x: f32,
    /// Slider levels, 0..=1.
    pub sliders: [f32; SLIDERS],
    /// Power-mode pill position in segments (0 = first), Controls view.
    pub segment: f32,
    /// Auto-hide: 0 revealed, 1 tucked above the screen edge (Step 7e).
    pub tuck: f32,
    /// Root opacity of the auto-hide slide: not a function of `tuck` alone, since the tuck
    /// tween and a reversed tuck carry their own fade (Step 7e-tuck).
    pub tuck_alpha: f32,
    /// Live lyric line in the compact pill (Step 8b), 0..=1: it takes the clock's place.
    pub lyric: f32,
    /// Room left of the clock for the glyph beside it (REC dot, moon, agent ring), DIP: it
    /// springs open, so the clock glides aside instead of jumping.
    pub lead: f32,
}

/// Physical outline that the current hit region was built from.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RegionKey {
    mode: Mode,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    top: i32,
    bottom: i32,
    squircle: bool,
    /// The rectangle added to the outline (Mochi's body), window client pixels.
    extra: Option<[i32; 4]>,
}

pub struct Island {
    pub width: Spring,
    pub height: Spring,
    pub radius: Spring,
    pub content: Spring,
    alert: Spring,
    presence: [Spring; TAB_COUNT],
    side: [f32; TAB_COUNT],
    dot: Spring,
    sliders: [Spring; SLIDERS],
    segment: Spring,
    /// Auto-hide slide: tween out, REVEAL spring back.
    tuck: Tuck,
    tab: Tab,
    state: IslandState,
    reduce_motion: bool,
    region: Option<RegionKey>,
    fit: Fit,
    lyric: Spring,
    lead: Spring,
}

impl Island {
    pub fn new(state: IslandState, tab: Tab) -> Self {
        let t = target(state, tab);
        let mut presence = [Spring::at_rest(0.0, CONTENT, REST_OPACITY); TAB_COUNT];
        presence[tab.index()] = Spring::at_rest(1.0, CONTENT, REST_OPACITY);
        Self {
            width: Spring::at_rest(t.width, COLLAPSE, REST_DIP),
            height: Spring::at_rest(t.height, COLLAPSE, REST_DIP),
            radius: Spring::at_rest(t.radius, COLLAPSE, REST_DIP),
            content: Spring::at_rest(t.content, CONTENT, REST_OPACITY),
            alert: Spring::at_rest(0.0, CONTENT, REST_OPACITY),
            presence,
            side: [1.0; TAB_COUNT],
            dot: Spring::at_rest(card::tab_center_x(tab), MAGNET, REST_DIP),
            sliders: [Spring::at_rest(0.0, MAGNET, REST_LEVEL); SLIDERS],
            segment: Spring::at_rest(1.0, MAGNET, REST_LEVEL),
            tuck: Tuck::rest(false),
            tab,
            state,
            reduce_motion: false,
            region: None,
            fit: Fit::default(),
            lyric: Spring::at_rest(0.0, CONTENT, REST_OPACITY),
            lead: Spring::at_rest(0.0, COLLAPSE, REST_DIP),
        }
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
    }

    fn params(&self, p: SpringParams) -> SpringParams {
        p.reduced(self.reduce_motion)
    }

    /// Retargets the shape. EXPAND when the target area is larger than the current area,
    /// COLLAPSE otherwise; value and velocity are never touched.
    pub fn retarget(&mut self, state: IslandState) {
        self.state = state;
        let t = shape_target(state, self.tab, &self.fit);
        let grow = t.width * t.height > self.width.value * self.height.value;
        let p = self.params(if grow { EXPAND } else { COLLAPSE });
        self.width.set_target(t.width, p);
        self.height.set_target(t.height, p);
        self.radius.set_target(t.radius, p);
        let c = self.params(CONTENT);
        self.content.set_target(t.content, c);
        // The strip's telemetry line and the drawer header replace the clock like an alert does.
        let a = if matches!(
            state,
            IslandState::Alert | IslandState::GameStrip | IslandState::Drawer
        ) {
            1.0
        } else {
            0.0
        };
        self.alert.set_target(a, c);
    }

    /// The width the pill's content needs at rest, its width and height in the Alert shape, and
    /// the room for the glyph beside the clock. Retargets when the current state shows one that moved. True when
    /// something has to animate.
    pub fn set_fit(&mut self, rest: f32, alert: (f32, f32), lead: f32) -> bool {
        let mut moved = false;
        if (self.fit.rest - rest).abs() >= FIT_DEADBAND {
            self.fit.rest = rest;
            moved |= matches!(self.state, IslandState::Compact | IslandState::Peek);
        }
        let (dw, dh) = (self.fit.alert.0 - alert.0, self.fit.alert.1 - alert.1);
        if dw.abs() >= FIT_DEADBAND || dh.abs() >= FIT_DEADBAND {
            self.fit.alert = alert;
            moved |= self.state == IslandState::Alert;
        }
        if moved {
            self.retarget(self.state);
        }
        if (self.lead.target - lead).abs() > 1e-3 {
            let p = self.params(if lead > self.lead.target {
                EXPAND
            } else {
                COLLAPSE
            });
            self.lead.set_target(lead, p);
            moved = true;
        }
        moved
    }

    /// The live lyric pill's width (`Some`) or none. Retargets while Compact or Peek, unless
    /// the change is under FIT_DEADBAND (a new line of nearly the same width). Returns
    /// true when the shape has to animate.
    pub fn set_lyric_width(&mut self, w: Option<f32>) -> bool {
        let same = match (self.fit.lyric, w) {
            (Some(a), Some(b)) => (a - b).abs() < FIT_DEADBAND,
            (None, None) => true,
            _ => false,
        };
        if same {
            return false;
        }
        self.fit.lyric = w;
        if matches!(self.state, IslandState::Compact | IslandState::Peek) {
            self.retarget(self.state);
            return true;
        }
        false
    }

    /// Engages (`on`) or releases the lyric line (the roll between lines runs in DWM,
    /// render/lyric_roll.rs). Returns true when the spring has to move.
    pub fn set_lyric(&mut self, on: bool) -> bool {
        let c = self.params(CONTENT);
        let a = if on { 1.0 } else { 0.0 };
        let moved = self.lyric.target != a;
        self.lyric.set_target(a, c);
        moved
    }

    /// Slides the island up out of view (`true`) or back (`false`). Returns true when the
    /// target changed. The tuck is a 320 ms smoothstep tween fading as 1 - p^2; the reveal is
    /// the critically damped REVEAL spring, taking over the tween's position and velocity.
    pub fn set_tucked(&mut self, tucked: bool) -> bool {
        let reveal = self.params(REVEAL);
        self.tuck.set(tucked, reveal, self.reduce_motion)
    }

    /// Jumps to tucked or revealed without animating (start-up).
    pub fn snap_tucked(&mut self, tucked: bool) {
        self.tuck.snap(tucked);
    }

    /// `--tuck-freeze` (demo screenshots): the tuck tween stops at progress `p`.
    pub fn freeze_tuck(&mut self, p: Option<f32>) {
        self.tuck.set_freeze(p);
    }

    /// Tucked and the slide has finished: nothing of the island is on screen any more.
    pub fn tuck_settled(&self) -> bool {
        self.tuck.settled()
    }

    /// Moves the tab indicator towards the hovered tab (or back to the active one): the
    /// magnetic indicator of ARCHITECTURE §8.4. Returns true when it was retargeted.
    pub fn set_hover_tab(&mut self, hovered: Option<Tab>) -> bool {
        let x = card::tab_center_x(hovered.unwrap_or(self.tab));
        if (self.dot.target - x).abs() < 1e-3 {
            return false;
        }
        let m = self.params(MAGNET);
        self.dot.set_target(x, m);
        true
    }

    /// Switches the visible view (UI_SPEC §5): the outgoing view fades out shifting against the
    /// direction of travel, the incoming one fades in from the other side, the dot follows on
    /// the MAGNET spring and the card height springs to the new view. Returns false when `tab`
    /// is already active.
    pub fn set_tab(&mut self, tab: Tab) -> bool {
        if tab == self.tab {
            return false;
        }
        let dir = if tab.index() > self.tab.index() {
            1.0
        } else {
            -1.0
        };
        let (out, inn) = (self.tab.index(), tab.index());
        self.side[out] = -dir;
        self.side[inn] = dir;
        let c = self.params(CONTENT);
        self.presence[out].set_target(0.0, c);
        self.presence[inn].set_target(1.0, c);
        let m = self.params(MAGNET);
        self.dot.set_target(card::tab_center_x(tab), m);
        self.tab = tab;
        if self.state == IslandState::Expanded {
            self.retarget(IslandState::Expanded);
        }
        true
    }

    /// Sets slider `i` to `level`: directly under the pointer (`follow` = true, which still
    /// needs one frame to be drawn), otherwise on the MAGNET spring. Returns true when a frame
    /// is needed.
    pub fn set_slider(&mut self, i: usize, level: f32, follow: bool) -> bool {
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let m = self.params(MAGNET);
        let Some(s) = self.sliders.get_mut(i) else {
            return false;
        };
        if follow {
            *s = Spring::at_rest(level, MAGNET, REST_LEVEL);
            return true;
        }
        if (s.target - level).abs() < REST_LEVEL {
            return false;
        }
        s.set_target(level, m);
        true
    }

    /// Slides the power-mode pill to segment `i` on MAGNET; returns true when it moves.
    pub fn set_segment(&mut self, i: usize) -> bool {
        let t = i as f32;
        if (self.segment.target - t).abs() < REST_LEVEL {
            return false;
        }
        let m = self.params(MAGNET);
        self.segment.set_target(t, m);
        true
    }

    /// Re-applies the current targets with (possibly) new spring parameters.
    pub fn refresh_params(&mut self) {
        self.retarget(self.state);
        let c = self.params(CONTENT);
        let m = self.params(MAGNET);
        for (i, p) in self.presence.iter_mut().enumerate() {
            let t = if i == self.tab.index() { 1.0 } else { 0.0 };
            p.set_target(t, c);
        }
        self.dot.set_target(card::tab_center_x(self.tab), m);
    }

    /// Advances every spring. Returns true while any is still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        // Non-short-circuit `|` so every spring advances each frame.
        self.width.step(dt)
            | self.height.step(dt)
            | self.radius.step(dt)
            | self.content.step(dt)
            | self.alert.step(dt)
            | self
                .presence
                .iter_mut()
                .fold(false, |moving, s| s.step(dt) | moving)
            | self.dot.step(dt)
            | self.segment.step(dt)
            | self.tuck.step(dt)
            | self.lyric.step(dt)
            | self.lead.step(dt)
            | self
                .sliders
                .iter_mut()
                .fold(false, |moving, s| s.step(dt) | moving)
    }

    /// Reduces the springs to one frame. Pure.
    pub fn frame(&self, mode: Mode, layout: &Layout) -> Frame {
        let s = layout.scale;
        let w = self.width.value.max(1.0);
        let h = self.height.value.max(1.0);
        let r = self.radius.value.max(0.0);
        let o = shape::outline(mode, w, h, r, EAR_DIP);
        let gap = match mode {
            Mode::Notch => 0.0,
            Mode::Floating => FLOAT_GAP_DIP,
        };
        // Content never shows while the shape is below 60 % of its expanded area (UI_SPEC §5).
        let full = CARD_W * self.tab.view_height();
        let gate = smoothstep(0.6, 1.0, (w * h) / full);
        let content = self.content.value.clamp(0.0, 1.0);
        let mut view_opacity = [0.0; TAB_COUNT];
        let mut view_shift = [0.0; TAB_COUNT];
        for i in 0..TAB_COUNT {
            let p = self.presence[i].value.clamp(0.0, 1.0);
            view_opacity[i] = p;
            view_shift[i] = (1.0 - p) * VIEW_SHIFT * self.side[i];
        }
        Frame {
            mode,
            scale: s,
            x0: (layout.width as f32 - w * s) * 0.5,
            y0: gap * s,
            w: w * s,
            h: h * s,
            corners: o.scaled(s),
            ear: EAR_DIP * s,
            pill_opacity: 1.0 - content,
            alert: self.alert.value.clamp(0.0, 1.0),
            card_opacity: content * gate,
            view_opacity,
            view_shift,
            dot_x: self.dot.value,
            sliders: self.sliders.map(|s| s.value.clamp(0.0, 1.0)),
            segment: self.segment.value,
            tuck: self.tuck.x(),
            tuck_alpha: self.tuck.alpha(),
            lyric: self.lyric.value.clamp(0.0, 1.0),
            lead: self.lead.value.max(0.0),
        }
    }

    /// The outline the island comes to rest at: while a file drag is over the island the
    /// proxy region covers the whole expanded outline at once, so a drop
    /// during the expand animation still lands. Only the geometry differs from `frame`.
    pub fn rest_frame(&self, mode: Mode, layout: &Layout) -> Frame {
        let mut f = self.frame(mode, layout);
        let s = layout.scale;
        let (w, h) = (self.width.target.max(1.0), self.height.target.max(1.0));
        let r = self.radius.target.max(0.0);
        f.x0 = (layout.width as f32 - w * s) * 0.5;
        f.w = w * s;
        f.h = h * s;
        f.corners = shape::outline(mode, w, h, r, EAR_DIP).scaled(s);
        f
    }

    /// Forces the next `region_if_changed` to rebuild (DPI, display or mode change).
    pub fn invalidate_region(&mut self) {
        self.region = None;
    }

    /// When the physical outline moved by at least a pixel, fills `out` with the hit-region
    /// polygon (window client coordinates) and returns the point count. `extra` is a rectangle
    /// joined to the outline (Mochi's body); adding or removing it also rebuilds.
    /// Allocation-free.
    pub fn region_if_changed(
        &mut self,
        f: &Frame,
        extra: Option<[i32; 4]>,
        out: &mut [POINT; REGION_POINTS],
    ) -> Option<usize> {
        let key = RegionKey {
            extra,
            mode: f.mode,
            x: f.x0.round() as i32,
            y: f.y0.round() as i32,
            w: f.w.round() as i32,
            h: f.h.round() as i32,
            top: f.corners.top.round() as i32,
            bottom: f.corners.bottom.round() as i32,
            squircle: f.corners.squircle,
        };
        if self.region == Some(key) {
            return None;
        }
        let mut pts = [(0.0f32, 0.0f32); REGION_POINTS];
        let n = shape::outline_points(f.w, f.h, &f.corners, &mut pts);
        for (o, p) in out.iter_mut().zip(&pts[..n]) {
            *o = POINT {
                x: (f.x0 + p.0).round() as i32,
                y: (f.y0 + p.1).round() as i32,
            };
        }
        self.region = Some(key);
        Some(n)
    }

    /// Called when the region could not be applied, so the next frame retries.
    pub fn region_failed(&mut self) {
        self.region = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout {
            x: 0,
            y: 0,
            width: 780,
            height: 540,
            scale: 1.5,
        }
    }

    fn settle(i: &mut Island) {
        for _ in 0..2000 {
            if !i.step(1.0 / 144.0) {
                return;
            }
        }
        panic!("did not settle");
    }

    /// Step 8b: the lyric width never leaks into Alert; every state takes its own width.
    #[test]
    fn each_state_takes_the_width_of_its_content() {
        let tab = Tab::Music;
        let width = |s, f: &Fit| shape_target(s, tab, f).width;
        let fit = Fit {
            rest: 138.0,
            alert: (170.0, 44.0),
            ..Fit::default()
        };
        assert_eq!(width(IslandState::Compact, &fit), 138.0);
        assert_eq!(width(IslandState::Peek, &fit), 154.0);
        assert_eq!(width(IslandState::Alert, &fit), 170.0);
        assert_eq!(
            shape_target(IslandState::Expanded, tab, &fit),
            target(IslandState::Expanded, tab)
        );
        let lyric = Fit {
            lyric: Some(480.0),
            ..fit
        };
        assert_eq!(width(IslandState::Compact, &lyric), 480.0);
        assert_eq!(width(IslandState::Peek, &lyric), 480.0);
        assert_eq!(width(IslandState::Alert, &lyric), 170.0);
        // A short line never narrows the pill below its other content.
        let short = Fit {
            lyric: Some(90.0),
            ..fit
        };
        assert_eq!(width(IslandState::Compact, &short), 138.0);
    }

    #[test]
    fn the_pill_follows_its_content_without_jitter() {
        let mut i = Island::new(IslandState::Compact, Tab::Music);
        assert!(i.set_fit(138.0, (170.0, 44.0), 0.0));
        assert_eq!(i.width.target, 138.0);
        assert!(!i.set_fit(139.5, (170.0, 44.0), 0.0), "under the deadband");
        assert!(!i.set_fit(138.0, (240.0, 44.0), 0.0), "no alert is showing");
        i.retarget(IslandState::Alert);
        assert_eq!(i.width.target, 240.0);
        assert!(
            i.set_fit(138.0, (180.0, 44.0), 0.0),
            "the next alert's text"
        );
        assert!(i.set_fit(138.0, (180.0, 90.0), 0.0), "a taller card");
        assert_eq!(
            i.rest_frame(Mode::Notch, &layout()).h,
            90.0 * layout().scale
        );
        assert_eq!(i.width.target, 180.0);
        i.retarget(IslandState::Compact);
        assert_eq!(i.width.target, 138.0);
        assert!(i.set_lyric_width(Some(480.0)));
        assert!(!i.set_lyric_width(Some(481.5)));
        assert_eq!(i.width.target, 480.0);
        // The glyph's room opens on a spring.
        assert!(i.set_fit(138.0, (180.0, 90.0), 14.0));
        i.step(1.0 / 144.0);
        let f = i.frame(Mode::Notch, &layout());
        assert!(f.lead > 0.0 && f.lead < 14.0);
        settle(&mut i);
        assert!((i.frame(Mode::Notch, &layout()).lead - 14.0).abs() < 0.1);
    }

    #[test]
    fn targets_match_the_ui_spec_table() {
        assert_eq!(
            target(IslandState::Compact, Tab::Music),
            Target {
                width: 76.0,
                height: 36.0,
                radius: 18.0,
                content: 0.0
            }
        );
        assert_eq!(
            target(IslandState::Peek, Tab::Music),
            Target {
                width: 92.0,
                height: 40.0,
                radius: 20.0,
                content: 0.0
            }
        );
        assert_eq!(
            target(IslandState::Expanded, Tab::Music),
            Target {
                width: 420.0,
                height: 150.0,
                radius: 28.0,
                content: 1.0
            }
        );
        let s = target(IslandState::Expanded, Tab::Stream);
        assert!(s.height >= 208.0 && s.height <= 300.0);
    }

    #[test]
    fn content_is_hidden_while_the_shape_is_small() {
        let mut i = Island::new(IslandState::Compact, Tab::Music);
        i.retarget(IslandState::Expanded);
        let mut saw_gate = false;
        while i.step(1.0 / 144.0) {
            let f = i.frame(Mode::Notch, &layout());
            let area = (f.w / 1.5) * (f.h / 1.5);
            if area < 0.6 * 420.0 * Tab::Music.view_height() {
                assert_eq!(f.card_opacity, 0.0, "content visible at area {area}");
                saw_gate = true;
            }
        }
        assert!(saw_gate);
        let f = i.frame(Mode::Notch, &layout());
        assert_eq!((f.card_opacity, f.pill_opacity), (1.0, 0.0));
    }

    #[test]
    fn notch_sits_on_the_edge_and_floating_has_the_gap() {
        let i = Island::new(IslandState::Compact, Tab::Music);
        let n = i.frame(Mode::Notch, &layout());
        assert_eq!(n.y0, 0.0);
        assert_eq!(n.corners.top, 0.0);
        assert!((n.x0 - (780.0 - 76.0 * 1.5) / 2.0).abs() < 1e-3);
        let f = i.frame(Mode::Floating, &layout());
        assert_eq!(f.y0, 12.0);
        assert!(f.corners.top > 0.0 && f.corners.top == f.corners.bottom);
        // Compact rests as a capsule: circle radius = half the height.
        assert!((f.corners.top - f.h / 2.0).abs() < 1e-3 && !f.corners.squircle);
    }

    #[test]
    fn tab_switch_crossfades_with_opposite_shifts_and_moves_the_dot() {
        let mut i = Island::new(IslandState::Expanded, Tab::Music);
        assert!(i.set_tab(Tab::Stream));
        assert!(!i.set_tab(Tab::Stream));
        i.step(1.0 / 144.0);
        let s = Tab::Stream.index();
        let f = i.frame(Mode::Notch, &layout());
        assert!(
            f.view_shift[0] < 0.0 && f.view_shift[s] > 0.0,
            "{:?}",
            f.view_shift
        );
        assert!(f.view_opacity[0] < 1.0 && f.view_opacity[s] > 0.0);
        settle(&mut i);
        let f = i.frame(Mode::Notch, &layout());
        let mut want = [0.0; TAB_COUNT];
        want[s] = 1.0;
        assert_eq!(f.view_opacity, want);
        assert_eq!(f.view_shift[s], 0.0, "the active view rests in place");
        assert!((f.dot_x - card::tab_center_x(Tab::Stream)).abs() < 1e-3);
        assert!((i.height.value - Tab::Stream.view_height()).abs() < 1e-3);
        // Going back reverses the directions.
        i.set_tab(Tab::Music);
        i.step(1.0 / 144.0);
        let f = i.frame(Mode::Notch, &layout());
        assert!(f.view_shift[s] > 0.0 && f.view_shift[0] < 0.0);
    }

    #[test]
    fn segment_pill_slides_on_magnet() {
        let mut i = Island::new(IslandState::Expanded, Tab::Controls);
        assert!(i.set_segment(2));
        assert!(!i.set_segment(2));
        settle(&mut i);
        assert!((i.frame(Mode::Notch, &layout()).segment - 2.0).abs() < 0.01);
    }

    #[test]
    fn region_is_rebuilt_only_when_the_outline_moves() {
        let mut i = Island::new(IslandState::Compact, Tab::Music);
        let mut pts = [POINT::default(); REGION_POINTS];
        let f = i.frame(Mode::Notch, &layout());
        let n = i
            .region_if_changed(&f, None, &mut pts)
            .expect("first build");
        assert!(n >= 4);
        for p in &pts[..n] {
            assert!(p.x >= f.x0.floor() as i32 && p.x <= (f.x0 + f.w).ceil() as i32);
            assert!(p.y >= 0 && p.y <= f.h.ceil() as i32);
        }
        assert!(i.region_if_changed(&f, None, &mut pts).is_none());
        let g = i.frame(Mode::Floating, &layout());
        assert!(
            i.region_if_changed(&g, None, &mut pts).is_some(),
            "mode change rebuilds"
        );
        i.invalidate_region();
        assert!(i.region_if_changed(&g, None, &mut pts).is_some());
        // Mochi's body joins the outline and leaves it again: both rebuild.
        let r = Some([10, 0, 70, 66]);
        assert!(i.region_if_changed(&g, r, &mut pts).is_some());
        assert!(i.region_if_changed(&g, r, &mut pts).is_none());
        assert!(i.region_if_changed(&g, None, &mut pts).is_some());
    }

    #[test]
    fn alert_target_and_fade() {
        let a = target(IslandState::Alert, Tab::Music);
        assert_eq!((a.width, a.height, a.radius), (300.0, 44.0, 22.0));
        let mut i = Island::new(IslandState::Compact, Tab::Music);
        i.retarget(IslandState::Alert);
        settle(&mut i);
        assert_eq!(i.frame(Mode::Notch, &layout()).alert, 1.0);
        i.retarget(IslandState::Compact);
        settle(&mut i);
        assert_eq!(i.frame(Mode::Notch, &layout()).alert, 0.0);
    }

    #[test]
    fn indicator_follows_the_hovered_tab_and_returns() {
        let mut i = Island::new(IslandState::Expanded, Tab::Music);
        assert!(i.set_hover_tab(Some(Tab::Stream)));
        assert!(!i.set_hover_tab(Some(Tab::Stream)));
        settle(&mut i);
        let f = i.frame(Mode::Notch, &layout());
        assert!((f.dot_x - card::tab_center_x(Tab::Stream)).abs() < 1e-3);
        assert!(i.set_hover_tab(None));
        settle(&mut i);
        let f = i.frame(Mode::Notch, &layout());
        assert!((f.dot_x - card::tab_center_x(Tab::Music)).abs() < 1e-3);
    }

    #[test]
    fn smoothstep_edges() {
        assert_eq!(smoothstep(0.6, 1.0, 0.5), 0.0);
        assert_eq!(smoothstep(0.6, 1.0, 1.2), 1.0);
        assert!((smoothstep(0.6, 1.0, 0.8) - 0.5).abs() < 1e-6);
    }
}
