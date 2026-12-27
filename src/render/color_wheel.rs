//! Colour wheel math for Settings › Widgets: HSV <-> RGB, the wheel's wedge outline and the
//! pointer-to-colour mapping. Pure, unit tested.
//!
//! The wheel is drawn by composition, not as pixels: `WEDGES` triangles, each filled with a
//! linear gradient between the hues of its two edges, under a white radial gradient (opaque at
//! the centre, clear at the rim). White blended over a pure hue by (1 - r/R) is exactly HSV with
//! S = r/R and V = 1, so no bitmap and no graphics device are needed (a drawing surface would
//! need the WARP device, which the app keeps for the process lifetime once created).
//! Angle 0 is east and angles grow clockwise on screen (y down), as `atan2(dy, dx)` gives them.

/// Wedges around the wheel (5 degrees each).
pub const WEDGES: usize = 72;
/// Each wedge reaches this far (degrees) into its neighbours, so antialiased edges overlap
/// instead of leaving hairline seams.
const OVERLAP_DEG: f32 = 0.6;

/// Hue (degrees, any value), saturation and value (0..=1) to 8-bit sRGB.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0) / 60.0;
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let q = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    (q(r), q(g), q(b))
}

/// 8-bit sRGB to (hue degrees 0..360, saturation, value).
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= f32::EPSILON {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= f32::EPSILON { 0.0 } else { d / max };
    (h.rem_euclid(360.0), s, max)
}

/// The point at `deg` on a circle of `radius` around the origin (screen axes).
pub fn polar(deg: f32, radius: f32) -> (f32, f32) {
    let a = deg.to_radians();
    (radius * a.cos(), radius * a.sin())
}

/// Hue at the start edge of wedge `k`.
pub fn wedge_hue(k: usize) -> f32 {
    k as f32 * 360.0 / WEDGES as f32
}

/// A point in pixels.
pub type Pt = (f32, f32);

/// Wedge `k` as a triangle around centre `c` with `radius` (pixels), slightly widened, and the
/// gradient end points (its two rim corners) that run from `wedge_hue(k)` to `wedge_hue(k+1)`.
pub fn wedge(k: usize, c: Pt, radius: f32) -> ([Pt; 3], Pt, Pt) {
    let (a0, a1) = (wedge_hue(k), wedge_hue(k + 1));
    // The outer corners sit a little past the rim so the chord never cuts inside the circle
    // that clips the wheel (sagitta of a 5 degree chord).
    let r = radius / (2.5f32).to_radians().cos();
    let p = |deg: f32| {
        let (x, y) = polar(deg, r);
        (c.0 + x, c.1 + y)
    };
    let tri = [c, p(a0 - OVERLAP_DEG), p(a1 + OVERLAP_DEG)];
    (tri, p(a0), p(a1))
}

/// Hue and saturation for a pointer at (dx, dy) from the wheel centre. Outside the wheel the
/// point is clamped to the rim, so a drag past the edge keeps moving smoothly along it.
pub fn pick(dx: f32, dy: f32, radius: f32) -> (f32, f32) {
    let d = (dx * dx + dy * dy).sqrt();
    let s = if radius > 0.0 {
        (d / radius).min(1.0)
    } else {
        0.0
    };
    let h = if d <= f32::EPSILON {
        0.0
    } else {
        dy.atan2(dx).to_degrees().rem_euclid(360.0)
    };
    (h, s)
}

/// The knob's offset from the centre for (hue, saturation).
pub fn knob(h: f32, s: f32, radius: f32) -> (f32, f32) {
    polar(h, s.clamp(0.0, 1.0) * radius)
}

/// Value (brightness) for a pointer at `x` over a slider from `x0`, `w` wide; clamped.
pub fn slider_value(x: f32, x0: f32, w: f32) -> f32 {
    if w <= 0.0 {
        return 1.0;
    }
    ((x - x0) / w).clamp(0.0, 1.0)
}

/// "#RRGGBB" for display.
pub fn hex(rgb: (u8, u8, u8)) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb.0, rgb.1, rgb.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.02
    }

    #[test]
    fn primaries_round_trip() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), (255, 0, 0));
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), (0, 255, 0));
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), (0, 0, 255));
        assert_eq!(hsv_to_rgb(60.0, 1.0, 1.0), (255, 255, 0));
        assert_eq!(hsv_to_rgb(360.0, 1.0, 1.0), (255, 0, 0));
        assert_eq!(hsv_to_rgb(200.0, 0.0, 1.0), (255, 255, 255));
        assert_eq!(hsv_to_rgb(200.0, 1.0, 0.0), (0, 0, 0));
        for (r, g, b) in [(12, 200, 99), (255, 128, 0), (40, 40, 40), (90, 10, 250)] {
            let (h, s, v) = rgb_to_hsv(r, g, b);
            let (r2, g2, b2) = hsv_to_rgb(h, s, v);
            assert!((i16::from(r) - i16::from(r2)).abs() <= 1, "{r} {r2}");
            assert!((i16::from(g) - i16::from(g2)).abs() <= 1);
            assert!((i16::from(b) - i16::from(b2)).abs() <= 1);
        }
    }

    #[test]
    fn white_over_hue_is_hsv_saturation() {
        // The wheel's radial white overlay: white * (1 - s) + hue * s == HSV(h, s, 1).
        let s = 0.4f32;
        let (hr, hg, hb) = hsv_to_rgb(200.0, 1.0, 1.0);
        let blend = |c: u8| (255.0 * (1.0 - s) + f32::from(c) * s).round() as i16;
        let (r, g, b) = hsv_to_rgb(200.0, s, 1.0);
        assert!((blend(hr) - i16::from(r)).abs() <= 1);
        assert!((blend(hg) - i16::from(g)).abs() <= 1);
        assert!((blend(hb) - i16::from(b)).abs() <= 1);
    }

    #[test]
    fn pick_clamps_to_the_rim_and_matches_the_knob() {
        let (h, s) = pick(50.0, 0.0, 100.0);
        assert!(close(h, 0.0) && close(s, 0.5));
        let (h, s) = pick(0.0, 100.0, 100.0);
        assert!(close(h, 90.0) && close(s, 1.0));
        // Past the edge: saturation stays 1, the hue keeps following the angle.
        let (h, s) = pick(-300.0, -1.0, 100.0);
        assert!(close(s, 1.0) && h > 179.0 && h < 181.0);
        assert_eq!(pick(0.0, 0.0, 100.0), (0.0, 0.0));
        for (h, s) in [(10.0, 0.3), (135.0, 0.9), (300.0, 1.0)] {
            let (x, y) = knob(h, s, 80.0);
            let (h2, s2) = pick(x, y, 80.0);
            assert!(close(h, h2) && close(s, s2));
        }
    }

    #[test]
    fn wedges_cover_the_circle() {
        let c = (100.0, 100.0);
        for k in 0..WEDGES {
            let (tri, a, b) = wedge(k, c, 80.0);
            assert_eq!(tri[0], c);
            // Rim corners lie at or just beyond the radius.
            for p in [tri[1], tri[2], a, b] {
                let d = ((p.0 - c.0).powi(2) + (p.1 - c.1).powi(2)).sqrt();
                assert!((80.0..=80.2).contains(&d), "{d}");
            }
        }
        assert!(close(wedge_hue(WEDGES), 360.0));
    }

    #[test]
    fn slider_clamps() {
        assert_eq!(slider_value(-5.0, 0.0, 100.0), 0.0);
        assert_eq!(slider_value(150.0, 0.0, 100.0), 1.0);
        assert!(close(slider_value(25.0, 0.0, 100.0), 0.25));
        assert_eq!(hex((255, 8, 0)), "#FF0800");
    }
}
