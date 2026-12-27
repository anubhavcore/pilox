//! Album-art colour (ARCHITECTURE §8.4): a 12-bin hue histogram of the 32 x 32 artwork weighted
//! by saturation x value; the peak bin's mean colour, with its lightness moved until it has at
//! least 3:1 contrast against the island body. Pure and unit tested.

use crate::render::theme::Rgba;

pub const SMALL: usize = 32;
const BINS: usize = 12;
/// Minimum contrast of the tint against the body.
pub const MIN_CONTRAST: f32 = 3.0;

/// Dominant colour of premultiplied BGRA pixels (`SMALL * SMALL * 4` bytes). None when the art
/// is greyscale (no bin gathers enough weight), so the theme accent stays.
pub fn dominant(pbgra: &[u8]) -> Option<(u8, u8, u8)> {
    let mut weight = [0.0f32; BINS];
    let mut sum = [[0.0f32; 3]; BINS];
    for px in pbgra.as_chunks::<4>().0 {
        let a = f32::from(px[3]) / 255.0;
        if a < 0.5 {
            continue;
        }
        // Un-premultiply.
        let (r, g, b) = (
            f32::from(px[2]) / 255.0 / a,
            f32::from(px[1]) / 255.0 / a,
            f32::from(px[0]) / 255.0 / a,
        );
        let (h, s, v) = hsv(r.min(1.0), g.min(1.0), b.min(1.0));
        let w = s * v;
        if w <= 0.0 {
            continue;
        }
        let bin = ((h / 360.0 * BINS as f32) as usize).min(BINS - 1);
        weight[bin] += w;
        sum[bin][0] += r * w;
        sum[bin][1] += g * w;
        sum[bin][2] += b * w;
    }
    let (best, &w) = weight
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    // Less than ~2 % of the area at full saturation: treat as colourless.
    if w <= 0.0 || w < 0.02 * (pbgra.len() / 4) as f32 {
        return None;
    }
    let c = |i: usize| (sum[best][i] / w * 255.0).round().clamp(0.0, 255.0) as u8;
    Some((c(0), c(1), c(2)))
}

/// Averages 3 x 3 blocks of a `size` x `size` BGRA image into `SMALL` x `SMALL` (the 96 px
/// artwork gives the 32 px colour pass without a second decode).
pub fn downsample3(pbgra: &[u8], size: usize) -> Vec<u8> {
    let mut out = vec![0u8; SMALL * SMALL * 4];
    if size < SMALL * 3 || pbgra.len() < size * size * 4 {
        return out;
    }
    for y in 0..SMALL {
        for x in 0..SMALL {
            for c in 0..4 {
                let mut sum = 0u32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        sum += u32::from(pbgra[((y * 3 + dy) * size + x * 3 + dx) * 4 + c]);
                    }
                }
                out[(y * SMALL + x) * 4 + c] = (sum / 9) as u8;
            }
        }
    }
    out
}

/// `colour` with its HSL lightness raised (dark body) or lowered (light body) until the contrast
/// against `body` is at least `MIN_CONTRAST`.
pub fn with_contrast(colour: (u8, u8, u8), body: (u8, u8, u8)) -> Rgba {
    let to_f = |c: (u8, u8, u8)| {
        (
            f32::from(c.0) / 255.0,
            f32::from(c.1) / 255.0,
            f32::from(c.2) / 255.0,
        )
    };
    let body_f = to_f(body);
    let (h, s, mut l) = hsl(to_f(colour));
    let lighten = luminance(body_f) < 0.5;
    for _ in 0..60 {
        if contrast(hsl_to_rgb(h, s, l), body_f) >= MIN_CONTRAST {
            break;
        }
        l = if lighten {
            (l + 0.02).min(1.0)
        } else {
            (l - 0.02).max(0.0)
        };
    }
    let (r, g, b) = hsl_to_rgb(h, s, l);
    let u = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgba {
        r: u(r),
        g: u(g),
        b: u(b),
        a: 255,
    }
}

fn hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn hsl(c: (f32, f32, f32)) -> (f32, f32, f32) {
    let (h, _, _) = hsv(c.0, c.1, c.2);
    let max = c.0.max(c.1).max(c.2);
    let min = c.0.min(c.1).min(c.2);
    let l = (max + min) / 2.0;
    let d = max - min;
    let s = if d <= 0.0 {
        0.0
    } else {
        d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6)
    };
    (h, s.min(1.0), l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

/// WCAG relative luminance of a straight sRGB colour in 0..=1.
pub fn luminance(c: (f32, f32, f32)) -> f32 {
    let lin = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

pub fn contrast(a: (f32, f32, f32), b: (f32, f32, f32)) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opaque fixture: `n` pixels of `c` (r, g, b), the rest of the 32 x 32 in `rest`.
    fn fixture(c: (u8, u8, u8), n: usize, rest: (u8, u8, u8)) -> Vec<u8> {
        let mut v = Vec::with_capacity(SMALL * SMALL * 4);
        for i in 0..SMALL * SMALL {
            let p = if i < n { c } else { rest };
            v.extend_from_slice(&[p.2, p.1, p.0, 255]);
        }
        v
    }

    #[test]
    fn dominant_hue_wins_over_area_of_grey() {
        // A third orange, the rest mid grey: grey has no saturation, so orange wins.
        let px = fixture((240, 130, 30), 340, (128, 128, 128));
        let (r, g, b) = dominant(&px).expect("orange");
        assert!(r > 200 && (100..160).contains(&g) && b < 60, "{r} {g} {b}");
    }

    #[test]
    fn saturation_weight_beats_pixel_count() {
        // 300 vivid blue pixels against 724 dull red ones.
        let px = fixture((20, 60, 250), 300, (120, 90, 85));
        let (r, _, b) = dominant(&px).expect("blue");
        assert!(b > 200 && r < 60);
    }

    #[test]
    fn greyscale_and_transparent_art_give_none() {
        assert_eq!(dominant(&fixture((200, 200, 200), 500, (20, 20, 20))), None);
        assert_eq!(dominant(&vec![0u8; SMALL * SMALL * 4]), None);
        assert_eq!(dominant(&[]), None);
    }

    #[test]
    fn premultiplied_input_is_unpremultiplied() {
        // Half-transparent pure red stored premultiplied (128, 0, 0, 128) is still red.
        let mut px = Vec::new();
        for _ in 0..SMALL * SMALL {
            px.extend_from_slice(&[0, 0, 128, 128]);
        }
        let (r, g, b) = dominant(&px).expect("red");
        assert!(r > 250 && g < 5 && b < 5);
    }

    #[test]
    fn contrast_is_raised_on_dark_and_lowered_on_light_bodies() {
        let near_black = (0x0B, 0x0B, 0x0D);
        let dark_navy = (20, 20, 70);
        let t = with_contrast(dark_navy, near_black);
        let f = |c: Rgba| {
            (
                f32::from(c.r) / 255.0,
                f32::from(c.g) / 255.0,
                f32::from(c.b) / 255.0,
            )
        };
        let nb = (11.0 / 255.0, 11.0 / 255.0, 13.0 / 255.0);
        assert!(contrast(f(t), nb) >= MIN_CONTRAST, "{t:?}");
        let sakura = (0xFF, 0xD1, 0xDC);
        let pink = with_contrast((0xF5, 0xA9, 0xC0), sakura);
        let sk = (1.0, 0xD1 as f32 / 255.0, 0xDC as f32 / 255.0);
        assert!(contrast(f(pink), sk) >= MIN_CONTRAST, "{pink:?}");
        // A colour that already contrasts is kept.
        let keep = with_contrast((250, 200, 40), near_black);
        assert!(keep.r >= 248 && keep.g >= 198 && keep.b <= 42, "{keep:?}");
    }

    #[test]
    fn downsample_averages_blocks() {
        let mut big = vec![0u8; 96 * 96 * 4];
        for (i, px) in big.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % 96, i / 96);
            let v = if (x + y) % 2 == 0 { 90 } else { 0 };
            px.copy_from_slice(&[v, v, v, 255]);
        }
        let s = downsample3(&big, 96);
        assert_eq!(s.len(), SMALL * SMALL * 4);
        assert!(s
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| (40..=50).contains(&p[0]) && p[3] == 255));
        assert!(downsample3(&[], 96).iter().all(|&b| b == 0));
    }

    #[test]
    fn hsl_round_trip() {
        for c in [
            (0.9, 0.5, 0.1),
            (0.1, 0.2, 0.8),
            (0.3, 0.9, 0.4),
            (0.5, 0.5, 0.5),
        ] {
            let (h, s, l) = hsl(c);
            let (r, g, b) = hsl_to_rgb(h, s, l);
            assert!((r - c.0).abs() < 1e-3 && (g - c.1).abs() < 1e-3 && (b - c.2).abs() < 1e-3);
        }
    }
}
