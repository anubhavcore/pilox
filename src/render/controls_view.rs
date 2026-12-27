//! Controls view (UI_SPEC §4): brightness and volume sliders at the left, a 3 x 2 grid of state
//! tiles (Wi-Fi, Bluetooth, Night light, Focus, Mute, Battery), and the three-segment power-mode
//! control at the bottom. Layout and hit-testing are pure functions over card-local DIPs; the
//! visuals are built once. The tick only writes the slider fills and the segment pill position
//! (from the island springs); texts change only when the system state does.

use windows::core::Result;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionEllipseGeometry, CompositionRoundedRectangleGeometry,
    CompositionSpriteShape, Compositor, ContainerVisual, ShapeVisual, SpriteVisual,
};
use windows_numerics::{Vector2, Vector3};

use super::card::{Rect, CARD_W, PAD, TILE_GAP, TILE_RADIUS, VIEW_TOP};
use super::compositor::{color, RoleBrushes};
use super::content::{edge_thickness, tile_fill, TextItem};
use super::island::{Frame, SLIDER_BRIGHTNESS, SLIDER_VOLUME};
use super::text::{styles, TextShaper};
use super::theme::Rgba;
use crate::platform::power::{PowerMode, POWER_MODES};

/// iOS-like system blue (dark appearance) for an active tile (Phase 9.1, the owner's ask):
/// the tile filled, a white glyph on a lighter circle, white name and state. The same in every
/// theme, like the system's own quick settings.
pub const ACTIVE_BLUE: Rgba = Rgba::hex(0x0A84FF, 1.0);

/// The brushes of an active tile, shared by the tiles in the Controls grammar (Controls, Deck,
/// Stream). Created once; a theme change never touches them.
pub struct ActiveBrushes {
    pub fill: CompositionColorBrush,
    pub circle: CompositionColorBrush,
    pub text: CompositionColorBrush,
    pub secondary: CompositionColorBrush,
}

impl ActiveBrushes {
    pub fn new(c: &Compositor) -> Result<Self> {
        let brush = |rgba: Rgba| -> Result<CompositionColorBrush> {
            let b = c.CreateColorBrush()?;
            b.SetColor(color(rgba))?;
            Ok(b)
        };
        Ok(Self {
            fill: brush(ACTIVE_BLUE)?,
            circle: brush(Rgba::hex(0xFFFFFF, 0.22))?,
            text: brush(Rgba::hex(0xFFFFFF, 1.0))?,
            secondary: brush(Rgba::hex(0xFFFFFF, 0.78))?,
        })
    }
}

/// The theme's brushes for an inactive tile: (tile fill, text, secondary text).
pub type TileRoles<'a> = (
    &'a CompositionColorBrush,
    &'a CompositionColorBrush,
    &'a CompositionColorBrush,
);

/// Paints one tile active (blue) or in the theme's tile colours.
pub(super) fn paint_tile(
    active: Option<&ActiveBrushes>,
    roles: TileRoles<'_>,
    shapes: (&CompositionSpriteShape, &CompositionSpriteShape),
    texts: [&TextItem; 3],
) -> Result<()> {
    let (tile, text, secondary) = roles;
    let (shape, circle) = shapes;
    let [icon, name, state] = texts;
    match active {
        Some(a) => {
            shape.SetFillBrush(&a.fill)?;
            circle.SetFillBrush(&a.circle)?;
            icon.set_brush(&a.text)?;
            name.set_brush(&a.text)?;
            state.set_brush(&a.secondary)
        }
        None => {
            shape.SetFillBrush(tile)?;
            circle.SetFillBrush(tile)?;
            icon.set_brush(text)?;
            name.set_brush(text)?;
            state.set_brush(secondary)
        }
    }
}

const SLIDER_W: f32 = 62.0;
const SLIDER_H: f32 = 140.0;
const SLIDER_RADIUS: f32 = 16.0;
const SLIDER_TOP: f32 = VIEW_TOP;
pub const SLIDER_RECTS: [Rect; 2] = [
    // Brightness, then volume (UI_SPEC §4 order).
    Rect {
        x: PAD,
        y: SLIDER_TOP,
        w: SLIDER_W,
        h: SLIDER_H,
    },
    Rect {
        x: PAD + SLIDER_W + TILE_GAP,
        y: SLIDER_TOP,
        w: SLIDER_W,
        h: SLIDER_H,
    },
];
/// Island slider index of each on-screen slider.
pub const SLIDER_INDEX: [usize; 2] = [SLIDER_BRIGHTNESS, SLIDER_VOLUME];
const GRID_X: f32 = PAD + 2.0 * (SLIDER_W + TILE_GAP);
const GRID_COLS: usize = 2;
const GRID_ROWS: usize = 3;
const CELL_W: f32 =
    (CARD_W - PAD - GRID_X - (GRID_COLS as f32 - 1.0) * TILE_GAP) / GRID_COLS as f32;
const CELL_H: f32 = (SLIDER_H - (GRID_ROWS as f32 - 1.0) * TILE_GAP) / GRID_ROWS as f32;
const CIRCLE: f32 = 26.0;
pub const SEGMENT: Rect = Rect {
    x: PAD,
    y: SLIDER_TOP + SLIDER_H + TILE_GAP,
    w: CARD_W - 2.0 * PAD,
    h: 32.0,
};
const SEG_INSET: f32 = 3.0;
/// Card height of the Controls view. UI_SPEC §4 says 208, which cannot hold 140 DIP sliders
/// above a power control; the build uses the height the stated parts need.
pub const CONTROLS_H: f32 = SEGMENT.y + SEGMENT.h + PAD;

const _: () = {
    assert!(GRID_X + 2.0 * CELL_W + TILE_GAP <= CARD_W - PAD + 1e-3);
    assert!(CELL_H >= 40.0);
    assert!(CONTROLS_H <= 300.0);
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlTile {
    Wifi,
    Bluetooth,
    NightLight,
    Focus,
    Mute,
    Battery,
}

/// Row-major tile order.
pub const TILES: [ControlTile; 6] = [
    ControlTile::Wifi,
    ControlTile::Bluetooth,
    ControlTile::NightLight,
    ControlTile::Focus,
    ControlTile::Mute,
    ControlTile::Battery,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ControlTarget {
    /// On-screen slider 0 (brightness) or 1 (volume) at this level.
    Slider(usize, f32),
    Tile(ControlTile),
    Power(PowerMode),
}

pub fn tile_rect(i: usize) -> Rect {
    let (row, col) = (i / GRID_COLS, i % GRID_COLS);
    Rect {
        x: GRID_X + col as f32 * (CELL_W + TILE_GAP),
        y: SLIDER_TOP + row as f32 * (CELL_H + TILE_GAP),
        w: CELL_W,
        h: CELL_H,
    }
}

/// Power segment `i`, as its moving pill is drawn.
pub fn segment_rect(i: usize) -> Rect {
    Rect {
        x: SEGMENT.x + SEG_INSET + i as f32 * segment_w(),
        y: SEGMENT.y + SEG_INSET,
        w: segment_w(),
        h: SEGMENT.h - 2.0 * SEG_INSET,
    }
}

fn segment_w() -> f32 {
    (SEGMENT.w - 2.0 * SEG_INSET) / POWER_MODES.len() as f32
}

/// Slider level for a card-local y (bottom = 0, top = 1). Pure.
pub fn slider_level(r: &Rect, y: f32) -> f32 {
    let l = (r.y + r.h - y) / r.h;
    if l.is_nan() {
        0.0
    } else {
        l.clamp(0.0, 1.0)
    }
}

/// The Controls target under a card-local point. Pure.
pub fn hit_test(p: (f32, f32)) -> Option<ControlTarget> {
    for (i, r) in SLIDER_RECTS.iter().enumerate() {
        if r.contains(p) {
            return Some(ControlTarget::Slider(i, slider_level(r, p.1)));
        }
    }
    for (i, t) in TILES.iter().enumerate() {
        if tile_rect(i).contains(p) {
            return Some(ControlTarget::Tile(*t));
        }
    }
    if SEGMENT.contains(p) {
        let i = (((p.0 - SEGMENT.x - SEG_INSET) / segment_w())
            .floor()
            .max(0.0) as usize)
            .min(POWER_MODES.len() - 1);
        return Some(ControlTarget::Power(POWER_MODES[i]));
    }
    None
}

/// One tile's content.
pub struct TileState {
    /// None: not available on this PC (shown dimmed, never "on").
    pub on: Option<bool>,
    pub glyph: char,
    pub name: &'static str,
    pub state: String,
}

pub struct ControlsState {
    /// Percent labels; None hides the number ("—").
    pub brightness: Option<u8>,
    pub volume: Option<u8>,
    pub tiles: [TileState; 6],
    pub power: Option<PowerMode>,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

struct Slider {
    root: ContainerVisual,
    clip: CompositionRoundedRectangleGeometry,
    track: SpriteVisual,
    fill: SpriteVisual,
    value: TextItem,
    glyph: TextItem,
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

pub struct ControlsView {
    sliders: [Slider; 2],
    tiles_visual: ShapeVisual,
    tiles: Vec<Tile>,
    seg_track: ShapeVisual,
    seg_geom: CompositionRoundedRectangleGeometry,
    pill: ShapeVisual,
    pill_geom: CompositionRoundedRectangleGeometry,
    seg_labels: Vec<TextItem>,
    roles_tile: CompositionColorBrush,
    available: [bool; TILES.len()],
    roles_text: CompositionColorBrush,
    roles_secondary: CompositionColorBrush,
    active: ActiveBrushes,
    /// Dark text on white fills (slider glyphs, the selected segment).
    ink: CompositionColorBrush,
    selected: Option<usize>,
    scale: f32,
}

impl ControlsView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let ink = c.CreateColorBrush()?;
        ink.SetColor(color(Rgba::hex(0x101014, 0.88)))?;
        let slider = || -> Result<Slider> {
            let root = c.CreateContainerVisual()?;
            let clip = c.CreateRoundedRectangleGeometry()?;
            root.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
            view.Children()?.InsertAtTop(&root)?;
            let sprite = |b: &CompositionColorBrush| -> Result<SpriteVisual> {
                let v = c.CreateSpriteVisual()?;
                v.SetBrush(b)?;
                root.Children()?.InsertAtTop(&v)?;
                Ok(v)
            };
            let track = sprite(&roles.tile)?;
            let fill = sprite(&roles.text)?;
            let value = TextItem::new(c, &root, &roles.text, styles::TITLE)?;
            let glyph = TextItem::new(c, &root, &ink, styles::ICON)?;
            Ok(Slider {
                root,
                clip,
                track,
                fill,
                value,
                glyph,
            })
        };
        let sliders = [slider()?, slider()?];
        let tiles_visual = c.CreateShapeVisual()?;
        view.Children()?.InsertAtTop(&tiles_visual)?;
        let mut tiles = Vec::with_capacity(TILES.len());
        for _ in TILES {
            let geom = c.CreateRoundedRectangleGeometry()?;
            let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
            tile_fill(&shape, roles)?;
            tiles_visual.Shapes()?.Append(&shape)?;
            let circle = c.CreateEllipseGeometry()?;
            let circle_shape = c.CreateSpriteShapeWithGeometry(&circle)?;
            tile_fill(&circle_shape, roles)?;
            tiles_visual.Shapes()?.Append(&circle_shape)?;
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
        let seg_track = c.CreateShapeVisual()?;
        let seg_geom = c.CreateRoundedRectangleGeometry()?;
        let s = c.CreateSpriteShapeWithGeometry(&seg_geom)?;
        tile_fill(&s, roles)?;
        seg_track.Shapes()?.Append(&s)?;
        view.Children()?.InsertAtTop(&seg_track)?;
        let pill = c.CreateShapeVisual()?;
        let pill_geom = c.CreateRoundedRectangleGeometry()?;
        let ps = c.CreateSpriteShapeWithGeometry(&pill_geom)?;
        ps.SetFillBrush(&roles.text)?;
        pill.Shapes()?.Append(&ps)?;
        pill.SetOpacity(0.0)?;
        view.Children()?.InsertAtTop(&pill)?;
        let mut seg_labels = Vec::with_capacity(POWER_MODES.len());
        for _ in POWER_MODES {
            seg_labels.push(TextItem::new(c, view, &roles.text, styles::SECONDARY)?);
        }
        Ok(Self {
            sliders,
            tiles_visual,
            tiles,
            seg_track,
            seg_geom,
            pill,
            pill_geom,
            seg_labels,
            roles_tile: roles.tile.clone(),
            available: [false; TILES.len()],
            roles_text: roles.text.clone(),
            roles_secondary: roles.text_secondary.clone(),
            active: ActiveBrushes::new(c)?,
            ink,
            selected: None,
            scale: 1.0,
        })
    }

    /// Static layout at `scale` (startup and DPI change).
    pub fn rebuild(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        let px = |v: f32| (v * s).round();
        for (sl, r) in self.sliders.iter().zip(SLIDER_RECTS) {
            sl.root.SetOffset(v3(px(r.x), px(r.y)))?;
            sl.root.SetSize(v2(px(r.w), px(r.h)))?;
            sl.clip.SetSize(v2(px(r.w), px(r.h)))?;
            sl.clip
                .SetCornerRadius(v2(SLIDER_RADIUS * s, SLIDER_RADIUS * s))?;
            sl.track.SetSize(v2(px(r.w), px(r.h)))?;
            sl.value.rescale(s)?;
            sl.value.center(r.w * 0.5, 16.0, s)?;
            sl.glyph.rescale(s)?;
            sl.glyph.center(r.w * 0.5, r.h - 18.0, s)?;
        }
        self.tiles_visual.SetSize(v2(px(CARD_W), px(CONTROLS_H)))?;
        edge_thickness(&self.tiles_visual, s)?;
        for (i, t) in self.tiles.iter().enumerate() {
            let r = tile_rect(i);
            t.geom.SetOffset(v2(r.x * s, r.y * s))?;
            t.geom.SetSize(v2(r.w * s, r.h * s))?;
            t.geom
                .SetCornerRadius(v2(TILE_RADIUS * s, TILE_RADIUS * s))?;
            let (cx, cy) = (r.x + 8.0 + CIRCLE * 0.5, r.y + r.h * 0.5);
            t.circle.SetCenter(v2(cx * s, cy * s))?;
            t.circle.SetRadius(v2(CIRCLE * 0.5 * s, CIRCLE * 0.5 * s))?;
            t.icon.rescale(s)?;
            t.icon.center(cx, cy, s)?;
            let tx = r.x + 8.0 + CIRCLE + 8.0;
            for (item, y) in [
                (&t.name, r.y + r.h * 0.5 - 17.0),
                (&t.state, r.y + r.h * 0.5 + 1.0),
            ] {
                item.rescale(s)?;
                item.place(tx, y, s)?;
            }
        }
        self.seg_track.SetSize(v2(px(CARD_W), px(CONTROLS_H)))?;
        edge_thickness(&self.seg_track, s)?;
        self.seg_geom.SetOffset(v2(SEGMENT.x * s, SEGMENT.y * s))?;
        self.seg_geom.SetSize(v2(SEGMENT.w * s, SEGMENT.h * s))?;
        let r = SEGMENT.h * 0.5 * s;
        self.seg_geom.SetCornerRadius(v2(r, r))?;
        let (pw, ph) = (segment_w(), SEGMENT.h - 2.0 * SEG_INSET);
        self.pill.SetSize(v2(px(pw), px(ph)))?;
        self.pill_geom.SetSize(v2(pw * s, ph * s))?;
        self.pill_geom
            .SetCornerRadius(v2(ph * 0.5 * s, ph * 0.5 * s))?;
        for (i, l) in self.seg_labels.iter().enumerate() {
            l.rescale(s)?;
            l.center(
                SEGMENT.x + SEG_INSET + (i as f32 + 0.5) * pw,
                SEGMENT.y + SEGMENT.h * 0.5,
                s,
            )?;
        }
        Ok(())
    }

    /// Text clipping and the segment labels, then the layout at `scale` (startup, DPI change).
    pub fn init_text(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        let s = scale;
        self.scale = s;
        for t in &mut self.tiles {
            let r = tile_rect(0);
            // The same inset on both sides; a longer text ends in an ellipsis.
            let max = r.w - 8.0 - CIRCLE - 8.0 - 8.0;
            t.name.set_max_width(max);
            t.state.set_max_width(max);
        }
        for (l, m) in self.seg_labels.iter_mut().zip(POWER_MODES) {
            l.set(shaper, m.label(), s)?;
        }
        self.rebuild(s)
    }

    /// Texts and tile fills for the current system state. Not called from the tick.
    /// Tile `i` exists on this PC (it answers the pointer).
    pub fn available(&self, i: usize) -> bool {
        self.available.get(i).copied().unwrap_or(false)
    }

    pub fn set_state(&mut self, shaper: &TextShaper, st: &ControlsState) -> Result<()> {
        let s = self.scale;
        for (a, t) in self.available.iter_mut().zip(&st.tiles) {
            *a = t.on.is_some();
        }
        for (i, (sl, value)) in self
            .sliders
            .iter_mut()
            .zip([st.brightness, st.volume])
            .enumerate()
        {
            let text = value.map_or_else(|| "—".to_owned(), |v| v.to_string());
            sl.value.set(shaper, &text, s)?;
            sl.value.center(SLIDER_RECTS[i].w * 0.5, 16.0, s)?;
            let glyph = if i == 0 { '\u{E706}' } else { '\u{E767}' };
            sl.glyph.set(shaper, &glyph.to_string(), s)?;
            sl.glyph
                .center(SLIDER_RECTS[i].w * 0.5, SLIDER_RECTS[i].h - 18.0, s)?;
            sl.root
                .SetOpacity(if value.is_some() { 1.0 } else { 0.45 })?;
        }
        for (i, (t, ts)) in self.tiles.iter_mut().zip(&st.tiles).enumerate() {
            let on = ts.on == Some(true);
            paint_tile(
                on.then_some(&self.active),
                (&self.roles_tile, &self.roles_text, &self.roles_secondary),
                (&t.shape, &t.circle_shape),
                [&t.icon, &t.name, &t.state],
            )?;
            t.icon.set(shaper, &ts.glyph.to_string(), s)?;
            t.name.set(shaper, ts.name, s)?;
            t.state.set(shaper, &ts.state, s)?;
            let r = tile_rect(i);
            let (cx, cy) = (r.x + 8.0 + CIRCLE * 0.5, r.y + r.h * 0.5);
            t.icon.center(cx, cy, s)?;
            let o = if ts.on.is_some() { 1.0 } else { 0.5 };
            for item in [&t.icon, &t.name, &t.state] {
                item.visual().SetOpacity(o)?;
            }
        }
        let sel = st.power.map(PowerMode::index);
        if sel != self.selected {
            self.selected = sel;
            for (i, l) in self.seg_labels.iter().enumerate() {
                l.set_brush(if Some(i) == sel {
                    &self.ink
                } else {
                    &self.roles_text
                })?;
            }
            self.pill
                .SetOpacity(if sel.is_some() { 1.0 } else { 0.0 })?;
        }
        Ok(())
    }

    /// Tick path: slider fills and the segment pill, from the island springs.
    pub fn apply(&self, f: &Frame) -> Result<()> {
        let s = f.scale;
        for (sl, (r, idx)) in self
            .sliders
            .iter()
            .zip(SLIDER_RECTS.iter().zip(SLIDER_INDEX))
        {
            let h = (r.h * f.sliders[idx] * s).round();
            let w = (r.w * s).round();
            sl.fill.SetSize(v2(w, h))?;
            sl.fill.SetOffset(v3(0.0, (r.h * s).round() - h))?;
        }
        let x = SEGMENT.x + SEG_INSET + f.segment * segment_w();
        self.pill
            .SetOffset(v3((x * s).round(), ((SEGMENT.y + SEG_INSET) * s).round()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliders_map_y_to_levels() {
        let r = SLIDER_RECTS[1];
        assert_eq!(
            hit_test((r.x + 5.0, r.y + r.h)),
            None,
            "bottom edge is outside"
        );
        assert_eq!(
            hit_test((r.x + 5.0, r.y + r.h * 0.25)),
            Some(ControlTarget::Slider(1, 0.75))
        );
        assert_eq!(slider_level(&r, r.y - 50.0), 1.0);
        assert_eq!(slider_level(&r, f32::NAN), 0.0);
    }

    #[test]
    fn tiles_and_segments_are_found_where_drawn() {
        for (i, t) in TILES.iter().enumerate() {
            assert_eq!(
                hit_test(tile_rect(i).center()),
                Some(ControlTarget::Tile(*t))
            );
        }
        let y = SEGMENT.y + SEGMENT.h * 0.5;
        assert_eq!(
            hit_test((SEGMENT.x + 10.0, y)),
            Some(ControlTarget::Power(PowerMode::Battery))
        );
        assert_eq!(
            hit_test((CARD_W * 0.5, y)),
            Some(ControlTarget::Power(PowerMode::Balanced))
        );
        assert_eq!(
            hit_test((SEGMENT.x + SEGMENT.w - 2.0, y)),
            Some(ControlTarget::Power(PowerMode::Performance))
        );
        assert_eq!(hit_test((5.0, 5.0)), None);
    }

    #[test]
    fn layout_fits_the_card() {
        for i in 0..TILES.len() {
            let r = tile_rect(i);
            assert!(r.x + r.w <= CARD_W - PAD + 1e-3 && r.y + r.h <= SEGMENT.y);
        }
        assert!((CONTROLS_H - 230.0).abs() < 1e-3);
    }
}
