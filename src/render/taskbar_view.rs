//! The dock's content (ARCHITECTURE §9.15): a rounded body near the bottom edge with Start,
//! search, the apps with their real icons, the tray, quick settings and the clock. Its own
//! window and composition target; layout and hit-testing are pure. The window is as wide as the
//! dock can get, so the body grows, shrinks and moves its icons with DWM animations: the frame
//! clock stays parked.

use windows::core::{h, Interface, Result, HSTRING};
use windows::Foundation::{IReference, PropertyValue, TimeSpan};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain1;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBrush, CompositionColorBrush, CompositionDrawingSurface, CompositionEasingFunction,
    CompositionRoundedRectangleGeometry, CompositionStretch, CompositionSurfaceBrush, Compositor,
    ContainerVisual, ICompositionAnimationBase, ImplicitAnimationCollection, ShapeVisual,
    SpriteVisual, Visual,
};
use windows_numerics::{Vector2, Vector3};

use super::button::{Highlight, Spot};
use super::card::Rect;
use super::compositor::{chain_brush, color, RoleBrushes};
use super::content::TextItem;
use super::text::{styles, TextShaper};
use super::theme::Rgba;
use crate::modules::taskbar::MAX_DOCK;
use crate::platform::window::Window;

/// Body height, DIP.
pub const BAR_H: f32 = 52.0;
/// Air under the body and above it (to a maximised window), DIP.
pub const GAP_BOTTOM: f32 = 8.0;
const GAP_TOP: f32 = 4.0;
/// Strip of the monitor the dock keeps for itself, DIP.
pub const STRIP_H: f32 = GAP_TOP + BAR_H + GAP_BOTTOM;
/// The label with the name of what the pointer is on, and the room above the strip for it, DIP.
const LABEL_H: f32 = 26.0;
const LABEL_PAD: f32 = 11.0;
const LABEL_GAP: f32 = 6.0;
pub const LABEL_ROOM: f32 = 32.0;
const LABEL_MS: i64 = 130;
/// The window's height, DIP: the strip with the label's room above it.
pub const WINDOW_H: f32 = LABEL_ROOM + STRIP_H;
pub const RADIUS: f32 = 18.0;
const SLOT: f32 = 44.0;
/// Icon edge, DIP.
const ICON: f32 = 30.0;
/// An icon under the pointer grows this much, and shrinks this much when pressed.
const LIFT: f32 = 1.14;
const PRESS: f32 = 0.92;
const PAD: f32 = 6.0;
const DIVIDER: f32 = 11.0;
const CLOCK_W: f32 = 80.0;
/// Free monitor width kept on each side of the widest dock, DIP.
const SIDE: f32 = 12.0;
const MOVE_MS: i64 = 340;
const ENTER_MS: i64 = 460;
/// The auto-hiding dock slides out and back in.
pub const TUCK_MS: i64 = 260;
const RETURN_MS: i64 = 320;
/// How long after a change the body may still be moving.
pub const SETTLE_MS: u32 = MOVE_MS as u32 + 60;
/// Muted tints (the Web tab's palette family).
const TINTS: [u32; 8] = [
    0x5B8DEF, 0x47B39D, 0xE0805B, 0xB46FD6, 0xD6B341, 0x5BB7E0, 0xE05B8D, 0x8DA05B,
];

/// Icon edge to decode, px: sharp while it is lifted too.
pub fn icon_px(scale: f32) -> u32 {
    (ICON * LIFT * scale).ceil().clamp(16.0, 128.0) as u32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockTarget {
    Start,
    Search,
    App(usize),
    Tray,
    Quick,
    Clock,
}

/// Every target with its left edge and width along the body for this many apps, and the body's
/// width, DIP. Pure.
pub fn layout(apps: usize) -> (Vec<(DockTarget, f32, f32)>, f32) {
    let mut x = PAD;
    let mut out = Vec::with_capacity(5 + apps);
    let mut put = |t, x: &mut f32, w: f32| {
        out.push((t, *x, w));
        *x += w;
    };
    put(DockTarget::Start, &mut x, SLOT);
    put(DockTarget::Search, &mut x, SLOT);
    if apps > 0 {
        x += DIVIDER;
        for i in 0..apps {
            put(DockTarget::App(i), &mut x, SLOT);
        }
    }
    x += DIVIDER;
    put(DockTarget::Tray, &mut x, SLOT * 0.75);
    put(DockTarget::Quick, &mut x, SLOT);
    put(DockTarget::Clock, &mut x, CLOCK_W);
    (out, x + PAD)
}

/// Most apps a dock on a monitor `w` DIP wide has room for. Pure.
pub fn fits(w: f32) -> usize {
    let one = layout(1).1;
    let room = ((w - 2.0 * SIDE - one) / SLOT).floor().max(0.0) as usize;
    (1 + room).min(MAX_DOCK)
}

/// The window's width for that monitor, DIP. Pure.
pub fn window_width(monitor_w: f32) -> f32 {
    layout(fits(monitor_w)).1 + 2.0 * SIDE
}

/// The body in a window `w` DIP wide. Pure.
pub fn body(w: f32, apps: usize) -> Rect {
    let bw = layout(apps).1;
    Rect {
        x: (w - bw) * 0.5,
        y: LABEL_ROOM + GAP_TOP,
        w: bw,
        h: BAR_H,
    }
}

/// The label's rectangle over a target whose middle is at `cx`, for a text `text_w` wide in a
/// window `w` wide, DIP: over its target, but never cut by the window. Pure.
pub fn label_rect(cx: f32, text_w: f32, w: f32) -> Rect {
    let lw = (text_w + 2.0 * LABEL_PAD).min(w);
    Rect {
        x: (cx - lw * 0.5).clamp(0.0, w - lw),
        y: LABEL_ROOM + GAP_TOP - LABEL_GAP - LABEL_H,
        w: lw,
        h: LABEL_H,
    }
}

/// The target under a window point (DIP). Targets are as tall as the body. Pure.
pub fn dock_hit(p: (f32, f32), w: f32, apps: usize) -> Option<DockTarget> {
    let b = body(w, apps);
    if p.1 < b.y || p.1 >= b.y + b.h {
        return None;
    }
    let x = p.0 - b.x;
    layout(apps)
        .0
        .into_iter()
        .find(|(_, l, w)| x >= *l && x < l + w)
        .map(|(t, ..)| t)
}

/// A monogram and its tint for a name. Pure.
pub fn monogram(name: &str) -> (String, u32) {
    let letter = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".into());
    let h = name.to_lowercase().bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    (letter, TINTS[(h % TINTS.len() as u32) as usize])
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

fn span(ms: i64) -> TimeSpan {
    TimeSpan {
        Duration: ms * 10_000,
    }
}

/// One app as the dock draws it.
pub struct DockItem<'a> {
    pub key: &'a str,
    pub name: &'a str,
    pub icon: Option<&'a CompositionDrawingSurface>,
    pub running: bool,
    pub active: bool,
}

/// Everything `set` draws from.
pub struct DockLook<'a> {
    pub scale: f32,
    /// Window width, DIP.
    pub window_w: f32,
    pub apps: &'a [DockItem<'a>],
    pub clock: &'a str,
    pub date: &'a str,
    pub motion: bool,
}

/// An app's place: it keeps its visuals for as long as the app stays, so it slides when others
/// come and go.
struct Slot {
    key: String,
    root: ContainerVisual,
    icon: SpriteVisual,
    brush: CompositionSurfaceBrush,
    has_icon: bool,
    tile: ShapeVisual,
    tile_geom: CompositionRoundedRectangleGeometry,
    tile_fill: CompositionColorBrush,
    letter: TextItem,
    dot: ShapeVisual,
    dot_geom: CompositionRoundedRectangleGeometry,
    lift: f32,
}

pub struct TaskbarView {
    _target: DesktopWindowTarget,
    c: Compositor,
    root: ContainerVisual,
    /// Clipped to the body: the plain material, or the lens over it.
    glass: ContainerVisual,
    material: SpriteVisual,
    lens: Option<SpriteVisual>,
    clip: CompositionRoundedRectangleGeometry,
    rim: ShapeVisual,
    rim_geom: CompositionRoundedRectangleGeometry,
    /// Everything on the glass; its origin is the body's left top.
    items: ContainerVisual,
    slots: Vec<Slot>,
    dividers: ShapeVisual,
    divider_geoms: [CompositionRoundedRectangleGeometry; 2],
    logo: ShapeVisual,
    logo_geoms: Vec<CompositionRoundedRectangleGeometry>,
    glyphs: [TextItem; 3],
    clock: TextItem,
    date: TextItem,
    light: Highlight,
    /// Offset and opacity changes of places glide; `None` while motion is off.
    glide: ImplicitAnimationCollection,
    ease: CompositionEasingFunction,
    text: CompositionColorBrush,
    drawn: Option<(Rect, f32)>,
    label: Label,
}

/// The name over what the pointer is on.
struct Label {
    root: ContainerVisual,
    shape: ShapeVisual,
    geom: CompositionRoundedRectangleGeometry,
    text: TextItem,
    shown: bool,
}

impl Label {
    fn new(c: &Compositor, parent: &ContainerVisual, ink: &CompositionColorBrush) -> Result<Self> {
        let root = c.CreateContainerVisual()?;
        let shape = c.CreateShapeVisual()?;
        let geom = c.CreateRoundedRectangleGeometry()?;
        let body = c.CreateSpriteShapeWithGeometry(&geom)?;
        let fill = c.CreateColorBrush()?;
        fill.SetColor(color(Rgba::hex(0x17171A, 0.96)))?;
        body.SetFillBrush(&fill)?;
        let line = c.CreateColorBrush()?;
        line.SetColor(color(Rgba::hex(0xFFFFFF, 0.16)))?;
        body.SetStrokeBrush(&line)?;
        shape.Shapes()?.Append(&body)?;
        root.Children()?.InsertAtTop(&shape)?;
        let text = TextItem::new(c, &root, ink, styles::SECONDARY)?;
        root.SetOpacity(0.0)?;
        parent.Children()?.InsertAtTop(&root)?;
        Ok(Self {
            root,
            shape,
            geom,
            text,
            shown: false,
        })
    }
}

const SEARCH: usize = 0;
const TRAY: usize = 1;
const QUICK: usize = 2;
const GLYPHS: [&str; 3] = ["\u{E721}", "\u{E70E}", "\u{E9E9}"];

impl TaskbarView {
    /// `window` must outlive the view (the app drops the view first).
    pub fn new(c: &Compositor, window: &Window, roles: &RoleBrushes) -> Result<Self> {
        let interop: ICompositorDesktopInterop = c.cast()?;
        // SAFETY: a live window owned by the app, which drops this view before the window.
        let target = unsafe { interop.CreateDesktopWindowTarget(window.hwnd(), true)? };
        let root = c.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let ease: CompositionEasingFunction = c
            .CreateCubicBezierEasingFunction(v2(0.22, 1.0), v2(0.3, 1.0))?
            .cast()?;
        let glide = c.CreateImplicitAnimationCollection()?;
        let offset = c.CreateVector3KeyFrameAnimation()?;
        offset.SetTarget(h!("Offset"))?;
        offset.InsertExpressionKeyFrameWithEasingFunction(1.0, h!("this.FinalValue"), &ease)?;
        offset.SetDuration(span(MOVE_MS))?;
        glide.Insert(h!("Offset"), &offset.cast::<ICompositionAnimationBase>()?)?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.SetTarget(h!("Opacity"))?;
        fade.InsertExpressionKeyFrame(1.0, h!("this.FinalValue"))?;
        fade.SetDuration(span(180))?;
        glide.Insert(h!("Opacity"), &fade.cast::<ICompositionAnimationBase>()?)?;

        let glass = c.CreateContainerVisual()?;
        let clip = c.CreateRoundedRectangleGeometry()?;
        glass.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        root.Children()?.InsertAtTop(&glass)?;
        let material = c.CreateSpriteVisual()?;
        // The island's solid fallback body: near-black at 92 % (ARCHITECTURE §8.1).
        let fill = c.CreateColorBrush()?;
        fill.SetColor(color(Rgba::hex(0x0B0B0D, 0.92)))?;
        material.SetBrush(&fill)?;
        glass.Children()?.InsertAtTop(&material)?;
        let rim = c.CreateShapeVisual()?;
        let rim_geom = c.CreateRoundedRectangleGeometry()?;
        let stroke = c.CreateSpriteShapeWithGeometry(&rim_geom)?;
        let line = c.CreateColorBrush()?;
        line.SetColor(color(Rgba::hex(0xFFFFFF, 0.14)))?;
        stroke.SetStrokeBrush(&line)?;
        rim.Shapes()?.Append(&stroke)?;
        root.Children()?.InsertAtTop(&rim)?;
        let items = c.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&items)?;
        let light = Highlight::new(c, &items)?;

        let dividers = c.CreateShapeVisual()?;
        let divider = || -> Result<CompositionRoundedRectangleGeometry> {
            let g = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&roles.divider)?;
            dividers.Shapes()?.Append(&s)?;
            Ok(g)
        };
        let divider_geoms = [divider()?, divider()?];
        items.Children()?.InsertAtTop(&dividers)?;
        // Four tiles: the icon font has no Windows logo.
        let logo = c.CreateShapeVisual()?;
        let mut logo_geoms = Vec::with_capacity(4);
        for _ in 0..4 {
            let g = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&roles.text)?;
            logo.Shapes()?.Append(&s)?;
            logo_geoms.push(g);
        }
        items.Children()?.InsertAtTop(&logo)?;
        let glyph = || TextItem::new(c, &items, &roles.text, styles::ICON);
        let label = Label::new(c, &root, &roles.text)?;
        let me = Self {
            label,
            _target: target,
            c: c.clone(),
            glyphs: [glyph()?, glyph()?, glyph()?],
            clock: TextItem::new(c, &items, &roles.text, styles::PILL)?,
            date: TextItem::new(c, &items, &roles.text, styles::TIME)?,
            text: roles.text.clone(),
            root,
            glass,
            material,
            lens: None,
            clip,
            rim,
            rim_geom,
            items,
            slots: Vec::with_capacity(MAX_DOCK),
            dividers,
            divider_geoms,
            logo,
            logo_geoms,
            light,
            glide,
            ease,
            drawn: None,
        };
        me.date.visual().SetOpacity(0.72)?;
        Ok(me)
    }

    fn slot(&self, key: &str) -> Result<Slot> {
        let c = &self.c;
        let root = c.CreateContainerVisual()?;
        let tile = c.CreateShapeVisual()?;
        let tile_geom = c.CreateRoundedRectangleGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&tile_geom)?;
        let tile_fill = c.CreateColorBrush()?;
        shape.SetFillBrush(&tile_fill)?;
        tile.Shapes()?.Append(&shape)?;
        root.Children()?.InsertAtTop(&tile)?;
        let letter = TextItem::new(c, &root, &self.text, styles::TITLE)?;
        let icon = c.CreateSpriteVisual()?;
        let brush = c.CreateSurfaceBrush()?;
        brush.SetStretch(CompositionStretch::Fill)?;
        icon.SetBrush(&brush)?;
        root.Children()?.InsertAtTop(&icon)?;
        let dot = c.CreateShapeVisual()?;
        let dot_geom = c.CreateRoundedRectangleGeometry()?;
        let s = c.CreateSpriteShapeWithGeometry(&dot_geom)?;
        s.SetFillBrush(&self.text)?;
        dot.Shapes()?.Append(&s)?;
        dot.SetOpacity(0.0)?;
        root.Children()?.InsertAtTop(&dot)?;
        self.items.Children()?.InsertAtTop(&root)?;
        Ok(Slot {
            key: key.to_owned(),
            root,
            icon,
            brush,
            has_icon: false,
            tile,
            tile_geom,
            tile_fill,
            letter,
            dot,
            dot_geom,
            lift: 1.0,
        })
    }

    /// The real glass under the dock's content, or the plain material again.
    pub fn set_lens(&mut self, chain: Option<&IDXGISwapChain1>, fade: bool) -> Result<()> {
        if let Some(old) = self.lens.take() {
            self.glass.Children()?.Remove(&old)?;
            old.SetBrush(None::<&CompositionBrush>)?;
        }
        let on = chain.is_some();
        if let Some(chain) = chain {
            let v = self.c.CreateSpriteVisual()?;
            v.SetBrush(&chain_brush(&self.c, chain)?)?;
            v.SetSize(self.glass.Size()?)?;
            self.glass.Children()?.InsertAtTop(&v)?;
            if fade {
                let a = self.c.CreateScalarKeyFrameAnimation()?;
                a.InsertKeyFrame(0.0, 0.0)?;
                a.InsertKeyFrame(1.0, 1.0)?;
                a.SetDuration(span(220))?;
                v.StartAnimation(h!("Opacity"), &a)?;
            }
            self.lens = Some(v);
        }
        // The lens draws its own rim.
        self.rim.SetOpacity(if on { 0.0 } else { 1.0 })
    }

    /// The dock rises from the edge.
    pub fn enter(&self, scale: f32) -> Result<()> {
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrame(0.0, v3(0.0, (STRIP_H * scale).round()))?;
        a.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, 0.0), &self.ease)?;
        a.SetDuration(span(ENTER_MS))?;
        self.root.StartAnimation(h!("Offset"), &a)
    }

    /// The auto-hiding dock slides past the edge (`away`) or comes back from where it is.
    pub fn slide(&self, away: bool, scale: f32, motion: bool) -> Result<()> {
        let y = if away { (STRIP_H * scale).round() } else { 0.0 };
        self.root.StopAnimation(h!("Offset"))?;
        if !motion {
            return self.root.SetOffset(v3(0.0, y));
        }
        let a = self.c.CreateVector3KeyFrameAnimation()?;
        a.InsertKeyFrameWithEasingFunction(1.0, v3(0.0, y), &self.ease)?;
        a.SetDuration(span(if away { TUCK_MS } else { RETURN_MS }))?;
        self.root.StartAnimation(h!("Offset"), &a)
    }

    /// Shows `name` over `t` (with `apps` apps in the dock), or no label. Returns the label's
    /// rectangle, window px `[l, t, r, b]`.
    pub fn name(
        &mut self,
        shaper: &TextShaper,
        what: Option<(DockTarget, &str)>,
        apps: usize,
        motion: bool,
    ) -> Result<Option<[i32; 4]>> {
        let Some((b, s)) = self.drawn else {
            return Ok(None);
        };
        let place = what.and_then(|(t, name)| {
            let (_, x, w) = layout(apps).0.into_iter().find(|(p, ..)| *p == t)?;
            Some((name, b.x + x + w * 0.5))
        });
        let l = &mut self.label;
        let to = if place.is_some() { 1.0 } else { 0.0 };
        let mut rect = None;
        if let Some((name, cx)) = place {
            l.text.set(shaper, name, s)?;
            let r = label_rect(cx, l.text.width(), 2.0 * b.x + b.w);
            let size = v2((r.w * s).round(), (r.h * s).round());
            let at = v3((r.x * s).round(), (r.y * s).round());
            l.root.SetSize(size)?;
            l.shape.SetSize(size)?;
            l.geom.SetOffset(v2(0.5, 0.5))?;
            l.geom.SetSize(v2(size.X - 1.0, size.Y - 1.0))?;
            l.geom.SetCornerRadius(v2(size.Y * 0.5, size.Y * 0.5))?;
            l.text.center(r.w * 0.5, r.h * 0.5, s)?;
            // From one target to the next it glides; a fresh one starts in place.
            l.root
                .SetImplicitAnimations((motion && l.shown).then_some(&self.glide))?;
            l.root.SetOffset(at)?;
            rect = Some([
                at.X as i32,
                at.Y as i32,
                (at.X + size.X) as i32,
                (at.Y + size.Y) as i32,
            ]);
        }
        l.shown = place.is_some();
        l.root.SetImplicitAnimations(None)?;
        l.root.StopAnimation(h!("Opacity"))?;
        if motion {
            let a = self.c.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrame(1.0, to)?;
            a.SetDuration(span(LABEL_MS))?;
            l.root.StartAnimation(h!("Opacity"), &a)?;
        } else {
            l.root.SetOpacity(to)?;
        }
        Ok(rect)
    }

    /// A size or offset of a geometry, gliding there.
    fn shape_to(
        &self,
        g: &CompositionRoundedRectangleGeometry,
        r: (Vector2, Vector2),
        glide: bool,
    ) -> Result<()> {
        for (name, to) in [("Offset", r.0), ("Size", r.1)] {
            let name = HSTRING::from(name);
            g.StopAnimation(&name)?;
            if glide {
                let a = self.c.CreateVector2KeyFrameAnimation()?;
                a.InsertKeyFrameWithEasingFunction(1.0, to, &self.ease)?;
                a.SetDuration(span(MOVE_MS))?;
                g.StartAnimation(&name, &a)?;
            } else if name == *h!("Offset") {
                g.SetOffset(to)?;
            } else {
                g.SetSize(to)?;
            }
        }
        Ok(())
    }

    /// Lays the dock out and fills it. Not from the tick.
    pub fn set(&mut self, shaper: &TextShaper, look: &DockLook<'_>) -> Result<()> {
        let s = look.scale;
        let apps = &look.apps[..look.apps.len().min(MAX_DOCK)];
        let (places, _) = layout(apps.len());
        let b = body(look.window_w, apps.len());
        let first = self.drawn.is_none_or(|(_, scale)| scale != s);
        let moved = self.drawn != Some((b, s));
        let glide = look.motion && !first;
        let anims = look.motion.then_some(&self.glide);
        if moved {
            let window = v2((look.window_w * s).round(), (WINDOW_H * s).round());
            for v in [
                self.root.cast::<Visual>()?,
                self.glass.cast()?,
                self.material.cast()?,
                self.rim.cast()?,
            ] {
                v.SetSize(window)?;
            }
            if let Some(l) = &self.lens {
                l.SetSize(window)?;
            }
            let (at, size) = (
                v2((b.x * s).round(), b.y * s),
                v2((b.w * s).round(), b.h * s),
            );
            let r = v2(RADIUS * s, RADIUS * s);
            self.clip.SetCornerRadius(r)?;
            self.rim_geom.SetCornerRadius(r)?;
            self.shape_to(&self.clip, (at, size), glide)?;
            let inner = (v2(at.X + 0.5, at.Y + 0.5), v2(size.X - 1.0, size.Y - 1.0));
            self.shape_to(&self.rim_geom, inner, glide)?;
            self.items.SetImplicitAnimations(anims.filter(|_| glide))?;
            self.items
                .SetOffset(v3((b.x * s).round(), (b.y * s).round()))?;
            self.items.SetSize(size)?;
            self.dividers.SetSize(size)?;
        }
        let cy = BAR_H * 0.5;
        // Places first: a place whose app went fades out and is dropped.
        let gone: Vec<usize> = (0..self.slots.len())
            .rev()
            .filter(|&i| apps.iter().all(|a| a.key != self.slots[i].key))
            .collect();
        for i in gone {
            let old = self.slots.remove(i);
            self.items.Children()?.Remove(&old.root)?;
        }
        for (i, a) in apps.iter().enumerate() {
            let x = places[2 + i].1;
            let at = v3((x * s).round(), 0.0);
            let known = self.slots.iter().position(|p| p.key == a.key);
            let n = match known {
                Some(n) => n,
                None => {
                    let slot = self.slot(a.key)?;
                    slot.root.SetOffset(at)?;
                    if look.motion && !first {
                        let grow = self.c.CreateVector3KeyFrameAnimation()?;
                        let v = |k: f32| Vector3 { X: k, Y: k, Z: 1.0 };
                        grow.InsertKeyFrame(0.0, v(0.4))?;
                        grow.InsertKeyFrameWithEasingFunction(1.0, v(1.0), &self.ease)?;
                        grow.SetDuration(span(MOVE_MS))?;
                        slot.root.StartAnimation(h!("Scale"), &grow)?;
                    }
                    self.slots.push(slot);
                    self.slots.len() - 1
                }
            };
            let ease = &self.ease;
            let slot = &mut self.slots[n];
            slot.root.SetImplicitAnimations(anims)?;
            slot.root.SetOffset(at)?;
            slot.root.SetSize(v2(SLOT * s, BAR_H * s))?;
            slot.root
                .SetCenterPoint(v3(SLOT * 0.5 * s, BAR_H * 0.5 * s))?;
            slot.fill(shaper, a, s, cy, (ease, &self.c, look.motion))?;
        }
        let x_of = |t: DockTarget| {
            places
                .iter()
                .find(|(p, ..)| *p == t)
                .map_or(0.0, |(_, x, w)| x + w * 0.5)
        };
        let tile = 7.5;
        let gap = 1.6;
        self.logo.SetSize(v2(SLOT * s, BAR_H * s))?;
        let mid = x_of(DockTarget::Start);
        for (i, g) in self.logo_geoms.iter().enumerate() {
            let (col, row) = ((i % 2) as f32, (i / 2) as f32);
            let at = |k: f32| (k - 1.0) * tile + (k - 0.5) * gap;
            g.SetOffset(v2(
                ((mid + at(col)) * s).round(),
                ((cy + at(row)) * s).round(),
            ))?;
            g.SetSize(v2((tile * s).round(), (tile * s).round()))?;
            g.SetCornerRadius(v2(1.4 * s, 1.4 * s))?;
        }
        for (i, t) in [
            (SEARCH, DockTarget::Search),
            (TRAY, DockTarget::Tray),
            (QUICK, DockTarget::Quick),
        ] {
            let g = &mut self.glyphs[i];
            g.set(shaper, GLYPHS[i], s)?;
            g.visual().SetImplicitAnimations(anims.filter(|_| glide))?;
            g.center(x_of(t), cy, s)?;
        }
        let x = x_of(DockTarget::Clock);
        for (item, text, y) in [
            (&mut self.clock, look.clock, cy - 8.0),
            (&mut self.date, look.date, cy + 9.0),
        ] {
            item.set(shaper, text, s)?;
            item.visual()
                .SetImplicitAnimations(anims.filter(|_| glide))?;
            item.center(x, y, s)?;
        }
        let ends = [
            (!apps.is_empty()).then(|| x_of(DockTarget::Search) + (SLOT + DIVIDER) * 0.5),
            Some(x_of(DockTarget::Tray) - SLOT * 0.375 - DIVIDER * 0.5),
        ];
        for (g, x) in self.divider_geoms.iter().zip(ends) {
            let Some(x) = x else {
                g.SetSize(v2(0.0, 0.0))?;
                continue;
            };
            let at = v2((x * s).round(), ((cy - 11.0) * s).round());
            self.shape_to(g, (at, v2(s.round().max(1.0), 22.0 * s)), glide)?;
        }
        self.drawn = Some((b, s));
        Ok(())
    }

    /// The pointer is over `t` (with this many apps in the dock), pressed or not.
    pub fn point(&mut self, t: Option<DockTarget>, pressed: bool, keys: &[&str]) -> Result<()> {
        let Some((_, s)) = self.drawn else {
            return Ok(());
        };
        let spot = t.and_then(|t| {
            let (places, _) = layout(keys.len());
            let (_, x, w) = places.into_iter().find(|(p, ..)| *p == t)?;
            Some(Spot {
                rect: Rect {
                    x: x + 1.0,
                    y: 5.0,
                    w: w - 2.0,
                    h: BAR_H - 10.0,
                },
                radius: 12.0,
                light: false,
            })
        });
        self.light.set(spot, pressed, s)?;
        let over = match t {
            Some(DockTarget::App(i)) => keys.get(i).copied(),
            _ => None,
        };
        for slot in &mut self.slots {
            let k = match over == Some(slot.key.as_str()) {
                true if pressed => PRESS,
                true => LIFT,
                false => 1.0,
            };
            if k != slot.lift {
                slot.lift = k;
                let a = self.c.CreateSpringScalarAnimation()?;
                let to: IReference<f32> = PropertyValue::CreateSingle(k)?.cast()?;
                a.SetFinalValue(&to)?;
                a.SetDampingRatio(0.62)?;
                a.SetPeriod(span(46))?;
                for axis in [h!("Scale.X"), h!("Scale.Y")] {
                    slot.icon.StartAnimation(axis, &a)?;
                    slot.tile.StartAnimation(axis, &a)?;
                }
            }
        }
        Ok(())
    }
}

impl Slot {
    fn fill(
        &mut self,
        shaper: &TextShaper,
        a: &DockItem<'_>,
        s: f32,
        cy: f32,
        (ease, c, motion): (&CompositionEasingFunction, &Compositor, bool),
    ) -> Result<()> {
        let edge = (ICON * s).round();
        // A little above the middle: the dot stands under it.
        let at = v3(
            ((SLOT * s - edge) * 0.5).round(),
            ((cy - 1.5) * s - edge * 0.5).round(),
        );
        let mid = v3(edge * 0.5, edge * 0.5);
        self.icon.SetSize(v2(edge, edge))?;
        self.icon.SetOffset(at)?;
        self.icon.SetCenterPoint(mid)?;
        self.tile.SetSize(v2(edge, edge))?;
        self.tile.SetOffset(at)?;
        self.tile.SetCenterPoint(mid)?;
        if let Some(sf) = a.icon {
            self.brush.SetSurface(sf)?;
        }
        self.has_icon = a.icon.is_some();
        let plain = if self.has_icon { 0.0 } else { 1.0 };
        self.tile.SetOpacity(plain)?;
        self.letter.visual().SetOpacity(plain)?;
        if !self.has_icon {
            let (letter, tint) = monogram(a.name);
            self.tile_fill.SetColor(color(Rgba::hex(tint, 0.7)))?;
            self.tile_geom.SetSize(v2(edge, edge))?;
            self.tile_geom.SetCornerRadius(v2(8.0 * s, 8.0 * s))?;
            self.letter.set(shaper, &letter, s)?;
            self.letter.center(SLOT * 0.5, cy - 1.5, s)?;
        }
        // Running: a dot; in front: a short line.
        let w = if a.active { 14.0 } else { 4.0 };
        let h = 3.5;
        self.dot.SetSize(v2(SLOT * s, BAR_H * s))?;
        self.dot_geom
            .SetCornerRadius(v2(h * 0.5 * s, h * 0.5 * s))?;
        let (o, z) = (
            v2((SLOT - w) * 0.5 * s, (BAR_H - 7.0) * s),
            v2(w * s, h * s),
        );
        for (name, to) in [(h!("Offset"), o), (h!("Size"), z)] {
            if motion && self.dot.Opacity()? > 0.0 {
                let k = c.CreateVector2KeyFrameAnimation()?;
                k.InsertKeyFrameWithEasingFunction(1.0, to, ease)?;
                k.SetDuration(span(MOVE_MS))?;
                self.dot_geom.StartAnimation(name, &k)?;
            } else {
                self.dot_geom.StopAnimation(name)?;
                if name == h!("Offset") {
                    self.dot_geom.SetOffset(to)?;
                } else {
                    self.dot_geom.SetSize(to)?;
                }
            }
        }
        self.dot.SetOpacity(match (a.running, a.active) {
            (false, _) => 0.0,
            (true, false) => 0.62,
            (true, true) => 1.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_target_is_hit_where_it_is_drawn() {
        for apps in [0, 1, 7, MAX_DOCK] {
            let w = 1400.0;
            let b = body(w, apps);
            let (places, bw) = layout(apps);
            assert_eq!(b.w, bw);
            assert_eq!(places.len(), 5 + apps);
            for (t, x, tw) in places {
                assert!(x >= PAD && x + tw <= bw - PAD + 0.01, "{t:?}");
                for dx in [0.5, tw - 0.5] {
                    let p = (b.x + x + dx, b.y + 20.0);
                    assert_eq!(dock_hit(p, w, apps), Some(t));
                }
            }
            assert_eq!(dock_hit((b.x + 20.0, b.y - 1.0), w, apps), None);
            assert_eq!(dock_hit((b.x + 20.0, b.y + BAR_H), w, apps), None);
            assert_eq!(dock_hit((b.x - 2.0, b.y + 20.0), w, apps), None);
        }
    }

    #[test]
    fn the_widest_dock_fits_its_monitor() {
        for w in [640.0, 1024.0, 1280.0, 2560.0] {
            let n = fits(w);
            assert!((1..=MAX_DOCK).contains(&n));
            assert!(window_width(w) <= w, "{w}: {n} apps");
            assert!(body(window_width(w), n).x >= SIDE - 0.01);
        }
        assert!(fits(1280.0) > 12);
        assert_eq!(fits(4000.0), MAX_DOCK);
    }

    #[test]
    fn a_label_stands_over_its_target_inside_the_window() {
        let r = label_rect(400.0, 60.0, 900.0);
        assert_eq!(r.x + r.w * 0.5, 400.0);
        assert!(r.y >= 0.0 && r.y + r.h < body(900.0, 3).y);
        assert_eq!(label_rect(20.0, 200.0, 900.0).x, 0.0);
        let r = label_rect(890.0, 200.0, 900.0);
        assert_eq!(r.x + r.w, 900.0);
    }

    #[test]
    fn monograms() {
        assert_eq!(monogram("chrome").0, "C");
        assert_eq!(monogram("  7zip").0, "7");
        assert_eq!(monogram("").0, "?");
        assert_eq!(monogram("Code").1, monogram("code").1);
    }
}
