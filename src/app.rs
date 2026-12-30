//! App: island state machine, event dispatch, module routing, frame tick. Lives on T0 only.

mod agents;
mod bento;
mod calendar;
mod cells;
mod companion;
mod creator;
mod data;
mod deck;
mod demo8;
mod dock;
mod focus;
mod game;
mod glass;
mod hover;
mod media;
mod more;
mod panes;
mod remote_apps;
mod remote_system;
mod reveal;
mod settings_win;
mod sysui;
mod taskbar;
mod wallpaper;
mod web;
mod widgets;

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{Result, HRESULT};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Factory1;
use windows::Win32::UI::WindowsAndMessaging::{
    PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC, PBT_POWERSETTINGCHANGE, SPI_SETWORKAREA,
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_CONTEXTMENU, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_TIMECHANGE, WM_TIMER, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};

use crate::cli::{Options, Scenario, View};
use crate::event::{
    self, post_event, AppEvent, WM_APP_DISPLAY, WM_APP_EVENT, WM_APP_RELAYOUT, WM_APP_SETTLED,
    WM_APP_SYSCHANGE, WM_APP_TICK, WM_APP_TOPMOST, WM_APP_TRAY,
};
use crate::intent::{self, ClickAction, Decision, Hover, Intent, TimerOp, ViewTarget};
use crate::log;
use crate::modules::media::{Badge, Command, Control};
use crate::modules::widgets::cells::Widget;
use crate::modules::widgets::textclock::TextClock;
use crate::modules::{Ctx, Registry};
use crate::platform::endpoint::VolumeState;
use crate::platform::hotkeys::{self, Action, CardKeys, Hotkeys};
use crate::platform::monitor::{self, Layout};
use crate::platform::system::{self, ForegroundHook, PowerNotify, SessionNotify, SystemState};
use crate::platform::tray::{self, MenuAction, MenuModel, Tray};
use crate::platform::window::{self, post_message, Reply, Sink, Window};
use crate::platform::{self, time, Event, Wait};
use crate::render::artwork::{self, Artwork};
use crate::render::card::{self, Tab};
use crate::render::clock::FrameClock;
use crate::render::compositor::{Core, Scene};
use crate::render::content::Content;
use crate::render::controls_view::{self, ControlTarget};
use crate::render::data_view::{ClipTarget, ShelfTarget};
use crate::render::island::{Island, IslandState};
use crate::render::media_view;
use crate::render::shape::{self, Mode, OutlinePaths, REGION_POINTS};
use crate::render::text::TextShaper;
use crate::render::theme::{THEMES, THEME_NAMES};
use crate::render::widget_layer::{CellId, WidgetLayer};
use crate::store::settings::Settings;
use crate::worker::{Job, Worker};

/// Defined in Win32_UI_Controls in the windows crate; declared here to avoid that feature.
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_MOUSEHOVER: u32 = 0x02A1;
/// AddClipboardFormatListener's notification (Win32_System_DataExchange does not export it).
const WM_CLIPBOARDUPDATE: u32 = 0x031D;
/// One-shot timers on the proxy window.
const TIMER_OPEN: usize = 1;
const TIMER_CLOSE: usize = 2;
/// Next minute boundary for the clock label (exists only while the island is shown).
const TIMER_CLOCK: usize = 3;
/// Shows the windows if settings.json takes unusually long to load.
const TIMER_SHOW: usize = 4;
const SHOW_TIMEOUT_MS: u32 = 500;
/// `AppEvent::Trim` this long after the island returns to compact (ARCHITECTURE §4 rule 2).
const TIMER_TRIM: usize = 5;
const TRIM_DELAY_MS: u32 = 5000;
/// Alert ttl (intent::ALERT_TTL_MS).
const TIMER_ALERT: usize = 6;
/// Media timers (app/media.rs): 1 Hz scrubber, next lyric line, loopback grace.
const TIMER_SCRUB: usize = 7;
const TIMER_LYRIC: usize = 8;
/// One shot ~400 ms after a track change: re-reads the timeline (Step 8b-sync).
const TIMER_RESYNC: usize = 27;
const TIMER_WAVE: usize = 9;
/// 1 Hz call-timer label while the Controls view shows a call (app/sysui.rs).
const TIMER_CALL: usize = 10;
/// One shot while a radio switch waits for the radio's report (Phase 9.1).
const TIMER_RADIO: usize = 25;
/// Registers the Phase 4 listeners once, just after the start-up trim was queued (T2 runs
/// jobs in order, so the trim happens first).
const TIMER_LATE_START: usize = 11;
const LATE_START_MS: u32 = TRIM_DELAY_MS + 500;
/// A paused session's artwork rests after `media::REST_AFTER_MS` (app/media.rs).
const TIMER_REST: usize = 14;
/// One shot while another process holds the clipboard we were told changed (app/data.rs).
/// Armed only after a busy read, at most `CLIP_RETRIES` times per change.
const TIMER_CLIP_RETRY: usize = 26;
/// USER_TIMER_MINIMUM: the other reader holds the clipboard for a few ms, and a later retry
/// can land after the next change and lose this one.
const CLIP_RETRY_MS: u32 = 10;
const CLIP_RETRIES: u8 = 20;
/// Settings applied slower than this are logged (a slow apply can delay an animation frame).
const SLOW_APPLY_MS: f64 = 4.0;
/// A longest tick interval above this many mean intervals gets a "slow frame" line naming what
/// else ran on T0 during the animation.
const SLOW_FRAME_FACTOR: f64 = 1.5;
/// Longest step handed to the springs; a stalled frame must not teleport the shape.
const MAX_DT: f64 = 1.0 / 30.0;
const DEMO_PERIOD: Duration = Duration::from_millis(700);
const DEMO_THEME_PERIOD: Duration = Duration::from_millis(2000);
/// The soak's two samples are 56 s apart: the tab period makes that four whole cycles of the
/// eleven tabs (Phase 8 added Agents and Deck), so both samples see the same view. A view's own timers (the Music view's 1 Hz
/// scrubber) are USER objects, which the soak requires to be equal (with nine
/// tabs and 1.75 s the second sample fell on the Music view and counted one more).
const DEMO_TAB_PERIOD: Duration = Duration::from_micros(1_272_727);
const DEMO_MODE_PERIOD: Duration = Duration::from_millis(13000);
/// `--demo --scenario media` timeline (seconds from start, step): open the Music view, scrub to
/// the middle, pause, play, next, collapse. scripts\measure.ps1 -Media samples around it.
/// Times are ms from start.
pub const DEMO_MEDIA_STEPS: [(u64, u8); 6] = [
    (26_000, 0),
    (30_000, 1),
    (31_000, 2),
    (33_000, 3),
    (34_000, 4),
    (38_000, 5),
];
/// `--demo --scenario hud` (ms, step): a brightness HUD over the compact pill, after the test
/// media source's session is up (scripts\glass.ps1 -Hud shoots it 0.9 s later).
pub const DEMO_HUD_STEPS: [(u64, u8); 1] = [(10_000, sysui::STEP_HUD_BRIGHTNESS)];
/// `--demo --scenario reopen` (ms from start, 1 = expand, 0 = collapse): the start-up trim runs
/// 5 s after the windows are shown, so the first expand at 9 s finds the process trimmed.
/// scripts\measure.ps1 -Reopen judges that expand's frame intervals.
pub const DEMO_REOPEN_STEPS: [(u64, u8); 4] = [(9_000, 1), (11_000, 0), (13_000, 1), (15_000, 0)];
/// `--demo --scenario mic` (ms, step): mute every capture endpoint, restore 1.5 s later
/// (scripts\system.ps1 -Mic watches the endpoints in between); after the late start.
pub const DEMO_MIC_STEPS: [(u64, u8); 2] = [
    (8_000, sysui::STEP_MIC_TOGGLE),
    (9_500, sysui::STEP_MIC_TOGGLE),
];
/// `--demo --scenario tools` (ms, step): snip, then eyedropper, each completed a second later,
/// twice
/// (scripts\system.ps1 -Tools samples the GDI/USER/window/thread counts around them, after the
/// late start so the listeners are already registered in the baseline).
pub const DEMO_TOOLS_STEPS: [(u64, u8); 8] = [
    (9_000, sysui::STEP_SNIP_OPEN),
    (10_000, sysui::STEP_SNIP_DONE),
    (12_000, sysui::STEP_EYE_OPEN),
    (13_000, sysui::STEP_EYE_DONE),
    (16_000, sysui::STEP_SNIP_OPEN),
    (17_000, sysui::STEP_SNIP_DONE),
    (19_000, sysui::STEP_EYE_OPEN),
    (20_000, sysui::STEP_EYE_DONE),
];
/// `--demo --scenario capture` (ms, step): screenshot, region snip at a fixed rectangle,
/// region snip cancelled, screenshot (scripts\system.ps1 -Capture samples around them).
pub const DEMO_CAPTURE_STEPS: [(u64, u8); 6] = [
    (9_000, sysui::STEP_SHOT),
    (11_000, sysui::STEP_REGION_OPEN),
    (12_500, sysui::STEP_REGION_DONE),
    (14_000, sysui::STEP_REGION_OPEN),
    (15_500, sysui::STEP_REGION_CANCEL),
    (17_000, sysui::STEP_SHOT),
];
/// `--demo --scenario record` (ms, step): two recordings, each started by the Record tile
/// (9 s, 24 s) and stopped by the pill tap 5 s later (scripts\system.ps1 -Record samples around
/// both).
pub const DEMO_RECORD_STEPS: [(u64, u8); 4] = [
    (9_000, sysui::STEP_REC_TOGGLE),
    (14_000, sysui::STEP_REC_TAP),
    (24_000, sysui::STEP_REC_TOGGLE),
    (29_000, sysui::STEP_REC_TAP),
];
/// `--demo --scenario widgets` (ms, step): edit mode, drag, colour, spacing, size, two styles
/// (white, then dark at size L), done with a drag without edit mode, a click under the drag
/// threshold and a double-click (step 14: Settings opens on the cell and closes), locked, then the clock
/// off and on twice, then the owner's clocks back (scripts\widgets.ps1 probes and samples
/// around them).
pub const DEMO_WIDGETS_STEPS: [(u64, u8); 15] = [
    (8_000, 0),
    (9_000, 1),
    (10_000, 2),
    (11_000, 3),
    (12_000, 4),
    (13_000, 5),
    (14_000, 6),
    (15_000, 7),
    (15_300, 14),
    (15_600, 8),
    (16_000, 9),
    (17_500, 10),
    (19_000, 11),
    (20_500, 12),
    (22_000, 13),
];

/// `--demo --scenario game` (ms, step): a borderless fullscreen game takes the foreground at
/// 8 s, hides the cursor at 12 s, Ctrl+Alt+N at 18 s, the cursor shows at 20 s, the game leaves
/// at 24 s (scripts\game.ps1 measures the strip at 10-20 s and hit-tests at 15 s).
pub const DEMO_GAME_STEPS: [(u64, u8); 5] = [
    (8_000, 0),
    (12_000, 1),
    (18_000, 2),
    (20_000, 3),
    (24_000, 4),
];
/// `--demo --scenario pins` (ms, step): clocks off, all eight widgets pinned at 9 s, one edited
/// at 15 s, done at 18 s, all unpinned at 20 s, the owner's set back at 34 s
/// (scripts\widgets.ps1 -Pins samples at 7, 14 and 31 s).
pub const DEMO_PINS_STEPS: [(u64, u8); 6] = [
    (8_000, 0),
    (9_000, 1),
    (15_000, 2),
    (18_000, 3),
    (20_000, 4),
    (34_000, 5),
];
/// `--demo --scenario showcase` (ms, step): System stats (tinted) and the visualizer pinned at
/// 4 s next to the clocks, Settings open on the first clock at 5 s with its Size slider dragged
/// to 200 %, closed at 8 s, System stats unpinned at 14 s, before the test source pauses at
/// 18 s, so its 2 s redraw stays out of the paused CPU sample (scripts\widgets.ps1 -Wave).
pub const DEMO_SHOWCASE_STEPS: [(u64, u8); 4] =
    [(4_000, 10), (5_000, 12), (8_000, 13), (14_000, 11)];
/// `--demo --scenario spacing` (ms, step): Settings open on the first clock (showing
/// WEDNESDAY) at 3 s with Letter spacing dragged to 14 px and Line spacing to 50 %, the grouped
/// card scrolled to its last row at 6 s, closed at 8 s (scripts\widgets.ps1 -Spacing).
pub const DEMO_SPACING_STEPS: [(u64, u8); 3] = [(3_000, 14), (6_000, 15), (8_000, 16)];

/// `--demo --scenario web` (ms, step): ten open / close cycles of the drawer on pinned site 0,
/// 9 s apart (open at 12 + 9k s, close 4 s later); cycle 5 opens the chat drawer with it.
/// scripts\web.ps1 samples the drawer 3 s after each open and the children 4.5 s after each
/// close; after its last sample (106 s) a site is typed into the add field and removed again.
pub const DEMO_WEB_STEPS: [(u64, u8); 22] = [
    (12_000, web::STEP_OPEN),
    (16_000, web::STEP_CLOSE),
    (21_000, web::STEP_OPEN),
    (25_000, web::STEP_CLOSE),
    (30_000, web::STEP_OPEN),
    (34_000, web::STEP_CLOSE),
    (39_000, web::STEP_OPEN),
    (43_000, web::STEP_CLOSE),
    (48_000, web::STEP_OPEN_BOTH),
    (52_000, web::STEP_CLOSE_BOTH),
    (57_000, web::STEP_OPEN),
    (61_000, web::STEP_CLOSE),
    (66_000, web::STEP_OPEN),
    (70_000, web::STEP_CLOSE),
    (75_000, web::STEP_OPEN),
    (79_000, web::STEP_CLOSE),
    (84_000, web::STEP_OPEN),
    (88_000, web::STEP_CLOSE),
    (93_000, web::STEP_OPEN),
    (97_000, web::STEP_CLOSE),
    (107_000, web::STEP_ADD),
    (109_000, web::STEP_REMOVE),
];
/// `--demo --scenario creator` (ms, step): the fake OBS stream (frames 0..8: hello,
/// identified, record starting / started at 9 s, stream started at 13 s, record paused at 17 s
/// and resumed at 19 s, the Stream tab 21-24 s, stream stopped at 26 s, record stopped at 28 s),
/// then the Export tile at 30 s (scripts\creator.ps1 grows the test output file and writes the
/// Media Encoder log line). The script samples the pill and the CPU around it.
pub const DEMO_CREATOR_STEPS: [(u64, u8); 12] = [
    (8_000, 0),
    (8_200, 1),
    (8_800, 2),
    (9_000, 3),
    (13_000, 4),
    (17_000, 5),
    (19_000, 6),
    (21_000, creator::STEP_STREAM_TAB),
    (24_000, creator::STEP_COLLAPSE),
    (26_000, 7),
    (28_000, 8),
    (30_000, creator::STEP_EXPORT),
];

/// `--demo --scenario clipboard` (ms, step): the script writes its entries between 11 s and
/// about 50 s; the view opens at 55 s (filter, all, switch the layout, copy the newest back) and
/// collapses at 61 s (scripts\data.ps1 -Clipboard samples at 59 s and 71 s).
pub const DEMO_CLIP_STEPS: [(u64, u8); 6] = [
    (55_000, data::STEP_CLIP_OPEN),
    (56_500, data::STEP_CLIP_IMAGES),
    (57_000, data::STEP_CLIP_ALL),
    (57_500, data::STEP_CLIP_LAYOUT),
    (58_000, data::STEP_CLIP_COPY),
    (61_000, data::STEP_COLLAPSE),
];
/// `--demo --scenario shelf`: drop the test files, open the view, collapse.
pub const DEMO_SHELF_STEPS: [(u64, u8); 3] = [
    (8_000, data::STEP_SHELF_DROP),
    (9_000, data::STEP_SHELF_OPEN),
    (13_000, data::STEP_COLLAPSE),
];
/// `--demo --scenario reminders`: submit "in 5s gate check" at 8 s (due at 13 s), answer the
/// alert with Done at 15 s, open the Reminders view, collapse.
pub const DEMO_REMIND_STEPS: [(u64, u8); 4] = [
    (8_000, data::STEP_REMIND_SUBMIT),
    (15_000, data::STEP_REMIND_DONE),
    (16_000, data::STEP_REMIND_OPEN),
    (19_000, data::STEP_COLLAPSE),
];

/// Frame statistics of one animation, from the first retarget to rest.
#[derive(Clone, Copy)]
struct FrameStats {
    frames: u32,
    duration_ticks: i64,
    interval_sum: i64,
    interval_max: i64,
    /// Longest tick body (step + render), QPC ticks.
    body_max: i64,
    /// Longest time a posted tick waited before T0 handled it, QPC ticks.
    lag_max: i64,
    /// T1's longest gap between two compositor-clock wake-ups, QPC ticks.
    wake_gap: i64,
    /// Longest other handler that ran on T0 during the animation: its duration, message and,
    /// for WM_APP_EVENT, the event kind. Explains a long interval in the settle log.
    slow_ticks: i64,
    slow_msg: u32,
    slow_event: &'static str,
}

impl FrameStats {
    const ZERO: Self = Self {
        frames: 0,
        duration_ticks: 0,
        interval_sum: 0,
        interval_max: 0,
        body_max: 0,
        lag_max: 0,
        wake_gap: 0,
        slow_ticks: 0,
        slow_msg: 0,
        slow_event: "",
    };
}

/// `--demo` driver thread: toggles Compact/Expanded every 700 ms (and, in the themes scenario,
/// switches theme, tab and mode on their own periods), then posts Quit(0).
struct Demo {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Demo {
    fn start(seconds: u32, scenario: Scenario) -> Result<Self> {
        let stop = Arc::new(Event::new(true)?);
        let s = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("pilox-demo".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                let start = Instant::now();
                let end = start + Duration::from_secs(u64::from(seconds));
                if scenario == Scenario::All {
                    if demo8::run_soak(&s, start, end) {
                        let wait = end.saturating_duration_since(Instant::now());
                        if let Wait::Timeout = s.wait(Some(wait.as_millis() as u32)) {
                            post_event(AppEvent::Quit(0));
                        }
                    }
                    return;
                }
                let themes = scenario == Scenario::Themes;
                let timeline: Option<&[(u64, u8)]> = match scenario {
                    Scenario::Media => Some(&DEMO_MEDIA_STEPS),
                    Scenario::Reopen => Some(&DEMO_REOPEN_STEPS),
                    Scenario::Mic => Some(&DEMO_MIC_STEPS),
                    Scenario::Tools => Some(&DEMO_TOOLS_STEPS),
                    Scenario::Capture => Some(&DEMO_CAPTURE_STEPS),
                    Scenario::Record => Some(&DEMO_RECORD_STEPS),
                    Scenario::Widgets => Some(&DEMO_WIDGETS_STEPS),
                    Scenario::Clipboard => Some(&DEMO_CLIP_STEPS),
                    Scenario::Shelf => Some(&DEMO_SHELF_STEPS),
                    Scenario::Reminders => Some(&DEMO_REMIND_STEPS),
                    Scenario::Game => Some(&DEMO_GAME_STEPS),
                    Scenario::Pins => Some(&DEMO_PINS_STEPS),
                    Scenario::Showcase => Some(&DEMO_SHOWCASE_STEPS),
                    Scenario::Spacing => Some(&DEMO_SPACING_STEPS),
                    Scenario::Web => Some(&DEMO_WEB_STEPS),
                    Scenario::Creator => Some(&DEMO_CREATOR_STEPS),
                    Scenario::Deck => Some(&demo8::DEMO_DECK_STEPS),
                    Scenario::Remote => Some(&demo8::DEMO_REMOTE_STEPS),
                    Scenario::DeckOn => Some(&demo8::DEMO_DECK_ON_STEPS),
                    Scenario::DeckOffer => Some(&demo8::DEMO_DECK_OFFER_STEPS),
                    Scenario::Pairing => Some(&demo8::DEMO_PAIRING_STEPS),
                    Scenario::Launcher => Some(&demo8::DEMO_LAUNCHER_STEPS),
                    Scenario::DeckCycle => Some(&demo8::DEMO_DECK_CYCLE_STEPS),
                    Scenario::DeckShow => Some(&demo8::DEMO_DECK_SHOW_STEPS),
                    Scenario::Mirror => Some(&demo8::DEMO_MIRROR_STEPS),
                    Scenario::Agents => Some(&demo8::DEMO_AGENTS_STEPS),
                    Scenario::Taskbar => Some(&demo8::DEMO_TASKBAR_STEPS),
                    Scenario::WidgetGlass => Some(&demo8::DEMO_WIDGET_GLASS_STEPS),
                    Scenario::DockMenu => Some(&demo8::DEMO_DOCK_MENU_STEPS),
                    Scenario::DockPanels => Some(&demo8::DEMO_DOCK_PANEL_STEPS),
                    Scenario::Wallpaper => Some(&demo8::DEMO_WALLPAPER_STEPS),
                    Scenario::Permission => Some(&demo8::DEMO_PERMISSION_STEPS),
                    Scenario::Fix => Some(&demo8::DEMO_FIX_STEPS),
                    Scenario::Settings => Some(&settings_win::DEMO_SETTINGS_STEPS),
                    Scenario::Mochi => Some(&companion::DEMO_MOCHI_STEPS),
                    Scenario::Reveal => Some(&reveal::DEMO_REVEAL_STEPS),
                    Scenario::Focus => Some(&focus::DEMO_FOCUS_STEPS),
                    Scenario::Bento => Some(&bento::DEMO_BENTO_STEPS),
                    Scenario::BentoMeasure => Some(&bento::DEMO_BENTO_MEASURE_STEPS),
                    Scenario::Hud => Some(&DEMO_HUD_STEPS),
                    Scenario::Lyrics => Some(&media::DEMO_LYRICS_STEPS),
                    _ => None,
                };
                if let Some(steps) = timeline {
                    for &(at_ms, step) in steps {
                        let due = start + Duration::from_millis(at_ms);
                        if due >= end {
                            break;
                        }
                        let wait = due.saturating_duration_since(Instant::now());
                        if let Wait::Signaled | Wait::Failed = s.wait(Some(wait.as_millis() as u32))
                        {
                            return;
                        }
                        post_event(match scenario {
                            Scenario::Media | Scenario::Lyrics => AppEvent::DemoMedia(step),
                            Scenario::Mic
                            | Scenario::Tools
                            | Scenario::Capture
                            | Scenario::Record
                            | Scenario::Hud => AppEvent::DemoSystem(step),
                            Scenario::Widgets => AppEvent::DemoWidgets(step),
                            Scenario::Clipboard | Scenario::Shelf | Scenario::Reminders => {
                                AppEvent::DemoData(step)
                            }
                            Scenario::Game => AppEvent::DemoGame(step),
                            Scenario::Pins | Scenario::Showcase | Scenario::Spacing => {
                                AppEvent::DemoPins(step)
                            }
                            Scenario::Web => AppEvent::DemoWeb(step),
                            Scenario::Creator => AppEvent::DemoCreator(step),
                            Scenario::Deck
                            | Scenario::Remote
                            | Scenario::DeckOn
                            | Scenario::DeckOffer
                            | Scenario::Pairing
                            | Scenario::Launcher
                            | Scenario::DeckCycle
                            | Scenario::DeckShow
                            | Scenario::Mirror
                            | Scenario::Agents
                            | Scenario::Taskbar
                            | Scenario::DockMenu
                            | Scenario::DockPanels
                            | Scenario::WidgetGlass
                            | Scenario::Wallpaper
                            | Scenario::Permission
                            | Scenario::Fix => AppEvent::DemoPhase8(step),
                            Scenario::Settings => AppEvent::DemoSettings(step),
                            Scenario::Mochi => AppEvent::DemoMochi(step),
                            Scenario::Reveal => AppEvent::DemoReveal(step),
                            Scenario::Focus => AppEvent::DemoFocus(step),
                            Scenario::Bento | Scenario::BentoMeasure => AppEvent::DemoBento(step),
                            _ => AppEvent::Demo { expand: step == 1 },
                        });
                    }
                    let wait = end.saturating_duration_since(Instant::now());
                    if let Wait::Signaled | Wait::Failed = s.wait(Some(wait.as_millis() as u32)) {
                        return;
                    }
                    post_event(AppEvent::Quit(0));
                    return;
                }
                let mut next = [
                    start,
                    start + DEMO_THEME_PERIOD,
                    start + DEMO_TAB_PERIOD,
                    start + DEMO_MODE_PERIOD,
                ];
                let periods = [
                    DEMO_PERIOD,
                    DEMO_THEME_PERIOD,
                    DEMO_TAB_PERIOD,
                    DEMO_MODE_PERIOD,
                ];
                let mut expand = true;
                loop {
                    let now = Instant::now();
                    if now >= end {
                        break;
                    }
                    for (i, due) in next.iter_mut().enumerate() {
                        if now < *due || (i > 0 && !themes) {
                            continue;
                        }
                        *due += periods[i];
                        match i {
                            0 => {
                                post_event(AppEvent::Demo { expand });
                                expand = !expand;
                            }
                            1 => {
                                post_event(AppEvent::DemoTheme);
                            }
                            2 => {
                                post_event(AppEvent::DemoTab);
                            }
                            _ => {
                                post_event(AppEvent::DemoMode);
                            }
                        }
                    }
                    let soonest = next
                        .iter()
                        .take(if themes { 4 } else { 1 })
                        .min()
                        .copied()
                        .unwrap_or(end)
                        .min(end);
                    let wait = soonest.saturating_duration_since(Instant::now());
                    if let Wait::Signaled | Wait::Failed = s.wait(Some(wait.as_millis() as u32)) {
                        return;
                    }
                }
                post_event(AppEvent::Quit(0));
            })
            .map_err(|_| platform::spawn_error())?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A pointer drag on a Music-view control.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// Scrubber: the previewed fraction (the seek is sent on release).
    Scrub(f32),
    /// Volume bar: every move sets the volume.
    Volume,
    /// Controls-view slider 0 (brightness) or 1 (volume).
    Slider(usize),
}

/// Pointer-free stand-in for a message that arrived while a handler was running (docs/RULES.md
/// §6). WM_DPICHANGED's lParam points at a RECT and WM_SETTINGCHANGE's / WM_POWERBROADCAST's at
/// sender-owned data, so they are replayed as "re-anchor" / "re-read system state"; the other
/// messages carry plain values and are replayed unchanged.
fn substitute_for(msg: u32, wparam: usize, lparam: isize) -> (u32, usize, isize) {
    match msg {
        WM_DPICHANGED | WM_DISPLAYCHANGE => (WM_APP_RELAYOUT, 0, 0),
        WM_SETTINGCHANGE | WM_POWERBROADCAST => (WM_APP_SYSCHANGE, 0, 0),
        _ => (msg, wparam, lparam),
    }
}

/// `tray::created_message`, set before the windows are used (0: none).
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

fn is_taskbar_created(msg: u32) -> bool {
    msg != 0 && msg == TASKBAR_CREATED_MSG.load(Relaxed)
}

/// Field order is drop order (ARCHITECTURE §4 rule 5): threads, then OS registrations, then
/// content and scene visuals and brushes, the D2D factory and the compositor, then the windows.
pub struct App {
    demo: Option<Demo>,
    /// Web drawer host objects (Cold tier); closed in `Drop` before anything else.
    web: web::WebHost,
    /// The text input thread (only while a field is being edited).
    text_input: Option<platform::textinput::TextInput>,
    /// OS registrations on the proxy, released before the windows.
    clip_listener: Option<platform::clipread::Listener>,
    /// Busy reads of the current clipboard change so far (bounded by `CLIP_RETRIES`).
    clip_retries: u8,
    drop_target: Option<platform::dragdrop::Registration>,
    /// Modules own on-demand threads (loopback), so they go before the worker and the clock.
    modules: Registry,
    clock: FrameClock,
    worker: Worker,
    _foreground: Option<ForegroundHook>,
    _power: Option<PowerNotify>,
    /// Display state and session lock / unlock, for screen time (Remote Phase 5B).
    _display: Option<PowerNotify>,
    _session: Option<SessionNotify>,
    card_keys: Option<CardKeys>,
    hotkeys: Hotkeys,
    _tray: Tray,
    content: Content,
    scene: Scene,
    /// Warm tier: set only while artwork, a badge or thumbnails are shown (render/artwork.rs);
    /// parked below in between. Dropped after the content brushes that show it, before the
    /// compositor.
    artwork: Option<Artwork>,
    /// The graphics device of a session that ended, without surfaces. Kept because every
    /// create/release cycle of a composition graphics device leaves a thread, an event and an
    /// I/O completion port behind in the process; not kept for a resting session
    /// (`release_artwork`). Measured.
    artwork_parked: Option<Artwork>,
    /// Desktop clocks: exists only while one is enabled. Dropped before the compositor and
    /// before its window.
    widgets: Option<WidgetLayer>,
    /// Pilox's own taskbar (Cold: only while it is on); dropped before the compositor.
    dock: Option<taskbar::Dock>,
    /// The owner's wallpaper: a video's thread lives here.
    wall: wallpaper::WallpaperState,
    /// The Settings window and its content (Cold: only while it is open; Step 5a).
    settings_win: Option<settings_win::SettingsWin>,
    shaper: TextShaper,
    _paths: OutlinePaths,
    _d2d: ID2D1Factory1,
    _core: Core,
    proxy: Window,
    surface: Window,
    /// Hosts the widget layer; hidden while no clock is enabled.
    widget_win: Window,

    opts: Options,
    settings: Settings,
    layout: Layout,
    mode: Mode,
    theme: usize,
    /// The primary button is down on the island.
    pressed: bool,
    sys: SystemState,
    island: Island,
    state: IslandState,
    hover: Hover,
    shown: bool,
    animating: bool,
    qpc_freq: f64,
    anim_start: i64,
    last_tick: i64,
    stats: FrameStats,
    /// Kind of the event being handled (slow-frame diagnostic).
    last_event: &'static str,
    settled: Option<FrameStats>,
    tick_error: Option<HRESULT>,
    /// The card hotkeys are re-registered on every expand; a conflict is logged once.
    card_keys_warned: bool,
    /// Capture affinity and monitor choice last applied (None = not yet).
    applied_capture: Option<bool>,
    applied_monitor: Option<monitor::MonitorPick>,
    /// The current session's decoded artwork (96 px) and badge, kept while the session lasts
    /// so resting artwork returns without a decode; `*_dirty`: not yet on a surface.
    art_pixels: Option<Vec<u8>>,
    badge_pixels: Option<Box<Badge>>,
    art_dirty: bool,
    badge_dirty: bool,
    /// The paused session's surfaces were given back (media::rest_decision).
    art_resting: bool,
    /// The one-shot rest timer is armed.
    rest_timer: bool,
    /// The artwork / badge surface is shown; the device lives while either is.
    art_live: bool,
    badge_live: bool,
    art_accent: Option<(u8, u8, u8)>,
    device_requested: bool,
    /// The 1 Hz scrubber timer is armed / the scrubber is live (logged on change).
    scrub_timer: bool,
    scrub_on: bool,
    /// A live lyric line shows in the pill (Step 8b): widens it and holds the reveal.
    lyric_engaged: bool,
    /// Pointer drag in progress (pointer captured).
    drag: Option<Drag>,
    /// Default render endpoint volume; None while there is no render endpoint.
    volume: Option<VolumeState>,
    /// Time the current Alert stays up (media 3 s, HUD 1.6 s, toast 4 s).
    alert_ms: u32,
    /// System battery; None without a battery.
    battery: Option<system::Battery>,
    /// The 1 Hz call-timer label timer is armed.
    call_timer: bool,
    /// The late modules (HUD, mic, notifications) have been started.
    late_started: bool,
    /// Work area the widget layer covers (physical pixels) and its DIP scale.
    widget_area: Layout,
    widget_editing: bool,
    /// The cell the menu edits: the one last touched.
    widget_active: CellId,
    widget_drag: Option<widgets::WidgetDrag>,
    /// The layer's hit proxy (Step 7a): exists only while an unlocked cell is shown, edit mode
    /// is on or a drag runs.
    widget_hit_win: Option<Window>,
    /// The hit plan last applied to it (region writes happen only when it changes).
    widget_hit: Option<widgets::HitPlan>,
    /// The owner's clocks and widgets, set aside while a demo plays with its own.
    widget_saved: Option<(Vec<TextClock>, Vec<Widget>)>,
    /// The Bento cards' sheets, pending clicks and sliders (Step 10a).
    bento: bento::BentoState,
    /// Untimed reminders, weather, photo and PC-stats data of the widgets.
    wdata: cells::WidgetData,
    /// Game strip, smart hiding and the telemetry sampler.
    game: game::GameState,
    /// Audio Visualizer capture (Cold: only while its card is pinned and seen, media plays and
    /// the speakers are not muted).
    viz: Option<crate::modules::widgets::visualizer::Capture>,
    /// Tags the current capture thread's events.
    viz_gen: u32,
    /// The capture stopped on its own: no new thread until the playback status changes.
    viz_failed: bool,
    /// The running capture reported silence (cleared by its next levels or a new capture).
    viz_silent: bool,
    /// `--scenario bento`: the card's state and levels held in memory (no capture meanwhile).
    viz_demo: Option<(
        crate::render::bento::AudioState,
        [u8; crate::modules::widgets::visualizer::COLUMNS],
    )>,
    /// The Widgets tab shows the reminder field.
    widgets_remind: bool,
    /// Which field the text input edits.
    input_for: Option<data::InputFor>,
    remind_edit: crate::edit::Edit,
    /// Feedback under the reminder field ("Add a time: …"); empty shows the next due time.
    remind_hint: String,
    /// Clipboard and shelf thumbnails on the Warm device (panel-only).
    thumbs: data::Thumbs,
    /// The window that had the focus when the search field opened (the paste target).
    prev_foreground: isize,
    /// A press on a shelf item (visible index, card-local point): a drag past 4 DIP drags it out.
    shelf_press: Option<(usize, (f32, f32))>,
    /// A file drag is over the island: the proxy region is the whole expanded outline.
    region_full: bool,
    /// Auto-hide (Step 7e): tucked or revealed, and the dwell arm on the tucked strip.
    reveal: intent::reveal::Reveal,
    dwell: intent::reveal::Dwell,
    /// The strip (or empty) region last set on the proxy; None while the outline is.
    strip_applied: Option<[i32; 4]>,
    /// Recording and the focus sprint as last seen: their start is a peek.
    reveal_started: (bool, bool),
    /// The open menu is a right-clicked cell's (its commands edit that cell).
    menu_flat: bool,
    /// The World Time card's "+ ADD" pill was clicked: its list opens after the button-up.
    world_picker: bool,
    /// The add-site field's text.
    site_edit: crate::edit::Edit,
    /// The REC / LIVE one-shot is armed.
    rec_timer: bool,
    /// The process (tree) of the agent whose "needs" alert shows: a click focuses it.
    agent_alert: Option<u32>,
    /// The permission request the island's card shows (Step 8); one at a time.
    pending_ask: Option<agents::PendingAsk>,
    /// The calendar event on the card, while it shows (app/calendar.rs).
    event_card: Option<crate::modules::calendar::Event>,
    /// A short result shown in the Settings window's note line (export, import, reset, a
    /// refused field); kept while the window is closed, since export and import finish on T2.
    settings_note: Option<String>,
    /// The field that replaces a raw settings key, while open, and its text.
    field: Option<more::Field>,
    field_edit: crate::edit::Edit,
    /// A refused chat address, shown in the Stream tab's hint line.
    stream_note: Option<String>,
    /// The Run value starts this exe (Settings page 2).
    autostart_on: bool,
    /// The next first-run tip.
    tip: usize,
    /// What the user still has to be told (more.rs `notice`).
    notices: Vec<&'static str>,
    /// The pointer is on Mochi's slot (the happy look).
    /// The running lens of the real glass (app/glass.rs).
    lens: Option<glass::LensState>,
    /// Counts lenses, so an event of one that is gone is told apart.
    lens_id: u32,
    /// The capture items the lenses use, one per monitor (app/glass.rs caps them).
    lens_items: Vec<platform::mirror::CachedItem>,
    /// The grace timer runs: the island tucked away.
    lens_leaving: bool,
    /// When a lens last failed (now_ms).
    lens_failed: Option<u64>,
    /// The Clear widgets' glass while one can be seen (app/panes.rs), what it captures (kept
    /// for the next time), and when it last failed.
    panes: Option<panes::PanesState>,
    /// The glass that is fading out, until its timer ends it.
    panes_out: Option<platform::panes::Panes>,
    panes_item: Option<platform::mirror::CachedItem>,
    panes_failed: Option<u64>,
    /// The pointer over the island, window px.
    lens_pointer: Option<(f32, f32)>,
    /// `--lens-still`: the kept frame is taken, captures may see the island.
    lens_still: bool,
    mochi_hover: bool,
    /// A click on Mochi: the loved pose for a moment (`TIMER_MOCHI`).
    mochi_poked: bool,
    /// What just happened, for a few seconds (`TIMER_MOCHI`).
    mochi_moment: Option<crate::render::mochi::Moment>,
    /// Nobody touched the PC for a while, and it is late: read once a minute with the clock.
    mochi_away: bool,
    mochi_late: bool,
    /// The hover-open timer fired while the pointer was on Mochi; it re-arms when it moves off.
    mochi_open_deferred: bool,
    /// An agent finished since the owner last looked at the pill (Mochi stays excited).
    agent_done_unseen: bool,
    /// The last mood logged.
    mochi_mood: Option<crate::render::mochi::Mood>,
    /// Edge in pixels of Mochi's face surfaces on the graphics device (0: none). While set, the
    /// device stays.
    mochi_px: u32,
    /// Edge asked of T2 and not answered yet (0: none).
    mochi_decoding: u32,
    /// Decoded faces waiting for the graphics device (`mochi::COUNT` images).
    mochi_pending: Option<(u32, Vec<Vec<u8>>)>,
    /// The Focus countdown's next-second one-shot is armed.
    focus_label_timer: bool,
}

impl App {
    pub fn create(opts: Options) -> Result<Box<Self>> {
        let settings = Settings::default();
        let layout = monitor::current_layout(settings.monitor_pick(), opts.offset_x_dip);
        let (surface, proxy) = window::create_windows::<App>(&layout)?;
        let widget_win = window::create_widget_window::<App>()?;
        let widget_area = monitor::work_layout(settings.monitor_pick());
        event::set_target(surface.raw(), platform::qpc_now());
        // Settings load on T2 while the visual tree is built; windows are shown once they are
        // applied (or after SHOW_TIMEOUT_MS), so the defaults never flash.
        let worker = Worker::start(opts.media_source.clone(), opts.data_dir.clone())?;
        worker.send(Job::LoadSettings);
        worker.send(Job::AudioOpen);

        card::set_notifications(platform::has_package_identity());
        let core = Core::new(&surface)?;
        let d2d = shape::factory()?;
        let paths = OutlinePaths::new(&d2d)?;
        let window_px = (layout.width as f32, layout.height as f32);
        let mut scene = Scene::new(&core, &paths, window_px)?;
        scene.set_window_size(window_px, layout.scale)?;
        let shaper = TextShaper::new(&d2d)?;
        let content_parent = scene.content_parent()?;
        let overlay = scene.overlay_parent()?;
        let content = Content::new(&core.compositor, &content_parent, &overlay, &scene.roles)?;
        let sys = system::query();
        let mut island = Island::new(IslandState::Compact, Tab::Music);
        // Auto-hide is the default: the first frame is already tucked (settings that say
        // otherwise snap it back before the windows show).
        island.snap_tucked(intent::reveal::Reveal::default().tucked());
        if opts.demo.is_some() {
            island.freeze_tuck(opts.tuck_freeze);
            // A test never presses the owner's media keys (the media fallback).
            crate::platform::input::set_scripted();
        }
        let mut modules = Registry::new(settings.lyrics, opts.sink.clone());
        if opts.log_lyrics {
            modules.media.set_log_lyrics(true);
            // The worker creates (truncates) the log now, not at the first song.
            worker.send(Job::LyricsLog(format!(
                "pilox lyrics log pid={}",
                std::process::id()
            )));
        }
        island.set_reduce_motion(!sys.animations);
        scene.set_motion(sys.animations);

        let clock = FrameClock::start(surface.raw())?;
        TASKBAR_CREATED_MSG.store(tray::created_message(), Relaxed);
        let tray = Tray::add(&proxy, WM_APP_TRAY);
        // Registered once the settings say so (`hotkeys_sync`).
        let hotkeys = Hotkeys::new(&proxy);
        let power = match PowerNotify::register(&proxy) {
            Ok(p) => Some(p),
            Err(e) => {
                log!("power notification unavailable: {:?}", e.code());
                None
            }
        };
        let display = PowerNotify::display(&proxy)
            .map_err(|e| log!("display state notification unavailable: {:?}", e.code()))
            .ok();
        let session = SessionNotify::register(&proxy)
            .map_err(|e| log!("session notification unavailable: {:?}", e.code()))
            .ok();
        let foreground = ForegroundHook::install(&proxy, WM_APP_TOPMOST);
        if foreground.is_none() {
            log!("foreground hook unavailable");
        }
        let demo = match opts.demo {
            Some(s) => Some(Demo::start(s, opts.scenario)?),
            None => None,
        };

        let mut app = Box::new(Self {
            demo,
            web: web::WebHost::default(),
            text_input: None,
            clip_listener: None,
            clip_retries: 0,
            drop_target: None,
            modules,
            clock,
            worker,
            _foreground: foreground,
            _power: power,
            _display: display,
            _session: session,
            card_keys: None,
            hotkeys,
            _tray: tray,
            content,
            scene,
            artwork: None,
            artwork_parked: None,
            dock: None,
            wall: wallpaper::WallpaperState::default(),
            settings_win: None,
            widgets: None,
            shaper,
            _paths: paths,
            _d2d: d2d,
            _core: core,
            proxy,
            surface,
            widget_win,
            opts,
            settings,
            layout,
            mode: Mode::Notch,
            theme: 0,
            pressed: false,
            sys,
            island,
            state: IslandState::Compact,
            hover: Hover::default(),
            shown: false,
            animating: false,
            qpc_freq: platform::qpc_frequency() as f64,
            anim_start: 0,
            last_tick: 0,
            stats: FrameStats::ZERO,
            last_event: "",
            settled: None,
            tick_error: None,
            card_keys_warned: false,
            applied_capture: None,
            applied_monitor: None,
            art_pixels: None,
            badge_pixels: None,
            art_dirty: false,
            badge_dirty: false,
            art_resting: false,
            rest_timer: false,
            art_live: false,
            badge_live: false,
            art_accent: None,
            device_requested: false,
            scrub_timer: false,
            scrub_on: false,
            lyric_engaged: false,
            drag: None,
            volume: None,
            alert_ms: intent::ALERT_TTL_MS,
            battery: system::battery(),
            call_timer: false,
            late_started: false,
            widget_area,
            widget_editing: false,
            widget_active: CellId::Clock(0),
            widget_drag: None,
            widget_hit_win: None,
            widget_hit: None,
            widget_saved: None,
            bento: bento::BentoState::default(),
            wdata: cells::WidgetData::new(),
            game: game::GameState::default(),
            viz: None,
            viz_gen: 0,
            viz_failed: false,
            viz_silent: false,
            viz_demo: None,
            widgets_remind: false,
            input_for: None,
            remind_edit: crate::edit::Edit::default(),
            remind_hint: String::new(),
            thumbs: data::Thumbs::default(),
            prev_foreground: 0,
            shelf_press: None,
            region_full: false,
            reveal: intent::reveal::Reveal::default(),
            dwell: intent::reveal::Dwell::default(),
            strip_applied: None,
            reveal_started: (false, false),
            menu_flat: false,
            world_picker: false,
            site_edit: crate::edit::Edit::default(),
            rec_timer: false,
            agent_alert: None,
            pending_ask: None,
            event_card: None,
            settings_note: None,
            field: None,
            field_edit: crate::edit::Edit::default(),
            stream_note: None,
            autostart_on: false,
            tip: 0,
            notices: Vec::new(),
            lens: None,
            lens_id: 0,
            lens_items: Vec::new(),
            lens_leaving: false,
            lens_failed: None,
            panes: None,
            panes_out: None,
            panes_item: None,
            panes_failed: None,
            lens_pointer: None,
            lens_still: false,
            mochi_hover: false,
            mochi_poked: false,
            mochi_moment: None,
            mochi_away: false,
            mochi_late: false,
            mochi_open_deferred: false,
            agent_done_unseen: false,
            mochi_mood: None,
            mochi_px: 0,
            mochi_decoding: 0,
            mochi_pending: None,
            focus_label_timer: false,
        });
        app.screen_start();
        app.scene.build_noise(&app._d2d)?;
        app.content.rebuild(&app.shaper, layout.scale)?;
        artwork::set_badge_scale(layout.scale);
        app.prebuild_materials()?;
        app.apply_settings(false)?;
        app.refresh_clock();
        app.draw(|c, s| c.media.set_track(s, None));
        app.render_frame();
        if !window::set_timer(&app.proxy, TIMER_SHOW, SHOW_TIMEOUT_MS) {
            app.show();
        }
        log!(
            "window x={} y={} w={} h={} dpi={} demo={:?} scenario={:?}",
            layout.x,
            layout.y,
            layout.width,
            layout.height,
            layout.dpi(),
            app.opts.demo,
            app.opts.scenario
        );
        Ok(app)
    }

    /// Runs the message loop until Quit; returns the exit code. Dropping the app afterwards
    /// joins every thread and releases every OS object.
    pub fn run(self: Box<Self>) -> i32 {
        // Measured: with T0 at normal priority a posted tick waited up to 14 ms while other
        // applications were busy, with no Pilox handler running.
        if !platform::raise_current_thread(platform::FrameThread::Ui) {
            log!("ui: thread priority not raised");
        }
        let (code, app) = window::run_attached(self, |a| [&a.surface, &a.proxy, &a.widget_win]);
        event::drain_pending();
        drop(app);
        code
    }

    /// Every glass theme's effect brush, built once at startup so a theme switch never compiles
    /// an effect graph (which would stall a frame) and the soak sees no lazy growth.
    fn prebuild_materials(&mut self) -> Result<()> {
        if !self.sys.backdrop {
            // No theme shows glass here.
            return Ok(());
        }
        for i in 0..THEMES.len() {
            self.scene.set_theme(i, true, false)?;
        }
        Ok(())
    }

    fn show(&mut self) {
        window::kill_timer(&self.proxy, TIMER_SHOW);
        if self.shown {
            return;
        }
        self.shown = true;
        if card::notifications() {
            // Windows answers seconds after the start: until then the tab says that it waits.
            self.refresh_notifications();
        }
        window::show(&self.surface, &self.proxy, &self.layout);
        // The media session list (and with it any artwork decode) starts only once the first
        // frame is on screen, so a session present at start-up does not add to that frame.
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules.each_early(|m| {
            if let Err(e) = m.start(&ctx) {
                log!("module {:?} failed to start: {:?}", m.id(), e.code());
            }
        });
        if !window::set_timer(&self.proxy, TIMER_LATE_START, LATE_START_MS) {
            self.late_start();
        }
        match self.opts.view {
            // Startup ends at rest in compact, like a collapse: the start-up pages (settings,
            // material compilation, the media manager's marshalling code) are trimmed 5 s later.
            View::Compact => {
                window::set_timer(&self.proxy, TIMER_TRIM, TRIM_DELAY_MS);
            }
            View::Music => self.apply_intent(Intent::ToggleOpen),
            View::Settings => self.settings_open(),
            View::SettingsDesktop => {
                self.settings_open_tab(crate::render::settings_view::Category::Desktop);
            }
            View::SettingsCalls => {
                self.settings_open_tab(crate::render::settings_view::Category::Calls);
            }
            View::Calendar => self.event_sample(),
            View::Headphones => self.on_headphones("WH-1000XM5", Some(80)),
            View::Controls
            | View::Notifications
            | View::Clipboard
            | View::Shelf
            | View::Reminders
            | View::Web
            | View::Stream
            | View::Agents
            | View::Focus
            | View::Deck => {
                self.select_tab(match self.opts.view {
                    View::Agents => Tab::Agents,
                    View::Deck => Tab::Deck,
                    View::Focus => Tab::Focus,
                    View::Controls => Tab::Controls,
                    View::Notifications => Tab::Notifications,
                    View::Clipboard => Tab::Clipboard,
                    View::Shelf => Tab::Shelf,
                    View::Reminders => Tab::Widgets,
                    View::Web => Tab::Web,
                    _ => Tab::Stream,
                });
                self.apply_intent(Intent::ToggleOpen);
            }
        }
        self.hover_test();
        if self.opts.view == View::Reminders && platform::instance::test() {
            self.event_sample();
        }
        if self.opts.drop_zones {
            self.modules.shelf.dragging = true;
            self.draw_shelf();
        }
        if self.opts.view == View::Agents && platform::instance::test() {
            self.demo_usage();
        }
    }

    /// Starts the modules whose listeners wait for the start-up trim (once).
    fn late_start(&mut self) {
        // Without an entrance (reduced motion) nothing settles: the widgets' glass starts here.
        self.panes_sync();
        if self.late_started {
            return;
        }
        self.late_started = true;
        self.data_start();
        // An FPS session left by a crash is stopped (whether one can start is probed when the
        // Settings view first opens, or when the strip starts).
        self.worker.send(Job::EtwCleanup);
        // obs-websocket: nothing happens unless settings.json enables it.
        self.creator_configure();
        self.calendar_configure();
        self.agents_configure();
        self.taskbar_start();
        self.full_screen_watch(true);
        self.wallpaper_start();
        self.autostart_read();
        self.first_run();
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules.each_late(|m| {
            if let Err(e) = m.start(&ctx) {
                log!("module {:?} failed to start: {:?}", m.id(), e.code());
            }
        });
    }

    /// Applies `self.settings` to the scene and windows. `persist` writes settings.json.
    fn apply_settings(&mut self, persist: bool) -> Result<()> {
        let t0 = platform::qpc_now();
        self.theme = self.settings.theme_index();
        if self.mode != self.settings.mode() {
            self.mode = self.settings.mode();
            self.scene.set_mode(self.mode)?;
            self.island.invalidate_region();
        }
        // Reduce motion (Settings) acts like Windows animations off; the setters are cheap.
        let motion = self.motion_on();
        self.island.set_reduce_motion(!motion);
        self.scene.set_motion(motion);
        // Cross-fade only once the island is on screen and animations are on.
        let animate = self.shown && motion;
        self.scene.set_high_contrast(self.sys.high_contrast);
        self.scene.set_theme(self.theme, self.glass_on(), animate)?;
        self.settings_retheme();
        self.update_media_colours();
        self.modules
            .media
            .set_lyric_offset(self.settings.lyric_offset_ms);
        self.widget_accent_changed();
        self.content.agents.set_accent(THEMES[self.theme].accent)?;
        // Display affinity and placement are DWM / monitor calls: only when they change, so a
        // theme switch in the middle of an animation stays cheap.
        let exclude = self.surface_excluded();
        if self.applied_capture != Some(exclude) {
            match window::set_capture_excluded(&self.surface, exclude) {
                Ok(()) => self.applied_capture = Some(exclude),
                Err(e) => log!("SetWindowDisplayAffinity failed: {:?}", e.code()),
            }
        }
        self.hotkeys_sync();
        let pick = self.settings.monitor_pick();
        if self.applied_monitor != Some(pick) {
            self.applied_monitor = Some(pick);
            self.relayout();
        }
        self.settings_refresh();
        self.mochi_sync();
        // Theme and lyric offset changes from the tray, Settings or a phone reach the phones.
        self.deck_publish(false);
        self.render_frame();
        if persist {
            self.worker.send(Job::SaveSettings(self.settings.to_json()));
        }
        let ms = (platform::qpc_now() - t0) as f64 * 1000.0 / self.qpc_freq;
        if ms > SLOW_APPLY_MS {
            log!("apply_settings took {ms:.2} ms");
        }
        Ok(())
    }

    /// Feeds one intent through the pure state machine and carries out its decision.
    fn apply_intent(&mut self, intent: Intent) {
        let d: Decision = intent::decide(self.state, self.hover, intent);
        self.hover = d.hover;
        for (op, id, ms) in [
            (d.open, TIMER_OPEN, intent::OPEN_DELAY_MS),
            (d.close, TIMER_CLOSE, intent::CLOSE_DELAY_MS),
        ] {
            match op {
                TimerOp::Keep => {}
                TimerOp::Arm => {
                    if !window::set_timer(&self.proxy, id, ms) {
                        log!("SetTimer {id} failed");
                    }
                }
                TimerOp::Cancel => window::kill_timer(&self.proxy, id),
            }
        }
        self.set_state(d.state);
        // A pending permission card comes back whenever the island returns to rest.
        if self.hover.held
            && intent != Intent::Alert
            && matches!(self.state, IslandState::Compact | IslandState::Peek)
        {
            self.apply_intent(Intent::Alert);
        }
        if self.hover.held && agents::no_card(self.state) {
            self.answer_ask(crate::modules::agents::hook::AskDecision::Dismiss);
        }
        if self.modules.reminders.waits && self.reminder_room() {
            self.reminder_due();
        }
    }

    fn set_state(&mut self, next: IslandState) {
        if next == self.state {
            return;
        }
        let prev = self.state;
        self.state = next;
        if prev == IslandState::Alert {
            self.modules.reminders.interrupted();
        }
        self.hover_at(None, false);
        if next == IslandState::Hidden {
            window::hide(&self.surface, &self.proxy);
            window::kill_timer(&self.proxy, TIMER_CLOCK);
        } else if prev == IslandState::Hidden {
            window::show(&self.surface, &self.proxy, &self.layout);
            self.refresh_clock();
        }
        if next == IslandState::Hidden || prev == IslandState::Hidden {
            // The phone's Hide Island chip follows Ctrl+Alt+H, game mode and its own taps.
            self.deck_publish(false);
        }
        if next == IslandState::Compact {
            self.notice_soon();
        }
        // Tab hotkeys exist only while the card is open.
        if next == IslandState::Expanded && self.settings.global_hotkeys {
            let keys = CardKeys::register(&self.proxy);
            if !keys.all_registered() && !self.card_keys_warned {
                self.card_keys_warned = true;
                log!("Ctrl+Alt+Left/Right not (fully) registered: in use by another app");
            }
            self.card_keys = Some(keys);
        } else {
            self.card_keys = None;
            let _ = self.content.set_hovered(None, false, (0.0, 0.0));
        }
        // Collapse trim: armed when the island comes back to rest, cancelled when it opens.
        match next {
            IslandState::Compact if prev != IslandState::Alert => {
                window::set_timer(&self.proxy, TIMER_TRIM, TRIM_DELAY_MS);
            }
            IslandState::Expanded | IslandState::Hidden | IslandState::Drawer => {
                window::kill_timer(&self.proxy, TIMER_TRIM);
            }
            _ => {}
        }
        if next == IslandState::Alert {
            // An alert's content replaces the strip's line (or the header) in the shared fade.
            self.content.alert_game = false;
            self.content.alert_drawer = false;
            if self.hover.held {
                // The permission card waits for the owner: no ttl.
                window::kill_timer(&self.proxy, TIMER_ALERT);
            } else {
                // Another alert's content takes the shape the answered card faded out in.
                self.content.alert_agent = self.event_card.is_some();
                window::set_timer(&self.proxy, TIMER_ALERT, self.alert_ms);
            }
            self.reveal_peek();
        } else {
            self.event_card = None;
            window::kill_timer(&self.proxy, TIMER_ALERT);
        }
        if next == IslandState::Drawer {
            // The header keeps the fade until another alert content takes it, so it fades out
            // itself when the drawer closes.
            self.content.alert_drawer = true;
            self.content.alert_agent = false;
        }
        if next == IslandState::GameStrip || prev == IslandState::GameStrip {
            let strip = next == IslandState::GameStrip;
            if strip {
                self.content.alert_game = true;
                self.content.alert_drawer = false;
                self.content.alert_agent = false;
            }
            if let Err(e) = self.content.media.set_in_strip(strip) {
                log!("strip: {:?}", e.code());
            }
        }
        if next != IslandState::Expanded {
            self.end_drag();
        }
        let controls_was = prev == IslandState::Expanded && self.island.tab() == Tab::Controls;
        self.fit_pill();
        self.island.retarget(next);
        self.start_animation();
        self.media_view_changed();
        self.system_view_changed(controls_was);
        self.data_view_changed();
        self.web_state_changed(prev, next);
        self.creator_view_changed();
        self.focus_view_changed();
        self.phase8_view_changed();
        self.mochi_sync();
    }

    fn start_animation(&mut self) {
        if !self.animating {
            self.animating = true;
            let now = platform::qpc_now();
            self.anim_start = now;
            self.last_tick = now;
            self.stats = FrameStats::ZERO;
            self.clock.take_wake_gap();
        }
        self.clock.start_animating();
    }

    fn select_tab(&mut self, tab: Tab) {
        let controls_was =
            self.state == IslandState::Expanded && self.island.tab() == Tab::Controls;
        if self.island.set_tab(tab) {
            self.hover_at(None, false);
            if let Err(e) = self.content.set_active(tab) {
                log!("tab icons: {:?}", e.code());
            }
            self.start_animation();
            self.media_view_changed();
            self.system_view_changed(controls_was);
            self.data_view_changed();
            self.web_state_changed(self.state, self.state);
            self.creator_view_changed();
            self.focus_view_changed();
            self.phase8_view_changed();
        }
    }

    /// Writes the current spring values to the scene, the content and the hit region. Called
    /// from the tick (and after layout/theme changes). Zero allocation.
    fn render_frame(&mut self) {
        let f = self.island.frame(self.mode, &self.layout);
        // First: the lens draws while the rest of the frame is written, so both reach the same
        // refresh.
        self.lens_frame(&f);
        if let Err(e) = self.scene.apply(&f) {
            self.tick_error = Some(e.code());
        }
        if let Err(e) = self.content.apply(&f) {
            self.tick_error = Some(e.code());
        }
        if self.reveal_region().is_some() {
            return;
        }
        let mut pts = [POINT::default(); REGION_POINTS];
        let rf = if self.region_full {
            self.island.rest_frame(self.mode, &self.layout)
        } else {
            f
        };
        // Mochi's feet hang below the pill: its body joins the region while it takes the
        // pointer, and leaves it with the card, an alert, the strip, the drawer or the switch.
        let mochi = intent::mochi_takes_pointer(self.state, self.content.mochi.is_some())
            .then(|| crate::render::mochi::hit_rect(&rf));
        // A floating island revealed from the edge strip keeps the gap above it in the region,
        // so moving down from the strip onto the pill is not a leave.
        let bridge = (self.mode == Mode::Floating
            && self.reveal.mode != intent::reveal::IslandVisibility::Always)
            .then(|| {
                let s = reveal::strip_rect(self.layout.width, self.layout.scale);
                [s[0], 0, s[2], rf.y0.round() as i32 + 1]
            });
        let extra = match (mochi, bridge) {
            (Some(m), Some(b)) => Some([m[0].min(b[0]), b[1], m[2].max(b[2]), m[3]]),
            (m, b) => m.or(b),
        };
        if let Some(n) = self.island.region_if_changed(&rf, extra, &mut pts) {
            if !window::set_polygon_region(&self.proxy, &pts[..n], extra) {
                self.island.region_failed();
            }
        }
    }

    /// WM_APP_TICK. Zero allocation: reads the clock, steps springs, writes properties on
    /// existing visuals, updates the hit region. Logging happens in WM_APP_SETTLED.
    fn on_tick(&mut self) {
        let posted = self.clock.tick_consumed();
        if !self.animating {
            return;
        }
        let now = platform::qpc_now();
        if now - posted > self.stats.lag_max {
            self.stats.lag_max = now - posted;
        }
        let since = if self.stats.frames == 0 {
            now - self.anim_start
        } else {
            let iv = now - self.last_tick;
            self.stats.interval_sum += iv;
            if iv > self.stats.interval_max {
                self.stats.interval_max = iv;
            }
            iv
        };
        self.stats.frames += 1;
        self.last_tick = now;
        let dt = (since as f64 / self.qpc_freq).clamp(0.0, MAX_DT) as f32;

        let moving = self.island.step(dt);
        self.render_frame();
        let body = platform::qpc_now() - now;
        if body > self.stats.body_max {
            self.stats.body_max = body;
        }
        if !moving {
            self.animating = false;
            self.clock.stop_animating();
            self.stats.duration_ticks = now - self.anim_start;
            self.stats.wake_gap = self.clock.take_wake_gap();
            self.settled = Some(self.stats);
            post_message(self.surface.raw(), WM_APP_SETTLED, 0, 0);
        }
    }

    fn on_settled(&mut self) {
        if let Some(e) = self.tick_error.take() {
            log!("tick: composition write failed {:?}", e);
        }
        // Deferred WebView2 work runs only while nothing animates.
        if !self.animating {
            self.web_settled();
            self.reveal_settled();
            self.panes_sync();
        }
        let Some(s) = self.settled.take() else {
            return;
        };
        let ms = |ticks: i64| ticks as f64 * 1000.0 / self.qpc_freq;
        let intervals = s.frames.saturating_sub(1);
        let mean = if intervals > 0 {
            ms(s.interval_sum) / f64::from(intervals)
        } else {
            0.0
        };
        log!(
            "settle frames={} duration_ms={:.2} mean_ms={:.3} max_ms={:.3}",
            s.frames,
            ms(s.duration_ticks),
            mean,
            ms(s.interval_max)
        );
        if intervals > 0 && ms(s.interval_max) > mean * SLOW_FRAME_FACTOR {
            log!(
                "slow frame: interval_ms={:.3} clock_gap_ms={:.3} pickup_ms={:.3} tick_body_ms={:.3} handler=0x{:04X} {} took_ms={:.3}",
                ms(s.interval_max),
                ms(s.wake_gap),
                ms(s.lag_max),
                ms(s.body_max),
                s.slow_msg,
                s.slow_event,
                ms(s.slow_ticks)
            );
        }
    }

    /// Re-anchors after a monitor, DPI or work-area change; redraws content when the scale
    /// changed.
    fn relayout(&mut self) {
        platform::lens::reconsider();
        self.relayout_widgets();
        self.wallpaper_displays();
        self.dock_relayout();
        let layout = monitor::current_layout(self.settings.monitor_pick(), self.opts.offset_x_dip);
        if layout == self.layout {
            return;
        }
        let rescale = layout.scale != self.layout.scale;
        self.layout = layout;
        if let Err(e) = window::move_both(&self.surface, &self.proxy, &layout) {
            log!("relayout: move failed {:?}", e.code());
        }
        let px = (layout.width as f32, layout.height as f32);
        if let Err(e) = self.scene.set_window_size(px, layout.scale) {
            log!("relayout: resize failed {:?}", e.code());
        }
        if rescale {
            self.rescale_content();
        }
        self.island.invalidate_region();
        self.render_frame();
        self.lens_sync();
        log!(
            "relayout x={} y={} w={} h={} dpi={}",
            layout.x,
            layout.y,
            layout.width,
            layout.height,
            layout.dpi()
        );
    }

    /// Rescales the content after a DPI change (glyphs are vectors: nothing is re-shaped).
    fn rescale_content(&mut self) {
        artwork::set_badge_scale(self.layout.scale);
        let r = self.content.rebuild(&self.shaper, self.layout.scale);
        if let Err(e) = r {
            log!("rescale failed: {:?} {}", e.code(), e.message());
        }
        self.mochi_request_faces();
        self.draw_focus();
        if let Err(e) = self.scene.set_theme(self.theme, self.glass_on(), false) {
            log!("theme: {:?}", e.code());
        }
    }

    /// Runs a content update, logging a failure (content keeps its previous text).
    fn draw(&mut self, f: impl FnOnce(&mut Content, &TextShaper) -> Result<()>) {
        if let Err(e) = f(&mut self.content, &self.shaper) {
            log!("text update failed: {:?}", e.code());
        }
        self.fit_pill();
    }

    /// The pill is as wide as what it shows: called whenever its content changed. Never from
    /// the tick.
    fn fit_pill(&mut self) {
        let c = &self.content;
        let alert = (c.alert_width(), c.alert_height());
        let (rest, lead) = (c.rest_width(), c.lead());
        if self.island.set_fit(rest, alert, lead) {
            self.start_animation();
        }
    }

    /// Updates the clock texts and re-arms the minute timer (only while shown).
    fn refresh_clock(&mut self) {
        let t = time::now();
        // While OBS records or streams, the pill's label is its running time instead.
        let now = (platform::qpc_now() as f64 * 1000.0 / self.qpc_freq) as u64;
        let label =
            crate::modules::creator::pill_label(&self.rec_clock(), &self.modules.creator.live, now);
        // A phone mirroring the screen shows MIRROR (beside REC or LIVE when one runs); then
        // REC / LIVE, then a Focus countdown, then the time.
        let running = if self.modules.deck.mirroring {
            Some(crate::modules::deck::mirror::pill_badge(label.as_deref()))
        } else {
            label.or_else(|| self.focus_pill_label())
        };
        let live = running.is_some();
        let clock = running.unwrap_or_else(|| time::time_string(&t));
        let was = std::mem::replace(&mut self.content.live_label, live);
        self.draw(|c, s| c.set_clock(s, &clock));
        if was != live && self.content.mochi.is_some() {
            // A running time takes the bars' place beside Mochi, or gives it back.
            self.update_media_activity();
        }
        self.mochi_minute(t.wHour);
        if self.state != IslandState::Hidden && !self.island.tuck_settled() {
            window::set_timer(
                &self.proxy,
                TIMER_CLOCK,
                time::ms_to_next_minute(t.wSecond, t.wMilliseconds),
            );
        }
    }

    /// The PC slept or its clock was set: everything that shows a time or waits for one looks
    /// again. Window timers count elapsed time, so a set clock leaves them wrong.
    fn clock_moved(&mut self, why: &str) {
        self.bento_resync(why);
        self.refresh_clock();
        self.calendar_check();
    }

    fn set_theme(&mut self, index: usize, persist: bool) {
        self.settings.set_theme_index(index);
        if let Err(e) = self.apply_settings(persist) {
            log!("theme switch failed: {:?}", e.code());
        }
    }

    fn set_mode(&mut self, mode: Mode, persist: bool) {
        self.settings.set_mode(mode);
        if let Err(e) = self.apply_settings(persist) {
            log!("mode switch failed: {:?}", e.code());
        }
    }

    fn on_system_change(&mut self) {
        if self.shown {
            // A keyboard layout may have come with it.
            self.hotkeys_sync();
        }
        let s = system::query();
        if s == self.sys {
            return;
        }
        let was = self.motion_on();
        self.sys = s;
        let motion_changed = self.motion_on() != was;
        log!(
            "system: transparency={} battery_saver={} remote={} animations={} high_contrast={}",
            s.transparency,
            s.battery_saver,
            s.remote,
            s.animations,
            s.high_contrast
        );
        if motion_changed {
            self.apply_motion();
        }
        if let Err(e) = self.apply_settings(false) {
            log!("system change: {:?}", e.code());
        }
    }

    /// Motion on or off (Windows animations, Settings › Reduce motion): springs, petals.
    fn apply_motion(&mut self) {
        let m = self.motion_on();
        self.island.set_reduce_motion(!m);
        self.scene.set_motion(m);
        self.island.refresh_params();
        self.start_animation();
        self.mochi_sync();
    }

    fn on_event(&mut self, ev: AppEvent) {
        // The visualizer's bands come many times a second and change nothing a phone shows.
        let phone = !matches!(ev, AppEvent::Viz(..) | AppEvent::FpsProbe(_));
        self.on_event_inner(ev);
        if phone {
            // Media, volume, Focus and reminders all arrive as events: Home's view follows
            // them (built only while a phone has Home open, sent only on a change).
            self.deck_publish(false);
        }
        // Media, agents, recording and settings all arrive as events: the mood follows them.
        self.mochi_sync();
    }

    fn on_event_inner(&mut self, ev: AppEvent) {
        match ev {
            AppEvent::DemoSettings(step) => self.demo_settings(step),
            AppEvent::DemoMochi(step) => self.demo_mochi(step),
            AppEvent::DemoReveal(step) => self.demo_reveal(step),
            AppEvent::DemoFocus(step) => self.demo_focus(step),
            AppEvent::WindowsFocus(on) => self.on_windows_focus(on),
            AppEvent::Lens(ev) => self.on_lens(ev),
            AppEvent::Panes(ev) => self.on_panes(ev),
            AppEvent::MochiSprites(px, faces) => self.on_mochi_sprites(px, faces),
            AppEvent::Demo { expand } => {
                let open = self.state == IslandState::Expanded;
                if expand != open {
                    self.apply_intent(Intent::ToggleOpen);
                }
            }
            AppEvent::DemoTheme => self.set_theme((self.theme + 1) % THEMES.len(), false),
            AppEvent::DemoTab => self.select_tab(self.island.tab().step(1)),
            AppEvent::DemoMode => {
                let next = match self.mode {
                    Mode::Notch => Mode::Floating,
                    Mode::Floating => Mode::Notch,
                };
                self.set_mode(next, false);
            }
            AppEvent::DemoMedia(step) => self.demo_media(step),
            AppEvent::Media(ev) => self.on_media(ev),
            AppEvent::Volume(v) => {
                self.on_volume(v);
                self.hud_volume(v);
                self.bento_sheet_refresh();
                // Muting stops the Audio Visualizer's capture; unmuting may start it.
                self.update_visualizer();
            }
            AppEvent::AudioDevices => {
                self.worker.send(Job::AudioOpen);
                let ctx = Ctx {
                    worker: &self.worker,
                };
                self.modules
                    .each(|m| m.on_event(&AppEvent::AudioDevices, &ctx));
                self.bento_devices_changed();
                self.deck_apps_devices();
                self.audio_changed();
            }
            AppEvent::Calendar(events) => self.on_calendar(events),
            AppEvent::HeadphonesOn(name, level) => self.on_headphones(&name, level),
            AppEvent::AudioOutputs(list, current) => {
                self.deck_apps_outputs(&list, current);
                self.bento_outputs(list, current);
            }
            AppEvent::DemoBento(step) => self.demo_bento(step),
            AppEvent::DemoSystem(step) => self.demo_system(step),
            AppEvent::DemoWidgets(step) => self.demo_widgets(step),
            AppEvent::DemoData(step) => self.demo_data(step),
            AppEvent::DemoGame(step) => self.demo_game(step),
            AppEvent::DemoPins(step) => self.demo_pins(step),
            AppEvent::DemoWeb(step) => self.demo_web(step),
            AppEvent::DemoCreator(step) => self.demo_creator(step),
            AppEvent::Web(ev) => self.on_web(ev),
            AppEvent::Creator(ev) => self.on_creator(ev),
            AppEvent::Agents(ev) => self.on_agents(ev),
            AppEvent::Deck(ev) => self.on_deck(ev),
            AppEvent::Taskbar(ev) => self.on_taskbar(ev),
            AppEvent::Wallpaper(ev) => self.on_wallpaper(ev),
            AppEvent::DemoPhase8(step) => self.demo_phase8(step),
            AppEvent::SettingsIo { export, ok } => self.on_settings_io(export, ok),
            AppEvent::SettingsImported(bytes) => self.on_settings_imported(bytes),
            AppEvent::Telemetry(s) => self.on_telemetry(s),
            AppEvent::Viz(gen, frame) => self.on_viz(gen, frame),
            AppEvent::Todos(rows, total) => self.on_todos(rows, total),
            AppEvent::Weather(w) => self.on_weather(w),
            AppEvent::Photo(p) => self.on_photo(p),
            AppEvent::PhotoPicked(p) => self.on_photo_picked(p),
            AppEvent::PhotoFolder(p) => self.on_photo_folder(p),
            AppEvent::FpsProbe(r) => self.on_fps_probe(r),
            AppEvent::Clipboard(ev) => self.on_clip_event(ev),
            AppEvent::Shelf(ev) => self.on_shelf_event(ev),
            AppEvent::Drop(ev) => self.on_drop_event(ev),
            AppEvent::Reminders(ev) => self.on_reminder_event(ev),
            AppEvent::Text(id, ev) => {
                if self.text_input.as_ref().is_some_and(|t| t.id() == id) {
                    self.on_text(ev);
                }
            }
            AppEvent::Hud(ev) => self.on_hud(ev),
            AppEvent::Mic(ev) => self.on_mic(ev),
            AppEvent::Notifications(ev) => self.on_notifications(ev),
            AppEvent::ToolDone(r) => self.on_tool_done(r),
            AppEvent::Capture(ev) => self.on_capture(ev),
            AppEvent::Trim => {
                let ctx = Ctx {
                    worker: &self.worker,
                };
                self.modules.each(|m| m.on_event(&AppEvent::Trim, &ctx));
                self.trim_thumbs();
                self.wdata.trim();
                self.bento_trim();
                self.worker.send(Job::TrimWorkingSet);
                log!("trim");
            }
            AppEvent::Startup(on) => self.on_startup(on),
            AppEvent::UserFonts(files) => match self.shaper.set_user_fonts(&files) {
                Ok(n) => log!("fonts: {n} of {} user font files usable", files.len()),
                Err(e) => log!("fonts: user fonts unavailable {:?}", e.code()),
            },
            AppEvent::SettingsLoaded(s) => {
                self.settings = *s;
                self.screen_seed();
                self.modules.web.sites = self.settings.web.sites.clone();
                self.media_lyrics_setting(self.settings.lyrics);
                if let Err(e) = self.apply_settings(false) {
                    log!("settings apply failed: {:?}", e.code());
                }
                log!(
                    "settings: theme={} mode={:?} monitor={} exclude_from_capture={} lyrics={}",
                    THEMES[self.theme].id,
                    self.mode,
                    self.settings.monitor,
                    self.settings.exclude_from_capture,
                    self.settings.lyrics
                );
                self.sync_widgets();
                self.show();
                self.check_foreground();
                if let Some(t) = self.settings.trouble.take() {
                    self.notice(t.text());
                }
            }
            AppEvent::Notice(text) => self.notice(text),
            AppEvent::OpenAsked => self.open_asked(),
            AppEvent::Quit(code) => window::post_quit(code),
        }
    }

    fn menu_model(&self) -> MenuModel {
        let conflicts = self.hotkeys.conflicts().map(|(text, _)| text).collect();
        MenuModel {
            themes: &THEME_NAMES,
            theme: self.theme,
            notch: self.mode == Mode::Notch,
            capture_excluded: self.settings.exclude_from_capture,
            conflicts,
            clock: Some(self.clock_menu(false)),
            widgets: Some(self.widgets_menu()),
            dock: None,
        }
    }

    fn on_mouse_move(&mut self, lparam: LPARAM) -> Option<Vec<String>> {
        if self.reveal_strip_move() {
            return None;
        }
        if self.shelf_press.is_some() {
            let p = self.card_point(lparam);
            if let Some(paths) = self.shelf_drag_check(p) {
                window::release_capture();
                return Some(paths);
            }
        }
        if !self.hover.inside {
            window::track_mouse_leave(self.proxy.hwnd());
            log!("input: pointer enter");
            self.reveal_enter();
            self.apply_intent(Intent::PointerEnter);
            self.mochi_seen();
        }
        self.mochi_pointer(lparam);
        let (px, py) = intent::client_point(lparam.0);
        self.lens_point(Some((px as f32, py as f32)));
        let p = self.card_point(lparam);
        match self.drag {
            Some(Drag::Scrub(_)) => {
                let f = media_view::scrub_fraction(p.0);
                self.drag = Some(Drag::Scrub(f));
                self.media_scrub_preview(f);
                return None;
            }
            Some(Drag::Volume) => {
                self.set_volume(media_view::volume_fraction(p.0));
                return None;
            }
            Some(Drag::Slider(i)) => {
                let r = controls_view::SLIDER_RECTS[i.min(1)];
                self.set_control_slider(i, controls_view::slider_level(&r, p.1));
                return None;
            }
            None => {}
        }
        let tab = intent::hover_tab(self.state, card::hit_test(p));
        let gear = self.state == IslandState::Expanded && card::gear_hit(p);
        if let Err(e) = self.content.set_hovered(tab, gear, p) {
            log!("hover: {:?}", e.code());
        }
        self.hover_at(Some(p), self.pressed);
        if self.island.set_hover_tab(tab) {
            self.start_animation();
        }
        None
    }

    fn card_point(&self, lparam: LPARAM) -> (f32, f32) {
        let f = self.island.frame(self.mode, &self.layout);
        card::card_point(
            intent::client_point(lparam.0),
            (f.x0, f.y0),
            f.w / f.scale,
            f.scale,
        )
    }

    /// The Music-view control under the pointer while that view is shown with a session.
    fn media_hit(&self, p: (f32, f32)) -> Option<Control> {
        if self.state != IslandState::Expanded || self.island.tab() != Tab::Music {
            return None;
        }
        let session = self.modules.media.snapshot().is_some();
        media_view::hit_test(p).filter(|_| session)
    }

    /// Primary button down: a press on the scrubber or the volume bar starts a drag (pointer
    /// captured).
    fn on_button_down(&mut self, lparam: LPARAM) {
        log!("input: press");
        let p = self.card_point(lparam);
        self.pressed = true;
        self.hover_at(Some(p), true);
        if let Some(ViewTarget::Shelf(ShelfTarget::Item(i))) = self.view_target(p) {
            self.shelf_press = Some((i, p));
            window::set_capture(&self.proxy);
            return;
        }
        if let Some(ViewTarget::Controls(ControlTarget::Slider(i, level))) = self.view_target(p) {
            self.drag = Some(Drag::Slider(i));
            window::set_capture(&self.proxy);
            self.set_control_slider(i, level);
            return;
        }
        match self.media_hit(p) {
            Some(Control::Scrub(f)) => {
                self.drag = Some(Drag::Scrub(f));
                window::set_capture(&self.proxy);
                self.media_scrub_preview(f);
            }
            Some(Control::Volume(level)) => {
                self.drag = Some(Drag::Volume);
                window::set_capture(&self.proxy);
                self.set_volume(level);
            }
            _ => {}
        }
    }

    fn end_drag(&mut self) -> Option<Drag> {
        let f = self.drag.take()?;
        window::release_capture();
        if f == Drag::Slider(0) {
            let ctx = Ctx {
                worker: &self.worker,
            };
            self.modules.hud.brightness_drag_end(&ctx);
        }
        Some(f)
    }

    fn on_button_up(&mut self, lparam: LPARAM) {
        log!("input: click");
        self.pressed = false;
        self.hover_at(Some(self.card_point(lparam)), false);
        if self.shelf_press.take().is_some() {
            window::release_capture();
            return;
        }
        if self.state == IslandState::Alert
            && (self.pending_ask.is_some() || self.event_card.is_some())
        {
            let f = self.island.frame(self.mode, &self.layout);
            let p = self.card_point(lparam);
            if let Some(t) = crate::render::ask_view::ask_hit(
                p,
                (f.w / f.scale, f.h / f.scale),
                self.content.ask.width(),
            ) {
                if self.event_card.is_some() {
                    self.event_target(t);
                } else {
                    self.ask_target(t);
                }
                return;
            }
        }
        if self.state == IslandState::Alert && self.content.alert_reminder {
            let f = self.island.frame(self.mode, &self.layout);
            let p = self.card_point(lparam);
            if let Some(a) = crate::render::data_view::alert_hit(p, f.w / f.scale) {
                self.reminder_alert(Some(a));
                return;
            }
        }
        if self.state == IslandState::Alert && self.agent_alert_click() {
            return;
        }
        if let Some(d) = self.end_drag() {
            if let Drag::Scrub(f) = d {
                self.media_control(Control::Scrub(f));
            }
            return;
        }
        if self.state == IslandState::Expanded && self.island.tab() == Tab::Controls {
            // Slider presses were handled on button down.
            let p = self.card_point(lparam);
            if let Some(ViewTarget::Controls(ControlTarget::Slider(..))) = self.view_target(p) {
                return;
            }
        }
        if self.mochi_click(lparam) {
            return;
        }
        if self.pill_tap() {
            return;
        }
        let p = self.card_point(lparam);
        match intent::click_action(self.state, card::hit_test(p), self.view_target(p)) {
            ClickAction::Island(i) => self.apply_intent(i),
            ClickAction::SelectTab(t) => {
                self.select_tab(t);
                if t == Tab::Agents {
                    self.agents_tab_opened();
                }
            }
            ClickAction::View(ViewTarget::Media(c)) => self.media_control(c),
            ClickAction::View(ViewTarget::Gear) => self.gear_click(),
            ClickAction::View(ViewTarget::Controls(t)) => self.control_target(t),
            ClickAction::View(ViewTarget::Clip(t)) => self.clip_target(t),
            ClickAction::View(ViewTarget::Shelf(t)) => self.shelf_target(t),
            ClickAction::View(ViewTarget::Remind(t)) => self.remind_target(t),
            ClickAction::View(ViewTarget::Widgets(t)) => self.widgets_target(t),
            ClickAction::View(ViewTarget::Web(t)) => self.web_target(t),
            ClickAction::View(ViewTarget::Stream(t)) => self.stream_target(t),
            ClickAction::View(ViewTarget::Focus(t)) => self.focus_target(t),
            ClickAction::View(ViewTarget::Agents(t)) => self.agents_target(t),
            ClickAction::View(ViewTarget::Deck(t)) => self.deck_target(t),
            ClickAction::View(ViewTarget::NotifSettings) => {
                if let Some(uri) = self.content.notif.button_uri() {
                    self.worker
                        .send(Job::Hud(crate::modules::hud::backend::Job::OpenSettings {
                            intent: "notifications",
                            uri,
                        }));
                }
            }
            ClickAction::Nothing => {}
        }
    }

    /// The target of the visible view under a card-local point.
    fn view_target(&self, p: (f32, f32)) -> Option<ViewTarget> {
        if self.state != IslandState::Expanded {
            return None;
        }
        if card::gear_hit(p) {
            return Some(ViewTarget::Gear);
        }
        match self.island.tab() {
            Tab::Music => self.media_hit(p).map(ViewTarget::Media),
            Tab::Notifications => {
                crate::render::notif_view::notif_hit(p, self.content.notif.button_uri().is_some())
                    .then_some(ViewTarget::NotifSettings)
            }
            Tab::Controls => controls_view::hit_test(p).map(ViewTarget::Controls),
            Tab::Agents => crate::render::agents_view::agents_hit(
                p,
                self.modules.agents.sessions.len(),
                self.content.agents.buttons(),
            )
            .map(ViewTarget::Agents),
            Tab::Deck => crate::render::deck_view::deck_hit(p, self.modules.deck.notice())
                .map(ViewTarget::Deck),
            Tab::Clipboard => self.content.clip.hit(p).map(ViewTarget::Clip),
            Tab::Shelf => self.content.shelf.hit(p).map(ViewTarget::Shelf),
            Tab::Widgets if self.widgets_remind => {
                self.content.remind.hit(p).map(ViewTarget::Remind)
            }
            Tab::Widgets => crate::render::widgets_view::widgets_hit(p).map(ViewTarget::Widgets),
            Tab::Web => crate::render::web_view::web_hit(
                p,
                self.modules.web.sites.len(),
                self.input_for == Some(data::InputFor::Site),
            )
            .map(ViewTarget::Web),
            Tab::Stream => crate::render::stream_view::stream_hit(p).map(ViewTarget::Stream),
            Tab::Focus => {
                crate::render::focus_view::focus_hit(p, self.modules.focus.focus.active())
                    .map(ViewTarget::Focus)
            }
        }
    }

    fn menu_command_capture(&mut self) {
        self.settings.exclude_from_capture = !self.settings.exclude_from_capture;
        if let Err(e) = self.apply_settings(true) {
            log!("capture toggle failed: {:?}", e.code());
        }
    }

    /// `--demo --scenario media`: the same intents a pointer would fire.
    fn demo_media(&mut self, step: u8) {
        if step >= media::STEP_LYRICS_START {
            self.demo_lyrics(step);
            return;
        }
        log!("demo media step {step}");
        match step {
            0 => {
                self.select_tab(Tab::Music);
                if self.state != IslandState::Expanded {
                    self.apply_intent(Intent::ToggleOpen);
                }
            }
            1 => self.media_control(Control::Scrub(0.5)),
            2 | 3 => self.media_control(Control::PlayPause),
            4 => self.media_control(Control::Next),
            _ => {
                if self.state == IslandState::Expanded {
                    self.apply_intent(Intent::ToggleOpen);
                }
            }
        }
    }
}

impl App {
    fn dispatch(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Reply {
        let is_proxy = hwnd == self.proxy.hwnd();
        let is_widget = self.is_widget_window(hwnd);
        // The Settings window's own messages (pointer, keys, close); everything else it gets
        // (broadcasts also reach the proxy) is left to the default procedure.
        if self.is_settings(hwnd) {
            return if self.settings_message(msg, wparam, lparam) {
                Reply::Handled(LRESULT(0))
            } else {
                Reply::Default
            };
        }
        match msg {
            WM_APP_TICK => self.on_tick(),
            WM_APP_SETTLED => self.on_settled(),
            WM_APP_EVENT => {
                if let Some(ev) = event::receive(wparam.0, lparam.0) {
                    self.last_event = ev.kind();
                    crate::diag::watchdog::note_event(self.last_event);
                    self.on_event(*ev);
                }
            }
            WM_APP_TRAY => {
                let what = (lparam.0 & 0xFFFF) as u32;
                if what == WM_RBUTTONUP || what == WM_CONTEXTMENU {
                    log!("input: tray menu");
                    self.menu_flat = false;
                    return Reply::TrayMenu(Box::new(self.menu_model()));
                }
            }
            // The island, the dock and Pilox's menus lie over whatever is in front.
            WM_APP_TOPMOST if window::own_overlay(window::foreground()) => {}
            WM_APP_TOPMOST => {
                if self.shown && self.state != IslandState::Hidden {
                    window::reassert_topmost(&self.surface, &self.proxy);
                }
                self.check_foreground();
                self.dock_foreground();
            }
            game::WM_APP_GAME_MOVE => self.on_game_move(),
            game::WM_APP_CURSOR => self.on_cursor(wparam.0 == 1),
            WM_MOUSEMOVE if is_proxy => {
                if let Some(paths) = self.on_mouse_move(lparam) {
                    return Reply::DragOut(paths);
                }
            }
            WM_RBUTTONUP if is_proxy => {
                log!("input: right click");
                if self.mochi_right_click(lparam) {
                    return Reply::Handled(LRESULT(0));
                }
                let p = self.card_point(lparam);
                match self.view_target(p) {
                    Some(ViewTarget::Clip(ClipTarget::Card(i))) => self.clip_toggle_pin(i),
                    Some(ViewTarget::Shelf(ShelfTarget::Item(i))) => self.shelf_remove(i),
                    Some(ViewTarget::Web(crate::render::web_view::WebTarget::Site(i))) => {
                        self.web_remove(i)
                    }
                    _ => {}
                }
            }
            WM_CLIPBOARDUPDATE if is_proxy => {
                self.clip_retries = 0;
                self.on_clipboard_update();
            }
            WM_MOUSELEAVE if is_proxy => {
                let _ = self.content.set_hovered(None, false, (0.0, 0.0));
                self.pressed = false;
                self.hover_at(None, false);
                if self.island.set_hover_tab(None) {
                    self.start_animation();
                }
                self.mochi_set_hover(false);
                self.mochi_look(None);
                self.lens_point(None);
                self.apply_intent(Intent::PointerLeave);
                self.reveal_leave();
            }
            WM_MOUSEHOVER if is_proxy => self.reveal_hover(),
            WM_MOUSEMOVE if self.is_dock(hwnd) => self.dock_move(lparam),
            WM_MOUSELEAVE if self.is_dock(hwnd) => self.dock_leave(),
            WM_LBUTTONDOWN if self.is_dock(hwnd) => self.dock_down(lparam),
            WM_LBUTTONUP if self.is_dock(hwnd) => self.dock_up(lparam),
            WM_RBUTTONUP if self.is_dock(hwnd) => {
                if let Some(model) = self.dock_menu(lparam) {
                    return Reply::TrayMenu(Box::new(model));
                }
            }
            m if is_taskbar_created(m) => {
                // Every top-level window gets it.
                if is_proxy {
                    self.on_taskbar_created();
                }
                return Reply::Default;
            }
            WM_ENDSESSION => {
                if is_proxy && wparam.0 != 0 {
                    log!("session ends");
                    self.taskbar_session_end();
                }
                return Reply::Default;
            }
            taskbar::WM_APP_DOCK if is_proxy => self.on_full_screen_notice(wparam.0),
            taskbar::WM_APP_DOCK => self.on_dock_message(wparam.0, lparam.0 != 0),
            m if m != 0
                && m == taskbar::SHELLHOOK_MSG.load(std::sync::atomic::Ordering::Relaxed) =>
            {
                self.on_shell_hook(wparam.0);
                return Reply::Default;
            }
            WM_LBUTTONDOWN if is_proxy => self.on_button_down(lparam),
            WM_LBUTTONUP if is_proxy => self.on_button_up(lparam),
            // The widget layer's hit window takes the pointer over unlocked cells, and over
            // the whole work area while editing or dragging.
            WM_MOUSEMOVE if is_widget => self.widget_mouse_move(wparam, lparam),
            WM_MOUSELEAVE if is_widget => self.panes_light(None),
            WM_LBUTTONDOWN if is_widget => self.widget_button_down(lparam),
            WM_LBUTTONDBLCLK if is_widget => self.widget_double_click(lparam),
            WM_LBUTTONUP if is_widget => {
                self.widget_button_up();
                if std::mem::take(&mut self.world_picker) {
                    log!("input: world picker");
                    let mut model = self.menu_model();
                    let mut clock = self.clock_menu(true);
                    if let Some(z) = clock.widget.as_mut().and_then(|w| w.world.as_mut()) {
                        z.add_only = true;
                    }
                    model.clock = Some(clock);
                    model.widgets = None;
                    self.menu_flat = true;
                    return Reply::TrayMenu(Box::new(model));
                }
            }
            WM_CAPTURECHANGED if is_widget => self.widget_capture_changed(lparam),
            WM_KEYDOWN if is_widget => {
                if !self.widget_key(wparam) {
                    return Reply::Default;
                }
            }
            WM_MOUSEWHEEL if is_widget => self.widget_wheel(wparam, lparam),
            WM_RBUTTONUP if is_widget => {
                self.widget_select_at(lparam);
                log!("input: widget menu");
                let mut model = self.menu_model();
                model.clock = Some(self.clock_menu(true));
                model.widgets = None;
                self.menu_flat = true;
                return Reply::TrayMenu(Box::new(model));
            }
            WM_TIMER if is_proxy => {
                // Killing first is what makes these window timers one-shot.
                window::kill_timer(&self.proxy, wparam.0);
                match wparam.0 {
                    TIMER_OPEN => {
                        if !self.mochi_defers_open() {
                            self.apply_intent(Intent::OpenTimer);
                        }
                    }
                    TIMER_CLOSE => self.apply_intent(Intent::CloseTimer),
                    reveal::TIMER_PEEK => {
                        self.reveal_input(intent::reveal::RevealInput::PeekExpired)
                    }
                    TIMER_CLOCK => self.refresh_clock(),
                    TIMER_SHOW => {
                        log!("settings not loaded after {SHOW_TIMEOUT_MS} ms; showing defaults");
                        self.show();
                    }
                    TIMER_TRIM => self.on_event(AppEvent::Trim),
                    TIMER_ALERT => {
                        if self.content.alert_reminder {
                            self.reminder_alert(None);
                        }
                        self.apply_intent(Intent::AlertTimer);
                    }
                    TIMER_SCRUB => self.on_scrub_timer(),
                    TIMER_LYRIC => self.on_lyric_timer(),
                    TIMER_RESYNC => self.on_resync_timer(),
                    TIMER_WAVE => self.on_wave_timer(),
                    TIMER_CALL => self.on_call_timer(),
                    TIMER_RADIO => self.on_radio_timer(),
                    TIMER_LATE_START => self.late_start(),
                    TIMER_REST => self.on_rest_timer(),
                    TIMER_CLIP_RETRY => {
                        window::kill_timer(&self.proxy, TIMER_CLIP_RETRY);
                        self.on_clipboard_update();
                    }
                    widgets::TIMER_WIDGETS => self.on_widget_timer(),
                    widgets::TIMER_WIDGETS_SAVE => self.on_widget_save_timer(),
                    cells::TIMER_WEATHER => self.on_weather_timer(),
                    cells::TIMER_PHOTO => self.on_photo_timer(),
                    bento::TIMER_BENTO_SHEET => self.on_bento_sheet_timer(),
                    bento::TIMER_BENTO_SECOND => self.on_bento_second(),
                    game::TIMER_SETTLE => self.on_settle_timer(),
                    game::TIMER_DESKTOP => self.on_desktop_timer(),
                    web::TIMER_WEB_REAP => self.on_web_reap_timer(),
                    creator::TIMER_OBS_RETRY => self.on_obs_retry_timer(),
                    creator::TIMER_REC => self.on_rec_timer(),
                    creator::TIMER_EXPORT_SETTLE => self.on_export_settle_timer(),
                    deck::TIMER_DECK_IDLE => self.on_deck_idle_timer(),
                    deck::TIMER_DECK_NET => self.on_deck_net_timer(),
                    remote_apps::TIMER_APPS_REFRESH => self.on_apps_refresh_timer(),
                    remote_system::TIMER_CPU_PILL => self.on_cpu_pill_timer(),
                    taskbar::TIMER_NOTCH_APPS => self.on_notch_apps_timer(),
                    taskbar::TIMER_NOTCH_CLOCK => self.draw_dock(),
                    taskbar::TIMER_DOCK_REGION => self.on_dock_region_timer(),
                    taskbar::TIMER_DOCK_FRONT => self.on_dock_front_timer(),
                    dock::TIMER_DOCK_HIDE => self.on_dock_hide_timer(),
                    dock::TIMER_DOCK_LENS => self.on_dock_lens_timer(),
                    glass::TIMER_LENS => self.on_lens_timer(),
                    panes::TIMER_PANES => self.on_panes_timer(),
                    companion::TIMER_MOCHI => self.on_mochi_timer(),
                    sysui::TIMER_ARRIVAL => self.on_arrival_timer(),
                    calendar::TIMER_CALENDAR => self.on_calendar_timer(),
                    agents::TIMER_AGENTS => self.draw_agents(),
                    more::TIMER_TIPS => self.on_tips_timer(),
                    more::TIMER_NOTICE => self.on_notice_timer(),
                    focus::TIMER_FOCUS_END | focus::TIMER_FOCUS_LABEL => self.on_focus_timer(),
                    _ => {}
                }
            }
            WM_HOTKEY => {
                if let Some(a) = hotkeys::action_for(wparam.0) {
                    log!("hotkey id={} -> {:?}", wparam.0, a);
                    match a {
                        Action::Island(i) => {
                            if i == Intent::ToggleOpen {
                                self.game_hotkey();
                            }
                            self.apply_intent(i)
                        }
                        Action::MediaPlayPause => {
                            let ctx = Ctx {
                                worker: &self.worker,
                            };
                            self.modules.media.send(&ctx, Command::PlayPause);
                        }
                        Action::MicToggle => self.mic_toggle(),
                        Action::Tool(kind) => self.open_tool(kind),
                    }
                } else if let Some(step) = hotkeys::card_step_for(wparam.0) {
                    if self.state == IslandState::Expanded {
                        self.select_tab(self.island.tab().step(step));
                    }
                }
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE | WM_APP_RELAYOUT => {
                if is_proxy || msg == WM_APP_RELAYOUT {
                    self.relayout();
                    // Also when it arrived inside another handler and was put off: a remote
                    // session begins and ends with one.
                    if msg != WM_DPICHANGED {
                        self.on_system_change();
                    }
                }
            }
            WM_SETTINGCHANGE => {
                if is_proxy {
                    if wparam.0 as u32 == SPI_SETWORKAREA.0 {
                        self.relayout();
                    }
                    self.on_system_change();
                }
                return Reply::Default;
            }
            WM_POWERBROADCAST => {
                if is_proxy && wparam.0 as u32 == PBT_POWERSETTINGCHANGE {
                    match system::display_state(lparam.0) {
                        Some(on) => self.screen_display(on),
                        None => self.on_system_change(),
                    }
                }
                if is_proxy && wparam.0 as u32 == PBT_APMPOWERSTATUSCHANGE {
                    self.on_battery_change();
                }
                if is_proxy && wparam.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                    self.clock_moved("resume");
                }
                return Reply::Handled(LRESULT(1));
            }
            WM_APP_SYSCHANGE => {
                self.relayout();
                self.on_system_change();
            }
            WM_APP_DISPLAY => self.screen_display(wparam.0 != 0),
            WM_WTSSESSION_CHANGE => {
                if is_proxy {
                    match wparam.0 as u32 {
                        WTS_SESSION_LOCK => self.screen_lock(true),
                        WTS_SESSION_UNLOCK => self.screen_lock(false),
                        _ => {}
                    }
                }
                return Reply::Default;
            }
            WM_TIMECHANGE if is_proxy => self.clock_moved("time change"),
            WM_CLOSE => window::post_quit(0),
            _ => return Reply::Default,
        }
        Reply::Handled(LRESULT(0))
    }
}

impl Sink for App {
    fn wants(msg: u32) -> bool {
        matches!(
            msg,
            WM_APP_TICK
                | WM_APP_EVENT
                | WM_APP_SETTLED
                | WM_APP_TRAY
                | WM_APP_RELAYOUT
                | WM_APP_SYSCHANGE
                | WM_APP_DISPLAY
                | WM_WTSSESSION_CHANGE
                | WM_APP_TOPMOST
                | game::WM_APP_GAME_MOVE
                | game::WM_APP_CURSOR
                | taskbar::WM_APP_DOCK
                | WM_MOUSEMOVE
                | WM_MOUSELEAVE
                | WM_MOUSEHOVER
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_RBUTTONUP
                | WM_MOUSEWHEEL
                | WM_TIMER
                | WM_HOTKEY
                | WM_DPICHANGED
                | WM_DISPLAYCHANGE
                | WM_SETTINGCHANGE
                | WM_POWERBROADCAST
                | WM_TIMECHANGE
                | WM_CLOSE
                | WM_CLIPBOARDUPDATE
                | WM_KEYDOWN
                | WM_CHAR
                | WM_CAPTURECHANGED
                | WM_MOVE
                | WM_ENDSESSION
        ) || is_taskbar_created(msg)
            || (msg != 0
                && msg == taskbar::SHELLHOOK_MSG.load(std::sync::atomic::Ordering::Relaxed))
    }

    fn handle(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Reply {
        if msg == WM_APP_TICK || !self.animating {
            return self.dispatch(hwnd, msg, wparam, lparam);
        }
        // Whatever else runs on T0 between two ticks delays the next one: keep the longest.
        let t0 = platform::qpc_now();
        let reply = self.dispatch(hwnd, msg, wparam, lparam);
        let took = platform::qpc_now() - t0;
        if took > self.stats.slow_ticks {
            self.stats.slow_ticks = took;
            self.stats.slow_msg = msg;
            self.stats.slow_event = if msg == WM_APP_EVENT {
                self.last_event
            } else {
                ""
            };
        }
        reply
    }

    fn menu_command(&mut self, id: u32) {
        let dock_app = self.dock_menu_closed(id != 0);
        match tray::menu_action(id, THEMES.len()) {
            MenuAction::Quit => window::post_quit(0),
            MenuAction::Mode { notch: true } => self.set_mode(Mode::Notch, true),
            MenuAction::Mode { notch: false } => self.set_mode(Mode::Floating, true),
            MenuAction::ToggleCapture => self.menu_command_capture(),
            MenuAction::Theme(i) => self.set_theme(i, true),
            MenuAction::Clock(id) => self.clock_command(id, self.menu_flat),
            MenuAction::Widget(id) => self.widget_command(id),
            MenuAction::Dock(id) => self.dock_command(id, dock_app),
            MenuAction::Nothing => {}
        }
    }

    fn substitute(msg: u32, wparam: WPARAM, lparam: LPARAM) -> (u32, WPARAM, LPARAM) {
        // A display-state change keeps its value: read now, while lParam is still valid.
        if msg == WM_POWERBROADCAST && wparam.0 as u32 == PBT_POWERSETTINGCHANGE {
            if let Some(on) = system::display_state(lparam.0) {
                return (WM_APP_DISPLAY, WPARAM(usize::from(on)), LPARAM(0));
            }
        }
        let (m, w, l) = substitute_for(msg, wparam.0, lparam.0);
        (m, WPARAM(w), LPARAM(l))
    }

    fn discard(msg: u32, wparam: WPARAM, lparam: LPARAM) {
        if msg == WM_APP_EVENT {
            drop(event::receive(wparam.0, lparam.0));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // Stop the demo before the clock so no event is posted to a half-torn-down app.
        self.demo = None;
        self.web_shutdown();
        // The owner's taskbar state back and the Deck closed while the worker still runs.
        self.taskbar_exit();
        self.full_screen_watch(false);
        self.wallpaper_stop();
        self.deck_off("exit");
        // Today's screen time, queued before the worker drains and ends.
        self.screen_save();
        let ctx = Ctx {
            worker: &self.worker,
        };
        self.modules.each(|m| m.stop(&ctx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::window::{route, Route};

    #[test]
    fn pointer_carrying_messages_are_replayed_as_pointer_free_ones() {
        // WM_DPICHANGED's lParam is a RECT* on the sender's stack: it must never be re-posted.
        assert_eq!(
            substitute_for(WM_DPICHANGED, 0x0090_0090, 0x1234_5678),
            (WM_APP_RELAYOUT, 0, 0)
        );
        assert_eq!(
            substitute_for(WM_DISPLAYCHANGE, 32, 0x0438_0780),
            (WM_APP_RELAYOUT, 0, 0)
        );
        assert_eq!(
            substitute_for(WM_SETTINGCHANGE, 0x2F, 0x7FF0_0000),
            (WM_APP_SYSCHANGE, 0, 0)
        );
        assert_eq!(
            substitute_for(WM_POWERBROADCAST, 0x8013, 0x7FF0_0000),
            (WM_APP_SYSCHANGE, 0, 0)
        );
    }

    #[test]
    fn value_messages_are_replayed_unchanged() {
        for m in [WM_MOUSEMOVE, WM_LBUTTONUP, WM_HOTKEY, WM_TIMER, WM_APP_TICK] {
            assert_eq!(substitute_for(m, 7, 9), (m, 7, 9));
        }
    }

    #[test]
    fn explorers_new_taskbar_and_the_end_of_the_session_reach_the_app() {
        assert!(!is_taskbar_created(0), "not registered");
        // The registered number, posted as well as broadcast.
        let created = tray::created_message();
        assert!(created >= 0xC000);
        TASKBAR_CREATED_MSG.store(created, Relaxed);
        for m in [created, WM_ENDSESSION] {
            assert_eq!(route(App::wants(m), false), Route::Dispatch);
            // Inside another handler it waits, unchanged.
            assert_eq!(route(App::wants(m), true), Route::Defer);
            assert_eq!(substitute_for(m, 1, 0), (m, 1, 0));
        }
    }

    #[test]
    fn relayout_inside_a_handler_is_deferred_not_dispatched() {
        // relayout's SetWindowPos sends WM_DPICHANGED while
        // the handler holds &mut App. The guard must defer it, and the substitute must be a
        // message the sink handles later.
        for m in [
            WM_DPICHANGED,
            WM_DISPLAYCHANGE,
            WM_SETTINGCHANGE,
            WM_POWERBROADCAST,
        ] {
            assert!(App::wants(m));
            assert_eq!(route(App::wants(m), true), Route::Defer);
            let (sub, _, _) = substitute_for(m, 0, 0);
            assert!(App::wants(sub));
            assert_eq!(route(App::wants(sub), false), Route::Dispatch);
        }
        // Messages the sink does not handle never reach it, nested or not.
        assert_eq!(route(App::wants(0x0046), true), Route::Default); // WM_WINDOWPOSCHANGING
    }
}
