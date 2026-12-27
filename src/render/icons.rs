//! Stroked line icons of the tab strip (UI_SPEC §3). One outline per tab and the gear, drawn on a 24-unit
//! design grid (live area 2..22, centre 12) and mapped onto a 20 DIP box at 0.8, so the
//! 2-unit design stroke is the 1.6 DIP stroke and the live area is the 16 DIP `card::ICON`.
//! Round caps and joins, no fill. Circles reach the full live area, squares stop short of it,
//! so every icon carries about the same visual weight.
//!
//! Paths are DPI independent (DIPs): they are built once, and a DPI change only rescales the
//! shape transform and the stroke width. The tick never touches this module beyond the
//! offset and opacity writes in `TabIcon::center` and `content::update_icons`.

use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory1, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::UI::Composition::{
    CompositionColorBrush, CompositionPath, CompositionPathGeometry, CompositionSpriteShape,
    CompositionStrokeCap, CompositionStrokeLineJoin, Compositor, ContainerVisual, ShapeVisual,
};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

use super::card::Tab;
use super::shape::composition_path_from;

/// Side of the icon box, DIP; the visual is centred on the tab's icon centre.
pub const BOX: f32 = 20.0;
/// Stroke width, DIP.
pub const STROKE: f32 = 1.6;
/// Design grid units to DIPs: the 20-unit live area is the 16 DIP icon box.
const UNIT: f32 = 0.8;
/// Room around the box inside the visual (which clips), DIP.
const PAD: f32 = 1.0;

/// One path command in design units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    /// Starts a new open figure (ends the previous one, open).
    M(f32, f32),
    L(f32, f32),
    /// Cubic Bézier: two control points, end point.
    C(f32, f32, f32, f32, f32, f32),
    /// Elliptical arc: radii, clockwise, large arc, end point.
    A(f32, f32, bool, bool, f32, f32),
    /// Closes the current figure.
    Z,
}

use Seg::{A, C, L, M, Z};

/// Four quarter arcs, so the end points mark the circle's extremes (the centring test reads
/// the ink box from end points).
fn circle(out: &mut Vec<Seg>, cx: f32, cy: f32, r: f32) {
    out.extend([
        M(cx + r, cy),
        A(r, r, true, false, cx, cy + r),
        A(r, r, true, false, cx - r, cy),
        A(r, r, true, false, cx, cy - r),
        A(r, r, true, false, cx + r, cy),
        Z,
    ]);
}

fn rrect(out: &mut Vec<Seg>, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let (x1, y1) = (x + w, y + h);
    out.extend([
        M(x + r, y),
        L(x1 - r, y),
        A(r, r, true, false, x1, y + r),
        L(x1, y1 - r),
        A(r, r, true, false, x1 - r, y1),
        L(x + r, y1),
        A(r, r, true, false, x, y1 - r),
        L(x, y + r),
        A(r, r, true, false, x + r, y),
        Z,
    ]);
}

/// What a strip icon draws: a module tab, or the gear that opens the Settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Tab(Tab),
    Gear,
}

/// The outline of a glyph in design units. Pure.
pub fn segments(glyph: Glyph) -> Vec<Seg> {
    let mut s = Vec::with_capacity(48);
    let tab = match glyph {
        Glyph::Tab(t) => t,
        Glyph::Gear => {
            gear(&mut s);
            return s;
        }
    };
    match tab {
        // Two beamed notes.
        Tab::Music => {
            s.extend([M(9.0, 18.0), L(9.0, 5.0), L(21.0, 3.0), L(21.0, 16.0)]);
            circle(&mut s, 6.0, 18.0, 3.0);
            circle(&mut s, 18.0, 16.0, 3.0);
        }
        // Globe: rim, meridian, equator.
        Tab::Web => {
            circle(&mut s, 12.0, 12.0, 10.0);
            s.extend([
                M(12.0, 2.0),
                A(4.2, 10.0, true, false, 12.0, 22.0),
                A(4.2, 10.0, true, false, 12.0, 2.0),
                M(2.0, 12.0),
                L(22.0, 12.0),
            ]);
        }
        // Broadcast: a point and two pairs of waves.
        Tab::Stream => {
            circle(&mut s, 12.0, 12.0, 2.0);
            let wave = |r: f32| {
                let d = r * std::f32::consts::FRAC_1_SQRT_2;
                [
                    M(12.0 + d, 12.0 - d),
                    A(r, r, true, false, 12.0 + d, 12.0 + d),
                    M(12.0 - d, 12.0 + d),
                    A(r, r, true, false, 12.0 - d, 12.0 - d),
                ]
            };
            s.extend(wave(6.0));
            s.extend(wave(10.0));
        }
        // Bell and clapper.
        Tab::Notifications => s.extend([
            M(6.0, 8.5),
            A(6.0, 6.0, true, false, 12.0, 2.5),
            A(6.0, 6.0, true, false, 18.0, 8.5),
            C(18.0, 14.5, 20.0, 16.5, 21.0, 17.5),
            L(3.0, 17.5),
            C(4.0, 16.5, 6.0, 14.5, 6.0, 8.5),
            Z,
            M(10.2, 20.5),
            A(2.0, 2.0, false, false, 13.8, 20.5),
        ]),
        // A small robot: head, antenna, eyes, ears.
        Tab::Agents => {
            rrect(&mut s, 4.0, 9.0, 16.0, 12.0, 3.0);
            circle(&mut s, 12.0, 4.2, 1.4);
            s.extend([
                M(12.0, 5.6),
                L(12.0, 9.0),
                M(9.0, 14.0),
                L(9.0, 16.0),
                M(15.0, 14.0),
                L(15.0, 16.0),
                M(2.0, 15.0),
                L(4.0, 15.0),
                M(20.0, 15.0),
                L(22.0, 15.0),
            ]);
        }
        // Crescent moon (Focus).
        Tab::Focus => s.extend([
            M(19.5, 14.5),
            A(8.0, 8.0, true, false, 9.5, 4.5),
            // The outer arc in three parts, through its left and bottom extremes.
            A(8.0, 8.0, false, false, 3.854, 12.146),
            A(8.0, 8.0, false, false, 11.854, 20.146),
            A(8.0, 8.0, false, false, 19.5, 14.5),
            Z,
        ]),
        // Phone (the Deck page runs on it).
        Tab::Deck => {
            rrect(&mut s, 6.5, 2.0, 11.0, 20.0, 2.5);
            s.extend([M(11.0, 18.0), L(13.0, 18.0)]);
        }
        // Tray.
        Tab::Shelf => s.extend([
            M(22.0, 12.5),
            L(16.0, 12.5),
            L(14.0, 15.5),
            L(10.0, 15.5),
            L(8.0, 12.5),
            L(2.0, 12.5),
            M(5.5, 5.1),
            L(2.0, 12.5),
            L(2.0, 18.0),
            A(2.0, 2.0, false, false, 4.0, 20.0),
            L(20.0, 20.0),
            A(2.0, 2.0, false, false, 22.0, 18.0),
            L(22.0, 12.5),
            L(18.5, 5.1),
            A(2.0, 2.0, false, false, 16.7, 4.0),
            L(7.3, 4.0),
            A(2.0, 2.0, false, false, 5.5, 5.1),
            Z,
        ]),
        // Board and clip.
        Tab::Clipboard => {
            s.extend([
                M(16.0, 4.0),
                L(17.0, 4.0),
                A(2.0, 2.0, true, false, 19.0, 6.0),
                L(19.0, 20.0),
                A(2.0, 2.0, true, false, 17.0, 22.0),
                L(7.0, 22.0),
                A(2.0, 2.0, true, false, 5.0, 20.0),
                L(5.0, 6.0),
                A(2.0, 2.0, true, false, 7.0, 4.0),
                L(8.0, 4.0),
            ]);
            rrect(&mut s, 8.0, 2.0, 8.0, 4.0, 1.0);
        }
        // Four tiles.
        Tab::Widgets => {
            for (x, y) in [(3.5, 3.5), (13.5, 3.5), (3.5, 13.5), (13.5, 13.5)] {
                rrect(&mut s, x, y, 7.0, 7.0, 2.0);
            }
        }
        // Three sliders.
        Tab::Controls => {
            for (y, knob) in [(6.0, 16.0), (12.0, 9.0), (18.0, 14.0)] {
                s.extend([M(3.0, y), L(knob - 2.0, y), M(knob + 2.0, y), L(21.0, y)]);
                circle(&mut s, knob, y, 2.0);
            }
        }
    }
    s
}

/// Cog: hub, ring, eight teeth.
fn gear(s: &mut Vec<Seg>) {
    circle(s, 12.0, 12.0, 3.0);
    // One closed outline: root arcs on r 7 between trapezoid teeth reaching r 9.6
    // (with the stroke the cog fills the live area like the other circles).
    const ROOT: f32 = 7.0;
    const TIP: f32 = 9.6;
    const ROOT_HALF: f32 = 0.30;
    const TIP_HALF: f32 = 0.20;
    let at = |r: f32, a: f32| (12.0 + r * a.cos(), 12.0 + r * a.sin());
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let (x0, y0) = at(ROOT, a - ROOT_HALF);
        let (x1, y1) = at(TIP, a - TIP_HALF);
        let (x2, y2) = at(TIP, a + TIP_HALF);
        let (x3, y3) = at(ROOT, a + ROOT_HALF);
        let (x4, y4) = at(ROOT, a + std::f32::consts::FRAC_PI_4 - ROOT_HALF);
        if i == 0 {
            s.push(M(x0, y0));
        }
        s.extend([
            L(x1, y1),
            A(TIP, TIP, true, false, x2, y2),
            L(x3, y3),
            A(ROOT, ROOT, true, false, x4, y4),
        ]);
    }
    s.push(Z);
}

/// Design units to box DIPs (box origin top-left).
fn dip(x: f32, y: f32) -> Vector2 {
    Vector2 {
        X: BOX * 0.5 + (x - 12.0) * UNIT,
        Y: BOX * 0.5 + (y - 12.0) * UNIT,
    }
}

/// The outline of a glyph as a composition path in box DIPs.
pub fn path(factory: &ID2D1Factory1, glyph: Glyph) -> Result<CompositionPath> {
    let segs = segments(glyph);
    // SAFETY: Direct2D calls on live objects; every figure begun is ended before the next
    // begins, and the sink is closed exactly once.
    unsafe {
        let geometry = factory.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        let mut open = false;
        for seg in segs {
            match seg {
                M(x, y) => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    sink.BeginFigure(dip(x, y), D2D1_FIGURE_BEGIN_HOLLOW);
                    open = true;
                }
                L(x, y) => sink.AddLine(dip(x, y)),
                C(x1, y1, x2, y2, x, y) => sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: dip(x1, y1),
                    point2: dip(x2, y2),
                    point3: dip(x, y),
                }),
                A(rx, ry, cw, large, x, y) => sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: dip(x, y),
                    size: D2D_SIZE_F {
                        width: rx * UNIT,
                        height: ry * UNIT,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: if cw {
                        D2D1_SWEEP_DIRECTION_CLOCKWISE
                    } else {
                        D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                    },
                    arcSize: if large {
                        D2D1_ARC_SIZE_LARGE
                    } else {
                        D2D1_ARC_SIZE_SMALL
                    },
                }),
                Z => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        open = false;
                    }
                }
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        composition_path_from(&geometry.cast()?)
    }
}

/// One tab icon: a shape visual holding one stroked outline in the text role brush.
pub(super) struct TabIcon {
    visual: ShapeVisual,
    geometry: CompositionPathGeometry,
    shape: CompositionSpriteShape,
    built: bool,
}

impl TabIcon {
    pub(super) fn new(
        c: &Compositor,
        parent: &ContainerVisual,
        brush: &CompositionColorBrush,
    ) -> Result<Self> {
        let geometry = c.CreatePathGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
        shape.SetStrokeBrush(brush)?;
        shape.SetStrokeStartCap(CompositionStrokeCap::Round)?;
        shape.SetStrokeEndCap(CompositionStrokeCap::Round)?;
        shape.SetStrokeLineJoin(CompositionStrokeLineJoin::Round)?;
        // The width is set in pixels by `rescale`, not scaled by the shape transform.
        shape.SetIsStrokeNonScaling(true)?;
        let visual = c.CreateShapeVisual()?;
        visual.Shapes()?.Append(&shape)?;
        parent.Children()?.InsertAtTop(&visual)?;
        Ok(Self {
            visual,
            geometry,
            shape,
            built: false,
        })
    }

    pub(super) fn visual(&self) -> &ShapeVisual {
        &self.visual
    }

    /// Builds the outline on first use, then sizes it for `s` (startup and DPI change).
    pub(super) fn rebuild(&mut self, factory: &ID2D1Factory1, glyph: Glyph, s: f32) -> Result<()> {
        if !self.built {
            self.geometry.SetPath(&path(factory, glyph)?)?;
            self.built = true;
        }
        let pad = PAD * s;
        let side = (BOX * s + 2.0 * pad).ceil();
        self.visual.SetSize(Vector2 { X: side, Y: side })?;
        self.shape.SetStrokeThickness(STROKE * s)?;
        self.shape.SetTransformMatrix(Matrix3x2 {
            M11: s,
            M12: 0.0,
            M21: 0.0,
            M22: s,
            M31: pad,
            M32: pad,
        })
    }

    /// Centres the box on (cx, cy) DIP, on whole pixels. Tick-safe: one offset write.
    pub(super) fn center(&self, cx: f32, cy: f32, s: f32) -> Result<()> {
        let pad = PAD * s;
        self.visual.SetOffset(Vector3 {
            X: ((cx - BOX * 0.5) * s).round() - pad,
            Y: ((cy - BOX * 0.5) * s).round() - pad,
            Z: 0.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every strip glyph, in strip order.
    const GLYPHS: [Glyph; 12] = [
        Glyph::Tab(Tab::Music),
        Glyph::Tab(Tab::Web),
        Glyph::Tab(Tab::Notifications),
        Glyph::Tab(Tab::Agents),
        Glyph::Tab(Tab::Shelf),
        Glyph::Tab(Tab::Clipboard),
        Glyph::Tab(Tab::Widgets),
        Glyph::Tab(Tab::Controls),
        Glyph::Tab(Tab::Deck),
        Glyph::Tab(Tab::Stream),
        Glyph::Tab(Tab::Focus),
        Glyph::Gear,
    ];

    fn points(segs: &[Seg]) -> Vec<(f32, f32)> {
        segs.iter()
            .filter_map(|s| match *s {
                M(x, y) | L(x, y) | A(_, _, _, _, x, y) | C(_, _, _, _, x, y) => Some((x, y)),
                Z => None,
            })
            .collect()
    }

    #[test]
    fn every_tab_has_an_outline_inside_the_live_area() {
        for tab in GLYPHS {
            let segs = segments(tab);
            assert!(
                matches!(segs.first(), Some(M(..))),
                "{tab:?} starts with a move"
            );
            for (x, y) in points(&segs) {
                assert!(
                    (1.9..=22.1).contains(&x) && (1.9..=22.1).contains(&y),
                    "{tab:?}: ({x}, {y}) outside the live area"
                );
            }
        }
    }

    #[test]
    fn icons_are_optically_centred() {
        // The ink's bounding box centre stays within 1 unit of the grid centre on both axes
        // (arc bulges are covered by the circles' end points at their extremes).
        for tab in GLYPHS {
            let pts = points(&segments(tab));
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for (x, y) in pts {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
            assert!((cx - 12.0).abs() <= 1.0, "{tab:?}: x centre {cx}");
            assert!((cy - 12.0).abs() <= 1.0, "{tab:?}: y centre {cy}");
        }
    }

    #[test]
    fn stroke_and_box_match_the_strip() {
        // The 2-unit design stroke is the 1.6 DIP stroke within rounding, and the 20-unit
        // live area fits the 16 DIP icon box with the stroke.
        assert!((2.0 * UNIT - STROKE).abs() < 0.05);
        const { assert!(20.0 * UNIT + STROKE <= crate::render::card::ICON + 2.0) };
        assert!(
            dip(12.0, 12.0)
                == Vector2 {
                    X: BOX * 0.5,
                    Y: BOX * 0.5
                }
        );
        assert!(dip(2.0, 2.0).X - (BOX - crate::render::card::ICON) * 0.5 < 1e-4);
    }
}
