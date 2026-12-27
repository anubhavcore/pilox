//! Theme table (ARCHITECTURE §8, UI_SPEC §2–3). A theme is plain data; switching one animates
//! colours on existing brushes and cross-fades the backdrop layers, it never rebuilds the tree.

/// Straight (non-premultiplied) sRGB colour, alpha 0..=255.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn hex(rgb: u32, alpha: f32) -> Self {
        Self {
            r: (rgb >> 16) as u8,
            g: (rgb >> 8) as u8,
            b: rgb as u8,
            a: (alpha * 255.0 + 0.5) as u8,
        }
    }

    pub const fn with_alpha(self, alpha: f32) -> Self {
        Self {
            a: (alpha * 255.0 + 0.5) as u8,
            ..self
        }
    }
}

/// How the body material is produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recipe {
    /// Host backdrop -> blur -> saturation -> tint (source-over), plus the edge rim if `rim`.
    LiquidGlass,
    /// Host backdrop -> blur 30 -> saturation 1.25 -> luminosity tint + 2 % noise.
    Acrylic,
    /// Opaque body, no backdrop.
    Solid,
}

impl Recipe {
    pub fn uses_backdrop(self) -> bool {
        !matches!(self, Recipe::Solid)
    }
}

pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub recipe: Recipe,
    /// Body layer over the material (alpha 0 = none). Opaque for solid themes.
    pub body: Rgba,
    /// Tint inside the backdrop effect graph.
    pub tint: Rgba,
    pub blur: f32,
    pub saturation: f32,
    /// Top wash: white alpha at the top edge, fading to 0 at `highlight_end`. At most 8 % on
    /// dark themes; the Liquid Glass recipe carries 14 % over the top 40 % (Step 7e).
    pub highlight: f32,
    /// Where the sheen has faded to 0, as a fraction of the body height.
    pub highlight_end: f32,
    /// The 1 DIP outline around the whole silhouette, one gentle vertical gradient (Step
    /// 7e-fix): `stroke` along the top, `stroke_side` at mid-height, `stroke_bottom` along the
    /// bottom. Solid themes keep all three equal; alpha 0 = no stroke.
    pub stroke: Rgba,
    pub stroke_side: Rgba,
    pub stroke_bottom: Rgba,
    pub text: Rgba,
    pub text_secondary: Rgba,
    pub accent: Rgba,
    /// Tile fill (UI_SPEC §3).
    pub tile: Rgba,
    /// 1 DIP outline of every tile (layered glass); alpha 0 = none.
    pub tile_edge: Rgba,
    /// Soft shadow under text and icons, so white text holds over a bright backdrop seen
    /// through the light glass; alpha 0 = none.
    pub text_shadow: Rgba,
    pub shadow_alpha: f32,
    /// Chromatic edge rim (glass themes only).
    pub rim: bool,
    /// Falling petals inside the body (Sakura).
    pub petals: bool,
    /// Body used when transparency is unavailable: solid tint at >= 92 % (ARCHITECTURE §8.1).
    /// Always a dark body, also on the light glass themes, because the text is white.
    pub fallback: Rgba,
}

impl Theme {
    /// The accent is a light fill: a highlight over it has to darken. Pure.
    pub fn accent_is_light(&self) -> bool {
        let a = self.accent;
        u32::from(a.r) * 3 + u32::from(a.g) * 6 + u32::from(a.b) > 1500
    }

    /// Fill of a neutral button: a step brighter than the tile it may sit on. Pure.
    pub fn button(&self) -> Rgba {
        let a = f32::from(self.tile.a) / 255.0;
        self.tile.with_alpha((a * 1.5 + 0.02).min(0.4))
    }
}

const WHITE: u32 = 0xFFFFFF;
const NEAR_BLACK: u32 = 0x0B0B0D;
/// Smoked charcoal of the Liquid Glass tint.
const SMOKE: u32 = 0x1C1E22;
/// Backdrop brightness gain in the Liquid Glass graph (a colour matrix after saturation):
/// +4 %, so the glass reads lit rather than grey. White and black stay where they are.
pub const GLASS_BRIGHTNESS: f32 = 1.04;
/// The outline's white alphas, top / sides / bottom: Liquid Glass and its tinted variants.
const GLASS_RIM: [f32; 3] = [0.26, 0.20, 0.14];
/// The same for the smoked and frosted materials.
pub const FROST_RIM: [f32; 3] = [0.24, 0.20, 0.14];

/// The light glass material Clear and the tinted variants share. A light blur and a thin
/// light tint keep the desktop almost sharp behind the pill;
/// white text holds over a white backdrop through its soft dark shadow (see the contrast test).
const fn glass(id: &'static str, name: &'static str, tint: u32, alpha: f32) -> Theme {
    Theme {
        id,
        name,
        recipe: Recipe::LiquidGlass,
        body: Rgba::hex(tint, 0.0),
        tint: Rgba::hex(tint, alpha),
        blur: 6.0,
        saturation: 1.35,
        highlight: 0.14,
        highlight_end: 0.40,
        stroke: Rgba::hex(WHITE, GLASS_RIM[0]),
        stroke_side: Rgba::hex(WHITE, GLASS_RIM[1]),
        stroke_bottom: Rgba::hex(WHITE, GLASS_RIM[2]),
        text: Rgba::hex(WHITE, 1.0),
        text_secondary: Rgba::hex(WHITE, 0.72),
        accent: Rgba::hex(WHITE, 1.0),
        // Tiles are lighter glass on the glass, without outlines, the same in every view.
        tile: Rgba::hex(WHITE, 0.13),
        tile_edge: Rgba::hex(WHITE, 0.0),
        text_shadow: Rgba::hex(0x000000, 0.55),
        shadow_alpha: 0.35,
        rim: true,
        petals: false,
        fallback: Rgba::hex(NEAR_BLACK, 0.94),
    }
}

/// A tinted glass variant: its own hue as the tint, with a matching accent and tile edge (the
/// outline stays the white glass one); the fallback is a dark shade of the hue.
const fn tinted(
    id: &'static str,
    name: &'static str,
    tint: u32,
    accent: u32,
    edge: u32,
    dark: u32,
) -> Theme {
    Theme {
        tile_edge: Rgba::hex(edge, 0.0),
        accent: Rgba::hex(accent, 1.0),
        fallback: Rgba::hex(dark, 0.94),
        ..glass(id, name, tint, 0.20)
    }
}

/// The pre-polish dark material (heavy blur, strong colour) for the themes that keep their look.
const fn dark_glass(id: &'static str, name: &'static str, tint: u32, alpha: f32) -> Theme {
    Theme {
        blur: 28.0,
        saturation: 1.7,
        highlight: 0.08,
        highlight_end: 0.35,
        stroke: Rgba::hex(WHITE, FROST_RIM[0]),
        stroke_side: Rgba::hex(WHITE, FROST_RIM[1]),
        stroke_bottom: Rgba::hex(WHITE, FROST_RIM[2]),
        text: Rgba::hex(WHITE, 0.95),
        text_secondary: Rgba::hex(WHITE, 0.66),
        tile: Rgba::hex(WHITE, 0.07),
        tile_edge: Rgba::hex(WHITE, 0.0),
        text_shadow: Rgba::hex(0x000000, 0.0),
        fallback: Rgba::hex(tint, 0.94),
        ..glass(id, name, tint, alpha)
    }
}

/// Opaque themes: no backdrop, no rim, no sheen, uniform outline.
const fn solid(id: &'static str, name: &'static str, body: u32, stroke: Rgba, text: u32) -> Theme {
    Theme {
        recipe: Recipe::Solid,
        body: Rgba::hex(body, 1.0),
        tint: Rgba::hex(body, 0.0),
        blur: 0.0,
        saturation: 1.0,
        highlight: 0.0,
        stroke,
        stroke_side: stroke,
        stroke_bottom: stroke,
        text: Rgba::hex(text, 1.0),
        text_secondary: Rgba::hex(text, 0.62),
        tile: Rgba::hex(WHITE, 0.07),
        rim: false,
        fallback: Rgba::hex(body, 1.0),
        ..dark_glass(id, name, body, 0.0)
    }
}

pub const THEMES: [Theme; 10] = [
    // Smoked glass: a charcoal tint dark enough that white text stays sharp over a white
    // wallpaper, a medium blur that lets wallpaper colour glow through, the crisp white rim
    // on top. The sheen is softer than on light glass (a 20 % white wash greys the smoke) and
    // the text shadow lighter (the tint already carries most of the contrast).
    Theme {
        blur: 20.0,
        saturation: 1.6,
        text_shadow: Rgba::hex(0x000000, 0.40),
        ..glass("liquid-glass", "Liquid Glass", SMOKE, 0.32)
    },
    // Thinner than Liquid Glass: almost no blur, a trace of white and no rim bands.
    Theme {
        blur: 3.0,
        saturation: 1.1,
        rim: false,
        ..glass("clear", "Clear", WHITE, 0.06)
    },
    Theme {
        highlight: 0.04,
        text: Rgba::hex(WHITE, 0.92),
        text_secondary: Rgba::hex(WHITE, 0.58),
        tile: Rgba::hex(WHITE, 0.06),
        rim: false,
        ..dark_glass("dark", "Dark", 0x141416, 0.80)
    },
    solid("black", "Black", 0x000000, Rgba::hex(WHITE, 0.0), WHITE),
    solid(
        "graphite",
        "Graphite",
        0x2C2C2E,
        Rgba::hex(WHITE, 0.08),
        0xF2F2F7,
    ),
    Theme {
        recipe: Recipe::Acrylic,
        blur: 30.0,
        saturation: 1.25,
        highlight: 0.04,
        text: Rgba::hex(WHITE, 0.94),
        text_secondary: Rgba::hex(WHITE, 0.64),
        tile: Rgba::hex(WHITE, 0.06),
        rim: false,
        ..dark_glass("acrylic", "Acrylic", NEAR_BLACK, 0.60)
    },
    tinted("tide", "Tide", 0x7CC8FF, 0x7CC8FF, 0xBFE4FF, 0x0A2540),
    tinted("dusk", "Dusk", 0xB79CFF, 0xC3A6FF, 0xE2D4FF, 0x22123F),
    tinted("ember", "Ember", 0xFF9A7A, 0xFFB38A, 0xFFD9C2, 0x3A1418),
    Theme {
        petals: true,
        ..tinted("sakura", "Sakura", 0xFFB7C5, 0xFF8FB1, 0xFFD6E0, 0x3A1424)
    },
];

/// Ids of themes removed in Phase 9.2a, mapped to the nearest current theme, so a saved
/// choice survives the update.
const LEGACY_IDS: [(&str, &str); 6] = [
    ("mica", "dark"),
    ("matte-black", "black"),
    ("candy-glass", "dusk"),
    ("lavender", "dusk"),
    ("rose", "ember"),
    ("peach", "ember"),
];

/// Theme names in table order, for the tray menu.
pub const THEME_NAMES: [&str; THEMES.len()] = {
    let mut names = [""; THEMES.len()];
    let mut i = 0;
    while i < THEMES.len() {
        names[i] = THEMES[i].name;
        i += 1;
    }
    names
};

pub const DEFAULT_THEME: usize = 0;

/// Index of the theme with `id` (or the theme that replaced a legacy id), if any.
pub fn index_of(id: &str) -> Option<usize> {
    let id = LEGACY_IDS
        .iter()
        .find(|(old, _)| *old == id)
        .map_or(id, |(_, new)| new);
    THEMES.iter().position(|t| t.id == id)
}

/// Themes whose backdrop graphs are identical (same recipe, blur and saturation; the tint is a
/// brush parameter) share one compiled material: the index of the first such theme.
pub fn material_slot(index: usize) -> usize {
    let t = &THEMES[index];
    THEMES
        .iter()
        .position(|o| o.recipe == t.recipe && o.blur == t.blur && o.saturation == t.saturation)
        .unwrap_or(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Rgba {
        /// WCAG relative luminance.
        fn luminance(self) -> f32 {
            let lin = |c: u8| {
                let c = f32::from(c) / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
        }

        /// `self` composited over the opaque colour `bg`.
        fn over(self, bg: Rgba) -> Rgba {
            let a = f32::from(self.a) / 255.0;
            let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a) + 0.5) as u8;
            Rgba {
                r: mix(self.r, bg.r),
                g: mix(self.g, bg.g),
                b: mix(self.b, bg.b),
                a: 255,
            }
        }
    }

    /// WCAG contrast ratio between two opaque colours.
    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let (la, lb) = (a.luminance(), b.luminance());
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// (primary, secondary) contrast of a theme's text over its material on an opaque
    /// backdrop. The backdrop goes through the material as the compositor stacks it: tint at
    /// its alpha, then the body. Blur and saturation leave pure white and black unchanged.
    /// Acrylic's luminosity blend is treated as a plain alpha composite of the tint, which is
    /// what it amounts to over a grey backdrop (white and black have no hue to keep).
    ///
    /// With a text shadow, the glyph sits on its own shadow (offset 1 DIP, blur 3 DIP, so the
    /// stroke interior is covered at full strength): the background the eye compares against is
    /// the shadow composited over the material.
    fn ratios(t: &Theme, backdrop: u32) -> (f32, f32) {
        let mut bg = Rgba::hex(backdrop, 1.0);
        if t.recipe.uses_backdrop() {
            bg = t.tint.over(bg);
        }
        bg = t.body.over(bg);
        if t.text_shadow.a > 0 {
            bg = t.text_shadow.over(bg);
        }
        (
            contrast(t.text.over(bg), bg),
            contrast(t.text_secondary.over(bg), bg),
        )
    }

    #[test]
    fn text_contrast_holds_on_every_theme_over_white_and_black() {
        for t in &THEMES {
            for backdrop in [WHITE, 0x000000] {
                let (p, s) = ratios(t, backdrop);
                println!(
                    "{} over {backdrop:06X}: primary {p:.2}, secondary {s:.2}",
                    t.id
                );
                assert!(p >= 4.5, "{} over {backdrop:06X}: primary {p}", t.id);
                assert!(s >= 3.0, "{} over {backdrop:06X}: secondary {s}", t.id);
            }
        }
    }

    #[test]
    fn table_is_the_9_2a_polish_set() {
        let ids: Vec<&str> = THEMES.iter().map(|t| t.id).collect();
        assert_eq!(
            ids,
            [
                "liquid-glass",
                "clear",
                "dark",
                "black",
                "graphite",
                "acrylic",
                "tide",
                "dusk",
                "ember",
                "sakura"
            ]
        );
        assert_eq!(THEMES[DEFAULT_THEME].id, "liquid-glass");
        assert_eq!(THEME_NAMES[0], "Liquid Glass");
    }

    #[test]
    fn ids_are_unique_and_round_trip() {
        for (i, t) in THEMES.iter().enumerate() {
            assert_eq!(index_of(t.id), Some(i));
            assert!(!t.id.is_empty() && t.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
        }
        assert_eq!(index_of("nope"), None);
    }

    #[test]
    fn legacy_ids_map_to_the_nearest_theme() {
        let expect = [
            ("mica", "dark"),
            ("matte-black", "black"),
            ("candy-glass", "dusk"),
            ("lavender", "dusk"),
            ("rose", "ember"),
            ("peach", "ember"),
            ("sakura", "sakura"),
            ("liquid-glass", "liquid-glass"),
            ("acrylic", "acrylic"),
            ("graphite", "graphite"),
        ];
        for (old, new) in expect {
            assert_eq!(index_of(old).map(|i| THEMES[i].id), Some(new), "{old}");
        }
        for (old, _) in LEGACY_IDS {
            assert!(
                THEMES.iter().all(|t| t.id != old),
                "{old} is live and legacy"
            );
        }
    }

    #[test]
    fn every_theme_defines_every_colour() {
        for t in &THEMES {
            assert!(t.text.a > 0, "{} text", t.id);
            assert!(t.text_secondary.a > 0, "{} secondary", t.id);
            assert!(t.accent.a > 0, "{} accent", t.id);
            assert!(t.tile.a > 0, "{} tile", t.id);
            assert!(t.fallback.a >= 234, "{} fallback must be >= 92 %", t.id);
            assert!(t.shadow_alpha > 0.0 && t.shadow_alpha <= 1.0);
            assert!(t.highlight >= 0.0 && t.highlight <= 1.0);
            assert!(t.highlight_end > 0.0 && t.highlight_end <= 1.0);
            // The fallback body carries white text, so it is dark on every theme.
            assert!(
                t.fallback.r <= 0x40 && t.fallback.g <= 0x40 && t.fallback.b <= 0x40,
                "{} fallback must be dark",
                t.id
            );
            assert_eq!(t.petals, t.id == "sakura", "{} petals", t.id);
            match t.recipe {
                Recipe::Solid => {
                    assert_eq!(t.body.a, 255, "{} solid body must be opaque", t.id);
                    assert!(!t.rim && t.highlight == 0.0);
                    assert_eq!(t.stroke, t.stroke_bottom, "{} solid rim is uniform", t.id);
                    assert_eq!(t.stroke, t.stroke_side, "{} solid rim is uniform", t.id);
                }
                _ => {
                    assert!(t.blur > 0.0, "{} glass needs a blur", t.id);
                    assert!(t.tint.a > 0, "{} glass needs a tint", t.id);
                    assert!(t.saturation > 0.0);
                    assert!(t.body.a <= 0x20, "{} glass body must stay light", t.id);
                    // A continuous white outline, gently brighter at the top, never gone at the
                    // bottom: the ramp is one of the two recipes.
                    assert_eq!((t.stroke.r, t.stroke.g, t.stroke.b), (0xFF, 0xFF, 0xFF));
                    let ramp = [t.stroke, t.stroke_side, t.stroke_bottom].map(|c| c.a);
                    let expect = |r: [f32; 3]| r.map(|a| Rgba::hex(WHITE, a).a);
                    assert!(
                        ramp == expect(GLASS_RIM) || ramp == expect(FROST_RIM),
                        "{} rim {ramp:?}",
                        t.id
                    );
                    assert!(
                        ramp.windows(2).all(|w| w[0] > w[1]),
                        "{} rim {ramp:?}",
                        t.id
                    );
                }
            }
        }
    }

    #[test]
    fn liquid_glass_is_smoked_dark_glass() {
        let lg = &THEMES[0];
        assert_eq!(lg.body.a, 0);
        assert_eq!((lg.tint.r, lg.tint.g, lg.tint.b), (0x1C, 0x1E, 0x22));
        assert_eq!(lg.tint.a, Rgba::hex(0, 0.32).a);
        assert_eq!(
            (lg.blur, lg.saturation, lg.highlight, lg.highlight_end),
            (20.0, 1.6, 0.14, 0.40)
        );
        // White text sits on smoke over a white wallpaper even before its shadow: the tint
        // alone keeps it readable, the shadow sharpens it to the 4.5:1 the contrast test asks.
        let smoked = lg.tint.over(Rgba::hex(WHITE, 1.0));
        assert!(contrast(lg.text.over(smoked), smoked) >= 2.0);
        // A clean white outline all the way round: 26 % at the top, 20 % on the sides, 14 %
        // at the bottom, no catchlight and no inner ring.
        assert_eq!(lg.stroke, Rgba::hex(WHITE, 0.26));
        assert_eq!(lg.stroke_side, Rgba::hex(WHITE, 0.20));
        assert_eq!(lg.stroke_bottom, Rgba::hex(WHITE, 0.14));
        for id in ["dark", "acrylic"] {
            let t = &THEMES[index_of(id).unwrap()];
            assert_eq!(
                [t.stroke, t.stroke_side, t.stroke_bottom],
                FROST_RIM.map(|a| Rgba::hex(WHITE, a)),
                "{id}"
            );
        }
        for id in ["tide", "dusk", "ember", "sakura"] {
            assert_eq!(THEMES[index_of(id).unwrap()].stroke, lg.stroke, "{id}");
        }
        assert!(lg.rim);
        assert_eq!(lg.tile, Rgba::hex(WHITE, 0.13));
        assert_eq!(lg.tile_edge.a, 0, "tiles have no outline");
        assert_eq!(lg.text_shadow, Rgba::hex(0, 0.40));
        assert_eq!(THEMES[index_of("black").unwrap()].stroke.a, 0);
        assert_eq!(THEMES[index_of("black").unwrap()].body, Rgba::hex(0, 1.0));
    }

    #[test]
    fn clear_is_thinner_than_liquid_glass() {
        let (lg, cl) = (&THEMES[0], &THEMES[index_of("clear").unwrap()]);
        assert!(cl.blur < lg.blur && cl.saturation < lg.saturation && cl.tint.a < lg.tint.a);
        assert!(!cl.rim);
        // Clear stays the ultra-light option: a trace of white, unchanged by the smoke.
        assert_eq!(cl.tint, Rgba::hex(WHITE, 0.06));
        assert_eq!((cl.blur, cl.text_shadow), (3.0, Rgba::hex(0, 0.55)));
    }

    #[test]
    fn tinted_glass_carries_its_hue() {
        for id in ["tide", "dusk", "ember", "sakura"] {
            let t = &THEMES[index_of(id).unwrap()];
            assert_eq!(t.tint.a, Rgba::hex(0, 0.20).a, "{id}");
            assert_ne!(t.tint, THEMES[0].tint, "{id}");
            // The light glass look of 9.2a-polish, not the smoked Liquid Glass.
            assert_eq!((t.blur, t.saturation), (6.0, 1.35), "{id}");
            assert_eq!((t.highlight, t.highlight_end), (0.14, 0.40), "{id}");
            // The glass outline (white, 26 / 20 / 14 %); the hue stays on the tile edge.
            assert_eq!(t.stroke, Rgba::hex(WHITE, 0.26), "{id}");
            assert_eq!(t.stroke_bottom, Rgba::hex(WHITE, 0.14), "{id}");
            assert_ne!(t.tile_edge.r & t.tile_edge.g & t.tile_edge.b, 0xFF, "{id}");
            assert_eq!(t.text_shadow, Rgba::hex(0, 0.55), "{id}");
        }
    }

    #[test]
    fn dark_themes_keep_their_look() {
        for id in ["dark", "black", "graphite", "acrylic"] {
            let t = &THEMES[index_of(id).unwrap()];
            assert_eq!(t.text_shadow.a, 0, "{id}");
            assert_eq!(t.tile_edge.a, 0, "{id}");
            assert_eq!(t.highlight_end, 0.35, "{id}");
        }
        let dark = &THEMES[index_of("dark").unwrap()];
        assert_eq!((dark.blur, dark.saturation), (28.0, 1.7));
        assert_eq!(dark.tint, Rgba::hex(0x141416, 0.80));
        assert_eq!(dark.fallback, Rgba::hex(0x141416, 0.94));
    }

    #[test]
    fn glass_themes_share_materials() {
        let slots: Vec<usize> = (0..THEMES.len()).map(material_slot).collect();
        // The tinted variants share one graph (Tide's); Liquid Glass, Clear, Dark and Acrylic
        // have their own; solid themes need none (their slot is never built).
        let tide = index_of("tide").unwrap();
        for id in ["tide", "dusk", "ember", "sakura"] {
            assert_eq!(slots[index_of(id).unwrap()], tide, "{id}");
        }
        assert_eq!(slots[0], 0);
        assert_eq!(slots[1], 1);
        assert_eq!(slots[2], 2);
        assert_eq!(slots[5], 5);
        let mut glass: Vec<usize> = (0..THEMES.len())
            .filter(|&i| THEMES[i].recipe.uses_backdrop())
            .map(material_slot)
            .collect();
        glass.sort_unstable();
        glass.dedup();
        assert_eq!(glass, [0, 1, 2, 5, tide]);
    }

    #[test]
    fn dark_theme_highlights_stay_restrained() {
        for t in THEMES.iter().filter(|t| t.text_shadow.a == 0) {
            assert!(t.highlight <= 0.08 + 1e-6, "{}: {}", t.id, t.highlight);
        }
    }

    #[test]
    fn rgba_helpers() {
        let c = Rgba::hex(0x123456, 0.5);
        assert_eq!((c.r, c.g, c.b, c.a), (0x12, 0x34, 0x56, 128));
        assert!((contrast(Rgba::hex(0, 1.0), Rgba::hex(WHITE, 1.0)) - 21.0).abs() < 0.01);
        assert_eq!(
            Rgba::hex(WHITE, 0.0).over(Rgba::hex(0x102030, 1.0)),
            Rgba::hex(0x102030, 1.0)
        );
    }
}
