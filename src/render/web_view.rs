//! Web view (UI_SPEC §4 "Web") and the drawer header in the pill (Phase 7). The Web tab is a
//! grid of pinned-site tiles, 3 per row (124 x 44: a 28 DIP monogram tile, name, host, the
//! tile tinted with the site colour at 22 %), the dashed "Add a site" cell, and a hint line
//! that turns into the URL field while a site is being added. Layout and hit-testing are pure;
//! visuals are built once and texts change only when the sites do.

use windows::core::Result;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionRoundedRectangleGeometry, Compositor, ContainerVisual,
    ShapeVisual,
};
use windows_numerics::Vector2;

use super::card::{Rect, CARD_W, PAD, TILE_GAP, TILE_RADIUS, VIEW_TOP};
use super::compositor::{color, RoleBrushes};
use super::content::TextItem;
use super::island::Frame;
use super::text::{styles, Style, TextShaper};
use super::theme::Rgba;
use crate::modules::webdrawer::MAX_SITES;

/// Card height of the Web view (UI_SPEC §4).
pub const WEB_H: f32 = 208.0;
/// The drawer header (island shape) and the drawer window are this wide.
pub const DRAWER_W: f32 = 440.0;
/// Height of the island while a drawer is open (its header).
pub const HEADER_H: f32 = 40.0;
/// Drawer window height (clamped to the work area) and its gap below the header.
pub const DRAWER_H: f32 = 600.0;
pub const DRAWER_GAP: f32 = 8.0;

const COLS: usize = 3;
const CELL_W: f32 = (CARD_W - 2.0 * PAD - (COLS - 1) as f32 * TILE_GAP) / COLS as f32;
const CELL_H: f32 = 44.0;
const GRID_X: f32 = PAD;
const GRID_Y: f32 = VIEW_TOP;
const ICON: f32 = 28.0;
const ICON_RADIUS: f32 = 8.0;
const ICON_INSET: f32 = 8.0;
const TEXT_X: f32 = ICON_INSET + ICON + 8.0;
/// The URL field (shown in place of the hint while adding).
pub const FIELD: Rect = Rect {
    x: PAD,
    y: GRID_Y + 2.0 * CELL_H + TILE_GAP + 14.0,
    w: CARD_W - 2.0 * PAD,
    h: super::button::MEDIUM,
};
const HINT_CY: f32 = FIELD.y + FIELD.h * 0.5;
/// The tint of a site tile (UI_SPEC §4: 22 %).
const TILE_TINT: f32 = 0.22;
const MONOGRAM: Style = Style {
    face: super::text::Face::Text,
    size: 14.0,
    semibold: true,
    tabular: false,
};

const _: () = {
    assert!(FIELD.y + FIELD.h <= WEB_H - PAD + 1e-3);
    // The header must fit the surface window with its notch ears.
    assert!(DRAWER_W + 2.0 * super::shape::EAR_DIP <= crate::platform::monitor::WINDOW_W_DIP);
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebTarget {
    Site(usize),
    Add,
    Field,
}

/// Cell `i` of the grid, row-major. Pure.
pub fn cell_rect(i: usize) -> Rect {
    let (row, col) = (i / COLS, i % COLS);
    Rect {
        x: GRID_X + col as f32 * (CELL_W + TILE_GAP),
        y: GRID_Y + row as f32 * (CELL_H + TILE_GAP),
        w: CELL_W,
        h: CELL_H,
    }
}

/// What a card-local point hits with `sites` pinned: a site, the add cell (only while the grid
/// has room) or the field (only while editing). Pure.
pub fn web_hit(p: (f32, f32), sites: usize, editing: bool) -> Option<WebTarget> {
    let n = sites.min(MAX_SITES);
    for i in 0..n {
        if cell_rect(i).contains(p) {
            return Some(WebTarget::Site(i));
        }
    }
    if n < MAX_SITES && cell_rect(n).contains(p) {
        return Some(WebTarget::Add);
    }
    if editing && FIELD.contains(p) {
        return Some(WebTarget::Field);
    }
    None
}

/// One pinned site as the grid shows it.
pub struct SiteTile<'a> {
    pub letter: char,
    pub name: &'a str,
    pub host: &'a str,
    pub rgb: (u8, u8, u8),
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

struct Cell {
    fill_geom: CompositionRoundedRectangleGeometry,
    fill: CompositionColorBrush,
    icon_geom: CompositionRoundedRectangleGeometry,
    icon: CompositionColorBrush,
    letter: TextItem,
    name: TextItem,
    host: TextItem,
}

pub struct WebView {
    shapes: ShapeVisual,
    cells: Vec<Cell>,
    add_geom: CompositionRoundedRectangleGeometry,
    plus: TextItem,
    add_label: TextItem,
    field_geom: CompositionRoundedRectangleGeometry,
    field_text: TextItem,
    hint: TextItem,
    count: usize,
    editing: bool,
    scale: f32,
}

impl WebView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let shapes = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&shapes)?;
        let mut cells = Vec::with_capacity(MAX_SITES);
        for _ in 0..MAX_SITES {
            let fill_geom = c.CreateRoundedRectangleGeometry()?;
            let fill = c.CreateColorBrush()?;
            let s = c.CreateSpriteShapeWithGeometry(&fill_geom)?;
            s.SetFillBrush(&fill)?;
            shapes.Shapes()?.Append(&s)?;
            let icon_geom = c.CreateRoundedRectangleGeometry()?;
            let icon = c.CreateColorBrush()?;
            let s = c.CreateSpriteShapeWithGeometry(&icon_geom)?;
            s.SetFillBrush(&icon)?;
            shapes.Shapes()?.Append(&s)?;
            cells.push(Cell {
                fill_geom,
                fill,
                icon_geom,
                icon,
                letter: TextItem::new(c, view, &roles.text, MONOGRAM)?,
                name: TextItem::new(c, view, &roles.text, styles::TITLE)?,
                host: TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?,
            });
        }
        let add_geom = c.CreateRoundedRectangleGeometry()?;
        let add_shape = c.CreateSpriteShapeWithGeometry(&add_geom)?;
        add_shape.SetFillBrush(&roles.tile)?;
        shapes.Shapes()?.Append(&add_shape)?;
        let field_geom = c.CreateRoundedRectangleGeometry()?;
        let s = c.CreateSpriteShapeWithGeometry(&field_geom)?;
        s.SetFillBrush(&roles.tile)?;
        shapes.Shapes()?.Append(&s)?;
        Ok(Self {
            shapes,
            cells,
            add_geom,
            plus: TextItem::new(c, view, &roles.text, styles::ICON)?,
            add_label: TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?,
            field_geom,
            field_text: TextItem::new(c, view, &roles.text, styles::BODY)?,
            hint: TextItem::new(c, view, &roles.text_secondary, styles::SECONDARY)?,
            count: 0,
            editing: false,
            scale: 1.0,
        })
    }

    /// Static layout at `scale` (startup, DPI change).
    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.scale = scale;
        self.shapes
            .SetSize(v2((CARD_W * scale).round(), (WEB_H * scale).round()))?;
        self.plus.set(shaper, "\u{E710}", scale)?;
        self.add_label.set(shaper, "Add a site", scale)?;
        for c in &mut self.cells {
            c.name.set_max_width(CELL_W - TEXT_X - 8.0);
            c.host.set_max_width(CELL_W - TEXT_X - 8.0);
        }
        self.field_text.set_max_width(FIELD.w - 24.0);
        self.hint.set_max_width(FIELD.w);
        self.layout()
    }

    fn rounded(
        g: &CompositionRoundedRectangleGeometry,
        r: Option<Rect>,
        radius: f32,
        s: f32,
    ) -> Result<()> {
        match r {
            Some(r) => {
                g.SetOffset(v2(r.x * s, r.y * s))?;
                g.SetSize(v2(r.w * s, r.h * s))?;
                g.SetCornerRadius(v2(radius * s, radius * s))
            }
            None => g.SetSize(v2(0.0, 0.0)),
        }
    }

    fn layout(&self) -> Result<()> {
        let s = self.scale;
        for (i, c) in self.cells.iter().enumerate() {
            let shown = i < self.count;
            let r = cell_rect(i);
            Self::rounded(&c.fill_geom, shown.then_some(r), TILE_RADIUS, s)?;
            let icon = Rect {
                x: r.x + ICON_INSET,
                y: r.y + (r.h - ICON) * 0.5,
                w: ICON,
                h: ICON,
            };
            Self::rounded(&c.icon_geom, shown.then_some(icon), ICON_RADIUS, s)?;
            for t in [&c.letter, &c.name, &c.host] {
                t.rescale(s)?;
                t.visual().SetOpacity(if shown { 1.0 } else { 0.0 })?;
            }
            let (cx, cy) = icon.center();
            c.letter.center(cx, cy, s)?;
            c.name.place(r.x + TEXT_X, r.y + 6.0, s)?;
            c.host.place(r.x + TEXT_X, r.y + 24.0, s)?;
        }
        let add = (self.count < MAX_SITES).then(|| cell_rect(self.count));
        Self::rounded(&self.add_geom, add, TILE_RADIUS, s)?;
        let o = if add.is_some() { 1.0 } else { 0.0 };
        for t in [&self.plus, &self.add_label] {
            t.rescale(s)?;
            t.visual().SetOpacity(o)?;
        }
        if let Some(r) = add {
            self.plus.center(r.x + 22.0, r.y + r.h * 0.5, s)?;
            let lh = 16.0;
            self.add_label
                .place(r.x + 40.0, r.y + (r.h - lh) * 0.5, s)?;
        }
        Self::rounded(
            &self.field_geom,
            self.editing.then_some(FIELD),
            FIELD.h * 0.5,
            s,
        )?;
        self.field_text.rescale(s)?;
        self.field_text
            .visual()
            .SetOpacity(if self.editing { 1.0 } else { 0.0 })?;
        self.field_text.place(FIELD.x + 12.0, FIELD.y + 5.0, s)?;
        self.hint.rescale(s)?;
        self.hint
            .visual()
            .SetOpacity(if self.editing { 0.0 } else { 1.0 })?;
        self.hint.center(CARD_W * 0.5, HINT_CY, s)
    }

    /// Sites, the field (Some while adding: its text with the caret) and the hint line. Not
    /// called from the tick.
    pub fn set(
        &mut self,
        shaper: &TextShaper,
        sites: &[SiteTile],
        field: Option<&str>,
        hint: &str,
    ) -> Result<()> {
        let s = self.scale;
        self.count = sites.len().min(MAX_SITES);
        for (c, t) in self.cells.iter_mut().zip(sites) {
            let (r, g, b) = t.rgb;
            let rgb = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            c.fill.SetColor(color(Rgba::hex(rgb, TILE_TINT)))?;
            c.icon.SetColor(color(Rgba::hex(rgb, 1.0)))?;
            c.letter.set(shaper, &t.letter.to_string(), s)?;
            c.name.set(shaper, t.name, s)?;
            c.host.set(shaper, t.host, s)?;
        }
        self.editing = field.is_some();
        let placeholder = "Type a site \u{00B7} Enter adds it \u{00B7} Esc cancels";
        self.field_text.set(
            shaper,
            match field {
                Some(f) if !f.is_empty() => f,
                _ => placeholder,
            },
            s,
        )?;
        self.hint.set(shaper, hint, s)?;
        self.layout()
    }
}

/// The drawer's header in the pill (the island's Drawer state): globe glyph, site name, close.
pub struct DrawerHeader {
    root: ContainerVisual,
    glyph: TextItem,
    label: TextItem,
    close: TextItem,
}

impl DrawerHeader {
    pub fn new(c: &Compositor, pill: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let root = c.CreateContainerVisual()?;
        root.SetOpacity(0.0)?;
        pill.Children()?.InsertAtTop(&root)?;
        Ok(Self {
            glyph: TextItem::new(c, &root, &roles.text, styles::ICON)?,
            label: TextItem::new(c, &root, &roles.text, styles::TITLE)?,
            close: TextItem::new(c, &root, &roles.text_secondary, styles::SMALL_ICON)?,
            root,
        })
    }

    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.glyph.set(shaper, "\u{E774}", scale)?;
        self.close.set(shaper, "\u{E711}", scale)?;
        self.label.set_max_width(DRAWER_W - 100.0);
        self.label.rescale(scale)
    }

    pub fn set_title(&mut self, shaper: &TextShaper, title: &str, scale: f32) -> Result<()> {
        self.label.set(shaper, title, scale)
    }

    /// Tick path: positions inside the current body.
    pub fn apply(&self, f: &Frame, opacity: f32) -> Result<()> {
        self.root.SetOpacity(opacity)?;
        if opacity <= 0.0 {
            return Ok(());
        }
        let s = f.scale;
        let mid = ((HEADER_H * s).min(f.h) * 0.5).round();
        self.glyph.center_px(22.0 * s, mid, s)?;
        self.label.left_px(42.0 * s, mid, s)?;
        self.close.center_px(f.w - 22.0 * s, mid, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_cells_and_hits() {
        assert_eq!(cell_rect(0).w, CELL_W);
        assert!(
            (cell_rect(2).x + CELL_W - (CARD_W - GRID_X)).abs() < 1e-3,
            "centred grid"
        );
        assert_eq!(cell_rect(3).y, cell_rect(0).y + CELL_H + TILE_GAP);
        let c = |i: usize| cell_rect(i).center();
        assert_eq!(web_hit(c(0), 2, false), Some(WebTarget::Site(0)));
        assert_eq!(web_hit(c(2), 2, false), Some(WebTarget::Add));
        assert_eq!(web_hit(c(3), 2, false), None);
        assert_eq!(web_hit(c(4), MAX_SITES, false), Some(WebTarget::Site(4)));
        assert_eq!(
            web_hit(c(5), MAX_SITES, false),
            None,
            "no add cell when full"
        );
        assert_eq!(web_hit(FIELD.center(), 1, false), None);
        assert_eq!(web_hit(FIELD.center(), 1, true), Some(WebTarget::Field));
        assert_eq!(web_hit((1.0, 1.0), 1, true), None);
    }
}
