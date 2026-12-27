//! Falling petals of the Sakura theme. Built when the theme becomes active and dropped when it
//! goes (or when Windows animations are turned off). All motion is looping key-frame and
//! expression animations that DWM runs: after `Petals::new` nothing of it runs in this process,
//! so the frame clock stays parked and no tick is posted.
//!
//! Each petal's position is an expression over its own property set and the host container's
//! size, so the fall spans the body whether it is the compact pill or the expanded panel:
//! `y = Mod(Fall + Phase, 1) * (H + 2M) - M`, `x = X * W + Sway * A`. `Fall` runs 0 -> 1
//! linearly forever; the phase spreads the petals over the height from the first frame (a plain
//! start delay would leave the body empty for seconds); the wrap happens outside the clip.

use windows::core::{Result, HSTRING};
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{
    AnimationDirection, AnimationIterationBehavior, CompositionColorBrush, CompositionPath,
    CompositionPropertySet, Compositor, ContainerVisual, ShapeVisual, Visual,
};
use windows_numerics::{Vector2, Vector3};

use super::compositor::color;
use super::theme::Rgba;

/// Petal box, DIP: the visual is this size and rotates about its centre.
const BOX_DIP: f32 = 8.0;
/// Sideways sway amplitude, DIP.
const SWAY_DIP: f32 = 4.0;
/// Petals start and wrap this far outside the body, DIP, so the wrap is never seen.
const MARGIN_DIP: f32 = BOX_DIP;
const SHADES: [u32; 3] = [0xFFC7D4, 0xFFB3C6, 0xF9A8BE];

struct Spec {
    /// Horizontal position as a fraction of the body width.
    x: f32,
    /// Petal height, DIP; the width is `size * stretch`.
    size: f32,
    stretch: f32,
    shade: usize,
    opacity: f32,
    /// One fall through the body, seconds, and where in it the petal starts.
    fall: f32,
    phase: f32,
    /// Half a sway period (one side to the other), seconds, and its start delay.
    sway: f32,
    sway_delay: f32,
    /// One full turn, seconds; the sign is the direction.
    spin: f32,
}

const SPECS: [Spec; 6] = [
    Spec {
        x: 0.08,
        size: 6.0,
        stretch: 0.85,
        shade: 0,
        opacity: 0.70,
        fall: 12.0,
        phase: 0.00,
        sway: 3.4,
        sway_delay: 0.0,
        spin: 9.0,
    },
    Spec {
        x: 0.27,
        size: 5.0,
        stretch: 0.95,
        shade: 1,
        opacity: 0.55,
        fall: 15.0,
        phase: 0.55,
        sway: 4.6,
        sway_delay: 0.7,
        spin: -12.0,
    },
    Spec {
        x: 0.45,
        size: 7.0,
        stretch: 0.80,
        shade: 2,
        opacity: 0.75,
        fall: 10.5,
        phase: 0.30,
        sway: 3.0,
        sway_delay: 1.3,
        spin: 7.5,
    },
    Spec {
        x: 0.62,
        size: 5.5,
        stretch: 0.90,
        shade: 1,
        opacity: 0.45,
        fall: 14.0,
        phase: 0.80,
        sway: 4.2,
        sway_delay: 0.4,
        spin: -11.0,
    },
    Spec {
        x: 0.79,
        size: 6.5,
        stretch: 0.85,
        shade: 0,
        opacity: 0.65,
        fall: 11.0,
        phase: 0.15,
        sway: 3.8,
        sway_delay: 1.0,
        spin: -8.0,
    },
    Spec {
        x: 0.93,
        size: 5.0,
        stretch: 1.00,
        shade: 2,
        opacity: 0.60,
        fall: 16.0,
        phase: 0.65,
        sway: 5.0,
        sway_delay: 1.7,
        spin: 13.0,
    },
];

const COUNT: usize = SPECS.len();

fn seconds(s: f32) -> TimeSpan {
    TimeSpan {
        Duration: (s * 10_000_000.0) as i64,
    }
}

pub struct Petals {
    container: ContainerVisual,
    visuals: Vec<ShapeVisual>,
    props: Vec<CompositionPropertySet>,
}

impl Petals {
    /// Builds the petals in a container inserted directly below `below` in `parent`, sized to
    /// the body (`body_px`; `Scene::apply` keeps it in step), and starts their animations.
    pub fn new(
        c: &Compositor,
        parent: &ContainerVisual,
        below: &Visual,
        path: &CompositionPath,
        body_px: (f32, f32),
        scale: f32,
    ) -> Result<Self> {
        let container = c.CreateContainerVisual()?;
        container.SetSize(Vector2::new(body_px.0, body_px.1))?;
        parent.Children()?.InsertBelow(&container, below)?;

        let geometry = c.CreatePathGeometryWithPath(path)?;
        let brushes: Vec<CompositionColorBrush> = SHADES
            .iter()
            .map(|&s| c.CreateColorBrushWithColor(color(Rgba::hex(s, 1.0))))
            .collect::<Result<_>>()?;
        let linear = c.CreateLinearEasingFunction()?;
        let ease =
            c.CreateCubicBezierEasingFunction(Vector2::new(0.45, 0.0), Vector2::new(0.55, 1.0))?;

        let fall = c.CreateScalarKeyFrameAnimation()?;
        fall.InsertKeyFrameWithEasingFunction(0.0, 0.0, &linear)?;
        fall.InsertKeyFrameWithEasingFunction(1.0, 1.0, &linear)?;
        let sway = c.CreateScalarKeyFrameAnimation()?;
        sway.InsertKeyFrameWithEasingFunction(0.0, -1.0, &ease)?;
        sway.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        sway.SetDirection(AnimationDirection::Alternate)?;
        let spin = c.CreateScalarKeyFrameAnimation()?;
        spin.InsertKeyFrameWithEasingFunction(0.0, 0.0, &linear)?;
        for a in [&fall, &sway, &spin] {
            a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        }
        let offset = c.CreateExpressionAnimationWithExpression(&HSTRING::from(
            "Vector3(p.X * h.Size.X + p.Sway * p.A, Mod(p.Fall + p.Phase, 1) * (h.Size.Y + 2 * p.M) - p.M, 0)",
        ))?;
        offset.SetReferenceParameter(&HSTRING::from("h"), &container)?;

        let mut visuals = Vec::with_capacity(COUNT);
        let mut props = Vec::with_capacity(COUNT);
        for spec in &SPECS {
            let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
            shape.SetFillBrush(&brushes[spec.shade])?;
            let w = spec.size * spec.stretch;
            shape.SetScale(Vector2::new(w, spec.size))?;
            shape.SetOffset(Vector2::new(
                (BOX_DIP - w) * 0.5,
                (BOX_DIP - spec.size) * 0.5,
            ))?;
            let v = c.CreateShapeVisual()?;
            v.Shapes()?.Append(&shape)?;
            v.SetSize(Vector2::new(BOX_DIP, BOX_DIP))?;
            v.SetCenterPoint(Vector3::new(BOX_DIP * 0.5, BOX_DIP * 0.5, 0.0))?;
            v.SetOpacity(spec.opacity)?;
            container.Children()?.InsertAtTop(&v)?;

            let p = c.CreatePropertySet()?;
            p.InsertScalar(&HSTRING::from("X"), spec.x)?;
            p.InsertScalar(&HSTRING::from("Phase"), spec.phase)?;
            p.InsertScalar(&HSTRING::from("Fall"), 0.0)?;
            p.InsertScalar(&HSTRING::from("Sway"), -1.0)?;
            p.InsertScalar(&HSTRING::from("A"), 0.0)?;
            p.InsertScalar(&HSTRING::from("M"), 0.0)?;

            // Composition copies an animation when it starts, so one object serves every petal
            // with its own duration and delay written just before the start.
            fall.SetDuration(seconds(spec.fall))?;
            p.StartAnimation(&HSTRING::from("Fall"), &fall)?;
            sway.SetDuration(seconds(spec.sway))?;
            sway.SetDelayTime(seconds(spec.sway_delay))?;
            p.StartAnimation(&HSTRING::from("Sway"), &sway)?;
            spin.SetDuration(seconds(spec.spin.abs()))?;
            spin.InsertKeyFrameWithEasingFunction(1.0, 360.0 * spec.spin.signum(), &linear)?;
            v.StartAnimation(&HSTRING::from("RotationAngleInDegrees"), &spin)?;
            offset.SetReferenceParameter(&HSTRING::from("p"), &p)?;
            v.StartAnimation(&HSTRING::from("Offset"), &offset)?;
            visuals.push(v);
            props.push(p);
        }
        let petals = Self {
            container,
            visuals,
            props,
        };
        petals.set_scale(scale)?;
        Ok(petals)
    }

    /// DIP-based sizes to physical pixels (startup and DPI change).
    pub fn set_scale(&self, scale: f32) -> Result<()> {
        for (v, p) in self.visuals.iter().zip(&self.props) {
            v.SetScale(Vector3::new(scale, scale, 1.0))?;
            p.InsertScalar(&HSTRING::from("A"), SWAY_DIP * scale)?;
            p.InsertScalar(&HSTRING::from("M"), MARGIN_DIP * scale)?;
        }
        Ok(())
    }

    /// Follows the body size. Tick path: one property write.
    pub fn set_size(&self, w: f32, h: f32) -> Result<()> {
        self.container.SetSize(Vector2::new(w, h))
    }
}

impl Drop for Petals {
    fn drop(&mut self) {
        // Stop everything DWM runs for us, then detach the tree so DWM drops its references.
        let names = ["Offset", "RotationAngleInDegrees"].map(HSTRING::from);
        let props = ["Fall", "Sway"].map(HSTRING::from);
        for (v, p) in self.visuals.iter().zip(&self.props) {
            for n in &names {
                let _ = v.StopAnimation(n);
            }
            for n in &props {
                let _ = p.StopAnimation(n);
            }
            let _ = v.Shapes().and_then(|s| s.Clear());
        }
        let _ = self.container.Children().and_then(|c| c.RemoveAll());
        if let Ok(parent) = self.container.Parent() {
            let _ = parent.Children().and_then(|c| c.Remove(&self.container));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn petals_stay_in_the_brief_ranges() {
        for s in &SPECS {
            assert!((5.0..=7.0).contains(&s.size));
            assert!((0.45..=0.75).contains(&s.opacity));
            assert!((10.0..=16.0).contains(&s.fall));
            assert!((3.0..=5.0).contains(&s.sway));
            assert!((0.0..1.0).contains(&s.phase) && (0.0..=1.0).contains(&s.x));
            assert!(s.size * s.stretch <= BOX_DIP && s.shade < SHADES.len());
        }
    }
}
