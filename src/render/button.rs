//! The one button style of the island: three heights, and the highlight that answers the pointer.
//! A button's own shape stays in its view; the highlight is a single rounded shape per surface
//! (card, alert) that fades in over whatever is under the pointer, so every view gets the same
//! hover and press without knowing about them. DWM runs the fades: the frame clock stays parked.

use windows::core::{h, Interface, Result};
use windows::Foundation::TimeSpan;
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionRoundedRectangleGeometry, Compositor, ContainerVisual,
    ImplicitAnimationCollection, ShapeVisual,
};
use windows_numerics::{Vector2, Vector3};

use super::card::Rect;

/// Buttons inside a row or the alert pill, DIP.
pub const SMALL: f32 = 24.0;
/// Chips, steppers, round buttons and one-line fields, DIP.
pub const MEDIUM: f32 = 28.0;
/// A view's main action, DIP.
pub const LARGE: f32 = 34.0;

const FADE_MS: i64 = 120;
/// Highlight strength over a dark tile (white) and over a light fill (black).
const HOVER: [u8; 2] = [26, 26];
const PRESS: [u8; 2] = [54, 62];
/// A pressed highlight is this much smaller on each side, DIP.
const PRESS_INSET: f32 = 1.0;

/// What the pointer is over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub rect: Rect,
    pub radius: f32,
    /// The button has a light fill, so the highlight darkens it.
    pub light: bool,
}

impl Spot {
    pub fn capsule(rect: Rect) -> Self {
        Self {
            rect,
            radius: rect.h * 0.5,
            light: false,
        }
    }

    pub fn tile(rect: Rect) -> Self {
        Self {
            rect,
            radius: super::card::TILE_RADIUS,
            light: false,
        }
    }

    pub fn light(mut self, on: bool) -> Self {
        self.light = on;
        self
    }
}

/// The highlight's rectangle and colour. Pure.
fn look(s: &Spot, pressed: bool) -> (Rect, Color) {
    let i = if pressed { PRESS_INSET } else { 0.0 };
    let r = Rect {
        x: s.rect.x + i,
        y: s.rect.y + i,
        w: (s.rect.w - 2.0 * i).max(0.0),
        h: (s.rect.h - 2.0 * i).max(0.0),
    };
    let a = if pressed { PRESS } else { HOVER }[usize::from(s.light)];
    let v = if s.light { 0 } else { 255 };
    (
        r,
        Color {
            A: a,
            R: v,
            G: v,
            B: v,
        },
    )
}

struct Layer {
    visual: ShapeVisual,
    geom: CompositionRoundedRectangleGeometry,
    brush: CompositionColorBrush,
}

/// Two layers take turns: the old spot fades out while the new one fades in.
pub struct Highlight {
    layers: [Layer; 2],
    front: usize,
    now: Option<(Spot, bool)>,
}

impl Highlight {
    pub fn new(c: &Compositor, parent: &ContainerVisual) -> Result<Self> {
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.SetTarget(h!("Opacity"))?;
        fade.InsertExpressionKeyFrame(1.0, h!("this.FinalValue"))?;
        fade.SetDuration(TimeSpan {
            Duration: FADE_MS * 10_000,
        })?;
        let anims: ImplicitAnimationCollection = c.CreateImplicitAnimationCollection()?;
        anims.Insert(
            h!("Opacity"),
            &fade.cast::<windows::UI::Composition::ICompositionAnimationBase>()?,
        )?;
        let layer = || -> Result<Layer> {
            let visual = c.CreateShapeVisual()?;
            visual.SetOpacity(0.0)?;
            let geom = c.CreateRoundedRectangleGeometry()?;
            let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
            let brush = c.CreateColorBrush()?;
            shape.SetFillBrush(&brush)?;
            visual.Shapes()?.Append(&shape)?;
            visual.SetImplicitAnimations(&anims)?;
            parent.Children()?.InsertAtTop(&visual)?;
            Ok(Layer {
                visual,
                geom,
                brush,
            })
        };
        Ok(Self {
            layers: [layer()?, layer()?],
            front: 0,
            now: None,
        })
    }

    /// Shows the highlight over `spot`, or fades it out. Never from the tick.
    pub fn set(&mut self, spot: Option<Spot>, pressed: bool, scale: f32) -> Result<()> {
        let want = spot.map(|s| (s, pressed));
        if want == self.now {
            return Ok(());
        }
        let same = matches!((self.now, want), (Some((a, _)), Some((b, _))) if a == b);
        self.now = want;
        let Some((s, pressed)) = want else {
            return self.layers[self.front].visual.SetOpacity(0.0);
        };
        if !same {
            self.layers[self.front].visual.SetOpacity(0.0)?;
            self.front ^= 1;
        }
        let l = &self.layers[self.front];
        let (r, colour) = look(&s, pressed);
        let v2 = |x: f32, y: f32| Vector2 {
            X: (x * scale).round(),
            Y: (y * scale).round(),
        };
        let size = v2(r.w, r.h);
        l.brush.SetColor(colour)?;
        l.visual.SetOffset(Vector3 {
            X: (r.x * scale).round(),
            Y: (r.y * scale).round(),
            Z: 0.0,
        })?;
        l.visual.SetSize(size)?;
        l.geom.SetSize(size)?;
        let k = (s.radius * scale).min(size.Y * 0.5);
        l.geom.SetCornerRadius(Vector2 { X: k, Y: k })?;
        l.visual.SetOpacity(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highlight_lightens_dark_buttons_and_darkens_light_ones() {
        let r = Rect {
            x: 10.0,
            y: 4.0,
            w: 60.0,
            h: SMALL,
        };
        let dark = Spot::capsule(r);
        assert_eq!(dark.radius, SMALL * 0.5);
        let (hr, hc) = look(&dark, false);
        assert_eq!((hr, hc.R), (r, 255));
        let (pr, pc) = look(&dark, true);
        assert!(pr.w < r.w && pr.h < r.h && pc.A > hc.A, "a press shows");
        assert_eq!(look(&dark.light(true), false).1.R, 0);
    }
}
