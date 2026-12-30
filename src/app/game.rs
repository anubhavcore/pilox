//! Game strip and smart hiding (ARCHITECTURE §9.6), and the telemetry sampler's lifecycle.
//! Event driven: the resident foreground hook (WM_APP_TOPMOST) makes T0 classify the new
//! foreground; while a fullscreen application is in front, its move events and the cursor's
//! show / hide events arrive as WM_APP_GAME_MOVE / WM_APP_CURSOR. The decisions are pure
//! (modules/game); `--demo --scenario game` fires the same intents.

use super::App;
use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::game::classify::{self, Fullscreen};
use crate::modules::game::{self as game, Cover, Front, GameSetting, GameView};
use crate::modules::widgets::cells::{Kind, Stats};
use crate::platform::appbar::DockEdge;
use crate::platform::etw::Unavailable;
use crate::platform::fullscreen::{self, GameHooks};
use crate::platform::telemetry;
use crate::platform::window;
use crate::render::card::Tab;
use crate::worker::{Job, P8Job};

/// Posted by the location hook: the fullscreen window moved or resized.
pub const WM_APP_GAME_MOVE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 20;
/// Posted by the cursor hook; wParam 1 = hidden.
pub const WM_APP_CURSOR: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 21;
/// One-shot: classify the foreground again once the shell's state settled after one of
/// Pilox's own full-screen overlays (snip, eyedropper) closed.
pub(super) const TIMER_SETTLE: usize = 16;
/// Measured: the shell still reported "busy" (a full-screen application) 2 ms after the snip
/// overlay closed, so the maximised window behind it was taken for a game.
const SETTLE_MS: u32 = 600;
/// One-shot: look at the desktop again once "show desktop" is over.
pub(super) const TIMER_DESKTOP: usize = 53;
/// The windows are put away, and explorer raises or drops its desktop window, only after the
/// foreground event, and nothing tells when that is done.
const DESKTOP_MS: u32 = 500;

#[derive(Default)]
pub(super) struct GameState {
    pub view: Option<GameView>,
    /// The foreground's, on whichever monitor; or the held one's.
    pub fs: Option<Fullscreen>,
    /// What covers the island's own monitor, and that monitor (physical px): it covers the
    /// desktop widgets too.
    here: Fullscreen,
    fs_monitor: Option<classify::RectI>,
    /// The window that covered the island's monitor last: it may still do so while the owner
    /// works on another monitor.
    held: Option<(fullscreen::Snapshot, Fullscreen)>,
    hooks: Option<GameHooks>,
    pub cursor_hidden: bool,
    /// Ctrl+Alt+N brought the pointer target back while the cursor is hidden.
    pub forced: bool,
    pub proxy_hidden: bool,
    /// The island was hidden by game mode (not by Ctrl+Alt+H).
    hid_island: bool,
    /// The game mode before the last switch to Off (the phone's Game-Gate chip brings it back).
    last_on: Option<GameSetting>,
    pid: u32,
    /// The shell's desktop is the foreground and no app's window lies over the widgets ("show
    /// desktop", Win+D). The current state, re-read on every foreground change; the layer is
    /// re-stacked from it every time (no latch).
    pub desktop_front: bool,
    /// A session runs on T2 (asked for; FPS is in the samples).
    pub fps_on: bool,
    /// Why there is no FPS (probed when the Settings view first opens or the strip starts).
    pub fps_reason: Option<Unavailable>,
    /// The probe was asked for.
    pub fps_probed: bool,
    /// Options of the sampler T2 runs (None: not running).
    sampler: Option<telemetry::Options>,
    /// `--demo --scenario game`: the fullscreen state the demo pretends.
    pub demo_fs: Option<Fullscreen>,
    /// An own overlay just closed: game mode is not re-decided until TIMER_SETTLE.
    pub settling: bool,
}

impl App {
    pub(super) fn game_setting(&self) -> GameSetting {
        GameSetting::parse(&self.settings.game_mode)
    }

    fn game_view(&self) -> GameView {
        self.game.view.unwrap_or(GameView::Normal)
    }

    /// The foreground changed: classify it, keep the widget layer above the shell's desktop
    /// while "show desktop" is in front, and apply game mode.
    /// Listens for full-screen windows coming and going (explorer tells its appbars). The
    /// foreground hook misses the commonest one: a video going full screen in the browser that
    /// is in front already. The proxy window takes no room at any edge.
    pub(super) fn full_screen_watch(&self, on: bool) {
        self.worker.send(Job::P8(P8Job::DockPlace {
            hwnd: self.proxy.raw(),
            msg: super::taskbar::WM_APP_DOCK,
            edge: if on { DockEdge::Watch } else { DockEdge::Leave },
        }));
    }

    pub(super) fn on_full_screen_notice(&mut self, what: usize) {
        if what == crate::platform::appbar::ABN_FULLSCREENAPP {
            self.check_foreground();
        }
    }

    pub(super) fn check_foreground(&mut self) {
        self.foreground_changed(true);
    }

    /// The fullscreen window moved: game mode only. The widget layer is hidden under a
    /// fullscreen app and its slot follows foreground changes, so the z-order query is not
    /// repeated per move (it cost the game gate's G3 strip 0.62 % CPU).
    pub(super) fn on_game_move(&mut self) {
        self.foreground_changed(false);
    }

    fn foreground_changed(&mut self, restack: bool) {
        let card = self.stats_card_live();
        let covered = self.widgets_covered();
        self.classify_foreground(restack);
        // A fullscreen application over the widgets' monitor (or leaving it) starts or stops
        // the System Stats card's sampler and the Audio Visualizer's capture.
        if self.stats_card_live() != card {
            self.update_sampler();
        }
        if self.widgets_covered() != covered {
            self.update_visualizer();
            self.bento_media_cover();
            self.widgets_cover_changed();
            self.lens_sync();
        }
    }

    fn classify_foreground(&mut self, restack: bool) {
        let snap = fullscreen::snapshot();
        // Measured on 26H2: after Win+D (and after the desktop menu's Refresh) explorer raises
        // its desktop window to the top of the normal band a moment after the foreground event,
        // with no WinEvent of its own, so a layer raised to HWND_TOP is covered again. While the
        // desktop is in front the layer sits in the topmost band (under the island); any other
        // foreground puts it back directly above the shell's desktop host.
        if restack {
            let desktop = snap.is_some_and(|s| s.desktop);
            if self.desktop_look(desktop) || desktop && self.widgets.is_some() {
                window::set_timer(&self.proxy, TIMER_DESKTOP, DESKTOP_MS);
            }
        }
        if self.game.settling {
            return;
        }
        let front = snap.map(|s| Front {
            fs: classify::classify(&s.fg),
            monitor: s.fg.monitor,
        });
        let l = &self.layout;
        let island = (l.x + l.width / 2, l.y + l.height / 2);
        let held = self
            .game
            .held
            .take()
            .filter(|(s, _)| s.fg.monitor.contains(island) && fullscreen::still_covers(s));
        // The window that decides, and what it is.
        let (here, of) = match (self.game.demo_fs, held) {
            (Some(fs), _) => (fs, snap),
            (None, held) => match game::cover(front, held.is_some(), island) {
                Cover::Front => (front.map_or(Fullscreen::None, |f| f.fs), snap),
                Cover::Held => held.map_or((Fullscreen::None, snap), |(s, fs)| (fs, Some(s))),
                Cover::Nobody => (Fullscreen::None, snap),
            },
        };
        self.game.held = of
            .filter(|_| {
                self.game.demo_fs.is_none()
                    && matches!(here, Fullscreen::Borderless | Fullscreen::Exclusive)
            })
            .map(|s| (s, here));
        let fs = match front {
            Some(f) if self.game.demo_fs.is_none() && f.fs != Fullscreen::None => f.fs,
            _ => here,
        };
        let pid = of.map_or(0, |s| s.pid);
        if self.game.fs != Some(fs) {
            let class = snap.map_or_else(String::new, |s| {
                let n = s
                    .class
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(s.class.len());
                String::from_utf16_lossy(&s.class[..n])
            });
            if fs == Fullscreen::None || self.game.demo_fs.is_some() {
                log!("game: foreground {fs:?}");
            } else {
                log!("game: foreground {fs:?} class={class}");
            }
        }
        self.game.fs = Some(fs);
        self.game.here = here;
        self.game.fs_monitor = of.map(|s| s.fg.monitor);
        let view = game::view(here, self.game_setting());
        self.reveal_foreground(snap.is_none_or(|s| s.desktop), view == GameView::Hidden);
        self.set_game_view(view, of, pid);
    }

    fn set_game_view(&mut self, view: GameView, snap: Option<fullscreen::Snapshot>, pid: u32) {
        let was = self.game_view();
        if pid != self.game.pid && view == GameView::Strip && self.game.fps_on {
            self.worker.send(Job::FpsPid(pid));
        }
        self.game.pid = pid;
        if view == was && self.game.view.is_some() {
            return;
        }
        self.game.view = Some(view);
        log!("game: view {view:?}");
        // Hooks for the fullscreen window's moves and the cursor exist only in game mode.
        self.game.hooks = match (view, snap) {
            (GameView::Normal, _) => None,
            (_, Some(s)) if self.game.demo_fs.is_none() => {
                let h = self.game.hooks.take().or_else(|| {
                    GameHooks::install(self.proxy.raw(), &s, WM_APP_GAME_MOVE, WM_APP_CURSOR)
                });
                if h.is_none() {
                    log!("game: hooks unavailable");
                }
                h
            }
            _ => self.game.hooks.take(),
        };
        // FPS: an ETW session on T2 while the strip shows, when the probe allowed it.
        let fps = view == GameView::Strip && self.game.fps_reason.is_none();
        if fps != self.game.fps_on {
            self.game.fps_on = fps;
            self.worker.send(if fps {
                Job::FpsStart(pid)
            } else {
                Job::FpsStop
            });
        }
        match view {
            GameView::Normal => {
                self.game.cursor_hidden = false;
                self.game.forced = false;
                self.apply_intent(Intent::GameEnd);
                if self.game.hid_island {
                    self.game.hid_island = false;
                    if self.state == IslandState::Hidden {
                        self.apply_intent(Intent::ToggleHidden);
                    }
                }
            }
            GameView::Strip => {
                if self.game.demo_fs.is_none() {
                    self.game.cursor_hidden = fullscreen::cursor_hidden();
                }
                if self.game.hid_island && self.state == IslandState::Hidden {
                    self.game.hid_island = false;
                    self.apply_intent(Intent::ToggleHidden);
                }
                self.apply_intent(Intent::GameStrip);
            }
            GameView::Hidden => {
                if self.state != IslandState::Hidden {
                    self.game.hid_island = true;
                    self.apply_intent(Intent::GameHide);
                }
            }
        }
        self.update_proxy();
        self.update_sampler();
    }

    /// One of Pilox's own full-screen overlays closed.
    pub(super) fn settle_foreground(&mut self) {
        self.game.settling = true;
        window::set_timer(&self.proxy, TIMER_SETTLE, SETTLE_MS);
    }

    /// Puts the widget layer where it belongs. `desktop`: the shell's desktop is in front. A click
    /// on the wallpaper beside a window brings it there too, and then the layer has to stay under
    /// that window. True when the layer went from one place to the other.
    fn desktop_look(&mut self, desktop: bool) -> bool {
        if self.widgets.is_none() {
            self.game.desktop_front = desktop;
            return false;
        }
        let bare = desktop && !window::app_over_desktop(&self.widget_area);
        let changed = bare != self.game.desktop_front;
        self.game.desktop_front = bare;
        self.restack_layer();
        if changed {
            log!(
                "widgets: layer {}",
                if bare {
                    "over the desktop"
                } else {
                    "above the desktop host"
                }
            );
        }
        changed
    }

    pub(super) fn on_desktop_timer(&mut self) {
        window::kill_timer(&self.proxy, TIMER_DESKTOP);
        self.desktop_look(fullscreen::snapshot().is_some_and(|s| s.desktop));
    }

    pub(super) fn on_settle_timer(&mut self) {
        self.game.settling = false;
        self.check_foreground();
    }

    /// WM_APP_CURSOR: the game showed or hid the cursor.
    pub(super) fn on_cursor(&mut self, hidden: bool) {
        if hidden == self.game.cursor_hidden {
            return;
        }
        self.game.cursor_hidden = hidden;
        if !hidden {
            self.game.forced = false;
        }
        self.update_proxy();
    }

    /// Ctrl+Alt+N while the strip hides its pointer target: it comes back until the cursor
    /// shows and hides again.
    pub(super) fn game_hotkey(&mut self) {
        if self.game.proxy_hidden {
            self.game.forced = true;
            self.update_proxy();
        }
    }

    /// Hides the proxy (the island's pointer target) while aiming over the strip.
    fn update_proxy(&mut self) {
        let hide = game::proxy_hidden(self.game_view(), self.game.cursor_hidden, self.game.forced);
        if hide == self.game.proxy_hidden {
            return;
        }
        self.game.proxy_hidden = hide;
        if hide {
            window::hide_one(&self.proxy);
        } else if self.shown && self.state != IslandState::Hidden {
            window::show_one(&self.proxy, &self.layout);
        }
        log!("game: proxy {}", if hide { "hidden" } else { "shown" });
    }

    fn widgets_tab_visible(&self) -> bool {
        self.state == IslandState::Expanded && self.island.tab() == Tab::Widgets
    }

    /// A fullscreen application covers the widgets' monitor and the layer is not raised over
    /// it. Win+D is not this (the layer comes in front of the desktop).
    pub(super) fn widgets_covered(&self) -> bool {
        let a = &self.widget_area;
        game::widgets_covered(
            self.game.here,
            self.game.fs_monitor,
            (a.x + a.width / 2, a.y + a.height / 2),
            self.widgets_on_top(),
        )
    }

    /// The System Stats card can be seen: pinned, and not covered.
    pub(super) fn stats_card_live(&self) -> bool {
        self.pinned(Kind::Stats) && !self.widgets_covered()
    }

    /// The sampler runs only while something shows its numbers; restarted when what it must
    /// measure changes (GPU temperature and FPS only in the strip, the thread count only for a
    /// phone on Pilox Remote's System tab).
    pub(super) fn update_sampler(&mut self) {
        let view = self.game_view();
        let card = self.stats_card_live();
        let tab = self.widgets_tab_visible();
        let phone = self.modules.deck.system.on;
        let wanted = game::sampler_wanted(view, card, tab, phone);
        let strip = view == GameView::Strip;
        let want = wanted.then_some(telemetry::Options {
            gpu_temp: strip,
            fps: strip && self.game.fps_on,
            // The island's Widgets tab, the System Stats card's header and the phone's
            // Battery & Net card show the rates.
            net: tab || card || phone,
            slow: game::sampler_slow(strip, tab, phone),
            threads: phone,
        });
        if !card && !self.wdata.stats_held {
            self.wdata.stats_card.pause();
        }
        if want != self.game.sampler {
            self.game.sampler = want;
            self.worker.send(Job::Sampler(want));
        }
    }

    pub(super) fn on_telemetry(&mut self, s: Stats) {
        self.wdata.push_sample(s);
        if self.game_view() == GameView::Strip {
            let text = game::strip_text(&s);
            let f = self.island.frame(self.mode, &self.layout);
            self.draw(|c, sh| c.set_game_text(sh, &text, &f));
        }
        // Only the Stats card, and only what a whole percent or a rate changed (its face
        // compares): a sample no longer rebuilds every card on the layer.
        if self.stats_card_live() && !self.wdata.stats_held {
            self.wdata.stats_card.push(s);
            self.show_stats_card();
        }
        if self.widgets_tab_visible() {
            self.draw_widgets_tab();
        }
        self.deck_publish_system(Some(s));
    }

    /// The Settings window showed Gaming: probe FPS once, so the row can explain a missing
    /// permission.
    pub(super) fn probe_fps_once(&mut self) {
        if !self.game.fps_probed {
            self.game.fps_probed = true;
            self.worker.send(Job::EtwProbe);
        }
    }

    pub(super) fn on_fps_probe(&mut self, reason: Option<Unavailable>) {
        self.game.fps_probed = true;
        self.game.fps_reason = reason;
        if reason.is_some() && self.game.fps_on {
            // The strip's session could not start: no FPS in its samples.
            self.game.fps_on = false;
            self.update_sampler();
        }
        self.settings_refresh();
    }

    /// The Gaming section's note: why the strip shows no frame rate, when it could not.
    pub(super) fn game_note(&self) -> &'static str {
        match self.game.fps_reason {
            Some(Unavailable::NoAccess) if self.game_setting() == GameSetting::Strip => {
                "No frame rate: Windows allows it only to its group \"Performance Log Users\"."
            }
            Some(Unavailable::Failed(_)) if self.game_setting() == GameSetting::Strip => {
                "No frame rate: Windows could not start measuring it."
            }
            _ => "What the island does while a game or app fills the screen.",
        }
    }

    /// The phone's Game-Gate chip: on brings back the mode game mode had before Off (Strip
    /// when there was none this run), off is Off.
    pub(super) fn set_game_gate(&mut self, on: bool) {
        let next = match (on, self.game_setting()) {
            (true, GameSetting::Off) => self.game.last_on.unwrap_or(GameSetting::Strip),
            (false, cur) if cur != GameSetting::Off => GameSetting::Off,
            _ => return,
        };
        self.set_game_mode(next);
    }

    pub(super) fn set_game_mode(&mut self, next: GameSetting) {
        let cur = self.game_setting();
        if next == GameSetting::Off && cur != GameSetting::Off {
            self.game.last_on = Some(cur);
        }
        self.settings.game_mode = next.id().to_owned();
        log!("game: mode {}", next.id());
        if self.opts.demo.is_none() {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        self.settings_refresh();
        self.check_foreground();
        self.deck_publish(false);
    }

    /// `--demo --scenario game`: the fullscreen and cursor intents a game would produce
    /// (scripts\game.ps1 measures and hit-tests around them).
    pub(super) fn demo_game(&mut self, step: u8) {
        log!("demo game step {step}");
        match step {
            // A borderless fullscreen game takes the foreground.
            0 => {
                self.game.demo_fs = Some(Fullscreen::Borderless);
                self.check_foreground();
            }
            // It hides the cursor (aiming).
            1 => self.on_cursor(true),
            // Ctrl+Alt+N brings the island's pointer target back; the cursor shows again.
            2 => self.game_hotkey(),
            3 => self.on_cursor(false),
            // The game leaves: the real foreground is classified again.
            _ => {
                self.game.demo_fs = None;
                self.check_foreground();
            }
        }
    }
}
