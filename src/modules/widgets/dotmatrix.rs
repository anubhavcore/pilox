//! "Pilox Dot": the LED dot-matrix face of the Matte Bento widgets (numbers, clocks, metrics),
//! drawn as round dots on a 5 x 7 grid instead of from a font file (UI_SPEC "Bento cards"). Pure: no OS, no drawing. render/text.rs turns
//! the dots into one path, so a dot line is filled and recoloured like any shaped line.
//!
//! The same dots draw the pixel icons (`PixelIcon`) and decide how many dots of a LED bar are
//! lit (`lit`), so every LED element of the system shares one pitch and dot shape.
//!
//! The weather glyphs (`weather_glyph`) are two-tone: an ink layer and an accent layer on one
//! grid, one set sized for the Weather card's hero and one for its forecast row.
//!
//! Units: `size` is the em size of the line in DIP, like a font's. The cap height is 0.7 em,
//! seven rows, so the pitch (centre to centre) is a tenth of an em and a digit advances six
//! pitches (0.6 em: five columns and the gap), tabular like the display fonts it replaces.

use super::cells::Sky;

/// Rows of a glyph (the cap height).
pub const ROWS: usize = 7;
/// Dot diameter as a share of the pitch; the rest is the gap between dots.
pub const DOT: f32 = 0.78;
/// Pitch per em of the line's size.
const PITCH_EM: f32 = 0.1;

/// A glyph: its width in columns and one bit mask per row, the leftmost column the highest
/// bit of the width.
type Glyph = (u8, [u8; ROWS]);

/// The glyphs the face has. Lower-case letters draw as capitals (an LED panel has no others);
/// any other character makes the line fall back to the next family.
fn glyph(c: char) -> Option<Glyph> {
    let g: Glyph = match c.to_ascii_uppercase() {
        '0' => (5, [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E]),
        '1' => (5, [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E]),
        '2' => (5, [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F]),
        '3' => (5, [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E]),
        '4' => (5, [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02]),
        '5' => (5, [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E]),
        '6' => (5, [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E]),
        '7' => (5, [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08]),
        '8' => (5, [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E]),
        '9' => (5, [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C]),
        'A' => (5, [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]),
        'B' => (5, [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E]),
        'C' => (5, [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E]),
        'D' => (5, [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C]),
        'E' => (5, [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F]),
        'F' => (5, [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10]),
        'G' => (5, [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F]),
        'H' => (5, [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]),
        'I' => (3, [0x07, 0x02, 0x02, 0x02, 0x02, 0x02, 0x07]),
        'J' => (5, [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C]),
        'K' => (5, [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11]),
        'L' => (5, [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F]),
        'M' => (5, [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11]),
        'N' => (5, [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11]),
        'O' => (5, [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E]),
        'P' => (5, [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10]),
        'Q' => (5, [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D]),
        'R' => (5, [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11]),
        'S' => (5, [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E]),
        'T' => (5, [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04]),
        'U' => (5, [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E]),
        'V' => (5, [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04]),
        'W' => (5, [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A]),
        'X' => (5, [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11]),
        'Y' => (5, [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04]),
        'Z' => (5, [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F]),
        ':' => (1, [0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00]),
        '.' => (1, [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01]),
        ',' => (2, [0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02]),
        '-' => (3, [0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00]),
        '+' => (5, [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00]),
        '/' => (5, [0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x00]),
        '%' => (5, [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03]),
        '\u{B0}' => (3, [0x02, 0x05, 0x02, 0x00, 0x00, 0x00, 0x00]),
        ' ' => (3, [0; ROWS]),
        _ => return None,
    };
    Some(g)
}

/// A line of dots: centres and radius in DIP, the line's box from (0, 0).
#[derive(Debug, Clone, PartialEq)]
pub struct DotLayout {
    pub centres: Vec<(f32, f32)>,
    pub radius: f32,
    pub width: f32,
    pub height: f32,
}

/// The pitch (dot centre to centre) of a line of em `size`, DIP.
pub fn pitch(size: f32) -> f32 {
    size.max(1.0) * PITCH_EM
}

/// Lays `text` out in the dot face at em `size` with `spacing` DIP added after each glyph
/// (the line's letter spacing; one empty column always separates glyphs). None when a
/// character has no glyph, so the caller falls back to the next family.
pub fn layout(text: &str, size: f32, spacing: f32) -> Option<DotLayout> {
    let p = pitch(size);
    let glyphs: Vec<Glyph> = text.chars().map(glyph).collect::<Option<_>>()?;
    let mut centres = Vec::new();
    let mut x = 0.0f32;
    for (n, (w, rows)) in glyphs.iter().enumerate() {
        if n > 0 {
            x += p + spacing;
        }
        for (r, bits) in rows.iter().enumerate() {
            for col in 0..*w {
                if bits >> (w - 1 - col) & 1 == 1 {
                    centres.push((x + (f32::from(col) + 0.5) * p, (r as f32 + 0.5) * p));
                }
            }
        }
        x += f32::from(*w) * p;
    }
    Some(DotLayout {
        centres,
        radius: p * DOT * 0.5,
        width: x.max(0.0),
        height: ROWS as f32 * p,
    })
}

/// A pixel icon (PixelDotIcon): `w` columns (at most 16), one bit mask per row, leftmost
/// column highest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelIcon {
    pub w: u8,
    pub rows: &'static [u16],
}

impl PixelIcon {
    /// Dot centres of the icon at `pitch` DIP, its box from (0, 0), and that box's size.
    pub fn dots(&self, pitch: f32) -> (Vec<(f32, f32)>, (f32, f32)) {
        let mut out = Vec::new();
        for (r, bits) in self.rows.iter().enumerate() {
            for col in 0..self.w {
                if bits >> (self.w - 1 - col) & 1 == 1 {
                    out.push(((f32::from(col) + 0.5) * pitch, (r as f32 + 0.5) * pitch));
                }
            }
        }
        (
            out,
            (f32::from(self.w) * pitch, self.rows.len() as f32 * pitch),
        )
    }
}

/// A check mark, 7 x 7.
pub const ICON_CHECK: PixelIcon = PixelIcon {
    w: 7,
    rows: &[0x00, 0x01, 0x02, 0x44, 0x28, 0x10, 0x00],
};
/// A cross (cancel, end), 5 x 5.
pub const ICON_CROSS: PixelIcon = PixelIcon {
    w: 5,
    rows: &[0x11, 0x0A, 0x04, 0x0A, 0x11],
};
/// A music note, 7 x 7.
pub const ICON_NOTE: PixelIcon = PixelIcon {
    w: 7,
    rows: &[0x0F, 0x09, 0x09, 0x09, 0x1B, 0x1B, 0x00],
};

/// Play (Now Playing's transport), 5 x 7: a right-pointing triangle.
pub const ICON_PLAY: PixelIcon = PixelIcon {
    w: 5,
    rows: &[0x10, 0x18, 0x1C, 0x1E, 0x1C, 0x18, 0x10],
};
/// Pause, 5 x 7: two bars a dot apart.
pub const ICON_PAUSE: PixelIcon = PixelIcon {
    w: 5,
    rows: &[0x1B; 7],
};
/// Previous track, 6 x 7: a bar, then a triangle pointing left.
pub const ICON_PREV: PixelIcon = PixelIcon {
    w: 6,
    rows: &[0x21, 0x23, 0x27, 0x2F, 0x27, 0x23, 0x21],
};
/// Next track, 6 x 7: a triangle pointing right, then a bar.
pub const ICON_NEXT: PixelIcon = PixelIcon {
    w: 6,
    rows: &[0x21, 0x31, 0x39, 0x3D, 0x39, 0x31, 0x21],
};
/// A heart (Stitch's filled "favorite"), 7 x 6.
pub const ICON_HEART: PixelIcon = PixelIcon {
    w: 7,
    rows: &[0x36, 0x7F, 0x7F, 0x3E, 0x1C, 0x08],
};

/// The sun (daytime in a World Time row), 7 x 7: a 3 x 3 core and four rays a dot clear of
/// it (Stitch's sun).
pub const ICON_SUN: PixelIcon = PixelIcon {
    w: 7,
    rows: &[0x08, 0x00, 0x1C, 0x5D, 0x1C, 0x00, 0x08],
};
/// A crescent moon (night in a World Time row), 7 x 7.
pub const ICON_MOON: PixelIcon = PixelIcon {
    w: 7,
    rows: &[0x1C, 0x30, 0x60, 0x60, 0x60, 0x30, 0x1C],
};
/// A globe (the World Time card with no zones), 7 x 7: rim, meridian and equator.
pub const ICON_GLOBE: PixelIcon = PixelIcon {
    w: 7,
    rows: &[0x1C, 0x2A, 0x49, 0x7F, 0x49, 0x2A, 0x1C],
};
/// A framed picture (the Photo card with no photo), 7 x 7: the frame, a sun dot and a hill.
pub const ICON_IMAGE: PixelIcon = PixelIcon {
    w: 7,
    rows: &[0x7F, 0x41, 0x45, 0x41, 0x49, 0x55, 0x7F],
};
/// A memory chip (System Stats, Stitch's "memory" symbol), 7 x 7: pins above and below a
/// body with its die.
pub const ICON_CHIP: PixelIcon = PixelIcon {
    w: 7,
    rows: &[0x2A, 0x7F, 0x41, 0x5D, 0x41, 0x7F, 0x2A],
};
/// A speaker sounding (the Audio Visualizer's mute button, Stitch's "volume_up"), 8 x 7: the
/// box and cone, a dot clear of two sound waves.
pub const ICON_SPEAKER: PixelIcon = PixelIcon {
    w: 8,
    rows: &[0x12, 0x31, 0xF5, 0xF5, 0xF5, 0x31, 0x12],
};
/// The speaker muted (Stitch's pixel speaker with a cross), 8 x 7: the same box and cone, a
/// dot clear of a 3 x 3 cross.
pub const ICON_SPEAKER_OFF: PixelIcon = PixelIcon {
    w: 8,
    rows: &[0x10, 0x30, 0xF5, 0xF2, 0xF5, 0x30, 0x10],
};

/// A two-tone weather glyph (PixelDotIcon): the `ink` dots (sun, rain, lightning, snow) and
/// the `accent` dots (cloud, fog) on one grid, either layer possibly empty. The Weather card
/// draws ink white and accent matcha lime on a dark card, both in dark ink on a light one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeatherGlyph {
    pub ink: PixelIcon,
    pub accent: PixelIcon,
}

const fn glyph2(w: u8, ink: &'static [u16], accent: &'static [u16]) -> WeatherGlyph {
    WeatherGlyph {
        ink: PixelIcon { w, rows: ink },
        accent: PixelIcon { w, rows: accent },
    }
}

// The hero glyphs: about 10 x 7 dots, as tall as the LED temperature beside them (Stitch's
// 48 x 36 icon). Picture rows top to bottom; '#' ink, 'a' accent.

/// Clear: a disc and eight rays. `....#....` `.#.....#.` `...###...` `#.#####.#` (and back).
const HERO_CLEAR: WeatherGlyph = glyph2(
    9,
    &[0x010, 0x082, 0x038, 0x17D, 0x038, 0x082, 0x010],
    &[0; 7],
);
/// Partly cloudy: Stitch's white sun behind a lime cloud.
/// `#.#.#.....` `.###......` `#####.....` `.###.aaa..` `#.#.aaaaa.` `...aaaaaaa` x2
const HERO_PARTLY: WeatherGlyph = glyph2(
    10,
    &[0x2A0, 0x1C0, 0x3E0, 0x1C0, 0x280, 0, 0],
    &[0, 0, 0, 0x01C, 0x03E, 0x07F, 0x07F],
);
/// Overcast: one cloud with two bumps.
/// `....aaa...` `.aa.aaaaa.` `aaaaaaaaaa` x2 `.aaaaaaaa.`
const HERO_CLOUDY: WeatherGlyph = glyph2(10, &[0; 5], &[0x038, 0x1BE, 0x3FF, 0x3FF, 0x1FE]);
/// The cloud over rain and lightning (four rows), and over snow (three).
const CLOUD4: [u16; 4] = [0x038, 0x1BE, 0x3FF, 0x1FE];
/// Rain: slanting drops. `..#..#..#.` `.#..#..#..`
const HERO_RAIN: WeatherGlyph = glyph2(
    10,
    &[0, 0, 0, 0, 0, 0x092, 0x124],
    &[CLOUD4[0], CLOUD4[1], CLOUD4[2], CLOUD4[3], 0, 0, 0],
);
/// Thunderstorm: a zigzag bolt out of the cloud. `.....##...` `...####...` `...##.....`
const HERO_STORM: WeatherGlyph = glyph2(
    10,
    &[0, 0, 0, 0, 0x018, 0x078, 0x060],
    &[CLOUD4[0], CLOUD4[1], CLOUD4[2], CLOUD4[3], 0, 0, 0],
);
/// Snow: two flakes under a flatter cloud. `..#....#..` `.###..###.` `..#....#..`
const HERO_SNOW: WeatherGlyph = glyph2(
    10,
    &[0, 0, 0, 0, 0x084, 0x1CE, 0x084],
    &[0x038, 0x1BE, 0x1FE, 0, 0, 0, 0],
);
/// Fog: three broken bands. `aaaaaaaa..` `.aaaaaaaaa` `aaaaaa.aaa`
const HERO_FOG: WeatherGlyph = glyph2(10, &[0; 5], &[0x3FC, 0, 0x1FF, 0, 0x3F7]);

// The forecast row's glyphs: about 7 x 5 dots (Stitch's 24 x 18 icon), the same shapes with
// fewer dots.

/// `.#...#.` `..###..` `#.###.#` `..###..` `.#...#.`
const MINI_CLEAR: WeatherGlyph = glyph2(7, &[0x22, 0x1C, 0x5D, 0x1C, 0x22], &[0; 5]);
/// `.#.....` `###.aa.` `.#.aaaa` `..aaaaa`
const MINI_PARTLY: WeatherGlyph = glyph2(7, &[0x20, 0x70, 0x20, 0], &[0, 0x06, 0x0F, 0x1F]);
/// `..aaa..` `.aaaaa.` `aaaaaaa`
const MINI_CLOUDY: WeatherGlyph = glyph2(7, &[0; 3], &[0x1C, 0x3E, 0x7F]);
/// `..aaa..` `aaaaaaa` `.......` `.#.#.#.` `#.#.#..`
const MINI_RAIN: WeatherGlyph = glyph2(7, &[0, 0, 0, 0x2A, 0x54], &[0x1C, 0x7F, 0, 0, 0]);
/// `..aaa..` `aaaaaaa` `....##.` `..####.` `..##...`
const MINI_STORM: WeatherGlyph = glyph2(7, &[0, 0, 0x06, 0x1E, 0x18], &[0x1C, 0x7F, 0, 0, 0]);
/// `..aaa..` `aaaaaaa` `.......` `.#...#.` `###.###` `.#...#.`
const MINI_SNOW: WeatherGlyph = glyph2(7, &[0, 0, 0, 0x22, 0x77, 0x22], &[0x1C, 0x7F, 0, 0, 0, 0]);
/// `aaaaaa.` `.aaaaaa` `aaaa.aa` with gaps between.
const MINI_FOG: WeatherGlyph = glyph2(7, &[0; 5], &[0x7E, 0, 0x3F, 0, 0x7B]);

/// The glyph for `sky`: the hero's beside the temperature, or the forecast row's (`small`).
pub fn weather_glyph(sky: Sky, small: bool) -> WeatherGlyph {
    match (sky, small) {
        (Sky::Clear, false) => HERO_CLEAR,
        (Sky::Partly, false) => HERO_PARTLY,
        (Sky::Cloudy, false) => HERO_CLOUDY,
        (Sky::Rain, false) => HERO_RAIN,
        (Sky::Storm, false) => HERO_STORM,
        (Sky::Snow, false) => HERO_SNOW,
        (Sky::Fog, false) => HERO_FOG,
        (Sky::Clear, true) => MINI_CLEAR,
        (Sky::Partly, true) => MINI_PARTLY,
        (Sky::Cloudy, true) => MINI_CLOUDY,
        (Sky::Rain, true) => MINI_RAIN,
        (Sky::Storm, true) => MINI_STORM,
        (Sky::Snow, true) => MINI_SNOW,
        (Sky::Fog, true) => MINI_FOG,
    }
}

/// The dotted cloud outline (the Weather card offline, loading or off), 6 x 4: Stitch's
/// ten-dot dome. `..##..` `.#..#.` `#....#` `.####.`
pub const ICON_CLOUD_OUTLINE: PixelIcon = PixelIcon {
    w: 6,
    rows: &[0x0C, 0x12, 0x21, 0x1E],
};

/// Lit dots of a bar of `n` dots showing `value` (0..=1), to the nearest whole dot; a value
/// above zero always lights the first dot, so "just started" never reads as empty.
pub fn lit(value: f32, n: usize) -> usize {
    if n == 0 || value.is_nan() || value <= 0.0 {
        return 0;
    }
    ((value.min(1.0) * n as f32).round() as usize).clamp(1, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_are_tabular_and_seven_rows_tall() {
        let p = pitch(48.0);
        for d in '0'..='9' {
            let l = layout(&d.to_string(), 48.0, 0.0).unwrap();
            assert!((l.width - 5.0 * p).abs() < 1e-4, "{d} is five columns");
            assert!((l.height - 7.0 * p).abs() < 1e-4);
            assert!(!l.centres.is_empty(), "{d} has dots");
        }
        // "25:00": four digits, a colon, four gaps.
        let t = layout("25:00", 48.0, 0.0).unwrap();
        assert!((t.width - (4.0 * 5.0 + 1.0 + 4.0) * p).abs() < 1e-3);
    }

    #[test]
    fn dots_stay_inside_the_box_and_do_not_touch() {
        let l = layout("PILOX 12:45 98% -3\u{B0}", 40.0, 2.0).unwrap();
        let p = pitch(40.0);
        assert!(l.radius * 2.0 < p, "a gap between neighbours");
        for &(x, y) in &l.centres {
            assert!(x - l.radius >= 0.0 && x + l.radius <= l.width + 1e-3);
            assert!(y - l.radius >= 0.0 && y + l.radius <= l.height + 1e-3);
        }
    }

    #[test]
    fn letter_spacing_widens_and_lower_case_draws_as_capitals() {
        let a = layout("DEC", 20.0, 0.0).unwrap();
        let b = layout("DEC", 20.0, 3.0).unwrap();
        assert!((b.width - a.width - 6.0).abs() < 1e-3, "two gaps of 3 DIP");
        assert_eq!(layout("dec", 20.0, 0.0), layout("DEC", 20.0, 0.0));
    }

    #[test]
    fn an_unknown_character_falls_back() {
        assert_eq!(layout("12\u{2022}", 20.0, 0.0), None);
        assert_eq!(layout("\u{0915}", 20.0, 0.0), None);
        let empty = layout("", 20.0, 0.0).unwrap();
        assert_eq!((empty.centres.len(), empty.width), (0, 0.0));
    }

    #[test]
    fn glyph_masks_fit_their_width() {
        for c in (' '..='~').chain(['\u{B0}']) {
            if let Some((w, rows)) = glyph(c) {
                assert!(
                    rows.iter().all(|r| u32::from(*r) < 1 << w),
                    "{c:?} fits {w}"
                );
            }
        }
        for icon in [
            ICON_CHECK, ICON_CROSS, ICON_NOTE, ICON_SUN, ICON_MOON, ICON_GLOBE, ICON_IMAGE,
            ICON_PLAY, ICON_PAUSE, ICON_PREV, ICON_NEXT, ICON_HEART,
        ] {
            assert!(icon.rows.iter().all(|r| u32::from(*r) < 1 << icon.w));
        }
        // Previous and next are mirror images.
        for (p, n) in ICON_PREV.rows.iter().zip(ICON_NEXT.rows) {
            let w = ICON_PREV.w;
            let mirrored = (0..w).fold(0u16, |m, b| m | ((p >> b & 1) << (w - 1 - b)));
            assert_eq!(mirrored, *n);
        }
    }

    #[test]
    fn icons_lay_out_on_their_grid() {
        let (dots, size) = ICON_CHECK.dots(2.0);
        assert_eq!(size, (14.0, 14.0));
        assert_eq!(dots.len(), 7);
        assert!(dots
            .iter()
            .all(|&(x, y)| x > 0.0 && x < 14.0 && y > 0.0 && y < 14.0));
    }

    /// A glyph drawn as text rows ('#' ink, 'a' accent) as its two masks.
    fn picture(rows: &[&str]) -> (u8, Vec<u16>, Vec<u16>) {
        let mask = |r: &str, c: char| r.chars().fold(0u16, |m, ch| (m << 1) | u16::from(ch == c));
        (
            rows[0].len() as u8,
            rows.iter().map(|r| mask(r, '#')).collect(),
            rows.iter().map(|r| mask(r, 'a')).collect(),
        )
    }

    #[test]
    fn weather_glyphs_are_the_pictures() {
        use Sky::*;
        let cloud4 = ["....aaa...", ".aa.aaaaa.", "aaaaaaaaaa", ".aaaaaaaa."];
        let with = |top: &[&'static str], bottom: &[&'static str]| -> Vec<&'static str> {
            top.iter().chain(bottom).copied().collect()
        };
        let cases: Vec<(Sky, bool, Vec<&str>)> = vec![
            (
                Clear,
                false,
                vec![
                    "....#....",
                    ".#.....#.",
                    "...###...",
                    "#.#####.#",
                    "...###...",
                    ".#.....#.",
                    "....#....",
                ],
            ),
            (
                Partly,
                false,
                vec![
                    "#.#.#.....",
                    ".###......",
                    "#####.....",
                    ".###.aaa..",
                    "#.#.aaaaa.",
                    "...aaaaaaa",
                    "...aaaaaaa",
                ],
            ),
            (
                Cloudy,
                false,
                vec![
                    "....aaa...",
                    ".aa.aaaaa.",
                    "aaaaaaaaaa",
                    "aaaaaaaaaa",
                    ".aaaaaaaa.",
                ],
            ),
            (
                Rain,
                false,
                with(&cloud4, &["..........", "..#..#..#.", ".#..#..#.."]),
            ),
            (
                Storm,
                false,
                with(&cloud4, &[".....##...", "...####...", "...##....."]),
            ),
            (
                Snow,
                false,
                vec![
                    "....aaa...",
                    ".aa.aaaaa.",
                    ".aaaaaaaa.",
                    "..........",
                    "..#....#..",
                    ".###..###.",
                    "..#....#..",
                ],
            ),
            (
                Fog,
                false,
                vec![
                    "aaaaaaaa..",
                    "..........",
                    ".aaaaaaaaa",
                    "..........",
                    "aaaaaa.aaa",
                ],
            ),
            (
                Clear,
                true,
                vec![".#...#.", "..###..", "#.###.#", "..###..", ".#...#."],
            ),
            (
                Partly,
                true,
                vec![".#.....", "###.aa.", ".#.aaaa", "..aaaaa"],
            ),
            (Cloudy, true, vec!["..aaa..", ".aaaaa.", "aaaaaaa"]),
            (
                Rain,
                true,
                vec!["..aaa..", "aaaaaaa", ".......", ".#.#.#.", "#.#.#.."],
            ),
            (
                Storm,
                true,
                vec!["..aaa..", "aaaaaaa", "....##.", "..####.", "..##..."],
            ),
            (
                Snow,
                true,
                vec![
                    "..aaa..", "aaaaaaa", ".......", ".#...#.", "###.###", ".#...#.",
                ],
            ),
            (
                Fog,
                true,
                vec!["aaaaaa.", ".......", ".aaaaaa", ".......", "aaaa.aa"],
            ),
        ];
        for (sky, small, rows) in cases {
            let g = weather_glyph(sky, small);
            let (w, ink, accent) = picture(&rows);
            assert_eq!((g.ink.w, g.accent.w), (w, w), "{sky:?} small={small}");
            assert_eq!(g.ink.rows, &ink[..], "{sky:?} small={small} ink");
            assert_eq!(g.accent.rows, &accent[..], "{sky:?} small={small} accent");
            let (ink_dots, size) = g.ink.dots(1.0);
            let (accent_dots, _) = g.accent.dots(1.0);
            assert!(!ink_dots.is_empty() || !accent_dots.is_empty());
            // The hero is as tall as a LED line (7 rows) or less; the forecast's is smaller.
            assert!(size.1 <= if small { 6.0 } else { 7.0 } && size.0 <= 10.0);
        }
        let (w, outline, _) = picture(&["..##..", ".#..#.", "#....#", ".####."]);
        assert_eq!(
            (ICON_CLOUD_OUTLINE.w, ICON_CLOUD_OUTLINE.rows),
            (w, &outline[..])
        );
        let chip = [
            ".#.#.#.", "#######", "#.....#", "#.###.#", "#.....#", "#######", ".#.#.#.",
        ];
        let (w, rows, _) = picture(&chip);
        assert_eq!((ICON_CHIP.w, ICON_CHIP.rows), (w, &rows[..]));
    }

    #[test]
    fn bars_light_whole_dots() {
        assert_eq!(lit(0.0, 12), 0);
        assert_eq!(lit(-1.0, 12), 0);
        assert_eq!(lit(f32::NAN, 12), 0);
        assert_eq!(lit(0.01, 12), 1, "started is never empty");
        assert_eq!(lit(0.5, 12), 6);
        assert_eq!(lit(1.0, 12), 12);
        assert_eq!(lit(3.0, 12), 12);
        assert_eq!(lit(0.5, 0), 0);
    }
}
