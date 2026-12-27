//! The dock's menu, its names and its auto-hide (ARCHITECTURE §9.15). The auto-hiding dock
//! waits past the edge with a thin line of its window left to find it by: the pointer's own
//! messages bring it back, one-shot timers put it away, and nothing polls.

use windows::Win32::Foundation::LPARAM;

use crate::log;
use crate::modules::taskbar::{holds_dock, label, launch_target, toggle_pin, DockApp};
use crate::platform::tray::{self, DockAppItems, DockMenu, MenuModel};
use crate::platform::{appbar, window};
use crate::render::settings_view::Category;
use crate::render::taskbar_view::{body, layout, DockTarget, TUCK_MS};
use crate::worker::{Job, P8Job};

use super::App;

/// The pointer has left the dock for long enough.
pub(super) const TIMER_DOCK_HIDE: usize = 49;
/// The dock has been away for long enough to let its glass go.
pub(super) const TIMER_DOCK_LENS: usize = 50;
/// How long the dock stays after the pointer left it, and after it was switched on.
const LEAVE_MS: u32 = 550;
const FIRST_MS: u32 = 1800;
/// A quick look back finds the glass still running.
const LENS_GRACE_MS: u32 = 2500;
/// The line along the edge that brings the dock back, DIP.
pub(super) const EDGE_LINE: f32 = 2.0;
/// Air between the dock's body and its menu, px.
const MENU_GAP: i32 = 8;

/// Where an auto-hiding dock is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Hide {
    away: bool,
    /// The slide past the edge is over.
    out: bool,
    /// The glass was let go.
    pub(super) dark: bool,
}

impl Hide {
    /// Away, with nothing left to see.
    pub(super) fn settled(self) -> bool {
        self.away && self.out
    }

    pub(super) fn arrived(&mut self) {
        self.out = self.away;
    }
}

/// The dock's menu while it is open.
pub(super) struct OpenMenu {
    /// The app it is about.
    key: Option<String>,
    /// The window that was in front: it is again when the menu is only dismissed.
    front: isize,
}

/// What the label says about a target. Pure.
pub(super) fn name_of(t: DockTarget, apps: &[DockApp]) -> Option<String> {
    Some(match t {
        DockTarget::Start => "Start".into(),
        DockTarget::Search => "Search".into(),
        DockTarget::App(i) => label(&apps.get(i)?.name),
        DockTarget::Tray => "Hidden icons".into(),
        DockTarget::Quick => "Quick settings".into(),
        DockTarget::Clock => "Notifications and calendar".into(),
    })
    .filter(|n: &String| !n.is_empty())
}

impl App {
    /// The pointer is not on the dock: one that hides itself, or whose place a window needs, goes
    /// after a moment.
    pub(super) fn dock_rest(&mut self) {
        self.dock_rest_in(LEAVE_MS);
    }

    pub(super) fn dock_rest_first(&mut self) {
        self.dock_rest_in(FIRST_MS);
    }

    fn dock_rest_in(&mut self, ms: u32) {
        if self.dock_may_hide() {
            window::set_timer(&self.proxy, TIMER_DOCK_HIDE, ms);
        }
    }

    fn dock_may_hide(&self) -> bool {
        self.dock.as_ref().is_some_and(|d| {
            (self.settings.dock_autohide || d.crowded)
                && d.shows()
                && !d.hide.away
                && d.pointer.is_none()
                && d.menu.is_none()
        }) && !holds_dock(&window::class_of(window::foreground()))
    }

    pub(super) fn on_dock_hide_timer(&mut self) {
        if !self.dock_may_hide() {
            return;
        }
        let motion = self.motion_on();
        self.dock_name(None);
        if let Some(d) = self.dock.as_mut() {
            d.hide = Hide {
                away: true,
                ..Hide::default()
            };
            if let Err(e) = d.view.slide(true, d.scale, motion) {
                log!("taskbar: slide {:?}", e.code());
            }
        }
        window::set_timer(
            &self.proxy,
            super::taskbar::TIMER_DOCK_REGION,
            TUCK_MS as u32 + 40,
        );
        window::set_timer(&self.proxy, TIMER_DOCK_LENS, LENS_GRACE_MS);
        log!("taskbar: dock away");
    }

    pub(super) fn on_dock_lens_timer(&mut self) {
        if let Some(d) = self.dock.as_mut().filter(|d| d.hide.settled()) {
            d.hide.dark = true;
            self.lens_sync();
        }
    }

    /// The pointer came to the edge, or nothing keeps the dock away any more: it slides back.
    pub(super) fn dock_return(&mut self) {
        let motion = self.motion_on();
        let Some(d) = self.dock.as_mut().filter(|d| d.hide.away) else {
            return;
        };
        d.hide = Hide::default();
        d.region();
        if let Err(e) = d.view.slide(false, d.scale, motion) {
            log!("taskbar: slide {:?}", e.code());
        }
        window::kill_timer(&self.proxy, TIMER_DOCK_LENS);
        log!("taskbar: dock back");
        self.lens_sync();
    }

    /// Settings › Desktop, the dock's menu or a demo step.
    pub(super) fn dock_autohide_set(&mut self, on: bool, persist: bool) {
        if on == self.settings.dock_autohide {
            return;
        }
        self.settings.dock_autohide = on;
        log!("taskbar: auto-hide={on}");
        if persist {
            self.dock_save();
        }
        self.dock_autohide_apply();
        self.settings_refresh();
    }

    /// The setting may have changed: the dock and the widgets follow.
    pub(super) fn dock_autohide_apply(&mut self) {
        let Some(crowded) = self.dock.as_ref().map(|d| d.crowded) else {
            return;
        };
        if !self.settings.dock_autohide && !crowded {
            self.dock_return();
        }
        self.dock_rest_first();
        self.relayout_widgets();
    }

    fn dock_save(&self) {
        if self.opts.demo.is_none() {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
    }

    /// The point over the middle of target `t` where its menu or popup stands, screen px.
    pub(super) fn dock_over(&self, t: DockTarget) -> Option<(i32, i32)> {
        let d = self.dock.as_ref()?;
        let n = self.modules.taskbar.apps.len();
        let b = body(d.at[2] as f32 / d.scale, n);
        let (_, x, w) = layout(n).0.into_iter().find(|(p, ..)| *p == t)?;
        let x = ((b.x + x + w * 0.5) * d.scale).round() as i32;
        Some((d.at[0] + x, d.at[1] + d.body[1] - MENU_GAP))
    }

    /// The menu over the dock at a window point (client px).
    pub(super) fn dock_menu(&mut self, lparam: LPARAM) -> Option<MenuModel> {
        let t = self.dock_target(lparam);
        self.dock_point(t, false);
        self.dock_name(None);
        let front = window::foreground();
        let apps = &self.modules.taskbar.apps;
        let app = match t {
            Some(DockTarget::App(i)) => apps.get(i),
            _ => None,
        };
        let over = t.and_then(|t| self.dock_over(t));
        let d = self.dock.as_mut()?;
        let x = crate::intent::client_point(lparam.0).0;
        let at = over.unwrap_or((d.at[0] + x, d.at[1] + d.body[1] - MENU_GAP));
        let menu = DockMenu {
            app: app.map(|a| DockAppItems {
                name: label(&a.name),
                pinned: a.target.is_some(),
                windows: a.windows.len(),
            }),
            autohide: self.settings.dock_autohide,
            at,
        };
        d.menu = Some(OpenMenu {
            key: app.map(|a| a.key.clone()),
            front,
        });
        log!("input: dock menu");
        let mut model = self.menu_model();
        model.dock = Some(menu);
        Some(model)
    }

    /// A menu closed (any of Pilox's): the dock's own is over. Returns the app it was about.
    pub(super) fn dock_menu_closed(&mut self, chosen: bool) -> Option<String> {
        let d = self.dock.as_mut()?;
        let m = d.menu.take()?;
        if !chosen && window::foreground() == d.window.raw() && m.front != 0 {
            appbar::activate_as_is(m.front);
        }
        self.dock_point(None, false);
        self.dock_rest();
        m.key
    }

    pub(super) fn dock_command(&mut self, id: u32, key: Option<String>) {
        // The list may have changed while the menu was open: the app is found by its key.
        let app = key.and_then(|k| {
            let apps = &self.modules.taskbar.apps;
            apps.iter().find(|a| a.key == k).cloned()
        });
        match (id, app) {
            (tray::DOCK_AUTOHIDE, _) => {
                self.dock_autohide_set(!self.settings.dock_autohide, true);
            }
            (tray::DOCK_SETTINGS, _) => self.settings_open_tab(Category::Desktop),
            (tray::DOCK_OPEN, Some(a)) => {
                log!("taskbar: app started from the menu");
                self.worker.send(Job::P8(P8Job::Open(launch_target(&a))));
            }
            (tray::DOCK_CLOSE, Some(a)) => {
                log!("taskbar: {} windows asked to close", a.windows.len());
                for w in &a.windows {
                    appbar::close_window(*w);
                }
            }
            (tray::DOCK_PIN, Some(a)) => {
                log!("taskbar: pinned={}", a.target.is_none());
                toggle_pin(
                    &a,
                    &mut self.settings.dock_pins,
                    &mut self.settings.dock_unpinned,
                );
                self.dock_save();
                self.dock_relist();
            }
            _ => {}
        }
    }

    /// The pins changed: the same windows, listed again.
    pub(super) fn dock_relist(&mut self) {
        self.dock_list();
        self.dock_ask_icons();
        self.draw_dock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_target_has_a_name() {
        let app = |name: &str| DockApp {
            key: name.into(),
            name: name.into(),
            icon: String::new(),
            target: None,
            windows: Vec::new(),
            path: String::new(),
            open: String::new(),
        };
        let apps = [app("Google Chrome"), app("")];
        for (t, ..) in layout(1).0 {
            assert!(name_of(t, &apps).is_some_and(|n| !n.is_empty()), "{t:?}");
        }
        assert_eq!(name_of(DockTarget::App(0), &apps).unwrap(), "Google Chrome");
        assert_eq!(name_of(DockTarget::App(1), &apps), None, "nothing to say");
        assert_eq!(name_of(DockTarget::App(7), &apps), None);
    }

    #[test]
    fn a_dock_that_came_back_is_not_away() {
        let mut h = Hide {
            away: true,
            ..Hide::default()
        };
        assert!(!h.settled(), "still sliding");
        h.arrived();
        assert!(h.settled());
        // Back before the slide's timer: the late timer changes nothing.
        h = Hide::default();
        h.arrived();
        assert!(!h.settled());
    }
}
