//! The Settings window in the app (Steps 5a and 5b): open (one instance; a second open restores
//! and focuses it; the gear in the card's strip is the way in), close (window, target, visuals
//! and brushes dropped, then a working-set trim), pointer and keyboard routing through the pure
//! `settings_view::intent_at` and `focus_step`, every page's rows from the app's state, live
//! apply and persistence. Nothing of it exists while the window is closed: no timer, no
//! thread, no cached surface.

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_MOVE,
};

use crate::edit::{Edit, Outcome};
use crate::intent::{self, ClickAction, IslandState, ViewTarget};
use crate::log;
use crate::modules::widgets::cells::{self, KINDS};
use crate::modules::widgets::textclock::{
    self, Command, Paint, Rgba as LineRgba, TextClock, PLATES,
};
use crate::platform::monitor::{self, MonitorPick};
use crate::platform::textinput::{key_event, TextEvent};
use crate::platform::window::{self, Window};
use crate::render::card;
use crate::render::color_wheel as cw;
use crate::render::settings_view::{
    intent_at, knob_x, Button, CardInfo, Category, CellLook, Control, Knob, LauncherData, PageData,
    Row, Section, Seg, SegRow, SettingsIntent, SettingsView, Stepper, Switch, TextField,
    MAX_DETAIL_ROWS, MAX_QUERY, WIN_H, WIN_W,
};
use crate::render::shape::Mode;
use crate::render::theme::THEMES;
use crate::render::widget_layer::CellId;
use crate::store::settings::{self, Settings};
use crate::worker::{Job, P8Job};

use super::agents::agent_rows;
use super::more::Field;
use super::App;

/// Settings › Remote's own note, while nothing else has to be said.
const REMOTE_NOTE: &str =
    "Encrypted. Still, use it on Wi-Fi you trust: the page your phone loads could be swapped on the way.";
pub const STEP_OPEN: u8 = 1;
pub const STEP_TAB_APPEARANCE: u8 = 2;
pub const STEP_THEME_NEXT: u8 = 3;
pub const STEP_TRANSPARENCY: u8 = 4;
pub const STEP_TAB_WIDGETS: u8 = 5;
pub const STEP_COLOUR: u8 = 6;
pub const STEP_CLOSE: u8 = 7;
pub const STEP_GEAR: u8 = 8;
pub const STEP_TAB_GENERAL: u8 = 9;
pub const STEP_RESET_ARM: u8 = 10;
pub const STEP_TAB_ISLAND: u8 = 11;
pub const STEP_TAB_PANELS: u8 = 12;
pub const STEP_PLACE_TYPED: u8 = 13;
pub const STEP_TAB_STREAMING: u8 = 14;
pub const STEP_TAB_AGENTS: u8 = 15;

/// `--demo --scenario settings` (Steps 5a, 5b): idle until the start-up trim has run and the
/// idle sample is taken (10 s), then the same walk twice: the gear opens the window,
/// Appearance, the next theme, Reduce transparency on and off, Widgets, a colour drag, General
/// with Reset armed (and disarmed by the next tab), Island, Panels with a refused weather place
/// typed and committed by a click elsewhere, Streaming, AI Agents, a second open (focuses the
/// open window), close. Nothing the walk does writes settings.json, flips a network egress
/// switch or moves the island. `measure.ps1 -SettingsWindow` samples before the first open,
/// while each walk runs and 10 s after each close.
pub const DEMO_SETTINGS_STEPS: [(u64, u8); 32] = [
    (11_000, STEP_GEAR),
    (11_600, STEP_TAB_APPEARANCE),
    (12_000, STEP_THEME_NEXT),
    (12_400, STEP_TRANSPARENCY),
    (12_800, STEP_TRANSPARENCY),
    (13_200, STEP_TAB_WIDGETS),
    (13_600, STEP_COLOUR),
    (14_000, STEP_TAB_GENERAL),
    (14_300, STEP_RESET_ARM),
    (14_600, STEP_TAB_ISLAND),
    (14_900, STEP_TAB_PANELS),
    (15_200, STEP_PLACE_TYPED),
    (15_500, STEP_TAB_STREAMING),
    (15_800, STEP_TAB_AGENTS),
    (16_400, STEP_OPEN),
    (17_000, STEP_CLOSE),
    (28_000, STEP_GEAR),
    (28_600, STEP_TAB_APPEARANCE),
    (29_000, STEP_THEME_NEXT),
    (29_400, STEP_TRANSPARENCY),
    (29_800, STEP_TRANSPARENCY),
    (30_200, STEP_TAB_WIDGETS),
    (30_600, STEP_COLOUR),
    (31_000, STEP_TAB_GENERAL),
    (31_300, STEP_RESET_ARM),
    (31_600, STEP_TAB_ISLAND),
    (31_900, STEP_TAB_PANELS),
    (32_200, STEP_PLACE_TYPED),
    (32_500, STEP_TAB_STREAMING),
    (32_800, STEP_TAB_AGENTS),
    (33_400, STEP_OPEN),
    (34_000, STEP_CLOSE),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    Wheel,
    Slider,
    /// The selected cell's plate opacity.
    Opacity,
    /// The selected cell's size (scale), letter spacing or line spacing.
    Knob(Knob),
}

/// Who owns typed keys: exactly one of the sidebar search and the text fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Search,
    Field(TextField),
}

/// What happens to the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusEvent {
    /// A button-down: on a text field (`Some`) or anywhere else (`None`: a control, a tab, the
    /// search field, empty space, the close button).
    Click(Option<TextField>),
    Enter,
    Escape,
}

/// What a focus change does to the field that loses the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldEnd {
    Keep,
    /// Validate and save what was typed.
    Commit(TextField),
    /// Throw what was typed away.
    Cancel(TextField),
}

/// The focus after `ev`, and what happens to the field it leaves. Pure.
pub fn focus_step(cur: Focus, ev: FocusEvent) -> (Focus, FieldEnd) {
    match (cur, ev) {
        (Focus::Field(f), FocusEvent::Click(Some(g))) if f == g => (cur, FieldEnd::Keep),
        (Focus::Field(f), FocusEvent::Click(Some(g))) => (Focus::Field(g), FieldEnd::Commit(f)),
        (Focus::Field(f), FocusEvent::Click(None) | FocusEvent::Enter) => {
            (Focus::Search, FieldEnd::Commit(f))
        }
        (Focus::Field(f), FocusEvent::Escape) => (Focus::Search, FieldEnd::Cancel(f)),
        (Focus::Search, FocusEvent::Click(Some(g))) => (Focus::Field(g), FieldEnd::Keep),
        (Focus::Search, _) => (Focus::Search, FieldEnd::Keep),
    }
}

/// The island-side field a window field saves through.
fn field_of(f: TextField) -> Field {
    match f {
        TextField::Place => Field::Place,
        TextField::DeckAddress => Field::DeckAddress,
        TextField::ObsPassword => Field::ObsPassword,
    }
}

/// The page a field lives on.
fn field_tab(f: TextField) -> Category {
    match f {
        TextField::Place => Category::Panels,
        TextField::DeckAddress => Category::Remote,
        TextField::ObsPassword => Category::Streaming,
    }
}

/// A saved secret as its field shows it: always as many dots, so its length stays unknown.
/// Pure.
fn secret_shown(saved: &str) -> String {
    "\u{2022}".repeat(if saved.is_empty() { 0 } else { 8 })
}

/// Two hotkeys side by side as the Hotkeys rows show them: "Ctrl+Alt+P · Ctrl+Alt+M", with
/// "(in use)" after one another application owns; "Off" while the hotkeys are off. Pure.
fn hotkey_pair(a: Option<(String, bool)>, b: Option<(String, bool)>) -> String {
    let one = |(keys, works): (String, bool)| {
        if works {
            keys
        } else {
            format!("{keys} (in use)")
        }
    };
    match (a, b) {
        (Some(a), Some(b)) => format!("{} \u{00B7} {}", one(a), one(b)),
        _ => "Off".to_owned(),
    }
}

/// The next monitor choice: primary, under the cursor, then each display, then primary. Pure.
pub fn next_monitor(pick: MonitorPick, count: usize) -> MonitorPick {
    match pick {
        MonitorPick::Primary => MonitorPick::Cursor,
        MonitorPick::Cursor if count > 1 => MonitorPick::Index(0),
        MonitorPick::Index(i) if (i as usize) + 1 < count => MonitorPick::Index(i + 1),
        _ => MonitorPick::Primary,
    }
}

/// settings.json's `monitor` value for a pick. Pure.
pub fn monitor_id(pick: MonitorPick) -> String {
    match pick {
        MonitorPick::Primary => "primary".to_owned(),
        MonitorPick::Cursor => "cursor".to_owned(),
        MonitorPick::Index(i) => i.to_string(),
    }
}

/// The Monitor button's label. Pure.
pub fn monitor_label(pick: MonitorPick) -> String {
    match pick {
        MonitorPick::Primary => "Primary display".to_owned(),
        MonitorPick::Cursor => "Under the cursor".to_owned(),
        MonitorPick::Index(i) => format!("Display {}", i + 1),
    }
}

fn row(title: &'static str, note: impl Into<String>, control: Control) -> Row {
    Row {
        title: title.into(),
        note: note.into(),
        control,
    }
}

fn button(b: Button, label: impl Into<String>) -> Control {
    Control::Button(b, label.into())
}

/// Settings › Remote's Send to phone row: Choose files… while none is offered, then Add… and
/// Clear beside the count; the picker's button says so while it is open. Pure.
fn send_row(offered: usize, picking: bool) -> Row {
    let note = match offered {
        0 => "None offered".to_owned(),
        n => format!("{n} offered"),
    };
    let control = match (offered, picking) {
        (0, false) => button(Button::OfferChoose, "Choose files\u{2026}"),
        (0, true) => button(Button::OfferChoose, "Choosing\u{2026}"),
        (_, picking) => Control::Buttons(
            Button::OfferChoose,
            if picking {
                "Choosing\u{2026}"
            } else {
                "Add\u{2026}"
            }
            .to_owned(),
            Button::OfferClear,
            "Clear".to_owned(),
        ),
    };
    Row {
        title: "Send to phone".into(),
        note,
        control,
    }
}

/// The open Settings window. Field order is drop order: the content goes before its window.
pub(super) struct SettingsWin {
    pub(super) view: SettingsView,
    pub(super) window: Window,
    tab: Category,
    /// At most `MAX_QUERY` characters.
    query: String,
    focus: Focus,
    /// What is typed in the focused text field (`edit::MAX_CHARS` at most).
    edit: Edit,
    /// Reset defaults was clicked once; the next click on it applies.
    reset_armed: bool,
    /// The data of the page on screen (a refresh rebuilds only when it changed).
    shown: Option<PageData>,
    drag: Option<Drag>,
    /// The Widgets page's grouped card scroll, rows (0 on a new tab or cell), and the wheel
    /// delta not yet worth a row (a precision wheel sends less than 120 per notch).
    scroll: usize,
    wheel_acc: i32,
    /// Remote's Launcher apps sub-view is open (its list scrolls with `scroll`).
    launcher: bool,
    /// Remote's list of paired phones is open, likewise.
    phones: bool,
    /// The widget the colour wheel edits.
    selected: Option<CellId>,
    hsv: (f32, f32, f32),
    pub(super) scale: f32,
    /// Its real glass (app/glass.rs).
    pub(super) lens: Option<super::glass::WindowLens>,
}

/// Display names for the widget cards. Pure.
fn card_name(id: CellId) -> String {
    match id {
        CellId::Clock(0) => "Day clock".to_owned(),
        CellId::Clock(i) => format!("Text clock {}", i + 1),
        CellId::Widget(k) => k.name().to_owned(),
    }
}

fn look(settings: &Settings, id: CellId) -> Option<&TextClock> {
    match id {
        CellId::Clock(i) => settings.clocks.get(i),
        CellId::Widget(k) => settings
            .widgets
            .iter()
            .find(|w| w.kind == k)
            .map(|w| &w.look),
    }
}

/// The colour a look shows, as HSV, and whether it follows the theme accent. Pure.
fn look_hsv(look: Option<&TextClock>, accent: (u8, u8, u8)) -> ((f32, f32, f32), bool) {
    match look.and_then(|l| l.lines.first()).map(|l| l.paint) {
        Some(Paint::Fixed(c)) => (cw::rgb_to_hsv(c.r, c.g, c.b), false),
        Some(Paint::Accent) => (cw::rgb_to_hsv(accent.0, accent.1, accent.2), true),
        None => ((0.0, 0.0, 1.0), false),
    }
}

/// What the Widgets page shows for a look; a text clock also shows its spacing. Pure.
fn cell_look(look: &TextClock, on: bool, text_clock: bool) -> CellLook {
    CellLook {
        letter_gap: text_clock.then(|| look.letter_gap_dip()),
        line_spacing: look.line_spacing,
        on,
        size: look.scale,
        style: PLATES.iter().position(|p| *p == look.plate).unwrap_or(0),
        opacity: look.plate_opacity,
        locked: look.locked,
        hour12: textclock::is_12h(look),
        clock: None,
        stats: None,
        photo: None,
    }
}

/// One wheel message on the grouped card: the new scroll (rows, within 0..=`max`) and the
/// delta carried to the next message. Wheel down (negative delta) scrolls down. Pure.
fn wheel_scroll(scroll: usize, acc: i32, delta: i16, max: usize) -> (usize, i32) {
    let acc = acc - i32::from(delta);
    let rows = acc / 120;
    let acc = acc - rows * 120;
    let next = (scroll as i64 + i64::from(rows)).clamp(0, max as i64) as usize;
    // At either end the leftover is dropped, so a reversal answers at once.
    let acc = if (next == 0 && acc < 0) || (next == max && acc > 0) {
        0
    } else {
        acc
    };
    (next, acc)
}

fn point(lparam: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / scale, y / scale)
}

impl App {
    pub(super) fn is_settings(&self, hwnd: HWND) -> bool {
        self.settings_win
            .as_ref()
            .is_some_and(|s| s.window.hwnd() == hwnd)
    }

    /// Glass is allowed by Windows and not turned off in Settings.
    pub(super) fn glass_on(&self) -> bool {
        self.sys.glass_allowed() && !self.settings.reduce_transparency
    }

    /// Windows animations are on and Reduce motion is off.
    pub(super) fn motion_on(&self) -> bool {
        self.sys.animations && !self.settings.reduce_motion
    }

    fn theme_accent(&self) -> (u8, u8, u8) {
        let a = THEMES[self.theme].accent;
        (a.r, a.g, a.b)
    }

    fn card_infos(&self) -> Vec<CardInfo> {
        let clocks = self
            .settings
            .clocks
            .iter()
            .enumerate()
            .map(|(i, c)| (CellId::Clock(i), c.enabled));
        let kinds = KINDS.iter().map(|&k| (CellId::Widget(k), self.pinned(k)));
        clocks
            .chain(kinds)
            .take(crate::render::settings_view::MAX_CARDS)
            .map(|(id, on)| CardInfo {
                id,
                name: card_name(id),
                on,
            })
            .collect()
    }

    /// The gear in the card's strip (pointer, or the demo through the same click mapping).
    pub(super) fn gear_click(&mut self) {
        log!("settings: gear");
        self.settings_open();
    }

    /// Opens the Settings window, or brings the open one to the front.
    pub(super) fn settings_open(&mut self) {
        if let Some(sw) = &self.settings_win {
            window::focus_settings(&sw.window);
            log!("settings: window focused");
            return;
        }
        let area = monitor::work_layout(self.settings.monitor_pick());
        let s = area.scale;
        let (w, h) = ((WIN_W * s).round() as i32, (WIN_H * s).round() as i32);
        let x = area.x + (area.width - w).max(0) / 2;
        let y = area.y + (area.height - h).max(0) / 2;
        let glass = self.glass_on();
        let (hc, theme) = (self.sys.high_contrast, self.theme);
        let created = window::create_settings_window::<App>(x, y, w, h).and_then(|win| {
            let mut view = SettingsView::new(
                &self._core.compositor,
                &win,
                &self.shaper,
                self.scene.noise_brush(),
                s,
                self.theme,
                glass,
            )?;
            if hc {
                view.set_high_contrast(true);
                view.set_theme(theme, glass)?;
            }
            Ok((win, view))
        });
        let (win, view) = match created {
            Ok(v) => v,
            Err(e) => {
                log!("settings: window failed {:?}", e.code());
                return;
            }
        };
        // SAFETY: `self` is the sink the message loop runs; the window is a field of `self`
        // and detaches itself when dropped.
        unsafe { win.attach_late::<App>(self as *mut App) };
        let selected = self.card_infos().first().map(|c| c.id);
        let (hsv, _) = look_hsv(
            selected.and_then(|id| look(&self.settings, id)),
            self.theme_accent(),
        );
        self.settings_win = Some(SettingsWin {
            view,
            window: win,
            tab: Category::Appearance,
            query: String::new(),
            focus: Focus::Search,
            edit: Edit::default(),
            reset_armed: false,
            shown: None,
            drag: None,
            scroll: 0,
            wheel_acc: 0,
            launcher: false,
            phones: false,
            selected,
            hsv,
            scale: s,
            lens: None,
        });
        self.lens_sync();
        self.settings_show_tab(Category::Appearance);
        if let Some(sw) = &self.settings_win {
            window::focus_settings(&sw.window);
        }
        // Windows may keep the desktop in front.
        self.on_desktop_timer();
        log!("settings: window opened");
    }

    /// Opens the window (or focuses it) on `tab`.
    pub(super) fn settings_open_tab(&mut self, tab: Category) {
        self.settings_open();
        if self.settings_win.as_ref().is_some_and(|s| s.tab != tab) {
            self.settings_intent(SettingsIntent::Tab(tab), (0.0, 0.0));
        }
    }

    /// Opens (or focuses) the window on the Widgets tab with cell `id` picked (a double-click
    /// on a desktop widget, the demo).
    pub(super) fn settings_open_cell(&mut self, id: CellId) {
        self.settings_open_tab(Category::Widgets);
        self.settings_select(id);
    }

    /// Cell `id` was resized outside the window (the wheel over an unlocked widget): the Size
    /// slider follows when that cell is the one picked and no slider drag is running.
    pub(super) fn settings_widget_scaled(&mut self, id: CellId) {
        let scale = look(&self.settings, id).map(|l| l.scale);
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        if sw.selected != Some(id) || sw.drag.is_some() {
            return;
        }
        if let Some(v) = scale {
            if let Err(e) = sw.view.set_knob_live(&self.shaper, Knob::Size, v) {
                log!("settings: size sync {:?}", e.code());
            }
        }
    }

    /// The demo's drag of slider `k` on the picked cell, as the pointer makes it: press on
    /// the knob, move to `to`'s place on the track, release.
    pub(super) fn demo_settings_knob(&mut self, k: Knob, to: f32) {
        let Some((t, from)) = self.settings_win.as_ref().and_then(|s| {
            let id = s.selected?;
            let l = look(&self.settings, id)?;
            let from = match k {
                Knob::Size => l.scale,
                Knob::LetterGap => l.letter_gap_dip(),
                Knob::LineSpacing => l.line_spacing,
            };
            Some((s.view.layout().knob_track(k)?, from))
        }) else {
            log!("settings: demo {} slider not shown", k.name());
            return;
        };
        let press = (knob_x(k, t, from), t.y);
        let hit = self
            .settings_win
            .as_ref()
            .and_then(|s| intent_at(press, s.view.layout()));
        if hit == Some(SettingsIntent::KnobPress(k)) {
            self.settings_intent(SettingsIntent::KnobPress(k), press);
            self.settings_drag_to(((press.0 + knob_x(k, t, to)) * 0.5, t.y));
            self.settings_drag_to((knob_x(k, t, to), t.y));
            self.settings_drag_end(true);
        }
    }

    /// The demo's wheel over the grouped card: `notches` down (negative: up), as
    /// WM_MOUSEWHEEL brings them.
    pub(super) fn demo_settings_scroll(&mut self, notches: i32) {
        let Some(at) = self
            .settings_win
            .as_ref()
            .and_then(|s| s.view.layout().detail)
            .map(|r| r.center())
        else {
            return;
        };
        for _ in 0..notches.unsigned_abs() {
            self.settings_wheel(if notches > 0 { -120 } else { 120 }, at);
        }
    }

    /// The wheel over the Settings window (`p` in window DIP): over the Widgets page's
    /// grouped card it scrolls the rows, one per 120 of delta (partial deltas add up).
    fn settings_wheel(&mut self, delta: i16, p: (f32, f32)) {
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        let layout = sw.view.layout();
        if !layout.detail.is_some_and(|r| r.contains(p)) {
            return;
        }
        let (scroll, acc) = wheel_scroll(sw.scroll, sw.wheel_acc, delta, layout.detail_max);
        sw.wheel_acc = acc;
        if scroll != sw.scroll {
            sw.scroll = scroll;
            log!("settings: detail scroll {scroll}");
            self.settings_refresh();
        }
    }

    /// The card the open window has picked (the demo logs it).
    pub(super) fn settings_selected(&self) -> Option<CellId> {
        self.settings_win.as_ref().and_then(|s| s.selected)
    }

    /// Opens the window on a field's page with that field taking the keys (the Deck tab's
    /// address tile, the demo).
    pub(super) fn settings_open_field(&mut self, f: TextField) {
        self.settings_open_tab(field_tab(f));
        self.settings_intent(SettingsIntent::Focus(f), (0.0, 0.0));
    }

    /// Closes the window and releases everything it held. A field being typed in is
    /// committed, as a click elsewhere would.
    pub(super) fn settings_close(&mut self) {
        let Some(sw) = self.settings_win.take() else {
            return;
        };
        let dragging = sw.drag.is_some();
        if dragging {
            window::release_capture();
        }
        let typed = match focus_step(sw.focus, FocusEvent::Click(None)).1 {
            FieldEnd::Commit(f) => Some((f, sw.edit.text().to_owned())),
            _ => None,
        };
        let SettingsWin {
            view, window, lens, ..
        } = sw;
        // The content goes before its window.
        drop(view);
        drop(window);
        if let Some(l) = lens {
            self.window_lens_drop(l);
        }
        if dragging {
            self.widget_save(true);
        }
        if let Some((f, text)) = typed {
            self.settings_commit(f, &text);
        }
        // Shaped text, path geometries and composition proxies went: give the pages back.
        self.worker.send(Job::TrimWorkingSet);
        log!("settings: window closed");
    }

    /// The theme or the transparency fallback changed: recolour the open window.
    pub(super) fn settings_retheme(&mut self) {
        let glass = self.glass_on();
        let theme = self.theme;
        let hc = self.sys.high_contrast;
        if let Some(sw) = self.settings_win.as_mut() {
            sw.view.set_high_contrast(hc);
            if let Err(e) = sw.view.set_theme(theme, glass) {
                log!("settings: theme {:?}", e.code());
            }
        }
        self.window_lens_retheme();
        self.dock_lens_look();
    }

    /// Settings › Desktop: the taskbar and the wallpaper.
    fn desktop_rows(&self) -> Vec<Row> {
        let st = &self.settings;
        let own = st.wallpaper.is_empty();
        let mut rows = vec![
            row(
                "Pilox taskbar",
                "A glass dock takes the place of the Windows taskbar.",
                Control::Switch(Switch::TaskbarNotch, st.taskbar_notch),
            ),
            row(
                "Auto-hide the Pilox taskbar",
                if st.dock_autohide {
                    "It slides away, and comes back at the bottom edge."
                } else {
                    "Off: it only makes room when a window needs its place."
                },
                Control::Switch(Switch::DockAutohide, st.dock_autohide),
            ),
            row(
                "Wallpaper",
                self.wallpaper_note(),
                button(Button::Wallpaper, if own { "Choose" } else { "Change" }),
            ),
        ];
        if !own {
            rows.push(row(
                "Your own wallpaper",
                "The one from before comes back.",
                button(Button::WallpaperOff, "Bring back"),
            ));
        }
        rows
    }

    /// The Calls page's hotkeys: the switch, then what each pair does and its keys.
    fn hotkey_rows(&self) -> Vec<Row> {
        use crate::platform::hotkeys::{HIDE, MIC, OPEN, PICK, PLAY, SNIP};
        let pair = |a, b| Control::Value(hotkey_pair(self.hotkeys.text(a), self.hotkeys.text(b)));
        vec![
            row(
                "Global hotkeys",
                "They work in every app. Off: Pilox takes no keys.",
                Control::Switch(Switch::GlobalHotkeys, self.settings.global_hotkeys),
            ),
            row("Island", "Open or close it, hide it.", pair(OPEN, HIDE)),
            row("Play / mic", "Media, microphone mute.", pair(PLAY, MIC)),
            row(
                "Snip / colour",
                "Copy an area, pick a colour.",
                pair(SNIP, PICK),
            ),
        ]
    }

    /// What `tab` shows, from the app's state.
    fn settings_page_data(&self, tab: Category) -> PageData {
        let st = &self.settings;
        let sw = self.settings_win.as_ref();
        let mut d = PageData::default();
        match tab {
            Category::Appearance => {
                d.reduce_transparency = st.reduce_transparency;
                d.reduce_motion = st.reduce_motion;
                d.system_solid = (!self.sys.glass_allowed()).then(|| self.sys.glass_label());
            }
            Category::Widgets => {
                d.cards = self.card_infos();
                d.selected = sw.and_then(|s| s.selected);
                d.cell = d.selected.map(|id| {
                    let on = d.cards.iter().any(|c| c.id == id && c.on);
                    let text = matches!(id, CellId::Clock(_));
                    let mut cl = match (look(st, id), id) {
                        (Some(l), _) => cell_look(l, on, text),
                        // A kind never pinned shows its defaults; the first edit adds it.
                        (None, CellId::Widget(k)) => {
                            cell_look(&cells::Widget::new(k).look, on, text)
                        }
                        (None, CellId::Clock(_)) => cell_look(&TextClock::default(), on, text),
                    };
                    if id == CellId::Widget(cells::Kind::Stats) {
                        cl.stats = Some(self.stats_view().index());
                    }
                    if id == CellId::Widget(cells::Kind::Photo) {
                        cl.photo = Some(crate::render::settings_view::PhotoLook {
                            every: cells::photo_every_index(st.photo_every_min),
                            badge: st.photo_badge,
                        });
                    }
                    if id == CellId::Widget(cells::Kind::Clock) {
                        let fresh = cells::Widget::new(cells::Kind::Clock);
                        let w = st
                            .widgets
                            .iter()
                            .find(|w| w.kind == cells::Kind::Clock)
                            .unwrap_or(&fresh);
                        cl.clock =
                            Some(crate::render::settings_view::ClockLook { analog: w.analog });
                        // The analog dial shows no 12/24 h choice.
                        if w.analog {
                            cl.hour12 = None;
                        }
                    }
                    cl
                });
                d.detail_scroll = sw.map_or(0, |s| s.scroll);
            }
            Category::General => {
                let armed = sw.is_some_and(|s| s.reset_armed);
                d.sections = vec![
                    Section {
                        title: "Startup",
                        note: "How Pilox starts.",
                        rows: vec![
                            row(
                                "Start with Windows",
                                "Pilox starts when you sign in.",
                                Control::Switch(Switch::Autostart, self.autostart_on),
                            ),
                            row(
                                "First-run tips",
                                "The three tips from the first start.",
                                button(Button::Tips, "Show again"),
                            ),
                        ],
                    },
                    Section {
                        title: "Your data",
                        note: "Everything stays on this PC.",
                        rows: vec![
                            row(
                                "Export settings",
                                "To Documents\\Pilox\\pilox-settings.json.",
                                button(Button::Export, "Export"),
                            ),
                            row(
                                "Import settings",
                                "From Documents\\Pilox\\pilox-settings.json.",
                                button(Button::Import, "Import"),
                            ),
                            row(
                                "Data folder",
                                "Settings, clipboard history, shelf and logs.",
                                button(Button::DataFolder, "Open"),
                            ),
                            row(
                                "Reset defaults",
                                "Every setting back to the start. Your phone's apps and your sites stay.",
                                button(
                                    Button::Reset,
                                    if armed {
                                        "Click again to confirm"
                                    } else {
                                        "Reset"
                                    },
                                ),
                            ),
                        ],
                    },
                ];
            }
            Category::Island => {
                let pick = st.monitor_pick();
                d.sections = vec![
                    Section {
                        title: "Placement",
                        note: "Where the island sits, and when it shows.",
                        rows: vec![
                            row(
                                "Mode",
                                "Notch on the screen edge, or floating below it.",
                                Control::Segmented(
                                    SegRow::Mode,
                                    usize::from(self.mode == Mode::Floating),
                                ),
                            ),
                            row(
                                "Visibility",
                                "When the island is on screen.",
                                Control::Segmented(
                                    SegRow::Visibility,
                                    st.island_visibility.index(),
                                ),
                            ),
                            row(
                                "Monitor",
                                "The display the island and the widgets use.",
                                button(Button::Monitor, monitor_label(pick)),
                            ),
                        ],
                    },
                    Section {
                        title: "Look",
                        note: "The glass, the pet, and what screenshots show.",
                        rows: vec![
                            row(
                                "Real Liquid Glass",
                                "Bends what is behind the island and Clear widgets. Screenshots leave the island out.",
                                Control::Switch(Switch::RealGlass, st.real_glass),
                            ),
                            row(
                                "Mochi companion",
                                "The pill becomes a small friend that reacts to music, agents and recording.",
                                Control::Switch(Switch::Mochi, st.mochi),
                            ),
                            row(
                                "Hide from screen capture",
                                "Screenshots, recordings and shares leave the island out.",
                                Control::Switch(Switch::HideFromCapture, st.exclude_from_capture),
                            ),
                        ],
                    },
                ];
            }
            Category::Panels => {
                let w = &st.weather;
                let place = self.weather_place_text();
                let mut sections = vec![
                    Section {
                        title: "Island panels",
                        note: "What uses the internet stays off until you turn it on.",
                        rows: vec![
                            row(
                                "Lyrics",
                                "From lrclib.net. Sends the artist, the title and the length.",
                                Control::Switch(Switch::Lyrics, st.lyrics),
                            ),
                            row(
                                "Live lyrics",
                                "The line in the pill; turns Lyrics on. \u{2212} / + shifts it.",
                                Control::SwitchStepper(
                                    Switch::LiveLyrics,
                                    st.live_lyrics,
                                    Stepper::LyricOffset,
                                    settings::lyric_offset_label(st.lyric_offset_ms),
                                ),
                            ),
                            row(
                                "Clipboard history",
                                "Keeps what you copy, on this PC only.",
                                Control::Switch(Switch::ClipHistory, st.clip_on()),
                            ),
                            row(
                                "Clipboard as a list",
                                "Rows instead of a row of cards.",
                                Control::Switch(Switch::ClipList, st.clip_list),
                            ),
                        ],
                    },
                    Section {
                        title: "Weather",
                        note: "Forecasts from open-meteo.com for one place.",
                        rows: vec![
                            row(
                                "Weather",
                                "Off: nothing is sent.",
                                Control::Switch(Switch::Weather, w.enabled),
                            ),
                            row(
                                "Place",
                                "For example: Paris, 48.86, 2.35",
                                Control::Field(TextField::Place, place),
                            ),
                        ],
                    },
                ];
                if card::notifications() {
                    sections[0].rows.push(row(
                        "Notifications",
                        "Windows' notifications, in the island's own tab.",
                        Control::Value(self.modules.notifications.availability.label().to_owned()),
                    ));
                }
                d.sections = sections;
            }
            Category::Desktop => {
                d.sections = vec![Section {
                    title: "Windows",
                    note: "What Pilox can take over, and gives back as it was.",
                    rows: self.desktop_rows(),
                }];
            }
            Category::Calls => {
                let label = if st.calendar.link.is_empty() {
                    "Paste link"
                } else {
                    "Remove"
                };
                let calendar = Section {
                    title: "Calendar",
                    note:
                        "A pop-up with a Join button before a meeting. Pilox contacts only that address.",
                    rows: vec![row(
                        "Calendar link",
                        self.calendar_status(),
                        Control::Button(Button::CalendarLink, label.to_owned()),
                    )],
                };
                d.sections = vec![
                    calendar,
                    Section {
                        title: "Hotkeys",
                        note: "\"In use\" means that another app already has that combination.",
                        rows: self.hotkey_rows(),
                    },
                ];
            }
            Category::Streaming => {
                let c = &st.creator;
                let chat = if c.chat_url.is_empty() {
                    "Not set".to_owned()
                } else {
                    c.chat_url.clone()
                };
                d.sections = vec![
                    Section {
                        title: "Recording",
                        note: "Pilox's own screen recording.",
                        rows: vec![row(
                            "Record system audio",
                            "What the PC plays goes into the video's sound track.",
                            Control::Switch(Switch::RecordAudio, st.record_audio),
                        )],
                    },
                    Section {
                        title: "OBS",
                        note: "For streamers. Pilox connects only to OBS on this PC.",
                        rows: vec![
                            row(
                                "OBS link",
                                "Shows REC and LIVE on the island; the Stream tab controls OBS.",
                                Control::Switch(Switch::Creator, c.enabled),
                            ),
                            row(
                                "OBS port",
                                "Where Pilox looks for OBS on this PC.",
                                Control::Value(format!("localhost:{}", c.obs_port)),
                            ),
                            row(
                                "OBS password",
                                "In OBS: Tools \u{203A} WebSocket Server Settings.",
                                Control::Field(
                                    TextField::ObsPassword,
                                    secret_shown(&c.obs_password),
                                ),
                            ),
                            row(
                                "Chat address",
                                "Set from the Stream tab's chat tile.",
                                Control::Value(chat),
                            ),
                        ],
                    },
                ];
            }
            Category::Remote => {
                if sw.is_some_and(|s| s.launcher) {
                    d.launcher = Some(LauncherData {
                        names: st.launcher.iter().map(|l| l.name.clone()).collect(),
                        quick: self
                            .launcher_quick()
                            .iter()
                            .map(|l| l.name.clone())
                            .collect(),
                        picking: self.modules.deck.picking,
                    });
                    d.detail_scroll = sw.map_or(0, |s| s.scroll);
                    return d;
                }
                if sw.is_some_and(|s| s.phones) {
                    d.phones = Some(self.deck_phones());
                    d.detail_scroll = sw.map_or(0, |s| s.scroll);
                    return d;
                }
                d.remote = Some(self.remote_data());
                let typed = crate::modules::deck::parse_bind_address(&st.deck.address)
                    .filter(|a| !a.is_loopback())
                    .map(|a| a.to_string())
                    .unwrap_or_default();
                d.sections = vec![Section {
                    title: "",
                    note: "",
                    rows: vec![
                        row(
                            "Turn off when idle",
                            "After 10 minutes without a phone.",
                            Control::Switch(Switch::RemoteAutoOff, st.deck.auto_off),
                        ),
                        row(
                            "Allow screen mirroring",
                            "Your phone can view this screen.",
                            Control::Switch(Switch::RemoteMirror, st.deck.allow_mirror),
                        ),
                        row(
                            "Fixed address",
                            "Optional. Used instead of the automatic one.",
                            Control::Field(TextField::DeckAddress, typed),
                        ),
                        Row {
                            title: format!("Pinned apps \u{00B7} {}", st.launcher.len()).into(),
                            note: "Apps your phone opens.".into(),
                            control: button(Button::LauncherEdit, "Edit \u{203A}"),
                        },
                        send_row(
                            self.modules.deck.offers.len(),
                            self.modules.deck.offer_picking,
                        ),
                    ],
                }];
            }
            Category::Gaming => {
                d.sections = vec![Section {
                    title: "Full-screen games",
                    note: self.game_note(),
                    rows: vec![row(
                        "Game mode",
                        "Strip: frame rate and PC load in the pill.",
                        Control::Segmented(SegRow::GameMode, self.game_setting().index()),
                    )],
                }];
            }
            Category::Agents => {
                let a = &self.modules.agents;
                let rows = agent_rows(a.setup.as_ref(), a.setup_busy, self.opts.demo.is_some());
                let mut list: Vec<Row> = rows
                    .iter()
                    .enumerate()
                    .map(|(i, r)| Row {
                        title: r.name.into(),
                        note: r.status.to_owned(),
                        control: match r.button {
                            Some(label) => button(Button::Agent(i), label),
                            None => Control::Value(String::new()),
                        },
                    })
                    .collect();
                let log_file = st.agents.log_file.trim();
                if !log_file.is_empty() {
                    list.push(row(
                        "Log file",
                        "Pilox also follows the agents that write here.",
                        Control::Value(log_file.to_owned()),
                    ));
                }
                d.sections = vec![Section {
                    title: "Agents",
                    note: "Connect lets Pilox see what the agent is doing. It adds a line to the agent's settings.",
                    rows: list,
                }];
            }
        }
        d
    }

    /// Shows `tab` (a click in the sidebar, the demo, a field's page).
    fn settings_show_tab(&mut self, tab: Category) {
        if let Some(sw) = self.settings_win.as_mut() {
            sw.tab = tab;
            sw.scroll = 0;
            sw.wheel_acc = 0;
            sw.launcher = false;
            sw.phones = false;
        }
        self.settings_note = None;
        let data = self.settings_page_data(tab);
        self.settings_build(tab, data);
        log!("settings: tab {}", tab.name());
        match tab {
            // Each agent's hook state, read on T2 (never in a demo).
            Category::Agents => self.agents_tab_opened(),
            Category::Gaming => self.probe_fps_once(),
            Category::Remote => self.remote_tab_opened(),
            _ => {}
        }
    }

    /// Rebuilds the page from `data`, then puts back what lives outside it: the wheel's
    /// colour, the focused field's typing and the note.
    fn settings_build(&mut self, tab: Category, data: PageData) {
        let accent = self.theme_accent();
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        if let Err(e) = sw.view.show_page(&self.shaper, tab, &data) {
            log!("settings: page {:?} failed {:?}", tab, e.code());
            return;
        }
        sw.shown = Some(data);
        if let Some(id) = sw.selected.filter(|_| tab == Category::Widgets) {
            let follows = look_hsv(look(&self.settings, id), accent).1;
            let r = sw
                .view
                .set_color(&self.shaper, &card_name(id), sw.hsv, follows);
            if let Err(e) = r {
                log!("settings: colour {:?}", e.code());
            }
        }
        self.settings_draw_field();
        self.settings_draw_note();
    }

    /// The app's state changed: the page on screen is rebuilt when what it shows changed.
    pub(super) fn settings_refresh(&mut self) {
        let Some(tab) = self.settings_win.as_ref().map(|s| s.tab) else {
            return;
        };
        let data = self.settings_page_data(tab);
        let same = self
            .settings_win
            .as_ref()
            .is_some_and(|s| s.shown.as_ref() == Some(&data));
        if same {
            self.settings_draw_note();
        } else {
            self.settings_build(tab, data);
        }
    }

    fn settings_draw_note(&mut self) {
        if let Some(sw) = self.settings_win.as_mut() {
            let lasting = if sw.tab == Category::Remote {
                REMOTE_NOTE
            } else {
                ""
            };
            let note = self.settings_note.as_deref().unwrap_or(lasting);
            if let Err(e) = sw.view.set_note(&self.shaper, note) {
                log!("settings: note {:?}", e.code());
            }
        }
    }

    /// The focused field shows what is typed with its caret.
    fn settings_draw_field(&mut self) {
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        if let Focus::Field(f) = sw.focus {
            let text = if f.secret() {
                sw.edit.dots_with_caret()
            } else {
                sw.edit.with_caret()
            };
            if let Err(e) = sw.view.set_field(&self.shaper, f, &text, true) {
                log!("settings: field {:?}", e.code());
            }
        }
    }

    /// One window message for the Settings window. Returns false for messages it leaves to
    /// the default procedure.
    pub(super) fn settings_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        let Some(scale) = self.settings_win.as_ref().map(|s| s.scale) else {
            return false;
        };
        match msg {
            WM_LBUTTONDOWN => {
                let p = point(lparam, scale);
                let intent = self
                    .settings_win
                    .as_ref()
                    .and_then(|s| intent_at(p, s.view.layout()));
                match intent {
                    Some(i) => self.settings_intent(i, p),
                    None => self.settings_click_nothing(),
                }
            }
            WM_MOUSEMOVE => self.settings_drag_to(point(lparam, scale)),
            WM_MOUSEWHEEL => {
                // Screen coordinates; a wheel during a drag would rebuild the page under it.
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                let screen = (
                    (lparam.0 & 0xFFFF) as i16 as i32,
                    ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                );
                let Some(sw) = self.settings_win.as_ref().filter(|s| s.drag.is_none()) else {
                    return true;
                };
                let Some((x, y)) = window::screen_to_client(&sw.window, screen) else {
                    return false;
                };
                self.settings_wheel(delta, (x as f32 / scale, y as f32 / scale));
            }
            WM_LBUTTONUP => self.settings_drag_end(true),
            WM_CAPTURECHANGED => self.settings_drag_end(false),
            WM_KEYDOWN => match key_event(wparam.0 as u16) {
                Some(ev) => return self.settings_text(ev),
                None => return false,
            },
            // Ctrl+V: what OBS made up is pasted, not typed.
            WM_CHAR if wparam.0 == 0x16 => return self.settings_paste(),
            WM_CHAR => match char::from_u32(wparam.0 as u32).filter(|c| !c.is_control()) {
                Some(c) => return self.settings_text(TextEvent::Char(c)),
                None => return false,
            },
            WM_CLOSE => self.settings_close(),
            WM_MOVE => {
                self.window_lens_moved();
                return false;
            }
            _ => return false,
        }
        true
    }

    /// A key for whoever owns the keys: the focused field, or the sidebar search (Esc with
    /// an empty search closes the window). Returns false for keys nobody uses. The demo
    /// types through here too.
    pub(super) fn settings_text(&mut self, ev: TextEvent) -> bool {
        let Some(sw) = self.settings_win.as_mut() else {
            return false;
        };
        match (sw.focus, ev) {
            (Focus::Field(_), TextEvent::Enter) => self.settings_focus(FocusEvent::Enter),
            (Focus::Field(_), TextEvent::Escape) => self.settings_focus(FocusEvent::Escape),
            (Focus::Field(_), e) => {
                if sw.edit.apply(e) == Outcome::Changed {
                    self.settings_draw_field();
                }
            }
            (Focus::Search, TextEvent::Escape) => {
                if sw.query.is_empty() {
                    self.settings_close();
                } else {
                    self.settings_query(|q| q.clear());
                }
            }
            (Focus::Search, TextEvent::Backspace) => self.settings_query(|q| {
                q.pop();
            }),
            (Focus::Search, TextEvent::Char(c)) => self.settings_query(|q| {
                if q.chars().count() < MAX_QUERY {
                    q.push(c);
                }
            }),
            (Focus::Search, _) => return false,
        }
        true
    }

    /// Ctrl+V in a focused field: the clipboard's first line goes in at the caret.
    fn settings_paste(&mut self) -> bool {
        use crate::platform::clipread::{paste_text, TextRead};
        let focus = self.settings_win.as_ref().map(|s| s.focus);
        if !matches!(focus, Some(Focus::Field(_))) {
            return false;
        }
        let TextRead::Text(text) = paste_text(self.proxy.hwnd()) else {
            return true;
        };
        if let Some(sw) = self.settings_win.as_mut() {
            for c in crate::edit::pasted(&text) {
                sw.edit.apply(TextEvent::Char(c));
            }
        }
        self.settings_draw_field();
        true
    }

    fn settings_query(&mut self, edit: impl FnOnce(&mut String)) {
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        edit(&mut sw.query);
        if let Err(e) = sw.view.set_query(&self.shaper, &sw.query) {
            log!("settings: search {:?}", e.code());
        }
    }

    /// Moves the keys (`focus_step`) and commits or cancels the field that loses them.
    fn settings_focus(&mut self, ev: FocusEvent) {
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        let (next, end) = focus_step(sw.focus, ev);
        if next == sw.focus {
            return;
        }
        let typed = sw.edit.text().to_owned();
        sw.edit.clear();
        sw.focus = next;
        match end {
            FieldEnd::Commit(f) => self.settings_commit(f, &typed),
            FieldEnd::Cancel(f) => {
                log!("settings: field {:?} cancelled", field_of(f));
                self.settings_unfocus(f);
            }
            FieldEnd::Keep => {}
        }
        if let Focus::Field(f) = next {
            log!("settings: field {:?} focused", field_of(f));
            self.settings_draw_field();
        }
    }

    /// Saves a field through the shared validation; refused text shows a note and nothing
    /// is saved. An untouched field (nothing typed) keeps its value.
    fn settings_commit(&mut self, f: TextField, text: &str) {
        if !text.trim().is_empty() {
            let field = field_of(f);
            self.settings_note = if self.field_commit(field, text) {
                None
            } else {
                Some(field.refusal().to_owned())
            };
        }
        self.settings_unfocus(f);
        self.settings_refresh();
    }

    /// A field lost the keys: it shows its saved value again.
    fn settings_unfocus(&mut self, f: TextField) {
        let value = match f {
            TextField::Place => self.weather_place_text(),
            TextField::DeckAddress => self.settings.deck.address.clone(),
            TextField::ObsPassword => secret_shown(&self.settings.creator.obs_password),
        };
        if let Some(sw) = self.settings_win.as_mut() {
            if let Err(e) = sw.view.set_field(&self.shaper, f, &value, false) {
                log!("settings: field {:?}", e.code());
            }
        }
    }

    /// A button-down on nothing clickable: a field being typed in commits, Reset disarms.
    fn settings_click_nothing(&mut self) {
        self.settings_focus(FocusEvent::Click(None));
        self.settings_disarm();
    }

    fn settings_disarm(&mut self) {
        let was = self
            .settings_win
            .as_mut()
            .is_some_and(|s| std::mem::replace(&mut s.reset_armed, false));
        if was {
            log!("settings: reset disarmed");
            self.settings_refresh();
        }
    }

    /// Runs one intent (from a click or the demo). `p` is the pointer (window DIP) for
    /// presses that start a drag. Every intent is a click somewhere: a field being typed in
    /// commits unless the click is on that field, and Reset disarms unless it is pressed.
    pub(super) fn settings_intent(&mut self, i: SettingsIntent, p: (f32, f32)) {
        let on_field = match i {
            SettingsIntent::Focus(f) => Some(f),
            _ => None,
        };
        self.settings_focus(FocusEvent::Click(on_field));
        if i != SettingsIntent::Press(Button::Reset) {
            self.settings_disarm();
        }
        let persist = self.opts.demo.is_none();
        match i {
            SettingsIntent::Close => self.settings_close(),
            SettingsIntent::Tab(t) => self.settings_show_tab(t),
            SettingsIntent::Theme(t) => {
                log!("settings: theme {}", THEMES[t.min(THEMES.len() - 1)].id);
                self.set_theme(t, persist);
            }
            SettingsIntent::Toggle(which) => self.settings_toggle(which, persist),
            SettingsIntent::Press(b) => self.settings_press(b, persist),
            SettingsIntent::Search | SettingsIntent::Focus(_) => {}
            SettingsIntent::SelectWidget(id) => self.settings_select(id),
            SettingsIntent::ToggleWidget(id) => self.settings_toggle_widget(id),
            SettingsIntent::Segment(Seg::Visibility(i)) => {
                let v = crate::intent::reveal::IslandVisibility::from_index(i);
                self.settings.island_visibility = v;
                log!("settings: island visibility={}", v.id());
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            SettingsIntent::Segment(Seg::Mode(i)) => {
                let next = if i == 0 { Mode::Notch } else { Mode::Floating };
                log!("settings: mode {next:?}");
                self.set_mode(next, persist);
            }
            SettingsIntent::Segment(Seg::GameMode(i)) => {
                let all = crate::modules::game::GameSetting::ALL;
                self.set_game_mode(all[i.min(all.len() - 1)]);
            }
            SettingsIntent::Segment(seg) => {
                if let Some(id) = self.settings_win.as_ref().and_then(|s| s.selected) {
                    let cmd = match seg {
                        Seg::Style(i) => Command::Plate(PLATES[i.min(PLATES.len() - 1)]),
                        Seg::Hours(i) => Command::Hour12(i == 0),
                        Seg::Visibility(_) | Seg::Mode(_) | Seg::GameMode(_) => return,
                        Seg::Face(i) => {
                            self.clock_face(i == 0);
                            self.settings_refresh();
                            return;
                        }
                        Seg::StatsView(i) => {
                            self.set_stats_view(cells::StatsView::from_index(i));
                            self.widget_save(true);
                            self.settings_refresh();
                            return;
                        }
                        Seg::PhotoEvery(i) => {
                            self.set_photo_every(i);
                            self.widget_save(true);
                            self.settings_refresh();
                            return;
                        }
                    };
                    log!("settings: widget {id:?} {cmd:?}");
                    self.widget_customise(id, cmd, true);
                    self.settings_refresh();
                }
            }
            SettingsIntent::WheelPress
            | SettingsIntent::SliderPress
            | SettingsIntent::OpacityPress
            | SettingsIntent::KnobPress(_) => {
                let drag = match i {
                    SettingsIntent::WheelPress => Drag::Wheel,
                    SettingsIntent::SliderPress => Drag::Slider,
                    SettingsIntent::KnobPress(k) => Drag::Knob(k),
                    _ => Drag::Opacity,
                };
                if let Some(sw) = self.settings_win.as_mut() {
                    sw.drag = Some(drag);
                    window::set_capture(&sw.window);
                }
                self.settings_drag_to(p);
            }
            SettingsIntent::UseAccent => self.settings_use_accent(),
        }
    }

    fn settings_toggle(&mut self, which: Switch, persist: bool) {
        match which {
            Switch::ReduceTransparency | Switch::ReduceMotion => {
                let on = if which == Switch::ReduceMotion {
                    self.settings.reduce_motion = !self.settings.reduce_motion;
                    self.apply_motion();
                    self.settings.reduce_motion
                } else {
                    self.settings.reduce_transparency = !self.settings.reduce_transparency;
                    self.settings.reduce_transparency
                };
                log!("settings: {which:?}={on}");
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Switch::RealGlass => {
                self.settings.real_glass = !self.settings.real_glass;
                log!("settings: real glass={}", self.settings.real_glass);
                self.lens_failed = None;
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Switch::Autostart => self.autostart_toggle(),
            Switch::TaskbarNotch => {
                let on = !self.settings.taskbar_notch;
                log!("settings: pilox taskbar={on}");
                self.taskbar_set(on, persist);
            }
            Switch::DockAutohide => {
                self.dock_autohide_set(!self.settings.dock_autohide, persist);
            }
            Switch::HideFromCapture => {
                self.settings.exclude_from_capture = !self.settings.exclude_from_capture;
                log!(
                    "settings: hide from capture={}",
                    self.settings.exclude_from_capture
                );
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Switch::RecordAudio => {
                // Read when the next recording starts; a running one keeps its track.
                self.settings.record_audio = !self.settings.record_audio;
                log!("settings: record audio={}", self.settings.record_audio);
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Switch::GlobalHotkeys => {
                self.settings.global_hotkeys = !self.settings.global_hotkeys;
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Switch::Mochi => {
                self.settings.mochi = !self.settings.mochi;
                log!("settings: mochi={}", self.settings.mochi);
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Switch::Lyrics => {
                // A network egress switch (ARCHITECTURE §9.16): only ever flipped by the user.
                self.settings.lyrics = !self.settings.lyrics;
                // Live Lyrics depends on fetching: it goes off with it.
                self.settings.live_lyrics &= self.settings.lyrics;
                self.media_lyrics_setting(self.settings.lyrics);
                log!("settings: lyrics={}", self.settings.lyrics);
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Switch::LiveLyrics => {
                // Turning it on also turns the fetch switch on: a user flip, shown in the row
                // above, so the egress rule (ARCHITECTURE §9.16) holds.
                self.settings.live_lyrics = !self.settings.live_lyrics;
                if self.settings.live_lyrics && !self.settings.lyrics {
                    self.settings.lyrics = true;
                }
                self.media_lyrics_setting(self.settings.lyrics);
                log!(
                    "settings: live_lyrics={} lyrics={}",
                    self.settings.live_lyrics,
                    self.settings.lyrics
                );
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Switch::ClipHistory => self.clip_history_toggle(),
            Switch::ClipList => self.clip_layout_toggle(),
            Switch::Weather => {
                // A network egress switch (ARCHITECTURE §9.16): only ever flipped by the user.
                let w = &mut self.settings.weather;
                w.enabled = !w.enabled;
                let needs_place = w.enabled && w.place().is_none();
                log!("settings: weather={}", self.settings.weather.enabled);
                if persist {
                    self.worker.send(Job::SaveSettings(self.settings.to_json()));
                }
                self.widget_services();
                self.refresh_widget_texts();
                if needs_place {
                    // On without a place: the forecast needs one, so type it now.
                    self.settings_focus(FocusEvent::Click(Some(TextField::Place)));
                }
            }
            Switch::Creator => self.creator_toggle(),
            Switch::Remote => self.deck_toggle(),
            Switch::RemoteAutoOff => self.deck_toggle_auto_off(persist),
            Switch::RemoteMirror => self.deck_toggle_mirror(persist),
            Switch::WidgetOn => {
                if let Some(id) = self.settings_win.as_ref().and_then(|s| s.selected) {
                    self.settings_toggle_widget(id);
                }
            }
            Switch::WidgetLock => {
                if let Some(id) = self.settings_win.as_ref().and_then(|s| s.selected) {
                    log!("settings: widget {id:?} lock");
                    self.widget_customise(id, Command::ToggleLock, true);
                }
            }
            Switch::PhotoBadge => {
                self.settings.photo_badge = !self.settings.photo_badge;
                log!("photo: badge={}", self.settings.photo_badge);
                self.sync_widgets();
                self.widget_save(true);
            }
        }
        self.settings_refresh();
    }

    fn settings_press(&mut self, b: Button, persist: bool) {
        match b {
            Button::Export => {
                let bytes = settings::export_json(&self.settings);
                self.worker.send(Job::P8(P8Job::ExportSettings(bytes)));
            }
            Button::Import => {
                self.worker.send(Job::P8(P8Job::ImportSettings));
            }
            Button::Tips => self.tips_start(),
            Button::Wallpaper => self.wallpaper_choose(),
            Button::WallpaperOff => self.wallpaper_set(String::new(), true),
            Button::DataFolder => {
                if let Some(d) = settings::data_dir() {
                    self.worker
                        .send(Job::P8(P8Job::Open(d.display().to_string())));
                }
            }
            Button::Reset => {
                let armed = self
                    .settings_win
                    .as_mut()
                    .is_some_and(|s| std::mem::replace(&mut s.reset_armed, true));
                if armed {
                    self.settings_reset();
                } else {
                    log!("settings: reset armed");
                }
            }
            Button::Monitor => {
                let next = next_monitor(self.settings.monitor_pick(), monitor::count());
                self.settings.monitor = monitor_id(next);
                log!("settings: monitor {}", self.settings.monitor);
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
            }
            Button::LyricOffset(up) => {
                let ms = settings::step_lyric_offset(self.settings.lyric_offset_ms, up);
                self.settings.lyric_offset_ms = ms;
                log!("settings: lyric offset {ms} ms");
                if let Err(e) = self.apply_settings(persist) {
                    log!("settings: apply {:?}", e.code());
                }
                self.update_lyric();
            }
            Button::Agent(i) => self.agents_setup_click(i),
            Button::RemoteNewCode => self.deck_new_code(),
            Button::RemoteFirewall => self.deck_allow_firewall(),
            Button::RemoteNetwork => self.deck_open_network(),
            Button::RemoteAdapter => self.deck_next_adapter(persist),
            Button::LauncherEdit | Button::LauncherBack => {
                let open = b == Button::LauncherEdit;
                if let Some(sw) = self.settings_win.as_mut() {
                    sw.launcher = open;
                    sw.scroll = 0;
                    sw.wheel_acc = 0;
                }
                log!(
                    "settings: launcher apps {}",
                    if open { "open" } else { "closed" }
                );
                if open {
                    self.worker.send(Job::P8(P8Job::LauncherApps));
                }
            }
            Button::PhonesOpen | Button::PhonesBack => {
                let open = b == Button::PhonesOpen;
                if let Some(sw) = self.settings_win.as_mut() {
                    sw.phones = open;
                    sw.scroll = 0;
                    sw.wheel_acc = 0;
                }
                log!("settings: phones {}", if open { "open" } else { "closed" });
            }
            Button::PhoneRemove(i) => self.deck_forget(i),
            Button::LauncherRemove(i) => {
                if self.settings.launcher_remove(i) {
                    self.launcher_changed(persist);
                }
            }
            Button::LauncherQuick(i) => {
                let item = self.launcher_quick().get(i).cloned();
                if let Some(l) = item {
                    if self.settings.launcher_add(&l.name, &l.target) {
                        self.launcher_changed(persist);
                    }
                }
            }
            Button::LauncherAdd => {
                let owner = self.settings_win.as_ref().map_or(0, |s| s.window.raw());
                // A scripted run never opens a modal picker.
                if self.opts.demo.is_some() {
                    log!("launcher: picker skipped (scripted run)");
                } else if !self.modules.deck.picking {
                    self.modules.deck.picking = crate::platform::launcher::pick(owner);
                }
            }
            Button::OfferChoose => {
                let owner = self.settings_win.as_ref().map_or(0, |s| s.window.raw());
                self.deck_offer_pick(owner);
            }
            Button::OfferClear => self.deck_offer_clear(),
            Button::CalendarLink => self.calendar_button(),
            Button::PhotoChoose => self.photo_choose(),
            Button::PhotoFolder => self.photo_folder_choose(),
            Button::ResetPosition => {
                if let Some(id) = self.settings_win.as_ref().and_then(|s| s.selected) {
                    log!("settings: widget {id:?} position reset");
                    let home = super::widgets::default_anchor(id);
                    self.widget_customise(id, Command::Anchor(home), true);
                }
            }
        }
        self.settings_refresh();
    }

    /// Reset defaults, second click: `Settings::default()` through the normal apply and save
    /// path. The owner's lists (launcher apps, pinned sites) are content, not settings, and
    /// stay; agent hooks live in the agents' own configs and are not touched.
    fn settings_reset(&mut self) {
        let mut fresh = Settings {
            launcher: std::mem::take(&mut self.settings.launcher),
            ..Settings::default()
        };
        fresh.web.sites = std::mem::take(&mut self.settings.web.sites);
        if self.opts.demo.is_none() {
            crate::platform::locale::region().dress_settings(&mut fresh);
        }
        if let Some(sw) = self.settings_win.as_mut() {
            sw.reset_armed = false;
        }
        self.settings_replace(fresh);
        self.settings_note = Some("Defaults restored".to_owned());
        log!("settings: reset to defaults");
    }

    /// A card picked: the page is rebuilt with that cell's rows and colour.
    fn settings_select(&mut self, id: CellId) {
        let (hsv, _) = look_hsv(look(&self.settings, id), self.theme_accent());
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        if sw.selected != Some(id) {
            sw.scroll = 0;
            sw.wheel_acc = 0;
        }
        sw.selected = Some(id);
        sw.hsv = hsv;
        self.settings_refresh();
    }

    fn settings_toggle_widget(&mut self, id: CellId) {
        let on = match id {
            CellId::Clock(i) => match self.settings.clocks.get_mut(i) {
                Some(c) => {
                    c.enabled = !c.enabled;
                    c.enabled
                }
                None => return,
            },
            CellId::Widget(k) => {
                let i = self.pin_toggle(k);
                self.settings.widgets[i].look.enabled
            }
        };
        log!("settings: widget {id:?} on={on}");
        self.sync_widgets();
        self.widget_save(true);
        self.settings_refresh();
    }

    /// Pointer motion: while a wheel or bar drag runs, the colour follows the pointer and the
    /// selected widget is recoloured live (in memory; written on button-up).
    fn settings_drag_to(&mut self, p: (f32, f32)) {
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        let Some(drag) = sw.drag else {
            return;
        };
        let layout = sw.view.layout();
        if drag == Drag::Opacity {
            let Some(v) = layout.opacity_pick(p) else {
                return;
            };
            if let Err(e) = sw.view.set_opacity_live(v) {
                log!("settings: drag {:?}", e.code());
            }
            // Live on the desktop, in memory; written on button-up.
            if let Some(id) = sw.selected {
                self.widget_customise(id, Command::PlateOpacity(v), false);
            }
            return;
        }
        if let Drag::Knob(k) = drag {
            let Some(v) = layout.knob_pick(k, p) else {
                return;
            };
            if let Err(e) = sw.view.set_knob_live(&self.shaper, k, v) {
                log!("settings: drag {:?}", e.code());
            }
            // Live on the desktop, in memory; written on button-up.
            if let Some(id) = sw.selected {
                let cmd = match k {
                    Knob::Size => Command::SetScale(v),
                    Knob::LetterGap => Command::SetLetterGap(v),
                    Knob::LineSpacing => Command::SetLineSpacing(v),
                };
                self.widget_customise(id, cmd, false);
            }
            return;
        }
        let r = match drag {
            Drag::Wheel => match layout.wheel_pick(p) {
                Some((h, s)) => {
                    // A fully dark colour has no visible hue: picking one brings the
                    // brightness back up so the choice can be seen.
                    let v = if sw.hsv.2 < 0.05 { 1.0 } else { sw.hsv.2 };
                    sw.hsv = (h, s, v);
                    sw.view.set_color_live(sw.hsv)
                }
                None => return,
            },
            Drag::Slider => match layout.slider_pick(p) {
                Some(v) => {
                    sw.hsv.2 = v;
                    sw.view.set_color_live(sw.hsv)
                }
                None => return,
            },
            Drag::Opacity | Drag::Knob(_) => return,
        };
        if let Err(e) = r {
            log!("settings: drag {:?}", e.code());
        }
        self.settings_preview();
    }

    /// Writes the picked colour into the selected widget's lines and repaints that widget.
    fn settings_preview(&mut self) {
        let Some((id, hsv)) = self
            .settings_win
            .as_ref()
            .and_then(|s| s.selected.map(|id| (id, s.hsv)))
        else {
            return;
        };
        let (r, g, b) = cw::hsv_to_rgb(hsv.0, hsv.1, hsv.2);
        let paint = Paint::Fixed(LineRgba { r, g, b, a: 255 });
        if let Some(look) = self.look_for_edit(id) {
            for line in &mut look.lines {
                line.paint = paint;
            }
        }
        self.widget_repaint(id);
    }

    fn look_for_edit(&mut self, id: CellId) -> Option<&mut TextClock> {
        match id {
            CellId::Clock(i) => self.settings.clocks.get_mut(i),
            CellId::Widget(k) => self
                .settings
                .widgets
                .iter_mut()
                .find(|w| w.kind == k)
                .map(|w| &mut w.look),
        }
    }

    /// Button up or capture lost: the drag ends; a finished drag is written to settings.json.
    fn settings_drag_end(&mut self, release: bool) {
        let Some(sw) = self.settings_win.as_mut() else {
            return;
        };
        let Some(drag) = sw.drag.take() else {
            return;
        };
        if release {
            window::release_capture();
        }
        if matches!(drag, Drag::Opacity | Drag::Knob(_)) {
            let what = match drag {
                Drag::Knob(k) => k.name(),
                _ => "opacity",
            };
            log!("settings: {what} drag done");
            self.widget_save(true);
            self.settings_refresh();
            return;
        }
        let name = sw.selected.map(card_name).unwrap_or_default();
        if let Err(e) = sw.view.set_color(&self.shaper, &name, sw.hsv, false) {
            log!("settings: colour {:?}", e.code());
        }
        log!("settings: colour drag {drag:?} done");
        self.widget_save(true);
    }

    fn settings_use_accent(&mut self) {
        let Some(id) = self.settings_win.as_ref().and_then(|s| s.selected) else {
            return;
        };
        if let Some(look) = self.look_for_edit(id) {
            for line in &mut look.lines {
                line.paint = Paint::Accent;
            }
        }
        self.widget_repaint(id);
        self.widget_save(true);
        let (hsv, _) = look_hsv(look(&self.settings, id), self.theme_accent());
        if let Some(sw) = self.settings_win.as_mut() {
            sw.hsv = hsv;
            if let Err(e) = sw.view.set_color(&self.shaper, &card_name(id), hsv, true) {
                log!("settings: accent {:?}", e.code());
            }
        }
    }

    /// A click where `at` finds a control on the page on screen, through the pointer's
    /// mapping (`intent_at`).
    fn demo_settings_click(
        &mut self,
        at: impl Fn(&crate::render::settings_view::HitLayout) -> Option<(f32, f32)>,
    ) {
        let hit = self.settings_win.as_ref().and_then(|s| {
            let l = s.view.layout();
            at(l).and_then(|p| intent_at(p, l).map(|i| (i, p)))
        });
        if let Some((i, p)) = hit {
            log!("settings: demo click {i:?}");
            self.settings_intent(i, p);
        }
    }

    /// Common apps found installed that the list does not hold yet (the quick-add chips).
    pub(super) fn launcher_quick(&self) -> Vec<settings::LaunchItem> {
        self.modules
            .deck
            .quick
            .iter()
            .filter(|q| {
                !self
                    .settings
                    .launcher
                    .iter()
                    .any(|l| l.target.eq_ignore_ascii_case(&q.target))
            })
            .cloned()
            .collect()
    }

    /// The launcher list changed: saved, shown, and pushed to phones on Apps.
    pub(super) fn launcher_changed(&mut self, persist: bool) {
        log!("launcher: apps={}", self.settings.launcher.len());
        if persist {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        self.settings_refresh();
        self.deck_apps_pins_changed();
    }

    /// `--demo --scenario remote`: a click on Settings › Remote's Phones.
    pub(super) fn demo_phones(&mut self) {
        self.demo_settings_click(|l| {
            let at = l.buttons.iter().find(|(b, _)| *b == Button::PhonesOpen);
            at.map(|(_, r)| r.center())
        });
    }

    /// `--demo --scenario launcher`: Settings › Remote, then the clicks a pointer would make
    /// on Edit ›, two quick-add chips, a Remove, and the list scrolled (scripts\shots.ps1).
    pub(super) fn demo_launcher(&mut self, step: u8) {
        let press = |b: Button| {
            move |l: &crate::render::settings_view::HitLayout| {
                l.buttons
                    .iter()
                    .find(|(x, _)| *x == b)
                    .map(|(_, r)| r.center())
            }
        };
        match step {
            0 => self.demo_settings_click(press(Button::LauncherEdit)),
            1 => self.demo_settings_click(press(Button::LauncherQuick(0))),
            2 => self.demo_settings_click(press(Button::LauncherRemove(0))),
            3 => self.demo_settings_scroll(3),
            4 => self.demo_settings_click(press(Button::LauncherBack)),
            _ => {}
        }
    }

    /// `--demo --scenario settings`: the intents a pointer would fire.
    pub(super) fn demo_settings(&mut self, step: u8) {
        log!("demo step {step}");
        let tab = |t| SettingsIntent::Tab(t);
        match step {
            STEP_OPEN => self.settings_open(),
            STEP_GEAR => {
                // The pointer path of a click on the gear's centre in the open card.
                let p = card::gear_rect().center();
                let target = card::gear_hit(p).then_some(ViewTarget::Gear);
                let action = intent::click_action(IslandState::Expanded, card::hit_test(p), target);
                if action == ClickAction::View(ViewTarget::Gear) {
                    self.gear_click();
                }
            }
            STEP_TAB_APPEARANCE => self.settings_intent(tab(Category::Appearance), (0.0, 0.0)),
            STEP_THEME_NEXT => self.settings_intent(
                SettingsIntent::Theme((self.theme + 1) % THEMES.len()),
                (0.0, 0.0),
            ),
            STEP_TRANSPARENCY => self.settings_intent(
                SettingsIntent::Toggle(Switch::ReduceTransparency),
                (0.0, 0.0),
            ),
            STEP_TAB_WIDGETS => self.settings_intent(tab(Category::Widgets), (0.0, 0.0)),
            STEP_COLOUR => {
                // A drag across the wheel as the pointer would make it: press at the centre,
                // move past the rim, release.
                let wheel = self
                    .settings_win
                    .as_ref()
                    .and_then(|s| s.view.layout().wheel);
                if let Some(((cx, cy), r)) = wheel {
                    self.settings_intent(SettingsIntent::WheelPress, (cx, cy));
                    self.settings_drag_to((cx + r * 0.4, cy - r * 0.3));
                    self.settings_drag_to((cx + r * 2.0, cy + r * 0.5));
                    self.settings_drag_end(true);
                }
                // Step 7a's rows, as clicks on their controls: a Size drag from 100 % to
                // 130 %, the Dark style, an opacity drag, lock on and off, reset position.
                let size = self
                    .settings_win
                    .as_ref()
                    .and_then(|s| s.view.layout().knob_track(Knob::Size));
                if let Some(t) = size {
                    self.demo_settings_click(|_| Some((knob_x(Knob::Size, t, 1.0), t.y)));
                    self.settings_drag_to((knob_x(Knob::Size, t, 1.3), t.y));
                    self.settings_drag_end(true);
                }
                self.demo_settings_click(|l| {
                    l.segs
                        .iter()
                        .find(|(s, _)| *s == Seg::Style(0))
                        .map(|x| x.1.center())
                });
                let track = self
                    .settings_win
                    .as_ref()
                    .and_then(|s| s.view.layout().opacity);
                if let Some(t) = track {
                    self.demo_settings_click(|_| Some((t.x + t.w * 0.2, t.y)));
                    self.settings_drag_to((t.x + t.w * 0.7, t.y));
                    self.settings_drag_end(true);
                }
                // A text clock's lower rows sit below the grouped card's fold.
                self.demo_settings_scroll(MAX_DETAIL_ROWS as i32);
                for _ in 0..2 {
                    self.demo_settings_click(|l| {
                        l.switches
                            .iter()
                            .find(|(s, _)| *s == Switch::WidgetLock)
                            .map(|x| x.1.center())
                    });
                }
                self.demo_settings_click(|l| {
                    l.buttons
                        .iter()
                        .find(|(b, _)| *b == Button::ResetPosition)
                        .map(|x| x.1.center())
                });
            }
            STEP_TAB_GENERAL => self.settings_intent(tab(Category::General), (0.0, 0.0)),
            // Armed only: the next step (a tab click) disarms it, nothing is reset.
            STEP_RESET_ARM => {
                self.settings_intent(SettingsIntent::Press(Button::Reset), (0.0, 0.0))
            }
            STEP_TAB_ISLAND => self.settings_intent(tab(Category::Island), (0.0, 0.0)),
            STEP_TAB_PANELS => self.settings_intent(tab(Category::Panels), (0.0, 0.0)),
            STEP_PLACE_TYPED => {
                // Not a place: the refusal path (a valid place would start the weather
                // service, a network egress no test may open). The click elsewhere commits.
                self.settings_intent(SettingsIntent::Focus(TextField::Place), (0.0, 0.0));
                for c in "here".chars() {
                    self.settings_text(TextEvent::Char(c));
                }
                self.settings_click_nothing();
            }
            STEP_TAB_STREAMING => self.settings_intent(tab(Category::Streaming), (0.0, 0.0)),
            STEP_TAB_AGENTS => self.settings_intent(tab(Category::Agents), (0.0, 0.0)),
            STEP_CLOSE => self.settings_close(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::widgets::cells::Kind;

    #[test]
    fn cards_are_named_for_people() {
        assert_eq!(card_name(CellId::Clock(0)), "Day clock");
        assert_eq!(card_name(CellId::Clock(2)), "Text clock 3");
        assert_eq!(card_name(CellId::Widget(Kind::Battery)), "Battery");
    }

    #[test]
    fn send_to_phone_offers_clear_only_with_files() {
        let r = send_row(0, false);
        assert_eq!(
            (r.title.as_ref(), r.note.as_str()),
            ("Send to phone", "None offered")
        );
        assert_eq!(
            r.control,
            button(Button::OfferChoose, "Choose files\u{2026}")
        );
        assert_eq!(
            send_row(0, true).control,
            button(Button::OfferChoose, "Choosing\u{2026}")
        );
        let r = send_row(3, false);
        assert_eq!(r.note, "3 offered");
        assert_eq!(
            r.control,
            Control::Buttons(
                Button::OfferChoose,
                "Add\u{2026}".into(),
                Button::OfferClear,
                "Clear".into()
            )
        );
    }

    #[test]
    fn wheel_scrolls_one_row_per_notch_within_range() {
        // Down (negative delta) scrolls down, one row per 120, clamped to 0..=max.
        assert_eq!(wheel_scroll(0, 0, -120, 2), (1, 0));
        assert_eq!(wheel_scroll(1, 0, -240, 2), (2, 0));
        assert_eq!(wheel_scroll(2, 0, -120, 2), (2, 0));
        assert_eq!(wheel_scroll(2, 0, 360, 2), (0, 0));
        assert_eq!(wheel_scroll(0, 0, 120, 2), (0, 0));
        // Partial deltas add up to a row.
        let (s, acc) = wheel_scroll(0, 0, -60, 2);
        assert_eq!((s, acc), (0, 60));
        assert_eq!(wheel_scroll(s, acc, -60, 2), (1, 0));
        // Nothing to scroll: always 0.
        assert_eq!(wheel_scroll(0, 0, -120, 0), (0, 0));
    }

    #[test]
    fn only_text_clocks_show_spacing() {
        let clock = TextClock::default();
        let look = cell_look(&clock, true, true);
        assert_eq!((look.letter_gap, look.line_spacing), (Some(45.0), 1.0));
        let stats = cells::Widget::new(Kind::Stats).look;
        assert_eq!(cell_look(&stats, true, false).letter_gap, None);
    }

    #[test]
    fn a_look_gives_its_colour() {
        let mut clock = TextClock::default();
        let accent = (255, 0, 0);
        for l in &mut clock.lines {
            l.paint = Paint::Accent;
        }
        let (hsv, follows) = look_hsv(Some(&clock), accent);
        assert!(follows && hsv.0.abs() < 0.01 && (hsv.1 - 1.0).abs() < 0.01);
        for l in &mut clock.lines {
            l.paint = Paint::Fixed(LineRgba {
                r: 0,
                g: 0,
                b: 255,
                a: 255,
            });
        }
        let (hsv, follows) = look_hsv(Some(&clock), accent);
        assert!(!follows && (hsv.0 - 240.0).abs() < 0.01);
        assert_eq!(look_hsv(None, accent), ((0.0, 0.0, 1.0), false));
    }

    #[test]
    fn demo_closes_after_opening() {
        let open = DEMO_SETTINGS_STEPS
            .iter()
            .position(|s| s.1 == STEP_GEAR)
            .unwrap_or(usize::MAX);
        let close = DEMO_SETTINGS_STEPS
            .iter()
            .rposition(|s| s.1 == STEP_CLOSE)
            .unwrap_or(0);
        assert!(open < close);
        assert!(DEMO_SETTINGS_STEPS.windows(2).all(|w| w[0].0 < w[1].0));
        // Each walk opens through the gear and closes before the next sample (17 s, 34 s).
        let gears = DEMO_SETTINGS_STEPS
            .iter()
            .filter(|s| s.1 == STEP_GEAR)
            .count();
        let closes: Vec<u64> = DEMO_SETTINGS_STEPS
            .iter()
            .filter(|s| s.1 == STEP_CLOSE)
            .map(|s| s.0)
            .collect();
        assert_eq!((gears, closes), (2, vec![17_000, 34_000]));
    }

    #[test]
    fn exactly_one_owner_of_typed_keys() {
        use FieldEnd::*;
        use Focus::*;
        use FocusEvent::*;
        let place = TextField::Place;
        let deck = TextField::DeckAddress;
        // Search keeps the keys until a field is clicked.
        assert_eq!(focus_step(Search, Click(None)), (Search, Keep));
        assert_eq!(focus_step(Search, Enter), (Search, Keep));
        assert_eq!(focus_step(Search, Escape), (Search, Keep));
        assert_eq!(focus_step(Search, Click(Some(place))), (Field(place), Keep));
        // A field keeps them on clicks in itself.
        assert_eq!(
            focus_step(Field(place), Click(Some(place))),
            (Field(place), Keep)
        );
        // Enter and a click anywhere else commit; Esc cancels; the search gets the keys back.
        assert_eq!(focus_step(Field(place), Enter), (Search, Commit(place)));
        assert_eq!(
            focus_step(Field(place), Click(None)),
            (Search, Commit(place))
        );
        assert_eq!(focus_step(Field(place), Escape), (Search, Cancel(place)));
        // Clicking the other field commits the first and hands the keys over.
        assert_eq!(
            focus_step(Field(place), Click(Some(deck))),
            (Field(deck), Commit(place))
        );
    }

    #[test]
    fn monitors_cycle_through_every_choice() {
        use MonitorPick::*;
        assert_eq!(next_monitor(Primary, 1), Cursor);
        assert_eq!(next_monitor(Cursor, 1), Primary);
        assert_eq!(next_monitor(Cursor, 2), Index(0));
        assert_eq!(next_monitor(Index(0), 2), Index(1));
        assert_eq!(next_monitor(Index(1), 2), Primary);
        // A stored index past the displays present goes back to the primary.
        assert_eq!(next_monitor(Index(7), 2), Primary);
        assert_eq!(monitor_id(Index(1)), "1");
        assert_eq!(monitor_id(Cursor), "cursor");
        assert_eq!(monitor_label(Index(1)), "Display 2");
        let mut s = Settings::default();
        for pick in [Primary, Cursor, Index(0), Index(3)] {
            s.monitor = monitor_id(pick);
            assert_eq!(s.monitor_pick(), pick);
        }
    }

    #[test]
    fn fields_save_through_the_island_fields() {
        assert_eq!(field_of(TextField::Place), Field::Place);
        assert_eq!(field_of(TextField::DeckAddress), Field::DeckAddress);
        assert_eq!(field_tab(TextField::Place), Category::Panels);
        assert_eq!(field_tab(TextField::DeckAddress), Category::Remote);
        assert_eq!(field_of(TextField::ObsPassword), Field::ObsPassword);
        assert_eq!(field_tab(TextField::ObsPassword), Category::Streaming);
    }

    #[test]
    fn a_secret_never_shows_nor_tells_its_length() {
        assert!(TextField::ObsPassword.secret() && !TextField::Place.secret());
        assert_eq!(secret_shown(""), "");
        assert_eq!(secret_shown("a"), secret_shown("hunter2hunter2"));
        assert!(!secret_shown("hunter2").contains('h'));
    }

    #[test]
    fn hotkey_rows_name_the_real_keys() {
        let k = |s: &str, works| Some((s.to_owned(), works));
        assert_eq!(
            hotkey_pair(k("Ctrl+Alt+P", true), k("Ctrl+Shift+Alt+M", false)),
            "Ctrl+Alt+P \u{00B7} Ctrl+Shift+Alt+M (in use)"
        );
        assert_eq!(hotkey_pair(None, None), "Off");
    }
}
