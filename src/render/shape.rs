//! Island outline (UI_SPEC §2): capsule ends on the pill, continuous-curvature corners on the
//! card, concave notch ears.
//!
//! The outline morphs every frame, but a composition path cannot be edited and creating one in
//! the tick is forbidden (docs/RULES.md §4). So the outline is assembled from fixed pieces that are
//! built once and only transformed per frame:
//!
//! * two *corner cutouts* in unit coordinates: outside a quarter circle, and outside an n = 3
//!   squircle corner. Four nested clips (one per corner, mirrored and scaled) use one of them,
//!   intersected with the visual's own rectangle, to give the body.
//! * an *ear*: the left notch ear as a clip region (everything right of the ear's concave arc).
//! * open arcs of all three, for the 1 DIP outline stroke.
//!
//! A squircle clamped to half the pill height reads as a boxy rounded rectangle (its tightest
//! curvature radius is 0.56 r). So the pill (radius = height / 2) uses the circle: true
//! semicircular ends. Once the squircle fits unclamped (`height >= 3.2 radius`) the corners
//! switch to it. At that moment both curves have the same nominal radius and the squircle
//! (extent 1.42 r) lies within 0.02 r of the circle everywhere (0.4 DIP at the switch, under
//! one physical pixel), so the swap of the fixed geometry is not a visible pop.
//!
//! The same curves, flattened, give the proxy's hit region.

use std::f32::consts::FRAC_PI_2;

use windows::core::{implement, Result};
use windows::Graphics::IGeometrySource2D;
use windows::Graphics::IGeometrySource2D_Impl;
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE, D2D1_FILL_MODE_ALTERNATE, D2D1_FILL_MODE_WINDING,
};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory1, ID2D1Geometry, ID2D1PathGeometry1};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGeometrySource2DInterop, IGeometrySource2DInterop_Impl,
};
use windows::UI::Composition::CompositionPath;
use windows_numerics::Vector2 as D2D_POINT_2F;

/// Superellipse exponent of the card corner. Any exponent above 2 has zero curvature where the
/// corner meets the straight edge (continuous curvature).
pub const EXPONENT: f32 = 3.0;
/// A card corner of nominal radius r spans `EXTENT_PER_RADIUS * r` along each edge, chosen so
/// the curve passes through the 45 degree point of a circle of radius r:
/// e * (1 - 2^(-1/3)) = r * (1 - 2^(-1/2)).
pub const EXTENT_PER_RADIUS: f32 = 1.42;
/// `height / (2 * radius)` from which the corners are squircles. Pill states sit at 1.0, the
/// card (208 / 56) far above; at 1.6 the squircle extent fits without clamping in both modes.
pub const SQUIRCLE_RATIO: f32 = 1.6;
/// Notch ear radius (UI_SPEC §2), DIP.
pub const EAR_DIP: f32 = 10.0;
/// Segments per corner in the hit region polygon.
pub const REGION_SEGMENTS: usize = 12;
/// Points of the hit region polygon: four corners of `REGION_SEGMENTS + 1` points.
pub const REGION_POINTS: usize = 4 * (REGION_SEGMENTS + 1);
/// Segments per corner in the composition paths (built once, so they can be fine).
const PATH_SEGMENTS: usize = 48;
/// Clip regions extend this far (unit coordinates) beyond the corner piece, so the clip edges
/// never coincide with the visual's own edges (which would double the antialiasing).
const CUT_MARGIN: f32 = 0.25;
/// Half-size of the "everything" square around a cutout, in unit coordinates.
const BIG: f32 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    /// Top edge on the monitor edge, square top corners, concave ears.
    #[default]
    Notch,
    /// Gap below the edge, four rounded corners.
    Floating,
}

/// Hermite smoothstep.
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Point on a canonical (top-left) unit superellipse corner of exponent `n`, from the left edge
/// (t = 0, point (0, 1)) to the top edge (t = 1, point (1, 0)). The body lies towards +x, +y.
fn superellipse_point(t: f32, n: f32) -> (f32, f32) {
    let th = t.clamp(0.0, 1.0) * FRAC_PI_2;
    let (s, c) = th.sin_cos();
    let p = 2.0 / n;
    (1.0 - c.max(0.0).powf(p), 1.0 - s.max(0.0).powf(p))
}

/// A unit corner curve: parameter 0..=1 to a point (see `superellipse_point`).
type UnitCurve = fn(f32) -> (f32, f32);

/// The squircle corner curve (unit extent).
pub fn corner_point(t: f32) -> (f32, f32) {
    superellipse_point(t, EXPONENT)
}

/// The quarter-circle corner curve (unit radius).
pub fn circle_point(t: f32) -> (f32, f32) {
    superellipse_point(t, 2.0)
}

/// Corner geometry of one frame: corner extents (circle radius, or squircle extent) and which
/// curve is in use.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Outline {
    pub top: f32,
    pub bottom: f32,
    pub squircle: bool,
}

impl Outline {
    pub fn scaled(self, s: f32) -> Self {
        Self {
            top: self.top * s,
            bottom: self.bottom * s,
            squircle: self.squircle,
        }
    }

    /// Nominal radius of the bottom corners (the circle the curve follows).
    pub fn bottom_radius(&self) -> f32 {
        if self.squircle {
            self.bottom / EXTENT_PER_RADIUS
        } else {
            self.bottom
        }
    }
}

/// Corner geometry for a body of `w` x `h` with nominal radius `r` and notch ear `ear`, all in
/// one unit. Notch mode has square top corners; its bottom corners start below the ear so the
/// ear arc and the corner curve meet tangentially on the straight edge.
pub fn outline(mode: Mode, w: f32, h: f32, r: f32, ear: f32) -> Outline {
    let r = r.max(0.0);
    let w2 = (w * 0.5).max(0.0);
    let squircle = r > 0.0 && h >= 2.0 * r * SQUIRCLE_RATIO;
    let extent = |room: f32| {
        let room = room.max(0.0).min(w2);
        if squircle {
            (r * EXTENT_PER_RADIUS).min(room)
        } else {
            r.min(room)
        }
    };
    match mode {
        Mode::Notch => Outline {
            top: 0.0,
            bottom: extent(h - ear.max(0.0)),
            squircle,
        },
        Mode::Floating => {
            let e = extent(h * 0.5);
            Outline {
                top: e,
                bottom: e,
                squircle,
            }
        }
    }
}

/// Flattened body outline, clockwise from the top-left, into `out`. Returns the point count.
/// Ears are not included: they are decoration, not part of the hit region. Allocation-free.
pub fn outline_points(w: f32, h: f32, o: &Outline, out: &mut [(f32, f32); REGION_POINTS]) -> usize {
    let (et, eb) = (o.top, o.bottom);
    let curve: UnitCurve = if o.squircle {
        corner_point
    } else {
        circle_point
    };
    let mut n = 0;
    let mut push = |p: (f32, f32), n: &mut usize| {
        // Skip exact duplicates (zero-extent corners collapse to one point).
        if *n == 0 || out[*n - 1] != p {
            out[*n] = p;
            *n += 1;
        }
    };
    let seg = REGION_SEGMENTS;
    // Top-left: left edge -> top edge.
    for i in 0..=seg {
        let (ux, uy) = curve(i as f32 / seg as f32);
        push((et * ux, et * uy), &mut n);
    }
    // Top-right: top edge -> right edge (mirror in x, reverse order).
    for i in (0..=seg).rev() {
        let (ux, uy) = curve(i as f32 / seg as f32);
        push((w - et * ux, et * uy), &mut n);
    }
    // Bottom-right: right edge -> bottom edge (mirror in x and y).
    for i in 0..=seg {
        let (ux, uy) = curve(i as f32 / seg as f32);
        push((w - eb * ux, h - eb * uy), &mut n);
    }
    // Bottom-left: bottom edge -> left edge (mirror in y, reverse order).
    for i in (0..=seg).rev() {
        let (ux, uy) = curve(i as f32 / seg as f32);
        push((eb * ux, h - eb * uy), &mut n);
    }
    // The polygon is implicitly closed; drop a last point equal to the first.
    if n > 1 && out[n - 1] == out[0] {
        n -= 1;
    }
    n
}

/// 2x3 affine transform `[m11, m12, m21, m22, dx, dy]` (row-vector convention, as
/// `Matrix3x2`) that maps the canonical unit corner onto one corner of a `w` x `h` body.
pub fn corner_transform(corner: Corner, w: f32, h: f32, extent: f32) -> [f32; 6] {
    let e = extent.max(1e-3);
    match corner {
        Corner::TopLeft => [e, 0.0, 0.0, e, 0.0, 0.0],
        Corner::TopRight => [-e, 0.0, 0.0, e, w, 0.0],
        Corner::BottomLeft => [e, 0.0, 0.0, -e, 0.0, h],
        Corner::BottomRight => [-e, 0.0, 0.0, -e, w, h],
    }
}

/// Transform of the unit ear (left ear, radius 1) onto the left or right ear of a body of width
/// `w`, ear radius `ear`.
pub fn ear_transform(right: bool, w: f32, ear: f32) -> [f32; 6] {
    if right {
        [-ear, 0.0, 0.0, ear, w, 0.0]
    } else {
        [ear, 0.0, 0.0, ear, 0.0, 0.0]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Points of the unit ear arc: the concave quarter circle of radius 1 centred at (-1, 1), from
/// the monitor edge at (-1, 0) to the body edge at (0, 1).
fn ear_point(t: f32) -> (f32, f32) {
    // Angle measured from the circle centre: -90 deg (top) to 0 deg (right).
    let a = (t.clamp(0.0, 1.0) - 1.0) * FRAC_PI_2;
    let (s, c) = a.sin_cos();
    (-1.0 + c, 1.0 + s)
}

fn pt(p: (f32, f32)) -> D2D_POINT_2F {
    D2D_POINT_2F { X: p.0, Y: p.1 }
}

/// The process-wide Direct2D factory (geometry only: no device is ever created). Multithreaded
/// because the compositor may read the geometries from its own threads.
pub fn factory() -> Result<ID2D1Factory1> {
    // SAFETY: plain factory creation.
    unsafe {
        windows::Win32::Graphics::Direct2D::D2D1CreateFactory(
            windows::Win32::Graphics::Direct2D::D2D1_FACTORY_TYPE_MULTI_THREADED,
            None,
        )
    }
}

/// Fixed composition paths for the outline pieces, built once per process.
pub struct OutlinePaths {
    pub corner_cutout: CompositionPath,
    pub corner_arc: CompositionPath,
    pub circle_cutout: CompositionPath,
    pub circle_arc: CompositionPath,
    pub ear_clip: CompositionPath,
    pub ear_arc: CompositionPath,
    /// Sakura petal in a unit box (`PETAL_OUTLINE`).
    pub petal: CompositionPath,
}

impl OutlinePaths {
    pub fn new(factory: &ID2D1Factory1) -> Result<Self> {
        Ok(Self {
            corner_cutout: composition_path(&cutout_geometry(factory, corner_point)?)?,
            corner_arc: composition_path(&open_path(factory, corner_point)?)?,
            circle_cutout: composition_path(&cutout_geometry(factory, circle_point)?)?,
            circle_arc: composition_path(&open_path(factory, circle_point)?)?,
            ear_clip: composition_path(&ear_clip_geometry(factory)?)?,
            ear_arc: composition_path(&open_path(factory, ear_point)?)?,
            petal: petal_path(factory)?,
        })
    }
}

/// A cherry-blossom petal in a unit box, y down: narrow base at the bottom, widest above the
/// middle, two rounded lobes with a small notch between them at the top.
pub const PETAL_OUTLINE: [(f32, f32); 16] = [
    (0.50, 1.00),
    (0.64, 0.90),
    (0.78, 0.72),
    (0.88, 0.50),
    (0.90, 0.30),
    (0.84, 0.14),
    (0.72, 0.04),
    (0.60, 0.06),
    (0.50, 0.18),
    (0.40, 0.06),
    (0.28, 0.04),
    (0.16, 0.14),
    (0.10, 0.30),
    (0.12, 0.50),
    (0.22, 0.72),
    (0.36, 0.90),
];

fn petal_path(factory: &ID2D1Factory1) -> Result<CompositionPath> {
    let pts = PETAL_OUTLINE.map(pt);
    composition_path(&filled_path(factory, &[&pts], D2D1_FILL_MODE_WINDING)?)
}

/// Everything except the area between the canonical corner and the unit curve `f`.
fn cutout_geometry(factory: &ID2D1Factory1, f: UnitCurve) -> Result<ID2D1PathGeometry1> {
    let m = CUT_MARGIN;
    let mut piece = Vec::with_capacity(PATH_SEGMENTS + 5);
    piece.push(pt((-m, -m)));
    piece.push(pt((-m, 1.0)));
    for i in 0..=PATH_SEGMENTS {
        piece.push(pt(f(i as f32 / PATH_SEGMENTS as f32)));
    }
    piece.push(pt((1.0, -m)));
    let outer = [
        pt((-BIG, -BIG)),
        pt((BIG, -BIG)),
        pt((BIG, BIG)),
        pt((-BIG, BIG)),
    ];
    filled_path(factory, &[&outer, &piece], D2D1_FILL_MODE_ALTERNATE)
}

/// Region kept by the left-ear clip: everything right of x = 0, plus the ear between the monitor
/// edge and the concave arc. Unit ear radius; the body's left edge is x = 0.
fn ear_clip_geometry(factory: &ID2D1Factory1) -> Result<ID2D1PathGeometry1> {
    let m = CUT_MARGIN;
    let mut kept = Vec::with_capacity(PATH_SEGMENTS + 6);
    kept.push(pt((-1.0, -m)));
    for i in 0..=PATH_SEGMENTS {
        kept.push(pt(ear_point(i as f32 / PATH_SEGMENTS as f32)));
    }
    kept.push(pt((0.0, BIG)));
    kept.push(pt((BIG, BIG)));
    kept.push(pt((BIG, -m)));
    filled_path(factory, &[&kept], D2D1_FILL_MODE_ALTERNATE)
}

/// Closed filled figures. The corner cutout needs ALTERNATE (its hole); overlapping figures that
/// must all stay filled need WINDING.
fn filled_path(
    factory: &ID2D1Factory1,
    figures: &[&[D2D_POINT_2F]],
    mode: D2D1_FILL_MODE,
) -> Result<ID2D1PathGeometry1> {
    // SAFETY: plain D2D geometry construction; every pointer is a live local or slice.
    unsafe {
        let g = factory.CreatePathGeometry()?;
        let sink = g.Open()?;
        sink.SetFillMode(mode);
        for f in figures {
            if let Some((first, rest)) = f.split_first() {
                sink.BeginFigure(*first, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLines(rest);
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
        }
        sink.Close()?;
        Ok(g)
    }
}

fn open_path(factory: &ID2D1Factory1, f: impl Fn(f32) -> (f32, f32)) -> Result<ID2D1PathGeometry1> {
    let pts: Vec<D2D_POINT_2F> = (0..=PATH_SEGMENTS)
        .map(|i| pt(f(i as f32 / PATH_SEGMENTS as f32)))
        .collect();
    // SAFETY: as above.
    unsafe {
        let g = factory.CreatePathGeometry()?;
        let sink = g.Open()?;
        sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLines(&pts[1..]);
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        Ok(g)
    }
}

/// Hands a D2D geometry to the compositor (Windows.Graphics.IGeometrySource2D interop).
#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct GeometrySource(ID2D1Geometry);

impl IGeometrySource2D_Impl for GeometrySource_Impl {}

impl IGeometrySource2DInterop_Impl for GeometrySource_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }

    fn TryGetGeometryUsingFactory(
        &self,
        _factory: windows::core::Ref<windows::Win32::Graphics::Direct2D::ID2D1Factory>,
    ) -> Result<ID2D1Geometry> {
        Err(E_NOTIMPL.into())
    }
}

/// Hands any D2D geometry to the compositor.
pub fn composition_path_from(g: &ID2D1Geometry) -> Result<CompositionPath> {
    let src: IGeometrySource2D = GeometrySource(g.clone()).into();
    CompositionPath::Create(&src)
}

fn composition_path(g: &ID2D1PathGeometry1) -> Result<CompositionPath> {
    use windows::core::Interface;
    composition_path_from(&g.cast()?)
}

/// Size of the acrylic noise tile, px (ARCHITECTURE §8.2).
pub const NOISE_TILE: f32 = 64.0;

/// Deterministic noise dots for the tile in three brightness levels.
pub fn noise_dots(per_level: usize) -> [Vec<(f32, f32)>; 3] {
    let mut seed = 0x9E37_79B9_u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut levels: [Vec<(f32, f32)>; 3] = Default::default();
    for level in levels.iter_mut() {
        for _ in 0..per_level {
            let x = (next() % NOISE_TILE as u32) as f32;
            let y = (next() % NOISE_TILE as u32) as f32;
            level.push((x, y));
        }
    }
    levels
}

/// One-pixel squares at `centers`, as one filled path.
pub fn squares_path(factory: &ID2D1Factory1, centers: &[(f32, f32)]) -> Result<CompositionPath> {
    let figures: Vec<[D2D_POINT_2F; 4]> = centers
        .iter()
        .map(|&(x, y)| {
            [
                pt((x, y)),
                pt((x + 1.0, y)),
                pt((x + 1.0, y + 1.0)),
                pt((x, y + 1.0)),
            ]
        })
        .collect();
    let refs: Vec<&[D2D_POINT_2F]> = figures.iter().map(|f| &f[..]).collect();
    // WINDING: two dots on the same pixel must not cancel each other out.
    composition_path(&filled_path(factory, &refs, D2D1_FILL_MODE_WINDING)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poly(mode: Mode, w: f32, h: f32, r: f32) -> Vec<(f32, f32)> {
        let mut buf = [(0.0, 0.0); REGION_POINTS];
        let o = outline(mode, w, h, r, EAR_DIP);
        let n = outline_points(w, h, &o, &mut buf);
        buf[..n].to_vec()
    }

    fn cross(o: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    }

    const CASES: [(f32, f32, f32); 6] = [
        (200.0, 36.0, 18.0),
        (216.0, 40.0, 20.0),
        (420.0, 208.0, 28.0),
        (420.0, 300.0, 28.0),
        (300.0, 44.0, 22.0),
        (360.0, 28.0, 14.0),
    ];

    /// Compact, Peek, Alert and Game strip (UI_SPEC §2): radius = height / 2.
    const PILLS: [(f32, f32, f32); 4] = [
        (200.0, 36.0, 18.0),
        (216.0, 40.0, 20.0),
        (300.0, 44.0, 22.0),
        (360.0, 28.0, 14.0),
    ];

    #[test]
    fn pill_ends_are_true_semicircles() {
        for mode in [Mode::Notch, Mode::Floating] {
            for (w, h, r) in PILLS {
                let o = outline(mode, w, h, r, EAR_DIP);
                assert!(!o.squircle, "{mode:?} {w}x{h}");
                // A circular arc of radius h / 2: 0 DIP from a semicircle.
                assert!((o.bottom - h / 2.0).abs() < 1e-4);
                if mode == Mode::Floating {
                    assert_eq!(o.top, o.bottom);
                }
            }
        }
    }

    #[test]
    fn card_corners_are_the_continuous_curvature_squircle() {
        for mode in [Mode::Notch, Mode::Floating] {
            for h in [208.0, 218.0, 150.0, 300.0] {
                let o = outline(mode, 420.0, h, 28.0, EAR_DIP);
                assert!(o.squircle);
                assert!(
                    (o.bottom - 28.0 * EXTENT_PER_RADIUS).abs() < 1e-3,
                    "unclamped"
                );
                assert!((o.bottom_radius() - 28.0).abs() < 1e-3);
            }
        }
    }

    /// Largest distance between a squircle corner of extent `e` and a circle corner of radius
    /// `c`, sampled along the squircle (both share the corner and the edges).
    fn curve_gap(e: f32, c: f32) -> f32 {
        let mut gap = 0.0f32;
        for i in 0..=400 {
            let (x, y) = corner_point(i as f32 / 400.0);
            let (x, y) = (x * e, y * e);
            let d = if x <= c && y <= c {
                (c - ((c - x).powi(2) + (c - y).powi(2)).sqrt()).abs()
            } else {
                x.min(y)
            };
            gap = gap.max(d);
        }
        gap
    }

    #[test]
    fn morph_between_pill_and_card_never_jumps() {
        // Both shape springs share parameters, so every dimension follows one progress value;
        // include spring overshoot on both sides.
        for mode in [Mode::Notch, Mode::Floating] {
            let at = |g: f32| {
                let lerp = |a: f32, b: f32| a + (b - a) * g;
                let r = lerp(18.0, 28.0);
                (
                    outline(mode, lerp(200.0, 420.0), lerp(36.0, 208.0), r, EAR_DIP),
                    r,
                )
            };
            let steps = 4000;
            let (mut prev, _) = at(-0.15);
            let mut switches = 0;
            for i in 1..=steps {
                let g = -0.15 + 1.3 * i as f32 / steps as f32;
                let (o, r) = at(g);
                if o.squircle != prev.squircle {
                    switches += 1;
                    // The geometry swap moves the outline by well under one pixel.
                    let (e, c) = if o.squircle {
                        (o.bottom, prev.bottom)
                    } else {
                        (prev.bottom, o.bottom)
                    };
                    let gap = curve_gap(e, c);
                    assert!(
                        gap < 0.025 * r && gap < 0.6,
                        "{mode:?} g={g}: swap moves {gap} DIP"
                    );
                } else {
                    let jump = (o.bottom - prev.bottom).abs().max((o.top - prev.top).abs());
                    assert!(jump < 0.1, "{mode:?} g={g}: corner jumps {jump} DIP");
                }
                prev = o;
            }
            assert_eq!(switches, 1, "{mode:?}: one swap per transition");
        }
    }

    #[test]
    fn squircle_stays_within_a_pixel_of_its_circle() {
        for r in [18.0f32, 20.0, 28.0] {
            assert!(curve_gap(r * EXTENT_PER_RADIUS, r) < 0.021 * r, "{r}");
        }
    }

    #[test]
    fn extent_matches_a_circle_at_45_degrees() {
        let r = 28.0f32;
        let e = r * EXTENT_PER_RADIUS;
        let (x, y) = corner_point(0.5);
        let circle = r * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        assert!(
            (x * e - circle).abs() < 0.1 && (y * e - circle).abs() < 0.1,
            "{} vs {circle}",
            x * e
        );
    }

    #[test]
    fn corner_curve_meets_both_edges_tangentially() {
        assert_eq!(corner_point(0.0), (0.0, 1.0));
        let (x1, y1) = corner_point(1.0);
        assert!(x1.abs() > 0.999 && y1.abs() < 1e-6);
        // Continuous curvature: near the joint the curve hugs the edge far closer than a circle.
        let (x, y) = corner_point(0.05);
        let circle_x = 1.0 - (1.0 - (1.0 - y).powi(2)).sqrt();
        assert!(x < circle_x, "x={x} circle={circle_x}");
    }

    #[test]
    fn flattened_outline_is_closed_and_inside_the_box() {
        for mode in [Mode::Notch, Mode::Floating] {
            for (w, h, r) in CASES {
                let p = poly(mode, w, h, r);
                assert!(p.len() >= 4 && p.len() <= REGION_POINTS);
                for q in &p {
                    assert!(q.0 >= -1e-3 && q.0 <= w + 1e-3, "{mode:?} {q:?}");
                    assert!(q.1 >= -1e-3 && q.1 <= h + 1e-3, "{mode:?} {q:?}");
                }
                for i in 0..p.len() {
                    assert_ne!(p[i], p[(i + 1) % p.len()], "duplicate point (open seam)");
                }
                // Area (shoelace) is positive and close to the box minus four small corners.
                let area: f32 = (0..p.len())
                    .map(|i| {
                        let (a, b) = (p[i], p[(i + 1) % p.len()]);
                        a.0 * b.1 - b.0 * a.1
                    })
                    .sum::<f32>()
                    / 2.0;
                assert!(area > 0.0, "clockwise in y-down coordinates");
                assert!(area <= w * h && area > 0.75 * w * h, "{mode:?} area {area}");
            }
        }
    }

    #[test]
    fn outline_is_convex() {
        for mode in [Mode::Notch, Mode::Floating] {
            for (w, h, r) in CASES {
                let p = poly(mode, w, h, r);
                for i in 0..p.len() {
                    let c = cross(p[i], p[(i + 1) % p.len()], p[(i + 2) % p.len()]);
                    assert!(c >= -1e-3, "{mode:?} {w}x{h} concave at {i}: {c}");
                }
            }
        }
    }

    #[test]
    fn notch_has_square_top_and_floating_does_not() {
        let n = poly(Mode::Notch, 420.0, 208.0, 28.0);
        assert!(n.contains(&(0.0, 0.0)) && n.contains(&(420.0, 0.0)));
        let f = poly(Mode::Floating, 420.0, 208.0, 28.0);
        assert!(!f.contains(&(0.0, 0.0)) && !f.contains(&(420.0, 0.0)));
        // Square corners are inside the hit region only in notch mode.
        assert!(inside_polygon((0.5, 0.5), &n));
        assert!(!inside_polygon((0.5, 0.5), &f));
        // The centre is always inside.
        assert!(inside_polygon((210.0, 104.0), &n) && inside_polygon((210.0, 104.0), &f));
    }

    #[test]
    fn extents_never_overlap() {
        for (w, h, r) in CASES {
            let o = outline(Mode::Floating, w, h, r, EAR_DIP);
            assert!(o.top + o.bottom <= h + 1e-4 && 2.0 * o.top <= w + 1e-4);
            let o = outline(Mode::Notch, w, h, r, EAR_DIP);
            assert_eq!(o.top, 0.0);
            assert!(o.bottom <= h - EAR_DIP + 1e-4 && 2.0 * o.bottom <= w + 1e-4);
        }
        let z = outline(Mode::Floating, 0.0, 0.0, 10.0, EAR_DIP);
        assert_eq!((z.top, z.bottom), (0.0, 0.0));
        let n = outline(Mode::Notch, 100.0, 50.0, -3.0, EAR_DIP);
        assert_eq!(n.bottom, 0.0);
    }

    #[test]
    fn corner_transforms_map_the_unit_corner_onto_the_body_corners() {
        let apply = |m: [f32; 6], p: (f32, f32)| {
            (
                m[0] * p.0 + m[2] * p.1 + m[4],
                m[1] * p.0 + m[3] * p.1 + m[5],
            )
        };
        let (w, h, e) = (420.0, 208.0, 44.8);
        assert_eq!(
            apply(corner_transform(Corner::TopLeft, w, h, e), (0.0, 0.0)),
            (0.0, 0.0)
        );
        assert_eq!(
            apply(corner_transform(Corner::TopRight, w, h, e), (0.0, 0.0)),
            (w, 0.0)
        );
        assert_eq!(
            apply(corner_transform(Corner::BottomLeft, w, h, e), (0.0, 0.0)),
            (0.0, h)
        );
        assert_eq!(
            apply(corner_transform(Corner::BottomRight, w, h, e), (0.0, 0.0)),
            (w, h)
        );
        // The curve end on the edge lands exactly at the extent.
        let p = apply(
            corner_transform(Corner::BottomRight, w, h, e),
            corner_point(1.0),
        );
        assert!((p.0 - (w - e)).abs() < 1e-3 && (p.1 - h).abs() < 1e-3);
        // Ear arcs start on the monitor edge, outside the body, and end on the body edge.
        let l = apply(ear_transform(false, w, 10.0), ear_point(0.0));
        assert!((l.0 + 10.0).abs() < 1e-4 && l.1.abs() < 1e-4);
        let r = apply(ear_transform(true, w, 10.0), ear_point(1.0));
        assert!((r.0 - w).abs() < 1e-4 && (r.1 - 10.0).abs() < 1e-4);
    }

    /// Distance from `p` to the closed polygon `poly`.
    fn distance_to_polygon(p: (f32, f32), poly: &[(f32, f32)]) -> f32 {
        let mut best = f32::INFINITY;
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            let (abx, aby) = (b.0 - a.0, b.1 - a.1);
            let len2 = abx * abx + aby * aby;
            let t = if len2 > 0.0 {
                (((p.0 - a.0) * abx + (p.1 - a.1) * aby) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (dx, dy) = (a.0 + t * abx - p.0, a.1 + t * aby - p.1);
            best = best.min((dx * dx + dy * dy).sqrt());
        }
        best
    }

    /// Even-odd point-in-polygon test.
    fn inside_polygon(p: (f32, f32), poly: &[(f32, f32)]) -> bool {
        let mut inside = false;
        let mut j = poly.len().wrapping_sub(1);
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[j]);
            if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
                inside = !inside;
            }
            j = i;
        }
        inside
    }

    #[test]
    fn noise_dots_are_deterministic_and_inside_the_tile() {
        let a = noise_dots(64);
        assert_eq!(a, noise_dots(64));
        for level in &a {
            assert_eq!(level.len(), 64);
            assert!(level
                .iter()
                .all(|p| p.0 >= 0.0 && p.0 < NOISE_TILE && p.1 >= 0.0 && p.1 < NOISE_TILE));
        }
    }

    #[test]
    fn polygon_distance_helpers() {
        let sq = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!((distance_to_polygon((5.0, 5.0), &sq) - 5.0).abs() < 1e-5);
        assert!((distance_to_polygon((1.0, 5.0), &sq) - 1.0).abs() < 1e-5);
        assert!(inside_polygon((5.0, 5.0), &sq));
        assert!(!inside_polygon((11.0, 5.0), &sq));
    }
}
