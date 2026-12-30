//! App side of Pilox's own taskbar (ARCHITECTURE §9.15): the dock's window and content while it
//! is on, the restore rule for the Windows taskbar (all taskbar writes run on T2 with the
//! restore file), the app list with its icons, and the dock's clicks. The list follows shell
//! hook messages; there is no polling.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::LPARAM;
use windows::UI::Composition::CompositionDrawingSurface;

use crate::log;
use crate::modules::game::classify::{classify, Fullscreen};
use crate::modules::taskbar::{
    click, dock_apps, holds_dock, merge_pins, needs_room, tray_class, DockAct, Flyout, Icon,
    TaskbarEvent, Trigger, MAX_DOCK,
};
use crate::platform::appbar::DockEdge;
use crate::platform::fullscreen::{FrontWatch, Snapshot};
use crate::platform::window::Window;
use crate::platform::{appbar, fullscreen, guard, monitor, time, window};
use crate::render::taskbar_view::{
    body, dock_hit, fits, icon_px, layout, window_width, DockItem, DockLook, DockTarget,
    TaskbarView, GAP_BOTTOM, LABEL_ROOM, SETTLE_MS, STRIP_H, WINDOW_H,
};
use crate::worker::{Job, P8Job};

use super::App;

pub(super) const TIMER_NOTCH_APPS: usize = 22;
pub(super) const TIMER_NOTCH_CLOCK: usize = 23;
/// The body has stopped moving: the window's region shrinks to it.
pub(super) const TIMER_DOCK_REGION: usize = 48;
/// The window in front has moved or changed its size.
pub(super) const TIMER_DOCK_FRONT: usize = 52;
/// Coalesces a burst of shell hook messages into one enumeration.
const APPS_SETTLE_MS: u32 = 200;
/// Explorer's notifications about the dock's place on the edge.
pub(super) const WM_APP_DOCK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 22;
/// Icons kept: more than the dock shows, so an app that comes back has its own at once.
const MAX_ICONS: usize = 48;
/// RegisterWindowMessage("SHELLHOOK"), set when the dock first registers (0: none yet).
pub(super) static SHELLHOOK_MSG: AtomicU32 = AtomicU32::new(0);

/// The dock while it is on. The view goes before its window (field order).
pub(super) struct Dock {
    pub(super) view: TaskbarView,
    pub(super) window: Window,
    /// The real glass under it (`app/glass.rs`).
    pub(super) lens: Option<super::glass::DockLens>,
    /// Icon surfaces by app; None: the shell has none.
    icons: Vec<(String, Option<CompositionDrawingSurface>)>,
    icons_px: u32,
    /// Asked of T2, not answered yet.
    asked: Vec<String>,
    /// Pixels that wait for the graphics device.
    pending: Vec<Icon>,
    /// The main monitor, physical px, and its scale: read when the displays change, not at
    /// every drawing.
    area: monitor::Layout,
    /// Window rectangle, physical px, `[x, y, w, h]`.
    pub(super) at: [i32; 4],
    pub(super) scale: f32,
    /// The body now, window px `[l, t, r, b]`.
    pub(super) body: [i32; 4],
    /// The body may still be moving out of this wider part, window px.
    moving: Option<[i32; 4]>,
    /// The name label over the dock, window px.
    label: Option<[i32; 4]>,
    pub(super) pointer: Option<DockTarget>,
    pressed: bool,
    /// Auto-hide (app/dock.rs).
    pub(super) hide: super::dock::Hide,
    /// The dock's menu is open.
    pub(super) menu: Option<super::dock::OpenMenu>,
    /// A full-screen window is in front on the monitor.
    full: bool,
    /// `full` is Pilox's own look at the foreground: explorer tells of changes only, so nobody
    /// says what was in full screen before the dock (or explorer) came.
    looked: bool,
    /// The window in front needs the dock's place: the dock goes as if it hid itself.
    pub(super) crowded: bool,
    front: Option<FrontWatch>,
    /// The Windows taskbar is lent for its tray.
    tray: bool,
}

impl Dock {
    pub(super) fn shows(&self) -> bool {
        !self.full && !self.tray
    }

    /// The body on the screen, px.
    fn place(&self) -> [i32; 4] {
        let ([x, y, ..], [l, t, r, b]) = (self.at, self.body);
        [x + l, y + t, x + r, y + b]
    }

    /// Lets only what is drawn show and take the pointer: the window is as wide as the dock can
    /// get. Down to the edge, so the pointer thrown at the bottom still finds the dock; away,
    /// a thin line along the edge brings it back.
    pub(super) fn region(&self) {
        let [_, _, w, h] = self.at;
        let top = (LABEL_ROOM * self.scale).round() as i32;
        if self.hide.settled() {
            let line = (super::dock::EDGE_LINE * self.scale).round().max(1.0) as i32;
            window::set_rects_region(&self.window, &[[0, h - line, w, h]]);
            return;
        }
        let b = self.moving.unwrap_or(self.body);
        let body = [b[0], top, b[2], h];
        match self.label {
            Some(l) => window::set_rects_region(&self.window, &[body, l]),
            None => window::set_rects_region(&self.window, &[body]),
        };
    }
}

/// The Windows taskbar is on the main monitor, and the dock takes its place.
fn main_monitor() -> monitor::Layout {
    monitor::monitor_layout(monitor::MonitorPick::Primary)
}

/// Whether the window in front is on the monitor `area`.
fn is_on(s: &Snapshot, area: &monitor::Layout) -> bool {
    s.fg.monitor
        .contains((area.x + area.width / 2, area.y + area.height / 2))
}

/// Whether a full-screen window is in front on the monitor `area`.
fn covers(s: &Snapshot, area: &monitor::Layout) -> bool {
    classify(&s.fg) != Fullscreen::None && is_on(s, area)
}

fn covered(area: &monitor::Layout) -> bool {
    fullscreen::snapshot().is_some_and(|s| covers(&s, area))
}

/// Windows that say nothing about the dock's place (those on another monitor say nothing either):
/// the shell's own, opened from the dock, and Pilox's but for Settings. Pure.
fn says_nothing(own: bool, class: &str) -> bool {
    holds_dock(class) || own && class != "PiloxSettings"
}

/// Shell hook codes that change the list or what is in front (titles and flashes do not). Pure.
fn list_changed(code: usize) -> bool {
    const CREATED: usize = 1;
    const DESTROYED: usize = 2;
    const ACTIVATED: usize = 4;
    const REPLACED: usize = 13;
    const HIGH: usize = 0x8000;
    matches!(code & !HIGH, CREATED | DESTROYED | ACTIVATED | REPLACED)
}

impl App {
    /// Where the restore file lives: the data folder (`--data-dir` in tests).
    fn restore_dir(&self) -> Option<std::path::PathBuf> {
        self.opts
            .data_dir
            .clone()
            .or_else(crate::store::settings::data_dir)
    }

    fn taskbar_rule(&mut self, trigger: Trigger, enabled: bool) {
        if let Some(dir) = self.restore_dir() {
            self.worker.send(Job::P8(P8Job::Taskbar {
                trigger,
                enabled,
                dir,
            }));
        }
    }

    /// At the late start: repairs a forced kill's leftover and shows the dock when it is on.
    pub(super) fn taskbar_start(&mut self) {
        let on = self.settings.taskbar_notch;
        // Without a dock the owner keeps the Windows taskbar.
        if !(on && self.dock_show(Trigger::Start)) {
            self.taskbar_rule(Trigger::Start, false);
        }
    }

    /// The owner's switch (Settings › Desktop) or a demo step.
    pub(super) fn taskbar_set(&mut self, on: bool, persist: bool) {
        if on == self.modules.taskbar.enabled {
            return;
        }
        if on {
            if !self.dock_show(Trigger::Enable) {
                return;
            }
        } else {
            self.dock_hide(Some(Trigger::Disable));
            self.relayout_widgets();
        }
        if persist {
            self.settings.taskbar_notch = on;
            if self.opts.demo.is_none() {
                self.worker.send(Job::SaveSettings(self.settings.to_json()));
            }
        }
        self.settings_refresh();
    }

    /// Windows ends the session and Pilox with it, without its exit: the owner's taskbar back
    /// before this returns, or it would hide itself at the next sign-in. The one time T0 waits
    /// for explorer: nothing runs after this.
    pub(super) fn taskbar_session_end(&mut self) {
        if !self.modules.taskbar.enabled {
            return;
        }
        if let Some(dir) = self.restore_dir() {
            guard::apply(Trigger::Exit, false, &dir, &mut None);
        }
        self.dock_hide(None);
    }

    /// Explorer has made a new taskbar: it restarted, or the main monitor's scale changed. What
    /// Pilox had asked of the old one is asked again; what is still there takes no harm.
    pub(super) fn on_taskbar_created(&mut self) {
        log!("taskbar: explorer has a new one");
        self.worker.send(Job::P8(P8Job::TrayIcon {
            hwnd: self.proxy.raw(),
            msg: crate::event::WM_APP_TRAY,
        }));
        if !self.late_started {
            // The late start asks for the rest.
            return;
        }
        if self.modules.taskbar.enabled {
            self.taskbar_rule(Trigger::Enable, true);
            if let Some(d) = self.dock.as_mut() {
                d.tray = false;
                d.full = covered(&d.area);
                d.looked = d.full;
            }
            self.draw_dock();
            self.dock_visibility();
            self.dock_place(DockEdge::Watch);
        }
        self.full_screen_watch(true);
        // The desktop's window is new too: the widgets go above it, their glass looks at it.
        self.check_foreground();
        self.lens_sync();
    }

    /// At exit (before the worker goes): the owner's taskbar back.
    pub(super) fn taskbar_exit(&mut self) {
        let on = self.modules.taskbar.enabled || self.settings.taskbar_notch;
        self.dock_hide(on.then_some(Trigger::Exit));
    }

    /// Builds the dock and hides the Windows taskbar. False when it could not be made.
    fn dock_show(&mut self, why: Trigger) -> bool {
        if self.dock.is_none() {
            let created = window::create_notch_window::<App>().and_then(|w| {
                let v = TaskbarView::new(&self._core.compositor, &w, &self.scene.roles)?;
                Ok((w, v))
            });
            match created {
                Ok((window, view)) => {
                    // SAFETY: `self` is the sink the message loop runs; the window is a field
                    // of `self` and detaches itself when dropped.
                    unsafe { window.attach_late::<App>(self as *mut App) };
                    let msg = appbar::register_shell_hook(&window);
                    SHELLHOOK_MSG.store(msg, Ordering::Relaxed);
                    let area = main_monitor();
                    let full = covered(&area);
                    self.dock = Some(Dock {
                        view,
                        window,
                        lens: None,
                        icons: Vec::new(),
                        icons_px: 0,
                        asked: Vec::new(),
                        pending: Vec::new(),
                        area,
                        at: [0; 4],
                        scale: 1.0,
                        body: [0; 4],
                        moving: None,
                        label: None,
                        pointer: None,
                        pressed: false,
                        hide: super::dock::Hide::default(),
                        menu: None,
                        full,
                        looked: full,
                        crowded: false,
                        front: None,
                        tray: false,
                    });
                }
                Err(e) => {
                    log!("taskbar: dock failed {:?}", e.code());
                    return false;
                }
            }
        }
        self.modules.taskbar.enabled = true;
        // The Windows taskbar goes first: the place on the edge and the icons take T2 a moment.
        self.taskbar_rule(why, true);
        self.draw_dock();
        self.on_notch_apps_timer();
        if self.motion_on() {
            if let Some(d) = &self.dock {
                if let Err(e) = d.view.enter(d.scale) {
                    log!("taskbar: enter {:?}", e.code());
                }
            }
        }
        self.lens_sync();
        self.dock_place(DockEdge::Watch);
        self.dock_rest_first();
        // The widgets make room for it.
        self.relayout_widgets();
        log!("taskbar: dock shown");
        true
    }

    /// Takes the dock down and, for `why`, gives the owner's taskbar back (first of all).
    fn dock_hide(&mut self, why: Option<Trigger>) {
        if let Some(why) = why {
            // At once: T2 may be waiting for a server or for explorer.
            appbar::give_taskbar_back();
            self.taskbar_rule(why, false);
        }
        let was = self.modules.taskbar.enabled;
        self.modules.taskbar.enabled = false;
        self.modules.taskbar.apps.clear();
        self.modules.taskbar.seen.clear();
        self.dock_lens_stop();
        self.dock_place(DockEdge::Leave);
        if let Some(d) = self.dock.take() {
            appbar::deregister_shell_hook(&d.window);
            drop(d);
            self.release_if_unused();
        }
        for t in [
            TIMER_NOTCH_APPS,
            TIMER_NOTCH_CLOCK,
            TIMER_DOCK_REGION,
            TIMER_DOCK_FRONT,
            super::dock::TIMER_DOCK_HIDE,
            super::dock::TIMER_DOCK_LENS,
        ] {
            window::kill_timer(&self.proxy, t);
        }
        if was {
            log!("taskbar: dock hidden");
        }
    }

    pub(super) fn on_taskbar(&mut self, ev: TaskbarEvent) {
        if !self.modules.taskbar.enabled {
            return;
        }
        match ev {
            TaskbarEvent::Apps(pins, windows) => {
                let m = &mut self.modules.taskbar;
                m.windows_pins = pins;
                m.windows = windows;
                self.dock_list();
                self.dock_ask_icons();
                self.draw_dock();
                self.dock_foreground();
                // The foreground hook does not tell of a window that came without the focus.
                self.on_desktop_timer();
            }
            TaskbarEvent::NoPopup => self.dock_lend_tray(),
            TaskbarEvent::LoanRefused => {
                // One of its own parts may be in front by now.
                if !tray_class(&window::class_of(window::foreground())) {
                    self.dock_take_back();
                }
            }
            TaskbarEvent::Icons(px, icons) => {
                let Some(d) = self.dock.as_mut().filter(|d| d.icons_px == px) else {
                    return;
                };
                d.asked.retain(|k| icons.iter().all(|(i, _)| i != k));
                d.pending.extend(icons);
                self.dock_upload();
            }
        }
    }

    /// The dock's apps from the last look at the pins and the windows.
    pub(super) fn dock_list(&mut self) {
        let m = &mut self.modules.taskbar;
        let pins = merge_pins(
            &m.windows_pins,
            &self.settings.dock_pins,
            &self.settings.dock_unpinned,
        );
        let room = self
            .dock
            .as_ref()
            .map_or(MAX_DOCK, |d| fits(d.area.width as f32 / d.area.scale));
        m.apps = dock_apps(&pins, &m.windows, &mut m.seen, room);
    }

    /// Asks T2 for the icons the dock does not have yet, at the monitor's scale.
    pub(super) fn dock_ask_icons(&mut self) {
        let Some(d) = self.dock.as_mut() else {
            return;
        };
        let px = icon_px(d.area.scale);
        if d.icons_px != px {
            d.icons_px = px;
            d.icons.clear();
            d.asked.clear();
            d.pending.clear();
        }
        let list: Vec<(String, String)> = self
            .modules
            .taskbar
            .apps
            .iter()
            .filter(|a| {
                d.icons.iter().all(|(k, _)| *k != a.key)
                    && d.pending.iter().all(|(k, _)| *k != a.key)
                    && !d.asked.contains(&a.key)
            })
            .map(|a| (a.key.clone(), a.icon.clone()))
            .collect();
        if list.is_empty() {
            return;
        }
        d.asked.extend(list.iter().map(|(k, _)| k.clone()));
        self.worker.send(Job::P8(P8Job::DockIcons(px, list)));
    }

    /// The dock's icons live on the shared graphics device.
    pub(super) fn dock_needs_device(&self) -> bool {
        self.dock
            .as_ref()
            .is_some_and(|d| !d.pending.is_empty() || d.icons.iter().any(|(_, i)| i.is_some()))
    }

    /// Uploads the waiting icons (the device is requested when missing; `attach_device` and
    /// `request_device` call back here).
    pub(super) fn dock_upload(&mut self) {
        if self.dock.as_ref().is_none_or(|d| d.pending.is_empty()) {
            return;
        }
        let Some(art) = self.artwork.as_ref() else {
            self.request_device();
            return;
        };
        let Some(d) = self.dock.as_mut() else {
            return;
        };
        for (key, pixels) in std::mem::take(&mut d.pending) {
            let surface = pixels.and_then(|p| match art.new_surface(d.icons_px, &p) {
                Ok(s) => Some(s),
                Err(e) => {
                    log!("taskbar: icon upload {:?}", e.code());
                    None
                }
            });
            d.icons.push((key, surface));
        }
        // The oldest that are not on the dock go first.
        let apps = &self.modules.taskbar.apps;
        while d.icons.len() > MAX_ICONS {
            let old = d
                .icons
                .iter()
                .position(|(k, _)| apps.iter().all(|a| a.key != *k));
            d.icons.remove(old.unwrap_or(0));
        }
        self.draw_dock();
    }

    /// A shell hook message: a window came, went or came to the front.
    pub(super) fn on_shell_hook(&mut self, code: usize) {
        if self.modules.taskbar.enabled && list_changed(code) {
            window::set_timer(&self.proxy, TIMER_NOTCH_APPS, APPS_SETTLE_MS);
        }
        // Pilox Remote's Open Windows row (registered only while a phone has Apps open).
        self.deck_apps_windows_changed();
    }

    pub(super) fn on_notch_apps_timer(&mut self) {
        if self.modules.taskbar.enabled {
            self.worker.send(Job::P8(P8Job::DockApps));
        }
    }

    /// The displays changed: the main monitor may be another one, or have another size.
    pub(super) fn dock_relayout(&mut self) {
        let Some(d) = self.dock.as_mut() else {
            return;
        };
        d.area = main_monitor();
        // Windows moves windows by itself when a monitor goes: the place is set again even when
        // it is the old one.
        d.at = [0; 4];
        self.dock_list();
        self.dock_ask_icons();
        self.draw_dock();
        self.lens_sync();
    }

    /// Lays the dock out on its monitor and draws it: a new list, icons, a minute, a display
    /// change.
    pub(super) fn draw_dock(&mut self) {
        let motion = self.motion_on();
        let Some(d) = self.dock.as_mut() else {
            return;
        };
        let area = d.area;
        let s = area.scale;
        let mon_w = area.width as f32 / s;
        let win_w = window_width(mon_w);
        let apps = &self.modules.taskbar.apps;
        let front = window::foreground();
        let items: Vec<DockItem<'_>> = apps
            .iter()
            .map(|a| DockItem {
                key: &a.key,
                name: &a.name,
                icon: d
                    .icons
                    .iter()
                    .find(|(k, _)| *k == a.key)
                    .and_then(|(_, i)| i.as_ref()),
                running: !a.windows.is_empty(),
                active: a.windows.contains(&front),
            })
            .collect();
        let t = time::now();
        let look = DockLook {
            scale: s,
            window_w: win_w,
            apps: &items,
            clock: &time::time_string(&t),
            date: &time::date_string(&t),
            motion,
        };
        if let Err(e) = d.view.set(&self.shaper, &look) {
            log!("taskbar: draw {:?}", e.code());
        }
        let px = |v: f32| (v * s).round() as i32;
        let (w, h) = (px(win_w), px(WINDOW_H));
        let at = [
            area.x + (area.width - w) / 2,
            area.y + area.height - h,
            w,
            h,
        ];
        let b = body(win_w, items.len());
        let now = [px(b.x), px(b.y), px(b.x + b.w), px(b.y + b.h)];
        let was = d.body;
        if at != d.at || s != d.scale {
            d.at = at;
            d.scale = s;
            if d.shows() {
                window::place_dock(&d.window, at);
            }
        }
        if now != was {
            d.body = now;
            // Both the old and the new body while it moves.
            let l = if was[2] > 0 {
                was[0].min(now[0])
            } else {
                now[0]
            };
            d.moving = Some([l, now[1], was[2].max(now[2]), now[3]]);
            d.region();
            window::set_timer(&self.proxy, TIMER_DOCK_REGION, SETTLE_MS);
            self.dock_lens_look();
        }
        window::set_timer(
            &self.proxy,
            TIMER_NOTCH_CLOCK,
            time::ms_to_next_minute(t.wSecond, t.wMilliseconds),
        );
    }

    /// Whether explorer tells the dock about full-screen windows. It is never asked to keep the
    /// dock's place free: a maximised window has to get the whole monitor (the owner,
    /// 2026-12-26), and a new work area stops the whole desktop for 0.45 to 1.5 s.
    fn dock_place(&self, edge: DockEdge) {
        if let Some(d) = &self.dock {
            self.worker.send(Job::P8(P8Job::DockPlace {
                hwnd: d.window.hwnd().0 as isize,
                msg: WM_APP_DOCK,
                edge,
            }));
        }
    }

    /// The part of `area` (the widgets' work area) a dock that rests on screen takes, px.
    pub(super) fn dock_strip(&self, area: &monitor::Layout) -> i32 {
        let Some(d) = &self.dock else { return 0 };
        let same = d.area.x == area.x && d.area.width == area.width;
        if self.settings.dock_autohide || !same {
            return 0;
        }
        let top = d.area.y + d.area.height - (STRIP_H * d.area.scale).round() as i32;
        (area.y + area.height - top).max(0)
    }

    pub(super) fn on_dock_region_timer(&mut self) {
        if let Some(d) = self.dock.as_mut() {
            d.moving = None;
            d.hide.arrived();
            d.region();
        }
    }

    /// Explorer's word about the dock's edge: a full-screen window came or went there, or
    /// something about the bars changed (its own may be back).
    pub(super) fn on_dock_message(&mut self, what: usize, on: bool) {
        if what != appbar::ABN_FULLSCREENAPP {
            self.dock_alone();
            return;
        }
        let Some(d) = self.dock.as_mut() else {
            return;
        };
        // Explorer says it of a maximised window too, since that covers the monitor now. The dock
        // would be gone until the window is, and the edge could not bring it back.
        let ordinary = |s: Snapshot| {
            let f = &s.fg;
            !(f.own || f.shell || f.hidden) && is_on(&s, &d.area) && !covers(&s, &d.area)
        };
        if on && fullscreen::snapshot().is_some_and(ordinary) {
            log!("taskbar: a maximised window, not full screen");
            self.dock_look();
            return;
        }
        d.looked = false;
        if d.full != on {
            d.full = on;
            log!("taskbar: full screen {}", if on { "on" } else { "off" });
            self.dock_visibility();
        }
    }

    fn dock_visibility(&mut self) {
        self.dock_point(None, false);
        if let Some(d) = &self.dock {
            if d.shows() {
                window::place_dock(&d.window, d.at);
            } else {
                window::hide_dock(&d.window);
            }
        }
        self.dock_rest();
        self.lens_sync();
    }

    /// Another window came to the front: the lent Windows taskbar goes back into hiding once
    /// the owner is done with its tray, and one that explorer brought back is hidden again.
    pub(super) fn dock_foreground(&mut self) {
        if self.dock.is_none() {
            return;
        }
        self.dock_look();
        if self.dock.as_ref().is_some_and(|d| d.tray) {
            if !tray_class(&window::class_of(window::foreground())) {
                self.dock_take_back();
            }
        } else {
            self.dock_alone();
            // Start, quick settings or the hidden icons held an auto-hiding dock.
            self.dock_rest();
        }
    }

    /// What the window in front leaves the dock: nothing (full screen), its place, or not even
    /// that. Runs when another window comes to the front and when that one has moved.
    pub(super) fn dock_look(&mut self) {
        let Some(d) = self.dock.as_mut() else {
            return;
        };
        let snap = fullscreen::snapshot();
        let covers = snap.is_some_and(|s| covers(&s, &d.area));
        // Explorer's word stands while the owner works on another monitor; this look only adds
        // what explorer leaves out, and takes its own word back.
        let turned = if covers { !d.full } else { d.looked };
        if turned {
            (d.full, d.looked) = (covers, covers);
            log!("taskbar: full screen {}", if covers { "on" } else { "off" });
        }
        let was = d.crowded;
        match &snap {
            Some(s) if says_nothing(s.fg.own, &s.class_name()) || !is_on(s, &d.area) => {}
            Some(s) => {
                let there = !(s.fg.shell || s.fg.hidden);
                // A dialog in front of a maximised app: the app still needs the place.
                d.crowded = there
                    && [Some(s.fg.window), s.owner()]
                        .into_iter()
                        .flatten()
                        .map(|w| [w.left, w.top, w.right, w.bottom])
                        .any(|w| needs_room(w, d.place(), d.scale));
                if d.front.as_ref().is_none_or(|f| f.hwnd != s.hwnd) {
                    // The old hook goes first: both use the same place for the window.
                    d.front = None;
                    if there {
                        d.front = FrontWatch::install(&self.proxy, TIMER_DOCK_FRONT, s);
                    }
                }
            }
            None => d.crowded = false,
        }
        let now = d.crowded;
        if turned {
            self.dock_visibility();
        }
        if now != was {
            log!("taskbar: place {}", if now { "needed" } else { "free" });
            if now {
                self.dock_rest();
            } else if !self.settings.dock_autohide {
                self.dock_return();
            }
        }
    }

    pub(super) fn on_dock_front_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_DOCK_FRONT);
        self.dock_look();
    }

    /// Without the popup the whole Windows taskbar comes for its tray, until another window is
    /// in front.
    fn dock_lend_tray(&mut self) {
        if let Some(d) = self.dock.as_mut() {
            d.tray = true;
            self.worker.send(Job::P8(P8Job::DockTray(true)));
            self.dock_visibility();
            log!("taskbar: tray lent");
        }
    }

    /// The owner is done with the lent taskbar, or never got to see it.
    fn dock_take_back(&mut self) {
        let Some(d) = self.dock.as_mut().filter(|d| d.tray) else {
            return;
        };
        d.tray = false;
        self.worker.send(Job::P8(P8Job::DockTray(false)));
        self.dock_visibility();
        log!("taskbar: tray closed");
    }

    /// Hides the Windows taskbar again when explorer brought it back by itself.
    fn dock_alone(&self) {
        let lent = self.dock.as_ref().is_none_or(|d| d.tray);
        if !lent && appbar::keep_taskbar_hidden() {
            log!("taskbar: hidden again");
        }
    }

    /// Where a dock-window point (client px) lands.
    pub(super) fn dock_target(&self, lparam: LPARAM) -> Option<DockTarget> {
        let d = self.dock.as_ref()?;
        let (x, y) = crate::intent::client_point(lparam.0);
        let (x, y) = (x as f32 / d.scale, y as f32 / d.scale);
        // The gap under the body counts as the body: throwing the pointer at the edge is how a
        // taskbar is used.
        let y = if y >= WINDOW_H - GAP_BOTTOM {
            WINDOW_H - GAP_BOTTOM - 1.0
        } else {
            y
        };
        let w = d.at[2] as f32 / d.scale;
        dock_hit((x, y), w, self.modules.taskbar.apps.len())
    }

    pub(super) fn dock_move(&mut self, lparam: LPARAM) {
        self.dock_return();
        let t = self.dock_target(lparam);
        let pressed = self.dock.as_ref().is_some_and(|d| d.pressed);
        if let Some(d) = &self.dock {
            if d.pointer.is_none() {
                window::track_mouse_leave(d.window.hwnd());
            }
        }
        self.dock_point(t, pressed);
        let (x, y) = crate::intent::client_point(lparam.0);
        self.dock_light(Some((x as f32, y as f32)));
    }

    pub(super) fn dock_leave(&mut self) {
        // The menu holds what it was opened on.
        if self.dock.as_ref().is_some_and(|d| d.menu.is_some()) {
            return;
        }
        self.dock_point(None, false);
        self.dock_light(None);
        self.dock_rest();
    }

    pub(super) fn dock_down(&mut self, lparam: LPARAM) {
        let t = self.dock_target(lparam);
        self.dock_point(t, true);
    }

    pub(super) fn dock_point(&mut self, t: Option<DockTarget>, pressed: bool) {
        let Some(d) = self.dock.as_mut() else {
            return;
        };
        if (d.pointer, d.pressed) == (t, pressed) {
            return;
        }
        let other = d.pointer != t;
        d.pointer = t;
        d.pressed = pressed;
        let keys: Vec<&str> = self
            .modules
            .taskbar
            .apps
            .iter()
            .map(|a| a.key.as_str())
            .collect();
        if let Err(e) = d.view.point(t, pressed, &keys) {
            log!("taskbar: hover {:?}", e.code());
        }
        if other {
            self.dock_name(t);
        }
    }

    /// Shows the name of `t` over it, or takes the label away.
    pub(super) fn dock_name(&mut self, t: Option<DockTarget>) {
        let motion = self.motion_on();
        let apps = &self.modules.taskbar.apps;
        let name = t.and_then(|t| Some((t, super::dock::name_of(t, apps)?)));
        let Some(d) = self.dock.as_mut() else {
            return;
        };
        let what = name.as_ref().map(|(t, n)| (*t, n.as_str()));
        match d.view.name(&self.shaper, what, apps.len(), motion) {
            Ok(r) => {
                d.label = r;
                d.region();
            }
            Err(e) => log!("taskbar: label {:?}", e.code()),
        }
    }

    /// The button came up over the dock: a click when it went down on the same target.
    pub(super) fn dock_up(&mut self, lparam: LPARAM) {
        let t = self.dock_target(lparam);
        let click = self
            .dock
            .as_ref()
            .is_some_and(|d| d.pressed && d.pointer == t);
        self.dock_point(t, false);
        if let (true, Some(t)) = (click, t) {
            log!("input: dock click");
            self.dock_click(t);
        }
    }

    /// The last app of the dock, for `--demo`: hovered, or clicked.
    pub(super) fn demo_dock(&mut self, click: bool) {
        let last = self.modules.taskbar.apps.len().checked_sub(1);
        let Some(t) = last.map(DockTarget::App) else {
            return;
        };
        if click {
            self.dock_click(t);
        } else {
            self.dock_point(Some(t), false);
        }
    }

    /// `--demo`: the right click on the last app, as the window procedure gets it (the menu's
    /// modal loop runs without a borrow of the app).
    pub(super) fn demo_dock_menu(&mut self) {
        let n = self.modules.taskbar.apps.len();
        let Some(d) = &self.dock else {
            return;
        };
        let x = d.body[0] as f32 / d.scale
            + layout(n)
                .0
                .into_iter()
                .find(|(t, ..)| Some(*t) == n.checked_sub(1).map(DockTarget::App))
                .map_or(0.0, |(_, x, w)| x + w * 0.5);
        let (x, y) = ((x * d.scale) as isize, (d.body[1] + d.body[3]) as isize / 2);
        let up = windows::Win32::UI::WindowsAndMessaging::WM_RBUTTONUP;
        window::post_message(d.window.raw(), up, 0, (y << 16) | x);
    }

    pub(super) fn dock_click(&mut self, t: DockTarget) {
        let worker = &self.worker;
        let open = |s: &str| {
            worker.send(Job::P8(P8Job::Open(s.to_owned())));
        };
        let flyout = |f: Flyout| {
            worker.send(Job::P8(P8Job::DockFlyout(f)));
        };
        match t {
            DockTarget::Start => appbar::open_start(),
            DockTarget::Search => open(appbar::SEARCH_TARGET),
            DockTarget::Quick => flyout(Flyout::Quick),
            DockTarget::Clock => flyout(Flyout::Notifications),
            DockTarget::Tray => {
                if let Some(at) = self.dock_over(t) {
                    self.dock_name(None);
                    self.worker.send(Job::P8(P8Job::DockPopup(at)));
                }
            }
            DockTarget::App(i) => {
                let act = self
                    .modules
                    .taskbar
                    .apps
                    .get(i)
                    .and_then(|a| click(a, window::foreground()));
                log!(
                    "taskbar: app {}",
                    match act {
                        Some(DockAct::Launch(_)) => "started",
                        Some(DockAct::Activate(_)) => "to the front",
                        Some(DockAct::Minimise(_)) => "put away",
                        None => "without a window",
                    }
                );
                match act {
                    Some(DockAct::Launch(target)) => open(&target),
                    Some(DockAct::Activate(h)) => {
                        if !appbar::activate(h) {
                            // Windows' foreground lock: T2 asks the insistent way.
                            worker.send(Job::P8(P8Job::FocusWindow(h)));
                        }
                    }
                    Some(DockAct::Minimise(h)) => appbar::minimise(h),
                    None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_flashes_do_not_list_the_windows_again() {
        for code in [1, 2, 4, 0x8004, 13] {
            assert!(list_changed(code), "{code:#x}");
        }
        for code in [0, 3, 5, 6, 0x8006, 8] {
            assert!(!list_changed(code), "{code:#x}");
        }
    }

    #[test]
    fn only_apps_and_settings_say_whether_the_place_is_needed() {
        assert!(says_nothing(false, "Windows.UI.Core.CoreWindow"), "Start");
        assert!(says_nothing(true, "PiloxNotch"), "the dock itself");
        assert!(!says_nothing(true, "PiloxSettings"));
        assert!(!says_nothing(false, "Chrome_WidgetWin_1"));
        // The desktop: nothing is in the way there.
        assert!(!says_nothing(false, "Progman"));
    }
}
