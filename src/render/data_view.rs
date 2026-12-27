//! Views of the data modules (UI_SPEC §4): Clipboard (filter chips, a row of 120 x 132 cards,
//! chevron), Shelf (5 x 2 file tiles), Reminders (phrase field, hint, the next three), and the
//! reminder Alert content (text, Snooze 5/15/60, Done). Layout and hit tests are pure functions
//! over card-local DIPs; the visuals are built once and only re-filled. Thumbnails are surfaces
//! of the Warm artwork device, attached by the app.

use windows::core::Result;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionDrawingSurface, CompositionRoundedRectangleGeometry,
    CompositionSpriteShape, CompositionStretch, CompositionSurfaceBrush, Compositor,
    ContainerVisual, ShapeVisual, SpriteVisual,
};
use windows_numerics::{Vector2, Vector3};

use super::button::{self, Spot};
use super::card::{Rect, CARD_W, PAD, TILE_RADIUS, VIEW_TOP};
use super::compositor::{color, RoleBrushes};
use super::content::TextItem;
use super::island::Frame;
use super::text::{styles, Style, TextShaper};
use super::theme::Rgba;
use crate::modules::clipboard::{self, kind_label, preview_lines, relative_time, size_label};
use crate::modules::reminders::{AlertAction, SNOOZE_MIN};
use crate::modules::shelf::{self, display_name, middle_ellipsis};
use crate::store::db::{ClipFilter, ClipKind, ClipRow, ReminderRow, ShelfRow};

pub const CLIP_H: f32 = CARD_Y + CARD_CH + PAD;
pub const SHELF_H: f32 = 212.0;
pub const REMIND_H: f32 = 212.0;

const CHIP_Y: f32 = VIEW_TOP;
const CHIP_H: f32 = button::MEDIUM;
const CHIP_PAD: f32 = 9.0;
const CHIP_GAP: f32 = 6.0;
const CARD_Y: f32 = CHIP_Y + CHIP_H + 8.0;
const CARD_CW: f32 = 120.0;
const CARD_CH: f32 = 132.0;
const CARD_GAP: f32 = 8.0;
const BAND_H: f32 = 24.0;
const THUMB_DIP: f32 = 64.0;
const PREVIEW_LINES: usize = 5;
const PREVIEW_CHARS: usize = 17;
const LINE_H: f32 = 15.0;
/// List layout: one row per entry, the same page of three as the card row.
const LIST_ROW_H: f32 = 40.0;
const LIST_GAP: f32 = 6.0;
const LIST_THUMB: f32 = 28.0;
/// Characters of the one preview line of a list row.
const LIST_CHARS: usize = 44;
const GRID_GLYPH: char = '\u{F0E2}';
const LIST_GLYPH: char = '\u{E8FD}';
const ROUND_BTN: f32 = button::MEDIUM;
const TILE_S: f32 = 72.0;
const TILE_GAP_X: f32 = 9.0;
const TILE_GAP_Y: f32 = 8.0;
const SHELF_THUMB: f32 = 40.0;
const FIELD_H: f32 = 36.0;
const ROW_Y: f32 = 96.0;
const ROW_H: f32 = 30.0;
const ROW_GAP: f32 = 4.0;
/// Reminder alert: bell, text, then four buttons from the right edge.
const ALERT_TEXT_X: f32 = 42.0;
const ALERT_TEXT_GAP: f32 = 12.0;
/// Longest reminder text in the alert, DIP; the rest ends in an ellipsis.
const ALERT_TEXT_MAX: f32 = 140.0;
const ALERT_BTN_W: f32 = 38.0;
const ALERT_BTN_H: f32 = button::SMALL;
const ALERT_BTN_GAP: f32 = 4.0;
const ALERT_LINE: f32 = 44.0;
const SEARCH_GLYPH: char = '\u{E721}';
const NEXT_GLYPH: char = '\u{E76C}';
const PIN_GLYPH: char = '\u{E718}';
const DONE_GLYPH: char = '\u{E73E}';
const BELL_GLYPH: char = '\u{EA8F}';
const LABEL: Style = styles::SECONDARY;

const _: () = assert!(CARD_Y + CARD_CH <= CLIP_H - PAD + 0.5);
const _: () = assert!(
    CARD_Y + clipboard::PAGE as f32 * (LIST_ROW_H + LIST_GAP) - LIST_GAP <= CLIP_H - PAD + 0.5
);
const _: () = assert!(ROW_Y + 3.0 * ROW_H + 2.0 * ROW_GAP <= REMIND_H - PAD);
const _: () = assert!(VIEW_TOP + 2.0 * TILE_S + TILE_GAP_Y <= SHELF_H - PAD);

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

// ---- pure layout -----------------------------------------------------------------------------

/// How the Clipboard view lays out its page (UI_SPEC §4: the grid/list toggle).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipLayout {
    /// A row of cards.
    Grid,
    /// Full-width rows.
    List,
}

impl ClipLayout {
    pub fn from_list(list: bool) -> Self {
        if list {
            Self::List
        } else {
            Self::Grid
        }
    }
}

/// Entry `i` of the visible page. A paged list leaves room for the chevron at the right. Pure.
pub fn item_rect(layout: ClipLayout, i: usize, paged: bool) -> Rect {
    match layout {
        ClipLayout::Grid => card_rect(i),
        ClipLayout::List => Rect {
            x: PAD,
            y: CARD_Y + i as f32 * (LIST_ROW_H + LIST_GAP),
            w: CARD_W - 2.0 * PAD - if paged { ROUND_BTN + 6.0 } else { 0.0 },
            h: LIST_ROW_H,
        },
    }
}

pub fn card_rect(i: usize) -> Rect {
    Rect {
        x: PAD + i as f32 * (CARD_CW + CARD_GAP),
        y: CARD_Y,
        w: CARD_CW,
        h: CARD_CH,
    }
}

/// The round chevron that pages the cards (or the shelf), overlapping the last card near the right edge.
pub fn next_rect(view_h: f32, top: f32) -> Rect {
    let cy = top + (view_h - top - PAD) * 0.5;
    Rect {
        x: CARD_W - ROUND_BTN - 4.0,
        y: cy - ROUND_BTN * 0.5,
        w: ROUND_BTN,
        h: ROUND_BTN,
    }
}

/// Chip rectangles for the given label widths (DIP), left to right from the padding. Pure.
pub fn chip_rects(widths: &[f32]) -> Vec<Rect> {
    let mut x = PAD;
    widths
        .iter()
        .map(|w| {
            let r = Rect {
                x,
                y: CHIP_Y,
                w: w + 2.0 * CHIP_PAD,
                h: CHIP_H,
            };
            x += r.w + CHIP_GAP;
            r
        })
        .collect()
}

pub fn clear_rect(width: f32) -> Rect {
    let w = width + 2.0 * CHIP_PAD;
    Rect {
        x: CARD_W - PAD - w,
        y: CHIP_Y,
        w,
        h: CHIP_H,
    }
}

pub fn search_rect(clear: &Rect) -> Rect {
    Rect {
        x: clear.x - CHIP_GAP - CHIP_H,
        y: CHIP_Y,
        w: CHIP_H,
        h: CHIP_H,
    }
}

/// The grid/list toggle, left of the search button.
pub fn toggle_rect(clear: &Rect) -> Rect {
    let search = search_rect(clear);
    Rect {
        x: search.x - CHIP_GAP - CHIP_H,
        y: CHIP_Y,
        w: CHIP_H,
        h: CHIP_H,
    }
}

/// The search field replaces the chips while it is open.
pub fn field_rect(clear: &Rect) -> Rect {
    Rect {
        x: PAD,
        y: CHIP_Y,
        w: clear.x - CHIP_GAP - PAD,
        h: CHIP_H,
    }
}

/// A pointer target of the Clipboard view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipTarget {
    Chip(usize),
    Search,
    Clear,
    /// The grid/list toggle.
    Layout,
    /// A card of the visible page.
    Card(usize),
    Next,
}

/// Pure hit test; `chips` and `clear` come from the shaped label widths.
pub fn clip_hit(
    p: (f32, f32),
    chips: &[Rect],
    clear: &Rect,
    layout: ClipLayout,
    cards: usize,
    paged: bool,
) -> Option<ClipTarget> {
    if paged && next_rect(CLIP_H, CARD_Y).contains(p) {
        return Some(ClipTarget::Next);
    }
    if clear.contains(p) {
        return Some(ClipTarget::Clear);
    }
    if search_rect(clear).contains(p) {
        return Some(ClipTarget::Search);
    }
    if toggle_rect(clear).contains(p) {
        return Some(ClipTarget::Layout);
    }
    if let Some(i) = chips.iter().position(|r| r.contains(p)) {
        return Some(ClipTarget::Chip(i));
    }
    (0..cards)
        .find(|&i| item_rect(layout, i, paged).contains(p))
        .map(ClipTarget::Card)
}

pub fn shelf_tile(i: usize) -> Rect {
    let (row, col) = (i / 5, i % 5);
    Rect {
        x: PAD + col as f32 * (TILE_S + TILE_GAP_X),
        y: VIEW_TOP + row as f32 * (TILE_S + TILE_GAP_Y),
        w: TILE_S,
        h: TILE_S,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShelfTarget {
    Item(usize),
    Next,
}

pub fn shelf_hit(p: (f32, f32), items: usize, paged: bool) -> Option<ShelfTarget> {
    if paged && next_rect(SHELF_H, VIEW_TOP).contains(p) {
        return Some(ShelfTarget::Next);
    }
    (0..items.min(shelf::PAGE))
        .find(|&i| shelf_tile(i).contains(p))
        .map(ShelfTarget::Item)
}

/// Where a dragged file goes: the card's two halves while a phone can take it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropZone {
    Shelf,
    Phone,
}

pub const ZONES: [DropZone; 2] = [DropZone::Shelf, DropZone::Phone];

pub fn zone_rect(z: DropZone) -> Rect {
    let w = (CARD_W - 2.0 * PAD - super::card::TILE_GAP) * 0.5;
    Rect {
        x: PAD + z as usize as f32 * (w + super::card::TILE_GAP),
        y: VIEW_TOP,
        w,
        h: SHELF_H - VIEW_TOP - PAD,
    }
}

/// The half under a card-local point; every point belongs to one, so a drop always lands. Pure.
pub fn zone_at(p: (f32, f32)) -> DropZone {
    if p.0 < CARD_W * 0.5 {
        DropZone::Shelf
    } else {
        DropZone::Phone
    }
}

pub fn remind_field() -> Rect {
    Rect {
        x: PAD,
        y: VIEW_TOP,
        w: CARD_W - 2.0 * PAD,
        h: FIELD_H,
    }
}

pub fn remind_row(i: usize) -> Rect {
    Rect {
        x: PAD,
        y: ROW_Y + i as f32 * (ROW_H + ROW_GAP),
        w: CARD_W - 2.0 * PAD,
        h: ROW_H,
    }
}

pub fn done_rect(i: usize) -> Rect {
    let r = remind_row(i);
    Rect {
        x: r.x + r.w - 30.0,
        y: r.y + (r.h - 28.0) * 0.5,
        w: 28.0,
        h: 28.0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemindTarget {
    Field,
    Done(usize),
}

pub fn remind_hit(p: (f32, f32), rows: usize) -> Option<RemindTarget> {
    if remind_field().contains(p) {
        return Some(RemindTarget::Field);
    }
    (0..rows)
        .find(|&i| done_rect(i).contains(p))
        .map(RemindTarget::Done)
}

/// Buttons of the reminder alert in a body `w` DIP wide (5m, 15m, 1h, Done), right to left
/// from the edge. Pure.
pub fn alert_buttons(w: f32) -> [Rect; 4] {
    let y = (ALERT_LINE - ALERT_BTN_H) * 0.5;
    let mut out = [Rect {
        x: 0.0,
        y,
        w: ALERT_BTN_W,
        h: ALERT_BTN_H,
    }; 4];
    for (i, r) in out.iter_mut().enumerate() {
        let from_right = (3 - i) as f32;
        r.x = w - 10.0 - ALERT_BTN_W - from_right * (ALERT_BTN_W + ALERT_BTN_GAP);
    }
    out
}

/// Body width the reminder alert needs around a text `text_w` DIP wide. Pure.
pub fn alert_width(text_w: f32) -> f32 {
    (ALERT_TEXT_X + text_w + ALERT_TEXT_GAP - alert_buttons(0.0)[0].x).ceil()
}

pub fn alert_hit(p: (f32, f32), w: f32) -> Option<AlertAction> {
    let b = alert_buttons(w);
    let i = b.iter().position(|r| r.contains(p))?;
    Some(match i {
        3 => AlertAction::Done,
        i => AlertAction::Snooze(SNOOZE_MIN[i]),
    })
}

fn alert_label(i: usize) -> &'static str {
    ["5m", "15m", "1h", "Done"][i]
}

// ---- visuals ---------------------------------------------------------------------------------

/// A rounded rectangle shape in a shared shape visual.
struct Round {
    geom: CompositionRoundedRectangleGeometry,
    shape: CompositionSpriteShape,
}

impl Round {
    fn new(
        c: &Compositor,
        host: &ShapeVisual,
        fill: Option<&CompositionColorBrush>,
    ) -> Result<Self> {
        let geom = c.CreateRoundedRectangleGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
        if let Some(f) = fill {
            shape.SetFillBrush(f)?;
        }
        host.Shapes()?.Append(&shape)?;
        Ok(Self { geom, shape })
    }

    fn place(&self, r: &Rect, radius: f32, s: f32) -> Result<()> {
        self.geom.SetOffset(v2(r.x * s, r.y * s))?;
        self.geom.SetSize(v2(r.w * s, r.h * s))?;
        self.geom.SetCornerRadius(v2(radius * s, radius * s))
    }

    fn hide(&self) -> Result<()> {
        self.geom.SetSize(v2(0.0, 0.0))
    }
}

fn shape_host(c: &Compositor, parent: &ContainerVisual) -> Result<ShapeVisual> {
    let v = c.CreateShapeVisual()?;
    parent.Children()?.InsertAtTop(&v)?;
    Ok(v)
}

fn thumb_sprite(
    c: &Compositor,
    parent: &ContainerVisual,
) -> Result<(
    SpriteVisual,
    CompositionSurfaceBrush,
    CompositionRoundedRectangleGeometry,
)> {
    let brush = c.CreateSurfaceBrush()?;
    brush.SetStretch(CompositionStretch::UniformToFill)?;
    let v = c.CreateSpriteVisual()?;
    v.SetBrush(&brush)?;
    let geom = c.CreateRoundedRectangleGeometry()?;
    v.SetClip(&c.CreateGeometricClipWithGeometry(&geom)?)?;
    v.SetOpacity(0.0)?;
    parent.Children()?.InsertAtTop(&v)?;
    Ok((v, brush, geom))
}

fn set_surface(
    brush: &CompositionSurfaceBrush,
    v: &SpriteVisual,
    sf: Option<&CompositionDrawingSurface>,
) -> Result<()> {
    match sf {
        Some(s) => brush.SetSurface(s)?,
        None => brush.SetSurface(None::<&windows::UI::Composition::ICompositionSurface>)?,
    }
    v.SetOpacity(if sf.is_some() { 1.0 } else { 0.0 })
}

struct Card {
    kind: TextItem,
    time: TextItem,
    pin: TextItem,
    lines: Vec<TextItem>,
    size: TextItem,
    thumb: SpriteVisual,
    thumb_brush: CompositionSurfaceBrush,
    thumb_geom: CompositionRoundedRectangleGeometry,
}

/// What the Clipboard view says without a clip. Pure.
fn clip_empty(off: bool) -> &'static str {
    if off {
        "Off \u{00B7} switch it on in Settings \u{203A} Panels"
    } else {
        "Nothing copied yet"
    }
}

pub struct ClipView {
    shapes: ShapeVisual,
    chip_bg: Vec<Round>,
    chips: Vec<TextItem>,
    search_bg: Round,
    search: TextItem,
    toggle_bg: Round,
    toggle: TextItem,
    clear_bg: Round,
    clear: TextItem,
    field: TextItem,
    card_bg: Vec<Round>,
    bands: Vec<Round>,
    band_fix: Vec<Round>,
    outline: Round,
    next_bg: Round,
    next: TextItem,
    cards: Vec<Card>,
    empty: TextItem,
    /// The history is switched off (Settings › Panels).
    off: bool,
    band_image: CompositionColorBrush,
    dark: CompositionColorBrush,
    roles_text: CompositionColorBrush,
    roles_tile: CompositionColorBrush,
    roles_button: CompositionColorBrush,
    /// The active chip's filter, as last drawn.
    filter: ClipFilter,
    scale: f32,
    chip_widths: Vec<f32>,
    clear_w: f32,
    shown_cards: usize,
    paged: bool,
    layout: ClipLayout,
}

impl ClipView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let shapes = shape_host(c, view)?;
        let band_image = c.CreateColorBrushWithColor(color(Rgba::hex(0x46C878, 0.30)))?;
        let dark = c.CreateColorBrushWithColor(color(Rgba::hex(0x101010, 0.92)))?;
        let mut chip_bg = Vec::new();
        let mut chips = Vec::new();
        for _ in ClipFilter::ALL {
            chip_bg.push(Round::new(c, &shapes, Some(&roles.button))?);
            chips.push(TextItem::new(c, view, &roles.text, LABEL)?);
        }
        let search_bg = Round::new(c, &shapes, Some(&roles.button))?;
        let search = TextItem::new(c, view, &roles.text, styles::SMALL_ICON)?;
        let toggle_bg = Round::new(c, &shapes, Some(&roles.button))?;
        let toggle = TextItem::new(c, view, &roles.text, styles::SMALL_ICON)?;
        let clear_bg = Round::new(c, &shapes, Some(&roles.button))?;
        let clear = TextItem::new(c, view, &roles.text, LABEL)?;
        let field = TextItem::new(c, view, &roles.text, LABEL)?;
        let mut card_bg = Vec::new();
        let mut bands = Vec::new();
        let mut band_fix = Vec::new();
        for _ in 0..clipboard::PAGE {
            card_bg.push(Round::new(c, &shapes, Some(&roles.tile))?);
            bands.push(Round::new(c, &shapes, Some(&roles.tile))?);
            band_fix.push(Round::new(c, &shapes, Some(&roles.tile))?);
        }
        let outline = Round::new(c, &shapes, None)?;
        outline.shape.SetStrokeBrush(&roles.accent)?;
        let next_bg = Round::new(c, &shapes, Some(&roles.button))?;
        let next = TextItem::new(c, view, &roles.text, styles::SMALL_ICON)?;
        let mut cards = Vec::new();
        for _ in 0..clipboard::PAGE {
            let (thumb, thumb_brush, thumb_geom) = thumb_sprite(c, view)?;
            let mut lines = Vec::new();
            for _ in 0..PREVIEW_LINES {
                lines.push(TextItem::new(c, view, &roles.text, LABEL)?);
            }
            cards.push(Card {
                kind: TextItem::new(c, view, &roles.text, LABEL)?,
                time: TextItem::new(c, view, &roles.text_secondary, LABEL)?,
                pin: TextItem::new(c, view, &roles.text, styles::SMALL_ICON)?,
                lines,
                size: TextItem::new(c, view, &roles.text_secondary, LABEL)?,
                thumb,
                thumb_brush,
                thumb_geom,
            });
        }
        let empty = TextItem::new(c, view, &roles.text_secondary, styles::BODY)?;
        Ok(Self {
            shapes,
            chip_bg,
            chips,
            search_bg,
            search,
            toggle_bg,
            toggle,
            clear_bg,
            clear,
            field,
            card_bg,
            bands,
            band_fix,
            outline,
            next_bg,
            next,
            cards,
            empty,
            off: false,
            band_image,
            dark,
            roles_text: roles.text.clone(),
            roles_tile: roles.tile.clone(),
            roles_button: roles.button.clone(),
            filter: ClipFilter::All,
            scale: 1.0,
            chip_widths: Vec::new(),
            clear_w: 0.0,
            shown_cards: 0,
            paged: false,
            layout: ClipLayout::Grid,
        })
    }

    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        self.shapes.SetSize(v2(CARD_W * s, CLIP_H * s))?;
        self.chip_widths.clear();
        for (t, f) in self.chips.iter_mut().zip(ClipFilter::ALL) {
            t.set(shaper, f.label(), s)?;
            self.chip_widths.push(t.width());
        }
        self.clear.set(shaper, "Clear", s)?;
        self.clear_w = self.clear.width();
        self.search.set(shaper, &SEARCH_GLYPH.to_string(), s)?;
        self.next.set(shaper, &NEXT_GLYPH.to_string(), s)?;
        self.empty.set(shaper, clip_empty(self.off), s)?;
        self.field.set_max_width(260.0);
        for card in &mut self.cards {
            card.pin.set(shaper, &PIN_GLYPH.to_string(), s)?;
        }
        self.outline.shape.SetStrokeThickness(1.5 * s)?;
        self.empty.center(CARD_W * 0.5, CARD_Y + CARD_CH * 0.5, s)?;
        Ok(())
    }

    /// Nothing is kept: the empty view says where to switch it on.
    pub fn set_off(&mut self, shaper: &TextShaper, off: bool) -> Result<()> {
        if off == self.off {
            return Ok(());
        }
        self.off = off;
        self.empty.set(shaper, clip_empty(off), self.scale)?;
        self.empty
            .center(CARD_W * 0.5, CARD_Y + CARD_CH * 0.5, self.scale)
    }

    /// The highlight over target `t`.
    pub fn spot(&self, t: ClipTarget) -> Option<Spot> {
        let clear = self.clear_rect();
        Some(match t {
            ClipTarget::Chip(i) => Spot::capsule(*self.chips().get(i)?)
                .light(ClipFilter::ALL.get(i) == Some(&self.filter)),
            ClipTarget::Search => Spot::capsule(search_rect(&clear)),
            ClipTarget::Clear => Spot::capsule(clear),
            ClipTarget::Layout => Spot::capsule(toggle_rect(&clear)),
            ClipTarget::Card(i) => Spot::tile(item_rect(self.layout, i, self.paged)),
            ClipTarget::Next => Spot::capsule(next_rect(CLIP_H, CARD_Y)),
        })
    }

    pub fn chips(&self) -> Vec<Rect> {
        chip_rects(&self.chip_widths)
    }

    pub fn clear_rect(&self) -> Rect {
        clear_rect(self.clear_w)
    }

    pub fn hit(&self, p: (f32, f32)) -> Option<ClipTarget> {
        clip_hit(
            p,
            &self.chips(),
            &self.clear_rect(),
            self.layout,
            self.shown_cards,
            self.paged,
        )
    }

    /// Re-fills the view. `field` is the search text with its caret while the input is open.
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        shaper: &TextShaper,
        layout: ClipLayout,
        filter: ClipFilter,
        field: Option<&str>,
        page: &[ClipRow],
        highlight: Option<usize>,
        paged: bool,
        now: i64,
    ) -> Result<()> {
        let s = self.scale;
        let chips = self.chips();
        let searching = field.is_some();
        self.filter = filter;
        for (i, (bg, t)) in self.chip_bg.iter().zip(&self.chips).enumerate() {
            let active = ClipFilter::ALL[i] == filter;
            if searching {
                bg.hide()?;
                t.visual().SetOpacity(0.0)?;
                continue;
            }
            bg.place(&chips[i], CHIP_H * 0.5, s)?;
            bg.shape.SetFillBrush(if active {
                &self.roles_text
            } else {
                &self.roles_button
            })?;
            t.set_brush(if active { &self.dark } else { &self.roles_text })?;
            t.visual().SetOpacity(1.0)?;
            let (cx, cy) = chips[i].center();
            t.center(cx, cy, s)?;
        }
        let clear = self.clear_rect();
        self.clear_bg.place(&clear, CHIP_H * 0.5, s)?;
        let (cx, cy) = clear.center();
        self.clear.center(cx, cy, s)?;
        let sr = search_rect(&clear);
        self.search_bg.place(&sr, CHIP_H * 0.5, s)?;
        let (sx, sy) = sr.center();
        self.search.center(sx, sy, s)?;
        let fr = field_rect(&clear);
        // The glyph shows the layout a click switches to.
        let glyph = match layout {
            ClipLayout::Grid => LIST_GLYPH,
            ClipLayout::List => GRID_GLYPH,
        };
        self.toggle.set(shaper, &glyph.to_string(), s)?;
        let tr = toggle_rect(&clear);
        match field {
            Some(text) => {
                self.field.set(shaper, text, s)?;
                self.field.visual().SetOpacity(1.0)?;
                self.field.place(fr.x + 12.0, fr.y + 6.0, s)?;
                self.search_bg.place(&fr, CHIP_H * 0.5, s)?;
                self.search.visual().SetOpacity(0.0)?;
                self.toggle_bg.hide()?;
                self.toggle.visual().SetOpacity(0.0)?;
            }
            None => {
                self.field.visual().SetOpacity(0.0)?;
                self.search.visual().SetOpacity(1.0)?;
                self.toggle_bg.place(&tr, CHIP_H * 0.5, s)?;
                let (tx, ty) = tr.center();
                self.toggle.center(tx, ty, s)?;
                self.toggle.visual().SetOpacity(1.0)?;
            }
        }
        self.shown_cards = page.len().min(self.cards.len());
        self.paged = paged;
        self.layout = layout;
        let list = layout == ClipLayout::List;
        let thumb = if list { LIST_THUMB } else { THUMB_DIP };
        for i in 0..self.cards.len() {
            let r = item_rect(layout, i, paged);
            let row = page.get(i);
            let on = row.is_some();
            if on && list {
                self.card_bg[i].place(&r, TILE_RADIUS, s)?;
                self.bands[i].hide()?;
                self.band_fix[i].hide()?;
            } else if on {
                self.card_bg[i].place(&r, TILE_RADIUS, s)?;
                let band = Rect { h: BAND_H, ..r };
                self.bands[i].place(&band, TILE_RADIUS, s)?;
                let fix = Rect {
                    y: r.y + BAND_H * 0.5,
                    h: BAND_H * 0.5,
                    ..r
                };
                self.band_fix[i].place(&fix, 0.0, s)?;
                let fill = if row.is_some_and(|r| r.kind == ClipKind::Image) {
                    &self.band_image
                } else {
                    &self.roles_tile
                };
                self.bands[i].shape.SetFillBrush(fill)?;
                self.band_fix[i].shape.SetFillBrush(fill)?;
            } else {
                self.card_bg[i].hide()?;
                self.bands[i].hide()?;
                self.band_fix[i].hide()?;
            }
            let card = &mut self.cards[i];
            let (kind, time, size, lines, pinned, image) = match row {
                Some(r) => (
                    kind_label(r.kind),
                    relative_time(now, r.used),
                    size_label(r),
                    if r.kind == ClipKind::Image {
                        Vec::new()
                    } else if list {
                        preview_lines(&r.preview, LIST_CHARS, 1)
                    } else {
                        preview_lines(&r.preview, PREVIEW_CHARS, PREVIEW_LINES)
                    },
                    r.pinned,
                    r.kind == ClipKind::Image,
                ),
                None => ("", String::new(), String::new(), Vec::new(), false, false),
            };
            card.thumb.SetSize(v2(thumb * s, thumb * s))?;
            card.thumb_geom.SetSize(v2(thumb * s, thumb * s))?;
            let radius = if list { 6.0 } else { 8.0 };
            card.thumb_geom
                .SetCornerRadius(v2(radius * s, radius * s))?;
            card.kind.set(shaper, kind, s)?;
            card.time.set(shaper, &time, s)?;
            card.size.set(shaper, &size, s)?;
            card.pin
                .visual()
                .SetOpacity(if pinned { 1.0 } else { 0.0 })?;
            card.time
                .place(r.x + r.w - 10.0 - card.time.width(), r.y + 5.0, s)?;
            if list {
                // Thumbnail (images) at the left, the first preview line on top, kind and
                // size below it, the time at the right with the pin before it.
                let tx = if image {
                    r.x + 6.0 + LIST_THUMB + 8.0
                } else {
                    r.x + 10.0
                };
                card.thumb.SetOffset(v3(
                    ((r.x + 6.0) * s).round(),
                    ((r.y + (r.h - LIST_THUMB) * 0.5) * s).round(),
                ))?;
                let text_w = (r.x + r.w - 10.0 - card.time.width() - 22.0 - tx).max(0.0);
                for (k, l) in card.lines.iter_mut().enumerate() {
                    l.set_max_width(text_w);
                    l.set(shaper, lines.get(k).map_or("", String::as_str), s)?;
                    l.place(tx, r.y + 5.0, s)?;
                }
                let lower = if image { r.y + 12.0 } else { r.y + 21.0 };
                card.kind.place(tx, lower, s)?;
                card.size.set_max_width(text_w);
                card.size.place(tx + card.kind.width() + 8.0, lower, s)?;
                card.pin
                    .place(r.x + r.w - 10.0 - card.time.width() - 18.0, r.y + 6.0, s)?;
            } else {
                card.kind.place(r.x + 10.0, r.y + 5.0, s)?;
                card.pin
                    .place(r.x + 14.0 + card.kind.width(), r.y + 6.0, s)?;
                for (k, l) in card.lines.iter_mut().enumerate() {
                    l.set_max_width(CARD_CW - 16.0);
                    l.set(shaper, lines.get(k).map_or("", String::as_str), s)?;
                    l.place(r.x + 10.0, r.y + BAND_H + 6.0 + k as f32 * LINE_H, s)?;
                }
                card.size.set_max_width(CARD_CW - 16.0);
                card.size.place(r.x + 10.0, r.y + r.h - 20.0, s)?;
                card.thumb.SetOffset(v3(
                    ((r.x + (r.w - THUMB_DIP) * 0.5) * s).round(),
                    ((r.y + BAND_H + 6.0) * s).round(),
                ))?;
            }
            if !image {
                set_surface(&card.thumb_brush, &card.thumb, None)?;
            }
        }
        match highlight.filter(|h| *h < self.shown_cards) {
            Some(h) => self
                .outline
                .place(&item_rect(layout, h, paged), TILE_RADIUS, s)?,
            None => self.outline.hide()?,
        }
        if paged {
            let n = next_rect(CLIP_H, CARD_Y);
            self.next_bg.place(&n, ROUND_BTN * 0.5, s)?;
            let (nx, ny) = n.center();
            self.next.center(nx, ny, s)?;
            self.next.visual().SetOpacity(1.0)?;
        } else {
            self.next_bg.hide()?;
            self.next.visual().SetOpacity(0.0)?;
        }
        self.empty
            .visual()
            .SetOpacity(if page.is_empty() { 1.0 } else { 0.0 })?;
        Ok(())
    }

    /// Attaches (or clears) the thumbnail surface of visible card `i`.
    pub fn set_thumb(&self, i: usize, sf: Option<&CompositionDrawingSurface>) -> Result<()> {
        match self.cards.get(i) {
            Some(c) => set_surface(&c.thumb_brush, &c.thumb, sf),
            None => Ok(()),
        }
    }
}

struct Tile {
    name: TextItem,
    /// File name the label was last fitted from, and the fitted label.
    full: String,
    fitted: String,
    thumb: SpriteVisual,
    brush: CompositionSurfaceBrush,
    geom: CompositionRoundedRectangleGeometry,
}

pub struct ShelfView {
    shapes: ShapeVisual,
    bg: Vec<Round>,
    drop_hint: Round,
    /// The two drop zones, shown instead of the files while a drag can go to the phone.
    zones: ContainerVisual,
    zone_shapes: ShapeVisual,
    zone_bg: Vec<Round>,
    /// Glyph, title and line of each zone.
    zone_text: Vec<[TextItem; 3]>,
    /// The names and thumbnails.
    files: ContainerVisual,
    tiles: Vec<Tile>,
    next_bg: Round,
    next: TextItem,
    empty: [TextItem; 2],
    scale: f32,
    shown: usize,
    paged: bool,
}

impl ShelfView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let shapes = shape_host(c, view)?;
        let drop_hint = Round::new(c, &shapes, Some(&roles.tile))?;
        let files = c.CreateContainerVisual()?;
        view.Children()?.InsertAtTop(&files)?;
        let zones = c.CreateContainerVisual()?;
        zones.SetOpacity(0.0)?;
        view.Children()?.InsertAtTop(&zones)?;
        let zone_shapes = shape_host(c, &zones)?;
        let mut zone_bg = Vec::new();
        let mut zone_text = Vec::new();
        for _ in ZONES {
            zone_bg.push(Round::new(c, &zone_shapes, Some(&roles.tile))?);
            zone_text.push([
                TextItem::new(c, &zones, &roles.text, styles::PLAY)?,
                TextItem::new(c, &zones, &roles.text, styles::TITLE)?,
                TextItem::new(c, &zones, &roles.text_secondary, LABEL)?,
            ]);
        }
        let mut bg = Vec::new();
        let mut tiles = Vec::new();
        for _ in 0..shelf::PAGE {
            bg.push(Round::new(c, &shapes, Some(&roles.tile))?);
            let (thumb, brush, geom) = thumb_sprite(c, &files)?;
            tiles.push(Tile {
                name: TextItem::new(c, &files, &roles.text, LABEL)?,
                full: String::new(),
                fitted: String::new(),
                thumb,
                brush,
                geom,
            });
        }
        let next_bg = Round::new(c, &shapes, Some(&roles.button))?;
        let next = TextItem::new(c, view, &roles.text, styles::SMALL_ICON)?;
        let empty = [
            TextItem::new(c, view, &roles.text, styles::TITLE)?,
            TextItem::new(c, view, &roles.text_secondary, LABEL)?,
        ];
        Ok(Self {
            shapes,
            bg,
            drop_hint,
            zones,
            zone_shapes,
            zone_bg,
            zone_text,
            files,
            tiles,
            next_bg,
            next,
            empty,
            scale: 1.0,
            shown: 0,
            paged: false,
        })
    }

    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        self.shapes.SetSize(v2(CARD_W * s, SHELF_H * s))?;
        for t in &mut self.tiles {
            t.name.set_max_width(TILE_S - 8.0);
            t.thumb.SetSize(v2(SHELF_THUMB * s, SHELF_THUMB * s))?;
            t.geom.SetSize(v2(SHELF_THUMB * s, SHELF_THUMB * s))?;
            t.geom.SetCornerRadius(v2(6.0 * s, 6.0 * s))?;
        }
        self.next.set(shaper, &NEXT_GLYPH.to_string(), s)?;
        self.zone_shapes.SetSize(v2(CARD_W * s, SHELF_H * s))?;
        let words = [
            [
                "\u{E7B8}",
                "Keep on the shelf",
                "A link; the file stays put",
            ],
            ["\u{E8EA}", "Send to phone", "An open Remote page saves it"],
        ];
        for ((z, bg), (items, words)) in ZONES
            .into_iter()
            .zip(&self.zone_bg)
            .zip(self.zone_text.iter_mut().zip(words))
        {
            let r = zone_rect(z);
            bg.place(&r, TILE_RADIUS, s)?;
            let (cx, cy) = r.center();
            for ((t, word), dy) in items.iter_mut().zip(words).zip([-26.0, 8.0, 30.0]) {
                t.set_max_width(r.w - 16.0);
                t.set(shaper, word, s)?;
                t.center(cx, cy + dy, s)?;
            }
        }
        self.empty[0].set(shaper, "Drop files here", s)?;
        self.empty[1].set(
            shaper,
            "They stay where they are; the shelf keeps a link",
            s,
        )?;
        self.empty[0].center(CARD_W * 0.5, 100.0, s)?;
        self.empty[1].center(CARD_W * 0.5, 124.0, s)
    }

    pub fn hit(&self, p: (f32, f32)) -> Option<ShelfTarget> {
        shelf_hit(p, self.shown, self.paged)
    }

    pub fn set(
        &mut self,
        shaper: &TextShaper,
        page: &[ShelfRow],
        paged: bool,
        dragging: bool,
        zones: bool,
    ) -> Result<()> {
        let s = self.scale;
        let zones = zones && dragging;
        self.zones.SetOpacity(if zones { 1.0 } else { 0.0 })?;
        let files = if zones { 0.0 } else { 1.0 };
        self.files.SetOpacity(files)?;
        self.shapes.SetOpacity(files)?;
        self.shown = page.len().min(self.tiles.len());
        self.paged = paged;
        for (i, (bg, t)) in self.bg.iter().zip(self.tiles.iter_mut()).enumerate() {
            let r = shelf_tile(i);
            match page.get(i) {
                Some(row) => {
                    bg.place(&r, TILE_RADIUS, s)?;
                    let full = display_name(&row.path);
                    if t.full != full {
                        t.fitted = middle_ellipsis(full, TILE_S - 8.0, |x| {
                            shaper.measure(x, LABEL).unwrap_or(0.0)
                        });
                        full.clone_into(&mut t.full);
                    }
                    t.name.set(shaper, &t.fitted, s)?;
                    t.name.center(r.x + r.w * 0.5, r.y + 58.0, s)?;
                    t.thumb.SetOffset(v3(
                        ((r.x + (r.w - SHELF_THUMB) * 0.5) * s).round(),
                        ((r.y + 8.0) * s).round(),
                    ))?;
                }
                None => {
                    bg.hide()?;
                    t.name.set(shaper, "", s)?;
                    set_surface(&t.brush, &t.thumb, None)?;
                }
            }
        }
        if dragging {
            let all = Rect {
                x: PAD - 4.0,
                y: VIEW_TOP - 4.0,
                w: CARD_W - 2.0 * PAD + 8.0,
                h: SHELF_H - VIEW_TOP - PAD + 8.0,
            };
            self.drop_hint.place(&all, TILE_RADIUS + 4.0, s)?;
        } else {
            self.drop_hint.hide()?;
        }
        if paged {
            let n = next_rect(SHELF_H, VIEW_TOP);
            self.next_bg.place(&n, ROUND_BTN * 0.5, s)?;
            let (nx, ny) = n.center();
            self.next.center(nx, ny, s)?;
            self.next.visual().SetOpacity(files)?;
        } else {
            self.next_bg.hide()?;
            self.next.visual().SetOpacity(0.0)?;
        }
        let o = if page.is_empty() { files } else { 0.0 };
        for e in &self.empty {
            e.visual().SetOpacity(o)?;
        }
        Ok(())
    }

    pub fn set_thumb(&self, i: usize, sf: Option<&CompositionDrawingSurface>) -> Result<()> {
        match self.tiles.get(i) {
            Some(t) => set_surface(&t.brush, &t.thumb, sf),
            None => Ok(()),
        }
    }
}

pub struct RemindView {
    shapes: ShapeVisual,
    field_bg: Round,
    field: TextItem,
    hint: TextItem,
    row_bg: Vec<Round>,
    texts: Vec<TextItem>,
    dues: Vec<TextItem>,
    done: Vec<TextItem>,
    scale: f32,
    rows: usize,
}

impl RemindView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let shapes = shape_host(c, view)?;
        let field_bg = Round::new(c, &shapes, Some(&roles.tile))?;
        let field = TextItem::new(c, view, &roles.text, styles::BODY)?;
        let hint = TextItem::new(c, view, &roles.text_secondary, LABEL)?;
        let mut row_bg = Vec::new();
        let mut texts = Vec::new();
        let mut dues = Vec::new();
        let mut done = Vec::new();
        for _ in 0..crate::modules::reminders::VIEW_ROWS {
            row_bg.push(Round::new(c, &shapes, Some(&roles.tile))?);
            texts.push(TextItem::new(c, view, &roles.text, styles::TITLE)?);
            dues.push(TextItem::new(c, view, &roles.text_secondary, LABEL)?);
            done.push(TextItem::new(
                c,
                view,
                &roles.text_secondary,
                styles::SMALL_ICON,
            )?);
        }
        Ok(Self {
            shapes,
            field_bg,
            field,
            hint,
            row_bg,
            texts,
            dues,
            done,
            scale: 1.0,
            rows: 0,
        })
    }

    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        self.shapes.SetSize(v2(CARD_W * s, REMIND_H * s))?;
        self.field.set_max_width(CARD_W - 2.0 * PAD - 24.0);
        self.hint.set_max_width(CARD_W - 2.0 * PAD);
        for t in &mut self.texts {
            t.set_max_width(220.0);
        }
        for d in &mut self.done {
            d.set(shaper, &DONE_GLYPH.to_string(), s)?;
        }
        self.field_bg.place(&remind_field(), TILE_RADIUS, s)
    }

    pub fn hit(&self, p: (f32, f32)) -> Option<RemindTarget> {
        remind_hit(p, self.rows)
    }

    /// `field`: the phrase with its caret while the input is open, else None (placeholder).
    /// `rows`: (text, due label).
    pub fn set(
        &mut self,
        shaper: &TextShaper,
        field: Option<&str>,
        hint: &str,
        rows: &[(String, String)],
    ) -> Result<()> {
        let s = self.scale;
        let f = remind_field();
        match field {
            Some(t) => self.field.set(shaper, t, s)?,
            None => self.field.set(
                shaper,
                "Remind me…  in 20m stretch · at 5pm · tomorrow 9:00",
                s,
            )?,
        }
        self.field
            .visual()
            .SetOpacity(if field.is_some() { 1.0 } else { 0.6 })?;
        self.field.place(f.x + 12.0, f.y + 9.0, s)?;
        self.hint.set(shaper, hint, s)?;
        self.hint.place(PAD + 4.0, f.y + f.h + 9.0, s)?;
        self.rows = rows.len().min(self.texts.len());
        for i in 0..self.texts.len() {
            let r = remind_row(i);
            let (text, due) = rows
                .get(i)
                .map_or(("", ""), |(t, d)| (t.as_str(), d.as_str()));
            if i < self.rows {
                self.row_bg[i].place(&r, 10.0, s)?;
            } else {
                self.row_bg[i].hide()?;
            }
            self.texts[i].set(shaper, text, s)?;
            self.texts[i].place(r.x + 12.0, r.y + 7.0, s)?;
            self.dues[i].set(shaper, due, s)?;
            let d = done_rect(i);
            self.dues[i].place(d.x - 8.0 - self.dues[i].width(), r.y + 8.0, s)?;
            self.done[i]
                .visual()
                .SetOpacity(if i < self.rows { 1.0 } else { 0.0 })?;
            let (cx, cy) = d.center();
            self.done[i].center(cx, cy, s)?;
        }
        Ok(())
    }
}

/// The reminder's Alert content in the pill.
pub struct RemindAlert {
    root: ContainerVisual,
    shapes: ShapeVisual,
    bell: TextItem,
    text: TextItem,
    buttons: Vec<Round>,
    labels: Vec<TextItem>,
}

impl RemindAlert {
    pub fn new(c: &Compositor, pill: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let root = c.CreateContainerVisual()?;
        root.SetOpacity(0.0)?;
        pill.Children()?.InsertAtTop(&root)?;
        let shapes = shape_host(c, &root)?;
        let bell = TextItem::new(c, &root, &roles.text, styles::ICON)?;
        let text = TextItem::new(c, &root, &roles.text, styles::TITLE)?;
        let mut buttons = Vec::new();
        let mut labels = Vec::new();
        for _ in 0..4 {
            buttons.push(Round::new(c, &shapes, Some(&roles.button))?);
            labels.push(TextItem::new(c, &root, &roles.text, LABEL)?);
        }
        Ok(Self {
            root,
            shapes,
            bell,
            text,
            buttons,
            labels,
        })
    }

    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.bell.set(shaper, &BELL_GLYPH.to_string(), scale)?;
        for (i, l) in self.labels.iter_mut().enumerate() {
            l.set(shaper, alert_label(i), scale)?;
        }
        self.text.set_max_width(ALERT_TEXT_MAX);
        self.text.rescale(scale)
    }

    /// Body width the current reminder needs, DIP.
    pub fn width(&self) -> f32 {
        alert_width(self.text.width())
    }

    pub fn show(&mut self, shaper: &TextShaper, r: &ReminderRow, scale: f32) -> Result<()> {
        self.text.set(shaper, &r.text, scale)
    }

    /// Tick path: positions inside the current pill body.
    pub fn apply(&self, f: &Frame, opacity: f32) -> Result<()> {
        self.root.SetOpacity(opacity)?;
        if opacity <= 0.0 {
            return Ok(());
        }
        let s = f.scale;
        let w = f.w / s;
        self.shapes.SetSize(v2(f.w, (ALERT_LINE * s).min(f.h)))?;
        let mid = ((ALERT_LINE * s).min(f.h) * 0.5).round();
        self.bell.center_px(24.0 * s, mid, s)?;
        self.text.left_px(ALERT_TEXT_X * s, mid, s)?;
        for (i, (b, l)) in self.buttons.iter().zip(&self.labels).enumerate() {
            let r = alert_buttons(w)[i];
            b.place(&r, ALERT_BTN_H * 0.5, s)?;
            let (cx, _) = r.center();
            l.center_px(cx * s, mid, s)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_and_chevron_fit_the_card() {
        let last = card_rect(clipboard::PAGE - 1);
        assert!(last.x + last.w <= CARD_W - PAD + 0.5);
        let n = next_rect(CLIP_H, CARD_Y);
        assert!(n.w >= 28.0 && n.x + n.w <= CARD_W);
    }

    #[test]
    fn clipboard_targets() {
        // About the shaped widths of All, Text, Links, Images, Snippets and Clear at 12 DIP.
        let chips = chip_rects(&[16.0, 24.0, 27.0, 38.0, 45.0]);
        let clear = clear_rect(30.0);
        let g = ClipLayout::Grid;
        assert_eq!(
            clip_hit(chips[2].center(), &chips, &clear, g, 3, false),
            Some(ClipTarget::Chip(2))
        );
        assert_eq!(
            clip_hit(clear.center(), &chips, &clear, g, 3, false),
            Some(ClipTarget::Clear)
        );
        assert_eq!(
            clip_hit(search_rect(&clear).center(), &chips, &clear, g, 3, false),
            Some(ClipTarget::Search)
        );
        assert_eq!(
            clip_hit(card_rect(1).center(), &chips, &clear, g, 3, false),
            Some(ClipTarget::Card(1))
        );
        assert_eq!(
            clip_hit(card_rect(2).center(), &chips, &clear, g, 2, false),
            None,
            "empty slot"
        );
        let n = next_rect(CLIP_H, CARD_Y).center();
        assert_eq!(
            clip_hit(n, &chips, &clear, g, 3, true),
            Some(ClipTarget::Next)
        );
        assert_ne!(
            clip_hit(n, &chips, &clear, g, 3, false),
            Some(ClipTarget::Next)
        );
        // Chips never run into the toggle (left of the search button).
        assert!(chips[4].x + chips[4].w < toggle_rect(&clear).x);
        assert_eq!(
            clip_hit(toggle_rect(&clear).center(), &chips, &clear, g, 3, false),
            Some(ClipTarget::Layout)
        );
        // List rows: one per entry, the chevron keeps its own column when paged.
        let l = ClipLayout::List;
        assert_eq!(
            clip_hit(item_rect(l, 2, false).center(), &chips, &clear, l, 3, false),
            Some(ClipTarget::Card(2))
        );
        let row = item_rect(l, 1, true);
        assert!(row.x + row.w < next_rect(CLIP_H, CARD_Y).x);
        assert_eq!(
            clip_hit(n, &chips, &clear, l, 3, true),
            Some(ClipTarget::Next)
        );
        assert_eq!(ClipLayout::from_list(true), l);
    }

    #[test]
    fn shelf_and_reminder_targets() {
        assert_eq!(
            shelf_hit(shelf_tile(7).center(), 10, false),
            Some(ShelfTarget::Item(7))
        );
        assert_eq!(shelf_hit(shelf_tile(7).center(), 5, false), None);
        let last = shelf_tile(9);
        assert!(last.x + last.w <= CARD_W - PAD + 0.5);
        assert_eq!(
            remind_hit(remind_field().center(), 0),
            Some(RemindTarget::Field)
        );
        assert_eq!(
            remind_hit(done_rect(1).center(), 2),
            Some(RemindTarget::Done(1))
        );
        assert_eq!(remind_hit(done_rect(2).center(), 2), None);
    }

    #[test]
    fn a_drag_finds_its_zone_anywhere_on_the_card() {
        for z in ZONES {
            assert_eq!(zone_at(zone_rect(z).center()), z);
        }
        let (a, b) = (zone_rect(DropZone::Shelf), zone_rect(DropZone::Phone));
        assert!(a.x + a.w < b.x && b.x + b.w <= CARD_W - PAD + 0.01);
        assert_eq!(zone_at((-20.0, 0.0)), DropZone::Shelf);
        assert_eq!(zone_at((CARD_W + 20.0, 300.0)), DropZone::Phone);
    }

    #[test]
    fn alert_buttons_map_to_actions() {
        let w = alert_width(ALERT_TEXT_MAX);
        assert!((alert_buttons(w)[0].x - (42.0 + ALERT_TEXT_MAX + ALERT_TEXT_GAP)).abs() < 1.0);
        let b = alert_buttons(300.0);
        assert!(b[3].x + b[3].w <= 300.0 - 10.0 + 0.01);
        assert_eq!(
            alert_hit(b[0].center(), 300.0),
            Some(AlertAction::Snooze(5))
        );
        assert_eq!(
            alert_hit(b[2].center(), 300.0),
            Some(AlertAction::Snooze(60))
        );
        assert_eq!(alert_hit(b[3].center(), 300.0), Some(AlertAction::Done));
        assert_eq!(alert_hit((40.0, 22.0), 300.0), None);
    }
}
