//! Web drawer (ARCHITECTURE §9.13, Phase 7): pinned sites and the Cold-tier lifecycle of the
//! WebView2 host shared by the drawer under the island and the movable chat drawer. Everything
//! here is pure: `Lifecycle` turns inputs (open, close, T2 and WebView2 results) into actions
//! the app carries out with `platform::webview`.
//!
//! Cold tier: the loader DLL (loaded and freed on T2), the environment and the controllers
//! exist only while a drawer is open or opening. The last close arms a 3 s reap: by then the
//! browser processes should have exited on their own; any `msedgewebview2.exe` left below this
//! Pilox is terminated by PID.

use serde::{Deserialize, Serialize};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Controller, ICoreWebView2Environment,
};
use windows::core::Result;

use super::{Ctx, Module, ModuleId};
use crate::event::AppEvent;
use crate::platform::webview::{LoadError, Loader, WindowNote};

/// WebView2 and T2 results for the host, all handled on T0. The interfaces are created on T0
/// and posted to T0's own queue (WebView2 calls back on its UI thread).
#[derive(Debug)]
pub enum WebEvent {
    Loaded(std::result::Result<Box<Loader>, LoadError>),
    Env(Result<ICoreWebView2Environment>),
    Controller(Pane, Result<ICoreWebView2Controller>),
    BrowserExited,
    /// T2 freed the loader.
    Freed,
    /// A drawer window's close box or a resize (the chat drawer).
    Window(Pane, WindowNote),
}

/// Pinned sites: the Web view's grid holds this many plus the "Add a site" cell.
pub const MAX_SITES: usize = 5;
/// Longest URL kept from settings.json or the add field.
pub const MAX_URL: usize = 2048;
/// Longest site name shown.
const MAX_NAME: usize = 40;
/// The reap runs this long after the last drawer closed.
pub const REAP_MS: u32 = 3000;
/// The page every drawer shows under `--web-local` (gates never touch the network).
pub const LOCAL_PAGE: &str =
    "<!doctype html><html><head><meta charset=\"utf-8\"><title>Pilox</title>\
<style>html{color-scheme:dark}body{margin:0;height:100vh;display:grid;place-items:center;\
background:transparent;font:15px 'Segoe UI Variable Text','Segoe UI',sans-serif;color:#f2f2f4}\
div{padding:24px 28px;border-radius:18px;background:rgba(20,20,24,.55)}\
h1{margin:0 0 6px;font-size:20px;font-weight:600}p{margin:0;opacity:.6}</style></head>\
<body><div><h1>Pilox web drawer</h1><p>Local test page, no network.</p></div></body></html>";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Site {
    pub name: String,
    pub url: String,
}

/// `web` in settings.json.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebSettings {
    /// At most `MAX_SITES` (`sanitise` on load).
    pub sites: Vec<Site>,
}

/// The host part of an http(s) URL ("https://www.youtube.com/x" -> "www.youtube.com"). Pure.
pub fn host_of(url: &str) -> &str {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    // Drop credentials and the port.
    let host = host.rsplit('@').next().unwrap_or(host);
    host.split(':').next().unwrap_or(host)
}

fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.contains('.')
        && !h.starts_with('.')
        && !h.ends_with('.')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// "www.youtube.com" -> "Youtube". Pure.
pub fn name_from_host(host: &str) -> String {
    let h = host.strip_prefix("www.").unwrap_or(host);
    let label = h.split('.').next().unwrap_or(h);
    let mut c = label.chars();
    let mut name: String = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    };
    name.truncate(MAX_NAME);
    name
}

/// A pinned site from what the user typed ("youtube.com", "https://x.y/z"): http(s) only, a
/// plausible host, `https://` added when no scheme was given. Pure.
pub fn site_from_input(text: &str) -> Option<Site> {
    let t = text.trim();
    if t.is_empty() || t.len() > MAX_URL || t.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    let url = if lower.starts_with("https://") || lower.starts_with("http://") {
        t.to_owned()
    } else if t.contains("://") {
        return None;
    } else {
        format!("https://{t}")
    };
    let host = host_of(&url).to_ascii_lowercase();
    if !valid_host(&host) {
        return None;
    }
    Some(Site {
        name: name_from_host(&host),
        url,
    })
}

/// settings.json is user-editable: keep valid http(s) sites, at most `MAX_SITES`. Pure.
pub fn sanitise(sites: &mut Vec<Site>) {
    sites.retain(|s| {
        let lower = s.url.to_ascii_lowercase();
        s.url.len() <= MAX_URL
            && (lower.starts_with("https://") || lower.starts_with("http://"))
            && valid_host(&host_of(&s.url).to_ascii_lowercase())
    });
    sites.truncate(MAX_SITES);
    for s in sites.iter_mut() {
        if s.name.trim().is_empty() {
            s.name = name_from_host(host_of(&s.url));
        }
        if let Some((i, _)) = s.name.char_indices().nth(MAX_NAME) {
            s.name.truncate(i);
        }
    }
}

/// First letter of the site's name for its monogram tile. Pure.
pub fn monogram(site: &Site) -> char {
    site.name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or('?', |c| c.to_uppercase().next().unwrap_or(c))
}

/// Tile tint from the host (no favicon is fetched): a stable pick from a muted palette. Pure.
pub fn tint(site: &Site) -> (u8, u8, u8) {
    const PALETTE: [(u8, u8, u8); 8] = [
        (0xE5, 0x48, 0x4D),
        (0xF5, 0x9E, 0x42),
        (0xE8, 0xC5, 0x47),
        (0x4C, 0xC3, 0x8A),
        (0x3D, 0xB2, 0xD6),
        (0x5B, 0x7C, 0xF0),
        (0x9B, 0x6C, 0xF0),
        (0xE0, 0x6C, 0xB4),
    ];
    // FNV-1a over the lower-case host.
    let mut h: u32 = 0x811C_9DC5;
    for b in host_of(&site.url).to_ascii_lowercase().bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    PALETTE[(h % PALETTE.len() as u32) as usize]
}

/// The two drawer windows sharing one WebView2 environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    /// The rounded drop-down under the island.
    Drawer,
    /// The movable chat window (Twitch / YouTube pop-out chat, ARCHITECTURE §9.9).
    Chat,
}

pub const PANES: [Pane; 2] = [Pane::Drawer, Pane::Chat];

impl Pane {
    pub fn index(self) -> usize {
        match self {
            Pane::Drawer => 0,
            Pane::Chat => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// T2 is loading WebView2Loader.dll and asking for the runtime.
    Loading,
    /// The loader is on T0; the environment waits for the island to rest.
    LoaderReady,
    Creating,
    Ready,
    /// Every pane closed; the environment is kept only to hear BrowserProcessExited.
    Closing,
    /// The environment is gone; T2 frees the loader.
    Releasing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Open(Pane),
    Close(Pane),
    /// T2's load: the loader and an installed runtime (true), or neither (false).
    Loaded(bool),
    /// The island is at rest: the environment (DLL loads, browser launch) may be created.
    Rest,
    EnvCreated(bool),
    Controller(Pane, bool),
    BrowserExited,
    /// `REAP_MS` after the last pane closed.
    ReapDue,
    /// T2 freed the loader.
    Freed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    LoadLoader,
    CreateEnv,
    CreateController(Pane),
    /// The controller exists and is wanted: navigate and show.
    Ready(Pane),
    ClosePane(Pane),
    ArmReap,
    ReleaseEnv,
    FreeLoader,
    Reap,
    /// The WebView2 runtime is not installed (nothing is downloaded).
    Missing,
    Failed,
}

/// The host's lifecycle. Pure; `step` is the only way in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lifecycle {
    pub phase: Phase,
    want: [bool; 2],
    have: [bool; 2],
    creating: [bool; 2],
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            want: [false; 2],
            have: [false; 2],
            creating: [false; 2],
        }
    }
}

impl Lifecycle {
    pub fn wanted(&self, p: Pane) -> bool {
        self.want[p.index()]
    }

    #[cfg(test)]
    pub fn open(&self, p: Pane) -> bool {
        self.have[p.index()]
    }

    fn any(a: [bool; 2]) -> bool {
        a[0] || a[1]
    }

    /// Ready with nothing wanted, open or being created: start closing.
    fn maybe_close(&mut self, out: &mut Vec<Action>) {
        if self.phase == Phase::Ready
            && !Self::any(self.want)
            && !Self::any(self.have)
            && !Self::any(self.creating)
        {
            self.phase = Phase::Closing;
            out.push(Action::ArmReap);
        }
    }

    pub fn step(&mut self, input: Input, at_rest: bool) -> Vec<Action> {
        let mut out = Vec::new();
        match input {
            Input::Open(p) => {
                self.want[p.index()] = true;
                match self.phase {
                    Phase::Idle => {
                        self.phase = Phase::Loading;
                        out.push(Action::LoadLoader);
                    }
                    Phase::Ready if !self.have[p.index()] && !self.creating[p.index()] => {
                        self.creating[p.index()] = true;
                        out.push(Action::CreateController(p));
                    }
                    // Loading / creating pick the pane up when they finish; a reopen while
                    // closing waits until the old browser is gone (`Freed`).
                    _ => {}
                }
            }
            Input::Close(p) => {
                self.want[p.index()] = false;
                if self.have[p.index()] {
                    self.have[p.index()] = false;
                    out.push(Action::ClosePane(p));
                }
                if self.phase == Phase::LoaderReady && !Self::any(self.want) {
                    self.phase = Phase::Releasing;
                    out.push(Action::FreeLoader);
                }
                self.maybe_close(&mut out);
            }
            Input::Loaded(ok) if self.phase == Phase::Loading => {
                if !ok {
                    self.phase = Phase::Idle;
                    self.want = [false; 2];
                    out.push(Action::Missing);
                } else if !Self::any(self.want) {
                    self.phase = Phase::Releasing;
                    out.push(Action::FreeLoader);
                } else {
                    self.phase = Phase::LoaderReady;
                }
            }
            Input::EnvCreated(ok) if self.phase == Phase::Creating => {
                if !ok {
                    self.phase = Phase::Releasing;
                    self.want = [false; 2];
                    out.push(Action::FreeLoader);
                    out.push(Action::Failed);
                } else {
                    self.phase = Phase::Ready;
                    for p in PANES {
                        if self.want[p.index()] {
                            self.creating[p.index()] = true;
                            out.push(Action::CreateController(p));
                        }
                    }
                    self.maybe_close(&mut out);
                }
            }
            Input::Controller(p, ok) if self.creating[p.index()] => {
                self.creating[p.index()] = false;
                match (ok, self.want[p.index()]) {
                    (true, true) => {
                        self.have[p.index()] = true;
                        out.push(Action::Ready(p));
                    }
                    (true, false) => out.push(Action::ClosePane(p)),
                    (false, _) => {
                        self.want[p.index()] = false;
                        out.push(Action::Failed);
                    }
                }
                self.maybe_close(&mut out);
            }
            Input::BrowserExited => match self.phase {
                Phase::Closing => {
                    self.phase = Phase::Releasing;
                    out.push(Action::ReleaseEnv);
                    out.push(Action::FreeLoader);
                }
                Phase::Ready => {
                    // The browser died under open panes: close them all.
                    for p in PANES {
                        if self.have[p.index()] {
                            out.push(Action::ClosePane(p));
                        }
                    }
                    *self = Self {
                        phase: Phase::Releasing,
                        ..Self::default()
                    };
                    out.push(Action::ReleaseEnv);
                    out.push(Action::FreeLoader);
                    out.push(Action::Failed);
                }
                _ => {}
            },
            Input::ReapDue => match self.phase {
                Phase::Closing => {
                    // BrowserProcessExited was not heard in time: release anyway.
                    self.phase = Phase::Releasing;
                    out.push(Action::ReleaseEnv);
                    out.push(Action::FreeLoader);
                    out.push(Action::Reap);
                }
                Phase::Releasing | Phase::Idle => out.push(Action::Reap),
                // Reopened meanwhile: the reap would hit the new browser.
                _ => {}
            },
            Input::Freed if self.phase == Phase::Releasing => {
                self.phase = Phase::Idle;
                if Self::any(self.want) {
                    self.phase = Phase::Loading;
                    out.push(Action::LoadLoader);
                }
            }
            // Out-of-phase answers (a late controller, a second Loaded) change nothing.
            Input::Rest
            | Input::Loaded(_)
            | Input::EnvCreated(_)
            | Input::Controller(..)
            | Input::Freed => {}
        }
        if at_rest && self.phase == Phase::LoaderReady {
            self.phase = Phase::Creating;
            out.push(Action::CreateEnv);
        }
        out
    }
}

/// The Web tab's module state: the pinned sites and the host lifecycle.
pub struct WebModule {
    /// At most `MAX_SITES` (`add` refuses more).
    pub sites: Vec<Site>,
    pub life: Lifecycle,
    /// The site the drawer shows (index into `sites`).
    pub current: Option<usize>,
    /// The Web view's hint line ("Opening…", "WebView2 runtime not installed").
    pub hint: Option<&'static str>,
}

impl WebModule {
    pub fn new() -> Self {
        Self {
            sites: Vec::new(),
            life: Lifecycle::default(),
            current: None,
            hint: None,
        }
    }

    /// Adds a site from the add field; false when the input is not a site or the grid is full.
    pub fn add(&mut self, text: &str) -> bool {
        if self.sites.len() >= MAX_SITES {
            return false;
        }
        match site_from_input(text) {
            Some(s) => {
                self.sites.push(s);
                true
            }
            None => false,
        }
    }

    pub fn remove(&mut self, i: usize) -> bool {
        if i < self.sites.len() {
            self.sites.remove(i);
            if self.current == Some(i) {
                self.current = None;
            }
            true
        } else {
            false
        }
    }
}

impl Module for WebModule {
    fn id(&self) -> ModuleId {
        ModuleId::Web
    }

    fn start(&mut self, _ctx: &Ctx) -> Result<()> {
        // Cold tier: nothing exists until a drawer opens.
        Ok(())
    }

    fn on_event(&mut self, ev: &AppEvent, _ctx: &Ctx) {
        if let AppEvent::Trim = ev {
            self.hint = None;
        }
    }

    fn stop(&mut self, _ctx: &Ctx) {
        // The host objects are the app's (T0 windows); the app closes them before this.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    #[test]
    fn sites_from_typed_input() {
        let s = site_from_input("  youtube.com ").unwrap();
        assert_eq!(s.url, "https://youtube.com");
        assert_eq!(s.name, "Youtube");
        let s = site_from_input("https://www.twitch.tv/popout/x/chat?popout=").unwrap();
        assert_eq!(host_of(&s.url), "www.twitch.tv");
        assert_eq!(s.name, "Twitch");
        assert_eq!(
            site_from_input("http://user:pw@example.org:8080/a").map(|s| s.name),
            Some("Example".into())
        );
        for bad in [
            "",
            "localhost",
            "javascript:alert(1)",
            "file:///C:/x",
            "ftp://a.b",
            "a b.com",
            ".com",
            "exa_mple.com",
        ] {
            assert_eq!(site_from_input(bad), None, "{bad}");
        }
        assert_eq!(site_from_input(&"a".repeat(MAX_URL + 1)), None);
    }

    #[test]
    fn settings_sites_are_sanitised_and_capped() {
        let mut v: Vec<Site> = (0..8)
            .map(|i| Site {
                name: String::new(),
                url: format!("https://site{i}.example"),
            })
            .collect();
        v.insert(
            0,
            Site {
                name: "x".into(),
                url: "file:///c:/".into(),
            },
        );
        sanitise(&mut v);
        assert_eq!(v.len(), MAX_SITES);
        assert_eq!(v[0].name, "Site0");
        let mut m = WebModule::new();
        m.sites = v;
        assert!(!m.add("one-more.example"), "grid full");
        assert!(m.remove(0) && !m.remove(99));
        assert!(m.add("one-more.example"));
        assert_eq!(monogram(&m.sites[4]), 'O');
        assert_eq!(
            tint(&m.sites[4]),
            tint(&site_from_input("ONE-MORE.example/x").unwrap())
        );
    }

    #[test]
    fn open_waits_for_rest_then_shows() {
        let mut l = Lifecycle::default();
        assert_eq!(l.step(Input::Open(Pane::Drawer), false), vec![LoadLoader]);
        assert_eq!(
            l.step(Input::Loaded(true), false),
            vec![],
            "island still animating"
        );
        assert_eq!(l.phase, Phase::LoaderReady);
        assert_eq!(l.step(Input::Rest, true), vec![CreateEnv]);
        assert_eq!(
            l.step(Input::EnvCreated(true), true),
            vec![CreateController(Pane::Drawer)]
        );
        assert_eq!(
            l.step(Input::Controller(Pane::Drawer, true), true),
            vec![Ready(Pane::Drawer)]
        );
        assert!(l.open(Pane::Drawer));
        // The chat drawer joins the same environment.
        assert_eq!(
            l.step(Input::Open(Pane::Chat), true),
            vec![CreateController(Pane::Chat)]
        );
        assert_eq!(
            l.step(Input::Controller(Pane::Chat, true), true),
            vec![Ready(Pane::Chat)]
        );
        assert_eq!(
            l.step(Input::Close(Pane::Drawer), true),
            vec![ClosePane(Pane::Drawer)]
        );
        assert_eq!(l.phase, Phase::Ready, "chat still open");
        assert_eq!(
            l.step(Input::Close(Pane::Chat), true),
            vec![ClosePane(Pane::Chat), ArmReap]
        );
        assert_eq!(
            l.step(Input::BrowserExited, true),
            vec![ReleaseEnv, FreeLoader]
        );
        assert_eq!(l.step(Input::Freed, true), vec![]);
        assert_eq!(l.step(Input::ReapDue, true), vec![Reap]);
        assert_eq!(l, Lifecycle::default());
    }

    #[test]
    fn close_while_loading_or_creating_releases_everything() {
        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), true);
        assert_eq!(l.step(Input::Close(Pane::Drawer), true), vec![]);
        assert_eq!(l.step(Input::Loaded(true), true), vec![FreeLoader]);
        assert_eq!(l.step(Input::Freed, true), vec![]);
        assert_eq!(l.phase, Phase::Idle);

        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), false);
        l.step(Input::Loaded(true), false);
        assert_eq!(l.step(Input::Close(Pane::Drawer), false), vec![FreeLoader]);

        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), true);
        l.step(Input::Loaded(true), true);
        l.step(Input::Close(Pane::Drawer), true);
        assert_eq!(l.step(Input::EnvCreated(true), true), vec![ArmReap]);
        assert_eq!(l.phase, Phase::Closing);

        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), true);
        l.step(Input::Loaded(true), true);
        l.step(Input::EnvCreated(true), true);
        l.step(Input::Close(Pane::Drawer), true);
        assert_eq!(
            l.step(Input::Controller(Pane::Drawer, true), true),
            vec![ClosePane(Pane::Drawer), ArmReap]
        );
    }

    #[test]
    fn missing_runtime_and_failures() {
        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), true);
        assert_eq!(l.step(Input::Loaded(false), true), vec![Missing]);
        assert_eq!(l, Lifecycle::default());

        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), true);
        l.step(Input::Loaded(true), true);
        assert_eq!(
            l.step(Input::EnvCreated(false), true),
            vec![FreeLoader, Failed]
        );
        assert_eq!(l.step(Input::Freed, true), vec![]);

        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), true);
        l.step(Input::Loaded(true), true);
        l.step(Input::EnvCreated(true), true);
        assert_eq!(
            l.step(Input::Controller(Pane::Drawer, false), true),
            vec![Failed, ArmReap]
        );
        // The browser crashing under an open pane closes it.
        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Chat), true);
        l.step(Input::Loaded(true), true);
        l.step(Input::EnvCreated(true), true);
        l.step(Input::Controller(Pane::Chat, true), true);
        assert_eq!(
            l.step(Input::BrowserExited, true),
            vec![ClosePane(Pane::Chat), ReleaseEnv, FreeLoader, Failed]
        );
    }

    #[test]
    fn exit_not_heard_and_reopen_while_closing() {
        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), true);
        l.step(Input::Loaded(true), true);
        l.step(Input::EnvCreated(true), true);
        l.step(Input::Controller(Pane::Drawer, true), true);
        l.step(Input::Close(Pane::Drawer), true);
        assert_eq!(
            l.step(Input::ReapDue, true),
            vec![ReleaseEnv, FreeLoader, Reap]
        );
        assert_eq!(
            l.step(Input::BrowserExited, true),
            vec![],
            "late exit ignored"
        );
        l.step(Input::Freed, true);
        assert_eq!(l.phase, Phase::Idle);

        // Reopen during closing: waits for the old browser, then loads again; the reap that
        // falls after the reopen is skipped.
        let mut l = Lifecycle::default();
        l.step(Input::Open(Pane::Drawer), true);
        l.step(Input::Loaded(true), true);
        l.step(Input::EnvCreated(true), true);
        l.step(Input::Controller(Pane::Drawer, true), true);
        l.step(Input::Close(Pane::Drawer), true);
        assert_eq!(l.step(Input::Open(Pane::Drawer), true), vec![]);
        assert_eq!(
            l.step(Input::BrowserExited, true),
            vec![ReleaseEnv, FreeLoader]
        );
        assert_eq!(l.step(Input::Freed, true), vec![LoadLoader]);
        assert_eq!(l.step(Input::ReapDue, true), vec![]);
        assert_eq!(l.step(Input::Loaded(true), true), vec![CreateEnv]);
    }
}
