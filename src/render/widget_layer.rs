//! Desktop widget layer (ARCHITECTURE §9.11): the text clocks and the pinned widgets on one
//! window.
//!
//! The window covers the work area, has no redirection bitmap and is click-through, so it costs
//! nothing where nothing is drawn. Every cell (a clock or a widget) is a small tree on the
//! shared compositor:
//! ```text
//! node   (offset = block top-left, px)
//!  ├ chrome   (scale = dpi; the matte plate (render/matte.rs `BentoCard`) and edit frame)
//!  └ group    (scale = dpi x cell scale)
//!      ├ photo  (photo frame only: the Warm-device surface)
//!      └ line x4 (glyph outlines: shadow shape, then fill shape, one geometry)
//! ```
//! The Audio Visualizer is a card like the others (Wide Slim); its waveform's levels go to
//! that card alone (`set_audio_levels`), never through a sync or update of the layer.
//! A plate is flat and matte (Dot-Matrix Bento, Phase 1): a Bento card's shell is its plate,
//! a text clock's sits around its lines; a style change swaps brushes and nothing samples the
//! desktop, so a resting layer costs nothing. Clear alone has no plate: with the real glass on
//! a cell gets a pane of Liquid Glass at the bottom of its node (`set_glass`), drawn by
//! `platform/panes.rs`; without it its content stands on the wallpaper.
//! Text is vector outlines, so no graphics device exists for it and a size change is a
//! transform. Moves, size, colour and opacity changes are compositor key-frame animations: DWM
//! runs them, T0 does not tick for them. A line is re-shaped only when its text or style
//! changes. A cell's visuals exist only while it is shown (cells are matched by id, so a
//! remaining cell keeps its visuals when another goes). Edit mode shows one hint line for the
//! whole layer, centred near the bottom of the work area: one per cell overlapped the
//! neighbouring cells and ran off the screen edges with eight widgets pinned.

use windows::core::{h, Interface, Result};
use windows::Foundation::TimeSpan;
use windows::Win32::Graphics::Dxgi::IDXGISwapChain1;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionDrawingSurface, CompositionEasingFunction,
    CompositionPathGeometry, CompositionRoundedRectangleGeometry, CompositionSpriteShape,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, ShapeVisual,
    SpriteVisual, Visual,
};
use windows_numerics::{Vector2, Vector3};

use super::bento::{self, Card, Face as BentoFace, Palette, Sheet, SheetKind};
use super::compositor::chain_brush;
use super::matte::{self, BentoCard, Brushes, Surface};
use super::text::{styles, LineStyle, TextShaper};
use crate::modules::widgets::cells::Kind;
use crate::modules::widgets::grid;
use crate::modules::widgets::textclock::{
    self, Paint, Plate, Rect, Rgba, Size, TextClock, MAX_CLOCKS, MAX_LINES,
};
use crate::modules::widgets::visualizer::COLUMNS;
use crate::platform::panes;
use crate::platform::window::Window;

/// Cells on the layer at once: every clock and every widget kind.
pub const MAX_CELLS: usize = MAX_CLOCKS + crate::modules::widgets::cells::MAX_WIDGETS;
/// Space around a cell covered by the edit frame and the drag area, DIP.
pub const FRAME_PAD: f32 = 16.0;
const FRAME_RADIUS: f32 = 12.0;
/// A text clock's plate: margin around the block and its corner radius, DIP.
const BACKDROP_PAD: f32 = 14.0;
const BACKDROP_RADIUS: f32 = 18.0;
/// The edit hint's pill (plates take their opacity from the cell instead).
const BACKDROP_ALPHA: u8 = 110;
const PHOTO_RADIUS: f32 = grid::RADIUS;
/// Room around a line's layout box for glyphs that overhang it (script and italic faces), as a
/// fraction of the font size, plus the shadow offset.
const OVERHANG_EM: f32 = 0.25;
const SHADOW_DY: f32 = 1.5;
const SHADOW_ALPHA: u8 = 90;
/// The glass under a Clear cell follows the same glide (`platform/panes.rs`).
const MOVE_MS: i64 = panes::GLIDE_MS as i64;
const FADE_MS: i64 = 160;
const HINT: &str =
    "Drag to move   \u{00B7}   Scroll to resize   \u{00B7}   Ctrl + scroll for spacing   \u{00B7}   Right-click for more";
/// The hint's pill: padding around the text and the gap to the bottom of the work area, DIP.
const HINT_PAD_X: f32 = 16.0;
const HINT_PAD_Y: f32 = 7.0;
const HINT_BOTTOM: f32 = 40.0;

/// Which settings entry a cell shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellId {
    /// Index into settings `clocks`.
    Clock(usize),
    Widget(Kind),
}

/// One cell to show, built by the app from settings and the widget data.
pub struct CellSpec<'a> {
    pub id: CellId,
    pub look: &'a TextClock,
    /// The text of each line of `look`, already formatted.
    pub texts: Vec<String>,
    pub plate: Plate,
    /// `textclock::PLATE_OPACITY_MIN..=PLATE_OPACITY_MAX`.
    pub plate_opacity: f32,
    /// Photo frame edge before the cell's scale, DIP; 0 for a text-only cell.
    pub photo_dip: f32,
    /// A Bento card's face (Step 10a); None for a text clock.
    pub face: Option<BentoFace>,
}

/// What the layer needs to know about its surroundings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Env {
    /// Size of the layer window (the work area), DIP.
    pub work: Size,
    /// Physical pixels per DIP.
    pub dpi: f32,
    /// Active theme accent, for lines painted `Paint::Accent`.
    pub accent: Rgba,
    /// False under "reduce motion": changes apply at once.
    pub animate: bool,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32, z: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: z }
}

fn color(c: Rgba) -> Color {
    Color {
        A: c.a,
        R: c.r,
        G: c.g,
        B: c.b,
    }
}

/// A layer point (DIP) on whole pixels, as the cells are placed.
fn px_of(p: (f32, f32), dpi: f32) -> (i32, i32) {
    ((p.0 * dpi).round() as i32, (p.1 * dpi).round() as i32)
}

fn span(ms: i64) -> TimeSpan {
    TimeSpan {
        Duration: ms * 10_000,
    }
}

struct LineVisual {
    visual: ShapeVisual,
    geometry: CompositionPathGeometry,
    fill: CompositionSpriteShape,
    shadow: CompositionSpriteShape,
    brush: CompositionColorBrush,
    /// Text currently shaped; empty when the line is unused.
    text: String,
    /// Style the text was shaped with (font, size, weight, spacing).
    style: Option<(String, f32, u16, f32)>,
    /// Visible size before the cell's scale, DIP.
    size: Size,
    pad: f32,
    colour: Option<Rgba>,
    opacity: Option<f32>,
}

struct Photo {
    sprite: SpriteVisual,
    brush: CompositionSurfaceBrush,
    dip: f32,
}

/// Where a Clear cell's glass goes: its key, left top (layer px), size and corner radius, px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSlot {
    pub key: u32,
    pub at: (i32, i32),
    pub size: (i32, i32),
    pub radius: f32,
}

/// The glass of a cell: the picture its lens draws, clipped to the cell's shape.
struct Glass {
    sprite: SpriteVisual,
    clip: CompositionRoundedRectangleGeometry,
}

/// The key a cell's glass is known by. Pure.
fn glass_key(id: CellId) -> u32 {
    match id {
        CellId::Clock(i) => i as u32,
        CellId::Widget(k) => 1000 + k as u32,
    }
}

struct CellVisual {
    id: CellId,
    /// Drawn as Clear: glass where the real glass runs.
    clear: bool,
    glass: Option<Glass>,
    /// On its way out.
    glass_old: Option<Glass>,
    /// The plate's place from the node's origin, its size and corner radius, px.
    plate_px: ((f32, f32), (f32, f32), f32),
    node: ContainerVisual,
    chrome: ContainerVisual,
    /// The matte plate: a Bento card's shell, or the surface around a text clock's lines.
    plate: BentoCard,
    frame: ShapeVisual,
    frame_geometry: CompositionRoundedRectangleGeometry,
    group: ContainerVisual,
    /// The text lines (inside `group`): fitted into a Bento card by its own scale.
    texts: ContainerVisual,
    photo: Option<Photo>,
    /// The Bento card (Step 10a) of a widget.
    card: Option<Card>,
    /// Drawn scale of the block (cell scale, fitted to the work area).
    shown_scale: f32,
    lines: [LineVisual; MAX_LINES],
    used: usize,
    /// Block size after the cell's scale, DIP.
    size: Size,
    /// Block top-left inside the layer window, DIP.
    origin: (f32, f32),
    /// The first placement is not animated.
    placed: bool,
    /// The node's place on the layer, px (None: not placed yet).
    node_px: Option<(i32, i32)>,
}

impl CellVisual {
    /// A Clear card with something on it. The text clocks stay bare on the wallpaper: they are
    /// desktop lettering, not cards (the owner, 2026-12-24).
    fn wants_glass(&self) -> bool {
        self.clear && matches!(self.id, CellId::Widget(_)) && self.size.w > 0.0 && self.size.h > 0.0
    }

    /// The plate's place in the node, px, on whole pixels.
    fn place_glass(&mut self, at: (f32, f32), size: (f32, f32), radius: f32) -> Result<()> {
        let at = (at.0.round(), at.1.round());
        let size = (size.0.round().max(1.0), size.1.round().max(1.0));
        self.plate_px = (at, size, radius);
        if let Some(g) = &self.glass {
            g.sprite.SetOffset(v3(at.0, at.1, 0.0))?;
            g.sprite.SetSize(v2(size.0, size.1))?;
            g.clip.SetSize(v2(size.0, size.1))?;
            g.clip.SetCornerRadius(v2(radius, radius))?;
        }
        Ok(())
    }
}

/// Field order is drop order: visuals, then the root, then the target.
pub struct WidgetLayer {
    /// The open (or closing) sheet: above every cell, under the edit hint.
    sheet: Option<Sheet>,
    cells: Vec<CellVisual>,
    /// The edit-mode hint (created on the first `sync`) and its size, DIP.
    hint: Option<ShapeVisual>,
    hint_size: Size,
    shadow_on: CompositionColorBrush,
    shadow_off: CompositionColorBrush,
    chrome_fill: CompositionColorBrush,
    chrome_line: CompositionColorBrush,
    /// The edit hint's pill.
    backdrop_fill: CompositionColorBrush,
    /// The Matte Bento surfaces, pills and badges, shared by every cell and the sheet.
    brushes: Brushes,
    /// The faces' brushes on Obsidian, on a light surface (White, Blush) and on Clear.
    palette: Palette,
    palette_light: Palette,
    palette_clear: Palette,
    ease: CompositionEasingFunction,
    root: ContainerVisual,
    target: DesktopWindowTarget,
    compositor: Compositor,
    editing: bool,
}

impl WidgetLayer {
    /// `window` must outlive the layer (the app owns both and drops the layer first).
    pub fn new(compositor: &Compositor, window: &Window) -> Result<Self> {
        let interop: ICompositorDesktopInterop = compositor.cast()?;
        // SAFETY: live window owned by the caller, which drops this layer before the window.
        let target = unsafe { interop.CreateDesktopWindowTarget(window.hwnd(), false)? };
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let rgba = |r, g, b, a| Color {
            A: a,
            R: r,
            G: g,
            B: b,
        };
        let [x1, y1, x2, y2] = panes::GLIDE_CURVE;
        let ease = compositor
            .CreateCubicBezierEasingFunction(v2(x1, y1), v2(x2, y2))?
            .cast()?;
        Ok(Self {
            cells: Vec::with_capacity(MAX_CELLS),
            hint: None,
            hint_size: Size { w: 0.0, h: 0.0 },
            shadow_on: compositor.CreateColorBrushWithColor(rgba(0, 0, 0, SHADOW_ALPHA))?,
            shadow_off: compositor.CreateColorBrushWithColor(rgba(0, 0, 0, 0))?,
            chrome_fill: compositor.CreateColorBrushWithColor(rgba(255, 255, 255, 20))?,
            chrome_line: compositor.CreateColorBrushWithColor(rgba(255, 255, 255, 120))?,
            backdrop_fill: compositor.CreateColorBrushWithColor(rgba(8, 8, 10, BACKDROP_ALPHA))?,
            brushes: Brushes::new(compositor)?,
            palette: Palette::new(compositor, Surface::Obsidian)?,
            palette_light: Palette::new(compositor, Surface::White)?,
            palette_clear: Palette::new(compositor, Surface::Clear)?,
            sheet: None,
            ease,
            root,
            target,
            compositor: compositor.clone(),
            editing: false,
        })
    }

    fn new_line(&self, parent: &ContainerVisual) -> Result<LineVisual> {
        let c = &self.compositor;
        let geometry = c.CreatePathGeometry()?;
        let shadow = c.CreateSpriteShapeWithGeometry(&geometry)?;
        shadow.SetFillBrush(&self.shadow_off)?;
        let fill = c.CreateSpriteShapeWithGeometry(&geometry)?;
        let brush = c.CreateColorBrushWithColor(color(Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        }))?;
        fill.SetFillBrush(&brush)?;
        let visual = c.CreateShapeVisual()?;
        visual.Shapes()?.Append(&shadow)?;
        visual.Shapes()?.Append(&fill)?;
        visual.SetIsVisible(false)?;
        parent.Children()?.InsertAtTop(&visual)?;
        Ok(LineVisual {
            visual,
            geometry,
            fill,
            shadow,
            brush,
            text: String::new(),
            style: None,
            size: Size { w: 0.0, h: 0.0 },
            pad: 0.0,
            colour: None,
            opacity: None,
        })
    }

    fn new_cell(&self, id: CellId) -> Result<CellVisual> {
        let c = &self.compositor;
        let node = c.CreateContainerVisual()?;
        let chrome = c.CreateContainerVisual()?;

        let plate = BentoCard::new(c)?;
        plate.visual.SetOpacity(0.0)?;
        chrome.Children()?.InsertAtTop(&plate.visual)?;

        let frame_geometry = c.CreateRoundedRectangleGeometry()?;
        frame_geometry.SetCornerRadius(v2(FRAME_RADIUS, FRAME_RADIUS))?;
        // Half a DIP in, so the 1 DIP stroke is not cut by the visual's edge.
        frame_geometry.SetOffset(v2(0.5, 0.5))?;
        let frame_shape = c.CreateSpriteShapeWithGeometry(&frame_geometry)?;
        frame_shape.SetFillBrush(&self.chrome_fill)?;
        frame_shape.SetStrokeBrush(&self.chrome_line)?;
        frame_shape.SetStrokeThickness(1.0)?;
        let frame = c.CreateShapeVisual()?;
        frame.Shapes()?.Append(&frame_shape)?;
        frame.SetOffset(v3(-FRAME_PAD, -FRAME_PAD, 0.0))?;
        frame.SetOpacity(if self.editing { 1.0 } else { 0.0 })?;
        chrome.Children()?.InsertAtTop(&frame)?;

        let group = c.CreateContainerVisual()?;
        let texts = c.CreateContainerVisual()?;
        group.Children()?.InsertAtTop(&texts)?;
        node.Children()?.InsertAtTop(&chrome)?;
        node.Children()?.InsertAtTop(&group)?;
        let lines = [
            self.new_line(&texts)?,
            self.new_line(&texts)?,
            self.new_line(&texts)?,
            self.new_line(&texts)?,
        ];
        // Below the sheet and the hint, so neither is covered by a cell.
        let above = match (&self.sheet, &self.hint) {
            (Some(s), _) => Some(s.host.root.cast::<Visual>()?),
            (None, Some(h)) => Some(h.cast::<Visual>()?),
            (None, None) => None,
        };
        match above {
            Some(a) => self.root.Children()?.InsertBelow(&node, &a)?,
            None => self.root.Children()?.InsertAtTop(&node)?,
        }
        Ok(CellVisual {
            id,
            clear: false,
            glass: None,
            glass_old: None,
            plate_px: ((0.0, 0.0), (0.0, 0.0), 0.0),
            node,
            chrome,
            plate,
            frame,
            frame_geometry,
            group,
            texts,
            photo: None,
            card: None,
            shown_scale: 1.0,

            lines,
            used: 0,
            size: Size { w: 0.0, h: 0.0 },
            origin: (0.0, 0.0),
            placed: false,
            node_px: None,
        })
    }

    /// Creates the edit-mode hint on first use and centres it near the bottom of the work area.
    fn place_hint(&mut self, shaper: &TextShaper, env: &Env) -> Result<()> {
        if self.hint.is_none() {
            let c = &self.compositor;
            let shaped = shaper.shape(HINT, styles::SECONDARY)?;
            let (w, h) = (
                shaped.size.0 + 2.0 * HINT_PAD_X,
                shaped.size.1 + 2.0 * HINT_PAD_Y,
            );
            let pill_geometry = c.CreateRoundedRectangleGeometry()?;
            pill_geometry.SetSize(v2(w, h))?;
            pill_geometry.SetCornerRadius(v2(h * 0.5, h * 0.5))?;
            let pill = c.CreateSpriteShapeWithGeometry(&pill_geometry)?;
            pill.SetFillBrush(&self.backdrop_fill)?;
            let text_geometry = c.CreatePathGeometry()?;
            text_geometry.SetPath(&shaped.path)?;
            let text = c.CreateSpriteShapeWithGeometry(&text_geometry)?;
            text.SetFillBrush(&self.chrome_line)?;
            text.SetOffset(v2(HINT_PAD_X, HINT_PAD_Y))?;
            let hint = c.CreateShapeVisual()?;
            hint.Shapes()?.Append(&pill)?;
            hint.Shapes()?.Append(&text)?;
            hint.SetSize(v2(w + 1.0, h + 1.0))?;
            hint.SetOpacity(if self.editing { 1.0 } else { 0.0 })?;
            self.root.Children()?.InsertAtTop(&hint)?;
            self.hint = Some(hint);
            self.hint_size = Size { w, h };
        }
        let Some(hint) = &self.hint else {
            return Ok(());
        };
        let x = ((env.work.w - self.hint_size.w) * 0.5).max(0.0);
        let y = (env.work.h - self.hint_size.h - HINT_BOTTOM).max(0.0);
        hint.SetOffset(v3((x * env.dpi).round(), (y * env.dpi).round(), 0.0))?;
        hint.SetScale(v3(env.dpi, env.dpi, 1.0))
    }

    fn new_photo(&self, group: &ContainerVisual, dip: f32) -> Result<Photo> {
        let c = &self.compositor;
        let brush = c.CreateSurfaceBrush()?;
        brush.SetStretch(CompositionStretch::UniformToFill)?;
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetBrush(&brush)?;
        sprite.SetSize(v2(dip, dip))?;
        let clip = c.CreateRoundedRectangleGeometry()?;
        clip.SetSize(v2(dip, dip))?;
        clip.SetCornerRadius(v2(PHOTO_RADIUS, PHOTO_RADIUS))?;
        sprite.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        // Faded in when the picture arrives.
        sprite.SetOpacity(0.0)?;
        group.Children()?.InsertAtBottom(&sprite)?;
        Ok(Photo { sprite, brush, dip })
    }

    /// Makes the layer show `cells` (in drawing order): matches existing cells by id, shapes
    /// every line, lays the blocks out and applies colours. Called when settings change, never
    /// for the passing of time.
    pub fn sync(&mut self, shaper: &TextShaper, specs: &[CellSpec], env: &Env) -> Result<()> {
        let cells: Vec<&CellSpec> = specs.iter().take(MAX_CELLS).collect();
        // Cells no longer shown go with their visuals.
        let mut keep = Vec::with_capacity(cells.len());
        for cv in std::mem::take(&mut self.cells) {
            if cells.iter().any(|s| s.id == cv.id) {
                keep.push(cv);
            } else {
                self.root.Children()?.Remove(&cv.node)?;
            }
        }
        for spec in &cells {
            let cv = match keep.iter().position(|c| c.id == spec.id) {
                Some(i) => keep.swap_remove(i),
                None => self.new_cell(spec.id)?,
            };
            self.cells.push(cv);
        }
        for (i, spec) in cells.iter().enumerate() {
            self.set_photo_frame(i, spec.photo_dip)?;
            self.set_card(shaper, i, spec)?;
            self.shape_cell(shaper, i, spec, true)?;
            self.paint_cell(i, spec, env)?;
            self.place_cell(i, spec, env)?;
        }
        self.place_hint(shaper, env)
    }

    /// The texts changed (time or widget data): re-shapes only the lines that differ.
    pub fn update(&mut self, shaper: &TextShaper, cells: &[CellSpec], env: &Env) -> Result<()> {
        for spec in cells {
            let Some(i) = self.index(spec.id) else {
                continue;
            };
            if let Some(face) = &spec.face {
                self.set_face_at(shaper, i, face)?;
            }
            if self.shape_cell(shaper, i, spec, false)? {
                // A line changed width (a new weekday): keep the block on its anchor.
                self.place_cell(i, spec, env)?;
            }
        }
        Ok(())
    }

    /// Shows `face` on card `id` alone (a telemetry sample for the System Stats card): no
    /// other cell is touched, and an unchanged face writes nothing.
    pub fn set_face(&mut self, shaper: &TextShaper, id: CellId, face: &BentoFace) -> Result<()> {
        match self.index(id) {
            Some(i) => self.set_face_at(shaper, i, face),
            None => Ok(()),
        }
    }

    fn set_face_at(&mut self, shaper: &TextShaper, i: usize, face: &BentoFace) -> Result<()> {
        if let Some(card) = self.cells[i].card.as_mut() {
            let palette = match card.surface {
                Surface::White | Surface::Blush => &self.palette_light,
                Surface::Clear => &self.palette_clear,
                Surface::Obsidian => &self.palette,
            };
            card.set(&self.compositor, shaper, palette, &self.brushes, face)?;
        }
        Ok(())
    }

    fn index(&self, id: CellId) -> Option<usize> {
        self.cells.iter().position(|c| c.id == id)
    }

    /// Gives cell `i` its Bento card when the spec has a face (created once and kept, rebuilt
    /// when the Style changes: the ink, and the clock's unlit dots, follow the surface), takes
    /// it away when not, and shows the face.
    fn set_card(&mut self, shaper: &TextShaper, i: usize, spec: &CellSpec) -> Result<()> {
        let kind = match spec.id {
            CellId::Widget(k) => Some(k),
            CellId::Clock(_) => None,
        };
        let slot = kind.map(grid::slot_of).filter(|_| spec.face.is_some());
        let surface = Surface::from(spec.plate);
        let has = self.cells[i]
            .card
            .as_ref()
            .map(|c| (c.kind, c.slot, c.surface));
        if has.map(|h| h.1) != slot || has.map(|h| h.0) != kind || has.map(|h| h.2) != Some(surface)
        {
            if let Some(old) = self.cells[i].card.take() {
                old.detach(&self.cells[i].group)?;
            }
            if let (Some(k), Some(slot)) = (kind, slot) {
                let palette = match surface {
                    Surface::White | Surface::Blush => &self.palette_light,
                    Surface::Clear => &self.palette_clear,
                    Surface::Obsidian => &self.palette,
                };
                let card = Card::new(
                    &self.compositor,
                    shaper,
                    palette,
                    &self.brushes,
                    k,
                    slot,
                    surface,
                    &self.cells[i].group,
                )?;
                self.cells[i].card = Some(card);
            }
        }
        if let (Some(face), Some(card)) = (&spec.face, self.cells[i].card.as_mut()) {
            let palette = match card.surface {
                Surface::White | Surface::Blush => &self.palette_light,
                Surface::Clear => &self.palette_clear,
                Surface::Obsidian => &self.palette,
            };
            card.set(&self.compositor, shaper, palette, &self.brushes, face)?;
        }
        Ok(())
    }

    fn set_photo_frame(&mut self, i: usize, dip: f32) -> Result<()> {
        let want = dip > 0.0;
        let has = self.cells[i].photo.is_some();
        if want && !has {
            let p = self.new_photo(&self.cells[i].group, dip)?;
            self.cells[i].photo = Some(p);
        } else if !want && has {
            if let Some(p) = self.cells[i].photo.take() {
                self.cells[i].group.Children()?.Remove(&p.sprite)?;
            }
        }
        Ok(())
    }

    /// Shows `surface` in the photo frame of cell `id` (None empties it), fading it in.
    pub fn set_photo(
        &mut self,
        id: CellId,
        surface: Option<&CompositionDrawingSurface>,
        animate: bool,
    ) -> Result<()> {
        let Some(p) = self.index(id).and_then(|i| self.cells[i].photo.as_ref()) else {
            return Ok(());
        };
        match surface {
            Some(s) => p.brush.SetSurface(s)?,
            None => p
                .brush
                .SetSurface(None::<&windows::UI::Composition::ICompositionSurface>)?,
        }
        let to = if surface.is_some() { 1.0 } else { 0.0 };
        if animate && surface.is_some() {
            let a = self.compositor.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrame(1.0, to)?;
            a.SetDuration(span(MOVE_MS))?;
            p.sprite.StartAnimation(h!("Opacity"), &a)
        } else {
            p.sprite.StopAnimation(h!("Opacity"))?;
            p.sprite.SetOpacity(to)
        }
    }

    /// New column levels for the Audio Visualizer card's waveform (about 30 a second while it
    /// is live): that card alone, nothing re-shaped or placed.
    pub fn set_audio_levels(&mut self, levels: &[u8; COLUMNS]) -> Result<()> {
        let id = CellId::Widget(Kind::Visualizer);
        match self.index(id).and_then(|i| self.cells[i].card.as_mut()) {
            Some(card) => card.set_levels(levels),
            None => Ok(()),
        }
    }

    /// Returns true when any line's size changed.
    fn shape_cell(
        &mut self,
        shaper: &TextShaper,
        i: usize,
        spec: &CellSpec,
        all: bool,
    ) -> Result<bool> {
        let cv = &mut self.cells[i];
        let mut resized = false;
        cv.used = spec.look.lines.len().min(MAX_LINES);
        for (n, lv) in cv.lines.iter_mut().enumerate() {
            let (Some(line), Some(text)) = (spec.look.lines.get(n), spec.texts.get(n)) else {
                if lv.size.w > 0.0 || lv.size.h > 0.0 {
                    lv.text.clear();
                    lv.style = None;
                    lv.size = Size { w: 0.0, h: 0.0 };
                    lv.visual.SetIsVisible(false)?;
                    resized = true;
                }
                continue;
            };
            let spacing = line.spacing_dip(1.0);
            let style = (line.font.clone(), line.size, line.weight, spacing);
            if !all && *text == lv.text && lv.style.as_ref() == Some(&style) {
                continue;
            }
            if text.is_empty() {
                // An empty line takes no room (a widget whose data is missing, the photo).
                resized |= lv.size.w > 0.0 || lv.size.h > 0.0;
                lv.size = Size { w: 0.0, h: 0.0 };
                lv.visual.SetIsVisible(false)?;
                lv.text.clear();
                lv.style = Some(style);
                continue;
            }
            let shaped = shaper.shape_spaced(
                text,
                LineStyle {
                    family: &line.font,
                    size: line.size,
                    weight: line.weight,
                    spacing,
                },
            )?;
            lv.geometry.SetPath(&shaped.path)?;
            let size = Size {
                w: textclock::visible_width(shaped.size.0, spacing),
                h: shaped.size.1,
            };
            let pad = (line.size * OVERHANG_EM).ceil() + SHADOW_DY;
            resized |= size != lv.size || pad != lv.pad;
            lv.size = size;
            lv.pad = pad;
            lv.visual
                .SetSize(v2(size.w + 2.0 * pad, size.h + 2.0 * pad))?;
            lv.fill.SetOffset(v2(pad, pad))?;
            lv.shadow.SetOffset(v2(pad, pad + SHADOW_DY))?;
            lv.visual.SetIsVisible(true)?;
            text.clone_into(&mut lv.text);
            lv.style = Some(style);
        }
        Ok(resized)
    }

    /// Opacity to `to`, as a compositor animation or at once.
    fn fade(&self, v: &Visual, to: f32, animate: bool) -> Result<()> {
        if animate {
            self.animate_scalar(v, to)
        } else {
            v.StopAnimation(h!("Opacity"))?;
            v.SetOpacity(to)
        }
    }

    fn animate_scalar(&self, v: &Visual, to: f32) -> Result<()> {
        let a = self.compositor.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease)?;
        a.SetDuration(span(MOVE_MS))?;
        v.StartAnimation(h!("Opacity"), &a)
    }

    fn paint_cell(&mut self, i: usize, spec: &CellSpec, env: &Env) -> Result<()> {
        let shadow = if spec.look.shadow {
            self.shadow_on.clone()
        } else {
            self.shadow_off.clone()
        };
        let level = spec
            .plate_opacity
            .clamp(textclock::PLATE_OPACITY_MIN, textclock::PLATE_OPACITY_MAX);
        // One matte plate for clocks and cards alike: a brush swap, then its opacity. Clear
        // hides it outright (strictly plate-free).
        let surface = Surface::from(spec.plate);
        let shown = if surface == Surface::Clear {
            0.0
        } else {
            level
        };
        let ink = surface.ink();
        let animate = env.animate && self.cells[i].placed;
        self.cells[i].clear = surface == Surface::Clear;
        if !self.cells[i].clear {
            self.take_glass(i, animate)?;
        }
        self.cells[i].plate.set_surface(&self.brushes, surface)?;
        let plate: Visual = self.cells[i].plate.visual.cast()?;
        self.fade(&plate, shown, animate)?;
        for n in 0..MAX_LINES {
            let Some(line) = spec.look.lines.get(n) else {
                continue;
            };
            // White means "no colour of its own": the surface's ink (dark on White and Blush).
            let c = match line.paint {
                Paint::Fixed(c) if c == textclock::WHITE => ink,
                Paint::Fixed(c) => c,
                Paint::Accent => env.accent,
            };
            let (had_colour, had_opacity) = {
                let lv = &self.cells[i].lines[n];
                (lv.colour, lv.opacity)
            };
            if had_colour != Some(c) {
                let lv = &self.cells[i].lines[n];
                if env.animate && had_colour.is_some() {
                    let a = self.compositor.CreateColorKeyFrameAnimation()?;
                    a.InsertKeyFrame(1.0, color(c))?;
                    a.SetDuration(span(MOVE_MS))?;
                    lv.brush.StartAnimation(h!("Color"), &a)?;
                } else {
                    lv.brush.StopAnimation(h!("Color"))?;
                    lv.brush.SetColor(color(c))?;
                }
                self.cells[i].lines[n].colour = Some(c);
            }
            if had_opacity != Some(line.opacity) {
                let v: Visual = self.cells[i].lines[n].visual.cast()?;
                if env.animate && had_opacity.is_some() {
                    self.animate_scalar(&v, line.opacity)?;
                } else {
                    v.StopAnimation(h!("Opacity"))?;
                    v.SetOpacity(line.opacity)?;
                }
                self.cells[i].lines[n].opacity = Some(line.opacity);
            }
            self.cells[i].lines[n].shadow.SetFillBrush(&shadow)?;
        }
        // A card's face (the clock) takes the colour wheel's colour the way a line does.
        if let Some(card) = self.cells[i].card.as_ref() {
            let tint = spec.look.lines.first().map_or(ink, |l| match l.paint {
                Paint::Fixed(c) if c == textclock::WHITE => ink,
                Paint::Fixed(c) => c,
                Paint::Accent => env.accent,
            });
            card.set_ink(tint)?;
        }
        Ok(())
    }

    /// Only the accent changed (theme switch): recolours lines that follow it.
    pub fn set_accent(&mut self, cells: &[CellSpec], env: &Env) -> Result<()> {
        for spec in cells {
            if spec.look.lines.iter().any(|l| l.paint == Paint::Accent) {
                if let Some(i) = self.index(spec.id) {
                    self.paint_cell(i, spec, env)?;
                }
            }
        }
        Ok(())
    }

    /// Recolours one cell from its spec (the Settings colour wheel's live preview): colour
    /// brushes only, nothing is re-shaped.
    pub fn repaint(&mut self, id: CellId, cells: &[CellSpec], env: &Env) -> Result<()> {
        let Some(spec) = cells.iter().find(|c| c.id == id) else {
            return Ok(());
        };
        if let Some(i) = self.index(id) {
            self.paint_cell(i, spec, env)?;
        }
        Ok(())
    }

    fn move_v3(&self, v: &Visual, property: &windows::core::HSTRING, to: Vector3) -> Result<()> {
        let a = self.compositor.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease)?;
        a.SetDuration(span(MOVE_MS))?;
        v.StartAnimation(property, &a)
    }

    /// A Bento cell: the block is the card's slot; the lines are centred in it (scaled down
    /// to fit inside the standard margin), the photo fills it, the stats rows are centred.
    fn place_card(&mut self, i: usize, spec: &CellSpec, env: &Env) -> Result<()> {
        let model = spec.look;
        let cv = &self.cells[i];
        let Some(card) = cv.card.as_ref() else {
            return Ok(());
        };
        let slot = card.slot.size();
        let mut sizes = [Size { w: 0.0, h: 0.0 }; MAX_LINES];
        let mut owners = [usize::MAX; MAX_LINES];
        let mut n = 0;
        for (k, lv) in cv.lines.iter().enumerate().take(cv.used) {
            if lv.size.w > 0.0 || lv.size.h > 0.0 {
                sizes[n] = lv.size;
                owners[n] = k;
                n += 1;
            }
        }
        let tops = [None; MAX_LINES];
        let (at, block) = textclock::block(
            &sizes[..n],
            &tops[..n],
            model.gap,
            model.line_spacing,
            model.align,
        );
        for (row, (x, y)) in at.iter().enumerate().take(n) {
            let lv = &cv.lines[owners[row]];
            lv.visual.SetOffset(v3(x - lv.pad, y - lv.pad, 0.0))?;
        }
        let room = Size {
            w: slot.w - 2.0 * bento::PAD,
            h: slot.h - 2.0 * bento::PAD,
        };
        let k = if block.w > 0.0 && block.h > 0.0 {
            (room.w / block.w).min(room.h / block.h).min(1.0)
        } else {
            1.0
        };
        cv.texts.SetScale(v3(k, k, 1.0))?;
        cv.texts.SetOffset(v3(
            ((slot.w - block.w * k) * 0.5).round(),
            ((slot.h - block.h * k) * 0.5).round(),
            0.0,
        ))?;
        if let Some(p) = &cv.photo {
            p.sprite.SetOffset(v3(0.0, 0.0, 0.0))?;
        }
        let work = Rect {
            x: 0.0,
            y: 0.0,
            w: env.work.w,
            h: env.work.h,
        };
        // A card follows the cell's Size (Settings, 0.5-2x); it shrinks further only to fit a
        // small work area.
        let (shown, room) = fit_scale(model.scale, slot, 0.0, work);
        let size = Size {
            w: slot.w * shown,
            h: slot.h * shown,
        };
        let origin = textclock::top_left(model.anchor, size, room);
        // Cards settle on the Bento lattice (a drag moves freely; the drop snaps).
        let origin = if shown < model.scale {
            origin
        } else {
            grid::snap_to_lattice(origin, size, env.work)
        };
        let offset = v3(
            (origin.0 * env.dpi).round(),
            (origin.1 * env.dpi).round(),
            0.0,
        );
        let kk = env.dpi * shown;
        let node: Visual = cv.node.cast()?;
        let group: Visual = cv.group.cast()?;
        if env.animate && cv.placed {
            self.move_v3(&node, h!("Offset"), offset)?;
        } else {
            node.StopAnimation(h!("Offset"))?;
            node.SetOffset(offset)?;
        }
        // The scale is set at once: the material (pixels) cannot follow a scale animation.
        group.StopAnimation(h!("Scale"))?;
        group.SetScale(v3(kk, kk, 1.0))?;
        cv.chrome.SetScale(v3(env.dpi, env.dpi, 1.0))?;
        // The card's shell is its plate, edge to edge.
        cv.plate
            .place(0.0, 0.0, size.w, size.h, matte::RADIUS * shown)?;
        let (fw, fh) = (size.w + 2.0 * FRAME_PAD, size.h + 2.0 * FRAME_PAD);
        cv.frame.SetSize(v2(fw + 1.0, fh + 1.0))?;
        cv.frame_geometry.SetSize(v2(fw, fh))?;
        cv.frame_geometry
            .SetCornerRadius(v2(grid::RADIUS + FRAME_PAD, grid::RADIUS + FRAME_PAD))?;
        let cv = &mut self.cells[i];
        cv.size = size;
        cv.origin = origin;
        cv.shown_scale = shown;
        cv.node_px = Some(px_of(origin, env.dpi));
        cv.placed = true;
        cv.place_glass(
            (0.0, 0.0),
            (size.w * env.dpi, size.h * env.dpi),
            matte::RADIUS * shown * env.dpi,
        )
    }

    /// Lays the photo and the lines out inside the block and puts the block on its anchor.
    fn place_cell(&mut self, i: usize, spec: &CellSpec, env: &Env) -> Result<()> {
        if self.cells[i].card.is_some() {
            return self.place_card(i, spec, env);
        }
        let model = spec.look;
        let cv = &self.cells[i];

        // The photo is the block's first row; text rows follow (at most MAX_LINES rows).
        let mut sizes = [Size { w: 0.0, h: 0.0 }; MAX_LINES];
        let mut owners = [usize::MAX; MAX_LINES];
        let mut tops = [None; MAX_LINES];
        let mut n = 0;
        let lead = cv.photo.as_ref().map(|p| Size { w: p.dip, h: p.dip });
        if let Some(s) = lead {
            sizes[0] = s;
            n = 1;
        }
        for (k, lv) in cv.lines.iter().enumerate().take(cv.used) {
            if n < MAX_LINES && (lv.size.w > 0.0 || lv.size.h > 0.0) {
                sizes[n] = lv.size;
                owners[n] = k;
                // A fixed top counts from the block's top, so it only holds without a photo row.
                if lead.is_none() {
                    tops[n] = model.lines.get(k).and_then(|l| l.top);
                }
                n += 1;
            }
        }
        let (at, block) = textclock::block(
            &sizes[..n],
            &tops[..n],
            model.gap,
            model.line_spacing,
            model.align,
        );
        for (row, (x, y)) in at.iter().enumerate().take(n) {
            match owners[row] {
                usize::MAX => {
                    if let Some(p) = &cv.photo {
                        p.sprite.SetOffset(v3(*x, *y, 0.0))?;
                    }
                }
                k => {
                    let lv = &cv.lines[k];
                    lv.visual.SetOffset(v3(x - lv.pad, y - lv.pad, 0.0))?;
                }
            }
        }
        let work = Rect {
            x: 0.0,
            y: 0.0,
            w: env.work.w,
            h: env.work.h,
        };
        // Glyph overhang and shadow reach past the layout box by a line's pad on each side.
        let ink = cv
            .lines
            .iter()
            .take(cv.used)
            .filter(|l| l.size.w > 0.0)
            .fold(0.0_f32, |m, l| m.max(l.pad));
        let (shown, room) = fit_scale(model.scale, block, ink, work);
        let size = Size {
            w: block.w * shown,
            h: block.h * shown,
        };
        let origin = textclock::top_left(model.anchor, size, room);
        let offset = v3(
            (origin.0 * env.dpi).round(),
            (origin.1 * env.dpi).round(),
            0.0,
        );
        let k = env.dpi * shown;
        let scale = v3(k, k, 1.0);
        let node: Visual = cv.node.cast()?;
        let group: Visual = cv.group.cast()?;
        if env.animate && cv.placed {
            self.move_v3(&node, h!("Offset"), offset)?;
            self.move_v3(&group, h!("Scale"), scale)?;
        } else {
            node.StopAnimation(h!("Offset"))?;
            group.StopAnimation(h!("Scale"))?;
            node.SetOffset(offset)?;
            group.SetScale(scale)?;
        }
        cv.chrome.SetScale(v3(env.dpi, env.dpi, 1.0))?;
        let (fw, fh) = (size.w + 2.0 * FRAME_PAD, size.h + 2.0 * FRAME_PAD);
        cv.frame.SetSize(v2(fw + 1.0, fh + 1.0))?;
        cv.frame_geometry.SetSize(v2(fw, fh))?;
        let (bw, bh) = (size.w + 2.0 * BACKDROP_PAD, size.h + 2.0 * BACKDROP_PAD);
        cv.plate
            .place(-BACKDROP_PAD, -BACKDROP_PAD, bw, bh, BACKDROP_RADIUS)?;
        let cv = &mut self.cells[i];
        cv.size = size;
        cv.origin = origin;
        cv.shown_scale = shown;
        cv.node_px = Some(px_of(origin, env.dpi));
        cv.placed = true;
        let pad = -BACKDROP_PAD * env.dpi;
        cv.place_glass(
            (pad, pad),
            (bw * env.dpi, bh * env.dpi),
            BACKDROP_RADIUS * env.dpi,
        )
    }

    /// Whether a cell is drawn as Clear.
    pub fn has_glass(&self) -> bool {
        self.cells.iter().any(CellVisual::wants_glass)
    }

    /// The panes of every Clear cell now.
    pub fn glass_slots(&self) -> Vec<GlassSlot> {
        self.cells
            .iter()
            .filter(|c| c.wants_glass())
            .filter_map(|c| {
                let o = c.node_px?;
                let (at, size, radius) = c.plate_px;
                Some(GlassSlot {
                    key: glass_key(c.id),
                    at: (o.0 + at.0 as i32, o.1 + at.1 as i32),
                    size: (size.0 as i32, size.1 as i32),
                    radius,
                })
            })
            .collect()
    }

    /// The first frame of cell `key`'s glass is there (or that of its new size).
    pub fn set_glass(&mut self, key: u32, chain: &IDXGISwapChain1, fade: bool) -> Result<()> {
        let Some(i) = self
            .cells
            .iter()
            .position(|c| glass_key(c.id) == key && c.wants_glass())
        else {
            return Ok(());
        };
        let c = &self.compositor;
        let brush = chain_brush(c, chain)?;
        // Between two sizes the old picture is stretched for a moment.
        brush.SetStretch(CompositionStretch::Fill)?;
        if let Some(g) = &self.cells[i].glass {
            return g.sprite.SetBrush(&brush);
        }
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetBrush(&brush)?;
        let clip = c.CreateRoundedRectangleGeometry()?;
        sprite.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        self.cells[i].node.Children()?.InsertAtBottom(&sprite)?;
        if fade {
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrame(0.0, 0.0)?;
            a.InsertKeyFrame(1.0, 1.0)?;
            a.SetDuration(span(MOVE_MS))?;
            sprite.StartAnimation(h!("Opacity"), &a)?;
        }
        let cv = &mut self.cells[i];
        cv.glass = Some(Glass { sprite, clip });
        let (at, size, r) = cv.plate_px;
        cv.place_glass(at, size, r)
    }

    /// Cell `i` is no longer glass: it fades out and waits for `drop_old_glass`.
    fn take_glass(&mut self, i: usize, fade: bool) -> Result<()> {
        let Some(g) = self.cells[i].glass.take() else {
            return Ok(());
        };
        let v: Visual = g.sprite.cast()?;
        self.fade(&v, 0.0, fade)?;
        if let Some(old) = self.cells[i].glass_old.replace(g) {
            self.cells[i].node.Children()?.Remove(&old.sprite)?;
        }
        Ok(())
    }

    /// Every cell is plain again.
    pub fn clear_glass(&mut self, fade: bool) -> Result<()> {
        (0..self.cells.len()).try_for_each(|i| self.take_glass(i, fade))
    }

    /// Lets go of the glass that has faded out; true when there was some.
    pub fn drop_old_glass(&mut self) -> Result<bool> {
        let mut any = false;
        for cv in &mut self.cells {
            if let Some(g) = cv.glass_old.take() {
                cv.node.Children()?.Remove(&g.sprite)?;
                any = true;
            }
        }
        Ok(any)
    }

    /// Shows or hides the edit frame of every cell and the layer's hint.
    pub fn set_editing(&mut self, on: bool, animate: bool) -> Result<()> {
        self.editing = on;
        let to = if on { 1.0 } else { 0.0 };
        let frames = self.cells.iter().map(|cv| &cv.frame);
        for v in frames.chain(self.hint.as_ref()) {
            if animate {
                let a = self.compositor.CreateScalarKeyFrameAnimation()?;
                a.InsertKeyFrame(1.0, to)?;
                a.SetDuration(span(FADE_MS))?;
                v.StartAnimation(h!("Opacity"), &a)?;
            } else {
                v.StopAnimation(h!("Opacity"))?;
                v.SetOpacity(to)?;
            }
        }
        Ok(())
    }

    /// Follows the pointer during a drag: `origin` is the block's top-left, DIP. No animation.
    pub fn drag_to(&mut self, id: CellId, origin: (f32, f32), dpi: f32) -> Result<()> {
        let Some(i) = self.index(id) else {
            return Ok(());
        };
        let cv = &mut self.cells[i];
        cv.origin = origin;
        cv.node_px = Some(px_of(origin, dpi));
        cv.node.StopAnimation(h!("Offset"))?;
        cv.node
            .SetOffset(v3((origin.0 * dpi).round(), (origin.1 * dpi).round(), 0.0))
    }

    /// Block top-left and size of cell `id`, DIP.
    pub fn block(&self, id: CellId) -> Option<((f32, f32), Size)> {
        self.index(id)
            .map(|i| (self.cells[i].origin, self.cells[i].size))
    }

    /// The area that takes the pointer while editing: the block plus the frame padding, DIP.
    pub fn rect(&self, id: CellId) -> Option<Rect> {
        self.block(id).map(|(o, s)| Rect {
            x: o.0 - FRAME_PAD,
            y: o.1 - FRAME_PAD,
            w: s.w + 2.0 * FRAME_PAD,
            h: s.h + 2.0 * FRAME_PAD,
        })
    }

    /// The cell under a point (DIP), the one drawn last first.
    pub fn hit(&self, p: (f32, f32)) -> Option<CellId> {
        self.hit_where(p, |_| true)
    }

    /// The topmost cell under a point (DIP) that `ok` accepts.
    pub fn hit_where(&self, p: (f32, f32), ok: impl Fn(CellId) -> bool) -> Option<CellId> {
        self.cells.iter().rev().map(|c| c.id).find(|&id| {
            ok(id)
                && self
                    .rect(id)
                    .is_some_and(|r| p.0 >= r.x && p.0 < r.x + r.w && p.1 >= r.y && p.1 < r.y + r.h)
        })
    }

    /// The cells shown, in drawing order.
    pub fn ids(&self) -> impl Iterator<Item = CellId> + '_ {
        self.cells.iter().map(|c| c.id)
    }

    /// Whether cell `id` is a Bento card.
    pub fn is_card(&self, id: CellId) -> bool {
        self.index(id).is_some_and(|i| self.cells[i].card.is_some())
    }

    /// The point `p` (DIP in the layer) in cell `id`'s card-local DIP (before its scale), and
    /// what the card draws that moves its controls. None when it is not a card.
    pub fn card_point(&self, id: CellId, p: (f32, f32)) -> Option<((f32, f32), bento::Shown)> {
        let cv = &self.cells[self.index(id)?];
        let card = cv.card.as_ref()?;
        let k = cv.shown_scale.max(0.01);
        Some((
            ((p.0 - cv.origin.0) / k, (p.1 - cv.origin.1) / k),
            card.shown(),
        ))
    }

    /// The artwork on the Now Playing card (None: its placeholder).
    pub fn set_card_art(&self, id: CellId, s: Option<&CompositionDrawingSurface>) -> Result<()> {
        match self.index(id).and_then(|i| self.cells[i].card.as_ref()) {
            Some(card) => card.set_art(s),
            None => Ok(()),
        }
    }

    /// Opens a sheet growing out of card `from` (or replaces the open one). The sheet's visuals
    /// are built here and released by `drop_sheet`.
    pub fn open_sheet(
        &mut self,
        shaper: &TextShaper,
        kind: SheetKind,
        from: CellId,
        env: &Env,
    ) -> Result<()> {
        self.drop_sheet()?;
        let Some((at, size)) = self.block(from) else {
            return Ok(());
        };
        let origin = bento::sheet_origin(at, kind.size(), env.work);
        let mut sheet = Sheet::new(
            &self.compositor,
            shaper,
            &self.palette,
            &self.brushes,
            kind,
            origin,
            env.dpi,
        )?;
        match &self.hint {
            Some(h) => self.root.Children()?.InsertBelow(&sheet.host.root, h)?,
            None => self.root.Children()?.InsertAtTop(&sheet.host.root)?,
        }
        let centre = (at.0 + size.w * 0.5, at.1 + size.h * 0.5);
        sheet.animate(
            &self.compositor,
            &self.palette,
            true,
            centre,
            env.dpi,
            env.animate,
        )?;
        self.sheet = Some(sheet);
        Ok(())
    }

    /// Starts the close animation (the visuals stay until `drop_sheet`); false when no sheet
    /// is open.
    pub fn close_sheet(&mut self, env: &Env) -> Result<bool> {
        let Some(s) = self.sheet.as_mut() else {
            return Ok(false);
        };
        if s.host.closing {
            return Ok(false);
        }
        let r = s.rect();
        let centre = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        s.animate(
            &self.compositor,
            &self.palette,
            false,
            centre,
            env.dpi,
            env.animate,
        )?;
        Ok(true)
    }

    /// Releases the sheet's visuals (after its close animation, on Trim, or when the layer
    /// goes).
    pub fn drop_sheet(&mut self) -> Result<()> {
        if let Some(s) = self.sheet.take() {
            self.root.Children()?.Remove(&s.host.root)?;
        }
        Ok(())
    }

    /// The open sheet (not closing): its kind, rectangle (layer DIP) and Reminders rows.
    pub fn sheet(&self) -> Option<(SheetKind, bento::R, usize)> {
        self.sheet
            .as_ref()
            .filter(|s| !s.host.closing)
            .map(|s| (s.kind, s.rect(), s.rows()))
    }

    pub fn sheet_media(&mut self, shaper: &TextShaper, d: &bento::MediaSheetData) -> Result<()> {
        match self.sheet.as_mut() {
            Some(s) => s.set_media(&self.compositor, shaper, &self.palette, d),
            None => Ok(()),
        }
    }

    pub fn sheet_reminders(&mut self, shaper: &TextShaper, d: &bento::RemSheetData) -> Result<()> {
        match self.sheet.as_mut() {
            Some(s) => s.set_reminders(shaper, d),
            None => Ok(()),
        }
    }

    pub fn sheet_art(&self, surface: Option<&CompositionDrawingSurface>) -> Result<()> {
        match &self.sheet {
            Some(s) => s.set_art(surface),
            None => Ok(()),
        }
    }
}

/// Room a scaled-down cell keeps from each work-area edge, DIP.
const FIT_MARGIN: f32 = 24.0;

/// The scale a cell is drawn at and the area its layout box is placed in. Its own scale, unless
/// its drawn bounds (the layout box plus `ink` of glyph overhang and shadow on each side, DIP
/// before scaling) would come closer than `FIT_MARGIN` to the work area's edges (a long weekday
/// at 200 %): then the largest scale that fits, placed so the ink keeps that margin. Pure.
fn fit_scale(scale: f32, block: Size, ink: f32, work: Rect) -> (f32, Rect) {
    let room = |extent: f32, len: f32| {
        if len > 0.0 {
            (extent - 2.0 * FIT_MARGIN).max(1.0) / (len + 2.0 * ink)
        } else {
            scale
        }
    };
    let fit = room(work.w, block.w).min(room(work.h, block.h));
    if scale <= fit {
        return (scale, work);
    }
    let k = fit.max(0.01);
    let inset = FIT_MARGIN + ink * k;
    let area = Rect {
        x: work.x + inset,
        y: work.y + inset,
        w: (work.w - 2.0 * inset).max(block.w * k),
        h: (work.h - 2.0 * inset).max(block.h * k),
    };
    (k, area)
}

impl Drop for WidgetLayer {
    fn drop(&mut self) {
        let _ = self.root.Children().and_then(|c| c.RemoveAll());
        let _ = self
            .target
            .SetRoot(None::<&windows::UI::Composition::Visual>);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scaled_cell_never_leaves_the_work_area() {
        let work = Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1040.0,
        };
        let small = Size { w: 400.0, h: 200.0 };
        assert_eq!(
            fit_scale(2.0, small, 10.0, work),
            (2.0, work),
            "fits: the user's scale"
        );
        // Too wide at 200 %: the ink (box plus 10 DIP each side) spans the width minus the
        // 24 DIP margins, and the box is placed inside that, centred.
        let wide = Size {
            w: 1060.0,
            h: 300.0,
        };
        let (k, room) = fit_scale(2.0, wide, 10.0, work);
        assert!(((wide.w + 20.0) * k - (1920.0 - 48.0)).abs() < 1e-2, "{k}");
        let (x, _) = textclock::top_left(
            textclock::Anchor { fx: 0.5, fy: 0.3 },
            Size {
                w: wide.w * k,
                h: wide.h * k,
            },
            room,
        );
        assert!(
            (x - 10.0 * k - FIT_MARGIN).abs() < 1e-2,
            "left ink edge at the margin: {x}"
        );
        assert!((x + wide.w * k + 10.0 * k - (1920.0 - FIT_MARGIN)).abs() < 1e-2);
        // An anchor at the far edge still keeps the margin.
        let (x, _) = textclock::top_left(
            textclock::Anchor { fx: 1.0, fy: 0.3 },
            Size {
                w: wide.w * k,
                h: wide.h * k,
            },
            room,
        );
        assert!(x + wide.w * k + 10.0 * k <= 1920.0 - FIT_MARGIN + 1e-2);
        let tall = Size { w: 300.0, h: 800.0 };
        let (k, _) = fit_scale(1.5, tall, 0.0, work);
        assert!((tall.h * k - (1040.0 - 48.0)).abs() < 1e-2);
        assert_eq!(fit_scale(1.0, Size { w: 0.0, h: 0.0 }, 0.0, work).0, 1.0);
    }
}
