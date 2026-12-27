//! Desktop widgets other than the clocks (ARCHITECTURE Â§9.11): the nine kinds, their default
//! looks, the text each line shows and when it next changes. Pure: no clock, no OS, no drawing.
//!
//! A widget is a `TextClock` look (lines with font, size, weight, spacing, colour, case; anchor
//! and scale) plus its kind, so the desktop layer, the edit mode and the menu treat clocks and
//! widgets alike. Line templates take the clock's time tokens plus the widget tokens below; an
//! unknown token is shown as written.
//!
//! Widget tokens: {place} (world clock, weather) {temp} {hi} {lo} {sky} (weather)
//!                {range} (today's high / low) {bat} {power} (battery)
//!                {cpu} {gpu} {ram} {gtemp} {fps} (PC stats)
//!
//! Step 10a: every widget is a Bento card (render/bento.rs). The clock (its dot dial or LED
//! card), the battery, the Focus timer, World Time, the Photo, Weather, System Stats and the
//! Audio Visualizer (Dot-Matrix Bento Phase 2), Now Playing and Reminders draw their own face;
//! their lines keep only the colour and the 12 / 24 h choice.

use serde::{Deserialize, Serialize};

use super::textclock::{self, Align, Case, Line, LocalTime, Paint, Plate, Rgba, TextClock};
use super::zones::{self, Dst};

/// Widgets in settings.json: one per kind at most, so capped at the number of kinds.
pub const MAX_WIDGETS: usize = KINDS.len();
/// Place names come from settings.json: capped.
const MAX_PLACE_CHARS: usize = 32;
/// World clock rows: the World Time card has room for three (Stitch). settings.json may hold
/// more; the rest are dropped on load.
pub const MAX_ZONES: usize = 3;
/// The label of the row that shows this PC's time.
const LOCAL_PLACE: &str = "HOME";
/// Edge of the photo frame at scale 1, DIP: a 1x1 Bento card, edge to edge.
pub const PHOTO_DIP: f32 = 158.0;

/// The photo frame's picture from T2: `pixels` is `px` x `px` premultiplied BGRA, `day` the
/// (month, day) it was taken (EXIF), else the day its file was last written; `path` the file
/// it came from (never logged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub px: u32,
    pub pixels: Vec<u8>,
    pub day: Option<(u8, u8)>,
    pub path: std::path::PathBuf,
}

/// The Photo card's "Change every" choices, minutes (0: never by itself).
pub const PHOTO_EVERY: [u32; 4] = [0, 5, 30, 60];
pub const PHOTO_EVERY_LABELS: [&str; 4] = ["Off", "5 min", "30 min", "1 hour"];

/// The choice `min` is (settings.json is user-editable: anything else is Off). Pure.
pub fn photo_every_index(min: u32) -> usize {
    PHOTO_EVERY.iter().position(|&m| m == min).unwrap_or(0)
}

/// The slideshow's next picture: the one after `current` in `names` (file names already in
/// name order), wrapping to the first; the first when `current` is not among them (gone, or
/// nothing picked). None for an empty folder. Pure.
pub fn next_picture(names: &[String], current: Option<&str>) -> Option<usize> {
    if names.is_empty() {
        return None;
    }
    let at = current.and_then(|c| names.iter().position(|n| n.eq_ignore_ascii_case(c)));
    Some(at.map_or(0, |i| (i + 1) % names.len()))
}
/// A Bento card's surface opacity (its plate opacity).
pub const CARD_OPACITY: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Kind {
    /// The dot dial or the digital LED card (Dot-Matrix Bento, Phase 2).
    Clock,
    World,
    Weather,
    /// Replaces the to-do widget (settings.json "todo" loads as this).
    Reminders,
    Photo,
    Battery,
    /// The Focus timer card; replaces the Pomodoro ("pomodoro" loads as this).
    Timer,
    /// CPU, GPU and RAM rows with sparklines and the network rates (Step 7c-fix).
    Stats,
    /// Spectrum bars of what is playing (Step 7c). Appended: older settings files still load.
    Visualizer,
    /// Now Playing card (Step 10a).
    NowPlaying,
    /// This month as Stitch's dot matrix, reminders marked (Dot-Matrix Bento, Phase 2).
    Calendar,
}

pub const KINDS: [Kind; 11] = [
    Kind::Clock,
    Kind::World,
    Kind::Weather,
    Kind::Reminders,
    Kind::Photo,
    Kind::Battery,
    Kind::Timer,
    Kind::Stats,
    Kind::Visualizer,
    Kind::NowPlaying,
    Kind::Calendar,
];

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Kind::Clock => "clock",
            Kind::World => "world",
            Kind::Weather => "weather",
            Kind::Reminders => "reminders",
            Kind::Photo => "photo",
            Kind::Battery => "battery",
            Kind::Timer => "timer",
            Kind::Stats => "stats",
            Kind::Visualizer => "visualizer",
            Kind::NowPlaying => "nowplaying",
            Kind::Calendar => "calendar",
        }
    }

    /// Menu label.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Clock => "Clock",
            Kind::World => "World time",
            Kind::Weather => "Weather",
            Kind::Reminders => "Reminders",
            Kind::Photo => "Photo frame",
            Kind::Battery => "Battery",
            Kind::Timer => "Focus timer",
            Kind::Stats => "System stats",
            Kind::Visualizer => "Visualiser",
            Kind::NowPlaying => "Now playing",
            Kind::Calendar => "Calendar",
        }
    }

    /// Kinds whose card draws its own face instead of text lines.
    pub fn draws_face(self) -> bool {
        matches!(
            self,
            Kind::Timer | Kind::Reminders | Kind::NowPlaying | Kind::Calendar
        )
    }
}

impl From<String> for Kind {
    /// Lenient: an unknown kind is a clock, so one typo never discards the whole file. The two
    /// kinds Step 10a replaced load as their successors.
    fn from(s: String) -> Kind {
        let s = s.trim();
        if s.eq_ignore_ascii_case("todo") {
            return Kind::Reminders;
        }
        if s.eq_ignore_ascii_case("pomodoro") {
            return Kind::Timer;
        }
        KINDS
            .into_iter()
            .find(|k| k.id().eq_ignore_ascii_case(s))
            .unwrap_or(Kind::Clock)
    }
}

impl From<Kind> for String {
    fn from(k: Kind) -> String {
        k.id().to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "WidgetFile")]
pub struct Widget {
    pub kind: Kind,
    /// Lines, colours, anchor, scale, plate and lock; `enabled` is "pinned to the desktop".
    pub look: TextClock,
    /// World clock: its rows, at most `MAX_ZONES` (empty: the card's empty state).
    pub zones: Vec<Zone>,
    /// Weather: the place name shown.
    pub place: String,
    /// Clock: the dot dial (true) or the digital LED card. Its lines only keep the 12 / 24 h
    /// choice (Settings › Time format).
    pub analog: bool,
    /// Set once the widget has been moved onto the Bento card (Step 10a migration marker).
    pub bento: bool,
    /// System Stats: the view shown (the last one picked or clicked to).
    pub stats_view: StatsView,
}

impl Default for Widget {
    fn default() -> Self {
        Widget::new(Kind::Clock)
    }
}

/// One World clock row: a short place label ("NYC"), its standard offset and the summer time
/// rule it follows, or this PC's own time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Zone {
    pub place: String,
    /// Minutes east of UTC outside summer time.
    pub utc_offset_min: i32,
    pub dst: Dst,
    /// Follows this PC's clock (Windows' time zone and summer time); the offset is unused.
    pub local: bool,
}

/// A row as settings.json holds it: rows written by the first World Time build have no
/// `dst` and take the listed city's rule.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ZoneFile {
    place: String,
    utc_offset_min: i32,
    dst: Option<Dst>,
    local: bool,
}

impl From<ZoneFile> for Zone {
    fn from(f: ZoneFile) -> Zone {
        Zone {
            dst: f
                .dst
                .unwrap_or_else(|| zones::rule_of(&f.place, f.utc_offset_min)),
            place: f.place,
            utc_offset_min: f.utc_offset_min,
            local: f.local,
        }
    }
}

impl Zone {
    pub fn utc() -> Zone {
        Zone::new("UTC", 0)
    }

    /// The row that shows this PC's time.
    pub fn local() -> Zone {
        Zone {
            local: true,
            ..Zone::new(LOCAL_PLACE, 0)
        }
    }

    fn new(place: &str, utc_offset_min: i32) -> Zone {
        Zone {
            place: place.to_string(),
            utc_offset_min,
            dst: Dst::None,
            local: false,
        }
    }

    /// The rows of a new World clock (Stitch: NYC, LON, TYO).
    pub fn defaults() -> Vec<Zone> {
        ["NYC", "LON", "TYO"]
            .iter()
            .filter_map(|c| zones::pick(zones::pick_of(c)?))
            .collect()
    }

    /// "UTC", "UTC+9", "UTC-3:30": the label of a row that has no place name, and the list's
    /// offsets.
    pub fn offset_label(min: i32) -> String {
        let (h, m) = (min.abs() / 60, min.abs() % 60);
        let sign = if min < 0 { '-' } else { '+' };
        match (h, m) {
            (0, 0) => "UTC".to_string(),
            (_, 0) => format!("UTC{sign}{h}"),
            _ => format!("UTC{sign}{h}:{m:02}"),
        }
    }

    fn sanitise(&mut self) {
        self.utc_offset_min = self.utc_offset_min.clamp(-14 * 60, 14 * 60);
        self.place = self.place.trim().to_string();
        if self.place.is_empty() {
            self.place = if self.local {
                LOCAL_PLACE.to_string()
            } else {
                Zone::offset_label(self.utc_offset_min)
            };
        }
        if let Some((i, _)) = self.place.char_indices().nth(MAX_PLACE_CHARS) {
            self.place.truncate(i);
        }
    }
}

/// A widget as settings.json may hold it: before Step 7a the plate was `backdrop: bool` on the
/// widget; it is read once and becomes the look's plate (true: Dark, false: Clear). Before
/// Step 10a there was no `bento`: such a widget becomes a Dark card once (its place, size,
/// lock and pin are kept). The clock's retired `clock_style` and `second_hand` (Phase 2: one
/// LED card, seconds always shown) are ignored. Before the World Time card (Phase 2) the
/// world clock had one zone, `utc_offset_min` and `place`: without `zones` it becomes that
/// one row, unless it was the untouched "UTC" default (Stitch's three rows then).
#[derive(Deserialize)]
#[serde(default)]
struct WidgetFile {
    kind: Kind,
    /// None: the kind's own default look.
    look: Option<TextClock>,
    backdrop: Option<bool>,
    /// None: a file from before the zone list (or a new entry).
    zones: Option<Vec<ZoneFile>>,
    utc_offset_min: i32,
    place: String,
    analog: bool,
    bento: bool,
    stats_view: StatsView,
}

impl Default for WidgetFile {
    fn default() -> Self {
        let w = Widget::default();
        WidgetFile {
            kind: w.kind,
            look: None,
            backdrop: None,
            zones: None,
            utc_offset_min: 0,
            place: w.place,
            analog: true,
            // A file without the marker is from before Step 10a.
            bento: false,
            stats_view: StatsView::Cpu,
        }
    }
}

impl From<WidgetFile> for Widget {
    fn from(f: WidgetFile) -> Widget {
        let mut look = f.look.unwrap_or_else(|| Widget::new(f.kind).look);
        if f.backdrop == Some(true) {
            look.plate = Plate::Dark;
        }
        let untouched = |place: &str, off: i32| off == 0 && matches!(place.trim(), "" | "UTC");
        let (zones, place) = match (f.kind, f.zones) {
            // The first World Time build kept an untouched clock as one UTC row.
            (Kind::World, Some(z))
                if matches!(&z[..], [one] if one.dst.is_none() && !one.local
                    && untouched(&one.place, one.utc_offset_min)) =>
            {
                (Zone::defaults(), String::new())
            }
            (Kind::World, Some(z)) => (z.into_iter().map(Zone::from).collect(), String::new()),
            // The one zone of an older world clock; a bare or untouched one gets the defaults.
            (Kind::World, None) if !untouched(&f.place, f.utc_offset_min) => (
                vec![Zone {
                    dst: zones::rule_of(&f.place, f.utc_offset_min),
                    ..Zone::new(&f.place, f.utc_offset_min)
                }],
                String::new(),
            ),
            (Kind::World, None) => (Zone::defaults(), String::new()),
            (_, _) => (Vec::new(), f.place),
        };
        let mut w = Widget {
            kind: f.kind,
            look,
            zones,
            place,
            analog: f.analog,
            bento: f.bento,
            stats_view: f.stats_view,
        };
        if !w.bento {
            w.make_bento();
        }
        w
    }
}

/// The owner's clock look ("Neo"): one red, wide-spaced display face over small rounded lines.
const NEO_RED: Paint = Paint::Fixed(textclock::RED);
const ROUNDED: &str = "Quicksand";

fn line(template: &str, font: &str, size: f32, weight: u16, spacing_em: f32, case: Case) -> Line {
    Line {
        template: template.to_string(),
        font: font.to_string(),
        size,
        weight,
        spacing_em,
        paint: NEO_RED,
        opacity: 1.0,
        case,
        top: None,
    }
}

const WHITE: Rgba = Rgba {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};

/// An empty line: shows nothing, holds the colour of a graphic widget.
fn tint_line(paint: Paint) -> Line {
    Line {
        paint,
        ..line("", ROUNDED, 11.0, 500, 0.0, Case::AsIs)
    }
}

/// Line templates of the text-only PC-stats widget before Step 7c.
const OLD_STATS: [&str; 3] = [
    "System",
    "CPU {cpu}   GPU {gpu}",
    "RAM {ram}   {gtemp}   {fps}",
];

/// Bars on the System Stats card (Stitch's six).
pub const STATS_BARS: usize = 6;
/// Samples averaged into one bar: 10 s at the card's 2 s pace, so the six span a minute.
const BAR_SAMPLES: u8 = 5;
/// The lime line's average follows its metric with this weight per sample: about the last
/// 100 s at the card's pace, so a burst rises clearly above it (Stitch's High Load card).
const AVG_WEIGHT: f32 = 0.02;
/// A load at or above this shows the card's Peak state (CPU and GPU views); it goes back
/// below `PEAK_OFF`, so a load sitting near the line does not flip the layout every sample.
pub const PEAK_ON: f32 = 85.0;
const PEAK_OFF: f32 = 80.0;

/// What the System Stats card shows. A click on the card steps to the next; Settings and the
/// card's menu pick one. Saved with the widget ("cpu", "gpu", "ram", "net").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum StatsView {
    #[default]
    Cpu,
    Gpu,
    Ram,
    Net,
}

impl StatsView {
    pub const ALL: [StatsView; 4] = [
        StatsView::Cpu,
        StatsView::Gpu,
        StatsView::Ram,
        StatsView::Net,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn from_index(i: usize) -> StatsView {
        StatsView::ALL.get(i).copied().unwrap_or_default()
    }

    /// The click's step: CPU, GPU, RAM, Network, then CPU again.
    pub fn next(self) -> StatsView {
        StatsView::from_index((self.index() + 1) % StatsView::ALL.len())
    }

    /// Settings' segment and the menu's item.
    pub fn label(self) -> &'static str {
        match self {
            StatsView::Cpu => "CPU",
            StatsView::Gpu => "GPU",
            StatsView::Ram => "RAM",
            StatsView::Net => "Network",
        }
    }

    fn id(self) -> &'static str {
        match self {
            StatsView::Cpu => "cpu",
            StatsView::Gpu => "gpu",
            StatsView::Ram => "ram",
            StatsView::Net => "net",
        }
    }
}

impl From<String> for StatsView {
    fn from(s: String) -> StatsView {
        StatsView::ALL
            .into_iter()
            .find(|v| v.id() == s.trim())
            .unwrap_or_default()
    }
}

impl From<StatsView> for String {
    fn from(v: StatsView) -> String {
        v.id().to_owned()
    }
}

/// One metric's minute on the card: six bars (each the mean of a run of `BAR_SAMPLES`,
/// oldest first, the newest run still filling), its running average and, for a load, the
/// Peak state. Fixed size: nothing grows with the samples.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Series {
    bars: [Option<f32>; STATS_BARS],
    /// Sum and count of the newest run.
    sum: f32,
    n: u8,
    avg: Option<f32>,
    pub peak: bool,
}

impl Series {
    /// A load (percent: clamped, Peak followed) or a rate (bytes per second).
    fn push(&mut self, v: f32, load: bool) {
        let v = if load {
            v.clamp(0.0, 100.0)
        } else {
            v.max(0.0)
        };
        if self.n == BAR_SAMPLES {
            self.bars.rotate_left(1);
            (self.sum, self.n) = (0.0, 0);
        }
        self.sum += v;
        self.n += 1;
        self.bars[STATS_BARS - 1] = Some(self.sum / f32::from(self.n));
        self.avg = Some(self.avg.map_or(v, |a| a + (v - a) * AVG_WEIGHT));
        if load {
            self.peak = if v >= PEAK_ON {
                true
            } else if v < PEAK_OFF {
                false
            } else {
                self.peak
            };
        }
    }

    fn held(bars: [f32; STATS_BARS], avg: f32, load: bool) -> Series {
        Series {
            bars: bars.map(Some),
            sum: 0.0,
            n: BAR_SAMPLES,
            avg: Some(avg),
            peak: load && bars[STATS_BARS - 1] >= PEAK_ON,
        }
    }

    pub fn bars(&self) -> [Option<f32>; STATS_BARS] {
        self.bars
    }

    pub fn avg(&self) -> Option<f32> {
        self.avg
    }

    /// The highest bar of the minute.
    pub fn max(&self) -> Option<f32> {
        self.bars.iter().flatten().copied().reduce(f32::max)
    }
}

/// The System Stats card's view of the samples: the last one and a minute of each metric
/// (the Network view charts the download rate). Every view's history runs while the card can
/// be seen, so a click shows a full chart at once.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StatsHistory {
    pub last: Option<Stats>,
    pub cpu: Series,
    pub gpu: Series,
    pub ram: Series,
    pub net: Series,
}

impl StatsHistory {
    pub fn push(&mut self, s: Stats) {
        self.last = Some(s);
        let load = |series: &mut Series, v: Option<f32>| match v.filter(|v| v.is_finite()) {
            Some(v) => series.push(v, true),
            // A sample without the reading ends its Peak.
            None => series.peak = false,
        };
        load(&mut self.cpu, s.cpu);
        load(&mut self.gpu, s.gpu);
        load(&mut self.ram, s.ram);
        if let Some((down, _)) = s.net.filter(|(d, _)| d.is_finite()) {
            self.net.push(down as f32, false);
        }
    }

    /// The card cannot be seen (unpinned, under a fullscreen application) and the sampler
    /// stops for it: the minutes start again with the next sample; the last numbers stay up
    /// until then.
    pub fn pause(&mut self) {
        *self = StatsHistory {
            last: self.last,
            ..StatsHistory::default()
        };
    }

    /// A history held in memory (the bento demo's Stitch numbers, `bars` oldest first) for
    /// every view: the loads as percents, the download rate as `bars` x 25 KB/s.
    pub fn held(s: Stats, bars: [f32; STATS_BARS], avg: f32) -> StatsHistory {
        const RATE: f32 = 25_000.0;
        StatsHistory {
            last: Some(s),
            cpu: Series::held(bars, avg, true),
            gpu: Series::held(bars, avg, true),
            ram: Series::held(bars, avg, true),
            net: Series::held(bars.map(|b| b * RATE), avg * RATE, false),
        }
    }
}

/// The Network view's chart top for a minute peaking at `max` bytes per second: the next
/// 1-2-5 step, at least 10 KB/s so a quiet link is not scaled up to its noise. Pure.
pub fn rate_scale(max: f32) -> f32 {
    let mut step = 10_000.0f32;
    let mut i = 0;
    while step < max && step < 1e12 {
        step *= if i % 3 == 1 { 2.5 } else { 2.0 };
        i += 1;
    }
    step
}

/// A rate in at most four characters for the chart's scale: "512B", "84K", "1.2M", "12M".
/// Pure.
pub fn compact_rate(bps: f32) -> String {
    let bps = bps.max(0.0);
    if bps >= 9.95e6 {
        format!("{:.0}M", bps / 1e6)
    } else if bps >= 999.5e3 {
        let m = format!("{:.1}", bps / 1e6);
        format!("{}M", m.strip_suffix(".0").unwrap_or(&m))
    } else if bps >= 999.5 {
        format!("{:.0}K", bps / 1e3)
    } else {
        format!("{bps:.0}B")
    }
}

/// A rate as an LED value and its unit ("1.2", "MB/S"), for the Network view's readouts.
/// Pure.
pub fn rate_parts(bps: f64) -> (String, &'static str) {
    let bps = bps.max(0.0);
    if bps >= 1e6 {
        (format!("{:.1}", bps / 1e6), "MB/S")
    } else if bps >= 1e3 {
        (format!("{:.0}", bps / 1e3), "KB/S")
    } else {
        (format!("{bps:.0}"), "B/S")
    }
}

impl Widget {
    pub fn new(kind: Kind) -> Widget {
        use Case::{AsIs, Upper};
        let white = |l: Line| Line {
            paint: Paint::Fixed(WHITE),
            ..l
        };
        let (lines, gap): (Vec<Line>, f32) = match kind {
            // The card draws its face; the line keeps the 12-hour choice (the Stitch "01:20 AM").
            Kind::Clock => (
                vec![white(line("{hh}:{min}", ROUNDED, 46.0, 600, 0.02, AsIs))],
                0.0,
            ),
            Kind::World => (
                vec![
                    white(line("{place}", ROUNDED, 13.0, 700, 0.2, Upper)),
                    white(line("{HH}:{min}", ROUNDED, 40.0, 600, 0.02, AsIs)),
                    white(line("{wkd} {d} {mon}", ROUNDED, 11.0, 600, 0.2, Upper)),
                ],
                4.0,
            ),
            Kind::Weather => (
                vec![
                    white(line("{temp}", ROUNDED, 44.0, 600, 0.02, AsIs)),
                    white(line("{sky}", ROUNDED, 12.0, 600, 0.2, Upper)),
                    white(line("{range}   {place}", ROUNDED, 11.0, 600, 0.1, Upper)),
                ],
                4.0,
            ),
            Kind::Photo => (vec![line("", ROUNDED, 11.0, 500, 0.3, Upper)], 0.0),
            Kind::Battery => (
                vec![
                    white(line("{bat}", ROUNDED, 44.0, 600, 0.02, AsIs)),
                    white(line("{power}", ROUNDED, 12.0, 600, 0.2, Upper)),
                ],
                2.0,
            ),
            // The card draws its face (render/bento.rs); the empty line holds the colour.
            Kind::Timer | Kind::Reminders | Kind::NowPlaying | Kind::Calendar => {
                (vec![tint_line(Paint::Fixed(WHITE))], 0.0)
            }
            // The graphic is the cell (render/widget_layer.rs draws it); the one empty line
            // carries the colour the Settings wheel edits.
            Kind::Stats | Kind::Visualizer => (vec![tint_line(Paint::Fixed(WHITE))], 0.0),
        };
        // The Bento stack (modules/widgets/grid.rs): pinning everything lays the cards out in
        // one tidy column pair; the owner drags them where they like.
        let anchor = super::grid::home_anchor(kind);
        let plate = match kind {
            // The Stitch sheet's default clock (digital) and battery: on Crisp Matte White.
            Kind::Clock | Kind::Battery => Plate::White,
            // Stitch's high-impact Calendar dot matrix: on Soft Blush Pink.
            Kind::Calendar => Plate::Blush,
            _ => Plate::Dark,
        };
        Widget {
            kind,
            look: TextClock {
                enabled: true,
                lines,
                gap,
                line_spacing: 1.0,
                align: Align::Centre,
                anchor,
                scale: 1.0,
                shadow: false,
                plate,
                // A card's material is opaque by default.
                plate_opacity: CARD_OPACITY,
                locked: false,
            },
            zones: if kind == Kind::World {
                Zone::defaults()
            } else {
                Vec::new()
            },
            place: String::new(),
            analog: kind != Kind::Clock,
            bento: true,
            stats_view: StatsView::Cpu,
        }
    }

    /// Step 10a, once per widget from an older settings.json: the card replaces the plate (a
    /// Dark card at full surface opacity, no text shadow); the place, size, lock and pin
    /// stay. The Timer and Reminders take their new face's line; a text widget keeps its own
    /// lines and colours.
    fn make_bento(&mut self) {
        self.bento = true;
        let fresh = Widget::new(self.kind);
        self.look.plate = Plate::Dark;
        self.look.plate_opacity = CARD_OPACITY;
        self.look.shadow = false;
        if self.kind.draws_face() {
            self.look.lines = fresh.look.lines;
            self.look.gap = fresh.look.gap;
        }
    }

    /// Adds a World row, unless the card is full or already shows that place.
    pub fn add_zone(&mut self, z: Zone) {
        if self.zones.len() < MAX_ZONES && !self.zones.contains(&z) {
            self.zones.push(z);
        }
    }

    pub fn remove_zone(&mut self, i: usize) {
        if i < self.zones.len() {
            self.zones.remove(i);
        }
    }

    /// Brings every field into range. Called on anything read from settings.json.
    pub fn sanitise(&mut self) {
        // Step 7c: the text PC-stats widget became ring gauges. Its old default lines go; the
        // place, size, plate and lock stay, and a colour the owner picked carries over.
        if self.kind == Kind::Stats
            && self.look.lines.len() == OLD_STATS.len()
            && self
                .look
                .lines
                .iter()
                .zip(OLD_STATS)
                .all(|(l, t)| l.template == t)
        {
            let p = self.look.lines[1].paint;
            let paint = if p == NEO_RED { Paint::Fixed(WHITE) } else { p };
            self.look.lines = vec![tint_line(paint)];
            self.look.gap = 0.0;
        }
        // Step 7c-polish: white means "no colour of its own" (the CPU / GPU / RAM palette); a
        // ring card still in the old default red gets it too.
        if self.kind == Kind::Stats
            && self.look.lines.len() == 1
            && self.look.lines[0].paint == NEO_RED
        {
            self.look.lines[0].paint = Paint::Fixed(WHITE);
        }
        // Dot-Matrix Bento Phase 2: the top-edge wave became the Wide Slim card. A visualizer
        // still anchored on the top edge (no card's centre can be) takes the card's home,
        // Style and size; its pin and lock stay.
        if self.kind == Kind::Visualizer && self.look.anchor.fy <= 0.0 {
            let fresh = Widget::new(Kind::Visualizer).look;
            self.look.anchor = fresh.anchor;
            self.look.plate = fresh.plate;
            self.look.plate_opacity = fresh.plate_opacity;
            self.look.scale = fresh.scale;
            self.look.lines = fresh.lines;
            self.look.gap = fresh.gap;
        }

        self.look.sanitise();
        if self.kind == Kind::World {
            self.zones.truncate(MAX_ZONES);
            self.zones.iter_mut().for_each(Zone::sanitise);
        } else {
            self.zones.clear();
        }
        if let Some((i, _)) = self.place.char_indices().nth(MAX_PLACE_CHARS) {
            self.place.truncate(i);
        }
    }

    /// The photo frame's picture edge at the widget's scale, DIP (0 for other kinds).
    pub fn photo_dip(&self) -> f32 {
        if self.kind == Kind::Photo {
            PHOTO_DIP
        } else {
            0.0
        }
    }
}

/// Keeps one widget per kind, in settings order. Pure.
pub fn sanitise_all(ws: &mut Vec<Widget>) {
    let mut seen = Vec::with_capacity(MAX_WIDGETS);
    ws.retain(|w| {
        let fresh = !seen.contains(&w.kind);
        seen.push(w.kind);
        fresh
    });
    ws.truncate(MAX_WIDGETS);
    ws.iter_mut().for_each(Widget::sanitise);
}

/// Pins or unpins `kind`: an existing entry keeps its look; a new one gets the default look.
/// Returns the entry's index. Pure.
pub fn toggle_pin(ws: &mut Vec<Widget>, kind: Kind) -> usize {
    match ws.iter().position(|w| w.kind == kind) {
        Some(i) => {
            ws[i].look.enabled = !ws[i].look.enabled;
            i
        }
        None => {
            ws.push(Widget::new(kind));
            ws.len() - 1
        }
    }
}

/// One telemetry sample (platform/telemetry.rs), in display units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stats {
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    pub ram: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub fps: Option<f32>,
    /// Network bytes per second (down, up).
    pub net: Option<(f64, f64)>,
    /// Threads on the PC (GetPerformanceInfo), only while a phone shows Pilox Remote's System
    /// tab.
    pub threads: Option<u32>,
}

/// Days after today on the Weather card (Stitch's six-day row).
pub const FORECAST_DAYS: usize = 6;

/// One forecast day: its weekday (0 = Sunday), WMO code, high and low (degrees C).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Day {
    pub weekday: u8,
    pub code: u8,
    pub hi: f32,
    pub lo: f32,
}

/// The weather from Open-Meteo, degrees C: now, today's range and the next six days.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherNow {
    pub temp: f32,
    pub code: u8,
    pub hi: f32,
    pub lo: f32,
    pub days: [Day; FORECAST_DAYS],
}

/// What the sky is doing: the groups the Weather card has a glyph for (WMO codes folded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sky {
    Clear,
    Partly,
    Cloudy,
    Rain,
    Storm,
    Snow,
    Fog,
}

/// Everything the widget tokens can show. Built by the app for one update.
#[derive(Debug, Clone, Default)]
pub struct Data<'a> {
    pub battery: Option<(u8, bool)>,
    pub stats: Option<Stats>,
    pub weather: Option<WeatherNow>,
    /// Why there is no weather: "Weather off", "Set a place".
    pub weather_note: &'a str,
}

/// Wall-clock time `offset_min` minutes east of UTC, from the UTC time. Pure.
pub fn shifted(utc: &LocalTime, offset_min: i32) -> LocalTime {
    // Days since 1970-01-01 of the civil date (Howard Hinnant's algorithm), then back.
    let days = days_from_civil(i64::from(utc.year), utc.month, utc.day);
    let mins =
        days * 1440 + i64::from(utc.hour) * 60 + i64::from(utc.minute) + i64::from(offset_min);
    let day = mins.div_euclid(1440);
    let rest = mins.rem_euclid(1440);
    let (y, m, d) = civil_from_days(day);
    LocalTime {
        year: y as u16,
        month: m,
        day: d,
        // 1970-01-01 was a Thursday (4).
        weekday: (day + 4).rem_euclid(7) as u8,
        hour: (rest / 60) as u8,
        minute: (rest % 60) as u8,
        second: utc.second,
        millis: utc.millis,
    }
}

pub(super) fn days_from_civil(y: i64, m: u8, d: u8) -> i64 {
    let m = i64::from(m.clamp(1, 12));
    let d = i64::from(d.clamp(1, 31));
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(super) fn civil_from_days(z: i64) -> (i64, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// WMO weather interpretation code as a short label ("Partly cloudy"). Pure.
pub fn sky(code: u8) -> &'static str {
    match code {
        0 => "Clear",
        1 => "Mostly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51..=57 => "Drizzle",
        61..=67 => "Rain",
        71..=77 => "Snow",
        80..=82 => "Showers",
        85 | 86 => "Snow showers",
        95..=99 => "Thunderstorm",
        _ => "",
    }
}

/// The glyph group of a WMO code; an unknown code draws as cloud. Pure.
pub fn sky_of(code: u8) -> Sky {
    match code {
        0 | 1 => Sky::Clear,
        2 => Sky::Partly,
        45 | 48 => Sky::Fog,
        51..=67 | 80..=82 => Sky::Rain,
        71..=77 | 85 | 86 => Sky::Snow,
        95..=99 => Sky::Storm,
        _ => Sky::Cloudy,
    }
}

/// A temperature in degrees C as the card shows it ("30°"), in Fahrenheit when `fahrenheit`
/// (converted here, so switching needs no new request). Never "-0°". Pure.
pub fn temp_text(celsius: f32, fahrenheit: bool) -> String {
    let v = if fahrenheit {
        celsius * 9.0 / 5.0 + 32.0
    } else {
        celsius
    };
    let v = v.round();
    deg(if v == 0.0 { 0.0 } else { v })
}

/// A forecast column's weekday ("WED"; 0 = Sunday). Pure.
pub fn weekday_short(weekday: u8) -> &'static str {
    ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"][usize::from(weekday % 7)]
}

/// A place with no name, as the Weather card titles it: "28.61°N 77.21°E". Pure.
pub fn coords_label(lat: f32, lon: f32) -> String {
    let ns = if lat < 0.0 { 'S' } else { 'N' };
    let ew = if lon < 0.0 { 'W' } else { 'E' };
    format!("{:.2}\u{00B0}{ns} {:.2}\u{00B0}{ew}", lat.abs(), lon.abs())
}

/// Weekday (0 = Sunday) of an ISO date ("2026-12-05"). Pure.
fn iso_weekday(date: &str) -> Option<u8> {
    let mut it = date.splitn(3, '-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: u8 = it.next()?.parse().ok()?;
    let d: u8 = it.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // 1970-01-01 was a Thursday (4).
    Some((days_from_civil(y, m, d) + 4).rem_euclid(7) as u8)
}

/// Parses an Open-Meteo forecast response: the current temperature and code, today's range
/// and the next `FORECAST_DAYS` days. Pure; None for anything unexpected, a short answer
/// included (the card never shows a partial row).
pub fn parse_weather(json: &[u8]) -> Option<WeatherNow> {
    let v: serde_json::Value = serde_json::from_slice(json).ok()?;
    let cur = v.get("current")?;
    let daily = v.get("daily")?;
    let num = |k: &str, i: usize| Some(daily.get(k)?.get(i)?.as_f64()? as f32);
    let code = |x: &serde_json::Value| Some(x.as_u64()?.min(255) as u8);
    let day = |i: usize| -> Option<Day> {
        Some(Day {
            weekday: iso_weekday(daily.get("time")?.get(i)?.as_str()?)?,
            code: code(daily.get("weather_code")?.get(i)?)?,
            hi: num("temperature_2m_max", i)?,
            lo: num("temperature_2m_min", i)?,
        })
    };
    let mut days = [Day::default(); FORECAST_DAYS];
    for (i, d) in days.iter_mut().enumerate() {
        *d = day(i + 1)?;
    }
    Some(WeatherNow {
        temp: cur.get("temperature_2m")?.as_f64()? as f32,
        code: code(cur.get("weather_code")?)?,
        hi: num("temperature_2m_max", 0)?,
        lo: num("temperature_2m_min", 0)?,
        days,
    })
}

/// The forecast URL for a place: today and the next six days. Only latitude and longitude
/// leave the PC.
pub fn weather_url(lat: f32, lon: f32) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.2}&longitude={lon:.2}\
         &current=temperature_2m,weather_code\
         &daily=weather_code,temperature_2m_max,temperature_2m_min\
         &timezone=auto&forecast_days={}",
        FORECAST_DAYS + 1
    )
}

/// A phrase typed into the reminder field that starts with "todo" or "to-do" is a to-do item:
/// returns its text. Pure.
pub fn todo_text(phrase: &str) -> Option<&str> {
    let p = phrase.trim_start();
    for prefix in ["to-do ", "todo ", "to-do:", "todo:"] {
        if p.len() >= prefix.len() && p[..prefix.len()].eq_ignore_ascii_case(prefix) {
            let rest = p[prefix.len()..].trim();
            return (!rest.is_empty()).then_some(rest);
        }
    }
    None
}

fn pct(v: Option<f32>) -> String {
    v.map_or_else(
        || "--".to_string(),
        |v| format!("{:.0}%", v.clamp(0.0, 100.0)),
    )
}

fn deg(v: f32) -> String {
    format!("{:.0}\u{00B0}", v)
}

/// `s` cut to `max` characters with an ellipsis. Pure.
pub fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}\u{2026}", s[..i].trim_end()),
        None => s.to_string(),
    }
}

/// Value of a widget token, None when `name` is not one.
fn token(name: &str, w: &Widget, d: &Data) -> Option<String> {
    Some(match name.to_ascii_lowercase().as_str() {
        // The world clock's text lines (no longer drawn: the card has its rows) name its
        // first row.
        "place" if w.kind == Kind::World => w
            .zones
            .first()
            .map_or_else(String::new, |z| z.place.clone()),
        "place" => w.place.clone(),
        "temp" => d.weather.map_or_else(|| "--".to_string(), |x| deg(x.temp)),
        "hi" => d.weather.map_or_else(String::new, |x| deg(x.hi)),
        "lo" => d.weather.map_or_else(String::new, |x| deg(x.lo)),
        "range" => d
            .weather
            .map_or_else(String::new, |x| format!("{} / {}", deg(x.hi), deg(x.lo))),
        "sky" => d
            .weather
            .map_or_else(|| d.weather_note.to_string(), |x| sky(x.code).to_string()),
        "bat" => d
            .battery
            .map_or_else(|| "AC".to_string(), |(p, _)| format!("{p}%")),
        "power" => match d.battery {
            Some((_, true)) => "Charging".to_string(),
            Some((_, false)) => "On battery".to_string(),
            None => "No battery".to_string(),
        },
        "cpu" => pct(d.stats.and_then(|s| s.cpu)),
        "gpu" => pct(d.stats.and_then(|s| s.gpu)),
        "ram" => pct(d.stats.and_then(|s| s.ram)),
        "gtemp" => d
            .stats
            .and_then(|s| s.gpu_temp)
            .map_or_else(String::new, deg),
        "fps" => d
            .stats
            .and_then(|s| s.fps)
            .map_or_else(String::new, |f| format!("{f:.0} FPS")),
        _ => return None,
    })
}

/// Replaces the widget tokens of an already time-formatted line; the line's case applies to
/// the inserted values too. Pure.
pub fn fill(formatted: &str, case: Case, w: &Widget, d: &Data) -> String {
    let mut out = String::with_capacity(formatted.len() + 16);
    let mut rest = formatted;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        match token(&after[..close], w, d) {
            Some(v) => out.push_str(&match case {
                Case::AsIs => v,
                Case::Upper => v.to_uppercase(),
                Case::Lower => v.to_lowercase(),
            }),
            None => out.push_str(&rest[open..open + close + 2]),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out.trim_end().to_string()
}

/// The text of every line of a widget at `local` (and `utc` for the world clock). Pure.
pub fn texts(w: &Widget, local: &LocalTime, utc: &LocalTime, d: &Data) -> Vec<String> {
    let t = if w.kind == Kind::World {
        w.zones.first().map_or(*utc, |z| zone_now(z, local, utc))
    } else {
        *local
    };
    w.look
        .lines
        .iter()
        .map(|l| fill(&textclock::format(&l.template, &t, l.case), l.case, w, d))
        .collect()
}

/// The digital clock card's texts at `t`: the time ("01:20", or "13:20" in 24-hour time), the
/// date ("FRI, 04 DEC") and AM / PM (empty in 24-hour time). Pure.
pub fn clock_texts(t: &LocalTime, twelve: bool) -> [String; 3] {
    let (time, meridiem) = if twelve {
        ("{hh}:{min}", "{ampm}")
    } else {
        ("{HH}:{min}", "")
    };
    [
        textclock::format(time, t, Case::AsIs),
        textclock::format("{wkd}, {dd} {mon}", t, Case::Upper),
        textclock::format(meridiem, t, Case::Upper),
    ]
}

/// The Photo card's badge date ("DEC 04") of a (month, day). Pure.
pub fn photo_date((month, day): (u8, u8)) -> String {
    let t = LocalTime {
        year: 2000,
        month,
        day,
        weekday: 0,
        hour: 0,
        minute: 0,
        second: 0,
        millis: 0,
    };
    textclock::format("{mon} {dd}", &t, Case::Upper)
}

/// Zone `z`'s wall-clock time: `local` for this PC's row, else `utc` shifted by its offset
/// and summer hour. Pure.
pub fn zone_now(z: &Zone, local: &LocalTime, utc: &LocalTime) -> LocalTime {
    if z.local {
        return *local;
    }
    let summer = zones::summer(z.dst, z.utc_offset_min, utc);
    shifted(utc, z.utc_offset_min + if summer { 60 } else { 0 })
}

/// A World Time row: zone `z`'s time ("02:50"; the card has no AM / PM, so 12-hour time is
/// "04:50" for 16:50) and whether it is night there (18:00 to 05:59). Pure.
pub fn zone_time(z: &Zone, local: &LocalTime, utc: &LocalTime, twelve: bool) -> (String, bool) {
    let t = zone_now(z, local, utc);
    let template = if twelve { "{hh}:{min}" } else { "{HH}:{min}" };
    (
        textclock::format(template, &t, Case::AsIs),
        !(6..18).contains(&t.hour),
    )
}

/// Milliseconds until a widget's text next changes by the passing of time, None when only
/// an event changes it (battery, weather, PC stats, photo, Now Playing: its ring and scrubber
/// are DWM animations and its lyric line has its own timer). Pure.
/// The Calendar and Reminders turn at local midnight (a new day's column and dots; yesterday's
/// ticked rows leave the list).
/// The clock and the World Time card change at each minute boundary (the clock's seconds are
/// DWM animations; every zone offset is whole minutes, so all rows turn together); the
/// Focus timer passes its own wake (`own`, None while idle).
pub fn next_change_ms(w: &Widget, local: &LocalTime, own: Option<u32>) -> Option<u32> {
    match w.kind {
        Kind::Clock | Kind::World => Some(textclock::ms_to_next_change(local, false)),
        Kind::Calendar | Kind::Reminders => Some(super::calendar::ms_to_midnight(local)),
        Kind::Timer => own,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::widgets::textclock::Anchor;

    const T: LocalTime = LocalTime {
        year: 2026,
        month: 11,
        day: 17,
        weekday: 2,
        hour: 23,
        minute: 41,
        second: 30,
        millis: 0,
    };

    #[test]
    fn every_kind_has_a_sane_default_look() {
        for k in KINDS {
            let mut w = Widget::new(k);
            let before = w.clone();
            w.sanitise();
            assert_eq!(w, before, "{k:?}");
            assert!(w.look.enabled && w.look.lines.len() <= textclock::MAX_LINES);
            assert_eq!(Kind::from(k.id().to_string()), k);
        }
        assert_eq!(Kind::from("nonsense".to_string()), Kind::Clock);
        assert_eq!(Widget::new(Kind::Photo).photo_dip(), PHOTO_DIP);
        assert_eq!(photo_date((12, 4)), "DEC 04");
        assert_eq!(photo_date((1, 31)), "JAN 31");
        assert_eq!(Widget::new(Kind::Reminders).photo_dip(), 0.0);
    }

    #[test]
    fn stats_history_bars_average_and_peak() {
        let at = |cpu: f32| Stats {
            cpu: Some(cpu),
            ..Stats::default()
        };
        let whole = |b: [Option<f32>; STATS_BARS]| b.map(|v| v.map(|v| v.round() as u8));
        let mut h = StatsHistory::default();
        assert_eq!(h.cpu.bars(), [None; STATS_BARS]);
        assert_eq!(h.cpu.avg(), None);
        // The newest bar is its run's mean so far; the average starts at the first sample.
        h.push(at(10.0));
        h.push(at(20.0));
        assert_eq!(
            whole(h.cpu.bars()),
            [None, None, None, None, None, Some(15)]
        );
        assert_eq!(h.cpu.avg().map(f32::round), Some(10.0));
        for _ in 0..3 {
            h.push(at(30.0));
        }
        assert_eq!(whole(h.cpu.bars())[5], Some(24), "a full run: (10+20+90)/5");
        // The sixth sample opens a new run: the bars shift left.
        h.push(at(50.0));
        assert_eq!(whole(h.cpu.bars())[4..], [Some(24), Some(50)]);
        // A burst rises above the slow average.
        for _ in 0..5 {
            h.push(at(95.0));
        }
        assert_eq!(whole(h.cpu.bars())[5], Some(95));
        assert_eq!(h.cpu.max(), Some(95.0));
        assert!(h.cpu.avg().unwrap() < 40.0, "{:?}", h.cpu.avg());
        // Peak from 85 %, kept down to 80 %, gone below it; a sample without CPU ends it.
        assert!(h.cpu.peak);
        h.push(at(82.0));
        assert!(h.cpu.peak, "kept between the two lines");
        h.push(at(79.0));
        assert!(!h.cpu.peak);
        h.push(at(84.0));
        assert!(!h.cpu.peak, "not entered below 85 %");
        h.push(at(85.0));
        assert!(h.cpu.peak);
        h.push(Stats::default());
        assert!(!h.cpu.peak);
        assert_eq!(h.last, Some(Stats::default()));
        // Garbage is clamped, never a bar past 100 %.
        h.push(at(250.0));
        assert!(h.cpu.max().unwrap() <= 100.0);
        // Every metric keeps its own minute; the Network view charts the download rate.
        h.push(Stats {
            gpu: Some(41.0),
            ram: Some(68.0),
            net: Some((2_000_000.0, 50_000.0)),
            ..Stats::default()
        });
        assert_eq!(h.gpu.max(), Some(41.0));
        assert_eq!(h.ram.avg(), Some(68.0));
        assert_eq!(h.net.max(), Some(2_000_000.0));
        assert!(!h.net.peak, "a rate has no Peak");
        // Paused: the minutes start again, the last numbers stay.
        h.push(at(90.0));
        h.pause();
        assert_eq!((h.cpu, h.net), (Series::default(), Series::default()));
        assert_eq!(h.last, Some(at(90.0)));
        let held = StatsHistory::held(at(94.0), [64.0, 72.0, 80.0, 94.0, 86.0, 92.0], 56.0);
        assert!(held.cpu.peak && held.gpu.peak);
        assert_eq!(held.cpu.avg(), Some(56.0));
        assert_eq!(held.net.max(), Some(94.0 * 25_000.0));
        assert!(!held.net.peak);
    }

    #[test]
    fn stats_views_cycle_load_and_save() {
        use StatsView::*;
        assert_eq!(
            [Cpu.next(), Gpu.next(), Ram.next(), Net.next()],
            [Gpu, Ram, Net, Cpu]
        );
        assert_eq!(StatsView::from_index(9), Cpu);
        assert_eq!(StatsView::from(" net ".to_string()), Net);
        assert_eq!(StatsView::from("nonsense".to_string()), Cpu);
        assert_eq!(String::from(Gpu), "gpu");
        // Saved with the widget; a file from before the views loads as CPU.
        let mut w = Widget::new(Kind::Stats);
        w.stats_view = Ram;
        let json = serde_json::to_string(&w).unwrap();
        let back: Widget = serde_json::from_str(&json).unwrap();
        assert_eq!(back.stats_view, Ram);
        let old: Widget = serde_json::from_str(r#"{"kind":"stats","bento":true}"#).unwrap();
        assert_eq!(old.stats_view, Cpu);
    }

    #[test]
    fn slideshow_steps_by_name_and_wraps() {
        let names: Vec<String> = ["a.jpg", "b.png", "c.jpg"].map(String::from).to_vec();
        assert_eq!(next_picture(&names, Some("a.jpg")), Some(1));
        assert_eq!(next_picture(&names, Some("B.PNG")), Some(2), "case ignored");
        assert_eq!(next_picture(&names, Some("c.jpg")), Some(0), "wraps");
        assert_eq!(next_picture(&names, Some("gone.jpg")), Some(0));
        assert_eq!(next_picture(&names, None), Some(0));
        assert_eq!(next_picture(&[], Some("a.jpg")), None);
        assert_eq!(photo_every_index(30), 2);
        assert_eq!(photo_every_index(7), 0, "anything else is Off");
        assert_eq!(PHOTO_EVERY.len(), PHOTO_EVERY_LABELS.len());
    }

    #[test]
    fn network_scale_and_labels() {
        assert_eq!(
            rate_scale(0.0),
            10_000.0,
            "a quiet link keeps a 10 KB/s top"
        );
        assert_eq!(rate_scale(15_000.0), 20_000.0);
        assert_eq!(rate_scale(30_000.0), 50_000.0);
        assert_eq!(rate_scale(1_200_000.0), 2_000_000.0);
        assert_eq!(rate_scale(2_000_000.0), 2_000_000.0);
        assert_eq!(compact_rate(512.0), "512B");
        assert_eq!(compact_rate(84_000.0), "84K");
        assert_eq!(compact_rate(1_000_000.0), "1M");
        assert_eq!(compact_rate(1_240_000.0), "1.2M");
        assert_eq!(compact_rate(12_400_000.0), "12M");
        for v in [0.0, 999.0, 999_999.0, 9_999_999.0, 999_000_000.0] {
            assert!(compact_rate(v).len() <= 4, "{v}: {}", compact_rate(v));
        }
        assert_eq!(rate_parts(1_200_000.0), ("1.2".to_owned(), "MB/S"));
        assert_eq!(rate_parts(84_000.0), ("84".to_owned(), "KB/S"));
        assert_eq!(rate_parts(489.0), ("489".to_owned(), "B/S"));
    }

    #[test]
    fn tokens_fill_from_the_data() {
        let d = Data {
            battery: Some((64, false)),
            stats: Some(Stats {
                cpu: Some(12.4),
                gpu: None,
                ram: Some(55.0),
                gpu_temp: Some(61.0),
                fps: None,
                net: None,
                threads: None,
            }),
            weather: Some(WeatherNow {
                temp: 7.6,
                code: 61,
                hi: 9.0,
                lo: 2.4,
                days: [Day::default(); FORECAST_DAYS],
            }),
            weather_note: "",
        };
        let one = |k: Kind| texts(&Widget::new(k), &T, &T, &d);
        assert_eq!(
            one(Kind::Clock),
            ["11:41"],
            "the line keeps the 12-hour choice"
        );
        assert_eq!(one(Kind::Battery), ["64%", "ON BATTERY"]);
        assert_eq!(one(Kind::Timer), [""], "the card draws the face");
        assert_eq!(one(Kind::NowPlaying), [""]);
        assert_eq!(one(Kind::Stats), [""], "the card is the widget");
        assert_eq!(one(Kind::Visualizer), [""]);
        assert_eq!(
            one(Kind::Weather),
            ["8\u{00B0}", "RAIN", "9\u{00B0} / 2\u{00B0}"]
        );
        let empty = Data::default();

        assert_eq!(
            texts(&Widget::new(Kind::Battery), &T, &T, &empty),
            ["AC", "NO BATTERY"]
        );
        let off = Data {
            weather_note: "Weather off",
            ..Data::default()
        };
        assert_eq!(
            texts(&Widget::new(Kind::Weather), &T, &T, &off),
            ["--", "WEATHER OFF", ""]
        );
        assert_eq!(texts(&Widget::new(Kind::Photo), &T, &T, &off), [""]);
    }

    #[test]
    fn world_clock_shifts_across_midnight_and_years() {
        let mut w = Widget::new(Kind::World);
        w.zones = vec![Zone::new("Tokyo", 9 * 60)];
        let utc = LocalTime {
            year: 2026,
            month: 12,
            day: 31,
            weekday: 4,
            hour: 20,
            minute: 5,
            ..T
        };
        assert_eq!(
            texts(&w, &T, &utc, &Data::default()),
            ["TOKYO", "05:05", "FRI 1 JAN"]
        );
        let back = shifted(&utc, -21 * 60);
        assert_eq!((back.day, back.hour, back.weekday), (30, 23, 3));
        let leap = shifted(
            &LocalTime {
                year: 2028,
                month: 2,
                day: 28,
                hour: 23,
                minute: 30,
                ..T
            },
            60,
        );
        assert_eq!((leap.month, leap.day, leap.hour), (2, 29, 0));
    }

    #[test]
    fn weather_parses_open_meteo_and_maps_codes() {
        // 2026-12-05 is a Saturday: the six days after it run SUN to FRI.
        let json =
            br#"{"current":{"time":"2026-12-05T13:30","temperature_2m":29.6,"weather_code":2},
            "daily":{"time":["2026-12-05","2026-12-06","2026-12-07","2026-12-08","2026-12-09",
            "2026-12-10","2026-12-11"],"weather_code":[2,0,3,61,95,71,45],
            "temperature_2m_max":[35.2,31,29,28,30,27,29],
            "temperature_2m_min":[16.4,17,15,14,16,14,-0.4]}}"#;
        let w = parse_weather(json).expect("a full answer parses");
        assert_eq!((w.temp, w.code, w.hi, w.lo), (29.6, 2, 35.2, 16.4));
        let weekdays: Vec<u8> = w.days.iter().map(|d| d.weekday).collect();
        assert_eq!(weekdays, [0, 1, 2, 3, 4, 5]);
        assert_eq!(
            w.days[5],
            Day {
                weekday: 5,
                code: 45,
                hi: 29.0,
                lo: -0.4
            }
        );
        // A short answer (one day, as the old request asked) or a missing field is no answer.
        let short = br#"{"current":{"temperature_2m":4.2,"weather_code":3},
            "daily":{"time":["2026-11-17"],"weather_code":[3],
            "temperature_2m_max":[6.1],"temperature_2m_min":[-0.4]}}"#;
        assert_eq!(parse_weather(short), None);
        assert_eq!(parse_weather(&json[..json.len() - 3]), None);
        assert_eq!(parse_weather(b"{}"), None);
        assert_eq!(parse_weather(b"not json"), None);
        assert_eq!(iso_weekday("1970-01-01"), Some(4));
        assert_eq!(iso_weekday("2026-13-01"), None);
        assert_eq!(sky(0), "Clear");
        assert_eq!(sky(2), "Partly cloudy");
        assert_eq!(sky(95), "Thunderstorm");
        assert_eq!(sky(200), "");
        let groups: Vec<Sky> = [0, 1, 2, 3, 45, 53, 66, 81, 73, 86, 96, 200]
            .into_iter()
            .map(sky_of)
            .collect();
        use Sky::*;
        assert_eq!(
            groups,
            [Clear, Clear, Partly, Cloudy, Fog, Rain, Rain, Rain, Snow, Snow, Storm, Cloudy]
        );
        assert_eq!(temp_text(29.6, false), "30\u{00B0}");
        assert_eq!(temp_text(-0.4, false), "0\u{00B0}", "never -0");
        assert_eq!(temp_text(-12.6, false), "-13\u{00B0}");
        assert_eq!(temp_text(30.0, true), "86\u{00B0}");
        assert_eq!(temp_text(-17.8, true), "0\u{00B0}");
        assert_eq!(weekday_short(3), "WED");
        assert_eq!(weekday_short(7), "SUN");
        assert_eq!(
            coords_label(28.6139, 77.209),
            "28.61\u{00B0}N 77.21\u{00B0}E"
        );
        assert_eq!(coords_label(-33.87, -70.6), "33.87\u{00B0}S 70.60\u{00B0}W");
        let url = weather_url(51.507, -0.128);
        assert!(url
            .starts_with("https://api.open-meteo.com/v1/forecast?latitude=51.51&longitude=-0.13&"));
        assert!(url.contains("&daily=weather_code,") && url.ends_with("&forecast_days=7"));
    }

    #[test]
    fn todo_phrases_and_pinning() {
        assert_eq!(todo_text("todo buy milk"), Some("buy milk"));
        assert_eq!(todo_text("  To-Do: call mum "), Some("call mum"));
        assert_eq!(todo_text("todo   "), None);
        assert_eq!(todo_text("in 20m stretch"), None);
        assert_eq!(todo_text("todos are fun"), None);

        let mut ws = Vec::new();
        assert_eq!(toggle_pin(&mut ws, Kind::Battery), 0);
        assert!(ws[0].look.enabled);
        ws[0].look.scale = 2.0;
        toggle_pin(&mut ws, Kind::Battery);
        assert!(!ws[0].look.enabled);
        toggle_pin(&mut ws, Kind::Battery);
        assert!(ws[0].look.enabled && ws[0].look.scale == 2.0, "look kept");
        ws.push(Widget::new(Kind::Battery));
        ws.push(Widget {
            zones: vec![Zone::new(" ", 99_999); 5],
            ..Widget::new(Kind::World)
        });
        sanitise_all(&mut ws);
        assert_eq!(ws.len(), 2, "one per kind");
        assert_eq!(ws[1].zones, vec![Zone::new("UTC+14", 14 * 60); MAX_ZONES]);
    }

    #[test]
    fn timers_follow_the_kind() {
        // The clock, digital or analog, wakes only on the minute: its seconds run on DWM.
        let mut clock = Widget::new(Kind::Clock);
        assert!(!clock.analog);
        assert_eq!(next_change_ms(&clock, &T, None), Some(30_000));
        clock.analog = true;
        assert_eq!(next_change_ms(&clock, &T, None), Some(30_000));
        let timer = Widget::new(Kind::Timer);
        assert_eq!(next_change_ms(&timer, &T, Some(750)), Some(750));
        assert_eq!(next_change_ms(&timer, &T, None), None);
        // Now Playing never wakes the layer, playing or not.
        let np = Widget::new(Kind::NowPlaying);
        assert_eq!(next_change_ms(&np, &T, Some(750)), None);
        // Reminders turns with the Calendar at midnight (yesterday's ticked rows leave).
        let midnight = next_change_ms(&Widget::new(Kind::Calendar), &T, None);
        assert!(midnight.is_some());
        assert_eq!(
            next_change_ms(&Widget::new(Kind::Reminders), &T, None),
            midnight
        );
        for k in [
            Kind::Battery,
            Kind::Weather,
            Kind::Stats,
            Kind::Visualizer,
            Kind::Photo,
        ] {
            assert_eq!(next_change_ms(&Widget::new(k), &T, None), None, "{k:?}");
        }
    }

    #[test]
    fn settings_json_round_trips() {
        let w = Widget::new(Kind::Timer);
        let json = serde_json::to_string(&w).expect("json");
        assert!(json.contains("\"kind\":\"timer\""), "{json}");
        assert!(json.contains("\"bento\":true"), "{json}");
        assert_eq!(serde_json::from_str::<Widget>(&json).expect("parse"), w);
        let partial: Widget =
            serde_json::from_str(r#"{"kind":"weather","place":"Pune"}"#).expect("p");
        assert_eq!(partial.kind, Kind::Weather);
        assert_eq!(partial.place, "Pune");
        // settings.json from before Step 7a: `backdrop` becomes the plate, and is not written
        // back.
        // (Step 10a then turns a pre-Bento widget into a Dark card.)
        let dark: Widget =
            serde_json::from_str(r#"{"kind":"battery","backdrop":true,"bento":true}"#)
                .expect("old dark");
        assert_eq!(dark.look.plate, Plate::Dark);
        let clear: Widget =
            serde_json::from_str(r#"{"kind":"battery","backdrop":false,"bento":true}"#)
                .expect("old clear");
        assert_eq!(
            clear.look.plate,
            Widget::new(Kind::Battery).look.plate,
            "false keeps the default"
        );
        assert!(!serde_json::to_string(&dark)
            .expect("json")
            .contains("backdrop"));
        let new: Widget = serde_json::from_str(
            r#"{"kind":"stats","bento":true,"look":{"plate":"frosted","plate_opacity":0.7,"locked":true}}"#,
        )
        .expect("new");
        assert_eq!(
            (new.look.plate, new.look.plate_opacity, new.look.locked),
            (Plate::Dark, 0.7, true)
        );
    }

    #[test]
    fn graphic_widgets_default_off_and_dark_and_old_stats_migrate() {
        // Nothing is pinned on a fresh install: both appear only when switched on.
        assert!(crate::store::settings::Settings::default()
            .widgets
            .is_empty());
        for k in [Kind::Stats, Kind::Visualizer] {
            let w = Widget::new(k);
            assert_eq!(w.look.plate, Plate::Dark, "{k:?}");
            assert_eq!(w.look.lines.len(), 1);
            assert!(w.look.lines[0].template.is_empty());
        }
        let card = Widget::new(Kind::Visualizer).look;
        assert_eq!(card.plate_opacity, 1.0);
        assert!(card.anchor.fy > 0.0, "a home in the stack");
        // A top-edge wave visualizer (no plate, anchored on the edge, dark tint, its reach as
        // the size) becomes the card, once; its lock stays.
        let mut old = Widget::new(Kind::Visualizer);
        old.look.plate = Plate::Clear;
        old.look.anchor = Anchor { fx: 0.5, fy: 0.0 };
        old.look.scale = 2.0;
        old.look.locked = true;
        old.look.lines[0].paint = Paint::Fixed(Rgba {
            r: 28,
            g: 28,
            b: 32,
            a: 255,
        });
        old.sanitise();
        assert!(old.look.locked);
        old.look.locked = false;
        assert_eq!(old.look, card);
        // A card the owner styled and moved keeps both.
        let mut mine = Widget::new(Kind::Visualizer);
        mine.look.plate = Plate::Clear;
        mine.look.anchor = Anchor { fx: 0.3, fy: 0.2 };
        mine.sanitise();
        assert_eq!(mine.look.plate, Plate::Clear);
        assert_eq!(mine.look.anchor, Anchor { fx: 0.3, fy: 0.2 });
        assert_eq!(Kind::from("visualizer".to_string()), Kind::Visualizer);
        // A Step 7a settings file's text stats widget becomes the rings; its place, plate and
        // lock stay; the old default red becomes white, a picked colour is kept.
        let old_lines = |paint: Paint| -> Vec<Line> {
            OLD_STATS
                .iter()
                .map(|t| Line {
                    paint,
                    ..line(t, ROUNDED, 12.0, 500, 0.1, Case::Upper)
                })
                .collect()
        };
        let mut w = Widget::new(Kind::Stats);
        w.look.lines = old_lines(NEO_RED);
        w.look.plate = Plate::Dark;
        w.look.locked = true;
        w.look.anchor = Anchor { fx: 0.3, fy: 0.4 };
        w.sanitise();
        assert_eq!(w.look.lines, vec![tint_line(Paint::Fixed(WHITE))]);
        assert_eq!((w.look.plate, w.look.locked), (Plate::Dark, true));
        assert_eq!(w.look.anchor, Anchor { fx: 0.3, fy: 0.4 });
        let mut picked = Widget::new(Kind::Stats);
        picked.look.lines = old_lines(Paint::Accent);
        picked.sanitise();
        assert_eq!(picked.look.lines, vec![tint_line(Paint::Accent)]);
        // Any other widget with those lines is left alone.
        let mut other = Widget::new(Kind::Battery);
        other.look.lines = old_lines(NEO_RED);
        other.sanitise();
        assert_eq!(other.look.lines.len(), 3);
        // A ring card in the old default red gets "no colour of its own" (white: the
        // palette); a picked colour stays.
        let mut red = Widget::new(Kind::Stats);
        red.look.lines = vec![tint_line(NEO_RED)];
        red.sanitise();
        assert_eq!(red.look.lines, vec![tint_line(Paint::Fixed(WHITE))]);
        let blue = Paint::Fixed(Rgba {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        });
        let mut own = Widget::new(Kind::Stats);
        own.look.lines = vec![tint_line(blue)];
        own.sanitise();
        assert_eq!(own.look.lines, vec![tint_line(blue)]);
    }

    /// Step 10a: settings.json written before the Bento cards, literally as an older build
    /// wrote it. Pomodoro loads as the Focus timer, To-do as Reminders, each keeping its pin,
    /// place, size and lock; the text widgets become Dark cards keeping their lines.
    #[test]
    fn pre_bento_settings_migrate_without_loss() {
        let old = br#"{
            "theme": "liquid-glass",
            "pomodoro": {"focus_s": 1500, "short_s": 300, "long_s": 900, "rounds": 4},
            "widgets": [
                {"kind": "pomodoro", "look": {"enabled": true, "lines": [
                    {"template": "{pomo}", "font": "Quicksand", "size": 44.0},
                    {"template": "{phase}", "font": "Quicksand", "size": 11.0}],
                    "anchor": {"x": 0.37, "y": 0.77}, "scale": 1.3, "plate": "clear",
                    "locked": true}, "utc_offset_min": 0, "place": ""},
                {"kind": "todo", "look": {"enabled": false, "lines": [
                    {"template": "To do", "font": "Anurati", "size": 14.0},
                    {"template": "{todo1}", "font": "Quicksand", "size": 13.0}],
                    "anchor": {"x": 0.62, "y": 0.55}, "scale": 0.8, "plate": "dark"}},
                {"kind": "battery", "look": {"enabled": true, "lines": [
                    {"template": "{bat}", "font": "Bahnschrift", "size": 40.0}],
                    "anchor": {"x": 0.1, "y": 0.2}, "plate": "clear",
                    "plate_opacity": 0.3}, "backdrop": false},
                {"kind": "sparkly-new-thing"}
            ]
        }"#;
        let s = crate::store::settings::Settings::parse(old);
        let kinds: Vec<Kind> = s.widgets.iter().map(|w| w.kind).collect();
        // The unknown kind loads as a clock: no load error and no card lost or doubled.
        assert_eq!(
            kinds,
            [Kind::Timer, Kind::Reminders, Kind::Battery, Kind::Clock]
        );
        let timer = &s.widgets[0];
        assert!(timer.look.enabled && timer.look.locked && timer.bento);
        assert_eq!(timer.look.anchor, Anchor { fx: 0.37, fy: 0.77 });
        assert_eq!(timer.look.scale, 1.3);
        assert_eq!(timer.look.plate, Plate::Dark);
        assert_eq!(timer.look.lines, Widget::new(Kind::Timer).look.lines);
        let rem = &s.widgets[1];
        assert!(!rem.look.enabled, "an unpinned to-do stays unpinned");
        assert_eq!(rem.look.anchor, Anchor { fx: 0.62, fy: 0.55 });
        assert_eq!(rem.look.scale, 0.8);
        assert_eq!(rem.look.lines, Widget::new(Kind::Reminders).look.lines);
        let bat = &s.widgets[2];
        assert_eq!(bat.look.plate, Plate::Dark);
        assert_eq!(bat.look.plate_opacity, CARD_OPACITY);
        assert_eq!(bat.look.lines[0].font, "Bahnschrift", "text lines kept");
        // Written back and read again: nothing migrates twice.
        let again = crate::store::settings::Settings::parse(&s.to_json());
        assert_eq!(again.widgets, s.widgets);
        // A duplicate (a to-do next to a reminders entry) keeps the first, once.
        let dup = br#"{"widgets":[{"kind":"todo"},{"kind":"reminders"},{"kind":"pomodoro"},{"kind":"timer"}]}"#;
        let d = crate::store::settings::Settings::parse(dup);
        let kinds: Vec<Kind> = d.widgets.iter().map(|w| w.kind).collect();
        assert_eq!(kinds, [Kind::Reminders, Kind::Timer]);
    }

    #[test]
    fn world_zones_load_from_old_and_new_files() {
        use crate::store::settings::Settings;
        let zones = |json: &[u8]| Settings::parse(json).widgets[0].zones.clone();
        // The one zone of an older world clock becomes its only row.
        let old = br#"{"widgets":[{"kind":"world","utc_offset_min":330,"place":"Delhi"}]}"#;
        assert_eq!(zones(old), [Zone::new("Delhi", 330)]);
        let ny = br#"{"widgets":[{"kind":"world","utc_offset_min":-300,"place":"NYC"}]}"#;
        assert_eq!(
            zones(ny)[0].dst,
            Dst::Us,
            "a listed city takes its summer rule"
        );
        // The untouched "UTC" default, and the one UTC row the first World Time build made of
        // it, get Stitch's three rows; a UTC row picked from the list (it has a rule) stays.
        let utc = br#"{"widgets":[{"kind":"world","utc_offset_min":0,"place":"UTC"}]}"#;
        assert_eq!(zones(utc), Zone::defaults());
        let first =
            br#"{"widgets":[{"kind":"world","zones":[{"place":"UTC","utc_offset_min":0}]}]}"#;
        assert_eq!(zones(first), Zone::defaults());
        let picked = Settings::parse(br#"{"widgets":[{"kind":"world","zones":[]}]}"#);
        let mut picked = picked;
        picked.widgets[0].zones = vec![Zone::utc()];
        assert_eq!(zones(&picked.to_json()), [Zone::utc()]);
        let home = br#"{"widgets":[{"kind":"world","zones":[{"place":"","local":true}]}]}"#;
        assert_eq!(zones(home), [Zone::local()]);
        let unnamed = br#"{"widgets":[{"kind":"world","utc_offset_min":-210,"place":""}]}"#;
        assert_eq!(zones(unnamed), [Zone::new("UTC-3:30", -210)]);
        // A bare entry gets Stitch's three; a cleared list stays cleared, also written back.
        assert_eq!(
            zones(br#"{"widgets":[{"kind":"world"}]}"#),
            Zone::defaults()
        );
        let cleared = crate::store::settings::Settings::parse(
            br#"{"widgets":[{"kind":"world","zones":[]}]}"#,
        );
        assert!(cleared.widgets[0].zones.is_empty());
        let again = crate::store::settings::Settings::parse(&cleared.to_json());
        assert!(again.widgets[0].zones.is_empty());
        let four = br#"{"widgets":[{"kind":"world","zones":[{"place":"A"},{"place":"B"},{"place":"C"},{"place":"D"}]}]}"#;
        assert_eq!(zones(four).len(), MAX_ZONES);
        // Only the world clock keeps zones.
        let w = crate::store::settings::Settings::parse(
            br#"{"widgets":[{"kind":"weather","zones":[{"place":"A"}]}]}"#,
        );
        assert!(w.widgets[0].zones.is_empty());
        assert_eq!(Widget::new(Kind::World).zones, Zone::defaults());
        // The menu's edits: no repeat, no fourth row, out-of-range removes do nothing.
        let mut w = Widget::new(Kind::World);
        w.remove_zone(1);
        w.remove_zone(5);
        w.add_zone(Zone::utc());
        w.add_zone(Zone::utc());
        w.add_zone(Zone::local());
        let places: Vec<&str> = w.zones.iter().map(|z| z.place.as_str()).collect();
        assert_eq!(places, ["NYC", "TYO", "UTC"]);
    }

    #[test]
    fn zone_rows_read_like_the_stitch_sheet() {
        // Stitch: 07:50 in London is 02:50 in New York (night) and 16:50 in Tokyo (day).
        let utc = LocalTime {
            hour: 7,
            minute: 50,
            ..T
        };
        let rows: Vec<(String, bool)> = Zone::defaults()
            .iter()
            .map(|z| zone_time(z, &T, &utc, false))
            .collect();
        assert_eq!(
            rows,
            [
                ("02:50".to_string(), true),
                ("07:50".to_string(), false),
                ("16:50".to_string(), false)
            ]
        );
        assert_eq!(zone_time(&Zone::new("TYO", 540), &T, &utc, true).0, "04:50");
        // In July New York and London are on summer time; this PC's row is the local time.
        let july = LocalTime { month: 7, ..utc };
        let summer: Vec<String> = Zone::defaults()
            .iter()
            .chain([&Zone::local()])
            .map(|z| zone_time(z, &T, &july, false).0)
            .collect();
        assert_eq!(summer, ["03:50", "08:50", "16:50", "23:41"]);
        // Night is 18:00 to 05:59 there.
        let at = |hour: u8, minute: u8| {
            zone_time(&Zone::utc(), &T, &LocalTime { hour, minute, ..T }, false).1
        };
        assert!(at(5, 59) && !at(6, 0) && !at(17, 59) && at(18, 0) && at(0, 0));
        // A half-hour zone across midnight.
        let late = LocalTime {
            hour: 23,
            minute: 45,
            ..T
        };
        assert_eq!(
            zone_time(&Zone::new("DEL", 330), &T, &late, false),
            ("05:15".to_string(), true)
        );
        assert_eq!(Zone::offset_label(-30), "UTC-0:30");
    }

    #[test]
    fn the_clock_card_reads_like_the_stitch_sheet() {
        let w = Widget::new(Kind::Clock);
        assert_eq!((w.analog, w.look.plate), (false, Plate::White));
        assert_eq!(textclock::is_12h(&w.look), Some(true));
        let t = LocalTime {
            year: 2026,
            month: 12,
            day: 4,
            weekday: 5,
            hour: 1,
            minute: 20,
            second: 42,
            millis: 0,
        };
        assert_eq!(clock_texts(&t, true), ["01:20", "FRI, 04 DEC", "AM"]);
        let pm = LocalTime { hour: 13, ..t };
        assert_eq!(clock_texts(&pm, true), ["01:20", "FRI, 04 DEC", "PM"]);
        assert_eq!(clock_texts(&pm, false), ["13:20", "FRI, 04 DEC", ""]);
        // A file from before Phase 2 still loads; its retired style fields are dropped.
        let old = br#"{"widgets":[{"kind":"clock","analog":false,"clock_style":3,"second_hand":true,"bento":true}]}"#;
        let d = crate::store::settings::Settings::parse(old);
        assert!(!d.widgets[0].analog);
    }
}
