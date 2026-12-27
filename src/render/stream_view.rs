//! Stream view (UI_SPEC §3 tab 11 "Stream / calls", Phase 7; Step 3a): a top row of two wide
//! built-in capture tiles (Screenshot, Region), then six tiles 3 x 2 in the Controls tile
//! grammar (icon circle, name, state; "on" fills the tile with the accent at 30 %, and a live
//! recording or stream uses the REC red instead) and a hint line. Layout and hit-testing are
//! pure; texts change only when the creator or mic state does.

use windows::core::Result;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionEllipseGeometry, CompositionRoundedRectangleGeometry,
    CompositionSpriteShape, Compositor, ContainerVisual, ShapeVisual,
};
use windows_numerics::Vector2;

use super::card::{Rect, CARD_W, PAD, TILE_GAP, TILE_RADIUS, VIEW_TOP};
use super::compositor::{color, RoleBrushes};
use super::content::TextItem;
use super::controls_view::{paint_tile, ActiveBrushes};
use super::text::{styles, TextShaper};
use super::theme::Rgba;

/// Card height of the Stream view.
pub const STREAM_H: f32 = 262.0;
/// The REC / LIVE red (the pill's dot and live tiles).
pub const REC_RED: Rgba = Rgba::hex(0xFF453A, 1.0);
const COLS: usize = 3;
/// Rows: the capture row plus the 3 x 2 grid.
const ROWS: usize = 3;
/// Wide tiles in the capture row.
const WIDE: usize = 2;
const CELL_W: f32 = (CARD_W - 2.0 * PAD - (COLS - 1) as f32 * TILE_GAP) / COLS as f32;
const WIDE_W: f32 = (CARD_W - 2.0 * PAD - (WIDE - 1) as f32 * TILE_GAP) / WIDE as f32;
const CELL_H: f32 = 52.0;
const TOP: f32 = VIEW_TOP;
const CIRCLE: f32 = 26.0;
const HINT_CY: f32 = TOP + ROWS as f32 * CELL_H + TILE_GAP + 26.0;

const _: () = assert!(HINT_CY + 10.0 <= STREAM_H - PAD);

/// The chat-address field, shown in place of the hint line while it is typed (the Web tab's
/// URL-field grammar).
pub const FIELD: Rect = Rect {
    x: PAD,
    y: HINT_CY - super::button::MEDIUM * 0.5,
    w: CARD_W - 2.0 * PAD,
    h: super::button::MEDIUM,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamTile {
    Screenshot,
    Region,
    Obs,
    Record,
    Live,
    Chat,
    Export,
    Call,
}

/// Row-major tile order: the capture row first.
pub const TILES: [StreamTile; 8] = [
    StreamTile::Screenshot,
    StreamTile::Region,
    StreamTile::Obs,
    StreamTile::Record,
    StreamTile::Live,
    StreamTile::Chat,
    StreamTile::Export,
    StreamTile::Call,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamTarget(pub StreamTile);

pub fn tile_rect(i: usize) -> Rect {
    if i < WIDE {
        return Rect {
            x: PAD + i as f32 * (WIDE_W + TILE_GAP),
            y: TOP,
            w: WIDE_W,
            h: CELL_H,
        };
    }
    let j = i - WIDE;
    let (row, col) = (j / COLS + 1, j % COLS);
    Rect {
        x: PAD + col as f32 * (CELL_W + TILE_GAP),
        y: TOP + row as f32 * (CELL_H + TILE_GAP),
        w: CELL_W,
        h: CELL_H,
    }
}

/// The tile under a card-local point. Pure.
pub fn stream_hit(p: (f32, f32)) -> Option<StreamTarget> {
    TILES
        .iter()
        .enumerate()
        .find(|(i, _)| tile_rect(*i).contains(p))
        .map(|(_, t)| StreamTarget(*t))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lit {
    Off,
    On,
    /// Recording or streaming right now.
    Live,
}

/// One tile's content.
pub struct TileState {
    pub lit: Lit,
    pub glyph: char,
    pub name: &'static str,
    pub state: String,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

struct Tile {
    shape: CompositionSpriteShape,
    geom: CompositionRoundedRectangleGeometry,
    circle_shape: CompositionSpriteShape,
    circle: CompositionEllipseGeometry,
    icon: TextItem,
    name: TextItem,
    state: TextItem,
}

pub struct StreamView {
    visual: ShapeVisual,
    tiles: Vec<Tile>,
    hint: TextItem,
    field_geom: CompositionRoundedRectangleGeometry,
    field_text: TextItem,
    tile_brush: CompositionColorBrush,
    text: CompositionColorBrush,
    secondary: CompositionColorBrush,
    active: ActiveBrushes,
    rec_fill: CompositionColorBrush,
    rec: CompositionColorBrush,
    scale: f32,
}

impl StreamView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let visual = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&visual)?;
        let mut tiles = Vec::with_capacity(TILES.len());
        for _ in TILES {
            let geom = c.CreateRoundedRectangleGeometry()?;
            let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
            shape.SetFillBrush(&roles.tile)?;
            visual.Shapes()?.Append(&shape)?;
            let circle = c.CreateEllipseGeometry()?;
            let circle_shape = c.CreateSpriteShapeWithGeometry(&circle)?;
            circle_shape.SetFillBrush(&roles.tile)?;
            visual.Shapes()?.Append(&circle_shape)?;
            tiles.push(Tile {
                shape,
                geom,
                circle_shape,
                circle,
                icon: TextItem::new(c, view, &roles.text, styles::ICON)?,
                name: TextItem::new(c, view, &roles.text, styles::TITLE)?,
                state: TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?,
            });
        }
        let brush = |rgba: Rgba| -> Result<CompositionColorBrush> {
            let b = c.CreateColorBrush()?;
            b.SetColor(color(rgba))?;
            Ok(b)
        };
        let field_geom = c.CreateRoundedRectangleGeometry()?;
        let field_shape = c.CreateSpriteShapeWithGeometry(&field_geom)?;
        field_shape.SetFillBrush(&roles.tile)?;
        visual.Shapes()?.Append(&field_shape)?;
        Ok(Self {
            visual,
            tiles,
            hint: TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?,
            field_geom,
            field_text: TextItem::new(c, view, &roles.text, styles::SECONDARY)?,
            tile_brush: roles.tile.clone(),
            text: roles.text.clone(),
            secondary: roles.text_secondary.clone(),
            active: ActiveBrushes::new(c)?,
            rec_fill: brush(REC_RED.with_alpha(0.3))?,
            rec: brush(REC_RED)?,
            scale: 1.0,
        })
    }

    /// Static layout at `scale` (startup, DPI change).
    pub fn rebuild(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        self.visual
            .SetSize(v2((CARD_W * s).round(), (STREAM_H * s).round()))?;
        for (i, t) in self.tiles.iter_mut().enumerate() {
            let r = tile_rect(i);
            let max = r.w - 8.0 - CIRCLE - 8.0 - TILE_RADIUS;
            t.geom.SetOffset(v2(r.x * s, r.y * s))?;
            t.geom.SetSize(v2(r.w * s, r.h * s))?;
            t.geom
                .SetCornerRadius(v2(TILE_RADIUS * s, TILE_RADIUS * s))?;
            let (cx, cy) = (r.x + 8.0 + CIRCLE * 0.5, r.y + r.h * 0.5);
            t.circle.SetCenter(v2(cx * s, cy * s))?;
            t.circle.SetRadius(v2(CIRCLE * 0.5 * s, CIRCLE * 0.5 * s))?;
            t.name.set_max_width(max);
            t.state.set_max_width(max);
            t.icon.rescale(s)?;
            t.icon.center(cx, cy, s)?;
            let tx = r.x + 8.0 + CIRCLE + 8.0;
            t.name.rescale(s)?;
            t.name.place(tx, r.y + r.h * 0.5 - 17.0, s)?;
            t.state.rescale(s)?;
            t.state.place(tx, r.y + r.h * 0.5 + 1.0, s)?;
        }
        self.hint.set_max_width(CARD_W - 2.0 * PAD);
        self.hint.rescale(s)?;
        self.hint.center(CARD_W * 0.5, HINT_CY, s)?;
        self.field_text.set_max_width(FIELD.w - 24.0);
        self.field_geom.SetOffset(v2(FIELD.x * s, FIELD.y * s))?;
        self.field_geom
            .SetCornerRadius(v2(FIELD.h * 0.5 * s, FIELD.h * 0.5 * s))?;
        self.field_text.rescale(s)?;
        self.field_text.place(FIELD.x + 12.0, FIELD.y + 5.0, s)
    }

    /// Tile texts and fills, and the hint line, or the chat field (`field`: its text with the
    /// caret, or the placeholder) in its place. Not called from the tick.
    pub fn set(
        &mut self,
        shaper: &TextShaper,
        tiles: &[TileState; 8],
        hint: &str,
        field: Option<&str>,
    ) -> Result<()> {
        let s = self.scale;
        for (i, (t, ts)) in self.tiles.iter_mut().zip(tiles).enumerate() {
            paint_tile(
                (ts.lit == Lit::On).then_some(&self.active),
                (&self.tile_brush, &self.text, &self.secondary),
                (&t.shape, &t.circle_shape),
                [&t.icon, &t.name, &t.state],
            )?;
            if ts.lit == Lit::Live {
                t.shape.SetFillBrush(&self.rec_fill)?;
                t.circle_shape.SetFillBrush(&self.rec)?;
            }
            t.icon.set(shaper, &ts.glyph.to_string(), s)?;
            t.name.set(shaper, ts.name, s)?;
            t.state.set(shaper, &ts.state, s)?;
            let r = tile_rect(i);
            t.icon
                .center(r.x + 8.0 + CIRCLE * 0.5, r.y + r.h * 0.5, s)?;
        }
        let editing = field.is_some();
        let on = if editing { 1.0 } else { 0.0 };
        self.field_geom
            .SetSize(v2(FIELD.w * s * on, FIELD.h * s * on))?;
        self.field_text.set(shaper, field.unwrap_or(""), s)?;
        self.field_text.rescale(s)?;
        self.field_text.place(FIELD.x + 12.0, FIELD.y + 5.0, s)?;
        self.hint.set(shaper, if editing { "" } else { hint }, s)?;
        self.hint.center(CARD_W * 0.5, HINT_CY, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fill_three_rows_and_hit() {
        let last = tile_rect(TILES.len() - 1);
        assert!((last.x + last.w - (CARD_W - PAD)).abs() < 1e-3);
        assert!(last.y + last.h < HINT_CY);
        let region = tile_rect(1);
        assert!((region.x + region.w - (CARD_W - PAD)).abs() < 1e-3);
        assert!(tile_rect(0).y + CELL_H + TILE_GAP - tile_rect(2).y < 1e-3);
        for (i, t) in TILES.iter().enumerate() {
            assert_eq!(stream_hit(tile_rect(i).center()), Some(StreamTarget(*t)));
        }
        // Gaps between the wide capture tiles and between grid tiles hit nothing.
        assert_eq!(stream_hit((CARD_W * 0.5, TOP + 10.0)), None);
        let grid_y = tile_rect(2).y + 10.0;
        assert_eq!(stream_hit((PAD + CELL_W + TILE_GAP * 0.5, grid_y)), None);
        assert_eq!(stream_hit((CARD_W * 0.5, HINT_CY)), None);
        assert_eq!(
            stream_hit((PAD + 4.0, TOP + 4.0)),
            Some(StreamTarget(StreamTile::Screenshot))
        );
    }
}
