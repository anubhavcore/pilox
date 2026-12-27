//! T2 side of the creator module: the OBS reachability probe and the export watch (one
//! ReadDirectoryChangesW on the output file's folder, plus the Media Encoder log tail). Paths
//! are never logged.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::{ame_status, CreatorEvent, ExportUpdate};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::dirwatch::DirWatch;

/// A loopback connect to a listening port completes at once; this only bounds a stuck stack.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(1000);
/// Bytes read from the end of the Media Encoder log.
const LOG_TAIL: u64 = 8 * 1024;
/// At most one size update per this long while the encoder writes.
const POST_EVERY: Duration = Duration::from_secs(1);
/// Media Encoder's log, below Documents.
const AME_DIR: &str = "Adobe\\Adobe Media Encoder";
const AME_LOG: &str = "AMEEncodingLog.txt";
/// Version folders looked at under the Media Encoder folder: capped.
const MAX_AME_VERSIONS: usize = 32;

pub enum CreatorJob {
    /// Is OBS listening on this loopback port? Connects only when it is.
    Probe(u16),
    /// Start (Some) or stop (None) the export watch.
    Watch(Option<WatchSpec>),
    /// The output file has been quiet: read its size and the log once.
    Check,
}

/// What to watch: the user's output file (settings.json `creator.export_file`) and, when set,
/// the Media Encoder log (`creator.ame_log`; otherwise the newest under Documents).
pub struct WatchSpec {
    pub file: PathBuf,
    pub ame_log: Option<PathBuf>,
}

struct Watch {
    dir: DirWatch,
    file: PathBuf,
    log: Option<PathBuf>,
    started: SystemTime,
    last_post: Option<Instant>,
}

#[derive(Default)]
pub struct Backend {
    watch: Option<Watch>,
}

fn send(u: ExportUpdate) {
    post_event(AppEvent::Creator(CreatorEvent::Export(u)));
}

/// The newest `AMEEncodingLog.txt` under Documents\Adobe\Adobe Media Encoder\<version>.
fn default_ame_log() -> Option<PathBuf> {
    let root = crate::platform::known_documents()?.join(AME_DIR);
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(root)
        .ok()?
        .flatten()
        .take(MAX_AME_VERSIONS)
    {
        let p = e.path().join(AME_LOG);
        if let Ok(t) = std::fs::metadata(&p).and_then(|m| m.modified()) {
            if best.as_ref().is_none_or(|(b, _)| t > *b) {
                best = Some((t, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

fn log_tail(p: &Path) -> Option<String> {
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL))).ok()?;
    let mut buf = Vec::with_capacity(LOG_TAIL as usize);
    f.take(LOG_TAIL).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

impl Backend {
    /// The watch's event for T2's wait, while an export is tracked.
    pub fn event(&self) -> Option<windows::Win32::Foundation::HANDLE> {
        self.watch.as_ref().map(|w| w.dir.event())
    }

    pub fn handle(&mut self, job: CreatorJob) {
        match job {
            CreatorJob::Probe(port) => probe(port),
            CreatorJob::Watch(None) => {
                if self.watch.take().is_some() {
                    log!("export: watch removed");
                }
            }
            CreatorJob::Watch(Some(spec)) => self.start(spec),
            CreatorJob::Check => self.check(true),
        }
    }

    fn start(&mut self, spec: WatchSpec) {
        self.watch = None;
        let (Some(dir), Some(name)) = (spec.file.parent(), spec.file.file_name()) else {
            send(ExportUpdate::Unavailable);
            return;
        };
        match DirWatch::new(dir, &name.to_string_lossy()) {
            Ok(d) => {
                self.watch = Some(Watch {
                    dir: d,
                    log: spec.ame_log.or_else(default_ame_log),
                    file: spec.file,
                    started: SystemTime::now(),
                    last_post: None,
                });
                log!("export: watch added");
                self.check(false);
            }
            Err(e) => {
                log!("export: folder cannot be watched {:?}", e.code());
                send(ExportUpdate::Unavailable);
            }
        }
    }

    /// T2's wait saw the watch event.
    pub fn on_signal(&mut self) {
        let Some(w) = self.watch.as_mut() else {
            return;
        };
        match w.dir.changed() {
            Ok(true) => {
                if w.last_post.is_none_or(|t| t.elapsed() >= POST_EVERY) {
                    self.check(false);
                }
            }
            Ok(false) => {}
            Err(e) => {
                log!("export: watch failed {:?}", e.code());
                self.watch = None;
                send(ExportUpdate::Unavailable);
            }
        }
    }

    /// Posts the output's size; with `log`, also a result the Media Encoder log wrote after the
    /// tracking started.
    fn check(&mut self, log: bool) {
        let Some(w) = self.watch.as_mut() else {
            return;
        };
        w.last_post = Some(Instant::now());
        if let Ok(m) = std::fs::metadata(&w.file) {
            send(ExportUpdate::Bytes(m.len()));
        }
        if !log {
            return;
        }
        let Some(p) = &w.log else {
            return;
        };
        let newer = std::fs::metadata(p)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t > w.started);
        if newer {
            if let Some(s) = log_tail(p).as_deref().and_then(ame_status) {
                send(ExportUpdate::Status(s));
            }
        }
    }
}

/// One reachability check: the listener table first, so nothing is opened while OBS is absent.
fn probe(port: u16) {
    let addr = crate::platform::net::loopback_listener(port);
    log!("obs: probe listening={}", addr.is_some());
    let pair = addr
        .and_then(|a| TcpStream::connect_timeout(&a, CONNECT_TIMEOUT).ok())
        .and_then(|s| s.try_clone().ok().map(|c| Box::new((s, c))));
    post_event(AppEvent::Creator(CreatorEvent::Reachable(pair)));
}
