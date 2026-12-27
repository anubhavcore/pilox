//! An agent's progress, drawn: a thin bar in its Agents row and a small ring beside the pill's
//! clock. Both show the agent's own steps when it keeps a list, and otherwise only that it
//! works (a moving piece, never a made-up share). DWM runs every motion; nothing here wakes the
//! frame clock.

use windows::core::{h, Interface, Result};
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionEasingFunction, CompositionEllipseGeometry,
    CompositionGeometry, CompositionLineGeometry, CompositionSpriteShape, CompositionStrokeCap,
    Compositor, ContainerVisual, ScalarKeyFrameAnimation, ShapeVisual,
};
use windows_numerics::{Vector2, Vector3};

use super::compositor::RoleBrushes;
use crate::modules::agents::Progress;

/// Bar thickness, DIP.
pub const BAR_H: f32 = 3.0;
/// The pill's ring, DIP.
pub const RING: f32 = 14.0;
const RING_STROKE: f32 = 2.0;
/// The moving piece's share of the bar or ring.
const PIECE: f32 = 0.28;
const MOVE_MS: i64 = 420;
const SWEEP_MS: i64 = 1500;
const TURN_MS: i64 = 1100;

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn ms(n: i64) -> TimeSpan {
    TimeSpan {
        Duration: n * 10_000,
    }
}

/// The animations every bar and ring shares, made once.
pub struct Motion {
    to: ScalarKeyFrameAnimation,
    ease: CompositionEasingFunction,
    head: ScalarKeyFrameAnimation,
    tail: ScalarKeyFrameAnimation,
    turn: ScalarKeyFrameAnimation,
}

impl Motion {
    pub fn new(c: &Compositor) -> Result<Self> {
        let ease: CompositionEasingFunction = c
            .CreateCubicBezierEasingFunction(v2(0.22, 1.0), v2(0.36, 1.0))?
            .cast()?;
        let glide: CompositionEasingFunction = c
            .CreateCubicBezierEasingFunction(v2(0.45, 0.0), v2(0.55, 1.0))?
            .cast()?;
        let line: CompositionEasingFunction = c.CreateLinearEasingFunction()?.cast()?;
        let looped = |keys: &[(f32, f32)], e: &CompositionEasingFunction, t: i64| {
            let a = c.CreateScalarKeyFrameAnimation()?;
            for &(at, v) in keys {
                a.InsertKeyFrameWithEasingFunction(at, v, e)?;
            }
            a.SetDuration(ms(t))?;
            a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
            Ok::<_, windows::core::Error>(a)
        };
        let to = c.CreateScalarKeyFrameAnimation()?;
        to.SetDuration(ms(MOVE_MS))?;
        Ok(Self {
            to,
            ease,
            // The head leaves first and the tail follows, so the piece stretches as it goes.
            head: looped(&[(0.0, 0.0), (0.7, 1.0), (1.0, 1.0)], &glide, SWEEP_MS)?,
            tail: looped(&[(0.0, 0.0), (0.3, 0.0), (1.0, 1.0)], &glide, SWEEP_MS)?,
            turn: looped(&[(0.0, 0.0), (1.0, 360.0)], &line, TURN_MS)?,
        })
    }

    /// `TrimEnd` of `g` to `v`: glides from where it is, or is set.
    fn trim_to(&self, g: &CompositionGeometry, v: f32, animate: bool) -> Result<()> {
        g.StopAnimation(h!("TrimEnd"))?;
        if !animate {
            return g.SetTrimEnd(v);
        }
        self.to
            .InsertKeyFrameWithEasingFunction(1.0, v, &self.ease)?;
        g.StartAnimation(h!("TrimEnd"), &self.to)
    }
}

/// What a bar or ring was last told (`None`: hidden).
type Shown = Option<(Progress, bool)>;

pub struct Bar {
    track: CompositionLineGeometry,
    fill: CompositionLineGeometry,
    shapes: [CompositionSpriteShape; 2],
    shown: Shown,
}

impl Bar {
    pub fn new(c: &Compositor, into: &ShapeVisual, roles: &RoleBrushes) -> Result<Self> {
        let track = c.CreateLineGeometry()?;
        let fill = c.CreateLineGeometry()?;
        let a = c.CreateSpriteShapeWithGeometry(&track)?;
        let b = c.CreateSpriteShapeWithGeometry(&fill)?;
        a.SetStrokeBrush(&roles.divider)?;
        b.SetStrokeBrush(&roles.accent)?;
        for s in [&a, &b] {
            s.SetStrokeStartCap(CompositionStrokeCap::Round)?;
            s.SetStrokeEndCap(CompositionStrokeCap::Round)?;
            into.Shapes()?.Append(s)?;
        }
        let bar = Self {
            track,
            fill,
            shapes: [a, b],
            shown: None,
        };
        bar.hide()?;
        Ok(bar)
    }

    /// From (x, y) DIP, `w` DIP long; `y` is the bar's middle.
    pub fn place(&self, x: f32, y: f32, w: f32, s: f32) -> Result<()> {
        let r = BAR_H * 0.5;
        for g in [&self.track, &self.fill] {
            g.SetStart(v2((x + r) * s, y * s))?;
            g.SetEnd(v2((x + w - r) * s, y * s))?;
        }
        for sh in &self.shapes {
            sh.SetStrokeThickness(BAR_H * s)?;
        }
        Ok(())
    }

    fn hide(&self) -> Result<()> {
        for sh in &self.shapes {
            sh.SetScale(v2(0.0, 0.0))?;
        }
        Ok(())
    }

    /// `p` None hides the bar and stops its motion. `motion` off: no loops, no glide.
    pub fn set(&mut self, m: &Motion, p: Option<Progress>, motion: bool) -> Result<()> {
        let next = p.map(|p| (p, motion));
        if next == self.shown {
            return Ok(());
        }
        let was = std::mem::replace(&mut self.shown, next);
        let g: CompositionGeometry = self.fill.cast()?;
        if !matches!(p, Some(Progress::Working)) || !motion {
            g.StopAnimation(h!("TrimStart"))?;
            g.SetTrimStart(0.0)?;
        }
        let Some(p) = p else {
            g.StopAnimation(h!("TrimEnd"))?;
            return self.hide();
        };
        self.shapes[0].SetScale(v2(1.0, 1.0))?;
        // A bar at nothing shows only its track (a round cap would leave a dot).
        let some = p.share() != Some(0.0);
        self.shapes[1].SetScale(if some { v2(1.0, 1.0) } else { v2(0.0, 0.0) })?;
        match p.share() {
            Some(v) => {
                // Glides only from another share, so a row that takes over an older row's bar
                // or a loop does not run backwards.
                let from = was.and_then(|(p, _)| p.share());
                m.trim_to(&g, v, motion && from.is_some_and(|f| f <= v))
            }
            None if motion => {
                g.StartAnimation(h!("TrimStart"), &m.tail)?;
                g.StartAnimation(h!("TrimEnd"), &m.head)
            }
            None => m.trim_to(&g, PIECE, false),
        }
    }
}

pub struct Ring {
    visual: ShapeVisual,
    geoms: [CompositionEllipseGeometry; 2],
    shapes: [CompositionSpriteShape; 2],
    shown: Shown,
}

impl Ring {
    pub fn new(c: &Compositor, parent: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let visual = c.CreateShapeVisual()?;
        let make = |b: &windows::UI::Composition::CompositionColorBrush| {
            let g = c.CreateEllipseGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetStrokeBrush(b)?;
            s.SetStrokeStartCap(CompositionStrokeCap::Round)?;
            s.SetStrokeEndCap(CompositionStrokeCap::Round)?;
            visual.Shapes()?.Append(&s)?;
            Ok::<_, windows::core::Error>((g, s))
        };
        let (tg, ts) = make(&roles.divider)?;
        let (ag, a) = make(&roles.accent)?;
        // An ellipse starts at 3 o'clock.
        a.SetRotationAngleInDegrees(-90.0)?;
        visual.SetOpacity(0.0)?;
        parent.Children()?.InsertAtTop(&visual)?;
        Ok(Self {
            visual,
            geoms: [tg, ag],
            shapes: [ts, a],
            shown: None,
        })
    }

    pub fn rebuild(&self, s: f32) -> Result<()> {
        let mid = RING * 0.5 * s;
        let r = (RING - RING_STROKE) * 0.5 * s;
        self.visual.SetSize(v2(RING * s, RING * s))?;
        self.visual.SetCenterPoint(Vector3 {
            X: mid,
            Y: mid,
            Z: 0.0,
        })?;
        for g in &self.geoms {
            g.SetCenter(v2(mid, mid))?;
            g.SetRadius(v2(r, r))?;
        }
        for sh in &self.shapes {
            sh.SetCenterPoint(v2(mid, mid))?;
            sh.SetStrokeThickness(RING_STROKE * s)?;
        }
        Ok(())
    }

    /// Never from the tick: starts and stops the loop.
    pub fn set(&mut self, m: &Motion, p: Option<Progress>, motion: bool) -> Result<()> {
        let next = p.map(|p| (p, motion));
        if next == self.shown {
            return Ok(());
        }
        let was = std::mem::replace(&mut self.shown, next);
        let turning = |s: Shown| matches!(s, Some((Progress::Working, true)));
        if turning(was) && !turning(next) {
            self.visual.StopAnimation(h!("RotationAngleInDegrees"))?;
            self.visual.SetRotationAngleInDegrees(0.0)?;
        }
        let Some(p) = p else {
            return Ok(());
        };
        let some = p.share() != Some(0.0);
        self.shapes[1].SetScale(if some { v2(1.0, 1.0) } else { v2(0.0, 0.0) })?;
        let v = p.share().unwrap_or(PIECE);
        m.trim_to(&self.geoms[1].cast()?, v, motion && was.is_some())?;
        if turning(next) && !turning(was) {
            self.visual
                .StartAnimation(h!("RotationAngleInDegrees"), &m.turn)?;
        }
        Ok(())
    }

    pub fn on(&self) -> bool {
        self.shown.is_some()
    }

    /// Centre in pill pixels and opacity. Tick-safe.
    pub fn apply(&self, cx: f32, cy: f32, scale: f32, opacity: f32) -> Result<()> {
        let half = RING * 0.5 * scale;
        self.visual.SetOffset(Vector3 {
            X: (cx - half).round(),
            Y: (cy - half).round(),
            Z: 0.0,
        })?;
        self.visual.SetOpacity(opacity)
    }
}
