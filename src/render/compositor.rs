//! Windows.UI.Composition hosted on the surface window (ARCHITECTURE §6.2, §8.1).
//!
//! Composition units on a DesktopWindowTarget are physical pixels; `Frame` is already in pixels.
//!
//! Tree (bottom to top):
//! ```text
//! root (offset and opacity carry the auto-hide tuck)
//!  ├ shadows x2, wide then tight (body-sized sprites; DropShadow masked by a live visual
//!  │         surface of a rounded-rect shape just inside the body, kept off-window)
//!  ├ noise source (off-window ShapeVisual, rendered into a visual surface for acrylic)
//!  └ island (offset = body origin)
//!      └ rect clip > corner/ear clips x4 (circle on the pill, squircle on the card)
//!          ├ stack (oversized by 2 px): backdrop x2, body, top sheen (relative size)
//!          ├ lens (window-sized swap chain, app/glass.rs)             the real glass; it draws
//!          │   its own rim, so stack, rim bands and stroke are hidden under it
//!          ├ rim bands (left, right, bottom, top)                     glass themes with `rim`
//!          ├ petals (`petals.rs`)                                     Sakura, animations on
//!          ├ text shadow (body-sized sprite; DropShadow masked by a live visual surface of
//!          │              the content container)                      themes with one
//!          ├ content (pill label, card; owned by `content.rs`)
//!          └ stroke visual: one continuous outline (lines + corner and ear arcs, 2 DIP wide,
//!            half clipped = 1 DIP inside) on a gentle vertical gradient, brightest along the
//!            top, `stroke_side` at mid-height, dimmest along the bottom
//! ```
//! The outline morphs by writing clip transforms, line end points, sizes and offsets (and, once
//! per transition, swapping the corner geometry between the two prebuilt curves); no geometry,
//! brush or visual is created after startup, and every glass material is built once.
//!
//! A theme switch is a set of key-frame animations that DWM runs (colours on the existing
//! brushes; a material change fades the incoming backdrop layer in above the outgoing one,
//! which is hidden when the fade ends). Nothing of it runs in our process after the call.

use std::cell::Cell;

use windows::core::{Interface, Result, HSTRING};
use windows::Foundation::TimeSpan;
use windows::System::DispatcherQueueController;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BLEND_MODE_LUMINOSITY, D2D1_COMPOSITE_MODE_PLUS, D2D1_COMPOSITE_MODE_SOURCE_OVER,
};
use windows::Win32::Graphics::Direct2D::ID2D1Factory1;
use windows::Win32::Graphics::Dxgi::IDXGISwapChain1;
use windows::Win32::System::WinRT::Composition::{ICompositorDesktopInterop, ICompositorInterop};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    BooleanKeyFrameAnimation, ColorKeyFrameAnimation, CompositionBackdropBrush, CompositionBrush,
    CompositionColorBrush, CompositionColorGradientStop, CompositionColorSpace,
    CompositionEffectBrush, CompositionGeometricClip, CompositionGeometry, CompositionLineGeometry,
    CompositionLinearGradientBrush, CompositionMappingMode, CompositionObject, CompositionPath,
    CompositionPathGeometry, CompositionRectangleGeometry, CompositionRoundedRectangleGeometry,
    CompositionSpriteShape, CompositionStretch, CompositionSurfaceBrush, CompositionVisualSurface,
    Compositor, ContainerVisual, DropShadow, ScalarKeyFrameAnimation, ShapeVisual, SpriteVisual,
    Visual,
};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

use super::effects::{self, Node};
use super::island::Frame;
use super::petals::Petals;
use super::shape::{self, corner_transform, ear_transform, Corner, Mode, OutlinePaths};
use super::theme::{material_slot, Recipe, Rgba, Theme, GLASS_BRIGHTNESS, THEMES};
use crate::platform::window::Window;

/// Widest rim band, DIP (ARCHITECTURE §8.1: 10 DIP rim falloff).
pub const RIM_DIP: f32 = 10.0;
/// Rim band width as a fraction of the shorter body side, so a 36 DIP pill gets a 5 DIP band
/// instead of a bevel.
const RIM_FRACTION: f32 = 0.14;
/// Rim falloff: mask opacity from the outer edge inwards, concentrated at the edge and kept low
/// so the sharper backdrop reads as a thin chromatic glint under the specular stroke rather
/// than a grey bevel.
const RIM_FALLOFF: [(f32, f32); 3] = [(0.0, 0.14), (0.3, 0.035), (1.0, 0.0)];
/// Static ambient elevation, (blur, offset down, opacity at the base `shadow_alpha`): a tight
/// contact shadow and a wide soft one. Blur radii never animate.
const SHADOW_TIGHT: (f32, f32, f32) = (4.0, 1.0, 0.18);
const SHADOW_WIDE: (f32, f32, f32) = (18.0, 6.0, 0.10);
/// The `shadow_alpha` the layer opacities above are given for.
const SHADOW_BASE: f32 = 0.35;
/// Theme cross-fade duration, in 100 ns units (200 ms).
const THEME_FADE: TimeSpan = TimeSpan {
    Duration: 2_000_000,
};
/// Text shadow under content: offset down and blur radius, DIP.
const TEXT_SHADOW_Y_DIP: f32 = 1.0;
const TEXT_SHADOW_BLUR_DIP: f32 = 3.0;
/// Per-branch blur of the rim: red, then green + blue.
const RIM_SIGMAS: [f32; 2] = [4.0, 8.0];
const RIM_CHANNELS: [[bool; 3]; 2] = [[true, false, false], [false, true, true]];
/// Noise dots per brightness level in the 64 px tile and their opacities: about 22 % of the
/// pixels at 9 % on average, i.e. a 2 % mean (ARCHITECTURE §8.2).
const NOISE_DOTS: usize = 300;
const NOISE_ALPHAS: [f32; 3] = [0.05, 0.09, 0.13];
/// Stack sprites extend this far past the rectangle clip so their own edges never coincide with
/// the clip's antialiased edge.
const OVERSIZE_PX: f32 = 2.0;
/// The shadow caster sits this far inside the body so its circular corners never peek out from
/// behind the continuous-curvature outline.
const SHADOW_INSET_PX: f32 = 1.5;

pub fn color(c: Rgba) -> Color {
    Color {
        A: c.a,
        R: c.r,
        G: c.g,
        B: c.b,
    }
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

fn mat(m: [f32; 6], dx: f32, dy: f32) -> Matrix3x2 {
    Matrix3x2 {
        M11: m[0],
        M12: m[1],
        M21: m[2],
        M22: m[3],
        M31: m[4] + dx,
        M32: m[5] + dy,
    }
}

const BLACK: Color = Color {
    A: 255,
    R: 0,
    G: 0,
    B: 0,
};

/// Dispatcher queue, compositor and desktop target. Dropped after every visual and brush
/// (ARCHITECTURE §4 rule 5).
pub struct Core {
    pub compositor: Compositor,
    pub root: ContainerVisual,
    target: DesktopWindowTarget,
    _queue: DispatcherQueueController,
}

impl Core {
    /// Must run on T0 after OleInitialize.
    pub fn new(surface: &Window) -> Result<Self> {
        let options = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        };
        // SAFETY: called once on T0, which already runs an STA and a message loop.
        let queue = unsafe { CreateDispatcherQueueController(options)? };
        crate::platform::window::allow_host_backdrop(surface);
        let compositor = Compositor::new()?;
        let interop: ICompositorDesktopInterop = compositor.cast()?;
        // SAFETY: the surface window is alive and outlives the target (App field order).
        let target = unsafe { interop.CreateDesktopWindowTarget(surface.hwnd(), true)? };
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        Ok(Self {
            compositor,
            root,
            target,
            _queue: queue,
        })
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.root.Children().and_then(|c| c.RemoveAll());
        let _ = self
            .target
            .SetRoot(None::<&windows::UI::Composition::Visual>);
    }
}

/// Shared colour brushes for content, rewritten on theme switch.
#[derive(Clone)]
pub struct RoleBrushes {
    pub text: CompositionColorBrush,
    pub text_secondary: CompositionColorBrush,
    pub accent: CompositionColorBrush,
    pub tile: CompositionColorBrush,
    /// Fill of neutral buttons (render/button.rs).
    pub button: CompositionColorBrush,
    /// 1 DIP outline of tiles (layered glass).
    pub tile_edge: CompositionColorBrush,
    pub divider: CompositionColorBrush,
}

/// A rectangle clip followed by four nested corner/ear clips.
struct ClipChain {
    rect_geom: CompositionRectangleGeometry,
    clips: [CompositionGeometricClip; 4],
    /// Innermost container: children of the chain go here.
    inner: ContainerVisual,
}

impl ClipChain {
    fn new(
        c: &Compositor,
        parent: &ContainerVisual,
        corner: &CompositionPathGeometry,
    ) -> Result<Self> {
        let rect = c.CreateContainerVisual()?;
        let rect_geom = c.CreateRectangleGeometry()?;
        rect.SetClip(&c.CreateGeometricClipWithGeometry(&rect_geom)?)?;
        parent.Children()?.InsertAtTop(&rect)?;
        let mut outer = rect;
        let mut clips = Vec::with_capacity(4);
        for _ in 0..4 {
            let v = c.CreateContainerVisual()?;
            let clip = c.CreateGeometricClipWithGeometry(corner)?;
            v.SetClip(&clip)?;
            outer.Children()?.InsertAtTop(&v)?;
            clips.push(clip);
            outer = v;
        }
        Ok(Self {
            rect_geom,
            clips: to4(clips)?,
            inner: outer,
        })
    }

    /// Ears on top in notch mode; `corner` (circle or squircle cutout) everywhere else.
    fn set_shape(
        &self,
        mode: Mode,
        corner: &CompositionPathGeometry,
        ear: &CompositionPathGeometry,
    ) -> Result<()> {
        let top = if mode == Mode::Notch { ear } else { corner };
        self.clips[0].SetGeometry(top)?;
        self.clips[1].SetGeometry(top)?;
        self.clips[2].SetGeometry(corner)?;
        self.clips[3].SetGeometry(corner)
    }

    /// Tick path: property writes only.
    fn apply(&self, f: &Frame) -> Result<()> {
        // The rectangle defines the straight sides, the bottom and (floating) the top; the
        // corner and ear clips cut the curves. In notch mode it extends above the window so
        // the ears reach the monitor edge.
        let (rx, ry, rw, rh) = match f.mode {
            Mode::Notch => (-f.ear, -f.h, f.w + 2.0 * f.ear, 2.0 * f.h),
            Mode::Floating => (0.0, 0.0, f.w, f.h),
        };
        self.rect_geom.SetOffset(v2(rx, ry))?;
        self.rect_geom.SetSize(v2(rw, rh))?;
        for (clip, m) in self.clips.iter().zip(clip_matrices(f)) {
            clip.SetTransformMatrix(mat(m, 0.0, 0.0))?;
        }
        Ok(())
    }
}

/// Transforms of the four clips for a frame, body-local pixels.
fn clip_matrices(f: &Frame) -> [[f32; 6]; 4] {
    let o = &f.corners;
    let (top_l, top_r) = match f.mode {
        Mode::Notch => (
            ear_transform(false, f.w, f.ear),
            ear_transform(true, f.w, f.ear),
        ),
        Mode::Floating => (
            corner_transform(Corner::TopLeft, f.w, f.h, o.top),
            corner_transform(Corner::TopRight, f.w, f.h, o.top),
        ),
    };
    [
        top_l,
        top_r,
        corner_transform(Corner::BottomLeft, f.w, f.h, o.bottom),
        corner_transform(Corner::BottomRight, f.w, f.h, o.bottom),
    ]
}

/// Rim band width for a frame, pixels: min(10 DIP, 14 % of the shorter side).
pub fn rim_width(f: &Frame) -> f32 {
    (RIM_DIP * f.scale)
        .min(RIM_FRACTION * f.w.min(f.h))
        .max(0.0)
}

/// Rim band rectangles (left, right, bottom, top) for a frame, body-local pixels: (x, y, w, h).
/// Pure. In notch mode the top band is empty (the top sits on the monitor edge).
pub fn rim_bands(f: &Frame) -> [(f32, f32, f32, f32); 4] {
    let b = rim_width(f);
    let top = if f.mode == Mode::Floating { b } else { 0.0 };
    [
        (0.0, 0.0, b, f.h),
        (f.w - b, 0.0, b, f.h),
        (0.0, f.h - b, f.w, b),
        (0.0, 0.0, f.w, top),
    ]
}

/// Shadow caster rectangle (x, y, w, h, radius) inside the body, body-local pixels. Pure. In
/// notch mode it extends above the body so its top corners are cut off square.
pub fn shadow_caster(f: &Frame) -> (f32, f32, f32, f32, f32) {
    let i = SHADOW_INSET_PX;
    let r = f.corners.bottom_radius().max(0.0);
    let w = (f.w - 2.0 * i).max(0.0);
    match f.mode {
        Mode::Notch => (i, -r, w, (f.h - i + r).max(0.0), r),
        Mode::Floating => (i, i, w, (f.h - 2.0 * i).max(0.0), r),
    }
}

/// Clearance above the window top for a tucked body (its rim and the tight shadow core), DIP.
/// The wide shadow and Mochi need no travel of their own: the root opacity is exactly 0 once the
/// slide ends, so the spring's easing is spent on pill motion people can see.
const TUCK_MARGIN_DIP: f32 = 8.0;

/// Root offset (y, pixels) for a frame: 0 revealed, the body above the window top tucked. Pure.
pub fn tuck_offset(f: &Frame) -> f32 {
    -(f.y0 + f.h + TUCK_MARGIN_DIP * f.scale) * f.tuck
}

/// The Liquid Glass rim: a sharper, channel-split backdrop in bands along the edges.
struct Rim {
    bands: [SpriteVisual; 4],
}

pub struct Scene {
    // Visuals first (drop order).
    shadow_visual: SpriteVisual,
    shadow: DropShadow,
    tight_visual: SpriteVisual,
    tight: DropShadow,
    shadow_geom: CompositionRoundedRectangleGeometry,
    shadow_source: ShapeVisual,
    shadow_surface: CompositionVisualSurface,
    noise_source: Option<(ShapeVisual, CompositionVisualSurface)>,
    island: ContainerVisual,
    chain: ClipChain,
    stack: ContainerVisual,
    /// Backdrop layers: a material change fades the incoming one in above the outgoing one.
    layers: [SpriteVisual; 2],
    /// Material slot (`theme::material_slot`) each layer shows; `None` = empty.
    layer_slot: [Option<usize>; 2],
    /// The layer showing the current theme's material.
    active: usize,
    rim: Rim,
    /// The real glass while a lens runs.
    lens: Option<SpriteVisual>,
    /// Content container (`content_parent`) and the shadow it casts on the material.
    content: ContainerVisual,
    /// Above the island and outside its clip, at the body origin: content that may reach past
    /// the outline (Mochi's feet hang below the pill).
    overlay: ContainerVisual,
    text_shadow_visual: SpriteVisual,
    text_shadow: DropShadow,
    text_surface: CompositionVisualSurface,
    text_shadow_on: bool,
    /// Sakura petals while that theme is active and Windows animations are on.
    petals: Option<Petals>,
    petal_path: CompositionPath,
    motion: bool,
    /// Last body size written by `apply` and the DPI scale, for petals built between frames.
    body_px: Cell<(f32, f32)>,
    scale: Cell<f32>,
    stroke_visual: ShapeVisual,
    lines: [CompositionLineGeometry; 4],
    line_shapes: [CompositionSpriteShape; 4],
    corner_arcs: [CompositionSpriteShape; 4],
    ear_arcs: [CompositionSpriteShape; 2],
    // Brushes.
    body: CompositionColorBrush,
    highlight_top: CompositionColorGradientStop,
    highlight_end: CompositionColorGradientStop,
    /// The outline's vertical gradient, top -> mid-height -> bottom: solid along the top line
    /// (and the notch ears) and the bottom line; the side lines span the body height in window
    /// pixels; the corner arcs fade from their edge towards the mid-height colour in the unit
    /// arc's space. Spans are written per frame so every piece meets its neighbours.
    stroke_top: CompositionColorBrush,
    stroke_bottom: CompositionColorBrush,
    edge_side: Grad<3>,
    arc_top: Grad<2>,
    arc_bottom: Grad<2>,
    /// Windows High Contrast: a solid rim, no sheen.
    hc: bool,
    tint: CompositionColorBrush,
    host: CompositionBackdropBrush,
    noise: Option<CompositionSurfaceBrush>,
    backdrops: [Option<CompositionEffectBrush>; THEMES.len()],
    pub roles: RoleBrushes,
    tweens: Tweens,
    // Geometry.
    corner_geom: CompositionPathGeometry,
    circle_geom: CompositionPathGeometry,
    corner_arc_geom: CompositionPathGeometry,
    circle_arc_geom: CompositionPathGeometry,
    ear_geom: CompositionPathGeometry,
    root: ContainerVisual,
    compositor: Compositor,
    mode: Mode,
    rim_on: bool,
    /// Corner curve the clips and arcs currently use.
    squircle: Cell<bool>,
}

/// The theme cross-fade animations, created once. Composition copies an animation when it is
/// started, so one object serves every target; the end key frame is rewritten before each
/// start and no start key frame is set, so each animation runs from the current value.
struct Tweens {
    color: ColorKeyFrameAnimation,
    scalar: ScalarKeyFrameAnimation,
    /// Visible until the end of the fade, then hidden, so a faded-out layer stops costing DWM.
    hide: BooleanKeyFrameAnimation,
}

impl Tweens {
    fn new(c: &Compositor) -> Result<Self> {
        let color = c.CreateColorKeyFrameAnimation()?;
        color.SetDuration(THEME_FADE)?;
        color.SetInterpolationColorSpace(CompositionColorSpace::Rgb)?;
        let scalar = c.CreateScalarKeyFrameAnimation()?;
        scalar.SetDuration(THEME_FADE)?;
        let hide = c.CreateBooleanKeyFrameAnimation()?;
        hide.SetDuration(THEME_FADE)?;
        hide.InsertKeyFrame(0.0, true)?;
        hide.InsertKeyFrame(1.0, false)?;
        Ok(Self {
            color,
            scalar,
            hide,
        })
    }
}

impl Scene {
    pub fn new(core: &Core, paths: &OutlinePaths, window_px: (f32, f32)) -> Result<Self> {
        let c = &core.compositor;
        let corner_geom = c.CreatePathGeometryWithPath(&paths.corner_cutout)?;
        let circle_geom = c.CreatePathGeometryWithPath(&paths.circle_cutout)?;
        let ear_geom = c.CreatePathGeometryWithPath(&paths.ear_clip)?;
        let corner_arc_geom = c.CreatePathGeometryWithPath(&paths.corner_arc)?;
        let circle_arc_geom = c.CreatePathGeometryWithPath(&paths.circle_arc)?;
        let ear_arc_geom = c.CreatePathGeometryWithPath(&paths.ear_arc)?;

        // Shadow. A LayerVisual with a DropShadow rendered its whole area opaque black on this
        // build, so a body-sized sprite casts the shadow, masked by a live visual surface of a
        // rounded rectangle just inside the body (the source shape lives off-window).
        let shadow_geom = c.CreateRoundedRectangleGeometry()?;
        let caster = c.CreateSpriteShapeWithGeometry(&shadow_geom)?;
        caster.SetFillBrush(&c.CreateColorBrushWithColor(BLACK)?)?;
        let shadow_source = c.CreateShapeVisual()?;
        shadow_source.Shapes()?.Append(&caster)?;
        shadow_source.SetOffset(v3(-100_000.0, -100_000.0))?;
        core.root.Children()?.InsertAtBottom(&shadow_source)?;
        let shadow_surface = c.CreateVisualSurface()?;
        shadow_surface.SetSourceVisual(&shadow_source)?;
        let shadow_mask = c.CreateSurfaceBrushWithSurface(&shadow_surface)?;
        shadow_mask.SetStretch(CompositionStretch::Fill)?;
        let shadow = c.CreateDropShadow()?;
        shadow.SetColor(BLACK)?;
        shadow.SetMask(&shadow_mask)?;
        let shadow_visual = c.CreateSpriteVisual()?;
        shadow_visual.SetBrush(&c.CreateColorBrushWithColor(Color::default())?)?;
        shadow_visual.SetShadow(&shadow)?;
        core.root.Children()?.InsertAtTop(&shadow_visual)?;
        let tight = c.CreateDropShadow()?;
        tight.SetColor(BLACK)?;
        tight.SetMask(&shadow_mask)?;
        let tight_visual = c.CreateSpriteVisual()?;
        tight_visual.SetBrush(&c.CreateColorBrushWithColor(Color::default())?)?;
        tight_visual.SetShadow(&tight)?;
        core.root.Children()?.InsertAtTop(&tight_visual)?;

        let island = c.CreateContainerVisual()?;
        core.root.Children()?.InsertAtTop(&island)?;
        let chain = ClipChain::new(c, &island, &circle_geom)?;

        let stack = c.CreateContainerVisual()?;
        chain.inner.Children()?.InsertAtTop(&stack)?;
        let relative = |v: &SpriteVisual| -> Result<()> {
            v.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
            stack.Children()?.InsertAtTop(v)
        };
        let layers = [c.CreateSpriteVisual()?, c.CreateSpriteVisual()?];
        for l in &layers {
            relative(l)?;
            l.SetIsVisible(false)?;
            l.SetOpacity(0.0)?;
        }
        let body = c.CreateColorBrush()?;
        let body_visual = c.CreateSpriteVisual()?;
        body_visual.SetBrush(&body)?;
        relative(&body_visual)?;
        let (highlight_brush, highlight_top, highlight_end) = fade(c, v2(0.0, 1.0))?;
        let highlight = c.CreateSpriteVisual()?;
        highlight.SetBrush(&highlight_brush)?;
        relative(&highlight)?;

        let host = c.CreateHostBackdropBrush()?;
        let rim = build_rim(c, &chain.inner, &host)?;

        // Stroke: inside the clip chain, 2 DIP wide; the outer half is clipped away.
        let stroke_top = c.CreateColorBrush()?;
        let stroke_bottom = c.CreateColorBrush()?;
        let edge_side = Grad::new(c, [0.0, 0.5, 1.0])?;
        let arc_top = Grad::new(c, [0.0, 1.0])?;
        let arc_bottom = Grad::new(c, [0.0, 1.0])?;
        let stroke_visual = c.CreateShapeVisual()?;
        stroke_visual.SetSize(v2(window_px.0, window_px.1))?;
        chain.inner.Children()?.InsertAtTop(&stroke_visual)?;
        let lines = [
            c.CreateLineGeometry()?,
            c.CreateLineGeometry()?,
            c.CreateLineGeometry()?,
            c.CreateLineGeometry()?,
        ];
        let shape = |g: &CompositionGeometry,
                     brush: &CompositionBrush,
                     non_scaling: bool|
         -> Result<CompositionSpriteShape> {
            let s = c.CreateSpriteShapeWithGeometry(g)?;
            s.SetStrokeBrush(brush)?;
            s.SetIsStrokeNonScaling(non_scaling)?;
            stroke_visual.Shapes()?.Append(&s)?;
            Ok(s)
        };
        let line_g: [CompositionGeometry; 4] = [
            lines[0].cast()?,
            lines[1].cast()?,
            lines[2].cast()?,
            lines[3].cast()?,
        ];
        let circle_g: CompositionGeometry = circle_arc_geom.cast()?;
        let ear_g: CompositionGeometry = ear_arc_geom.cast()?;
        // Lines: left, right, bottom, top. Corners: top-left, top-right, bottom-left,
        // bottom-right.
        let top_b: CompositionBrush = stroke_top.cast()?;
        let bottom_b: CompositionBrush = stroke_bottom.cast()?;
        let side_b: CompositionBrush = edge_side.brush.cast()?;
        let arc_top_b: CompositionBrush = arc_top.brush.cast()?;
        let arc_bottom_b: CompositionBrush = arc_bottom.brush.cast()?;
        let line_shapes = [
            shape(&line_g[0], &side_b, false)?,
            shape(&line_g[1], &side_b, false)?,
            shape(&line_g[2], &bottom_b, false)?,
            shape(&line_g[3], &top_b, false)?,
        ];
        let corner_arcs = [
            shape(&circle_g, &arc_top_b, true)?,
            shape(&circle_g, &arc_top_b, true)?,
            shape(&circle_g, &arc_bottom_b, true)?,
            shape(&circle_g, &arc_bottom_b, true)?,
        ];
        let ear_arcs = [shape(&ear_g, &top_b, true)?, shape(&ear_g, &top_b, true)?];

        // Content, and below it the text shadow: the same pattern as the body shadow (a
        // transparent sprite whose DropShadow is masked by a live visual surface of the content
        // container), because LayerVisual + DropShadow renders opaque black on this build.
        let content = c.CreateContainerVisual()?;
        chain
            .inner
            .Children()?
            .InsertBelow(&content, &stroke_visual)?;
        let text_surface = c.CreateVisualSurface()?;
        text_surface.SetSourceVisual(&content)?;
        let text_mask = c.CreateSurfaceBrushWithSurface(&text_surface)?;
        text_mask.SetStretch(CompositionStretch::Fill)?;
        let text_shadow = c.CreateDropShadow()?;
        text_shadow.SetColor(BLACK)?;
        text_shadow.SetOpacity(0.0)?;
        text_shadow.SetMask(&text_mask)?;
        let text_shadow_visual = c.CreateSpriteVisual()?;
        text_shadow_visual.SetBrush(&c.CreateColorBrushWithColor(Color::default())?)?;
        text_shadow_visual.SetShadow(&text_shadow)?;
        text_shadow_visual.SetIsVisible(false)?;
        text_shadow_visual.SetOpacity(0.0)?;
        chain
            .inner
            .Children()?
            .InsertBelow(&text_shadow_visual, &content)?;

        let overlay = c.CreateContainerVisual()?;
        island.Children()?.InsertAtTop(&overlay)?;

        let tint = c.CreateColorBrush()?;

        let roles = RoleBrushes {
            text: c.CreateColorBrush()?,
            text_secondary: c.CreateColorBrush()?,
            accent: c.CreateColorBrush()?,
            tile: c.CreateColorBrush()?,
            button: c.CreateColorBrush()?,
            tile_edge: c.CreateColorBrush()?,
            divider: c.CreateColorBrush()?,
        };

        let scene = Self {
            shadow_visual,
            shadow,
            tight_visual,
            tight,
            shadow_geom,
            shadow_source,
            shadow_surface,
            noise_source: None,
            island,
            chain,
            stack,
            layers,
            layer_slot: [None, None],
            active: 0,
            rim,
            lens: None,
            content,
            overlay,
            text_shadow_visual,
            text_shadow,
            text_surface,
            text_shadow_on: false,
            petals: None,
            petal_path: paths.petal.clone(),
            motion: true,
            body_px: Cell::new((0.0, 0.0)),
            scale: Cell::new(1.0),
            stroke_visual,
            lines,
            line_shapes,
            corner_arcs,
            ear_arcs,
            body,
            highlight_top,
            highlight_end,
            stroke_top,
            stroke_bottom,
            edge_side,
            arc_top,
            arc_bottom,
            hc: false,
            tint,
            host,
            noise: None,
            backdrops: Default::default(),
            roles,
            tweens: Tweens::new(c)?,
            corner_geom,
            circle_geom,
            corner_arc_geom,
            circle_arc_geom,
            ear_geom,
            root: core.root.clone(),
            compositor: c.clone(),
            mode: Mode::Notch,
            rim_on: false,
            squircle: Cell::new(false),
        };
        scene.apply_mode()?;
        Ok(scene)
    }

    /// Parent for content visuals: inside every clip, above the material and the text shadow,
    /// below the stroke.
    pub fn content_parent(&self) -> Result<ContainerVisual> {
        Ok(self.content.clone())
    }

    /// Parent for content the outline must not clip: above the island, body-local pixels.
    pub fn overlay_parent(&self) -> Result<ContainerVisual> {
        Ok(self.overlay.clone())
    }

    pub fn set_window_size(&self, px: (f32, f32), scale: f32) -> Result<()> {
        self.scale.set(scale);
        self.stroke_visual.SetSize(v2(px.0, px.1))?;
        for (s, (blur, dy, _)) in [(&self.shadow, SHADOW_WIDE), (&self.tight, SHADOW_TIGHT)] {
            s.SetBlurRadius(blur * scale)?;
            s.SetOffset(v3(0.0, dy * scale))?;
        }
        self.text_shadow
            .SetBlurRadius(TEXT_SHADOW_BLUR_DIP * scale)?;
        self.text_shadow
            .SetOffset(v3(0.0, TEXT_SHADOW_Y_DIP * scale))?;
        if let Some(p) = &self.petals {
            p.set_scale(scale)?;
        }
        let thickness = 2.0 * scale;
        for s in self
            .line_shapes
            .iter()
            .chain(&self.corner_arcs)
            .chain(&self.ear_arcs)
        {
            s.SetStrokeThickness(thickness)?;
        }
        Ok(())
    }

    pub fn set_mode(&mut self, mode: Mode) -> Result<()> {
        self.mode = mode;
        self.apply_mode()
    }

    fn apply_mode(&self) -> Result<()> {
        self.apply_shape()?;
        let notch = self.mode == Mode::Notch;
        let show = |s: &CompositionSpriteShape, brush: &CompositionBrush, visible: bool| {
            if visible {
                s.SetStrokeBrush(brush)
            } else {
                s.SetStrokeBrush(None::<&CompositionBrush>)
            }
        };
        let top: CompositionBrush = self.stroke_top.cast()?;
        let arc: CompositionBrush = self.arc_top.brush.cast()?;
        // Notch mode: the top edge sits on the monitor edge and carries no stroke.
        show(&self.corner_arcs[0], &arc, !notch)?;
        show(&self.corner_arcs[1], &arc, !notch)?;
        show(&self.ear_arcs[0], &top, notch)?;
        show(&self.ear_arcs[1], &top, notch)?;
        show(&self.line_shapes[3], &top, !notch)
    }

    /// Points the corner clips and arcs at the current curve. Property writes on existing
    /// objects (tick-safe); runs once per pill/card transition.
    fn apply_shape(&self) -> Result<()> {
        let (cut, arc) = if self.squircle.get() {
            (&self.corner_geom, &self.corner_arc_geom)
        } else {
            (&self.circle_geom, &self.circle_arc_geom)
        };
        self.chain.set_shape(self.mode, cut, &self.ear_geom)?;
        for s in &self.corner_arcs {
            s.SetGeometry(arc)?;
        }
        Ok(())
    }

    /// Builds the acrylic noise tile (ARCHITECTURE §8.2) as vector dots rendered by DWM into a
    /// visual surface, so no drawing device exists in this process. Startup only.
    pub fn build_noise(&mut self, factory: &ID2D1Factory1) -> Result<()> {
        let c = &self.compositor;
        let tile = shape::NOISE_TILE;
        let source = c.CreateShapeVisual()?;
        source.SetSize(v2(tile, tile))?;
        for (level, alpha) in shape::noise_dots(NOISE_DOTS).iter().zip(NOISE_ALPHAS) {
            let g = c.CreatePathGeometryWithPath(&shape::squares_path(factory, level)?)?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&c.CreateColorBrushWithColor(color(Rgba::hex(0xFFFFFF, alpha)))?)?;
            source.Shapes()?.Append(&s)?;
        }
        // Far outside the window: rendered into the visual surface, never shown.
        source.SetOffset(v3(-100_000.0, -100_000.0))?;
        self.root.Children()?.InsertAtBottom(&source)?;
        let surface = c.CreateVisualSurface()?;
        surface.SetSourceVisual(&source)?;
        surface.SetSourceSize(v2(tile, tile))?;
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.noise = Some(brush);
        self.noise_source = Some((source, surface));
        // A cached acrylic material built before the tile existed has no noise input. Slots
        // are theme indices, so the zip pairs each slot with the theme that names it.
        for (b, t) in self.backdrops.iter_mut().zip(THEMES.iter()) {
            if t.recipe == Recipe::Acrylic {
                *b = None;
            }
        }
        Ok(())
    }

    /// The acrylic noise tile, for the Settings window's material (the same tile, not a copy).
    pub fn noise_brush(&self) -> Option<CompositionSurfaceBrush> {
        self.noise.clone()
    }

    /// The material brush of a glass theme's slot, built on first use and cached (one per
    /// slot: themes that differ only in colours share it, the tint being a brush parameter).
    fn material(&mut self, slot: usize) -> Result<Option<CompositionEffectBrush>> {
        let t = &THEMES[slot];
        if !t.recipe.uses_backdrop() {
            return Ok(None);
        }
        if let Some(b) = &self.backdrops[slot] {
            return Ok(Some(b.clone()));
        }
        let brush = material_brush(
            &self.compositor,
            t.recipe,
            t.blur,
            t.saturation,
            &self.host,
            &self.tint,
            self.noise.as_ref(),
        )?;
        let Some(brush) = brush else {
            return Ok(None);
        };
        self.backdrops[slot] = Some(brush.clone());
        Ok(Some(brush))
    }

    /// Theme switch: moves every colour to the theme's and, if the material differs, fades
    /// the incoming backdrop layer in above the outgoing one. With `animate` (the island is
    /// shown and Windows animations are on) DWM runs it over 200 ms; otherwise it is instant.
    /// `transparency` is false when transparency effects are off, battery saver is on, or the
    /// session is remote (ARCHITECTURE §8.1 fallback). Not on the tick path.
    pub fn set_theme(&mut self, index: usize, transparency: bool, animate: bool) -> Result<()> {
        let index = index.min(THEMES.len() - 1);
        let t: &Theme = &THEMES[index];
        let glass = t.recipe.uses_backdrop() && transparency;
        let slot = if glass {
            Some(material_slot(index))
        } else {
            None
        };
        let material = match slot {
            Some(s) => self.material(s)?,
            None => None,
        };
        if self.layer_slot[self.active] != slot {
            let (old, new) = (self.active, 1 - self.active);
            if self.layer_slot[new] != slot {
                match &material {
                    Some(b) => self.layers[new].SetBrush(b)?,
                    None => self.layers[new].SetBrush(None::<&CompositionBrush>)?,
                }
                self.layer_slot[new] = slot;
            }
            // Incoming above outgoing: the outgoing layer stays opaque underneath until the
            // fade ends, so the sharp desktop never shows through mid-fade.
            let children = self.stack.Children()?;
            children.Remove(&self.layers[new])?;
            children.InsertAbove(&self.layers[new], &self.layers[old])?;
            self.fade_in(&self.layers[new], animate)?;
            self.hide_after_fade(&self.layers[old], animate)?;
            self.active = new;
        }
        let body = if t.recipe.uses_backdrop() && !transparency {
            t.fallback
        } else {
            t.body
        };
        self.paint(&self.body, body, animate)?;
        self.paint(&self.tint, t.tint, animate)?;
        // High Contrast: a solid opaque rim, no wash.
        let (edge, wash) = if self.hc {
            ([Rgba::hex(0xFFFFFF, 1.0); 3], 0.0)
        } else {
            ([t.stroke, t.stroke_side, t.stroke_bottom], t.highlight)
        };
        self.paint_stop(&self.highlight_top, Rgba::hex(0xFFFFFF, wash), animate)?;
        self.highlight_end.SetOffset(t.highlight_end)?;
        self.paint(&self.stroke_top, edge[0], animate)?;
        self.paint(&self.stroke_bottom, edge[2], animate)?;
        self.paint_grad(&self.edge_side, edge, animate)?;
        self.paint_grad(&self.arc_top, [edge[0], edge[1]], animate)?;
        self.paint_grad(&self.arc_bottom, [edge[2], edge[1]], animate)?;
        self.paint(&self.roles.text, t.text, animate)?;
        self.paint(&self.roles.text_secondary, t.text_secondary, animate)?;
        self.paint(&self.roles.accent, t.accent, animate)?;
        self.paint(&self.roles.tile, t.tile, animate)?;
        self.paint(&self.roles.button, t.button(), animate)?;
        self.paint(&self.roles.tile_edge, t.tile_edge, animate)?;
        self.paint(&self.roles.divider, t.text.with_alpha(0.20), animate)?;
        let k = t.shadow_alpha / SHADOW_BASE;
        self.opacity_to(&self.shadow.cast()?, SHADOW_WIDE.2 * k, animate)?;
        self.opacity_to(&self.tight.cast()?, SHADOW_TIGHT.2 * k, animate)?;
        let rim_on = t.rim && glass && self.lens.is_none();
        if rim_on != self.rim_on {
            self.rim_on = rim_on;
            for band in &self.rim.bands {
                if rim_on {
                    self.fade_in(band, animate)?;
                } else {
                    self.fade_out(band, animate)?;
                }
            }
        }
        self.set_text_shadow(t.text_shadow, animate)?;
        self.sync_petals(t.petals && glass)
    }

    /// Text shadow colour and strength; the layer is hidden on themes without one so DWM
    /// does not render the content twice for nothing.
    fn set_text_shadow(&mut self, c: Rgba, animate: bool) -> Result<()> {
        let opaque = c.with_alpha(1.0);
        if animate {
            self.color_to(&self.text_shadow.cast()?, opaque)?;
        } else {
            self.text_shadow.StopAnimation(&HSTRING::from("Color"))?;
            self.text_shadow.SetColor(color(opaque))?;
        }
        let on = c.a > 0;
        if on {
            self.opacity_to(&self.text_shadow.cast()?, f32::from(c.a) / 255.0, animate)?;
        }
        if on != self.text_shadow_on {
            self.text_shadow_on = on;
            if on {
                self.fade_in(&self.text_shadow_visual, animate)?;
            } else {
                self.fade_out(&self.text_shadow_visual, animate)?;
            }
        }
        Ok(())
    }

    /// Windows animations on or off (the petals go while off). Call `set_theme` after.
    pub fn set_motion(&mut self, on: bool) {
        self.motion = on;
    }

    /// Builds or drops the petals: present only while `want` and Windows animations are on.
    fn sync_petals(&mut self, want: bool) -> Result<()> {
        let want = want && self.motion;
        if want && self.petals.is_none() {
            let below: Visual = self.text_shadow_visual.cast()?;
            self.petals = Some(Petals::new(
                &self.compositor,
                &self.chain.inner,
                &below,
                &self.petal_path,
                self.body_px.get(),
                self.scale.get(),
            )?);
        } else if !want {
            self.petals = None;
        }
        Ok(())
    }

    /// A colour brush to `c`: animated from its current colour, or set.
    fn paint(&self, b: &CompositionColorBrush, c: Rgba, animate: bool) -> Result<()> {
        if animate {
            self.color_to(&b.cast()?, c)
        } else {
            b.StopAnimation(&HSTRING::from("Color"))?;
            b.SetColor(color(c))
        }
    }

    fn paint_grad<const N: usize>(&self, g: &Grad<N>, cs: [Rgba; N], animate: bool) -> Result<()> {
        for (s, c) in g.stops.iter().zip(cs) {
            self.paint_stop(s, c, animate)?;
        }
        Ok(())
    }

    /// Windows High Contrast on or off. Call `set_theme` after.
    pub fn set_high_contrast(&mut self, on: bool) {
        self.hc = on;
    }

    fn paint_stop(&self, s: &CompositionColorGradientStop, c: Rgba, animate: bool) -> Result<()> {
        if animate {
            self.color_to(&s.cast()?, c)
        } else {
            s.StopAnimation(&HSTRING::from("Color"))?;
            s.SetColor(color(c))
        }
    }

    fn color_to(&self, o: &CompositionObject, c: Rgba) -> Result<()> {
        self.tweens.color.InsertKeyFrame(1.0, color(c))?;
        o.StartAnimation(&HSTRING::from("Color"), &self.tweens.color)
    }

    /// The `Opacity` of a visual or the drop shadow to `v`: animated from its current value,
    /// or set (through the concrete type, as `CompositionObject` has no setter).
    fn opacity_to(&self, o: &CompositionObject, v: f32, animate: bool) -> Result<()> {
        let name = HSTRING::from("Opacity");
        o.StopAnimation(&name)?;
        if animate {
            self.tweens.scalar.InsertKeyFrame(1.0, v)?;
            o.StartAnimation(&name, &self.tweens.scalar)
        } else if let Ok(shadow) = o.cast::<DropShadow>() {
            shadow.SetOpacity(v)
        } else {
            o.cast::<Visual>()?.SetOpacity(v)
        }
    }

    /// Shows `v` and fades its opacity from 0 to 1.
    fn fade_in(&self, v: &impl Interface, animate: bool) -> Result<()> {
        let v: Visual = v.cast()?;
        v.StopAnimation(&HSTRING::from("IsVisible"))?;
        v.SetIsVisible(true)?;
        v.StopAnimation(&HSTRING::from("Opacity"))?;
        v.SetOpacity(0.0)?;
        self.opacity_to(&v.cast()?, 1.0, animate)
    }

    /// Fades `v` out and hides it when the fade ends.
    fn fade_out(&self, v: &impl Interface, animate: bool) -> Result<()> {
        let v: Visual = v.cast()?;
        self.opacity_to(&v.cast()?, 0.0, animate)?;
        self.hide_after_fade(&v, animate)
    }

    /// Keeps `v` as it is for the length of the fade, then hides it (opacity 0, so the next
    /// fade-in starts from nothing).
    fn hide_after_fade(&self, v: &impl Interface, animate: bool) -> Result<()> {
        let v: Visual = v.cast()?;
        let visible = HSTRING::from("IsVisible");
        v.StopAnimation(&visible)?;
        if animate {
            v.StartAnimation(&visible, &self.tweens.hide)
        } else {
            v.StopAnimation(&HSTRING::from("Opacity"))?;
            v.SetOpacity(0.0)?;
            v.SetIsVisible(false)
        }
    }

    /// Shows a lens's swap chain as the body's material: above the plain one, which hides once
    /// it is covered, together with the outline (the lens draws its own rim). `px`: the window.
    pub fn set_lens(&mut self, chain: &IDXGISwapChain1, px: (f32, f32), fade: bool) -> Result<()> {
        self.clear_lens()?;
        let brush = chain_brush(&self.compositor, chain)?;
        let v = self.compositor.CreateSpriteVisual()?;
        v.SetBrush(&brush)?;
        v.SetSize(v2(px.0, px.1))?;
        self.chain.inner.Children()?.InsertAbove(&v, &self.stack)?;
        self.fade_in(&v, fade)?;
        for old in self.under_lens()? {
            self.hide_after_fade(&old, fade)?;
        }
        self.rim_on = false;
        self.opacity_to(&self.stroke_visual.cast()?, 0.0, fade)?;
        self.lens = Some(v);
        Ok(())
    }

    /// The plain material again, at once (the lens is about to stop drawing).
    pub fn clear_lens(&mut self) -> Result<()> {
        let Some(v) = self.lens.take() else {
            return Ok(());
        };
        for old in self.under_lens()?.into_iter().take(1) {
            old.StopAnimation(&HSTRING::from("IsVisible"))?;
            old.StopAnimation(&HSTRING::from("Opacity"))?;
            old.SetOpacity(1.0)?;
            old.SetIsVisible(true)?;
        }
        self.opacity_to(&self.stroke_visual.cast()?, 1.0, false)?;
        self.chain.inner.Children()?.Remove(&v)?;
        v.SetBrush(None::<&CompositionBrush>)
    }

    /// What the lens covers: the plain material first, then its rim bands.
    fn under_lens(&self) -> Result<Vec<Visual>> {
        let mut all = vec![self.stack.cast()?];
        for b in &self.rim.bands {
            all.push(b.cast()?);
        }
        Ok(all)
    }

    /// Writes one frame. Tick path: property writes on existing objects only.
    pub fn apply(&self, f: &Frame) -> Result<()> {
        // Auto-hide: the root holds the shadows, the island and Mochi, so a tucked island
        // leaves no pixel on screen (offset past the window top and opacity 0).
        self.root.SetOffset(v3(0.0, tuck_offset(f)))?;
        self.root.SetOpacity(f.tuck_alpha)?;
        self.island.SetOffset(v3(f.x0, f.y0))?;
        self.chain.apply(f)?;

        for v in [&self.shadow_visual, &self.tight_visual] {
            v.SetOffset(v3(f.x0, f.y0))?;
            v.SetSize(v2(f.w, f.h))?;
        }
        self.text_shadow_visual.SetSize(v2(f.w, f.h))?;
        self.text_surface.SetSourceSize(v2(f.w, f.h))?;
        self.body_px.set((f.w, f.h));
        if let Some(p) = &self.petals {
            p.set_size(f.w, f.h)?;
        }
        self.shadow_source.SetSize(v2(f.w, f.h))?;
        self.shadow_surface.SetSourceSize(v2(f.w, f.h))?;
        let (x, y, w, h, r) = shadow_caster(f);
        self.shadow_geom.SetOffset(v2(x, y))?;
        self.shadow_geom.SetSize(v2(w, h))?;
        self.shadow_geom.SetCornerRadius(v2(r, r))?;

        let (sx, sw) = match f.mode {
            Mode::Notch => (-f.ear, f.w + 2.0 * f.ear),
            Mode::Floating => (0.0, f.w),
        };
        let o = OVERSIZE_PX;
        self.stack.SetOffset(v3(sx - o, -o))?;
        self.stack.SetSize(v2(sw + 2.0 * o, f.h + 2.0 * o))?;

        // Also while the rim fades out after a theme switch.
        for (band, (bx, by, bw, bh)) in self.rim.bands.iter().zip(rim_bands(f)) {
            band.SetOffset(v3(bx, by))?;
            band.SetSize(v2(bw, bh))?;
        }

        if let Some(l) = &self.lens {
            // The swap chain is the window, whatever the body does inside it.
            l.SetOffset(v3(-f.x0, -f.y0))?;
        }

        // Stroke: shape coordinates are window pixels (the shape visual sits at the window
        // origin so ears at negative body x are not cut off by its bounds).
        self.stroke_visual.SetOffset(v3(-f.x0, -f.y0))?;
        let (x, y) = (f.x0, f.y0);
        let o = &f.corners;
        if o.squircle != self.squircle.get() {
            self.squircle.set(o.squircle);
            self.apply_shape()?;
        }
        let (et, eb) = (o.top, o.bottom);
        let top = match f.mode {
            Mode::Notch => f.ear,
            Mode::Floating => et,
        };
        let seg = [
            ((x, y + top), (x, y + f.h - eb)),
            ((x + f.w, y + top), (x + f.w, y + f.h - eb)),
            ((x + eb, y + f.h), (x + f.w - eb, y + f.h)),
            ((x + et, y), (x + f.w - et, y)),
        ];
        for (g, (a, b)) in self.lines.iter().zip(seg) {
            g.SetStart(v2(a.0, a.1))?;
            g.SetEnd(v2(b.0, b.1))?;
        }
        // One vertical ramp over the body height: the side lines sample it in window pixels;
        // the arc brushes map in the unit arc's space (the shape transform scales it by the
        // corner extent and flips it for the bottom corners, so 0 is the top or bottom edge),
        // where mid-height lies at (h / 2) / extent. Every piece meets its neighbour's colour.
        let half = (f.h * 0.5).max(1.0);
        self.edge_side.span((0.0, y), (0.0, y + 2.0 * half))?;
        self.arc_top.span((0.0, 0.0), (0.0, half / et.max(1.0)))?;
        self.arc_bottom
            .span((0.0, 0.0), (0.0, half / eb.max(1.0)))?;
        let corners = [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ];
        for (s, corner) in self.corner_arcs.iter().zip(corners) {
            let e = match corner {
                Corner::TopLeft | Corner::TopRight => et,
                _ => eb,
            };
            let m = mat(corner_transform(corner, f.w, f.h, e), x, y);
            s.SetTransformMatrix(m)?;
        }
        for (i, right) in [false, true].into_iter().enumerate() {
            let m = mat(ear_transform(right, f.w, f.ear), x, y);
            self.ear_arcs[i].SetTransformMatrix(m)?;
        }
        Ok(())
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        self.petals = None;
        // Detach the tree before the fields drop so DWM stops referencing it.
        let _ = self.chain.inner.Children().and_then(|c| c.RemoveAll());
        let _ = self.stroke_visual.Shapes().and_then(|s| s.Clear());
        let _ = self.island.Children().and_then(|c| c.RemoveAll());
        let _ = self.shadow_source.Shapes().and_then(|s| s.Clear());
    }
}

/// A lens's swap chain as a brush, pixel for pixel from the top left.
pub fn chain_brush(c: &Compositor, chain: &IDXGISwapChain1) -> Result<CompositionSurfaceBrush> {
    let interop: ICompositorInterop = c.cast()?;
    // SAFETY: wraps a live composition swap chain in a surface that holds a reference.
    let surface = unsafe { interop.CreateCompositionSurfaceForSwapChain(chain)? };
    let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
    brush.SetStretch(CompositionStretch::None)?;
    brush.SetHorizontalAlignmentRatio(0.0)?;
    brush.SetVerticalAlignmentRatio(0.0)?;
    Ok(brush)
}

/// The rim (ARCHITECTURE §8.1 layers 3–4, adapted). The compositor rejects any transform of a
/// backdrop input ("Backdrop brushes cannot be transformed", E_INVALIDARG), so the lens
/// magnification and the per-channel scale cannot be built; three blurred branches exceed its
/// complexity limit ("Effect is too complex"); and a nine-grid brush stretches a visual-surface
/// source uniformly instead of nine-grid scaling it. What is built: a sharper backdrop than the
/// body's, split into red (blur 4) and green + blue (blur 8) and recombined additively so
/// colour fringes appear at backdrop edges, shown in four edge bands whose gradient masks fade
/// it out over 10 DIP. The bands overlap at the corners, where the rim is strongest.
/// The glass material of a recipe: host backdrop -> blur -> saturation, then the tint
/// (source-over for Liquid Glass; luminosity plus the noise tile for Acrylic). The one effect
/// graph the island and the Settings window share; `None` for an opaque recipe. `tint` is a
/// parameter, so recolouring it never rebuilds the brush. Not on the tick path.
pub fn material_brush(
    c: &Compositor,
    recipe: Recipe,
    blur: f32,
    saturation: f32,
    host: &CompositionBackdropBrush,
    tint: &CompositionColorBrush,
    noise: Option<&CompositionSurfaceBrush>,
) -> Result<Option<CompositionEffectBrush>> {
    let src = effects::param("Backdrop")?;
    let tint_in = effects::param("Tint")?;
    let blurred = effects::gaussian_blur("Blur", &src, blur, true)?;
    let graph = match recipe {
        Recipe::LiquidGlass => {
            let sat = effects::saturation("Sat", &blurred, saturation)?;
            let lit =
                effects::color_matrix("Lift", &sat, effects::brightness_matrix(GLASS_BRIGHTNESS))?;
            effects::composite("Glass", &[&lit, &tint_in], D2D1_COMPOSITE_MODE_SOURCE_OVER)?
        }
        Recipe::Acrylic => {
            let sat = effects::saturation("Sat", &blurred, saturation)?;
            // Measured: D2D blend input 0 acts as the top layer, so the tint goes first to
            // give the tint's luminosity with the backdrop's hue (ARCHITECTURE §8.2).
            let lum = effects::blend("Lum", &tint_in, &sat, D2D1_BLEND_MODE_LUMINOSITY)?;
            if noise.is_some() {
                let tile = effects::tile("Noise", &effects::param("NoiseTile")?)?;
                effects::composite("Acrylic", &[&lum, &tile], D2D1_COMPOSITE_MODE_SOURCE_OVER)?
            } else {
                lum
            }
        }
        Recipe::Solid => return Ok(None),
    };
    let factory = c.CreateEffectFactory(&graph.effect()?)?;
    let brush = factory.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("Backdrop"), host)?;
    brush.SetSourceParameter(&HSTRING::from("Tint"), tint)?;
    if let (Recipe::Acrylic, Some(n)) = (recipe, noise) {
        brush.SetSourceParameter(&HSTRING::from("NoiseTile"), n)?;
    }
    Ok(Some(brush))
}

fn build_rim(
    c: &Compositor,
    parent: &ContainerVisual,
    host: &CompositionBackdropBrush,
) -> Result<Rim> {
    let mut branches: Vec<Node> = Vec::with_capacity(RIM_SIGMAS.len());
    for (ch, sigma) in RIM_SIGMAS.iter().enumerate() {
        // Graphs must be trees: each branch reads its own parameter, all bound to the backdrop.
        let src = effects::param(&format!("Backdrop{ch}"))?;
        let blur = effects::gaussian_blur(&format!("RimBlur{ch}"), &src, *sigma, true)?;
        branches.push(effects::color_matrix(
            &format!("RimCm{ch}"),
            &blur,
            effects::channel_matrix(RIM_CHANNELS[ch]),
        )?);
    }
    let refs: Vec<&Node> = branches.iter().collect();
    let graph = effects::composite("RimSum", &refs, D2D1_COMPOSITE_MODE_PLUS)?;
    let factory = c.CreateEffectFactory(&graph.effect()?)?;
    let effect = factory.CreateBrush()?;
    for ch in 0..RIM_SIGMAS.len() {
        effect.SetSourceParameter(&HSTRING::from(format!("Backdrop{ch}")), host)?;
    }
    // Gradient direction per band: from the outer edge inwards.
    let directions = [
        (v2(0.0, 0.0), v2(1.0, 0.0)),
        (v2(1.0, 0.0), v2(0.0, 0.0)),
        (v2(0.0, 1.0), v2(0.0, 0.0)),
        (v2(0.0, 0.0), v2(0.0, 1.0)),
    ];
    // The bands keep their brush; theme switches show, hide and fade the band visuals.
    let mut bands = Vec::with_capacity(4);
    for (start, end) in directions {
        let mask = c.CreateLinearGradientBrush()?;
        mask.SetStartPoint(start)?;
        mask.SetEndPoint(end)?;
        for (offset, alpha) in RIM_FALLOFF {
            let stop = c.CreateColorGradientStopWithOffsetAndColor(
                offset,
                color(Rgba::hex(0xFFFFFF, alpha)),
            )?;
            mask.ColorStops()?.Append(&stop)?;
        }
        let brush = c.CreateMaskBrush()?;
        brush.SetSource(&effect)?;
        brush.SetMask(&mask)?;
        let band = c.CreateSpriteVisual()?;
        band.SetBrush(&brush)?;
        band.SetIsVisible(false)?;
        band.SetOpacity(0.0)?;
        parent.Children()?.InsertAtTop(&band)?;
        bands.push(band);
    }
    Ok(Rim { bands: to4(bands)? })
}

/// White fade along `end` (relative gradient from the origin): alpha set later on the first
/// stop, transparent from the second stop onwards (its offset is set per theme).
fn fade(
    c: &Compositor,
    end: Vector2,
) -> Result<(
    CompositionLinearGradientBrush,
    CompositionColorGradientStop,
    CompositionColorGradientStop,
)> {
    let b = c.CreateLinearGradientBrush()?;
    b.SetStartPoint(v2(0.0, 0.0))?;
    b.SetEndPoint(end)?;
    let first = c.CreateColorGradientStopWithOffsetAndColor(0.0, Color::default())?;
    let clear = Color {
        A: 0,
        R: 255,
        G: 255,
        B: 255,
    };
    let last = c.CreateColorGradientStopWithOffsetAndColor(1.0, clear)?;
    b.ColorStops()?.Append(&first)?;
    b.ColorStops()?.Append(&last)?;
    Ok((b, first, last))
}

/// The Liquid Glass edge for a fixed rounded rectangle (the Settings window), the island's
/// recipe on brushes mapped to the shape's bounds: the continuous outline
/// on its vertical gradient (top, mid-height, bottom) and the top wash. Built once; `paint`
/// rewrites the stop colours.
pub struct GlassEdge {
    pub rim: CompositionLinearGradientBrush,
    rim_stops: [CompositionColorGradientStop; 3],
    pub wash: CompositionLinearGradientBrush,
    wash_stops: [CompositionColorGradientStop; 2],
}

impl GlassEdge {
    pub fn new(c: &Compositor) -> Result<Self> {
        let rim = Grad::relative(c, [0.0, 0.5, 1.0], v2(0.0, 1.0))?;
        let wash = Grad::relative(c, [0.0, 1.0], v2(0.0, 1.0))?;
        Ok(Self {
            rim: rim.brush,
            rim_stops: rim.stops,
            wash: wash.brush,
            wash_stops: wash.stops,
        })
    }

    /// `t`'s outline and wash; High Contrast: a solid opaque rim and no wash.
    /// Not on the tick path.
    pub fn paint(&self, t: &Theme, hc: bool) -> Result<()> {
        self.paint_rim(t, [t.stroke, t.stroke_side, t.stroke_bottom], hc)
    }

    /// `t`'s wash with its own outline ramp (top, mid-height, bottom). Not on the tick path.
    pub fn paint_rim(&self, t: &Theme, ramp: [Rgba; 3], hc: bool) -> Result<()> {
        let clear = Rgba::hex(0xFFFFFF, 0.0);
        let (ramp, wash) = if hc {
            ([Rgba::hex(0xFFFFFF, 1.0); 3], 0.0)
        } else {
            (ramp, t.highlight)
        };
        for (s, c) in self.rim_stops.iter().zip(ramp) {
            s.SetColor(color(c))?;
        }
        self.wash_stops[0].SetColor(color(Rgba::hex(0xFFFFFF, wash)))?;
        self.wash_stops[1].SetColor(color(clear))?;
        self.wash_stops[1].SetOffset(t.highlight_end)
    }
}

/// A linear gradient brush in absolute coordinates whose stop colours a theme switch rewrites.
struct Grad<const N: usize> {
    brush: CompositionLinearGradientBrush,
    stops: [CompositionColorGradientStop; N],
}

impl<const N: usize> Grad<N> {
    fn new(c: &Compositor, offsets: [f32; N]) -> Result<Self> {
        let brush = c.CreateLinearGradientBrush()?;
        brush.SetMappingMode(CompositionMappingMode::Absolute)?;
        let mut stops = Vec::with_capacity(N);
        for o in offsets {
            let s = c.CreateColorGradientStopWithOffsetAndColor(o, Color::default())?;
            brush.ColorStops()?.Append(&s)?;
            stops.push(s);
        }
        let stops = stops
            .try_into()
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_UNEXPECTED))?;
        Ok(Self { brush, stops })
    }

    /// Mapped to the shape's bounds instead, from the top left towards `end`.
    fn relative(c: &Compositor, offsets: [f32; N], end: Vector2) -> Result<Self> {
        let g = Self::new(c, offsets)?;
        g.brush.SetMappingMode(CompositionMappingMode::Relative)?;
        g.brush.SetStartPoint(v2(0.0, 0.0))?;
        g.brush.SetEndPoint(end)?;
        Ok(g)
    }

    /// Tick path: two property writes.
    fn span(&self, from: (f32, f32), to: (f32, f32)) -> Result<()> {
        self.brush.SetStartPoint(v2(from.0, from.1))?;
        self.brush.SetEndPoint(v2(to.0, to.1))
    }
}

fn to4<T>(v: Vec<T>) -> Result<[T; 4]> {
    v.try_into()
        .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_UNEXPECTED))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(mode: Mode, w: f32, h: f32, r: f32) -> Frame {
        let o = shape::outline(mode, w, h, r, 15.0);
        Frame {
            mode,
            scale: 1.5,
            x0: 75.0,
            y0: if mode == Mode::Notch { 0.0 } else { 12.0 },
            w,
            h,
            corners: o,
            ear: 15.0,
            pill_opacity: 0.0,
            alert: 0.0,
            card_opacity: 1.0,
            view_opacity: {
                let mut v = [0.0; crate::render::card::TAB_COUNT];
                v[0] = 1.0;
                v
            },
            view_shift: [0.0; crate::render::card::TAB_COUNT],
            dot_x: 0.0,
            sliders: [0.0; crate::render::island::SLIDERS],
            segment: 0.0,
            tuck: 0.0,
            tuck_alpha: 1.0,
            lyric: 0.0,
            lead: 0.0,
        }
    }

    #[test]
    fn tucked_root_clears_the_window_top() {
        let mut f = frame(Mode::Floating, 300.0, 54.0, 27.0);
        assert_eq!(tuck_offset(&f), 0.0);
        f.tuck = 1.0;
        // Body bottom plus the margin end above y = 0.
        assert!(tuck_offset(&f) + f.y0 + f.h + TUCK_MARGIN_DIP * f.scale <= 0.0);
        f.tuck = 0.5;
        assert!(tuck_offset(&f) < 0.0);
    }

    #[test]
    fn tuck_offset_follows_the_tween_samples() {
        let f0 = frame(Mode::Floating, 300.0, 54.0, 27.0);
        let d = f0.y0 + f0.h + TUCK_MARGIN_DIP * f0.scale;
        for (p, x) in [
            (0.0, 0.0),
            (0.25, 0.15625),
            (0.5, 0.5),
            (0.75, 0.84375),
            (1.0, 1.0),
        ] {
            let mut f = f0;
            f.tuck = crate::render::tuck::tween_x(0.0, p);
            assert!((tuck_offset(&f) + d * x).abs() < 1e-3, "offset at {p}");
        }
    }

    #[test]
    fn rim_bands_hug_the_edges_and_skip_the_notch_top() {
        let f = frame(Mode::Notch, 630.0, 312.0, 42.0);
        let b = rim_bands(&f);
        assert_eq!(b[0], (0.0, 0.0, 15.0, 312.0));
        assert_eq!(b[1], (615.0, 0.0, 15.0, 312.0));
        assert_eq!(b[2], (0.0, 297.0, 630.0, 15.0));
        assert_eq!(b[3].3, 0.0, "no top band in notch mode");
        let g = frame(Mode::Floating, 630.0, 312.0, 42.0);
        assert_eq!(rim_bands(&g)[3], (0.0, 0.0, 630.0, 15.0));
        // A compact pill (36 DIP at 150 %) gets a band of 14 % of its height, about 5 DIP.
        let p = frame(Mode::Floating, 300.0, 54.0, 27.0);
        let w = rim_width(&p);
        assert!((w - 0.14 * 54.0).abs() < 1e-4, "{w}");
        assert!(rim_bands(&p)
            .iter()
            .all(|r| r.2 >= 0.0 && r.3 >= 0.0 && r.3 <= 54.0));
    }

    #[test]
    fn shadow_caster_stays_inside_the_body() {
        for mode in [Mode::Notch, Mode::Floating] {
            let f = frame(mode, 630.0, 312.0, 42.0);
            let (x, y, w, h, r) = shadow_caster(&f);
            assert!(x >= 0.0 && x + w <= f.w);
            assert!(y + h <= f.h);
            // Its circular corner never pokes outside the continuous-curvature corner.
            let mut pts = [(0.0f32, 0.0f32); shape::REGION_POINTS];
            let n = shape::outline_points(f.w, f.h, &f.corners, &mut pts);
            let body: Vec<(f32, f32)> = pts[..n].to_vec();
            let (cx, cy) = (x + r, y + h - r);
            // The straight edge just above the arc (where the squircle already curves inwards).
            for k in 0..=16 {
                let p = (x, y + h - r - r * k as f32 / 16.0);
                assert!(
                    inside(p, &body),
                    "{mode:?} caster edge point {p:?} outside the body"
                );
            }
            for k in 0..=16 {
                let a = std::f32::consts::FRAC_PI_2 * (1.0 + k as f32 / 16.0);
                let p = (cx + r * a.cos(), cy + r * a.sin());
                let p = (p.0, p.1.min(f.h));
                assert!(
                    inside(p, &body),
                    "{mode:?} caster point {p:?} outside the body"
                );
            }
        }
    }

    fn inside(p: (f32, f32), poly: &[(f32, f32)]) -> bool {
        let mut c = false;
        let mut j = poly.len() - 1;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[j]);
            if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
                c = !c;
            }
            j = i;
        }
        c
    }
}
