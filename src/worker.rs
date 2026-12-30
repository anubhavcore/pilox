//! T2 (ARCHITECTURE §3): the worker thread for blocking work: settings, the media backend
//! (GSMTC, artwork decode, lyrics), the artwork device and working-set trims. Results return to
//! T0 through `post_event`. The thread blocks in `recv` (no CPU at idle) and is joined on drop.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::event::{post_event, AppEvent};
use crate::log;
use crate::modules::clipboard::backend as clip_backend;
use crate::modules::creator::backend::{self as creator_backend, CreatorJob};
use crate::modules::media::{backend, MediaEvent};
use crate::modules::reminders::{ReminderEvent, ReminderJob};
use crate::modules::shelf::backend as shelf_backend;
use crate::modules::widgets::cells::{self, Picture};
use crate::modules::{hud, mic, notifications};
use crate::platform;
use crate::platform::appbar::DockEdge;
use crate::platform::endpoint::{self, DeviceWatch, RenderVolume, VolumeState};
use crate::render::artwork::{self, SendDevice};
use crate::store::db::{self, Store};
use crate::store::settings::{self, Settings};
use windows::core::Result;
use windows::Win32::Media::Audio::IMMDeviceEnumerator;

pub enum Job {
    LoadSettings,
    /// A finished short-lived thread (a closed text input) to join: T0 never waits on one.
    Join(std::thread::JoinHandle<()>),
    /// Serialized settings, written atomically.
    SaveSettings(Vec<u8>),
    Media(backend::Job),
    /// Hand T0 the WARP device for the artwork surfaces (created on first use, then kept).
    CreateArtworkDevice,
    /// SetProcessWorkingSetSize(-1, -1) after a collapse or after the artwork device is gone.
    TrimWorkingSet,
    /// T0 dropped the artwork surfaces: trim the kept WARP device, then the working set.
    ReleaseArtworkDevice,
    /// Decode Mochi's layers (embedded PNGs) for a sprite this many pixels wide; posts `MochiSprites`.
    MochiSprites(u32),
    /// Register the audio device watch and the render-volume callback (resident), or re-open
    /// the render endpoint after a device change; posts the current volume either way.
    AudioOpen,
    /// Set the default render endpoint's master volume (0..=1).
    SetVolume(f32),
    /// The render endpoint's mute (the phone's Mute button).
    SetMute(bool),
    /// List the active render endpoints (the Now Playing sheet's device pill); posts
    /// `AudioOutputs`.
    AudioOutputs,
    /// The audio devices settled after a change: headphones that were not there before are
    /// posted as `HeadphonesOn`.
    AudioArrivals,
    /// Make this endpoint the default output (IPolicyConfig); on failure Windows' sound
    /// settings open instead. Posts `AudioOutputs` after.
    SetOutput(String),
    Hud(hud::backend::Job),
    Mic(mic::backend::Job),
    /// Pilox Remote's per-app mixer (only while a phone has the Apps tab open).
    Mixer(crate::modules::deck::mixer::MixerJob),
    Notifications(notifications::backend::Job),
    /// Encode a snip as PNG: at `path`, or `Pictures\Pilox\Pilox_<time>.png` when None;
    /// first put it on the clipboard (owned by the window `copy_to`) when given.
    SavePng {
        path: Option<PathBuf>,
        w: u32,
        h: u32,
        pixels: Vec<u8>,
        copy_to: Option<isize>,
    },
    /// Grab one frame of a monitor (HMONITOR) with Windows Graphics Capture.
    Grab(isize),
    /// Write a small file (the `--sink` of the tools demo).
    WriteFile(PathBuf, Vec<u8>),
    /// `--log-lyrics`: one line for %TEMP%\pilox-lyrics.log, formatted on T0 (never sent
    /// without the flag). The first one creates (truncates) the file.
    LyricsLog(String),
    Clipboard(clip_backend::ClipJob),
    Shelf(shelf_backend::ShelfJob),
    Reminders(ReminderJob),
    /// To-do items: load, add, done. Each answers with the first open items.
    Todo(TodoJob),
    /// One Open-Meteo request (only sent while weather is on and a place is set).
    Weather {
        lat: f32,
        lon: f32,
    },
    /// Decode the photo frame's picture to `px` square. `path` is the picture shown (None:
    /// nothing picked, the newest in the Pictures folder); `pick` says which to decode.
    Photo {
        path: Option<PathBuf>,
        px: u32,
        pick: PhotoPick,
    },
    /// Stop an FPS session a crash left behind (start-up).
    EtwCleanup,
    /// Subscribe to Windows Focus (read only, once; Step 9d): posts `WindowsFocus` now and on
    /// every change. Unavailable is logged once and reported as off.
    FocusWatch,
    /// Probe whether an FPS session can start (the Settings view's first opening).
    EtwProbe,
    /// Start the FPS session counting `pid`'s presents (game strip shown).
    FpsStart(u32),
    /// The foreground process changed while the strip shows.
    FpsPid(u32),
    /// Stop the FPS session (strip gone, or exit).
    FpsStop,
    /// Start (or restart with these options) the telemetry sampler; None stops it. Spawning and
    /// killing its child process takes milliseconds, so it happens here and not on T0.
    Sampler(Option<platform::telemetry::Options>),
    /// Web drawer host: load or free the WebView2 loader, reap leftover browser processes.
    Web(WebJob),
    /// Creator module: OBS probe and the export watch.
    Creator(CreatorJob),
    /// Phase 8 work: the Deck server, agent focus and log tail, the launcher, the taskbar
    /// notch's restore rule and app list, settings export and import.
    P8(P8Job),
}

/// What `P8Job::AgentsSetup` does.
#[derive(Clone, Copy, Debug)]
pub enum AgentsSetup {
    Status,
    Connect(crate::modules::agents::connect::Agent),
    Disconnect(crate::modules::agents::connect::Agent),
}

pub enum P8Job {
    /// Start the Deck server; `test_dir` (`--data-dir`) receives the uploads and the page
    /// address file instead of Downloads\Pilox.
    DeckStart {
        cfg: Box<crate::modules::deck::DeckConfig>,
        test_dir: Option<PathBuf>,
    },
    /// Read which network the owner's start would use, and log its kind (never the address).
    /// Reads only: no socket (the `fix` scenario's check of the read path).
    NetProbe,
    /// The Store version's "Start with Windows": reads it (None) or switches it.
    Startup(Option<bool>),
    /// Read the adapters (best first, `adapter` the saved pick) and the firewall status for
    /// Settings › Remote. Reads only.
    DeckStatus { adapter: String },
    /// A new PIN into deck.key (the card's copy when there is no file), then
    /// `DeckEvent::NewCode`. The paired phones stay.
    DeckNewCode(crate::store::deck_key::DeckKey),
    /// Takes this phone's key away, then `DeckEvent::Key`.
    DeckForget(crate::store::deck_key::DeckKey, u64),
    /// Read deck.key (created on first use) for the card while the remote is off.
    DeckKeyRead,
    /// The owner's Allow in Firewall click: the elevated netsh (UAC), then the result. Never
    /// sent by a demo or a script.
    FirewallAllow,
    /// Stop it: listener closed, threads joined.
    DeckStop(Box<crate::modules::deck::server::Server>, Option<PathBuf>),
    /// Files to offer to the phone (picked, or the shelf's): the ones that exist come back
    /// with their sizes as `DeckEvent::Offered`. Folders and missing files are left out.
    DeckOffer(Vec<PathBuf>),
    /// A scripted run's offer: the files in this test folder, by name, as `DeckOffer`.
    DeckOfferDir(PathBuf),
    /// The offered files when a phone opens Transfer: each one's size now, or gone
    /// (`DeckEvent::OfferChecked`).
    DeckOfferCheck(Vec<(u32, PathBuf)>),
    /// The phone's Lock, Display off or Sleep (after its two-tap guard; never in a demo).
    Power(crate::modules::deck::remote::PowerAction),
    /// The System tab's once-a-run readings: the GPU's name and memory, the installed RAM.
    SystemInfo,
    /// Which common apps are installed (Settings › Remote › Launcher apps).
    LauncherApps,
    /// Pilox Remote's Add sheet: the common apps and the Start menu shortcuts.
    AppCatalog,
    /// Pilox Remote's Apps tab: the open app windows, which of these launcher targets run now,
    /// and the icons of these (key, path) pairs as small PNGs.
    AppsInfo {
        targets: Vec<String>,
        icons: Vec<(String, String)>,
    },
    /// Pilox Remote's Open Windows row: bring this window to the front (never in a scripted
    /// run).
    FocusWindow(isize),
    /// Bring the window of an agent's process tree to the front.
    AgentFocus(u32),
    /// Tail this log file for hook lines (None: stop).
    AgentsTail(Option<PathBuf>),
    /// Read, add or remove the agents' hook setup under the owner's profile, then post every
    /// agent's state back (never sent from a demo).
    AgentsSetup(AgentsSetup),
    /// Read the agents' usage limits from their own files; posts `AgentEvent::Usage`.
    AgentsUsage,
    /// Read the calendar feed at this address; posts `AppEvent::Calendar`.
    Calendar(String),
    /// ShellExecute "open" on a launcher entry or a shell URI.
    Open(String),
    /// The first of these targets that opens (the Now Playing card's OPEN PLAYER: the last
    /// player, then Media Player), each tried without the shell's error dialog.
    OpenFirst(Vec<String>),
    /// Apply the dock's restore rule (ARCHITECTURE §9.15) with the file in `dir`.
    Taskbar {
        trigger: crate::modules::taskbar::Trigger,
        enabled: bool,
        dir: PathBuf,
    },
    /// Put Pilox's icon into the tray again (explorer has a new one).
    TrayIcon { hwnd: isize, msg: u32 },
    /// Read the pins and the open windows for the dock.
    DockApps,
    /// Make these apps' icons (key, what the shell makes it from), this many px square.
    DockIcons(u32, Vec<(String, String)>),
    /// Whether explorer tells this window about full-screen windows.
    DockPlace {
        hwnd: isize,
        msg: u32,
        edge: DockEdge,
    },
    /// Open quick settings or the notifications, or close them when they are open.
    DockFlyout(crate::modules::taskbar::Flyout),
    /// Open (or close) Windows' popup with the hidden tray icons, its bottom centre here,
    /// screen px.
    DockPopup((i32, i32)),
    /// Lend the Windows taskbar for its tray (true), or hide it again.
    DockTray(bool),
    /// Hand this picture to Windows as the wallpaper, or (None) put the owner's own back; the
    /// folder keeps the original.
    WallpaperPicture(Option<String>, PathBuf),
    /// Write the settings export to Documents\Pilox.
    ExportSettings(Vec<u8>),
    /// Read the export back (the import is applied on T0).
    ImportSettings,
}

pub enum WebJob {
    /// Load WebView2Loader.dll and check for an installed runtime (a drawer is opening);
    /// creates the user data folder.
    Load(PathBuf),
    /// Free the loader: T0 has released the environment and every controller.
    Free(Box<platform::webview::Loader>),
    /// Terminate any msedgewebview2.exe still below this process (3 s after the last close).
    Reap,
}

pub enum TodoJob {
    Load,
    Add(String),
    Done(i64),
    /// A completed item ticked again: open once more.
    Undo(i64),
}

/// T2's resident audio registrations. Field order is drop order: the volume callback is
/// unregistered before the device watch.
struct Audio {
    render: Option<RenderVolume>,
    _devices: DeviceWatch,
    en: IMMDeviceEnumerator,
    /// Ids of the outputs seen last (at most `endpoint::MAX_OUTPUTS`).
    known: Vec<String>,
}

fn volume_sink(v: VolumeState) {
    post_event(AppEvent::Volume(Some(v)));
}

fn focus_sink(on: bool) {
    post_event(AppEvent::WindowsFocus(on));
}

fn devices_sink() {
    post_event(AppEvent::AudioDevices);
}

/// A regular file's size; None for a folder or a file that is gone.
fn file_len(p: &std::path::Path) -> Option<u64> {
    std::fs::metadata(p)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len())
}

/// The files of `paths` to offer, with their sizes (folders and missing files left out).
fn offer_sizes(paths: Vec<PathBuf>) -> Vec<(PathBuf, u64)> {
    paths
        .into_iter()
        .filter_map(|p| file_len(&p).map(|n| (p, n)))
        .collect()
}

/// Pilox Remote's app icons: shell icons at `ICON_PX`, made in helper processes (at most
/// `MAX_THUMBS` per child), straight alpha, encoded as PNG. A path without an image is left
/// out (the phone shows the app's letter).
fn app_icons(list: &[(String, String)]) -> Vec<(String, Arc<[u8]>)> {
    const ICON_PX: u32 = 96;
    let mut out = Vec::new();
    for chunk in list.chunks(platform::appicon::MAX_THUMBS) {
        let paths: Vec<&str> = chunk.iter().map(|(_, p)| p.as_str()).collect();
        let images = platform::appicon::thumbnails_isolated(&paths, ICON_PX);
        for ((key, _), img) in chunk.iter().zip(images) {
            let Some(mut px) = img else {
                continue;
            };
            platform::appicon::unpremultiply(&mut px);
            match platform::wic::png_bytes(ICON_PX, ICON_PX, &px) {
                Ok(png) => out.push((key.clone(), Arc::from(png))),
                Err(e) => log!("deck: icon encode failed {:?}", e.code()),
            }
        }
    }
    log!("deck: icons made={} of {}", out.len(), list.len());
    out
}

fn output_ids(en: &IMMDeviceEnumerator) -> Option<Vec<String>> {
    let (list, _) = endpoint::outputs(en).ok()?;
    Some(list.into_iter().map(|o| o.id).collect())
}

/// Headphones among the outputs that were not there the last time (names never logged).
fn audio_arrivals(audio: Option<&mut Audio>) {
    let Some(a) = audio else {
        return;
    };
    let Ok((list, _)) = endpoint::outputs(&a.en) else {
        return;
    };
    let new = list
        .iter()
        .find(|o| !a.known.contains(&o.id) && endpoint::is_worn(&a.en, &o.id));
    if let Some(o) = new {
        let name = endpoint::product(&o.name);
        let battery = platform::btbattery::named(&name);
        log!("audio: headphones on, battery known={}", battery.is_some());
        post_event(AppEvent::HeadphonesOn(name, battery));
    }
    a.known = list.into_iter().map(|o| o.id).collect();
}

/// The render endpoints and the default one, for T0 (names never logged).
fn post_outputs(audio: Option<&Audio>) {
    let Some(a) = audio else {
        post_event(AppEvent::AudioOutputs(Vec::new(), None));
        return;
    };
    match endpoint::outputs(&a.en) {
        Ok((list, current)) => {
            log!("audio: {} outputs listed", list.len());
            post_event(AppEvent::AudioOutputs(list, current));
        }
        Err(e) => {
            log!("audio: outputs failed hr=0x{:08X}", e.code().0 as u32);
            post_event(AppEvent::AudioOutputs(Vec::new(), None));
        }
    }
}

impl Audio {
    fn open(slot: &mut Option<Audio>) {
        if slot.is_none() {
            let started = endpoint::enumerator().and_then(|en| {
                let devices = DeviceWatch::register(&en, devices_sink)?;
                let known = output_ids(&en).unwrap_or_default();
                Ok(Audio {
                    render: None,
                    _devices: devices,
                    en,
                    known,
                })
            });
            match started {
                Ok(a) => *slot = Some(a),
                Err(e) => {
                    log!("audio: device watch failed {:?}", e.code());
                    return;
                }
            }
        }
        let Some(a) = slot.as_mut() else {
            return;
        };
        // Re-opened on every device change: the default endpoint may be a different device.
        a.render = None;
        match RenderVolume::open(&a.en, volume_sink) {
            Ok(r) => {
                post_event(AppEvent::Volume(r.state().ok()));
                a.render = Some(r);
            }
            Err(e) => {
                // No render endpoint at all (E_NOTFOUND) is a normal state, not a failure.
                log!("audio: no render endpoint ({:?})", e.code());
                post_event(AppEvent::Volume(None));
            }
        }
    }
}

pub struct Worker {
    tx: Option<Sender<Job>>,
    /// Set on every send, so T2 can wait on its queue and the export watch together.
    wake: Arc<platform::Event>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// `media_source`: the `--media-source` test filter for the media backend; `data_dir`:
    /// the `--data-dir` test folder for pilox.db, clip\ and shelf\ (default %AppData%\Pilox).
    pub fn start(media_source: Option<String>, data_dir: Option<PathBuf>) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let wake = Arc::new(platform::Event::new(false)?);
        let w = Arc::clone(&wake);
        let thread = std::thread::Builder::new()
            .name("pilox-worker".into())
            .stack_size(256 * 1024)
            .spawn(move || run(rx, &w, settings::data_dir(), media_source, data_dir))
            .map_err(|_| crate::platform::spawn_error())?;
        Ok(Self {
            tx: Some(tx),
            wake,
            thread: Some(thread),
        })
    }

    /// Queues a job; false when the worker has stopped.
    pub fn send(&self, job: Job) -> bool {
        let sent = self.tx.as_ref().is_some_and(|tx| tx.send(job).is_ok());
        self.wake.set();
        sent
    }
}

#[cfg(test)]
impl Worker {
    /// A worker without a thread: jobs queue on a channel the test reads.
    pub fn null() -> (Self, mpsc::Receiver<Job>) {
        let (tx, rx) = mpsc::channel();
        let wake = Arc::new(platform::Event::new(false).expect("test event"));
        (
            Self {
                tx: Some(tx),
                wake,
                thread: None,
            },
            rx,
        )
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing the channel ends the loop after the queued jobs (a pending save completes).
        self.tx = None;
        self.wake.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// `--log-lyrics`: appends one line, creating (truncating) %TEMP%\pilox-lyrics.log first.
fn lyrics_log_line(file: &mut Option<std::fs::File>, line: &str) {
    use std::io::Write;
    if file.is_none() {
        match std::fs::File::create(std::env::temp_dir().join("pilox-lyrics.log")) {
            Ok(f) => *file = Some(f),
            Err(e) => {
                log!("lyrics log: create failed: {}", e.kind());
                return;
            }
        }
    }
    if let Some(f) = file.as_mut() {
        if writeln!(f, "{line}").is_err() {
            *file = None;
        }
    }
}

/// What T2's wait returned.
enum Next {
    Job(Job),
    /// The store's idle-close timeout.
    Timeout,
    /// A watch's event: 0 the export watch, 1 the agents log tail.
    Watch(usize),
    Closed,
}

/// Blocks for the next job. With a watch active (the export watch, the agents log tail) the
/// wait also covers its event; the queue's `wake` event is set by every send, so nothing is
/// polled.
fn next_job(
    rx: &Receiver<Job>,
    wake: &platform::Event,
    watches: [Option<windows::Win32::Foundation::HANDLE>; 2],
    timeout: Option<std::time::Duration>,
) -> Next {
    if watches.iter().all(Option::is_none) {
        return match timeout {
            Some(d) => match rx.recv_timeout(d) {
                Ok(j) => Next::Job(j),
                Err(RecvTimeoutError::Timeout) => Next::Timeout,
                Err(RecvTimeoutError::Disconnected) => Next::Closed,
            },
            None => rx.recv().map_or(Next::Closed, Next::Job),
        };
    }
    let mut handles = vec![wake.raw()];
    let mut which = Vec::with_capacity(2);
    for (i, w) in watches.iter().enumerate() {
        if let Some(h) = w {
            handles.push(*h);
            which.push(i);
        }
    }
    loop {
        match rx.try_recv() {
            Ok(j) => return Next::Job(j),
            Err(TryRecvError::Disconnected) => return Next::Closed,
            Err(TryRecvError::Empty) => {}
        }
        let ms = timeout.map(|d| d.as_millis().min(u128::from(u32::MAX - 1)) as u32);
        match platform::wait_any(&handles, ms) {
            platform::WaitAny::Signaled(0) => {}
            platform::WaitAny::Signaled(i) => return Next::Watch(which[i - 1]),
            // A failed wait goes to the first watch, whose read then fails and removes it.
            platform::WaitAny::Failed => return Next::Watch(which[0]),
            platform::WaitAny::Timeout => return Next::Timeout,
        }
    }
}

fn run(
    rx: Receiver<Job>,
    wake: &platform::Event,
    dir: Option<PathBuf>,
    media_source: Option<String>,
    data_dir: Option<PathBuf>,
) {
    // ARCHITECTURE §3: T2 is MTA.
    let _com = crate::platform::ComMta::init();
    // Media objects live on this thread and are released here when the channel closes.
    let mut media = backend::Backend::new(media_source);
    let mut audio: Option<Audio> = None;
    // The WARP D3D device is created on the first session with artwork and kept: every
    // create/release cycle of a WARP device leaves 3 handles (a thread, an event, an I/O
    // completion port) and ~0.4 MB inside the runtime (measured).
    // The composition graphics device and surfaces built on it stay Warm on T0.
    let mut art_device: Option<SendDevice> = None;
    let mut hud = hud::backend::Backend::default();
    let mut mic = mic::backend::Backend::default();
    let mut mixer = crate::modules::deck::mixer::Backend::default();
    let mut notifications = notifications::backend::Backend::default();
    // pilox.db: opened on demand, closed IDLE_CLOSE after its last use (the receive below
    // times out only while it is open, so nothing wakes at idle).
    // deck.key sits beside pilox.db (the test folder in scripted runs).
    let key_dir = data_dir.clone().or_else(|| dir.clone());
    let mut store = Store::new(data_dir.or_else(|| dir.clone()));
    // Cold: the FPS session exists only while the game strip shows; dropped (stopped) with T2.
    let mut fps: Option<platform::etw::FpsSession> = None;
    // Cold: the telemetry sampler (a child process and its reader thread) while asked for.
    let mut sampler: Option<platform::telemetry::Sampler> = None;
    // Cold: the export watch exists only while an export is tracked.
    let mut creator = creator_backend::Backend::default();
    // Cold: the agents log tail exists only while settings.json names a file.
    let mut tail: Option<crate::modules::agents::tail::Tail> = None;
    // Cold: the guard process exists only while the dock hides the Windows taskbar.
    let mut bar = platform::guard::Bar::default();
    // A volume drag is one action: one log line, again after a pause.
    let mut volume_logged: Option<std::time::Instant> = None;
    // `--log-lyrics` only: the file is opened by the first line T0 sends (at start-up).
    let mut lyrics_log: Option<std::fs::File> = None;
    // Resident once opened: Windows Focus's change subscription (no thread, no polling).
    let mut focus_watch: Option<platform::focus_session::FocusWatch> = None;
    // settings.json is there and could not be opened: this run must not replace it.
    let mut settings_locked = false;
    loop {
        if store.take_replaced() {
            post_event(AppEvent::Notice(db::REPLACED_TEXT));
        }
        let watches = [creator.event(), tail.as_ref().map(|t| t.event())];
        let job = match next_job(&rx, wake, watches, store.wait()) {
            Next::Job(j) => j,
            Next::Timeout => {
                store.close_if_idle();
                continue;
            }
            Next::Watch(0) => {
                creator.on_signal();
                continue;
            }
            Next::Watch(_) => {
                if let Some(t) = &mut tail {
                    if !t.on_signal() {
                        log!("agents: log tail ended");
                        tail = None;
                    }
                }
                continue;
            }
            Next::Closed => break,
        };
        match job {
            Job::Join(t) => {
                let _ = t.join();
            }
            Job::P8(j) => p8_job(j, &mut tail, &mut bar, key_dir.as_deref()),
            Job::Web(j) => web_job(j),
            Job::Creator(j) => creator.handle(j),
            Job::LoadSettings => {
                let mut s = match &dir {
                    Some(d) => settings::load(d),
                    None => Settings::default(),
                };
                settings_locked = s.trouble == Some(settings::Trouble::Locked);
                if let Some(t) = s.trouble {
                    log!("settings: file {t:?}");
                }
                // Scripts compare with the plain defaults.
                if s.first_run && !platform::instance::test() {
                    platform::locale::region().dress_settings(&mut s);
                }
                let fonts = dir.as_deref().map(settings::user_fonts).unwrap_or_default();
                if !fonts.is_empty() {
                    post_event(AppEvent::UserFonts(fonts));
                }
                post_event(AppEvent::SettingsLoaded(Box::new(s)));
            }
            Job::SaveSettings(_) if settings_locked => log!("settings: file locked, not saved"),
            Job::SaveSettings(bytes) => match &dir {
                Some(d) => {
                    if let Err(e) = settings::write_atomic(d, &bytes) {
                        log!("settings: write failed: {e}");
                    }
                }
                None => log!("settings: APPDATA not set, not saved"),
            },
            Job::Media(j) => media.handle(j, dir.as_deref()),
            Job::CreateArtworkDevice => {
                if art_device.is_none() {
                    match artwork::create_device() {
                        Ok(d) => art_device = Some(d),
                        Err(e) => log!("artwork device failed: {:?}", e.code()),
                    }
                }
                let ev = match &art_device {
                    Some(d) => MediaEvent::Device(Box::new(d.share())),
                    None => MediaEvent::DeviceFailed,
                };
                post_event(AppEvent::Media(ev));
            }
            Job::TrimWorkingSet => platform::trim_working_set(),
            Job::ReleaseArtworkDevice => {
                if let Some(d) = &art_device {
                    if let Err(e) = artwork::trim_device(d) {
                        log!("artwork device trim failed: {:?}", e.code());
                    }
                }
                platform::trim_working_set();
            }
            Job::MochiSprites(px) => {
                let faces: windows::core::Result<Vec<Vec<u8>>> = crate::render::mochi::LAYERS
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        platform::wic::decode_sprite(l.4, crate::render::mochi::layer_px(i, px))
                    })
                    .collect();
                match faces {
                    Ok(f) => {
                        post_event(AppEvent::MochiSprites(px, f));
                    }
                    Err(e) => log!("mochi: decode failed {:?}", e.code()),
                }
            }
            Job::AudioOpen => Audio::open(&mut audio),
            Job::AudioOutputs => post_outputs(audio.as_ref()),
            Job::AudioArrivals => audio_arrivals(audio.as_mut()),
            Job::SetOutput(id) => {
                match endpoint::set_default_output(&id) {
                    Ok(()) => log!("audio: default output changed"),
                    Err(e) => {
                        log!(
                            "audio: default output change failed hr=0x{:08X}, opening sound settings",
                            e.code().0 as u32
                        );
                        let ok = platform::appbar::shell_open("ms-settings:sound");
                        log!("audio: sound settings open ok={ok}");
                    }
                }
                post_outputs(audio.as_ref());
            }
            Job::Hud(j) => hud.handle(j),
            Job::Mic(j) => mic.handle(j),
            Job::Mixer(j) => mixer.handle(j),
            Job::Notifications(j) => notifications.handle(j),
            Job::SavePng {
                path,
                w,
                h,
                pixels,
                copy_to,
            } => {
                if let Some(owner) = copy_to {
                    let owner = windows::Win32::Foundation::HWND(owner as *mut _);
                    if let Err(e) = platform::clipboard::set_dib(owner, w, h, &pixels) {
                        log!("capture: clipboard failed {:?}", e.code());
                    }
                }
                save_png(path, w, h, &pixels)
            }
            Job::Grab(monitor) => {
                let r = platform::wgc::grab_monitor(monitor).map_err(|e| e.code());
                post_event(AppEvent::Capture(
                    crate::modules::capture::CaptureEvent::Frame(r),
                ));
            }
            Job::LyricsLog(line) => lyrics_log_line(&mut lyrics_log, &line),
            Job::WriteFile(path, bytes) => {
                if let Err(e) = std::fs::write(&path, bytes) {
                    log!("tools: sink write failed: {}", e.kind());
                }
            }
            Job::Clipboard(j) => clip_backend::handle(j, &mut store),
            Job::Shelf(j) => shelf_backend::handle(j, &mut store),
            Job::Reminders(j) => reminder_job(j, &mut store),
            Job::Todo(j) => todo_job(j, &mut store),
            Job::Weather { lat, lon } => {
                let w = weather(lat, lon);
                if w.is_none() {
                    log!("weather: request failed");
                }
                post_event(AppEvent::Weather(w));
            }
            Job::Photo { path, px, pick } => {
                let current = path.or_else(newest_picture);
                let decode = |p: PathBuf| {
                    let (pixels, taken) = platform::wic::decode_file_square(&p, px).ok()?;
                    let day = taken.or_else(|| written_day(&p));
                    Some(Picture {
                        px,
                        pixels,
                        day,
                        path: p,
                    })
                };
                let picture = match pick {
                    PhotoPick::Shown => current.and_then(decode),
                    PhotoPick::Next => current.and_then(|c| {
                        let dir = c.parent()?.to_path_buf();
                        let name = c.file_name()?.to_string_lossy().into_owned();
                        let names = picture_names(&dir);
                        let from = cells::next_picture(&names, Some(&name))?;
                        first_decoded(&dir, &names, from, Some(&name), decode)
                    }),
                    PhotoPick::FirstIn(dir) => {
                        let names = picture_names(&dir);
                        first_decoded(&dir, &names, 0, None, decode)
                    }
                };
                if picture.is_none() {
                    log!("photo: no picture");
                }
                post_event(AppEvent::Photo(picture));
            }
            Job::FpsStart(pid) => {
                if fps.is_none() {
                    match platform::etw::FpsSession::start(pid) {
                        Ok(f) => fps = Some(f),
                        Err(e) => {
                            log!("fps: unavailable {:?}", e);
                            post_event(AppEvent::FpsProbe(Some(e)));
                        }
                    }
                }
            }
            Job::FpsPid(pid) => {
                if let Some(f) = &fps {
                    f.set_pid(pid);
                }
            }
            Job::FpsStop => fps = None,
            Job::Sampler(opts) => {
                if sampler.take().is_some() {
                    log!("telemetry: sampler joined");
                }
                if let Some(o) = opts {
                    match platform::telemetry::Sampler::start(o, telemetry_sink) {
                        Ok(s) => sampler = Some(s),
                        Err(e) => log!("telemetry: sampler failed {:?}", e.code()),
                    }
                }
            }
            Job::FocusWatch => {
                if focus_watch.is_none() {
                    match platform::focus_session::FocusWatch::open(focus_sink) {
                        Ok((w, on)) => {
                            log!("focus: windows focus watch on (active={on})");
                            focus_watch = Some(w);
                            post_event(AppEvent::WindowsFocus(on));
                        }
                        Err(e) => log!(
                            "focus: windows focus unavailable hr=0x{:08X} (Pilox focus only)",
                            e.code().0 as u32
                        ),
                    }
                }
            }
            Job::EtwCleanup => {
                if platform::etw::stop_stale() {
                    log!("fps: stopped a session left by an earlier run");
                }
            }
            Job::EtwProbe => {
                let probe = platform::etw::FpsSession::start(0).err();
                log!("fps: probe {:?}", probe);
                post_event(AppEvent::FpsProbe(probe));
            }
            Job::SetMute(m) => {
                let r = match audio.as_ref().and_then(|a| a.render.as_ref()) {
                    Some(r) => r.set_mute(m).map_err(|e| e.code()),
                    None => Err(windows::Win32::Foundation::E_UNEXPECTED),
                };
                match r {
                    Ok(()) => log!("control: mute={m} ok"),
                    Err(hr) => log!("control: mute hr=0x{:08X}", hr.0 as u32),
                }
            }
            Job::SetVolume(v) => {
                let outcome = match audio.as_ref().and_then(|a| a.render.as_ref()) {
                    Some(r) => r.set_scalar(v).map_err(|e| e.code()),
                    None => Err(windows::Win32::Foundation::E_UNEXPECTED),
                };
                let now = std::time::Instant::now();
                let quiet = outcome.is_ok()
                    && volume_logged.is_some_and(|t| now.duration_since(t).as_millis() < 1500);
                if !quiet {
                    match outcome {
                        Ok(()) => log!(
                            "control: volume level={:.0} api=IAudioEndpointVolume ok",
                            v * 100.0
                        ),
                        Err(hr) => log!(
                            "control: volume api=IAudioEndpointVolume hr=0x{:08X}",
                            hr.0 as u32
                        ),
                    }
                }
                volume_logged = Some(now);
            }
        }
    }
}

/// File the settings export goes to (and the import comes from), under Documents\Pilox.
const EXPORT_NAME: &str = "pilox-settings.json";

/// The agents' hook setup. The owner's profile is resolved here, on T2, and nowhere else.
fn agents_setup(op: AgentsSetup) {
    use crate::modules::agents::{connect, AgentEvent};
    use connect::Status;
    let lad = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let exe = platform::package::exe_for_others()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "pilox.exe".into());
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        log!("agents: setup has no profile folder");
        let none = Status::Failed("No profile folder");
        post_event(AppEvent::Agents(AgentEvent::Setup(connect::Statuses {
            claude: none.clone(),
            codex: none,
            antigravity: false,
        })));
        return;
    };
    let changed = match op {
        AgentsSetup::Status => None,
        AgentsSetup::Connect(a) => Some((a, connect::connect(&home, a, &exe), "connect")),
        AgentsSetup::Disconnect(a) => Some((a, connect::disconnect(&home, a), "disconnect")),
    };
    let mut s = connect::statuses(&home, lad.as_deref(), &exe);
    if let Some((a, r, what)) = changed {
        // The agent and the outcome only: never a path or the file's text.
        log!("agents: {what} {} ok={}", a.name(), r.is_ok());
        if let Err(e) = r {
            match a {
                connect::Agent::Claude => s.claude = Status::Failed(e),
                connect::Agent::Codex => s.codex = Status::Failed(e),
            }
        }
    }
    post_event(AppEvent::Agents(AgentEvent::Setup(s)));
}

/// The agents' usage limits. The owner's profile is resolved here, on T2, and nowhere else.
fn agents_usage() {
    use crate::modules::agents::{connect::Agent, usage, AgentEvent};
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return;
    };
    let read = [Agent::Claude, Agent::Codex].map(|a| usage::read(&home, a));
    // Whether there was something to read, never what.
    log!(
        "agents: usage claude={} codex={}",
        read[0].is_some(),
        read[1].is_some()
    );
    post_event(AppEvent::Agents(AgentEvent::Usage(read)));
}

/// The adapters and the firewall as Settings › Remote shows them. Reads only.
fn deck_status(saved: &str) -> crate::modules::deck::RemoteStatus {
    let adapters = platform::net::lan_adapters();
    let (_, chosen) = crate::modules::deck::choose_adapter(&adapters, saved);
    let firewall = std::env::current_exe()
        .ok()
        .map(|exe| platform::firewall::status(&exe));
    crate::modules::deck::RemoteStatus {
        adapters,
        chosen,
        firewall,
    }
}

/// Phase 8's T2 work: blocking calls (sockets, files, the shell) kept off T0.
fn p8_job(
    job: P8Job,
    tail: &mut Option<crate::modules::agents::tail::Tail>,
    bar: &mut platform::guard::Bar,
    key_dir: Option<&Path>,
) {
    use crate::modules::deck::{server::Server, DeckEvent, NetChoice};
    use crate::modules::taskbar::TaskbarEvent;
    use crate::store::deck_key;
    match job {
        P8Job::DeckStart { mut cfg, test_dir } => {
            if !crate::modules::deck::seal::available() {
                log!("deck: no cipher in this Windows, not started");
                post_event(AppEvent::Deck(DeckEvent::NoCipher));
                return;
            }
            cfg.upload_dir = match &test_dir {
                Some(d) => d.join("uploads"),
                None => match platform::known_downloads() {
                    Some(d) => d.join("Pilox"),
                    None => {
                        log!("deck: no Downloads folder");
                        post_event(AppEvent::Deck(DeckEvent::Failed(0)));
                        return;
                    }
                },
            };
            let key = match key_dir {
                Some(d) => deck_key::load_or_create(d),
                None => deck_key::fresh(),
            };
            let Some(key) = key else {
                log!("deck: no random key");
                post_event(AppEvent::Deck(DeckEvent::Failed(0)));
                return;
            };
            cfg.key = key;
            cfg.key_dir = key_dir.map(Path::to_path_buf);
            // Reads only: the adapter list, the network categories and the firewall rules.
            let status = deck_status(&cfg.adapter);
            if cfg.auto_lan {
                let (choice, _) =
                    crate::modules::deck::choose_adapter(&status.adapters, &cfg.adapter);
                match choice {
                    NetChoice::Bind(a) => {
                        // Which kind of address, never the address.
                        log!("deck: binding the chosen adapter's LAN address");
                        cfg.addr = a;
                    }
                    other => {
                        log!("deck: network {other:?}, not started");
                        post_event(AppEvent::Deck(DeckEvent::Status(status)));
                        post_event(AppEvent::Deck(DeckEvent::Network(other)));
                        return;
                    }
                }
            }
            post_event(AppEvent::Deck(DeckEvent::Status(status)));
            match Server::start(*cfg) {
                Ok(s) => {
                    // Test aid: the scripts read the page address from the test data folder.
                    if let Some(d) = &test_dir {
                        let url = crate::modules::deck::page_url(s.addr(), s.port());
                        let _ = std::fs::create_dir_all(d);
                        let _ = std::fs::write(d.join(DECK_URL_FILE), url);
                    }
                    post_event(AppEvent::Deck(DeckEvent::Started(Box::new(s))));
                }
                Err(e) => {
                    let code = e.raw_os_error().unwrap_or(0);
                    log!("deck: bind failed {code}");
                    post_event(AppEvent::Deck(DeckEvent::Failed(code)));
                }
            }
        }
        P8Job::NetProbe => {
            let list = platform::net::lan_adapters();
            match crate::modules::deck::choose_adapter(&list, "auto").0 {
                NetChoice::Bind(_) => log!(
                    "deck: network probe adapters={} choice=LAN address",
                    list.len()
                ),
                other => log!(
                    "deck: network probe adapters={} choice={other:?}",
                    list.len()
                ),
            }
        }
        P8Job::DeckStatus { adapter } => {
            let s = deck_status(&adapter);
            log!(
                "deck: status adapters={} firewall={:?}",
                s.adapters.len(),
                s.firewall
            );
            post_event(AppEvent::Deck(DeckEvent::Status(s)));
        }
        P8Job::DeckNewCode(held) => {
            let Some(pin) = deck_key::fresh_pin() else {
                log!("deck: no random PIN");
                return;
            };
            let k = deck_key::update(key_dir, &held, |k| k.pin = pin);
            log!("deck: new code");
            post_event(AppEvent::Deck(DeckEvent::NewCode(k)));
        }
        P8Job::DeckForget(held, id) => {
            let k = deck_key::update(key_dir, &held, |k| k.remove(id));
            log!("deck: phone removed, {} left", k.phones.len());
            post_event(AppEvent::Deck(DeckEvent::Key(k)));
        }
        P8Job::DeckKeyRead => {
            if let Some(k) = key_dir.and_then(deck_key::load_or_create) {
                post_event(AppEvent::Deck(DeckEvent::KeyRead(k)));
            }
        }
        P8Job::Startup(set) => {
            use platform::autostart::{package_task, Startup};
            let now = package_task(set).unwrap_or_else(|e| {
                log!("startup task: {:?}", e.code());
                Startup::Off
            });
            if set == Some(true) && now == Startup::Blocked {
                // Switched off in Windows' own list, where alone it can be switched on again.
                platform::appbar::shell_open("ms-settings:startupapps");
            }
            post_event(AppEvent::Startup(now == Startup::On));
        }
        P8Job::FirewallAllow => {
            // The UAC prompt waits for the owner (minutes, maybe): a short-lived thread of
            // its own waits for it, so T2 keeps serving every other job meanwhile.
            let spawned = std::thread::Builder::new()
                .name("pilox-fw-allow".into())
                .stack_size(256 * 1024)
                .spawn(|| {
                    // ShellExecuteEx may hand the verb to shell extensions: an STA, as it asks.
                    let _com = platform::ComSta::init();
                    let outcome = match std::env::current_exe() {
                        Ok(exe) => platform::firewall::allow(&exe),
                        Err(_) => platform::firewall::AllowOutcome::Failed,
                    };
                    log!("firewall: allow {outcome:?}");
                    post_event(AppEvent::Deck(DeckEvent::FirewallAllow(outcome)));
                });
            if spawned.is_err() {
                log!("firewall: allow thread not started");
                post_event(AppEvent::Deck(DeckEvent::FirewallAllow(
                    platform::firewall::AllowOutcome::Failed,
                )));
            }
        }
        P8Job::Power(p) => {
            use crate::modules::deck::remote::PowerAction;
            let ok = match p {
                PowerAction::Lock => platform::power::lock_workstation(),
                PowerAction::DisplayOff => platform::power::display_off(),
                PowerAction::Sleep => platform::power::sleep(),
                PowerAction::Restart => platform::power::end_session(true),
                PowerAction::Shutdown => platform::power::end_session(false),
            };
            log!("deck: power {p:?} ok={ok}");
        }
        P8Job::SystemInfo => {
            let (gpu, ram_total) = platform::system::gpu_and_ram();
            post_event(AppEvent::Deck(DeckEvent::SystemInfo { gpu, ram_total }));
        }
        P8Job::LauncherApps => {
            post_event(AppEvent::Deck(DeckEvent::LauncherApps(
                platform::launcher::common_apps(),
            )));
        }
        P8Job::AppCatalog => {
            post_event(AppEvent::Deck(DeckEvent::Catalog(
                platform::launcher::catalog(crate::modules::deck::apps::MAX_CATALOG),
            )));
        }
        P8Job::AppsInfo { targets, icons } => {
            let open = platform::appbar::running_apps();
            let pids: Vec<u32> = open.iter().map(|w| w.pid).collect();
            let running = platform::launcher::running(&targets, &pids);
            let running = targets
                .iter()
                .zip(running)
                .filter(|(_, on)| *on)
                .map(|(t, _)| crate::modules::deck::apps::key(t))
                .collect();
            let windows = open
                .into_iter()
                .map(|w| {
                    let path = platform::procs::image_path(w.pid).unwrap_or_default();
                    let name = platform::procs::file_description(&path)
                        .unwrap_or(w.name)
                        .chars()
                        .take(40)
                        .collect();
                    crate::modules::deck::apps::AppWindow {
                        hwnd: w.hwnd,
                        name,
                        title: w.title,
                        path,
                        active: w.active,
                    }
                })
                .collect();
            post_event(AppEvent::Deck(DeckEvent::AppsInfo {
                running,
                icons: app_icons(&icons),
                windows,
            }));
        }
        P8Job::DeckOffer(paths) => {
            post_event(AppEvent::Deck(DeckEvent::Offered(offer_sizes(paths))));
        }
        P8Job::DeckOfferDir(dir) => {
            let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map(|rd| {
                    rd.filter_map(|e| e.ok().map(|e| e.path()))
                        .take(crate::modules::deck::MAX_SHARED)
                        .collect()
                })
                .unwrap_or_default();
            paths.sort();
            post_event(AppEvent::Deck(DeckEvent::Offered(offer_sizes(paths))));
        }
        P8Job::DeckOfferCheck(files) => {
            let now = files
                .into_iter()
                .map(|(id, p)| (id, file_len(&p)))
                .collect();
            post_event(AppEvent::Deck(DeckEvent::OfferChecked(now)));
        }
        P8Job::FocusWindow(hwnd) => {
            let ok = platform::appbar::bring_to_front(hwnd);
            log!("deck: window focus ok={ok}");
        }
        P8Job::DeckStop(s, test_dir) => {
            drop(s);
            if let Some(d) = test_dir {
                let _ = std::fs::remove_file(d.join(DECK_URL_FILE));
            }
        }
        P8Job::AgentFocus(pid) => {
            let ok = platform::appbar::focus_process_tree(pid);
            log!("agents: focus found={ok}");
        }
        P8Job::AgentsSetup(op) => agents_setup(op),
        P8Job::AgentsUsage => agents_usage(),
        P8Job::Calendar(link) => {
            post_event(AppEvent::Calendar(calendar_feed(&link)));
        }
        P8Job::AgentsTail(path) => {
            *tail = path.and_then(|p| crate::modules::agents::tail::Tail::open(&p));
            log!(
                "agents: log tail {}",
                if tail.is_some() { "on" } else { "off" }
            );
        }
        P8Job::Open(target) => {
            let ok = platform::appbar::shell_open(&target);
            log!("launcher: open ok={ok}");
        }
        P8Job::OpenFirst(targets) => {
            let at = targets
                .iter()
                .position(|t| platform::appbar::shell_open_quiet(t));
            log!("launcher: open first ok={} at={at:?}", at.is_some());
        }
        P8Job::Taskbar {
            trigger,
            enabled,
            dir,
        } => bar.rule(trigger, enabled, &dir),
        P8Job::TrayIcon { hwnd, msg } => match platform::tray::put(hwnd, msg) {
            Ok(()) => log!("tray: icon there"),
            Err(e) => log!("tray: icon unavailable {:?}", e.code()),
        },
        P8Job::DockApps => {
            post_event(AppEvent::Taskbar(TaskbarEvent::Apps(
                platform::appbar::pins(),
                platform::appbar::dock_windows(),
            )));
        }
        P8Job::DockIcons(px, list) => {
            let mut out = Vec::with_capacity(list.len());
            for chunk in list.chunks(platform::appicon::MAX_THUMBS) {
                let from: Vec<&str> = chunk.iter().map(|(_, p)| p.as_str()).collect();
                let images = platform::appicon::thumbnails_isolated(&from, px);
                out.extend(chunk.iter().map(|(k, _)| k.clone()).zip(images));
            }
            log!(
                "taskbar: icons made={} of {}",
                out.iter().filter(|(_, i)| i.is_some()).count(),
                out.len()
            );
            post_event(AppEvent::Taskbar(TaskbarEvent::Icons(px, out)));
        }
        P8Job::DockPlace { hwnd, msg, edge } => {
            let t = std::time::Instant::now();
            platform::appbar::dock_place(hwnd, msg, edge);
            log!(
                "taskbar: place {} in {} ms",
                match edge {
                    DockEdge::Watch => "watched",
                    DockEdge::Leave => "given back",
                },
                t.elapsed().as_millis()
            );
        }
        P8Job::DockFlyout(which) => platform::appbar::toggle_flyout(which),
        P8Job::DockPopup(at) => {
            let t = std::time::Instant::now();
            let ok = platform::tray_popup::toggle(at);
            log!("taskbar: tray popup={ok} in {} ms", t.elapsed().as_millis());
            // UI Automation is needed for this one press.
            platform::free_unused_libraries();
            if !ok {
                post_event(AppEvent::Taskbar(TaskbarEvent::NoPopup));
            }
        }
        P8Job::DockTray(true) => {
            let front = platform::appbar::borrow_taskbar();
            log!("taskbar: tray in front={front}");
            if !front {
                post_event(AppEvent::Taskbar(TaskbarEvent::LoanRefused));
            }
        }
        P8Job::DockTray(false) => platform::appbar::show_taskbar(false),
        P8Job::WallpaperPicture(file, dir) => {
            let r = match &file {
                Some(f) => platform::wallpaper::set(f, &dir),
                None => platform::wallpaper::restore(&dir),
            };
            if let Err(e) = &r {
                log!("wallpaper: picture {:?}", e.code());
            }
            post_event(AppEvent::Wallpaper(
                crate::modules::wallpaper::WallpaperEvent::PictureSet(r.is_ok()),
            ));
        }
        P8Job::ExportSettings(bytes) => {
            let r = match platform::known_documents() {
                Some(d) => {
                    let d = d.join("Pilox");
                    std::fs::create_dir_all(&d)
                        .and_then(|()| settings::write_named_atomic(&d, EXPORT_NAME, &bytes))
                }
                None => Err(std::io::ErrorKind::NotFound.into()),
            };
            match &r {
                Ok(()) => log!("settings: exported"),
                Err(e) => log!("settings: export failed: {}", e.kind()),
            }
            post_event(AppEvent::SettingsIo {
                export: true,
                ok: r.is_ok(),
            });
        }
        P8Job::ImportSettings => {
            let bytes = platform::known_documents()
                .and_then(|d| std::fs::read(d.join("Pilox").join(EXPORT_NAME)).ok());
            match bytes {
                Some(b) => {
                    post_event(AppEvent::SettingsImported(b));
                }
                None => {
                    log!("settings: nothing to import");
                    post_event(AppEvent::SettingsIo {
                        export: false,
                        ok: false,
                    });
                }
            }
        }
    }
}

/// The page address file the Deck writes into the `--data-dir` test folder (scripts only).
pub const DECK_URL_FILE: &str = "deck-url.txt";

/// The web drawer's T2 work (ARCHITECTURE §9.13): the loader DLL is loaded and freed here so
/// T0 does no file work for it.
fn web_job(job: WebJob) {
    use crate::modules::webdrawer::WebEvent;
    use crate::platform::webview::{loader_mapped, Loader};
    match job {
        WebJob::Load(user_data) => {
            if let Err(e) = std::fs::create_dir_all(&user_data) {
                log!("web: user data folder not created: {}", e.kind());
            }
            let r = Loader::load();
            match &r {
                Ok(_) => log!("web: loader loaded"),
                Err(e) => log!("web: unavailable {e:?}"),
            }
            post_event(AppEvent::Web(WebEvent::Loaded(r.map(Box::new))));
        }
        WebJob::Free(loader) => {
            drop(loader);
            log!("web: loader freed mapped={}", loader_mapped());
            post_event(AppEvent::Web(WebEvent::Freed));
        }
        WebJob::Reap => {
            let n = platform::procs::reap_webview_children();
            log!("web: reaped {n}");
        }
    }
}

/// The local day numbers of UTC due times, sorted (a summer-time change can reorder two).
fn local_days(dues: &[i64]) -> Vec<i64> {
    let mut days: Vec<i64> = dues.iter().filter_map(|d| local_day(*d)).collect();
    days.sort_unstable();
    days
}

/// The local day number of a UTC FILETIME.
fn local_day(utc: i64) -> Option<i64> {
    let t = platform::time::local_of(utc)?;
    Some(crate::modules::widgets::calendar::day_number(
        i64::from(t.wYear),
        t.wMonth as u8,
        t.wDay as u8,
    ))
}

/// Reminder rows; every change answers with the soonest few (the first arms T0's timer).
fn reminder_job(job: ReminderJob, store: &mut Store) {
    let now = platform::filetime_now();
    let load = matches!(job, ReminderJob::Load);
    if load && !store.exists() {
        // Nothing stored yet: no file is created and no handle is opened at start-up.
        return;
    }
    let Some(c) = store.conn() else {
        if matches!(job, ReminderJob::Add { .. }) {
            post_event(AppEvent::Notice(db::NOT_SAVED_TEXT));
        }
        return;
    };
    let r = match job {
        ReminderJob::Load => Ok(()),
        ReminderJob::Add { due, text } => db::reminder_add(c, due, &text, now).map(|id| {
            if id.is_none() {
                post_event(AppEvent::Reminders(ReminderEvent::Refused));
            }
        }),
        ReminderJob::Snooze { id, due } => db::reminder_snooze(c, id, due),
        ReminderJob::Done { id } => db::reminder_done(c, id, now),
        ReminderJob::Undo { id } => db::reminder_undo(c, id).map(|ok| {
            if !ok {
                post_event(AppEvent::Reminders(ReminderEvent::Refused));
            }
        }),
    };
    if let Err(e) = r {
        log!("reminders: store failed {}", e.code);
    }
    let total = db::reminder_count(c).unwrap_or(0);
    let days = match db::reminder_dues(c) {
        Ok(dues) => local_days(&dues),
        Err(e) => {
            log!("reminders: dues failed {}", e.code);
            Vec::new()
        }
    };
    match db::reminder_list(c, crate::modules::reminders::LIST_ROWS) {
        Ok(rows) => {
            post_event(AppEvent::Reminders(ReminderEvent::State(rows, total, days)));
        }
        Err(e) => log!("reminders: list failed {}", e.code),
    }
    post_history(c, now);
    if load {
        store.close();
    }
}

/// Completed rows older than `db::DONE_KEEP_DAYS` go; T0 gets today's and the days with a
/// completion (both stores, after a change of either).
fn post_history(c: &crate::platform::sqlite::Connection, now: i64) {
    const DAY: i64 = 86_400 * 10_000_000;
    let since = now - db::DONE_KEEP_DAYS * DAY;
    if let Err(e) = db::done_prune(c, since) {
        log!("reminders: prune failed {}", e.code);
    }
    let rows = match db::done_since(c, since) {
        Ok(r) => r,
        Err(e) => {
            log!("reminders: history failed {}", e.code);
            return;
        }
    };
    let Some(today) = local_day(now) else {
        return;
    };
    let mut days = Vec::with_capacity(rows.len().min(db::DONE_KEEP_DAYS as usize + 1));
    let mut today_rows = Vec::new();
    for r in rows {
        let Some(day) = local_day(r.done) else {
            continue;
        };
        if !days.contains(&day) {
            days.push(day);
        }
        if day == today {
            today_rows.push(r);
        }
    }
    days.sort_unstable();
    post_event(AppEvent::Reminders(ReminderEvent::History(
        crate::modules::reminders::History {
            rows: today_rows,
            today,
            days,
        },
    )));
}

fn telemetry_sink(s: crate::modules::widgets::cells::Stats) {
    post_event(AppEvent::Telemetry(s));
}

/// To-do rows; every change answers with the first open items.
fn todo_job(job: TodoJob, store: &mut Store) {
    let load = matches!(job, TodoJob::Load);
    if load && !store.exists() {
        return;
    }
    let Some(c) = store.conn() else {
        if matches!(job, TodoJob::Add(_)) {
            post_event(AppEvent::Notice(db::NOT_SAVED_TEXT));
        }
        return;
    };
    let r = match job {
        TodoJob::Load => Ok(()),
        TodoJob::Add(text) => db::todo_add(c, &text, platform::filetime_now()).map(|id| {
            if id.is_none() {
                log!("todo: list full");
            }
        }),
        TodoJob::Done(id) => db::todo_done(c, id, platform::filetime_now()),
        TodoJob::Undo(id) => db::todo_undo(c, id).map(|ok| {
            if !ok {
                log!("todo: list full");
            }
        }),
    };
    if let Err(e) = r {
        log!("todo: store failed {}", e.code);
    }
    let total = db::todo_count(c).unwrap_or(0);
    match db::todo_list(c, crate::modules::reminders::LIST_ROWS) {
        Ok(rows) => {
            post_event(AppEvent::Todos(rows, total));
        }
        Err(e) => log!("todo: list failed {}", e.code),
    }
    post_history(c, platform::filetime_now());
    if load {
        store.close();
    }
}

/// Largest weather response read (bytes).
const MAX_WEATHER_BYTES: usize = 16 * 1024;

/// The one Open-Meteo request (ARCHITECTURE §9.11, §9.16 egress point 11). Only latitude and
/// longitude are sent; nothing is logged but the outcome.
fn weather(lat: f32, lon: f32) -> Option<crate::modules::widgets::cells::WeatherNow> {
    let url = crate::modules::widgets::cells::weather_url(lat, lon);
    let body = http_text(&url, HTTP_WAIT).ok()?.to_string_lossy();
    if body.len() > MAX_WEATHER_BYTES {
        return None;
    }
    crate::modules::widgets::cells::parse_weather(body.as_bytes())
}

/// Largest calendar read (bytes): years of a busy one.
const MAX_CALENDAR_BYTES: usize = 24 * 1024 * 1024;

/// The weather or the calendar has this long to arrive in full: reminders, the clipboard and the
/// settings wait for T2 behind it.
const HTTP_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// The text at `link`, past Windows' HTTP cache: that would keep the owner's place, the calendar's
/// address and what it says on the disk outside Pilox's folder. Given up after `wait`.
fn http_text(
    link: &str,
    wait: std::time::Duration,
) -> windows::core::Result<windows::core::HSTRING> {
    use windows::Foundation::Uri;
    use windows::Web::Http::Filters::{
        HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior,
    };
    use windows::Web::Http::HttpClient;
    let filter = HttpBaseProtocolFilter::new()?;
    let cache = filter.CacheControl()?;
    cache.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
    cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
    let client = HttpClient::Create(&filter)?;
    let op = client.GetStringAsync(&Uri::CreateUri(&windows::core::HSTRING::from(link))?)?;
    let (tx, rx) = std::sync::mpsc::channel();
    op.when(move |r| {
        let _ = tx.send(r);
    })?;
    let r = rx.recv_timeout(wait).unwrap_or_else(|_| {
        let _ = op.Cancel();
        Err(windows::Win32::Foundation::ERROR_TIMEOUT
            .to_hresult()
            .into())
    });
    let _ = client.Close();
    r
}

/// One request for the owner's calendar feed (ARCHITECTURE §9.16 egress point 14). Nothing is
/// sent but the address itself; only the outcome is logged.
fn calendar_feed(link: &str) -> Option<Vec<crate::modules::calendar::Event>> {
    use crate::modules::calendar::{ics, SPAN};
    let body = match http_text(link, HTTP_WAIT) {
        Ok(b) if b.len() <= MAX_CALENDAR_BYTES => b.to_string_lossy(),
        Ok(_) => return None,
        Err(e) => {
            log!("calendar: request failed {:?}", e.code());
            return None;
        }
    };
    if !body.trim_start().starts_with("BEGIN:VCALENDAR") {
        log!("calendar: not a calendar");
        return None;
    }
    // A zone Windows does not know is taken for this PC's.
    let clock = |zone: &str, wall: i64| {
        platform::time::unix_in_zone(zone, wall)
            .or_else(|| platform::time::unix_of_wall(wall))
            .unwrap_or(wall)
    };
    let events = ics::upcoming(&body, platform::time::unix_now(), SPAN, clock);
    log!("calendar: events={}", events.len());
    Some(events)
}

/// Which picture a `Job::Photo` decodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhotoPick {
    /// The one shown (or, with nothing picked, the newest in Pictures).
    Shown,
    /// The next by name in the shown one's folder, wrapping round (the slideshow).
    Next,
    /// The first by name in a folder just chosen.
    FirstIn(PathBuf),
}

/// Files looked at in a picture folder (one level, no recursion): capped.
const MAX_PICTURE_SCAN: usize = 512;
/// What the slideshow and the Pictures fallback take for a picture (the picker's types).
const PICTURE_EXTS: [&str; 10] = [
    "jpg", "jpeg", "png", "bmp", "gif", "tif", "tiff", "webp", "heic", "jxr",
];

fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| PICTURE_EXTS.iter().any(|e| x.eq_ignore_ascii_case(e)))
}

/// The first of `names` from index `from` on (wrapping, `skip` left out) that decodes: a
/// file Windows cannot read does not stop the slideshow on it.
fn first_decoded(
    dir: &Path,
    names: &[String],
    from: usize,
    skip: Option<&str>,
    decode: impl Fn(PathBuf) -> Option<Picture>,
) -> Option<Picture> {
    (0..names.len())
        .map(|k| &names[(from + k) % names.len()])
        .filter(|n| skip.is_none_or(|s| !n.eq_ignore_ascii_case(s)))
        .find_map(|n| decode(dir.join(n)))
}

/// The pictures directly in `dir`, by name (case ignored), at most `MAX_PICTURE_SCAN` looked
/// at.
fn picture_names(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .take(MAX_PICTURE_SCAN)
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_picture(p))
        .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The most recently modified .jpg / .jpeg / .png in the user's Pictures folder.
/// The local (month, day) file `p` was last written: a photo's date when it has no EXIF one.
fn written_day(p: &Path) -> Option<(u8, u8)> {
    use std::os::windows::fs::MetadataExt;
    let ticks = i64::try_from(std::fs::metadata(p).ok()?.last_write_time()).ok()?;
    let t = platform::time::local_of(ticks)?;
    Some((u8::try_from(t.wMonth).ok()?, u8::try_from(t.wDay).ok()?))
}

fn newest_picture() -> Option<PathBuf> {
    let dir = platform::known_pictures()?;
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .take(MAX_PICTURE_SCAN)
    {
        let path = e.path();
        if !is_picture(&path) {
            continue;
        }
        let Ok(t) = e.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        if best.as_ref().is_none_or(|(b, _)| t > *b) {
            best = Some((t, path));
        }
    }
    best.map(|(_, p)| p)
}

/// Saves a snip; the default folder is `Pictures\Pilox` (created on demand).
fn save_png(path: Option<PathBuf>, w: u32, h: u32, pixels: &[u8]) {
    let path = match path {
        Some(p) => p,
        None => {
            let Some(dir) = platform::known_pictures().map(|p| p.join("Pilox")) else {
                log!("tools: Pictures folder unavailable");
                return;
            };
            if let Err(e) = std::fs::create_dir_all(&dir) {
                log!("tools: Pictures\\Pilox not created: {}", e.kind());
                return;
            }
            let stamp = platform::time::capture_stamp();
            let mut path = dir.join(format!("Pilox_{stamp}.png"));
            // Two captures in one second keep both files.
            let mut n = 2;
            while path.exists() && n < 100 {
                path = dir.join(format!("Pilox_{stamp}_{n}.png"));
                n += 1;
            }
            path
        }
    };
    match platform::wic::encode_png(&path, w, h, pixels) {
        Ok(()) => log!("tools: snip saved"),
        Err(e) => log!("tools: snip save failed {:?}", e.code()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    #[test]
    fn a_feed_is_asked_for_each_time() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let link = format!("http://{}/a.ics", l.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for n in 0..2 {
                let (mut c, _) = l.accept().unwrap();
                let _ = c.read(&mut [0u8; 4096]);
                // Said to be good for an hour, which a cache would believe.
                let head = "HTTP/1.1 200 OK\r\nCache-Control: max-age=3600\r\nContent-Length: 1";
                let _ = write!(c, "{head}\r\nConnection: close\r\n\r\n{n}");
            }
        });
        for n in ["0", "1"] {
            let got = super::http_text(&link, Duration::from_secs(10)).unwrap();
            assert_eq!(got.to_string_lossy(), n);
        }
        server.join().unwrap();
    }

    #[test]
    fn a_feed_that_never_answers_is_given_up() {
        // Connections are taken by the system; nobody ever reads or writes.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let link = format!("http://{}/a.ics", l.local_addr().unwrap());
        let t = Instant::now();
        let r = super::http_text(&link, Duration::from_millis(300));
        assert!(r.is_err());
        let took = t.elapsed();
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_secs(5),
            "{took:?}"
        );
        drop(l);
    }

    /// Asks Google for a public holiday calendar:
    /// `cargo test reads_a_public_calendar -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network"]
    fn reads_a_public_calendar() {
        let base = "https://calendar.google.com/calendar/ical";
        let feed = "en.indian%23holiday%40group.v.calendar.google.com/public/basic.ics";
        // Holidays are all-day entries, so a good answer holds no meetings.
        let good = super::calendar_feed(&format!("{base}/{feed}"));
        assert_eq!(good, Some(Vec::new()));
        let bad = super::calendar_feed(&format!("{base}/nobody/basic.ics"));
        assert_eq!(bad, None);
    }
}
