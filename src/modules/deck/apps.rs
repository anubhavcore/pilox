//! Pilox Remote's Apps tab (Remote Phase 4A): the commands it sends, the macro allowlist, and
//! the index of what the PC last showed the phone. Pure.
//!
//! The phone never names a path, an argument or a shell string. It names an entry the PC
//! published: a pinned app, a catalog app or an output by its key (`key`, eight hex digits of a
//! hash the PC made from its own entry), a mixer row by its process id, a macro by its
//! allowlisted id. The connection thread checks every key against the latest `AppsIndex`
//! before T0 sees the command.

use std::collections::HashMap;
use std::sync::Arc;

use super::remote::{MediaKey, PowerAction, RemoteAction};
use super::trackpad::Combo;

/// Macro Deck tiles.
pub const SLOTS: usize = 6;
/// Catalog entries the Add sheet lists at most (Start menu shortcuts and common apps).
pub const MAX_CATALOG: usize = 300;
/// Mixer rows sent at most.
pub const MAX_MIXER: usize = 16;

/// An entry's key: FNV-1a (32 bit) of its lowercased text, as eight hex digits. Stable for
/// the same entry (so the phone's cached icon stays valid), never reversible into the path.
/// Pure.
pub fn key(s: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.to_lowercase().bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

/// Whether `s` has a key's shape. Pure.
pub fn key_ok(s: &str) -> bool {
    s.len() == 8
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The Macro Deck's allowlist: every tile is one of these, nothing else can be named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Macro {
    Cut,
    Copy,
    Paste,
    Undo,
    Screenshot,
    Snip,
    Record,
    Desktop,
    TaskView,
    TaskMgr,
    Explorer,
    PlayPause,
    Next,
    Previous,
    MuteAll,
    Mic,
    Focus,
    DisplayOff,
    Lock,
}

/// What a macro does, by who runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacroRun {
    /// Pressed on the phone's connection thread through the one injection gate.
    Key(Combo),
    /// A phone control T0 already has.
    Remote(RemoteAction),
    /// Through the two-tap power guard.
    Power(PowerAction),
    /// Needs T0's state (Pilox's screenshot, recording, mic, Focus).
    App,
}

impl Macro {
    pub const ALL: [Macro; 19] = [
        Macro::Cut,
        Macro::Copy,
        Macro::Paste,
        Macro::Undo,
        Macro::Screenshot,
        Macro::Snip,
        Macro::Record,
        Macro::Desktop,
        Macro::TaskView,
        Macro::TaskMgr,
        Macro::Explorer,
        Macro::PlayPause,
        Macro::Next,
        Macro::Previous,
        Macro::MuteAll,
        Macro::Mic,
        Macro::Focus,
        Macro::DisplayOff,
        Macro::Lock,
    ];

    /// The tiles of a new settings file: Stitch's deck with safe stand-ins for its
    /// app-specific Export and Open VS Code.
    pub const DEFAULT: [Macro; SLOTS] = [
        Macro::Cut,
        Macro::Paste,
        Macro::Screenshot,
        Macro::Desktop,
        Macro::MuteAll,
        Macro::DisplayOff,
    ];

    /// The id in settings.json and on the wire (at most 12 characters).
    pub fn id(self) -> &'static str {
        match self {
            Macro::Cut => "cut",
            Macro::Copy => "copy",
            Macro::Paste => "paste",
            Macro::Undo => "undo",
            Macro::Screenshot => "screenshot",
            Macro::Snip => "snip",
            Macro::Record => "record",
            Macro::Desktop => "desktop",
            Macro::TaskView => "task-view",
            Macro::TaskMgr => "task-mgr",
            Macro::Explorer => "explorer",
            Macro::PlayPause => "play-pause",
            Macro::Next => "next",
            Macro::Previous => "previous",
            Macro::MuteAll => "mute-all",
            Macro::Mic => "mic",
            Macro::Focus => "focus",
            Macro::DisplayOff => "display-off",
            Macro::Lock => "lock",
        }
    }

    pub fn from_id(s: &str) -> Option<Macro> {
        Macro::ALL.into_iter().find(|m| m.id() == s)
    }

    pub fn run(self) -> MacroRun {
        use MacroRun::{App, Key, Power, Remote};
        match self {
            Macro::Cut => Key(Combo::CtrlX),
            Macro::Copy => Key(Combo::CtrlC),
            Macro::Paste => Key(Combo::CtrlV),
            Macro::Undo => Key(Combo::CtrlZ),
            Macro::Snip => Key(Combo::WinShiftS),
            Macro::Desktop => Key(Combo::WinD),
            Macro::TaskView => Key(Combo::WinTab),
            Macro::TaskMgr => Key(Combo::CtrlShiftEsc),
            Macro::Explorer => Key(Combo::WinE),
            Macro::PlayPause => Remote(RemoteAction::Media(MediaKey::PlayPause)),
            Macro::Next => Remote(RemoteAction::Media(MediaKey::Next)),
            Macro::Previous => Remote(RemoteAction::Media(MediaKey::Previous)),
            Macro::MuteAll => Remote(RemoteAction::MuteToggle),
            Macro::DisplayOff => Power(PowerAction::DisplayOff),
            Macro::Lock => Power(PowerAction::Lock),
            Macro::Screenshot | Macro::Record | Macro::Mic | Macro::Focus => App,
        }
    }
}

pub fn default_macro_ids() -> Vec<String> {
    Macro::DEFAULT.iter().map(|m| m.id().to_owned()).collect()
}

/// Exactly `SLOTS` known ids: a missing or unknown one becomes that slot's default. Pure.
pub fn normalize_macros(ids: &[String]) -> Vec<String> {
    macros_of(ids).iter().map(|m| m.id().to_owned()).collect()
}

/// The tiles from saved ids (normalised the same way). Pure.
pub fn macros_of(ids: &[String]) -> [Macro; SLOTS] {
    let mut out = Macro::DEFAULT;
    for (slot, m) in out.iter_mut().enumerate() {
        if let Some(found) = ids.get(slot).and_then(|id| Macro::from_id(id)) {
            *m = found;
        }
    }
    out
}

/// One app in the mixer: its process, name (never logged), executable path (its icon's
/// source, never sent), volume percent, mute, and whether it is playing now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixerApp {
    pub pid: u32,
    pub name: String,
    pub path: String,
    pub volume: u8,
    pub muted: bool,
    pub active: bool,
}

/// T0's Apps tab data. All of it exists only while a phone has the tab open (`on`); closing
/// the tab for the last phone empties it.
#[derive(Debug, Default)]
pub struct AppsTab {
    /// A phone has Apps open: the mixer runs on T2.
    pub on: bool,
    pub mixer: Vec<MixerApp>,
    /// A mixer rescan is queued on T2; further signals wait for its answer.
    pub rescan_pending: bool,
    pub outputs: Vec<crate::platform::endpoint::Output>,
    pub current_output: Option<usize>,
    /// The Add sheet's apps, read when a phone asks (at most `MAX_CATALOG`).
    pub catalog: Vec<crate::store::settings::LaunchItem>,
    /// Keys of pinned apps that were running at the last look.
    pub running: Vec<String>,
    /// PNG icons by key (at most `MAX_ICONS`).
    pub icons: HashMap<String, Arc<[u8]>>,
    /// Icon keys already asked of T2 during this visit (each is made once).
    pub asked: Vec<String>,
    /// The last state sent (a new one goes out only when this changes).
    pub last: String,
    /// The PC's open app windows (Open Windows row), at most `taskbar::MAX_APPS`.
    pub windows: Vec<AppWindow>,
}

/// An open app window for the phone: its handle (what a tap names), app name and title (never
/// logged), executable path (its icon's source, never sent), and whether it is in front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppWindow {
    pub hwnd: isize,
    pub name: String,
    pub title: String,
    pub path: String,
    pub active: bool,
}

/// A mixer Solo: the app that plays alone and, for each app the Solo changed, whether it was
/// muted before (restored by Undo). At most `MAX_MIXER` entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Solo {
    pub pid: u32,
    pub saved: Vec<(u32, bool)>,
}

/// Solo `pid`: the mute changes to make, (pid, muted), and the Solo that undoes them. The
/// soloed app is unmuted, every other listed app muted; apps already in that state are left
/// alone (and not saved). None when `pid` is not listed. Pure.
pub fn solo_plan(rows: &[MixerApp], pid: u32) -> Option<(Vec<(u32, bool)>, Solo)> {
    if !rows.iter().any(|r| r.pid == pid) {
        return None;
    }
    let changes: Vec<(u32, bool)> = rows
        .iter()
        .filter(|r| r.muted != (r.pid != pid))
        .map(|r| (r.pid, r.pid != pid))
        .collect();
    let saved = changes.iter().map(|&(p, m)| (p, !m)).collect();
    Some((changes, Solo { pid, saved }))
}

/// Undo a Solo: the mute changes, (pid, muted), that put back every listed app the Solo
/// changed and that still differs. Apps gone since are skipped. Pure.
pub fn unsolo_plan(rows: &[MixerApp], solo: &Solo) -> Vec<(u32, bool)> {
    solo.saved
        .iter()
        .filter(|(p, was)| rows.iter().any(|r| r.pid == *p && r.muted != *was))
        .copied()
        .collect()
}

/// A command from the Apps tab, parsed by `proto::apps_cmd`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppsCmd {
    /// Make the output with this key the default.
    Output(String),
    /// Every microphone muted (true) or back as it was.
    Mic(bool),
    /// Open the pinned app with this key.
    Launch(String),
    /// Pin the catalog app with this key.
    Add(String),
    /// Unpin the app with this key.
    Remove(String),
    /// Move the pinned app with this key to this position.
    Move(String, u8),
    /// Send the Add sheet's catalog.
    Catalog,
    /// A mixer row's volume, percent.
    Volume(u32, u8),
    /// A mixer row's mute.
    Mute(u32, bool),
    /// Run a macro that needs T0 (the others run on the connection thread).
    Run(Macro),
    /// Put this macro on this tile.
    SetMacro(u8, Macro),
    /// Play this mixer app alone (every other listed app muted; Undo restores them).
    Solo(u32),
    /// Undo the Solo.
    Unsolo,
    /// Bring this open window to the front.
    Focus(isize),
}

impl AppsCmd {
    /// What the log says: the command, never which app, output or process.
    pub fn label(&self) -> &'static str {
        match self {
            AppsCmd::Output(_) => "output",
            AppsCmd::Mic(_) => "mic",
            AppsCmd::Launch(_) => "launch",
            AppsCmd::Add(_) => "add",
            AppsCmd::Remove(_) => "remove",
            AppsCmd::Move(..) => "move",
            AppsCmd::Catalog => "catalog",
            AppsCmd::Volume(..) => "volume",
            AppsCmd::Mute(..) => "mute",
            AppsCmd::Run(m) => m.id(),
            AppsCmd::SetMacro(..) => "set macro",
            AppsCmd::Solo(_) => "solo",
            AppsCmd::Unsolo => "unsolo",
            AppsCmd::Focus(_) => "focus window",
        }
    }

    /// Whether a scripted run carries it out: list edits (in memory, never saved), the
    /// catalog and Focus do; everything that would touch the owner's apps, sound, microphone
    /// or screen is logged instead. Pure.
    pub fn scripted_ok(&self) -> bool {
        match self {
            AppsCmd::Add(_)
            | AppsCmd::Remove(_)
            | AppsCmd::Move(..)
            | AppsCmd::Catalog
            | AppsCmd::SetMacro(..) => true,
            AppsCmd::Run(m) => *m == Macro::Focus,
            _ => false,
        }
    }
}

/// What the PC last published on the Apps tab: the keys a command may name, and the icons
/// a phone may ask for (`proto::Pic::Icon`). T0 builds a new one whenever the tab's state changes;
/// connection threads read it.
#[derive(Debug, Default)]
pub struct AppsIndex {
    pub pins: Vec<String>,
    pub catalog: Vec<String>,
    pub outputs: Vec<String>,
    pub pids: Vec<u32>,
    /// Open windows' handles.
    pub windows: Vec<isize>,
    /// The pinned list is at `MAX_LAUNCHER`.
    pub full: bool,
    /// PNG bytes by key (pinned apps and mixer rows), at most `MAX_ICONS`.
    pub icons: HashMap<String, Arc<[u8]>>,
}

/// Icons kept at most: every pinned app, mixer row and open window.
pub const MAX_ICONS: usize =
    crate::store::settings::MAX_LAUNCHER + MAX_MIXER + crate::modules::taskbar::MAX_APPS;

impl AppsIndex {
    /// 200 when the command names something the phone was shown, 404 when it does not (a
    /// stale page: the next state corrects it), 409 for a pin the list cannot take. Pure.
    pub fn check(&self, c: &AppsCmd) -> u16 {
        let has = |list: &[String], k: &str| list.iter().any(|x| x == k);
        match c {
            AppsCmd::Output(k) if !has(&self.outputs, k) => 404,
            AppsCmd::Launch(k) | AppsCmd::Remove(k) | AppsCmd::Move(k, _)
                if !has(&self.pins, k) =>
            {
                404
            }
            AppsCmd::Add(k) if !has(&self.catalog, k) => 404,
            AppsCmd::Add(k) if self.full || has(&self.pins, k) => 409,
            AppsCmd::Volume(pid, _) | AppsCmd::Mute(pid, _) | AppsCmd::Solo(pid)
                if !self.pids.contains(pid) =>
            {
                404
            }
            AppsCmd::Focus(h) if !self.windows.contains(h) => 404,
            _ => 200,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_stable_hex_and_ignore_case() {
        let k = key("C:\\Windows\\notepad.exe");
        assert!(key_ok(&k), "{k}");
        assert_eq!(k, key("c:\\windows\\NOTEPAD.EXE"));
        assert_ne!(k, key("C:\\Windows\\write.exe"));
        assert_eq!(key(""), "811c9dc5");
        for bad in [
            "",
            "1234567",
            "123456789",
            "ABCDEF12",
            "abcdefg1",
            "1234 678",
        ] {
            assert!(!key_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn macros_are_an_allowlist_with_six_tiles() {
        for m in Macro::ALL {
            assert_eq!(Macro::from_id(m.id()), Some(m));
            assert!(m.id().len() <= 12, "{m:?}");
        }
        for bad in ["", "CUT", "cmd", "run", "win-r", "shutdown", "cut "] {
            assert_eq!(Macro::from_id(bad), None, "{bad:?}");
        }
        assert_eq!(normalize_macros(&[]), default_macro_ids());
        let mixed: Vec<String> = ["snip", "bogus", "lock", "", "focus", "mic", "extra"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            normalize_macros(&mixed),
            ["snip", "paste", "lock", "desktop", "focus", "mic"]
        );
        // Power macros go through the two-tap guard, keys through the injection gate.
        assert_eq!(
            Macro::DisplayOff.run(),
            MacroRun::Power(PowerAction::DisplayOff)
        );
        assert_eq!(Macro::Cut.run(), MacroRun::Key(Combo::CtrlX));
    }

    #[test]
    fn the_index_checks_what_the_phone_names() {
        let k = |s: &str| s.to_owned();
        let mut idx = AppsIndex {
            pins: vec![k("aaaaaaaa")],
            catalog: vec![k("aaaaaaaa"), k("bbbbbbbb")],
            outputs: vec![k("cccccccc")],
            pids: vec![42],
            ..AppsIndex::default()
        };
        assert_eq!(idx.check(&AppsCmd::Launch(k("aaaaaaaa"))), 200);
        assert_eq!(idx.check(&AppsCmd::Launch(k("bbbbbbbb"))), 404);
        assert_eq!(idx.check(&AppsCmd::Move(k("dddddddd"), 0)), 404);
        assert_eq!(idx.check(&AppsCmd::Add(k("bbbbbbbb"))), 200);
        assert_eq!(
            idx.check(&AppsCmd::Add(k("aaaaaaaa"))),
            409,
            "already pinned"
        );
        assert_eq!(idx.check(&AppsCmd::Add(k("eeeeeeee"))), 404);
        assert_eq!(idx.check(&AppsCmd::Output(k("cccccccc"))), 200);
        assert_eq!(idx.check(&AppsCmd::Output(k("aaaaaaaa"))), 404);
        assert_eq!(idx.check(&AppsCmd::Volume(42, 50)), 200);
        assert_eq!(idx.check(&AppsCmd::Mute(7, true)), 404);
        assert_eq!(idx.check(&AppsCmd::Solo(42)), 200);
        assert_eq!(idx.check(&AppsCmd::Solo(7)), 404);
        assert_eq!(idx.check(&AppsCmd::Unsolo), 200);
        assert_eq!(idx.check(&AppsCmd::Focus(66)), 404);
        idx.full = true;
        assert_eq!(idx.check(&AppsCmd::Add(k("bbbbbbbb"))), 409, "full");
        assert_eq!(idx.check(&AppsCmd::Catalog), 200);
    }

    #[test]
    fn solo_mutes_the_others_and_undo_restores_them() {
        let row = |pid, muted| MixerApp {
            pid,
            name: String::new(),
            path: String::new(),
            volume: 50,
            muted,
            active: true,
        };
        let mut rows = vec![row(1, true), row(2, false), row(3, true), row(4, false)];
        assert_eq!(solo_plan(&rows, 9), None, "not listed");
        let (changes, solo) = solo_plan(&rows, 1).unwrap();
        // 1 unmuted (it was muted), 2 and 4 muted; 3 already muted: untouched.
        assert_eq!(changes, vec![(1, false), (2, true), (4, true)]);
        assert_eq!(solo.saved, vec![(1, true), (2, false), (4, false)]);
        for (p, m) in &changes {
            rows.iter_mut()
                .filter(|r| r.pid == *p)
                .for_each(|r| r.muted = *m);
        }
        // App 4 went away; app 2 was unmuted by hand meanwhile.
        rows.retain(|r| r.pid != 4);
        rows[1].muted = false;
        assert_eq!(unsolo_plan(&rows, &solo), vec![(1, true)]);
    }

    #[test]
    fn scripted_runs_touch_nothing_of_the_owners() {
        assert!(!AppsCmd::Launch("aaaaaaaa".into()).scripted_ok());
        assert!(!AppsCmd::Volume(1, 5).scripted_ok());
        assert!(!AppsCmd::Mic(true).scripted_ok());
        assert!(!AppsCmd::Output("aaaaaaaa".into()).scripted_ok());
        assert!(!AppsCmd::Run(Macro::Screenshot).scripted_ok());
        assert!(AppsCmd::Run(Macro::Focus).scripted_ok());
        assert!(AppsCmd::Move("aaaaaaaa".into(), 1).scripted_ok());
        assert!(!AppsCmd::Solo(1).scripted_ok());
        assert!(!AppsCmd::Unsolo.scripted_ok());
        assert!(!AppsCmd::Focus(1).scripted_ok());
    }
}
