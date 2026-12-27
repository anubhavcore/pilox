//! Built-in Screenshot and Region snip (Step 3a, Stream tab). Cold tier: nothing exists at
//! start-up. A click sends one Windows Graphics Capture grab of the pill's monitor to T2
//! (device, capture objects and staging texture live only inside that job); a screenshot then
//! goes straight to the clipboard and `Pictures\Pilox` (on T2), a region snip shows the frozen
//! frame in the overlay until a drag or Esc, and the overlay (window, sections) is destroyed
//! the moment it reports. With `--sink <dir>` (scripts only) results go to files there instead.
//!
//! Recording (Step 3b, Cold tier): the Record tile spawns one thread that owns COM (MTA), Media
//! Foundation, the capture session and the encoder (`platform::mf_record`) and writes
//! `Videos\Pilox\Pilox-YYYYMMDD-HHMMSS.mp4`. T0 only sets the stop event; the thread finalises,
//! releases everything, posts `RecStopped` and exits, and T0 joins it on that event.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;

use windows::core::{Result, HRESULT};
use windows::Win32::Foundation::{HWND, RECT};

use super::{Ctx, Module, ModuleId};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::modules::creator::OutputClock;
use crate::platform::mf_record::{self, EncodePath, Recorder};
use crate::platform::overlay::{Overlay, ToolKind, ToolResult};
use crate::platform::wgc::Frame;
use crate::platform::{ComMta, Event, WaitAny};
use crate::worker::Job;

#[derive(Debug)]
pub enum CaptureEvent {
    /// T2 finished a grab.
    Frame(std::result::Result<Frame, HRESULT>),
    /// The region overlay finished (snip or cancel).
    Snip(ToolResult),
    /// The recording thread wrote its first frame.
    RecStarted { hardware: bool },
    /// The recording thread closed the file, released everything and is exiting.
    RecStopped { ok: bool, bytes: u64 },
    /// The recording could not start (no file is left); the thread is exiting.
    RecFailed(HRESULT),
}

/// The native recording as the Record tile and the pill show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecPhase {
    Off,
    /// Thread running, no frame written yet.
    Starting,
    Recording,
    /// Stop event set; waiting for the thread's report.
    Stopping,
}

/// The recording thread: its stop event and handle (joined once it has reported).
struct Recording {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    Screen,
    Region,
}

enum Phase {
    Idle,
    Grabbing(CaptureKind),
    /// The overlay holds the only copy of the frozen frame.
    Snipping(Overlay),
}

fn snip_sink(r: ToolResult) {
    post_event(AppEvent::Capture(CaptureEvent::Snip(r)));
}

pub struct CaptureModule {
    phase: Phase,
    /// Top-left of the grabbed monitor, virtual-screen pixels.
    origin: (i32, i32),
    sink: Option<PathBuf>,
    rec: Option<Recording>,
    pub rec_phase: RecPhase,
    /// Running time of the native recording; the pill shows it like OBS's.
    pub rec_clock: OutputClock,
}

impl CaptureModule {
    pub fn new(sink: Option<PathBuf>) -> Self {
        Self {
            phase: Phase::Idle,
            origin: (0, 0),
            sink,
            rec: None,
            rec_phase: RecPhase::Off,
            rec_clock: OutputClock::default(),
        }
    }

    /// Pilox windows must stay out of captures: a grab or a recording is running.
    pub fn excluding(&self) -> bool {
        self.busy() || self.rec.is_some()
    }

    /// A recording runs and has not been asked to stop (the pill tap stops it).
    pub fn recording(&self) -> bool {
        matches!(self.rec_phase, RecPhase::Starting | RecPhase::Recording)
    }

    /// Starts recording `monitor` (with system audio when `audio`) on its own thread. False
    /// when one exists or the thread could not be made.
    pub fn rec_start(&mut self, monitor: isize, audio: bool) -> bool {
        if self.rec.is_some() {
            return false;
        }
        let stop = match Event::new(true) {
            Ok(e) => Arc::new(e),
            Err(e) => {
                log!("record: stop event {:?}", e.code());
                return false;
            }
        };
        let s = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("pilox-record".into())
            .spawn(move || record_thread(monitor, audio, &s));
        match spawned {
            Ok(thread) => {
                self.rec = Some(Recording {
                    stop,
                    thread: Some(thread),
                });
                self.rec_phase = RecPhase::Starting;
                log!("record: start");
                true
            }
            Err(_) => {
                log!("record: thread refused");
                false
            }
        }
    }

    /// Asks the thread to stop; it reports `RecStopped` once the file is closed.
    pub fn rec_stop(&mut self) {
        if let Some(r) = &self.rec {
            if self.rec_phase != RecPhase::Stopping {
                r.stop.set();
                self.rec_phase = RecPhase::Stopping;
                log!("record: stop asked");
            }
        }
    }

    /// The thread reported. Started: the clock runs from `now`. Stopped / failed: the thread
    /// is already exiting, so the join returns at once. Returns the confirmation to show.
    pub fn rec_event(&mut self, ev: &CaptureEvent, now: u64) -> Option<&'static str> {
        match *ev {
            CaptureEvent::RecStarted { hardware } => {
                if self.rec_phase == RecPhase::Starting {
                    self.rec_phase = RecPhase::Recording;
                }
                self.rec_clock = OutputClock::started_at(now);
                log!("record: running (hardware encoder: {hardware})");
                None
            }
            CaptureEvent::RecStopped { ok, bytes } => {
                self.rec_join();
                log!("record: stopped ok={ok} bytes={bytes}");
                Some(if ok {
                    "Recording saved"
                } else {
                    "Recording failed"
                })
            }
            CaptureEvent::RecFailed(hr) => {
                self.rec_join();
                log!("record: could not start {hr:?}");
                Some(if hr == crate::platform::mf::MISSING {
                    crate::platform::mf::MISSING_TEXT
                } else {
                    "Recording unavailable"
                })
            }
            CaptureEvent::Frame(_) | CaptureEvent::Snip(_) => None,
        }
    }

    fn rec_join(&mut self) {
        if let Some(mut r) = self.rec.take() {
            if let Some(t) = r.thread.take() {
                let _ = t.join();
            }
        }
        self.rec_phase = RecPhase::Off;
        self.rec_clock = OutputClock::default();
    }

    /// A grab is running (the Screenshot tile says so).
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Grabbing(_))
    }

    /// Starts a grab of `monitor` (HMONITOR, its rectangle) on T2. False while one runs.
    pub fn begin(&mut self, kind: CaptureKind, monitor: (isize, RECT), ctx: &Ctx) -> bool {
        if !matches!(self.phase, Phase::Idle) {
            return false;
        }
        self.origin = (monitor.1.left, monitor.1.top);
        self.phase = Phase::Grabbing(kind);
        ctx.worker.send(Job::Grab(monitor.0));
        log!("capture: {kind:?} grab");
        true
    }

    /// The grab came back. Returns the confirmation to show, if any.
    pub fn frame(
        &mut self,
        r: std::result::Result<Frame, HRESULT>,
        owner: HWND,
        ctx: &Ctx,
    ) -> Option<&'static str> {
        let Phase::Grabbing(kind) = std::mem::replace(&mut self.phase, Phase::Idle) else {
            return None;
        };
        let f = match r {
            Ok(f) => f,
            Err(hr) => {
                log!("capture: grab failed {hr:?}");
                return Some("Capture unavailable");
            }
        };
        log!("capture: {kind:?} {f:?}");
        match kind {
            CaptureKind::Screen => {
                self.deliver(f, "screenshot.png", owner, ctx);
                Some("Screenshot saved")
            }
            CaptureKind::Region => {
                let size = (f.w as i32, f.h as i32);
                // `f` drops at the end of this arm: the overlay keeps its own copy.
                match Overlay::open_frame(ToolKind::Snip, self.origin, size, &f.pixels, snip_sink) {
                    Ok(o) => {
                        self.phase = Phase::Snipping(o);
                        None
                    }
                    Err(e) => {
                        log!("capture: overlay failed {:?}", e.code());
                        Some("Region snip unavailable")
                    }
                }
            }
        }
    }

    /// The overlay reported: destroy it at once (window, both sections), then deliver.
    pub fn snip(&mut self, r: ToolResult, owner: HWND, ctx: &Ctx) -> Option<&'static str> {
        self.phase = Phase::Idle;
        log!("capture: region {r:?}");
        match r {
            ToolResult::Snip { w, h, pixels } => {
                self.deliver(Frame { w, h, pixels }, "region.png", owner, ctx);
                Some("Region copied")
            }
            ToolResult::Colour(_) | ToolResult::Cancelled => None,
        }
    }

    /// `--demo`: completes the open region overlay with a drag from `a` to `b`.
    pub fn demo_complete(&mut self, a: (i32, i32), b: (i32, i32)) {
        if let Phase::Snipping(o) = &mut self.phase {
            o.complete_at(a, b);
        }
    }

    /// `--demo`: what Esc does on the open region overlay.
    pub fn demo_cancel(&mut self) {
        if let Phase::Snipping(o) = &mut self.phase {
            o.cancel();
        }
    }

    /// Clipboard and PNG, both on T2 (a full-screen bitmap is too big to copy on T0).
    fn deliver(&self, f: Frame, sink_name: &str, owner: HWND, ctx: &Ctx) {
        let (path, copy_to) = match &self.sink {
            Some(dir) => (Some(dir.join(sink_name)), None),
            None => (None, Some(owner.0 as isize)),
        };
        ctx.worker.send(Job::SavePng {
            path,
            w: f.w,
            h: f.h,
            pixels: f.pixels,
            copy_to,
        });
        // The grab paged in the capture stack; give the pages back once the PNG is written.
        ctx.worker.send(Job::TrimWorkingSet);
    }
}

impl Module for CaptureModule {
    fn id(&self) -> ModuleId {
        ModuleId::Capture
    }

    fn start(&mut self, _ctx: &Ctx) -> Result<()> {
        Ok(())
    }

    /// Holds no panel data: between uses there is nothing to trim.
    fn on_event(&mut self, _ev: &AppEvent, _ctx: &Ctx) {}

    /// A recording is user work, not panel data: `Trim` leaves it running. Shutdown stops it
    /// and waits for the file to be finalised.
    fn stop(&mut self, _ctx: &Ctx) {
        self.phase = Phase::Idle;
        if let Some(r) = &self.rec {
            r.stop.set();
        }
        self.rec_join();
    }
}

/// The recording thread: COM first, `CoUninitialize` last (after every object is dropped),
/// then the report that lets T0 join it.
fn record_thread(monitor: isize, audio: bool, stop: &Event) {
    let com = ComMta::init();
    let r = record(monitor, audio, stop);
    crate::platform::free_unused_libraries();
    drop(com);
    post_event(AppEvent::Capture(match r {
        Ok(Some(bytes)) => CaptureEvent::RecStopped { ok: true, bytes },
        Ok(None) => CaptureEvent::RecStopped {
            ok: false,
            bytes: 0,
        },
        Err(e) => CaptureEvent::RecFailed(e.code()),
    }));
}

/// `Pilox-YYYYMMDD-HHMMSS.mp4` in `Videos\Pilox` (created here, on the recording thread).
fn output_file() -> Result<PathBuf> {
    use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL};
    let dir = crate::platform::known_videos()
        .ok_or(windows::core::Error::from(E_FAIL))?
        .join("Pilox");
    std::fs::create_dir_all(&dir).map_err(|_| windows::core::Error::from(E_ACCESSDENIED))?;
    let t = crate::platform::time::now();
    Ok(dir.join(format!(
        "Pilox-{:04}{:02}{:02}-{:02}{:02}{:02}.mp4",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )))
}

/// Loopback drain period while recording with audio (WASAPI buffer is 1 s, packets ~10 ms).
const AUDIO_WAKE_MS: u32 = 25;

/// Runs one recording until `stop`. Ok(Some(bytes)) when the file was finalised; Ok(None)
/// when it started but could not be completed; Err when it never started (no file is left).
fn record(monitor: isize, audio: bool, stop: &Event) -> Result<Option<u64>> {
    use windows::Win32::Foundation::E_ABORT;
    let file = output_file()?;
    let arrived = Arc::new(Event::new(false)?);
    let mut rec = match Recorder::open(monitor, &file, &arrived, audio) {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_file(&file);
            return Err(e);
        }
    };
    let (w, h) = rec.size();
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
    log!(
        "record: {} {w}x{h} encoder={:?} hw-device={} audio={}",
        name.as_deref().unwrap_or("?"),
        rec.path(),
        rec.used_hw_device(),
        rec.audio_on()
    );
    let mut started = false;
    let mut failed = false;
    loop {
        // With an audio track the thread wakes every AUDIO_WAKE_MS to drain the loopback; it
        // exists only while recording, so idle CPU is untouched.
        let timeout = rec.audio_on().then_some(AUDIO_WAKE_MS);
        match crate::platform::wait_any(&[arrived.raw(), stop.raw()], timeout) {
            WaitAny::Signaled(0) => match rec.on_frame() {
                Ok(true) if !started => {
                    started = true;
                    post_event(AppEvent::Capture(CaptureEvent::RecStarted {
                        hardware: rec.path() == EncodePath::Hardware,
                    }));
                }
                Ok(_) => {}
                Err(e) => {
                    log!("record: frame write failed {:?}", e.code());
                    failed = true;
                    break;
                }
            },
            WaitAny::Signaled(_) => break,
            WaitAny::Timeout if timeout.is_some() => {}
            WaitAny::Timeout | WaitAny::Failed => {
                failed = true;
                break;
            }
        }
        rec.on_audio(mf_record::qpc_hns());
    }
    let frames = rec.frames;
    let finished = if frames > 0 {
        rec.finish(mf_record::qpc_hns())
    } else {
        Err(E_ABORT.into())
    };
    drop(rec);
    if let Err(e) = &finished {
        log!(
            "record: finalize failed {:?} after {frames} frames",
            e.code()
        );
    } else {
        log!("record: {frames} frames");
    }
    if frames == 0 {
        let _ = std::fs::remove_file(&file);
        return if started {
            Ok(None)
        } else {
            Err(E_ABORT.into())
        };
    }
    if finished.is_err() || failed {
        return Ok(None);
    }
    Ok(Some(file_len(&file)))
}

fn file_len(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}
