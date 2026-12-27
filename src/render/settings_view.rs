//! The Settings window's content (Steps 5a and 5b): the theme's material over the
//! whole window, a sidebar (search field and the nine categories), and a page on the right
//! (caption, title, section headers, rows of title + one-line description + control: a switch,
//! a button, a text field or a read-only value), and a note line at the pane's foot. Its own
//! DesktopWindowTarget on the shared compositor; the app drops this view before its window.
//!
//! A theme switch recolours the brushes every visual already uses and swaps the material
//! brush; it never rebuilds the tree. A tab switch replaces only the page container. Layout
//! and hit-testing are pure (`HitLayout`, `intent_at`), so the pointer path is a thin
//! translation the `--demo` scenario can fire as well.

use windows::core::{h, Interface, Result};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain1;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionBrush, CompositionColorBrush,
    CompositionColorGradientStop, CompositionEllipseGeometry, CompositionMappingMode,
    CompositionRoundedRectangleGeometry, CompositionSpriteShape, CompositionSurfaceBrush,
    Compositor, ContainerVisual, ShapeVisual, SpriteVisual, Visual,
};
use windows_numerics::Vector2;

use super::card::Rect;
use super::color_wheel as cw;
use super::compositor::{chain_brush, color, material_brush, GlassEdge};
use super::content::TextItem;
use super::text::{styles, Face, Style, TextShaper};
use super::theme::{Recipe, Rgba, THEMES};
use super::widget_layer::CellId;
use crate::modules::widgets::cells::PHOTO_EVERY_LABELS;
use crate::modules::widgets::textclock::{
    LETTER_GAP_MAX, LETTER_GAP_MIN, LINE_SPACING_MAX, LINE_SPACING_MIN, PLATE_OPACITY_MAX,
    PLATE_OPACITY_MIN, SCALE_MAX, SCALE_MIN,
};
use crate::platform::window::{Window, SETTINGS_CAPTION_DIP, SETTINGS_CLOSE_DIP};

/// Window size, DIP.
pub const WIN_W: f32 = 900.0;
pub const WIN_H: f32 = 660.0;
const SIDEBAR_W: f32 = 248.0;
const PANE_X: f32 = 280.0;
const PANE_W: f32 = WIN_W - PANE_X - 32.0;
/// Top of the page title, and of the page under it.
const HEADLINE_Y: f32 = 58.0;
const CONTENT_Y: f32 = 120.0;
const CAT_Y: f32 = 106.0;
const CAT_H: f32 = 38.0;
const CAT_GAP: f32 = 2.0;
const CHIP_H: f32 = 34.0;
const CHIP_GAP: f32 = 8.0;
const ROW_H: f32 = 64.0;
const ROW_GAP: f32 = 8.0;
/// Six compact selector cards per row: every widget kind in two rows, more clocks in a third
/// (`MAX_CARDS`), so the grid never grows into the selected cell's controls below it.
const CARD_COLS: usize = 6;
const CARD_H: f32 = 52.0;
const CARD_GAP: f32 = 6.0;
/// A card's inner padding left and right of its state and switch.
const CARD_PAD: f32 = 10.0;
/// The Widgets page below the cards, on an 8-pt rhythm: section captions, then the colour
/// column (wheel, brightness bar, accent button, swatch) beside one grouped card of rows.
const DETAIL_GAP: f32 = 20.0;
const DETAIL_CAPTION_H: f32 = 18.0;
const DETAIL_COL_GAP: f32 = 28.0;
/// Seven rows under the fullest card grid fit above the note line at this height (28 DIP
/// controls keep 3 DIP of air); a text clock's nine and the Photo card's ten scroll inside
/// the grouped card.
const DETAIL_ROW_H: f32 = 34.0;
/// The most rows a cell shows (the Photo card).
pub const MAX_DETAIL_ROWS: usize = 10;
/// Air between the grouped card's foot and the note line.
const DETAIL_FOOT: f32 = 4.0;

/// One row of the selected cell's grouped card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailRow {
    On,
    Size,
    LetterGap,
    LineSpacing,
    Style,
    Opacity,
    Hours,
    Lock,
    Reset,
    /// The Bento clock: the dot dial or the LED card (Dot-Matrix Bento, Phase 2).
    Face,
    /// The System Stats card: CPU, GPU, RAM or Network.
    View,
    /// The Photo card: Choose photo..., Choose folder..., Change every, Date badge.
    PhotoFile,
    PhotoFolder,
    PhotoEvery,
    PhotoBadge,
}

/// The Bento clock card: its face, then the time format (the LED card's 12 / 24 h).
const CLOCK_ROWS: [DetailRow; 8] = [
    DetailRow::On,
    DetailRow::Size,
    DetailRow::Face,
    DetailRow::Hours,
    DetailRow::Style,
    DetailRow::Opacity,
    DetailRow::Lock,
    DetailRow::Reset,
];

/// Every cell but a text clock.
const CELL_ROWS: [DetailRow; 7] = [
    DetailRow::On,
    DetailRow::Size,
    DetailRow::Style,
    DetailRow::Opacity,
    DetailRow::Hours,
    DetailRow::Lock,
    DetailRow::Reset,
];
/// A text clock: its letter and line spacing right after Size.
const TEXT_ROWS: [DetailRow; 9] = [
    DetailRow::On,
    DetailRow::Size,
    DetailRow::LetterGap,
    DetailRow::LineSpacing,
    DetailRow::Style,
    DetailRow::Opacity,
    DetailRow::Hours,
    DetailRow::Lock,
    DetailRow::Reset,
];

/// The System Stats card: its view where a clock's time format would be.
const STATS_ROWS: [DetailRow; 7] = [
    DetailRow::On,
    DetailRow::Size,
    DetailRow::View,
    DetailRow::Style,
    DetailRow::Opacity,
    DetailRow::Lock,
    DetailRow::Reset,
];

/// The Photo card: where its picture comes from and how it changes, after Size.
const PHOTO_ROWS: [DetailRow; MAX_DETAIL_ROWS] = [
    DetailRow::On,
    DetailRow::Size,
    DetailRow::PhotoFile,
    DetailRow::PhotoFolder,
    DetailRow::PhotoEvery,
    DetailRow::PhotoBadge,
    DetailRow::Style,
    DetailRow::Opacity,
    DetailRow::Lock,
    DetailRow::Reset,
];

/// Which list of rows a cell's detail shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowSet {
    Cell,
    Text,
    Clock,
    Stats,
    Photo,
}

impl CellLook {
    pub fn rows(&self) -> RowSet {
        if self.letter_gap.is_some() {
            RowSet::Text
        } else if self.clock.is_some() {
            RowSet::Clock
        } else if self.stats.is_some() {
            RowSet::Stats
        } else if self.photo.is_some() {
            RowSet::Photo
        } else {
            RowSet::Cell
        }
    }
}

/// The rows a cell shows, top to bottom. Pure.
pub fn detail_rows(set: RowSet) -> &'static [DetailRow] {
    match set {
        RowSet::Text => &TEXT_ROWS,
        RowSet::Clock => &CLOCK_ROWS,
        RowSet::Stats => &STATS_ROWS,
        RowSet::Photo => &PHOTO_ROWS,
        RowSet::Cell => &CELL_ROWS,
    }
}

impl DetailRow {
    fn label(self) -> &'static str {
        match self {
            DetailRow::On => "Show on desktop",
            DetailRow::Size => "Size",
            DetailRow::LetterGap => "Letter spacing",
            DetailRow::LineSpacing => "Line spacing",
            DetailRow::Style => "Style",
            DetailRow::Opacity => "Plate opacity",
            DetailRow::Hours => "Time format",
            DetailRow::Lock => "Lock position",
            DetailRow::Reset => "Position",
            DetailRow::Face => "Clock face",
            DetailRow::View => "View",
            DetailRow::PhotoFile => "Photo",
            DetailRow::PhotoFolder => "Folder",
            DetailRow::PhotoEvery => "Change every",
            DetailRow::PhotoBadge => "Date badge",
        }
    }
}
const SEG_H: f32 = 28.0;
pub const STYLE_LABELS: [&str; 4] = ["Dark", "White", "Blush", "Clear"];
/// Segment 0 is 12-hour (`Seg::Hours(0)`), segment 1 is 24-hour.
pub const HOURS_LABELS: [&str; 2] = ["12h", "24h"];
/// Segment 0 is the dot dial (`Seg::Face(0)`), segment 1 the digital LED card.
pub const FACE_LABELS: [&str; 2] = ["Analog", "Digital"];
/// The System Stats card's views (`Seg::StatsView(i)`: index into `StatsView::ALL`).
pub const VIEW_LABELS: [&str; 4] = ["CPU", "GPU", "RAM", "Network"];
const VIEW_SEG_W: f32 = 252.0;
const HOURS_SEG_W: f32 = 120.0;
const STYLE_SEG_W: f32 = 228.0;
const OPACITY_W: f32 = 168.0;
const OPACITY_H: f32 = 4.0;
/// Gap between a slider's percent readout and the track's left end.
const READOUT_GAP: f32 = 20.0;
const SWITCH_W: f32 = 40.0;
const SWITCH_H: f32 = 22.0;
const WHEEL_D: f32 = 136.0;
const SLIDER_H: f32 = 12.0;
/// Rows of the generic pages (every tab but Appearance and Widgets): denser than the
/// Appearance rows so General's seven rows and two headers fit above the note line.
const ROW2_H: f32 = 48.0;
const ROW2_GAP: f32 = 6.0;
const SECTION_H: f32 = 46.0;
const SECTION_GAP: f32 = 14.0;
const BUTTON_H: f32 = 30.0;
/// Between the two buttons of a `Control::Buttons` row.
const BUTTONS_GAP: f32 = 8.0;
const FIELD_W: f32 = 250.0;
/// Widest a read-only value may be before it is clipped.
const VALUE_MAX_W: f32 = 300.0;
/// Top of the note line at the pane's foot (export, import, reset, a refused field).
pub const NOTE_Y: f32 = WIN_H - 34.0;
/// Clocks (`textclock::MAX_CLOCKS`) plus the widget kinds: at most three rows of `CARD_COLS`.
pub const MAX_CARDS: usize = 15;
/// Characters kept in the search field.
pub const MAX_QUERY: usize = 32;
/// Glass themes are tuned for a 36 DIP pill over the desktop; behind a full page of text the
/// window blurs harder and lays a dark veil over the material so text keeps its contrast.
const WINDOW_BLUR: f32 = 30.0;
const GLASS_VEIL: f32 = 0.62;
const LENS_FADE_MS: i64 = 220;

const CAPTION: Style = Style {
    face: Face::Text,
    size: 11.0,
    semibold: true,
    tabular: false,
};
const HEADLINE: Style = Style {
    face: Face::Text,
    size: 28.0,
    semibold: true,
    tabular: false,
};
const ROW_TITLE: Style = Style {
    face: Face::Text,
    size: 14.0,
    semibold: false,
    tabular: false,
};
/// The Size slider's live percent: tabular figures, so the readout's right edge stays put and
/// its digits do not shift while it is dragged.
const SIZE_READOUT: Style = Style {
    face: Face::Text,
    size: 12.0,
    semibold: false,
    tabular: true,
};
const CLOSE_GLYPH: Style = Style {
    face: Face::Icons,
    size: 11.0,
    semibold: false,
    tabular: false,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    General,
    Appearance,
    Island,
    Panels,
    Widgets,
    /// The parts of Windows that Pilox can take over: its taskbar, the wallpaper.
    Desktop,
    Calls,
    Streaming,
    Remote,
    Gaming,
    Agents,
}

pub const CATEGORIES: [Category; 11] = [
    Category::General,
    Category::Appearance,
    Category::Island,
    Category::Panels,
    Category::Widgets,
    Category::Desktop,
    Category::Calls,
    Category::Streaming,
    Category::Remote,
    Category::Gaming,
    Category::Agents,
];

impl Category {
    pub fn name(self) -> &'static str {
        match self {
            Category::General => "General",
            Category::Appearance => "Appearance",
            Category::Island => "Island",
            Category::Panels => "Panels",
            Category::Widgets => "Widgets",
            Category::Desktop => "Desktop",
            Category::Calls => "Calls",
            Category::Streaming => "Streaming",
            Category::Remote => "Remote",
            Category::Gaming => "Gaming",
            Category::Agents => "AI Agents",
        }
    }

    /// Segoe Fluent Icons glyph.
    fn icon(self) -> &'static str {
        match self {
            Category::General => "\u{E713}",
            Category::Appearance => "\u{E790}",
            Category::Island => "\u{E7F4}",
            Category::Panels => "\u{E81E}",
            Category::Widgets => "\u{F0E2}",
            Category::Desktop => "\u{E8B9}",
            Category::Calls => "\u{E717}",
            Category::Streaming => "\u{E714}",
            Category::Remote => "\u{E8EA}",
            Category::Gaming => "\u{E7FC}",
            Category::Agents => "\u{E99A}",
        }
    }
}

/// The categories whose name contains `query` (case-insensitive); all for an empty query.
/// Pure.
pub fn visible_categories(query: &str) -> Vec<Category> {
    let q = query.trim().to_lowercase();
    CATEGORIES
        .iter()
        .copied()
        .filter(|c| q.is_empty() || c.name().to_lowercase().contains(&q))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    ReduceTransparency,
    /// The refracting glass instead of the blur.
    RealGlass,
    ReduceMotion,
    Autostart,
    TaskbarNotch,
    /// The dock hides while the pointer is elsewhere.
    DockAutohide,
    HideFromCapture,
    /// The companion Mochi in the compact pill.
    Mochi,
    /// Network egress (lrclib.net): only ever flipped by the owner.
    Lyrics,
    /// The playing lyric line in the compact pill (turns Lyrics on with it).
    LiveLyrics,
    ClipHistory,
    ClipList,
    /// Network egress (open-meteo.com): only ever flipped by the owner.
    Weather,
    /// obs-websocket on loopback.
    Creator,
    /// Screen recordings carry system audio.
    RecordAudio,
    /// The key combinations that work in every application.
    GlobalHotkeys,
    /// The selected widget or clock on the desktop.
    WidgetOn,
    /// The selected cell's position lock.
    WidgetLock,
    /// The Photo card's date badge.
    PhotoBadge,
    /// The phone remote on or off (Settings › Remote).
    Remote,
    /// The phone remote turns itself off after 10 minutes without a phone.
    RemoteAutoOff,
    RemoteMirror,
}

/// A button row's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Export,
    Import,
    Tips,
    DataFolder,
    /// The wallpaper's file dialog, and the owner's own wallpaper back.
    Wallpaper,
    WallpaperOff,
    /// Two clicks: the first arms it ("Click again to confirm"), the second applies.
    Reset,
    /// Primary, under the cursor, then each display.
    Monitor,
    /// Connect / Disconnect of the setup agent in that row (0 Claude Code, 1 Codex).
    Agent(usize),
    /// The selected cell back to its default place.
    ResetPosition,
    /// The Photo card's "Choose..." for a picture, and for a folder.
    PhotoChoose,
    PhotoFolder,
    /// The lyric offset stepper: + (`true`) or − (`false`).
    LyricOffset(bool),
    /// Settings › Calls: paste the calendar's address, or remove it.
    CalendarLink,
    /// Settings › Remote: a new PIN and code.
    RemoteNewCode,
    /// Settings › Remote: the list of paired phones, its back chevron, and Remove on row n.
    PhonesOpen,
    PhonesBack,
    PhoneRemove(usize),
    /// Settings › Remote: the elevated firewall rule (UAC).
    RemoteFirewall,
    /// Settings › Remote: the adapter's Windows network settings.
    RemoteNetwork,
    /// Settings › Remote: the next adapter.
    RemoteAdapter,
    /// Settings › Remote: the Launcher apps sub-view (Step 9b).
    LauncherEdit,
    /// The sub-view's back chevron.
    LauncherBack,
    /// Removes launcher entry n.
    LauncherRemove(usize),
    /// Adds quick-add chip n (a common app found installed).
    LauncherQuick(usize),
    /// Add App…: the file picker.
    LauncherAdd,
    /// Settings › Remote › Send to phone: the file picker (Remote Phase 4B.2).
    OfferChoose,
    /// Settings › Remote › Send to phone: withdraw every offered file.
    OfferClear,
}

/// A −/+ stepper with its value between the two buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stepper {
    LyricOffset,
}

impl Stepper {
    /// (−, +).
    pub fn buttons(self) -> (Button, Button) {
        match self {
            Stepper::LyricOffset => (Button::LyricOffset(false), Button::LyricOffset(true)),
        }
    }
}

/// Width of a stepper's value text box, DIP: "−5.00 s" with room to spare.
const STEPPER_VALUE_W: f32 = 64.0;
/// A stepper's whole width: two round buttons and the value.
const STEPPER_W: f32 = BUTTON_H * 2.0 + STEPPER_VALUE_W;
/// Space between a stepper and the switch to its right.
const STEPPER_GAP: f32 = 16.0;

/// One segment of the Widgets page's segmented controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seg {
    /// Index into `textclock::PLATES` (Dark, White, Blush, Clear).
    Style(usize),
    /// Index into `HOURS_LABELS`: 0 is 12-hour, 1 is 24-hour.
    Hours(usize),
    /// Settings › Island › Visibility: index into `IslandVisibility::ALL`.
    Visibility(usize),
    /// Settings › Island › Mode: index into `MODE_LABELS`.
    Mode(usize),
    /// Settings › Gaming: index into `GameSetting::ALL`.
    GameMode(usize),
    /// The Bento clock's face: index into `FACE_LABELS`.
    Face(usize),
    /// The System Stats card's view: index into `VIEW_LABELS`.
    StatsView(usize),
    /// The Photo card's "Change every": index into `cells::PHOTO_EVERY_LABELS`.
    PhotoEvery(usize),
}

/// A segmented control at the end of a generic row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegRow {
    Visibility,
    Mode,
    GameMode,
}

/// Segment 0 is the notch (`Seg::Mode(0)`), segment 1 floats below the edge.
pub const MODE_LABELS: [&str; 2] = ["Notch", "Floating"];

impl SegRow {
    fn labels(self) -> &'static [&'static str] {
        match self {
            SegRow::Visibility => &crate::intent::reveal::IslandVisibility::LABELS,
            SegRow::Mode => &MODE_LABELS,
            SegRow::GameMode => &crate::modules::game::GameSetting::LABELS,
        }
    }

    fn seg(self) -> fn(usize) -> Seg {
        match self {
            SegRow::Visibility => Seg::Visibility,
            SegRow::Mode => Seg::Mode,
            SegRow::GameMode => Seg::GameMode,
        }
    }

    /// Width of the control, DIP: every segment is as wide in one row as in another.
    fn width(self) -> f32 {
        88.0 * self.labels().len() as f32
    }
}

/// The window's text fields (besides the sidebar search).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextField {
    Place,
    DeckAddress,
    /// OBS's websocket password: only ever drawn as dots.
    ObsPassword,
}

impl TextField {
    /// Shown while the field is empty and not being typed in.
    pub fn placeholder(self) -> &'static str {
        match self {
            TextField::Place => "Name, latitude, longitude",
            TextField::DeckAddress => "e.g. 192.168.1.20",
            TextField::ObsPassword => "Not set",
        }
    }

    /// What is typed stays off the screen.
    pub fn secret(self) -> bool {
        self == TextField::ObsPassword
    }
}

/// What a generic row ends with.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Switch(Switch, bool),
    /// The action and the button's label.
    Button(Button, String),
    /// The field and its saved value ("" shows the placeholder).
    Field(TextField, String),
    /// Read-only text.
    Value(String),
    /// A segmented control and the chosen segment.
    Segmented(SegRow, usize),
    /// A switch with a stepper and its value text to its left (Panels: Live Lyrics and the
    /// lyric offset share a row; the page has no room for another).
    SwitchStepper(Switch, bool, Stepper, String),
    /// Two buttons side by side, the second at the row's right end (Send to phone: Add…,
    /// Clear).
    Buttons(Button, String, Button, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub title: std::borrow::Cow<'static, str>,
    pub note: String,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub note: &'static str,
    pub rows: Vec<Row>,
}

/// What a click in the Settings window asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsIntent {
    Close,
    Tab(Category),
    Theme(usize),
    Toggle(Switch),
    SelectWidget(CellId),
    ToggleWidget(CellId),
    /// Button down on the colour wheel: a drag starts (`HitLayout::wheel_pick`).
    WheelPress,
    /// Button down on the brightness bar (`HitLayout::slider_pick`).
    SliderPress,
    /// Button down on the plate opacity slider (`HitLayout::opacity_pick`).
    OpacityPress,
    /// Button down on the Size, Letter spacing or Line spacing slider
    /// (`HitLayout::knob_pick`).
    KnobPress(Knob),
    Segment(Seg),
    UseAccent,
    /// A click in the sidebar search field: typed keys go to the search again.
    Search,
    Press(Button),
    /// A click in a text field: typed keys go to it.
    Focus(TextField),
}

/// Where everything clickable is, in window DIP, for the page on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct HitLayout {
    pub cats: Vec<(Category, Rect)>,
    /// One per theme, in `THEMES` order (Appearance only).
    pub chips: Vec<Rect>,
    pub switches: Vec<(Switch, Rect)>,
    /// (widget, card, its switch), Widgets only.
    pub cards: Vec<(CellId, Rect, Rect)>,
    /// Centre and radius.
    pub wheel: Option<((f32, f32), f32)>,
    pub slider: Option<Rect>,
    pub accent: Option<Rect>,
    pub buttons: Vec<(Button, Rect)>,
    pub fields: Vec<(TextField, Rect)>,
    /// Widgets only: the style and time segments, the plate opacity and the Size tracks.
    pub segs: Vec<(Seg, Rect)>,
    pub opacity: Option<Rect>,
    /// The Size, Letter spacing and Line spacing tracks shown.
    pub knobs: Vec<(Knob, Rect)>,
    /// Widgets only: the grouped card (the rows' viewport) and its largest scroll, in rows.
    pub detail: Option<Rect>,
    pub detail_max: usize,
}

impl HitLayout {
    fn empty(cats: Vec<(Category, Rect)>) -> Self {
        Self {
            cats,
            chips: Vec::new(),
            switches: Vec::new(),
            cards: Vec::new(),
            wheel: None,
            slider: None,
            accent: None,
            buttons: Vec::new(),
            fields: Vec::new(),
            segs: Vec::new(),
            opacity: None,
            knobs: Vec::new(),
            detail: None,
            detail_max: 0,
        }
    }

    /// Plate opacity under `p` (clamped to the track's ends).
    pub fn opacity_pick(&self, p: (f32, f32)) -> Option<f32> {
        self.opacity.map(|r| opacity_value(r, p.0))
    }

    /// Slider `k`'s value under `p` (clamped to the track's ends).
    pub fn knob_pick(&self, k: Knob, p: (f32, f32)) -> Option<f32> {
        self.knob_track(k).map(|r| knob_value(k, r, p.0))
    }

    pub fn knob_track(&self, k: Knob) -> Option<Rect> {
        self.knobs.iter().find(|(w, _)| *w == k).map(|(_, r)| *r)
    }

    /// Hue and saturation under `p` (clamped to the rim), when the page has a wheel.
    pub fn wheel_pick(&self, p: (f32, f32)) -> Option<(f32, f32)> {
        self.wheel
            .map(|((cx, cy), r)| cw::pick(p.0 - cx, p.1 - cy, r))
    }

    /// Brightness under `p` (clamped to the bar's ends).
    pub fn slider_pick(&self, p: (f32, f32)) -> Option<f32> {
        self.slider.map(|r| cw::slider_value(p.0, r.x, r.w))
    }
}

pub fn close_rect() -> Rect {
    Rect {
        x: WIN_W - SETTINGS_CLOSE_DIP,
        y: 0.0,
        w: SETTINGS_CLOSE_DIP,
        h: SETTINGS_CAPTION_DIP,
    }
}

fn search_rect() -> Rect {
    Rect {
        x: 16.0,
        y: 56.0,
        w: SIDEBAR_W - 32.0,
        h: 34.0,
    }
}

/// Sidebar rows for the visible categories. Pure.
pub fn category_rects(cats: &[Category]) -> Vec<(Category, Rect)> {
    cats.iter()
        .enumerate()
        .map(|(i, &c)| {
            (
                c,
                Rect {
                    x: 8.0,
                    y: CAT_Y + i as f32 * (CAT_H + CAT_GAP),
                    w: SIDEBAR_W - 16.0,
                    h: CAT_H,
                },
            )
        })
        .collect()
}

/// Chips of the given widths from (x0, y0), wrapping at `max_w`. Pure.
pub fn chip_rects(widths: &[f32], x0: f32, y0: f32, max_w: f32) -> Vec<Rect> {
    let (mut x, mut y) = (x0, y0);
    widths
        .iter()
        .map(|&w| {
            if x > x0 && x + w > x0 + max_w {
                x = x0;
                y += CHIP_H + CHIP_GAP;
            }
            let r = Rect { x, y, w, h: CHIP_H };
            x += w + CHIP_GAP;
            r
        })
        .collect()
}

/// `n` widget cards in a grid from (x0, y0), each with its switch rectangle. Pure.
pub fn card_rects(n: usize, x0: f32, y0: f32) -> Vec<(Rect, Rect)> {
    let w = (PANE_W - CARD_GAP * (CARD_COLS - 1) as f32) / CARD_COLS as f32;
    (0..n.min(MAX_CARDS))
        .map(|i| {
            let (col, row) = (i % CARD_COLS, i / CARD_COLS);
            let card = Rect {
                x: x0 + col as f32 * (w + CARD_GAP),
                y: y0 + row as f32 * (CARD_H + CARD_GAP),
                w,
                h: CARD_H,
            };
            // The name takes the card's full width; the switch sits under it, at the right.
            let sw = Rect {
                x: card.x + card.w - CARD_PAD - SWITCH_W,
                // Low enough to clear a name as wide as the card.
                y: card.y + card.h - 5.0 - SWITCH_H,
                w: SWITCH_W,
                h: SWITCH_H,
            };
            (card, sw)
        })
        .collect()
}

/// Where the Widgets page puts everything below its cards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidgetDetail {
    /// Top of the two section captions.
    pub caption_y: f32,
    pub wheel_center: (f32, f32),
    pub bar: Rect,
    pub accent: Rect,
    pub swatch: Rect,
    /// The grouped card of the selected cell's rows: the viewport, whole rows only, so a
    /// scrolled row never draws over the card grid or the note line.
    pub group: Rect,
    /// Each row at its scrolled place; rows outside the viewport (`shown`) are not drawn.
    pub rows: [Rect; MAX_DETAIL_ROWS],
    /// Rows the cell has, the first one shown, how many fit.
    pub n: usize,
    pub first: usize,
    pub visible: usize,
    /// The largest scroll, rows (`n - visible`).
    pub max_scroll: usize,
}

impl WidgetDetail {
    /// Row `i` is inside the viewport.
    pub fn shown(&self, i: usize) -> bool {
        i >= self.first && i < self.first + self.visible
    }
}

/// The Widgets page's layout below a card grid ending at `grid_bottom`, for a cell with `n`
/// rows scrolled down by `scroll` rows (clamped). Pure.
pub fn widget_detail(grid_bottom: f32, n: usize, scroll: usize) -> WidgetDetail {
    let caption_y = grid_bottom + DETAIL_GAP;
    let top = caption_y + DETAIL_CAPTION_H;
    let r = WHEEL_D * 0.5;
    let bar = Rect {
        x: PANE_X,
        y: top + WHEEL_D + 12.0,
        w: WHEEL_D,
        h: SLIDER_H,
    };
    let accent = Rect {
        x: PANE_X,
        y: bar.y + bar.h + 12.0,
        w: WHEEL_D,
        h: BUTTON_H,
    };
    // A small swatch and the hex value on the caption line, after "COLOUR".
    let swatch = Rect {
        x: PANE_X + 60.0,
        y: caption_y + 1.0,
        w: 12.0,
        h: 12.0,
    };
    let gx = PANE_X + WHEEL_D + DETAIL_COL_GAP;
    let n = n.min(MAX_DETAIL_ROWS);
    let room = ((NOTE_Y - DETAIL_FOOT - top) / DETAIL_ROW_H)
        .floor()
        .max(1.0) as usize;
    let visible = n.min(room);
    let max_scroll = n - visible;
    let first = scroll.min(max_scroll);
    let group = Rect {
        x: gx,
        y: top,
        w: PANE_X + PANE_W - gx,
        h: DETAIL_ROW_H * visible as f32,
    };
    let rows = std::array::from_fn(|i| Rect {
        x: group.x,
        y: group.y + (i as f32 - first as f32) * DETAIL_ROW_H,
        w: group.w,
        h: DETAIL_ROW_H,
    });
    WidgetDetail {
        caption_y,
        wheel_center: (PANE_X + r, top + r),
        bar,
        accent,
        swatch,
        group,
        rows,
        n,
        first,
        visible,
        max_scroll,
    }
}

/// The thin scroll indicator inside the grouped card's right edge, only when the rows
/// overflow: its length is the share of rows shown, its place the share scrolled. Pure.
pub fn scroll_thumb(dl: &WidgetDetail) -> Option<Rect> {
    thumb(dl.group, dl.n, dl.first, dl.visible)
}

/// The scroll indicator for `n` rows in `group` with `visible` of them shown from `first`
/// (the Widgets rows and the Launcher apps list). Pure.
pub fn thumb(group: Rect, n: usize, first: usize, visible: usize) -> Option<Rect> {
    if visible >= n || n == 0 {
        return None;
    }
    let (y0, h) = (group.y + 6.0, group.h - 12.0);
    let nf = n as f32;
    Some(Rect {
        x: group.x + group.w - 6.0,
        y: y0 + h * first as f32 / nf,
        w: 3.0,
        h: h * visible as f32 / nf,
    })
}

/// `n` equal segments of a control `w` wide at the right end of `row`. Pure.
pub fn segment_rects(row: Rect, w: f32, n: usize) -> Vec<Rect> {
    let x0 = row.x + row.w - 14.0 - w;
    let y = row.y + (row.h - SEG_H) * 0.5;
    let sw = w / n.max(1) as f32;
    (0..n)
        .map(|i| Rect {
            x: x0 + i as f32 * sw,
            y,
            w: sw,
            h: SEG_H,
        })
        .collect()
}

/// The plate opacity track at the right end of `row`. Pure.
pub fn opacity_track(row: Rect) -> Rect {
    Rect {
        x: row.x + row.w - 14.0 - 9.0 - OPACITY_W,
        y: row.y + (row.h - OPACITY_H) * 0.5,
        w: OPACITY_W,
        h: OPACITY_H,
    }
}

/// The knob's x on `track` for plate opacity `v`. Pure.
pub fn opacity_x(track: Rect, v: f32) -> f32 {
    let t = (v - PLATE_OPACITY_MIN) / (PLATE_OPACITY_MAX - PLATE_OPACITY_MIN);
    track.x + track.w * t.clamp(0.0, 1.0)
}

/// Plate opacity at pointer x on `track`, in whole percent. Pure.
pub fn opacity_value(track: Rect, x: f32) -> f32 {
    let t = ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0);
    let v = PLATE_OPACITY_MIN + (PLATE_OPACITY_MAX - PLATE_OPACITY_MIN) * t;
    (v * 100.0).round() / 100.0
}

/// The sliders built like Size (same track, knob and right-aligned tabular readout).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Knob {
    /// The widget scale, 50 % .. 200 %.
    Size,
    /// A text clock's weekday letter gap, 2 .. 72 DIP.
    LetterGap,
    /// A text clock's line spacing, 50 % .. 150 %.
    LineSpacing,
}

impl Knob {
    pub fn range(self) -> (f32, f32) {
        match self {
            Knob::Size => (SCALE_MIN, SCALE_MAX),
            Knob::LetterGap => (LETTER_GAP_MIN, LETTER_GAP_MAX),
            Knob::LineSpacing => (LINE_SPACING_MIN, LINE_SPACING_MAX),
        }
    }

    /// Steps per unit: whole percent, or whole DIP for the letter gap.
    fn steps(self) -> f32 {
        match self {
            Knob::LetterGap => 1.0,
            Knob::Size | Knob::LineSpacing => 100.0,
        }
    }

    /// The readout: "100%" or "45 px". Pure.
    pub fn label(self, v: f32) -> String {
        let (lo, hi) = self.range();
        let v = v.clamp(lo, hi);
        match self {
            Knob::LetterGap => format!("{} px", v.round()),
            Knob::Size | Knob::LineSpacing => format!("{}%", (v * 100.0).round()),
        }
    }

    /// For the log.
    pub fn name(self) -> &'static str {
        match self {
            Knob::Size => "size",
            Knob::LetterGap => "letter spacing",
            Knob::LineSpacing => "line spacing",
        }
    }

    fn row(self) -> DetailRow {
        match self {
            Knob::Size => DetailRow::Size,
            Knob::LetterGap => DetailRow::LetterGap,
            Knob::LineSpacing => DetailRow::LineSpacing,
        }
    }
}

/// The knob's x on slider `k`'s `track` for value `v`. Pure.
pub fn knob_x(k: Knob, track: Rect, v: f32) -> f32 {
    let (lo, hi) = k.range();
    let t = (v - lo) / (hi - lo);
    track.x + track.w * t.clamp(0.0, 1.0)
}

/// Slider `k`'s value at pointer x on `track`, on its step. Pure.
pub fn knob_value(k: Knob, track: Rect, x: f32) -> f32 {
    let (lo, hi) = k.range();
    let t = ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0);
    let v = lo + (hi - lo) * t;
    (v * k.steps()).round() / k.steps()
}

/// Generic page rows from `CONTENT_Y`: per section, its header's top and its rows'
/// rectangles. Pure.
pub fn section_rows(counts: &[usize]) -> Vec<(f32, Vec<Rect>)> {
    let mut y = CONTENT_Y;
    counts
        .iter()
        .map(|&n| {
            let header = y;
            y += SECTION_H;
            let rows = (0..n)
                .map(|i| Rect {
                    x: PANE_X,
                    y: y + i as f32 * (ROW2_H + ROW2_GAP),
                    w: PANE_W,
                    h: ROW2_H,
                })
                .collect::<Vec<_>>();
            y = rows.last().map_or(y, |r| r.y + r.h) + SECTION_GAP;
            (header, rows)
        })
        .collect()
}

/// A button `w` wide at the right end of a row, vertically centred. Pure.
pub fn button_rect(row: Rect, w: f32) -> Rect {
    Rect {
        x: row.x + row.w - 14.0 - w,
        y: row.y + (row.h - BUTTON_H) * 0.5,
        w,
        h: BUTTON_H,
    }
}

/// A text field at the right end of a row. Pure.
pub fn field_rect(row: Rect) -> Rect {
    button_rect(row, FIELD_W)
}

/// A stepper ending at `right`, vertically centred in `row`: (− button, value centre x,
/// + button). Pure.
pub fn stepper_rects(row: Rect, right: f32) -> (Rect, f32, Rect) {
    let y = row.y + (row.h - BUTTON_H) * 0.5;
    let plus = Rect {
        x: right - BUTTON_H,
        y,
        w: BUTTON_H,
        h: BUTTON_H,
    };
    let minus = Rect {
        x: right - STEPPER_W,
        ..plus
    };
    (minus, right - BUTTON_H - STEPPER_VALUE_W * 0.5, plus)
}

/// The stepper left of a row's switch. Pure.
pub fn switch_stepper_rects(row: Rect) -> (Rect, f32, Rect) {
    stepper_rects(row, switch_rect(row).x - STEPPER_GAP)
}

/// A switch at the right end of a row or card, vertically centred.
fn switch_rect(row: Rect) -> Rect {
    Rect {
        x: row.x + row.w - 14.0 - SWITCH_W,
        y: row.y + (row.h - SWITCH_H) * 0.5,
        w: SWITCH_W,
        h: SWITCH_H,
    }
}

/// The intent of a button-down at window point `p` (DIP). Pure.
pub fn intent_at(p: (f32, f32), l: &HitLayout) -> Option<SettingsIntent> {
    if close_rect().contains(p) {
        return Some(SettingsIntent::Close);
    }
    if let Some((c, _)) = l.cats.iter().find(|(_, r)| r.contains(p)) {
        return Some(SettingsIntent::Tab(*c));
    }
    if search_rect().contains(p) {
        return Some(SettingsIntent::Search);
    }
    if let Some(i) = l.chips.iter().position(|r| r.contains(p)) {
        return Some(SettingsIntent::Theme(i));
    }
    if let Some((s, _)) = l.switches.iter().find(|(_, r)| r.contains(p)) {
        return Some(SettingsIntent::Toggle(*s));
    }
    if let Some((b, _)) = l.buttons.iter().find(|(_, r)| r.contains(p)) {
        return Some(SettingsIntent::Press(*b));
    }
    if let Some((f, _)) = l.fields.iter().find(|(_, r)| r.contains(p)) {
        return Some(SettingsIntent::Focus(*f));
    }
    for (id, card, sw) in &l.cards {
        if sw.contains(p) {
            return Some(SettingsIntent::ToggleWidget(*id));
        }
        if card.contains(p) {
            return Some(SettingsIntent::SelectWidget(*id));
        }
    }
    if let Some((seg, _)) = l.segs.iter().find(|(_, r)| r.contains(p)) {
        return Some(SettingsIntent::Segment(*seg));
    }
    if let Some(r) = l.opacity {
        // Taller than the thin track and past its ends, so the knob is easy to grab.
        let grab = Rect {
            x: r.x - 10.0,
            y: r.y - 12.0,
            w: r.w + 20.0,
            h: r.h + 24.0,
        };
        if grab.contains(p) {
            return Some(SettingsIntent::OpacityPress);
        }
    }
    for (k, r) in &l.knobs {
        let grab = Rect {
            x: r.x - 10.0,
            y: r.y - 12.0,
            w: r.w + 20.0,
            h: r.h + 24.0,
        };
        if grab.contains(p) {
            return Some(SettingsIntent::KnobPress(*k));
        }
    }
    if let Some(((cx, cy), r)) = l.wheel {
        let (dx, dy) = (p.0 - cx, p.1 - cy);
        if dx * dx + dy * dy <= r * r {
            return Some(SettingsIntent::WheelPress);
        }
    }
    if let Some(r) = l.slider {
        // A taller target than the bar itself, so the thin bar is easy to grab.
        let grab = Rect {
            x: r.x - 8.0,
            y: r.y - 10.0,
            w: r.w + 16.0,
            h: r.h + 20.0,
        };
        if grab.contains(p) {
            return Some(SettingsIntent::SliderPress);
        }
    }
    if l.accent.is_some_and(|r| r.contains(p)) {
        return Some(SettingsIntent::UseAccent);
    }
    None
}

/// The selected cell's customisation, as the Widgets page shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellLook {
    pub on: bool,
    /// The widget scale (`SCALE_MIN..=SCALE_MAX`).
    pub size: f32,
    /// Index into `textclock::PLATES`.
    pub style: usize,
    pub opacity: f32,
    pub locked: bool,
    /// 12-hour time; None when the cell shows no hour (the row then says so, with no control).
    pub hour12: Option<bool>,
    /// A text clock's weekday letter gap (DIP at scale 1); None for every other cell, which
    /// then shows no Letter spacing or Line spacing rows.
    pub letter_gap: Option<f32>,
    pub line_spacing: f32,
    /// The Bento clock card's options (Step 10a); None for every other cell.
    pub clock: Option<ClockLook>,
    /// The System Stats card's view (index into `VIEW_LABELS`); None for every other cell.
    pub stats: Option<usize>,
    /// The Photo card's options; None for every other cell.
    pub photo: Option<PhotoLook>,
}

/// The Photo card's options as the Widgets page shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhotoLook {
    /// Index into `cells::PHOTO_EVERY_LABELS`.
    pub every: usize,
    pub badge: bool,
}

/// The Bento clock's face option as the Widgets page shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockLook {
    pub analog: bool,
}

/// One widget card's data.
#[derive(Clone, Debug, PartialEq)]
pub struct CardInfo {
    pub id: CellId,
    pub name: String,
    pub on: bool,
}

/// What a page shows, from the app's state. The app keeps the last one shown and rebuilds the
/// page only when a new one differs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageData {
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    /// Why Windows already keeps Pilox solid, when it does.
    pub system_solid: Option<&'static str>,
    pub cards: Vec<CardInfo>,
    pub selected: Option<CellId>,
    pub cell: Option<CellLook>,
    /// The grouped card's scroll, rows (clamped by the layout).
    pub detail_scroll: usize,
    /// The rows of every page but Appearance and Widgets.
    pub sections: Vec<Section>,
    /// The Remote page's card (Step 9a).
    pub remote: Option<RemoteData>,
    /// Remote's Launcher apps sub-view, while it is open (Step 9b).
    pub launcher: Option<LauncherData>,
    /// Remote's paired phones, while that list is open: the name, and when it was last here.
    pub phones: Option<Vec<(String, String)>>,
}

/// Settings › Remote › Launcher apps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LauncherData {
    /// The list's names, at most `MAX_LAUNCHER`.
    pub names: Vec<String>,
    /// Common apps found installed and not listed yet (the quick-add chips), at most
    /// `platform::launcher::COMMON.len()`.
    pub quick: Vec<String>,
    /// The Add App picker is open.
    pub picking: bool,
}

/// Where the Launcher apps sub-view puts everything. Pure layout over the chip widths (text
/// measured by the caller) and the list.
#[derive(Clone, Debug, PartialEq)]
pub struct LauncherLayout {
    pub back: Rect,
    /// The quick-add chips, then the Add App button last.
    pub chips: Vec<Rect>,
    /// The list's card (the rows' viewport, whole rows only).
    pub group: Rect,
    /// One per entry at its scrolled place; only `first..first + visible` are drawn.
    pub rows: Vec<Rect>,
    pub first: usize,
    pub visible: usize,
    pub max_scroll: usize,
}

const LAUNCH_ROW_H: f32 = 44.0;

/// The Remove button at a row's right end. Pure.
pub fn remove_rect(row: Rect) -> Rect {
    Rect {
        x: row.x + row.w - 14.0 - 84.0,
        y: row.y + (row.h - BUTTON_H) * 0.5,
        w: 84.0,
        h: BUTTON_H,
    }
}

/// The sub-view for `n` entries scrolled by `scroll` rows, with chips of `chip_w` widths (the
/// quick-add chips, then Add App). Pure.
pub fn launcher_layout(chip_w: &[f32], n: usize, scroll: usize) -> LauncherLayout {
    let back = Rect {
        x: PANE_X - 4.0,
        y: HEADLINE_Y + 2.0,
        w: 32.0,
        h: 32.0,
    };
    let chip_y = CONTENT_Y + 28.0;
    let chips = chip_rects(chip_w, PANE_X, chip_y, PANE_W);
    let chips_bottom = chips.iter().map(|r| r.y + r.h).fold(chip_y, f32::max);
    let top = chips_bottom + 20.0;
    let room = ((NOTE_Y - 8.0 - top) / LAUNCH_ROW_H).floor().max(1.0) as usize;
    let visible = n.min(room);
    let max_scroll = n - visible;
    let first = scroll.min(max_scroll);
    let group = Rect {
        x: PANE_X,
        y: top,
        w: PANE_W,
        h: LAUNCH_ROW_H * visible.max(1) as f32,
    };
    let rows = (0..n)
        .map(|i| Rect {
            x: group.x,
            y: group.y + (i as f32 - first as f32) * LAUNCH_ROW_H,
            w: group.w,
            h: LAUNCH_ROW_H,
        })
        .collect();
    LauncherLayout {
        back,
        chips,
        group,
        rows,
        first,
        visible,
        max_scroll,
    }
}

/// The phones' list: the back chevron and the shown rows' Remove buttons. Pure.
pub fn phone_hits(l: &LauncherLayout) -> Vec<(Button, Rect)> {
    let shown = l.rows.iter().enumerate().skip(l.first).take(l.visible);
    std::iter::once((Button::PhonesBack, l.back))
        .chain(shown.map(|(i, r)| (Button::PhoneRemove(i), remove_rect(*r))))
        .collect()
}

/// What each clickable part of the sub-view does: the back chevron, the chips (quick-add,
/// then Add App last; none while the list is full) and the shown rows' Remove buttons. Pure.
pub fn launcher_hits(l: &LauncherLayout, quick: usize, full: bool) -> Vec<(Button, Rect)> {
    let mut v = vec![(Button::LauncherBack, l.back)];
    if !full {
        for (i, r) in l.chips.iter().enumerate() {
            let b = if i < quick {
                Button::LauncherQuick(i)
            } else {
                Button::LauncherAdd
            };
            v.push((b, *r));
        }
    }
    for (i, r) in l.rows.iter().enumerate().skip(l.first).take(l.visible) {
        v.push((Button::LauncherRemove(i), remove_rect(*r)));
    }
    v
}

/// How a status line of the Remote card reads; the wording always says it too, the colour is
/// a dot beside it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FwTone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
}

/// Settings › Remote, from the Deck module.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteData {
    pub on: bool,
    /// "On", "Off: the network is Public", …
    pub status: String,
    /// The address a phone types ("" while off).
    pub url: String,
    pub adapter: String,
    /// Segoe Fluent glyph of the adapter's kind (Wi-Fi, Ethernet, other).
    pub adapter_glyph: &'static str,
    /// Adapters to switch between (the switcher shows from two).
    pub adapters: usize,
    pub profile: String,
    pub profile_tone: FwTone,
    pub firewall: String,
    pub firewall_tone: FwTone,
    /// "" while unknown.
    pub pin: String,
    /// How many phones are paired.
    pub phones: usize,
    pub qr: Option<crate::modules::deck::qr::Qr>,
    pub auto_off: bool,
    /// The Allow command is running.
    pub allowing: bool,
}

/// The Remote page: the status card, then the action buttons, then two rows.
const REMOTE_CARD_H: f32 = 244.0;
const REMOTE_PAD: f32 = 16.0;
/// The code's white square (the quiet zone is inside it).
pub const REMOTE_QR: f32 = 212.0;
const REMOTE_LINE_H: f32 = 28.0;
/// The Phones button, level with the PIN.
const PHONES_W: f32 = 116.0;
const REMOTE_BUTTON_H: f32 = 36.0;
const REMOTE_GAP: f32 = 12.0;
/// The Launcher apps part of the last line; Send to phone takes the rest.
const REMOTE_LAUNCHER_W: f32 = 264.0;
const PIN_STYLE: Style = Style {
    face: Face::Text,
    size: 28.0,
    semibold: true,
    tabular: true,
};

/// Where the Remote page's parts go, window DIP. Pure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RemoteLayout {
    pub card: Rect,
    pub qr: Rect,
    /// The right column's left edge and width.
    pub col_x: f32,
    pub col_w: f32,
    pub switch: Rect,
    /// Adapter, network profile, firewall: one line each.
    pub lines: [Rect; 3],
    pub adapter_button: Rect,
    /// Regenerate, Allow in firewall, Network settings.
    pub buttons: [Rect; 3],
    /// Turn off when idle and Allow screen mirroring (Step 9c) share one line, half each:
    /// the page has no room for a fourth full row above the note line.
    pub auto_off_row: Rect,
    pub mirror_row: Rect,
    pub address_row: Rect,
    /// Launcher apps · N, Edit › (Step 9b), and Send to phone (Phase 4B.2) share the last
    /// line: the page has no room for another full row.
    /// Opens the list of paired phones; beside the PIN.
    pub phones_button: Rect,
    pub launcher_row: Rect,
    pub send_row: Rect,
}

pub fn remote_layout() -> RemoteLayout {
    let card = Rect {
        x: PANE_X,
        y: CONTENT_Y,
        w: PANE_W,
        h: REMOTE_CARD_H,
    };
    let qr = Rect {
        x: card.x + REMOTE_PAD,
        y: card.y + (card.h - REMOTE_QR) * 0.5,
        w: REMOTE_QR,
        h: REMOTE_QR,
    };
    let col_x = qr.x + qr.w + 24.0;
    let col_w = card.x + card.w - REMOTE_PAD - col_x;
    let switch = Rect {
        x: card.x + card.w - REMOTE_PAD - SWITCH_W,
        y: card.y + REMOTE_PAD + 2.0,
        w: SWITCH_W,
        h: SWITCH_H,
    };
    let first = card.y + card.h - REMOTE_PAD - 3.0 * REMOTE_LINE_H;
    let line = |i: usize| Rect {
        x: col_x,
        y: first + i as f32 * REMOTE_LINE_H,
        w: col_w,
        h: REMOTE_LINE_H,
    };
    let lines = [line(0), line(1), line(2)];
    let adapter_button = Rect {
        x: col_x + col_w - 72.0,
        y: lines[0].y,
        w: 72.0,
        h: REMOTE_LINE_H - 2.0,
    };
    let phones_button = Rect {
        x: col_x + col_w - PHONES_W,
        y: card.y + REMOTE_PAD + 92.0,
        w: PHONES_W,
        h: BUTTON_H,
    };
    let by = card.y + card.h + REMOTE_GAP;
    let bw = (PANE_W - 2.0 * REMOTE_GAP) / 3.0;
    let button = |i: usize| Rect {
        x: PANE_X + i as f32 * (bw + REMOTE_GAP),
        y: by,
        w: bw,
        h: REMOTE_BUTTON_H,
    };
    let half = (PANE_W - REMOTE_GAP) * 0.5;
    let auto_off_row = Rect {
        x: PANE_X,
        y: by + REMOTE_BUTTON_H + REMOTE_GAP,
        w: half,
        h: ROW2_H,
    };
    let mirror_row = Rect {
        x: PANE_X + half + REMOTE_GAP,
        ..auto_off_row
    };
    let address_row = Rect {
        x: PANE_X,
        y: auto_off_row.y + ROW2_H + ROW2_GAP,
        w: PANE_W,
        h: ROW2_H,
    };
    // Send to phone carries two buttons, Launcher apps one: the wider part is Send's.
    let launcher_row = Rect {
        y: address_row.y + ROW2_H + ROW2_GAP,
        w: REMOTE_LAUNCHER_W,
        ..address_row
    };
    let send_row = Rect {
        x: PANE_X + REMOTE_LAUNCHER_W + REMOTE_GAP,
        w: PANE_W - REMOTE_LAUNCHER_W - REMOTE_GAP,
        ..launcher_row
    };
    RemoteLayout {
        card,
        qr,
        col_x,
        col_w,
        switch,
        lines,
        adapter_button,
        buttons: [button(0), button(1), button(2)],
        auto_off_row,
        mirror_row,
        address_row,
        phones_button,
        launcher_row,
        send_row,
    }
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn opaque(rgb: (u8, u8, u8)) -> Rgba {
    Rgba {
        r: rgb.0,
        g: rgb.1,
        b: rgb.2,
        a: 255,
    }
}

/// A dark knob on a light accent, a white one on a dark accent.
fn knob_on(accent: Rgba) -> Rgba {
    let l =
        0.2126 * f32::from(accent.r) + 0.7152 * f32::from(accent.g) + 0.0722 * f32::from(accent.b);
    if l > 150.0 {
        Rgba::hex(0x111214, 1.0)
    } else {
        Rgba::hex(0xFFFFFF, 1.0)
    }
}

/// The brushes every visual of the window shares; a theme switch rewrites their colours.
struct Brushes {
    text: CompositionColorBrush,
    text2: CompositionColorBrush,
    accent: CompositionColorBrush,
    tile: CompositionColorBrush,
    edge: CompositionColorBrush,
    divider: CompositionColorBrush,
    selected: CompositionColorBrush,
    knob_on: CompositionColorBrush,
    clear: CompositionColorBrush,
    white: CompositionColorBrush,
    /// The Remote card's status dots and the QR modules: fixed colours, readable as dots on
    /// every theme (the wording beside them carries the meaning).
    good: CompositionColorBrush,
    warn: CompositionColorBrush,
    bad: CompositionColorBrush,
    ink: CompositionColorBrush,
}

impl Brushes {
    fn new(c: &Compositor) -> Result<Self> {
        let fixed = |hex: u32| c.CreateColorBrushWithColor(color(Rgba::hex(hex, 1.0)));
        Ok(Self {
            good: fixed(0x34C759)?,
            warn: fixed(0xFF9F0A)?,
            bad: fixed(0xFF453A)?,
            ink: fixed(0x101014)?,
            text: c.CreateColorBrush()?,
            text2: c.CreateColorBrush()?,
            accent: c.CreateColorBrush()?,
            tile: c.CreateColorBrush()?,
            edge: c.CreateColorBrush()?,
            divider: c.CreateColorBrush()?,
            selected: c.CreateColorBrush()?,
            knob_on: c.CreateColorBrush()?,
            clear: c.CreateColorBrushWithColor(color(Rgba::hex(0, 0.0)))?,
            white: c.CreateColorBrushWithColor(color(Rgba::hex(0xFFFFFF, 1.0)))?,
        })
    }
}

/// A rounded rectangle (DIP rect, scaled to pixels) appended to `sv`.
fn rrect(
    c: &Compositor,
    sv: &ShapeVisual,
    r: Rect,
    radius: f32,
    s: f32,
) -> Result<(CompositionRoundedRectangleGeometry, CompositionSpriteShape)> {
    let g = c.CreateRoundedRectangleGeometry()?;
    g.SetOffset(v2(r.x * s, r.y * s))?;
    g.SetSize(v2(r.w * s, r.h * s))?;
    g.SetCornerRadius(v2(radius * s, radius * s))?;
    let shape = c.CreateSpriteShapeWithGeometry(&g)?;
    sv.Shapes()?.Append(&shape)?;
    Ok((g, shape))
}

/// A circle (pixel centre and radius) appended to `sv`.
fn circle(
    c: &Compositor,
    sv: &ShapeVisual,
    center: (f32, f32),
    radius: f32,
) -> Result<(CompositionEllipseGeometry, CompositionSpriteShape)> {
    let g = c.CreateEllipseGeometry()?;
    g.SetCenter(v2(center.0, center.1))?;
    g.SetRadius(v2(radius, radius))?;
    let shape = c.CreateSpriteShapeWithGeometry(&g)?;
    sv.Shapes()?.Append(&shape)?;
    Ok((g, shape))
}

fn shape_visual(c: &Compositor, parent: &ContainerVisual, w: f32, h: f32) -> Result<ShapeVisual> {
    let sv = c.CreateShapeVisual()?;
    sv.SetSize(v2(w, h))?;
    parent.Children()?.InsertAtTop(&sv)?;
    Ok(sv)
}

/// Builds text items into one parent with one scale.
struct Writer<'a> {
    c: &'a Compositor,
    parent: &'a ContainerVisual,
    shaper: &'a TextShaper,
    s: f32,
}

impl Writer<'_> {
    /// Layout box top-left at (x, y) DIP.
    fn at(
        &self,
        brush: &CompositionColorBrush,
        style: Style,
        text: &str,
        x: f32,
        y: f32,
    ) -> Result<TextItem> {
        let mut t = TextItem::new(self.c, self.parent, brush, style)?;
        t.set(self.shaper, text, self.s)?;
        t.place(x, y, self.s)?;
        Ok(t)
    }

    /// Left edge at `x`, vertically centred on `cy` (DIP).
    fn mid(
        &self,
        brush: &CompositionColorBrush,
        style: Style,
        text: &str,
        x: f32,
        cy: f32,
    ) -> Result<TextItem> {
        let mut t = TextItem::new(self.c, self.parent, brush, style)?;
        t.set(self.shaper, text, self.s)?;
        t.left_px(x * self.s, cy * self.s, self.s)?;
        Ok(t)
    }

    /// Centred on (cx, cy) DIP.
    fn centered(
        &self,
        brush: &CompositionColorBrush,
        style: Style,
        text: &str,
        cx: f32,
        cy: f32,
    ) -> Result<TextItem> {
        let mut t = TextItem::new(self.c, self.parent, brush, style)?;
        t.set(self.shaper, text, self.s)?;
        t.center(cx, cy, self.s)?;
        Ok(t)
    }
}

/// An on/off switch drawn into a shape visual.
struct SwitchVis {
    rect: Rect,
    track: CompositionSpriteShape,
    knob: CompositionEllipseGeometry,
    knob_shape: CompositionSpriteShape,
}

impl SwitchVis {
    fn new(
        c: &Compositor,
        sv: &ShapeVisual,
        r: Rect,
        s: f32,
        b: &Brushes,
        on: bool,
    ) -> Result<Self> {
        let (_, track) = rrect(c, sv, r, SWITCH_H * 0.5, s)?;
        track.SetStrokeThickness(s)?;
        let (knob, knob_shape) = circle(c, sv, (0.0, 0.0), 7.0 * s)?;
        let me = Self {
            rect: r,
            track,
            knob,
            knob_shape,
        };
        me.set(on, s, b)?;
        Ok(me)
    }

    fn set(&self, on: bool, s: f32, b: &Brushes) -> Result<()> {
        let r = self.rect;
        let cx = if on {
            r.x + r.w - SWITCH_H * 0.5
        } else {
            r.x + SWITCH_H * 0.5
        };
        self.knob.SetCenter(v2(cx * s, (r.y + r.h * 0.5) * s))?;
        if on {
            self.track.SetFillBrush(&b.accent)?;
            self.track.SetStrokeBrush(&b.accent)?;
            self.knob_shape.SetFillBrush(&b.knob_on)
        } else {
            self.track.SetFillBrush(&b.clear)?;
            self.track.SetStrokeBrush(&b.text2)?;
            self.knob_shape.SetFillBrush(&b.text2)
        }
    }
}

/// A selector card; its texts and switch are kept so they live as long as the page.
struct CardVis {
    id: CellId,
    frame: CompositionSpriteShape,
    _state: TextItem,
    _switch: SwitchVis,
}

/// The colour section of the Widgets page.
struct WheelVis {
    /// Black disc over the wheel; its opacity is 1 - V (brightness drags change only this).
    dark: ShapeVisual,
    /// The wheel knob and its outline ring.
    knob: [CompositionEllipseGeometry; 2],
    current: CompositionColorBrush,
    /// End stop of the brightness bar: the picked hue and saturation at full value.
    bar_end: CompositionColorGradientStop,
    bar_knob: [CompositionEllipseGeometry; 2],
    center: (f32, f32),
    radius: f32,
    bar: Rect,
    name: TextItem,
    hex: TextItem,
}

/// The plate opacity slider (and the Size slider): filled part and knob, moved while it is
/// dragged.
struct OpacityVis {
    fill: CompositionRoundedRectangleGeometry,
    knob: [CompositionEllipseGeometry; 2],
    track: Rect,
}

/// A Size-style slider and its readout, right-aligned against the track.
struct SizeVis {
    bar: OpacityVis,
    readout: TextItem,
}

/// A text field's frame and text, rewritten while it is typed in.
struct FieldVis {
    field: TextField,
    frame: CompositionSpriteShape,
    text: TextItem,
    rect: Rect,
}

struct Page {
    container: ContainerVisual,
    _texts: Vec<TextItem>,
    fields: Vec<FieldVis>,
    /// Theme chips (Appearance), in `THEMES` order.
    chips: Vec<CompositionSpriteShape>,
    switches: Vec<(Switch, SwitchVis)>,
    cards: Vec<CardVis>,
    wheel: Option<WheelVis>,
    opacity: Option<OpacityVis>,
    knobs: Vec<(Knob, SizeVis)>,
}

struct CatVis {
    cat: Category,
    highlight: CompositionSpriteShape,
    geom: CompositionRoundedRectangleGeometry,
    icon: TextItem,
    label: TextItem,
}

pub struct SettingsView {
    target: DesktopWindowTarget,
    root: ContainerVisual,
    material: SpriteVisual,
    /// The real glass while its lens runs, over the plain material.
    lens: Option<SpriteVisual>,
    /// The frame's hairline (the lens draws its own rim).
    edge: CompositionSpriteShape,
    body: CompositionColorBrush,
    veil: CompositionColorBrush,
    /// The island's outline and top wash on the window frame (Step 7e-fix).
    glass_edge: GlassEdge,
    /// Windows High Contrast: a solid rim.
    hc: bool,
    host: CompositionBackdropBrush,
    tint: CompositionColorBrush,
    noise: Option<CompositionSurfaceBrush>,
    /// Theme whose glass the material brush was built for (`None`: no material).
    material_for: Option<usize>,
    b: Brushes,
    sidebar: ContainerVisual,
    cats: Vec<CatVis>,
    search_text: TextItem,
    /// The note line at the pane's foot.
    note: TextItem,
    page: Option<Page>,
    layout: HitLayout,
    tab: Category,
    theme: usize,
    compositor: Compositor,
    s: f32,
}

impl SettingsView {
    /// `window` must outlive the view (the app drops the view first).
    pub fn new(
        c: &Compositor,
        window: &Window,
        shaper: &TextShaper,
        noise: Option<CompositionSurfaceBrush>,
        scale: f32,
        theme: usize,
        glass: bool,
    ) -> Result<Self> {
        let s = scale;
        let (wp, hp) = ((WIN_W * s).round(), (WIN_H * s).round());
        let interop: ICompositorDesktopInterop = c.cast()?;
        // SAFETY: a live window owned by the app, which drops this view before the window.
        let target = unsafe { interop.CreateDesktopWindowTarget(window.hwnd(), false)? };
        let root = c.CreateContainerVisual()?;
        root.SetSize(v2(wp, hp))?;
        target.SetRoot(&root)?;

        let material = c.CreateSpriteVisual()?;
        material.SetSize(v2(wp, hp))?;
        root.Children()?.InsertAtTop(&material)?;
        let body = c.CreateColorBrush()?;
        let body_visual = c.CreateSpriteVisual()?;
        body_visual.SetSize(v2(wp, hp))?;
        body_visual.SetBrush(&body)?;
        root.Children()?.InsertAtTop(&body_visual)?;
        let veil = c.CreateColorBrush()?;
        let veil_visual = c.CreateSpriteVisual()?;
        veil_visual.SetSize(v2(wp, hp))?;
        veil_visual.SetBrush(&veil)?;
        root.Children()?.InsertAtTop(&veil_visual)?;

        let b = Brushes::new(c)?;
        // Frame: a hairline inside the DWM-rounded edge, and the sidebar divider.
        let frame = shape_visual(c, &root, wp, hp)?;
        let (_, edge) = rrect(
            c,
            &frame,
            Rect {
                x: 0.5 / s,
                y: 0.5 / s,
                w: WIN_W - 1.0 / s,
                h: WIN_H - 1.0 / s,
            },
            8.0,
            s,
        )?;
        // The island's glass edge: the continuous outline on the hairline, the top wash filling
        // it.
        let glass_edge = GlassEdge::new(c)?;
        edge.SetStrokeBrush(&glass_edge.rim)?;
        edge.SetFillBrush(&glass_edge.wash)?;
        edge.SetStrokeThickness(1.0)?;
        let (_, divider) = rrect(
            c,
            &frame,
            Rect {
                x: SIDEBAR_W,
                y: 0.0,
                w: 1.0 / s,
                h: WIN_H,
            },
            0.0,
            s,
        )?;
        divider.SetFillBrush(&b.divider)?;

        let sidebar = c.CreateContainerVisual()?;
        sidebar.SetSize(v2(wp, hp))?;
        root.Children()?.InsertAtTop(&sidebar)?;
        let shapes = shape_visual(c, &sidebar, wp, hp)?;
        let (_, field) = rrect(c, &shapes, search_rect(), 8.0, s)?;
        field.SetFillBrush(&b.tile)?;
        field.SetStrokeBrush(&b.edge)?;
        field.SetStrokeThickness(s)?;
        let mut cats = Vec::with_capacity(CATEGORIES.len());
        let w = Writer {
            c,
            parent: &sidebar,
            shaper,
            s,
        };
        for (cat, r) in category_rects(&CATEGORIES) {
            let (geom, highlight) = rrect(c, &shapes, r, 8.0, s)?;
            highlight.SetFillBrush(&b.clear)?;
            let cy = r.y + r.h * 0.5;
            cats.push(CatVis {
                cat,
                highlight,
                geom,
                icon: w.centered(&b.text, styles::ICON, cat.icon(), r.x + 22.0, cy)?,
                label: w.mid(&b.text, styles::BODY, cat.name(), r.x + 44.0, cy)?,
            });
        }
        let sr = search_rect();
        w.centered(
            &b.text2,
            styles::SMALL_ICON,
            "\u{E721}",
            sr.x + 18.0,
            sr.y + sr.h * 0.5,
        )?;
        let search_text = w.mid(
            &b.text2,
            styles::BODY,
            "Search settings",
            sr.x + 34.0,
            sr.y + sr.h * 0.5,
        )?;
        w.mid(
            &b.text,
            styles::TITLE,
            "Pilox",
            20.0,
            SETTINGS_CAPTION_DIP * 0.5 + 2.0,
        )?;
        w.at(
            &b.text2,
            styles::SECONDARY,
            concat!("Pilox ", env!("CARGO_PKG_VERSION")),
            20.0,
            WIN_H - 34.0,
        )?;
        let cr = close_rect();
        w.centered(
            &b.text,
            CLOSE_GLYPH,
            "\u{E8BB}",
            cr.x + cr.w * 0.5,
            cr.y + cr.h * 0.5,
        )?;
        // Above the page container (inserted later, right above the sidebar).
        let mut note = TextItem::new(c, &root, &b.text2, styles::SECONDARY)?;
        note.set_max_width(PANE_W);

        let mut view = Self {
            target,
            root,
            material,
            lens: None,
            edge,
            body,
            veil,
            host: c.CreateHostBackdropBrush()?,
            tint: c.CreateColorBrush()?,
            noise,
            material_for: None,
            b,
            sidebar,
            cats,
            search_text,
            note,
            page: None,
            layout: HitLayout::empty(category_rects(&CATEGORIES)),
            tab: Category::Appearance,
            theme,
            compositor: c.clone(),
            s,
            glass_edge,
            hc: false,
        };
        view.set_theme(theme, glass)?;
        Ok(view)
    }

    /// Windows High Contrast on or off. Call `set_theme` after.
    pub fn set_high_contrast(&mut self, on: bool) {
        self.hc = on;
    }

    pub fn layout(&self) -> &HitLayout {
        &self.layout
    }

    /// Recolours every brush and swaps the material for `theme`; `glass` false forces the
    /// opaque fallback body (Windows transparency off, battery saver, remote session, or the
    /// owner's Reduce transparency). No visual is created or removed except the material
    /// brush when the glass recipe changes.
    pub fn set_theme(&mut self, theme: usize, glass: bool) -> Result<()> {
        let theme = theme.min(THEMES.len() - 1);
        self.theme = theme;
        let t = &THEMES[theme];
        let glass = glass && t.recipe.uses_backdrop();
        let want = glass.then_some(theme);
        if want != self.material_for {
            let brush = if glass {
                material_brush(
                    &self.compositor,
                    t.recipe,
                    t.blur.max(WINDOW_BLUR),
                    t.saturation,
                    &self.host,
                    &self.tint,
                    self.noise.as_ref(),
                )?
            } else {
                None
            };
            match &brush {
                Some(b) => self.material.SetBrush(b)?,
                None => self.material.SetBrush(None::<&CompositionBrush>)?,
            }
            self.material_for = want;
        }
        self.tint.SetColor(color(t.tint))?;
        let body = if t.recipe.uses_backdrop() && !glass {
            t.fallback.with_alpha(1.0)
        } else {
            t.body
        };
        self.body.SetColor(color(body))?;
        let veil = if glass && t.recipe == Recipe::LiquidGlass && self.lens.is_none() {
            t.fallback.with_alpha(GLASS_VEIL)
        } else {
            Rgba::hex(0, 0.0)
        };
        self.veil.SetColor(color(veil))?;
        self.glass_edge.paint(t, self.hc)?;
        let b = &self.b;
        b.text.SetColor(color(t.text))?;
        b.text2.SetColor(color(t.text_secondary))?;
        b.accent.SetColor(color(t.accent))?;
        b.tile.SetColor(color(t.tile))?;
        b.edge.SetColor(color(t.tile_edge))?;
        b.divider.SetColor(color(t.text.with_alpha(0.12)))?;
        b.selected.SetColor(color(t.text.with_alpha(0.16)))?;
        b.knob_on.SetColor(color(knob_on(t.accent)))?;
        self.paint_chips()?;
        self.paint_cats()
    }

    /// The window's size, physical pixels.
    pub fn size_px(&self) -> (f32, f32) {
        ((WIN_W * self.s).round(), (WIN_H * self.s).round())
    }

    /// Shows a lens's swap chain over the plain material, which hides under it with the veil
    /// and the hairline: the lens tints and draws its own rim.
    pub fn set_lens(&mut self, chain: &IDXGISwapChain1, fade: bool) -> Result<()> {
        self.clear_lens()?;
        let brush = chain_brush(&self.compositor, chain)?;
        let v = self.compositor.CreateSpriteVisual()?;
        v.SetBrush(&brush)?;
        let (w, h) = self.size_px();
        v.SetSize(v2(w, h))?;
        self.root.Children()?.InsertAbove(&v, &self.material)?;
        if fade {
            let a = self.compositor.CreateScalarKeyFrameAnimation()?;
            a.InsertKeyFrame(0.0, 0.0)?;
            a.InsertKeyFrame(1.0, 1.0)?;
            a.SetDuration(windows::Foundation::TimeSpan {
                Duration: LENS_FADE_MS * 10_000,
            })?;
            v.StartAnimation(h!("Opacity"), &a)?;
        }
        self.lens = Some(v);
        // Covered, but DWM would go on blurring it: a fifth of an integrated graphics chip.
        let hide = self.compositor.CreateBooleanKeyFrameAnimation()?;
        hide.InsertKeyFrame(0.0, true)?;
        hide.InsertKeyFrame(1.0, false)?;
        hide.SetDuration(windows::Foundation::TimeSpan {
            Duration: if fade { LENS_FADE_MS * 10_000 } else { 10_000 },
        })?;
        self.material.StartAnimation(h!("IsVisible"), &hide)?;
        self.edge.SetStrokeBrush(None)?;
        self.edge.SetFillBrush(None)?;
        self.set_theme(self.theme, true)
    }

    /// The plain material again.
    pub fn clear_lens(&mut self) -> Result<()> {
        let Some(v) = self.lens.take() else {
            return Ok(());
        };
        self.material.StopAnimation(h!("IsVisible"))?;
        self.material.SetIsVisible(true)?;
        self.root.Children()?.Remove(&v)?;
        v.SetBrush(None::<&CompositionBrush>)?;
        self.edge.SetStrokeBrush(&self.glass_edge.rim)?;
        self.edge.SetFillBrush(&self.glass_edge.wash)?;
        self.set_theme(self.theme, self.material_for.is_some())
    }

    fn paint_chips(&self) -> Result<()> {
        let Some(page) = &self.page else {
            return Ok(());
        };
        for (i, chip) in page.chips.iter().enumerate() {
            if i == self.theme {
                chip.SetFillBrush(&self.b.selected)?;
                chip.SetStrokeBrush(&self.b.accent)?;
                chip.SetStrokeThickness(1.5 * self.s)?;
            } else {
                chip.SetFillBrush(&self.b.tile)?;
                chip.SetStrokeBrush(&self.b.edge)?;
                chip.SetStrokeThickness(self.s)?;
            }
        }
        Ok(())
    }

    fn paint_cats(&self) -> Result<()> {
        for cv in &self.cats {
            let brush = if cv.cat == self.tab {
                &self.b.selected
            } else {
                &self.b.clear
            };
            cv.highlight.SetFillBrush(brush)?;
        }
        Ok(())
    }

    /// The search text changed: shows it (or the placeholder) and lays out only the matching
    /// categories.
    pub fn set_query(&mut self, shaper: &TextShaper, query: &str) -> Result<()> {
        let s = self.s;
        if query.is_empty() {
            self.search_text.set(shaper, "Search settings", s)?;
            self.search_text.set_brush(&self.b.text2)?;
        } else {
            self.search_text.set(shaper, query, s)?;
            self.search_text.set_brush(&self.b.text)?;
        }
        let sr = search_rect();
        self.search_text.set_max_width(sr.w - 44.0);
        self.search_text.rescale(s)?;
        self.search_text
            .left_px((sr.x + 34.0) * s, (sr.y + sr.h * 0.5) * s, s)?;
        let rects = category_rects(&visible_categories(query));
        for cv in &self.cats {
            match rects.iter().find(|(c, _)| *c == cv.cat) {
                Some((_, r)) => {
                    let cy = r.y + r.h * 0.5;
                    cv.geom.SetOffset(v2(r.x * s, r.y * s))?;
                    cv.geom.SetSize(v2(r.w * s, r.h * s))?;
                    cv.icon.center(r.x + 22.0, cy, s)?;
                    cv.label.left_px((r.x + 44.0) * s, cy * s, s)?;
                    cv.icon.visual().SetOpacity(1.0)?;
                    cv.label.visual().SetOpacity(1.0)?;
                }
                None => {
                    cv.geom.SetSize(v2(0.0, 0.0))?;
                    cv.icon.visual().SetOpacity(0.0)?;
                    cv.label.visual().SetOpacity(0.0)?;
                }
            }
        }
        self.layout.cats = rects;
        Ok(())
    }

    /// Replaces the page with `tab`'s.
    pub fn show_page(&mut self, shaper: &TextShaper, tab: Category, d: &PageData) -> Result<()> {
        if let Some(old) = self.page.take() {
            self.root.Children()?.Remove(&old.container)?;
        }
        self.tab = tab;
        self.paint_cats()?;
        let c = self.compositor.clone();
        let s = self.s;
        let (wp, hp) = ((WIN_W * s).round(), (WIN_H * s).round());
        let container = c.CreateContainerVisual()?;
        container.SetSize(v2(wp, hp))?;
        let above: Visual = self.sidebar.cast()?;
        self.root.Children()?.InsertAbove(&container, &above)?;
        let shapes = shape_visual(&c, &container, wp, hp)?;
        let mut page = Page {
            container: container.clone(),
            _texts: Vec::new(),
            fields: Vec::new(),
            chips: Vec::new(),
            switches: Vec::new(),
            cards: Vec::new(),
            wheel: None,
            opacity: None,
            knobs: Vec::new(),
        };
        let mut layout = HitLayout::empty(std::mem::take(&mut self.layout.cats));
        let b = &self.b;
        let w = Writer {
            c: &c,
            parent: &container,
            shaper,
            s,
        };
        let remote = tab == Category::Remote;
        let sub = d.launcher.as_ref().filter(|_| remote);
        let phones = d.phones.as_ref().filter(|_| remote);
        if sub.is_some() || phones.is_some() {
            // A sub-view: the back chevron beside the headline.
            let name = if sub.is_some() {
                "Pinned apps"
            } else {
                "Phones"
            };
            page._texts
                .push(w.at(&b.text, HEADLINE, name, PANE_X + 40.0, HEADLINE_Y)?);
        } else {
            page._texts
                .push(w.at(&b.text, HEADLINE, tab.name(), PANE_X, HEADLINE_Y)?);
        }
        match tab {
            Category::Remote if sub.is_some() => {
                let ld = sub.cloned().unwrap_or_default();
                self.build_launcher(&w, &shapes, &mut page, &mut layout, &ld, d.detail_scroll)?
            }
            Category::Remote if phones.is_some() => {
                let p = phones.cloned().unwrap_or_default();
                self.build_phones(&w, &shapes, &mut page, &mut layout, &p, d.detail_scroll)?
            }
            Category::Appearance => {
                self.build_appearance(&w, &shapes, &mut page, &mut layout, d)?
            }
            Category::Widgets => self.build_widgets(&w, &shapes, &mut page, &mut layout, d)?,
            Category::Remote => {
                let r = d.remote.clone().unwrap_or_default();
                self.build_remote(&w, &shapes, &mut page, &mut layout, &r, &d.sections)?
            }
            _ => self.build_rows(&w, &shapes, &mut page, &mut layout, &d.sections)?,
        }
        self.page = Some(page);
        self.layout = layout;
        self.paint_chips()
    }

    fn section(&self, w: &Writer, page: &mut Page, title: &str, note: &str, y: f32) -> Result<f32> {
        page._texts
            .push(w.at(&self.b.text, styles::MEDIA_TITLE, title, PANE_X, y)?);
        page._texts
            .push(w.at(&self.b.text2, styles::SECONDARY, note, PANE_X, y + 22.0)?);
        Ok(y + 46.0)
    }

    /// A row card: title, one-line description, a switch on the right.
    #[allow(clippy::too_many_arguments)]
    fn switch_row(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        which: Switch,
        title: &str,
        note: &str,
        on: bool,
        y: f32,
    ) -> Result<f32> {
        let c = w.c;
        let s = self.s;
        let r = Rect {
            x: PANE_X,
            y,
            w: PANE_W,
            h: ROW_H,
        };
        let (_, card) = rrect(c, shapes, r, 10.0, s)?;
        card.SetFillBrush(&self.b.tile)?;
        card.SetStrokeBrush(&self.b.edge)?;
        card.SetStrokeThickness(s)?;
        page._texts
            .push(w.at(&self.b.text, ROW_TITLE, title, r.x + 16.0, r.y + 12.0)?);
        let mut desc = TextItem::new(c, w.parent, &self.b.text2, styles::SECONDARY)?;
        desc.set_max_width(PANE_W - 32.0 - SWITCH_W - 16.0);
        desc.set(w.shaper, note, s)?;
        desc.place(r.x + 16.0, r.y + 36.0, s)?;
        page._texts.push(desc);
        let sr = switch_rect(r);
        page.switches
            .push((which, SwitchVis::new(c, shapes, sr, s, &self.b, on)?));
        layout.switches.push((which, sr));
        Ok(y + ROW_H + ROW_GAP)
    }

    fn build_rows(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        sections: &[Section],
    ) -> Result<()> {
        let counts: Vec<usize> = sections.iter().map(|s| s.rows.len()).collect();
        for (sec, (header, rects)) in sections.iter().zip(section_rows(&counts)) {
            self.section(w, page, sec.title, sec.note, header)?;
            for (row, r) in sec.rows.iter().zip(rects) {
                self.row(w, shapes, page, layout, row, r)?;
            }
        }
        Ok(())
    }

    /// One generic row card: title, one-line note, and its control at the right end.
    fn row(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        row: &Row,
        r: Rect,
    ) -> Result<()> {
        let c = w.c;
        let s = self.s;
        let b = &self.b;
        let (_, card) = rrect(c, shapes, r, 10.0, s)?;
        card.SetFillBrush(&b.tile)?;
        card.SetStrokeBrush(&b.edge)?;
        card.SetStrokeThickness(s)?;
        let cy = r.y + r.h * 0.5;
        let control_w = match &row.control {
            Control::Switch(which, on) => {
                let sr = switch_rect(r);
                page.switches
                    .push((*which, SwitchVis::new(c, shapes, sr, s, b, *on)?));
                layout.switches.push((*which, sr));
                SWITCH_W
            }
            Control::Button(which, label) => {
                let tw = w.shaper.measure(label, styles::BODY)?;
                let br = button_rect(r, tw + 28.0);
                let (_, pill) = rrect(c, shapes, br, BUTTON_H * 0.5, s)?;
                pill.SetFillBrush(&b.selected)?;
                pill.SetStrokeBrush(&b.edge)?;
                pill.SetStrokeThickness(s)?;
                page._texts.push(w.centered(
                    &b.text,
                    styles::BODY,
                    label,
                    br.x + br.w * 0.5,
                    cy,
                )?);
                layout.buttons.push((*which, br));
                br.w
            }
            Control::Field(field, value) => {
                let fr = field_rect(r);
                let (_, frame) = rrect(c, shapes, fr, 8.0, s)?;
                // As the search box: it can be seen where to click.
                frame.SetFillBrush(&b.tile)?;
                let mut text = TextItem::new(c, w.parent, &b.text2, styles::BODY)?;
                text.set_max_width(fr.w - 20.0);
                let fv = FieldVis {
                    field: *field,
                    frame,
                    text,
                    rect: fr,
                };
                page.fields.push(fv);
                layout.fields.push((*field, fr));
                if let Some(fv) = page.fields.last_mut() {
                    paint_field(fv, w.shaper, s, b, value, false)?;
                }
                fr.w
            }
            Control::Segmented(kind, chosen) => {
                let labels = kind.labels();
                let rects = segment_rects(r, kind.width(), labels.len());
                self.segmented(w, shapes, page, layout, rects, labels, *chosen, kind.seg())?;
                kind.width()
            }
            Control::SwitchStepper(which, on, stepper, value) => {
                let sr = switch_rect(r);
                page.switches
                    .push((*which, SwitchVis::new(c, shapes, sr, s, b, *on)?));
                layout.switches.push((*which, sr));
                let (minus, cx, plus) = switch_stepper_rects(r);
                let (down, up) = stepper.buttons();
                for (br, label, which) in [(minus, "−", down), (plus, "+", up)] {
                    let (_, pill) = rrect(c, shapes, br, BUTTON_H * 0.5, s)?;
                    pill.SetFillBrush(&b.selected)?;
                    pill.SetStrokeBrush(&b.edge)?;
                    pill.SetStrokeThickness(s)?;
                    page._texts.push(w.centered(
                        &b.text,
                        styles::BODY,
                        label,
                        br.x + br.w * 0.5,
                        cy,
                    )?);
                    layout.buttons.push((which, br));
                }
                page._texts
                    .push(w.centered(&b.text, styles::BODY, value, cx, cy)?);
                SWITCH_W + STEPPER_GAP + STEPPER_W
            }
            Control::Buttons(first, first_label, second, second_label) => {
                let w2 = w.shaper.measure(second_label, styles::BODY)? + 28.0;
                let w1 = w.shaper.measure(first_label, styles::BODY)? + 28.0;
                let br2 = button_rect(r, w2);
                let br1 = Rect {
                    x: br2.x - BUTTONS_GAP - w1,
                    w: w1,
                    ..br2
                };
                for (br, label, which) in [(br1, first_label, first), (br2, second_label, second)] {
                    let (_, pill) = rrect(c, shapes, br, BUTTON_H * 0.5, s)?;
                    pill.SetFillBrush(&b.selected)?;
                    pill.SetStrokeBrush(&b.edge)?;
                    pill.SetStrokeThickness(s)?;
                    page._texts.push(w.centered(
                        &b.text,
                        styles::BODY,
                        label,
                        br.x + br.w * 0.5,
                        cy,
                    )?);
                    layout.buttons.push((*which, br));
                }
                w1 + BUTTONS_GAP + w2
            }
            Control::Value(v) => {
                let mut t = TextItem::new(c, w.parent, &b.text2, styles::BODY)?;
                t.set_max_width(VALUE_MAX_W);
                t.set(w.shaper, v, s)?;
                t.left_px((r.x + r.w - 16.0 - t.width()) * s, cy * s, s)?;
                let tw = t.width();
                page._texts.push(t);
                tw
            }
        };
        let text_w = r.w - 32.0 - control_w - 16.0;
        let mut title = TextItem::new(c, w.parent, &b.text, ROW_TITLE)?;
        title.set_max_width(text_w);
        title.set(w.shaper, &row.title, s)?;
        title.place(r.x + 16.0, r.y + 6.0, s)?;
        page._texts.push(title);
        let mut note = TextItem::new(c, w.parent, &b.text2, styles::SECONDARY)?;
        note.set_max_width(text_w);
        note.set(w.shaper, &row.note, s)?;
        note.place(r.x + 16.0, r.y + 27.0, s)?;
        page._texts.push(note);
        Ok(())
    }

    /// Settings › Remote: the status card (the code on white, on/off, the address, the PIN,
    /// adapter, network profile and firewall lines), the three actions, then `sections`' rows
    /// (Turn off when idle, the fixed address).
    #[allow(clippy::too_many_arguments)]
    fn build_remote(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        d: &RemoteData,
        sections: &[Section],
    ) -> Result<()> {
        let c = w.c;
        let s = self.s;
        let b = &self.b;
        let l = remote_layout();
        let (_, card) = rrect(c, shapes, l.card, 14.0, s)?;
        card.SetFillBrush(&b.tile)?;
        card.SetStrokeBrush(&b.edge)?;
        card.SetStrokeThickness(s)?;

        // The code: a white square on whole pixels, modules of whole pixels (`qr_rects`),
        // nearest-pixel edges, the four-module quiet zone inside the square.
        let side = (REMOTE_QR * s).round();
        let (px, py) = ((l.qr.x * s).round(), (l.qr.y * s).round());
        let panel = Rect {
            x: px / s,
            y: py / s,
            w: side / s,
            h: side / s,
        };
        let (_, square) = rrect(c, shapes, panel, 12.0, s)?;
        match &d.qr {
            Some(q) => {
                square.SetFillBrush(&b.white)?;
                let code = c.CreateShapeVisual()?;
                code.SetSize(v2(side, side))?;
                code.SetOffset(windows_numerics::Vector3 {
                    X: px,
                    Y: py,
                    Z: 0.0,
                })?;
                let geom = c.CreatePathGeometry()?;
                geom.SetPath(&w.shaper.rects(&super::deck_view::qr_rects(q, side))?)?;
                let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
                shape.SetFillBrush(&b.ink)?;
                code.Shapes()?.Append(&shape)?;
                w.parent.Children()?.InsertAtTop(&code)?;
            }
            None => {
                square.SetFillBrush(&b.selected)?;
                let (cx, cy) = (l.qr.x + l.qr.w * 0.5, l.qr.y + l.qr.h * 0.5);
                page._texts
                    .push(w.centered(&b.text2, styles::ICON, "\u{E8EA}", cx, cy - 14.0)?);
                let hint = if d.on {
                    "Starting\u{2026}"
                } else {
                    "Turn on to show the code"
                };
                page._texts
                    .push(w.centered(&b.text2, styles::SECONDARY, hint, cx, cy + 14.0)?);
            }
        }

        // The right column: title and switch, status, address, PIN.
        let x = l.col_x;
        page._texts.push(w.at(
            &b.text,
            styles::MEDIA_TITLE,
            "Remote",
            x,
            l.card.y + REMOTE_PAD,
        )?);
        page.switches.push((
            Switch::Remote,
            SwitchVis::new(c, shapes, l.switch, s, b, d.on)?,
        ));
        layout.switches.push((Switch::Remote, l.switch));
        let mut status = TextItem::new(c, w.parent, &b.text2, styles::SECONDARY)?;
        status.set_max_width(l.col_w - SWITCH_W - 12.0);
        status.set(w.shaper, &d.status, s)?;
        status.place(x, l.card.y + REMOTE_PAD + 22.0, s)?;
        page._texts.push(status);
        let mut url = TextItem::new(c, w.parent, &b.text, styles::BODY)?;
        url.set_max_width(l.col_w);
        let url_text = if d.url.is_empty() {
            "No address while off"
        } else {
            &d.url
        };
        url.set(w.shaper, url_text, s)?;
        url.place(x, l.card.y + REMOTE_PAD + 46.0, s)?;
        page._texts.push(url);
        page._texts.push(w.at(
            &b.text2,
            CAPTION,
            "PAIRING PIN",
            x,
            l.card.y + REMOTE_PAD + 74.0,
        )?);
        let pin = if d.pin.len() == 6 {
            format!("{} {}", &d.pin[..3], &d.pin[3..])
        } else {
            "\u{2014}".to_owned()
        };
        page._texts
            .push(w.at(&b.text, PIN_STYLE, &pin, x, l.card.y + REMOTE_PAD + 88.0)?);
        let br = l.phones_button;
        let (_, pill) = rrect(c, shapes, br, br.h * 0.5, s)?;
        pill.SetFillBrush(&b.selected)?;
        pill.SetStrokeBrush(&b.edge)?;
        pill.SetStrokeThickness(s)?;
        page._texts.push(w.centered(
            &b.text,
            styles::BODY,
            &format!("Phones \u{00B7} {} \u{203A}", d.phones),
            br.x + br.w * 0.5,
            br.y + br.h * 0.5,
        )?);
        layout.buttons.push((Button::PhonesOpen, br));

        // Adapter, network profile, firewall: a dot, then the wording.
        let switcher = d.adapters > 1;
        let rows = [
            (&d.adapter, FwTone::Neutral, d.adapter_glyph),
            (&d.profile, d.profile_tone, ""),
            (&d.firewall, d.firewall_tone, ""),
        ];
        for (i, (text, tone, glyph)) in rows.iter().enumerate() {
            let r = l.lines[i];
            let cy = r.y + r.h * 0.5;
            if glyph.is_empty() {
                let brush = match tone {
                    FwTone::Good => &b.good,
                    FwTone::Warn => &b.warn,
                    FwTone::Bad => &b.bad,
                    FwTone::Neutral => &b.text2,
                };
                let (_, dot) = circle(c, shapes, ((r.x + 5.0) * s, cy * s), 4.0 * s)?;
                dot.SetFillBrush(brush)?;
            } else {
                page._texts
                    .push(w.centered(&b.text2, styles::SMALL_ICON, glyph, r.x + 5.0, cy)?);
            }
            let mut t = TextItem::new(c, w.parent, &b.text, styles::BODY)?;
            let room = if i == 0 && switcher {
                l.adapter_button.x - r.x - 18.0 - 8.0
            } else {
                r.w - 18.0
            };
            t.set_max_width(room);
            t.set(w.shaper, text, s)?;
            t.left_px((r.x + 18.0) * s, cy * s, s)?;
            page._texts.push(t);
        }
        if switcher {
            let br = l.adapter_button;
            let (_, pill) = rrect(c, shapes, br, br.h * 0.5, s)?;
            pill.SetFillBrush(&b.selected)?;
            pill.SetStrokeBrush(&b.edge)?;
            pill.SetStrokeThickness(s)?;
            page._texts.push(w.centered(
                &b.text,
                styles::SECONDARY,
                "Switch",
                br.x + br.w * 0.5,
                br.y + br.h * 0.5,
            )?);
            layout.buttons.push((Button::RemoteAdapter, br));
        }

        // The actions; Allow is the prominent one while the firewall is in the way.
        let urge = matches!(d.firewall_tone, FwTone::Bad | FwTone::Warn) && !d.allowing;
        let allow = if d.allowing {
            "Waiting\u{2026}"
        } else {
            "Allow in firewall"
        };
        let actions = [
            (Button::RemoteNewCode, "\u{E72C}", "New code", false),
            (Button::RemoteFirewall, "\u{EA18}", allow, urge),
            (Button::RemoteNetwork, "\u{E713}", "Network settings", false),
        ];
        for (i, (which, glyph, label, prominent)) in actions.iter().enumerate() {
            let br = l.buttons[i];
            let (_, pill) = rrect(c, shapes, br, br.h * 0.5, s)?;
            let ink = if *prominent {
                pill.SetFillBrush(&b.accent)?;
                &b.knob_on
            } else {
                pill.SetFillBrush(&b.selected)?;
                pill.SetStrokeBrush(&b.edge)?;
                pill.SetStrokeThickness(s)?;
                &b.text
            };
            let gw = w.shaper.measure(glyph, styles::SMALL_ICON)?;
            let tw = w.shaper.measure(label, styles::BODY)?;
            let x0 = br.x + (br.w - gw - 8.0 - tw) * 0.5;
            let cy = br.y + br.h * 0.5;
            page._texts
                .push(w.centered(ink, styles::SMALL_ICON, glyph, x0 + gw * 0.5, cy)?);
            page._texts
                .push(w.mid(ink, styles::BODY, label, x0 + gw + 8.0, cy)?);
            layout.buttons.push((*which, br));
        }

        // Turn off when idle and Allow screen mirroring, the fixed address, Launcher apps and
        // Send to phone.
        let rows = sections.iter().flat_map(|sec| sec.rows.iter());
        let rects = [
            l.auto_off_row,
            l.mirror_row,
            l.address_row,
            l.launcher_row,
            l.send_row,
        ];
        for (row, r) in rows.zip(rects) {
            self.row(w, shapes, page, layout, row, r)?;
        }
        Ok(())
    }

    /// A sub-view's back button and its line of what it is.
    fn build_sub_head(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        back: Rect,
        intro: &str,
    ) -> Result<()> {
        let b = &self.b;
        // A round chevron button; the glyph sits a hair left of the box centre, where a left
        // chevron's visual mass is.
        let (_, pill) = rrect(w.c, shapes, back, back.w * 0.5, self.s)?;
        pill.SetFillBrush(&b.selected)?;
        pill.SetStrokeBrush(&b.edge)?;
        pill.SetStrokeThickness(self.s)?;
        page._texts.push(w.centered(
            &b.text,
            styles::SMALL_ICON,
            "\u{E76B}",
            back.x + back.w * 0.5 - 0.5,
            back.y + back.h * 0.5,
        )?);
        page._texts
            .push(w.at(&b.text2, styles::SECONDARY, intro, PANE_X, CONTENT_Y)?);
        Ok(())
    }

    /// A sub-view's scrolled list: a name, what there is to say about it, and Remove, per
    /// entry; `none` while there is none.
    fn build_removable(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        l: &LauncherLayout,
        (rows, none): (&[(String, String)], &str),
    ) -> Result<()> {
        let c = w.c;
        let s = self.s;
        let b = &self.b;
        let (_, group) = rrect(c, shapes, l.group, 12.0, s)?;
        group.SetFillBrush(&b.tile)?;
        group.SetStrokeBrush(&b.edge)?;
        group.SetStrokeThickness(s)?;
        if rows.is_empty() {
            page._texts.push(w.centered(
                &b.text2,
                styles::SECONDARY,
                none,
                l.group.x + l.group.w * 0.5,
                l.group.y + l.group.h * 0.5,
            )?);
        }
        for i in l.first..l.first + l.visible {
            let r = l.rows[i];
            let cy = r.y + r.h * 0.5;
            if i > l.first {
                let hair = Rect {
                    x: r.x + 16.0,
                    y: r.y,
                    w: r.w - 32.0,
                    h: 1.0,
                };
                let (_, line) = rrect(c, shapes, hair, 0.0, s)?;
                line.SetFillBrush(&b.divider)?;
            }
            let br = remove_rect(r);
            let mut name = TextItem::new(c, w.parent, &b.text, styles::BODY)?;
            name.set_max_width(br.x - r.x - 32.0);
            name.set(w.shaper, &rows[i].0, s)?;
            name.left_px((r.x + 16.0) * s, cy * s, s)?;
            let end = r.x + 16.0 + name.width();
            page._texts.push(name);
            if !rows[i].1.is_empty() {
                let note = w.mid(&b.text2, styles::SECONDARY, &rows[i].1, end + 12.0, cy)?;
                page._texts.push(note);
            }
            let (_, pill) = rrect(c, shapes, br, BUTTON_H * 0.5, s)?;
            pill.SetFillBrush(&b.selected)?;
            pill.SetStrokeBrush(&b.edge)?;
            pill.SetStrokeThickness(s)?;
            page._texts.push(w.centered(
                &b.text,
                styles::SECONDARY,
                "Remove",
                br.x + br.w * 0.5,
                br.y + br.h * 0.5,
            )?);
        }
        if let Some(t) = thumb(l.group, rows.len(), l.first, l.visible) {
            let (_, bar) = rrect(c, shapes, t, 1.5, s)?;
            bar.SetFillBrush(&b.text2)?;
        }
        layout.detail = Some(l.group);
        layout.detail_max = l.max_scroll;
        Ok(())
    }

    /// Settings › Remote › Phones: every paired phone and its Remove button.
    fn build_phones(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        phones: &[(String, String)],
        scroll: usize,
    ) -> Result<()> {
        let l = launcher_layout(&[], phones.len(), scroll);
        let intro = if phones.len() >= crate::store::deck_key::MAX_PHONES {
            "The list is full: remove a phone to pair another"
        } else {
            "Each phone has its own key. A phone you remove has to pair again."
        };
        self.build_sub_head(w, shapes, page, l.back, intro)?;
        layout.buttons.extend(phone_hits(&l));
        let list = (phones, "No phones yet: scan the code to pair one");
        self.build_removable(w, shapes, page, layout, &l, list)
    }

    /// Settings › Remote › Launcher apps: the back chevron, a line of what it is, the
    /// quick-add chips and Add App, then the list (scrolled like the Widgets rows) with a
    /// Remove button per entry.
    fn build_launcher(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        d: &LauncherData,
        scroll: usize,
    ) -> Result<()> {
        let c = w.c;
        let s = self.s;
        let b = &self.b;
        let add = if d.picking {
            "Choosing\u{2026}"
        } else {
            "Add app\u{2026}"
        };
        let plus_w = w.shaper.measure("\u{E710}", styles::SMALL_ICON)?;
        let mut widths = Vec::with_capacity(d.quick.len() + 1);
        for q in &d.quick {
            widths.push(w.shaper.measure(q, styles::BODY)? + plus_w + 36.0);
        }
        widths.push(w.shaper.measure(add, styles::BODY)? + plus_w + 36.0);
        let l = launcher_layout(&widths, d.names.len(), scroll);
        let full = d.names.len() >= crate::store::settings::MAX_LAUNCHER;

        let intro = format!(
            "Apps your phone can open \u{00B7} {} of {}{}",
            d.names.len(),
            crate::store::settings::MAX_LAUNCHER,
            if full { " (full)" } else { "" }
        );
        self.build_sub_head(w, shapes, page, l.back, &intro)?;

        let last = l.chips.len().saturating_sub(1);
        for (i, r) in l.chips.iter().enumerate() {
            let (_, chip) = rrect(c, shapes, *r, CHIP_H * 0.5, s)?;
            let cy = r.y + r.h * 0.5;
            let (label, ink) = if i == last {
                // Add App: the page's one prominent action.
                chip.SetFillBrush(&b.accent)?;
                (add, &b.knob_on)
            } else {
                chip.SetFillBrush(&b.selected)?;
                chip.SetStrokeBrush(&b.edge)?;
                chip.SetStrokeThickness(s)?;
                (d.quick[i].as_str(), &b.text)
            };
            let tw = w.shaper.measure(label, styles::BODY)?;
            let x0 = r.x + (r.w - plus_w - 8.0 - tw) * 0.5;
            page._texts.push(w.centered(
                ink,
                styles::SMALL_ICON,
                "\u{E710}",
                x0 + plus_w * 0.5,
                cy,
            )?);
            page._texts
                .push(w.mid(ink, styles::BODY, label, x0 + plus_w + 8.0, cy)?);
        }
        layout
            .buttons
            .extend(launcher_hits(&l, d.quick.len(), full));

        let rows: Vec<_> = d.names.iter().map(|n| (n.clone(), String::new())).collect();
        let list = (&rows[..], "No apps yet: add one above");
        self.build_removable(w, shapes, page, layout, &l, list)
    }

    /// A text field's content: `text` (the saved value, or what is typed with its caret while
    /// `focused`), the placeholder when it is empty and not focused, and the focus frame.
    pub fn set_field(
        &mut self,
        shaper: &TextShaper,
        field: TextField,
        text: &str,
        focused: bool,
    ) -> Result<()> {
        let s = self.s;
        let Some(page) = self.page.as_mut() else {
            return Ok(());
        };
        for fv in page.fields.iter_mut().filter(|f| f.field == field) {
            paint_field(fv, shaper, s, &self.b, text, focused)?;
        }
        Ok(())
    }

    /// The note line at the pane's foot ("" hides it).
    pub fn set_note(&mut self, shaper: &TextShaper, text: &str) -> Result<()> {
        let s = self.s;
        self.note.set(shaper, text, s)?;
        self.note.place(PANE_X, NOTE_Y, s)
    }

    fn build_appearance(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        d: &PageData,
    ) -> Result<()> {
        let c = w.c;
        let s = self.s;
        let mut y = self.section(
            w,
            page,
            "Theme",
            "One look for the island, its panels and this window.",
            CONTENT_Y,
        )?;
        let widths: Vec<f32> = THEMES
            .iter()
            .map(|t| {
                w.shaper
                    .measure(t.name, styles::BODY)
                    .map(|tw| 16.0 + 10.0 + 8.0 + tw + 16.0)
            })
            .collect::<Result<_>>()?;
        let rects = chip_rects(&widths, PANE_X, y, PANE_W);
        for (t, r) in THEMES.iter().zip(&rects) {
            let (_, chip) = rrect(c, shapes, *r, CHIP_H * 0.5, s)?;
            let swatch = if t.recipe.uses_backdrop() {
                t.tint.with_alpha(1.0)
            } else {
                t.body.with_alpha(1.0)
            };
            let cy = r.y + r.h * 0.5;
            let (_, dot) = circle(c, shapes, ((r.x + 21.0) * s, cy * s), 5.0 * s)?;
            dot.SetFillBrush(&c.CreateColorBrushWithColor(color(swatch))?)?;
            dot.SetStrokeBrush(&self.b.edge)?;
            dot.SetStrokeThickness(s)?;
            page._texts
                .push(w.mid(&self.b.text, styles::BODY, t.name, r.x + 34.0, cy)?);
            page.chips.push(chip);
        }
        layout.chips = rects.clone();
        y = rects.last().map_or(y, |r| r.y + r.h) + 28.0;
        y = self.section(
            w,
            page,
            "Comfort",
            "Windows has these switches too: either one turns the effect off.",
            y,
        )?;
        let note = d
            .system_solid
            .unwrap_or("A solid body instead of glass, in the island and here.");
        y = self.switch_row(
            w,
            shapes,
            page,
            layout,
            Switch::ReduceTransparency,
            "Reduce transparency",
            note,
            d.reduce_transparency,
            y,
        )?;
        self.switch_row(
            w,
            shapes,
            page,
            layout,
            Switch::ReduceMotion,
            "Reduce motion",
            "No springs, fades or petals: the island moves straight to its new shape.",
            d.reduce_motion,
            y,
        )?;
        Ok(())
    }

    fn build_widgets(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        d: &PageData,
    ) -> Result<()> {
        let c = w.c;
        let s = self.s;
        let y = self.section(
            w,
            page,
            "Desktop widgets",
            "Switch widgets on, and pick one to style it below.",
            CONTENT_Y,
        )?;
        let cards = &d.cards[..d.cards.len().min(MAX_CARDS)];
        let rects = card_rects(cards.len(), PANE_X, y);
        for (info, (r, sr)) in cards.iter().zip(&rects) {
            let (_, frame) = rrect(c, shapes, *r, 10.0, s)?;
            frame.SetFillBrush(&self.b.tile)?;
            let mut name = TextItem::new(c, w.parent, &self.b.text, styles::TITLE)?;
            name.set_max_width(r.w - CARD_PAD - 4.0);
            name.set(w.shaper, &info.name, s)?;
            name.place(r.x + CARD_PAD, r.y + 5.0, s)?;
            page._texts.push(name);
            let state = w.at(
                &self.b.text2,
                styles::SECONDARY,
                if info.on { "On" } else { "Off" },
                r.x + CARD_PAD,
                r.y + 29.0,
            )?;
            let switch = SwitchVis::new(c, shapes, *sr, s, &self.b, info.on)?;
            page.cards.push(CardVis {
                id: info.id,
                frame,
                _state: state,
                _switch: switch,
            });
            layout.cards.push((info.id, *r, *sr));
        }
        let grid_bottom = rects.last().map_or(y, |(r, _)| r.y + r.h);
        let n = d.cell.map_or(0, |c| detail_rows(c.rows()).len());
        let dl = widget_detail(grid_bottom, n, d.detail_scroll);
        layout.detail = Some(dl.group);
        layout.detail_max = dl.max_scroll;
        page._texts
            .push(w.at(&self.b.text2, CAPTION, "COLOUR", PANE_X, dl.caption_y)?);
        if let Some(cell) = d.cell {
            self.build_detail(w, shapes, page, layout, &dl, cell)?;
        }
        let radius = WHEEL_D * 0.5;
        layout.wheel = Some((dl.wheel_center, radius));
        layout.slider = Some(dl.bar);
        layout.accent = Some(dl.accent);
        let (_, btn) = rrect(c, shapes, dl.accent, BUTTON_H * 0.5, s)?;
        btn.SetFillBrush(&self.b.selected)?;
        btn.SetStrokeBrush(&self.b.edge)?;
        btn.SetStrokeThickness(s)?;
        page._texts.push(w.centered(
            &self.b.text,
            styles::SECONDARY,
            "Use theme accent",
            dl.accent.x + dl.accent.w * 0.5,
            dl.accent.y + dl.accent.h * 0.5,
        )?);
        page.wheel = Some(self.build_wheel(w, page, &dl)?);
        paint_cards(&self.b, s, page, d.selected)?;
        Ok(())
    }

    /// The selected cell's grouped rows: show, size (a text clock: letter and line spacing),
    /// style, plate opacity, time format, lock, reset. Only the rows inside the viewport are
    /// built and hit-tested; a scroll rebuilds the page.
    fn build_detail(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        dl: &WidgetDetail,
        cell: CellLook,
    ) -> Result<()> {
        let c = w.c;
        let s = self.s;
        let b = &self.b;
        let (_, card) = rrect(c, shapes, dl.group, 12.0, s)?;
        card.SetFillBrush(&b.tile)?;
        card.SetStrokeBrush(&b.edge)?;
        card.SetStrokeThickness(s)?;
        // A right-aligned note in place of a row's control.
        let note = |page: &mut Page, row: Rect, text: &str| -> Result<()> {
            let mut t = TextItem::new(c, w.parent, &b.text2, styles::SECONDARY)?;
            t.set(w.shaper, text, s)?;
            t.left_px(
                (row.x + row.w - 14.0 - t.width()) * s,
                (row.y + row.h * 0.5) * s,
                s,
            )?;
            page._texts.push(t);
            Ok(())
        };
        let kinds = detail_rows(cell.rows());
        let row_of = |k: DetailRow| {
            kinds
                .iter()
                .position(|&r| r == k)
                .filter(|&i| dl.shown(i))
                .map(|i| dl.rows[i])
        };
        for (i, kind) in kinds.iter().enumerate().filter(|(i, _)| dl.shown(*i)) {
            let r = dl.rows[i];
            if i > dl.first {
                // A hairline between rows, inset like the titles.
                let line = Rect {
                    x: r.x + 16.0,
                    y: r.y,
                    w: r.w - 16.0,
                    h: 1.0 / s,
                };
                let (_, d) = rrect(c, shapes, line, 0.0, s)?;
                d.SetFillBrush(&b.divider)?;
            }
            page._texts.push(w.mid(
                &b.text,
                ROW_TITLE,
                kind.label(),
                r.x + 16.0,
                r.y + r.h * 0.5,
            )?);
        }
        if let Some(t) = scroll_thumb(dl) {
            let (_, thumb) = rrect(c, shapes, t, t.w * 0.5, s)?;
            thumb.SetFillBrush(&b.text2)?;
        }
        let lock = Some((Switch::WidgetLock, DetailRow::Lock, cell.locked));
        let badge = cell
            .photo
            .map(|p| (Switch::PhotoBadge, DetailRow::PhotoBadge, p.badge));
        for (which, kind, on) in std::iter::once((Switch::WidgetOn, DetailRow::On, cell.on))
            .chain(lock)
            .chain(badge)
        {
            let Some(row) = row_of(kind) else {
                continue;
            };
            let sr = switch_rect(row);
            page.switches
                .push((which, SwitchVis::new(c, shapes, sr, s, b, on)?));
            layout.switches.push((which, sr));
        }
        let spacing = cell.letter_gap.map(|g| (g, cell.line_spacing));
        for (k, v) in [
            (Knob::Size, Some(cell.size)),
            (Knob::LetterGap, spacing.map(|p| p.0)),
            (Knob::LineSpacing, spacing.map(|p| p.1)),
        ] {
            let (Some(v), Some(row)) = (v, row_of(k.row())) else {
                continue;
            };
            let track = opacity_track(row);
            let bar = slider(c, shapes, b, s, track)?;
            write_slider(&bar, s, knob_x(k, track, v))?;
            let mut readout = TextItem::new(c, w.parent, &b.text2, SIZE_READOUT)?;
            readout.set(w.shaper, &k.label(v), s)?;
            let sv = SizeVis { bar, readout };
            place_readout(&sv, s)?;
            page.knobs.push((k, sv));
            layout.knobs.push((k, track));
        }
        if let Some(row) = row_of(DetailRow::Style) {
            self.segmented(
                w,
                shapes,
                page,
                layout,
                segment_rects(row, STYLE_SEG_W, STYLE_LABELS.len()),
                &STYLE_LABELS,
                cell.style,
                Seg::Style,
            )?;
        }
        if let (Some(p), Some(row)) = (cell.photo, row_of(DetailRow::PhotoEvery)) {
            self.segmented(
                w,
                shapes,
                page,
                layout,
                segment_rects(row, VIEW_SEG_W, PHOTO_EVERY_LABELS.len()),
                &PHOTO_EVERY_LABELS,
                p.every,
                Seg::PhotoEvery,
            )?;
        }
        for (kind, button) in [
            (DetailRow::PhotoFile, Button::PhotoChoose),
            (DetailRow::PhotoFolder, Button::PhotoFolder),
        ] {
            if let Some(row) = row_of(kind).filter(|_| cell.photo.is_some()) {
                self.row_button(w, shapes, page, layout, row, "Choose\u{2026}", button)?;
            }
        }
        if let (Some(v), Some(row)) = (cell.stats, row_of(DetailRow::View)) {
            self.segmented(
                w,
                shapes,
                page,
                layout,
                segment_rects(row, VIEW_SEG_W, VIEW_LABELS.len()),
                &VIEW_LABELS,
                v,
                Seg::StatsView,
            )?;
        }
        if let (Some(k), Some(row)) = (cell.clock, row_of(DetailRow::Face)) {
            self.segmented(
                w,
                shapes,
                page,
                layout,
                segment_rects(row, HOURS_SEG_W + 40.0, FACE_LABELS.len()),
                &FACE_LABELS,
                usize::from(!k.analog),
                Seg::Face,
            )?;
        }
        if let Some(row) = row_of(DetailRow::Hours) {
            if let Some(twelve) = cell.hour12 {
                self.segmented(
                    w,
                    shapes,
                    page,
                    layout,
                    segment_rects(row, HOURS_SEG_W, HOURS_LABELS.len()),
                    &HOURS_LABELS,
                    usize::from(!twelve),
                    Seg::Hours,
                )?;
            } else {
                note(page, row, "No time shown")?;
            }
        }

        if let Some(row) = row_of(DetailRow::Opacity) {
            let cy = row.y + row.h * 0.5;
            let track = opacity_track(row);
            let ov = slider(c, shapes, b, s, track)?;
            write_opacity(&ov, s, cell.opacity)?;
            page.opacity = Some(ov);
            layout.opacity = Some(track);
            let mut pct = TextItem::new(c, w.parent, &b.text2, styles::SECONDARY)?;
            pct.set(w.shaper, &format!("{}%", (cell.opacity * 100.0).round()), s)?;
            pct.left_px((track.x - READOUT_GAP - pct.width()) * s, cy * s, s)?;
            page._texts.push(pct);
        }

        let Some(row) = row_of(DetailRow::Reset) else {
            return Ok(());
        };
        self.row_button(w, shapes, page, layout, row, "Reset", Button::ResetPosition)
    }

    /// A pill button with `label` at the right end of a detail row.
    #[allow(clippy::too_many_arguments)]
    fn row_button(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        row: Rect,
        label: &str,
        button: Button,
    ) -> Result<()> {
        let (c, s, b) = (w.c, self.s, &self.b);
        let tw = w.shaper.measure(label, styles::BODY)?;
        let br = button_rect(row, tw + 28.0);
        let (_, pill) = rrect(c, shapes, br, BUTTON_H * 0.5, s)?;
        pill.SetFillBrush(&b.selected)?;
        pill.SetStrokeBrush(&b.edge)?;
        pill.SetStrokeThickness(s)?;
        page._texts.push(w.centered(
            &b.text,
            styles::BODY,
            label,
            br.x + br.w * 0.5,
            br.y + br.h * 0.5,
        )?);
        layout.buttons.push((button, br));
        Ok(())
    }

    /// A segmented control over `rects`: a quiet track, the chosen segment as an accent pill.
    #[allow(clippy::too_many_arguments)]
    fn segmented(
        &self,
        w: &Writer,
        shapes: &ShapeVisual,
        page: &mut Page,
        layout: &mut HitLayout,
        rects: Vec<Rect>,
        labels: &[&str],
        chosen: usize,
        seg: fn(usize) -> Seg,
    ) -> Result<()> {
        let c = w.c;
        let s = self.s;
        let b = &self.b;
        let (Some(first), Some(last)) = (rects.first(), rects.last()) else {
            return Ok(());
        };
        let track = Rect {
            x: first.x,
            y: first.y,
            w: last.x + last.w - first.x,
            h: first.h,
        };
        let (_, t) = rrect(c, shapes, track, 8.0, s)?;
        t.SetFillBrush(&b.divider)?;
        for (i, r) in rects.iter().enumerate() {
            let brush = if i == chosen {
                let pill = Rect {
                    x: r.x + 2.0,
                    y: r.y + 2.0,
                    w: r.w - 4.0,
                    h: r.h - 4.0,
                };
                let (_, p) = rrect(c, shapes, pill, 6.0, s)?;
                p.SetFillBrush(&b.accent)?;
                &b.knob_on
            } else {
                &b.text
            };
            let label = labels.get(i).copied().unwrap_or("");
            page._texts.push(w.centered(
                brush,
                styles::SECONDARY,
                label,
                r.x + r.w * 0.5,
                r.y + r.h * 0.5,
            )?);
            layout.segs.push((seg(i), *r));
        }
        Ok(())
    }

    /// The plate opacity while its slider is dragged: knob and fill only.
    pub fn set_opacity_live(&self, v: f32) -> Result<()> {
        match self.page.as_ref().and_then(|p| p.opacity.as_ref()) {
            Some(ov) => write_opacity(ov, self.s, v),
            None => Ok(()),
        }
    }

    /// Slider `k`'s value while it is dragged (or the wheel resizes the selected widget):
    /// knob, fill and the readout (re-shaped only when its text changes).
    pub fn set_knob_live(&mut self, shaper: &TextShaper, k: Knob, v: f32) -> Result<()> {
        let s = self.s;
        let Some(sv) = self
            .page
            .as_mut()
            .and_then(|p| p.knobs.iter_mut().find(|(w, _)| *w == k))
            .map(|(_, sv)| sv)
        else {
            return Ok(());
        };
        write_slider(&sv.bar, s, knob_x(k, sv.bar.track, v))?;
        sv.readout.set(shaper, &k.label(v), s)?;
        place_readout(sv, s)
    }

    fn build_wheel(&self, w: &Writer, page: &mut Page, dl: &WidgetDetail) -> Result<WheelVis> {
        let (center, radius, bar) = (dl.wheel_center, WHEEL_D * 0.5, dl.bar);
        let c = w.c;
        let s = self.s;
        let (wp, hp) = ((WIN_W * s).round(), (WIN_H * s).round());
        let (cx, cy, r) = (center.0 * s, center.1 * s, radius * s);
        let wheel = shape_visual(c, &page.container, wp, hp)?;
        let clip_geom = c.CreateEllipseGeometry()?;
        clip_geom.SetCenter(v2(cx, cy))?;
        clip_geom.SetRadius(v2(r, r))?;
        wheel.SetClip(&c.CreateGeometricClipWithGeometry(&clip_geom)?)?;
        for k in 0..cw::WEDGES {
            let (tri, a, b) = cw::wedge(k, (cx, cy), r);
            let geom = c.CreatePathGeometryWithPath(&w.shaper.polygon(&tri)?)?;
            let shape = c.CreateSpriteShapeWithGeometry(&geom)?;
            let grad = c.CreateLinearGradientBrush()?;
            grad.SetMappingMode(CompositionMappingMode::Absolute)?;
            grad.SetStartPoint(v2(a.0, a.1))?;
            grad.SetEndPoint(v2(b.0, b.1))?;
            let stops = grad.ColorStops()?;
            for (offset, hue) in [(0.0, cw::wedge_hue(k)), (1.0, cw::wedge_hue(k + 1))] {
                let rgb = cw::hsv_to_rgb(hue, 1.0, 1.0);
                stops.Append(
                    &c.CreateColorGradientStopWithOffsetAndColor(offset, color(opaque(rgb)))?,
                )?;
            }
            shape.SetFillBrush(&grad)?;
            wheel.Shapes()?.Append(&shape)?;
        }
        let white = c.CreateRadialGradientBrush()?;
        white.SetMappingMode(CompositionMappingMode::Absolute)?;
        white.SetEllipseCenter(v2(cx, cy))?;
        white.SetEllipseRadius(v2(r, r))?;
        let stops = white.ColorStops()?;
        stops.Append(
            &c.CreateColorGradientStopWithOffsetAndColor(0.0, color(Rgba::hex(0xFFFFFF, 1.0)))?,
        )?;
        stops.Append(
            &c.CreateColorGradientStopWithOffsetAndColor(1.0, color(Rgba::hex(0xFFFFFF, 0.0)))?,
        )?;
        let (_, disc) = circle(c, &wheel, (cx, cy), r)?;
        disc.SetFillBrush(&white)?;

        let dark = shape_visual(c, &page.container, wp, hp)?;
        let (_, black) = circle(c, &dark, (cx, cy), r + 0.5)?;
        black.SetFillBrush(&c.CreateColorBrushWithColor(color(Rgba::hex(0, 1.0)))?)?;
        dark.SetOpacity(0.0)?;

        let marks = shape_visual(c, &page.container, wp, hp)?;
        let (_, rim) = circle(c, &marks, (cx, cy), r)?;
        rim.SetStrokeBrush(&self.b.edge)?;
        rim.SetStrokeThickness(s)?;
        let bar_grad = c.CreateLinearGradientBrush()?;
        bar_grad.SetMappingMode(CompositionMappingMode::Absolute)?;
        bar_grad.SetStartPoint(v2(bar.x * s, 0.0))?;
        bar_grad.SetEndPoint(v2((bar.x + bar.w) * s, 0.0))?;
        let bar_stops = bar_grad.ColorStops()?;
        bar_stops
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(0.0, color(Rgba::hex(0, 1.0)))?)?;
        let bar_end =
            c.CreateColorGradientStopWithOffsetAndColor(1.0, color(Rgba::hex(0xFFFFFF, 1.0)))?;
        bar_stops.Append(&bar_end)?;
        let (_, bar_shape) = rrect(c, &marks, bar, SLIDER_H * 0.5, s)?;
        bar_shape.SetFillBrush(&bar_grad)?;
        bar_shape.SetStrokeBrush(&self.b.edge)?;
        bar_shape.SetStrokeThickness(s)?;
        let current = c.CreateColorBrushWithColor(color(Rgba::hex(0xFFFFFF, 1.0)))?;
        let knob_at = |pos: (f32, f32), radius: f32| -> Result<[CompositionEllipseGeometry; 2]> {
            let (g, shape) = circle(c, &marks, pos, radius * s)?;
            shape.SetFillBrush(&current)?;
            shape.SetStrokeBrush(&self.b.white)?;
            shape.SetStrokeThickness(2.0 * s)?;
            // A thin dark outline keeps the white ring visible over the white centre.
            let (g2, outline) = circle(c, &marks, pos, (radius + 1.5) * s)?;
            outline.SetStrokeBrush(&c.CreateColorBrushWithColor(color(Rgba::hex(0, 0.35)))?)?;
            outline.SetStrokeThickness(s)?;
            Ok([g, g2])
        };
        let knob = knob_at((cx, cy), 7.0)?;
        let bar_knob = knob_at(((bar.x + bar.w) * s, (bar.y + bar.h * 0.5) * s), 8.0)?;

        let swatch = dl.swatch;
        let (_, sw) = rrect(c, &marks, swatch, 3.0, s)?;
        sw.SetFillBrush(&current)?;
        sw.SetStrokeBrush(&self.b.edge)?;
        sw.SetStrokeThickness(s)?;
        // The selected cell's name is the caption of its grouped rows.
        let name = w.at(&self.b.text2, CAPTION, " ", dl.group.x, dl.caption_y)?;
        let hex = w.mid(
            &self.b.text2,
            styles::SECONDARY,
            " ",
            swatch.x + swatch.w + 6.0,
            swatch.y + swatch.h * 0.5,
        )?;
        Ok(WheelVis {
            dark,
            knob,
            current,
            bar_end,
            bar_knob,
            center,
            radius,
            bar,
            name,
            hex,
        })
    }

    /// The picked colour changed (a drag, a selection, the accent button).
    pub fn set_color(
        &mut self,
        shaper: &TextShaper,
        name: &str,
        hsv: (f32, f32, f32),
        follows_accent: bool,
    ) -> Result<()> {
        let s = self.s;
        let Some(page) = self.page.as_mut() else {
            return Ok(());
        };
        if let Some(wv) = page.wheel.as_mut() {
            write_color(wv, s, hsv)?;
            wv.name.set(shaper, &name.to_uppercase(), s)?;
            let hex = if follows_accent {
                "Theme accent".to_owned()
            } else {
                cw::hex(cw::hsv_to_rgb(hsv.0, hsv.1, hsv.2))
            };
            wv.hex.set(shaper, &hex, s)?;
        }
        Ok(())
    }

    /// The colour while a drag runs: knobs, the brightness veil's opacity, the bar's end stop
    /// and the swatch. Property writes only; the wheel is never redrawn and nothing is
    /// re-shaped (the name and hex text follow on button-up through `set_color`).
    pub fn set_color_live(&self, hsv: (f32, f32, f32)) -> Result<()> {
        match self.page.as_ref().and_then(|p| p.wheel.as_ref()) {
            Some(wv) => write_color(wv, self.s, hsv),
            None => Ok(()),
        }
    }
}

fn paint_field(
    fv: &mut FieldVis,
    shaper: &TextShaper,
    s: f32,
    b: &Brushes,
    text: &str,
    focused: bool,
) -> Result<()> {
    let empty = text.is_empty() && !focused;
    let shown = if empty { fv.field.placeholder() } else { text };
    fv.text.set(shaper, shown, s)?;
    fv.text.set_brush(if empty { &b.text2 } else { &b.text })?;
    let r = fv.rect;
    fv.text
        .left_px((r.x + 10.0) * s, (r.y + r.h * 0.5) * s, s)?;
    if focused {
        fv.frame.SetStrokeBrush(&b.accent)?;
        fv.frame.SetStrokeThickness(1.5 * s)
    } else {
        fv.frame.SetStrokeBrush(&b.edge)?;
        fv.frame.SetStrokeThickness(s)
    }
}

fn paint_cards(b: &Brushes, s: f32, page: &Page, selected: Option<CellId>) -> Result<()> {
    for cv in &page.cards {
        if Some(cv.id) == selected {
            cv.frame.SetStrokeBrush(&b.accent)?;
            cv.frame.SetStrokeThickness(1.5 * s)?;
        } else {
            cv.frame.SetStrokeBrush(&b.edge)?;
            cv.frame.SetStrokeThickness(s)?;
        }
    }
    Ok(())
}

/// Writes the colour section for (h, s, v): knobs, brightness veil, bar end and swatch.
/// Property writes only.
fn write_color(wv: &WheelVis, s: f32, hsv: (f32, f32, f32)) -> Result<()> {
    let (h, sat, v) = (hsv.0, hsv.1, hsv.2.clamp(0.0, 1.0));
    let (dx, dy) = cw::knob(h, sat, wv.radius);
    set_knob(&wv.knob, ((wv.center.0 + dx) * s, (wv.center.1 + dy) * s))?;
    let bx = (wv.bar.x + wv.bar.w * v) * s;
    set_knob(&wv.bar_knob, (bx, (wv.bar.y + wv.bar.h * 0.5) * s))?;
    wv.dark.SetOpacity(1.0 - v)?;
    wv.bar_end
        .SetColor(color(opaque(cw::hsv_to_rgb(h, sat, 1.0))))?;
    wv.current
        .SetColor(color(opaque(cw::hsv_to_rgb(h, sat, v))))
}

/// Writes the opacity slider for `v`: fill width and knob. Property writes only.
fn write_opacity(ov: &OpacityVis, s: f32, v: f32) -> Result<()> {
    write_slider(ov, s, opacity_x(ov.track, v))
}

/// Fill up to and knob at DIP `x` on a slider. Property writes only.
fn write_slider(ov: &OpacityVis, s: f32, x: f32) -> Result<()> {
    ov.fill
        .SetSize(v2((x - ov.track.x).max(0.0) * s, ov.track.h * s))?;
    set_knob(&ov.knob, (x * s, (ov.track.y + ov.track.h * 0.5) * s))
}

/// A slider on `track`: rail, accent fill and the white ringed knob (placed by `write_slider`).
fn slider(
    c: &Compositor,
    shapes: &ShapeVisual,
    b: &Brushes,
    s: f32,
    track: Rect,
) -> Result<OpacityVis> {
    let (_, rail) = rrect(c, shapes, track, OPACITY_H * 0.5, s)?;
    rail.SetFillBrush(&b.divider)?;
    let (fill, fill_shape) = rrect(c, shapes, track, OPACITY_H * 0.5, s)?;
    fill_shape.SetFillBrush(&b.accent)?;
    let (k1, knob) = circle(c, shapes, (0.0, 0.0), 9.0 * s)?;
    knob.SetFillBrush(&b.white)?;
    let (k2, ring) = circle(c, shapes, (0.0, 0.0), 9.5 * s)?;
    ring.SetStrokeBrush(&b.edge)?;
    ring.SetStrokeThickness(s)?;
    Ok(OpacityVis {
        fill,
        knob: [k1, k2],
        track,
    })
}

/// The Size readout's right edge sits `READOUT_GAP` left of the track, centred on the row.
fn place_readout(sv: &SizeVis, s: f32) -> Result<()> {
    let t = sv.bar.track;
    let cy = t.y + t.h * 0.5;
    sv.readout
        .left_px((t.x - READOUT_GAP - sv.readout.width()) * s, cy * s, s)
}

fn set_knob(g: &[CompositionEllipseGeometry; 2], at: (f32, f32)) -> Result<()> {
    for e in g {
        e.SetCenter(v2(at.0, at.1))?;
    }
    Ok(())
}

impl Drop for SettingsView {
    fn drop(&mut self) {
        self.page = None;
        let _ = self.root.Children().and_then(|c| c.RemoveAll());
        let _ = self.target.SetRoot(None::<&Visual>);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::widgets::cells::Kind;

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
    fn search_filters_categories() {
        assert_eq!(visible_categories("").len(), CATEGORIES.len());
        assert_eq!(visible_categories("  "), CATEGORIES.to_vec());
        assert_eq!(visible_categories("app"), vec![Category::Appearance]);
        assert_eq!(visible_categories("AGENT"), vec![Category::Agents]);
        assert_eq!(
            visible_categories("ing"),
            vec![Category::Streaming, Category::Gaming]
        );
        assert!(visible_categories("zzz").is_empty());
    }

    #[test]
    fn chips_wrap_inside_the_pane() {
        let r = chip_rects(&[100.0; 10], PANE_X, 200.0, PANE_W);
        assert_eq!(r.len(), 10);
        assert!(r.iter().all(|c| c.x + c.w <= PANE_X + PANE_W + 1e-3));
        assert_eq!(r[0].y, 200.0);
        assert!(r[9].y > 200.0);
        // A chip wider than the pane still gets its own row instead of looping.
        let wide = chip_rects(&[PANE_W + 50.0, 50.0], PANE_X, 0.0, PANE_W);
        assert_eq!(wide[0].x, PANE_X);
        assert!(wide[1].y > 0.0);
    }

    #[test]
    fn cards_fit_the_window() {
        // Every clock and every widget kind gets a card, in at most three rows.
        assert!(
            MAX_CARDS
                >= crate::modules::widgets::textclock::MAX_CLOCKS
                    + crate::modules::widgets::cells::KINDS.len()
        );
        let rects = card_rects(MAX_CARDS + 3, PANE_X, CONTENT_Y + 46.0);
        assert_eq!(rects.len(), MAX_CARDS);
        assert!(rects
            .iter()
            .all(|(r, _)| r.y < CONTENT_Y + 46.0 + 3.0 * (CARD_H + CARD_GAP)));
        // Every kind's name fits its card uncut (the switch sits under it), and all of them
        // take two rows.
        let sh = test_shaper();
        for kind in crate::modules::widgets::cells::KINDS {
            let w = sh.measure(kind.name(), styles::TITLE).unwrap();
            assert!(w <= rects[0].0.w - CARD_PAD - 4.0, "{} is {w}", kind.name());
        }
        assert!(crate::modules::widgets::cells::KINDS.len() <= 2 * CARD_COLS);
        let bottom = rects.last().map(|(r, _)| r.y + r.h).unwrap_or(0.0);
        for (card, sw) in &rects {
            assert!(card.contains(sw.center()));
            // Below a one-line 13 DIP name placed at 5 DIP, so a long name never touches it.
            assert!(sw.y >= card.y + 24.0 && sw.y + sw.h <= card.y + card.h - 4.0);
            assert!(card.x + card.w <= PANE_X + PANE_W + 1e-3);
        }
        // Below the fullest grid: the colour column and the grouped rows, above the note line
        // and inside the pane, side by side without touching. Seven rows fit unscrolled.
        let dl = widget_detail(bottom, 7, 0);
        assert_eq!((dl.visible, dl.max_scroll), (7, 0));
        let right = PANE_X + PANE_W + 1e-3;
        let inside = |r: Rect| r.y + r.h <= NOTE_Y - 4.0 && r.x + r.w <= right && r.x >= PANE_X;
        assert!(inside(dl.group) && inside(dl.bar) && inside(dl.accent) && inside(dl.swatch));
        assert!(dl.wheel_center.1 + WHEEL_D * 0.5 < dl.bar.y);
        assert!(dl.bar.x + dl.bar.w < dl.group.x && dl.caption_y > bottom);
        for (i, r) in dl.rows.iter().enumerate().take(7) {
            assert!((r.y - (dl.group.y + i as f32 * DETAIL_ROW_H)).abs() < 1e-3);
        }
        // Every control sits inside its row, clear of the row title.
        let title_end = dl.group.x + 16.0 + 120.0;
        for (row, w, n) in [
            (dl.rows[2], STYLE_SEG_W, STYLE_LABELS.len()),
            (dl.rows[4], HOURS_SEG_W, HOURS_LABELS.len()),
        ] {
            let segs = segment_rects(row, w, n);
            assert_eq!(segs.len(), n);
            assert!(segs
                .iter()
                .all(|s| row.contains(s.center()) && s.x > title_end));
        }
        for row in [dl.rows[1], dl.rows[3]] {
            let t = opacity_track(row);
            assert!(row.contains(t.center()) && t.x - 60.0 > title_end);
            assert!(t.x + t.w + 9.0 <= dl.group.x + dl.group.w);
        }
    }

    #[test]
    fn detail_rows_scroll_into_the_viewport() {
        assert_eq!(detail_rows(RowSet::Cell).len(), 7);
        assert_eq!(detail_rows(RowSet::Text).len(), 9);
        assert_eq!(detail_rows(RowSet::Photo).len(), MAX_DETAIL_ROWS);
        assert_eq!(
            &detail_rows(RowSet::Photo)[2..6],
            &[
                DetailRow::PhotoFile,
                DetailRow::PhotoFolder,
                DetailRow::PhotoEvery,
                DetailRow::PhotoBadge
            ]
        );
        assert_eq!(detail_rows(RowSet::Clock).len(), 8);
        assert_eq!(
            &detail_rows(RowSet::Clock)[2..4],
            &[DetailRow::Face, DetailRow::Hours]
        );
        // System Stats: its view instead of a time format; no row more than a plain card.
        assert_eq!(detail_rows(RowSet::Stats).len(), 7);
        assert!(detail_rows(RowSet::Stats).contains(&DetailRow::View));
        assert!(!detail_rows(RowSet::Stats).contains(&DetailRow::Hours));
        assert_eq!(
            VIEW_LABELS.len(),
            crate::modules::widgets::cells::StatsView::ALL.len()
        );
        assert_eq!(
            &detail_rows(RowSet::Text)[1..4],
            &[
                DetailRow::Size,
                DetailRow::LetterGap,
                DetailRow::LineSpacing
            ]
        );
        let grid = CONTENT_Y + 46.0;
        for card_rows in 1..=3 {
            let bottom = grid + card_rows as f32 * (CARD_H + CARD_GAP) - CARD_GAP;
            for n in [7, MAX_DETAIL_ROWS] {
                let top = widget_detail(bottom, n, 0);
                // Seven rows never scroll; nine scroll by what does not fit.
                if n == 7 {
                    assert_eq!(top.max_scroll, 0, "{card_rows} card rows");
                }
                assert_eq!(top.visible + top.max_scroll, n);
                assert!(top.group.y > bottom && top.group.y + top.group.h <= NOTE_Y - 4.0);
                assert_eq!(scroll_thumb(&top).is_some(), top.max_scroll > 0);
                // Every row is reachable, and in the viewport it lies wholly inside the card.
                let mut reached = [false; MAX_DETAIL_ROWS];
                for scroll in 0..=top.max_scroll + 2 {
                    let dl = widget_detail(bottom, n, scroll);
                    assert_eq!(dl.first, scroll.min(dl.max_scroll));
                    for (i, r) in dl.rows.iter().enumerate().take(n) {
                        // Hit rects move up by the scroll.
                        let y0 = top.rows[i].y - dl.first as f32 * DETAIL_ROW_H;
                        assert!((r.y - y0).abs() < 1e-3);
                        if dl.shown(i) {
                            reached[i] = true;
                            assert!(r.y >= dl.group.y - 1e-3);
                            assert!(r.y + r.h <= dl.group.y + dl.group.h + 1e-3);
                            assert!(r.y + r.h <= NOTE_Y - 4.0);
                        } else {
                            assert!(
                                r.y + r.h <= dl.group.y + 1e-3
                                    || r.y >= dl.group.y + dl.group.h - 1e-3
                            );
                        }
                    }
                    if let Some(t) = scroll_thumb(&dl) {
                        assert!(t.y >= dl.group.y && t.y + t.h <= dl.group.y + dl.group.h + 1e-3);
                        assert!(t.x + t.w < dl.group.x + dl.group.w);
                    }
                }
                assert!(reached.iter().take(n).all(|&r| r), "{card_rows} rows, {n}");
            }
        }
        // Three card rows: a text clock shows seven rows and scrolls two; at the bottom the
        // Position row is the last one in the card.
        let bottom = grid + 3.0 * (CARD_H + CARD_GAP) - CARD_GAP;
        let dl = widget_detail(bottom, 9, 99);
        assert_eq!((dl.visible, dl.max_scroll, dl.first), (7, 2, 2));
        assert!((dl.rows[8].y + DETAIL_ROW_H - (dl.group.y + dl.group.h)).abs() < 1e-3);
        let thumb = scroll_thumb(&dl).expect("overflowing");
        assert!((thumb.y + thumb.h - (dl.group.y + dl.group.h - 6.0)).abs() < 1e-3);
    }

    #[test]
    fn widget_controls_map_to_intents() {
        let dl = widget_detail(330.0, MAX_DETAIL_ROWS, 0);
        let mut l = HitLayout::empty(category_rects(&CATEGORIES));
        for (i, r) in segment_rects(dl.rows[4], STYLE_SEG_W, 3)
            .into_iter()
            .enumerate()
        {
            l.segs.push((Seg::Style(i), r));
        }
        for (i, r) in segment_rects(dl.rows[6], HOURS_SEG_W, 2)
            .into_iter()
            .enumerate()
        {
            l.segs.push((Seg::Hours(i), r));
        }
        let track = opacity_track(dl.rows[5]);
        l.opacity = Some(track);
        let size = opacity_track(dl.rows[1]);
        let letter = opacity_track(dl.rows[2]);
        let line = opacity_track(dl.rows[3]);
        l.knobs = vec![
            (Knob::Size, size),
            (Knob::LetterGap, letter),
            (Knob::LineSpacing, line),
        ];
        assert_eq!(
            intent_at(l.segs[4].1.center(), &l),
            Some(SettingsIntent::Segment(Seg::Hours(1)))
        );
        assert_eq!(
            intent_at(l.segs[0].1.center(), &l),
            Some(SettingsIntent::Segment(Seg::Style(0)))
        );
        // The Size slider: grabbed like the opacity one, 50 % .. 200 % across its width.
        assert_eq!(
            intent_at((size.x - 6.0, size.y + 9.0), &l),
            Some(SettingsIntent::KnobPress(Knob::Size))
        );
        assert_eq!(intent_at((size.x - 40.0, size.y), &l), None);
        let pick = |k, x| l.knob_pick(k, (x, 0.0));
        assert_eq!(pick(Knob::Size, size.x - 50.0), Some(SCALE_MIN));
        assert_eq!(pick(Knob::Size, size.x + size.w + 50.0), Some(SCALE_MAX));
        assert_eq!(pick(Knob::Size, size.x + size.w / 3.0), Some(1.0));
        // Letter spacing: whole DIP from 2 to 72; Line spacing: whole percent 50 .. 150.
        assert_eq!(
            intent_at(letter.center(), &l),
            Some(SettingsIntent::KnobPress(Knob::LetterGap))
        );
        assert_eq!(
            intent_at(line.center(), &l),
            Some(SettingsIntent::KnobPress(Knob::LineSpacing))
        );
        assert_eq!(pick(Knob::LetterGap, letter.x - 9.0), Some(LETTER_GAP_MIN));
        assert_eq!(
            pick(Knob::LetterGap, letter.x + 999.0),
            Some(LETTER_GAP_MAX)
        );
        assert_eq!(pick(Knob::LineSpacing, line.x + line.w * 0.5), Some(1.0));
        assert_eq!(
            pick(Knob::LineSpacing, line.x - 9.0),
            Some(LINE_SPACING_MIN)
        );
        for (k, vs) in [
            (Knob::Size, [0.5, 0.75, 1.0, 1.3, 2.0]),
            (Knob::LetterGap, [2.0, 14.0, 45.0, 60.0, 72.0]),
            (Knob::LineSpacing, [0.5, 0.75, 1.0, 1.25, 1.5]),
        ] {
            let t = l.knob_track(k).expect("track");
            for v in vs {
                let x = knob_x(k, t, v);
                assert!((knob_value(k, t, x) - v).abs() < 0.006, "{k:?} {v}");
            }
        }
        assert_eq!(Knob::Size.label(0.5), "50%");
        assert_eq!(Knob::Size.label(1.0), "100%");
        assert_eq!(Knob::Size.label(2.0), "200%");
        assert_eq!(Knob::Size.label(1.234), "123%");
        assert_eq!(Knob::LetterGap.label(45.0), "45 px");
        assert_eq!(Knob::LetterGap.label(0.0), "2 px");
        assert_eq!(Knob::LineSpacing.label(1.0), "100%");
        assert_eq!(Knob::LineSpacing.label(9.0), "150%");

        // Scrolled by two rows, the same controls answer two rows higher, and a point where
        // a control was before the scroll no longer reaches it.
        let scrolled = widget_detail(330.0, MAX_DETAIL_ROWS, 2);
        let letter2 = opacity_track(scrolled.rows[2]);
        assert!((letter.y - letter2.y - 2.0 * DETAIL_ROW_H).abs() < 1e-3);
        assert!(!scrolled.shown(1) && scrolled.shown(2));
        assert!(
            (letter2.y + letter2.h * 0.5 - (scrolled.group.y + DETAIL_ROW_H * 0.5)).abs() < 1e-3
        );
        assert!(scrolled.rows[1].y + DETAIL_ROW_H <= scrolled.group.y + 1e-3);

        // The thin track is grabbed a little above and past its ends.
        assert_eq!(
            intent_at((track.x - 6.0, track.y - 9.0), &l),
            Some(SettingsIntent::OpacityPress)
        );
        assert_eq!(intent_at((track.x - 40.0, track.y), &l), None);
        assert_eq!(
            l.opacity_pick((track.x - 50.0, 0.0)),
            Some(PLATE_OPACITY_MIN)
        );
        assert_eq!(l.opacity_pick((track.x + track.w + 50.0, 0.0)), Some(1.0));
        // Pick and draw agree: the value at the knob's x is the value drawn there.
        for v in [0.15, 0.3, 0.45, 0.8, 1.0] {
            let x = opacity_x(track, v);
            assert!((opacity_value(track, x) - v).abs() < 0.006, "{v}");
        }
    }

    fn layout() -> HitLayout {
        let mut l = HitLayout::empty(category_rects(&CATEGORIES));
        l.chips = chip_rects(&[90.0; 10], PANE_X, 180.0, PANE_W);
        l.switches = vec![(
            Switch::ReduceMotion,
            Rect {
                x: 700.0,
                y: 400.0,
                w: SWITCH_W,
                h: SWITCH_H,
            },
        )];
        l.cards = card_rects(2, PANE_X, 300.0)
            .into_iter()
            .zip([CellId::Clock(0), CellId::Widget(Kind::Battery)])
            .map(|((r, s), id)| (id, r, s))
            .collect();
        l.wheel = Some(((400.0, 500.0), 60.0));
        l.slider = Some(Rect {
            x: 340.0,
            y: 580.0,
            w: 120.0,
            h: SLIDER_H,
        });
        l
    }

    #[test]
    fn clicks_map_to_intents() {
        let l = layout();
        assert_eq!(
            intent_at(close_rect().center(), &l),
            Some(SettingsIntent::Close)
        );
        // The drag strip left of the close button is the caption, not a control.
        assert_eq!(intent_at((WIN_W - 100.0, 10.0), &l), None);
        let widgets = category_rects(&CATEGORIES)[4].1;
        assert_eq!(
            intent_at(widgets.center(), &l),
            Some(SettingsIntent::Tab(Category::Widgets))
        );
        assert_eq!(
            intent_at(l.chips[3].center(), &l),
            Some(SettingsIntent::Theme(3))
        );
        assert_eq!(
            intent_at((710.0, 410.0), &l),
            Some(SettingsIntent::Toggle(Switch::ReduceMotion))
        );
        let (_, card, sw) = l.cards[1];
        assert_eq!(
            intent_at(sw.center(), &l),
            Some(SettingsIntent::ToggleWidget(CellId::Widget(Kind::Battery)))
        );
        assert_eq!(
            intent_at((card.x + 5.0, card.y + 5.0), &l),
            Some(SettingsIntent::SelectWidget(CellId::Widget(Kind::Battery)))
        );
        assert_eq!(
            intent_at((400.0, 500.0), &l),
            Some(SettingsIntent::WheelPress)
        );
        assert_eq!(intent_at((470.0, 500.0), &l), None);
        // The bar's grab area is taller than the 12 DIP bar.
        assert_eq!(
            intent_at((345.0, 574.0), &l),
            Some(SettingsIntent::SliderPress)
        );
        assert_eq!(l.slider_pick((1000.0, 0.0)), Some(1.0));
        assert_eq!(l.slider_pick((0.0, 0.0)), Some(0.0));
        let (h, s) = l.wheel_pick((400.0, 1000.0)).unwrap_or((0.0, 0.0));
        assert!((h - 90.0).abs() < 0.01 && (s - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_rows_choices_are_equal_and_leave_room_for_its_text() {
        let row = section_rows(&[1])[0].1[0];
        for kind in [SegRow::Visibility, SegRow::Mode, SegRow::GameMode] {
            let r = segment_rects(row, kind.width(), kind.labels().len());
            assert_eq!(r.len(), kind.labels().len());
            assert!(r.iter().all(|s| (s.w - r[0].w).abs() < 1e-3));
            assert!(r[0].x > row.x + PANE_W * 0.5 - 20.0, "{kind:?}");
        }
    }

    #[test]
    fn generic_pages_fit_above_the_note_line() {
        // General is the fullest page: two sections, seven rows.
        let rows = section_rows(&[3, 4]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, CONTENT_Y);
        let last = rows[1].1.last().copied().unwrap_or(Rect {
            x: 0.0,
            y: WIN_H,
            w: 0.0,
            h: 0.0,
        });
        assert!(last.y + last.h <= NOTE_Y - 6.0, "{}", last.y + last.h);
        // The second header sits below the first section's rows.
        let first_bottom = rows[0].1[2].y + ROW2_H;
        assert!(rows[1].0 >= first_bottom);
        for (_, rs) in &rows {
            for r in rs {
                assert!(r.contains(button_rect(*r, 120.0).center()));
                assert!(r.contains(field_rect(*r).center()));
                assert!(field_rect(*r).x > r.x + 150.0, "room for the title");
            }
        }
        assert!(section_rows(&[]).is_empty());
    }

    #[test]
    fn remote_page_fits_and_maps() {
        let l = remote_layout();
        // Inside the pane, above the note line, nothing overlapping.
        assert!(l.address_row.y + l.address_row.h <= NOTE_Y - 8.0);
        assert!(l.card.x + l.card.w <= WIN_W - 32.0 + 1e-3);
        assert!(l.qr.y >= l.card.y && l.qr.y + l.qr.h <= l.card.y + l.card.h);
        assert!(l.col_x >= l.qr.x + l.qr.w + 16.0 && l.col_w >= 300.0);
        assert!(
            l.lines[0].y >= l.card.y + REMOTE_PAD + 88.0 + 34.0,
            "PIN clears the lines"
        );
        // The Phones button stands beside the PIN (about 100 DIP), above the lines.
        assert!(l.phones_button.x >= l.col_x + 130.0);
        assert!(l.phones_button.y + l.phones_button.h <= l.lines[0].y - 4.0);
        assert!(l.phones_button.x + l.phones_button.w <= l.card.x + l.card.w - REMOTE_PAD + 1e-3);
        assert!(l.lines[2].y + l.lines[2].h <= l.card.y + l.card.h - REMOTE_PAD + 1e-3);
        assert!(l.buttons[0].y >= l.card.y + l.card.h);
        assert!(l.buttons[2].x + l.buttons[2].w <= PANE_X + PANE_W + 1e-3);
        assert!(l.buttons.iter().all(|b| b.h >= 28.0 && b.w >= 150.0));
        assert!(l.auto_off_row.y >= l.buttons[0].y + l.buttons[0].h);
        // The two half rows share a line without touching, inside the pane.
        assert_eq!(l.mirror_row.y, l.auto_off_row.y);
        assert!(l.mirror_row.x >= l.auto_off_row.x + l.auto_off_row.w + 8.0);
        assert!(l.mirror_row.x + l.mirror_row.w <= PANE_X + PANE_W + 1e-3);
        assert!(l.auto_off_row.w >= 280.0);
        assert!(l.launcher_row.y + l.launcher_row.h <= NOTE_Y - 8.0);
        // Launcher apps and Send to phone share the last line without touching, inside the
        // pane; Send has room for its title beside two buttons.
        assert_eq!(l.send_row.y, l.launcher_row.y);
        assert!(l.send_row.x >= l.launcher_row.x + l.launcher_row.w + 8.0);
        assert!((l.send_row.x + l.send_row.w - (PANE_X + PANE_W)).abs() < 1e-3);
        assert!(l.launcher_row.w >= 240.0 && l.send_row.w >= 300.0);
        // The code's modules stay whole pixels at every scale, at least 4 px at 100 %.
        let q =
            crate::modules::deck::qr::encode(b"http://192.168.100.200:65535/pair#012345").unwrap();
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            let side = (REMOTE_QR * scale).round();
            let m = (side / (q.size as f32 + 8.0)).floor();
            assert!(m >= 4.0 * scale.floor(), "module {m} px at {scale}");
        }
        let mut hl = HitLayout::empty(Vec::new());
        hl.switches.push((Switch::Remote, l.switch));
        hl.buttons.push((Button::RemoteFirewall, l.buttons[1]));
        assert_eq!(
            intent_at(l.switch.center(), &hl),
            Some(SettingsIntent::Toggle(Switch::Remote))
        );
        assert_eq!(
            intent_at(l.buttons[1].center(), &hl),
            Some(SettingsIntent::Press(Button::RemoteFirewall))
        );
    }

    #[test]
    fn the_phones_list_fits_scrolls_and_maps() {
        let n = crate::store::deck_key::MAX_PHONES;
        let l = launcher_layout(&[], n, 99);
        assert!(l.group.y + l.group.h <= NOTE_Y - 8.0 && l.visible >= 8);
        let mut hl = HitLayout::empty(Vec::new());
        hl.buttons = phone_hits(&l);
        assert_eq!(hl.buttons.len(), 1 + l.visible);
        let at = |r: Rect| intent_at(r.center(), &hl);
        assert_eq!(at(l.back), Some(SettingsIntent::Press(Button::PhonesBack)));
        let last = remove_rect(l.rows[n - 1]);
        let want = SettingsIntent::Press(Button::PhoneRemove(n - 1));
        assert_eq!(at(last), Some(want));
        assert_eq!(phone_hits(&launcher_layout(&[], 0, 0)).len(), 1);
    }

    #[test]
    fn launcher_subview_fits_scrolls_and_maps() {
        let l = remote_layout();
        assert!(l.launcher_row.y >= l.address_row.y + l.address_row.h);
        assert!(
            l.launcher_row.y + l.launcher_row.h <= NOTE_Y - 8.0,
            "the new row fits"
        );
        // Six chips and Add App wrap inside the pane; twelve entries scroll.
        let widths = [150.0, 110.0, 140.0, 110.0, 110.0, 130.0, 130.0];
        let ll = launcher_layout(&widths, 12, 0);
        assert!(ll.chips.iter().all(|r| r.x + r.w <= PANE_X + PANE_W + 1e-3));
        assert!(ll.group.y >= ll.chips.iter().map(|r| r.y + r.h).fold(0.0, f32::max));
        assert!(
            ll.group.y + ll.group.h <= NOTE_Y - 8.0 + 1e-3,
            "list above the note"
        );
        assert!(ll.visible >= 4 && ll.visible < 12 && ll.max_scroll == 12 - ll.visible);
        let scrolled = launcher_layout(&widths, 12, 99);
        assert_eq!(scrolled.first, scrolled.max_scroll, "scroll clamps");
        assert!(thumb(scrolled.group, 12, scrolled.first, scrolled.visible).is_some());
        assert!(
            thumb(ll.group, 2, 0, 2).is_none(),
            "no thumb when it all fits"
        );
        let mut hl = HitLayout::empty(Vec::new());
        hl.buttons = launcher_hits(&ll, 6, false);
        assert_eq!(
            intent_at(ll.back.center(), &hl),
            Some(SettingsIntent::Press(Button::LauncherBack))
        );
        assert_eq!(
            intent_at(ll.chips[2].center(), &hl),
            Some(SettingsIntent::Press(Button::LauncherQuick(2)))
        );
        assert_eq!(
            intent_at(ll.chips[6].center(), &hl),
            Some(SettingsIntent::Press(Button::LauncherAdd))
        );
        assert_eq!(
            intent_at(remove_rect(ll.rows[1]).center(), &hl),
            Some(SettingsIntent::Press(Button::LauncherRemove(1)))
        );
        // Scrolled: the first shown row's Remove names its own entry.
        hl.buttons = launcher_hits(&scrolled, 6, false);
        let first = scrolled.first;
        assert_eq!(
            intent_at(remove_rect(scrolled.rows[first]).center(), &hl),
            Some(SettingsIntent::Press(Button::LauncherRemove(first)))
        );
        // Full: no chip adds anything.
        hl.buttons = launcher_hits(&ll, 6, true);
        assert_eq!(intent_at(ll.chips[6].center(), &hl), None);
    }

    #[test]
    fn row_controls_map_to_intents() {
        let mut l = HitLayout::empty(category_rects(&CATEGORIES));
        let rows = section_rows(&[3]);
        let r = &rows[0].1;
        l.switches = vec![(Switch::Autostart, switch_rect(r[0]))];
        l.buttons = vec![(Button::Reset, button_rect(r[1], 90.0))];
        l.fields = vec![(TextField::Place, field_rect(r[2]))];
        assert_eq!(
            intent_at(switch_rect(r[0]).center(), &l),
            Some(SettingsIntent::Toggle(Switch::Autostart))
        );
        assert_eq!(
            intent_at(button_rect(r[1], 90.0).center(), &l),
            Some(SettingsIntent::Press(Button::Reset))
        );
        assert_eq!(
            intent_at(field_rect(r[2]).center(), &l),
            Some(SettingsIntent::Focus(TextField::Place))
        );
        // A row's text is not a control: a click there is "elsewhere".
        assert_eq!(intent_at((r[1].x + 20.0, r[1].y + 10.0), &l), None);
        assert_eq!(
            intent_at(search_rect().center(), &l),
            Some(SettingsIntent::Search)
        );
        // Below the last row (the note line) is nothing.
        assert_eq!(intent_at((PANE_X + 10.0, NOTE_Y + 5.0), &l), None);
    }

    #[test]
    fn knob_contrasts_with_the_accent() {
        assert_eq!(knob_on(Rgba::hex(0xFFFFFF, 1.0)), Rgba::hex(0x111214, 1.0));
        assert_eq!(knob_on(Rgba::hex(0x0A64D8, 1.0)), Rgba::hex(0xFFFFFF, 1.0));
    }

    #[test]
    fn lyric_offset_stepper_maps_to_intents_and_fits() {
        let mut l = HitLayout::empty(category_rects(&CATEGORIES));
        // Panels: the first section's second row is Live Lyrics.
        let rows = section_rows(&[5, 2]);
        let r = rows[0].1[1];
        let (minus, cx, plus) = switch_stepper_rects(r);
        let (down, up) = Stepper::LyricOffset.buttons();
        l.switches = vec![(Switch::LiveLyrics, switch_rect(r))];
        l.buttons = vec![(down, minus), (up, plus)];
        assert_eq!(
            intent_at(minus.center(), &l),
            Some(SettingsIntent::Press(Button::LyricOffset(false)))
        );
        assert_eq!(
            intent_at(plus.center(), &l),
            Some(SettingsIntent::Press(Button::LyricOffset(true)))
        );
        assert_eq!(
            intent_at(switch_rect(r).center(), &l),
            Some(SettingsIntent::Toggle(Switch::LiveLyrics))
        );
        // The value text is not a control.
        assert_eq!(intent_at((cx, r.y + r.h * 0.5), &l), None);
        // Inside the row, no overlap: − < value < + < switch, room left for the title.
        assert!(r.contains(minus.center()) && r.contains(plus.center()));
        assert!(minus.x + minus.w <= cx - STEPPER_VALUE_W * 0.5);
        assert!(cx + STEPPER_VALUE_W * 0.5 <= plus.x);
        assert!(plus.x + plus.w < switch_rect(r).x);
        assert!(minus.x > r.x + 300.0, "room for the title and note");
    }
}
