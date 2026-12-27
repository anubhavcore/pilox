//! Focus view (Step 9d): a progress ring with the countdown on the left; on the right, while
//! idle, the preset chips (5, 10, 20, 25 min), the custom stepper (1..=180 min) and Start;
//! while a session runs or is paused, its title line and Pause / Resume, +5 min and End.
//! Every control is a capsule; one accent fill marks the primary action. Layout and
//! hit-testing are pure; `set` runs only on a change or the once-a-second label timer.

use windows::core::Result;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionEllipseGeometry, CompositionRoundedRectangleGeometry,
    CompositionSpriteShape, Compositor, ContainerVisual, ShapeVisual,
};
use windows_numerics::Vector2;

use super::button;
use super::card::{Rect, CARD_W, PAD, VIEW_TOP};
use super::compositor::{color, RoleBrushes};
use super::content::{edge_thickness, TextItem};
use super::stream_view::REC_RED;
use super::text::{styles, Face, Style, TextShaper};
use crate::modules::focus::PRESETS;

/// Card height of the Focus view.
pub const FOCUS_H: f32 = 184.0;
const RING_D: f32 = 112.0;
const RING_STROKE: f32 = 6.0;
const RING_CX: f32 = PAD + 4.0 + RING_D * 0.5;
const RING_CY: f32 = VIEW_TOP + 10.0 + RING_D * 0.5;
const COL_X: f32 = 152.0;
const COL_W: f32 = CARD_W - PAD - COL_X;
const GAP: f32 = 8.0;
const CHIP_Y: f32 = VIEW_TOP + 10.0;
const CHIP_H: f32 = button::MEDIUM;
const CHIP_W: f32 = (COL_W - 3.0 * GAP) / 4.0;
const STEP_Y: f32 = CHIP_Y + CHIP_H + 10.0;
const STEP_D: f32 = button::MEDIUM;
const BTN_Y: f32 = STEP_Y + STEP_D + 14.0;
const BTN_H: f32 = button::LARGE;
const ACT_W: f32 = (COL_W - 2.0 * GAP) / 3.0;
/// The running card's title: its two lines centred between the top and the buttons.
const TITLE_Y: f32 = (CHIP_Y + BTN_Y) * 0.5 - 22.0;

const _: () = assert!(BTN_Y + BTN_H + PAD <= FOCUS_H);
const _: () = assert!(RING_CY + RING_D * 0.5 + PAD <= FOCUS_H);
const _: () = assert!(RING_CX + RING_D * 0.5 + 12.0 <= COL_X);

/// The countdown in the ring: large, tabular, so the digits never jitter.
const COUNTDOWN: Style = Style {
    face: Face::Text,
    size: 24.0,
    semibold: true,
    tabular: true,
};
const LABEL: Style = Style {
    face: Face::Text,
    size: 12.0,
    semibold: true,
    tabular: true,
};
const MINUS: char = '\u{E738}';
const PLUS: char = '\u{E710}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    /// `PRESETS[i]`.
    Preset(u8),
    Minus,
    Plus,
    Start,
    PauseResume,
    Extend,
    End,
}

pub fn chip_rect(i: usize) -> Rect {
    Rect {
        x: COL_X + i as f32 * (CHIP_W + GAP),
        y: CHIP_Y,
        w: CHIP_W,
        h: CHIP_H,
    }
}

pub fn minus_rect() -> Rect {
    Rect {
        x: COL_X,
        y: STEP_Y,
        w: STEP_D,
        h: STEP_D,
    }
}

pub fn plus_rect() -> Rect {
    Rect {
        x: COL_X + COL_W - STEP_D,
        y: STEP_Y,
        w: STEP_D,
        h: STEP_D,
    }
}

pub fn start_rect() -> Rect {
    Rect {
        x: COL_X,
        y: BTN_Y,
        w: COL_W,
        h: BTN_H,
    }
}

/// Pause / Resume, +5 min, End.
pub fn action_rect(i: usize) -> Rect {
    Rect {
        x: COL_X + i as f32 * (ACT_W + GAP),
        y: BTN_Y,
        w: ACT_W,
        h: BTN_H,
    }
}

/// The control under a card-local point; `active`: a session runs or is paused. Pure.
pub fn focus_hit(p: (f32, f32), active: bool) -> Option<FocusTarget> {
    if active {
        return [
            FocusTarget::PauseResume,
            FocusTarget::Extend,
            FocusTarget::End,
        ]
        .into_iter()
        .enumerate()
        .find(|(i, _)| action_rect(*i).contains(p))
        .map(|(_, t)| t);
    }
    if let Some(i) = (0..PRESETS.len()).find(|i| chip_rect(*i).contains(p)) {
        return Some(FocusTarget::Preset(i as u8));
    }
    if minus_rect().contains(p) {
        Some(FocusTarget::Minus)
    } else if plus_rect().contains(p) {
        Some(FocusTarget::Plus)
    } else if start_rect().contains(p) {
        Some(FocusTarget::Start)
    } else {
        None
    }
}

/// What the view shows (built by the app from the focus module).
pub struct FocusShow<'a> {
    pub active: bool,
    pub paused: bool,
    /// The countdown, or the chosen length while idle.
    pub countdown: &'a str,
    /// Under the countdown: Ready, Focus, Paused, Windows Focus.
    pub status: &'a str,
    /// The active title line's second line.
    pub subtitle: &'a str,
    pub custom_minutes: u32,
    /// Share of the session left, 0..=1; None while idle (the track only).
    pub left: Option<f32>,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

struct Capsule {
    shape: CompositionSpriteShape,
    geom: CompositionRoundedRectangleGeometry,
    label: TextItem,
    rect: Rect,
}

impl Capsule {
    fn new(
        c: &Compositor,
        shapes: &ShapeVisual,
        root: &ContainerVisual,
        roles: &RoleBrushes,
        rect: Rect,
        style: Style,
    ) -> Result<Self> {
        let geom = c.CreateRoundedRectangleGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
        shape.SetFillBrush(&roles.button)?;
        shapes.Shapes()?.Append(&shape)?;
        Ok(Self {
            shape,
            geom,
            label: TextItem::new(c, root, &roles.text, style)?,
            rect,
        })
    }

    fn layout(&self, s: f32) -> Result<()> {
        let r = self.rect;
        self.geom.SetOffset(v2(r.x * s, r.y * s))?;
        self.geom.SetSize(v2(r.w * s, r.h * s))?;
        self.geom
            .SetCornerRadius(v2(r.h * 0.5 * s, r.h * 0.5 * s))?;
        self.label.rescale(s)
    }

    fn text(&mut self, shaper: &TextShaper, t: &str, s: f32) -> Result<()> {
        self.label.set(shaper, t, s)?;
        let (cx, cy) = self.rect.center();
        self.label.center(cx, cy, s)
    }
}

/// One side of the right column, faded in or out as a whole.
struct Side {
    root: ContainerVisual,
    shapes: ShapeVisual,
}

impl Side {
    fn new(c: &Compositor, view: &ContainerVisual) -> Result<Self> {
        let root = c.CreateContainerVisual()?;
        view.Children()?.InsertAtTop(&root)?;
        let shapes = c.CreateShapeVisual()?;
        root.Children()?.InsertAtTop(&shapes)?;
        Ok(Self { root, shapes })
    }
}

pub struct FocusView {
    ring_visual: ShapeVisual,
    track_shape: CompositionSpriteShape,
    track: CompositionEllipseGeometry,
    arc_shape: CompositionSpriteShape,
    arc: CompositionEllipseGeometry,
    countdown: TextItem,
    status: TextItem,
    idle: Side,
    chips: Vec<Capsule>,
    minus: Capsule,
    plus: Capsule,
    value: TextItem,
    start: Capsule,
    active: Side,
    title: TextItem,
    subtitle: TextItem,
    /// Pause / Resume, +5 min, End.
    actions: Vec<Capsule>,
    accent: CompositionColorBrush,
    on_accent: CompositionColorBrush,
    text: CompositionColorBrush,
    tile: CompositionColorBrush,
    /// The preset that wears the accent.
    chosen: Option<usize>,
    scale: f32,
}

impl FocusView {
    pub fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let ring_visual = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&ring_visual)?;
        let track = c.CreateEllipseGeometry()?;
        let track_shape = c.CreateSpriteShapeWithGeometry(&track)?;
        track_shape.SetStrokeBrush(&roles.tile)?;
        ring_visual.Shapes()?.Append(&track_shape)?;
        let arc = c.CreateEllipseGeometry()?;
        let arc_shape = c.CreateSpriteShapeWithGeometry(&arc)?;
        arc_shape.SetStrokeBrush(&roles.accent)?;
        ring_visual.Shapes()?.Append(&arc_shape)?;
        let countdown = TextItem::new(c, view, &roles.text, COUNTDOWN)?;
        let status = TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?;
        // Text on the accent fill: near-black, as the permission card's Allow pill.
        let on_accent = c.CreateColorBrushWithColor(windows::UI::Color {
            A: 235,
            R: 16,
            G: 16,
            B: 16,
        })?;
        let idle = Side::new(c, view)?;
        let mut chips = Vec::with_capacity(PRESETS.len());
        for i in 0..PRESETS.len() {
            chips.push(Capsule::new(
                c,
                &idle.shapes,
                &idle.root,
                roles,
                chip_rect(i),
                LABEL,
            )?);
        }
        let minus = Capsule::new(
            c,
            &idle.shapes,
            &idle.root,
            roles,
            minus_rect(),
            styles::SMALL_ICON,
        )?;
        let plus = Capsule::new(
            c,
            &idle.shapes,
            &idle.root,
            roles,
            plus_rect(),
            styles::SMALL_ICON,
        )?;
        let value = TextItem::new(c, &idle.root, &roles.text, styles::TITLE)?;
        let start = Capsule::new(c, &idle.shapes, &idle.root, roles, start_rect(), LABEL)?;
        start.shape.SetFillBrush(&roles.accent)?;
        start.shape.SetStrokeBrush(None)?;
        start.label.set_brush(&on_accent)?;
        let active = Side::new(c, view)?;
        active.root.SetOpacity(0.0)?;
        let mut actions = Vec::with_capacity(3);
        for i in 0..3 {
            actions.push(Capsule::new(
                c,
                &active.shapes,
                &active.root,
                roles,
                action_rect(i),
                LABEL,
            )?);
        }
        let end_red = c.CreateColorBrushWithColor(color(REC_RED))?;
        actions[2].label.set_brush(&end_red)?;
        let title = TextItem::new(c, &active.root, &roles.text, styles::MEDIA_TITLE)?;
        let subtitle = TextItem::new(c, &active.root, &roles.text_secondary, styles::SECONDARY)?;
        Ok(Self {
            ring_visual,
            track_shape,
            track,
            arc_shape,
            arc,
            countdown,
            status,
            idle,
            chips,
            minus,
            plus,
            value,
            start,
            active,
            title,
            subtitle,
            actions,
            accent: roles.accent.clone(),
            on_accent,
            text: roles.text.clone(),
            tile: roles.button.clone(),
            chosen: None,
            scale: 1.0,
        })
    }

    /// Static layout at `scale` (startup, DPI change).
    pub fn rebuild(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        let size = v2((CARD_W * s).round(), (FOCUS_H * s).round());
        self.ring_visual.SetSize(size)?;
        let r = (RING_D - RING_STROKE) * 0.5;
        for (g, sh) in [
            (&self.track, &self.track_shape),
            (&self.arc, &self.arc_shape),
        ] {
            g.SetCenter(v2(RING_CX * s, RING_CY * s))?;
            g.SetRadius(v2(r * s, r * s))?;
            sh.SetStrokeThickness(RING_STROKE * s)?;
        }
        self.arc_shape
            .SetStrokeStartCap(windows::UI::Composition::CompositionStrokeCap::Round)?;
        self.arc_shape
            .SetStrokeEndCap(windows::UI::Composition::CompositionStrokeCap::Round)?;
        // The ellipse path starts at 3 o'clock: turned a quarter back, the arc starts at 12.
        self.arc_shape
            .SetCenterPoint(v2(RING_CX * s, RING_CY * s))?;
        self.arc_shape.SetRotationAngleInDegrees(-90.0)?;
        for side in [&self.idle, &self.active] {
            side.shapes.SetSize(size)?;
        }
        for cap in self
            .chips
            .iter()
            .chain([&self.minus, &self.plus, &self.start])
            .chain(self.actions.iter())
        {
            cap.layout(s)?;
        }
        edge_thickness(&self.idle.shapes, s)?;
        edge_thickness(&self.active.shapes, s)?;
        self.countdown.rescale(s)?;
        self.status.rescale(s)?;
        self.value.rescale(s)?;
        self.title.set_max_width(COL_W);
        self.title.rescale(s)?;
        self.subtitle.set_max_width(COL_W);
        self.subtitle.rescale(s)
    }

    /// Texts, fills and the ring. Never from the tick.
    pub fn set(&mut self, shaper: &TextShaper, f: &FocusShow) -> Result<()> {
        let s = self.scale;
        self.idle
            .root
            .SetOpacity(if f.active { 0.0 } else { 1.0 })?;
        self.active
            .root
            .SetOpacity(if f.active { 1.0 } else { 0.0 })?;
        self.countdown.set(shaper, f.countdown, s)?;
        self.countdown.center(RING_CX, RING_CY - 7.0, s)?;
        self.status.set(shaper, f.status, s)?;
        self.status.center(RING_CX, RING_CY + 17.0, s)?;
        match f.left {
            Some(left) => {
                self.arc.SetTrimEnd(left.clamp(0.0, 1.0))?;
                self.arc_shape.SetStrokeBrush(&self.accent)?;
            }
            None => self.arc.SetTrimEnd(0.0)?,
        }
        if f.active {
            self.title.set(shaper, "Focus", s)?;
            self.title.place(COL_X + 2.0, TITLE_Y, s)?;
            self.subtitle.set(shaper, f.subtitle, s)?;
            self.subtitle.place(COL_X + 2.0, TITLE_Y + 24.0, s)?;
            let labels = [if f.paused { "Resume" } else { "Pause" }, "+5 min", "End"];
            for (cap, t) in self.actions.iter_mut().zip(labels) {
                cap.text(shaper, t, s)?;
            }
            // The primary action wears the accent.
            let a = &self.actions[0];
            a.shape.SetFillBrush(&self.accent)?;
            a.shape.SetStrokeBrush(None)?;
            a.label.set_brush(&self.on_accent)?;
            return Ok(());
        }
        self.chosen = PRESETS.iter().position(|m| *m == f.custom_minutes);
        for (i, cap) in self.chips.iter_mut().enumerate() {
            let m = PRESETS[i];
            cap.text(shaper, &format!("{m} min"), s)?;
            let on = m == f.custom_minutes;
            if on {
                cap.shape.SetFillBrush(&self.accent)?;
                cap.shape.SetStrokeBrush(None)?;
                cap.label.set_brush(&self.on_accent)?;
            } else {
                cap.shape.SetFillBrush(&self.tile)?;
                cap.label.set_brush(&self.text)?;
            }
        }
        self.minus.text(shaper, &MINUS.to_string(), s)?;
        self.plus.text(shaper, &PLUS.to_string(), s)?;
        self.value
            .set(shaper, &format!("{} min", f.custom_minutes), s)?;
        let (cx, cy) = (COL_X + COL_W * 0.5, STEP_Y + STEP_D * 0.5);
        self.value.center(cx, cy, s)?;
        self.start.text(shaper, "Start focus", s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_fit_and_hit() {
        let last = chip_rect(PRESETS.len() - 1);
        assert!((last.x + last.w - (CARD_W - PAD)).abs() < 1e-3);
        assert!((action_rect(2).x + ACT_W - (CARD_W - PAD)).abs() < 1e-3);
        for i in 0..PRESETS.len() {
            assert_eq!(
                focus_hit(chip_rect(i).center(), false),
                Some(FocusTarget::Preset(i as u8))
            );
            assert_eq!(
                focus_hit(chip_rect(i).center(), true),
                None,
                "hidden while active"
            );
        }
        assert_eq!(
            focus_hit(minus_rect().center(), false),
            Some(FocusTarget::Minus)
        );
        assert_eq!(
            focus_hit(plus_rect().center(), false),
            Some(FocusTarget::Plus)
        );
        assert_eq!(
            focus_hit(start_rect().center(), false),
            Some(FocusTarget::Start)
        );
        assert_eq!(
            focus_hit(action_rect(0).center(), true),
            Some(FocusTarget::PauseResume)
        );
        assert_eq!(
            focus_hit(action_rect(1).center(), true),
            Some(FocusTarget::Extend)
        );
        assert_eq!(
            focus_hit(action_rect(2).center(), true),
            Some(FocusTarget::End)
        );
        // The ring, the stepper's value and the gaps hit nothing.
        assert_eq!(focus_hit((RING_CX, RING_CY), false), None);
        assert_eq!(focus_hit((COL_X + COL_W * 0.5, STEP_Y + 15.0), false), None);
        assert_eq!(
            focus_hit((COL_X + CHIP_W + GAP * 0.5, CHIP_Y + 5.0), false),
            None
        );
        // Every control is at least the 28 DIP minimum target.
        for r in [chip_rect(0), minus_rect(), start_rect(), action_rect(0)] {
            assert!(r.h >= super::super::card::MIN_TARGET);
        }
    }
}
