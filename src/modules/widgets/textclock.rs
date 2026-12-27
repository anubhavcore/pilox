//! Text clock desktop widget: model, text formatting, placement (ARCHITECTURE §9.11).
//! Pure: no clock, no OS, no drawing. The renderer asks this module what to show and where.
//!
//! A clock is up to four lines. Each line has its own template, font, size, weight, letter
//! spacing, colour and case, so one model covers the wide-spaced "SATURDAY / 28 MARCH, 2020. /
//! - 10:23 PM -" look as well as plain digital clocks.
//!
//! Template tokens: {weekday} {wkd} {month} {mon} {d} {dd} {m} {mm} {yyyy} {yy}
//!                  {h} {hh} (12-hour) {H} {HH} (24-hour) {min} {ss} {ampm}
//! Anything else, including an unknown token, is shown as written.

use std::fmt::Write;

use serde::{Deserialize, Serialize};

/// Lines per clock. Each line is one glyph geometry in the renderer.
pub const MAX_LINES: usize = 4;
/// Clocks on the desktop at once (settings.json `clocks`): capped.
pub const MAX_CLOCKS: usize = 4;
/// Templates and font names come from settings.json (user-editable): capped.
const MAX_TEMPLATE_CHARS: usize = 64;
const MAX_FONT_CHARS: usize = 64;
/// Formatted line length; bounds the glyph geometry built for it.
const MAX_OUTPUT_CHARS: usize = 96;
/// A dragged widget snaps to a work-area edge or the centre line within this distance.
pub const SNAP_DIP: f32 = 8.0;
pub const DEFAULT_FONT: &str = "Segoe UI Variable Display";
/// The cell scale's range: the Settings Size slider's ends (50 % .. 200 %), also the clamp
/// for the wheel and for settings.json.
pub const SCALE_MIN: f32 = 0.5;
pub const SCALE_MAX: f32 = 2.0;
/// The stencil weekday's letter gap, DIP at scale 1 (Settings › Letter spacing). Below 2 the
/// letters read as touching; past 72 WEDNESDAY no longer fits a 1080p work area at 100 %.
pub const LETTER_GAP_MIN: f32 = 2.0;
pub const LETTER_GAP_MAX: f32 = 72.0;
/// Line spacing range (Settings › Line spacing): a factor on the gaps between lines.
pub const LINE_SPACING_MIN: f32 = 0.5;
pub const LINE_SPACING_MAX: f32 = 1.5;
/// Plate opacity range: at 0 the plate fades out completely while the Style is kept.
pub const PLATE_OPACITY_MIN: f32 = 0.0;
pub const PLATE_OPACITY_MAX: f32 = 1.0;
/// The old dark backdrop's alpha (110 / 255), so a migrated backdrop looks as before.
pub const DEFAULT_PLATE_OPACITY: f32 = 0.45;

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Local wall-clock time; field meanings match Win32 `SYSTEMTIME` (weekday 0 = Sunday).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millis: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Case {
    AsIs,
    Upper,
    Lower,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    Left,
    Centre,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// In settings.json: "accent" or a hex colour ("#RRGGBB", "#RRGGBBAA", "#RGB").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Paint {
    Fixed(Rgba),
    /// Follows the active theme's accent colour.
    Accent,
}

impl From<String> for Paint {
    /// Lenient: an unreadable colour is white, so one typo never discards the whole file.
    fn from(s: String) -> Paint {
        if s.trim().eq_ignore_ascii_case("accent") {
            Paint::Accent
        } else {
            Paint::Fixed(Rgba::parse(&s).unwrap_or(WHITE))
        }
    }
}

impl From<Paint> for String {
    fn from(p: Paint) -> String {
        match p {
            Paint::Accent => "accent".to_string(),
            Paint::Fixed(c) => c.hex(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub template: String,
    /// Any installed font family; the renderer falls back to `DEFAULT_FONT` if it is missing.
    pub font: String,
    pub size: f32,
    pub weight: u16,
    /// Extra space after each glyph, as a fraction of `size` (0.5 = half an em).
    pub spacing_em: f32,
    #[serde(rename = "colour")]
    pub paint: Paint,
    pub opacity: f32,
    pub case: Case,
    /// Fixed top of the line inside the block, DIP before scale. None: stacked under the
    /// previous line with the clock's gap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<f32>,
}

/// Widget centre as a fraction of the monitor work area, so the placement survives a
/// resolution or DPI change.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Anchor {
    #[serde(rename = "x")]
    pub fx: f32,
    #[serde(rename = "y")]
    pub fy: f32,
}

impl Default for Anchor {
    fn default() -> Self {
        Anchor { fx: 0.5, fy: 0.28 }
    }
}

/// What is drawn behind a cell's text: a matte surface of the Bento design system
/// (render/matte.rs), or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Plate {
    /// Matte Obsidian with its inner border. Files from the Liquid Glass days say "frosted".
    #[serde(alias = "frosted")]
    Dark,
    /// Crisp Pure White (dark ink).
    White,
    /// Soft Blush Pink (dark ink).
    Blush,
    /// Liquid glass that bends the wallpaper; without the real glass no plate at all: the text
    /// and its shadow straight on the wallpaper.
    #[default]
    Clear,
}

/// How long glass takes to go when a widget gets another style, ms.
pub const GLASS_OUT_MS: u32 = 320;

/// The order the Settings segmented control shows.
pub const PLATES: [Plate; 4] = [Plate::Dark, Plate::White, Plate::Blush, Plate::Clear];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextClock {
    /// Shown on the desktop. Switching a clock off keeps its look for the next time.
    pub enabled: bool,
    pub lines: Vec<Line>,
    /// Vertical gap between lines, DIP.
    pub gap: f32,
    /// Multiplies the gaps between lines (Settings › Line spacing),
    /// `LINE_SPACING_MIN..=LINE_SPACING_MAX`. Older files have no key: the preset's 1.0.
    pub line_spacing: f32,
    pub align: Align,
    pub anchor: Anchor,
    /// Multiplies every size, spacing and gap.
    pub scale: f32,
    pub shadow: bool,
    pub plate: Plate,
    /// Opacity of the plate, `PLATE_OPACITY_MIN..=PLATE_OPACITY_MAX`.
    pub plate_opacity: f32,
    /// Position locked: no drag and no wheel resize, and the cell never takes the pointer.
    pub locked: bool,
}

impl Default for TextClock {
    fn default() -> Self {
        preset(Preset::Mond)
    }
}

impl Default for Line {
    fn default() -> Self {
        line("{HH}:{min}", 24.0, 400, 0.0, 1.0, Case::AsIs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// The Rainmeter "Mond" look: a wide-tracked display weekday over a rounded date and time,
    /// white, at fixed line tops. Uses Anurati and Quicksand when they are available (installed,
    /// or dropped into the Pilox fonts folder; never bundled), else the default family.
    Mond,
    /// Wide-spaced weekday over a small date and time.
    Horizon,
    /// Large thin digits over the date.
    Minimal,
    /// Hour above minute, heavy weight.
    Stack,
    /// One line with seconds.
    Seconds,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const WHITE: Rgba = Rgba {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};
pub const RED: Rgba = Rgba {
    r: 224,
    g: 20,
    b: 28,
    a: 255,
};

fn line(template: &str, size: f32, weight: u16, spacing_em: f32, opacity: f32, case: Case) -> Line {
    Line {
        template: template.to_string(),
        font: DEFAULT_FONT.to_string(),
        size,
        weight,
        spacing_em,
        paint: Paint::Fixed(WHITE),
        opacity,
        case,
        top: None,
    }
}

/// Mond's font lists: the first available family wins (renderer), the default family last.
/// "Pilox Stencil" is built in (polygons, English weekdays) and Quicksand is bundled, so the
/// look no longer depends on installed fonts; another language's weekday falls to Quicksand.
const MOND_DISPLAY: &str = "Pilox Stencil, Quicksand, Segoe UI Variable Display";
const MOND_TEXT: &str = "Quicksand, Segoe UI Variable Display";
/// The Step 7b weekday list, which settings files written then still hold.
const OLD_MOND_DISPLAY: &str = "Anurati, Quicksand, Segoe UI Variable Display";
/// Mond's line tops, DIP before scale (weekday caps
/// 63 px, date caps 108 px and time caps 183 px below the weekday's cap line: 91 and 154 DIP
/// for a 53 DIP weekday; a Quicksand line's box starts 0.3 em above its caps).
const MOND_TOPS: [f32; 3] = [0.0, 83.4, 146.4];
/// Step 7c-polish's tops, which settings files written then hold.
const POLISH_MOND_TOPS: [f32; 2] = [89.0, 146.0];
/// Quicksand SemiBold for the date and time (variable weight axis).
const MOND_TEXT_WEIGHT: u16 = 600;
/// Weekday cap height and the gap between its letters, DIP (gaps
/// of 0.85 cap height, 45 DIP at 53).
const MOND_WEEKDAY: f32 = 53.0;
const MOND_LETTER_GAP: f32 = 45.0;
/// Step 7c-polish's letter gap, DIP.
const POLISH_LETTER_GAP: f32 = 25.0;
/// Date and time size (caps a third of the weekday's, like the reference) and tracking, em.
const MOND_TEXT_SIZE: f32 = 25.0;
const MOND_TEXT_SPACING: f32 = 0.03;
/// Only a line added without a top uses it.
const MOND_GAP: f32 = 12.0;
/// A fixed line top beyond this is a broken settings file, not a layout.
const MAX_TOP_DIP: f32 = 1000.0;

fn mond_lines() -> Vec<Line> {
    let at = |font: &str, top: f32, l: Line| Line {
        font: font.to_string(),
        top: Some(top),
        ..l
    };
    // The stencil weekday's size is its cap height; the date and time are Quicksand SemiBold
    // with a light 0.1 em tracking, sized to the reference's widths.
    vec![
        at(
            MOND_DISPLAY,
            MOND_TOPS[0],
            line(
                "{weekday}",
                MOND_WEEKDAY,
                300,
                MOND_LETTER_GAP / MOND_WEEKDAY,
                1.0,
                Case::Upper,
            ),
        ),
        at(
            MOND_TEXT,
            MOND_TOPS[1],
            line(
                "{dd}  {month},  {yyyy}.",
                MOND_TEXT_SIZE,
                MOND_TEXT_WEIGHT,
                MOND_TEXT_SPACING,
                1.0,
                Case::Upper,
            ),
        ),
        at(
            MOND_TEXT,
            MOND_TOPS[2],
            line(
                "- {HH}:{min} -",
                MOND_TEXT_SIZE,
                MOND_TEXT_WEIGHT,
                MOND_TEXT_SPACING,
                1.0,
                Case::Upper,
            ),
        ),
    ]
}

/// A Mond clock as Step 7b saved it (Anurati first in the weekday's list).
fn is_old_mond(lines: &[Line]) -> bool {
    lines.len() == 3
        && lines[0].font == OLD_MOND_DISPLAY
        && lines[0].template == "{weekday}"
        && lines[1].template == "{dd}  {month},  {yyyy}."
}

/// A Mond clock as Step 7c-polish saved it (Medium date and time at the old tops).
fn is_polish_mond(lines: &[Line]) -> bool {
    let at = |l: &Line, top: f32| l.top.is_some_and(|t| (t - top).abs() < 0.01);
    lines.len() == 3
        && lines[0].font == MOND_DISPLAY
        && lines[1..]
            .iter()
            .all(|l| l.font == MOND_TEXT && l.weight == 500)
        && at(&lines[1], POLISH_MOND_TOPS[0])
        && at(&lines[2], POLISH_MOND_TOPS[1])
}

/// The Day clock as it shipped before Step 7b ("Neo": Anurati 53 over Quicksand, red), which
/// settings files written then still hold.
fn is_old_neo(lines: &[Line]) -> bool {
    const OLD: [&str; 3] = ["{weekday}", "{dd}  {month},  {yyyy}.", "- {HH}:{min} -"];
    lines.len() == 3
        && lines[0].font == "Anurati"
        && (lines[0].size - 53.0).abs() < 0.01
        && lines.iter().zip(OLD).all(|(l, t)| l.template == t)
}

const HOURS_24: [&str; 3] = ["{HH}", "{H}", "{hh}"];
const HOURS_12: [&str; 3] = ["{h}", "{hh}", "{H}"];

fn has_hour(t: &str) -> bool {
    ["{HH}", "{H}", "{hh}", "{h}"].iter().any(|h| t.contains(h))
}

/// One template in the 12- or 24-hour form; a template without an hour is returned as is. Pure.
fn hour_form(t: &str, twelve: bool) -> String {
    if !has_hour(t) {
        return t.to_string();
    }
    if twelve {
        let mut s = HOURS_24
            .iter()
            .fold(t.to_string(), |s, h| s.replace(h, "{h}"));
        if !s.contains("{ampm}") {
            let after = |k: &str| s.rfind(k).map(|i| i + k.len());
            // After the later of the minute and the seconds; after the hour when neither shows.
            let end = after("{min}")
                .max(after("{ss}"))
                .or_else(|| after("{h}"))
                .unwrap_or(s.len());
            s.insert_str(end, " {ampm}");
        }
        s
    } else {
        HOURS_12
            .iter()
            .fold(t.to_string(), |s, h| s.replace(h, "{HH}"))
            .replace(" {ampm}", "")
            .replace("{ampm}", "")
    }
}

/// Whether the clock shows a 12-hour time; None when no line shows an hour. Pure.
pub fn is_12h(c: &TextClock) -> Option<bool> {
    c.lines
        .iter()
        .find(|l| has_hour(&l.template))
        .map(|l| l.template.contains("{h}") || l.template.contains("{hh}"))
}

pub fn preset(p: Preset) -> TextClock {
    let (lines, gap) = match p {
        Preset::Mond => (mond_lines(), MOND_GAP),
        Preset::Horizon => (
            vec![
                line("{weekday}", 56.0, 300, 0.55, 1.0, Case::Upper),
                line("{d} {month}, {yyyy}.", 13.0, 600, 0.18, 0.95, Case::Upper),
                line("- {h}:{min} {ampm} -", 12.0, 600, 0.2, 0.9, Case::Upper),
            ],
            12.0,
        ),
        Preset::Minimal => (
            vec![
                line("{HH}:{min}", 84.0, 200, 0.02, 1.0, Case::AsIs),
                line("{weekday}, {d} {month}", 15.0, 400, 0.06, 0.8, Case::AsIs),
            ],
            2.0,
        ),
        Preset::Stack => (
            vec![
                line("{HH}", 96.0, 700, 0.0, 1.0, Case::AsIs),
                line("{min}", 96.0, 700, 0.0, 0.7, Case::AsIs),
                line("{wkd} {d} {mon}", 14.0, 600, 0.3, 0.85, Case::Upper),
            ],
            -18.0,
        ),
        Preset::Seconds => (
            vec![line("{HH}:{min}:{ss}", 40.0, 400, 0.08, 1.0, Case::AsIs)],
            0.0,
        ),
    };
    TextClock {
        enabled: true,
        lines,
        gap,
        line_spacing: 1.0,
        align: Align::Centre,
        anchor: Anchor::default(),
        scale: 1.0,
        shadow: true,
        plate: Plate::Clear,
        plate_opacity: DEFAULT_PLATE_OPACITY,
        locked: false,
    }
}

/// Where clock `i` sits by default: the first in the upper part of the work area, the others
/// below it so a new clock is not drawn over the first. Pure.
pub fn clock_anchor(i: usize) -> Anchor {
    if i == 0 {
        Anchor::default()
    } else {
        Anchor { fx: 0.5, fy: 0.62 }
    }
}

fn finite(v: f32, lo: f32, hi: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        default
    }
}

fn cap_chars(s: &mut String, max: usize) {
    if let Some((i, _)) = s.char_indices().nth(max) {
        s.truncate(i);
    }
}

impl TextClock {
    /// Brings every field into range. Called on anything read from settings.json.
    pub fn sanitise(&mut self) {
        self.lines.truncate(MAX_LINES);
        if self.lines.is_empty() {
            self.lines = preset(Preset::Horizon).lines;
        }
        if is_old_neo(&self.lines) {
            // The Day clock's look changed in Step 7b; placement, size and plate are the user's.
            self.lines = mond_lines();
            self.gap = MOND_GAP;
        }
        if is_old_mond(&self.lines) {
            // Step 7c-polish: the stencil weekday and the new proportions, on a clear plate.
            // Colours, opacities and the 12/24-hour form are the user's. Idempotent: the new
            // list no longer matches.
            let mut lines = mond_lines();
            for (new, old) in lines.iter_mut().zip(&self.lines) {
                new.paint = old.paint;
                new.opacity = old.opacity;
            }
            lines[2].template = std::mem::take(&mut self.lines[2].template);
            self.lines = lines;
            self.gap = MOND_GAP;
            self.plate = Plate::Clear;
        }
        if is_polish_mond(&self.lines) {
            // Step 7c-fix: wider weekday tracking, larger SemiBold date and time tucked under
            // it, each only where the owner kept the old default. Colours, opacities and the
            // 12/24-hour form are the user's; idempotent (the tops no longer match).
            let fresh = mond_lines();
            let w = &mut self.lines[0];
            if (w.spacing_em * MOND_WEEKDAY - POLISH_LETTER_GAP).abs() < 0.05 {
                w.spacing_em = fresh[0].spacing_em;
            }
            for (l, f) in self.lines[1..].iter_mut().zip(&fresh[1..]) {
                l.weight = f.weight;
                l.top = f.top;
                if (l.spacing_em - 0.1).abs() < 0.001 {
                    l.spacing_em = f.spacing_em;
                }
            }
            if (self.lines[1].size - 22.0).abs() < 0.01 {
                self.lines[1].size = fresh[1].size;
            }
            if (self.lines[2].size - 19.0).abs() < 0.01 {
                self.lines[2].size = fresh[2].size;
            }
        }
        for l in &mut self.lines {
            cap_chars(&mut l.template, MAX_TEMPLATE_CHARS);
            cap_chars(&mut l.font, MAX_FONT_CHARS);
            if l.font.trim().is_empty() {
                l.font = DEFAULT_FONT.to_string();
            }
            l.size = finite(l.size, 6.0, 300.0, 24.0);
            l.weight = l.weight.clamp(100, 900);
            l.spacing_em = if l.font == MOND_DISPLAY {
                // The stencil weekday's gap is set in DIP by the Letter spacing slider; a
                // value in range is kept exactly as written.
                let dip = l.spacing_em * l.size;
                if !dip.is_finite() {
                    MOND_LETTER_GAP / l.size
                } else if (LETTER_GAP_MIN..=LETTER_GAP_MAX).contains(&dip) {
                    l.spacing_em
                } else {
                    letter_gap_em(dip, l.size)
                }
            } else {
                finite(l.spacing_em, -0.1, 3.0, 0.0)
            };
            l.opacity = finite(l.opacity, 0.05, 1.0, 1.0);
            l.top = l
                .top
                .filter(|t| t.is_finite())
                .map(|t| t.clamp(0.0, MAX_TOP_DIP));
        }
        self.gap = finite(self.gap, -100.0, 200.0, 0.0);
        self.line_spacing = finite(self.line_spacing, LINE_SPACING_MIN, LINE_SPACING_MAX, 1.0);
        self.scale = finite(self.scale, SCALE_MIN, SCALE_MAX, 1.0);
        self.plate_opacity = finite(
            self.plate_opacity,
            PLATE_OPACITY_MIN,
            PLATE_OPACITY_MAX,
            DEFAULT_PLATE_OPACITY,
        );
        self.anchor.fx = finite(self.anchor.fx, 0.0, 1.0, 0.5);
        self.anchor.fy = finite(self.anchor.fy, 0.0, 1.0, 0.5);
    }

    /// True when any line shows seconds; otherwise the clock changes once a minute.
    pub fn shows_seconds(&self) -> bool {
        self.lines.iter().any(|l| l.template.contains("{ss}"))
    }

    /// The first line's letter gap in DIP at scale 1, as the Letter spacing slider shows it:
    /// whole DIP within the slider's range.
    pub fn letter_gap_dip(&self) -> f32 {
        self.lines.first().map_or(MOND_LETTER_GAP, |l| {
            l.spacing_dip(1.0)
                .round()
                .clamp(LETTER_GAP_MIN, LETTER_GAP_MAX)
        })
    }
}

/// One user edit of a clock. The menu, the wheel and the demo all produce these.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    /// A new set of lines with their own fonts; position, size, colour and shadow are kept.
    Preset(Preset),
    Colour(Paint),
    Font(&'static str),
    /// Added to every line's letter spacing, em.
    Spacing(f32),
    /// Multiplies the size.
    Scale(f32),
    ResetScale,
    Align(Align),
    ToggleShadow,
    ToggleEnabled,
    /// Sets the size (the Settings slider), clamped to `SCALE_MIN..=SCALE_MAX`.
    SetScale(f32),
    /// Sets the first line's letter gap in DIP at scale 1 (the Letter spacing slider),
    /// clamped to `LETTER_GAP_MIN..=LETTER_GAP_MAX`.
    SetLetterGap(f32),
    /// Sets the line spacing factor (the Line spacing slider).
    SetLineSpacing(f32),
    Plate(Plate),
    PlateOpacity(f32),
    ToggleLock,
    /// Moves the cell (Reset position puts it back on its default anchor).
    Anchor(Anchor),
    /// 12-hour (true) or 24-hour time; only lines that show an hour change.
    Hour12(bool),
}

/// Keeps settings.json readable after many small steps.
fn tidy(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

/// A letter gap of `dip` (clamped to the slider's range) as a tidy em fraction of `size`,
/// rounded toward the inside so the stored value never reads back outside the range. Pure.
fn letter_gap_em(dip: f32, size: f32) -> f32 {
    let size = size.max(1.0);
    let em = tidy(dip.clamp(LETTER_GAP_MIN, LETTER_GAP_MAX) / size);
    if em * size < LETTER_GAP_MIN {
        (LETTER_GAP_MIN / size * 1000.0).ceil() / 1000.0
    } else if em * size > LETTER_GAP_MAX {
        (LETTER_GAP_MAX / size * 1000.0).floor() / 1000.0
    } else {
        em
    }
}

impl TextClock {
    pub fn apply(&mut self, cmd: Command) {
        match cmd {
            Command::Preset(p) => {
                let paint = self.lines.first().map(|l| l.paint);
                let fresh = preset(p);
                self.lines = fresh.lines;
                self.gap = fresh.gap;
                if let Some(paint) = paint {
                    self.lines.iter_mut().for_each(|l| l.paint = paint);
                }
            }
            Command::Colour(p) => self.lines.iter_mut().for_each(|l| l.paint = p),
            Command::Font(f) => self.lines.iter_mut().for_each(|l| l.font = f.to_string()),
            Command::Spacing(d) => self
                .lines
                .iter_mut()
                .for_each(|l| l.spacing_em = tidy(l.spacing_em + d)),
            Command::Scale(k) => self.scale = tidy(self.scale * k),
            Command::ResetScale => self.scale = 1.0,
            Command::Align(a) => self.align = a,
            Command::ToggleShadow => self.shadow = !self.shadow,
            Command::ToggleEnabled => self.enabled = !self.enabled,
            Command::SetScale(v) => self.scale = tidy(v),
            Command::SetLetterGap(dip) => {
                if let Some(l) = self.lines.first_mut() {
                    l.spacing_em = letter_gap_em(dip, l.size);
                }
            }
            Command::SetLineSpacing(k) => self.line_spacing = tidy(k),
            Command::Plate(p) => self.plate = p,
            Command::PlateOpacity(v) => self.plate_opacity = tidy(v),
            Command::ToggleLock => self.locked = !self.locked,
            Command::Anchor(a) => self.anchor = a,
            Command::Hour12(twelve) => self
                .lines
                .iter_mut()
                .for_each(|l| l.template = hour_form(&l.template, twelve)),
        }
        self.sanitise();
    }
}

impl TextClock {
    /// A date line that spells its month out, in the order "December 05, 2026"; the order the
    /// looks are drawn with is "05 December, 2026".
    pub fn month_first(&mut self) {
        for l in &mut self.lines {
            for (d, m) in [
                ("{dd}  {month}", "{month}  {dd}"),
                ("{d} {month}", "{month} {d}"),
            ] {
                l.template = l.template.replace(d, m);
            }
        }
    }
}

impl Line {
    pub fn text(&self, t: &LocalTime) -> String {
        format(&self.template, t, self.case)
    }

    /// Letter spacing in DIP for the text layout (applied after every glyph).
    pub fn spacing_dip(&self, scale: f32) -> f32 {
        self.spacing_em * self.size * scale
    }
}

/// Milliseconds until the displayed text next changes: the one-shot timer interval.
/// Aligned to the second or minute boundary, so the clock never drifts and nothing polls.
pub fn ms_to_next_change(t: &LocalTime, shows_seconds: bool) -> u32 {
    let ms = u32::from(t.millis.min(999));
    if shows_seconds {
        1000 - ms
    } else {
        (60 - u32::from(t.second.min(59))) * 1000 - ms
    }
}

pub fn format(template: &str, t: &LocalTime, case: Case) -> String {
    let mut out = String::with_capacity(32);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        if !token(&after[..close], t, &mut out) {
            // Unknown token: shown as written, braces included.
            out.push_str(&rest[open..open + close + 2]);
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    let mut out = match case {
        Case::AsIs => out,
        Case::Upper => out.to_uppercase(),
        Case::Lower => out.to_lowercase(),
    };
    cap_chars(&mut out, MAX_OUTPUT_CHARS);
    out
}

fn token(name: &str, t: &LocalTime, out: &mut String) -> bool {
    let weekday = WEEKDAYS[usize::from(t.weekday % 7)];
    let month = MONTHS[usize::from(t.month.clamp(1, 12)) - 1];
    let h12 = match t.hour % 12 {
        0 => 12,
        h => h,
    };
    // Writing to a String cannot fail.
    let _ = match name {
        "weekday" => out.write_str(weekday),
        "wkd" => out.write_str(&weekday[..3]),
        "month" => out.write_str(month),
        "mon" => out.write_str(&month[..3]),
        "d" => write!(out, "{}", t.day),
        "dd" => write!(out, "{:02}", t.day),
        "m" => write!(out, "{}", t.month),
        "mm" => write!(out, "{:02}", t.month),
        "yyyy" => write!(out, "{:04}", t.year),
        "yy" => write!(out, "{:02}", t.year % 100),
        "h" => write!(out, "{h12}"),
        "hh" => write!(out, "{h12:02}"),
        "H" => write!(out, "{}", t.hour),
        "HH" => write!(out, "{:02}", t.hour),
        "min" => write!(out, "{:02}", t.minute),
        "ss" => write!(out, "{:02}", t.second),
        "ampm" => out.write_str(if t.hour % 24 < 12 { "AM" } else { "PM" }),
        _ => return false,
    };
    true
}

impl Rgba {
    /// "#RGB", "#RRGGBB" or "#RRGGBBAA"; the '#' is optional.
    pub fn parse(s: &str) -> Option<Rgba> {
        let s = s.trim();
        let s = s.strip_prefix('#').unwrap_or(s);
        if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let pair = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
        let nibble = |i: usize| u8::from_str_radix(&s[i..i + 1], 16).ok().map(|v| v * 17);
        match s.len() {
            3 => Some(Rgba {
                r: nibble(0)?,
                g: nibble(1)?,
                b: nibble(2)?,
                a: 255,
            }),
            6 => Some(Rgba {
                r: pair(0)?,
                g: pair(2)?,
                b: pair(4)?,
                a: 255,
            }),
            8 => Some(Rgba {
                r: pair(0)?,
                g: pair(2)?,
                b: pair(4)?,
                a: pair(6)?,
            }),
            _ => None,
        }
    }

    pub fn hex(self) -> String {
        if self.a == 255 {
            std::format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            std::format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }
}

/// Width of a letter-spaced line as the eye sees it. The text layout adds the spacing after
/// every glyph including the last, which would push a centred line left by half a space.
pub fn visible_width(layout_width: f32, spacing_dip: f32) -> f32 {
    (layout_width - spacing_dip).max(0.0)
}

/// Stacks measured lines: returns each line's offset inside the block and the block size.
/// A line with a fixed top (`tops[i]`, missing = None) sits at it; the others stack under the
/// previous line with `gap`. The block is as tall as its lowest bottom.
/// `spacing` (Line spacing) scales the space between lines: a fixed top keeps its nominal
/// distance below the previous line's nominal bottom times `spacing`, a stacked line uses
/// `gap * spacing`. A nominal overlap (negative space) is kept as it is, and no line is placed
/// above the previous one's top, so the order never changes. Line boxes include the descent,
/// so any space >= 0 keeps descenders clear.
/// Lines beyond `MAX_LINES` are ignored.
pub fn block(
    lines: &[Size],
    tops: &[Option<f32>],
    gap: f32,
    spacing: f32,
    align: Align,
) -> ([(f32, f32); MAX_LINES], Size) {
    let lines = &lines[..lines.len().min(MAX_LINES)];
    let w = lines.iter().fold(0.0f32, |m, l| m.max(l.w));
    let mut at = [(0.0, 0.0); MAX_LINES];
    let (mut bottom, mut h) = (0.0f32, 0.0f32);
    // Where the previous line would end at spacing 1: the reference for fixed tops.
    let (mut nominal_top, mut nominal_bottom) = (0.0f32, 0.0f32);
    for (i, l) in lines.iter().enumerate() {
        let fixed = tops.get(i).copied().flatten();
        let y = match fixed {
            Some(top) if i == 0 => top,
            Some(top) => {
                let space = top - nominal_bottom;
                let space = if space > 0.0 { space * spacing } else { space };
                (bottom + space).max(at[i - 1].1)
            }
            None if i == 0 => 0.0,
            // A negative gap may overlap lines, never reorder them.
            None => (bottom + gap * spacing).max(at[i - 1].1),
        };
        nominal_top = match fixed {
            Some(top) => top,
            None if i == 0 => 0.0,
            None => (nominal_bottom + gap).max(nominal_top),
        };
        nominal_bottom = nominal_top + l.h;
        let x = match align {
            Align::Left => 0.0,
            Align::Centre => (w - l.w) / 2.0,
            Align::Right => w - l.w,
        };
        at[i] = (x, y);
        bottom = y + l.h;
        h = h.max(bottom);
    }
    (at, Size { w, h })
}

fn clamp_axis(v: f32, lo: f32, extent: f32, size: f32) -> f32 {
    if size >= extent {
        // Larger than the work area: centre it rather than pin one edge off-screen.
        lo + (extent - size) / 2.0
    } else {
        v.clamp(lo, lo + extent - size)
    }
}

/// Top-left corner of the widget for an anchor, kept fully inside the work area.
pub fn top_left(a: Anchor, size: Size, work: Rect) -> (f32, f32) {
    let x = work.x + a.fx * work.w - size.w / 2.0;
    let y = work.y + a.fy * work.h - size.h / 2.0;
    (
        clamp_axis(x, work.x, work.w, size.w),
        clamp_axis(y, work.y, work.h, size.h),
    )
}

fn snap_axis(v: f32, lo: f32, extent: f32, size: f32) -> f32 {
    let targets = [lo, lo + (extent - size) / 2.0, lo + extent - size];
    targets
        .into_iter()
        .find(|t| (v - t).abs() <= SNAP_DIP)
        .unwrap_or(v)
}

/// New anchor after dragging (or nudging) the widget by `delta` from `origin` (its top-left
/// when the drag began). Snaps to the work-area edges and centre lines, then stays on screen.
pub fn drag(origin: (f32, f32), delta: (f32, f32), size: Size, work: Rect) -> Anchor {
    let x = snap_axis(origin.0 + delta.0, work.x, work.w, size.w);
    let y = snap_axis(origin.1 + delta.1, work.y, work.h, size.h);
    let x = clamp_axis(x, work.x, work.w, size.w);
    let y = clamp_axis(y, work.y, work.h, size.h);
    let frac = |v: f32, lo: f32, extent: f32, size: f32| {
        if extent > 0.0 {
            ((v + size / 2.0 - lo) / extent).clamp(0.0, 1.0)
        } else {
            0.5
        }
    };
    Anchor {
        fx: frac(x, work.x, work.w, size.w),
        fy: frac(y, work.y, work.h, size.h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mond_preset_is_the_default_and_matches_the_reference() {
        let c = TextClock::default();
        assert_eq!(c, preset(Preset::Mond));
        let t = LocalTime {
            year: 2026,
            month: 11,
            day: 6,
            weekday: 1,
            hour: 23,
            minute: 21,
            second: 0,
            millis: 0,
        };
        let text: Vec<String> = c.lines.iter().map(|l| l.text(&t)).collect();
        assert_eq!(text, ["MONDAY", "06  NOVEMBER,  2026.", "- 23:21 -"]);
        assert!(c.lines.iter().all(|l| l.paint == Paint::Fixed(WHITE)));
        assert!(!c.shows_seconds());
        let l = &c.lines;
        assert_eq!(
            (l[0].size, l[0].weight, l[1].size, l[2].size, l[1].weight),
            (53.0, 300, 25.0, 25.0, 600)
        );
        assert!(close(l[0].spacing_dip(1.0), 45.0));
        assert_eq!(
            [l[0].top, l[1].top, l[2].top],
            [Some(0.0), Some(83.4), Some(146.4)]
        );
        assert!(l[0].font.starts_with("Pilox Stencil,") && l[2].font.starts_with("Quicksand,"));
        assert_eq!(
            (c.plate, c.shadow, is_12h(&c)),
            (Plate::Clear, true, Some(false))
        );
        // Fixed tops place the lines whatever their measured heights.
        let sizes = [
            Size { w: 300.0, h: 53.0 },
            Size { w: 180.0, h: 19.0 },
            Size { w: 70.0, h: 19.0 },
        ];
        let tops: Vec<Option<f32>> = l.iter().map(|l| l.top).collect();
        let (at, size) = block(&sizes, &tops, c.gap, c.line_spacing, c.align);
        assert!(close(at[1].1, 83.4) && close(at[2].1, 146.4) && close(size.h, 165.4));
        // A line without a top stacks under the previous one, and the json omits the field.
        let (at, _) = block(&sizes, &[Some(10.0)], 5.0, 1.0, Align::Left);
        assert!(close(at[1].1, 68.0) && close(at[2].1, 92.0));
        let json = serde_json::to_string(&preset(Preset::Horizon)).expect("json");
        assert!(!json.contains("\"top\""));
    }

    #[test]
    fn the_old_day_clock_migrates_to_mond() {
        let mut old = preset(Preset::Mond);
        let red = |font: &str, l: Line| Line {
            font: font.to_string(),
            paint: Paint::Fixed(RED),
            ..l
        };
        old.lines = vec![
            red(
                "Anurati",
                line("{weekday}", 53.0, 400, 0.3, 1.0, Case::Upper),
            ),
            red(
                "Quicksand",
                line("{dd}  {month},  {yyyy}.", 18.5, 400, 0.05, 1.0, Case::Upper),
            ),
            red(
                "Quicksand",
                line("- {HH}:{min} -", 18.5, 400, 0.05, 1.0, Case::Upper),
            ),
        ];
        old.gap = 24.0;
        old.anchor = Anchor { fx: 0.3, fy: 0.7 };
        (old.scale, old.plate, old.plate_opacity, old.locked) = (1.3, Plate::Dark, 0.6, true);
        let json = serde_json::to_string(&old).expect("json");
        let mut c: TextClock = serde_json::from_str(&json).expect("parse");
        c.sanitise();
        assert_eq!(c.lines, preset(Preset::Mond).lines);
        assert_eq!(c.gap, MOND_GAP);
        assert_eq!(
            (
                c.anchor,
                c.scale,
                c.plate,
                c.plate_opacity,
                c.locked,
                c.enabled
            ),
            (
                Anchor { fx: 0.3, fy: 0.7 },
                1.3,
                Plate::Dark,
                0.6,
                true,
                true
            )
        );
        // Any other clock is left as it is.
        let mut h = preset(Preset::Horizon);
        h.sanitise();
        assert_eq!(h, preset(Preset::Horizon));
        let mut edited = old.clone();
        edited.lines[0].size = 60.0;
        edited.sanitise();
        assert_eq!(edited.lines[0].font, "Anurati");
    }

    #[test]
    fn a_step_7b_mond_clock_gets_the_stencil_and_a_clear_plate_once() {
        let mut old = preset(Preset::Mond);
        let blue = Paint::Fixed(Rgba {
            r: 40,
            g: 90,
            b: 220,
            a: 255,
        });
        for (l, (size, top)) in old
            .lines
            .iter_mut()
            .zip([(40.0, 0.0), (14.0, 75.0), (14.0, 120.0)])
        {
            l.size = size;
            l.top = Some(top);
            l.paint = blue;
        }
        old.lines[0].font = OLD_MOND_DISPLAY.to_string();
        old.lines[2].template = "- {h}:{min} {ampm} -".to_string();
        old.lines[1].opacity = 0.8;
        (old.plate, old.scale, old.anchor) = (Plate::Dark, 1.3, Anchor { fx: 0.2, fy: 0.4 });
        let json = serde_json::to_string(&old).expect("json");
        let mut c: TextClock = serde_json::from_str(&json).expect("parse");
        c.sanitise();
        let fresh = preset(Preset::Mond).lines;
        assert_eq!(c.lines[0].font, MOND_DISPLAY);
        assert_eq!(
            c.lines.iter().map(|l| (l.size, l.top)).collect::<Vec<_>>(),
            fresh.iter().map(|l| (l.size, l.top)).collect::<Vec<_>>()
        );
        assert!(c.lines.iter().all(|l| l.paint == blue));
        assert_eq!((c.lines[1].opacity, is_12h(&c)), (0.8, Some(true)));
        assert_eq!(
            (c.plate, c.scale, c.anchor),
            (Plate::Clear, 1.3, Anchor { fx: 0.2, fy: 0.4 })
        );
        // Once: a later Dark plate on the migrated clock stays.
        c.plate = Plate::Dark;
        let before = c.clone();
        c.sanitise();
        assert_eq!(c, before);
        // A clock that only shares the font list but is not Mond is left alone.
        let mut other = preset(Preset::Horizon);
        other.lines[0].font = OLD_MOND_DISPLAY.to_string();
        let o = other.clone();
        other.sanitise();
        assert_eq!(other, o);
    }

    #[test]
    fn mond_time_keeps_both_hyphens_in_either_form() {
        assert_eq!(hour_form("- {HH}:{min} -", true), "- {h}:{min} {ampm} -");
        assert_eq!(hour_form("- {h}:{min} {ampm} -", false), "- {HH}:{min} -");
        // Round trips are stable.
        let twelve = hour_form("- {HH}:{min} -", true);
        assert_eq!(hour_form(&twelve, true), twelve);
        assert_eq!(hour_form(&hour_form(&twelve, false), true), twelve);
        assert_eq!(preset(Preset::Mond).lines[2].template, "- {HH}:{min} -");
    }

    #[test]
    fn a_step_7c_polish_mond_clock_gets_semibold_and_the_new_tops_once() {
        let mut old = preset(Preset::Mond);
        old.lines[0].spacing_em = POLISH_LETTER_GAP / MOND_WEEKDAY;
        for ((l, top), size) in old.lines[1..]
            .iter_mut()
            .zip(POLISH_MOND_TOPS)
            .zip([22.0, 19.0])
        {
            (l.weight, l.top, l.size, l.spacing_em) = (500, Some(top), size, 0.1);
        }
        old.lines[2].template = "- {h}:{min} {ampm} -".to_string();
        old.lines[1].opacity = 0.7;
        old.plate = Plate::Dark;
        let json = serde_json::to_string(&old).expect("json");
        let mut c: TextClock = serde_json::from_str(&json).expect("parse");
        c.sanitise();
        assert!(c.lines[1..].iter().all(|l| l.weight == MOND_TEXT_WEIGHT));
        assert_eq!(
            c.lines.iter().map(|l| l.top).collect::<Vec<_>>(),
            MOND_TOPS.iter().map(|&t| Some(t)).collect::<Vec<_>>()
        );
        assert_eq!(c.lines[2].template, "- {h}:{min} {ampm} -");
        assert_eq!((c.lines[1].opacity, c.plate), (0.7, Plate::Dark));
        let fresh = preset(Preset::Mond).lines;
        assert_eq!(
            c.lines
                .iter()
                .map(|l| (l.size, l.spacing_em))
                .collect::<Vec<_>>(),
            fresh
                .iter()
                .map(|l| (l.size, l.spacing_em))
                .collect::<Vec<_>>()
        );
        let before = c.clone();
        c.sanitise();
        assert_eq!(c, before);
    }

    #[test]
    fn hour_format_round_trips() {
        let mut c = preset(Preset::Mond);
        c.apply(Command::Hour12(true));
        assert_eq!(c.lines[2].template, "- {h}:{min} {ampm} -");
        assert_eq!(c.lines[0].template, "{weekday}");
        assert_eq!(is_12h(&c), Some(true));
        let t = LocalTime {
            year: 2026,
            month: 11,
            day: 24,
            weekday: 2,
            hour: 20,
            minute: 38,
            second: 0,
            millis: 0,
        };
        assert_eq!(c.lines[2].text(&t), "- 8:38 PM -");
        c.apply(Command::Hour12(false));
        assert_eq!(c, preset(Preset::Mond));
        assert_eq!(c.lines[2].text(&t), "- 20:38 -");

        let mut h = preset(Preset::Horizon);
        assert_eq!(is_12h(&h), Some(true));
        h.apply(Command::Hour12(false));
        assert_eq!(h.lines[2].template, "- {HH}:{min} -");
        h.apply(Command::Hour12(true));
        assert_eq!(h, preset(Preset::Horizon));

        let mut s = preset(Preset::Seconds);
        s.apply(Command::Hour12(true));
        assert_eq!(s.lines[0].template, "{h}:{min}:{ss} {ampm}");
        s.apply(Command::Hour12(false));
        assert_eq!(s, preset(Preset::Seconds));
        // Already in the asked form: unchanged.
        s.apply(Command::Hour12(false));
        assert_eq!(s, preset(Preset::Seconds));

        // {H} and {hh} map too; an hour alone gets its AM/PM after it.
        assert_eq!(hour_form("{H}h", true), "{h} {ampm}h");
        assert_eq!(hour_form("{hh}:{min}", false), "{HH}:{min}");
        let date_only = Line {
            template: "{weekday}".into(),
            ..Line::default()
        };
        let mut d = preset(Preset::Seconds);
        d.lines = vec![date_only];
        assert_eq!(is_12h(&d), None);
        d.apply(Command::Hour12(true));
        assert_eq!(d.lines[0].template, "{weekday}");
    }

    #[test]
    fn commands_edit_the_clock_and_stay_in_range() {
        let mut c = preset(Preset::Horizon);
        let gold = Paint::Fixed(Rgba::parse("#FFC83D").unwrap());
        c.apply(Command::Colour(gold));
        c.apply(Command::Font("Bahnschrift"));
        c.apply(Command::Scale(1.5));
        c.anchor = Anchor { fx: 0.2, fy: 0.9 };
        c.apply(Command::Preset(Preset::Minimal));
        // A new style keeps where the clock is, how big it is and its colour; the fonts are
        // the style's own.
        assert_eq!(c.lines.len(), 2);
        assert!(c
            .lines
            .iter()
            .all(|l| l.paint == gold && l.font == DEFAULT_FONT));
        c.apply(Command::Preset(Preset::Mond));
        assert_eq!(
            [&c.lines[0].font, &c.lines[1].font, &c.lines[2].font],
            [MOND_DISPLAY, MOND_TEXT, MOND_TEXT]
        );
        assert!(c.lines.iter().all(|l| l.paint == gold));
        c.apply(Command::Preset(Preset::Minimal));
        assert_eq!((c.scale, c.anchor.fx, c.anchor.fy), (1.5, 0.2, 0.9));
        c.apply(Command::Spacing(0.02));
        assert_eq!(c.lines[0].spacing_em, 0.04);
        for _ in 0..500 {
            c.apply(Command::Spacing(0.02));
            c.apply(Command::Scale(1.1));
        }
        assert_eq!((c.lines[0].spacing_em, c.scale), (3.0, SCALE_MAX));
        c.apply(Command::ResetScale);
        c.apply(Command::Align(Align::Right));
        c.apply(Command::ToggleShadow);
        c.apply(Command::ToggleEnabled);
        assert_eq!(
            (c.scale, c.align, c.shadow, c.enabled),
            (1.0, Align::Right, false, false)
        );
    }

    #[test]
    fn settings_json_round_trips_and_forgives() {
        let c = preset(Preset::Horizon);
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"colour\":\"#FFFFFF\""), "{json}");
        assert!(json.contains("\"case\":\"upper\"") && json.contains("\"align\":\"centre\""));
        assert_eq!(serde_json::from_str::<TextClock>(&json).unwrap(), c);
        // Missing keys take their defaults; an unreadable colour is white, not an error.
        let partial: TextClock = serde_json::from_str(
            r##"{"lines":[{"template":"{HH}","colour":"accent"},{"colour":"oops"}],"scale":2}"##,
        )
        .unwrap();
        assert_eq!(partial.lines[0].paint, Paint::Accent);
        assert_eq!(partial.lines[1].paint, Paint::Fixed(WHITE));
        assert_eq!(partial.lines[1].template, "{HH}:{min}");
        assert!(partial.enabled && partial.scale == 2.0 && partial.anchor == Anchor::default());
    }

    /// The moment shown in the owner's reference picture.
    const REF: LocalTime = LocalTime {
        year: 2020,
        month: 3,
        day: 28,
        weekday: 6,
        hour: 22,
        minute: 23,
        second: 41,
        millis: 250,
    };
    const WORK: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1280.0,
        h: 672.0,
    };

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn horizon_preset_reproduces_the_reference() {
        let c = preset(Preset::Horizon);
        let text: Vec<String> = c.lines.iter().map(|l| l.text(&REF)).collect();
        assert_eq!(text, ["SATURDAY", "28 MARCH, 2020.", "- 10:23 PM -"]);
        assert!(close(c.lines[0].spacing_dip(2.0), 0.55 * 56.0 * 2.0));
        assert!(!c.shows_seconds());
        assert!(preset(Preset::Seconds).shows_seconds());
    }

    #[test]
    fn every_preset_is_already_sane() {
        for p in [
            Preset::Horizon,
            Preset::Minimal,
            Preset::Stack,
            Preset::Seconds,
        ] {
            let mut c = preset(p);
            let before = c.clone();
            c.sanitise();
            assert_eq!(c, before, "{p:?}");
            assert!(c.lines.len() <= MAX_LINES);
        }
    }

    #[test]
    fn tokens() {
        let f = |tpl: &str, t: &LocalTime| format(tpl, t, Case::AsIs);
        assert_eq!(f("{wkd} {dd} {mon} {yy}", &REF), "Sat 28 Mar 20");
        assert_eq!(
            f("{m}/{mm} {H} {HH} {hh}:{min}:{ss}", &REF),
            "3/03 22 22 10:23:41"
        );
        let midnight = LocalTime {
            hour: 0,
            minute: 5,
            day: 7,
            ..REF
        };
        assert_eq!(f("{h}:{min} {ampm} {HH} {dd}", &midnight), "12:05 AM 00 07");
        let noon = LocalTime { hour: 12, ..REF };
        assert_eq!(f("{h} {ampm}", &noon), "12 PM");
        assert_eq!(f("{nope} {d", &REF), "{nope} {d");
        assert_eq!(f("plain", &REF), "plain");
        assert_eq!(format("{weekday}", &REF, Case::Lower), "saturday");
        // Out-of-range fields from a bad clock read never index out of bounds.
        let bad = LocalTime {
            month: 0,
            weekday: 9,
            ..REF
        };
        assert_eq!(f("{month} {weekday}", &bad), "January Tuesday");
        let long = "{weekday}".repeat(40);
        assert_eq!(f(&long, &REF).chars().count(), MAX_OUTPUT_CHARS);
    }

    #[test]
    fn timer_lands_on_the_boundary() {
        assert_eq!(ms_to_next_change(&REF, true), 750);
        assert_eq!(ms_to_next_change(&REF, false), 18_750);
        let edge = LocalTime {
            second: 0,
            millis: 0,
            ..REF
        };
        assert_eq!(ms_to_next_change(&edge, false), 60_000);
        assert_eq!(ms_to_next_change(&edge, true), 1000);
        let leap = LocalTime {
            second: 60,
            millis: 1500,
            ..REF
        };
        assert_eq!(ms_to_next_change(&leap, false), 1);
    }

    #[test]
    fn colours() {
        let c = Rgba::parse("#1e90ff").unwrap();
        assert_eq!((c.r, c.g, c.b, c.a), (0x1E, 0x90, 0xFF, 255));
        assert_eq!(c.hex(), "#1E90FF");
        assert_eq!(Rgba::parse("fff"), Some(WHITE));
        let t = Rgba::parse(" #00000080 ").unwrap();
        assert_eq!(t.hex(), "#00000080");
        for bad in [
            "", "#", "#12", "#12345", "#1234567", "#gggggg", "#ééé", "red",
        ] {
            assert_eq!(Rgba::parse(bad), None, "{bad:?}");
        }
        assert_ne!(Paint::Accent, Paint::Fixed(WHITE));
    }

    #[test]
    fn block_layout() {
        let lines = [
            Size { w: 400.0, h: 60.0 },
            Size { w: 120.0, h: 16.0 },
            Size { w: 100.0, h: 14.0 },
        ];
        let (at, size) = block(&lines, &[], 10.0, 1.0, Align::Centre);
        assert!(close(size.w, 400.0) && close(size.h, 110.0));
        assert!(close(at[0].0, 0.0) && close(at[1].0, 140.0) && close(at[2].0, 150.0));
        assert!(close(at[1].1, 70.0) && close(at[2].1, 96.0));
        let (left, _) = block(&lines, &[], 10.0, 1.0, Align::Left);
        let (right, _) = block(&lines, &[], 10.0, 1.0, Align::Right);
        assert!(close(left[1].0, 0.0) && close(right[1].0, 280.0));
        // A large negative gap overlaps but keeps the order.
        let (tight, _) = block(&lines, &[], -500.0, 1.0, Align::Left);
        assert!(tight[1].1 >= tight[0].1 && tight[2].1 >= tight[1].1);
        let (_, empty) = block(&[], &[], 10.0, 1.0, Align::Centre);
        assert!(close(empty.w, 0.0) && close(empty.h, 0.0));
        assert!(close(visible_width(430.0, 30.0), 400.0));
        assert!(close(visible_width(5.0, 30.0), 0.0));
    }

    #[test]
    fn placement_and_drag() {
        let size = Size { w: 400.0, h: 100.0 };
        let (x, y) = top_left(Anchor { fx: 0.5, fy: 0.5 }, size, WORK);
        assert!(close(x, 440.0) && close(y, 286.0));
        // An anchor near a corner is pulled fully on screen.
        let (x, y) = top_left(Anchor { fx: 0.0, fy: 1.0 }, size, WORK);
        assert!(close(x, 0.0) && close(y, 572.0));

        // Free move: the anchor round-trips to the dragged position.
        let a = drag((440.0, 286.0), (-200.0, 100.0), size, WORK);
        let (x, y) = top_left(a, size, WORK);
        assert!(close(x, 240.0) && close(y, 386.0));
        // Within 8 DIP of the left edge and of the vertical centre: snaps to both.
        let a = drag((440.0, 286.0), (-435.0, 5.0), size, WORK);
        let (x, y) = top_left(a, size, WORK);
        assert!(close(x, 0.0) && close(y, 286.0));
        // Dragged far outside: stays inside.
        let a = drag((440.0, 286.0), (9000.0, -9000.0), size, WORK);
        let (x, y) = top_left(a, size, WORK);
        assert!(close(x, 880.0) && close(y, 0.0));
        // Wider than the work area: centred, no panic.
        let wide = Size {
            w: 2000.0,
            h: 100.0,
        };
        let a = drag((0.0, 0.0), (50.0, 0.0), wide, WORK);
        assert!(close(top_left(a, wide, WORK).0, -360.0));
        // Degenerate work area.
        let zero = Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
        let a = drag((0.0, 0.0), (1.0, 1.0), size, zero);
        assert!(close(a.fx, 0.5) && close(a.fy, 0.5));
    }

    #[test]
    fn customisation_commands_and_presets() {
        let mut c = preset(Preset::Mond);
        assert_eq!((c.plate, c.locked), (Plate::Clear, false));
        assert_eq!(c.scale, 1.0);
        c.apply(Command::SetScale(1.23456));
        assert_eq!(c.scale, 1.235, "tidied");
        c.apply(Command::SetScale(9.0));
        assert_eq!(c.scale, SCALE_MAX, "clamped above");
        c.apply(Command::SetScale(0.1));
        assert_eq!(c.scale, SCALE_MIN, "clamped below");
        c.apply(Command::Scale(0.5));
        assert_eq!(c.scale, SCALE_MIN, "the wheel is clamped the same way");
        // An old settings.json value outside the range loads clamped; one inside, unchanged.
        c.scale = 3.5;
        c.sanitise();
        assert_eq!(c.scale, SCALE_MAX);
        c.scale = 1.3;
        c.sanitise();
        assert_eq!(c.scale, 1.3);

        c.apply(Command::Plate(Plate::Dark));
        c.apply(Command::PlateOpacity(-0.5));
        assert_eq!((c.plate, c.plate_opacity), (Plate::Dark, PLATE_OPACITY_MIN));
        // The plate fades all the way out (Dot-Matrix Bento: owner asked below 15 %).
        c.apply(Command::PlateOpacity(0.05));
        assert_eq!(c.plate_opacity, 0.05);
        c.apply(Command::PlateOpacity(2.0));
        assert_eq!(c.plate_opacity, PLATE_OPACITY_MAX);
        c.apply(Command::PlateOpacity(f32::NAN));
        assert_eq!(c.plate_opacity, DEFAULT_PLATE_OPACITY);
        c.apply(Command::ToggleLock);
        assert!(c.locked);
        c.apply(Command::Anchor(Anchor { fx: 0.1, fy: 0.2 }));
        assert_eq!(c.anchor, Anchor { fx: 0.1, fy: 0.2 });
        c.apply(Command::Anchor(clock_anchor(0)));
        assert_eq!(c.anchor, Anchor::default());
        assert_ne!(clock_anchor(1), clock_anchor(0));
        // A clock from before Step 7a has no plate, opacity or lock: the defaults.
        let old: TextClock = serde_json::from_str(r#"{"scale":1.3}"#).expect("old clock");
        assert_eq!(
            (old.plate, old.plate_opacity, old.locked),
            (Plate::Clear, DEFAULT_PLATE_OPACITY, false)
        );
        let json = serde_json::to_string(&c).expect("json");
        assert!(json.contains(r#""plate":"dark""#) && json.contains(r#""locked":true"#));
        assert_eq!(serde_json::from_str::<TextClock>(&json).expect("parse"), c);
        // The Liquid Glass plate of older files loads as the matte Obsidian one.
        let glass: TextClock = serde_json::from_str(r#"{"plate":"frosted"}"#).expect("glass");
        assert_eq!(glass.plate, Plate::Dark);
        for (name, plate) in [("white", Plate::White), ("blush", Plate::Blush)] {
            let json = format!(r#"{{"plate":"{name}"}}"#);
            let t: TextClock = serde_json::from_str(&json).expect("surface");
            assert_eq!(t.plate, plate);
        }
    }

    #[test]
    fn sanitise_repairs_a_hostile_settings_file() {
        let mut c = preset(Preset::Minimal);
        c.lines = (0..9)
            .map(|_| Line {
                template: "é".repeat(500),
                font: "   ".to_string(),
                size: f32::NAN,
                weight: 5,
                spacing_em: f32::INFINITY,
                paint: Paint::Accent,
                opacity: -3.0,
                case: Case::AsIs,
                top: Some(f32::NAN),
            })
            .collect();
        c.gap = f32::NEG_INFINITY;
        c.scale = 1e9;
        c.anchor = Anchor {
            fx: f32::NAN,
            fy: 7.0,
        };
        c.align = Align::Right;
        c.sanitise();
        assert_eq!(c.lines.len(), MAX_LINES);
        let l = &c.lines[0];
        assert_eq!(l.template.chars().count(), MAX_TEMPLATE_CHARS);
        assert_eq!(l.font, DEFAULT_FONT);
        assert!(close(l.size, 24.0) && l.weight == 100);
        assert!(close(l.spacing_em, 0.0) && close(l.opacity, 0.05));
        assert_eq!(l.top, None, "a non-finite top is dropped");
        let mut far = preset(Preset::Mond);
        far.lines[1].top = Some(1e9);
        far.lines[2].top = Some(-5.0);
        far.sanitise();
        assert_eq!(
            (far.lines[1].top, far.lines[2].top),
            (Some(MAX_TOP_DIP), Some(0.0))
        );
        assert!(close(c.gap, 0.0) && close(c.scale, SCALE_MAX));
        assert!(close(c.anchor.fx, 0.5) && close(c.anchor.fy, 1.0));

        let mut empty = preset(Preset::Stack);
        empty.lines.clear();
        empty.sanitise();
        assert_eq!(empty.lines, preset(Preset::Horizon).lines);
    }

    #[test]
    fn letter_gap_is_set_in_dip_and_clamped() {
        let mut c = preset(Preset::Mond);
        assert_eq!(c.letter_gap_dip(), MOND_LETTER_GAP);
        c.apply(Command::SetLetterGap(14.0));
        assert_eq!(c.letter_gap_dip(), 14.0);
        assert!(close(c.lines[0].spacing_dip(1.0), 14.0));
        // The size slider multiplies it.
        c.apply(Command::SetScale(2.0));
        assert!((c.lines[0].spacing_dip(c.scale) - 28.0).abs() < 0.1);
        for (set, want) in [
            (0.0, LETTER_GAP_MIN),
            (500.0, LETTER_GAP_MAX),
            (f32::NAN, MOND_LETTER_GAP),
        ] {
            c.apply(Command::SetLetterGap(set));
            let dip = c.lines[0].spacing_dip(1.0);
            assert!(
                (LETTER_GAP_MIN..=LETTER_GAP_MAX).contains(&dip),
                "{set}: {dip}"
            );
            assert_eq!(c.letter_gap_dip(), want, "{set}");
        }
        // Only the weekday line changes.
        assert_eq!(c.lines[1].spacing_em, MOND_TEXT_SPACING);
        // A hand-edited file: the stencil line clamps in DIP, other fonts keep the em clamp.
        let mut odd = preset(Preset::Mond);
        odd.lines[0].spacing_em = 9.0;
        odd.lines[1].spacing_em = 9.0;
        odd.line_spacing = 7.0;
        odd.sanitise();
        assert_eq!(odd.letter_gap_dip(), LETTER_GAP_MAX);
        assert!(odd.lines[0].spacing_dip(1.0) <= LETTER_GAP_MAX);
        assert_eq!(odd.lines[1].spacing_em, 3.0);
        assert_eq!(odd.line_spacing, LINE_SPACING_MAX);
        odd.line_spacing = f32::INFINITY;
        odd.lines[0].spacing_em = -1.0;
        odd.sanitise();
        assert_eq!(odd.line_spacing, 1.0);
        assert!(odd.lines[0].spacing_dip(1.0) >= LETTER_GAP_MIN);
        odd.apply(Command::SetLineSpacing(0.1));
        assert_eq!(odd.line_spacing, LINE_SPACING_MIN);
        // A new preset keeps the user's line spacing.
        odd.apply(Command::SetLineSpacing(0.75));
        odd.apply(Command::Preset(Preset::Horizon));
        assert_eq!(odd.line_spacing, 0.75);
    }

    #[test]
    fn line_spacing_moves_lines_without_overlap_or_reorder() {
        // The Mond block: weekday box taller than its cap, two text lines at fixed tops.
        let c = preset(Preset::Mond);
        let sizes = [
            Size { w: 700.0, h: 70.0 },
            Size { w: 300.0, h: 34.0 },
            Size { w: 200.0, h: 34.0 },
        ];
        let tops: Vec<Option<f32>> = c.lines.iter().map(|l| l.top).collect();
        let at = |k: f32| block(&sizes, &tops, c.gap, k, c.align);
        let (one, one_size) = at(1.0);
        // Spacing 1 keeps the fixed tops exactly.
        for (i, t) in MOND_TOPS.iter().enumerate() {
            assert!(close(one[i].1, *t), "{i}: {}", one[i].1);
        }
        let mut last_h = 0.0;
        for k in [0.5, 1.0, 1.5] {
            let (rows, size) = at(k);
            for i in 1..sizes.len() {
                let prev_bottom = rows[i - 1].1 + sizes[i - 1].h;
                assert!(rows[i].1 >= prev_bottom - 1e-3, "{k}: line {i} overlaps");
                assert!(rows[i].1 > rows[i - 1].1, "{k}: order");
            }
            assert!(size.h > last_h, "{k}: block height not monotonic");
            last_h = size.h;
        }
        let (half, _) = at(0.5);
        let gap1 = MOND_TOPS[1] - 70.0;
        assert!(close(half[1].1, 70.0 + gap1 * 0.5));
        assert!(one_size.h > 0.0);
        // Stacked lines scale the clock's gap; a nominal overlap stays as it was.
        let stacked = [Size { w: 10.0, h: 20.0 }, Size { w: 10.0, h: 20.0 }];
        let (s, _) = block(&stacked, &[], 10.0, 1.5, Align::Left);
        assert!(close(s[1].1, 35.0));
        let (o, _) = block(&stacked, &[None, Some(5.0)], 0.0, 0.5, Align::Left);
        assert!(close(o[1].1, 5.0));
    }
}
