//! The app's web drawer routing (Phase 7, ARCHITECTURE §9.13): the Web tab, the drawer under
//! the island, the movable chat drawer, and the host objects behind them. Decisions are
//! `webdrawer::Lifecycle` (pure); this file carries out its actions. WebView2 work that loads
//! code or starts the browser (the environment) runs only while the island is at rest, and the
//! drawer window is shown once, at its final size, after the island's spring has settled into
//! the header: the frame tick does nothing for the drawer. URLs are never logged.

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Controller, ICoreWebView2Environment,
};

use crate::edit::Outcome;
use crate::event::{post_event, AppEvent};
use crate::intent::{Intent, IslandState};
use crate::log;
use crate::modules::webdrawer::{
    self, host_of, monogram, tint, Action, Input, Pane, WebEvent, LOCAL_PAGE, PANES,
};
use crate::platform::webview::{self, DrawerWindow, Env, Frame, WindowNote};
use crate::platform::{monitor, window};
use crate::render::card::Tab;
use crate::render::web_view::{
    SiteTile, WebTarget, DRAWER_GAP, DRAWER_H, DRAWER_W, FIELD, HEADER_H,
};
use crate::worker::{Job, WebJob};

use super::data::InputFor;
use super::App;

pub(super) const TIMER_WEB_REAP: usize = 17;
/// The chat drawer's default size (DIP) and its margin from the work area's right edge.
const CHAT_W: f32 = 360.0;
const CHAT_H: f32 = 640.0;
const CHAT_MARGIN: f32 = 16.0;
/// Gap kept between the drawer and the bottom of the work area, DIP.
const BOTTOM_MARGIN: f32 = 16.0;
/// `--demo --scenario web` step codes.
pub const STEP_OPEN: u8 = 1;
pub const STEP_CLOSE: u8 = 2;
pub const STEP_OPEN_BOTH: u8 = 3;
pub const STEP_CLOSE_BOTH: u8 = 4;
/// Type a site into the add field's editor and press Enter; then remove it (right-click path).
pub const STEP_ADD: u8 = 5;
pub const STEP_REMOVE: u8 = 6;

/// Host objects (Cold tier). Field order is drop order: panes, then waiting windows, then the
/// environment; the loader goes back to T2 to be freed (never dropped on T0).
#[derive(Default)]
pub(super) struct WebHost {
    panes: [Option<webview::Pane>; 2],
    /// Closed panes, cloaked, whose controllers close once the island rests (at most one per
    /// pane: two).
    closing: [Option<webview::Pane>; 2],
    /// A pane's window while its controller is being created.
    windows: [Option<DrawerWindow>; 2],
    env: Option<Env>,
    loader: Option<Box<webview::Loader>>,
    /// Why the last load failed.
    missing: &'static str,
    /// The drawer's page is loading but the island is not yet at rest in the header.
    show_pending: bool,
    /// Where the user left the chat drawer (this session).
    chat_rect: Option<(i32, i32, i32, i32)>,
}

fn env_sink(r: windows::core::Result<ICoreWebView2Environment>) {
    post_event(AppEvent::Web(WebEvent::Env(r)));
}

fn controller_sink(tag: usize, r: windows::core::Result<ICoreWebView2Controller>) {
    post_event(AppEvent::Web(WebEvent::Controller(PANES[tag.min(1)], r)));
}

fn exited_sink() {
    post_event(AppEvent::Web(WebEvent::BrowserExited));
}

fn window_sink(tag: usize, note: WindowNote) {
    post_event(AppEvent::Web(WebEvent::Window(PANES[tag.min(1)], note)));
}

impl App {
    fn web_open_view(&self) -> bool {
        self.state == IslandState::Expanded && self.island.tab() == Tab::Web
    }

    /// Feeds the lifecycle and carries out what it decides.
    pub(super) fn web_input(&mut self, input: Input) {
        let actions = self.modules.web.life.step(input, !self.animating);
        for a in actions {
            self.web_action(a);
        }
    }

    fn web_action(&mut self, a: Action) {
        match a {
            Action::LoadLoader => {
                self.worker
                    .send(Job::Web(WebJob::Load(self.web_user_data())));
            }
            Action::CreateEnv => self.web_create_env(),
            Action::CreateController(p) => self.web_create_controller(p),
            Action::Ready(p) => self.web_ready(p),
            Action::ClosePane(p) => self.web_close_pane(p),
            Action::ArmReap => {
                window::set_timer(&self.proxy, TIMER_WEB_REAP, webdrawer::REAP_MS);
            }
            Action::ReleaseEnv => {
                if self.web.env.take().is_some() {
                    log!("web: environment released");
                }
            }
            Action::FreeLoader => {
                if let Some(l) = self.web.loader.take() {
                    self.worker.send(Job::Web(WebJob::Free(l)));
                }
            }
            Action::Reap => {
                self.worker.send(Job::Web(WebJob::Reap));
            }
            Action::Missing => self.web_failed(self.web.missing),
            Action::Failed => self.web_failed("The drawer could not open"),
        }
    }

    /// `%AppData%\Pilox\webview` (or the `--data-dir` test folder's).
    fn web_user_data(&self) -> std::path::PathBuf {
        self.opts
            .data_dir
            .clone()
            .or_else(crate::store::settings::data_dir)
            .unwrap_or_default()
            .join("webview")
    }

    fn web_create_env(&mut self) {
        let udf = self.web_user_data();
        let r = match &self.web.loader {
            Some(l) => webview::create_environment(l, &udf, env_sink),
            None => Err(windows::Win32::Foundation::E_POINTER.into()),
        };
        match r {
            Ok(()) => log!("web: environment requested"),
            Err(e) => {
                log!("web: environment failed {:?}", e.code());
                self.web_input(Input::EnvCreated(false));
            }
        }
    }

    /// Where a pane's window goes (physical pixels).
    fn web_rect(&self, p: Pane) -> (i32, i32, i32, i32) {
        let l = &self.layout;
        let s = l.scale;
        let work = monitor::work_layout(self.settings.monitor_pick());
        match p {
            Pane::Drawer => {
                let gap = match self.mode {
                    crate::render::shape::Mode::Notch => 0.0,
                    crate::render::shape::Mode::Floating => crate::render::island::FLOAT_GAP_DIP,
                };
                let top = l.y + ((gap + HEADER_H + DRAWER_GAP) * s).round() as i32;
                let bottom = work.y + work.height - (BOTTOM_MARGIN * s).round() as i32;
                let h = ((DRAWER_H * s).round() as i32)
                    .min(bottom - top)
                    .max((120.0 * s) as i32);
                let w = (DRAWER_W * s).round() as i32;
                (l.x + (l.width - w) / 2, top, w, h)
            }
            Pane::Chat => self.web.chat_rect.unwrap_or_else(|| {
                let ws = work.scale;
                let w = (CHAT_W * ws).round() as i32;
                let h = ((CHAT_H * ws).round() as i32).min(work.height - (2.0 * 80.0 * ws) as i32);
                let x = work.x + work.width - w - (CHAT_MARGIN * ws).round() as i32;
                (x, work.y + (80.0 * ws).round() as i32, w, h)
            }),
        }
    }

    fn web_create_controller(&mut self, p: Pane) {
        let (frame, title) = match p {
            Pane::Drawer => (Frame::Drop, "Pilox drawer"),
            Pane::Chat => (Frame::Movable, "Pilox chat"),
        };
        let rect = self.web_rect(p);
        let r = DrawerWindow::create(frame, p.index(), title, rect, window_sink).and_then(|w| {
            match &self.web.env {
                Some(env) => env.create_controller(w.hwnd(), p.index(), controller_sink)?,
                None => return Err(windows::Win32::Foundation::E_POINTER.into()),
            }
            Ok(w)
        });
        match r {
            Ok(w) => self.web.windows[p.index()] = Some(w),
            Err(e) => {
                log!("web: {p:?} controller failed {:?}", e.code());
                self.web_input(Input::Controller(p, false));
            }
        }
    }

    fn web_ready(&mut self, p: Pane) {
        let Some(pane) = &self.web.panes[p.index()] else {
            return;
        };
        let url = match p {
            Pane::Drawer => self
                .modules
                .web
                .current
                .and_then(|i| self.modules.web.sites.get(i))
                .map(|s| s.url.clone()),
            Pane::Chat => Some(self.settings.creator.chat_url.clone()),
        };
        let r = if self.opts.web_local {
            pane.navigate_string(LOCAL_PAGE)
        } else {
            match url {
                Some(u) if !u.is_empty() => pane.navigate(&u),
                _ => pane.navigate_string(LOCAL_PAGE),
            }
        };
        if let Err(e) = r {
            log!("web: navigation failed {:?}", e.code());
        }
        log!("web: {p:?} ready browser_pid={}", pane.browser_pid());
        match p {
            Pane::Drawer => {
                self.modules.web.hint = None;
                self.web.show_pending = true;
                self.web_show_drawer();
            }
            Pane::Chat => {
                pane.show();
                log!("web: Chat shown");
                self.draw_stream();
            }
        }
    }

    /// Shows the drawer once the island rests in its header (never during the spring).
    fn web_show_drawer(&mut self) {
        if !self.web.show_pending || self.animating || self.state != IslandState::Drawer {
            return;
        }
        if let Some(pane) = &self.web.panes[Pane::Drawer.index()] {
            pane.show();
            self.web.show_pending = false;
            log!("web: Drawer shown");
        }
    }

    fn web_close_pane(&mut self, p: Pane) {
        if p == Pane::Drawer {
            self.web.show_pending = false;
        }
        if let Some(pane) = self.web.panes[p.index()].take() {
            if p == Pane::Chat {
                self.web.chat_rect = Some(pane.window().placement());
            }
            // Off the screen at once; the controller closes when nothing animates.
            pane.cloak();
            if let Some(old) = self.web.closing[p.index()].replace(pane) {
                old.close();
            }
            log!("web: {p:?} closed");
        }
        self.web.windows[p.index()] = None;
        if !self.animating {
            self.web_finish_close();
        }
        if p == Pane::Chat {
            self.draw_stream();
        }
    }

    /// Closes the controllers of cloaked panes (island at rest). The foreground goes back to
    /// the window behind the drawer here: like after a tool overlay, the shell may report a
    /// full-screen application for a moment, so game mode waits before classifying it (seen:
    /// the owner's maximised window taken for a borderless game after a drawer closed).
    fn web_finish_close(&mut self) {
        let mut any = false;
        for slot in &mut self.web.closing {
            if let Some(pane) = slot.take() {
                pane.close();
                any = true;
            }
        }
        if any {
            self.settle_foreground();
        }
    }

    /// The runtime is missing or a step failed: the card shows the Web tab with the reason.
    fn web_failed(&mut self, why: &'static str) {
        log!("web: {why}");
        self.modules.web.hint = Some(why);
        if self.state == IslandState::Drawer {
            self.select_tab(Tab::Web);
            self.set_state(IslandState::Expanded);
        }
        self.draw_web();
        self.draw_stream();
    }

    pub(super) fn on_web(&mut self, ev: WebEvent) {
        match ev {
            WebEvent::Loaded(r) => {
                let ok = match r {
                    Ok(l) => {
                        self.web.loader = Some(l);
                        true
                    }
                    Err(e) => {
                        self.web.missing = e.text();
                        false
                    }
                };
                self.web_input(Input::Loaded(ok));
            }
            WebEvent::Env(r) => {
                let ok = match r {
                    Ok(env) => {
                        self.web.env = Some(Env::adopt(env, exited_sink));
                        log!("web: environment ready");
                        true
                    }
                    Err(e) => {
                        log!("web: environment failed {:?}", e.code());
                        false
                    }
                };
                self.web_input(Input::EnvCreated(ok));
            }
            WebEvent::Controller(p, r) => {
                let window = self.web.windows[p.index()].take();
                let ok = match (r, window) {
                    (Ok(c), Some(w)) => match webview::Pane::new(w, c) {
                        Ok(pane) => {
                            self.web.panes[p.index()] = Some(pane);
                            true
                        }
                        Err(e) => {
                            log!("web: {p:?} setup failed {:?}", e.code());
                            false
                        }
                    },
                    (Err(e), _) => {
                        log!("web: {p:?} controller failed {:?}", e.code());
                        false
                    }
                    (Ok(c), None) => {
                        // Its window is already gone (shutdown): close it unshown.
                        webview::close_controller(&c);
                        false
                    }
                };
                self.web_input(Input::Controller(p, ok));
            }
            WebEvent::BrowserExited => {
                log!("web: browser process exited");
                self.web_input(Input::BrowserExited);
            }
            WebEvent::Freed => self.web_input(Input::Freed),
            WebEvent::Window(p, WindowNote::Close) => match p {
                Pane::Drawer => {
                    if self.state == IslandState::Drawer {
                        self.apply_intent(Intent::DrawerClose);
                    }
                }
                Pane::Chat => self.web_input(Input::Close(Pane::Chat)),
            },
            WebEvent::Window(p, WindowNote::Resized) => {
                if let Some(pane) = &self.web.panes[p.index()] {
                    pane.fit();
                }
            }
        }
    }

    /// The reap one-shot (3 s after the last pane closed).
    pub(super) fn on_web_reap_timer(&mut self) {
        if self.modules.web.life.phase != webdrawer::Phase::Idle
            && self.modules.web.life.phase != webdrawer::Phase::Releasing
            && self.modules.web.life.phase != webdrawer::Phase::Closing
        {
            log!("web: reap skipped (reopened)");
        }
        self.web_input(Input::ReapDue);
    }

    /// The island settled: deferred environment creation and the drawer's first show.
    pub(super) fn web_settled(&mut self) {
        self.web_finish_close();
        if self.modules.web.life.phase == webdrawer::Phase::LoaderReady {
            self.web_input(Input::Rest);
        }
        self.web_show_drawer();
    }

    /// Called from `set_state`: leaving the header closes the drawer.
    pub(super) fn web_state_changed(&mut self, prev: IslandState, next: IslandState) {
        if prev == IslandState::Drawer && next != IslandState::Drawer {
            self.web_input(Input::Close(Pane::Drawer));
        }
        if self.web_open_view() {
            self.draw_web();
        } else if self.input_for == Some(InputFor::Site) {
            self.close_input();
        }
    }

    pub(super) fn draw_web(&mut self) {
        let m = &self.modules.web;
        let tiles: Vec<SiteTile> = m
            .sites
            .iter()
            .map(|s| SiteTile {
                letter: monogram(s),
                name: &s.name,
                host: host_of(&s.url),
                rgb: tint(s),
            })
            .collect();
        let field = (self.input_for == Some(InputFor::Site)).then(|| self.site_edit.with_caret());
        let hint = m.hint.unwrap_or(if m.sites.is_empty() {
            "Add a site to open it in a drawer"
        } else {
            "Click a site to open it \u{00B7} right-click removes it"
        });
        let r = self
            .content
            .web
            .set(&self.shaper, &tiles, field.as_deref(), hint);
        if let Err(e) = r {
            log!("web view: {:?}", e.code());
        }
    }

    /// A click in the Web view (pointer or demo).
    pub(super) fn web_target(&mut self, t: WebTarget) {
        match t {
            WebTarget::Site(i) => self.web_open_site(i),
            WebTarget::Add | WebTarget::Field => {
                self.open_input(InputFor::Site, (FIELD.x + 12.0, FIELD.y + FIELD.h));
            }
        }
    }

    fn web_open_site(&mut self, i: usize) {
        let Some(site) = self.modules.web.sites.get(i) else {
            return;
        };
        let title = site.name.clone();
        self.modules.web.current = Some(i);
        self.modules.web.hint = Some("Opening\u{2026}");
        let scale = self.layout.scale;
        if let Err(e) = self.content.drawer.set_title(&self.shaper, &title, scale) {
            log!("drawer header: {:?}", e.code());
        }
        log!("web: open site {i}");
        self.apply_intent(Intent::DrawerOpen);
        self.web_input(Input::Open(Pane::Drawer));
    }

    /// Right-click on a site tile removes it.
    pub(super) fn web_remove(&mut self, i: usize) {
        if self.modules.web.remove(i) {
            self.save_sites();
            self.draw_web();
        }
    }

    fn save_sites(&mut self) {
        self.settings.web.sites = self.modules.web.sites.clone();
        // Scripted runs never write the owner's settings.
        if self.opts.demo.is_none() {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        log!("web: sites={}", self.modules.web.sites.len());
    }

    /// A key in the add-site field.
    pub(super) fn site_key(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Submit => {
                let text = self.site_edit.text().to_owned();
                if self.modules.web.add(&text) {
                    self.site_edit.clear();
                    self.save_sites();
                    self.close_input();
                } else {
                    self.modules.web.hint = Some("Not a web address (or the grid is full)");
                    self.close_input();
                }
            }
            Outcome::Changed => {
                self.modules.web.hint = None;
                self.draw_web();
            }
            _ => {}
        }
    }

    /// Toggles the chat drawer (the Stream tab's Chat tile).
    pub(super) fn chat_toggle(&mut self) {
        if self.modules.web.life.wanted(Pane::Chat) {
            self.web_input(Input::Close(Pane::Chat));
        } else if webdrawer::site_from_input(&self.settings.creator.chat_url).is_some() {
            self.web_input(Input::Open(Pane::Chat));
        } else {
            log!("web: chat_url not set");
        }
        self.draw_stream();
    }

    /// Closes every pane on exit, before the windows and the worker go.
    pub(super) fn web_shutdown(&mut self) {
        self.web_finish_close();
        for p in PANES {
            if let Some(pane) = self.web.panes[p.index()].take() {
                pane.close();
            }
            self.web.windows[p.index()] = None;
        }
        self.web.env = None;
        if let Some(l) = self.web.loader.take() {
            self.worker.send(Job::Web(WebJob::Free(l)));
        }
    }

    /// `--demo --scenario web`: the intents a pointer would fire.
    pub(super) fn demo_web(&mut self, step: u8) {
        log!("demo web step {step}");
        let open = |app: &mut Self| {
            app.select_tab(Tab::Web);
            if app.state != IslandState::Expanded {
                app.apply_intent(Intent::ToggleOpen);
            }
            app.web_target(WebTarget::Site(0));
        };
        match step {
            STEP_OPEN => open(self),
            STEP_OPEN_BOTH => {
                open(self);
                self.chat_toggle();
            }
            STEP_ADD => {
                self.select_tab(Tab::Web);
                if self.state != IslandState::Expanded {
                    self.apply_intent(Intent::ToggleOpen);
                }
                self.site_edit.clear();
                for c in "gate3.example".chars() {
                    self.site_edit
                        .apply(crate::platform::textinput::TextEvent::Char(c));
                }
                self.site_key(Outcome::Submit);
            }
            STEP_REMOVE => {
                let last = self.modules.web.sites.len().saturating_sub(1);
                self.web_remove(last);
                if self.state == IslandState::Expanded {
                    self.apply_intent(Intent::ToggleOpen);
                }
            }
            STEP_CLOSE | STEP_CLOSE_BOTH => {
                if self.state == IslandState::Drawer {
                    self.apply_intent(Intent::DrawerClose);
                }
                if step == STEP_CLOSE_BOTH && self.modules.web.life.wanted(Pane::Chat) {
                    self.chat_toggle();
                }
            }
            _ => {}
        }
    }
}
