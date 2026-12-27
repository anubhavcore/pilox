//! The Audio Visualizer card's LED dot waveform (Dot-Matrix Bento Phase 2, Stitch
//! "widget-audio-visualizer"): `COLS` columns of `ROWS` round dots, symmetrical about the
//! centre column and the middle row. A column's level lights dots outward from the middle row:
//! the core dots matcha lime, the outer peaks pastel rose (on White and Blush a dark ink core
//! and lime peaks ringed in ink, so every lit dot stays crisp), over the dim unlit grid.
//!
//! ```text
//! root    (card-local DIP, offset to the wave's box)
//!  ├ mid    ShapeVisual: the middle row's unlit dots (one path), always shown
//!  ├ rest   ShapeVisual: the other rows' unlit dots (one path); fades with the live state
//!  └ lit    ShapeVisual: one circle per dot on one shared geometry, fades with the live
//!           state; each dot's Scale is an expression of its column's level
//! ```
//! One property set holds, per column, the level shown before the last update (`aK`) and the
//! new one (`bK`), plus a progress `t` that one linear key-frame animation runs from 0 to 1
//! over a little more than the capture's 33 ms: DWM interpolates, so the ~30 Hz levels move
//! smoothly and T0 never ticks. A dot `d` rows from the middle shows `dot_scale` of its size:
//! the middle row is always lit while live, a full column lights all seven, and a level
//! between whole dots grows the next dot. An update writes 20 scalars and restarts that one
//! animation; nothing is created.
//! At rest (silent, muted, idle) the dots freeze where they stand, every expression stops and
//! the lit dots and the outer unlit rows fade out (one key-frame animation each, run by DWM):
//! Stitch's flat baseline of dim dots remains, and nothing runs.

use std::time::Instant;

use windows::core::{h, Interface, Result, HSTRING};
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{
    CompositionEasingFunction, CompositionPropertySet, CompositionSpriteShape, Compositor,
    ContainerVisual, ExpressionAnimation, ScalarKeyFrameAnimation, ShapeVisual,
};
use windows_numerics::{Vector2, Vector3};

use super::matte::{Brushes, Surface};
use super::text::TextShaper;
use crate::modules::widgets::visualizer::COLUMNS;

/// Columns on screen: the centre one and every other column twice.
pub const COLS: usize = 2 * COLUMNS - 1;
/// Dots per column, and how many sit above (and below) the middle row.
pub const ROWS: usize = 7;
const HALF: usize = ROWS / 2;
/// Dot diameter and the distance between dot centres, DIP (Stitch's 6 px dots, 4 px apart,
/// fitted to the Wide Slim card).
pub const DOT: f32 = 4.5;
pub const PITCH: f32 = 7.5;
/// The waveform's box, DIP.
pub const W: f32 = (COLS - 1) as f32 * PITCH + DOT;
pub const H: f32 = (ROWS - 1) as f32 * PITCH + DOT;
/// One interpolation between two updates, a little longer than the capture's 33 ms frame.
const EASE_MS: f32 = 40.0;
/// The lit dots and outer rows fading in or out with the live state.
const FADE_MS: i64 = 200;
/// The ring of a lime peak dot on a light card.
const RING: f32 = 1.0;

/// The column group (0 = centre, lows; `COLUMNS - 1` = both edges, highs) of screen column
/// `c`. Pure.
pub fn group_of(c: usize) -> usize {
    c.abs_diff(COLUMNS - 1)
}

/// The share of its size a dot `d` rows from the middle shows at column level `level`
/// (0..=1): the middle row whole, then one more dot per third of the level. Pure.
pub fn dot_scale(level: f32, d: usize) -> f32 {
    (1.0 + HALF as f32 * level - d as f32).clamp(0.0, 1.0)
}

/// A dot `d` rows from the middle is an outer peak (rose; lime on a light card). Pure.
pub fn is_peak(d: usize) -> bool {
    d >= 2
}

fn ms(v: i64) -> TimeSpan {
    TimeSpan {
        Duration: v * 10_000,
    }
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

/// The centre of the dot in column `c`, row `r`, in the wave's box. Pure.
fn centre(c: usize, r: usize) -> (f32, f32) {
    (c as f32 * PITCH + DOT * 0.5, r as f32 * PITCH + DOT * 0.5)
}

pub struct DotWave {
    rest: ShapeVisual,
    lit: ShapeVisual,
    /// The lit dots: column `c`, row `r` at `c * ROWS + r`.
    dots: Vec<CompositionSpriteShape>,
    props: CompositionPropertySet,
    run: ScalarKeyFrameAnimation,
    /// A dot's Scale for column group `g`, `d` rows from the middle, at `g * (HALF + 1) + d`.
    anims: Vec<ExpressionAnimation>,
    fade_in: ScalarKeyFrameAnimation,
    fade_out: ScalarKeyFrameAnimation,
    /// Property names: the level before the last update and the new level, per column group.
    from_names: [&'static HSTRING; COLUMNS],
    to_names: [&'static HSTRING; COLUMNS],
    from: [f32; COLUMNS],
    to: [f32; COLUMNS],
    started: Option<Instant>,
    live: bool,
}

impl DotWave {
    /// The waveform at rest (the flat baseline; not live) with its box's top-left at `at` in
    /// `parent` (card-local DIP), drawn for `surface`.
    pub fn new(
        c: &Compositor,
        sh: &TextShaper,
        parent: &ContainerVisual,
        at: (f32, f32),
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let root = c.CreateContainerVisual()?;
        root.SetOffset(v3(at.0, at.1))?;
        root.SetSize(v2(W, H))?;
        parent.Children()?.InsertAtTop(&root)?;
        let layer = |opacity: f32| -> Result<ShapeVisual> {
            let v = c.CreateShapeVisual()?;
            v.SetSize(v2(W, H))?;
            v.SetOpacity(opacity)?;
            root.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let unlit = |sv: &ShapeVisual, rows: &mut dyn Iterator<Item = usize>| -> Result<()> {
            let mut pts = Vec::with_capacity(COLS * ROWS);
            for r in rows {
                pts.extend((0..COLS).map(|col| centre(col, r)));
            }
            let g = c.CreatePathGeometry()?;
            g.SetPath(&sh.dots(&pts, DOT * 0.5)?)?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(b.unlit(surface))?;
            sv.Shapes()?.Append(&s)?;
            Ok(())
        };
        let mid = layer(1.0)?;
        unlit(&mid, &mut std::iter::once(HALF))?;
        let rest = layer(0.0)?;
        unlit(&rest, &mut (0..ROWS).filter(|r| *r != HALF))?;

        let lit = layer(0.0)?;
        let geometry = c.CreateEllipseGeometry()?;
        geometry.SetRadius(v2(DOT * 0.5, DOT * 0.5))?;
        let light = surface.light();
        let mut dots = Vec::with_capacity(COLS * ROWS);
        for col in 0..COLS {
            for r in 0..ROWS {
                let d = r.abs_diff(HALF);
                let s = c.CreateSpriteShapeWithGeometry(&geometry)?;
                match (is_peak(d), light) {
                    (false, false) => s.SetFillBrush(b.lime())?,
                    (true, false) => s.SetFillBrush(b.rose())?,
                    (false, true) => s.SetFillBrush(b.ink(surface))?,
                    (true, true) => {
                        s.SetFillBrush(b.lime())?;
                        s.SetStrokeBrush(b.ink(surface))?;
                        s.SetStrokeThickness(RING)?;
                    }
                }
                let (x, y) = centre(col, r);
                s.SetOffset(v2(x, y))?;
                s.SetScale(v2(0.0, 0.0))?;
                lit.Shapes()?.Append(&s)?;
                dots.push(s);
            }
        }

        let from_names = [
            h!("a0"),
            h!("a1"),
            h!("a2"),
            h!("a3"),
            h!("a4"),
            h!("a5"),
            h!("a6"),
            h!("a7"),
            h!("a8"),
            h!("a9"),
        ];
        let to_names = [
            h!("b0"),
            h!("b1"),
            h!("b2"),
            h!("b3"),
            h!("b4"),
            h!("b5"),
            h!("b6"),
            h!("b7"),
            h!("b8"),
            h!("b9"),
        ];
        let props = c.CreatePropertySet()?;
        for k in 0..COLUMNS {
            props.InsertScalar(from_names[k], 0.0)?;
            props.InsertScalar(to_names[k], 0.0)?;
        }
        props.InsertScalar(h!("t"), 1.0)?;
        let linear = c.CreateLinearEasingFunction()?;
        let run = c.CreateScalarKeyFrameAnimation()?;
        run.InsertKeyFrameWithEasingFunction(0.0, 0.0, &linear)?;
        run.InsertKeyFrameWithEasingFunction(1.0, 1.0, &linear)?;
        run.SetDuration(TimeSpan {
            Duration: (EASE_MS * 10_000.0) as i64,
        })?;
        // Each fade starts from wherever the opacity stands, so a new one cleanly replaces a
        // running one.
        let ease: CompositionEasingFunction = c
            .CreateCubicBezierEasingFunction(v2(0.25, 0.1), v2(0.25, 1.0))?
            .cast()?;
        let starting = HSTRING::from("this.StartingValue");
        let fade = |to: f32| -> Result<ScalarKeyFrameAnimation> {
            let a = c.CreateScalarKeyFrameAnimation()?;
            a.InsertExpressionKeyFrame(0.0, &starting)?;
            a.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
            a.SetDuration(ms(FADE_MS))?;
            Ok(a)
        };
        // Built once (the only strings): `dot_scale` of the column's eased level.
        let mut anims = Vec::with_capacity(COLUMNS * (HALF + 1));
        for g in 0..COLUMNS {
            for d in 0..=HALF {
                let s = format!("Clamp(1 + {HALF} * Lerp(p.a{g}, p.b{g}, p.t) - {d}, 0, 1)");
                let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(format!(
                    "Vector2({s}, {s})"
                )))?;
                e.SetReferenceParameter(h!("p"), &props)?;
                anims.push(e);
            }
        }
        Ok(Self {
            rest,
            lit,
            dots,
            props,
            run,
            anims,
            fade_in: fade(1.0)?,
            fade_out: fade(0.0)?,
            from_names,
            to_names,
            from: [0.0; COLUMNS],
            to: [0.0; COLUMNS],
            started: None,
            live: false,
        })
    }

    /// The level each column group shows now: its ease between the last two updates.
    fn shown(&self) -> [f32; COLUMNS] {
        let k = self.started.map_or(1.0, |t| {
            (t.elapsed().as_secs_f32() * 1000.0 / EASE_MS).min(1.0)
        });
        std::array::from_fn(|g| self.from[g] + (self.to[g] - self.from[g]) * k)
    }

    /// The dots follow the levels and the full grid fades in (true), or they freeze where
    /// they stand, every expression stops and all but the middle row's unlit dots fade out
    /// (false). Nothing when the state is unchanged.
    pub fn set_live(&mut self, on: bool) -> Result<()> {
        if on == self.live {
            return Ok(());
        }
        let now = self.shown();
        self.props.StopAnimation(h!("t"))?;
        self.props.InsertScalar(h!("t"), 1.0)?;
        if on {
            self.from = [0.0; COLUMNS];
            self.to = [0.0; COLUMNS];
            for g in 0..COLUMNS {
                self.props.InsertScalar(self.from_names[g], 0.0)?;
                self.props.InsertScalar(self.to_names[g], 0.0)?;
            }
        }
        for (i, dot) in self.dots.iter().enumerate() {
            let (col, r) = (i / ROWS, i % ROWS);
            let (g, d) = (group_of(col), r.abs_diff(HALF));
            if on {
                dot.StartAnimation(h!("Scale"), &self.anims[g * (HALF + 1) + d])?;
            } else {
                dot.StopAnimation(h!("Scale"))?;
                let s = dot_scale(now[g], d);
                dot.SetScale(v2(s, s))?;
            }
        }
        let fade = if on { &self.fade_in } else { &self.fade_out };
        self.lit.StartAnimation(h!("Opacity"), fade)?;
        self.rest.StartAnimation(h!("Opacity"), fade)?;
        self.started = None;
        self.live = on;
        Ok(())
    }

    /// New column levels (0..=255, centre out). Each eases from where it stands now to its new
    /// level: 20 scalars and one restarted progress animation. Nothing is created; ignored at
    /// rest.
    pub fn set_levels(&mut self, levels: &[u8; COLUMNS]) -> Result<()> {
        if !self.live {
            return Ok(());
        }
        let now = self.shown();
        for g in 0..COLUMNS {
            self.from[g] = now[g];
            self.to[g] = f32::from(levels[g]) / 255.0;
            self.props.InsertScalar(self.from_names[g], now[g])?;
            self.props.InsertScalar(self.to_names[g], self.to[g])?;
        }
        self.props.StartAnimation(h!("t"), &self.run)?;
        self.started = Some(Instant::now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wave_mirrors_its_columns_about_the_centre() {
        assert_eq!(COLS, 19, "Stitch's 19 columns");
        assert_eq!(group_of(COLUMNS - 1), 0, "lows in the centre");
        assert_eq!(group_of(0), COLUMNS - 1, "highs at both edges");
        assert_eq!(group_of(COLS - 1), COLUMNS - 1);
        for c in 0..COLS {
            assert_eq!(group_of(c), group_of(COLS - 1 - c), "symmetrical");
        }
        // The box fits the Wide Slim card's height with room to spare.
        const { assert!(H < crate::modules::widgets::grid::SLIM_H - 16.0) };
        const { assert!(PITCH > DOT, "a gap between dots") };
    }

    #[test]
    fn a_level_lights_dots_outward_from_the_middle_row() {
        // Live and quiet: only the middle row.
        assert_eq!(dot_scale(0.0, 0), 1.0);
        assert_eq!(dot_scale(0.0, 1), 0.0);
        // Full: all seven.
        for d in 0..=HALF {
            assert_eq!(dot_scale(1.0, d), 1.0);
        }
        // Between whole dots the next one grows.
        let s = dot_scale(0.5, 2);
        assert!(s > 0.0 && s < 1.0, "{s}");
        assert_eq!(dot_scale(0.5, 1), 1.0);
        assert_eq!(dot_scale(0.5, 3), 0.0);
        // Core lime, outer peaks rose.
        assert!(!is_peak(0) && !is_peak(1) && is_peak(2) && is_peak(HALF));
    }
}
