//! Creator and streamer tools (ARCHITECTURE §9.9, Phase 7): the obs-websocket v5 link that
//! drives the REC / LIVE pill, and the export progress of Media Encoder (its log tail plus a
//! watched output file). The decisions are pure functions here; the client thread lives in
//! `client.rs`, the T2 side (probe, file watch) in `backend.rs`.
//!
//! Lifecycle: nothing exists while the module is off (the default). While it is on and OBS is
//! not listening, T2 looks at the TCP listener table once per 30 s (no socket is opened); the
//! client thread and its socket exist only while OBS is reachable.

pub mod auth;
pub mod backend;
pub mod client;
pub mod obs;

use windows::core::Result;

use crate::event::AppEvent;
use crate::log;
use crate::worker::Job;

use super::{Ctx, Module, ModuleId};
use backend::CreatorJob;
use obs::{ObsMsg, OutputState, OutputUpdate};

/// One connection attempt per this long while enabled and OBS is not reachable.
pub const RETRY_MS: u32 = 30_000;
/// The output file has been quiet this long: T2 reads the Media Encoder log once.
pub const EXPORT_SETTLE_MS: u32 = 5_000;
/// Default obs-websocket port (OBS Tools > WebSocket Server Settings).
pub const DEFAULT_PORT: u16 = 4455;

/// The client thread's news (posted from it, or from T2's probe).
#[derive(Debug)]
pub enum ObsSignal {
    Connected,
    AuthFailed,
    Msg(ObsMsg),
    /// The session ended (OBS quit, network error, or a shutdown).
    Closed,
}

#[derive(Debug)]
pub enum CreatorEvent {
    /// T2's probe: a connected socket and its shutdown clone, or None (nothing listening).
    Reachable(Option<Box<(std::net::TcpStream, std::net::TcpStream)>>),
    Obs(ObsSignal),
    Export(ExportUpdate),
}

/// The obs-websocket link as the Stream tab shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Off,
    /// Enabled; OBS was not listening at the last probe (next one within `RETRY_MS`).
    Waiting,
    Connecting,
    Connected,
    /// Wrong password: no retry until the module is switched off and on.
    AuthFailed,
}

impl Link {
    pub fn label(self) -> &'static str {
        match self {
            Link::Off => "Off",
            Link::Waiting => "Waiting for OBS",
            Link::Connecting => "Connecting\u{2026}",
            Link::Connected => "Connected",
            Link::AuthFailed => "Wrong password",
        }
    }
}

/// Running time of one output (recording or stream), from its state changes. Pure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputClock {
    pub active: bool,
    pub paused: bool,
    /// Time run before `since_ms`.
    base_ms: u64,
    /// Monotonic ms when it last (re)started running; None while paused or inactive.
    since_ms: Option<u64>,
}

impl OutputClock {
    pub fn apply(&mut self, u: &OutputUpdate, now: u64) {
        if let Some(d) = u.duration_ms {
            // A status answer: the authoritative running time.
            if u.active {
                let paused = u.paused.unwrap_or(false);
                *self = Self {
                    active: true,
                    paused,
                    base_ms: d,
                    since_ms: (!paused).then_some(now),
                };
            } else {
                *self = Self::default();
            }
            return;
        }
        match u.state {
            OutputState::Started if !self.active => {
                *self = Self {
                    active: true,
                    paused: false,
                    base_ms: 0,
                    since_ms: Some(now),
                };
            }
            OutputState::Paused if self.active && !self.paused => {
                self.base_ms = self.elapsed_ms(now);
                self.since_ms = None;
                self.paused = true;
            }
            OutputState::Resumed if self.active && self.paused => {
                self.paused = false;
                self.since_ms = Some(now);
            }
            OutputState::Stopped => *self = Self::default(),
            // Starting, stopping, reconnecting and repeats keep the clock as it is.
            _ => {}
        }
    }

    /// A clock running from `now` (the native recorder: no pause, no status answers).
    pub fn started_at(now: u64) -> Self {
        Self {
            active: true,
            paused: false,
            base_ms: 0,
            since_ms: Some(now),
        }
    }

    pub fn elapsed_ms(&self, now: u64) -> u64 {
        self.base_ms + self.since_ms.map_or(0, |s| now.saturating_sub(s))
    }

    pub fn running(&self) -> bool {
        self.active && !self.paused
    }
}

/// "0:07", "12:34", "1:02:33". Pure.
pub fn clock_label(ms: u64) -> String {
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The pill's line while streaming or recording (the stream wins: it is the public one); None
/// when neither runs. It must fit the 200 DIP pill beside the artwork thumb and the waveform,
/// so a recording during a stream shows in the Stream tab only. Pure.
pub fn pill_label(rec: &OutputClock, live: &OutputClock, now: u64) -> Option<String> {
    if live.active {
        return Some(format!("LIVE {}", clock_label(live.elapsed_ms(now))));
    }
    if rec.active {
        return Some(format!("REC {}", clock_label(rec.elapsed_ms(now))));
    }
    None
}

/// The pill's red dot is dimmed while the shown output is paused. Pure.
pub fn pill_paused(rec: &OutputClock, live: &OutputClock) -> bool {
    !live.active && rec.active && rec.paused
}

/// Delay of the one-shot that redraws the label exactly when its shown second changes; None
/// when the shown clock is not running (paused, or nothing active). Pure.
pub fn next_tick_ms(rec: &OutputClock, live: &OutputClock, now: u64) -> Option<u32> {
    let shown = if live.active { live } else { rec };
    if !shown.running() {
        return None;
    }
    Some(1000 - (shown.elapsed_ms(now) % 1000) as u32)
}

/// What the Media Encoder log's last file-level line says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmeStatus {
    Done,
    Failed,
    Cancelled,
}

/// Reads the newest file-level status line of `AMEEncodingLog.txt`'s tail. Detail lines
/// (" - Output File: …") and queue lines are skipped, so a path or a "Queue Stopped" line after
/// the result never decides it. Pure.
pub fn ame_status(tail: &str) -> Option<AmeStatus> {
    for line in tail.lines().rev() {
        let t = line.trim_start();
        if t.starts_with('-') {
            continue;
        }
        let l = t.to_ascii_lowercase();
        if l.contains("queue") {
            continue;
        }
        if l.contains("successfully encoded") {
            return Some(AmeStatus::Done);
        }
        if l.contains("failed") || l.contains("error") {
            return Some(AmeStatus::Failed);
        }
        if l.contains("cancel") || l.contains("stopped") {
            return Some(AmeStatus::Cancelled);
        }
    }
    None
}

/// "640 KB", "12.4 MB", "3.1 GB". Pure.
pub fn bytes_label(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K * K {
        format!("{} KB", (f / K).round() as u64)
    } else if f < K * K * K {
        format!("{:.1} MB", f / (K * K))
    } else {
        format!("{:.1} GB", f / (K * K * K))
    }
}

/// T2's export news.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportUpdate {
    /// The watched file's size (it grew, or the settle check read it).
    Bytes(u64),
    /// The log has a result newer than the start of the tracking.
    Status(AmeStatus),
    /// The output folder cannot be watched.
    Unavailable,
}

/// The Export tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Off,
    Watching(Option<u64>),
    Finished(AmeStatus),
    Unavailable,
}

impl Export {
    pub fn tracking(self) -> bool {
        matches!(self, Export::Watching(_))
    }

    pub fn label(self, configured: bool) -> String {
        match self {
            Export::Off if configured => "Watch".to_owned(),
            Export::Off => "Not set up".to_owned(),
            Export::Watching(None) => "Waiting for output".to_owned(),
            Export::Watching(Some(n)) => bytes_label(n),
            Export::Finished(AmeStatus::Done) => "Done".to_owned(),
            Export::Finished(AmeStatus::Failed) => "Failed".to_owned(),
            Export::Finished(AmeStatus::Cancelled) => "Cancelled".to_owned(),
            Export::Unavailable => "Folder not found".to_owned(),
        }
    }
}

/// What the app must do after a creator event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CreatorUpdate {
    /// Arm the 30 s retry one-shot.
    pub retry: bool,
    /// The pill line or the Stream tab changed.
    pub redraw: bool,
    /// Export finished: show this alert.
    pub alert: Option<AmeStatus>,
    /// Arm the export settle one-shot.
    pub settle: bool,
}

pub struct CreatorModule {
    pub enabled: bool,
    pub port: u16,
    /// From settings.json only; never logged, never in a Debug print.
    password: String,
    pub link: Link,
    pub rec: OutputClock,
    pub live: OutputClock,
    pub export: Export,
    client: Option<client::ObsClient>,
}

impl std::fmt::Debug for CreatorModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatorModule")
            .field("enabled", &self.enabled)
            .field("link", &self.link)
            .finish_non_exhaustive()
    }
}

fn obs_sink(s: ObsSignal) {
    crate::event::post_event(AppEvent::Creator(CreatorEvent::Obs(s)));
}

impl CreatorModule {
    pub fn new() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            password: String::new(),
            link: Link::Off,
            rec: OutputClock::default(),
            live: OutputClock::default(),
            export: Export::Off,
            client: None,
        }
    }

    /// Settings changed (load, or the Stream tab's OBS tile). Enabling probes at once.
    pub fn configure(&mut self, enabled: bool, port: u16, password: &str, ctx: &Ctx) {
        let changed = enabled != self.enabled || port != self.port || password != self.password;
        self.port = port;
        password.clone_into(&mut self.password);
        if !changed {
            return;
        }
        self.disconnect();
        self.enabled = enabled;
        if enabled {
            self.link = Link::Waiting;
            self.probe(ctx);
        } else {
            self.link = Link::Off;
        }
        log!("obs: enabled={enabled}");
    }

    /// One reachability check on T2 (the 30 s one-shot, or enabling).
    pub fn probe(&self, ctx: &Ctx) {
        if self.enabled && self.client.is_none() && self.link != Link::AuthFailed {
            ctx.worker.send(Job::Creator(CreatorJob::Probe(self.port)));
        }
    }

    fn disconnect(&mut self) {
        if self.client.take().is_some() {
            log!("obs: client joined");
        }
        self.rec = OutputClock::default();
        self.live = OutputClock::default();
    }

    pub fn on_event(&mut self, ev: CreatorEvent, now: u64) -> CreatorUpdate {
        let mut u = CreatorUpdate::default();
        match ev {
            CreatorEvent::Reachable(None) => {
                if self.enabled && self.client.is_none() {
                    self.link = Link::Waiting;
                    u.retry = true;
                    u.redraw = true;
                }
            }
            CreatorEvent::Reachable(Some(pair)) => {
                if !self.enabled || self.client.is_some() {
                    // Switched off meanwhile: the sockets close when the box drops.
                    return u;
                }
                let (stream, shutdown) = *pair;
                match client::ObsClient::start(
                    stream,
                    shutdown,
                    self.port,
                    &self.password,
                    obs_sink,
                ) {
                    Ok(c) => {
                        self.client = Some(c);
                        self.link = Link::Connecting;
                        log!("obs: client started");
                    }
                    Err(e) => {
                        log!("obs: client thread failed {}", e.kind());
                        self.link = Link::Waiting;
                        u.retry = true;
                    }
                }
                u.redraw = true;
            }
            CreatorEvent::Obs(s) => self.on_signal(s, now, &mut u),
            CreatorEvent::Export(e) => {
                if !self.export.tracking() {
                    return u;
                }
                match e {
                    ExportUpdate::Bytes(n) => {
                        self.export = Export::Watching(Some(n));
                        u.settle = true;
                    }
                    ExportUpdate::Status(s) => {
                        self.export = Export::Finished(s);
                        u.alert = Some(s);
                        log!("export: finished {s:?}");
                    }
                    ExportUpdate::Unavailable => self.export = Export::Unavailable,
                }
                u.redraw = true;
            }
        }
        u
    }

    fn on_signal(&mut self, s: ObsSignal, now: u64, u: &mut CreatorUpdate) {
        u.redraw = true;
        match s {
            ObsSignal::Connected => {
                self.link = Link::Connected;
                log!("obs: identified");
            }
            ObsSignal::AuthFailed => {
                self.disconnect();
                self.link = Link::AuthFailed;
                log!("obs: authentication failed");
            }
            ObsSignal::Msg(ObsMsg::Record(o)) => {
                self.rec.apply(&o, now);
                log!("obs: record {:?} active={}", o.state, self.rec.active);
            }
            ObsSignal::Msg(ObsMsg::Stream(o)) => {
                self.live.apply(&o, now);
                log!("obs: stream {:?} active={}", o.state, self.live.active);
            }
            ObsSignal::Msg(_) => u.redraw = false,
            ObsSignal::Closed => {
                if self.link == Link::AuthFailed {
                    return;
                }
                self.disconnect();
                if self.enabled {
                    self.link = Link::Waiting;
                    u.retry = true;
                }
                log!("obs: session closed");
            }
        }
    }

    /// Starts (Some) or stops (None) the export watch on T2.
    pub fn track_export(&mut self, spec: Option<backend::WatchSpec>, ctx: &Ctx) {
        let on = spec.is_some();
        if on == self.export.tracking() {
            return;
        }
        self.export = if on {
            Export::Watching(None)
        } else {
            Export::Off
        };
        ctx.worker.send(Job::Creator(CreatorJob::Watch(spec)));
        log!("export: tracking={on}");
    }

    /// The export settle one-shot fired: T2 reads the size and the log once.
    pub fn export_check(&self, ctx: &Ctx) {
        if self.export.tracking() {
            ctx.worker.send(Job::Creator(CreatorJob::Check));
        }
    }

    /// The watch is no longer needed once the export finished.
    pub fn finish_export(&self, ctx: &Ctx) {
        ctx.worker.send(Job::Creator(CreatorJob::Watch(None)));
    }
}

impl Module for CreatorModule {
    fn id(&self) -> ModuleId {
        ModuleId::Creator
    }

    fn start(&mut self, _ctx: &Ctx) -> Result<()> {
        // Nothing until settings enable it (`configure`).
        Ok(())
    }

    fn on_event(&mut self, _ev: &AppEvent, _ctx: &Ctx) {
        // No panel-only data: the clocks are a few numbers the pill needs.
    }

    fn stop(&mut self, ctx: &Ctx) {
        self.disconnect();
        if self.export.tracking() {
            ctx.worker.send(Job::Creator(CreatorJob::Watch(None)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(state: OutputState, active: bool) -> OutputUpdate {
        OutputUpdate {
            active,
            state,
            paused: None,
            duration_ms: None,
        }
    }

    #[test]
    fn clock_runs_pauses_resumes_and_stops() {
        let mut c = OutputClock::default();
        c.apply(&ev(OutputState::Starting, false), 0);
        assert!(!c.active);
        c.apply(&ev(OutputState::Started, true), 1_000);
        assert_eq!(c.elapsed_ms(4_500), 3_500);
        // A repeated "started" does not restart the clock.
        c.apply(&ev(OutputState::Started, true), 4_000);
        assert_eq!(c.elapsed_ms(4_500), 3_500);
        c.apply(&ev(OutputState::Paused, true), 5_000);
        assert!(c.paused && !c.running());
        assert_eq!(c.elapsed_ms(60_000), 4_000, "frozen while paused");
        c.apply(&ev(OutputState::Resumed, true), 60_000);
        assert_eq!(c.elapsed_ms(61_000), 5_000);
        c.apply(&ev(OutputState::Stopping, true), 62_000);
        assert!(c.active);
        c.apply(&ev(OutputState::Stopped, false), 63_000);
        assert_eq!(c, OutputClock::default());
    }

    #[test]
    fn status_answers_set_the_running_time() {
        let mut c = OutputClock::default();
        c.apply(
            &OutputUpdate {
                active: true,
                state: OutputState::Started,
                paused: Some(false),
                duration_ms: Some(62_000),
            },
            10_000,
        );
        assert_eq!(c.elapsed_ms(11_000), 63_000);
        c.apply(
            &OutputUpdate {
                active: true,
                state: OutputState::Paused,
                paused: Some(true),
                duration_ms: Some(70_000),
            },
            20_000,
        );
        assert!(c.paused);
        assert_eq!(c.elapsed_ms(99_000), 70_000);
        c.apply(
            &OutputUpdate {
                active: false,
                state: OutputState::Stopped,
                paused: None,
                duration_ms: Some(0),
            },
            0,
        );
        assert!(!c.active);
    }

    #[test]
    fn labels_and_the_aligned_one_shot() {
        assert_eq!(clock_label(7_900), "0:07");
        assert_eq!(clock_label(754_000), "12:34");
        assert_eq!(clock_label(3_753_000), "1:02:33");
        let mut rec = OutputClock::default();
        let mut live = OutputClock::default();
        assert_eq!(pill_label(&rec, &live, 0), None);
        assert_eq!(next_tick_ms(&rec, &live, 0), None);
        rec.apply(&ev(OutputState::Started, true), 1_000);
        assert_eq!(pill_label(&rec, &live, 13_250).as_deref(), Some("REC 0:12"));
        assert_eq!(next_tick_ms(&rec, &live, 13_250), Some(750));
        assert_eq!(next_tick_ms(&rec, &live, 13_000), Some(1000));
        live.apply(&ev(OutputState::Started, true), 3_000);
        assert_eq!(
            pill_label(&rec, &live, 64_100).as_deref(),
            Some("LIVE 1:01")
        );
        assert_eq!(next_tick_ms(&rec, &live, 64_100), Some(900), "follows LIVE");
        assert!(!pill_paused(&rec, &live));
        live.apply(&ev(OutputState::Stopped, false), 70_000);
        rec.apply(&ev(OutputState::Paused, true), 70_000);
        assert_eq!(pill_label(&rec, &live, 90_000).as_deref(), Some("REC 1:09"));
        assert!(pill_paused(&rec, &live));
        assert_eq!(
            next_tick_ms(&rec, &live, 90_000),
            None,
            "no timer while paused"
        );
    }

    #[test]
    fn media_encoder_log_tail() {
        let done = "11/17/2026 05:21:22 PM : Queue Started\n - Source File: C:\\failed takes\\Seq 01\n - Output File: C:\\out\\Seq 01.mp4\n - Encoding Time: 00:00:06\n11/17/2026 05:21:28 PM : File Successfully Encoded\n11/17/2026 05:21:28 PM : Queue Stopped\n";
        assert_eq!(ame_status(done), Some(AmeStatus::Done));
        let failed = "x : Queue Started\n - Output File: D:\\a.mp4\nx : Encoding Failed\n";
        assert_eq!(ame_status(failed), Some(AmeStatus::Failed));
        assert_eq!(
            ame_status("x : File Encoding Cancelled by user\nx : Queue Stopped"),
            Some(AmeStatus::Cancelled)
        );
        assert_eq!(
            ame_status(" - Output File: D:\\error\\a.mp4\nx : Queue Started"),
            None
        );
        assert_eq!(ame_status(""), None);
    }

    #[test]
    fn byte_and_export_labels() {
        assert_eq!(bytes_label(640 * 1024), "640 KB");
        assert_eq!(bytes_label(13_002_342), "12.4 MB");
        assert_eq!(bytes_label(3_328_599_655), "3.1 GB");
        assert_eq!(Export::Off.label(false), "Not set up");
        assert_eq!(Export::Off.label(true), "Watch");
        assert_eq!(Export::Watching(Some(2048)).label(true), "2 KB");
        assert!(Export::Watching(None).tracking() && !Export::Finished(AmeStatus::Done).tracking());
        assert_eq!(Link::Waiting.label(), "Waiting for OBS");
    }
}
