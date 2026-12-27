//! Bento cards and sheets (Step 10a, docs/UI_SPEC.md "Bento cards"): the faces the clock,
//! Focus timer, Now Playing and Reminders draw, and the two sheets a card expands into. Since
//! the Dot-Matrix Bento redesign (Phase 1) they sit on the Matte Bento design system
//! (render/matte.rs): the layer gives every cell its `BentoCard` shell, a sheet is a
//! `DetailSheet`, and the faces draw with its pills, badges, LED bar and LED numerals. Phase 2
//! replaces each widget's interim face in turn; done: the Clock (the Stitch sheet's digital
//! card and its frameless dot dial), the Battery (its card and the low-power alert), the
//! Focus timer (its picker, countdown, pause and session-done cards), World Time, the
//! Photo (the picture full-bleed under its date badge, and its empty card), Weather (the
//! hero row over a six-day forecast, and its loading, offline and off cards), System Stats,
//! the Audio Visualizer (the Wide Slim card: live LED dot waveform, and its silent, muted and
//! idle baseline; render/wave.rs), the Calendar (the 2x1.5 dot matrix of this month and the
//! weeks after it), Reminders (the 1x1 day list over two weeks of completion dots, its
//! empty card, and the 2x2 sheet with its scrolling list and quick-add bar) and Now Playing
//! (the 1x1 playing, paused and idle cards, and the 2x2 sheet with its scrubber, volume dots
//! and synced lyric window).
//!
//! A card's face is the cell's own subtree (render/widget_layer.rs places it):
//! ```text
//! node            (px)
//!  ├ chrome       (scale = dpi) └ plate (the BentoCard shell)
//!  └ group        (scale = dpi x cell scale)
//!      └ body     (card-local DIP) ├ shapes (dial, numerals, pills, text...)
//!                                  └ art (Now Playing: the Warm-device artwork surface)
//! ```
//! Text is glyph outlines (render/text.rs), so no graphics device exists for it; a text item
//! is re-shaped only when its string changes. The clock changes on the minute boundary (its
//! hands, its LED time); its seconds (the dial's lime dot, the digital bar and count) and the
//! progress bars are DWM key-frame animations started from the true current value, so T0
//! never ticks for them. Visuals, brushes and
//! geometries are created once with the card (or sheet) and reused; a sheet's visuals are
//! dropped when it closes.
//!
//! The layouts are constants shared by drawing and hit-testing (`card_hit`, `sheet_hit`, pure
//! and unit-tested), so a click lands where the control is drawn.

use windows::core::{h, Interface, Result};
use windows::Foundation::TimeSpan;
use windows::UI::Color;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionDrawingSurface, CompositionEasingFunction,
    CompositionEllipseGeometry, CompositionGeometry, CompositionLineGeometry,
    CompositionLinearGradientBrush, CompositionMappingMode, CompositionPath,
    CompositionPathGeometry, CompositionRoundedRectangleGeometry, CompositionSpriteShape,
    CompositionStretch, CompositionStrokeCap, CompositionSurfaceBrush, Compositor, ContainerVisual,
    ShapeVisual, SpriteVisual,
};
use windows_numerics::{Vector2, Vector3};

use super::matte::{
    self, Brushes, DetailSheet, LedDotBar, PillButton, Status, StatusBadge, Surface, Tone, Txt,
    Type,
};
use super::text::{Face as TFace, Style, TextShaper};
use super::wave::{self, DotWave};
use crate::modules::widgets::calendar::{self, CalendarFace, Mark};
use crate::modules::widgets::cells::{
    clip, Kind, Sky, StatsView, FORECAST_DAYS, MAX_ZONES, STATS_BARS,
};
use crate::modules::widgets::dotmatrix;
pub use crate::modules::widgets::grid::{Slot, GAP, PAD, SLIM_H, TALL_H, UNIT};
use crate::modules::widgets::textclock::{Rgba, Size};
use crate::modules::widgets::visualizer::COLUMNS;

// ---- palette (on top of the Matte Bento tokens, render/matte.rs) ----------------------------

const fn rgba(v: u32, a: u8) -> Rgba {
    Rgba {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
        a,
    }
}
/// Tertiary marks (36 %) on a dark card, and on a light one (secondary text is the surface's
/// muted grey).
const INK3: Rgba = rgba(0xEBEBF5, 92);
const INK3_LIGHT: Rgba = rgba(0x0E0E10, 102);
/// A hairline on a dark card, and on a light one.
const FILL_SOFT: Rgba = rgba(0xFFFFFF, 20);
const FILL_SOFT_LIGHT: Rgba = rgba(0x0E0E10, 15);

/// The Reminders quick-add field's placeholder (Stitch's).
const REM_PLACEHOLDER: &str = "Add a reminder...";

/// The sheet's close, ms (the layer drops its visuals after it).
pub use super::matte::SHEET_CLOSE_MS;

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

fn color(c: Rgba) -> Color {
    Color {
        A: c.a,
        R: c.r,
        G: c.g,
        B: c.b,
    }
}

fn span(ms: i64) -> TimeSpan {
    TimeSpan {
        Duration: ms * 10_000,
    }
}

// ---- text styles ---------------------------------------------------------------------------

const fn icon(size: f32) -> Style {
    Style {
        face: TFace::Icons,
        size,
        semibold: false,
        tabular: false,
    }
}
const G_CLOSE: &str = "\u{E711}";
const G_ADD: &str = "\u{E710}";

// ---- face data (built by the app per update, never in the tick) ----------------------------

/// What a card draws.
#[derive(Clone, Debug, PartialEq)]
pub enum Face {
    /// The photo frame (the photo fills the card; render/widget_layer.rs draws it).
    Photo(PhotoFace),
    Stats(StatsFace),
    Clock(ClockFace),
    Battery(BatteryFace),
    Timer(TimerFace),
    Media(MediaFace),
    Reminders(RemindersFace),
    World(WorldFace),
    Weather(WeatherFace),
    Audio(AudioState),
    Calendar(CalendarFace),
}

/// The Audio Visualizer card (Stitch "widget-audio-visualizer" and its Muted variant).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioState {
    /// Sound playing: the live waveform.
    Live,
    /// Playing, but under the noise floor for a while: the flat baseline.
    Silent,
    /// The speakers are muted: the flat baseline and the muted speaker.
    Muted,
    /// Nothing playing (or the card cannot listen): the flat baseline.
    #[default]
    Idle,
}

impl AudioState {
    /// The micro-label beside the status dot.
    pub fn label(self) -> &'static str {
        match self {
            AudioState::Live => "LIVE AUDIO",
            AudioState::Silent => "SILENT",
            AudioState::Muted => "MUTED",
            AudioState::Idle => "IDLE",
        }
    }
}

/// The System Stats card (Stitch "widget-system-stats" and its High Load variant) in one of
/// its views: texts and whole percents already made, so an equal face is an unchanged card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsFace {
    /// The page dot lit.
    pub view: StatsView,
    /// "CPU peak" / "GPU peak" when the view's load is at its alert line: Stitch's compact
    /// card, its percent the first readout's.
    pub peak: Option<&'static str>,
    /// "CPU 34% • RAM 11.4 GB".
    pub summary: String,
    /// The two readouts side by side: label ("CPU LOAD") and LED value ("34%", "--").
    pub readouts: [(String, String); 2],
    /// The bars in whole percent of the chart's height, oldest first (None: not measured).
    pub bars: [Option<u8>; STATS_BARS],
    /// The lime line, in the same percent.
    pub avg: Option<u8>,
    /// The scale's top, line and base labels: "100%", "56%", "0%" (Network "2M", "860K",
    /// "0").
    pub scale: [String; 3],
}

/// The Weather card (Stitch "widget-weather" and its offline variant).
#[derive(Clone, Debug, PartialEq)]
pub enum WeatherFace {
    /// A request is out and nothing has come yet: the placeholder, no pill (no Offline flash
    /// while the first answer is on its way).
    Loading,
    /// The last request failed and there is nothing to show: OFFLINE • RETRY.
    Offline,
    /// Weather off, or no place: SET A PLACE (opens the Settings field).
    Off,
    Live(WeatherLive),
}

/// The forecast the Weather card shows: texts already in the chosen unit.
#[derive(Clone, Debug, PartialEq)]
pub struct WeatherLive {
    pub sky: Sky,
    /// "30°".
    pub temp: String,
    /// "H 35°", "L 16°".
    pub hi: String,
    pub lo: String,
    /// The place's name ("New Delhi"), else its coordinates.
    pub place: String,
    /// "Partly cloudy".
    pub condition: String,
    /// The next `FORECAST_DAYS` days.
    pub days: Vec<WeatherDay>,
}

/// One forecast column: "WED", its sky, "31°" and "17°".
#[derive(Clone, Debug, PartialEq)]
pub struct WeatherDay {
    pub name: &'static str,
    pub sky: Sky,
    pub hi: String,
    pub lo: String,
}

/// One World Time row: its place (upper-case), its time ("02:50") and whether it is night
/// there (the moon; the sun by day).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldRow {
    pub place: String,
    pub time: String,
    pub night: bool,
}

/// The World Time card (Stitch "widget-world-clock"): at most `MAX_ZONES` rows; none draws
/// the empty state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldFace {
    pub rows: Vec<WorldRow>,
}

/// The Photo card (Stitch "widget-photo"): what is drawn over the picture, or instead of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhotoFace {
    /// The picture is being read: the bare card, so no empty state flashes first.
    Loading,
    /// The picture fills the card under its 1 px inner border; `date` ("DEC 04") on the
    /// badge, none when the badge is off or the picture has no date.
    Shown { date: Option<String> },
    /// No picture at all, or the picked file is gone or unreadable (`unavailable`): the frame
    /// icon, the hint and CHOOSE PHOTO.
    Empty { unavailable: bool },
}

/// The Battery card (Stitch "widget-battery", and its low-power variant on Obsidian).
#[derive(Clone, Debug, PartialEq)]
pub struct BatteryFace {
    /// Low power: on battery at 20 % or less. The card turns Obsidian (the app sets the
    /// plate), the level and the lit dots rose, the pill the rose alert.
    pub alert: bool,
    pub status: Status,
    /// "CHARGING", "ON BATTERY", "FULL", "AC POWER", "LOW POWER".
    pub badge: &'static str,
    /// "84%" ("AC" on a PC without a battery).
    pub level: String,
    /// The time left ("2H 15M", "18M") or what stands for it ("AC", "--"), and its label.
    pub meta: String,
    pub meta_label: &'static str,
    /// Charge dots lit (0..=10), and the lime dot taking charge (charging only).
    pub lit: u8,
    pub head: Option<u8>,
}

/// The Clock card: the dot dial (analog) or the LED card (digital), the surface from Style.
#[derive(Clone, Debug, PartialEq)]
pub struct ClockFace {
    pub analog: bool,
    pub hour: u8,
    pub minute: u8,
    /// Milliseconds into the current minute (the seconds' start phase).
    pub ms_in_minute: u32,
    /// Digital: "01:20", "FRI, 04 DEC", "AM" (empty in 24-hour time).
    pub time: String,
    pub date: String,
    pub meridiem: String,
    /// Bumped by the app on a clock change, resume or display change: the seconds restart
    /// from the true phase even when the minute did not change.
    pub epoch: u32,
}

/// What the Focus timer card shows (its controls move with it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimerState {
    /// The length picker and START SESSION.
    #[default]
    Idle,
    Running,
    Paused,
    /// A focus session ran to its end: SESSION DONE and START BREAK.
    Done,
    /// A length being typed (the picked length clicked): the field and START SESSION.
    Entry,
}

/// The Focus timer card (Stitch "widget-focus-timer" and its running and completed variants).
#[derive(Clone, Debug, PartialEq)]
pub struct TimerFace {
    pub state: TimerState,
    /// The session (running or paused) is a break: the header says BREAK.
    pub brk: bool,
    /// The length picked ("25:00") or the time left ("18:42", "1:05:00").
    pub time: String,
    /// Idle: the picker's lengths one step below and above, in minutes ("20", "30"; empty at
    /// either end of the range).
    pub prev: String,
    pub next: String,
    /// Entry: the digits typed so far (`time` then holds the picked length in minutes, the
    /// field's placeholder).
    pub entry: Option<String>,
    /// Running or paused: the elapsed share (0..=1) and the time left, ms.
    pub progress: f32,
    pub left_ms: u64,
    /// Changes whenever the session's clock is re-anchored (start, pause, resume, +5 min) or
    /// the app's epoch moves (resume, display change): the bar restarts then, and only then.
    pub anchor: u64,
}

/// What the Now Playing card shows (Stitch's three cards).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaState {
    /// No media session: "Nothing playing" and OPEN PLAYER.
    #[default]
    Idle,
    /// A session Windows reports stopped (the paused card, its pill says so).
    Stopped,
    Paused,
    Playing,
}

impl MediaState {
    /// The paused card's pill.
    pub fn label(self) -> &'static str {
        match self {
            MediaState::Stopped => "Stopped",
            _ => "Paused",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaFace {
    pub state: MediaState,
    pub title: String,
    pub artist: String,
    /// Position and length, ms (0 length: unknown; the ring and scrubber stay empty).
    pub elapsed_ms: u64,
    pub total_ms: u64,
    /// Playback rate (the ring and scrubber run at it).
    pub rate: f32,
    /// Changes whenever the timeline anchor or the status changes: the ring and scrubber
    /// restart from the new position then, and only then.
    pub anchor: i64,
    /// The ring and scrubber run (playing, and the widgets can be seen); false holds them
    /// where they stand.
    pub live: bool,
    /// The playing card's lower band: the synced lyric line showing (`lyric`), else the
    /// album; empty: nothing.
    pub band: String,
    /// The band is the synced lyrics' (its note lit; empty in a gap between lines).
    pub lyric: bool,
}

/// A Reminders row's state: its indicator, title ink and tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemState {
    /// Pending: a hollow ring, a bright title.
    Open,
    /// Pending past the time it was first due: a solid rose dot and the OVERDUE tag.
    Overdue,
    /// Completed today: the lime ring, a muted struck-through title.
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemRow {
    pub title: String,
    /// The sheet's right-hand time ("09:30", "Tomorrow 09:00"), or empty for an untimed item.
    pub time: String,
    pub state: RemState,
}

/// Completion dots on the Reminders card: last week, then this week, Monday first.
pub const REM_DAYS: usize = 14;

#[derive(Clone, Debug, PartialEq)]
pub struct RemindersFace {
    /// Completed today.
    pub done: usize,
    /// Completed today plus every pending one; `done == total` is the empty card.
    pub total: usize,
    /// The rows the card draws (at most `CARD_ROWS`).
    pub rows: Vec<RemRow>,
    /// A day with at least one completion (`REM_DAYS`: last week, then this week).
    pub lit: [bool; REM_DAYS],
    /// Today's weekday column, 0 = Monday (its letter is bright).
    pub today: usize,
}

/// A track position as the sheet's LED shows it: "01:48", "1:02:05" past an hour. Pure.
pub fn track_time(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

// ---- layouts (card-local DIP) ----------------------------------------------------------------

/// Rows the Reminders card shows.
pub const CARD_ROWS: usize = 3;
/// Rows the Reminders sheet shows at once (its list scrolls a row at a time).
pub const SHEET_ROWS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    fn tuple(self) -> (f32, f32, f32, f32) {
        (self.x, self.y, self.w, self.h)
    }
    const fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }
    fn cx(&self) -> f32 {
        self.x + self.w * 0.5
    }
    fn cy(&self) -> f32 {
        self.y + self.h * 0.5
    }
}

const WIDE_W: f32 = 2.0 * UNIT + GAP;

// Audio Visualizer (Wide Slim 2x0.5): the status dot and label on the left padding, the
// speaker button on the right, the waveform centred between them.
const AU_CY: f32 = SLIM_H * 0.5;
const AU_DOT_R: f32 = 4.0;
/// The label's left edge: a gutter (8 DIP) right of the status dot.
const AU_LABEL_X: f32 = PAD + 2.0 * AU_DOT_R + 8.0;
const AU_BUTTON_R: f32 = 18.0;
const AU_BUTTON_X: f32 = WIDE_W - PAD - AU_BUTTON_R;
/// The gap between the waveform and the label or button.
const AU_GAP: f32 = 12.0;
/// The widest label: the waveform stays put when the label changes.
const AU_WIDEST: &str = "LIVE AUDIO";

// Timer (1x1): the header on the top padding, one full-width pill on the bottom padding (while
// paused a shorter one beside the reset badge), the picker or the countdown between them.
const TIMER_PILL_H: f32 = matte::BADGE;
const TIMER_PILL_Y: f32 = UNIT - PAD - TIMER_PILL_H;
const TIMER_PILL: R = R::new(PAD, TIMER_PILL_Y, UNIT - 2.0 * PAD, TIMER_PILL_H);
const TIMER_RESUME: R = R::new(
    PAD,
    TIMER_PILL_Y,
    UNIT - 2.0 * PAD - matte::BADGE - 8.0,
    TIMER_PILL_H,
);
const TIMER_RESET: R = R::new(
    UNIT - PAD - matte::BADGE,
    TIMER_PILL_Y,
    matte::BADGE,
    TIMER_PILL_H,
);
/// The middle of the band between the header's caps (their bottom near 24 DIP) and the pill:
/// the picker's (and the done numeral's) centre line.
const PICK_CY: f32 = (24.0 + TIMER_PILL_Y) * 0.5;
/// The neighbours' centre lines sit this far above and below it: half the 40 DIP numeral's
/// ink (28), a 6 DIP gap, half a 20 DIP neighbour's ink (14).
const PICK_DY: f32 = 14.0 + 6.0 + 7.0;
/// The idle picker's three 28 DIP click bands: the neighbour above (a step down), the picked
/// length (a click types one), the neighbour below (a step up).
const TIMER_PREV: R = R::new(PAD, PICK_CY - 42.0, UNIT - 2.0 * PAD, 28.0);
const TIMER_TYPE: R = R::new(PAD, PICK_CY - 14.0, UNIT - 2.0 * PAD, 28.0);
const TIMER_NEXT: R = R::new(PAD, PICK_CY + 14.0, UNIT - 2.0 * PAD, 28.0);
/// The typed length's field: a lime pill around the LED digits ("180" is 3 x 24 DIP).
const TIMER_FIELD: R = R::new(UNIT * 0.5 - 48.0, PICK_CY - 22.0, 96.0, 44.0);

// Now Playing (1x1, Stitch's three compact cards at the 158 DIP square).
/// The art tile (Stitch's rounded square), its corner, and the title stack's left edge.
const NP_ART: f32 = 44.0;
const NP_ART_R: f32 = 10.0;
const NP_TEXT_X: f32 = PAD + NP_ART + 10.0;
/// The transport: previous and next discs either side of the play disc and its 2 DIP ring.
const NP_SMALL_R: f32 = 12.0;
const NP_PLAY_R: f32 = 17.0;
const NP_GAP: f32 = 10.0;
const NP_CX: [f32; 3] = [
    UNIT * 0.5 - NP_PLAY_R - NP_GAP - NP_SMALL_R,
    UNIT * 0.5,
    UNIT * 0.5 + NP_PLAY_R + NP_GAP + NP_SMALL_R,
];
/// The transport's middle line: playing (under the art row), paused (on the bottom padding).
const NP_PLAYING_CY: f32 = 87.0;
const NP_PAUSED_CY: f32 = UNIT - PAD - NP_PLAY_R;
/// The playing card's lower band: a hairline, then the lyric (or album) line.
const NP_BAND_Y: f32 = 111.0;
const NP_BAND_CY: f32 = 127.0;
/// The band's pixel note, and the line's left edge after it.
const NP_NOTE_PITCH: f32 = 1.4;
const NP_BAND_X: f32 = PAD + 7.0 * NP_NOTE_PITCH + 6.0;
/// The paused card: the header's middle line and the art row's top (the row centred between
/// the header and the transport).
const NP_HEADER_CY: f32 = PAD + matte::STATUS_H * 0.5;
const NP_PAUSED_ART_Y: f32 = ((PAD + matte::STATUS_H) + (NP_PAUSED_CY - NP_PLAY_R) - NP_ART) * 0.5;
/// Stitch's dot-matrix note (the idle card): its 8 dots in its 36 DIP box, the head's two
/// larger.
const NP_IDLE_NOTE: [(f32, f32); 6] = [
    (16.0, 8.0),
    (21.0, 8.0),
    (26.0, 10.0),
    (16.0, 13.0),
    (16.0, 18.0),
    (16.0, 23.0),
];
const NP_IDLE_HEAD: [(f32, f32); 2] = [(11.0, 25.0), (15.0, 28.0)];
const NP_EMPTY: &str = "Nothing playing";
const NP_OPEN: &str = "Open player";
/// The transport's hit radius: at least the 28 DIP minimum target.
const NP_HIT_SMALL: f32 = 14.0;
const NP_HIT_PLAY: f32 = 18.0;

// Reminders (1x1, Stitch's compact card at the 158 DIP square).
/// The header's badge centre and the title stack's left edge (gutter-sm after the badge).
const REM_BADGE_C: f32 = PAD + matte::BADGE * 0.5;
const REM_TEXT_X: f32 = PAD + matte::BADGE + GUTTER_SM;
/// The first row's middle and the row pitch.
const REM_ROW_CY: f32 = 62.0;
const REM_ROW_PITCH: f32 = 19.0;
/// A row's indicator radius (Stitch's 14 px circle at the card's scale) and its title's left.
const REM_DOT_R: f32 = 6.0;
const REM_TITLE_X: f32 = PAD + 2.0 * REM_DOT_R + GUTTER_SM;
/// The completion grid: seven columns across the padding, two dot rows on the bottom padding,
/// the weekday letters gutter-xs above them.
const REM_COL_W: f32 = (UNIT - 2.0 * PAD) / 7.0;
const REM_LED_R: f32 = 3.0;
const REM_LED_PITCH: f32 = 9.0;
const REM_LED_Y: [f32; 2] = [
    UNIT - PAD - REM_LED_R - REM_LED_PITCH,
    UNIT - PAD - REM_LED_R,
];
/// The empty card's label.
const REM_HEADER: &str = "REMINDERS";
const REM_LETTERS_BOTTOM: f32 = REM_LED_Y[0] - REM_LED_R - 3.0;
const REM_LETTERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
/// The empty card's pixel check: Stitch's seven dots (r 2 on a 4 DIP step, a 40 x 32 box).
const REM_CHECK: [(f32, f32); 7] = [
    (8.0, 18.0),
    (12.0, 22.0),
    (16.0, 26.0),
    (20.0, 22.0),
    (24.0, 17.0),
    (28.0, 12.0),
    (32.0, 7.0),
];
const REM_EMPTY: &str = "All clear for today";
const REM_ADD_LABEL: &str = "+ Add task";

/// The middle of the card's row `i`.
fn rem_row_cy(i: usize) -> f32 {
    REM_ROW_CY + i as f32 * REM_ROW_PITCH
}

/// The middle of the completion grid's column `i` (0 = Monday).
fn rem_col_cx(i: usize) -> f32 {
    PAD + REM_COL_W * (i as f32 + 0.5)
}

// Sheets.
/// The 2x2 sheets (Now Playing, Reminders): two squares and the gap between them each way.
pub const REM_SHEET: f32 = 2.0 * UNIT + GAP;
// The Now Playing sheet (Stitch's expanded detail at 328 DIP, the Reminders sheet's
// padding): the header (art, title stack, transport, close), the scrubber row, the volume
// row, a hairline and the three-line lyric window.
const MS_ART: f32 = 72.0;
const MS_ART_R: f32 = 12.0;
const MS_TEXT_X: f32 = RS_PAD + MS_ART + 14.0;
const MS_SMALL_R: f32 = 14.0;
const MS_PLAY_R: f32 = 17.0;
const MS_TRANSPORT_CY: f32 = RS_PAD + MS_ART - MS_PLAY_R;
const MS_CX: [f32; 3] = [
    MS_TEXT_X + MS_SMALL_R,
    MS_TEXT_X + 2.0 * MS_SMALL_R + NP_GAP + MS_PLAY_R,
    MS_TEXT_X + 2.0 * MS_SMALL_R + 2.0 * NP_GAP + 2.0 * MS_PLAY_R + MS_SMALL_R,
];
/// The scrubber row's middle line (the app probes a dragged scrubber on it).
pub const SCRUB_Y: f32 = 120.0;
/// The times, each kept to `MS_TIME_W` (a longer one is scaled down to it).
const MS_TIME: Type = matte::NUMBER.at(13.0);
const MS_TIME_W: f32 = 42.0;
const MS_BAR_X0: f32 = RS_PAD + MS_TIME_W + 10.0;
const MS_BAR_X1: f32 = REM_SHEET - RS_PAD - MS_TIME_W - 10.0;
const MS_SEGMENTS: usize = 16;
const MS_SEG_H: f32 = 6.0;
const MS_SEG_GAP: f32 = 3.0;
/// The volume row's middle line (the app probes a dragged volume on it): the speaker, ten
/// rose dots (10 % each), then the output device's name to the right padding.
pub const VOLUME_Y: f32 = 150.0;
const MS_SPEAKER_PITCH: f32 = 2.0;
const MS_VOL_X0: f32 = RS_PAD + 8.0 * MS_SPEAKER_PITCH + 12.0;
const MS_VOL_DOTS: usize = 10;
const MS_VOL_PITCH: f32 = 12.0;
const MS_VOL_X1: f32 = MS_VOL_X0 + MS_VOL_DOTS as f32 * MS_VOL_PITCH;
const MS_DEVICE_X: f32 = MS_VOL_X1 + 16.0;
/// The lyric window: a hairline, then three slots (room for Devanagari marks).
const MS_RULE_Y: f32 = 172.0;
const MS_LYRIC_Y: f32 = MS_RULE_Y + 12.0;
const MS_LYRIC_H: f32 = 38.0;
pub const MS_LYRICS: usize = 3;
/// A long lyric line is scaled down to fit, never below this, then cut.
const MS_LYRIC_MIN_SCALE: f32 = 0.8;
const MS_FINDING: &str = "Finding lyrics\u{2026}";
const MS_NO_LYRICS: &str = "No synced lyrics";
const MS_NO_DEVICE: &str = "No output device";

// The Reminders sheet (Stitch's 2x2 detail at 328 DIP): gutter-xl padding, the header, the
// list (dividers between rows), the quick-add pill on the bottom padding.
const RS_PAD: f32 = 20.0;
const RS_HEAD_CY: f32 = RS_PAD + matte::BADGE * 0.5;
const RS_TEXT_X: f32 = RS_PAD + matte::BADGE + 12.0;
/// The close button: Stitch's 32 px dark circle, top right.
const RS_CLOSE_R: f32 = 16.0;
const RS_CLOSE_CX: f32 = REM_SHEET - RS_PAD - RS_CLOSE_R;
const RS_LIST_Y: f32 = 64.0;
const RS_ROW_H: f32 = 38.0;
const RS_DOT_R: f32 = 7.0;
const RS_TITLE_X: f32 = RS_PAD + 2.0 * RS_DOT_R + 12.0;
/// The quick-add pill and its lime submit button (Stitch's 28 px circle, 6 DIP inset).
const RS_BAR: R = R::new(
    RS_PAD,
    REM_SHEET - RS_PAD - 40.0,
    REM_SHEET - 2.0 * RS_PAD,
    40.0,
);
const RS_PLUS_R: f32 = 14.0;
const RS_PLUS_CX: f32 = RS_BAR.x + RS_BAR.w - 6.0 - RS_PLUS_R;
const FIELD: R = R::new(RS_BAR.x, RS_BAR.y, RS_BAR.w - 40.0, RS_BAR.h);
const ADD: R = R::new(RS_BAR.x + RS_BAR.w - 40.0, RS_BAR.y, 40.0, RS_BAR.h);
/// The field's text starts here (Stitch's pl-4).
const RS_FIELD_X: f32 = RS_BAR.x + 16.0;

/// Sheet row `i` (of those drawn).
fn sheet_row(i: usize) -> R {
    R::new(
        RS_PAD,
        RS_LIST_Y + i as f32 * RS_ROW_H,
        REM_SHEET - 2.0 * RS_PAD,
        RS_ROW_H,
    )
}

/// Where the open sheet's text field is, sheet-local DIP (the text input's caret goes there).
pub fn field_rect() -> R {
    R::new(RS_FIELD_X - 12.0, FIELD.y, FIELD.w, FIELD.h)
}

/// The first row the sheet shows for a list of `len` rows scrolled to `first`: kept so the
/// last page stays full. Pure.
pub fn sheet_first(first: usize, len: usize) -> usize {
    first.min(len.saturating_sub(SHEET_ROWS))
}

// ---- hit tests (pure) ----------------------------------------------------------------------

/// A click on a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardHit {
    /// Timer: the pill (Start session, Pause, Resume, Start break).
    TimerPrimary,
    /// Timer: the paused card's reset badge (End); the menu's End also declines a break.
    TimerSecondary,
    /// Timer: the idle picker one step down or up (a click on a neighbour, a wheel notch).
    TimerPrev,
    TimerNext,
    /// Timer: the picked length (or the open field): type a length.
    TimerType,
    Prev,
    PlayPause,
    Next,
    /// Now Playing or Reminders: the sheet (on the empty Reminders card, its "+ ADD TASK").
    Open,
    /// Reminders: the indicator of row n (completes it, or opens a completed one again).
    Check(usize),
    /// World Time: the "+ ADD ZONE" pill (opens the "Add time zone" list).
    WorldAdd,
    /// Photo: the empty card's CHOOSE PHOTO (opens the Open dialog).
    PhotoChoose,
    /// Weather: the offline card's RETRY (asks now).
    WeatherRetry,
    /// Weather: SET A PLACE (Settings, the place field).
    WeatherPlace,
    /// System Stats: anywhere on the card steps to the next view.
    StatsNext,
    /// Photo: anywhere on a shown picture steps to the next in its folder.
    PhotoNext,
    /// Audio Visualizer: the speaker button (the system's mute).
    Mute,
    /// Now Playing: the idle card's OPEN PLAYER (the app that last played, else Media Player).
    OpenPlayer,
}

/// What a drawn card shows that moves its controls (hit-testing follows the drawing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    /// The Reminders or World Time rows drawn.
    pub rows: usize,
    pub timer: TimerState,
    /// The Photo card's CHOOSE PHOTO pill is drawn (no picture).
    pub choose: bool,
    /// The Photo card shows a picture (a click steps the slideshow).
    pub photo: bool,
    /// The Weather card's pill and what it does (offline: RETRY; off: SET A PLACE).
    pub weather: Option<CardHit>,
    /// The Now Playing card's state (where its transport is, or its OPEN PLAYER).
    pub media: MediaState,
}

/// What a click at `p` (card-local DIP before the cell's scale) on a `kind` card showing
/// `shown` does. Pure.
pub fn card_hit(kind: Kind, shown: Shown, p: (f32, f32)) -> Option<CardHit> {
    let rows = shown.rows;
    match kind {
        Kind::Timer => match shown.timer {
            TimerState::Paused if TIMER_RESUME.contains(p) => Some(CardHit::TimerPrimary),
            TimerState::Paused if TIMER_RESET.contains(p) => Some(CardHit::TimerSecondary),
            TimerState::Paused => None,
            TimerState::Idle if TIMER_PREV.contains(p) => Some(CardHit::TimerPrev),
            TimerState::Idle if TIMER_NEXT.contains(p) => Some(CardHit::TimerNext),
            TimerState::Idle if TIMER_TYPE.contains(p) => Some(CardHit::TimerType),
            TimerState::Entry if TIMER_FIELD.contains(p) => Some(CardHit::TimerType),
            _ => TIMER_PILL.contains(p).then_some(CardHit::TimerPrimary),
        },
        Kind::NowPlaying => {
            let inside = R::new(0.0, 0.0, UNIT, UNIT).contains(p);
            let cy = match shown.media {
                MediaState::Idle if TIMER_PILL.contains(p) => return Some(CardHit::OpenPlayer),
                MediaState::Idle => return inside.then_some(CardHit::Open),
                MediaState::Playing => NP_PLAYING_CY,
                MediaState::Paused | MediaState::Stopped => NP_PAUSED_CY,
            };
            transport_hit(p, NP_CX, cy, (NP_HIT_SMALL, NP_HIT_PLAY))
                .or_else(|| inside.then_some(CardHit::Open))
        }
        Kind::Reminders => {
            // The indicator with room around it, a row's pitch tall.
            for i in 0..rows.min(CARD_ROWS) {
                let cy = rem_row_cy(i);
                let half = REM_ROW_PITCH * 0.5;
                if R::new(PAD - 6.0, cy - half, 2.0 * REM_DOT_R + 12.0, 2.0 * half).contains(p) {
                    return Some(CardHit::Check(i));
                }
            }
            R::new(0.0, 0.0, UNIT, UNIT)
                .contains(p)
                .then_some(CardHit::Open)
        }
        Kind::World => world_add(rows)
            .filter(|r| r.contains(p))
            .map(|_| CardHit::WorldAdd),
        Kind::Photo if shown.choose => PHOTO_CHOOSE.contains(p).then_some(CardHit::PhotoChoose),
        Kind::Photo => {
            (shown.photo && R::new(0.0, 0.0, UNIT, UNIT).contains(p)).then_some(CardHit::PhotoNext)
        }
        Kind::Weather => shown.weather.filter(|_| WX_PILL.contains(p)),
        Kind::Stats => R::new(0.0, 0.0, WIDE_W, UNIT)
            .contains(p)
            .then_some(CardHit::StatsNext),
        Kind::Visualizer => {
            let (dx, dy) = (p.0 - AU_BUTTON_X, p.1 - AU_CY);
            (dx * dx + dy * dy <= AU_BUTTON_R * AU_BUTTON_R).then_some(CardHit::Mute)
        }
        _ => None,
    }
}

/// Which of previous / play-pause / next is under `p` (discs centred on `cx` at `cy`, hit
/// radii `(small, play)`). Pure.
fn transport_hit(
    p: (f32, f32),
    cx: [f32; 3],
    cy: f32,
    (small, play): (f32, f32),
) -> Option<CardHit> {
    let near = |x: f32, r: f32| {
        let (dx, dy) = (p.0 - x, p.1 - cy);
        dx * dx + dy * dy <= r * r
    };
    if near(cx[1], play) {
        Some(CardHit::PlayPause)
    } else if near(cx[0], small) {
        Some(CardHit::Prev)
    } else if near(cx[2], small) {
        Some(CardHit::Next)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetKind {
    Media,
    Reminders,
}

impl SheetKind {
    pub fn size(self) -> Size {
        match self {
            SheetKind::Media | SheetKind::Reminders => Size {
                w: REM_SHEET,
                h: REM_SHEET,
            },
        }
    }
}

/// A click on a sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SheetHit {
    /// The close button.
    Back,
    Prev,
    PlayPause,
    Next,
    /// The scrubber at this fraction.
    Scrub(f32),
    /// The volume dots at this level (whole dots, 10 % each).
    Volume(f32),
    /// The output device's name: the next output.
    Device,
    Field,
    Add,
    /// The indicator of drawn row n (the list's first shown row is 0).
    Check(usize),
}

/// What a click at `p` (sheet-local DIP) on a `kind` sheet does; `rows`: the Reminders rows
/// drawn. Pure.
pub fn sheet_hit(kind: SheetKind, rows: usize, p: (f32, f32)) -> Option<SheetHit> {
    let frac = |x0: f32, x1: f32| ((p.0 - x0) / (x1 - x0)).clamp(0.0, 1.0);
    let (dx, dy) = (p.0 - RS_CLOSE_CX, p.1 - RS_HEAD_CY);
    if dx * dx + dy * dy <= (RS_CLOSE_R + 4.0) * (RS_CLOSE_R + 4.0) {
        return Some(SheetHit::Back);
    }
    match kind {
        SheetKind::Media => {
            let hit = transport_hit(
                p,
                MS_CX,
                MS_TRANSPORT_CY,
                (MS_SMALL_R + 2.0, MS_PLAY_R + 2.0),
            );
            if let Some(h) = hit {
                return Some(match h {
                    CardHit::Prev => SheetHit::Prev,
                    CardHit::Next => SheetHit::Next,
                    _ => SheetHit::PlayPause,
                });
            }
            let row = |x0: f32, x1: f32, cy: f32| R::new(x0, cy - 12.0, x1 - x0, 24.0).contains(p);
            if row(MS_BAR_X0 - 6.0, MS_BAR_X1 + 6.0, SCRUB_Y) {
                Some(SheetHit::Scrub(frac(MS_BAR_X0, MS_BAR_X1)))
            } else if row(MS_VOL_X0 - 8.0, MS_VOL_X1 + 6.0, VOLUME_Y) {
                Some(SheetHit::Volume(volume_step(frac(MS_VOL_X0, MS_VOL_X1))))
            } else if row(MS_DEVICE_X - 4.0, REM_SHEET - RS_PAD, VOLUME_Y) {
                Some(SheetHit::Device)
            } else {
                None
            }
        }
        SheetKind::Reminders => {
            if FIELD.contains(p) {
                return Some(SheetHit::Field);
            }
            if ADD.contains(p) {
                return Some(SheetHit::Add);
            }
            (0..rows.min(SHEET_ROWS))
                .find(|&i| {
                    let r = sheet_row(i);
                    r.contains(p) && p.0 < RS_TITLE_X - 4.0
                })
                .map(SheetHit::Check)
        }
    }
}

/// A volume picked on the dots at fraction `f` of their row: up to the dot clicked, 10 % a
/// dot (left of the first: 0). Pure.
pub fn volume_step(f: f32) -> f32 {
    let n = MS_VOL_DOTS as f32;
    ((f.clamp(0.0, 1.0) * n).ceil() / n).clamp(0.0, 1.0)
}

/// Where a sheet goes for a card at `card` (DIP in the layer): its top-left aligned with the
/// card's, kept inside `work` with a margin. Pure.
pub fn sheet_origin(card: (f32, f32), sheet: Size, work: Size) -> (f32, f32) {
    let m = 12.0;
    let x = card.0.min(work.w - sheet.w - m).max(m);
    let y = card.1.min(work.h - sheet.h - m).max(m);
    (x, y)
}

/// The lyric lines a sheet shows around line `now` (None: before the first line): the index
/// of the first line drawn and the slot of the current one. Keeps the current line second
/// from the top once there is a line before it. Pure.
pub fn lyric_window(now: Option<usize>, len: usize) -> (usize, Option<usize>) {
    match now {
        None => (0, None),
        Some(i) => {
            let i = i.min(len.saturating_sub(1));
            let first = i.saturating_sub(1);
            (first, Some(i - first))
        }
    }
}

// ---- shared brushes --------------------------------------------------------------------------

/// The faces' brushes, created once with the layer and shared: one set for Obsidian, one for
/// Clear and one for the light surfaces (White, Blush), whose ink is dark.
pub struct Palette {
    /// The main ink (white on dark, obsidian on light).
    white: CompositionColorBrush,
    ink2: CompositionColorBrush,
    ink3: CompositionColorBrush,
    fill_soft: CompositionColorBrush,
    /// Charts, alerts, media (pastel rose; the ink on a light card).
    rose: CompositionColorBrush,
    /// Live state and actions (matcha lime; the ink on a light card).
    lime: CompositionColorBrush,
    clear: CompositionColorBrush,
    linear: CompositionEasingFunction,
    ease: CompositionEasingFunction,
}

impl Palette {
    pub fn new(c: &Compositor, surface: matte::Surface) -> Result<Self> {
        let light = surface.light();
        let b = |v: Rgba| c.CreateColorBrushWithColor(color(v));
        let pick = |dark: Rgba, on_light: Rgba| if light { on_light } else { dark };
        Ok(Palette {
            white: b(surface.ink())?,
            ink2: b(surface.muted())?,
            ink3: b(pick(INK3, INK3_LIGHT))?,
            fill_soft: b(pick(FILL_SOFT, FILL_SOFT_LIGHT))?,
            rose: b(pick(matte::ROSE, matte::INK_ON_LIGHT))?,
            lime: b(pick(matte::LIME, matte::INK_ON_LIGHT))?,
            clear: b(rgba(0, 0))?,
            linear: c.CreateLinearEasingFunction()?.cast()?,
            ease: c
                .CreateCubicBezierEasingFunction(v2(0.2, 0.9), v2(0.25, 1.0))?
                .cast()?,
        })
    }
}

// ---- building blocks -------------------------------------------------------------------------

/// `text` cut with an ellipsis to the longest start whose `width` fits `max_w` DIP.
fn fit_by(text: &str, max_w: f32, width: impl Fn(&str) -> Result<f32>) -> Result<String> {
    if width(text)? <= max_w {
        return Ok(text.to_owned());
    }
    let n = text.chars().count();
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&clip(text, mid))? <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Ok(clip(text, lo))
}

fn rrect(
    c: &Compositor,
    sv: &ShapeVisual,
    r: R,
    radius: f32,
    fill: &CompositionColorBrush,
) -> Result<(CompositionRoundedRectangleGeometry, CompositionSpriteShape)> {
    let g = c.CreateRoundedRectangleGeometry()?;
    g.SetOffset(v2(r.x, r.y))?;
    g.SetSize(v2(r.w, r.h))?;
    g.SetCornerRadius(v2(radius, radius))?;
    let s = c.CreateSpriteShapeWithGeometry(&g)?;
    s.SetFillBrush(fill)?;
    sv.Shapes()?.Append(&s)?;
    Ok((g, s))
}

fn circle(
    c: &Compositor,
    sv: &ShapeVisual,
    cx: f32,
    cy: f32,
    r: f32,
) -> Result<(CompositionEllipseGeometry, CompositionSpriteShape)> {
    let g = c.CreateEllipseGeometry()?;
    g.SetCenter(v2(cx, cy))?;
    g.SetRadius(v2(r, r))?;
    let s = c.CreateSpriteShapeWithGeometry(&g)?;
    sv.Shapes()?.Append(&s)?;
    Ok((g, s))
}

/// A stroked line with round caps (bars and tracks).
fn bar(
    c: &Compositor,
    sv: &ShapeVisual,
    x0: f32,
    x1: f32,
    y: f32,
    width: f32,
    brush: &CompositionColorBrush,
) -> Result<(CompositionLineGeometry, CompositionSpriteShape)> {
    let g = c.CreateLineGeometry()?;
    g.SetStart(v2(x0, y))?;
    g.SetEnd(v2(x1, y))?;
    let s = c.CreateSpriteShapeWithGeometry(&g)?;
    s.SetStrokeBrush(brush)?;
    s.SetStrokeThickness(width)?;
    s.SetStrokeStartCap(CompositionStrokeCap::Round)?;
    s.SetStrokeEndCap(CompositionStrokeCap::Round)?;
    sv.Shapes()?.Append(&s)?;
    Ok((g, s))
}

/// Where a track stands (0..=1; 0 without a length) and, while its face is live, the wall ms
/// left at its rate. Pure.
fn track_run(face: &MediaFace) -> (f32, Option<i64>) {
    if face.total_ms == 0 {
        return (0.0, None);
    }
    let total = face.total_ms;
    let at = face.elapsed_ms.min(total);
    let from = (at as f32 / total as f32).clamp(0.0, 1.0);
    let left = (face.live && from < 1.0)
        .then(|| (((total - at) as f64 / f64::from(face.rate.max(0.05))).round() as i64).max(1));
    (from, left)
}

/// The play disc's ring: `TrimEnd` at where the track stands and, while live, one linear
/// key-frame animation to 1 over the time left, which DWM runs. Restarted only when the
/// anchor, the state, the length or `live` changes.
fn run_ring(c: &Compositor, p: &Palette, g: &CompositionGeometry, face: &MediaFace) -> Result<()> {
    let (from, left) = track_run(face);
    g.StopAnimation(h!("TrimEnd"))?;
    g.SetTrimEnd(from)?;
    if let Some(ms) = left {
        let a = c.CreateScalarKeyFrameAnimation()?;
        a.InsertKeyFrame(0.0, from)?;
        a.InsertKeyFrameWithEasingFunction(1.0, 1.0, &p.linear)?;
        a.SetDuration(span(ms))?;
        g.StartAnimation(h!("TrimEnd"), &a)?;
    }
    Ok(())
}

/// The sheet's scrubber: lit to where the track stands and, while live, one stepped run to
/// full over the time left (DWM). Restarted like the ring.
fn run_scrub(c: &Compositor, bar: &LedDotBar, face: &MediaFace) -> Result<()> {
    match track_run(face) {
        (from, Some(ms)) => bar.run(c, from, ms),
        (from, None) => bar.set(from),
    }
}

/// Artwork sprite with rounded corners (inside an `ArtTile`).
struct Art {
    sprite: SpriteVisual,
    brush: CompositionSurfaceBrush,
}

impl Art {
    fn new(c: &Compositor, parent: &ContainerVisual, r: R, radius: f32) -> Result<Art> {
        let brush = c.CreateSurfaceBrush()?;
        brush.SetStretch(CompositionStretch::UniformToFill)?;
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetBrush(&brush)?;
        sprite.SetOffset(v3(r.x, r.y))?;
        sprite.SetSize(v2(r.w, r.h))?;
        let clip = c.CreateRoundedRectangleGeometry()?;
        clip.SetSize(v2(r.w, r.h))?;
        clip.SetCornerRadius(v2(radius, radius))?;
        sprite.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        sprite.SetIsVisible(false)?;
        parent.Children()?.InsertAtTop(&sprite)?;
        Ok(Art { sprite, brush })
    }

    fn set(&self, s: Option<&CompositionDrawingSurface>) -> Result<()> {
        match s {
            Some(s) => self.brush.SetSurface(s)?,
            None => self
                .brush
                .SetSurface(None::<&windows::UI::Composition::ICompositionSurface>)?,
        }
        self.sprite.SetIsVisible(s.is_some())
    }
}

/// The album art (Stitch's rounded square with its 1 DIP border): the artwork over a tile
/// with the pixel note, shown when there is no artwork. Moved and dimmed as one.
struct ArtTile {
    root: ContainerVisual,
    art: Art,
}

impl ArtTile {
    /// A `size` DIP tile in `parent`: `tile` fill, the note in `note` at `pitch`, the border
    /// in `border`.
    #[allow(clippy::too_many_arguments)]
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        parent: &ContainerVisual,
        (size, radius, pitch): (f32, f32, f32),
        tile: &CompositionColorBrush,
        note: &CompositionColorBrush,
        border: &CompositionColorBrush,
        clear: &CompositionColorBrush,
    ) -> Result<ArtTile> {
        let root = c.CreateContainerVisual()?;
        root.SetSize(v2(size, size))?;
        parent.Children()?.InsertAtTop(&root)?;
        let back = c.CreateShapeVisual()?;
        back.SetSize(v2(size, size))?;
        root.Children()?.InsertAtTop(&back)?;
        rrect(c, &back, R::new(0.0, 0.0, size, size), radius, tile)?;
        let (_, (w, h)) = dotmatrix::ICON_NOTE.dots(pitch);
        let at = ((size - w) * 0.5, (size - h) * 0.5 + pitch * 0.5);
        matte::pixel_icon(c, &back, sh, dotmatrix::ICON_NOTE, at, pitch, note)?;
        let art = Art::new(c, &root, R::new(0.0, 0.0, size, size), radius)?;
        let edge = c.CreateShapeVisual()?;
        edge.SetSize(v2(size + 1.0, size + 1.0))?;
        root.Children()?.InsertAtTop(&edge)?;
        let half = matte::BORDER * 0.5;
        let inner = R::new(half, half, size - matte::BORDER, size - matte::BORDER);
        let (_, ring) = rrect(c, &edge, inner, radius - half, clear)?;
        ring.SetStrokeBrush(border)?;
        ring.SetStrokeThickness(matte::BORDER)?;
        Ok(ArtTile { root, art })
    }

    fn place(&self, x: f32, y: f32) -> Result<()> {
        self.root.SetOffset(v3(x, y))
    }

    /// The paused card's art is dimmed (Stitch's 50 %).
    fn dim(&self, on: bool) -> Result<()> {
        self.root.SetOpacity(if on { 0.5 } else { 1.0 })
    }
}

/// The ring around the play disc, DIP.
const RING: f32 = 2.0;

/// Previous / play-pause / next (Stitch's transport): dark discs with pixel icons, the play
/// disc ringed (the lime progress ring while playing, a still grey ring while paused). The
/// card and the sheet each draw one at their own sizes; every state is a brush swap.
struct Transport {
    side_icons: [CompositionSpriteShape; 2],
    play_disc: CompositionSpriteShape,
    play: CompositionSpriteShape,
    pause: CompositionSpriteShape,
    track: CompositionSpriteShape,
    arc_shape: CompositionSpriteShape,
    arc: CompositionGeometry,
    ink: TransportInk,
}

/// The brushes a transport swaps between (clones of the layer's).
struct TransportInk {
    white: CompositionColorBrush,
    muted: CompositionColorBrush,
    lime: CompositionColorBrush,
    lime_fill: CompositionColorBrush,
    lime_border: CompositionColorBrush,
    obsidian: CompositionColorBrush,
    unlit: CompositionColorBrush,
    clear: CompositionColorBrush,
}

impl Transport {
    /// Discs centred on `cx` at `cy` in `sv`: `(small, play)` radii, icon pitches `(small,
    /// play)`.
    #[allow(clippy::too_many_arguments)]
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        sv: &ShapeVisual,
        b: &Brushes,
        clear: &CompositionColorBrush,
        (cx, cy): ([f32; 3], f32),
        (small, play): (f32, f32),
        (small_pitch, play_pitch): (f32, f32),
    ) -> Result<Transport> {
        let (neutral, _, white) = b.tone(Tone::Neutral);
        let (lime_fill, lime_border, lime) = b.tone(Tone::Lime);
        let (_, _, muted) = b.tone(Tone::Muted);
        let ink = TransportInk {
            white: white.clone(),
            muted: muted.clone(),
            lime: lime.clone(),
            lime_fill: lime_fill.clone(),
            lime_border: lime_border.clone(),
            obsidian: b.ink(Surface::White).clone(),
            unlit: b.unlit(Surface::Obsidian).clone(),
            clear: clear.clone(),
        };
        let icon_at = |icon: dotmatrix::PixelIcon, x: f32, pitch: f32, nudge: f32| {
            let (_, (w, h)) = icon.dots(pitch);
            (x - w * 0.5 + nudge, cy - h * 0.5)
        };
        let side = |x: f32, icon: dotmatrix::PixelIcon| -> Result<CompositionSpriteShape> {
            let (_, disc) = circle(c, sv, x, cy, small)?;
            disc.SetFillBrush(neutral)?;
            let at = icon_at(icon, x, small_pitch, 0.0);
            matte::pixel_icon(c, sv, sh, icon, at, small_pitch, white)
        };
        let side_icons = [
            side(cx[0], dotmatrix::ICON_PREV)?,
            side(cx[2], dotmatrix::ICON_NEXT)?,
        ];
        let (_, play_disc) = circle(c, sv, cx[1], cy, play)?;
        let ring = |brush: &CompositionColorBrush| -> Result<(CompositionEllipseGeometry, CompositionSpriteShape)> {
            let (g, s) = circle(c, sv, cx[1], cy, play - RING * 0.5)?;
            s.SetStrokeBrush(brush)?;
            s.SetStrokeThickness(RING)?;
            Ok((g, s))
        };
        let (_, track) = ring(lime_border)?;
        let (arc, arc_shape) = ring(lime)?;
        arc_shape.SetStrokeStartCap(CompositionStrokeCap::Round)?;
        arc_shape.SetStrokeEndCap(CompositionStrokeCap::Round)?;
        // The ellipse path starts at 3 o'clock: turned a quarter back, the arc starts at 12.
        arc_shape.SetCenterPoint(v2(cx[1], cy))?;
        arc_shape.SetRotationAngleInDegrees(-90.0)?;
        arc.SetTrimEnd(0.0)?;
        // The play triangle's weight sits left of its box: nudged half a dot right.
        let at = icon_at(dotmatrix::ICON_PLAY, cx[1], play_pitch, play_pitch * 0.5);
        let play_icon = matte::pixel_icon(c, sv, sh, dotmatrix::ICON_PLAY, at, play_pitch, white)?;
        let at = icon_at(dotmatrix::ICON_PAUSE, cx[1], play_pitch, 0.0);
        let pause = matte::pixel_icon(c, sv, sh, dotmatrix::ICON_PAUSE, at, play_pitch, lime)?;
        Ok(Transport {
            side_icons,
            play_disc,
            play: play_icon,
            pause,
            track,
            arc_shape,
            arc: arc.cast()?,
            ink,
        })
    }

    /// The brushes for `state`: playing, lime on its olive disc with the progress ring;
    /// paused, a still grey ring round a dark disc; idle, all muted.
    fn set(&self, state: MediaState) -> Result<()> {
        let k = &self.ink;
        let (side, disc, play, pause, track, arc) = match state {
            MediaState::Playing => (
                &k.white,
                &k.lime_fill,
                &k.clear,
                &k.lime,
                &k.lime_border,
                &k.lime,
            ),
            MediaState::Paused | MediaState::Stopped => (
                &k.muted,
                &k.obsidian,
                &k.white,
                &k.clear,
                &k.muted,
                &k.clear,
            ),
            MediaState::Idle => (
                &k.muted,
                &k.obsidian,
                &k.muted,
                &k.clear,
                &k.unlit,
                &k.clear,
            ),
        };
        for s in &self.side_icons {
            s.SetFillBrush(side)?;
        }
        self.play_disc.SetFillBrush(disc)?;
        self.play.SetFillBrush(play)?;
        self.pause.SetFillBrush(pause)?;
        self.track.SetStrokeBrush(track)?;
        self.arc_shape.SetStrokeBrush(arc)
    }
}

/// `text` in type `t` fitted to `max_w` DIP: scaled down (never below `min`), then cut with
/// an ellipsis; the text shown and its scale.
fn fit_scaled(
    sh: &TextShaper,
    text: &str,
    t: matte::Type,
    max_w: f32,
    min: f32,
) -> Result<(String, f32)> {
    let s = sh.shape_spaced(text, t.line())?;
    let w = s.ink[2] - s.ink[0];
    if w <= max_w || w <= 0.0 {
        return Ok((text.to_owned(), 1.0));
    }
    let k = (max_w / w).max(min);
    Ok((fit_type(sh, text, t, max_w / k)?, k))
}

/// The layout-box top that puts `t`'s cap tops at `cap_top`, and the caps' height (from "H").
fn cap_line(sh: &TextShaper, t: matte::Type, cap_top: f32) -> Result<(f32, f32)> {
    let s = sh.shape_spaced("H", t.line())?;
    Ok((cap_top - s.ink[1], s.ink[3] - s.ink[1]))
}

// ---- the card --------------------------------------------------------------------------------

/// A card's face (the layer owns the card's `BentoCard` shell).
pub struct Card {
    pub kind: Kind,
    pub slot: Slot,
    /// What the card is made of; White and Blush draw with the light palette (dark ink).
    pub surface: Surface,
    /// The face's own ink (the clock's time, lit dots, dial and hands): the Settings colour
    /// wheel's colour, or the surface's ink. The card's own, so a colour never leaks into
    /// another card through the shared palette.
    ink: CompositionColorBrush,
    /// Card-local content, in group DIP (before the cell's scale).
    body: ContainerVisual,
    face: FaceVis,
}

enum FaceVis {
    None,
    Dial(Box<DialVis>),
    Digital(Box<DigitalVis>),
    Battery(Box<BatVis>),
    Timer(Box<TimerVis>),
    Media(Box<MediaVis>),
    Reminders(Box<RemVis>),
    World(Box<WorldVis>),
    Photo(Box<PhotoVis>),
    Weather(Box<WeatherVis>),
    Stats(Box<StatsVis>),
    Audio(Box<AudioVis>),
    Calendar(Box<CalVis>),
}

/// What a clock face last started its motion for: (hour, minute, epoch).
type ClockKey = (u8, u8, u32);

struct DialVis {
    hour: CompositionSpriteShape,
    minute: CompositionSpriteShape,
    second: CompositionSpriteShape,
    shown: Option<ClockKey>,
}

struct DigitalVis {
    date: Txt,
    meridiem: Txt,
    time: Txt,
    bar: LedDotBar,
    /// The lime dot over the bar's current 5 s.
    head: ShapeVisual,
    /// The seconds count's digit strips (each under its own clipping window).
    tens: ShapeVisual,
    ones: ShapeVisual,
    /// Layout: the date's ink top, the time's ink centre line, the bar's top, the dot pitch
    /// and a digit row's height.
    date_top: f32,
    time_cy: f32,
    bar_y: f32,
    pitch: f32,
    row: f32,
    shown: Option<ClockKey>,
}

struct BatVis {
    label: Txt,
    badge: StatusBadge,
    level: Txt,
    meta: Txt,
    meta_label: Txt,
    bar: LedDotBar,
    /// The lime dot over the dot taking charge.
    head: ShapeVisual,
    /// The card's ink: the level and lit dots go back to it when an alert ends.
    ink: CompositionColorBrush,
    surface: Surface,
    /// Layout: the header's middle line, the level's ink centre line, the meta row's ink
    /// bottom, the bar's top and its dot pitch.
    header_cy: f32,
    level_cy: f32,
    meta_bottom: f32,
    bar_y: f32,
    pitch: f32,
    shown: Option<BatteryFace>,
}

struct TimerVis {
    header: Txt,
    time: Txt,
    /// The idle picker's neighbours (their visual hides outside Idle).
    picker: ShapeVisual,
    /// The typed length's field and hint, under the digits (hidden outside Entry).
    entry: ShapeVisual,
    prev: Txt,
    next: Txt,
    /// The status dot top right (running: lime; paused: muted).
    live: ShapeVisual,
    live_dot: CompositionSpriteShape,
    /// The done numeral's lime dot-burst.
    burst: ShapeVisual,
    /// The paused card's reset badge.
    reset: ShapeVisual,
    pill: PillButton,
    bar: LedDotBar,
    /// The countdown's ink, and the done numeral's.
    ink: CompositionColorBrush,
    lime: CompositionColorBrush,
    muted: CompositionColorBrush,
    /// The header's caps' middle line.
    header_cy: f32,
    /// What the bar last started for: (state, anchor).
    bar_key: Option<(TimerState, u64)>,
    shown: Option<TimerFace>,
}

struct MediaVis {
    /// The three cards' own parts; the art tile and the transport are shared by the playing
    /// and paused cards (moved between them).
    playing: ShapeVisual,
    paused: ShapeVisual,
    idle: ShapeVisual,
    tile: ArtTile,
    transport_v: ShapeVisual,
    transport: Transport,
    /// Playing: title, artist, the heart, the band's note and line.
    title: Txt,
    artist: Txt,
    note: CompositionSpriteShape,
    band: Txt,
    /// Paused: the pill, title and artist.
    badge: StatusBadge,
    p_title: Txt,
    p_artist: Txt,
    /// Layout-box tops: the playing stack's lines, the paused stack's, the band line's.
    stack: [f32; 2],
    p_stack: [f32; 2],
    band_y: f32,
    /// The heart's left edge (the title is cut to the room before it).
    heart_x: f32,
    surface: Surface,
    lime: CompositionColorBrush,
    muted: CompositionColorBrush,
    clear: CompositionColorBrush,
    shown: Option<MediaFace>,
}

struct WorldRowVis {
    /// Both icons are drawn; the one not shown has the clear brush.
    sun: CompositionSpriteShape,
    moon: CompositionSpriteShape,
    city: Txt,
    time: Txt,
    /// The place the label was fitted from (a long one is cut to the room left of the time).
    place: String,
}

struct WorldVis {
    /// The rows with their hairlines, and the empty state: one of them is visible.
    list: ShapeVisual,
    empty: ShapeVisual,
    /// The "+ ADD ZONE" pill in the first free row, while one row or two are shown.
    more: ShapeVisual,
    add: PillButton,
    rows: Vec<WorldRowVis>,
    /// The hairline under row n (shown while row n + 1 is).
    lines: Vec<CompositionSpriteShape>,
    sun: CompositionColorBrush,
    moon: CompositionColorBrush,
    hairline: CompositionColorBrush,
    /// The place labels' and the times' ink (a hidden row's text takes the clear brush).
    text: CompositionColorBrush,
    ink: CompositionColorBrush,
    clear: CompositionColorBrush,
    /// Room for a place label: from its left edge to the widest time, less gutter-sm.
    city_w: f32,
    shown: Option<WorldFace>,
}

struct PhotoVis {
    /// Over the picture: its 1 px inner border, and the date badge (disc, date, caption).
    frame: ShapeVisual,
    badge: ShapeVisual,
    date: Txt,
    caption: Txt,
    /// No picture: the frame icon, the hint and CHOOSE PHOTO.
    empty: ShapeVisual,
    hint: Txt,
    /// The hint's ink top (the empty block is centred once, for "No photo").
    hint_top: f32,
    shown: Option<PhotoFace>,
}

struct RemVis {
    /// The day's list (header, rows, completion grid) and the empty card: one shows.
    list: ShapeVisual,
    empty: ShapeVisual,
    sub: Txt,
    /// The subtitle's ink top (the stack is centred on the badge once).
    sub_top: f32,
    rows: Vec<RemRowVis>,
    letters: Vec<Txt>,
    /// Last week's seven dots, then this week's.
    leds: Vec<CompositionSpriteShape>,
    ink: RemInk,
    shown: Option<RemindersFace>,
}

/// A Reminders row: the indicator (a ring, a solid dot, or the lime ring with its dark core),
/// the title and its strike line.
struct RemRowVis {
    dot: CompositionSpriteShape,
    core: CompositionSpriteShape,
    title: Txt,
    strike: (CompositionRoundedRectangleGeometry, CompositionSpriteShape),
}

/// The brushes a Reminders face swaps between (shared with the layer; clones of the same
/// objects). On White and Blush the lime and rose indicators are ringed in ink and the lit
/// completion dots are ink.
struct RemInk {
    text: CompositionColorBrush,
    muted: CompositionColorBrush,
    lime: CompositionColorBrush,
    rose: CompositionColorBrush,
    core: CompositionColorBrush,
    lit: CompositionColorBrush,
    unlit: CompositionColorBrush,
    clear: CompositionColorBrush,
    light: bool,
}

impl RemInk {
    fn new(p: &Palette, b: &Brushes, surface: Surface) -> RemInk {
        RemInk {
            text: p.white.clone(),
            muted: p.ink2.clone(),
            lime: b.lime().clone(),
            rose: b.rose().clone(),
            core: b.ink(Surface::White).clone(),
            lit: p.lime.clone(),
            unlit: b.unlit(surface).clone(),
            clear: p.clear.clone(),
            light: surface.light(),
        }
    }

    /// Shows `state` on an indicator: its fill, ring and core.
    fn mark(
        &self,
        dot: &CompositionSpriteShape,
        core: &CompositionSpriteShape,
        state: Option<RemState>,
    ) -> Result<()> {
        let ring = if self.light { &self.text } else { &self.clear };
        let (fill, stroke, centre) = match state {
            None => (&self.clear, &self.clear, &self.clear),
            Some(RemState::Open) => (&self.clear, &self.text, &self.clear),
            Some(RemState::Overdue) => (&self.rose, ring, &self.clear),
            Some(RemState::Done) => (&self.lime, ring, &self.core),
        };
        dot.SetFillBrush(fill)?;
        dot.SetStrokeBrush(stroke)?;
        core.SetFillBrush(centre)
    }

    /// The title's ink and strike line for `state` (`cy`: the title's middle, `strike_dy`: the
    /// x-height's middle below it).
    fn title(&self, row: &RemRowVis, state: RemState, strike_dy: f32) -> Result<()> {
        let done = state == RemState::Done;
        row.title
            .brush(if done { &self.muted } else { &self.text })?;
        let (geom, line) = &row.strike;
        line.SetFillBrush(if done { &self.muted } else { &self.clear })?;
        if done {
            let [l, _, r, _] = row.title.ink;
            let o = row.title.shape.Offset()?;
            geom.SetOffset(v2(
                o.X + l,
                (o.Y + row.title.size.1 * 0.5 + strike_dy).round(),
            ))?;
            geom.SetSize(v2((r - l).max(0.0), matte::BORDER))?;
        }
        Ok(())
    }
}

/// `text` cut with an ellipsis so its ink fits `max_w` DIP in type step `t`.
fn fit_type(sh: &TextShaper, text: &str, t: matte::Type, max_w: f32) -> Result<String> {
    fit_by(text, max_w, |s| {
        let s = sh.shape_spaced(s, t.line())?;
        Ok(s.ink[2] - s.ink[0])
    })
}

/// A Reminders indicator (and its core) of radius `r` centred on `(cx, cy)`.
fn rem_mark(
    c: &Compositor,
    sv: &ShapeVisual,
    (cx, cy): (f32, f32),
    r: f32,
    clear: &CompositionColorBrush,
) -> Result<(CompositionSpriteShape, CompositionSpriteShape)> {
    let half = matte::BORDER * 0.5;
    let (_, dot) = circle(c, sv, cx, cy, r - half)?;
    dot.SetStrokeThickness(matte::BORDER)?;
    dot.SetFillBrush(clear)?;
    dot.SetStrokeBrush(clear)?;
    // Stitch's 6 px core in a 14 px ring.
    let (_, core) = circle(c, sv, cx, cy, r * 0.43)?;
    core.SetFillBrush(clear)?;
    Ok((dot, core))
}

/// The offset from a `t` line's layout-box middle down to its x-height's middle (where a
/// strike line goes), DIP.
fn strike_dy(sh: &TextShaper, t: matte::Type) -> Result<f32> {
    let x = sh.shape_spaced("x", t.line())?;
    Ok((x.ink[1] + x.ink[3]) * 0.5 - x.size.1 * 0.5)
}

impl Card {
    /// A card for `kind` on `surface` drawn with palette `p` (the light one on White and
    /// Blush), its face added to the cell's `group`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        c: &Compositor,
        sh: &TextShaper,
        p: &Palette,
        b: &Brushes,
        kind: Kind,
        slot: Slot,
        surface: Surface,
        group: &ContainerVisual,
    ) -> Result<Card> {
        let body = c.CreateContainerVisual()?;
        let size = slot.size();
        body.SetSize(v2(size.w, size.h))?;
        group.Children()?.InsertAtTop(&body)?;
        let ink = c.CreateColorBrushWithColor(color(surface.ink()))?;
        let face = match kind {
            Kind::Clock => FaceVis::None,
            Kind::Battery => {
                FaceVis::Battery(Box::new(BatVis::new(c, sh, &body, p, &ink, b, surface)?))
            }
            Kind::Timer => {
                FaceVis::Timer(Box::new(TimerVis::new(c, sh, &body, p, &ink, b, surface)?))
            }
            Kind::NowPlaying => {
                FaceVis::Media(Box::new(MediaVis::new(c, sh, &body, p, b, surface)?))
            }
            Kind::Reminders => {
                FaceVis::Reminders(Box::new(RemVis::new(c, sh, &body, p, b, surface)?))
            }
            Kind::World => FaceVis::World(Box::new(WorldVis::new(c, sh, &body, p, &ink, b)?)),
            Kind::Photo => FaceVis::Photo(Box::new(PhotoVis::new(c, sh, &body, p, b)?)),
            Kind::Weather => FaceVis::Weather(Box::new(WeatherVis::new(
                c, sh, &body, p, &ink, b, surface,
            )?)),
            Kind::Stats => {
                FaceVis::Stats(Box::new(StatsVis::new(c, sh, &body, p, &ink, b, surface)?))
            }
            Kind::Visualizer => {
                FaceVis::Audio(Box::new(AudioVis::new(c, sh, &body, p, b, surface)?))
            }
            Kind::Calendar => {
                FaceVis::Calendar(Box::new(CalVis::new(c, sh, &body, p, &ink, surface)?))
            }
        };
        Ok(Card {
            kind,
            slot,
            surface,
            ink,
            body,
            face,
        })
    }

    /// The face's ink (the layer resolves the colour wheel's choice against the surface).
    pub fn set_ink(&self, c: Rgba) -> Result<()> {
        self.ink.SetColor(color(c))
    }

    /// Shows `face`. A clock face is built the first time it is asked for, and rebuilt when
    /// the clock turns analog or digital (the other face's visuals go).
    pub fn set(
        &mut self,
        c: &Compositor,
        sh: &TextShaper,
        p: &Palette,
        b: &Brushes,
        face: &Face,
    ) -> Result<()> {
        match (face, &mut self.face) {
            (Face::Clock(f), FaceVis::Dial(v)) if f.analog => v.set(c, f),
            (Face::Clock(f), FaceVis::Digital(v)) if !f.analog => v.set(c, sh, f),
            (Face::Clock(f), _) => {
                self.body.Children()?.RemoveAll()?;
                self.face = if f.analog {
                    let mut v = DialVis::new(c, sh, &self.body, &self.ink, b, self.surface)?;
                    v.set(c, f)?;
                    FaceVis::Dial(Box::new(v))
                } else {
                    let mut v = DigitalVis::new(c, sh, &self.body, p, &self.ink, b, self.surface)?;
                    v.set(c, sh, f)?;
                    FaceVis::Digital(Box::new(v))
                };
                Ok(())
            }
            (Face::Battery(f), FaceVis::Battery(v)) => v.set(sh, b, f),
            (Face::Timer(t), FaceVis::Timer(v)) => v.set(c, sh, b, t),
            (Face::Media(m), FaceVis::Media(v)) => v.set(c, sh, p, b, m),
            (Face::Reminders(r), FaceVis::Reminders(v)) => v.set(sh, r),
            (Face::World(w), FaceVis::World(v)) => v.set(sh, w),
            (Face::Photo(f), FaceVis::Photo(v)) => v.set(sh, f),
            (Face::Weather(f), FaceVis::Weather(v)) => v.set(sh, b, f),
            (Face::Stats(f), FaceVis::Stats(v)) => v.set(sh, f),
            (Face::Audio(a), FaceVis::Audio(v)) => v.set(sh, b, *a),
            (Face::Calendar(f), FaceVis::Calendar(v)) => v.set(sh, b, f),
            _ => Ok(()),
        }
    }

    /// New column levels for the Audio Visualizer's waveform (about 30 a second while it is
    /// live): this card alone, nothing re-shaped.
    pub fn set_levels(&mut self, levels: &[u8; COLUMNS]) -> Result<()> {
        match &mut self.face {
            FaceVis::Audio(v) => v.wave.set_levels(levels),
            _ => Ok(()),
        }
    }

    /// The Now Playing card's artwork (None: the placeholder tile).
    pub fn set_art(&self, s: Option<&CompositionDrawingSurface>) -> Result<()> {
        match &self.face {
            FaceVis::Media(m) => m.tile.art.set(s),
            _ => Ok(()),
        }
    }

    /// What the card draws that moves its controls (for hit-testing).
    pub fn shown(&self) -> Shown {
        match &self.face {
            FaceVis::Reminders(r) => Shown {
                rows: r
                    .shown
                    .as_ref()
                    .filter(|f| f.done < f.total)
                    .map_or(0, |f| f.rows.len().min(CARD_ROWS)),
                ..Shown::default()
            },
            FaceVis::World(w) => Shown {
                rows: w.shown.as_ref().map_or(0, |f| f.rows.len().min(MAX_ZONES)),
                ..Shown::default()
            },
            FaceVis::Timer(t) => Shown {
                timer: t
                    .shown
                    .as_ref()
                    .map_or_else(TimerState::default, |f| f.state),
                ..Shown::default()
            },
            FaceVis::Photo(v) => Shown {
                choose: matches!(v.shown, Some(PhotoFace::Empty { .. })),
                photo: matches!(v.shown, Some(PhotoFace::Shown { .. })),
                ..Shown::default()
            },
            FaceVis::Media(v) => Shown {
                media: v.shown.as_ref().map_or(MediaState::Idle, |f| f.state),
                ..Shown::default()
            },
            FaceVis::Weather(v) => Shown {
                weather: match v.shown {
                    Some(WeatherFace::Offline) => Some(CardHit::WeatherRetry),
                    Some(WeatherFace::Off) => Some(CardHit::WeatherPlace),
                    _ => None,
                },
                ..Shown::default()
            },
            _ => Shown::default(),
        }
    }

    /// Removes the face from the cell (the kind lost its card, or its ink changed).
    pub fn detach(&self, group: &ContainerVisual) -> Result<()> {
        group.Children()?.Remove(&self.body)
    }
}

// ---- the clock (Dot-Matrix Bento, Phase 2) ---------------------------------------------------

/// A minute, ms: the seconds' cycle.
const MINUTE_MS: u32 = 60_000;
/// The digital card's seconds: a LED bar of 12 dots (5 s each) `SEC_BAR_W` wide on the
/// bottom padding, the count right-aligned beside it.
const SEC_DOTS: u32 = 12;
const SEC_BAR_W: f32 = 84.0;
/// The date's caps sit this far under the "LOCAL TIME" caps, DIP (Stitch gutter-xs).
const HEADER_GAP: f32 = 4.0;
/// The digital time: the LED face's display-xl step.
const TIME: Type = matte::DISPLAY_XL;
/// The ring a lime dot gets on White and Blush (Stitch: a 1 px ink border), DIP.
const LIME_RING: f32 = 1.0;

/// Segments of a hand's rounded end.
const CAP_STEPS: usize = 8;
/// The dot dial in the Stitch sheet's 176-unit frame, scaled to the cell: hour dots on a
/// 74-unit ring (3 at the quarters, 2.5 between), hour and minute hands 34 and 54 long (3 and
/// 2 wide, round ends), the pivot 4, the lime second dot 4 on a 56-unit orbit.
const DIAL_FRAME: f32 = 176.0;
const DIAL_RING: f32 = 74.0;
const DIAL_DOT_BIG: f32 = 3.0;
const DIAL_DOT: f32 = 2.5;
const HOUR_LEN: f32 = 34.0;
const HOUR_W: f32 = 3.0;
const MINUTE_LEN: f32 = 54.0;
const MINUTE_W: f32 = 2.0;
const PIVOT: f32 = 4.0;
const SECOND_DOT: f32 = 4.0;
const SECOND_ORBIT: f32 = 56.0;

/// A vertical pill from `y0` down to `y1` (`y0 < y1`), `w` wide, centred on x = 0: one closed
/// figure. Pure.
fn pill_figure(y0: f32, y1: f32, w: f32) -> Vec<(f32, f32)> {
    let h = w * 0.5;
    let (top, bottom) = (y0 + h, (y1 - h).max(y0 + h));
    let mut out = Vec::with_capacity(2 * CAP_STEPS + 2);
    for k in 0..=CAP_STEPS {
        let a = std::f32::consts::PI * k as f32 / CAP_STEPS as f32;
        out.push((h * a.cos(), top - h * a.sin()));
    }
    for k in 0..=CAP_STEPS {
        let a = std::f32::consts::PI * (1.0 + k as f32 / CAP_STEPS as f32);
        out.push((h * a.cos(), bottom - h * a.sin()));
    }
    out
}

/// A hand `len` long and `w` wide pointing up from the pivot (0, 0), its round ends past both
/// points like a stroked line's caps, in units of `k` DIP. Pure.
fn hand_figure(len: f32, w: f32, k: f32) -> Vec<(f32, f32)> {
    pill_figure(-(len + w * 0.5) * k, w * 0.5 * k, w * k)
}

/// The dial's hour dots from 12 clockwise: centre (x, y) about the pivot and radius, in the
/// sheet's frame. Pure.
fn dial_dots() -> [((f32, f32), f32); 12] {
    std::array::from_fn(|i| {
        let a = i as f32 * std::f32::consts::TAU / 12.0;
        let r = if i % 3 == 0 { DIAL_DOT_BIG } else { DIAL_DOT };
        ((a.sin() * DIAL_RING, -a.cos() * DIAL_RING), r)
    })
}

/// Puts `t`'s ink box top-left at `(x, y)`.
fn ink_at(t: &Txt, x: f32, y: f32) -> Result<()> {
    t.at(x - t.ink[0], y - t.ink[1])
}

/// Puts `t`'s ink box top-right at `(right, y)`.
fn ink_right(t: &Txt, right: f32, y: f32) -> Result<()> {
    t.at(right - t.ink[2], y - t.ink[1])
}

/// A lime dot (the current second): lime on every surface, ringed in ink on a light one.
fn lime_dot(b: &Brushes, surface: Surface, shape: &CompositionSpriteShape) -> Result<()> {
    shape.SetFillBrush(b.lime())?;
    if surface.light() {
        shape.SetStrokeBrush(b.ink(surface))?;
        shape.SetStrokeThickness(LIME_RING)?;
    }
    Ok(())
}

/// A lime dot one LED bar `pitch` across, its box at `(x, y)` in `body`, drawn like the bar's
/// own dots: the bar's moving head (the current second, the dot taking charge).
fn head_dot(
    c: &Compositor,
    sh: &TextShaper,
    b: &Brushes,
    surface: Surface,
    body: &ContainerVisual,
    pitch: f32,
    (x, y): (f32, f32),
) -> Result<ShapeVisual> {
    let head = c.CreateShapeVisual()?;
    head.SetSize(v2(pitch, pitch))?;
    let g = c.CreatePathGeometry()?;
    g.SetPath(&sh.dots(&[(pitch * 0.5, pitch * 0.5)], pitch * dotmatrix::DOT * 0.5)?)?;
    let dot = c.CreateSpriteShapeWithGeometry(&g)?;
    lime_dot(b, surface, &dot)?;
    head.Shapes()?.Append(&dot)?;
    head.SetOffset(v3(x, y))?;
    body.Children()?.InsertAtTop(&head)?;
    Ok(head)
}

/// The digits 0..`count` stacked `row` apart in a strip under a fixed window `w` x `row` at
/// `(x, y)` in `parent`: moving the strip up by `i` rows shows digit `i`.
fn digit_strip(
    c: &Compositor,
    sh: &TextShaper,
    parent: &ContainerVisual,
    brush: &CompositionColorBrush,
    count: u32,
    (x, y, w, row): (f32, f32, f32, f32),
) -> Result<ShapeVisual> {
    let window = c.CreateContainerVisual()?;
    window.SetOffset(v3(x, y))?;
    window.SetSize(v2(w, row))?;
    window.SetClip(&c.CreateInsetClip()?)?;
    let strip = c.CreateShapeVisual()?;
    strip.SetSize(v2(w, row * count as f32))?;
    for d in 0..count {
        let mut t = Txt::new(c, &strip, brush)?;
        t.set_type(sh, &d.to_string(), matte::LABEL_XS)?;
        t.at((w - t.size.0) * 0.5, row * d as f32)?;
    }
    window.Children()?.InsertAtTop(&strip)?;
    parent.Children()?.InsertAtTop(&window)?;
    Ok(strip)
}

impl DialVis {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        ink: &CompositionColorBrush,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let sv = c.CreateShapeVisual()?;
        sv.SetSize(v2(UNIT, UNIT))?;
        body.Children()?.InsertAtTop(&sv)?;
        let k = UNIT / DIAL_FRAME;
        let (cx, cy) = (UNIT * 0.5, UNIT * 0.5);
        let shape = |path: &windows::UI::Composition::CompositionPath,
                     at: (f32, f32),
                     brush: &CompositionColorBrush|
         -> Result<CompositionSpriteShape> {
            let g = c.CreatePathGeometry()?;
            g.SetPath(path)?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(brush)?;
            s.SetOffset(v2(at.0, at.1))?;
            sv.Shapes()?.Append(&s)?;
            Ok(s)
        };
        // The hour dots: the four quarters a little bigger, one path each size.
        for r in [DIAL_DOT_BIG, DIAL_DOT] {
            let centres: Vec<(f32, f32)> = dial_dots()
                .iter()
                .filter(|d| d.1 == r)
                .map(|d| (cx + d.0 .0 * k, cy + d.0 .1 * k))
                .collect();
            shape(&sh.dots(&centres, r * k)?, (0.0, 0.0), ink)?;
        }
        // Hands and the lime dot turn about their own origin, the pivot.
        let pivot = (cx, cy);
        let hour = shape(
            &sh.figures(&[hand_figure(HOUR_LEN, HOUR_W, k)])?,
            pivot,
            ink,
        )?;
        let minute = shape(
            &sh.figures(&[hand_figure(MINUTE_LEN, MINUTE_W, k)])?,
            pivot,
            ink,
        )?;
        shape(&sh.dots(&[(0.0, 0.0)], PIVOT * k)?, pivot, ink)?;
        let second = shape(
            &sh.dots(&[(0.0, -SECOND_ORBIT * k)], SECOND_DOT * k)?,
            pivot,
            b.lime(),
        )?;
        lime_dot(b, surface, &second)?;
        Ok(DialVis {
            hour,
            minute,
            second,
            shown: None,
        })
    }

    fn set(&mut self, c: &Compositor, f: &ClockFace) -> Result<()> {
        let key = (f.hour, f.minute, f.epoch);
        if self.shown == Some(key) {
            return Ok(());
        }
        let m = f32::from(f.minute);
        self.minute.SetRotationAngleInDegrees(m * 6.0)?;
        self.hour
            .SetRotationAngleInDegrees((f32::from(f.hour % 12) + m / 60.0) * 30.0)?;
        // The lime dot steps once a second from the true second, a turn a minute: DWM runs
        // it, re-synced on every minute and clock change.
        let angle = |i: u32| i as f32 * 6.0;
        let a = matte::cycle_steps(c, 60, MINUTE_MS, f.ms_in_minute, angle)?;
        self.second.StopAnimation(h!("RotationAngleInDegrees"))?;
        self.second
            .SetRotationAngleInDegrees(angle(matte::cycle_index(60, MINUTE_MS, f.ms_in_minute)))?;
        self.second
            .StartAnimation(h!("RotationAngleInDegrees"), &a)?;
        self.shown = Some(key);
        Ok(())
    }
}

impl DigitalVis {
    #[allow(clippy::too_many_arguments)]
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        ink: &CompositionColorBrush,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let sv = c.CreateShapeVisual()?;
        sv.SetSize(v2(UNIT, UNIT))?;
        body.Children()?.InsertAtTop(&sv)?;
        // Header: "LOCAL TIME" over the date on the left, AM / PM on the right.
        let mut label = Txt::new(c, &sv, &p.ink2)?;
        label.set_type(sh, "LOCAL TIME", matte::LABEL_SM)?;
        ink_at(&label, PAD, PAD)?;
        let date_top = PAD + (label.ink[3] - label.ink[1]) + HEADER_GAP;
        let date = Txt::new(c, &sv, &p.ink2)?;
        let meridiem = Txt::new(c, &sv, ink)?;
        let time = Txt::new(c, &sv, ink)?;
        // Footer: the seconds bar on the bottom padding, its current dot in lime.
        let pitch = SEC_BAR_W / SEC_DOTS as f32;
        let bar_y = UNIT - PAD - pitch;
        let bar = LedDotBar::new(
            c,
            body,
            sh,
            (PAD, bar_y, SEC_BAR_W),
            SEC_DOTS as usize,
            (ink, b.unlit(surface)),
        )?;
        let head = head_dot(c, sh, b, surface, body, pitch, (PAD, bar_y))?;
        // The count ("42S"): two digit strips and the S, right-aligned, centred on the bar.
        let zero = sh.shape_spaced("0", matte::LABEL_XS.line())?;
        let (col, row) = (zero.size.0.ceil(), zero.size.1.round());
        let y = (bar_y + pitch * 0.5 - (zero.ink[1] + zero.ink[3]) * 0.5).round();
        let mut unit = Txt::new(c, &sv, &p.ink2)?;
        unit.set_type(sh, "S", matte::LABEL_XS)?;
        let unit_x = (UNIT - PAD - unit.ink[2]).round();
        unit.at(unit_x, y)?;
        let ones = digit_strip(c, sh, body, &p.ink2, 10, (unit_x - col, y, col, row))?;
        let tens = digit_strip(c, sh, body, &p.ink2, 6, (unit_x - 2.0 * col, y, col, row))?;
        // The time sits on the middle of the band between the header and the bar.
        let header_bottom = date_top + matte::LABEL_XS.size * 0.72;
        Ok(DigitalVis {
            date,
            meridiem,
            time,
            bar,
            head,
            tens,
            ones,
            date_top,
            time_cy: (header_bottom + bar_y) * 0.5,
            bar_y,
            pitch,
            row,
            shown: None,
        })
    }

    fn set(&mut self, c: &Compositor, sh: &TextShaper, f: &ClockFace) -> Result<()> {
        if self.date.set_type(sh, &f.date, matte::LABEL_XS)? {
            ink_at(&self.date, PAD, self.date_top)?;
        }
        // 24-hour time shows no AM / PM: a space keeps the outline valid.
        let meridiem = if f.meridiem.is_empty() {
            " "
        } else {
            &f.meridiem
        };
        if self.meridiem.set_type(sh, meridiem, matte::LABEL_SM)? {
            ink_right(&self.meridiem, UNIT - PAD, PAD)?;
        }
        if self.time.set_type(sh, &f.time, TIME)? {
            let [l, t, _, bottom] = self.time.ink;
            self.time.at(PAD - l, self.time_cy - (t + bottom) * 0.5)?;
        }
        let key = (f.hour, f.minute, f.epoch);
        if self.shown == Some(key) {
            return Ok(());
        }
        // The seconds run on DWM from the true phase: the bar fills a dot per 5 s, the lime
        // dot walks over it, the count's strips step; re-synced on every minute.
        let phase = f.ms_in_minute;
        self.bar.cycle(c, MINUTE_MS, phase)?;
        let (pitch, row) = (self.pitch, self.row);
        let head_x = |i: u32| PAD + i as f32 * pitch;
        let tens_y = |i: u32| -(i as f32) * row;
        let ones_y = |i: u32| -((i % 10) as f32) * row;
        let at_x = |x: f32| v3(x, self.bar_y);
        let at_y = |y: f32| v3(0.0, y);
        for (v, prop, steps, value, at) in [
            (
                &self.head,
                h!("Offset.X"),
                SEC_DOTS,
                &head_x as &dyn Fn(u32) -> f32,
                &at_x as &dyn Fn(f32) -> Vector3,
            ),
            (&self.tens, h!("Offset.Y"), 6, &tens_y, &at_y),
            (&self.ones, h!("Offset.Y"), 60, &ones_y, &at_y),
        ] {
            let a = matte::cycle_steps(c, steps, MINUTE_MS, phase, value)?;
            v.StopAnimation(prop)?;
            v.SetOffset(at(value(matte::cycle_index(steps, MINUTE_MS, phase))))?;
            v.StartAnimation(prop, &a)?;
        }
        self.shown = Some(key);
        Ok(())
    }
}

// ---- the battery (Dot-Matrix Bento, Phase 2) -------------------------------------------------

/// The charge bar's dots across the content width (126 DIP: 10 DIP dots like Stitch's).
const BAT_DOTS: usize = 10;
/// The time left ("9H 59M" beside "REMAINING" in the 126 DIP row).
const META: Type = matte::NUMBER;
/// The meta row's ink sits this far above the charge dots, DIP (Stitch gutter-sm).
const META_GAP: f32 = 8.0;
/// The header's word: Stitch's low-power label in every state ("POWER STATUS" beside any
/// pill overflows the 126 DIP row).
const POWER: &str = "POWER";

impl BatVis {
    #[allow(clippy::too_many_arguments)]
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        ink: &CompositionColorBrush,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let sv = c.CreateShapeVisual()?;
        sv.SetSize(v2(UNIT, UNIT))?;
        body.Children()?.InsertAtTop(&sv)?;
        // The header's middle line: the label-sm caps' middle, their top on the padding.
        let mut label = Txt::new(c, &sv, &p.ink2)?;
        label.set_type(sh, POWER, matte::LABEL_SM)?;
        let header_cy = PAD + (label.ink[3] - label.ink[1]) * 0.5;
        let badge = StatusBadge::new(c, &sv, b)?;
        let level = Txt::new(c, &sv, ink)?;
        let meta = Txt::new(c, &sv, ink)?;
        let meta_label = Txt::new(c, &sv, &p.ink2)?;
        // Footer: the charge bar on the bottom padding, the meta row gutter-sm above its dots.
        let w = UNIT - 2.0 * PAD;
        let pitch = w / BAT_DOTS as f32;
        let bar_y = UNIT - PAD - pitch;
        let bar = LedDotBar::new(
            c,
            body,
            sh,
            (PAD, bar_y, w),
            BAT_DOTS,
            (ink, b.unlit(surface)),
        )?;
        let head = head_dot(c, sh, b, surface, body, pitch, (PAD, bar_y))?;
        head.SetIsVisible(false)?;
        let meta_bottom = bar_y + pitch * (1.0 - dotmatrix::DOT) * 0.5 - META_GAP;
        // The level sits on the middle of the band between the pill and the meta row.
        let header_bottom = header_cy + matte::STATUS_H * 0.5;
        let meta_top = meta_bottom - META.size * 0.7;
        Ok(BatVis {
            label,
            badge,
            level,
            meta,
            meta_label,
            bar,
            head,
            ink: ink.clone(),
            surface,
            header_cy,
            level_cy: (header_bottom + meta_top) * 0.5,
            meta_bottom,
            bar_y,
            pitch,
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, b: &Brushes, f: &BatteryFace) -> Result<()> {
        if self.shown.as_ref() == Some(f) {
            return Ok(());
        }
        if self.shown.as_ref().map(|s| s.alert) != Some(f.alert) {
            // The alert's label is label-xs (Stitch), so the rose pill fits beside it: the
            // same word in another size is shaped again.
            let t = if f.alert {
                matte::LABEL_XS
            } else {
                matte::LABEL_SM
            };
            self.label.text.clear();
            self.label.set_type(sh, POWER, t)?;
            let [l, top, _, bottom] = self.label.ink;
            self.label
                .at(PAD - l, self.header_cy - (top + bottom) * 0.5)?;
            let accent = if f.alert { b.rose() } else { &self.ink };
            self.level.brush(accent)?;
            self.bar.set_lit(accent)?;
        }
        self.badge.set(
            sh,
            b,
            self.surface,
            f.status,
            f.badge,
            (UNIT - PAD, self.header_cy),
        )?;
        if self.level.set_type(sh, &f.level, TIME)? {
            let [l, t, _, bottom] = self.level.ink;
            self.level.at(PAD - l, self.level_cy - (t + bottom) * 0.5)?;
        }
        // The time left and its label share the ink baseline (Stitch: items-baseline).
        if self.meta.set_type(sh, &f.meta, META)? {
            let [l, _, _, bottom] = self.meta.ink;
            self.meta.at(PAD - l, self.meta_bottom - bottom)?;
        }
        if self
            .meta_label
            .set_type(sh, f.meta_label, matte::LABEL_XS)?
        {
            let [_, _, r, bottom] = self.meta_label.ink;
            self.meta_label
                .at(UNIT - PAD - r, self.meta_bottom - bottom)?;
        }
        self.bar.set(f32::from(f.lit) / BAT_DOTS as f32)?;
        match f.head {
            Some(i) => {
                self.head
                    .SetOffset(v3(PAD + f32::from(i) * self.pitch, self.bar_y))?;
                self.head.SetIsVisible(true)?;
            }
            None => self.head.SetIsVisible(false)?,
        }
        self.shown = Some(f.clone());
        Ok(())
    }
}

// ---- World Time (Dot-Matrix Bento, Phase 2) -------------------------------------------------

/// Row pitch, DIP: Stitch's py-2 around a 24 DIP line.
const WORLD_ROW: f32 = 40.0;
/// The last row's middle: its time's ink (digits are 0.7 em high) on the bottom padding.
const WORLD_LAST_CY: f32 = UNIT - PAD - matte::NUMBER.size * 0.35;
/// Day / night icon dot pitch: seven dots make a 14 DIP icon (Stitch's 16 px box).
const WORLD_ICON_PITCH: f32 = 2.0;
/// The place label's left edge: after the icon and gutter-sm.
const WORLD_CITY_X: f32 = PAD + 7.0 * WORLD_ICON_PITCH + GUTTER_SM;
const GUTTER_SM: f32 = 8.0;
/// The empty card's pill: full width on the bottom padding (Stitch's empty Reminders).
const WORLD_ADD: R = TIMER_PILL;
const WORLD_EMPTY: &str = "No time zones";
const WORLD_ADD_LABEL: &str = "+ Add zone";
/// The empty card's globe, 21 DIP.
const GLOBE_PITCH: f32 = 3.0;

/// The middle line of row `i` (the rows hang from the last one).
fn world_cy(i: usize) -> f32 {
    WORLD_LAST_CY - (MAX_ZONES - 1 - i) as f32 * WORLD_ROW
}

/// The "+ ADD ZONE" pill with `rows` rows: the empty card's full-width pill, else the first
/// free row (kept inside the bottom padding); none on a full card.
fn world_add(rows: usize) -> Option<R> {
    match rows {
        0 => Some(WORLD_ADD),
        n if n < MAX_ZONES => {
            let y = (world_cy(n) - matte::BADGE * 0.5).min(UNIT - PAD - matte::BADGE);
            Some(R::new(PAD, y.round(), UNIT - 2.0 * PAD, matte::BADGE))
        }
        _ => None,
    }
}

impl WorldVis {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        ink: &CompositionColorBrush,
        b: &Brushes,
    ) -> Result<Self> {
        let layer = |c: &Compositor| -> Result<ShapeVisual> {
            let v = c.CreateShapeVisual()?;
            v.SetSize(v2(UNIT, UNIT))?;
            body.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let head = layer(c)?;
        let mut label = Txt::new(c, &head, &p.ink2)?;
        label.set_type(sh, "WORLD TIME", matte::LABEL_SM)?;
        ink_at(&label, PAD, PAD)?;
        let header_bottom = PAD + label.ink[3] - label.ink[1];

        let list = layer(c)?;
        let mut lines = Vec::with_capacity(MAX_ZONES - 1);
        for i in 0..MAX_ZONES - 1 {
            let y = (world_cy(i) + WORLD_ROW * 0.5).round();
            let r = R::new(PAD, y, UNIT - 2.0 * PAD, matte::BORDER);
            lines.push(rrect(c, &list, r, 0.0, &p.clear)?.1);
        }
        let mut rows = Vec::with_capacity(MAX_ZONES);
        for i in 0..MAX_ZONES {
            let at = (PAD, (world_cy(i) - 3.5 * WORLD_ICON_PITCH).round());
            let icon = |i| matte::pixel_icon(c, &list, sh, i, at, WORLD_ICON_PITCH, &p.clear);
            rows.push(WorldRowVis {
                sun: icon(dotmatrix::ICON_SUN)?,
                moon: icon(dotmatrix::ICON_MOON)?,
                city: Txt::new(c, &list, &p.white)?,
                time: Txt::new(c, &list, ink)?,
                place: String::new(),
            });
        }
        // The digits are tabular: "00:00" is as wide as any time.
        let widest = sh.shape_spaced("00:00", matte::NUMBER.line())?.size.0;

        // Empty: the globe and the hint, gutter-sm apart, centred between header and pill.
        let empty = layer(c)?;
        let mut hint = Txt::new(c, &empty, &p.ink2)?;
        hint.set_type(sh, WORLD_EMPTY, matte::BODY_SM)?;
        let [l, t, r, bottom] = hint.ink;
        let (_, (gw, gh)) = dotmatrix::ICON_GLOBE.dots(GLOBE_PITCH);
        let top = (header_bottom + WORLD_ADD.y) * 0.5 - (gh + GUTTER_SM + bottom - t) * 0.5;
        let globe_at = ((UNIT * 0.5 - gw * 0.5).round(), top.round());
        let globe = dotmatrix::ICON_GLOBE;
        matte::pixel_icon(c, &empty, sh, globe, globe_at, GLOBE_PITCH, &p.ink2)?;
        hint.at(UNIT * 0.5 - (l + r) * 0.5, top.round() + gh + GUTTER_SM - t)?;
        let mut pill = PillButton::new(c, &empty, b, WORLD_ADD.tuple(), Tone::Lime)?;
        pill.set_label(sh, WORLD_ADD_LABEL)?;
        empty.SetIsVisible(false)?;
        // A secondary action beside rows: the neutral tone.
        let more = layer(c)?;
        let mut add = PillButton::new(c, &more, b, WORLD_ADD.tuple(), Tone::Neutral)?;
        add.set_label(sh, WORLD_ADD_LABEL)?;
        more.SetIsVisible(false)?;
        Ok(WorldVis {
            list,
            empty,
            more,
            add,
            rows,
            lines,
            sun: p.lime.clone(),
            moon: p.rose.clone(),
            hairline: p.fill_soft.clone(),
            text: p.white.clone(),
            ink: ink.clone(),
            clear: p.clear.clone(),
            city_w: UNIT - PAD - widest - GUTTER_SM - WORLD_CITY_X,
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, f: &WorldFace) -> Result<()> {
        if self.shown.as_ref() == Some(f) {
            return Ok(());
        }
        let n = f.rows.len().min(MAX_ZONES);
        self.list.SetIsVisible(n > 0)?;
        self.empty.SetIsVisible(n == 0)?;
        let slot = world_add(n).filter(|_| n > 0);
        self.more.SetIsVisible(slot.is_some())?;
        if let Some(r) = slot {
            self.add.place(r.tuple())?;
        }
        for (i, line) in self.lines.iter().enumerate() {
            line.SetFillBrush(if i + 1 < n {
                &self.hairline
            } else {
                &self.clear
            })?;
        }
        for (i, (v, row)) in self.rows.iter_mut().zip(&f.rows).enumerate() {
            let cy = world_cy(i);
            let (sun, moon) = if row.night {
                (&self.clear, &self.moon)
            } else {
                (&self.sun, &self.clear)
            };
            v.sun.SetFillBrush(sun)?;
            v.moon.SetFillBrush(moon)?;
            if v.place != row.place {
                let label = fit_by(&row.place, self.city_w, |t| {
                    let s = sh.shape_spaced(t, matte::TITLE_SM.line())?;
                    Ok(s.ink[2] - s.ink[0])
                })?;
                if v.city.set_type(sh, &label, matte::TITLE_SM)? {
                    let [l, t, _, bottom] = v.city.ink;
                    v.city.at(WORLD_CITY_X - l, cy - (t + bottom) * 0.5)?;
                }
                row.place.clone_into(&mut v.place);
            }
            if v.time.set_type(sh, &row.time, matte::NUMBER)? {
                let [_, t, r, bottom] = v.time.ink;
                v.time.at(UNIT - PAD - r, cy - (t + bottom) * 0.5)?;
            }
            v.city.brush(&self.text)?;
            v.time.brush(&self.ink)?;
        }
        for v in self.rows.iter().skip(n) {
            v.sun.SetFillBrush(&self.clear)?;
            v.moon.SetFillBrush(&self.clear)?;
            v.city.brush(&self.clear)?;
            v.time.brush(&self.clear)?;
        }
        self.shown = Some(f.clone());
        Ok(())
    }
}

// ---- Photo (Dot-Matrix Bento, Phase 2) ------------------------------------------------------

/// The date badge's disc, DIP: Stitch's 144 px circle on its 256 px card, at our 158.
const PHOTO_BADGE_D: f32 = 90.0;
/// Soft white at 88 % (Stitch's photo-badge-surface), flat; a faint dark hairline keeps its
/// edge on a bright picture and vanishes on a dark one.
const PHOTO_BADGE_FILL: Rgba = rgba(0xFFFFFF, 224);
const PHOTO_BADGE_RING: Rgba = rgba(0x0E0E10, 24);
/// The date, inside the 90 DIP disc with room either side.
const PHOTO_DATE: Type = matte::NUMBER.at(20.0);
const PHOTO_CAPTION: &str = "MEMORIES";
/// Between the date's ink and the caption's, DIP (Stitch gutter-xs).
const PHOTO_GAP: f32 = 4.0;
/// The empty card's pill: full width on the bottom padding (as World Time's).
const PHOTO_CHOOSE: R = TIMER_PILL;
const PHOTO_CHOOSE_LABEL: &str = "Choose photo";
const PHOTO_NONE: &str = "No photo";
const PHOTO_GONE: &str = "Photo unavailable";
/// The empty card's frame icon, 21 DIP (World Time's globe).
const PHOTO_ICON_PITCH: f32 = GLOBE_PITCH;

impl PhotoVis {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        b: &Brushes,
    ) -> Result<Self> {
        let layer = |c: &Compositor| -> Result<ShapeVisual> {
            let v = c.CreateShapeVisual()?;
            v.SetSize(v2(UNIT, UNIT))?;
            v.SetIsVisible(false)?;
            body.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let brush = |v: Rgba| c.CreateColorBrushWithColor(color(v));
        // The inner border: the card shell's own, drawn again over the picture so a dark photo
        // keeps its edge against the wallpaper.
        let frame = layer(c)?;
        let half = matte::BORDER * 0.5;
        let edge = R::new(half, half, UNIT - matte::BORDER, UNIT - matte::BORDER);
        let (_, ring) = rrect(c, &frame, edge, matte::RADIUS - half, &p.clear)?;
        ring.SetStrokeBrush(&brush(matte::OBSIDIAN_BORDER)?)?;
        ring.SetStrokeThickness(matte::BORDER)?;

        let badge = layer(c)?;
        let r = (PHOTO_BADGE_D - matte::BORDER) * 0.5;
        let (_, disc) = circle(c, &badge, UNIT * 0.5, UNIT * 0.5, r)?;
        disc.SetFillBrush(&brush(PHOTO_BADGE_FILL)?)?;
        disc.SetStrokeBrush(&brush(PHOTO_BADGE_RING)?)?;
        disc.SetStrokeThickness(matte::BORDER)?;
        // The disc is light on every surface: dark ink, the muted grey of a light card.
        let date = Txt::new(c, &badge, &brush(matte::INK_ON_LIGHT)?)?;
        let mut caption = Txt::new(c, &badge, &brush(matte::MUTED_ON_LIGHT)?)?;
        caption.set_type(sh, PHOTO_CAPTION, matte::LABEL_XS)?;

        // Empty: the icon and the hint, gutter-sm apart, centred between the top padding and
        // the pill.
        let empty = layer(c)?;
        let mut hint = Txt::new(c, &empty, &p.ink2)?;
        hint.set_type(sh, PHOTO_NONE, matte::BODY_SM)?;
        let [_, t, _, bottom] = hint.ink;
        let icon = dotmatrix::ICON_IMAGE;
        let (_, (gw, gh)) = icon.dots(PHOTO_ICON_PITCH);
        let top = ((PAD + PHOTO_CHOOSE.y) * 0.5 - (gh + GUTTER_SM + bottom - t) * 0.5).round();
        let at = ((UNIT * 0.5 - gw * 0.5).round(), top);
        matte::pixel_icon(c, &empty, sh, icon, at, PHOTO_ICON_PITCH, &p.ink2)?;
        let mut pill = PillButton::new(c, &empty, b, PHOTO_CHOOSE.tuple(), Tone::Lime)?;
        pill.set_label(sh, PHOTO_CHOOSE_LABEL)?;
        Ok(PhotoVis {
            frame,
            badge,
            date,
            caption,
            empty,
            hint,
            hint_top: top + gh + GUTTER_SM,
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, f: &PhotoFace) -> Result<()> {
        if self.shown.as_ref() == Some(f) {
            return Ok(());
        }
        let (picture, date, empty) = match f {
            PhotoFace::Loading => (false, None, None),
            PhotoFace::Shown { date } => (true, date.as_deref(), None),
            PhotoFace::Empty { unavailable } => (false, None, Some(*unavailable)),
        };
        self.frame.SetIsVisible(picture)?;
        self.badge.SetIsVisible(date.is_some())?;
        if let Some(d) = date {
            // The date and the caption as one block on the disc's centre.
            self.date.set_type(sh, d, PHOTO_DATE)?;
            let dh = self.date.ink[3] - self.date.ink[1];
            let ch = self.caption.ink[3] - self.caption.ink[1];
            let top = (UNIT * 0.5 - (dh + PHOTO_GAP + ch) * 0.5).round();
            self.date.ink_centre(UNIT * 0.5, top + dh * 0.5)?;
            self.caption
                .ink_centre(UNIT * 0.5, top + dh + PHOTO_GAP + ch * 0.5)?;
        }
        self.empty.SetIsVisible(empty.is_some())?;
        if let Some(gone) = empty {
            let text = if gone { PHOTO_GONE } else { PHOTO_NONE };
            self.hint.set_type(sh, text, matte::BODY_SM)?;
            let [l, t, r, _] = self.hint.ink;
            self.hint
                .at(UNIT * 0.5 - (l + r) * 0.5, self.hint_top - t)?;
        }
        self.shown = Some(f.clone());
        Ok(())
    }
}

// ---- System Stats (Dot-Matrix Bento, Phase 2) -----------------------------------------------

/// The header's middle line: the badge's, its top on the padding.
const ST_HEAD_CY: f32 = PAD + matte::BADGE * 0.5;
/// The title after the badge: gutter-md (Stitch's card), gutter-sm on the High Load card.
const ST_TEXT_X: f32 = PAD + matte::BADGE + GUTTER_MD;
const ST_PEAK_TEXT_X: f32 = PAD + matte::BADGE + GUTTER_SM;
/// Title caps to subtitle caps, DIP (Stitch's 22 + 16 line boxes).
const ST_STACK_GAP: f32 = 7.0;
/// The page dots (which view: a click steps to the next) right-aligned on the header line:
/// LED-sized dots, the current one lime.
const ST_PAGE_R: f32 = 2.5;
const ST_PAGE_PITCH: f32 = 9.0;
/// The chart band: gutter-md under the badge, down to the bottom padding. The readouts sit on
/// its base line too.
const ST_CHART_TOP: f32 = PAD + matte::BADGE + GUTTER_MD;
const ST_BASE: f32 = UNIT - PAD;
const ST_CHART_H: f32 = ST_BASE - ST_CHART_TOP;
/// The two readouts side by side (Stitch's metric row): a column holds "100%" in LED
/// display-md, its label 8 DIP (gutter-sm) above it: nearer, the capitals touch the dots.
const ST_READOUT: Type = matte::DISPLAY_MD;
const ST_COL_W: f32 = 68.0;
const ST_LABEL_GAP: f32 = GUTTER_SM;
/// Where the bars start: after the two columns (normal), on the padding (High Load).
const ST_CHART_X: f32 = PAD + 2.0 * ST_COL_W + 2.0 * GUTTER_MD;
/// Scale labels to the bars; gaps between bars (slim beside the readouts, Stitch's gap-1.5 on
/// the High Load card).
const ST_SCALE_GAP: f32 = 6.0;
const ST_GAP: f32 = 5.0;
const ST_PEAK_GAP: f32 = 6.0;
/// Rounded tops (Stitch's rounded-t-sm); a measured bar is never thinner than `ST_BAR_MIN`,
/// so a quiet minute still shows.
const ST_BAR_R: f32 = 4.0;
const ST_BAR_MIN: f32 = 2.0;
/// The lime line and its end dot (Stitch's 1 px border and w-1.5).
const ST_LINE_W: f32 = 1.0;
const ST_DOT_R: f32 = 3.0;
/// Air the line's value keeps from the top and base labels when the line nears either.
const ST_LABEL_AIR: f32 = 3.0;
const ST_TITLE: &str = "System stats";
/// The widest scale labels (a load's, a rate's): the column is sized for both.
const ST_SCALE_WIDEST: [&str; 2] = ["100%", "888M"];
/// Stitch's two bar fills, top to base: (offset, alpha) of the accent.
const ST_FADE: [(f32, u8); 3] = [(0.0, 255), (0.68, 89), (1.0, 20)];
const ST_CRITICAL: [(f32, u8); 3] = [(0.0, 255), (0.55, 166), (1.0, 41)];

/// A vertical gradient of `accent` mapped to each shape's own box: one brush fades every bar
/// from its own top.
fn bar_fill(
    c: &Compositor,
    accent: Rgba,
    stops: [(f32, u8); 3],
) -> Result<CompositionLinearGradientBrush> {
    let g = c.CreateLinearGradientBrush()?;
    g.SetMappingMode(CompositionMappingMode::Relative)?;
    g.SetStartPoint(v2(0.0, 0.0))?;
    g.SetEndPoint(v2(0.0, 1.0))?;
    for (at, a) in stops {
        let stop = c.CreateColorGradientStopWithOffsetAndColor(at, color(Rgba { a, ..accent }))?;
        g.ColorStops()?.Append(&stop)?;
    }
    Ok(g)
}

/// The bars' run from `x0` to `x1`: each bar's left edge, and their width. Pure.
fn bar_slots(x0: f32, x1: f32, gap: f32) -> ([f32; STATS_BARS], f32) {
    let n = STATS_BARS as f32;
    let w = ((x1 - x0 - gap * (n - 1.0)) / n).max(1.0);
    (std::array::from_fn(|i| x0 + i as f32 * (w + gap)), w)
}

/// A bar's height for a whole percent: none unmeasured, at least `ST_BAR_MIN`. Pure.
fn bar_h(pct: Option<u8>) -> f32 {
    pct.map_or(0.0, |p| {
        (f32::from(p.min(100)) / 100.0 * ST_CHART_H).max(ST_BAR_MIN)
    })
}

/// Where the line's value sits: on the line, kept clear of the top label's ink bottom
/// (`span.0`) and the base label's ink top (`span.1`). Pure.
fn avg_label_cy(line_y: f32, span: (f32, f32), cap: f32) -> f32 {
    let half = cap * 0.5;
    let (lo, hi) = (span.0 + ST_LABEL_AIR + half, span.1 - ST_LABEL_AIR - half);
    line_y.clamp(lo, hi.max(lo))
}

/// The centre of page dot `i` (of `StatsView::ALL`), the last on the right padding. Pure.
fn page_dot_x(i: usize) -> f32 {
    let last = (StatsView::ALL.len() - 1) as f32;
    WIDE_W - PAD - ST_PAGE_R - (last - i as f32) * ST_PAGE_PITCH
}

struct StatsVis {
    /// The bars (clipped at the base line, so only their tops are round), the lime line with
    /// its dot and value over them, the normal card's subtitle, page dots and readouts, and
    /// the High Load card's percent. Badge, title and the scale's top and base never hide.
    bars_sv: ShapeVisual,
    avg_sv: ShapeVisual,
    normal: ShapeVisual,
    peak_sv: ShapeVisual,
    title: Txt,
    subtitle: Txt,
    pages: Vec<CompositionSpriteShape>,
    labels: [Txt; 2],
    readouts: [Txt; 2],
    peak_pct: Txt,
    top: Txt,
    zero: Txt,
    avg_label: Txt,
    bars: Vec<(CompositionRoundedRectangleGeometry, CompositionSpriteShape)>,
    fade: CompositionLinearGradientBrush,
    critical: CompositionLinearGradientBrush,
    line: CompositionLineGeometry,
    dot: CompositionEllipseGeometry,
    /// The top label's ink: muted, rose on the High Load card.
    muted: CompositionColorBrush,
    rose: CompositionColorBrush,
    /// A page dot: lime (ringed in ink on a light card) or unlit.
    lime: CompositionColorBrush,
    unlit: CompositionColorBrush,
    ring: Option<CompositionColorBrush>,
    /// The view whose page dot is lit.
    page: Option<StatsView>,
    cap_head: f32,
    cap_md: f32,
    cap_xs: f32,
    cap_title: f32,
    /// The bars end this far left of the right padding (the scale labels' column).
    scale_w: f32,
    /// The readout labels' ink top (above the LED cell on the base line).
    label_top: f32,
    /// The bars' left edges and width in the state shown.
    slots: ([f32; STATS_BARS], f32),
    shown: Option<StatsFace>,
}

impl StatsVis {
    #[allow(clippy::too_many_arguments)]
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        ink: &CompositionColorBrush,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let layer = |c: &Compositor| -> Result<ShapeVisual> {
            let v = c.CreateShapeVisual()?;
            v.SetSize(v2(WIDE_W, UNIT))?;
            body.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let cap = |t: Type| -> Result<f32> {
            let s = sh.shape_spaced("H", t.line())?;
            Ok(s.ink[3] - s.ink[1])
        };
        // The bars under everything else (Stitch: the line is z-10 over them). The clip is
        // the visual's own box, placed per state.
        let bars_sv = c.CreateShapeVisual()?;
        bars_sv.SetClip(&c.CreateInsetClip()?)?;
        body.Children()?.InsertAtTop(&bars_sv)?;
        // Pastel rose on Obsidian and Clear; dark ink on White and Blush (rose vanishes on
        // Blush), the same fades.
        let accent = if surface.light() {
            matte::INK_ON_LIGHT
        } else {
            matte::ROSE
        };
        let fade = bar_fill(c, accent, ST_FADE)?;
        let critical = bar_fill(c, accent, ST_CRITICAL)?;
        let mut bars = Vec::with_capacity(STATS_BARS);
        for _ in 0..STATS_BARS {
            let g = c.CreateRoundedRectangleGeometry()?;
            g.SetCornerRadius(v2(ST_BAR_R, ST_BAR_R))?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&fade)?;
            bars_sv.Shapes()?.Append(&s)?;
            bars.push((g, s));
        }

        // The line in matcha lime (dark ink on a light card), its dot lime everywhere, ringed
        // in ink on a light card like the clock's.
        let avg_sv = layer(c)?;
        avg_sv.SetIsVisible(false)?;
        let (line, _) = bar(c, &avg_sv, 0.0, 0.0, 0.0, ST_LINE_W, &p.lime)?;
        let (dot, dot_shape) = circle(c, &avg_sv, 0.0, 0.0, ST_DOT_R)?;
        lime_dot(b, surface, &dot_shape)?;
        let avg_label = Txt::new(c, &avg_sv, &p.lime)?;

        let base = layer(c)?;
        matte::icon_badge(
            c,
            &base,
            sh,
            b,
            (PAD + matte::BADGE * 0.5, ST_HEAD_CY),
            dotmatrix::ICON_CHIP,
            Tone::Rose,
        )?;
        let title = Txt::new(c, &base, ink)?;
        let top = Txt::new(c, &base, &p.ink2)?;
        let zero = Txt::new(c, &base, &p.ink2)?;
        let mut scale_w: f32 = 0.0;
        for widest in ST_SCALE_WIDEST {
            let s = sh.shape_spaced(widest, matte::LABEL_XS.line())?;
            scale_w = scale_w.max(s.ink[2] - s.ink[0]);
        }

        let normal = layer(c)?;
        let subtitle = Txt::new(c, &normal, &p.ink2)?;
        let mut pages = Vec::with_capacity(StatsView::ALL.len());
        for i in 0..StatsView::ALL.len() {
            let (_, s) = circle(c, &normal, page_dot_x(i), ST_HEAD_CY, ST_PAGE_R)?;
            s.SetFillBrush(b.unlit(surface))?;
            pages.push(s);
        }
        let cap_xs = cap(matte::LABEL_XS)?;
        let labels = [
            Txt::new(c, &normal, &p.ink2)?,
            Txt::new(c, &normal, &p.ink2)?,
        ];
        let readouts = [Txt::new(c, &normal, ink)?, Txt::new(c, &normal, ink)?];
        // A LED line's ink box is its whole 7-row cell: every value sits on the base line.
        let led_h = sh.shape_spaced("0", ST_READOUT.line())?.ink[3];

        let peak_sv = layer(c)?;
        peak_sv.SetIsVisible(false)?;
        let peak_pct = Txt::new(c, &peak_sv, &p.rose)?;
        Ok(StatsVis {
            bars_sv,
            avg_sv,
            normal,
            peak_sv,
            title,
            subtitle,
            pages,
            labels,
            readouts,
            peak_pct,
            top,
            zero,
            avg_label,
            bars,
            fade,
            critical,
            line,
            dot,
            muted: p.ink2.clone(),
            rose: p.rose.clone(),
            lime: b.lime().clone(),
            unlit: b.unlit(surface).clone(),
            ring: surface.light().then(|| b.ink(surface).clone()),
            page: None,
            cap_head: cap(matte::HEADLINE_MD)?,
            cap_md: cap(matte::LABEL_MD)?,
            cap_xs,
            cap_title: cap(matte::TITLE_SM)?,
            scale_w,
            label_top: ST_BASE - led_h - ST_LABEL_GAP - cap_xs,
            slots: ([0.0; STATS_BARS], 0.0),
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, f: &StatsFace) -> Result<()> {
        if self.shown.as_ref() == Some(f) {
            return Ok(());
        }
        let state = self.shown.as_ref().map(|s| s.peak) != Some(f.peak);
        if state {
            self.set_state(sh, f.peak)?;
        }
        if f.peak.is_some() {
            if self
                .peak_pct
                .set_type(sh, &f.readouts[0].1, matte::NUMBER)?
            {
                let [_, t, r, bottom] = self.peak_pct.ink;
                self.peak_pct
                    .at(WIDE_W - PAD - r, ST_HEAD_CY - (t + bottom) * 0.5)?;
            }
        } else {
            self.set_normal(sh, f)?;
        }
        // The scale: top on the chart's top, base on its base line, both right-aligned.
        let right = WIDE_W - PAD;
        if self.top.set_type(sh, &f.scale[0], matte::LABEL_XS)? {
            ink_right(&self.top, right, ST_CHART_TOP)?;
        }
        if self.zero.set_type(sh, &f.scale[2], matte::LABEL_XS)? {
            ink_right(&self.zero, right, ST_BASE - self.cap_xs)?;
        }
        // Only what changed is written: a bar whose percent held keeps its shape.
        let old = self.shown.as_ref().filter(|_| !state);
        let (xs, w) = self.slots;
        for (i, ((g, _), pct)) in self.bars.iter().zip(f.bars).enumerate() {
            if old.is_some_and(|o| o.bars[i] == pct) {
                continue;
            }
            let h = bar_h(pct);
            g.SetOffset(v2(xs[i] - xs[0], ST_CHART_H - h))?;
            // Taller by the radius: the round bottom corners hang under the clip.
            g.SetSize(if h > 0.0 {
                v2(w, h + ST_BAR_R)
            } else {
                v2(0.0, 0.0)
            })?;
        }
        self.avg_sv.SetIsVisible(f.avg.is_some())?;
        let moved = old.is_none_or(|o| o.avg != f.avg || o.scale[1] != f.scale[1]);
        if let Some(a) = f.avg.filter(|_| moved) {
            let y = ST_BASE - bar_h(Some(a));
            let x1 = xs[STATS_BARS - 1] + w;
            self.line.SetStart(v2(xs[0], y))?;
            self.line.SetEnd(v2(x1, y))?;
            self.dot.SetCenter(v2(x1, y))?;
            self.avg_label.set_type(sh, &f.scale[1], matte::LABEL_XS)?;
            let span = (ST_CHART_TOP + self.cap_xs, ST_BASE - self.cap_xs);
            let cy = avg_label_cy(y, span, self.cap_xs);
            ink_right(&self.avg_label, right, cy - self.cap_xs * 0.5)?;
        }
        self.shown = Some(f.clone());
        Ok(())
    }

    /// Normal or High Load: the title, which layer shows, the bars' run and fill, the top
    /// label's ink.
    fn set_state(&mut self, sh: &TextShaper, peak: Option<&'static str>) -> Result<()> {
        self.normal.SetIsVisible(peak.is_none())?;
        self.peak_sv.SetIsVisible(peak.is_some())?;
        match peak {
            Some(t) => {
                self.title.set_type(sh, t, matte::TITLE_SM)?;
                ink_at(
                    &self.title,
                    ST_PEAK_TEXT_X,
                    ST_HEAD_CY - self.cap_title * 0.5,
                )?;
            }
            None => {
                self.title.set_type(sh, ST_TITLE, matte::HEADLINE_MD)?;
                ink_at(&self.title, ST_TEXT_X, self.stack_top())?;
            }
        }
        self.top.brush(if peak.is_some() {
            &self.rose
        } else {
            &self.muted
        })?;
        let x0 = if peak.is_some() { PAD } else { ST_CHART_X };
        let x1 = WIDE_W - PAD - self.scale_w - ST_SCALE_GAP;
        let gap = if peak.is_some() { ST_PEAK_GAP } else { ST_GAP };
        self.slots = bar_slots(x0, x1, gap);
        self.bars_sv.SetOffset(v3(x0, ST_CHART_TOP))?;
        self.bars_sv.SetSize(v2(x1 - x0, ST_CHART_H))?;
        let fill = if peak.is_some() {
            &self.critical
        } else {
            &self.fade
        };
        for (_, s) in &self.bars {
            s.SetFillBrush(fill)?;
        }
        Ok(())
    }

    /// The title's caps top on the normal card: title over subtitle, centred on the badge.
    fn stack_top(&self) -> f32 {
        ST_HEAD_CY - (self.cap_head + ST_STACK_GAP + self.cap_md) * 0.5
    }

    /// The normal card's page dots, subtitle and readouts, each written only when it changed.
    fn set_normal(&mut self, sh: &TextShaper, f: &StatsFace) -> Result<()> {
        if self.page != Some(f.view) {
            self.page = Some(f.view);
            for (i, s) in self.pages.iter().enumerate() {
                if i == f.view.index() {
                    s.SetFillBrush(&self.lime)?;
                    if let Some(ring) = &self.ring {
                        s.SetStrokeBrush(ring)?;
                        s.SetStrokeThickness(LIME_RING)?;
                    }
                } else {
                    s.SetFillBrush(&self.unlit)?;
                    s.SetStrokeThickness(0.0)?;
                }
            }
        }
        let room = (page_dot_x(0) - ST_PAGE_R - GUTTER_MD - ST_TEXT_X).max(0.0);
        let summary = fit_by(&f.summary, room, |s| {
            let o = sh.shape_spaced(s, matte::LABEL_MD.line())?;
            Ok(o.ink[2] - o.ink[0])
        })?;
        if self.subtitle.set_type(sh, &summary, matte::LABEL_MD)? {
            let y = self.stack_top() + self.cap_head + ST_STACK_GAP;
            ink_at(&self.subtitle, ST_TEXT_X, y)?;
        }
        for (n, ((label, led), (name, value))) in self
            .labels
            .iter_mut()
            .zip(self.readouts.iter_mut())
            .zip(&f.readouts)
            .enumerate()
        {
            let x = readout_x(n);
            if label.set_type(sh, name, matte::LABEL_XS)? {
                ink_at(label, x, self.label_top)?;
            }
            if led.set_type(sh, value, ST_READOUT)? {
                let [l, _, _, bottom] = led.ink;
                led.at(x - l, ST_BASE - bottom)?;
            }
        }
        Ok(())
    }
}

/// The left edge of readout column `n`.
fn readout_x(n: usize) -> f32 {
    PAD + n as f32 * (ST_COL_W + GUTTER_MD)
}

// ---- Weather (Dot-Matrix Bento, Phase 2) ----------------------------------------------------

/// The temperature in the LED face at display-xl; the hero glyph shares its dot pitch, so the
/// glyph's seven rows stand exactly as tall as the digits (Stitch's 48 x 36 icon).
const WX_TEMP: Type = matte::DISPLAY_XL;
const WX_HERO_PITCH: f32 = WX_TEMP.size * 0.1;
/// The hero glyph's slot: ten dots wide, the temperature a gutter-md after it.
const WX_HERO_W: f32 = 10.0 * WX_HERO_PITCH;
/// The hero row's middle line: the temperature's ink (about 33 DIP) hangs from the top padding.
const WX_HERO_CY: f32 = PAD + 17.0;
const GUTTER_MD: f32 = 12.0;
/// Between stacked labels (H over L, the place over its sky), DIP.
const WX_STACK_GAP: f32 = 4.0;
/// The forecast row: six columns across the content width; in each the weekday, the glyph,
/// the high and the low, this far apart, the low's ink on the bottom padding.
const WX_COL_W: f32 = (WIDE_W - 2.0 * PAD) / FORECAST_DAYS as f32;
const WX_MINI_PITCH: f32 = 3.5;
/// The tallest forecast glyph (snow, six rows).
const WX_MINI_H: f32 = 6.0 * WX_MINI_PITCH;
const WX_ROW_GAP: f32 = 5.0;
/// The placeholder's pill: centred on the bottom padding, half the content width (the
/// Stitch pill is the width of a 1x1 card).
const WX_PILL_W: f32 = (WIDE_W - 2.0 * PAD) * 0.5;
const WX_PILL: R = R::new(
    (WIDE_W - WX_PILL_W) * 0.5,
    UNIT - PAD - matte::BADGE,
    WX_PILL_W,
    matte::BADGE,
);
const WX_HEADER: &str = "WEATHER";
const WX_NONE: &str = "--\u{00B0}";
const WX_RETRY: &str = "Offline \u{2022} Retry";
const WX_SET_PLACE: &str = "Set a place";

/// A two-tone weather glyph: its ink and accent dot layers, re-pathed when the sky changes.
struct GlyphVis {
    ink: (CompositionPathGeometry, CompositionSpriteShape),
    accent: (CompositionPathGeometry, CompositionSpriteShape),
    ink_brush: CompositionColorBrush,
    accent_brush: CompositionColorBrush,
    clear: CompositionColorBrush,
    small: bool,
    sky: Option<Sky>,
}

impl GlyphVis {
    fn new(c: &Compositor, sv: &ShapeVisual, p: &Palette, small: bool) -> Result<Self> {
        let layer = || -> Result<(CompositionPathGeometry, CompositionSpriteShape)> {
            let g = c.CreatePathGeometry()?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&p.clear)?;
            sv.Shapes()?.Append(&s)?;
            Ok((g, s))
        };
        Ok(GlyphVis {
            ink: layer()?,
            accent: layer()?,
            ink_brush: p.white.clone(),
            accent_brush: p.lime.clone(),
            clear: p.clear.clone(),
            small,
            sky: None,
        })
    }

    /// Shows `sky`'s glyph centred on `(cx, cy)` (the slot's middle). An empty layer takes the
    /// clear brush and keeps its last path.
    fn set(&mut self, sh: &TextShaper, sky: Sky, (cx, cy): (f32, f32)) -> Result<()> {
        if self.sky == Some(sky) {
            return Ok(());
        }
        let g = dotmatrix::weather_glyph(sky, self.small);
        let pitch = if self.small {
            WX_MINI_PITCH
        } else {
            WX_HERO_PITCH
        };
        for (icon, (geom, shape), brush) in [
            (g.ink, &self.ink, &self.ink_brush),
            (g.accent, &self.accent, &self.accent_brush),
        ] {
            let (dots, (w, h)) = icon.dots(pitch);
            if dots.is_empty() {
                shape.SetFillBrush(&self.clear)?;
                continue;
            }
            geom.SetPath(&sh.dots(&dots, pitch * dotmatrix::DOT * 0.5)?)?;
            shape.SetOffset(v2((cx - w * 0.5).round(), (cy - h * 0.5).round()))?;
            shape.SetFillBrush(brush)?;
        }
        self.sky = Some(sky);
        Ok(())
    }
}

struct WxDayVis {
    name: Txt,
    glyph: GlyphVis,
    hi: Txt,
    lo: Txt,
}

struct WeatherVis {
    /// The forecast (hero row and six days), or the placeholder: one of them is visible.
    live: ShapeVisual,
    idle: ShapeVisual,
    /// The placeholder's pill, on its own layer (Loading has none).
    action: ShapeVisual,
    pill: PillButton,
    hero: GlyphVis,
    temp: Txt,
    hi: Txt,
    lo: Txt,
    place: Txt,
    condition: Txt,
    days: Vec<WxDayVis>,
    /// Cap heights (ink of "H") of the place's, the sky's and the micro-labels' types: stacked
    /// labels align on their caps whatever their descenders.
    cap_title: f32,
    cap_md: f32,
    cap_xs: f32,
    /// The forecast row's middle lines: weekday, glyph, high, low.
    row_cy: [f32; 4],
    shown: Option<WeatherFace>,
}

impl WeatherVis {
    #[allow(clippy::too_many_arguments)]
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        ink: &CompositionColorBrush,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let layer = |c: &Compositor| -> Result<ShapeVisual> {
            let v = c.CreateShapeVisual()?;
            v.SetSize(v2(WIDE_W, UNIT))?;
            v.SetIsVisible(false)?;
            body.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let cap = |t: Type| -> Result<f32> {
            let s = sh.shape_spaced("H", t.line())?;
            Ok(s.ink[3] - s.ink[1])
        };
        let (cap_title, cap_md, cap_xs) = (
            cap(matte::TITLE_SM)?,
            cap(matte::LABEL_MD)?,
            cap(matte::LABEL_XS)?,
        );

        let live = layer(c)?;
        let hero = GlyphVis::new(c, &live, p, false)?;
        let temp = Txt::new(c, &live, ink)?;
        let hi = Txt::new(c, &live, &p.ink2)?;
        let lo = Txt::new(c, &live, &p.ink2)?;
        let place = Txt::new(c, &live, &p.white)?;
        let condition = Txt::new(c, &live, &p.ink2)?;
        // The forecast column hangs from the bottom padding: low, high, glyph, weekday.
        let lo_cy = UNIT - PAD - cap_xs * 0.5;
        let hi_cy = lo_cy - cap_xs - WX_ROW_GAP;
        let glyph_cy = hi_cy - cap_xs * 0.5 - WX_ROW_GAP - WX_MINI_H * 0.5;
        let name_cy = glyph_cy - WX_MINI_H * 0.5 - WX_ROW_GAP - cap_xs * 0.5;
        let mut days = Vec::with_capacity(FORECAST_DAYS);
        for _ in 0..FORECAST_DAYS {
            days.push(WxDayVis {
                name: Txt::new(c, &live, &p.ink2)?,
                glyph: GlyphVis::new(c, &live, p, true)?,
                hi: Txt::new(c, &live, &p.white)?,
                lo: Txt::new(c, &live, &p.ink2)?,
            });
        }

        // The placeholder: the header and its dim status dot, the dotted cloud beside "--°"
        // centred between the header and the pill.
        let idle = layer(c)?;
        let mut header = Txt::new(c, &idle, &p.ink2)?;
        header.set_type(sh, WX_HEADER, matte::LABEL_SM)?;
        ink_at(&header, PAD, PAD)?;
        let header_h = header.ink[3] - header.ink[1];
        let header_cy = PAD + header_h * 0.5;
        let (_, dot) = circle(c, &idle, WIDE_W - PAD - LIVE_R, header_cy, LIVE_R)?;
        dot.SetFillBrush(b.unlit(surface))?;
        let mut none = Txt::new(c, &idle, &p.ink2)?;
        none.set_type(sh, WX_NONE, WX_TEMP)?;
        let [l, t, r, bottom] = none.ink;
        let outline = dotmatrix::ICON_CLOUD_OUTLINE;
        let (_, (ow, oh)) = outline.dots(WX_HERO_PITCH);
        let x0 = ((WIDE_W - (ow + GUTTER_MD + r - l)) * 0.5).round();
        let cy = ((PAD + header_h + WX_PILL.y) * 0.5).round();
        let at = (x0, (cy - oh * 0.5).round());
        matte::pixel_icon(c, &idle, sh, outline, at, WX_HERO_PITCH, &p.ink2)?;
        none.at(x0 + ow + GUTTER_MD - l, cy - (t + bottom) * 0.5)?;
        let action = layer(c)?;
        let pill = PillButton::new(c, &action, b, WX_PILL.tuple(), Tone::Muted)?;
        Ok(WeatherVis {
            live,
            idle,
            action,
            pill,
            hero,
            temp,
            hi,
            lo,
            place,
            condition,
            days,
            cap_title,
            cap_md,
            cap_xs,
            row_cy: [name_cy, glyph_cy, hi_cy, lo_cy],
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, b: &Brushes, f: &WeatherFace) -> Result<()> {
        if self.shown.as_ref() == Some(f) {
            return Ok(());
        }
        let live = matches!(f, WeatherFace::Live(_));
        self.live.SetIsVisible(live)?;
        self.idle.SetIsVisible(!live)?;
        let action = match f {
            WeatherFace::Live(w) => {
                self.set_live(sh, w)?;
                None
            }
            WeatherFace::Loading => None,
            WeatherFace::Offline => Some((WX_RETRY, Tone::Muted)),
            WeatherFace::Off => Some((WX_SET_PLACE, Tone::Neutral)),
        };
        self.action.SetIsVisible(action.is_some())?;
        if let Some((label, tone)) = action {
            self.pill.set_label(sh, label)?;
            self.pill.set_tone(b, tone)?;
        }
        self.shown = Some(f.clone());
        Ok(())
    }

    fn set_live(&mut self, sh: &TextShaper, w: &WeatherLive) -> Result<()> {
        let cy = WX_HERO_CY;
        self.hero.set(sh, w.sky, (PAD + WX_HERO_W * 0.5, cy))?;
        // The temperature after the glyph, H over L after it, their caps a stack centred on
        // the row's middle line.
        self.temp.set_type(sh, &w.temp, WX_TEMP)?;
        let [l, t, r, bottom] = self.temp.ink;
        let x = PAD + WX_HERO_W + GUTTER_MD;
        self.temp.at(x - l, cy - (t + bottom) * 0.5)?;
        self.hi.set_type(sh, &w.hi, matte::LABEL_XS)?;
        self.lo.set_type(sh, &w.lo, matte::LABEL_XS)?;
        let x = x + (r - l) + GUTTER_SM;
        let top = cy - (2.0 * self.cap_xs + WX_STACK_GAP) * 0.5;
        ink_at(&self.hi, x, top)?;
        ink_at(&self.lo, x, top + self.cap_xs + WX_STACK_GAP)?;
        let width = |t: &Txt| t.ink[2] - t.ink[0];
        let left = x + width(&self.hi).max(width(&self.lo)) + GUTTER_MD;
        // The place over its sky, right-aligned, each cut to the room left of the H / L stack.
        let right = WIDE_W - PAD;
        let room = (right - left).max(0.0);
        let fitted = |text: &str, ty: Type| {
            fit_by(text, room, |s| {
                let o = sh.shape_spaced(s, ty.line())?;
                Ok(o.ink[2] - o.ink[0])
            })
        };
        self.place
            .set_type(sh, &fitted(&w.place, matte::TITLE_SM)?, matte::TITLE_SM)?;
        self.condition
            .set_type(sh, &fitted(&w.condition, matte::LABEL_MD)?, matte::LABEL_MD)?;
        let top = cy - (self.cap_title + WX_STACK_GAP + self.cap_md) * 0.5;
        ink_right(&self.place, right, top)?;
        ink_right(&self.condition, right, top + self.cap_title + WX_STACK_GAP)?;

        let [name_cy, glyph_cy, hi_cy, lo_cy] = self.row_cy;
        for (i, (v, d)) in self.days.iter_mut().zip(&w.days).enumerate() {
            let cx = PAD + (i as f32 + 0.5) * WX_COL_W;
            v.name.set_type(sh, d.name, matte::LABEL_XS)?;
            v.name.ink_centre(cx, name_cy)?;
            v.glyph.set(sh, d.sky, (cx, glyph_cy))?;
            v.hi.set_type(sh, &d.hi, matte::LABEL_XS)?;
            v.hi.ink_centre(cx, hi_cy)?;
            v.lo.set_type(sh, &d.lo, matte::LABEL_XS)?;
            v.lo.ink_centre(cx, lo_cy)?;
        }
        Ok(())
    }
}

/// The countdown (and the picked length) in the LED face; a time past the hour (7 characters)
/// steps down so it fits the 126 DIP row.
fn timer_type(time: &str) -> Type {
    if time.len() > 5 {
        matte::DISPLAY_MD
    } else {
        matte::DISPLAY_LG
    }
}
/// The picker's neighbours (Stitch shows them a step down from the selected length).
const NEIGHBOUR: Type = matte::NUMBER;
/// The done numeral: smaller than the countdown, like Stitch's 36 beside display-lg 40, so the
/// burst fits around it.
const DONE: Type = matte::DISPLAY_LG.at(32.0);
/// The running card's countdown centre line and its progress bar's top: the 28 DIP numeral
/// ink, a 12 DIP gap and a bar pitch, centred on the band.
const COUNT_CY: f32 = PICK_CY - (28.0 + 12.0 + TIMER_PITCH) * 0.5 + 14.0;
const TIMER_BAR_Y: f32 = COUNT_CY + 14.0 + 12.0;
/// Under the typed length's field.
const ENTRY_HINT: &str = "MINUTES, THEN ENTER";
/// The progress bar: 12 segments like Stitch's, across the content width.
const TIMER_DOTS: usize = 12;
const TIMER_PITCH: f32 = (UNIT - 2.0 * PAD) / TIMER_DOTS as f32;
/// The status dot's radius, DIP (Stitch's 8 px dot).
const LIVE_R: f32 = 3.0;

impl TimerVis {
    #[allow(clippy::too_many_arguments)]
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        ink: &CompositionColorBrush,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let layer = |c: &Compositor| -> Result<ShapeVisual> {
            let v = c.CreateShapeVisual()?;
            v.SetSize(v2(UNIT, UNIT))?;
            body.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        // The field goes first so the digits draw over it. A pill without a label is the
        // design system's lime field.
        let entry = layer(c)?;
        PillButton::new(c, &entry, b, TIMER_FIELD.tuple(), Tone::Lime)?;
        let mut hint = Txt::new(c, &entry, &p.ink2)?;
        hint.set_type(sh, ENTRY_HINT, matte::LABEL_XS)?;
        let [l, t, r, bottom] = hint.ink;
        let hint_cy = (TIMER_FIELD.y + TIMER_FIELD.h + TIMER_PILL_Y) * 0.5;
        hint.at(UNIT * 0.5 - (l + r) * 0.5, hint_cy - (t + bottom) * 0.5)?;
        entry.SetIsVisible(false)?;
        let sv = layer(c)?;
        let mut header = Txt::new(c, &sv, &p.lime)?;
        header.set_type(sh, "FOCUS TIMER", matte::LABEL_SM)?;
        let header_cy = PAD + (header.ink[3] - header.ink[1]) * 0.5;
        let time = Txt::new(c, &sv, ink)?;
        let pill = PillButton::new(c, &sv, b, TIMER_PILL.tuple(), Tone::Lime)?;
        let picker = layer(c)?;
        let prev = Txt::new(c, &picker, &p.ink2)?;
        let next = Txt::new(c, &picker, &p.ink2)?;
        let live = layer(c)?;
        let g = c.CreateEllipseGeometry()?;
        g.SetCenter(v2(UNIT - PAD - LIVE_R, header_cy))?;
        g.SetRadius(v2(LIVE_R, LIVE_R))?;
        let live_dot = c.CreateSpriteShapeWithGeometry(&g)?;
        lime_dot(b, surface, &live_dot)?;
        live.Shapes()?.Append(&live_dot)?;
        // The burst sits around the done numeral, measured once: its string never changes.
        let burst = layer(c)?;
        let done = sh.shape_spaced("00:00", DONE.line())?;
        let [l, t, r, bottom] = done.ink;
        let (big, small) = burst_dots((r - l) * 0.5, (bottom - t) * 0.5);
        for (dots, radius) in [(&big[..], 1.6), (&small[..], 1.2)] {
            let centres: Vec<(f32, f32)> = dots
                .iter()
                .map(|&(x, y)| (UNIT * 0.5 + x, PICK_CY + y))
                .collect();
            let g = c.CreatePathGeometry()?;
            g.SetPath(&sh.dots(&centres, radius)?)?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&p.lime)?;
            burst.Shapes()?.Append(&s)?;
        }
        let reset = layer(c)?;
        matte::icon_badge(
            c,
            &reset,
            sh,
            b,
            (TIMER_RESET.cx(), TIMER_RESET.cy()),
            dotmatrix::ICON_CROSS,
            Tone::Neutral,
        )?;
        let bar = LedDotBar::new(
            c,
            body,
            sh,
            (PAD, TIMER_BAR_Y, UNIT - 2.0 * PAD),
            TIMER_DOTS,
            (&p.lime, b.unlit(surface)),
        )?;
        Ok(TimerVis {
            header,
            time,
            picker,
            entry,
            prev,
            next,
            live,
            live_dot,
            burst,
            reset,
            pill,
            bar,
            ink: ink.clone(),
            lime: p.lime.clone(),
            muted: p.ink2.clone(),
            header_cy,
            bar_key: None,
            shown: None,
        })
    }

    fn set(&mut self, c: &Compositor, sh: &TextShaper, b: &Brushes, f: &TimerFace) -> Result<()> {
        if self.shown.as_ref() == Some(f) {
            return Ok(());
        }
        let st = f.state;
        let relaid = self.shown.as_ref().map(|s| (s.state, s.brk)) != Some((st, f.brk));
        if relaid {
            let (header, pill) = timer_labels(st, f.brk);
            self.header.set_type(sh, header, matte::LABEL_SM)?;
            let [l, t, r, bottom] = self.header.ink;
            let y = self.header_cy - (t + bottom) * 0.5;
            // Idle and done centre their header (Stitch); a live card puts its dot beside it.
            match st {
                TimerState::Idle | TimerState::Done | TimerState::Entry => {
                    self.header.at(UNIT * 0.5 - (l + r) * 0.5, y)?
                }
                TimerState::Running | TimerState::Paused => self.header.at(PAD - l, y)?,
            }
            let live = matches!(st, TimerState::Running | TimerState::Paused);
            self.live.SetIsVisible(live)?;
            self.live_dot.SetFillBrush(if st == TimerState::Paused {
                &self.muted
            } else {
                b.lime()
            })?;
            self.picker.SetIsVisible(st == TimerState::Idle)?;
            self.entry.SetIsVisible(st == TimerState::Entry)?;
            self.burst.SetIsVisible(st == TimerState::Done)?;
            self.reset.SetIsVisible(st == TimerState::Paused)?;
            self.bar.set_visible(live)?;
            // Pause is the rose pill (Stitch); every other step forward is lime.
            let tone = if st == TimerState::Running {
                Tone::Rose
            } else {
                Tone::Lime
            };
            self.pill.set_tone(b, tone)?;
            let rect = if st == TimerState::Paused {
                TIMER_RESUME
            } else {
                TIMER_PILL
            };
            self.pill.place(rect.tuple())?;
            self.pill.set_label(sh, pill)?;
            self.time.brush(if st == TimerState::Done {
                &self.lime
            } else {
                &self.ink
            })?;
            // The numeral's size and centre line change with the state: shape it again.
            self.time.text.clear();
        }
        let typed = f.entry.as_deref().filter(|e| !e.is_empty());
        let (text, t, cy) = match st {
            TimerState::Done => (f.time.as_str(), DONE, PICK_CY),
            // The digits typed, or the picked length as a muted placeholder.
            TimerState::Entry => (typed.unwrap_or(&f.time), matte::DISPLAY_LG, PICK_CY),
            TimerState::Idle => (f.time.as_str(), timer_type(&f.time), PICK_CY),
            TimerState::Running | TimerState::Paused => {
                (f.time.as_str(), timer_type(&f.time), COUNT_CY)
            }
        };
        if st == TimerState::Entry {
            self.time.brush(if typed.is_some() {
                &self.lime
            } else {
                &self.muted
            })?;
        }
        if self.time.set_type(sh, text, t)? {
            let [l, top, r, bottom] = self.time.ink;
            self.time
                .at(UNIT * 0.5 - (l + r) * 0.5, cy - (top + bottom) * 0.5)?;
        }
        if st == TimerState::Idle {
            for (txt, s, ncy) in [
                (&mut self.prev, &f.prev, PICK_CY - PICK_DY),
                (&mut self.next, &f.next, PICK_CY + PICK_DY),
            ] {
                // An end of the range shows no neighbour (a space keeps the outline valid).
                let s = if s.is_empty() { " " } else { s.as_str() };
                if txt.set_type(sh, s, NEIGHBOUR)? {
                    let [l, top, r, bottom] = txt.ink;
                    txt.at(UNIT * 0.5 - (l + r) * 0.5, ncy - (top + bottom) * 0.5)?;
                }
            }
        }
        // The bar: DWM steps it dot by dot while the session runs, so T0 only wakes for the
        // seconds of the countdown text; paused, it holds.
        let key = (st, f.anchor);
        if self.bar_key != Some(key) {
            match st {
                TimerState::Running => self.bar.run(c, f.progress, f.left_ms as i64)?,
                TimerState::Paused => self.bar.set(f.progress)?,
                TimerState::Idle | TimerState::Done | TimerState::Entry => self.bar.set(0.0)?,
            }
            self.bar_key = Some(key);
        }
        self.shown = Some(f.clone());
        Ok(())
    }
}

/// A point, DIP.
type Pt = (f32, f32);

/// The done numeral's lime burst around its ink box (half-width `hw`, half-height `hh`),
/// offsets from its centre: nine dots on an ellipse 12-13 DIP outside the box (Stitch's pattern:
/// a big dot on top, small diagonals, small sides, big lower sides, small lower diagonals).
/// Big dots first. Pure.
pub fn burst_dots(hw: f32, hh: f32) -> ([Pt; 3], [Pt; 6]) {
    let (a, b) = (hw + 12.0, hh + 13.0);
    let at = |deg: f32| {
        let r = deg.to_radians();
        (a * r.cos(), b * r.sin())
    };
    let pair = |deg: f32| {
        let (x, y) = at(deg);
        [(-x, y), (x, y)]
    };
    let [l10, r10] = pair(10.0);
    let [l45, r45] = pair(-45.0);
    let [l20, r20] = pair(-20.0);
    let [l50, r50] = pair(50.0);
    ([(0.0, -b), l10, r10], [l45, r45, l20, r20, l50, r50])
}

/// The Timer card's header and pill label (sentence case: the pill upper-cases it, the
/// widget menu shows it as is). Pure.
pub fn timer_labels(s: TimerState, brk: bool) -> (&'static str, &'static str) {
    let header = if brk { "BREAK" } else { "FOCUS TIMER" };
    match s {
        TimerState::Idle | TimerState::Entry => ("FOCUS TIMER", "Start session"),
        TimerState::Running => (header, "Pause"),
        TimerState::Paused => (header, "Resume"),
        TimerState::Done => ("SESSION DONE", "Start break"),
    }
}

impl MediaVis {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let layer = || -> Result<ShapeVisual> {
            let v = c.CreateShapeVisual()?;
            v.SetSize(v2(UNIT, UNIT))?;
            body.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let border = if surface == Surface::Obsidian {
            b.tone(Tone::Neutral).0
        } else {
            &p.clear
        };

        // Playing: the title stack beside the art (centred on it), the heart, the band.
        let playing = layer()?;
        let (t1, title_h) = cap_line(sh, matte::TITLE_SM, 0.0)?;
        let (t2, artist_h) = cap_line(sh, matte::LABEL_XS, 0.0)?;
        let gap = 6.0;
        let stack_top = |cy: f32| (cy - (title_h + gap + artist_h) * 0.5).round();
        let top = stack_top(PAD + NP_ART * 0.5);
        let stack = [top + t1, top + title_h + gap + t2];
        let (_, (hw, hh)) = dotmatrix::ICON_HEART.dots(NP_NOTE_PITCH);
        let heart_x = UNIT - PAD - hw;
        let heart_at = (heart_x, top + title_h * 0.5 - hh * 0.5);
        matte::pixel_icon(
            c,
            &playing,
            sh,
            dotmatrix::ICON_HEART,
            heart_at,
            NP_NOTE_PITCH,
            &p.rose,
        )?;
        let rule = R::new(PAD, NP_BAND_Y, UNIT - 2.0 * PAD, matte::BORDER);
        rrect(c, &playing, rule, 0.0, &p.fill_soft)?;
        let (_, (_, nh)) = dotmatrix::ICON_NOTE.dots(NP_NOTE_PITCH);
        let note_at = (PAD, NP_BAND_CY - nh * 0.5 + NP_NOTE_PITCH * 0.5);
        let note = matte::pixel_icon(
            c,
            &playing,
            sh,
            dotmatrix::ICON_NOTE,
            note_at,
            NP_NOTE_PITCH,
            &p.clear,
        )?;
        let (b0, band_h) = cap_line(sh, matte::BODY_SM, 0.0)?;
        let band_y = (NP_BAND_CY - band_h * 0.5).round() + b0;

        // Paused: MEDIA and the pill on the header line, the dimmed art row, the transport
        // on the bottom padding.
        let paused = layer()?;
        let mut media = Txt::new(c, &paused, &p.ink2)?;
        media.set_type(sh, "MEDIA", matte::LABEL_XS)?;
        let [l, t, _, bottom] = media.ink;
        media.at(PAD - l, NP_HEADER_CY - (t + bottom) * 0.5)?;
        let mut badge = StatusBadge::new(c, &paused, b)?;
        badge.set(
            sh,
            b,
            surface,
            Status::Plain,
            MediaState::Paused.label(),
            (UNIT - PAD, NP_HEADER_CY),
        )?;
        let top = stack_top(NP_PAUSED_ART_Y + NP_ART * 0.5);
        let p_stack = [top + t1, top + title_h + gap + t2];

        // Idle: MEDIA, Stitch's dot note over "Nothing playing", OPEN PLAYER.
        let idle = layer()?;
        let mut head = Txt::new(c, &idle, &p.ink2)?;
        head.set_type(sh, "MEDIA", matte::LABEL_XS)?;
        ink_at(&head, PAD, PAD)?;
        let header_bottom = PAD + head.ink[3] - head.ink[1];
        let mut hint = Txt::new(c, &idle, &p.ink2)?;
        hint.set_type(sh, NP_EMPTY, matte::BODY_SM)?;
        // The note's dots span 6.2..30.2 down and 8.8..27.8 across its box.
        let (note_top, note_h, note_cx) = (6.2, 24.0, 18.3);
        let hint_h = hint.ink[3] - hint.ink[1];
        let block = note_h + GUTTER_SM + hint_h;
        let top = ((header_bottom + TIMER_PILL.y) * 0.5 - block * 0.5).round();
        let at = (UNIT * 0.5 - note_cx, top - note_top);
        for (dots, r) in [(&NP_IDLE_NOTE[..], 1.8), (&NP_IDLE_HEAD[..], 2.2)] {
            let centres: Vec<(f32, f32)> =
                dots.iter().map(|&(x, y)| (at.0 + x, at.1 + y)).collect();
            let g = c.CreatePathGeometry()?;
            g.SetPath(&sh.dots(&centres, r)?)?;
            let s = c.CreateSpriteShapeWithGeometry(&g)?;
            s.SetFillBrush(&p.ink2)?;
            idle.Shapes()?.Append(&s)?;
        }
        let [l, t, r, _] = hint.ink;
        hint.at(UNIT * 0.5 - (l + r) * 0.5, top + note_h + GUTTER_SM - t)?;
        let mut pill = PillButton::new(c, &idle, b, TIMER_PILL.tuple(), Tone::Neutral)?;
        pill.set_label(sh, NP_OPEN)?;
        drop((media, head, hint, pill));

        // The art tile and the transport, shared by the playing and paused cards.
        let tile = ArtTile::new(
            c,
            sh,
            body,
            (NP_ART, NP_ART_R, 2.4),
            b.unlit(surface),
            &p.ink2,
            border,
            &p.clear,
        )?;
        let transport_v = c.CreateShapeVisual()?;
        let th = 2.0 * NP_PLAY_R + 2.0;
        transport_v.SetSize(v2(UNIT, th))?;
        body.Children()?.InsertAtTop(&transport_v)?;
        let transport = Transport::new(
            c,
            sh,
            &transport_v,
            b,
            &p.clear,
            (NP_CX, th * 0.5),
            (NP_SMALL_R, NP_PLAY_R),
            (1.5, 2.0),
        )?;
        for v in [&playing, &paused, &idle] {
            v.SetIsVisible(false)?;
        }
        Ok(MediaVis {
            title: Txt::new(c, &playing, &p.white)?,
            artist: Txt::new(c, &playing, &p.ink2)?,
            note,
            band: Txt::new(c, &playing, &p.white)?,
            badge,
            p_title: Txt::new(c, &paused, &p.ink2)?,
            p_artist: Txt::new(c, &paused, &p.ink2)?,
            playing,
            paused,
            idle,
            tile,
            transport_v,
            transport,
            stack,
            p_stack,
            band_y,
            heart_x,
            surface,
            lime: p.lime.clone(),
            muted: p.ink2.clone(),
            clear: p.clear.clone(),
            shown: None,
        })
    }

    fn set(
        &mut self,
        c: &Compositor,
        sh: &TextShaper,
        p: &Palette,
        b: &Brushes,
        f: &MediaFace,
    ) -> Result<()> {
        let old = self.shown.take();
        let state = f.state;
        let fresh = old.as_ref().is_none_or(|o| o.state != state);
        if fresh {
            self.playing.SetIsVisible(state == MediaState::Playing)?;
            self.paused
                .SetIsVisible(matches!(state, MediaState::Paused | MediaState::Stopped))?;
            self.idle.SetIsVisible(state == MediaState::Idle)?;
            let session = state != MediaState::Idle;
            self.tile.root.SetIsVisible(session)?;
            self.transport_v.SetIsVisible(session)?;
            let playing = state == MediaState::Playing;
            let (art_y, cy) = if playing {
                (PAD, NP_PLAYING_CY)
            } else {
                (NP_PAUSED_ART_Y, NP_PAUSED_CY)
            };
            self.tile.place(PAD, art_y)?;
            self.tile.dim(!playing)?;
            self.transport_v
                .SetOffset(v3(0.0, cy - (NP_PLAY_R + 1.0)))?;
            self.transport.set(state)?;
            if session && !playing {
                self.badge.set(
                    sh,
                    b,
                    self.surface,
                    Status::Plain,
                    state.label(),
                    (UNIT - PAD, NP_HEADER_CY),
                )?;
            }
        }
        let text_changed = |o: &MediaFace| o.title != f.title || o.artist != f.artist;
        match state {
            MediaState::Playing => {
                if fresh || old.as_ref().is_some_and(text_changed) {
                    let w = self.heart_x - 4.0 - NP_TEXT_X;
                    let t = fit_type(sh, &f.title, matte::TITLE_SM, w)?;
                    self.title.set_type(sh, &t, matte::TITLE_SM)?;
                    self.title
                        .at(NP_TEXT_X - self.title.ink[0], self.stack[0])?;
                    let a = fit_type(sh, &f.artist, matte::LABEL_XS, UNIT - PAD - NP_TEXT_X)?;
                    self.artist.set_type(sh, &a, matte::LABEL_XS)?;
                    self.artist
                        .at(NP_TEXT_X - self.artist.ink[0], self.stack[1])?;
                }
                if fresh
                    || old
                        .as_ref()
                        .is_some_and(|o| o.band != f.band || o.lyric != f.lyric)
                {
                    let line = fit_type(sh, &f.band, matte::BODY_SM, UNIT - PAD - NP_BAND_X)?;
                    self.band.set_type(sh, &line, matte::BODY_SM)?;
                    self.band.at(NP_BAND_X - self.band.ink[0], self.band_y)?;
                    // The lyric line in the card's ink, the album muted; the note lit for
                    // lyrics, muted for the album, gone with nothing to show.
                    self.band
                        .brush(if f.lyric { &p.white } else { &self.muted })?;
                    let note = if f.lyric {
                        &self.lime
                    } else if f.band.is_empty() {
                        &self.clear
                    } else {
                        &self.muted
                    };
                    self.note.SetFillBrush(note)?;
                }
            }
            MediaState::Paused | MediaState::Stopped => {
                if fresh || old.as_ref().is_some_and(text_changed) {
                    let w = UNIT - PAD - NP_TEXT_X;
                    let t = fit_type(sh, &f.title, matte::TITLE_SM, w)?;
                    self.p_title.set_type(sh, &t, matte::TITLE_SM)?;
                    self.p_title
                        .at(NP_TEXT_X - self.p_title.ink[0], self.p_stack[0])?;
                    let a = fit_type(sh, &f.artist, matte::LABEL_XS, w)?;
                    self.p_artist.set_type(sh, &a, matte::LABEL_XS)?;
                    self.p_artist
                        .at(NP_TEXT_X - self.p_artist.ink[0], self.p_stack[1])?;
                }
            }
            MediaState::Idle => {}
        }
        let restart = old.as_ref().is_none_or(|o| {
            o.anchor != f.anchor || o.state != state || o.total_ms != f.total_ms || o.live != f.live
        });
        if restart && state != MediaState::Idle {
            run_ring(c, p, &self.transport.arc, f)?;
        }
        self.shown = Some(f.clone());
        Ok(())
    }
}

impl RemVis {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let layer = || -> Result<ShapeVisual> {
            let v = c.CreateShapeVisual()?;
            v.SetSize(v2(UNIT, UNIT))?;
            body.Children()?.InsertAtTop(&v)?;
            Ok(v)
        };
        let ink = RemInk::new(p, b, surface);

        // The day's list: badge, "Reminders" over "X/Y done" centred on it.
        let list = layer()?;
        let c0 = REM_BADGE_C;
        matte::icon_badge(c, &list, sh, b, (c0, c0), dotmatrix::ICON_CHECK, Tone::Rose)?;
        let mut title = Txt::new(c, &list, &p.white)?;
        title.set_type(sh, "Reminders", matte::TITLE_SM)?;
        let mut sub = Txt::new(c, &list, &p.ink2)?;
        sub.set_type(sh, "0/0 done", matte::LABEL_XS)?;
        let (th, sh_) = (title.ink[3] - title.ink[1], sub.ink[3] - sub.ink[1]);
        let gap = 4.0;
        let top = (c0 - (th + gap + sh_) * 0.5).round();
        ink_at(&title, REM_TEXT_X, top)?;
        let sub_top = top + th + gap;
        ink_at(&sub, REM_TEXT_X, sub_top)?;
        drop(title);
        let mut rows = Vec::with_capacity(CARD_ROWS);
        for i in 0..CARD_ROWS {
            let cy = rem_row_cy(i);
            let (dot, core) = rem_mark(c, &list, (PAD + REM_DOT_R, cy), REM_DOT_R, &p.clear)?;
            let title = Txt::new(c, &list, &p.white)?;
            let strike = rrect(c, &list, R::new(0.0, 0.0, 0.0, 0.0), 0.0, &p.clear)?;
            rows.push(RemRowVis {
                dot,
                core,
                title,
                strike,
            });
        }
        let mut letters = Vec::with_capacity(REM_LETTERS.len());
        for (i, l) in REM_LETTERS.iter().enumerate() {
            let mut t = Txt::new(c, &list, &p.ink2)?;
            t.set_type(sh, l, matte::LABEL_XS)?;
            let [_, top, _, bottom] = t.ink;
            t.ink_centre(rem_col_cx(i), REM_LETTERS_BOTTOM - (bottom - top) * 0.5)?;
            letters.push(t);
        }
        let mut leds = Vec::with_capacity(REM_DAYS);
        for y in REM_LED_Y {
            for i in 0..7 {
                let (_, d) = circle(c, &list, rem_col_cx(i), y, REM_LED_R)?;
                d.SetFillBrush(&ink.unlit)?;
                leds.push(d);
            }
        }

        // Empty: the label every small card without a badge has, the pixel check and the hint
        // centred between it and the full-width pill.
        let empty = layer()?;
        let mut head = Txt::new(c, &empty, &p.ink2)?;
        head.set_type(sh, REM_HEADER, matte::LABEL_SM)?;
        ink_at(&head, PAD, PAD)?;
        let header_bottom = PAD + head.ink[3] - head.ink[1];
        let mut hint = Txt::new(c, &empty, &p.ink2)?;
        hint.set_type(sh, REM_EMPTY, matte::BODY_SM)?;
        let (check_top, check_h) = (5.0, 23.0);
        let hint_h = hint.ink[3] - hint.ink[1];
        let top =
            ((header_bottom + WORLD_ADD.y) * 0.5 - (check_h + GUTTER_SM + hint_h) * 0.5).round();
        let at = (UNIT * 0.5 - 20.0, top - check_top);
        let centres: Vec<(f32, f32)> = REM_CHECK
            .iter()
            .map(|&(x, y)| (at.0 + x, at.1 + y))
            .collect();
        let g = c.CreatePathGeometry()?;
        g.SetPath(&sh.dots(&centres, 2.0)?)?;
        let check = c.CreateSpriteShapeWithGeometry(&g)?;
        check.SetFillBrush(&p.lime)?;
        empty.Shapes()?.Append(&check)?;
        let [l, t, r, _] = hint.ink;
        hint.at(UNIT * 0.5 - (l + r) * 0.5, top + check_h + GUTTER_SM - t)?;
        let mut pill = PillButton::new(c, &empty, b, WORLD_ADD.tuple(), Tone::Lime)?;
        pill.set_label(sh, REM_ADD_LABEL)?;
        empty.SetIsVisible(false)?;
        drop((head, hint, pill));
        Ok(RemVis {
            list,
            empty,
            sub,
            sub_top,
            rows,
            letters,
            leds,
            ink,
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, f: &RemindersFace) -> Result<()> {
        if self.shown.as_ref() == Some(f) {
            return Ok(());
        }
        let empty = f.done >= f.total;
        self.list.SetIsVisible(!empty)?;
        self.empty.SetIsVisible(empty)?;
        if self
            .sub
            .set_type(sh, &format!("{}/{} done", f.done, f.total), matte::LABEL_XS)?
        {
            ink_at(&self.sub, REM_TEXT_X, self.sub_top)?;
        }
        let dy = strike_dy(sh, matte::BODY_SM)?;
        let w = UNIT - PAD - REM_TITLE_X;
        for (i, v) in self.rows.iter_mut().enumerate() {
            let row = f.rows.get(i).filter(|_| !empty);
            let label = match row {
                Some(r) => fit_type(sh, &r.title, matte::BODY_SM, w)?,
                None => String::new(),
            };
            if v.title.set_type(sh, &label, matte::BODY_SM)? {
                v.title.left_mid(REM_TITLE_X, rem_row_cy(i))?;
            }
            self.ink.mark(&v.dot, &v.core, row.map(|r| r.state))?;
            self.ink
                .title(v, row.map_or(RemState::Open, |r| r.state), dy)?;
        }
        for (i, t) in self.letters.iter().enumerate() {
            t.brush(if i == f.today {
                &self.ink.text
            } else {
                &self.ink.muted
            })?;
        }
        for (d, lit) in self.leds.iter().zip(f.lit) {
            d.SetFillBrush(if lit { &self.ink.lit } else { &self.ink.unlit })?;
        }
        self.shown = Some(f.clone());
        Ok(())
    }
}

// ---- the Audio Visualizer (Dot-Matrix Bento, Phase 2) ----------------------------------------

/// Where the waveform's box sits for a widest label `label_w` DIP wide: centred between the
/// label and the button, never over the label. Pure.
fn wave_at(label_w: f32) -> (f32, f32) {
    let left = AU_LABEL_X + label_w + AU_GAP;
    let right = AU_BUTTON_X - AU_BUTTON_R - AU_GAP;
    let x = ((left + right - wave::W) * 0.5).max(left);
    (x.round(), ((SLIM_H - wave::H) * 0.5).round())
}

struct AudioVis {
    dot: CompositionSpriteShape,
    label: Txt,
    disc: CompositionSpriteShape,
    /// One icon shape: its path swaps between the speaker sounding and crossed out.
    icon: CompositionSpriteShape,
    icon_geom: CompositionPathGeometry,
    speaker: CompositionPath,
    speaker_off: CompositionPath,
    wave: DotWave,
    surface: Surface,
    shown: Option<AudioState>,
}

impl AudioVis {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        b: &Brushes,
        surface: Surface,
    ) -> Result<Self> {
        let sv = c.CreateShapeVisual()?;
        sv.SetSize(v2(WIDE_W, SLIM_H))?;
        body.Children()?.InsertAtTop(&sv)?;
        let (_, dot) = circle(c, &sv, PAD + AU_DOT_R, AU_CY, AU_DOT_R)?;
        let label = Txt::new(c, &sv, &p.ink2)?;
        let widest = sh.shape_spaced(AU_WIDEST, matte::LABEL_SM.line())?;
        // The speaker button: the tone's disc and border, the icon in its accent.
        let (_, disc) = circle(
            c,
            &sv,
            AU_BUTTON_X,
            AU_CY,
            AU_BUTTON_R - matte::BORDER * 0.5,
        )?;
        disc.SetStrokeThickness(matte::BORDER)?;
        // Both icons are 8 x 7 at a 2 DIP pitch, centred on the button.
        let pitch = 2.0;
        let path = |i: dotmatrix::PixelIcon| -> Result<CompositionPath> {
            let (dots, (w, h)) = i.dots(pitch);
            let at: Vec<(f32, f32)> = dots
                .iter()
                .map(|(x, y)| (AU_BUTTON_X - w * 0.5 + x, AU_CY - h * 0.5 + y))
                .collect();
            sh.dots(&at, pitch * dotmatrix::DOT * 0.5)
        };
        let speaker = path(dotmatrix::ICON_SPEAKER)?;
        let speaker_off = path(dotmatrix::ICON_SPEAKER_OFF)?;
        let icon_geom = c.CreatePathGeometry()?;
        icon_geom.SetPath(&speaker)?;
        let icon = c.CreateSpriteShapeWithGeometry(&icon_geom)?;
        icon.SetFillBrush(&p.clear)?;
        sv.Shapes()?.Append(&icon)?;
        let wave = DotWave::new(
            c,
            sh,
            body,
            wave_at(widest.ink[2] - widest.ink[0]),
            b,
            surface,
        )?;
        Ok(AudioVis {
            dot,
            label,
            disc,
            icon,
            icon_geom,
            speaker,
            speaker_off,
            wave,
            surface,
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, b: &Brushes, state: AudioState) -> Result<()> {
        if self.shown == Some(state) {
            return Ok(());
        }
        let surface = self.surface;
        self.label.set_type(sh, state.label(), matte::LABEL_SM)?;
        let [l, t, _, bottom] = self.label.ink;
        self.label.at(AU_LABEL_X - l, AU_CY - (t + bottom) * 0.5)?;
        // Lime while live (ringed in ink on a light card), the unlit dot otherwise.
        if state == AudioState::Live {
            lime_dot(b, surface, &self.dot)?;
        } else {
            self.dot.SetFillBrush(b.unlit(surface))?;
            self.dot.SetStrokeThickness(0.0)?;
        }
        // Stitch: the rose speaker while it sounds, the muted grey one crossed out.
        let muted = state == AudioState::Muted;
        let (fill, border, ink) = b.tone(if muted { Tone::Muted } else { Tone::Rose });
        self.disc.SetFillBrush(fill)?;
        self.disc.SetStrokeBrush(border)?;
        self.icon_geom.SetPath(if muted {
            &self.speaker_off
        } else {
            &self.speaker
        })?;
        self.icon.SetFillBrush(ink)?;
        self.wave.set_live(state == AudioState::Live)?;
        self.shown = Some(state);
        Ok(())
    }
}

// ---- the Calendar (Dot-Matrix Bento, Phase 2) ------------------------------------------------

/// Between the dot grid and the weekday labels.
const CAL_LABEL_GAP: f32 = 8.0;
/// The least room between two footer labels; tighter, the first label goes.
const CAL_FOOT_GAP: f32 = 12.0;
/// The ink ring around today and a reminder's day on White and Blush.
const CAL_RING: f32 = 1.5;
/// Footer labels at most (`calendar::face` gives two to four).
const CAL_FOOT_MAX: usize = 4;

/// The open dot (this month, still ahead) and the dim one (after this month) on `s`: white on
/// Blush as in Stitch, blush on White, a mid grey and the unlit grey on the dark surfaces.
/// Pure.
fn cal_tones(s: Surface) -> (Rgba, Rgba) {
    match s {
        Surface::Blush => (matte::WHITE, matte::DOT_DIM_LIGHT),
        Surface::White => (matte::BLUSH, matte::DOT_DIM_LIGHT),
        Surface::Obsidian => (matte::MUTED_ON_LIGHT, matte::DOT_DIM),
        Surface::Clear => (matte::MUTED_ON_GLASS, matte::DOT_DIM_GLASS),
    }
}

/// The first footer label shown, from the labels' ink `widths` (left to right) in `room` DIP:
/// the leading ones go until the rest fit `CAL_FOOT_GAP` apart. Pure.
fn foot_first(widths: &[f32], room: f32) -> usize {
    (0..widths.len())
        .find(|&i| {
            let w = &widths[i..];
            w.iter().sum::<f32>() + CAL_FOOT_GAP * w.len().saturating_sub(1) as f32 <= room
        })
        .unwrap_or(widths.len().saturating_sub(1))
}

struct CalVis {
    title: Txt,
    date: Txt,
    /// One dot per day, column by column (`calendar::CELLS`).
    dots: Vec<CompositionSpriteShape>,
    footer: Vec<Txt>,
    /// Gone days: the card's ink (the colour wheel's colour, or the surface's ink).
    ink: CompositionColorBrush,
    ahead: CompositionColorBrush,
    later: CompositionColorBrush,
    /// The labels' ink, and the brush a footer label not shown takes.
    text: CompositionColorBrush,
    clear: CompositionColorBrush,
    surface: Surface,
    /// The title's ink centre line: the date sits on it.
    header_cy: f32,
    shown: Option<CalendarFace>,
}

impl CalVis {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        body: &ContainerVisual,
        p: &Palette,
        ink: &CompositionColorBrush,
        surface: Surface,
    ) -> Result<Self> {
        let sv = c.CreateShapeVisual()?;
        sv.SetSize(v2(WIDE_W, TALL_H))?;
        body.Children()?.InsertAtTop(&sv)?;
        let cap = |t: Type| -> Result<f32> {
            let s = sh.shape_spaced("H", t.line())?;
            Ok(s.ink[3] - s.ink[1])
        };
        let (cap_head, cap_xs) = (cap(matte::HEADLINE_MD)?, cap(matte::LABEL_XS)?);
        // Stitch: MON to SUN down the right edge, the grid filling the width left of them,
        // centred between the header and the footer.
        let mut labels = Vec::with_capacity(calendar::ROWS.len());
        let mut label_w: f32 = 0.0;
        for name in calendar::ROWS {
            let mut t = Txt::new(c, &sv, &p.white)?;
            t.set_type(sh, name, matte::LABEL_XS)?;
            label_w = label_w.max(t.ink[2] - t.ink[0]);
            labels.push(t);
        }
        let pitch = (WIDE_W - 2.0 * PAD - label_w - CAL_LABEL_GAP) / calendar::WEEKS as f32;
        let rows = calendar::ROWS.len() as f32;
        let top = ((PAD + cap_head + TALL_H - PAD - cap_xs - rows * pitch) * 0.5).round();
        for (row, t) in labels.iter().enumerate() {
            let cy = top + (row as f32 + 0.5) * pitch;
            t.at(WIDE_W - PAD - t.ink[2], cy - (t.ink[1] + t.ink[3]) * 0.5)?;
        }
        let r = pitch * dotmatrix::DOT * 0.5;
        let mut dots = Vec::with_capacity(calendar::CELLS);
        for i in 0..calendar::CELLS {
            let (week, row) = ((i / 7) as f32, (i % 7) as f32);
            let (_, dot) = circle(
                c,
                &sv,
                PAD + (week + 0.5) * pitch,
                top + (row + 0.5) * pitch,
                r,
            )?;
            dot.SetFillBrush(&p.clear)?;
            dots.push(dot);
        }
        let mut footer = Vec::with_capacity(CAL_FOOT_MAX);
        for _ in 0..CAL_FOOT_MAX {
            footer.push(Txt::new(c, &sv, &p.clear)?);
        }
        let (ahead, later) = cal_tones(surface);
        Ok(CalVis {
            title: Txt::new(c, &sv, &p.white)?,
            date: Txt::new(c, &sv, &p.white)?,
            dots,
            footer,
            ink: ink.clone(),
            ahead: c.CreateColorBrushWithColor(color(ahead))?,
            later: c.CreateColorBrushWithColor(color(later))?,
            text: p.white.clone(),
            clear: p.clear.clone(),
            surface,
            header_cy: PAD + cap_head * 0.5,
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, b: &Brushes, f: &CalendarFace) -> Result<()> {
        if self.shown.as_ref() == Some(f) {
            return Ok(());
        }
        if self.title.set_type(sh, &f.title, matte::HEADLINE_MD)? {
            ink_at(&self.title, PAD, PAD)?;
        }
        if self.date.set_type(sh, &f.date, matte::LABEL_MD)? {
            let [_, t, r, bottom] = self.date.ink;
            self.date
                .at(WIDE_W - PAD - r, self.header_cy - (t + bottom) * 0.5)?;
        }
        let was = self.shown.as_ref().map(|s| s.marks);
        for (i, (dot, mark)) in self.dots.iter().zip(f.marks).enumerate() {
            if was.is_some_and(|w| w[i] == mark) {
                continue;
            }
            self.paint(b, dot, mark)?;
        }
        if self.shown.as_ref().map(|s| &s.footer) != Some(&f.footer) {
            self.lay_footer(sh, &f.footer)?;
        }
        self.shown = Some(f.clone());
        Ok(())
    }

    /// One dot's look: today lime and a reminder's day rose, both ringed in ink on White and
    /// Blush so they read on the pastel surfaces.
    fn paint(&self, b: &Brushes, dot: &CompositionSpriteShape, mark: Mark) -> Result<()> {
        dot.SetFillBrush(match mark {
            Mark::Blank => &self.clear,
            Mark::Gone => &self.ink,
            Mark::Today => b.lime(),
            Mark::Ahead => &self.ahead,
            Mark::Later => &self.later,
            Mark::Event => b.rose(),
        })?;
        let ring = self.surface.light() && matches!(mark, Mark::Today | Mark::Event);
        if ring {
            dot.SetStrokeBrush(b.ink(self.surface))?;
        }
        dot.SetStrokeThickness(if ring { CAL_RING } else { 0.0 })
    }

    /// Stitch's footer: the labels spread edge to edge on the bottom padding.
    fn lay_footer(&mut self, sh: &TextShaper, labels: &[String]) -> Result<()> {
        let n = labels.len().min(CAL_FOOT_MAX);
        let mut widths = [0.0; CAL_FOOT_MAX];
        for (i, t) in self.footer.iter_mut().enumerate() {
            if let Some(label) = labels.get(i).filter(|_| i < n) {
                t.set_type(sh, label, matte::LABEL_XS)?;
                widths[i] = t.ink[2] - t.ink[0];
            }
            t.brush(&self.clear)?;
        }
        let room = WIDE_W - 2.0 * PAD;
        let first = foot_first(&widths[..n], room);
        let shown = &widths[first..n];
        let gap = if shown.len() > 1 {
            (room - shown.iter().sum::<f32>()) / (shown.len() - 1) as f32
        } else {
            0.0
        };
        let mut x = PAD;
        for (t, w) in self.footer[first..n].iter().zip(shown) {
            t.at(x - t.ink[0], TALL_H - PAD - t.ink[3])?;
            t.brush(&self.text)?;
            x += w + gap;
        }
        Ok(())
    }
}

// ---- sheets ----------------------------------------------------------------------------------

/// What the Now Playing sheet shows besides the card's face.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSheetData {
    pub face: MediaFace,
    pub album: String,
    /// Lyric lines from `lyric_window`'s first (at most `MS_LYRICS`), and the current one's
    /// slot.
    pub lyrics: Vec<String>,
    pub current: Option<usize>,
    /// A lyrics lookup is on its way (no lines yet).
    pub finding: bool,
    /// Volume 0..=1 (None: no render endpoint), and the endpoint's mute.
    pub volume: Option<f32>,
    pub muted: bool,
    /// The default output device's name.
    pub device: String,
}

/// What the Reminders sheet shows.
#[derive(Clone, Debug, PartialEq)]
pub struct RemSheetData {
    /// The field's text with its caret, or None while it is closed (the placeholder shows).
    pub field: Option<String>,
    /// The whole list (capped by the caller); `first` is the first row shown.
    pub rows: Vec<RemRow>,
    pub first: usize,
    /// Completed today, and completed today plus every pending one.
    pub done: usize,
    pub total: usize,
}

/// An open (or closing) sheet: a `DetailSheet` host on top of the layer and its body.
pub struct Sheet {
    pub kind: SheetKind,
    /// The root (px: offset and the open/close animations), the matte plate, and `inner`
    /// (sheet-local DIP) the body draws into.
    pub host: DetailSheet,
    body: SheetBody,
}

enum SheetBody {
    Media(Box<MediaSheet>),
    Reminders(Box<RemSheet>),
}

struct MediaSheet {
    tile: ArtTile,
    title: Txt,
    artist: Txt,
    transport: Transport,
    elapsed: Txt,
    total: Txt,
    scrub: LedDotBar,
    speaker: CompositionSpriteShape,
    speaker_off: CompositionSpriteShape,
    volume: LedDotBar,
    device: Txt,
    lines: Vec<Txt>,
    /// Layout-box tops: the title, the artist, the times, the device's name, and each lyric
    /// slot's for its regular and its bold line.
    title_y: f32,
    artist_y: f32,
    time_y: f32,
    device_y: f32,
    lyric_y: [(f32, f32); MS_LYRICS],
    white: CompositionColorBrush,
    muted: CompositionColorBrush,
    clear: CompositionColorBrush,
    shown: Option<MediaSheetData>,
}

struct RemSheet {
    sub: Txt,
    rows: Vec<RemSheetRow>,
    /// Hairlines between drawn rows.
    lines: Vec<CompositionSpriteShape>,
    /// The scroll position, right of the rows (only while the list is longer than the sheet).
    thumb: (CompositionRoundedRectangleGeometry, CompositionSpriteShape),
    field: Txt,
    /// The placeholder, dim, after the caret while the field is empty.
    hint: Txt,
    ink: RemInk,
    hairline: CompositionColorBrush,
    thumb_ink: CompositionColorBrush,
    strike_dy: f32,
    shown: Option<RemSheetData>,
}

/// A sheet row: the card row's parts plus the right-hand OVERDUE tag and time.
struct RemSheetRow {
    row: RemRowVis,
    tag: Txt,
    time: Txt,
}

impl Sheet {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        c: &Compositor,
        sh: &TextShaper,
        p: &Palette,
        b: &Brushes,
        kind: SheetKind,
        origin: (f32, f32),
        dpi: f32,
    ) -> Result<Sheet> {
        let size = kind.size();
        let host = DetailSheet::new(c, b, size, origin, dpi)?;
        let sv = c.CreateShapeVisual()?;
        sv.SetSize(v2(size.w, size.h))?;
        host.inner.Children()?.InsertAtTop(&sv)?;
        let body = match kind {
            SheetKind::Media => {
                SheetBody::Media(Box::new(MediaSheet::new(c, sh, p, b, &host.inner, &sv)?))
            }
            SheetKind::Reminders => {
                SheetBody::Reminders(Box::new(RemSheet::new(c, sh, p, b, &sv)?))
            }
        };
        Ok(Sheet { kind, host, body })
    }

    /// The open (grows out of the card centred at `from`) or the close; DWM runs both.
    pub fn animate(
        &mut self,
        c: &Compositor,
        p: &Palette,
        open: bool,
        from: (f32, f32),
        dpi: f32,
        animate: bool,
    ) -> Result<()> {
        self.host.animate(c, &p.ease, open, from, dpi, animate)
    }

    pub fn set_media(
        &mut self,
        c: &Compositor,
        sh: &TextShaper,
        p: &Palette,
        d: &MediaSheetData,
    ) -> Result<()> {
        match &mut self.body {
            SheetBody::Media(m) => m.set(c, sh, p, d),
            SheetBody::Reminders(_) => Ok(()),
        }
    }

    pub fn set_reminders(&mut self, sh: &TextShaper, d: &RemSheetData) -> Result<()> {
        match &mut self.body {
            SheetBody::Reminders(r) => r.set(sh, d),
            SheetBody::Media(_) => Ok(()),
        }
    }

    pub fn set_art(&self, s: Option<&CompositionDrawingSurface>) -> Result<()> {
        match &self.body {
            SheetBody::Media(m) => m.tile.art.set(s),
            SheetBody::Reminders(_) => Ok(()),
        }
    }

    /// The Reminders rows drawn (hit-testing).
    pub fn rows(&self) -> usize {
        match &self.body {
            SheetBody::Reminders(r) => r.shown.as_ref().map_or(0, |d| {
                d.rows
                    .len()
                    .saturating_sub(sheet_first(d.first, d.rows.len()))
                    .min(SHEET_ROWS)
            }),
            SheetBody::Media(_) => 0,
        }
    }

    /// The sheet's rectangle in the layer, DIP.
    pub fn rect(&self) -> R {
        let (o, s) = (self.host.origin, self.host.size);
        R::new(o.0, o.1, s.w, s.h)
    }
}

impl MediaSheet {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        p: &Palette,
        b: &Brushes,
        inner: &ContainerVisual,
        sv: &ShapeVisual,
    ) -> Result<Self> {
        let (neutral, _, _) = b.tone(Tone::Neutral);
        let tile = ArtTile::new(
            c,
            sh,
            inner,
            (MS_ART, MS_ART_R, 3.6),
            b.unlit(Surface::Obsidian),
            &p.ink2,
            neutral,
            &p.clear,
        )?;
        tile.place(RS_PAD, RS_PAD)?;
        // The title stack's lines from the art's top, clear of the play button's ring below.
        let (title_y, title_h) = cap_line(sh, matte::HEADLINE_MD, RS_PAD)?;
        let (artist_y, _) = cap_line(sh, matte::BODY_SM, RS_PAD + title_h + 6.0)?;
        let transport = Transport::new(
            c,
            sh,
            sv,
            b,
            &p.clear,
            (MS_CX, MS_TRANSPORT_CY),
            (MS_SMALL_R, MS_PLAY_R),
            (1.7, 2.0),
        )?;
        // The close button (Stitch's 32 DIP circle, a pixel cross).
        let (_, close) = circle(c, sv, RS_CLOSE_CX, RS_HEAD_CY, RS_CLOSE_R)?;
        close.SetFillBrush(neutral)?;
        let pitch = 2.0;
        let (_, (w, h)) = dotmatrix::ICON_CROSS.dots(pitch);
        let at = (RS_CLOSE_CX - w * 0.5, RS_HEAD_CY - h * 0.5);
        matte::pixel_icon(c, sv, sh, dotmatrix::ICON_CROSS, at, pitch, &p.ink2)?;

        // The scrubber: the times either side of the segments.
        let (time_y, time_h) = cap_line(sh, MS_TIME, 0.0)?;
        let time_y = (SCRUB_Y - time_h * 0.5).round() + time_y;
        let (lime, dim) = (b.lime(), b.unlit(Surface::Obsidian));
        let scrub = LedDotBar::segments(
            c,
            inner,
            sh,
            (MS_BAR_X0, SCRUB_Y - MS_SEG_H * 0.5, MS_BAR_X1 - MS_BAR_X0),
            MS_SEGMENTS,
            (MS_SEG_H, MS_SEG_GAP),
            (lime, dim),
        )?;

        // The volume row: the speaker (crossed out while muted), ten rose dots, the device.
        let (_, (_, sh_h)) = dotmatrix::ICON_SPEAKER.dots(MS_SPEAKER_PITCH);
        let at = (RS_PAD, VOLUME_Y - sh_h * 0.5);
        let speaker = matte::pixel_icon(
            c,
            sv,
            sh,
            dotmatrix::ICON_SPEAKER,
            at,
            MS_SPEAKER_PITCH,
            &p.ink2,
        )?;
        let speaker_off = matte::pixel_icon(
            c,
            sv,
            sh,
            dotmatrix::ICON_SPEAKER_OFF,
            at,
            MS_SPEAKER_PITCH,
            &p.clear,
        )?;
        let volume = LedDotBar::new(
            c,
            inner,
            sh,
            (
                MS_VOL_X0,
                VOLUME_Y - MS_VOL_PITCH * 0.5,
                MS_VOL_X1 - MS_VOL_X0,
            ),
            MS_VOL_DOTS,
            (b.rose(), dim),
        )?;
        let (device_y, device_h) = cap_line(sh, matte::LABEL_MD, 0.0)?;
        let device_y = (VOLUME_Y - device_h * 0.5).round() + device_y;

        // The lyric window under a hairline.
        let rule = R::new(RS_PAD, MS_RULE_Y, REM_SHEET - 2.0 * RS_PAD, matte::BORDER);
        rrect(c, sv, rule, 0.0, neutral)?;
        let mut lyric_y = [(0.0, 0.0); MS_LYRICS];
        let mut lines = Vec::with_capacity(MS_LYRICS);
        for (i, y) in lyric_y.iter_mut().enumerate() {
            let cy = MS_LYRIC_Y + (i as f32 + 0.5) * MS_LYRIC_H;
            let (r, rh) = cap_line(sh, matte::BODY_SM, 0.0)?;
            let (bold, bh) = cap_line(sh, matte::TITLE_SM, 0.0)?;
            *y = ((cy - rh * 0.5).round() + r, (cy - bh * 0.5).round() + bold);
            lines.push(Txt::new(c, sv, &p.ink2)?);
        }
        Ok(MediaSheet {
            tile,
            title: Txt::new(c, sv, &p.white)?,
            artist: Txt::new(c, sv, &p.ink2)?,
            transport,
            elapsed: Txt::new(c, sv, lime)?,
            total: Txt::new(c, sv, &p.ink2)?,
            scrub,
            speaker,
            speaker_off,
            volume,
            device: Txt::new(c, sv, &p.ink2)?,
            lines,
            title_y,
            artist_y,
            time_y,
            device_y,
            lyric_y,
            white: p.white.clone(),
            muted: p.ink2.clone(),
            clear: p.clear.clone(),
            shown: None,
        })
    }

    fn set(
        &mut self,
        c: &Compositor,
        sh: &TextShaper,
        p: &Palette,
        d: &MediaSheetData,
    ) -> Result<()> {
        if self.shown.as_ref() == Some(d) {
            return Ok(());
        }
        let old = self.shown.take();
        let f = &d.face;
        let session = f.state != MediaState::Idle;
        if old.as_ref().is_none_or(|o| {
            o.face.title != f.title || o.face.artist != f.artist || o.face.state != f.state
        }) {
            let w = RS_CLOSE_CX - RS_CLOSE_R - 8.0 - MS_TEXT_X;
            let title = if session { f.title.as_str() } else { NP_EMPTY };
            let t = fit_type(sh, title, matte::HEADLINE_MD, w)?;
            self.title.set_type(sh, &t, matte::HEADLINE_MD)?;
            self.title.at(MS_TEXT_X - self.title.ink[0], self.title_y)?;
            let artist = if session { f.artist.as_str() } else { "" };
            let a = fit_type(sh, artist, matte::BODY_SM, w)?;
            self.artist.set_type(sh, &a, matte::BODY_SM)?;
            self.artist
                .at(MS_TEXT_X - self.artist.ink[0], self.artist_y)?;
            self.transport.set(f.state)?;
        }
        if old.as_ref().is_none_or(|o| {
            o.face.anchor != f.anchor
                || o.face.state != f.state
                || o.face.total_ms != f.total_ms
                || o.face.live != f.live
        }) {
            run_ring(c, p, &self.transport.arc, f)?;
            run_scrub(c, &self.scrub, f)?;
        }
        // The times (a second's change is a re-shape of one label), hidden with the bar
        // when the track has no length.
        let timed = session && f.total_ms > 0;
        self.scrub.set_visible(timed)?;
        let (e, t) = if timed {
            (
                track_time(f.elapsed_ms.min(f.total_ms)),
                track_time(f.total_ms),
            )
        } else {
            (String::new(), String::new())
        };
        for (txt, s, right) in [(&mut self.elapsed, e, false), (&mut self.total, t, true)] {
            if txt.set_type(sh, &s, MS_TIME)? {
                let [l, _, r, _] = txt.ink;
                let k = if r - l > MS_TIME_W {
                    MS_TIME_W / (r - l)
                } else {
                    1.0
                };
                txt.shape.SetScale(v2(k, k))?;
                let x = if right {
                    REM_SHEET - RS_PAD - r * k
                } else {
                    RS_PAD - l * k
                };
                let y = SCRUB_Y - (SCRUB_Y - self.time_y) * k;
                txt.shape.SetOffset(v2(x.round(), y))?;
            }
        }
        if old
            .as_ref()
            .is_none_or(|o| o.volume != d.volume || o.muted != d.muted)
        {
            let off = d.muted || d.volume.is_none();
            self.volume
                .set(if off { 0.0 } else { d.volume.unwrap_or(0.0) })?;
            self.speaker
                .SetFillBrush(if off { &self.clear } else { &self.muted })?;
            self.speaker_off
                .SetFillBrush(if off { &self.muted } else { &self.clear })?;
        }
        if old.as_ref().is_none_or(|o| o.device != d.device) {
            let name = if d.device.is_empty() {
                MS_NO_DEVICE
            } else {
                d.device.as_str()
            };
            let right = REM_SHEET - RS_PAD;
            let shown = fit_type(sh, name, matte::LABEL_MD, right - MS_DEVICE_X)?;
            self.device.set_type(sh, &shown, matte::LABEL_MD)?;
            self.device.at(right - self.device.ink[2], self.device_y)?;
        }
        if old.as_ref().is_none_or(|o| {
            o.lyrics != d.lyrics
                || o.current != d.current
                || o.finding != d.finding
                || o.album != d.album
                || o.face.state != f.state
        }) {
            self.set_lyrics(sh, d)?;
        }
        self.shown = Some(d.clone());
        Ok(())
    }

    /// The three-line window: the line before muted, the current one bold in white, the
    /// next muted; without synced lines, "Finding lyrics…" or the album over "No synced
    /// lyrics".
    fn set_lyrics(&mut self, sh: &TextShaper, d: &MediaSheetData) -> Result<()> {
        let session = d.face.state != MediaState::Idle;
        let mut slots: [(&str, bool); MS_LYRICS] = [("", false); MS_LYRICS];
        if !session {
            // Nothing playing: an empty window.
        } else if !d.lyrics.is_empty() {
            for (i, slot) in slots.iter_mut().enumerate() {
                *slot = (
                    d.lyrics.get(i).map_or("", String::as_str),
                    d.current == Some(i),
                );
            }
        } else if d.finding {
            slots[1] = (MS_FINDING, false);
        } else if d.album.is_empty() {
            slots[1] = (MS_NO_LYRICS, false);
        } else {
            slots[1] = (d.album.as_str(), true);
            slots[2] = (MS_NO_LYRICS, false);
        }
        let max = REM_SHEET - 2.0 * RS_PAD;
        for (i, (t, (text, bold))) in self.lines.iter_mut().zip(slots).enumerate() {
            let ty = if bold {
                matte::TITLE_SM
            } else {
                matte::BODY_SM
            };
            let (line, k) = fit_scaled(sh, text, ty, max, MS_LYRIC_MIN_SCALE)?;
            // A style change needs a fresh shape even for the same words.
            t.text.clear();
            t.set_type(sh, &line, ty)?;
            t.brush(if bold { &self.white } else { &self.muted })?;
            t.shape.SetScale(v2(k, k))?;
            let (regular, strong) = self.lyric_y[i];
            let top = if bold { strong } else { regular };
            let cy = MS_LYRIC_Y + (i as f32 + 0.5) * MS_LYRIC_H;
            t.shape
                .SetOffset(v2(RS_PAD - t.ink[0] * k, cy - (cy - top) * k))?;
        }
        Ok(())
    }
}

impl RemSheet {
    fn new(
        c: &Compositor,
        sh: &TextShaper,
        p: &Palette,
        b: &Brushes,
        sv: &ShapeVisual,
    ) -> Result<Self> {
        let ink = RemInk::new(p, b, Surface::Obsidian);
        let (dark, dark_border, _) = b.tone(Tone::Muted);
        // Header: the badge, "Reminders" over "X of Y completed", the close button.
        let bx = RS_PAD + matte::BADGE * 0.5;
        matte::icon_badge(
            c,
            sv,
            sh,
            b,
            (bx, RS_HEAD_CY),
            dotmatrix::ICON_CHECK,
            Tone::Rose,
        )?;
        let mut title = Txt::new(c, sv, &p.white)?;
        title.set_type(sh, "Reminders", matte::HEADLINE_MD)?;
        let mut sub = Txt::new(c, sv, &p.ink2)?;
        sub.set_type(sh, "0 of 0 completed", matte::LABEL_MD)?;
        let (th, sh_) = (title.ink[3] - title.ink[1], sub.ink[3] - sub.ink[1]);
        let gap = 5.0;
        let top = (RS_HEAD_CY - (th + gap + sh_) * 0.5).round();
        ink_at(&title, RS_TEXT_X, top)?;
        ink_at(&sub, RS_TEXT_X, top + th + gap)?;
        let (_, close) = circle(c, sv, RS_CLOSE_CX, RS_HEAD_CY, RS_CLOSE_R)?;
        close.SetFillBrush(dark)?;
        let mut x = Txt::new(c, sv, &p.ink2)?;
        x.set(sh, G_CLOSE, icon(11.0))?;
        x.ink_centre(RS_CLOSE_CX, RS_HEAD_CY)?;

        // The list: hairlines between rows, then the rows.
        let mut lines = Vec::with_capacity(SHEET_ROWS - 1);
        for i in 1..SHEET_ROWS {
            let r = sheet_row(i);
            lines.push(rrect(c, sv, R::new(r.x, r.y, r.w, matte::BORDER), 0.0, &p.clear)?.1);
        }
        let mut rows = Vec::with_capacity(SHEET_ROWS);
        for i in 0..SHEET_ROWS {
            let cy = sheet_row(i).cy();
            let (dot, core) = rem_mark(c, sv, (RS_PAD + RS_DOT_R, cy), RS_DOT_R, &p.clear)?;
            let title = Txt::new(c, sv, &p.white)?;
            let strike = rrect(c, sv, R::new(0.0, 0.0, 0.0, 0.0), 0.0, &p.clear)?;
            rows.push(RemSheetRow {
                row: RemRowVis {
                    dot,
                    core,
                    title,
                    strike,
                },
                tag: Txt::new(c, sv, b.rose())?,
                time: Txt::new(c, sv, &p.ink2)?,
            });
        }
        let thumb = rrect(c, sv, R::new(0.0, 0.0, 0.0, 0.0), 1.0, &p.clear)?;

        // The quick-add pill (Stitch's dark field) and its lime "+".
        let bar = rrect(c, sv, RS_BAR, RS_BAR.h * 0.5, dark)?.1;
        bar.SetStrokeBrush(dark_border)?;
        bar.SetStrokeThickness(matte::BORDER)?;
        let (fill, border, lime) = b.tone(Tone::Lime);
        let (_, plus) = circle(c, sv, RS_PLUS_CX, RS_BAR.cy(), RS_PLUS_R - 0.5)?;
        plus.SetFillBrush(fill)?;
        plus.SetStrokeBrush(border)?;
        plus.SetStrokeThickness(matte::BORDER)?;
        let mut glyph = Txt::new(c, sv, lime)?;
        glyph.set(sh, G_ADD, icon(11.0))?;
        glyph.ink_centre(RS_PLUS_CX, RS_BAR.cy())?;
        drop((title, x, glyph));
        Ok(RemSheet {
            sub,
            rows,
            lines,
            thumb,
            field: Txt::new(c, sv, &p.white)?,
            hint: Txt::new(c, sv, &p.ink2)?,
            ink,
            hairline: dark.clone(),
            thumb_ink: p.ink3.clone(),
            strike_dy: strike_dy(sh, matte::BODY_SM)?,
            shown: None,
        })
    }

    fn set(&mut self, sh: &TextShaper, d: &RemSheetData) -> Result<()> {
        if self.shown.as_ref() == Some(d) {
            return Ok(());
        }
        let sub = format!("{} of {} completed", d.done, d.total);
        if self.sub.set_type(sh, &sub, matte::LABEL_MD)? {
            let o = self.sub.shape.Offset()?;
            self.sub.at(RS_TEXT_X - self.sub.ink[0], o.Y)?;
        }
        // Empty (closed, or open with only the caret): the placeholder shows, dim, after it.
        let text = d.field.as_deref().unwrap_or("");
        let empty = text.is_empty() || text == "|";
        let max = FIELD.x + FIELD.w - RS_FIELD_X;
        let shown = fit_type(sh, text, matte::BODY_SM, max)?;
        self.field.set_type(sh, &shown, matte::BODY_SM)?;
        self.field.left_mid(RS_FIELD_X, RS_BAR.cy())?;
        let hint_x = RS_FIELD_X
            + if text.is_empty() {
                0.0
            } else {
                self.field.size.0 + 2.0
            };
        let hint = if empty {
            fit_type(
                sh,
                REM_PLACEHOLDER,
                matte::BODY_SM,
                max - (hint_x - RS_FIELD_X),
            )?
        } else {
            String::new()
        };
        self.hint.set_type(sh, &hint, matte::BODY_SM)?;
        self.hint.left_mid(hint_x, RS_BAR.cy())?;

        let first = sheet_first(d.first, d.rows.len());
        let shown_rows = &d.rows[first.min(d.rows.len())..];
        let right = REM_SHEET - RS_PAD;
        for (i, v) in self.rows.iter_mut().enumerate() {
            let cy = sheet_row(i).cy();
            let row = shown_rows.get(i);
            let time = row.map_or("", |r| r.time.as_str());
            if v.time.set_type(sh, time, matte::LABEL_XS)? {
                let [_, t, r, b] = v.time.ink;
                v.time.at(right - r, cy - (t + b) * 0.5)?;
            }
            let overdue = row.is_some_and(|r| r.state == RemState::Overdue);
            let time_left = if time.is_empty() {
                right
            } else {
                right - (v.time.ink[2] - v.time.ink[0])
            };
            if v.tag
                .set_type(sh, if overdue { "OVERDUE" } else { "" }, matte::LABEL_XS)?
                || overdue
            {
                let [_, t, r, b] = v.tag.ink;
                v.tag.at(time_left - GUTTER_SM - r, cy - (t + b) * 0.5)?;
            }
            let meta_left = if overdue {
                time_left - GUTTER_SM - (v.tag.ink[2] - v.tag.ink[0])
            } else {
                time_left
            };
            let w = meta_left - 12.0 - RS_TITLE_X;
            let label = match row {
                Some(r) => fit_type(sh, &r.title, matte::BODY_SM, w)?,
                None => String::new(),
            };
            if v.row.title.set_type(sh, &label, matte::BODY_SM)? {
                v.row.title.left_mid(RS_TITLE_X, cy)?;
            }
            self.ink
                .mark(&v.row.dot, &v.row.core, row.map(|r| r.state))?;
            self.ink.title(
                &v.row,
                row.map_or(RemState::Open, |r| r.state),
                self.strike_dy,
            )?;
        }
        let drawn = shown_rows.len().min(SHEET_ROWS);
        for (i, l) in self.lines.iter().enumerate() {
            l.SetFillBrush(if i + 1 < drawn {
                &self.hairline
            } else {
                &self.ink.clear
            })?;
        }
        // The thumb: the shown rows' share of the list, in the right padding.
        let (geom, thumb) = &self.thumb;
        let len = d.rows.len();
        if len > SHEET_ROWS {
            let h = SHEET_ROWS as f32 * RS_ROW_H;
            let (y, th) = (
                h * first as f32 / len as f32,
                h * SHEET_ROWS as f32 / len as f32,
            );
            geom.SetOffset(v2(REM_SHEET - RS_PAD * 0.5 - 1.0, RS_LIST_Y + y))?;
            geom.SetSize(v2(2.0, th.max(12.0)))?;
            thumb.SetFillBrush(&self.thumb_ink)?;
        } else {
            thumb.SetFillBrush(&self.ink.clear)?;
        }
        self.shown = Some(d.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_audio_card_mutes_from_its_button_and_keeps_the_wave_clear() {
        let hit = |p| card_hit(Kind::Visualizer, Shown::default(), p);
        assert_eq!(hit((AU_BUTTON_X, AU_CY)), Some(CardHit::Mute));
        assert_eq!(
            hit((AU_BUTTON_X + AU_BUTTON_R - 2.0, AU_CY)),
            Some(CardHit::Mute)
        );
        assert_eq!(hit((AU_BUTTON_X - AU_BUTTON_R - 1.0, AU_CY)), None);
        assert_eq!(hit((WIDE_W * 0.5, AU_CY)), None, "the waveform");
        assert_eq!(hit((PAD, AU_CY)), None, "the label");
        // A ~70 DIP "LIVE AUDIO": the waveform sits between label and button, centred
        // vertically, inside the card.
        let label_w = 70.0;
        let (x, y) = wave_at(label_w);
        assert!(x >= AU_LABEL_X + label_w + AU_GAP, "{x}");
        assert!(
            x + wave::W <= AU_BUTTON_X - AU_BUTTON_R - AU_GAP + 1.0,
            "{x}"
        );
        assert!((y + wave::H * 0.5 - AU_CY).abs() <= 0.5, "{y}");
        const { assert!(AU_BUTTON_X + AU_BUTTON_R <= WIDE_W - PAD) };
        const { assert!(2.0 * AU_BUTTON_R < SLIM_H) };
    }

    #[test]
    fn calendar_footer_drops_its_first_labels_until_the_rest_fit() {
        assert_eq!(foot_first(&[40.0, 60.0, 50.0, 70.0], 296.0), 0);
        // 40 + 60 + 50 + 70 + 3 gaps = 256: in 250 the first goes.
        assert_eq!(foot_first(&[40.0, 60.0, 50.0, 70.0], 250.0), 1);
        assert_eq!(foot_first(&[40.0, 60.0, 50.0, 70.0], 60.0), 3);
        assert_eq!(
            foot_first(&[400.0], 296.0),
            0,
            "the last label always shows"
        );
        assert_eq!(foot_first(&[], 296.0), 0);
    }

    #[test]
    fn calendar_dots_differ_from_each_other_and_the_surface() {
        for s in [
            Surface::Obsidian,
            Surface::White,
            Surface::Blush,
            Surface::Clear,
        ] {
            let (ahead, later) = cal_tones(s);
            assert_ne!(ahead, later, "{s:?}");
            assert_ne!(ahead, s.ink(), "{s:?}: an open dot is not a gone one");
            assert_ne!(later, s.ink(), "{s:?}");
        }
        assert_eq!(
            cal_tones(Surface::Blush).0,
            matte::WHITE,
            "Stitch's white dots"
        );
    }

    #[test]
    fn photo_choose_is_the_empty_cards_pill() {
        let empty = Shown {
            choose: true,
            ..Shown::default()
        };
        let pill = (PHOTO_CHOOSE.cx(), PHOTO_CHOOSE.cy());
        assert_eq!(
            card_hit(Kind::Photo, empty, pill),
            Some(CardHit::PhotoChoose)
        );
        // Over a picture the card takes no click (it drags in edit mode).
        assert_eq!(card_hit(Kind::Photo, Shown::default(), pill), None);
        assert_eq!(card_hit(Kind::Photo, empty, (UNIT * 0.5, UNIT * 0.5)), None);
        // A shown picture: anywhere on it is the next one (the loading card takes nothing).
        let photo = Shown {
            photo: true,
            ..Shown::default()
        };
        for p in [
            (PAD, PAD),
            (UNIT * 0.5, UNIT * 0.5),
            (UNIT - 1.0, UNIT - 1.0),
        ] {
            assert_eq!(card_hit(Kind::Photo, photo, p), Some(CardHit::PhotoNext));
        }
        assert_eq!(card_hit(Kind::Photo, photo, (UNIT + 1.0, PAD)), None);
    }

    #[test]
    fn the_weather_pill_answers_only_while_drawn() {
        let pill = (WX_PILL.cx(), WX_PILL.cy());
        for hit in [CardHit::WeatherRetry, CardHit::WeatherPlace] {
            let shown = Shown {
                weather: Some(hit),
                ..Shown::default()
            };
            assert_eq!(card_hit(Kind::Weather, shown, pill), Some(hit));
            assert_eq!(card_hit(Kind::Weather, shown, (PAD, PAD)), None);
        }
        // The forecast and the loading card take no click (they drag in edit mode).
        assert_eq!(card_hit(Kind::Weather, Shown::default(), pill), None);
        // System Stats: anywhere on the card is the next view; outside it, nothing.
        for p in [
            (PAD, PAD),
            (WIDE_W - 1.0, UNIT - 1.0),
            (WIDE_W * 0.5, UNIT * 0.5),
        ] {
            assert_eq!(
                card_hit(Kind::Stats, Shown::default(), p),
                Some(CardHit::StatsNext)
            );
        }
        assert_eq!(
            card_hit(Kind::Stats, Shown::default(), (WIDE_W + 1.0, PAD)),
            None
        );
    }

    #[test]
    fn the_stats_layout_fits_the_wide_card() {
        // Four page dots right of the title block, the last on the padding.
        assert!((page_dot_x(3) + ST_PAGE_R - (WIDE_W - PAD)).abs() < 1e-3);
        assert!(page_dot_x(0) - ST_PAGE_R > ST_TEXT_X + 120.0);
        // Two readout columns, then the chart: room for six bars at least 10 DIP wide.
        assert!(readout_x(1) + ST_COL_W + GUTTER_MD <= ST_CHART_X + 1e-3);
        let (xs, w) = bar_slots(ST_CHART_X, WIDE_W - PAD - 26.0 - ST_SCALE_GAP, ST_GAP);
        assert!(w >= 10.0 && xs[0] == ST_CHART_X);
        assert!(xs[STATS_BARS - 1] + w <= WIDE_W - PAD - 26.0 + 1e-3);
        // Bars: none unmeasured, a sliver for a quiet minute, the full band at 100 %.
        assert_eq!(bar_h(None), 0.0);
        assert_eq!(bar_h(Some(0)), ST_BAR_MIN);
        assert!((bar_h(Some(100)) - ST_CHART_H).abs() < 1e-3);
        assert!((bar_h(Some(250)) - ST_CHART_H).abs() < 1e-3);
        // The line's value stays on the line, clear of the top and base labels.
        let span = (ST_CHART_TOP + 7.0, ST_BASE - 7.0);
        assert_eq!(avg_label_cy(100.0, span, 7.0), 100.0);
        assert!(avg_label_cy(ST_CHART_TOP, span, 7.0) >= span.0 + ST_LABEL_AIR + 3.5);
        assert!(avg_label_cy(ST_BASE, span, 7.0) <= span.1 - ST_LABEL_AIR - 3.5);
    }

    #[test]
    fn the_weather_layout_fits_the_wide_card() {
        // The hero row (glyph and LED temperature, 7 dot rows tall) inside the top padding.
        let half = 3.5 * WX_HERO_PITCH;
        assert!(WX_HERO_CY - half >= PAD - 0.5 && WX_HERO_CY + half < UNIT * 0.5);
        // Six columns span the content width; the pill sits on the bottom padding, centred.
        assert!((WX_COL_W * FORECAST_DAYS as f32 - (WIDE_W - 2.0 * PAD)).abs() < 1e-3);
        assert!((WX_PILL.y + WX_PILL.h - (UNIT - PAD)).abs() < 1e-3);
        assert!((WX_PILL.cx() - WIDE_W * 0.5).abs() < 1e-3);
        // Every glyph fits its slot: the hero's ten dots, a forecast column with air.
        for sky in [
            Sky::Clear,
            Sky::Partly,
            Sky::Cloudy,
            Sky::Rain,
            Sky::Storm,
            Sky::Snow,
            Sky::Fog,
        ] {
            let (_, (w, h)) = dotmatrix::weather_glyph(sky, false).ink.dots(WX_HERO_PITCH);
            assert!(w <= WX_HERO_W && h <= 7.0 * WX_HERO_PITCH, "{sky:?}");
            let (_, (w, h)) = dotmatrix::weather_glyph(sky, true)
                .accent
                .dots(WX_MINI_PITCH);
            assert!(w + 2.0 * GUTTER_SM <= WX_COL_W && h <= WX_MINI_H, "{sky:?}");
        }
    }

    fn test_shaper() -> TextShaper {
        use windows::Win32::Graphics::Direct2D::{
            D2D1CreateFactory, ID2D1Factory1, D2D1_FACTORY_TYPE_MULTI_THREADED,
        };
        // SAFETY: plain factory creation in a test.
        let d2d: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None) }.unwrap();
        TextShaper::new(&d2d).unwrap()
    }

    #[test]
    fn the_timer_hint_and_the_music_sheet_lines_have_room() {
        let sh = test_shaper();
        let ink = |t: &str, ty: Type| sh.shape_spaced(t, ty.line()).unwrap().ink;
        let [l, _, r, _] = ink(ENTRY_HINT, matte::LABEL_XS);
        assert!(r - l <= UNIT - 2.0 * PAD, "{}", r - l);
        // The artist's lowest letters end above the play button's ring.
        let (_, title_h) = cap_line(&sh, matte::HEADLINE_MD, RS_PAD).unwrap();
        let (artist_y, _) = cap_line(&sh, matte::BODY_SM, RS_PAD + title_h + 6.0).unwrap();
        let bottom = artist_y + ink("gypsy", matte::BODY_SM)[3];
        let play_top = MS_TRANSPORT_CY - MS_PLAY_R;
        assert!(bottom + 3.0 <= play_top, "{bottom} {play_top}");
    }

    #[test]
    fn every_badge_date_fits_its_disc() {
        let sh = test_shaper();
        // 10 DIP of air either side of the widest date, inside the disc's chord there.
        let room = PHOTO_BADGE_D - 2.0 * 10.0;
        for m in 1..=12 {
            let d = crate::modules::widgets::cells::photo_date((m, 30));
            let w = sh.shape_spaced(&d, PHOTO_DATE.line()).unwrap().size.0;
            assert!(w <= room, "{d} is {w} DIP");
        }
    }

    #[test]
    fn card_clicks_land_on_the_drawn_controls() {
        let np = |state: MediaState, p: (f32, f32)| card_hit(Kind::NowPlaying, media(state), p);
        // Playing: the transport under the art row; anywhere else opens the sheet.
        let play = MediaState::Playing;
        assert_eq!(
            np(play, (NP_CX[1], NP_PLAYING_CY)),
            Some(CardHit::PlayPause)
        );
        assert_eq!(
            np(play, (NP_CX[0] + 5.0, NP_PLAYING_CY - 5.0)),
            Some(CardHit::Prev)
        );
        assert_eq!(
            np(play, (NP_CX[2], NP_PLAYING_CY + 10.0)),
            Some(CardHit::Next)
        );
        assert_eq!(np(play, (40.0, 40.0)), Some(CardHit::Open), "the art");
        assert_eq!(
            np(play, (79.0, NP_BAND_CY)),
            Some(CardHit::Open),
            "the band"
        );
        assert_eq!(np(play, (-1.0, 40.0)), None);
        // Paused and stopped: the transport on the bottom padding.
        for st in [MediaState::Paused, MediaState::Stopped] {
            assert_eq!(np(st, (NP_CX[1], NP_PAUSED_CY)), Some(CardHit::PlayPause));
            assert_eq!(np(st, (NP_CX[2], NP_PAUSED_CY)), Some(CardHit::Next));
            assert_eq!(np(st, (NP_CX[1], NP_PLAYING_CY)), Some(CardHit::Open));
        }
        // Idle: OPEN PLAYER; the rest opens the sheet; no transport.
        let idle = MediaState::Idle;
        assert_eq!(
            np(idle, (TIMER_PILL.cx(), TIMER_PILL.cy())),
            Some(CardHit::OpenPlayer)
        );
        assert_eq!(np(idle, (NP_CX[1], NP_PLAYING_CY)), Some(CardHit::Open));
        assert_eq!(np(idle, (UNIT + 1.0, 40.0)), None);
        // The second row's indicator ticks it; only drawn rows take clicks; the rest of the
        // card (its title, the empty card's pill) opens the sheet.
        let ring = (PAD + REM_DOT_R, rem_row_cy(1) + 4.0);
        assert_eq!(
            card_hit(Kind::Reminders, rows(3), ring),
            Some(CardHit::Check(1))
        );
        assert_eq!(
            card_hit(Kind::Reminders, rows(1), ring),
            Some(CardHit::Open)
        );
        assert_eq!(
            card_hit(
                Kind::Reminders,
                rows(3),
                (REM_TITLE_X + 30.0, rem_row_cy(1))
            ),
            Some(CardHit::Open)
        );
        assert_eq!(
            card_hit(Kind::Reminders, rows(0), (WORLD_ADD.cx(), WORLD_ADD.cy())),
            Some(CardHit::Open)
        );
        assert_eq!(card_hit(Kind::Reminders, rows(3), (UNIT + 2.0, 40.0)), None);
        assert_eq!(card_hit(Kind::Clock, rows(0), (79.0, 79.0)), None);
        assert_eq!(card_hit(Kind::Weather, rows(0), (79.0, 79.0)), None);
    }

    #[test]
    fn the_reminders_card_fits_its_square_and_the_sheet_keeps_a_full_page() {
        // Header, three rows, the weekday letters and two dot rows inside the padding.
        assert!(rem_row_cy(0) - REM_DOT_R > PAD + matte::BADGE);
        assert!(rem_row_cy(CARD_ROWS - 1) + REM_ROW_PITCH * 0.5 < REM_LETTERS_BOTTOM - 8.0);
        assert!((REM_LED_Y[1] + REM_LED_R - (UNIT - PAD)).abs() < 1e-3);
        assert!((rem_col_cx(6) + REM_COL_W * 0.5 - (UNIT - PAD)).abs() < 1e-3);
        assert_eq!(sheet_first(0, 3), 0);
        assert_eq!(sheet_first(4, 7), 2, "the last page stays full");
        assert_eq!(sheet_first(1, 7), 1);
    }

    #[test]
    fn sheet_clicks_land_on_the_drawn_controls() {
        let m = SheetKind::Media;
        assert_eq!(
            sheet_hit(m, 0, (RS_CLOSE_CX, RS_HEAD_CY)),
            Some(SheetHit::Back)
        );
        let hit = |p: (f32, f32)| sheet_hit(m, 0, p);
        assert_eq!(hit((MS_CX[0], MS_TRANSPORT_CY)), Some(SheetHit::Prev));
        assert_eq!(hit((MS_CX[1], MS_TRANSPORT_CY)), Some(SheetHit::PlayPause));
        assert_eq!(hit((MS_CX[2] + 4.0, MS_TRANSPORT_CY)), Some(SheetHit::Next));
        // The volume dots: up to the dot clicked, 10 % a dot; left of them, 0.
        assert_eq!(
            hit((MS_VOL_X0 - 4.0, VOLUME_Y)),
            Some(SheetHit::Volume(0.0))
        );
        let fifth = MS_VOL_X0 + 4.5 * MS_VOL_PITCH;
        let Some(SheetHit::Volume(v)) = hit((fifth, VOLUME_Y + 3.0)) else {
            panic!("volume");
        };
        assert!((v - 0.5).abs() < 1e-4, "{v}");
        assert_eq!(hit((MS_BAR_X1, SCRUB_Y)), Some(SheetHit::Scrub(1.0)));
        assert_eq!(hit((MS_BAR_X0, SCRUB_Y + 4.0)), Some(SheetHit::Scrub(0.0)));
        assert_eq!(
            hit((REM_SHEET - RS_PAD - 10.0, VOLUME_Y)),
            Some(SheetHit::Device)
        );
        assert_eq!(
            hit((REM_SHEET * 0.5, MS_LYRIC_Y + MS_LYRIC_H)),
            None,
            "the lyrics"
        );
        assert_eq!(hit((MS_TEXT_X + 4.0, RS_PAD + 6.0)), None, "the title");
        let r = SheetKind::Reminders;
        assert_eq!(
            sheet_hit(r, 0, (RS_CLOSE_CX, RS_HEAD_CY)),
            Some(SheetHit::Back)
        );
        assert_eq!(
            sheet_hit(r, 0, (FIELD.cx(), FIELD.cy())),
            Some(SheetHit::Field)
        );
        assert_eq!(
            sheet_hit(r, 0, (RS_PLUS_CX, RS_BAR.cy())),
            Some(SheetHit::Add)
        );
        let row = sheet_row(1);
        assert_eq!(
            sheet_hit(r, 2, (RS_PAD + RS_DOT_R, row.cy())),
            Some(SheetHit::Check(1))
        );
        assert_eq!(sheet_hit(r, 2, (row.cx(), row.cy())), None, "the title");
        assert_eq!(
            sheet_hit(r, 1, (RS_PAD + RS_DOT_R, row.cy())),
            None,
            "row not drawn"
        );
        // Every control sits inside its sheet; the list ends above the quick-add bar.
        assert_eq!(m.size(), r.size(), "both sheets are 2x2");
        assert!(sheet_row(SHEET_ROWS - 1).y + RS_ROW_H < RS_BAR.y);
        assert!(RS_BAR.y + RS_BAR.h <= r.size().h - RS_PAD);
        assert_eq!(r.size(), Size { w: 328.0, h: 328.0 }, "2x2");
    }

    #[test]
    fn sheets_stay_on_screen_and_lyrics_keep_the_current_line_near_the_top() {
        let work = Size {
            w: 1920.0,
            h: 1040.0,
        };
        let s = SheetKind::Media.size();
        assert_eq!(sheet_origin((40.0, 300.0), s, work), (40.0, 300.0));
        let (x, y) = sheet_origin((1800.0, 900.0), s, work);
        assert!(x + s.w <= work.w - 12.0 && y + s.h <= work.h - 12.0);
        assert_eq!(sheet_origin((-50.0, -5.0), s, work), (12.0, 12.0));
        assert_eq!(lyric_window(None, 10), (0, None));
        assert_eq!(lyric_window(Some(0), 10), (0, Some(0)));
        assert_eq!(lyric_window(Some(5), 10), (4, Some(1)));
        assert_eq!(lyric_window(Some(50), 10), (8, Some(1)));
    }

    fn media(state: MediaState) -> Shown {
        Shown {
            media: state,
            ..Shown::default()
        }
    }

    #[test]
    fn the_now_playing_card_and_sheet_fit_their_squares() {
        // Card: the art row, the transport, the band, each inside the padding, apart.
        const { assert!(PAD + NP_ART + 8.0 <= NP_PLAYING_CY - NP_PLAY_R) };
        const { assert!(NP_PLAYING_CY + NP_PLAY_R + 6.0 <= NP_BAND_Y) };
        const { assert!(NP_BAND_CY + 8.0 <= UNIT - PAD) };
        const { assert!(NP_CX[0] - NP_SMALL_R >= PAD && NP_CX[2] + NP_SMALL_R <= UNIT - PAD) };
        const {
            assert!(
                NP_CX[0] + NP_HIT_SMALL <= NP_CX[1] - NP_HIT_PLAY,
                "the hit circles stay apart"
            )
        };
        // Paused: the art row between the header and the transport.
        const { assert!(NP_PAUSED_ART_Y >= PAD + matte::STATUS_H + 8.0) };
        const { assert!(NP_PAUSED_ART_Y + NP_ART + 8.0 <= NP_PAUSED_CY - NP_PLAY_R) };
        assert!((NP_PAUSED_CY + NP_PLAY_R - (UNIT - PAD)).abs() < 1e-3);
        // Sheet: transport under the title stack beside the art, clear of the close button;
        // the scrubber, volume, rule and three lyric slots in order inside the padding.
        const { assert!(MS_CX[2] + MS_SMALL_R < RS_CLOSE_CX - RS_CLOSE_R) };
        assert!((MS_TRANSPORT_CY + MS_PLAY_R - (RS_PAD + MS_ART)).abs() < 1e-3);
        const { assert!(RS_PAD + MS_ART + 12.0 <= SCRUB_Y - 6.0) };
        const { assert!(SCRUB_Y + 12.0 <= VOLUME_Y - 12.0) };
        const { assert!(VOLUME_Y + 12.0 <= MS_RULE_Y) };
        assert!(MS_LYRIC_Y + MS_LYRICS as f32 * MS_LYRIC_H <= REM_SHEET - RS_PAD);
        const { assert!(MS_BAR_X1 - MS_BAR_X0 > 160.0) };
        let seg = (MS_BAR_X1 - MS_BAR_X0) / MS_SEGMENTS as f32 - MS_SEG_GAP;
        assert!(seg > MS_SEG_H, "segments wider than tall: {seg}");
        const { assert!(MS_DEVICE_X + 60.0 < REM_SHEET - RS_PAD) };
    }

    #[test]
    fn the_ring_and_scrubber_run_only_while_live() {
        let mut f = MediaFace {
            state: MediaState::Playing,
            title: String::new(),
            artist: String::new(),
            elapsed_ms: 50_000,
            total_ms: 200_000,
            rate: 1.0,
            anchor: 1,
            live: true,
            band: String::new(),
            lyric: false,
        };
        assert_eq!(track_run(&f), (0.25, Some(150_000)));
        f.rate = 2.0;
        assert_eq!(track_run(&f), (0.25, Some(75_000)));
        // Held (paused, or under a fullscreen app): where it stands, no run.
        f.live = false;
        assert_eq!(track_run(&f), (0.25, None));
        // No length: empty; at its end: full, no run.
        f.live = true;
        f.total_ms = 0;
        assert_eq!(track_run(&f), (0.0, None));
        f.total_ms = 40_000;
        assert_eq!(track_run(&f), (1.0, None));
        assert_eq!(volume_step(0.0), 0.0);
        assert_eq!(volume_step(0.01), 0.1);
        assert_eq!(volume_step(0.95), 1.0);
        assert_eq!(volume_step(1.5), 1.0);
        assert_eq!(MediaState::Stopped.label(), "Stopped");
        assert_eq!(MediaState::Paused.label(), "Paused");
    }

    fn rows(n: usize) -> Shown {
        Shown {
            rows: n,
            ..Shown::default()
        }
    }

    fn timer(t: TimerState) -> Shown {
        Shown {
            timer: t,
            ..Shown::default()
        }
    }

    #[test]
    fn the_timer_card_takes_clicks_where_its_state_draws_controls() {
        use TimerState::*;
        let pill = (TIMER_PILL.cx(), TIMER_PILL.cy());
        for s in [Idle, Running, Done, Entry] {
            assert_eq!(
                card_hit(Kind::Timer, timer(s), pill),
                Some(CardHit::TimerPrimary),
                "{s:?}"
            );
            assert_eq!(
                card_hit(Kind::Timer, timer(s), (TIMER_RESET.cx(), TIMER_RESET.cy())),
                Some(CardHit::TimerPrimary),
                "{s:?}: the full-width pill"
            );
        }
        // Paused: RESUME and the reset badge beside it.
        assert_eq!(
            card_hit(
                Kind::Timer,
                timer(Paused),
                (TIMER_RESUME.cx(), TIMER_RESUME.cy())
            ),
            Some(CardHit::TimerPrimary)
        );
        assert_eq!(
            card_hit(
                Kind::Timer,
                timer(Paused),
                (TIMER_RESET.cx(), TIMER_RESET.cy())
            ),
            Some(CardHit::TimerSecondary)
        );
        assert_eq!(
            card_hit(
                Kind::Timer,
                timer(Paused),
                (UNIT - PAD - matte::BADGE - 4.0, TIMER_PILL.cy())
            ),
            None,
            "the gap between them"
        );
        // Idle: the neighbours step the picker; the selected length and the header do nothing.
        let mid = UNIT * 0.5;
        assert_eq!(
            card_hit(Kind::Timer, timer(Idle), (mid, PICK_CY - PICK_DY)),
            Some(CardHit::TimerPrev)
        );
        assert_eq!(
            card_hit(Kind::Timer, timer(Idle), (mid, PICK_CY + PICK_DY)),
            Some(CardHit::TimerNext)
        );
        assert_eq!(
            card_hit(Kind::Timer, timer(Idle), (mid, PICK_CY)),
            Some(CardHit::TimerType),
            "the picked length opens the field"
        );
        assert_eq!(card_hit(Kind::Timer, timer(Idle), (mid, PAD)), None);
        // Typing: the field (to take the keys again) and the pill; no picker steps.
        assert_eq!(
            card_hit(Kind::Timer, timer(Entry), (mid, PICK_CY + 20.0)),
            Some(CardHit::TimerType)
        );
        assert_eq!(
            card_hit(Kind::Timer, timer(Entry), pill),
            Some(CardHit::TimerPrimary)
        );
        assert_eq!(
            card_hit(Kind::Timer, timer(Entry), (mid, PICK_CY - PICK_DY - 5.0)),
            None
        );
        for s in [Running, Paused, Done] {
            assert_eq!(
                card_hit(Kind::Timer, timer(s), (mid, PICK_CY - PICK_DY)),
                None,
                "{s:?} has no picker"
            );
        }
    }

    #[test]
    fn the_timer_layout_fits_the_card() {
        // Pills and the badge on the bottom padding, the badge 8 DIP from the shorter pill.
        assert!((TIMER_PILL.x + TIMER_PILL.w - (UNIT - PAD)).abs() < 1e-3);
        assert!((TIMER_RESET.x + TIMER_RESET.w - (UNIT - PAD)).abs() < 1e-3);
        assert!((TIMER_RESET.x - (TIMER_RESUME.x + TIMER_RESUME.w) - 8.0).abs() < 1e-3);
        assert!((TIMER_PILL.y + TIMER_PILL.h - (UNIT - PAD)).abs() < 1e-3);
        // The picker's three targets are 28 DIP, end to end, clear of the header and the pill,
        // each over what it acts on.
        const { assert!(TIMER_PREV.y >= 24.0 && TIMER_NEXT.y + TIMER_NEXT.h <= TIMER_PILL_Y) };
        assert!((TIMER_PREV.y + TIMER_PREV.h - TIMER_TYPE.y).abs() < 1e-3);
        assert!((TIMER_TYPE.y + TIMER_TYPE.h - TIMER_NEXT.y).abs() < 1e-3);
        assert!(TIMER_PREV.contains((UNIT * 0.5, PICK_CY - PICK_DY)));
        assert!(TIMER_TYPE.contains((UNIT * 0.5, PICK_CY)));
        assert!(TIMER_NEXT.contains((UNIT * 0.5, PICK_CY + PICK_DY)));
        // The field sits inside the band, its hint between it and the pill.
        const { assert!(TIMER_FIELD.y > 24.0 && TIMER_FIELD.y + TIMER_FIELD.h + 12.0 < TIMER_PILL_Y) };
        // The countdown and its bar sit between the header and the pill.
        const { assert!(COUNT_CY - 14.0 > 24.0 + 8.0) };
        const { assert!(TIMER_BAR_Y + TIMER_PITCH < TIMER_PILL_Y - 8.0) };
    }

    #[test]
    fn the_burst_rings_the_done_numeral_inside_the_card() {
        // "00:00" at 32 DIP: about 91 x 23 DIP of ink (measured on the shot).
        let (hw, hh) = (45.6, 11.5);
        let (big, small) = burst_dots(hw, hh);
        for (x, y) in big.iter().chain(small.iter()) {
            // Clear of the ink by a gap that reads as a separate dot, not part of a digit.
            let outside = x.abs() > hw + 6.0 || y.abs() > hh + 4.5;
            assert!(outside, "({x}, {y}) touches the numeral");
            assert!(
                x.abs() + 1.6 <= UNIT * 0.5 - PAD,
                "({x}, {y}) leaves the content"
            );
            assert!(PICK_CY + y - 1.6 > 24.0 && PICK_CY + y + 1.6 < TIMER_PILL_Y);
        }
        assert_eq!(big[0].0, 0.0, "a big dot on top, centred");
        assert!(big[0].1 < 0.0);
    }

    #[test]
    fn labels_and_times_read_as_designed() {
        use TimerState::*;
        assert_eq!(timer_labels(Idle, false), ("FOCUS TIMER", "Start session"));
        assert_eq!(timer_labels(Running, false), ("FOCUS TIMER", "Pause"));
        assert_eq!(timer_labels(Paused, false), ("FOCUS TIMER", "Resume"));
        assert_eq!(timer_labels(Running, true), ("BREAK", "Pause"));
        assert_eq!(timer_labels(Done, false), ("SESSION DONE", "Start break"));
        assert_eq!(timer_labels(Entry, false), ("FOCUS TIMER", "Start session"));
        assert_eq!(timer_type("25:00").size, 40.0);
        assert_eq!(timer_type("1:05:00").size, 28.0);
        assert_eq!(track_time(108_400), "01:48");
        assert_eq!(track_time(204_000), "03:24");
        assert_eq!(track_time(3_725_000), "1:02:05");
    }

    #[test]
    fn the_dot_dial_matches_the_stitch_frame() {
        let dots = dial_dots();
        // Twelve dots on one ring, from 12 clockwise, the quarters bigger.
        assert!(dots
            .iter()
            .all(|d| ((d.0 .0.hypot(d.0 .1)) - DIAL_RING).abs() < 1e-3));
        assert!((dots[0].0 .1 + DIAL_RING).abs() < 1e-3 && dots[0].0 .0.abs() < 1e-3);
        assert!((dots[3].0 .0 - DIAL_RING).abs() < 1e-3);
        let big: Vec<usize> = (0..12).filter(|&i| dots[i].1 == DIAL_DOT_BIG).collect();
        assert_eq!(big, [0, 3, 6, 9]);
        // Scaled to the cell, the ring and its dots stay inside it.
        let k = UNIT / DIAL_FRAME;
        assert!((DIAL_RING + DIAL_DOT_BIG) * k < UNIT * 0.5);
        // A hand reaches its length plus a round end, and only a round end behind the pivot.
        let fig = hand_figure(HOUR_LEN, HOUR_W, k);
        let tip = fig.iter().map(|p| p.1).fold(f32::MAX, f32::min);
        let back = fig.iter().map(|p| p.1).fold(f32::MIN, f32::max);
        assert!((tip + (HOUR_LEN + HOUR_W * 0.5) * k).abs() < 1e-3);
        assert!((back - HOUR_W * 0.5 * k).abs() < 1e-3);
        let wide = fig.iter().map(|p| p.0.abs()).fold(0.0, f32::max);
        assert!((wide - HOUR_W * 0.5 * k).abs() < 1e-3);
        const { assert!(MINUTE_LEN > HOUR_LEN && MINUTE_W < HOUR_W) };
        const { assert!(SECOND_ORBIT < MINUTE_LEN + 4.0 && SECOND_ORBIT + SECOND_DOT < DIAL_RING) };
    }

    #[test]
    fn the_digital_seconds_fit_the_card() {
        // 12 dots of 5 s make a minute; the bar and the count share the bottom line.
        assert_eq!(SEC_DOTS * 5_000, MINUTE_MS);
        const { assert!(PAD + SEC_BAR_W + 24.0 <= UNIT - PAD, "room for the count") };
        // The LED time "88:88" (25 columns at a tenth of an em) fits between the paddings.
        let w = 25.0 * TIME.size * 0.1 + 4.0 * TIME.spacing;
        assert!(w <= UNIT - 2.0 * PAD, "{w}");
    }
}
