//! The Matte Bento design system (Dot-Matrix Bento, Phase 1): the tokens and the shared
//! primitives every desktop widget draws with (UI_SPEC "Bento cards").
//!
//! Strictly flat and matte: solid surfaces and a 1 DIP inner border. No backdrop, blur,
//! specular edge or shadow, so a resting card costs nothing and nothing here ever ticks. A
//! change is a brush swap or a property write; the only motion (a LED bar running, a sheet
//! growing out of its card) is a DWM key-frame animation started once.
//!
//! Primitives (vector shapes in DIP, inside a parent the caller scales to DIP):
//! * `BentoCard`   the card shell: one rounded rect, surface fill and inner border.
//! * `PillButton`  a full pill with an uppercase micro-label (Lime: the primary action).
//! * `StatusBadge` a compact status pill: a status dot and an uppercase micro-label.
//! * `IconBadge`   a 30 DIP tinted circle around a pixel icon.
//! * `pixel_icon`  a dot bitmap (PixelDotIcon, modules/widgets/dotmatrix.rs) as one path.
//! * `LedDotBar`   a row of dots, lit by whole dots over dim ones (progress, seconds, volume).
//! * `DetailSheet` the click-to-expand sheet host: a card that grows out of the card it opens.
//!
//! Type: big numbers, clocks and metrics use the LED face "Pilox Dot" (drawn dots, no font
//! file); titles, labels and every number below 28 DIP, where the dots are too thin to read,
//! use the interface's sans (render/text.rs `UI_FAMILY`).

use windows::core::{h, Interface, Result};
use windows::UI::Color;
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionColorBrush, CompositionEasingFunction,
    CompositionEllipseGeometry, CompositionPathGeometry, CompositionRoundedRectangleGeometry,
    CompositionSpriteShape, Compositor, ContainerVisual, InsetClip, ScalarKeyFrameAnimation,
    ShapeVisual, Visual,
};
use windows_numerics::{Vector2, Vector3};

use super::text::{LineStyle, Style, TextShaper, DOT_FAMILY, UI_FAMILY};
use crate::modules::widgets::dotmatrix::{self, PixelIcon};
use crate::modules::widgets::grid;
use crate::modules::widgets::textclock::{Plate, Rgba, Size};

// ---- tokens ----------------------------------------------------------------------------------

const fn rgb(v: u32) -> Rgba {
    Rgba {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
        a: 255,
    }
}

/// Matte Obsidian: the primary card surface, and its 1 DIP inner border.
pub const OBSIDIAN: Rgba = rgb(0x0E0E10);
pub const OBSIDIAN_BORDER: Rgba = rgb(0x222226);
/// Crisp Pure White and Soft Blush Pink surfaces.
pub const WHITE: Rgba = rgb(0xFFFFFF);
pub const BLUSH: Rgba = rgb(0xF9CBE1);
/// Ink on White and Blush.
pub const INK_ON_LIGHT: Rgba = OBSIDIAN;
/// Matcha Lime: active indicators, live dots, primary actions (lime on dark olive).
pub const LIME: Rgba = rgb(0xC4E59F);
pub const LIME_FILL: Rgba = rgb(0x181C14);
pub const LIME_BORDER: Rgba = rgb(0x38442C);
/// Pastel Rose: charts, alerts, badges.
pub const ROSE: Rgba = rgb(0xF6A9C9);
pub const ROSE_FILL: Rgba = rgb(0x1C1518);
pub const ROSE_BORDER: Rgba = rgb(0x44323A);
/// Muted Warm Gray: micro-labels on dark surfaces; the darker one on White and Blush.
pub const MUTED: Rgba = rgb(0x8A8A90);
pub const MUTED_ON_LIGHT: Rgba = rgb(0x5A5A60);
/// An unlit LED dot on a dark surface, and on Blush (obsidian ink at 10 %). On White the
/// unlit dot is Blush itself, as the Stitch clock draws it.
pub const DOT_DIM: Rgba = rgb(0x2A2A2E);
pub const DOT_DIM_LIGHT: Rgba = Rgba { a: 26, ..OBSIDIAN };

/// The same two on Clear, whose ground is the wallpaper through glass: a grey of its own would
/// drown in a colourful one, thinned white does not.
pub const MUTED_ON_GLASS: Rgba = Rgba { a: 196, ..WHITE };
pub const DOT_DIM_GLASS: Rgba = Rgba { a: 58, ..WHITE };

/// The one Bento card radius, DIP.
pub const RADIUS: f32 = grid::RADIUS;
/// An icon badge's diameter, DIP.
pub const BADGE: f32 = 30.0;
/// Inner border width, DIP (a CSS pixel, so it scales with the display like the card).
pub const BORDER: f32 = 1.0;

/// The sans of titles, labels and small numbers.
pub const SANS: &str = UI_FAMILY;
/// The LED face of big numbers, clocks and metrics.
pub const LED: &str = DOT_FAMILY;

/// One step of the type scale: family, size (DIP), weight, letter spacing (DIP).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub family: &'static str,
    pub size: f32,
    pub weight: u16,
    pub spacing: f32,
}

impl Type {
    pub fn line(&self) -> LineStyle<'static> {
        LineStyle {
            family: self.family,
            size: self.size,
            weight: self.weight,
            spacing: self.spacing,
        }
    }

    /// The same step at another size (a long readout that must fit).
    pub const fn at(self, size: f32) -> Type {
        Type { size, ..self }
    }
}

const fn led(size: f32, spacing: f32) -> Type {
    Type {
        family: LED,
        size,
        weight: 700,
        spacing,
    }
}
const fn sans(size: f32, weight: u16, spacing: f32) -> Type {
    Type {
        family: SANS,
        size,
        weight,
        spacing,
    }
}

/// LED display steps (clock, timer, temperature, big metrics).
pub const DISPLAY_XL: Type = led(48.0, -1.0);
pub const DISPLAY_LG: Type = led(40.0, -0.5);
pub const DISPLAY_MD: Type = led(28.0, 0.0);
/// Small numbers (a row's time, the time left, the timer's neighbours): sans, tabular digits.
pub const NUMBER: Type = sans(17.0, 500, 0.0);
/// Sans steps: widget titles, body, uppercase micro-labels.
pub const HEADLINE_MD: Type = sans(18.0, 600, -0.2);
pub const TITLE_SM: Type = sans(15.0, 600, 0.0);
pub const BODY_SM: Type = sans(13.0, 400, 0.0);
pub const LABEL_MD: Type = sans(12.0, 500, 0.4);
pub const LABEL_SM: Type = sans(11.0, 600, 0.8);
pub const LABEL_XS: Type = sans(10.0, 500, 0.6);

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

fn color(c: Rgba) -> Color {
    Color {
        A: c.a,
        R: c.r,
        G: c.g,
        B: c.b,
    }
}

// ---- surfaces and tones --------------------------------------------------------------------

/// What a card is made of (Settings › Widgets › Style picks it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Obsidian,
    White,
    Blush,
    /// Liquid glass (`platform/panes.rs`), or frameless without it: no plate, the content
    /// straight on the wallpaper.
    Clear,
}

impl From<Plate> for Surface {
    fn from(p: Plate) -> Surface {
        match p {
            Plate::Dark => Surface::Obsidian,
            Plate::White => Surface::White,
            Plate::Blush => Surface::Blush,
            Plate::Clear => Surface::Clear,
        }
    }
}

impl Surface {
    /// White and Blush take dark ink.
    pub fn light(self) -> bool {
        matches!(self, Surface::White | Surface::Blush)
    }

    /// The default ink on this surface: what "white, no colour of its own" draws as.
    pub fn ink(self) -> Rgba {
        if self.light() {
            INK_ON_LIGHT
        } else {
            WHITE
        }
    }

    /// Micro-label grey on this surface.
    pub fn muted(self) -> Rgba {
        match self {
            Surface::White | Surface::Blush => MUTED_ON_LIGHT,
            Surface::Clear => MUTED_ON_GLASS,
            Surface::Obsidian => MUTED,
        }
    }
}

/// A pill's, badge's or bar's colour family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Matcha lime on dark olive: the primary action, live state.
    Lime,
    /// Pastel rose on dark plum: badges, alerts.
    Rose,
    /// White on the obsidian border grey: a secondary action.
    Neutral,
    /// Muted grey on the obsidian border grey, ringed in unlit dot grey: an action on a card
    /// that has nothing live to show (Stitch's OFFLINE • RETRY).
    Muted,
}

/// The system's brushes, created once with the layer and shared by every card and sheet.
pub struct Brushes {
    obsidian: CompositionColorBrush,
    obsidian_border: CompositionColorBrush,
    white: CompositionColorBrush,
    blush: CompositionColorBrush,
    lime: CompositionColorBrush,
    lime_fill: CompositionColorBrush,
    lime_border: CompositionColorBrush,
    rose: CompositionColorBrush,
    rose_fill: CompositionColorBrush,
    rose_border: CompositionColorBrush,
    dot_dim: CompositionColorBrush,
    dot_dim_light: CompositionColorBrush,
    dot_dim_glass: CompositionColorBrush,
    muted: CompositionColorBrush,
    clear: CompositionColorBrush,
}

impl Brushes {
    pub fn new(c: &Compositor) -> Result<Brushes> {
        let b = |v: Rgba| c.CreateColorBrushWithColor(color(v));
        Ok(Brushes {
            obsidian: b(OBSIDIAN)?,
            obsidian_border: b(OBSIDIAN_BORDER)?,
            white: b(WHITE)?,
            blush: b(BLUSH)?,
            lime: b(LIME)?,
            lime_fill: b(LIME_FILL)?,
            lime_border: b(LIME_BORDER)?,
            rose: b(ROSE)?,
            rose_fill: b(ROSE_FILL)?,
            rose_border: b(ROSE_BORDER)?,
            dot_dim: b(DOT_DIM)?,
            dot_dim_light: b(DOT_DIM_LIGHT)?,
            dot_dim_glass: b(DOT_DIM_GLASS)?,
            muted: b(MUTED)?,
            clear: b(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            })?,
        })
    }

    /// A surface's fill and its inner border (only Obsidian draws one).
    fn surface(&self, s: Surface) -> (&CompositionColorBrush, &CompositionColorBrush) {
        match s {
            Surface::Obsidian => (&self.obsidian, &self.obsidian_border),
            Surface::White => (&self.white, &self.clear),
            Surface::Blush => (&self.blush, &self.clear),
            Surface::Clear => (&self.clear, &self.clear),
        }
    }

    /// An unlit LED dot on surface `s`.
    pub fn unlit(&self, s: Surface) -> &CompositionColorBrush {
        match s {
            Surface::White => &self.blush,
            Surface::Blush => &self.dot_dim_light,
            Surface::Obsidian => &self.dot_dim,
            Surface::Clear => &self.dot_dim_glass,
        }
    }

    /// Matcha lime: the live dot (the clock's current second) on every surface.
    pub fn lime(&self) -> &CompositionColorBrush {
        &self.lime
    }

    /// Pastel rose: an alert's ink (low power) on every surface.
    pub fn rose(&self) -> &CompositionColorBrush {
        &self.rose
    }

    /// The ink on surface `s` (the ring a lime dot gets on White and Blush).
    pub fn ink(&self, s: Surface) -> &CompositionColorBrush {
        if s.light() {
            &self.obsidian
        } else {
            &self.white
        }
    }

    /// A tone's fill, border and ink.
    pub fn tone(
        &self,
        t: Tone,
    ) -> (
        &CompositionColorBrush,
        &CompositionColorBrush,
        &CompositionColorBrush,
    ) {
        match t {
            Tone::Lime => (&self.lime_fill, &self.lime_border, &self.lime),
            Tone::Rose => (&self.rose_fill, &self.rose_border, &self.rose),
            Tone::Neutral => (&self.obsidian_border, &self.obsidian_border, &self.white),
            Tone::Muted => (&self.obsidian_border, &self.dot_dim, &self.muted),
        }
    }
}

// ---- text ------------------------------------------------------------------------------------

/// One text item: a shape whose path is re-shaped only when its string or style changes.
pub struct Txt {
    pub geom: CompositionPathGeometry,
    pub shape: CompositionSpriteShape,
    pub text: String,
    pub size: (f32, f32),
    /// Ink box (left, top, right, bottom) inside the layout box.
    pub ink: [f32; 4],
}

impl Txt {
    pub fn new(c: &Compositor, sv: &ShapeVisual, brush: &CompositionColorBrush) -> Result<Txt> {
        let geom = c.CreatePathGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
        shape.SetFillBrush(brush)?;
        sv.Shapes()?.Append(&shape)?;
        Ok(Txt {
            geom,
            shape,
            text: String::new(),
            size: (0.0, 0.0),
            ink: [0.0; 4],
        })
    }

    /// Shapes `text` in a UI style when it differs from what is shown; true when it changed.
    pub fn set(&mut self, sh: &TextShaper, text: &str, style: Style) -> Result<bool> {
        if self.text == text {
            return Ok(false);
        }
        if text.is_empty() {
            // An empty outline (a space): a null path is not a value the geometry takes.
            let s = sh.shape(" ", style)?;
            self.geom.SetPath(&s.path)?;
            self.size = (0.0, 0.0);
            self.ink = [0.0; 4];
        } else {
            let s = sh.shape(text, style)?;
            self.geom.SetPath(&s.path)?;
            self.size = s.size;
            self.ink = s.ink;
        }
        text.clone_into(&mut self.text);
        Ok(true)
    }

    /// Shapes `text` in a step of the type scale (any family, the LED face included) when it
    /// differs from what is shown; true when it changed.
    pub fn set_type(&mut self, sh: &TextShaper, text: &str, t: Type) -> Result<bool> {
        if self.text == text {
            return Ok(false);
        }
        let s = sh.shape_spaced(text, t.line())?;
        self.geom.SetPath(&s.path)?;
        self.size = s.size;
        self.ink = s.ink;
        text.clone_into(&mut self.text);
        Ok(true)
    }

    /// Centres the ink (not the layout box, which carries the line's leading) on `(cx, cy)`.
    /// Not rounded.
    pub fn ink_centre(&self, cx: f32, cy: f32) -> Result<()> {
        let [l, t, r, b] = self.ink;
        self.shape
            .SetOffset(v2(cx - (l + r) * 0.5, cy - (t + b) * 0.5))
    }

    pub fn at(&self, x: f32, y: f32) -> Result<()> {
        self.shape.SetOffset(v2(x.round(), y.round()))
    }
    pub fn centre(&self, cx: f32, cy: f32) -> Result<()> {
        self.at(cx - self.size.0 * 0.5, cy - self.size.1 * 0.5)
    }
    pub fn left_mid(&self, x: f32, cy: f32) -> Result<()> {
        self.at(x, cy - self.size.1 * 0.5)
    }
    pub fn brush(&self, b: &CompositionColorBrush) -> Result<()> {
        self.shape.SetFillBrush(b)
    }
}

// ---- the card shell --------------------------------------------------------------------------

/// The card shell: one rounded rect with the surface's fill and inner border, in DIP. Clear
/// hides it outright (strictly plate-free); a surface change swaps brushes, nothing is rebuilt.
pub struct BentoCard {
    pub visual: ShapeVisual,
    shape: CompositionSpriteShape,
    geom: CompositionRoundedRectangleGeometry,
    surface: Option<Surface>,
}

impl BentoCard {
    /// A shell; the caller puts `visual` in its tree.
    pub fn new(c: &Compositor) -> Result<BentoCard> {
        let geom = c.CreateRoundedRectangleGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
        shape.SetStrokeThickness(BORDER)?;
        let visual = c.CreateShapeVisual()?;
        visual.Shapes()?.Append(&shape)?;
        visual.SetIsVisible(false)?;
        Ok(BentoCard {
            visual,
            shape,
            geom,
            surface: None,
        })
    }

    pub fn set_surface(&mut self, b: &Brushes, s: Surface) -> Result<()> {
        if self.surface == Some(s) {
            return Ok(());
        }
        let (fill, border) = b.surface(s);
        self.shape.SetFillBrush(fill)?;
        self.shape.SetStrokeBrush(border)?;
        self.visual.SetIsVisible(s != Surface::Clear)?;
        self.surface = Some(s);
        Ok(())
    }

    /// The shell at `(x, y)`, `w` x `h` DIP with corner `radius`; the border sits inside.
    pub fn place(&self, x: f32, y: f32, w: f32, h: f32, radius: f32) -> Result<()> {
        let half = BORDER * 0.5;
        self.visual.SetOffset(v3(x, y))?;
        self.visual.SetSize(v2(w + 1.0, h + 1.0))?;
        self.geom.SetOffset(v2(half, half))?;
        self.geom
            .SetSize(v2((w - BORDER).max(0.0), (h - BORDER).max(0.0)))?;
        let r = (radius - half).max(0.0);
        self.geom.SetCornerRadius(v2(r, r))
    }
}

// ---- pills, badges, icons ---------------------------------------------------------------------

/// A full pill (999 radius) with an uppercase micro-label centred in it.
pub struct PillButton {
    shape: CompositionSpriteShape,
    geom: CompositionRoundedRectangleGeometry,
    label: Txt,
    rect: (f32, f32, f32, f32),
}

impl PillButton {
    pub fn new(
        c: &Compositor,
        sv: &ShapeVisual,
        b: &Brushes,
        rect: (f32, f32, f32, f32),
        tone: Tone,
    ) -> Result<PillButton> {
        let geom = c.CreateRoundedRectangleGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
        shape.SetStrokeThickness(BORDER)?;
        sv.Shapes()?.Append(&shape)?;
        let (_, _, ink) = b.tone(tone);
        let label = Txt::new(c, sv, ink)?;
        let mut p = PillButton {
            shape,
            geom,
            label,
            rect,
        };
        p.shape_rect()?;
        p.set_tone(b, tone)?;
        Ok(p)
    }

    /// The pill's outline for its rect; the border sits inside.
    fn shape_rect(&self) -> Result<()> {
        let (x, y, w, h) = self.rect;
        let half = BORDER * 0.5;
        self.geom.SetOffset(v2(x + half, y + half))?;
        self.geom.SetSize(v2(w - BORDER, h - BORDER))?;
        let r = (h - BORDER) * 0.5;
        self.geom.SetCornerRadius(v2(r, r))
    }

    /// Moves the pill to `rect` (a card whose controls change with its state); the label
    /// re-centres.
    pub fn place(&mut self, rect: (f32, f32, f32, f32)) -> Result<()> {
        if self.rect == rect {
            return Ok(());
        }
        self.rect = rect;
        self.shape_rect()?;
        let (x, y, w, h) = rect;
        self.label.centre(x + w * 0.5, y + h * 0.5)
    }

    /// The label, upper-cased; re-shaped only when it changes.
    pub fn set_label(&mut self, sh: &TextShaper, text: &str) -> Result<()> {
        if self.label.set_type(sh, &text.to_uppercase(), LABEL_SM)? {
            let (x, y, w, h) = self.rect;
            self.label.centre(x + w * 0.5, y + h * 0.5)?;
        }
        Ok(())
    }

    pub fn set_tone(&mut self, b: &Brushes, tone: Tone) -> Result<()> {
        let (fill, border, ink) = b.tone(tone);
        self.shape.SetFillBrush(fill)?;
        self.shape.SetStrokeBrush(border)?;
        self.label.brush(ink)
    }
}

/// What a `StatusBadge` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// A dark pill, no dot: a plain state ("ON BATTERY", "FULL").
    Plain,
    /// A dark pill with a lime dot: something live ("CHARGING").
    Live,
    /// The rose pill with a rose dot: an alert ("LOW POWER").
    Alert,
}

/// The status pill's height, side padding, dot and dot-to-label gap, DIP: Stitch's badge
/// (py-1 px-2.5 around label-xs, a 6 px dot 6 px from it) scaled to the 158 DIP card.
pub const STATUS_H: f32 = 18.0;
const STATUS_PAD: f32 = 7.0;
const STATUS_DOT: f32 = 5.0;
const STATUS_GAP: f32 = 4.0;

/// A compact status pill (Stitch's badge): an optional status dot, then an uppercase
/// micro-label, laid out right-aligned at its anchor. Dark on every surface (#222226 on
/// Obsidian, where the obsidian pill would vanish), or the rose alert tint.
pub struct StatusBadge {
    pill: CompositionRoundedRectangleGeometry,
    shape: CompositionSpriteShape,
    dot: CompositionEllipseGeometry,
    dot_shape: CompositionSpriteShape,
    label: Txt,
}

impl StatusBadge {
    pub fn new(c: &Compositor, sv: &ShapeVisual, b: &Brushes) -> Result<StatusBadge> {
        let pill = c.CreateRoundedRectangleGeometry()?;
        let r = (STATUS_H - BORDER) * 0.5;
        pill.SetCornerRadius(v2(r, r))?;
        let shape = c.CreateSpriteShapeWithGeometry(&pill)?;
        shape.SetStrokeThickness(BORDER)?;
        sv.Shapes()?.Append(&shape)?;
        let dot = c.CreateEllipseGeometry()?;
        dot.SetRadius(v2(STATUS_DOT * 0.5, STATUS_DOT * 0.5))?;
        let dot_shape = c.CreateSpriteShapeWithGeometry(&dot)?;
        sv.Shapes()?.Append(&dot_shape)?;
        let label = Txt::new(c, sv, &b.white)?;
        Ok(StatusBadge {
            pill,
            shape,
            dot,
            dot_shape,
            label,
        })
    }

    /// Shows `text` (upper-cased) as `status` on `surface`, the pill's right end at `right`
    /// and its middle on `cy`.
    pub fn set(
        &mut self,
        sh: &TextShaper,
        b: &Brushes,
        surface: Surface,
        status: Status,
        text: &str,
        (right, cy): (f32, f32),
    ) -> Result<()> {
        self.label.set_type(sh, &text.to_uppercase(), LABEL_XS)?;
        let (fill, border, ink, dot) = match status {
            Status::Alert => (&b.rose_fill, &b.rose_border, &b.rose, Some(&b.rose)),
            _ => {
                let fill = if surface == Surface::Obsidian {
                    &b.obsidian_border
                } else {
                    &b.obsidian
                };
                let dot = (status == Status::Live).then_some(&b.lime);
                (fill, fill, &b.white, dot)
            }
        };
        self.shape.SetFillBrush(fill)?;
        self.shape.SetStrokeBrush(border)?;
        self.label.brush(ink)?;
        self.dot_shape.SetFillBrush(dot.unwrap_or(&b.clear))?;
        let [l, t, r, bottom] = self.label.ink;
        let lead = if dot.is_some() {
            STATUS_DOT + STATUS_GAP
        } else {
            0.0
        };
        let w = STATUS_PAD * 2.0 + lead + (r - l);
        let (x, y) = (right - w, cy - STATUS_H * 0.5);
        let half = BORDER * 0.5;
        self.pill.SetOffset(v2(x + half, y + half))?;
        self.pill.SetSize(v2(w - BORDER, STATUS_H - BORDER))?;
        self.dot
            .SetCenter(v2(x + STATUS_PAD + STATUS_DOT * 0.5, cy))?;
        self.label
            .at(x + STATUS_PAD + lead - l, cy - (t + bottom) * 0.5)
    }
}

/// A dot bitmap (PixelDotIcon) as one filled shape at `(x, y)` (its top-left), `pitch` DIP
/// between dot centres.
pub fn pixel_icon(
    c: &Compositor,
    sv: &ShapeVisual,
    sh: &TextShaper,
    icon: PixelIcon,
    (x, y): (f32, f32),
    pitch: f32,
    brush: &CompositionColorBrush,
) -> Result<CompositionSpriteShape> {
    let (dots, _) = icon.dots(pitch);
    let g = c.CreatePathGeometry()?;
    g.SetPath(&sh.dots(&dots, pitch * dotmatrix::DOT * 0.5)?)?;
    let s = c.CreateSpriteShapeWithGeometry(&g)?;
    s.SetFillBrush(brush)?;
    s.SetOffset(v2(x, y))?;
    sv.Shapes()?.Append(&s)?;
    Ok(s)
}

/// A circular tinted icon badge, `BADGE` across, centred on `(cx, cy)`: the tone's fill and
/// border with its pixel icon in the tone's accent.
pub fn icon_badge(
    c: &Compositor,
    sv: &ShapeVisual,
    sh: &TextShaper,
    b: &Brushes,
    (cx, cy): (f32, f32),
    icon: PixelIcon,
    tone: Tone,
) -> Result<()> {
    let (fill, border, ink) = b.tone(tone);
    let g = c.CreateEllipseGeometry()?;
    g.SetCenter(v2(cx, cy))?;
    let r = (BADGE - BORDER) * 0.5;
    g.SetRadius(v2(r, r))?;
    let disc = c.CreateSpriteShapeWithGeometry(&g)?;
    disc.SetFillBrush(fill)?;
    disc.SetStrokeBrush(border)?;
    disc.SetStrokeThickness(BORDER)?;
    sv.Shapes()?.Append(&disc)?;
    // The icon takes a little under half the badge, like the 13 px glyph in a 30 px circle.
    let pitch = 2.0;
    let (_, (w, h)) = icon.dots(pitch);
    pixel_icon(c, sv, sh, icon, (cx - w * 0.5, cy - h * 0.5), pitch, ink)?;
    Ok(())
}

// ---- the LED bar -----------------------------------------------------------------------------

/// A row of `n` dots across `w` DIP: the dim row, and the lit row over it clipped from the
/// right so only whole dots show. A value is one clip write; a running bar (a track playing)
/// is one stepped key-frame animation of the clip that DWM runs, so T0 never ticks for it.
pub struct LedDotBar {
    dim: ShapeVisual,
    lit: ShapeVisual,
    /// The lit row's shapes (one per path: dots; or a segment's body and its round ends).
    lit_shapes: Vec<CompositionSpriteShape>,
    clip: InsetClip,
    n: usize,
    pitch: f32,
}

impl LedDotBar {
    /// A bar of `n` dots across `w` DIP at `(x, y)` (top-left) in `parent`, lit in `lit` over
    /// `dim` (the surface's unlit dot).
    pub fn new(
        c: &Compositor,
        parent: &ContainerVisual,
        sh: &TextShaper,
        (x, y, w): (f32, f32, f32),
        n: usize,
        brushes: (&CompositionColorBrush, &CompositionColorBrush),
    ) -> Result<LedDotBar> {
        let n = n.max(1);
        let pitch = w / n as f32;
        let centres: Vec<(f32, f32)> = (0..n)
            .map(|i| ((i as f32 + 0.5) * pitch, pitch * 0.5))
            .collect();
        let paths = [sh.dots(&centres, pitch * dotmatrix::DOT * 0.5)?];
        Self::build(c, parent, (x, y, w, pitch), n, &paths, brushes)
    }

    /// Stitch's segmented bar (the Now Playing scrubber): `n` pill segments `h` DIP tall
    /// across `w` DIP, `gap` DIP apart, lit by whole segments like the dots.
    #[allow(clippy::too_many_arguments)]
    pub fn segments(
        c: &Compositor,
        parent: &ContainerVisual,
        sh: &TextShaper,
        (x, y, w): (f32, f32, f32),
        n: usize,
        (h, gap): (f32, f32),
        brushes: (&CompositionColorBrush, &CompositionColorBrush),
    ) -> Result<LedDotBar> {
        let n = n.max(1);
        let pitch = w / n as f32;
        let r = h * 0.5;
        // Each segment: a body between the centres of its two round ends.
        let ends: Vec<(f32, f32)> = (0..n)
            .map(|i| {
                let x0 = i as f32 * pitch + gap * 0.5 + r;
                (x0, (x0 + pitch - gap - h).max(x0))
            })
            .collect();
        let bodies: Vec<(f32, f32, f32, f32)> =
            ends.iter().map(|&(a, b)| (a, 0.0, b - a, h)).collect();
        let caps: Vec<(f32, f32)> = ends.iter().flat_map(|&(a, b)| [(a, r), (b, r)]).collect();
        let paths = [sh.rects(&bodies)?, sh.dots(&caps, r)?];
        Self::build(c, parent, (x, y, w, h), n, &paths, brushes)
    }

    /// The dim row and the lit row over it (both `paths`), the lit one clipped to nothing.
    fn build(
        c: &Compositor,
        parent: &ContainerVisual,
        (x, y, w, h): (f32, f32, f32, f32),
        n: usize,
        paths: &[windows::UI::Composition::CompositionPath],
        (lit, dim): (&CompositionColorBrush, &CompositionColorBrush),
    ) -> Result<LedDotBar> {
        let row =
            |brush: &CompositionColorBrush| -> Result<(ShapeVisual, Vec<CompositionSpriteShape>)> {
                let v = c.CreateShapeVisual()?;
                let mut shapes = Vec::with_capacity(paths.len());
                for path in paths {
                    let g = c.CreatePathGeometry()?;
                    g.SetPath(path)?;
                    let s = c.CreateSpriteShapeWithGeometry(&g)?;
                    s.SetFillBrush(brush)?;
                    v.Shapes()?.Append(&s)?;
                    shapes.push(s);
                }
                v.SetOffset(v3(x, y))?;
                v.SetSize(v2(w, h))?;
                parent.Children()?.InsertAtTop(&v)?;
                Ok((v, shapes))
            };
        let (dim, _) = row(dim)?;
        let (lit, lit_shapes) = row(lit)?;
        let clip = c.CreateInsetClip()?;
        clip.SetRightInset(w)?;
        lit.SetClip(&clip)?;
        Ok(LedDotBar {
            dim,
            lit,
            lit_shapes,
            clip,
            n,
            pitch: w / n as f32,
        })
    }

    /// Right inset that leaves `k` dots lit.
    fn inset(&self, k: usize) -> f32 {
        (self.n - k.min(self.n)) as f32 * self.pitch
    }

    /// Shows `value` (0..=1) at once, to the nearest whole dot.
    pub fn set(&self, value: f32) -> Result<()> {
        self.clip.StopAnimation(h!("RightInset"))?;
        self.clip
            .SetRightInset(self.inset(dotmatrix::lit(value, self.n)))
    }

    /// Runs from `from` (0..=1) to full over `ms`, one whole dot at a time.
    pub fn run(&self, c: &Compositor, from: f32, ms: i64) -> Result<()> {
        let k = dotmatrix::lit(from, self.n);
        if k >= self.n || ms <= 0 {
            return self.set(from);
        }
        self.clip.StopAnimation(h!("RightInset"))?;
        self.clip.SetRightInset(self.inset(k))?;
        let steps: CompositionEasingFunction = c
            .CreateStepEasingFunctionWithStepCount((self.n - k) as i32)?
            .cast()?;
        let a = c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrame(0.0, self.inset(k))?;
        a.InsertKeyFrameWithEasingFunction(1.0, 0.0, &steps)?;
        a.SetDuration(windows::Foundation::TimeSpan {
            Duration: ms * 10_000,
        })?;
        self.clip.StartAnimation(h!("RightInset"), &a)
    }

    /// Repeats a `cycle_ms` cycle begun `phase_ms` ago (a minute of seconds): dot by dot, one
    /// more lit at each n-th of the cycle, all dim again when it restarts. DWM runs it forever;
    /// the caller restarts it from the true phase on its own wakes.
    pub fn cycle(&self, c: &Compositor, cycle_ms: u32, phase_ms: u32) -> Result<()> {
        let a = cycle_steps(c, self.n as u32, cycle_ms, phase_ms, |i| {
            self.inset(i as usize)
        })?;
        self.clip.StopAnimation(h!("RightInset"))?;
        self.clip
            .SetRightInset(self.inset(cycle_index(self.n as u32, cycle_ms, phase_ms) as usize))?;
        self.clip.StartAnimation(h!("RightInset"), &a)
    }

    /// The lit dots' colour (an alert's rose, back to the ink).
    pub fn set_lit(&self, brush: &CompositionColorBrush) -> Result<()> {
        for s in &self.lit_shapes {
            s.SetFillBrush(brush)?;
        }
        Ok(())
    }

    /// Shows or hides the whole bar (nothing to measure).
    pub fn set_visible(&self, on: bool) -> Result<()> {
        self.dim.SetIsVisible(on)?;
        self.lit.SetIsVisible(on)
    }
}

// ---- wall-clock cycles ----------------------------------------------------------------------

/// The gap between the two keys of a step boundary, ms: under a frame, and the jump between
/// them is a one-step easing, so no frame ever shows a value between two steps.
const JUMP_MS: f32 = 0.5;

/// The step of a cycle of `steps` equal steps over `cycle_ms` that `phase_ms` falls in. Pure.
pub fn cycle_index(steps: u32, cycle_ms: u32, phase_ms: u32) -> u32 {
    let step = (cycle_ms / steps.max(1)).max(1);
    (phase_ms.min(cycle_ms.saturating_sub(1)) / step).min(steps.max(1) - 1)
}

/// The key frames of one turn of a cycle of `steps` equal steps over `cycle_ms` (a multiple of
/// `steps`), begun `phase_ms` into it: (progress, step index, is a jump). Each step is held
/// until its boundary, where a key `JUMP_MS` early holds the old index and the jump key brings
/// the new one; the turn ends on the index it began with, so it loops seamlessly. Pure.
pub fn cycle_keys(steps: u32, cycle_ms: u32, phase_ms: u32) -> Vec<(f32, u32, bool)> {
    let steps = steps.max(1);
    let step = (cycle_ms / steps).max(1);
    let cycle = (step * steps) as f32;
    let phase = phase_ms.min(step * steps - 1);
    let i0 = phase / step;
    let mut keys = Vec::with_capacity(2 * steps as usize + 2);
    keys.push((0.0, i0, false));
    let mut last = 0.0;
    for k in 1..=steps {
        let t = ((i0 + k) * step - phase) as f32;
        keys.push(((t - JUMP_MS) / cycle, (i0 + k - 1) % steps, false));
        last = t / cycle;
        keys.push((last, (i0 + k) % steps, true));
    }
    if last < 1.0 {
        keys.push((1.0, i0, false));
    }
    keys
}

/// A scalar animation that runs `cycle_keys` forever, the value of step `i` being `value(i)`.
/// Started on a visual, clip or shape property, it keeps a wall-clock display (seconds) right
/// with no tick on T0.
pub fn cycle_steps(
    c: &Compositor,
    steps: u32,
    cycle_ms: u32,
    phase_ms: u32,
    value: impl Fn(u32) -> f32,
) -> Result<ScalarKeyFrameAnimation> {
    let jump: CompositionEasingFunction = c.CreateStepEasingFunctionWithStepCount(1)?.cast()?;
    let a = c.CreateScalarKeyFrameAnimation()?;
    for (p, i, is_jump) in cycle_keys(steps, cycle_ms, phase_ms) {
        if is_jump {
            a.InsertKeyFrameWithEasingFunction(p, value(i), &jump)?;
        } else {
            a.InsertKeyFrame(p, value(i))?;
        }
    }
    a.SetDuration(windows::Foundation::TimeSpan {
        Duration: i64::from(cycle_ms / steps.max(1) * steps.max(1)) * 10_000,
    })?;
    a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
    Ok(a)
}

// ---- the detail sheet host -----------------------------------------------------------------

/// Sheet open and close, ms (the open eases out, the close is quicker).
pub const SHEET_OPEN_MS: i64 = 300;
pub const SHEET_CLOSE_MS: i64 = 180;

/// The click-to-expand sheet host: an Obsidian card on top of the layer that grows out of the
/// card it opens from (scale and fade about that card's centre) and shrinks back into it. The
/// body draws into `inner` (sheet-local DIP). Its visuals live from the open until the close
/// animation ends.
pub struct DetailSheet {
    /// px: the offset and the open/close animations.
    pub root: ContainerVisual,
    /// Sheet-local DIP (scale = dpi).
    pub inner: ContainerVisual,
    plate: BentoCard,
    pub size: Size,
    /// Top-left in the layer, DIP.
    pub origin: (f32, f32),
    pub closing: bool,
}

impl DetailSheet {
    pub fn new(
        c: &Compositor,
        b: &Brushes,
        size: Size,
        origin: (f32, f32),
        dpi: f32,
    ) -> Result<DetailSheet> {
        let root = c.CreateContainerVisual()?;
        let inner = c.CreateContainerVisual()?;
        inner.SetSize(v2(size.w, size.h))?;
        root.Children()?.InsertAtTop(&inner)?;
        let mut plate = BentoCard::new(c)?;
        plate.set_surface(b, Surface::Obsidian)?;
        plate.place(0.0, 0.0, size.w, size.h, RADIUS)?;
        inner.Children()?.InsertAtBottom(&plate.visual)?;
        let s = DetailSheet {
            root,
            inner,
            plate,
            size,
            origin,
            closing: false,
        };
        s.place(dpi)?;
        Ok(s)
    }

    /// Puts the sheet at its origin for `dpi`.
    pub fn place(&self, dpi: f32) -> Result<()> {
        self.root.SetOffset(v3(
            (self.origin.0 * dpi).round(),
            (self.origin.1 * dpi).round(),
        ))?;
        self.root
            .SetSize(v2((self.size.w * dpi).round(), (self.size.h * dpi).round()))?;
        self.inner.SetScale(Vector3 {
            X: dpi,
            Y: dpi,
            Z: 1.0,
        })?;
        self.plate.visual.SetIsVisible(true)
    }

    /// The open (scale up from 92 % about `from`, the opening card's centre in layer DIP, and
    /// fade in) or the close (fade out, shrink a little). DWM runs both; `animate` false
    /// applies the end at once.
    pub fn animate(
        &mut self,
        c: &Compositor,
        ease: &CompositionEasingFunction,
        open: bool,
        from: (f32, f32),
        dpi: f32,
        animate: bool,
    ) -> Result<()> {
        self.closing = !open;
        let v: Visual = self.root.cast()?;
        v.SetCenterPoint(Vector3 {
            X: ((from.0 - self.origin.0) * dpi).max(0.0),
            Y: ((from.1 - self.origin.1) * dpi).max(0.0),
            Z: 0.0,
        })?;
        let (s0, s1, o0, o1, ms) = if open {
            (0.92, 1.0, 0.0, 1.0, SHEET_OPEN_MS)
        } else {
            (1.0, 0.96, 1.0, 0.0, SHEET_CLOSE_MS)
        };
        let scale = |s: f32| Vector3 { X: s, Y: s, Z: 1.0 };
        v.StopAnimation(h!("Scale"))?;
        v.StopAnimation(h!("Opacity"))?;
        if !animate {
            v.SetScale(scale(s1))?;
            return v.SetOpacity(o1);
        }
        v.SetScale(scale(s0))?;
        v.SetOpacity(o0)?;
        let span = windows::Foundation::TimeSpan {
            Duration: ms * 10_000,
        };
        let sa = c.CreateVector3KeyFrameAnimation()?;
        sa.InsertKeyFrameWithEasingFunction(1.0, scale(s1), ease)?;
        sa.SetDuration(span)?;
        v.StartAnimation(h!("Scale"), &sa)?;
        let oa = c.CreateScalarKeyFrameAnimation()?;
        oa.InsertKeyFrameWithEasingFunction(1.0, o1, ease)?;
        oa.SetDuration(span)?;
        v.StartAnimation(h!("Opacity"), &oa)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plates_map_to_surfaces_and_inks() {
        assert_eq!(Surface::from(Plate::Dark), Surface::Obsidian);
        assert_eq!(Surface::from(Plate::White), Surface::White);
        assert_eq!(Surface::from(Plate::Blush), Surface::Blush);
        assert_eq!(Surface::from(Plate::Clear), Surface::Clear);
        assert_eq!(Surface::Obsidian.ink(), WHITE);
        assert_eq!(Surface::Clear.ink(), WHITE, "frameless content stays white");
        assert_eq!(Surface::White.ink(), INK_ON_LIGHT);
        assert_eq!(Surface::Blush.muted(), MUTED_ON_LIGHT);
        assert_eq!(Surface::Obsidian.muted(), MUTED);
        assert_eq!(Surface::Clear.muted(), MUTED_ON_GLASS);
    }

    #[test]
    fn cycles_hold_each_step_and_jump_on_the_wall_clock() {
        // 42.3 s into the minute, seconds: 42 held for 0.7 s, then one jump a second.
        let keys = cycle_keys(60, 60_000, 42_300);
        assert_eq!(keys[0], (0.0, 42, false));
        assert_eq!((keys[1].1, keys[1].2), (42, false));
        assert!((keys[2].0 - 700.0 / 60_000.0).abs() < 1e-6 && keys[2].1 == 43 && keys[2].2);
        assert!(keys[1].0 < keys[2].0 && keys[2].0 - keys[1].0 < 1.0 / 60_000.0);
        // 59 -> 0 at the minute, and the turn ends where it began (a seamless loop).
        assert!(keys.iter().any(|k| k.1 == 0 && k.2));
        assert_eq!(*keys.last().unwrap(), (1.0, 42, false));
        assert!(
            keys.windows(2).all(|w| w[0].0 < w[1].0),
            "progress strictly rises"
        );
        // On a boundary the last jump lands on 1.0 itself.
        let keys = cycle_keys(12, 60_000, 10_000);
        assert_eq!(keys[0], (0.0, 2, false));
        assert_eq!(*keys.last().unwrap(), (1.0, 2, true));
        assert_eq!(keys.len(), 1 + 2 * 12);
        assert_eq!(cycle_index(12, 60_000, 59_999), 11);
        assert_eq!(cycle_index(6, 60_000, 42_300), 4);
        assert_eq!(cycle_index(60, 60_000, 99_999), 59, "clamped");
    }

    #[test]
    fn tokens_match_the_stitch_sheet() {
        let hex = |c: Rgba| (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b);
        assert_eq!(hex(OBSIDIAN), 0x0E0E10);
        assert_eq!(hex(OBSIDIAN_BORDER), 0x222226);
        assert_eq!(hex(BLUSH), 0xF9CBE1);
        assert_eq!(hex(LIME), 0xC4E59F);
        assert_eq!((hex(LIME_FILL), hex(LIME_BORDER)), (0x181C14, 0x38442C));
        assert_eq!(hex(ROSE), 0xF6A9C9);
        assert_eq!(hex(MUTED), 0x8A8A90);
        assert_eq!((RADIUS, BADGE), (26.0, 30.0));
        assert_eq!(DISPLAY_LG.family, LED);
        // Dots only from 28 DIP up.
        assert_eq!((DISPLAY_MD.family, NUMBER.family), (LED, SANS));
        assert_eq!((TITLE_SM.family, TITLE_SM.weight), (SANS, 600));
        assert_eq!(DISPLAY_LG.at(32.0).size, 32.0);
    }
}
