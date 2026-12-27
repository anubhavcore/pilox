//! The only cross-thread channel into T0 (ARCHITECTURE §3).

use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

use crate::platform::window::{drain_messages, post_message};

/// Posted by T1 on a compositor frame while animating.
pub const WM_APP_TICK: u32 = WM_APP + 1;
/// Carries a `Box<AppEvent>` pointer in lParam and the process cookie in wParam.
pub const WM_APP_EVENT: u32 = WM_APP + 2;
/// Posted by the tick when every spring rests, so the frame stats are logged outside the tick.
pub const WM_APP_SETTLED: u32 = WM_APP + 3;
/// Tray icon callback message.
pub const WM_APP_TRAY: u32 = WM_APP + 4;
/// Re-anchor request: the pointer-free replay of WM_DPICHANGED / WM_DISPLAYCHANGE.
pub const WM_APP_RELAYOUT: u32 = WM_APP + 5;
/// Re-read system conditions: the pointer-free replay of WM_SETTINGCHANGE / WM_POWERBROADCAST.
pub const WM_APP_SYSCHANGE: u32 = WM_APP + 6;
/// Posted by the foreground hook: put both windows back on top.
pub const WM_APP_TOPMOST: u32 = WM_APP + 7;
/// The console display turned on (wParam 1) or off (0): the pointer-free replay of a
/// display-state WM_POWERBROADCAST that arrived while a handler ran (screen time).
pub const WM_APP_DISPLAY: u32 = WM_APP + 8;

pub enum AppEvent {
    /// `--demo`: move the island to Expanded (true) or Compact (false).
    Demo { expand: bool },
    /// `--demo --scenario themes`: switch to the next theme.
    DemoTheme,
    /// `--demo --scenario themes`: switch to the other tab.
    DemoTab,
    /// `--demo --scenario themes`: toggle Notch / Floating.
    DemoMode,
    /// `--demo --scenario media`: the next step of the media gate timeline.
    DemoMedia(u8),
    /// `--demo --scenario mic|tools`: the next step of that gate's timeline.
    DemoSystem(u8),
    /// `--demo --scenario widgets`: the next step of the desktop clock timeline.
    DemoWidgets(u8),
    /// `--demo --scenario clipboard|shelf|reminders`: the next step of that gate's timeline.
    DemoData(u8),
    /// `--demo --scenario game`: the next step of the game strip timeline.
    DemoGame(u8),
    /// `--demo --scenario pins`: the next step of the desktop widgets timeline.
    DemoPins(u8),
    /// `--demo --scenario web`: the next step of the web drawer timeline.
    DemoWeb(u8),
    /// `--demo --scenario creator`: the next step of the fake OBS event stream.
    DemoCreator(u8),
    /// Web drawer host traffic (T2 loader, WebView2 callbacks, drawer windows).
    Web(crate::modules::webdrawer::WebEvent),
    /// Creator module traffic (OBS probe and client, export watch).
    Creator(crate::modules::creator::CreatorEvent),
    /// Agent hook lines (the pipe thread, the log tail).
    Agents(crate::modules::agents::AgentEvent),
    /// The real glass's thread (platform/lens.rs).
    Lens(crate::platform::lens::LensEvent),
    /// The Clear widgets' glass (platform/panes.rs).
    Panes(crate::platform::panes::PanesEvent),
    /// PC Deck traffic (T2 start, the server threads).
    Deck(crate::modules::deck::DeckEvent),
    /// The wallpaper: the file dialog, the video's thread, T2.
    Wallpaper(crate::modules::wallpaper::WallpaperEvent),
    /// The dock's traffic (T2: the app list, the icons).
    Taskbar(crate::modules::taskbar::TaskbarEvent),
    /// `--demo --scenario deck|agents|taskbar|all`: the next step of that timeline.
    DemoPhase8(u8),
    /// `--demo --scenario settings` (Step 5a): the next step of the Settings window timeline.
    DemoSettings(u8),
    /// `--demo --scenario mochi` (Step 6): the next step of the Mochi timeline.
    DemoMochi(u8),
    /// `--scenario reveal` (Step 7e auto-hide).
    DemoReveal(u8),
    /// `--scenario focus` (Step 9d): the next step of the Focus timeline.
    DemoFocus(u8),
    /// Windows Focus turned on or off (the FocusSessionManager subscription on T2).
    WindowsFocus(bool),
    /// Mochi's layers decoded on T2: the sprite's edge in pixels and one premultiplied BGRA
    /// image per layer (exactly `mochi::COUNT`, each `mochi::layer_px` wide).
    MochiSprites(u32, Vec<Vec<u8>>),
    /// One telemetry sample (platform/telemetry.rs).
    Telemetry(crate::modules::widgets::cells::Stats),
    /// The Audio Visualizer's capture thread with that generation: column levels, silence, or
    /// its own stop (modules/widgets/visualizer.rs).
    Viz(u32, crate::modules::widgets::visualizer::VizFrame),
    /// The first open to-do items (at most `reminders::LIST_ROWS`) and how many are open.
    Todos(Vec<crate::store::db::TodoRow>, usize),
    /// A weather answer from T2 (None: the request failed).
    Weather(Option<crate::modules::widgets::cells::WeatherNow>),
    /// The calendar feed's coming events (None: no answer).
    Calendar(Option<Vec<crate::modules::calendar::Event>>),
    /// The photo frame's picture, decoded to its pixel size (None: no picture, or the file
    /// could not be read).
    Photo(Option<crate::modules::widgets::cells::Picture>),
    /// The Photo card's file dialog closed: the file picked (None: cancelled).
    PhotoPicked(Option<String>),
    /// The Photo card's folder dialog closed: the folder picked (None: cancelled).
    PhotoFolder(Option<String>),
    /// Whether an FPS session can start (None: it can), probed on T2 at start-up.
    FpsProbe(Option<crate::platform::etw::Unavailable>),
    /// Clipboard history traffic (T2 results).
    Clipboard(crate::modules::clipboard::ClipEvent),
    /// Shelf traffic (T2 results).
    Shelf(crate::modules::shelf::ShelfEvent),
    /// The proxy's drop target (drag enter / leave / drop).
    Drop(crate::platform::dragdrop::DropEvent),
    /// Reminder traffic (T2 state, the thread-pool timer).
    Reminders(crate::modules::reminders::ReminderEvent),
    /// A key from the text input thread, with the number of the input that sent it.
    Text(u32, crate::platform::textinput::TextEvent),
    /// System HUD traffic (radios, brightness, power mode, on-demand reads).
    Hud(crate::modules::hud::HudEvent),
    /// Mic module traffic (mute state, capture sessions).
    Mic(crate::modules::mic::MicEvent),
    /// Notification mirror traffic (probe, toasts).
    Notifications(crate::modules::notifications::NotifEvent),
    /// A tool overlay finished.
    ToolDone(crate::platform::overlay::ToolResult),
    /// Built-in Screenshot / Region snip traffic (grab results, overlay completion).
    Capture(crate::modules::capture::CaptureEvent),
    /// Media module traffic (GSMTC signals, T2 results, loopback levels).
    Media(crate::modules::media::MediaEvent),
    /// Default render endpoint volume (from its callback or a T2 read); None when there is no
    /// render endpoint.
    Volume(Option<crate::platform::endpoint::VolumeState>),
    /// An audio device appeared, went away or became the default (IMMNotificationClient).
    AudioDevices,
    /// Headphones or a headset came up: their name and battery level, when it is known.
    HeadphonesOn(String, Option<u8>),
    /// The active render endpoints (at most `endpoint::MAX_OUTPUTS`) and the default one's index.
    AudioOutputs(Vec<crate::platform::endpoint::Output>, Option<usize>),
    /// `--demo --scenario bento` / `bentomeasure` step.
    DemoBento(u8),
    /// 5 s after the island returned to compact: drop panel-only data (ARCHITECTURE §4).
    Trim,
    /// Font files found in the Pilox fonts folder (sent before `SettingsLoaded`).
    UserFonts(Vec<std::path::PathBuf>),
    /// The Store version's "Start with Windows", as Windows has it now.
    Startup(bool),
    /// The settings export was written (`export`) or the import file was missing.
    SettingsIo { export: bool, ok: bool },
    /// The settings import file's bytes (parsed and applied on T0).
    SettingsImported(Vec<u8>),
    /// T2 finished reading settings.json.
    SettingsLoaded(Box<crate::store::settings::Settings>),
    /// Something went wrong that the user has to know, once (more.rs `notice`).
    Notice(&'static str),
    /// Pilox was started again while it runs: open the island.
    OpenAsked,
    /// Leave the message loop with this exit code.
    Quit(i32),
}

impl AppEvent {
    /// Variant name for the slow-frame diagnostic; never the payload (docs/RULES.md §7).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Demo { .. } => "Demo",
            Self::DemoTheme => "DemoTheme",
            Self::DemoTab => "DemoTab",
            Self::DemoMode => "DemoMode",
            Self::DemoMedia(_) => "DemoMedia",
            Self::DemoSystem(_) => "DemoSystem",
            Self::DemoWidgets(_) => "DemoWidgets",
            Self::DemoData(_) => "DemoData",
            Self::DemoGame(_) => "DemoGame",
            Self::DemoPins(_) => "DemoPins",
            Self::DemoWeb(_) => "DemoWeb",
            Self::DemoCreator(_) => "DemoCreator",
            Self::Web(_) => "Web",
            Self::Creator(_) => "Creator",
            Self::Agents(_) => "Agents",
            Self::Lens(_) => "Lens",
            Self::Panes(_) => "Panes",
            Self::Deck(_) => "Deck",
            Self::Wallpaper(_) => "Wallpaper",
            Self::Taskbar(_) => "Taskbar",
            Self::DemoPhase8(_) => "DemoPhase8",
            Self::DemoSettings(_) => "DemoSettings",
            Self::DemoMochi(_) => "DemoMochi",
            Self::DemoReveal(_) => "DemoReveal",
            Self::DemoFocus(_) => "DemoFocus",
            Self::WindowsFocus(_) => "WindowsFocus",
            Self::MochiSprites(..) => "MochiSprites",
            Self::Telemetry(_) => "Telemetry",
            Self::Viz(..) => "Viz",
            Self::Todos(..) => "Todos",

            Self::Weather(_) => "Weather",
            Self::Calendar(_) => "Calendar",
            Self::Photo(_) => "Photo",
            Self::PhotoPicked(_) => "PhotoPicked",
            Self::PhotoFolder(_) => "PhotoFolder",
            Self::FpsProbe(_) => "FpsProbe",
            Self::Clipboard(_) => "Clipboard",
            Self::Shelf(_) => "Shelf",
            Self::Drop(_) => "Drop",
            Self::Reminders(_) => "Reminders",
            Self::Text(..) => "Text",
            Self::Hud(_) => "Hud",
            Self::Mic(_) => "Mic",
            Self::Notifications(_) => "Notifications",
            Self::ToolDone(_) => "ToolDone",
            Self::Capture(_) => "Capture",
            Self::Media(_) => "Media",
            Self::Volume(_) => "Volume",
            Self::AudioDevices => "AudioDevices",
            Self::HeadphonesOn(..) => "HeadphonesOn",
            Self::AudioOutputs(..) => "AudioOutputs",
            Self::DemoBento(_) => "DemoBento",
            Self::Trim => "Trim",
            Self::UserFonts(_) => "UserFonts",
            Self::Startup(_) => "Startup",
            Self::SettingsLoaded(_) => "SettingsLoaded",
            Self::SettingsIo { .. } => "SettingsIo",
            Self::SettingsImported(_) => "SettingsImported",
            Self::Notice(_) => "Notice",
            Self::OpenAsked => "OpenAsked",
            Self::Quit(_) => "Quit",
        }
    }
}

/// Window that receives WM_APP_EVENT; 0 until T0 has created it.
static TARGET: AtomicIsize = AtomicIsize::new(0);
/// Per-process value in wParam. Other processes can post WM_APP+2 to our window; without the
/// cookie their lParam would be dereferenced as a Box.
static COOKIE: AtomicUsize = AtomicUsize::new(0);

/// Called once by T0 after the surface window exists.
pub fn set_target(hwnd_raw: isize, cookie_seed: i64) {
    let cookie = (cookie_seed as usize ^ (std::process::id() as usize).rotate_left(17)) | 1;
    COOKIE.store(cookie, Ordering::Release);
    TARGET.store(hwnd_raw, Ordering::Release);
}

/// Boxes the event and posts it to T0. Callable from any thread. Returns false (and drops the
/// event) when T0 is gone.
pub fn post_event(ev: AppEvent) -> bool {
    let ptr = Box::into_raw(Box::new(ev));
    let cookie = COOKIE.load(Ordering::Acquire);
    if post_message(
        TARGET.load(Ordering::Acquire),
        WM_APP_EVENT,
        cookie,
        ptr as isize,
    ) {
        return true;
    }
    // SAFETY: the post failed, so ownership never left this function; reclaim exactly once.
    drop(unsafe { Box::from_raw(ptr) });
    false
}

/// Takes ownership of the event carried by a WM_APP_EVENT message. Returns None for messages
/// that were not posted by `post_event` in this process.
pub fn receive(wparam: usize, lparam: isize) -> Option<Box<AppEvent>> {
    let cookie = COOKIE.load(Ordering::Acquire);
    if cookie == 0 || wparam != cookie || lparam == 0 {
        return None;
    }
    // SAFETY: wParam carries this process's cookie, so the message came from post_event, whose
    // lParam is a Box::into_raw pointer that the message queue delivers exactly once.
    Some(unsafe { Box::from_raw(lparam as *mut AppEvent) })
}

/// Releases events still queued when the message loop has ended.
pub fn drain_pending() {
    drain_messages(WM_APP_EVENT, WM_APP_EVENT, |_, wparam, lparam| {
        drop(receive(wparam, lparam));
    });
}
