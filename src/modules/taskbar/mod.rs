//! Pilox's own taskbar (ARCHITECTURE §9.15, optional, off by default): a dock of real glass on
//! the bottom edge with Start, search, the apps pinned to the Windows taskbar and the running
//! ones, the tray, quick settings and the clock. The Windows taskbar is hidden meanwhile.
//!
//! The Windows taskbar's state is the owner's setting, so it is changed only while the dock is
//! on and restored exactly: on disable, on exit, and on the next start after a forced kill.
//! The original state is written to `taskbar-restore.json` before the first change and removed
//! after the restore; `decide` is the pure rule over it.

use serde::{Deserialize, Serialize};
use windows::core::Result;

use crate::event::AppEvent;

use super::{Ctx, Module, ModuleId};

/// ABS_AUTOHIDE in SHAppBarMessage(ABM_GETSTATE / ABM_SETSTATE).
pub const ABS_AUTOHIDE: u32 = 0x1;
/// Open windows listed for the phone (Pilox Remote's Apps tab): capped.
pub const MAX_APPS: usize = 12;
/// Apps in the dock, pinned and running together: capped.
pub const MAX_DOCK: usize = 20;
/// The owner's own pins, and the Windows pins taken off the dock: capped each.
pub const MAX_OWN: usize = 32;
/// Windows looked at for the dock: capped.
pub const MAX_WINDOWS: usize = 48;
/// The file that remembers the owner's taskbar state while the notch has changed it.
pub const RESTORE_FILE: &str = "taskbar-restore.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Pilox started (a file left by a forced kill is found here).
    Start,
    /// The owner switched the notch on.
    Enable,
    /// The owner switched it off.
    Disable,
    /// Pilox is exiting.
    Exit,
}

/// What to do with the real taskbar and the restore file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Decision {
    /// ABM_SETSTATE with this value.
    pub set_state: Option<u32>,
    /// Write the restore file with this original state before setting anything.
    pub save: Option<u32>,
    /// Remove the restore file after setting the state.
    pub clear: bool,
}

/// The restore rule. `enabled`: the notch is (or stays) on after this trigger; `saved`: the
/// original state in the restore file; `current`: ABM_GETSTATE now. Pure.
pub fn decide(trigger: Trigger, enabled: bool, saved: Option<u32>, current: u32) -> Decision {
    let hide = |original: u32| original | ABS_AUTOHIDE;
    match (trigger, enabled, saved) {
        // Restore whatever a previous run changed, exactly.
        (Trigger::Disable | Trigger::Exit, _, Some(original))
        | (Trigger::Start | Trigger::Enable, false, Some(original)) => Decision {
            set_state: (current != original).then_some(original),
            save: None,
            clear: true,
        },
        (Trigger::Disable | Trigger::Exit, _, None)
        | (Trigger::Start | Trigger::Enable, false, None) => Decision::default(),
        // On with a file already there (a forced kill while on, then a start with the notch
        // still on): the file keeps the owner's original; only hide again.
        (Trigger::Start | Trigger::Enable, true, Some(original)) => Decision {
            set_state: (current != hide(original)).then_some(hide(original)),
            save: None,
            clear: false,
        },
        (Trigger::Start | Trigger::Enable, true, None) => Decision {
            set_state: (current & ABS_AUTOHIDE == 0).then_some(hide(current)),
            save: Some(current),
            clear: false,
        },
    }
}

/// Whether the Windows taskbar shows after `trigger` (None: leave it as it is). `left`: a run
/// left its restore file, readable or not. Apart from `decide`: the bar has to come back also
/// when the owner's original state is not known any more. Pure.
pub fn bar_shows(trigger: Trigger, enabled: bool, left: bool) -> Option<bool> {
    match (trigger, enabled) {
        (Trigger::Disable | Trigger::Exit, _) => Some(true),
        (Trigger::Start | Trigger::Enable, true) => Some(false),
        // Another program may have hidden it: only what Pilox left behind is repaired.
        (Trigger::Start | Trigger::Enable, false) => left.then_some(true),
    }
}

/// The restore file's text. Pure.
pub fn restore_json(original: u32) -> String {
    format!("{{\"original_state\":{original}}}\n")
}

/// The original state from the restore file; None for anything else. Pure.
pub fn parse_restore(bytes: &[u8]) -> Option<u32> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let n = v.get("original_state")?.as_u64()?;
    // ABM_SETSTATE knows two bits (auto-hide, always-on-top).
    (n <= 0x3).then_some(n as u32)
}

/// An open window, for the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// The top-level window (activated on a click).
    pub hwnd: isize,
    /// Executable stem ("chrome"), for the monogram and tint; never logged.
    pub name: String,
    pub active: bool,
    /// The window's process (Pilox Remote's Apps tab: its name, icon and package id).
    pub pid: u32,
    /// The window's title, at most `MAX_TITLE` characters (the phone's Open Windows row);
    /// never logged.
    pub title: String,
}

/// Longest window title kept, characters.
pub const MAX_TITLE: usize = 80;

/// Whether a top-level window is an app the taskbar would show: visible, not cloaked, not a
/// tool window, unowned (or an app window), with a title. Pure over the window's facts.
pub fn is_app_window(
    visible: bool,
    cloaked: bool,
    tool: bool,
    owned: bool,
    app_window: bool,
    title_len: usize,
) -> bool {
    visible && !cloaked && title_len > 0 && (app_window || (!tool && !owned))
}

/// An app pinned to the Windows taskbar, or to the dock alone (settings.json).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pin {
    pub name: String,
    /// The shortcut, opened when the app does not run.
    pub target: String,
    /// Which app it is, lowercased: the id it gives itself (AppUserModelID), as Windows groups
    /// its own taskbar, or else the program's path.
    pub key: String,
    /// What the shell makes the icon from.
    pub icon: String,
    /// The program's path, lowercased ("": saved before this was kept).
    pub path: String,
}

/// An open app window, front to back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppWindow {
    pub hwnd: isize,
    /// As in `Pin`.
    pub key: String,
    pub name: String,
    pub icon: String,
    /// As in `Pin`.
    pub path: String,
    /// What opens another one: the program, or a Store app's place in the shell.
    pub open: String,
}

/// A program's path without the folder that changes with every update (Squirrel's
/// `app-1.0.9`), so an app stays the same app. Pure.
fn program(path: &str) -> String {
    let versioned = |part: &str| {
        part.strip_prefix("app-")
            .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
    };
    path.split('\\')
        .filter(|part| !versioned(part))
        .collect::<Vec<_>>()
        .join("\\")
}

/// The program a shortcut to `exe` with `args` starts in the end, lowercased: Squirrel's
/// `Update.exe --processStart App.exe` starts the App.exe beside it. Pure.
pub fn link_program(exe: &str, args: &str) -> String {
    const START: &str = "--processstart";
    let exe = exe.to_lowercase();
    let args = args.to_lowercase();
    let Some(dir) = exe.strip_suffix("\\update.exe") else {
        return exe;
    };
    let app = args
        .split_once(START)
        .map(|(_, rest)| rest.trim_start_matches(['=', ' ', '"']))
        .and_then(|rest| rest.split(['"', ' ']).next())
        .filter(|app| app.ends_with(".exe") && !app.contains(['\\', '/']));
    match app {
        Some(app) => format!("{dir}\\{app}"),
        None => exe,
    }
}

/// Whether two `(key, path)` are the same app. Two that both say who they are have to agree:
/// web apps and browser profiles share one program. A window often does not say (Windows keeps
/// that to itself when the whole process set it): then the program decides. Pure.
fn same_app(a: (&str, &str), b: (&str, &str)) -> bool {
    if a.0 == b.0 {
        return true;
    }
    let named = |(key, path): (&str, &str)| !path.is_empty() && key != path;
    if named(a) && named(b) {
        return false;
    }
    let of = |(key, path): (&str, &str)| program(if path.is_empty() { key } else { path });
    of(a) == of(b)
}

/// One place in the dock: an app, pinned, running or both. Names are never logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockApp {
    pub key: String,
    pub name: String,
    pub icon: String,
    /// The pinned shortcut.
    pub target: Option<String>,
    /// Its windows, front to back.
    pub windows: Vec<isize>,
    /// As in `Pin`.
    pub path: String,
    /// What opens it without a shortcut.
    pub open: String,
}

/// Where the app `(key, path)` is in the dock: the one with the same name for itself first. Pure.
fn place_of(apps: &[DockApp], key: &str, path: &str) -> Option<usize> {
    apps.iter().position(|a| a.key == key).or_else(|| {
        apps.iter()
            .position(|a| same_app((&a.key, &a.path), (key, path)))
    })
}

/// The dock's apps: the pins in their order, then the other running apps in the order they were
/// first seen (`seen`, kept by the caller), so a place never moves because a window came to the
/// front. On a dock with room for `max` a running app wins over a pin that does not run: with
/// the Windows taskbar hidden there is no other way to its windows. Pure.
pub fn dock_apps(
    pins: &[Pin],
    windows: &[AppWindow],
    seen: &mut Vec<String>,
    max: usize,
) -> Vec<DockApp> {
    let mut out: Vec<DockApp> = Vec::new();
    for p in pins {
        if place_of(&out, &p.key, &p.path).is_none() {
            out.push(DockApp {
                key: p.key.clone(),
                name: p.name.clone(),
                icon: p.icon.clone(),
                target: Some(p.target.clone()),
                windows: Vec::new(),
                path: p.path.clone(),
                open: p.target.clone(),
            });
        }
    }
    seen.retain(|k| windows.iter().any(|w| w.key == *k));
    for w in windows {
        if !seen.contains(&w.key) {
            seen.push(w.key.clone());
        }
    }
    for k in seen.iter() {
        let Some(w) = windows.iter().find(|w| w.key == *k) else {
            continue;
        };
        if place_of(&out, &w.key, &w.path).is_none() {
            out.push(DockApp {
                key: w.key.clone(),
                name: w.name.clone(),
                icon: w.icon.clone(),
                target: None,
                windows: Vec::new(),
                path: w.path.clone(),
                open: w.open.clone(),
            });
        }
    }
    for w in windows {
        if let Some(i) = place_of(&out, &w.key, &w.path) {
            out[i].windows.push(w.hwnd);
        }
    }
    let max = max.min(MAX_DOCK);
    while out.len() > max {
        match out.iter().rposition(|a| a.windows.is_empty()) {
            Some(i) => {
                out.remove(i);
            }
            None => out.truncate(max),
        }
    }
    out
}

/// The dock's pins: the Windows taskbar's without the ones the owner took off the dock, then
/// the dock's own. Windows' list itself is never changed. Pure.
pub fn merge_pins(windows: &[Pin], own: &[Pin], off: &[String]) -> Vec<Pin> {
    let mut out: Vec<Pin> = windows
        .iter()
        // Taken off before pins had ids of their own, it is in the list by its path.
        .filter(|p| !off.contains(&p.key) && !off.contains(&p.path))
        .cloned()
        .collect();
    for p in own {
        let new = |o: &Pin| !same_app((&o.key, &o.path), (&p.key, &p.path));
        if out.iter().all(new) {
            out.push(p.clone());
        }
    }
    out
}

/// Pins `app` to the dock, or takes it off, in the owner's two lists. Pure.
pub fn toggle_pin(app: &DockApp, own: &mut Vec<Pin>, off: &mut Vec<String>) {
    let same = |p: &Pin| same_app((&p.key, &p.path), (&app.key, &app.path));
    if app.target.is_some() {
        own.retain(|p| !same(p));
        if !off.contains(&app.key) && off.len() < MAX_OWN {
            off.push(app.key.clone());
        }
    } else {
        off.retain(|k| *k != app.key && *k != app.path);
        // Taken off the dock before, it may still be one of Windows' own pins: then this only
        // covers the time until Windows drops it, and `merge_pins` keeps one of the two.
        if !own.iter().any(same) && own.len() < MAX_OWN {
            own.push(Pin {
                name: app.name.clone(),
                target: app.open.clone(),
                key: app.key.clone(),
                icon: app.icon.clone(),
                path: app.path.clone(),
            });
        }
    }
}

/// What opens another window of `app`: its shortcut, or the program itself. Pure.
pub fn launch_target(app: &DockApp) -> String {
    app.target.clone().unwrap_or_else(|| app.open.clone())
}

/// Longest name on the dock's label and in its menu, characters.
const MAX_LABEL: usize = 40;

/// An app's name as the owner reads it: one line, cut when it is long. Pure.
pub fn label(name: &str) -> String {
    let name = name.trim();
    if name.chars().count() <= MAX_LABEL {
        return name.to_owned();
    }
    let cut: String = name.chars().take(MAX_LABEL - 1).collect();
    format!("{}\u{2026}", cut.trim_end())
}

/// What a click on an app does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockAct {
    Launch(String),
    Activate(isize),
    Minimise(isize),
}

/// The Windows taskbar's rule: start it, bring it to the front, step through its windows, or
/// put its only window away. `front`: the foreground window. Pure.
pub fn click(app: &DockApp, front: isize) -> Option<DockAct> {
    match (app.windows.as_slice(), app.windows.contains(&front)) {
        ([], _) => app.target.clone().map(DockAct::Launch),
        ([only], true) => Some(DockAct::Minimise(*only)),
        // The one furthest back: repeated clicks go round all of them.
        ([.., last], true) => Some(DockAct::Activate(*last)),
        ([first, ..], false) => Some(DockAct::Activate(*first)),
    }
}

/// Windows of the shell that belong to its taskbar: while one of them is in front, the borrowed
/// Windows taskbar stays. Pure.
pub fn tray_class(class: &str) -> bool {
    matches!(
        class,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "XamlExplorerHostIslandWindow"
            | "ControlCenterWindow"
            | "Windows.UI.Core.CoreWindow"
            | "ShellUXFrameWindowClass"
    )
}

/// Windows of the shell opened from the dock: an auto-hiding dock stays while one is in front.
/// Pure.
pub fn holds_dock(class: &str) -> bool {
    matches!(
        class,
        "TopLevelWindowForOverflowXamlIsland"
            | "ControlCenterWindow"
            | "Windows.UI.Core.CoreWindow"
    )
}

/// A panel of the shell that a dock button opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flyout {
    Quick,
    Notifications,
}

impl Flyout {
    pub fn class(self) -> &'static str {
        match self {
            Flyout::Quick => "ControlCenterWindow",
            Flyout::Notifications => "Windows.UI.Core.CoreWindow",
        }
    }

    /// Whether a window of `class()` that shows is this panel. `program`: its program's name;
    /// `height` of it and of its monitor, px. The notifications share their class with Start and
    /// with Store apps, and their program shows the small notices at the edge too. Pure.
    pub fn is(self, program: &str, height: i32, monitor: i32) -> bool {
        match self {
            Flyout::Quick => true,
            Flyout::Notifications => {
                program.eq_ignore_ascii_case("ShellExperienceHost") && height * 4 > monitor * 3
            }
        }
    }
}

/// How far a window may reach into the dock before the dock goes, DIP: a window's rectangle has an
/// invisible border of up to 8 DIP.
const NEEDS_ROOM: f32 = 9.0;

/// Whether the window in front needs the place the dock's body takes. Both `[l, t, r, b]`, screen
/// px. Pure.
pub fn needs_room(window: [i32; 4], body: [i32; 4], scale: f32) -> bool {
    let slack = (NEEDS_ROOM * scale).round() as i32;
    let across = window[2].min(body[2]) - window[0].max(body[0]);
    let down = window[3].min(body[3]) - window[1].max(body[1]);
    across > slack && down > slack
}

/// An app's icon: its key and the pixels (None: the shell had none, the tile keeps its letter).
pub type Icon = (String, Option<Vec<u8>>);

#[derive(Debug)]
pub enum TaskbarEvent {
    /// T2's look at the pins and the open windows (capped at MAX_DOCK and MAX_WINDOWS).
    Apps(Vec<Pin>, Vec<AppWindow>),
    /// The hidden icons' popup did not open: the Windows taskbar is lent instead.
    NoPopup,
    /// Windows kept another window in front of the lent taskbar.
    LoanRefused,
    /// Premultiplied BGRA icons of this edge, px.
    Icons(u32, Vec<Icon>),
}

pub struct TaskbarModule {
    pub enabled: bool,
    /// Capped at MAX_DOCK.
    pub apps: Vec<DockApp>,
    /// Running apps without a pin, first seen first (capped with the windows).
    pub seen: Vec<String>,
    /// T2's last look at Windows' pins and the open windows (capped as in `TaskbarEvent`).
    pub windows_pins: Vec<Pin>,
    pub windows: Vec<AppWindow>,
}

impl TaskbarModule {
    pub fn new() -> Self {
        Self {
            enabled: false,
            apps: Vec::new(),
            seen: Vec::new(),
            windows_pins: Vec::new(),
            windows: Vec::new(),
        }
    }
}

impl Module for TaskbarModule {
    fn id(&self) -> ModuleId {
        ModuleId::Taskbar
    }

    fn start(&mut self, _ctx: &Ctx) -> Result<()> {
        Ok(())
    }

    fn on_event(&mut self, ev: &AppEvent, _ctx: &Ctx) {
        // The app list is rebuilt from the shell whenever the dock shows.
        if matches!(ev, AppEvent::Trim) && !self.enabled {
            self.apps = Vec::new();
            self.windows_pins = Vec::new();
            self.windows = Vec::new();
        }
    }

    fn stop(&mut self, _ctx: &Ctx) {
        self.apps.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notifications_are_told_from_a_notice_and_from_start() {
        let notes = Flyout::Notifications;
        // As read on 26340.
        assert!(notes.is("ShellExperienceHost", 1008, 1080));
        assert!(!notes.is("ShellExperienceHost", 400, 1080), "a notice");
        assert!(!notes.is("ShellExperienceHost", 1, 1080));
        for other in ["StartMenuExperienceHost", "SearchHost", "Game", ""] {
            assert!(!notes.is(other, 1080, 1080), "{other}");
        }
        assert!(Flyout::Quick.is("ShellHost", 600, 1080));
    }

    #[test]
    fn a_window_needs_the_docks_place_only_when_it_reaches_in() {
        // 1920 x 1080 at 150 %: the dock's body in the middle, 12 px above the edge.
        let body = [600, 990, 1320, 1068];
        for (what, window, needs) in [
            ("maximised", [-11, -11, 1931, 1091], true),
            ("snapped to the left half", [-11, 0, 971, 1091], true),
            ("a window in the middle", [387, 232, 1522, 938], false),
            (
                "its invisible border touches",
                [387, 232, 1522, 1001],
                false,
            ),
            ("dragged over the dock", [387, 400, 1522, 1040], true),
            ("low, but beside the dock", [-11, 500, 590, 1091], false),
            ("minimised", [-32000, -32000, -31840, -31961], false),
        ] {
            assert_eq!(needs_room(window, body, 1.5), needs, "{what}");
        }
        // Nothing is drawn yet.
        assert!(!needs_room(body, [0; 4], 1.0));
    }

    fn pin(key: &str) -> Pin {
        named_pin(key, key)
    }

    fn named_pin(key: &str, path: &str) -> Pin {
        Pin {
            name: key.into(),
            target: format!("{key}.lnk"),
            key: key.into(),
            icon: key.into(),
            path: path.into(),
        }
    }

    fn win(hwnd: isize, key: &str) -> AppWindow {
        named_win(hwnd, key, key)
    }

    fn named_win(hwnd: isize, key: &str, path: &str) -> AppWindow {
        AppWindow {
            hwnd,
            key: key.into(),
            name: key.into(),
            icon: format!("{key}.ico"),
            path: path.into(),
            open: path.into(),
        }
    }

    fn dock(pins: &[Pin], windows: &[AppWindow]) -> Vec<DockApp> {
        dock_apps(pins, windows, &mut Vec::new(), MAX_DOCK)
    }

    fn keys(apps: &[DockApp]) -> Vec<&str> {
        apps.iter().map(|a| a.key.as_str()).collect()
    }

    #[test]
    fn places_stay_when_another_window_comes_to_the_front() {
        let pins = [pin("files"), pin("web")];
        let mut seen = Vec::new();
        let a = dock_apps(
            &pins,
            &[
                win(1, "code"),
                win(2, "web"),
                win(3, "mail"),
                win(4, "code"),
            ],
            &mut seen,
            MAX_DOCK,
        );
        assert_eq!(keys(&a), ["files", "web", "code", "mail"]);
        assert_eq!(a[2].windows, [1, 4]);
        assert!(a[0].windows.is_empty());
        let b = dock_apps(
            &pins,
            &[
                win(3, "mail"),
                win(4, "code"),
                win(1, "code"),
                win(2, "web"),
            ],
            &mut seen,
            MAX_DOCK,
        );
        assert_eq!(keys(&b), keys(&a));
        assert_eq!(b[2].windows, [4, 1], "front to back");
        // A closed app gives its place up and comes back at the end.
        let c = dock_apps(&pins, &[win(3, "mail")], &mut seen, MAX_DOCK);
        assert_eq!(keys(&c), ["files", "web", "mail"]);
        let d = dock_apps(
            &pins,
            &[win(5, "code"), win(3, "mail")],
            &mut seen,
            MAX_DOCK,
        );
        assert_eq!(keys(&d), ["files", "web", "mail", "code"]);
    }

    #[test]
    fn pins_are_the_docks_own() {
        let windows = [pin("files"), pin("web")];
        let (mut own, mut off) = (Vec::new(), Vec::new());
        let apps =
            |own: &[Pin], off: &[String]| dock(&merge_pins(&windows, own, off), &[win(1, "code")]);
        let a = apps(&own, &off);
        assert_eq!(keys(&a), ["files", "web", "code"]);
        assert_eq!(launch_target(&a[0]), "files.lnk");
        assert_eq!(
            launch_target(&a[2]),
            "code",
            "a running app starts from its program"
        );
        // Pin the running one, take one of Windows' own off.
        toggle_pin(&a[2], &mut own, &mut off);
        toggle_pin(&a[1], &mut own, &mut off);
        let b = apps(&own, &off);
        assert_eq!(keys(&b), ["files", "code"]);
        assert!(b[1].target.is_some());
        // And back again.
        toggle_pin(&b[1], &mut own, &mut off);
        let c = apps(&own, &off);
        assert!(c[1].target.is_none(), "running, no longer pinned");
        let web = DockApp {
            target: None,
            ..a[1].clone()
        };
        toggle_pin(&web, &mut own, &mut off);
        assert_eq!(keys(&apps(&own, &off)), ["files", "web", "code"]);
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(label(" Google Chrome "), "Google Chrome");
        let l = label(&"word ".repeat(20));
        assert!(
            l.chars().count() <= MAX_LABEL && l.ends_with('\u{2026}'),
            "{l}"
        );
    }

    #[test]
    fn the_dock_is_capped() {
        let many: Vec<AppWindow> = (0..40).map(|i| win(i, &format!("a{i}"))).collect();
        assert_eq!(dock(&[], &many).len(), MAX_DOCK);
    }

    #[test]
    fn a_running_app_wins_over_a_pin_that_does_not_run() {
        let pins = [pin("a"), pin("b"), pin("c"), pin("d")];
        let some = |windows: &[AppWindow], max| dock_apps(&pins, windows, &mut Vec::new(), max);
        assert_eq!(keys(&some(&[win(1, "x")], 5)), ["a", "b", "c", "d", "x"]);
        // The last pin that does not run goes first; the others keep their order.
        let a = some(&[win(1, "x"), win(2, "d")], 3);
        assert_eq!(keys(&a), ["a", "d", "x"]);
        assert_eq!(a[1].windows, [2]);
        // Only running ones left: the newest has no room.
        let b = some(&[win(1, "x"), win(2, "y"), win(3, "z")], 2);
        assert_eq!(keys(&b), ["x", "y"]);
    }

    const CHROME: &str = r"c:\chrome\chrome.exe";
    const PROXY: &str = r"c:\chrome\chrome_proxy.exe";

    #[test]
    fn apps_that_share_a_program_are_told_apart_by_their_ids() {
        // Two web apps and a second profile, pinned, and the browser itself.
        let pins = [
            named_pin("chrome", CHROME),
            named_pin("chrome._crx_mail", PROXY),
            named_pin("chrome._crx_tube", PROXY),
            named_pin("chrome.userdata.profile2", CHROME),
        ];
        let a = dock(
            &pins,
            &[
                named_win(1, "chrome._crx_tube", CHROME),
                named_win(2, "chrome", CHROME),
                named_win(3, "chrome._crx_new", CHROME),
            ],
        );
        let of = |i: usize| a[i].windows.as_slice();
        assert_eq!(a.len(), 5);
        assert_eq!(
            (of(0), of(1), of(2), of(3)),
            (&[2][..], &[][..], &[1][..], &[][..])
        );
        assert_eq!(a[4].key, "chrome._crx_new");
    }

    #[test]
    fn a_window_that_does_not_say_who_it_is_goes_by_its_program() {
        let code = r"c:\code\code.exe";
        let a = dock(
            &[named_pin("microsoft.visualstudiocode", code)],
            &[win(1, code), win(2, code)],
        );
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].windows, [1, 2]);
        // An exact id wins over an earlier pin of the same program.
        let b = dock(
            &[pin(CHROME), named_pin("chrome", CHROME)],
            &[named_win(1, "chrome", CHROME)],
        );
        assert_eq!(b.len(), 1, "one program, one of them without an id");
        assert_eq!(b[0].windows, [1]);
    }

    #[test]
    fn a_launcher_and_its_app_are_one() {
        let update = r"C:\Users\me\AppData\Local\Discord\Update.exe";
        let path = link_program(update, "--processStart Discord.exe");
        assert_eq!(path, r"c:\users\me\appdata\local\discord\discord.exe");
        assert_eq!(
            link_program(update, "--processStart=\"Discord.exe\" -a"),
            path
        );
        assert_eq!(
            link_program(update, "--uninstall"),
            update.to_lowercase(),
            "not a start"
        );
        assert_eq!(
            link_program(update, r"--processStart ..\x.exe"),
            update.to_lowercase()
        );
        assert_eq!(
            link_program(r"C:\A\App.exe", "--processStart B.exe"),
            r"c:\a\app.exe"
        );
        // The app runs from a folder with its version, two of them after an update.
        let run = |v: &str| format!(r"c:\users\me\appdata\local\discord\app-{v}\discord.exe");
        let a = dock(
            &[named_pin("com.squirrel.discord.discord", &path)],
            &[win(1, &run("1.0.9")), win(2, &run("1.0.10"))],
        );
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].windows, [1, 2]);
        assert_eq!(program(r"c:\app-store\x.exe"), r"c:\app-store\x.exe");
    }

    #[test]
    fn settings_from_before_ids_still_count() {
        // A pin of the dock's own and one taken off, both saved by their path.
        let old = Pin {
            path: String::new(),
            ..pin(CHROME)
        };
        let windows = [named_pin("chrome", CHROME), named_pin("code", "code.exe")];
        let m = merge_pins(&windows, std::slice::from_ref(&old), &["code.exe".into()]);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].key, "chrome");
        let a = dock(
            std::slice::from_ref(&old),
            &[named_win(1, "chrome", CHROME)],
        );
        assert_eq!((a.len(), a[0].windows.len()), (1, 1));
        // Its menu takes it off, and pinning brings the other back.
        let (mut own, mut off) = (vec![old], vec!["code.exe".to_owned()]);
        toggle_pin(&a[0], &mut own, &mut off);
        assert!(own.is_empty());
        let code = &dock(&[], &[named_win(2, "code", "code.exe")])[0];
        toggle_pin(code, &mut own, &mut off);
        assert_eq!(off, [CHROME]);
        assert_eq!(own[0].target, "code.exe", "the program, not its picture");
    }

    #[test]
    fn a_click_does_what_the_windows_taskbar_does() {
        let mut a = dock(&[pin("web")], &[]).remove(0);
        assert_eq!(click(&a, 9), Some(DockAct::Launch("web.lnk".into())));
        a.windows = vec![1];
        assert_eq!(click(&a, 9), Some(DockAct::Activate(1)));
        assert_eq!(click(&a, 1), Some(DockAct::Minimise(1)));
        a.windows = vec![1, 2, 3];
        assert_eq!(click(&a, 9), Some(DockAct::Activate(1)));
        assert_eq!(click(&a, 1), Some(DockAct::Activate(3)), "round and round");
    }

    const SHOWN: u32 = 0x2; // ABS_ALWAYSONTOP, not auto-hidden
    const HIDDEN: u32 = SHOWN | ABS_AUTOHIDE;

    #[test]
    fn enable_then_disable_restores_exactly() {
        let d = decide(Trigger::Enable, true, None, SHOWN);
        assert_eq!(
            d,
            Decision {
                set_state: Some(HIDDEN),
                save: Some(SHOWN),
                clear: false
            }
        );
        let d = decide(Trigger::Disable, false, Some(SHOWN), HIDDEN);
        assert_eq!(
            d,
            Decision {
                set_state: Some(SHOWN),
                save: None,
                clear: true
            }
        );
    }

    #[test]
    fn an_owner_who_already_auto_hides_keeps_it() {
        let d = decide(Trigger::Enable, true, None, HIDDEN);
        assert_eq!(
            d,
            Decision {
                set_state: None,
                save: Some(HIDDEN),
                clear: false
            }
        );
        let d = decide(Trigger::Exit, true, Some(HIDDEN), HIDDEN);
        assert_eq!(
            d,
            Decision {
                set_state: None,
                save: None,
                clear: true
            }
        );
    }

    #[test]
    fn a_forced_kill_is_repaired_at_the_next_start() {
        // Killed while on: the file holds SHOWN, the taskbar is still hidden.
        let d = decide(Trigger::Start, false, Some(SHOWN), HIDDEN);
        assert_eq!(
            d,
            Decision {
                set_state: Some(SHOWN),
                save: None,
                clear: true
            }
        );
        // Started with the notch still on: hide again, keep the file's original.
        let d = decide(Trigger::Start, true, Some(SHOWN), HIDDEN);
        assert_eq!(
            d,
            Decision {
                set_state: None,
                save: None,
                clear: false
            }
        );
        let d = decide(Trigger::Start, true, Some(SHOWN), SHOWN);
        assert_eq!(
            d,
            Decision {
                set_state: Some(HIDDEN),
                save: None,
                clear: false
            }
        );
        // The owner turned auto-hide off by hand meanwhile: the file still wins on restore.
        let d = decide(Trigger::Exit, true, Some(SHOWN), SHOWN);
        assert_eq!(
            d,
            Decision {
                set_state: None,
                save: None,
                clear: true
            }
        );
    }

    #[test]
    fn nothing_happens_without_the_notch_or_a_file() {
        for t in [Trigger::Start, Trigger::Disable, Trigger::Exit] {
            assert_eq!(decide(t, false, None, SHOWN), Decision::default());
            assert_eq!(decide(t, false, None, HIDDEN), Decision::default());
        }
        assert_eq!(
            decide(Trigger::Exit, true, None, HIDDEN),
            Decision::default()
        );
    }

    #[test]
    fn the_bar_comes_back_without_a_readable_file() {
        for left in [false, true] {
            assert_eq!(bar_shows(Trigger::Disable, false, left), Some(true));
            assert_eq!(bar_shows(Trigger::Exit, true, left), Some(true));
            assert_eq!(bar_shows(Trigger::Enable, true, left), Some(false));
            assert_eq!(bar_shows(Trigger::Start, true, left), Some(false));
        }
        assert_eq!(bar_shows(Trigger::Start, false, true), Some(true), "a kill");
        assert_eq!(
            bar_shows(Trigger::Start, false, false),
            None,
            "another program's business"
        );
    }

    #[test]
    fn restore_file_round_trip() {
        for s in [0, 1, 2, 3] {
            assert_eq!(parse_restore(restore_json(s).as_bytes()), Some(s));
        }
        for bad in [
            &b""[..],
            b"{}",
            b"{\"original_state\":7}",
            b"{\"original_state\":-1}",
            b"x",
        ] {
            assert_eq!(parse_restore(bad), None);
        }
    }

    #[test]
    fn app_windows() {
        assert!(is_app_window(true, false, false, false, false, 5));
        assert!(
            !is_app_window(false, false, false, false, false, 5),
            "hidden"
        );
        assert!(
            !is_app_window(true, true, false, false, false, 5),
            "cloaked (other desktop)"
        );
        assert!(
            !is_app_window(true, false, true, false, false, 5),
            "tool window"
        );
        assert!(
            !is_app_window(true, false, false, true, false, 5),
            "owned dialog"
        );
        assert!(
            is_app_window(true, false, true, true, true, 5),
            "WS_EX_APPWINDOW wins"
        );
        assert!(
            !is_app_window(true, false, false, false, false, 0),
            "no title"
        );
    }
}
