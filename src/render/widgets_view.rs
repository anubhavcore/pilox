//! The island's Widgets tab (UI_SPEC §4 "Widgets"): a calendar tile, a round reminder button
//! and a PC-stats tile on the top row, a full-width date tile below. The reminder button turns
//! the tab into the reminder field (render/data_view.rs RemindView, in the same view) until the
//! field closes. Layout and hit-testing are pure; visuals are built once and only rewritten
//! when a value changes (the stats once a second while the tab is visible, from the sampler).

use windows::core::Result;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionEllipseGeometry, CompositionPathGeometry,
    CompositionRoundedRectangleGeometry, CompositionSpriteShape, Compositor, ContainerVisual,
    ShapeVisual,
};
use windows_numerics::{Vector2, Vector3};

use super::card::{Rect, CARD_W, PAD, TILE_RADIUS, VIEW_TOP};
use super::compositor::RoleBrushes;
use super::content::TextItem;
use super::text::{styles, LineStyle, Style, TextShaper};
use crate::modules::widgets::cells::Stats;

pub const WIDGETS_H: f32 = 212.0;
const TOP_H: f32 = 100.0;
const ROW_GAP: f32 = 8.0;
const CAL_W: f32 = 150.0;
const BELL: f32 = 44.0;
const SPARK_W: f32 = 70.0;
const SPARK_H: f32 = 12.0;
/// Samples across a sparkline (the app keeps as many, one a second).
pub const SPARK_SLOTS: usize = 32;
/// Days shown under the calendar numeral.
const WEEK: usize = 7;
const BELL_GLYPH: char = '\u{EA8F}';
const NUMERAL: Style = Style {
    face: super::text::Face::Text,
    size: 30.0,
    semibold: true,
    tabular: true,
};
const SMALL: Style = Style {
    face: super::text::Face::Text,
    size: 11.0,
    semibold: false,
    tabular: true,
};
/// The date tile's wide-tracked weekday (UI_SPEC §4), in the island's own face.
const WEEKDAY_FAMILY: &str = super::text::UI_FAMILY;
const WEEKDAY_SIZE: f32 = 15.0;
const WEEKDAY_SPACING_EM: f32 = 0.42;

const _: () = assert!(VIEW_TOP + TOP_H + ROW_GAP + 54.0 <= WIDGETS_H - PAD + 0.5);

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

// ---- pure layout -----------------------------------------------------------------------------

pub fn calendar_rect() -> Rect {
    Rect {
        x: PAD,
        y: VIEW_TOP,
        w: CAL_W,
        h: TOP_H,
    }
}

pub fn bell_rect() -> Rect {
    let c = calendar_rect();
    Rect {
        x: c.x + c.w + 12.0,
        y: c.y + (TOP_H - BELL) * 0.5,
        w: BELL,
        h: BELL,
    }
}

pub fn stats_rect() -> Rect {
    let b = bell_rect();
    let x = b.x + b.w + 12.0;
    Rect {
        x,
        y: VIEW_TOP,
        w: CARD_W - PAD - x,
        h: TOP_H,
    }
}

/// Room for the date or the next event left of the clock, DIP.
const DATE_LINE_W: f32 = 270.0;

pub fn date_rect() -> Rect {
    Rect {
        x: PAD,
        y: VIEW_TOP + TOP_H + ROW_GAP,
        w: CARD_W - 2.0 * PAD,
        h: WIDGETS_H - PAD - (VIEW_TOP + TOP_H + ROW_GAP),
    }
}

/// A pointer target of the Widgets tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetsTarget {
    Reminder,
}

pub fn widgets_hit(p: (f32, f32)) -> Option<WidgetsTarget> {
    bell_rect().contains(p).then_some(WidgetsTarget::Reminder)
}

/// ISO 8601 week number of a date. Pure.
pub fn iso_week(year: i32, month: u8, day: u8) -> u32 {
    let ord = ordinal(year, month, day) as i32;
    let wd = weekday_mon1(year, month, day) as i32; // 1 = Monday
    let w = (ord - wd + 10) / 7;
    if w < 1 {
        weeks_in(year - 1)
    } else if w as u32 > weeks_in(year) {
        1
    } else {
        w as u32
    }
}

fn leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn ordinal(y: i32, m: u8, d: u8) -> u32 {
    const CUM: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let m = m.clamp(1, 12) as usize;
    CUM[m - 1] + u32::from(d) + u32::from(m > 2 && leap(y))
}

/// Weekday with Monday = 1 .. Sunday = 7 (Sakamoto). Pure.
fn weekday_mon1(y: i32, m: u8, d: u8) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = m.clamp(1, 12) as usize;
    let y = if m < 3 { y - 1 } else { y };
    let w = (y + y / 4 - y / 100 + y / 400 + T[m - 1] + i32::from(d)).rem_euclid(7);
    if w == 0 {
        7
    } else {
        w as u32
    }
}

fn weeks_in(y: i32) -> u32 {
    let p = |y: i32| (y + y / 4 - y / 100 + y / 400).rem_euclid(7);
    if p(y) == 4 || p(y - 1) == 3 {
        53
    } else {
        52
    }
}

/// The days of the week (Monday first) around a date, as day-of-month numbers, and the index of
/// the date itself. Pure.
pub fn week_of(year: i32, month: u8, day: u8) -> ([u8; WEEK], usize) {
    let today = weekday_mon1(year, month, day) as usize - 1;
    let mut out = [0u8; WEEK];
    for (i, o) in out.iter_mut().enumerate() {
        let off = i as i32 - today as i32;
        *o = add_days(year, month, day, off).2;
    }
    (out, today)
}

fn days_in(y: i32, m: u8) -> u8 {
    match m {
        2 if leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn add_days(mut y: i32, mut m: u8, d: u8, off: i32) -> (i32, u8, u8) {
    let mut d = i32::from(d) + off;
    while d < 1 {
        m = if m == 1 {
            y -= 1;
            12
        } else {
            m - 1
        };
        d += i32::from(days_in(y, m));
    }
    while d > i32::from(days_in(y, m)) {
        d -= i32::from(days_in(y, m));
        m = if m == 12 {
            y += 1;
            1
        } else {
            m + 1
        };
    }
    (y, m, d as u8)
}

/// Sparkline points for percentages (oldest first) in a `w` x `h` box, the newest at the right
/// edge. Pure.
pub fn spark_points(values: &[f32], w: f32, h: f32, slots: usize) -> Vec<(f32, f32)> {
    let slots = slots.max(2);
    let n = values.len().min(slots);
    let step = w / (slots - 1) as f32;
    values[values.len() - n..]
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = w - (n - 1 - i) as f32 * step;
            let y = h - (v.clamp(0.0, 100.0) / 100.0) * h;
            (x, y)
        })
        .collect()
}

/// Bytes per second as a short label. Pure.
pub fn rate_label(bps: f64) -> String {
    if bps >= 1e6 {
        format!("{:.1} MB/s", bps / 1e6)
    } else if bps >= 1e3 {
        format!("{:.0} KB/s", bps / 1e3)
    } else {
        format!("{bps:.0} B/s")
    }
}

// ---- visuals ---------------------------------------------------------------------------------

/// Text shaped with letter spacing (the date tile's weekday).
struct Spaced {
    visual: ShapeVisual,
    geometry: CompositionPathGeometry,
    text: String,
    size: (f32, f32),
}

impl Spaced {
    fn new(
        c: &Compositor,
        parent: &ContainerVisual,
        brush: &CompositionColorBrush,
    ) -> Result<Self> {
        let geometry = c.CreatePathGeometry()?;
        let shape = c.CreateSpriteShapeWithGeometry(&geometry)?;
        shape.SetFillBrush(brush)?;
        let visual = c.CreateShapeVisual()?;
        visual.Shapes()?.Append(&shape)?;
        parent.Children()?.InsertAtTop(&visual)?;
        Ok(Self {
            visual,
            geometry,
            text: String::new(),
            size: (0.0, 0.0),
        })
    }

    fn set(&mut self, shaper: &TextShaper, text: &str, x: f32, y: f32, s: f32) -> Result<()> {
        if self.text != text {
            let spacing = WEEKDAY_SPACING_EM * WEEKDAY_SIZE;
            let shaped = shaper.shape_spaced(
                text,
                LineStyle {
                    family: WEEKDAY_FAMILY,
                    size: WEEKDAY_SIZE,
                    weight: 600,
                    spacing,
                },
            )?;
            self.geometry.SetPath(&shaped.path)?;
            self.size = shaped.size;
            text.clone_into(&mut self.text);
        }
        self.visual
            .SetSize(v2((self.size.0 + 4.0) * s, (self.size.1 + 4.0) * s))?;
        self.visual.SetScale(Vector3 { X: s, Y: s, Z: 1.0 })?;
        self.visual.SetOffset(v3((x * s).round(), (y * s).round()))
    }
}

struct Spark {
    visual: ShapeVisual,
    geometry: CompositionPathGeometry,
}

pub struct WidgetsView {
    /// The widgets layout (hidden while the reminder field shows).
    pub root: ContainerVisual,
    shapes: ShapeVisual,
    tiles: [CompositionRoundedRectangleGeometry; 3],
    bell_disc: CompositionEllipseGeometry,
    bell: TextItem,
    numeral: TextItem,
    weekday: TextItem,
    month: TextItem,
    week_no: TextItem,
    week: Vec<TextItem>,
    today: CompositionEllipseGeometry,
    stat_labels: [TextItem; 3],
    stat_values: [TextItem; 3],
    sparks: [Spark; 3],
    temp_net: TextItem,
    date_weekday: Spaced,
    date_line: TextItem,
    date_time: TextItem,
    /// Today's date sits on the accent disc in a dark colour; the others in the secondary.
    on_accent: CompositionColorBrush,
    secondary: CompositionColorBrush,
    scale: f32,
}

impl WidgetsView {
    pub fn new(c: &Compositor, view: &ContainerVisual, roles: &RoleBrushes) -> Result<Self> {
        let root = c.CreateContainerVisual()?;
        view.Children()?.InsertAtTop(&root)?;
        let shapes = c.CreateShapeVisual()?;
        root.Children()?.InsertAtTop(&shapes)?;
        let tile = || -> Result<CompositionRoundedRectangleGeometry> {
            let g = c.CreateRoundedRectangleGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&roles.tile)?;
            shapes.Shapes()?.Append(&s)?;
            Ok(g)
        };
        let tiles = [tile()?, tile()?, tile()?];
        let disc = |brush: &CompositionColorBrush| -> Result<CompositionEllipseGeometry> {
            let g = c.CreateEllipseGeometry()?;
            let s: CompositionSpriteShape = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(brush)?;
            shapes.Shapes()?.Append(&s)?;
            Ok(g)
        };
        let bell_disc = disc(&roles.button)?;
        let today = disc(&roles.accent)?;
        let text =
            |brush: &CompositionColorBrush, style: Style| TextItem::new(c, &root, brush, style);
        let mut week = Vec::with_capacity(WEEK);
        for _ in 0..WEEK {
            week.push(text(&roles.text_secondary, SMALL)?);
        }
        let spark = || -> Result<Spark> {
            let geometry = c.CreatePathGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&geometry)?;
            s.SetStrokeBrush(&roles.accent)?;
            s.SetStrokeThickness(1.5)?;
            let visual = c.CreateShapeVisual()?;
            visual.Shapes()?.Append(&s)?;
            root.Children()?.InsertAtTop(&visual)?;
            Ok(Spark { visual, geometry })
        };
        Ok(Self {
            bell: text(&roles.text, styles::ICON)?,
            numeral: text(&roles.text, NUMERAL)?,
            weekday: text(&roles.accent, styles::TITLE)?,
            month: text(&roles.accent, styles::SECONDARY)?,
            week_no: text(&roles.text_secondary, SMALL)?,
            week,
            stat_labels: [
                text(&roles.text_secondary, SMALL)?,
                text(&roles.text_secondary, SMALL)?,
                text(&roles.text_secondary, SMALL)?,
            ],
            stat_values: [
                text(&roles.text, SMALL)?,
                text(&roles.text, SMALL)?,
                text(&roles.text, SMALL)?,
            ],
            sparks: [spark()?, spark()?, spark()?],
            temp_net: text(&roles.text_secondary, SMALL)?,
            date_weekday: Spaced::new(c, &root, &roles.text)?,
            date_line: text(&roles.text_secondary, styles::SECONDARY)?,
            date_time: text(&roles.text, NUMERAL)?,
            on_accent: c.CreateColorBrushWithColor(windows::UI::Color {
                A: 235,
                R: 16,
                G: 16,
                B: 16,
            })?,
            secondary: roles.text_secondary.clone(),
            root,
            shapes,
            tiles,
            bell_disc,
            today,
            scale: 1.0,
        })
    }

    pub fn rebuild(&mut self, shaper: &TextShaper, scale: f32) -> Result<()> {
        self.scale = scale;
        let s = scale;
        self.shapes.SetSize(v2(CARD_W * s, WIDGETS_H * s))?;
        for (g, r) in self
            .tiles
            .iter()
            .zip([calendar_rect(), stats_rect(), date_rect()])
        {
            g.SetOffset(v2(r.x * s, r.y * s))?;
            g.SetSize(v2(r.w * s, r.h * s))?;
            g.SetCornerRadius(v2(TILE_RADIUS * s, TILE_RADIUS * s))?;
        }
        let b = bell_rect();
        let (bx, by) = b.center();
        self.bell_disc.SetCenter(v2(bx * s, by * s))?;
        self.bell_disc
            .SetRadius(v2(BELL * 0.5 * s, BELL * 0.5 * s))?;
        self.bell.set(shaper, &BELL_GLYPH.to_string(), s)?;
        self.bell.center(bx, by, s)?;
        for (l, name) in self.stat_labels.iter_mut().zip(["CPU", "GPU", "RAM"]) {
            l.set(shaper, name, s)?;
        }
        let st = stats_rect();
        for (i, sp) in self.sparks.iter().enumerate() {
            sp.visual
                .SetSize(v2((SPARK_W + 4.0) * s, (SPARK_H + 4.0) * s))?;
            sp.visual.SetScale(Vector3 { X: s, Y: s, Z: 1.0 })?;
            sp.visual.SetOffset(v3(
                ((st.x + 44.0) * s).round(),
                ((st.y + 12.0 + i as f32 * 20.0) * s).round(),
            ))?;
        }
        Ok(())
    }

    /// Calendar and date tile for the local time `t`.
    pub fn set_date(
        &mut self,
        shaper: &TextShaper,
        t: &crate::modules::widgets::textclock::LocalTime,
        next: Option<&str>,
    ) -> Result<()> {
        use crate::modules::widgets::textclock::{format, Case};
        let s = self.scale;
        let c = calendar_rect();
        self.numeral.set(shaper, &t.day.to_string(), s)?;
        self.numeral.place(c.x + 12.0, c.y + 6.0, s)?;
        let nx = c.x + 18.0 + self.numeral.width();
        self.weekday
            .set(shaper, &format("{weekday}", t, Case::AsIs), s)?;
        self.weekday.place(nx, c.y + 10.0, s)?;
        self.month
            .set(shaper, &format("{month}", t, Case::AsIs), s)?;
        self.month.place(nx, c.y + 28.0, s)?;
        let wk = iso_week(i32::from(t.year), t.month, t.day);
        self.week_no.set(shaper, &format!("Week {wk}"), s)?;
        self.week_no.place(c.x + 12.0, c.y + 50.0, s)?;
        let (days, today) = week_of(i32::from(t.year), t.month, t.day);
        let cell = (c.w - 16.0) / WEEK as f32;
        for (i, (item, d)) in self.week.iter_mut().zip(days).enumerate() {
            item.set(shaper, &d.to_string(), s)?;
            item.set_brush(if i == today {
                &self.on_accent
            } else {
                &self.secondary
            })?;
            let cx = c.x + 8.0 + cell * (i as f32 + 0.5);
            item.center(cx, c.y + 80.0, s)?;
            if i == today {
                self.today.SetCenter(v2(cx * s, (c.y + 80.0) * s))?;
                self.today.SetRadius(v2(9.0 * s, 9.0 * s))?;
            }
        }
        let d = date_rect();
        self.date_weekday.set(
            shaper,
            &format("{weekday}", t, Case::Upper),
            d.x + 14.0,
            d.y + 7.0,
            s,
        )?;
        // The next event says more than the year does.
        let line = match next {
            Some(n) => n.to_owned(),
            None => format("{d} {month} {yyyy}", t, Case::AsIs),
        };
        self.date_line.set_max_width(DATE_LINE_W);
        self.date_line.set(shaper, &line, s)?;
        self.date_line.place(d.x + 14.0, d.y + 30.0, s)?;
        self.date_time
            .set(shaper, &format("{HH}:{min}", t, Case::AsIs), s)?;
        self.date_time.place(
            d.x + d.w - 14.0 - self.date_time.width(),
            d.y + (d.h - 40.0) * 0.5,
            s,
        )
    }

    /// The PC-stats tile from the sampler's history (oldest first).
    pub fn set_stats(
        &mut self,
        shaper: &TextShaper,
        history: &std::collections::VecDeque<Stats>,
    ) -> Result<()> {
        let s = self.scale;
        let st = stats_rect();
        let last = history.back().copied().unwrap_or_default();
        let pct = |v: Option<f32>| v.map_or_else(|| "--".to_owned(), |v| format!("{v:.0}%"));
        let values = [last.cpu, last.gpu, last.ram];
        let mut series: Vec<f32> = Vec::with_capacity(history.len());
        for (i, v) in values.iter().enumerate() {
            let y = st.y + 10.0 + i as f32 * 20.0;
            self.stat_labels[i].place(st.x + 10.0, y, s)?;
            self.stat_values[i].set(shaper, &pct(*v), s)?;
            self.stat_values[i].place(st.x + st.w - 10.0 - self.stat_values[i].width(), y, s)?;
            series.clear();
            series.extend(history.iter().map(|h| {
                match i {
                    0 => h.cpu,
                    1 => h.gpu,
                    _ => h.ram,
                }
                .unwrap_or(0.0)
            }));
            let pts = spark_points(&series, SPARK_W, SPARK_H, SPARK_SLOTS);
            let pts: Vec<(f32, f32)> = pts.iter().map(|(x, y)| (x + 2.0, y + 2.0)).collect();
            self.sparks[i].geometry.SetPath(&shaper.polyline(&pts)?)?;
        }
        let mut tail = String::new();
        if let Some(t) = last.gpu_temp {
            tail.push_str(&format!("GPU {t:.0}\u{00B0}C   "));
        }
        if let Some((down, up)) = last.net {
            tail.push_str(&format!(
                "\u{2193} {}  \u{2191} {}",
                rate_label(down),
                rate_label(up)
            ));
        }
        self.temp_net.set(shaper, &tail, s)?;
        self.temp_net.place(st.x + 10.0, st.y + 76.0, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_fit_the_card_and_the_bell_is_a_target() {
        let s = stats_rect();
        assert!(s.x + s.w <= CARD_W - PAD + 0.5 && s.w >= 150.0);
        let d = date_rect();
        assert!(d.y + d.h <= WIDGETS_H - PAD + 0.5 && d.h >= 50.0);
        assert!(bell_rect().w >= 28.0);
        assert_eq!(
            widgets_hit(bell_rect().center()),
            Some(WidgetsTarget::Reminder)
        );
        assert_eq!(widgets_hit(calendar_rect().center()), None);
    }

    #[test]
    fn iso_weeks_and_week_rows() {
        assert_eq!(iso_week(2026, 11, 17), 47);
        assert_eq!(iso_week(2021, 1, 3), 53, "belongs to 2020's last week");
        assert_eq!(iso_week(2024, 12, 30), 1, "belongs to 2025's first week");
        assert_eq!(iso_week(2026, 1, 1), 1);
        // 2026-11-17 is a Tuesday: Monday the 16th to Sunday the 22nd.
        assert_eq!(week_of(2026, 11, 17), ([16, 17, 18, 19, 20, 21, 22], 1));
        // Across a month and a year end.
        assert_eq!(week_of(2026, 1, 1), ([29, 30, 31, 1, 2, 3, 4], 3));
        assert_eq!(week_of(2028, 3, 1).0, [28, 29, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn sparkline_points_and_rates() {
        let p = spark_points(&[0.0, 50.0, 100.0], 70.0, 12.0, 8);
        assert_eq!(p.len(), 3);
        assert_eq!(p[2], (70.0, 0.0));
        assert_eq!(p[1], (60.0, 6.0));
        assert_eq!(p[0], (50.0, 12.0));
        let many: Vec<f32> = (0..50).map(|i| i as f32).collect();
        assert_eq!(spark_points(&many, 70.0, 12.0, 32).len(), 32);
        assert!(spark_points(&[], 70.0, 12.0, 32).is_empty());
        assert_eq!(rate_label(1_500_000.0), "1.5 MB/s");
        assert_eq!(rate_label(40_000.0), "40 KB/s");
        assert_eq!(rate_label(12.0), "12 B/s");
    }
}
