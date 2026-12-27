//! Desktop clocks and widgets: the glue between settings, the widget layer and the pointer.
//! Kept thin: the models and their commands are pure and unit tested
//! (modules/widgets/textclock.rs, cells.rs), and the demo drives the same functions the
//! pointer does. Clocks and widgets are cells of one layer (render/widget_layer.rs), named by
//! `CellId`.
//!
//! Step 7a: an unlocked cell can be dragged on the desktop without edit mode. The layer itself
//! stays click-through; a hit proxy window (no pixels) above it takes the pointer only inside
//! the unlocked cells' rectangles (`hit_plan`), the whole work area while a drag runs or edit
//! mode is on, and does not exist when every shown cell is locked. Every customisation edits
//! the shared `TextClock` look, so a new widget kind needs no code here.

use windows::Win32::Foundation::{LPARAM, SYSTEMTIME, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

use super::App;
use crate::log;
use crate::modules::widgets::cells::{self, Kind, Widget, KINDS, MAX_ZONES};
use crate::modules::widgets::textclock::{
    self, Align, Anchor, Command, LocalTime, Paint, Plate, Preset, Rect, Rgba, Size, TextClock,
    MAX_CLOCKS,
};
use crate::modules::widgets::zones;
use crate::platform::tray::{self, ClockMenu, WidgetItems, WidgetsMenu, WorldItems};
use crate::platform::{monitor, time, window};
use crate::render::bento::Face;
use crate::render::settings_view::{Knob, MAX_DETAIL_ROWS};
use crate::render::theme::THEMES;
use crate::render::widget_layer::{CellId, CellSpec, Env, WidgetLayer, MAX_CELLS};
use crate::store::settings::Settings;
use crate::worker::Job;

/// One-shot: the next moment a cell's text changes.
pub(super) const TIMER_WIDGETS: usize = 12;
/// One-shot: settings are written this long after the last wheel step.
pub(super) const TIMER_WIDGETS_SAVE: usize = 13;
const SAVE_DELAY_MS: u32 = 800;
/// Letter spacing step of the menu and of one wheel notch with Ctrl, em.
const SPACING_STEP: f32 = 0.02;
/// Size step of the menu.
const SIZE_STEP: f32 = 1.1;
/// MK_CONTROL in the low word of a mouse message's wParam.
const MK_CONTROL: usize = 0x0008;
/// MK_LBUTTON in the low word of a mouse message's wParam.
const MK_LBUTTON: usize = 0x0001;
const WHEEL_DELTA: f32 = 120.0;

pub(super) const PRESET_NAMES: [&str; 5] = ["Horizon", "Minimal", "Stack", "Seconds", "Mond"];
const PRESETS: [Preset; 5] = [
    Preset::Horizon,
    Preset::Minimal,
    Preset::Stack,
    Preset::Seconds,
    Preset::Mond,
];
pub(super) const COLOUR_NAMES: [&str; 9] = [
    "White",
    "Theme accent",
    "Black",
    "Warm",
    "Sky",
    "Mint",
    "Rose",
    "Gold",
    "Red",
];
const fn rgb(v: u32) -> Paint {
    Paint::Fixed(Rgba {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
        a: 255,
    })
}
const COLOURS: [Paint; 9] = [
    rgb(0xFF_FFFF),
    Paint::Accent,
    rgb(0x10_1010),
    rgb(0xFF_D9A0),
    rgb(0x9F_D3FF),
    rgb(0xA8_F0C6),
    rgb(0xFF_A8C0),
    rgb(0xFF_C83D),
    Paint::Fixed(textclock::RED),
];
/// Families that ship with Windows 11, then the two of the Mond look (used when they
/// are installed or in the Pilox fonts folder). Any other family can be named in settings.json;
/// a missing one falls back to the default.
pub(super) const FONT_NAMES: [&str; 10] = [
    textclock::DEFAULT_FONT,
    "Bahnschrift",
    "Cascadia Mono",
    "Consolas",
    "Georgia",
    "Impact",
    "Segoe Script",
    "Times New Roman",
    "Quicksand",
    "Anurati",
];
const ALIGNS: [Align; 3] = [Align::Left, Align::Centre, Align::Right];

/// A pointer drag of one cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WidgetDrag {
    id: CellId,
    /// Pointer position when the drag began, DIP in the layer window.
    start: (f32, f32),
    /// Block top-left when the drag began, DIP.
    origin: (f32, f32),
    /// The cell's anchor when the drag began (Esc puts it back).
    anchor0: Anchor,
    /// The pointer has gone past `DRAG_THRESHOLD_DIP`: until then nothing moves or is saved.
    moved: bool,
}

/// A press moves a cell only once the pointer travels this far, so a click or a double-click
/// never nudges the saved place.
pub(super) const DRAG_THRESHOLD_DIP: f32 = 4.0;

/// True once the pointer at `p` is `DRAG_THRESHOLD_DIP` or more from the press at `start`. Pure.
pub(super) fn past_threshold(start: (f32, f32), p: (f32, f32)) -> bool {
    let (dx, dy) = (p.0 - start.0, p.1 - start.1);
    dx * dx + dy * dy >= DRAG_THRESHOLD_DIP * DRAG_THRESHOLD_DIP
}

/// The cell a double-click opens in Settings: the unlocked cell under the pointer, else in edit
/// mode (the layer takes the whole work area) any cell there. Outside edit mode a locked cell is
/// click-through, so its double-click never reaches Pilox. Pure.
pub(super) fn double_click_target(
    editing: bool,
    unlocked: Option<CellId>,
    any: Option<CellId>,
) -> Option<CellId> {
    unlocked.or(any.filter(|_| editing))
}

/// How a drag ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DragEnd {
    /// Button up: the new place is kept and saved.
    Commit,
    /// Esc: the cell goes back to where the drag began.
    Cancel,
    /// Capture taken away (another window, a menu, a missed button-up): kept and saved; the
    /// capture is already gone.
    Lost,
}

/// What one pointer message during a drag does. Pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DragStep {
    Follow,
    Finish,
    Cancel,
}

pub(super) fn drag_step(button_held: bool, escape: bool) -> DragStep {
    if escape {
        DragStep::Cancel
    } else if !button_held {
        // The button-up went elsewhere: end now rather than drag with no button held.
        DragStep::Finish
    } else {
        DragStep::Follow
    }
}

/// What a button-down on the widget layer does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Press {
    Drag(CellId),
    /// A locked cell: it becomes the one the menu edits, it does not move.
    Select(CellId),
    EndEdit,
    Nothing,
}

/// `unlocked`: the topmost unlocked cell under the pointer; `any`: the topmost cell. Pure.
pub(super) fn press_action(editing: bool, unlocked: Option<CellId>, any: Option<CellId>) -> Press {
    match (unlocked, any) {
        (Some(id), _) => Press::Drag(id),
        (None, Some(id)) => Press::Select(id),
        (None, None) if editing => Press::EndEdit,
        (None, None) => Press::Nothing,
    }
}

/// The cell a wheel notch edits: the one under the pointer, else the active one; none when it
/// is locked (a locked cell keeps its size and spacing). Pure.
pub(super) fn wheel_target(
    under: Option<CellId>,
    active: CellId,
    locked: impl Fn(CellId) -> bool,
) -> Option<CellId> {
    Some(under.unwrap_or(active)).filter(|&id| !locked(id))
}

/// Whether the layer goes in the topmost band: edit mode, "on top", or while the shell's desktop
/// is in front (explorer re-raises its desktop window over the normal band then). Pure.
pub(super) fn layer_topmost(editing: bool, pinned_on_top: bool, desktop_front: bool) -> bool {
    editing || pinned_on_top || desktop_front
}

/// Where the widget layer takes the pointer.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum HitPlan {
    /// No hit window: every click reaches the desktop.
    ClickThrough,
    /// The whole work area (edit mode, or a drag that may go anywhere).
    Whole,
    /// Only these rectangles (`[left, top, right, bottom]`, client physical pixels).
    Cells(Vec<[i32; 4]>),
}

/// The hit plan for the shown cells: `unlocked` are the rectangles (DIP, frame pad included)
/// of the unlocked ones. Pure.
pub(super) fn hit_plan(editing: bool, dragging: bool, unlocked: &[Rect], dpi: f32) -> HitPlan {
    if editing || dragging {
        return HitPlan::Whole;
    }
    if unlocked.is_empty() {
        return HitPlan::ClickThrough;
    }
    HitPlan::Cells(
        unlocked
            .iter()
            .take(window::MAX_HIT_RECTS)
            .map(|r| {
                [
                    (r.x * dpi).floor() as i32,
                    (r.y * dpi).floor() as i32,
                    ((r.x + r.w) * dpi).ceil() as i32,
                    ((r.y + r.h) * dpi).ceil() as i32,
                ]
            })
            .collect(),
    )
}

/// Where Reset position puts a cell: the default anchor of that clock or widget kind. Pure.
pub(super) fn default_anchor(id: CellId) -> Anchor {
    match id {
        CellId::Clock(i) => textclock::clock_anchor(i),
        CellId::Widget(k) => Widget::new(k).look.anchor,
    }
}

/// What a "Desktop clock" menu entry does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ClockAction {
    Model(Command),
    ToggleEdit,
    ToggleOnTop,
    Add,
    Remove,
}

/// Pure mapping from a "Desktop clock" menu command to its action.
pub(super) fn clock_action(id: u32) -> Option<ClockAction> {
    use ClockAction::Model;
    let pick = |base: u32, len: usize| {
        id.checked_sub(base)
            .map(|i| i as usize)
            .filter(|&i| i < len)
    };
    Some(match id {
        tray::CLOCK_SHOW => Model(Command::ToggleEnabled),
        tray::CLOCK_EDIT => ClockAction::ToggleEdit,
        tray::CLOCK_SHADOW => Model(Command::ToggleShadow),
        tray::CLOCK_ON_TOP => ClockAction::ToggleOnTop,
        tray::CLOCK_ADD => ClockAction::Add,
        tray::CLOCK_REMOVE => ClockAction::Remove,
        tray::CLOCK_TIGHTER => Model(Command::Spacing(-SPACING_STEP)),
        tray::CLOCK_WIDER => Model(Command::Spacing(SPACING_STEP)),
        tray::CLOCK_SMALLER => Model(Command::Scale(1.0 / SIZE_STEP)),
        tray::CLOCK_LARGER => Model(Command::Scale(SIZE_STEP)),
        tray::CLOCK_SIZE_RESET => Model(Command::ResetScale),
        _ => {
            if let Some(i) = pick(tray::CLOCK_ALIGN_BASE, ALIGNS.len()) {
                Model(Command::Align(ALIGNS[i]))
            } else if let Some(i) = pick(tray::CLOCK_PRESET_BASE, PRESETS.len()) {
                Model(Command::Preset(PRESETS[i]))
            } else if let Some(i) = pick(tray::CLOCK_COLOUR_BASE, COLOURS.len()) {
                Model(Command::Colour(COLOURS[i]))
            } else {
                let i = pick(tray::CLOCK_FONT_BASE, FONT_NAMES.len())?;
                Model(Command::Font(FONT_NAMES[i]))
            }
        }
    })
}

/// What a "Desktop widgets" menu entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WidgetAction {
    TogglePin(Kind),
    ToggleBackdrop,
    Unpin,
    /// The Focus timer card's Start / Pause / Resume and End (right-click menu).
    TimerToggle,
    TimerEnd,
    /// The World Time card's "Add time zone" entry (a `zones::pick` index) and "Remove" row.
    ZoneAdd(usize),
    ZoneRemove(usize),
    /// The Photo card's "Next photo", "Choose photo...", "Choose folder...", "Change every"
    /// (an index into `PHOTO_EVERY`) and "Date badge" (right-click menu).
    PhotoNext,
    PhotoChoose,
    PhotoFolder,
    PhotoEvery(usize),
    PhotoBadge,
    /// The Weather card's "Fahrenheit (°F)" switch (right-click menu).
    WeatherUnit,
    /// The System Stats card's "View" list (right-click menu).
    StatsView(cells::StatsView),
}

/// Pure mapping from a "Desktop widgets" menu command to its action.
pub(super) fn widget_action(id: u32) -> Option<WidgetAction> {
    Some(match id {
        tray::WIDGET_BACKDROP => WidgetAction::ToggleBackdrop,
        tray::WIDGET_UNPIN => WidgetAction::Unpin,
        tray::WIDGET_TIMER_TOGGLE => WidgetAction::TimerToggle,
        tray::WIDGET_TIMER_END => WidgetAction::TimerEnd,
        tray::WIDGET_PHOTO_CHOOSE => WidgetAction::PhotoChoose,
        tray::WIDGET_PHOTO_BADGE => WidgetAction::PhotoBadge,
        tray::WIDGET_WEATHER_UNIT => WidgetAction::WeatherUnit,
        tray::WIDGET_PHOTO_NEXT => WidgetAction::PhotoNext,
        tray::WIDGET_PHOTO_FOLDER => WidgetAction::PhotoFolder,
        _ if id >= tray::WIDGET_PHOTO_EVERY_BASE => {
            let i = (id - tray::WIDGET_PHOTO_EVERY_BASE) as usize;
            WidgetAction::PhotoEvery((i < cells::PHOTO_EVERY.len()).then_some(i)?)
        }
        _ if id >= tray::WIDGET_STATS_VIEW_BASE => {
            let i = (id - tray::WIDGET_STATS_VIEW_BASE) as usize;
            let all = cells::StatsView::ALL;
            WidgetAction::StatsView(*all.get(i)?)
        }
        _ if id >= tray::WIDGET_ZONE_ADD_BASE => {
            let i = (id - tray::WIDGET_ZONE_ADD_BASE) as usize;
            WidgetAction::ZoneAdd((i < zones::PICKS).then_some(i)?)
        }
        _ if id >= tray::WIDGET_ZONE_REMOVE_BASE => {
            let i = (id - tray::WIDGET_ZONE_REMOVE_BASE) as usize;
            WidgetAction::ZoneRemove((i < MAX_ZONES).then_some(i)?)
        }
        _ => {
            let i = id.checked_sub(tray::WIDGET_PIN_BASE)? as usize;
            WidgetAction::TogglePin(*KINDS.get(i)?)
        }
    })
}

/// One wheel message as a command: size, or letter spacing with Ctrl held.
pub(super) fn wheel_command(delta: i16, ctrl: bool) -> Command {
    let notches = f32::from(delta) / WHEEL_DELTA;
    if ctrl {
        Command::Spacing(notches * SPACING_STEP)
    } else {
        Command::Scale(1.05f32.powf(notches))
    }
}

/// A command that makes sense for a cell: a widget has no clock styles. Pure.
pub(super) fn applies_to(id: CellId, cmd: Command) -> bool {
    !matches!((id, cmd), (CellId::Widget(_), Command::Preset(_)))
}

pub(super) fn local_time(t: &SYSTEMTIME) -> LocalTime {
    LocalTime {
        year: t.wYear,
        month: t.wMonth as u8,
        day: t.wDay as u8,
        weekday: t.wDayOfWeek as u8,
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
        second: t.wSecond as u8,
        millis: t.wMilliseconds,
    }
}

/// Signed client coordinates of a mouse message.
fn client_point(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16;
    (i32::from(x), i32::from(y))
}

/// The cells to show: enabled clocks, then pinned widgets, each with its texts. Pure over its
/// inputs.
fn specs<'a>(
    s: &'a Settings,
    data: &cells::Data,
    local: &LocalTime,
    utc: &LocalTime,
    faces: &[(Kind, Option<Face>)],
) -> Vec<CellSpec<'a>> {
    let mut out = Vec::with_capacity(MAX_CELLS);
    for (i, c) in s.clocks.iter().enumerate().filter(|(_, c)| c.enabled) {
        out.push(CellSpec {
            id: CellId::Clock(i),
            look: c,
            texts: c.lines.iter().map(|l| l.text(local)).collect(),
            plate: c.plate,
            plate_opacity: c.plate_opacity,
            photo_dip: 0.0,
            face: None,
        });
    }
    for w in s.widgets.iter().filter(|w| w.look.enabled) {
        let face = faces
            .iter()
            .find(|f| f.0 == w.kind)
            .and_then(|f| f.1.clone());
        // A card draws its whole face: the lines only keep the 12 / 24 h choice and the colour.
        // One whose lines were lost from settings.json has the text clock's instead.
        let texts = match face {
            Some(_) => vec![String::new(); w.look.lines.len()],
            None => cells::texts(w, local, utc, data),
        };
        // Low power takes the Battery card to Obsidian whatever its Style (Stitch's alert).
        let plate = match &face {
            Some(Face::Battery(b)) if b.alert => Plate::Dark,
            _ => w.look.plate,
        };
        out.push(CellSpec {
            id: CellId::Widget(w.kind),
            look: &w.look,
            texts,
            plate,
            plate_opacity: w.look.plate_opacity,
            photo_dip: w.photo_dip(),
            face,
        });
    }
    out
}

impl App {
    pub(super) fn widget_env(&self) -> Env {
        let a = self.widget_area;
        let accent = THEMES[self.theme].accent;
        Env {
            work: Size {
                w: a.width as f32 / a.scale,
                h: a.height as f32 / a.scale,
            },
            dpi: a.scale,
            accent: Rgba {
                r: accent.r,
                g: accent.g,
                b: accent.b,
                a: accent.a,
            },
            animate: self.motion_on(),
        }
    }

    /// Pins or unpins `kind`; a card pinned for the first time takes its place in the home
    /// stack for this work area. Returns its index.
    pub(super) fn pin_toggle(&mut self, kind: Kind) -> usize {
        let before = self.settings.widgets.len();
        let i = cells::toggle_pin(&mut self.settings.widgets, kind);
        if self.settings.widgets.len() > before {
            self.dress_new(i);
            self.widget_area = self.widget_room();
            let work = self.widget_env().work;
            self.settings.widgets[i].look.anchor =
                crate::modules::widgets::grid::home_anchor_in(kind, work);
        }
        i
    }

    /// The Bento faces of the pinned widgets now.
    fn faces(&self, local: &LocalTime, utc: &LocalTime) -> Vec<(Kind, Option<Face>)> {
        self.settings
            .widgets
            .iter()
            .filter(|w| w.look.enabled)
            .map(|w| (w.kind, self.bento_face(w, local, utc)))
            .collect()
    }

    fn widget_work(&self) -> Rect {
        let e = self.widget_env();
        Rect {
            x: 0.0,
            y: 0.0,
            w: e.work.w,
            h: e.work.h,
        }
    }

    pub(super) fn widgets_on_top(&self) -> bool {
        layer_topmost(
            self.widget_editing,
            self.settings.clocks_on_top,
            self.game.desktop_front,
        )
    }

    fn any_cell(&self) -> bool {
        self.settings.clocks.iter().any(|c| c.enabled)
            || self.settings.widgets.iter().any(|w| w.look.enabled)
    }

    pub(super) fn pinned(&self, kind: Kind) -> bool {
        self.settings
            .widgets
            .iter()
            .any(|w| w.kind == kind && w.look.enabled)
    }

    fn look_of(&self, id: CellId) -> Option<&TextClock> {
        match id {
            CellId::Clock(i) => self.settings.clocks.get(i),
            CellId::Widget(k) => self
                .settings
                .widgets
                .iter()
                .find(|w| w.kind == k)
                .map(|w| &w.look),
        }
    }

    /// A cell whose look is gone counts as locked: it never takes the pointer.
    pub(super) fn cell_locked(&self, id: CellId) -> bool {
        self.look_of(id).is_none_or(|l| l.locked)
    }

    /// The look edited by the menu, the wheel and a drag.
    fn look_mut(&mut self, id: CellId) -> Option<&mut TextClock> {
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

    fn widget_mut(&mut self, kind: Kind) -> Option<&mut Widget> {
        self.settings.widgets.iter_mut().find(|w| w.kind == kind)
    }

    /// Settings to screen. The layer exists only while a clock is enabled or a widget pinned:
    /// it is created here on first use and released (target, visuals, timer) when the last
    /// cell goes. Then the widget services follow what is pinned.
    pub(super) fn sync_widgets(&mut self) {
        if !self.any_cell() {
            if self.bento.sheet.is_some() {
                self.bento_close_sheet();
            }
            let dropped = self.widgets.take().is_some();
            if dropped {
                window::kill_timer(&self.proxy, TIMER_WIDGETS);
                window::hide_one(&self.widget_win);
                self.widget_editing = false;
                if self.widget_drag.take().is_some() {
                    window::release_capture();
                }
                self.widget_hit_update();
                log!("widgets: off");
            }
            self.panes_sync();
            self.widget_services();
            if dropped {
                // The layer's visuals, shaped text and services went: give the pages back.
                self.worker.send(Job::TrimWorkingSet);
            }
            return;
        }
        self.widget_area = self.widget_room();
        if self.widgets.is_none() {
            match WidgetLayer::new(&self._core.compositor, &self.widget_win) {
                Ok(l) => {
                    self.widgets = Some(l);
                    log!("widgets: on");
                }
                Err(e) => {
                    log!("widgets: layer failed {:?}", e.code());
                    return;
                }
            }
        }
        let env = self.widget_env();
        let (local, utc) = (local_time(&time::now()), local_time(&time::utc_now()));
        let data = self.wdata.data(self.battery, &self.settings);
        let faces = self.faces(&local, &utc);
        let cells = specs(&self.settings, &data, &local, &utc, &faces);

        if let Some(layer) = self.widgets.as_mut() {
            if let Err(e) = layer.sync(&self.shaper, &cells, &env) {
                log!("widgets: sync failed {:?}", e.code());
            }
        }
        drop(cells);
        // A sheet whose card went is closed with it.
        if let Some((_, CellId::Widget(k))) = self.bento.sheet {
            if !self.pinned(k) {
                self.bento_close_sheet();
            }
        }
        self.place_layer();
        self.widget_hit_update();
        self.bento_art();
        self.attach_photo();
        self.widget_services();
        self.arm_widget_timer(&local);
        self.panes_sync();
    }

    /// The widget data changed (a sample, the battery, the weather, a Focus or track second,
    /// reminders): re-shapes only the lines and faces that differ; the open sheet follows.
    pub(super) fn refresh_widget_texts(&mut self) {
        if self.widgets.is_none() {
            return;
        }
        let env = self.widget_env();
        let (local, utc) = (local_time(&time::now()), local_time(&time::utc_now()));
        let data = self.wdata.data(self.battery, &self.settings);
        let faces = self.faces(&local, &utc);
        let cells = specs(&self.settings, &data, &local, &utc, &faces);
        if let Some(layer) = self.widgets.as_mut() {
            if let Err(e) = layer.update(&self.shaper, &cells, &env) {
                log!("widgets: update failed {:?}", e.code());
            }
        }
        drop(cells);
        self.bento_sheet_refresh();
        // A line may have changed width; the region is rewritten only if a rectangle moved.
        self.widget_hit_update();
        self.panes_sync();
    }

    /// One one-shot timer for the soonest change by the passing of time (a minute boundary,
    /// a second for clocks that show seconds, the Focus timer's or the track's next second);
    /// none when only
    /// events change what is shown.
    pub(super) fn arm_widget_timer(&self, t: &LocalTime) {
        // Behind a full-screen app nobody sees the time pass: `widgets_cover_changed` catches up.
        if self.widgets_covered() {
            window::kill_timer(&self.proxy, TIMER_WIDGETS);
            return;
        }
        let mut next: Option<u32> = None;
        let mut soonest = |ms: u32| next = Some(next.map_or(ms, |n| n.min(ms)));
        for c in self.settings.clocks.iter().filter(|c| c.enabled) {
            soonest(textclock::ms_to_next_change(t, c.shows_seconds()));
        }
        let wake = self.bento_wake();
        for w in self.settings.widgets.iter().filter(|w| w.look.enabled) {
            if let Some(ms) = cells::next_change_ms(w, t, wake) {
                soonest(ms);
            }
        }
        match next {
            Some(ms) => {
                window::set_timer(&self.proxy, TIMER_WIDGETS, ms.max(1));
            }
            None => window::kill_timer(&self.proxy, TIMER_WIDGETS),
        }
    }

    /// A full-screen app came over the widgets or went: their clocks stop, or show the time
    /// now and go on.
    pub(super) fn widgets_cover_changed(&mut self) {
        if self.widgets.is_some() {
            self.on_widget_timer();
        }
    }

    pub(super) fn on_widget_timer(&mut self) {
        self.refresh_widget_texts();
        self.arm_widget_timer(&local_time(&time::now()));
    }

    /// The theme changed: lines that follow the accent are recoloured (nothing is re-shaped).
    pub(super) fn widget_accent_changed(&mut self) {
        if self.widgets.is_none() {
            return;
        }
        let env = self.widget_env();
        let (local, utc) = (local_time(&time::now()), local_time(&time::utc_now()));
        let data = self.wdata.data(self.battery, &self.settings);
        let faces = self.faces(&local, &utc);
        let cells = specs(&self.settings, &data, &local, &utc, &faces);
        if let Some(layer) = self.widgets.as_mut() {
            if let Err(e) = layer.set_accent(&cells, &env) {
                log!("widgets: accent failed {:?}", e.code());
            }
        }
        drop(cells);
    }

    /// One cell's colours changed (the Settings colour wheel): only that cell is repainted.
    pub(super) fn widget_repaint(&mut self, id: CellId) {
        if self.widgets.is_none() {
            return;
        }
        let env = self.widget_env();
        let (local, utc) = (local_time(&time::now()), local_time(&time::utc_now()));
        let data = self.wdata.data(self.battery, &self.settings);
        let faces = self.faces(&local, &utc);
        let cells = specs(&self.settings, &data, &local, &utc, &faces);
        if let Some(layer) = self.widgets.as_mut() {
            if let Err(e) = layer.repaint(id, &cells, &env) {
                log!("widgets: repaint failed {:?}", e.code());
            }
        }
        drop(cells);
    }

    /// Shows the layer (and its hit window just above it) directly above the shell's desktop
    /// host, or above every window. Every slot (HWND_TOPMOST, HWND_TOP, or "after the window
    /// above the host", which skips our own windows) puts the last placed window highest, so
    /// placing the layer first keeps the hit window directly over it.
    fn place_layer(&self) {
        let (a, top) = (&self.widget_area, self.widgets_on_top());
        window::place_widget(&self.widget_win, a, top);
        if let Some(hit) = &self.widget_hit_win {
            window::place_widget(hit, a, top);
        }
        // Above every window the layer would also cover the island:
        // the island goes back on top of the topmost band.
        if top && self.shown && self.state != crate::intent::IslandState::Hidden {
            window::reassert_topmost(&self.surface, &self.proxy);
        }
    }

    /// Re-applies the layer's band and slot after a foreground change; nothing moves when the
    /// layer (and its hit window directly above it) already sit there.
    pub(super) fn restack_layer(&self) {
        let top = self.widgets_on_top();
        if !window::widget_stacked(&self.widget_win, self.widget_hit_win.as_ref(), top) {
            self.place_layer();
        }
    }

    /// Makes the hit window match `hit_plan` for the current state. Called on state changes
    /// only (sync, lock, edit mode, drag start and every drag end, texts that resize a cell),
    /// never from the tick; does nothing when the plan is unchanged. The region shrinks
    /// before the window is shown, so a full-area blocker never appears.
    pub(super) fn widget_hit_update(&mut self) {
        let plan = match self.widgets.as_ref() {
            None => HitPlan::ClickThrough,
            Some(l) => {
                // Unlocked cells take the pointer to be dragged; every Bento card (locked too)
                // takes it for its controls; the open sheet takes it whole.
                let mut unlocked: Vec<Rect> = l
                    .ids()
                    .filter(|&id| !self.cell_locked(id) || l.is_card(id))
                    .filter_map(|id| l.rect(id))
                    .collect();
                if let Some((_, r, _)) = l.sheet() {
                    unlocked.push(Rect {
                        x: r.x,
                        y: r.y,
                        w: r.w,
                        h: r.h,
                    });
                }
                hit_plan(
                    self.widget_editing,
                    self.widget_drag.is_some(),
                    &unlocked,
                    self.widget_area.scale,
                )
            }
        };
        if self.widget_hit.as_ref() == Some(&plan) {
            return;
        }
        let mut fresh = false;
        if plan != HitPlan::ClickThrough && self.widget_hit_win.is_none() {
            match window::create_widget_hit_window::<App>() {
                Ok(w) => {
                    // SAFETY: `self` is the sink the message loop runs; the window is a field
                    // of `self` and detaches itself when dropped.
                    unsafe { w.attach_late::<App>(self as *mut App) };
                    self.widget_hit_win = Some(w);
                    fresh = true;
                }
                Err(e) => {
                    log!("widgets: hit window failed {:?}", e.code());
                    return;
                }
            }
        }
        let applied = match (&plan, &self.widget_hit_win) {
            (HitPlan::Whole, Some(w)) => {
                window::clear_region(w);
                true
            }
            (HitPlan::Cells(r), Some(w)) => window::set_rects_region(w, r),
            _ => true,
        };
        let plan = if applied {
            plan
        } else {
            log!("widgets: hit region refused");
            HitPlan::ClickThrough
        };
        if plan == HitPlan::ClickThrough {
            // Destroying it is what guarantees every click reaches the desktop.
            self.widget_hit_win = None;
        } else if fresh {
            self.place_layer();
        }
        match &plan {
            HitPlan::ClickThrough => log!("widgets: hit click-through"),
            HitPlan::Whole => log!("widgets: hit whole area"),
            HitPlan::Cells(r) => log!("widgets: hit {} cells", r.len()),
        }
        self.widget_hit = Some(plan);
    }

    /// True for messages to the layer or its hit window.
    pub(super) fn is_widget_window(&self, hwnd: windows::Win32::Foundation::HWND) -> bool {
        hwnd == self.widget_win.hwnd()
            || self
                .widget_hit_win
                .as_ref()
                .is_some_and(|w| w.hwnd() == hwnd)
    }

    /// The work area without the strip a resting dock takes.
    fn widget_room(&self) -> monitor::Layout {
        let mut area = monitor::work_layout(self.settings.monitor_pick());
        area.height -= self.dock_strip(&area);
        area
    }

    /// The work area, the dock or DPI may have changed.
    pub(super) fn relayout_widgets(&mut self) {
        if self.widgets.is_some() && self.widget_room() != self.widget_area {
            // The open sheet was placed for the old area; the second hand re-syncs.
            self.bento_close_sheet();
            self.bento.epoch = self.bento.epoch.wrapping_add(1);
            log!("bento: resync (display change)");
            self.sync_widgets();
        }
    }

    /// Edit mode: the layer comes to the front and takes the pointer; a cell can be dragged,
    /// resized with the wheel and restyled from its menu. A click outside every cell ends it.
    pub(super) fn set_widget_editing(&mut self, on: bool) {
        let animate = self.motion_on();
        let Some(layer) = self.widgets.as_mut() else {
            return;
        };
        if on == self.widget_editing {
            return;
        }
        self.widget_editing = on;
        if let Err(e) = layer.set_editing(on, animate) {
            log!("widgets: edit frame failed {:?}", e.code());
        }
        if !on {
            self.widget_drag_end(DragEnd::Commit);
            self.widget_save(true);
        }
        self.widget_hit_update();
        self.place_layer();
        log!("widgets: editing={on}");
    }

    fn client_dip(&self, lparam: LPARAM) -> (f32, f32) {
        let (x, y) = client_point(lparam);
        let k = self.widget_area.scale;
        (x as f32 / k, y as f32 / k)
    }

    pub(super) fn widget_button_down(&mut self, lparam: LPARAM) {
        let p = self.client_dip(lparam);
        log!("input: widget press");
        self.widget_press(p);
    }

    /// A button-down at `p` (DIP in the layer): the pointer and the demo come through here.
    pub(super) fn widget_press(&mut self, p: (f32, f32)) {
        // A Bento control, the open sheet, or a press outside it (Step 10a) comes first.
        if self.bento_on_press(p) {
            return;
        }
        let (unlocked, any) = match self.widgets.as_ref() {
            Some(l) => (l.hit_where(p, |id| !self.cell_locked(id)), l.hit(p)),
            None => (None, None),
        };
        match press_action(self.widget_editing, unlocked, any) {
            Press::Drag(id) => {
                let origin = self.widgets.as_ref().and_then(|l| l.block(id)).map(|b| b.0);
                let anchor0 = self.look_of(id).map(|l| l.anchor);
                let (Some(origin), Some(anchor0)) = (origin, anchor0) else {
                    return;
                };
                self.widget_active = id;
                self.widget_drag = Some(WidgetDrag {
                    id,
                    start: p,
                    origin,
                    anchor0,
                    moved: false,
                });
                // The drag may go anywhere on the work area: the region widens for it.
                self.widget_hit_update();
                if let Some(w) = &self.widget_hit_win {
                    window::set_capture(w);
                }
                log!("widgets: drag {id:?}");
            }
            Press::Select(id) => self.widget_active = id,
            Press::EndEdit => self.set_widget_editing(false),
            Press::Nothing => {}
        }
    }

    pub(super) fn widget_mouse_move(&mut self, wparam: WPARAM, lparam: LPARAM) {
        let (x, y) = client_point(lparam);
        self.panes_light(Some((x as f32, y as f32)));
        if self.bento.slider.is_some() {
            if wparam.0 & MK_LBUTTON == 0 {
                self.bento_button_up(false);
            } else {
                let p = self.client_dip(lparam);
                self.bento_slider_to(p);
            }
            return;
        }
        if self.widget_drag.is_none() {
            return;
        }
        match drag_step(wparam.0 & MK_LBUTTON != 0, window::escape_down()) {
            DragStep::Follow => {
                let p = self.client_dip(lparam);
                self.widget_drag_to(p);
            }
            DragStep::Finish => self.widget_drag_end(DragEnd::Commit),
            DragStep::Cancel => self.widget_drag_end(DragEnd::Cancel),
        }
    }

    /// The pointer of a running drag is at `p` (DIP).
    pub(super) fn widget_drag_to(&mut self, p: (f32, f32)) {
        let Some(d) = self.widget_drag.as_mut() else {
            return;
        };
        if !d.moved && !past_threshold(d.start, p) {
            return;
        }
        d.moved = true;
        let d = *d;
        self.widget_drag_by(d.id, d.origin, (p.0 - d.start.0, p.1 - d.start.1));
    }

    /// Ends a running drag (every end path comes here) and shrinks the hit region back to
    /// the unlocked cells.
    pub(super) fn widget_drag_end(&mut self, how: DragEnd) {
        if let Some(d) = self.widget_drag.take() {
            if how == DragEnd::Cancel {
                self.widget_put_back(d.id, d.anchor0);
            }
            if how != DragEnd::Lost {
                window::release_capture();
            }
            // A press that never passed the threshold moved nothing: nothing to write.
            if how != DragEnd::Cancel && d.moved {
                self.widget_save(true);
            }
            log!("widgets: drag {how:?} moved={}", d.moved);
        }
        self.widget_hit_update();
    }

    /// Moves cell `id` back to `anchor` at once (a cancelled drag).
    pub(super) fn widget_put_back(&mut self, id: CellId, anchor: Anchor) {
        let work = self.widget_work();
        let dpi = self.widget_area.scale;
        let Some(size) = self.widgets.as_ref().and_then(|l| l.block(id)).map(|b| b.1) else {
            return;
        };
        let Some(model) = self.look_mut(id) else {
            return;
        };
        model.anchor = anchor;
        let at = textclock::top_left(anchor, size, work);
        if let Some(layer) = self.widgets.as_mut() {
            if let Err(e) = layer.drag_to(id, at, dpi) {
                log!("widgets: move failed {:?}", e.code());
            }
        }
        self.panes_sync();
    }

    /// WM_CAPTURECHANGED on the hit window: `lparam` is the window that now has the capture.
    pub(super) fn widget_capture_changed(&mut self, lparam: LPARAM) {
        let ours = self
            .widget_hit_win
            .as_ref()
            .is_some_and(|w| w.raw() == lparam.0);
        if !ours && self.widget_drag.is_some() {
            self.widget_drag_end(DragEnd::Lost);
        }
        if !ours && self.bento.slider.is_some() {
            self.bento.slider = None;
            self.bento.scrub = None;
        }
    }

    /// WM_KEYDOWN on the layer's windows (they take no focus, so this is rare; a drag also
    /// checks Esc on every pointer message). Esc cancels a drag, else leaves edit mode.
    pub(super) fn widget_key(&mut self, wparam: WPARAM) -> bool {
        if wparam.0 != usize::from(VK_ESCAPE.0) {
            return false;
        }
        if self.widget_drag.is_some() {
            self.widget_drag_end(DragEnd::Cancel);
        } else if self.bento.sheet.is_some() {
            self.bento_close_sheet();
        } else if self.widget_editing {
            self.set_widget_editing(false);
        }
        true
    }

    /// Moves cell `id` by `delta` from `origin` with edge and centre snapping. The pointer and
    /// the demo both come through here.
    pub(super) fn widget_drag_by(&mut self, id: CellId, origin: (f32, f32), delta: (f32, f32)) {
        let work = self.widget_work();
        let dpi = self.widget_area.scale;
        let Some(size) = self
            .widgets
            .as_ref()
            .and_then(|l| l.block(id))
            .map(|(_, s)| s)
        else {
            return;
        };
        let Some(model) = self.look_mut(id) else {
            return;
        };
        model.anchor = textclock::drag(origin, delta, size, work);
        let at = textclock::top_left(model.anchor, size, work);
        if let Some(layer) = self.widgets.as_mut() {
            if let Err(e) = layer.drag_to(id, at, dpi) {
                log!("widgets: move failed {:?}", e.code());
            }
        }
        self.panes_sync();
    }

    /// WM_LBUTTONDBLCLK on the hit window: Settings opens on the Widgets tab with that cell.
    pub(super) fn widget_double_click(&mut self, lparam: LPARAM) {
        let p = self.client_dip(lparam);
        log!("input: widget double-click");
        self.widget_double_click_at(p);
    }

    /// A double-click at `p` (DIP in the layer): the pointer and the demo come through here.
    pub(super) fn widget_double_click_at(&mut self, p: (f32, f32)) {
        // The first click's press already ended (button-up); a stray capture would outlive it.
        if self.widget_drag.is_some() {
            self.widget_drag_end(DragEnd::Commit);
        }
        let (unlocked, any) = match self.widgets.as_ref() {
            Some(l) => (l.hit_where(p, |id| !self.cell_locked(id)), l.hit(p)),
            None => (None, None),
        };
        let target = double_click_target(self.widget_editing, unlocked, any);
        log!("widgets: double-click -> {target:?}");
        if let Some(id) = target {
            self.widget_active = id;
            self.settings_open_cell(id);
        }
    }

    pub(super) fn widget_button_up(&mut self) {
        let dragged = self.widget_drag.is_some_and(|d| d.moved);
        self.widget_drag_end(DragEnd::Commit);
        self.bento_button_up(dragged);
    }

    /// Right button on the layer: the cell under the pointer becomes the one the menu edits.
    pub(super) fn widget_select_at(&mut self, lparam: LPARAM) {
        let (x, y) = client_point(lparam);
        let k = self.widget_area.scale;
        if let Some(id) = self
            .widgets
            .as_ref()
            .and_then(|l| l.hit((x as f32 / k, y as f32 / k)))
        {
            self.widget_active = id;
        }
    }

    /// WM_MOUSEWHEEL (screen coordinates): size, or letter spacing with Ctrl; over the idle
    /// Timer card, its length.
    pub(super) fn widget_wheel(&mut self, wparam: WPARAM, lparam: LPARAM) {
        let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
        let ctrl = wparam.0 & MK_CONTROL != 0;
        let (sx, sy) = client_point(lparam);
        let a = self.widget_area;
        let p = ((sx - a.x) as f32 / a.scale, (sy - a.y) as f32 / a.scale);
        if !ctrl && self.bento_wheel(p, delta) {
            return;
        }
        let under = self.widgets.as_ref().and_then(|l| l.hit(p));
        let Some(id) = wheel_target(under, self.widget_active, |id| self.cell_locked(id)) else {
            return;
        };
        self.widget_active = id;
        let cmd = wheel_command(delta, ctrl);
        self.widget_apply(id, cmd, false);
        if matches!(cmd, Command::Scale(_)) {
            self.settings_widget_scaled(id);
        }
    }

    /// A customisation from Settings or the demo (size, plate, opacity, lock, reset):
    /// plate changes repaint only that cell, a lock changes only where the layer takes the
    /// pointer, the rest re-lays the layer out. `save`: write settings.json now (button-up);
    /// otherwise the change is live and in memory only (a slider being dragged).
    pub(super) fn widget_customise(&mut self, id: CellId, cmd: Command, save: bool) {
        if let CellId::Widget(k) = id {
            if self.widget_mut(k).is_none() {
                // A kind never pinned is styled before it is switched on: it keeps the look.
                let mut w = Widget::new(k);
                w.look.enabled = false;
                self.settings.widgets.push(w);
                self.dress_new(self.settings.widgets.len() - 1);
            }
        }
        let Some(model) = self.look_mut(id) else {
            return;
        };
        model.apply(cmd);
        match cmd {
            // A Style change rebuilds the card's face too (its ink, unlit dots and palette
            // follow the surface); only the opacity is a repaint.
            Command::PlateOpacity(_) => self.widget_repaint(id),
            Command::ToggleLock => self.widget_hit_update(),
            _ => self.sync_widgets(),
        }
        if save {
            self.widget_save(true);
        }
    }

    /// A widget just added takes the hours of Windows' Region settings. A scripted run keeps
    /// the plain look its pictures are compared with.
    pub(super) fn dress_new(&mut self, i: usize) {
        if self.opts.demo.is_none() {
            if let Some(w) = self.settings.widgets.get_mut(i) {
                crate::platform::locale::region().dress(&mut w.look);
            }
        }
    }

    /// Applies one command to cell `id` and shows the result.
    pub(super) fn widget_apply(&mut self, id: CellId, cmd: Command, save_now: bool) {
        if !applies_to(id, cmd) {
            return;
        }
        let Some(model) = self.look_mut(id) else {
            return;
        };
        model.apply(cmd);
        self.sync_widgets();
        self.widget_save(save_now);
    }

    /// Writes settings.json now, or shortly after the last of a burst of wheel steps.
    /// Scripted runs never write the owner's settings.
    pub(super) fn widget_save(&mut self, now: bool) {
        if self.opts.demo.is_some() {
            return;
        }
        if now {
            window::kill_timer(&self.proxy, TIMER_WIDGETS_SAVE);
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        } else {
            window::set_timer(&self.proxy, TIMER_WIDGETS_SAVE, SAVE_DELAY_MS);
        }
    }

    pub(super) fn on_widget_save_timer(&mut self) {
        self.widget_save(true);
    }

    pub(super) fn clock_menu(&self, flat: bool) -> ClockMenu {
        let active = match self.widget_active {
            CellId::Clock(i) if flat => self.settings.clocks.get(i),
            CellId::Widget(k) if flat => self
                .settings
                .widgets
                .iter()
                .find(|w| w.kind == k)
                .map(|w| &w.look),
            // The tray's "Desktop clock" entry edits the first clock.
            _ => self.settings.clocks.first(),
        };
        let widget = match (flat, self.widget_active) {
            (true, CellId::Widget(k)) => Some(WidgetItems {
                name: k.name(),
                backdrop: self
                    .settings
                    .widgets
                    .iter()
                    .any(|w| w.kind == k && w.look.plate != Plate::Clear),
                timer: k == Kind::Timer,
                toggle: self.bento_timer_labels().1,
                world: (k == Kind::World).then(|| WorldItems {
                    rows: self
                        .settings
                        .widgets
                        .iter()
                        .filter(|w| w.kind == Kind::World)
                        .flat_map(|w| w.zones.iter().map(|z| z.place.to_uppercase()))
                        .collect(),
                    add_only: false,
                }),
                photo: (k == Kind::Photo).then(|| tray::PhotoItems {
                    badge: self.settings.photo_badge,
                    every: cells::photo_every_index(self.settings.photo_every_min),
                }),
                weather: (k == Kind::Weather).then_some(self.settings.weather.fahrenheit),
                stats: (k == Kind::Stats).then(|| self.stats_view()),
            }),
            _ => None,
        };
        ClockMenu {
            exists: active.is_some(),
            enabled: active.is_some_and(|c| c.enabled),
            editing: self.widget_editing,
            shadow: active.is_some_and(|c| c.shadow),
            on_top: self.settings.clocks_on_top,
            align: active.map_or(1, |c| {
                ALIGNS.iter().position(|a| *a == c.align).unwrap_or(1)
            }),
            presets: &PRESET_NAMES,
            colours: &COLOUR_NAMES,
            fonts: &FONT_NAMES,
            can_add: self.settings.clocks.len() < MAX_CLOCKS,
            can_remove: self.settings.clocks.len() > 1,
            flat,
            widget,
        }
    }

    pub(super) fn widgets_menu(&self) -> WidgetsMenu {
        let mut names = [""; KINDS.len()];
        let mut pinned = [false; KINDS.len()];
        for (i, k) in KINDS.iter().enumerate() {
            names[i] = k.name();
            pinned[i] = self.pinned(*k);
        }
        WidgetsMenu {
            names,
            pinned,
            editing: self.widget_editing,
        }
    }

    /// The cell the tray's "Desktop clock" entries edit.
    fn tray_cell(&self) -> CellId {
        CellId::Clock(0)
    }

    /// A "Desktop clock" menu command (also what the demo fires). `flat`: from a right-click
    /// on a cell, which then is the one edited.
    pub(super) fn clock_command(&mut self, id: u32, flat: bool) {
        let Some(action) = clock_action(id) else {
            return;
        };
        log!("widgets: {action:?}");
        let cell = if flat {
            self.widget_active
        } else {
            self.tray_cell()
        };
        match action {
            ClockAction::Model(cmd) => self.widget_apply(cell, cmd, true),
            ClockAction::ToggleEdit => self.set_widget_editing(!self.widget_editing),
            ClockAction::ToggleOnTop => {
                self.settings.clocks_on_top = !self.settings.clocks_on_top;
                self.sync_widgets();
                self.widget_save(true);
            }
            ClockAction::Add => {
                if self.settings.clocks.len() < MAX_CLOCKS {
                    let mut c: TextClock = textclock::preset(Preset::Minimal);
                    c.anchor = textclock::clock_anchor(self.settings.clocks.len());
                    if self.opts.demo.is_none() {
                        crate::platform::locale::region().dress(&mut c);
                    }
                    self.settings.clocks.push(c);
                    self.widget_active = CellId::Clock(self.settings.clocks.len() - 1);
                    self.sync_widgets();
                    self.widget_save(true);
                }
            }
            ClockAction::Remove => {
                if let CellId::Clock(i) = cell {
                    if self.settings.clocks.len() > 1 && i < self.settings.clocks.len() {
                        self.settings.clocks.remove(i);
                        self.widget_active = CellId::Clock(0);
                        self.sync_widgets();
                        self.widget_save(true);
                    }
                }
            }
        }
    }

    /// A "Desktop widgets" menu command (also what the demo fires).
    pub(super) fn widget_command(&mut self, id: u32) {
        let Some(action) = widget_action(id) else {
            return;
        };
        log!("widgets: {action:?}");
        let active = match self.widget_active {
            CellId::Widget(k) => Some(k),
            CellId::Clock(_) => None,
        };
        match action {
            WidgetAction::TogglePin(kind) => {
                let i = self.pin_toggle(kind);
                if self.settings.widgets[i].look.enabled {
                    self.widget_active = CellId::Widget(kind);
                }
            }
            WidgetAction::ToggleBackdrop => {
                if let Some(w) = active.and_then(|k| self.widget_mut(k)) {
                    w.look.plate = match w.look.plate {
                        Plate::Clear => Plate::Dark,
                        _ => Plate::Clear,
                    };
                }
            }
            WidgetAction::Unpin => {
                if let Some(w) = active.and_then(|k| self.widget_mut(k)) {
                    w.look.enabled = false;
                }
            }
            WidgetAction::TimerToggle => self.bento_card_hit(
                CellId::Widget(Kind::Timer),
                crate::render::bento::CardHit::TimerPrimary,
            ),
            // Ends a session, or declines the break a finished one offers.
            WidgetAction::TimerEnd => self.bento_card_hit(
                CellId::Widget(Kind::Timer),
                crate::render::bento::CardHit::TimerSecondary,
            ),
            WidgetAction::ZoneAdd(i) => {
                if let Some(z) = zones::pick(i) {
                    self.world_edit(|w| w.add_zone(z));
                }
            }
            WidgetAction::ZoneRemove(i) => self.world_edit(|w| w.remove_zone(i)),
            WidgetAction::PhotoNext => self.photo_next(),
            WidgetAction::PhotoChoose => self.photo_choose(),
            WidgetAction::PhotoFolder => self.photo_folder_choose(),
            WidgetAction::PhotoEvery(i) => self.set_photo_every(i),
            WidgetAction::PhotoBadge => {
                self.settings.photo_badge = !self.settings.photo_badge;
                log!("photo: badge={}", self.settings.photo_badge);
            }
            // Converted on the PC from the answer already held: no new request.
            WidgetAction::WeatherUnit => {
                let w = &mut self.settings.weather;
                w.fahrenheit = !w.fahrenheit;
                log!("weather: fahrenheit={}", w.fahrenheit);
            }
            WidgetAction::StatsView(v) => self.set_stats_view(v),
        }
        self.sync_widgets();
        self.widget_save(true);
    }

    fn log_cell_rect(&self, id: CellId) {
        if let Some(r) = self.widgets.as_ref().and_then(|l| l.rect(id)) {
            let a = self.widget_area;
            log!(
                "widgets: rect {:?} x={} y={} w={} h={}",
                id,
                a.x + (r.x * a.scale).round() as i32,
                a.y + (r.y * a.scale).round() as i32,
                (r.w * a.scale).round() as i32,
                (r.h * a.scale).round() as i32
            );
        }
    }

    /// `--demo --scenario widgets`: the commands and the drag a pointer would produce (edit
    /// mode; then the White and Dark plates, size 130 %, a drag without edit mode
    /// and the lock), then the layer switched off and on twice (scripts\widgets.ps1 probes and
    /// samples around them).
    pub(super) fn demo_widgets(&mut self, step: u8) {
        log!("demo widgets step {step}");
        let first = CellId::Clock(0);
        match step {
            0 => {
                self.widget_saved =
                    Some((self.settings.clocks.clone(), self.settings.widgets.clone()));
                self.settings.widgets.clear();
                if self.settings.clocks.is_empty() {
                    self.settings
                        .clocks
                        .push(textclock::preset(Preset::Horizon));
                }
                self.settings.clocks[0] = textclock::preset(Preset::Horizon);
                self.widget_active = first;
                self.sync_widgets();
                self.set_widget_editing(true);
            }
            1 => {
                if let Some((origin, _)) = self.widgets.as_ref().and_then(|l| l.block(first)) {
                    self.widget_drag_by(first, origin, (140.0, 90.0));
                }
            }
            2 => self.clock_command(tray::CLOCK_COLOUR_BASE + 7, true),
            3 => self.widget_apply(first, wheel_command(600, true), false),
            4 => self.widget_apply(first, wheel_command(480, false), false),
            5 => {
                self.clock_command(tray::CLOCK_PRESET_BASE + 1, true);
                self.widget_customise(first, Command::Plate(Plate::White), false);
                self.widget_customise(first, Command::PlateOpacity(0.7), true);
            }
            6 => {
                self.clock_command(tray::CLOCK_PRESET_BASE, true);
                self.widget_customise(first, Command::SetScale(1.3), true);
                self.widget_customise(first, Command::Plate(Plate::Dark), true);
            }
            7 => {
                self.set_widget_editing(false);
                // Unlocked, so it drags on the desktop as it is: press at its centre, move,
                // release, the pointer path.
                if let Some(r) = self.widgets.as_ref().and_then(|l| l.rect(first)) {
                    let c = (r.x + r.w * 0.5, r.y + r.h * 0.5);
                    self.widget_press(c);
                    self.widget_drag_to((c.0 - 60.0, c.1 - 30.0));
                    self.widget_drag_end(DragEnd::Commit);
                }
            }
            14 => {
                // A click under the drag threshold, then a double-click: the place is not
                // touched or saved, and Settings opens on the cell (closed again so the script's
                // pointer probes see the desktop).
                let before = self.look_of(first).map(|l| l.anchor);
                if let Some(r) = self.widgets.as_ref().and_then(|l| l.rect(first)) {
                    let c = (r.x + r.w * 0.5, r.y + r.h * 0.5);
                    self.widget_press(c);
                    self.widget_drag_to((c.0 + 2.0, c.1 + 2.0));
                    self.widget_drag_end(DragEnd::Commit);
                    self.widget_double_click_at(c);
                }
                let after = self.look_of(first).map(|l| l.anchor);
                log!(
                    "widgets: click kept the place={} settings selected={:?}",
                    before == after,
                    self.settings_selected()
                );
                self.settings_close();
            }
            8 => self.widget_customise(first, Command::ToggleLock, true),
            9..=12 => self.widget_apply(first, Command::ToggleEnabled, false),
            _ => self.demo_restore(),
        }
        self.log_cell_rect(first);
    }

    fn demo_restore(&mut self) {
        if let Some((clocks, widgets)) = self.widget_saved.take() {
            self.settings.clocks = clocks;
            self.settings.widgets = widgets;
            self.sync_widgets();
        }
    }

    /// `--demo --scenario pins`: every widget pinned, one edited (drag, wheel, colour,
    /// backdrop, the Focus timer started), then all unpinned and the clocks off, so the layer goes
    /// (scripts\widgets.ps1 -Pins samples around them).
    pub(super) fn demo_pins(&mut self, step: u8) {
        log!("demo pins step {step}");
        let pomo = CellId::Widget(Kind::Timer);
        match step {
            0 => {
                self.widget_saved =
                    Some((self.settings.clocks.clone(), self.settings.widgets.clone()));
                self.settings
                    .clocks
                    .iter_mut()
                    .for_each(|c| c.enabled = false);
                self.settings.widgets.clear();
                self.sync_widgets();
            }
            1 => {
                for (i, k) in KINDS.iter().enumerate() {
                    if !self.pinned(*k) {
                        self.widget_command(tray::WIDGET_PIN_BASE + i as u32);
                    }
                }
                log!(
                    "widgets: pinned {}",
                    self.settings
                        .widgets
                        .iter()
                        .filter(|w| w.look.enabled)
                        .count()
                );
            }
            2 => {
                self.widget_active = pomo;
                self.set_widget_editing(true);
                if let Some((origin, _)) = self.widgets.as_ref().and_then(|l| l.block(pomo)) {
                    self.widget_drag_by(pomo, origin, (-60.0, -40.0));
                }
                self.widget_apply(pomo, wheel_command(240, false), false);
                self.widget_apply(pomo, wheel_command(120, true), false);
                self.clock_command(tray::CLOCK_COLOUR_BASE + 4, true);
                self.widget_command(tray::WIDGET_BACKDROP);
                self.widget_command(tray::WIDGET_TIMER_TOGGLE);
                let battery = CellId::Widget(Kind::Battery);
                self.widget_customise(battery, Command::Plate(Plate::Blush), true);
            }
            // The Focus session ends with the editing, not with the unpinning: its island pill
            // and Mochi animations then settle before the last widget goes and the working set
            // is trimmed, so the script's sample after the trim does not count their pages
            // (Phase 6 G5; Step 10a-fix5a).
            3 => {
                self.set_widget_editing(false);
                if self.modules.focus.focus.active() {
                    self.focus_cmd(super::focus::FocusCmd::End);
                }
            }
            // `--scenario showcase`: the clocks stay; System stats under them and the Audio
            // Visualizer card in its home (scripts\widgets.ps1 -Wave shoots them).
            10 => {
                for k in [Kind::Stats, Kind::Visualizer] {
                    if !self.pinned(k) {
                        if let Some(i) = KINDS.iter().position(|x| *x == k) {
                            self.widget_command(tray::WIDGET_PIN_BASE + i as u32);
                        }
                    }
                }
                if let Some(w) = self.widget_mut(Kind::Stats) {
                    w.look.anchor = Anchor { fx: 0.5, fy: 0.66 };
                }
                self.sync_widgets();
                // A colour of its own, so the shots show the whole card tinted.
                let teal = Paint::Fixed(Rgba {
                    r: 0x2E,
                    g: 0xC4,
                    b: 0xB6,
                    a: 255,
                });
                self.widget_customise(CellId::Widget(Kind::Stats), Command::Colour(teal), false);
                log!("widgets: showcase pinned");
            }
            // Settings opens on the first clock and its Size slider is dragged to 200 % (the
            // pointer path); the window closes again before the playing shots.
            12 => {
                let first = CellId::Clock(0);
                self.settings_open_cell(first);
                self.demo_settings_knob(Knob::Size, textclock::SCALE_MAX);
                log!(
                    "widgets: showcase clock scale={:?}",
                    self.look_of(first).map(|l| l.scale)
                );
            }
            13 | 16 => {
                self.settings_close();
                self.log_cell_rect(CellId::Clock(0));
            }
            // `--scenario spacing` (Step 7c-spacing): the first clock shows WEDNESDAY (the
            // widest weekday, in memory only), Settings opens on it and the Letter spacing and
            // Line spacing sliders are dragged to 14 px and 50 % (the pointer path).
            14 => {
                let first = CellId::Clock(0);
                if let Some(l) = self.look_mut(first).and_then(|c| c.lines.first_mut()) {
                    l.template = "WEDNESDAY".to_string();
                }
                self.sync_widgets();
                self.settings_open_cell(first);
                self.demo_settings_knob(Knob::LetterGap, 14.0);
                self.demo_settings_knob(Knob::LineSpacing, 0.5);
                log!(
                    "widgets: spacing letter={:?} line={:?}",
                    self.look_of(first).map(|l| l.letter_gap_dip()),
                    self.look_of(first).map(|l| l.line_spacing)
                );
            }
            // The grouped card scrolled to its last row.
            15 => self.demo_settings_scroll(MAX_DETAIL_ROWS as i32),
            // The stats card goes before the source pauses: its 2 s redraw would show in the
            // paused CPU sample. The clock goes back to 100 %.
            11 => {
                if let Some(i) = KINDS.iter().position(|x| *x == Kind::Stats) {
                    if self.pinned(Kind::Stats) {
                        self.widget_command(tray::WIDGET_PIN_BASE + i as u32);
                    }
                }
                // The clock back to 100 %, so the paused top strip compares with the start.
                self.widget_customise(CellId::Clock(0), Command::SetScale(1.0), false);
                log!("widgets: showcase stats unpinned");
            }
            4 => {
                for (i, k) in KINDS.iter().enumerate() {
                    if self.pinned(*k) {
                        self.widget_command(tray::WIDGET_PIN_BASE + i as u32);
                    }
                }
                log!("widgets: all unpinned, layer={}", self.widgets.is_some());
            }
            _ => self.demo_restore(),
        }
        self.log_cell_rect(pomo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_without_its_lines_shows_no_clock() {
        // A settings.json that was read value by value, or written by hand.
        let s: Settings = serde_json::from_str(
            r#"{ "clocks": [], "widgets": [ { "kind": "calendar", "bento": true, "look": { "enabled": true } } ] }"#,
        )
        .expect("settings");
        assert!(
            !s.widgets[0].look.lines[0].template.is_empty(),
            "the clock's"
        );
        let t = LocalTime {
            year: 2026,
            month: 12,
            day: 26,
            weekday: 6,
            hour: 13,
            minute: 25,
            second: 0,
            millis: 0,
        };
        let face = Some(Face::Audio(Default::default()));
        let cells = specs(
            &s,
            &cells::Data::default(),
            &t,
            &t,
            &[(Kind::Calendar, face)],
        );
        assert!(cells[0].texts.iter().all(String::is_empty));
    }

    #[test]
    fn a_cell_shows_the_plate_its_widget_chose() {
        // Clear on the Clock is its face alone, no card plate, dial or LED card alike (P2,
        // Dot-Matrix Bento Phase 2).
        let t = LocalTime {
            year: 2026,
            month: 12,
            day: 2,
            weekday: 3,
            hour: 10,
            minute: 9,
            second: 0,
            millis: 0,
        };
        let mut s = Settings::default();
        let mut clock = Widget::new(Kind::Clock);
        clock.look.enabled = true;
        for (analog, plate) in [true, false]
            .into_iter()
            .flat_map(|a| textclock::PLATES.map(|p| (a, p)))
        {
            clock.analog = analog;
            clock.look.plate = plate;
            s.widgets = vec![clock.clone()];
            let cells = specs(&s, &cells::Data::default(), &t, &t, &[]);
            let shown = cells
                .iter()
                .find(|c| c.id == CellId::Widget(Kind::Clock))
                .map(|c| c.plate);
            assert_eq!(shown, Some(plate), "analog={analog}");
        }
        // The Battery card keeps its Style, but low power takes it to Obsidian; its text lines
        // stay blank (the card draws the face).
        let mut bat = Widget::new(Kind::Battery);
        bat.look.enabled = true;
        for plate in textclock::PLATES {
            bat.look.plate = plate;
            s.widgets = vec![bat.clone()];
            for (percent, alert) in [(64, false), (12, true)] {
                let b = crate::platform::system::Battery {
                    percent,
                    ac: false,
                    charging: false,
                    secs_left: None,
                };
                let faces = [(
                    Kind::Battery,
                    Some(Face::Battery(super::super::bento::battery_face(Some(b)))),
                )];
                let cells = specs(&s, &cells::Data::default(), &t, &t, &faces);
                let c = cells.iter().find(|c| c.id == CellId::Widget(Kind::Battery));
                let want = if alert { Plate::Dark } else { plate };
                assert_eq!(c.map(|c| c.plate), Some(want), "{plate:?} at {percent}%");
                assert!(c.is_some_and(|c| c.texts.iter().all(String::is_empty)));
            }
        }
    }

    #[test]
    fn menu_ids_map_to_actions() {
        use ClockAction::Model;
        assert_eq!(
            clock_action(tray::CLOCK_SHOW),
            Some(Model(Command::ToggleEnabled))
        );
        assert_eq!(
            clock_action(tray::CLOCK_EDIT),
            Some(ClockAction::ToggleEdit)
        );
        assert_eq!(
            clock_action(tray::CLOCK_ON_TOP),
            Some(ClockAction::ToggleOnTop)
        );
        assert_eq!(clock_action(tray::CLOCK_ADD), Some(ClockAction::Add));
        assert_eq!(clock_action(tray::CLOCK_REMOVE), Some(ClockAction::Remove));
        assert_eq!(
            clock_action(tray::CLOCK_ALIGN_BASE + 2),
            Some(Model(Command::Align(Align::Right)))
        );
        assert_eq!(clock_action(tray::CLOCK_ALIGN_BASE + 3), None);
        assert_eq!(
            clock_action(tray::CLOCK_PRESET_BASE + 3),
            Some(Model(Command::Preset(Preset::Seconds)))
        );
        assert_eq!(
            clock_action(tray::CLOCK_COLOUR_BASE + 1),
            Some(Model(Command::Colour(Paint::Accent)))
        );
        assert_eq!(
            clock_action(tray::CLOCK_COLOUR_BASE + 8),
            Some(Model(Command::Colour(Paint::Fixed(textclock::RED))))
        );
        assert_eq!(clock_action(tray::CLOCK_COLOUR_BASE + 9), None);
        assert_eq!(
            clock_action(tray::CLOCK_PRESET_BASE + 4),
            Some(Model(Command::Preset(Preset::Mond)))
        );
        assert_eq!(
            clock_action(tray::CLOCK_FONT_BASE + 1),
            Some(Model(Command::Font("Bahnschrift")))
        );
        assert_eq!(
            clock_action(tray::CLOCK_FONT_BASE + 9),
            Some(Model(Command::Font("Anurati")))
        );
        assert_eq!(clock_action(tray::CLOCK_FONT_BASE + 10), None);
        assert_eq!(clock_action(0), None);
        // Every table the menu shows has an entry per name.
        assert_eq!(PRESET_NAMES.len(), PRESETS.len());
        assert_eq!(COLOUR_NAMES.len(), COLOURS.len());
    }

    #[test]
    fn widget_menu_ids_map_to_actions() {
        assert_eq!(
            widget_action(tray::WIDGET_PIN_BASE),
            Some(WidgetAction::TogglePin(Kind::Clock))
        );
        assert_eq!(
            widget_action(tray::WIDGET_PIN_BASE + 7),
            Some(WidgetAction::TogglePin(Kind::Stats))
        );
        assert_eq!(
            widget_action(tray::WIDGET_PIN_BASE + 8),
            Some(WidgetAction::TogglePin(Kind::Visualizer))
        );
        assert_eq!(
            widget_action(tray::WIDGET_PIN_BASE + 9),
            Some(WidgetAction::TogglePin(Kind::NowPlaying))
        );
        // Every kind's pin id sits below the next menu command (316).
        assert!(tray::WIDGET_PIN_BASE + KINDS.len() as u32 <= tray::WIDGET_BACKDROP);
        assert_eq!(widget_action(tray::WIDGET_UNPIN), Some(WidgetAction::Unpin));
        assert_eq!(
            widget_action(tray::WIDGET_PHOTO_CHOOSE),
            Some(WidgetAction::PhotoChoose)
        );
        assert_eq!(
            widget_action(tray::WIDGET_PHOTO_BADGE),
            Some(WidgetAction::PhotoBadge)
        );
        assert_eq!(
            widget_action(tray::WIDGET_WEATHER_UNIT),
            Some(WidgetAction::WeatherUnit)
        );
        assert_eq!(
            widget_action(tray::WIDGET_STATS_VIEW_BASE),
            Some(WidgetAction::StatsView(cells::StatsView::Cpu))
        );
        assert_eq!(
            widget_action(tray::WIDGET_STATS_VIEW_BASE + 3),
            Some(WidgetAction::StatsView(cells::StatsView::Net))
        );
        assert_eq!(
            widget_action(tray::WIDGET_STATS_VIEW_BASE + 4),
            Some(WidgetAction::PhotoNext)
        );
        assert_eq!(
            widget_action(tray::WIDGET_PHOTO_FOLDER),
            Some(WidgetAction::PhotoFolder)
        );
        assert_eq!(
            widget_action(tray::WIDGET_PHOTO_EVERY_BASE + 3),
            Some(WidgetAction::PhotoEvery(3))
        );
        assert_eq!(widget_action(tray::WIDGET_PHOTO_EVERY_BASE + 4), None);
        // The last zone pick is still a zone, not a view.
        assert_eq!(
            widget_action(tray::WIDGET_STATS_VIEW_BASE - 1),
            Some(WidgetAction::ZoneAdd(zones::PICKS - 1))
        );
        assert_eq!(
            widget_action(tray::WIDGET_TIMER_END),
            Some(WidgetAction::TimerEnd)
        );
        assert_eq!(widget_action(0), None);
        let add = |i: usize| widget_action(tray::WIDGET_ZONE_ADD_BASE + i as u32);
        assert_eq!(add(0), Some(WidgetAction::ZoneAdd(zones::PICK_LOCAL)));
        assert_eq!(
            add(zones::PICKS - 1),
            Some(WidgetAction::ZoneAdd(zones::PICKS - 1))
        );
        // Right after the zone list: the Stats card's views.
        assert_eq!(
            add(zones::PICKS),
            Some(WidgetAction::StatsView(cells::StatsView::Cpu))
        );
        let remove = |i: u32| widget_action(tray::WIDGET_ZONE_REMOVE_BASE + i);
        assert_eq!(remove(2), Some(WidgetAction::ZoneRemove(2)));
        assert_eq!(remove(3), None);
        // A widget takes every look command but the clock styles.
        let w = CellId::Widget(Kind::Battery);
        assert!(!applies_to(w, Command::Preset(Preset::Mond)));
        assert!(applies_to(w, Command::Scale(1.1)));
        assert!(applies_to(CellId::Clock(0), Command::Preset(Preset::Mond)));
    }

    #[test]
    fn wheel_resizes_and_ctrl_wheel_respaces() {
        let Command::Scale(up) = wheel_command(120, false) else {
            panic!("plain wheel is a size command");
        };
        assert!((up - 1.05).abs() < 1e-6);
        let Command::Scale(down) = wheel_command(-120, false) else {
            panic!("plain wheel is a size command");
        };
        assert!(
            (up * down - 1.0).abs() < 1e-6,
            "one notch back undoes one notch"
        );
        assert_eq!(
            wheel_command(240, true),
            Command::Spacing(2.0 * SPACING_STEP)
        );
        assert_eq!(wheel_command(-120, true), Command::Spacing(-SPACING_STEP));
    }

    #[test]
    fn hit_plan_follows_lock_edit_and_drag() {
        let r = Rect {
            x: 10.2,
            y: 20.0,
            w: 100.0,
            h: 50.5,
        };
        // Everything locked (or nothing shown): no hit window, the desktop gets every click.
        assert_eq!(hit_plan(false, false, &[], 1.5), HitPlan::ClickThrough);
        // Unlocked cells: only their rectangles, rounded outwards to whole pixels.
        assert_eq!(
            hit_plan(false, false, &[r], 1.5),
            HitPlan::Cells(vec![[15, 30, 166, 106]])
        );
        // Edit mode and a running drag take the whole area, whatever is locked.
        assert_eq!(hit_plan(true, false, &[], 1.0), HitPlan::Whole);
        assert_eq!(hit_plan(false, true, &[r], 1.0), HitPlan::Whole);
        // Capped at what one region holds.
        let many = vec![r; window::MAX_HIT_RECTS + 5];
        let HitPlan::Cells(v) = hit_plan(false, false, &many, 1.0) else {
            panic!("unlocked cells give a cell region");
        };
        assert_eq!(v.len(), window::MAX_HIT_RECTS);
        // The measured unlocked clock (logged 670,240 819x305 at 150 %): the region covers the
        // logged rectangle, so the gate's sample at its centre lands in it.
        let clock = Rect {
            x: 446.67,
            y: 160.0,
            w: 546.0,
            h: 203.33,
        };
        let HitPlan::Cells(v) = hit_plan(false, false, &[clock], 1.5) else {
            panic!("an unlocked clock gives a cell region");
        };
        let [l, t, r, b] = v[0];
        assert!(
            l <= 670 && t <= 240 && r >= 670 + 819 && b >= 240 + 305,
            "{:?}",
            v[0]
        );
    }

    #[test]
    fn layer_band_follows_edit_pin_and_desktop() {
        // Directly above the desktop host normally; topmost (under the island) in edit mode,
        // when pinned on top, and while the shell's desktop is in front (Win+D, Refresh).
        assert!(!layer_topmost(false, false, false));
        assert!(layer_topmost(true, false, false));
        assert!(layer_topmost(false, true, false));
        assert!(layer_topmost(false, false, true));
        assert!(layer_topmost(true, true, true));
    }

    #[test]
    fn pointer_intents_respect_the_lock() {
        let (a, b) = (CellId::Clock(0), CellId::Widget(Kind::Stats));
        assert_eq!(press_action(false, Some(a), Some(b)), Press::Drag(a));
        assert_eq!(press_action(false, None, Some(b)), Press::Select(b));
        assert_eq!(press_action(true, None, Some(b)), Press::Select(b));
        assert_eq!(press_action(true, None, None), Press::EndEdit);
        assert_eq!(press_action(false, None, None), Press::Nothing);
        assert_eq!(drag_step(true, false), DragStep::Follow);
        assert_eq!(drag_step(false, false), DragStep::Finish);
        assert_eq!(drag_step(true, true), DragStep::Cancel);
        assert_eq!(drag_step(false, true), DragStep::Cancel);
        // A press moves nothing until the pointer travels 4 DIP (a click, a double-click).
        assert!(!past_threshold((100.0, 100.0), (100.0, 100.0)));
        assert!(!past_threshold((100.0, 100.0), (102.0, 102.0)));
        assert!(!past_threshold((100.0, 100.0), (96.1, 100.0)));
        assert!(past_threshold((100.0, 100.0), (104.0, 100.0)));
        assert!(past_threshold((100.0, 100.0), (97.0, 97.0)));
        // A double-click opens the unlocked cell; a locked one only in edit mode.
        assert_eq!(double_click_target(false, Some(a), Some(a)), Some(a));
        assert_eq!(double_click_target(false, None, Some(b)), None);
        assert_eq!(double_click_target(true, None, Some(b)), Some(b));
        assert_eq!(double_click_target(true, None, None), None);
        let locked = |id: CellId| id == b;
        assert_eq!(wheel_target(Some(a), b, locked), Some(a));
        assert_eq!(wheel_target(Some(b), a, locked), None);
        assert_eq!(wheel_target(None, b, locked), None);
        assert_eq!(wheel_target(None, a, locked), Some(a));
    }

    #[test]
    fn reset_position_is_the_default_anchor() {
        assert_eq!(default_anchor(CellId::Clock(0)), Anchor::default());
        assert_eq!(default_anchor(CellId::Clock(2)), textclock::clock_anchor(2));
        for k in KINDS {
            assert_eq!(
                default_anchor(CellId::Widget(k)),
                Widget::new(k).look.anchor
            );
        }
    }

    #[test]
    fn mouse_coordinates_are_signed() {
        // A second monitor to the left gives negative screen coordinates.
        let l = LPARAM(((-20i16 as u16 as isize) << 16) | (-300i16 as u16 as isize));
        assert_eq!(client_point(l), (-300, -20));
        assert_eq!(client_point(LPARAM((7 << 16) | 9)), (9, 7));
    }
}
