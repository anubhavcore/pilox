//! "Pilox Stencil": the Mond clock's display face, drawn as filled polygons instead of a font
//! (Step 7c-polish). Pure: no OS, no drawing; the renderer turns the figures into one path
//! (render/text.rs) and fills it like any shaped line, so shadow and colour work unchanged.
//!
//! Original geometric capitals for the 15 letters of the English weekdays (A D E F H I M N O R
//! S T U W Y): wide, open, bold uniform strokes, slanted
//! strokes cut flat at the cap and base lines, M as "\/|", N as "\|", D open on the left, A
//! with a split right leg instead of a crossbar, Y as one long diagonal with a short arm. Any
//! other character returns None, so the caller falls back to the next family of the list
//! (another language's weekday names).
//!
//! Units: a glyph is designed on a cap height of 1.0 (y down, 0 = cap line, 1 = base line) and
//! scaled by the line's size, so `size` is the cap height in DIP.

/// Stroke width as a fraction of the cap height (about 7.4 DIP at 53).
const T: f32 = 0.14;
const H: f32 = T * 0.5;
/// Outer corner radius of the round letters (O, D, U), cap heights.
const ROUND: f32 = 0.42;
/// Advance of a space, cap heights.
const SPACE: f32 = 0.45;
/// Points per quarter circle.
const ARC_STEPS: usize = 8;

pub type Figure = Vec<(f32, f32)>;

/// A laid-out line: closed figures in DIP (origin at the cap line's left end) and the layout box.
pub struct Stencil {
    pub figures: Vec<Figure>,
    /// Advance width including the spacing after every glyph (as a text layout reports it).
    pub width: f32,
    /// The cap height.
    pub height: f32,
}

/// Lays `text` out at cap height `size` with `spacing` DIP after every glyph. None when any
/// character has no stencil glyph. Pure.
pub fn layout(text: &str, size: f32, spacing: f32) -> Option<Stencil> {
    let size = size.max(1.0);
    let mut figures = Vec::new();
    let mut pen = 0.0f32;
    for ch in text.chars() {
        let advance = if ch == ' ' {
            SPACE
        } else {
            let (w, figs) = glyph(ch.to_ascii_uppercase())?;
            for f in figs {
                figures.push(
                    f.into_iter()
                        .map(|(x, y)| (pen + x.clamp(0.0, w) * size, y.clamp(0.0, 1.0) * size))
                        .collect(),
                );
            }
            w
        };
        pen += advance * size + spacing;
    }
    Some(Stencil {
        figures,
        width: pen.max(0.0),
        height: size,
    })
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Figure {
    vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
}

/// Horizontal half-width of a stroke of width `T` along a line rising `dy` over `dx`.
fn half_cut(dx: f32, dy: f32) -> f32 {
    H * (dx * dx + dy * dy).sqrt() / dy.abs().max(1e-3)
}

/// A slanted stroke whose centre line runs from (x0, y0) to (x1, y1), cut horizontally at both
/// ends (so it sits flat on the cap and base lines).
fn slant(x0: f32, y0: f32, x1: f32, y1: f32) -> Figure {
    let c = half_cut(x1 - x0, y1 - y0);
    vec![(x0 - c, y0), (x0 + c, y0), (x1 + c, y1), (x1 - c, y1)]
}

/// Like `slant`, but the stroke's outer edge (left edge when `left`) touches `edge` at y0.
fn slant_from_edge(edge: f32, y0: f32, x1: f32, y1: f32, left: bool) -> Figure {
    // The cut depends on the slope, which depends on the centre: two rounds are plenty.
    let mut x0 = edge;
    for _ in 0..2 {
        let c = half_cut(x1 - x0, y1 - y0);
        x0 = if left { edge + c } else { edge - c };
    }
    slant(x0, y0, x1, y1)
}

/// Points of an elliptical arc around (cx, cy) from angle `a0` to `a1` (degrees, y down:
/// 0 = right, 90 = down).
fn arc(out: &mut Vec<(f32, f32)>, c: (f32, f32), r: (f32, f32), a0: f32, a1: f32) {
    let steps = ((a1 - a0).abs() / 90.0 * ARC_STEPS as f32).ceil().max(1.0) as usize;
    for i in 0..=steps {
        let a = (a0 + (a1 - a0) * i as f32 / steps as f32).to_radians();
        out.push((c.0 + r.0 * a.cos(), c.1 + r.1 * a.sin()));
    }
}

/// A stroke of width `T` along a smooth centre path (the joins are tangent, so offsetting each
/// point along its normal is exact enough): one closed figure. A closed path gives a ring (the
/// inner edge runs the other way, so a non-zero fill leaves the hole).
fn band(path: &[(f32, f32)], closed: bool) -> Figure {
    let n = path.len();
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    for i in 0..n {
        let prev = if i > 0 {
            path[i - 1]
        } else if closed {
            path[n - 1]
        } else {
            path[i]
        };
        let next = if i + 1 < n {
            path[i + 1]
        } else if closed {
            path[0]
        } else {
            path[i]
        };
        let (dx, dy) = (next.0 - prev.0, next.1 - prev.1);
        let len = (dx * dx + dy * dy).sqrt().max(1e-6);
        let (nx, ny) = (-dy / len * H, dx / len * H);
        left.push((path[i].0 + nx, path[i].1 + ny));
        right.push((path[i].0 - nx, path[i].1 - ny));
    }
    let mut f = left.clone();
    if closed {
        f.push(left[0]);
        f.push(right[0]);
    }
    f.extend(right.into_iter().rev());
    f
}

/// Drops consecutive duplicate points (arc ends that meet straight runs).
fn dedup(mut p: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    p.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5);
    p
}

/// Advance width (cap heights) and figures of one capital. Pure.
fn glyph(c: char) -> Option<(f32, Vec<Figure>)> {
    // Centre-line radius of the round corners.
    let rc = ROUND - H;
    Some(match c {
        'A' => {
            let w = 1.03;
            let apex = w * 0.5;
            let left = slant_from_edge(0.0, 1.0, apex, 0.0, true);
            // The right leg mirrors the left one; it is split where a crossbar would be.
            let c = half_cut(apex, 1.0);
            let (x_top, x_bot) = (apex, w - c);
            let at = |y: f32| x_top + (x_bot - x_top) * y;
            (
                w,
                vec![
                    left,
                    slant(x_top, 0.0, at(0.48), 0.48),
                    slant(at(0.68), 0.68, x_bot, 1.0),
                ],
            )
        }
        'D' => {
            let w = 0.84;
            let mut p = vec![(0.0, H)];
            arc(&mut p, (w - ROUND, ROUND), (rc, rc), -90.0, 0.0);
            arc(&mut p, (w - ROUND, 1.0 - ROUND), (rc, rc), 0.0, 90.0);
            p.push((0.0, 1.0 - H));
            (w, vec![band(&dedup(p), false)])
        }
        'E' => {
            // Three floating bars, no stem (the reference's E): full top and bottom, a
            // slightly shorter middle.
            let w = 0.70;
            (
                w,
                vec![
                    rect(0.0, 0.0, w, T),
                    rect(0.0, 0.5 - H, w * 0.92, T),
                    rect(0.0, 1.0 - T, w, T),
                ],
            )
        }
        'F' => {
            let w = 0.74;
            (
                w,
                vec![
                    rect(0.0, 0.0, T, 1.0),
                    rect(0.0, 0.0, w, T),
                    rect(0.0, 0.5 - H, w * 0.86, T),
                ],
            )
        }
        'H' => {
            let w = 0.88;
            (
                w,
                vec![
                    rect(0.0, 0.0, T, 1.0),
                    rect(w - T, 0.0, T, 1.0),
                    rect(0.0, 0.5 - H, w, T),
                ],
            )
        }
        'I' => (T, vec![rect(0.0, 0.0, T, 1.0)]),
        'M' => {
            let w = 1.15;
            let apex = w * 0.5;
            (
                w,
                vec![
                    slant_from_edge(0.0, 0.0, apex, 1.0, true),
                    slant_from_edge(w, 0.0, apex, 1.0, false),
                    rect(w - T, 0.0, T, 1.0),
                ],
            )
        }
        'N' => {
            let w = 0.87;
            (
                w,
                vec![
                    slant_from_edge(0.0, 0.0, w - half_cut(w, 1.0), 1.0, true),
                    rect(w - T, 0.0, T, 1.0),
                ],
            )
        }
        'O' => {
            let w = 1.0;
            let mut p = Vec::new();
            arc(&mut p, (w - ROUND, ROUND), (rc, rc), -90.0, 0.0);
            arc(&mut p, (w - ROUND, 1.0 - ROUND), (rc, rc), 0.0, 90.0);
            arc(&mut p, (ROUND, 1.0 - ROUND), (rc, rc), 90.0, 180.0);
            arc(&mut p, (ROUND, ROUND), (rc, rc), 180.0, 270.0);
            (w, vec![band(&dedup(p), true)])
        }
        'R' => {
            let w = 0.84;
            // A bowl over the upper 55 %, joined to the stem, and a slanted leg.
            let (bottom, r) = (0.55, (0.55 - T) * 0.5);
            let mut p = vec![(H, H)];
            arc(&mut p, (w - H - r, H + r), (r, r), -90.0, 90.0);
            p.push((H, bottom - H));
            (
                w,
                vec![
                    rect(0.0, 0.0, T, 1.0),
                    band(&dedup(p), false),
                    slant(0.42, bottom - H, w - half_cut(w - 0.42, 1.0 - bottom), 1.0),
                ],
            )
        }
        'S' => {
            let w = 0.87;
            // Two half-round bowls of equal height joined by a short middle bar (centre line
            // at 0.5); the terminals stop just past the bowls' centres, cut flat (vertical
            // ends of horizontal strokes), which keeps the letter open like the reference.
            let r = (0.5 - H) * 0.5;
            let (c1, c2) = (H + r, w - H - r);
            let mut p = vec![(c1 + 0.08, H)];
            arc(&mut p, (c1, H + r), (r, r), 270.0, 90.0);
            arc(&mut p, (c2, 0.5 + r), (r, r), -90.0, 90.0);
            p.push((c2 - 0.04, 1.0 - H));
            (w, vec![band(&dedup(p), false)])
        }
        'T' => {
            let w = 0.9;
            (
                w,
                vec![rect(0.0, 0.0, w, T), rect((w - T) * 0.5, 0.0, T, 1.0)],
            )
        }
        'U' => {
            let w = 0.9;
            let mut p = vec![(H, 0.0)];
            arc(&mut p, (ROUND, 1.0 - ROUND), (rc, rc), 180.0, 90.0);
            arc(&mut p, (w - ROUND, 1.0 - ROUND), (rc, rc), 90.0, 0.0);
            p.push((w - H, 0.0));
            (w, vec![band(&dedup(p), false)])
        }
        'W' => {
            // The reference's W: a standalone left stroke that stops short of the base line,
            // a clean gap, then a V whose inner-left arm starts below the cap line.
            let w = 1.70;
            let tip = 1.17;
            (
                w,
                vec![
                    slant_from_edge(0.0, 0.0, 0.49, 0.81, true),
                    slant(0.90, 0.28, tip, 1.0),
                    slant_from_edge(w, 0.0, tip, 1.0, false),
                ],
            )
        }
        'Y' => {
            let w = 1.0;
            // One long stroke from the top right to the bottom left, and a short arm from the
            // top left to its middle.
            let long = slant_from_edge(w, 0.0, half_cut(w, 1.0), 1.0, false);
            let mid = (long[0].0 + long[1].0 + long[2].0 + long[3].0) * 0.25;
            (w, vec![long, slant_from_edge(0.0, 0.0, mid, 0.5, true)])
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTERS: &str = "ADEFHIMNORSTUWY";
    const DAYS: [&str; 7] = [
        "SUNDAY",
        "MONDAY",
        "TUESDAY",
        "WEDNESDAY",
        "THURSDAY",
        "FRIDAY",
        "SATURDAY",
    ];

    #[test]
    fn every_letter_stays_inside_its_advance_box() {
        for c in LETTERS.chars() {
            let (w, figs) = glyph(c).unwrap_or_else(|| panic!("no glyph for {c}"));
            assert!(w > 0.0 && !figs.is_empty(), "{c}");
            for f in &figs {
                assert!(f.len() >= 3, "{c}: degenerate figure");
                for &(x, y) in f {
                    assert!(x.is_finite() && y.is_finite(), "{c}");
                    assert!((-0.02..=w + 0.02).contains(&x), "{c}: x {x} outside 0..{w}");
                    assert!(
                        (-0.02..=1.02).contains(&y),
                        "{c}: y {y} outside the cap height"
                    );
                }
            }
        }
        // Laid out, the clamp keeps every point inside the box exactly.
        let s = layout(LETTERS, 53.0, 0.0).expect("all letters");
        for f in &s.figures {
            for &(x, y) in f {
                assert!((0.0..=s.width + 0.001).contains(&x) && (0.0..=53.0).contains(&y));
            }
        }
    }

    #[test]
    fn weekdays_lay_out_and_widths_follow_the_letters() {
        for d in DAYS {
            assert!(layout(d, 53.0, 25.0).is_some(), "{d}");
        }
        let wed = layout("WEDNESDAY", 53.0, 25.0).expect("wed").width;
        let mon = layout("MONDAY", 53.0, 25.0).expect("mon").width;
        assert!(wed > mon, "{wed} vs {mon}");
        // Width = letters + spacing after each glyph (a text layout's convention).
        let bare = layout("MONDAY", 53.0, 0.0).expect("mon").width;
        assert!((mon - bare - 6.0 * 25.0).abs() < 0.01);
        // Letter widths in cap heights: MONDAY's letters span
        // about 5.9 caps (312 DIP at 53).
        let visible = mon - 25.0 - 5.0 * 25.0;
        assert!((290.0..335.0).contains(&visible), "{visible}");
        assert_eq!(layout("monday", 53.0, 25.0).expect("lower").width, mon);
        assert_eq!(layout("MON DAY", 10.0, 0.0).expect("space").height, 10.0);
    }

    #[test]
    fn letter_spacing_range_never_overlaps_and_grows_monotonic() {
        let word = "WEDNESDAY";
        let mut last = 0.0;
        for spacing in [2.0, 45.0, 72.0] {
            let s = layout(word, 53.0, spacing).expect("wed");
            assert!(s.width > last, "{spacing}: {} <= {last}", s.width);
            last = s.width;
            // Each glyph's figures, by laying out growing prefixes: glyph k ends before
            // glyph k + 1 starts.
            let mut spans = Vec::new();
            let mut seen = 0;
            for n in 1..=word.len() {
                let p = layout(&word[..n], 53.0, spacing).expect("prefix");
                let xs = p.figures[seen..].iter().flatten().map(|&(x, _)| x);
                let (lo, hi) = xs.fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)));
                spans.push((lo, hi));
                seen = p.figures.len();
            }
            for w in spans.windows(2) {
                assert!(w[1].0 - w[0].1 >= 0.0, "{spacing}: negative gap {w:?}");
            }
        }
    }

    #[test]
    fn unknown_characters_fall_back() {
        assert!(layout("LUNDI", 53.0, 0.0).is_none(), "L has no glyph");
        assert!(layout("SONNTAG", 53.0, 0.0).is_none());
        assert!(layout("MITTWOCH", 53.0, 0.0).is_none());
        assert!(layout("", 53.0, 0.0).is_some_and(|s| s.width == 0.0));
    }
}
