//! Deck view (UI_SPEC §3 tab 10 "Deck / phone", Phase 8): the QR code of the page address on a
//! white square at the left, six tiles in the Controls tile grammar at the right (Deck on/off,
//! address, phone, files received, shelf sharing, upload folder) and a hint line. When the
//! Deck cannot start on this network (Public, or none), the tiles give way to a notice: a title,
//! one line, and two buttons, "Network settings" and "Try again" (Phase 9.1). The QR
//! modules are one composition path (rectangles per dark run), like the glyph outlines: no
//! bitmap, no device. Layout and hit-testing are pure.

use windows::core::Result;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionEllipseGeometry, CompositionPathGeometry,
    CompositionRoundedRectangleGeometry, CompositionSpriteShape, Compositor, ContainerVisual,
    ShapeVisual,
};
use windows_numerics::{Matrix3x2, Vector2};

use super::button;
use super::card::{Rect, CARD_W, PAD, TILE_GAP, TILE_RADIUS, VIEW_TOP};
use super::compositor::{color, RoleBrushes};
use super::content::TextItem;
use super::controls_view::{paint_tile, ActiveBrushes};
use super::text::{styles, TextShaper};
use super::theme::Rgba;
use crate::modules::deck::qr::Qr;

/// Card height of the Deck view.
pub const DECK_H: f32 = 212.0;
const QR_SIZE: f32 = 132.0;
const QR_X: f32 = PAD;
const QR_Y: f32 = VIEW_TOP;
/// Light modules around the symbol (ISO 18004 asks for four).
const QUIET: f32 = 4.0;
const COLS: usize = 2;
const ROWS: usize = 3;
const TILES_X: f32 = QR_X + QR_SIZE + TILE_GAP;
const CELL_W: f32 = (CARD_W - PAD - TILES_X - (COLS - 1) as f32 * TILE_GAP) / COLS as f32;
const CELL_GAP: f32 = 6.0;
const CELL_H: f32 = (QR_SIZE - (ROWS - 1) as f32 * CELL_GAP) / ROWS as f32;
const CIRCLE: f32 = 26.0;
const HINT_CY: f32 = QR_Y + QR_SIZE + 22.0;

const _: () = assert!(HINT_CY + 10.0 <= DECK_H - 4.0);
const _: () = assert!(CELL_H >= 40.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeckTile {
    Power,
    Address,
    Phone,
    Files,
    Share,
    Folder,
    /// The notice's buttons.
    NetworkSettings,
    TryAgain,
}

pub const TILES: [DeckTile; 6] = [
    DeckTile::Power,
    DeckTile::Address,
    DeckTile::Phone,
    DeckTile::Files,
    DeckTile::Share,
    DeckTile::Folder,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeckTarget(pub DeckTile);

pub fn tile_rect(i: usize) -> Rect {
    let (row, col) = (i / COLS, i % COLS);
    Rect {
        x: TILES_X + col as f32 * (CELL_W + TILE_GAP),
        y: QR_Y + row as f32 * (CELL_H + CELL_GAP),
        w: CELL_W,
        h: CELL_H,
    }
}

const NOTICE_X: f32 = TILES_X + 4.0;
const NOTICE_W: f32 = CARD_W - PAD - NOTICE_X;
const BUTTON_H: f32 = button::MEDIUM;
const BUTTON_Y: f32 = QR_Y + QR_SIZE - BUTTON_H - 6.0;

/// The notice's two buttons: "Network settings", then "Try again". Pure.
pub fn notice_button(i: usize) -> Rect {
    let w = (NOTICE_W - TILE_GAP) * 0.5;
    Rect {
        x: NOTICE_X + i as f32 * (w + TILE_GAP),
        y: BUTTON_Y,
        w,
        h: BUTTON_H,
    }
}

/// The tile (or, while the notice shows, the button) under a card-local point. Pure.
pub fn deck_hit(p: (f32, f32), notice: bool) -> Option<DeckTarget> {
    if notice {
        return [DeckTile::NetworkSettings, DeckTile::TryAgain]
            .into_iter()
            .enumerate()
            .find(|(i, _)| notice_button(*i).contains(p))
            .map(|(_, t)| DeckTarget(t));
    }
    TILES
        .iter()
        .enumerate()
        .find(|(i, _)| tile_rect(*i).contains(p))
        .map(|(_, t)| DeckTarget(*t))
}

/// The notice that replaces the tiles: a title and one line.
pub struct DeckNotice {
    pub title: &'static str,
    pub line: &'static str,
}

/// One tile's content.
pub struct DeckTileState {
    pub on: bool,
    pub glyph: char,
    pub name: &'static str,
    pub state: String,
}

/// Module rectangles of `qr` inside a white square `side_px` physical pixels wide, quiet zone
/// included: whole-pixel modules, centred, so adjacent runs leave no anti-aliased seams. Pure.
pub fn qr_rects(qr: &Qr, side_px: f32) -> Vec<(f32, f32, f32, f32)> {
    let cells = qr.size as f32 + 2.0 * QUIET;
    let m = (side_px / cells).floor().max(1.0);
    let off = ((side_px - m * cells) * 0.5).floor() + QUIET * m;
    qr.runs()
        .into_iter()
        .map(|(x, y, w)| (off + x as f32 * m, off + y as f32 * m, w as f32 * m, m))
        .collect()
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

pub struct DeckView {
    visual: ShapeVisual,
    panel: CompositionRoundedRectangleGeometry,
    panel_shape: CompositionSpriteShape,
    /// The QR modules, in their own visual so the path can be swapped.
    code: ShapeVisual,
    code_geom: CompositionPathGeometry,
    code_shape: CompositionSpriteShape,
    off_icon: TextItem,
    tiles: Vec<Tile>,
    hint: TextItem,
    notice_title: TextItem,
    notice_line: TextItem,
    buttons: [CompositionRoundedRectangleGeometry; 2],
    button_glyphs: [TextItem; 2],
    button_texts: [TextItem; 2],
    notice: bool,
    tile_brush: CompositionColorBrush,
    text: CompositionColorBrush,
    secondary: CompositionColorBrush,
    active: ActiveBrushes,
    white: CompositionColorBrush,
    has_code: bool,
    scale: f32,
}

impl DeckView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let visual = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&visual)?;
        let brush = |rgba: Rgba| -> Result<CompositionColorBrush> {
            let b = c.CreateColorBrush()?;
            b.SetColor(color(rgba))?;
            Ok(b)
        };
        let white = brush(Rgba::hex(0xFFFFFF, 1.0))?;
        let ink = brush(Rgba::hex(0x101014, 1.0))?;
        let panel = c.CreateRoundedRectangleGeometry()?;
        let panel_shape = c.CreateSpriteShapeWithGeometry(&panel)?;
        panel_shape.SetFillBrush(&roles.tile)?;
        visual.Shapes()?.Append(&panel_shape)?;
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
        // The notice's buttons: "Network settings" in the tile colour, "Try again" white.
        let round = |fill: &CompositionColorBrush| -> Result<CompositionRoundedRectangleGeometry> {
            let g = c.CreateRoundedRectangleGeometry()?;
            let sh = c.CreateSpriteShapeWithGeometry(&g)?;
            sh.SetFillBrush(fill)?;
            visual.Shapes()?.Append(&sh)?;
            Ok(g)
        };
        let buttons = [round(&roles.button)?, round(&white)?];
        let button_glyphs = [
            TextItem::new(c, view, &roles.text, styles::SMALL_ICON)?,
            TextItem::new(c, view, &ink, styles::SMALL_ICON)?,
        ];
        let button_texts = [
            TextItem::new(c, view, &roles.text, styles::SECONDARY)?,
            TextItem::new(c, view, &ink, styles::SECONDARY)?,
        ];
        let code = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&code)?;
        let code_geom = c.CreatePathGeometry()?;
        let code_shape = c.CreateSpriteShapeWithGeometry(&code_geom)?;
        code_shape.SetFillBrush(&ink)?;
        code.Shapes()?.Append(&code_shape)?;
        Ok(Self {
            visual,
            panel,
            panel_shape,
            code,
            code_geom,
            code_shape,
            off_icon: TextItem::new(c, view, &roles.text_secondary, styles::ICON)?,
            tiles,
            hint: TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?,
            notice_title: TextItem::new(c, view, &roles.text, styles::TITLE)?,
            notice_line: TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?,
            buttons,
            button_glyphs,
            button_texts,
            notice: false,
            tile_brush: roles.tile.clone(),
            text: roles.text.clone(),
            secondary: roles.text_secondary.clone(),
            active: ActiveBrushes::new(c)?,
            white,
            has_code: false,
            scale: 1.0,
        })
    }

    /// Static layout at `scale` (startup, DPI change).
    pub fn rebuild(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        self.visual
            .SetSize(v2((CARD_W * s).round(), (DECK_H * s).round()))?;
        self.panel.SetOffset(v2(QR_X * s, QR_Y * s))?;
        self.panel.SetSize(v2(QR_SIZE * s, QR_SIZE * s))?;
        self.panel.SetCornerRadius(v2(10.0 * s, 10.0 * s))?;
        self.code.SetOffset(windows_numerics::Vector3 {
            X: (QR_X * s).round(),
            Y: (QR_Y * s).round(),
            Z: 0.0,
        })?;
        self.code.SetSize(v2(QR_SIZE * s, QR_SIZE * s))?;
        // The path is built in physical pixels (`qr_rects`).
        self.code_shape.SetTransformMatrix(Matrix3x2 {
            M11: 1.0,
            M12: 0.0,
            M21: 0.0,
            M22: 1.0,
            M31: 0.0,
            M32: 0.0,
        })?;
        self.has_code = false;
        self.off_icon.rescale(s)?;
        self.off_icon
            .center(QR_X + QR_SIZE * 0.5, QR_Y + QR_SIZE * 0.5, s)?;
        let max = CELL_W - 8.0 - CIRCLE - 8.0 - 6.0;
        let shown = if self.notice { 0.0 } else { 1.0 };
        for (i, t) in self.tiles.iter_mut().enumerate() {
            let r = tile_rect(i);
            t.geom.SetOffset(v2(r.x * s, r.y * s))?;
            t.geom.SetSize(v2(r.w * s * shown, r.h * s * shown))?;
            t.geom
                .SetCornerRadius(v2(TILE_RADIUS * s, TILE_RADIUS * s))?;
            let (cx, cy) = (r.x + 8.0 + CIRCLE * 0.5, r.y + r.h * 0.5);
            t.circle.SetCenter(v2(cx * s, cy * s))?;
            t.circle
                .SetRadius(v2(CIRCLE * 0.5 * s * shown, CIRCLE * 0.5 * s * shown))?;
            t.name.set_max_width(max);
            t.state.set_max_width(max);
            t.icon.rescale(s)?;
            t.icon.center(cx, cy, s)?;
            let tx = r.x + 8.0 + CIRCLE + 8.0;
            t.name.rescale(s)?;
            t.name.place(tx, r.y + r.h * 0.5 - 18.0, s)?;
            t.state.rescale(s)?;
            t.state.place(tx, r.y + r.h * 0.5 + 0.0, s)?;
        }
        self.notice_title.set_max_width(NOTICE_W);
        self.notice_line.set_max_width(NOTICE_W);
        self.notice_title.rescale(s)?;
        self.notice_title.place(NOTICE_X, QR_Y + 18.0, s)?;
        self.notice_line.rescale(s)?;
        self.notice_line.place(NOTICE_X, QR_Y + 44.0, s)?;
        let open = if self.notice { 1.0 } else { 0.0 };
        for (i, g) in self.buttons.iter().enumerate() {
            let r = notice_button(i);
            g.SetOffset(v2(r.x * s, r.y * s))?;
            g.SetSize(v2(r.w * s * open, r.h * s * open))?;
            g.SetCornerRadius(v2(r.h * 0.5 * s, r.h * 0.5 * s))?;
            // Glyph and label centred together in the pill.
            let (glyph, text) = (&self.button_glyphs[i], &self.button_texts[i]);
            glyph.rescale(s)?;
            text.rescale(s)?;
            let (gw, tw) = (glyph.width(), text.width());
            let x0 = r.x + (r.w - gw - 6.0 - tw) * 0.5;
            let cy = r.y + r.h * 0.5;
            glyph.center(x0 + gw * 0.5, cy, s)?;
            text.center(x0 + gw + 6.0 + tw * 0.5, cy, s)?;
        }
        self.hint.set_max_width(CARD_W - 2.0 * PAD);
        self.hint.rescale(s)?;
        self.hint.center(CARD_W * 0.5, HINT_CY, s)
    }

    /// The QR code (None while the Deck is off), the tiles and the hint. Not from the tick.
    pub fn set(
        &mut self,
        shaper: &TextShaper,
        qr: Option<&Qr>,
        tiles: &[DeckTileState; 6],
        hint: &str,
        notice: Option<&DeckNotice>,
    ) -> Result<()> {
        let s = self.scale;
        let was_notice = self.notice;
        self.notice = notice.is_some();
        let (title, line) = notice.map_or(("", ""), |n| (n.title, n.line));
        self.notice_title.set(shaper, title, s)?;
        self.notice_line.set(shaper, line, s)?;
        let labels: [(&str, &str); 2] = if self.notice {
            [("\u{E968}", "Network settings"), ("\u{E72C}", "Try again")]
        } else {
            [("", ""), ("", "")]
        };
        for (i, (g, t)) in labels.iter().enumerate() {
            self.button_glyphs[i].set(shaper, g, s)?;
            self.button_texts[i].set(shaper, t, s)?;
        }
        match qr {
            Some(q) => {
                if !self.has_code {
                    self.code_geom
                        .SetPath(&shaper.rects(&qr_rects(q, (QR_SIZE * s).round()))?)?;
                    self.has_code = true;
                }
                self.panel_shape.SetFillBrush(&self.white)?;
                self.code.SetOpacity(1.0)?;
                self.off_icon.set(shaper, "", s)?;
            }
            None => {
                self.has_code = false;
                self.panel_shape.SetFillBrush(&self.tile_brush)?;
                self.code.SetOpacity(0.0)?;
                // A phone glyph where the code will be.
                self.off_icon.set(shaper, "\u{E8EA}", s)?;
                self.off_icon
                    .center(QR_X + QR_SIZE * 0.5, QR_Y + QR_SIZE * 0.5, s)?;
            }
        }
        for (i, (t, ts)) in self.tiles.iter_mut().zip(tiles).enumerate() {
            paint_tile(
                ts.on.then_some(&self.active),
                (&self.tile_brush, &self.text, &self.secondary),
                (&t.shape, &t.circle_shape),
                [&t.icon, &t.name, &t.state],
            )?;
            let blank = self.notice;
            let glyph = if blank {
                String::new()
            } else {
                ts.glyph.to_string()
            };
            t.icon.set(shaper, &glyph, s)?;
            t.name.set(shaper, if blank { "" } else { ts.name }, s)?;
            t.state.set(shaper, if blank { "" } else { &ts.state }, s)?;
            let r = tile_rect(i);
            t.icon
                .center(r.x + 8.0 + CIRCLE * 0.5, r.y + r.h * 0.5, s)?;
        }
        self.hint.set(shaper, hint, s)?;
        if self.notice != was_notice {
            // Tiles and buttons swap: their geometry follows (static layout, not the tick).
            let code = self.has_code;
            self.rebuild(s)?;
            self.has_code = code;
        }
        self.hint.center(CARD_W * 0.5, HINT_CY, s)
    }

    /// The QR code changes with every start (new port and token).
    pub fn forget_code(&mut self) {
        self.has_code = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fit_beside_the_code_and_hit() {
        let last = tile_rect(5);
        assert!((last.x + last.w - (CARD_W - PAD)).abs() < 1e-3);
        assert!((last.y + last.h - (QR_Y + QR_SIZE)).abs() < 1e-3);
        for (i, t) in TILES.iter().enumerate() {
            assert_eq!(deck_hit(tile_rect(i).center(), false), Some(DeckTarget(*t)));
        }
        assert_eq!(
            deck_hit((QR_X + 10.0, QR_Y + 10.0), false),
            None,
            "the code is not a button"
        );
        // The notice's buttons replace the tiles and fit beside the panel.
        assert_eq!(
            deck_hit(notice_button(0).center(), true),
            Some(DeckTarget(DeckTile::NetworkSettings))
        );
        assert_eq!(
            deck_hit(notice_button(1).center(), true),
            Some(DeckTarget(DeckTile::TryAgain))
        );
        assert_eq!(deck_hit(tile_rect(0).center(), true), None);
        let b = notice_button(1);
        assert!(b.x + b.w <= CARD_W - PAD + 1e-3 && b.y + b.h <= QR_Y + QR_SIZE);
    }

    #[test]
    fn code_modules_stay_inside_the_quiet_zone() {
        let q = crate::modules::deck::qr::encode(
            b"http://127.0.0.1:50123/00112233445566778899aabbccddeeff/",
        )
        .unwrap();
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            let side = (QR_SIZE * scale).round();
            let m = (side / (q.size as f32 + 2.0 * QUIET)).floor();
            assert!(m >= 2.0, "module {m} px at {scale}");
            for (x, y, w, h) in qr_rects(&q, side) {
                assert_eq!((x.fract(), y.fract(), w.fract(), h), (0.0, 0.0, 0.0, m));
                assert!(x >= QUIET * m && y >= QUIET * m);
                assert!(x + w <= side - QUIET * m && y + h <= side - QUIET * m);
            }
        }
    }
}
