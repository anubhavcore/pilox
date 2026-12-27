//! `%AppData%\Pilox\settings.json` (ARCHITECTURE §2). Parsed and written on T2. Missing keys
//! take their defaults and unknown keys are ignored. A value that cannot be read costs only
//! itself (`lenient`), and the file as it was stays beside the new one (`BAD_FILE`); a file
//! that cannot be opened is never written over. Never an error.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::lenient;
use crate::intent::reveal::IslandVisibility;
use crate::modules::webdrawer::{self, WebSettings};
use crate::modules::widgets::cells::{self, Widget};
use crate::modules::widgets::textclock::{TextClock, MAX_CLOCKS};
use crate::platform::monitor::MonitorPick;
use crate::render::shape::Mode;
use crate::render::theme::{self, THEMES};

pub const FILE: &str = "settings.json";
/// A copy of the last settings.json that could not be read in full.
pub const BAD_FILE: &str = "settings.bad.json";
/// `%AppData%\Pilox\fonts`: font files dropped here can be named by family in settings.json
/// and are used by the clock styles that ask for them.
pub const FONTS_DIR: &str = "fonts";
/// Font files taken from the fonts folder: capped.
pub const MAX_USER_FONTS: usize = 32;
/// The photo frame's path (user-editable): capped.
pub const MAX_PATH_CHARS: usize = 1024;
/// The obs-websocket password: capped.
pub const MAX_SECRET_CHARS: usize = 256;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Theme id (`render::theme::THEMES[..].id`).
    pub theme: String,
    /// "notch" or "floating".
    pub mode: String,
    /// "primary", "cursor", or a zero-based monitor index as a string.
    pub monitor: String,
    /// SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) on the surface window.
    pub exclude_from_capture: bool,
    /// Fetch synced lyrics from lrclib.net (sends artist, title, duration). Off by
    /// default; no socket is opened while it is off (ARCHITECTURE §9.1, §9.16).
    pub lyrics: bool,
    /// Live Lyrics (Step 8b): the playing synced line in the compact pill. Needs `lyrics`
    /// (the one egress switch): turning it on turns fetching on, turning fetching off turns
    /// it off, and a file with it on but fetching off loads with it off.
    pub live_lyrics: bool,
    /// Lyric offset (Step 8b-sync), ms, in `LYRIC_OFFSET_STEP` steps within
    /// ±`LYRIC_OFFSET_MAX`. The sign of LRC `[offset:]`: positive shows lines sooner.
    pub lyric_offset_ms: i32,
    /// Desktop text clocks (ARCHITECTURE §9.11), at most `MAX_CLOCKS`.
    pub clocks: Vec<TextClock>,
    /// Clocks stay above other windows instead of sitting on the desktop.
    pub clocks_on_top: bool,
    /// Keep what is copied (the Clipboard tab). None: the user has not chosen (`clip_on`).
    pub clip_history: Option<bool>,
    /// The Clipboard view shows rows instead of a row of cards.
    pub clip_list: bool,
    /// Desktop widgets other than the clocks (ARCHITECTURE §9.11), one per kind.
    pub widgets: Vec<Widget>,
    /// Over a fullscreen application: "strip", "hide" or "off" (ARCHITECTURE §9.6).
    pub game_mode: String,
    /// Open-Meteo weather (network egress point 11): off by default; no socket while off.
    pub weather: WeatherSettings,
    /// Photo frame picture; empty shows the newest picture in the Pictures folder.
    pub photo: String,
    /// The Photo card's date badge (the photo's date over its centre). On by default, like
    /// the Stitch card; the card's right-click menu turns it off.
    pub photo_badge: bool,
    /// The Photo card shows the next picture of its folder every this many minutes: one of
    /// `cells::PHOTO_EVERY` (0, the default: only a click or the menu changes it).
    pub photo_every_min: u32,
    /// The app that last played media (its AppUserModelID or executable name, as Windows
    /// reports it): what the Now Playing card's OPEN PLAYER starts. Empty: Media Player.
    pub media_app: String,
    /// Pinned sites of the web drawer (network egress point 13: nothing loads until the user
    /// opens one), at most `webdrawer::MAX_SITES`.
    pub web: WebSettings,
    /// obs-websocket (egress point 9, loopback only), the chat drawer and the export watch.
    pub creator: CreatorSettings,
    /// The calendar feed (egress point 14): off without an address.
    pub calendar: CalendarSettings,
    /// PC Deck (egress point 4): the address it binds when the owner turns it on.
    pub deck: DeckSettings,
    /// The owner's launcher list (Pilox Remote's pinned apps and the notch's), at most
    /// `MAX_LAUNCHER` entries.
    pub launcher: Vec<LaunchItem>,
    /// AI agents: an optional log file whose new lines use the hook line protocol.
    pub agents: AgentSettings,
    /// Pilox's own taskbar (ARCHITECTURE §9.15), off by default. The key keeps its old name.
    pub taskbar_notch: bool,
    /// The dock slides away while the pointer is elsewhere. Off by default: always shown.
    pub dock_autohide: bool,
    /// Apps pinned to the dock alone, and Windows' own pins the owner took off it (by key), at
    /// most `taskbar::MAX_OWN` each.
    pub dock_pins: Vec<crate::modules::taskbar::Pin>,
    pub dock_unpinned: Vec<String>,
    /// The wallpaper chosen in Pilox, a picture or a video ("": the owner's own).
    pub wallpaper: String,
    /// Settings › Appearance: a solid body everywhere, as when Windows transparency is off.
    pub reduce_transparency: bool,
    /// Settings › Island: the glass themes bend the desktop behind the island (a GPU lens, and
    /// the island is left out of captures) instead of only blurring it.
    pub real_glass: bool,
    /// Settings › Appearance: no springs, fades or petals, as when Windows animations are off.
    pub reduce_motion: bool,
    /// Settings › Island: the companion Mochi in the compact pill. On by default.
    pub mochi: bool,
    /// Settings › Island: auto-hide (default), over apps only, or always shown (Step 7e). A
    /// settings.json written before 7e takes the default.
    pub island_visibility: IslandVisibility,
    /// Settings › Streaming: screen recordings carry system audio (WASAPI loopback). On by
    /// default; a settings.json written before Step 3c keeps it on.
    pub record_audio: bool,
    /// Settings › Calls: the key combinations that work in every application. On by default.
    pub global_hotkeys: bool,
    /// Focus Mode (Step 9d). A settings.json written before 9d takes the defaults.
    pub focus: FocusSettings,
    /// Today's screen time so far, for Pilox Remote's System tab (Remote Phase 5B): written at
    /// a lock and at exit (never by a scripted run), added back when Pilox restarts that day.
    pub screen_time: ScreenTimeSaved,
    /// settings.json did not exist at start-up: the first-run tips show once. Not stored.
    #[serde(skip)]
    pub first_run: bool,
    /// What the user has to know about how the file loaded. Not stored.
    #[serde(skip)]
    pub trouble: Option<Trouble>,
}

/// A settings.json that did not load as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Parts of it were unreadable and went back to their defaults.
    Damaged,
    /// It is there and could not be opened: nothing is saved over it in this run.
    Locked,
}

impl Trouble {
    pub fn text(self) -> &'static str {
        match self {
            Trouble::Damaged => "Some settings were lost and reset",
            Trouble::Locked => "Settings can\u{2019}t be read or saved now",
        }
    }
}

/// `screen_time` in settings.json: the local date (yyyymmdd) and that day's seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenTimeSaved {
    pub day: u32,
    pub secs: u64,
}

/// `focus` in settings.json.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FocusSettings {
    /// A quiet system sound when a session completes. Off by default.
    pub sound: bool,
}

/// Launcher entries: capped.
pub const MAX_LAUNCHER: usize = 12;

/// `deck` in settings.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeckSettings {
    /// The IPv4 address to bind: loopback by default; a LAN address of this PC makes the
    /// Deck reachable from the phone (the first time, Windows asks to allow it through the
    /// firewall). Never 0.0.0.0.
    pub address: String,
    /// Largest upload accepted, MB.
    pub upload_cap_mb: u32,
    /// The adapter the remote binds (Step 9a): "auto" (the best ranked) or a saved adapter's
    /// GUID; a saved adapter that is gone falls back to auto.
    pub adapter: String,
    /// Turn the remote off after 10 minutes without a phone. Off by default: once on, it
    /// stays reachable until the owner turns it off.
    pub auto_off: bool,
    /// Let a paired phone view this screen live (Step 9c). On by default: a phone still needs
    /// the token, and the island shows MIRROR while one watches.
    pub allow_mirror: bool,
    /// The port the owner's start listens on (Pilox Remote Phase 1): fixed, so the phone's
    /// home-screen app keeps the same address across restarts. When it is taken, that start
    /// uses a port the OS picks (the QR code shows it) and this value is kept for the next
    /// start. 0: the OS picks every time.
    pub port: u16,
    /// Pilox Remote's Macro Deck (Remote Phase 4A): the six tiles, each an id from the
    /// allowlist in `deck::apps`. Normalised on load: always six known ids.
    pub macros: Vec<String>,
}

impl Default for DeckSettings {
    fn default() -> Self {
        Self {
            address: "127.0.0.1".to_owned(),
            upload_cap_mb: crate::modules::deck::DEFAULT_UPLOAD_CAP_MB,
            adapter: "auto".to_owned(),
            auto_off: false,
            allow_mirror: true,
            port: crate::modules::deck::PREFERRED_PORT,
            macros: crate::modules::deck::apps::default_macro_ids(),
        }
    }
}

/// One launcher entry: a name and what ShellExecute opens (an exe, a file or a URI).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchItem {
    pub name: String,
    pub target: String,
}

/// `agents` in settings.json.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSettings {
    /// A log file to tail; empty: none.
    pub log_file: String,
}

/// "52.37, 4.90", "52.37 4.90" or with a name first, "New Delhi, 28.61, 77.21" -> (name,
/// latitude, longitude) in range; the name is empty when none was typed. Decimal commas are
/// read when both numbers have one and something else stands between them: "52,37 4,90". None
/// otherwise, and for a "name" of digits and separators alone (a typo, not a place). Pure.
pub fn parse_place(text: &str) -> Option<(String, f32, f32)> {
    let sep = |c: char| c == ',' || c == ';' || c.is_whitespace();
    let wide = |c: char| c == ';' || c.is_whitespace();
    // The last piece of `s` and what stands before it.
    fn last(s: &str, sep: impl Fn(char) -> bool + Copy) -> (&str, &str) {
        let s = s.trim_end_matches(|c| c == ',' || sep(c));
        s.char_indices()
            .rfind(|&(_, c)| sep(c))
            .map_or(("", s), |(i, c)| (&s[..i], &s[i + c.len_utf8()..]))
    }
    let comma = |s: &str| -> Option<f32> {
        let (whole, part) = s.split_once(',')?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        (digits(whole.trim_start_matches(['-', '+'])) && digits(part))
            .then(|| format!("{whole}.{part}").parse().ok())?
    };
    let commas = || {
        let (rest, lon) = last(text, wide);
        let (name, lat) = last(rest, wide);
        Some((name, comma(lat)?, comma(lon)?))
    };
    let points = || {
        let (rest, lon) = last(text, sep);
        let (name, lat) = last(rest, sep);
        Some((name, lat.parse().ok()?, lon.parse().ok()?))
    };
    let (name, lat, lon): (&str, f32, f32) = commas().or_else(points)?;
    let name = name.trim_matches(sep);
    let digits = |c: char| c.is_ascii_digit() || sep(c) || matches!(c, '.' | '-' | '+');
    if !lat.is_finite() || !lon.is_finite() || (!name.is_empty() && name.chars().all(digits)) {
        return None;
    }
    (lat.abs() <= 90.0 && lon.abs() <= 180.0).then(|| (name.to_owned(), lat, lon))
}

/// The settings export: everything except the OBS password and the calendar address. Pure.
pub fn export_json(s: &Settings) -> Vec<u8> {
    let mut e = s.clone();
    e.creator.obs_password.clear();
    e.calendar.link.clear();
    e.to_json()
}

/// An imported settings file over the current settings: the import wins, except that an
/// empty OBS password keeps the current one (exports leave it out). Pure.
pub fn import_json(bytes: &[u8], current: &Settings) -> Option<Settings> {
    // Only a JSON object is a settings file; anything else is refused rather than reset.
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if !v.is_object() {
        return None;
    }
    let mut s = Settings::parse(bytes);
    if s.creator.obs_password.is_empty() {
        s.creator.obs_password = current.creator.obs_password.clone();
    }
    if s.calendar.link.is_empty() {
        s.calendar.link = current.calendar.link.clone();
    }
    s.first_run = false;
    Some(s)
}

/// `calendar` in settings.json: the private address of the owner's iCal feed. It opens the
/// calendar to whoever has it, so it is never logged, printed or exported.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarSettings {
    pub link: String,
}

impl std::fmt::Debug for CalendarSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CalendarSettings")
            .field("set", &!self.link.is_empty())
            .finish()
    }
}

/// `creator` in settings.json. The password lives here only: it is never logged and the Debug
/// print leaves it out.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreatorSettings {
    /// Off by default: no probe, no thread, no socket while off.
    pub enabled: bool,
    pub obs_port: u16,
    pub obs_password: String,
    /// The Twitch / YouTube pop-out chat URL for the chat drawer.
    pub chat_url: String,
    /// The output file Media Encoder writes, whose growth the export tile follows.
    pub export_file: String,
    /// Media Encoder's AMEEncodingLog.txt; empty finds the newest under Documents.
    pub ame_log: String,
}

impl Default for CreatorSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            obs_port: crate::modules::creator::DEFAULT_PORT,
            obs_password: String::new(),
            chat_url: String::new(),
            export_file: String::new(),
            ame_log: String::new(),
        }
    }
}

impl std::fmt::Debug for CreatorSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatorSettings")
            .field("enabled", &self.enabled)
            .field("obs_port", &self.obs_port)
            .finish_non_exhaustive()
    }
}

fn cap_chars(s: &mut String, n: usize) {
    if let Some((i, _)) = s.char_indices().nth(n) {
        s.truncate(i);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WeatherSettings {
    pub enabled: bool,
    /// Only these two numbers leave the PC (rounded to 0.01 degree in the request).
    pub lat: Option<f32>,
    pub lon: Option<f32>,
    /// The card shows degrees F (the answer is in C and converted on the PC).
    pub fahrenheit: bool,
}

impl WeatherSettings {
    /// The place to ask for, when weather is on and a valid place is set.
    pub fn place(&self) -> Option<(f32, f32)> {
        match (self.enabled, self.lat, self.lon) {
            (true, Some(a), Some(o))
                if a.is_finite() && o.is_finite() && a.abs() <= 90.0 && o.abs() <= 180.0 =>
            {
                Some((a, o))
            }
            _ => None,
        }
    }
}

/// Lyric offset stepper (Settings > Panels): one click moves it this far, ms.
pub const LYRIC_OFFSET_STEP: i32 = 250;
pub const LYRIC_OFFSET_MAX: i32 = 5000;

/// A hand-edited offset brought onto the stepper's grid and into range. Pure.
pub fn snap_lyric_offset(ms: i32) -> i32 {
    let ms = ms.clamp(-LYRIC_OFFSET_MAX, LYRIC_OFFSET_MAX);
    // Nearest step, halves away from zero.
    let half = LYRIC_OFFSET_STEP / 2;
    let q = if ms >= 0 { ms + half } else { ms - half } / LYRIC_OFFSET_STEP;
    q * LYRIC_OFFSET_STEP
}

/// The stepper's − (`up` false) or + click. Pure.
pub fn step_lyric_offset(ms: i32, up: bool) -> i32 {
    let d = if up {
        LYRIC_OFFSET_STEP
    } else {
        -LYRIC_OFFSET_STEP
    };
    snap_lyric_offset(snap_lyric_offset(ms).saturating_add(d))
}

/// The stepper's value text: "0.0 s", "+0.25 s", "−1.50 s". Pure.
pub fn lyric_offset_label(ms: i32) -> String {
    if ms == 0 {
        return "0.0 s".to_owned();
    }
    let sign = if ms > 0 { "+" } else { "\u{2212}" };
    let a = ms.unsigned_abs();
    format!("{sign}{}.{:02} s", a / 1000, a % 1000 / 10)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: THEMES[theme::DEFAULT_THEME].id.to_owned(),
            mode: "notch".to_owned(),
            monitor: "primary".to_owned(),
            exclude_from_capture: false,
            lyrics: false,
            live_lyrics: false,
            lyric_offset_ms: 0,
            clocks: vec![TextClock::default()],
            clocks_on_top: false,
            clip_history: None,
            clip_list: false,
            widgets: Vec::new(),
            game_mode: "strip".to_owned(),
            weather: WeatherSettings::default(),
            photo: String::new(),
            photo_badge: true,
            photo_every_min: 0,
            media_app: String::new(),
            web: WebSettings::default(),
            creator: CreatorSettings::default(),
            calendar: CalendarSettings::default(),
            deck: DeckSettings::default(),
            launcher: Vec::new(),
            agents: AgentSettings::default(),
            taskbar_notch: false,
            dock_autohide: false,
            dock_pins: Vec::new(),
            dock_unpinned: Vec::new(),
            wallpaper: String::new(),
            reduce_transparency: false,
            real_glass: true,
            reduce_motion: false,
            mochi: true,
            island_visibility: IslandVisibility::AutoHide,
            record_audio: true,
            global_hotkeys: true,
            focus: FocusSettings::default(),
            screen_time: ScreenTimeSaved::default(),
            first_run: false,
            trouble: None,
        }
    }
}

impl Settings {
    /// Whether what is copied is kept. The Store asks for a clear yes before an app stores text
    /// that may be private, so its version begins with it off.
    pub fn clip_on(&self) -> bool {
        self.clip_history
            .unwrap_or(!crate::platform::package::packaged())
    }

    /// Lenient parse: what cannot be read takes its default; unknown keys are ignored.
    pub fn parse(bytes: &[u8]) -> Self {
        Self::read(bytes).0
    }

    /// `parse`, and whether every value could be read.
    fn read(bytes: &[u8]) -> (Self, bool) {
        // Notepad may have saved it with a byte-order mark.
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        match serde_json::from_slice::<Settings>(bytes) {
            Ok(s) => (s.sanitised(), true),
            Err(_) => (lenient::read::<Settings>(bytes).sanitised(), false),
        }
    }

    fn sanitised(self) -> Self {
        let mut s = self;
        // settings.json is user-editable: every clock value is brought into range.
        s.clocks.truncate(MAX_CLOCKS);
        s.clocks.iter_mut().for_each(TextClock::sanitise);
        cells::sanitise_all(&mut s.widgets);
        s.live_lyrics &= s.lyrics;
        s.lyric_offset_ms = snap_lyric_offset(s.lyric_offset_ms);
        cap_chars(&mut s.photo, MAX_PATH_CHARS);
        s.photo_every_min = cells::PHOTO_EVERY[cells::photo_every_index(s.photo_every_min)];
        cap_chars(&mut s.media_app, MAX_PATH_CHARS);
        cap_chars(&mut s.wallpaper, MAX_PATH_CHARS);
        if crate::modules::wallpaper::kind_of(&s.wallpaper).is_none() {
            s.wallpaper.clear();
        }
        webdrawer::sanitise(&mut s.web.sites);
        s.calendar.link =
            crate::modules::calendar::feed_address(&s.calendar.link).unwrap_or_default();
        let c = &mut s.creator;
        if c.obs_port == 0 {
            c.obs_port = crate::modules::creator::DEFAULT_PORT;
        }
        cap_chars(&mut c.obs_password, MAX_SECRET_CHARS);
        cap_chars(&mut c.chat_url, webdrawer::MAX_URL);
        cap_chars(&mut c.export_file, MAX_PATH_CHARS);
        cap_chars(&mut c.ame_log, MAX_PATH_CHARS);
        if webdrawer::site_from_input(&c.chat_url).is_none() {
            c.chat_url.clear();
        }
        if crate::modules::deck::parse_bind_address(&s.deck.address).is_none() {
            s.deck.address = DeckSettings::default().address;
        }
        s.deck.upload_cap_mb = s.deck.upload_cap_mb.clamp(1, 16 * 1024);
        cap_chars(&mut s.deck.adapter, 64);
        if s.deck.adapter.trim().is_empty() {
            s.deck.adapter = DeckSettings::default().adapter;
        }
        s.dock_pins.truncate(crate::modules::taskbar::MAX_OWN);
        for p in &mut s.dock_pins {
            for text in [
                &mut p.name,
                &mut p.target,
                &mut p.key,
                &mut p.icon,
                &mut p.path,
            ] {
                cap_chars(text, MAX_PATH_CHARS);
            }
        }
        s.dock_pins
            .retain(|p| !p.key.is_empty() && !p.target.is_empty());
        s.dock_unpinned.truncate(crate::modules::taskbar::MAX_OWN);
        for k in &mut s.dock_unpinned {
            cap_chars(k, MAX_PATH_CHARS);
        }
        s.launcher.truncate(MAX_LAUNCHER);
        for l in &mut s.launcher {
            cap_chars(&mut l.name, 32);
            cap_chars(&mut l.target, MAX_PATH_CHARS);
        }
        s.launcher
            .retain(|l| !l.name.trim().is_empty() && !l.target.trim().is_empty());
        s.deck.macros = crate::modules::deck::apps::normalize_macros(&s.deck.macros);
        cap_chars(&mut s.agents.log_file, MAX_PATH_CHARS);
        s
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).unwrap_or_default()
    }

    /// Adds a launcher app (Settings › Remote › Launcher apps): refused when the list is full
    /// (`MAX_LAUNCHER`), when its target is already listed (case-insensitive, Windows paths),
    /// or when the name or target is empty. Names and targets get the same caps as a loaded
    /// file. Pure.
    pub fn launcher_add(&mut self, name: &str, target: &str) -> bool {
        let (mut name, mut target) = (name.trim().to_owned(), target.trim().to_owned());
        cap_chars(&mut name, 32);
        cap_chars(&mut target, MAX_PATH_CHARS);
        let dup = self
            .launcher
            .iter()
            .any(|l| l.target.eq_ignore_ascii_case(&target));
        if name.is_empty() || target.is_empty() || dup || self.launcher.len() >= MAX_LAUNCHER {
            return false;
        }
        self.launcher.push(LaunchItem { name, target });
        true
    }

    /// Moves launcher entry `i` to position `to` (clamped to the list); false when there is no
    /// entry `i` or it is already there. Pure.
    pub fn launcher_move(&mut self, i: usize, to: usize) -> bool {
        let to = to.min(self.launcher.len().saturating_sub(1));
        if i >= self.launcher.len() || i == to {
            return false;
        }
        let item = self.launcher.remove(i);
        self.launcher.insert(to, item);
        true
    }

    /// Removes launcher entry `i`; false when there is none. Pure.
    pub fn launcher_remove(&mut self, i: usize) -> bool {
        if i < self.launcher.len() {
            self.launcher.remove(i);
            true
        } else {
            false
        }
    }

    pub fn theme_index(&self) -> usize {
        theme::index_of(&self.theme).unwrap_or(theme::DEFAULT_THEME)
    }

    pub fn set_theme_index(&mut self, i: usize) {
        if let Some(t) = THEMES.get(i) {
            self.theme = t.id.to_owned();
        }
    }

    pub fn mode(&self) -> Mode {
        if self.mode.eq_ignore_ascii_case("floating") {
            Mode::Floating
        } else {
            Mode::Notch
        }
    }

    pub fn set_mode(&mut self, m: Mode) {
        self.mode = match m {
            Mode::Notch => "notch",
            Mode::Floating => "floating",
        }
        .to_owned();
    }

    pub fn monitor_pick(&self) -> MonitorPick {
        let m = self.monitor.trim();
        if m.eq_ignore_ascii_case("cursor") {
            MonitorPick::Cursor
        } else if let Ok(i) = m.parse::<u32>() {
            MonitorPick::Index(i)
        } else {
            MonitorPick::Primary
        }
    }
}

/// `%AppData%\Pilox`.
pub fn data_dir() -> Option<PathBuf> {
    crate::platform::package::data_root()
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .map(|d| d.join(crate::platform::instance::app_dir_name()))
}

/// Writes `bytes` to `dir\settings.json` through a temporary file and a rename, so a crash
/// mid-write never leaves a truncated file. Blocking: T2 only.
pub fn write_atomic(dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_named_atomic(dir, FILE, bytes)
}

/// `write_atomic` for any file name in `dir` (the settings export). Blocking: T2 only.
pub fn write_named_atomic(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    // std::fs::rename replaces an existing destination on Windows (MoveFileExW with
    // MOVEFILE_REPLACE_EXISTING).
    std::fs::rename(&tmp, dir.join(name))
}

/// Font files (.ttf, .otf, .ttc) in `dir\fonts`, sorted, at most `MAX_USER_FONTS`. A missing
/// folder is an empty list. Blocking: T2 only.
pub fn user_fonts(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir.join(FONTS_DIR)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|x| x.to_str()).is_some_and(|x| {
                ["ttf", "otf", "ttc"]
                    .iter()
                    .any(|k| x.eq_ignore_ascii_case(k))
            })
        })
        .collect();
    files.sort();
    files.truncate(MAX_USER_FONTS);
    files
}

/// Reads and parses `dir\settings.json`. A missing file means defaults and marks the first run.
/// A damaged one gives what could be read, once a copy of it is safe beside it; one that cannot
/// be opened (or copied) gives `Trouble::Locked`: the caller must not save over it. Blocking:
/// T2 only.
pub fn load(dir: &Path) -> Settings {
    let (settings, whole, bytes) = match read_file(&dir.join(FILE)) {
        Ok(b) => {
            let (s, whole) = Settings::read(&b);
            (s, whole, b)
        }
        Err(e) => {
            let missing = e.kind() == std::io::ErrorKind::NotFound;
            return Settings {
                first_run: missing,
                trouble: (!missing).then_some(Trouble::Locked),
                ..Settings::default()
            };
        }
    };
    if whole {
        return settings;
    }
    let kept = std::fs::read(dir.join(BAD_FILE)).is_ok_and(|b| b == bytes)
        || write_named_atomic(dir, BAD_FILE, &bytes).is_ok();
    Settings {
        trouble: Some(if kept {
            Trouble::Damaged
        } else {
            Trouble::Locked
        }),
        ..settings
    }
}

/// The file's bytes. A backup or sync program may hold it for a moment: a few short tries.
fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    const TRIES: u32 = 4;
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(100);
    let mut tried = 1;
    loop {
        match std::fs::read(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && tried < TRIES => {
                tried += 1;
                std::thread::sleep(PAUSE);
            }
            r => return r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_history_follows_the_owners_choice() {
        let mut s = Settings::default();
        assert!(s.clip_on(), "the download keeps it, as before");
        for on in [false, true] {
            s.clip_history = Some(on);
            assert_eq!(s.clip_on(), on);
            let back: Settings = serde_json::from_slice(&s.to_json()).unwrap();
            assert_eq!(back.clip_history, Some(on));
        }
    }

    #[test]
    fn launcher_add_remove_dedupe_cap_and_persist() {
        let mut s = Settings::default();
        assert!(s.launcher_add("Notepad", "C:\\Windows\\notepad.exe"));
        assert!(
            !s.launcher_add("Notepad 2", "c:\\windows\\NOTEPAD.EXE"),
            "same target"
        );
        assert!(!s.launcher_add("", "C:\\x.exe"), "no name");
        assert!(!s.launcher_add("X", "  "), "no target");
        for i in 1..MAX_LAUNCHER {
            assert!(s.launcher_add(&format!("App {i}"), &format!("C:\\a{i}.exe")));
        }
        assert_eq!(s.launcher.len(), MAX_LAUNCHER);
        assert!(!s.launcher_add("One more", "C:\\more.exe"), "capped");
        assert!(s.launcher_remove(0));
        assert!(!s.launcher_remove(MAX_LAUNCHER), "out of range");
        assert_eq!(s.launcher[0].name, "App 1");
        assert!(s.launcher_move(0, 2));
        assert_eq!(s.launcher[2].name, "App 1");
        assert!(s.launcher_move(2, 99), "clamped to the end");
        assert_eq!(s.launcher.last().map(|l| l.name.as_str()), Some("App 1"));
        assert!(!s.launcher_move(0, 0), "already there");
        assert!(!s.launcher_move(MAX_LAUNCHER, 0), "no such entry");
        let back = Settings::parse(&s.to_json());
        assert_eq!(back.launcher, s.launcher, "round trip");
        assert!(s.launcher_add(&"n".repeat(80), "C:\\long.exe"));
        assert_eq!(s.launcher.last().map(|l| l.name.chars().count()), Some(32));
    }

    #[test]
    fn defaults_and_round_trip() {
        let d = Settings::default();
        assert_eq!(d.theme_index(), theme::DEFAULT_THEME);
        assert_eq!(d.mode(), Mode::Notch);
        assert_eq!(d.monitor_pick(), MonitorPick::Primary);
        assert!(!d.exclude_from_capture);
        assert!(d.mochi);
        assert!(d.record_audio);
        let mut s = d.clone();
        s.mochi = false;
        s.record_audio = false;
        s.island_visibility = IslandVisibility::OverApps;
        s.set_theme_index(6);
        s.set_mode(Mode::Floating);
        s.exclude_from_capture = true;
        s.monitor = "1".into();
        let back = Settings::parse(&s.to_json());
        assert_eq!(back, s);
        assert_eq!(back.theme_index(), 6);
        assert_eq!(back.mode(), Mode::Floating);
        assert_eq!(back.monitor_pick(), MonitorPick::Index(1));
    }

    #[test]
    fn partial_unknown_and_garbage_input() {
        let s = Settings::parse(br#"{"mode":"floating","future_key":42}"#);
        assert_eq!(s.mode(), Mode::Floating);
        assert_eq!(s.theme_index(), theme::DEFAULT_THEME);
        // A settings.json written before Mochi existed keeps the companion on.
        assert!(s.mochi);
        assert!(!Settings::parse(br#"{"mochi":false}"#).mochi);
        assert!(s.record_audio);
        assert!(!Settings::parse(br#"{"record_audio":false}"#).record_audio);
        // Step 7e: an older file auto-hides; a known value loads; unknown text is the default.
        assert_eq!(s.island_visibility, IslandVisibility::AutoHide);
        let v = |j: &[u8]| Settings::parse(j).island_visibility;
        assert_eq!(
            v(br#"{"island_visibility":"always"}"#),
            IslandVisibility::Always
        );
        assert_eq!(
            v(br#"{"island_visibility":"overapps"}"#),
            IslandVisibility::OverApps
        );
        assert_eq!(
            v(br#"{"island_visibility":"sideways"}"#),
            IslandVisibility::AutoHide
        );
        // A theme removed in 9.2a resolves to the one that replaced it.
        let s = Settings::parse(br#"{"theme":"matte-black"}"#);
        assert_eq!(s.theme_index(), theme::index_of("black").unwrap());
        let s = Settings::parse(br#"{"theme":"no-such-theme","monitor":"cursor"}"#);
        assert_eq!(s.theme_index(), theme::DEFAULT_THEME);
        assert_eq!(s.monitor_pick(), MonitorPick::Cursor);
        assert_eq!(Settings::parse(b"\x00\xff not json"), Settings::default());
        assert_eq!(Settings::parse(b""), Settings::default());
        assert_eq!(
            Settings::parse(br#"{"mode":"sideways"}"#).mode(),
            Mode::Notch
        );
        // A wrong type costs that key alone.
        let s = Settings::parse(br#"{"exclude_from_capture":"yes","mode":"floating"}"#);
        assert!(!s.exclude_from_capture);
        assert_eq!(s.mode(), Mode::Floating);
        // Notepad's byte-order mark.
        let s = Settings::parse(b"\xEF\xBB\xBF{\"mode\":\"floating\"}");
        assert_eq!(s.mode(), Mode::Floating);
    }

    /// A folder of this test's own under target\.
    fn folder(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_damaged_file_keeps_its_good_values_and_a_copy() {
        let dir = folder("test-settings-damaged");
        let bad = br#"{"mode":"floating","launcher":[{"name":"A","target":"a.exe"}],
            "clocks":[{"scale":1.2,"plate":"amber"}],"deck":{"port":99999,"auto_off":true}}"#;
        std::fs::write(dir.join(FILE), bad).unwrap();
        let s = load(&dir);
        assert_eq!(s.trouble, Some(Trouble::Damaged));
        assert_eq!((s.mode(), s.launcher.len()), (Mode::Floating, 1));
        // A plate only a newer Pilox knows: the clock stays, on its default plate.
        assert_eq!(s.clocks[0].scale, 1.2);
        assert_eq!(s.clocks[0].plate, TextClock::default().plate);
        assert!(s.deck.auto_off);
        assert_eq!(s.deck.port, crate::modules::deck::PREFERRED_PORT);
        assert_eq!(std::fs::read(dir.join(BAD_FILE)).unwrap(), bad);
        // Saved again it loads without trouble, and the copy stays.
        write_atomic(&dir, &s.to_json()).unwrap();
        assert_eq!(load(&dir).trouble, None);
        assert!(dir.join(BAD_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_opened_or_copied_is_not_to_be_saved_over() {
        // A folder in the file's place cannot be read as a file.
        let dir = folder("test-settings-locked");
        std::fs::create_dir(dir.join(FILE)).unwrap();
        let s = load(&dir);
        assert_eq!((s.trouble, s.first_run), (Some(Trouble::Locked), false));
        // Readable but damaged, and no copy can be made: the same.
        std::fs::remove_dir(dir.join(FILE)).unwrap();
        std::fs::write(dir.join(FILE), b"{\"mode\":").unwrap();
        std::fs::create_dir(dir.join(BAD_FILE)).unwrap();
        assert_eq!(load(&dir).trouble, Some(Trouble::Locked));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn creator_and_web_settings_are_sanitised_and_the_password_never_printed() {
        let s = Settings::parse(
            br#"{"creator":{"enabled":true,"obs_port":0,"obs_password":"hunter2","chat_url":"javascript:x"},
                 "web":{"sites":[{"name":"","url":"https://www.twitch.tv/"},{"name":"bad","url":"file:///c:/"}]}}"#,
        );
        assert!(s.creator.enabled);
        assert_eq!(s.creator.obs_port, crate::modules::creator::DEFAULT_PORT);
        assert_eq!(s.creator.obs_password, "hunter2");
        assert!(s.creator.chat_url.is_empty(), "not a web address");
        assert_eq!(s.web.sites.len(), 1);
        assert_eq!(s.web.sites[0].name, "Twitch");
        let printed = format!("{s:?}");
        assert!(!printed.contains("hunter2"), "{printed}");
        assert!(!Settings::default().creator.enabled, "off by default");
        assert_eq!(Settings::parse(&s.to_json()), s);
    }

    #[test]
    fn places_parse_in_range() {
        let at = |n: &str, a: f32, o: f32| Some((n.to_owned(), a, o));
        assert_eq!(parse_place("52.37, 4.90"), at("", 52.37, 4.90));
        assert_eq!(parse_place(" -33.9 151.2 "), at("", -33.9, 151.2));
        assert_eq!(parse_place("0;0"), at("", 0.0, 0.0));
        assert_eq!(
            parse_place("New Delhi, 28.61, 77.21"),
            at("New Delhi", 28.61, 77.21)
        );
        assert_eq!(
            parse_place("  São Paulo -23.55 -46.63, "),
            at("São Paulo", -23.55, -46.63)
        );
        assert_eq!(parse_place("Zone 9; 1; 2"), at("Zone 9", 1.0, 2.0));
        // Decimal commas, as most of Europe and South America writes them.
        assert_eq!(parse_place("52,52 13,40"), at("", 52.52, 13.40));
        assert_eq!(parse_place("52,52, 13,40"), at("", 52.52, 13.40));
        assert_eq!(parse_place("-33,87; 151,21"), at("", -33.87, 151.21));
        assert_eq!(
            parse_place("Berlin, 52,52 , 13,40"),
            at("Berlin", 52.52, 13.40)
        );
        // Whole numbers with a comma between them are not one decimal.
        assert_eq!(parse_place("Delhi 28,77"), at("Delhi", 28.0, 77.0));
        for bad in [
            "",
            "52.37",
            "91, 0",
            "0, 181",
            "a, b",
            "1, 2, 3",
            "NaN, 1",
            "inf 1",
            "Pune",
            "Pune, 18.5",
            // Which comma is which cannot be told.
            "52,52,13,40",
            "52,52 13.40",
            "52,5 13",
            "152,52 13,40",
        ] {
            assert_eq!(parse_place(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn export_leaves_the_password_out_and_import_keeps_it() {
        let mut s = Settings::default();
        s.creator.obs_password = "hunter2".into();
        s.set_theme_index(5);
        s.launcher.push(LaunchItem {
            name: "Notes".into(),
            target: "notepad.exe".into(),
        });
        let out = export_json(&s);
        assert!(!String::from_utf8_lossy(&out).contains("hunter2"));
        let back = import_json(&out, &s).unwrap();
        assert_eq!(back, s, "the current password stays");
        assert_eq!(import_json(b"not json", &s), None);
        assert_eq!(import_json(b"[1,2]", &s), None);
        let partial = import_json(br#"{"mode":"floating"}"#, &s).unwrap();
        assert_eq!(partial.mode(), Mode::Floating);
        assert_eq!(partial.creator.obs_password, "hunter2");
    }

    #[test]
    fn phase8_keys_are_sanitised() {
        let s = Settings::parse(
            br#"{"deck":{"address":"0.0.0.0","upload_cap_mb":0},
                 "launcher":[{"name":"","target":"x"},{"name":"Calc","target":"calc.exe"}],
                 "taskbar_notch":true}"#,
        );
        assert_eq!(s.deck.address, "127.0.0.1", "never every interface");
        assert_eq!(s.deck.upload_cap_mb, 1);
        assert_eq!(s.deck.adapter, "auto", "an old file takes the defaults");
        assert!(!s.deck.auto_off);
        assert!(s.deck.allow_mirror, "an old file allows mirroring");
        assert_eq!(
            s.deck.port,
            crate::modules::deck::PREFERRED_PORT,
            "an old file takes the fixed port"
        );
        assert_eq!(Settings::parse(br#"{"deck":{"port":0}}"#).deck.port, 0);
        let sm = Settings::parse(br#"{"deck":{"allow_mirror":false}}"#);
        assert!(!sm.deck.allow_mirror);
        let s9 = Settings::parse(br#"{"deck":{"adapter":"","auto_off":true}}"#);
        assert_eq!((s9.deck.adapter.as_str(), s9.deck.auto_off), ("auto", true));
        assert_eq!(s.launcher.len(), 1);
        assert!(s.taskbar_notch);
        let d = Settings::default();
        assert!(!d.taskbar_notch, "off by default");
        assert!(!d.dock_autohide, "always shown by default");
        let s = Settings::parse(
            br#"{"dock_autohide":true,"dock_unpinned":["a"],
                 "dock_pins":[{"name":"X"},{"name":"Y","target":"y.exe","key":"y.exe"}]}"#,
        );
        assert!(s.dock_autohide && s.dock_pins.len() == 1 && s.dock_unpinned.len() == 1);
        assert_eq!(d.deck.address, "127.0.0.1");
        assert!(!d.first_run);
    }

    #[test]
    fn live_lyrics_defaults_off_and_needs_fetching() {
        assert!(!Settings::default().live_lyrics);
        assert!(!Settings::parse(br#"{"lyrics":false}"#).live_lyrics);
        let s = Settings::parse(br#"{"lyrics":true,"live_lyrics":true}"#);
        assert!(s.live_lyrics && s.lyrics);
        let s = Settings::parse(br#"{"lyrics":false,"live_lyrics":true}"#);
        assert!(!s.live_lyrics, "never on without the fetch switch");
    }

    #[test]
    fn an_old_battery_saver_key_still_loads() {
        let s = Settings::parse(br#"{"battery_saver_threshold": 30, "taskbar_notch": true}"#);
        assert!(s.taskbar_notch);
    }

    #[test]
    fn atomic_write_replaces_the_file() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-settings");
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Settings::default();
        write_atomic(&dir, &s.to_json()).unwrap();
        s.set_theme_index(3);
        write_atomic(&dir, &s.to_json()).unwrap();
        assert_eq!(load(&dir), s);
        assert!(!dir.join("settings.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            load(&dir),
            Settings {
                first_run: true,
                ..Settings::default()
            },
            "missing file gives defaults and marks the first run"
        );
    }

    #[test]
    fn clock_spacing_loads_clamps_and_resets() {
        use crate::modules::widgets::textclock::{Command, LETTER_GAP_MAX, LINE_SPACING_MIN};
        // An older file: no line_spacing key.
        let old = br#"{ "clocks": [ { "scale": 1.2 } ] }"#;
        let s = Settings::parse(old);
        assert_eq!(s.clocks[0].line_spacing, 1.0);
        assert_eq!(s.clocks[0].letter_gap_dip(), 45.0);
        // Out of range: the stencil weekday's gap and the line spacing clamp.
        let wild = br#"{ "clocks": [ { "line_spacing": 0.01, "lines": [
            { "template": "{weekday}", "font": "Pilox Stencil, Quicksand, Segoe UI Variable Display",
              "size": 53.0, "spacing_em": 40.0 } ] } ] }"#;
        let s = Settings::parse(wild);
        assert_eq!(s.clocks[0].line_spacing, LINE_SPACING_MIN);
        assert_eq!(s.clocks[0].letter_gap_dip(), LETTER_GAP_MAX);
        // Reset defaults (Settings::default) restores both.
        let mut edited = Settings::default();
        edited.clocks[0].apply(Command::SetLetterGap(14.0));
        edited.clocks[0].apply(Command::SetLineSpacing(0.5));
        assert_ne!(edited.clocks[0], Settings::default().clocks[0]);
        let reset = Settings::default();
        assert_eq!(reset.clocks[0].letter_gap_dip(), 45.0);
        assert_eq!(reset.clocks[0].line_spacing, 1.0);
    }

    #[test]
    fn lyric_offset_defaults_steps_and_clamps() {
        assert_eq!(Settings::default().lyric_offset_ms, 0);
        // Files from before Step 8b-sync load with 0.
        assert_eq!(Settings::parse(br#"{"lyrics":true}"#).lyric_offset_ms, 0);
        assert_eq!(
            Settings::parse(br#"{"lyric_offset_ms":-1500}"#).lyric_offset_ms,
            -1500
        );
        assert_eq!(
            Settings::parse(br#"{"lyric_offset_ms":99999}"#).lyric_offset_ms,
            5000
        );
        assert_eq!(
            Settings::parse(br#"{"lyric_offset_ms":-130}"#).lyric_offset_ms,
            -250
        );
        assert_eq!(
            Settings::parse(br#"{"lyric_offset_ms":120}"#).lyric_offset_ms,
            0
        );
        // Round trip.
        let s = Settings {
            lyric_offset_ms: 750,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&s.to_json()).lyric_offset_ms, 750);
        assert_eq!(step_lyric_offset(0, true), 250);
        assert_eq!(step_lyric_offset(0, false), -250);
        assert_eq!(step_lyric_offset(4_750, true), 5_000);
        assert_eq!(step_lyric_offset(5_000, true), 5_000, "clamped");
        assert_eq!(step_lyric_offset(-5_000, false), -5_000, "clamped");
        assert_eq!(step_lyric_offset(i32::MAX, true), 5_000);
        assert_eq!(lyric_offset_label(0), "0.0 s");
        assert_eq!(lyric_offset_label(250), "+0.25 s");
        assert_eq!(lyric_offset_label(-1_500), "\u{2212}1.50 s");
        assert_eq!(lyric_offset_label(5_000), "+5.00 s");
    }
}
