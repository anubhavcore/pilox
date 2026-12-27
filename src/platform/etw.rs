//! FPS from a real-time ETW session on the Microsoft-Windows-DXGI provider (ARCHITECTURE §9.6,
//! §10): every Present start of the foreground process is counted; the sampler turns the count
//! into frames per second. Starting a real-time session needs elevation or membership of
//! "Performance Log Users"; without it `start` returns `NoAccess` and FPS is left out (Pilox never
//! elevates). Cold tier: the session exists only while the game strip shows and is stopped on
//! drop; a session left behind by a crash is stopped at the next start-up (`stop_stale`).

use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, WIN32_ERROR};
use windows::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
    CONTROLTRACE_HANDLE, EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_RECORD,
    EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
    EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD,
    PROCESS_TRACE_MODE_REAL_TIME, TRACE_LEVEL_INFORMATION, WNODE_FLAG_TRACED_GUID,
};

/// The session's name; `logman query "Pilox FPS" -ets` shows it while it runs (a test instance
/// adds ".test", platform/instance.rs).
const SESSION: &str = "Pilox FPS";
fn session_w() -> Vec<u16> {
    super::instance::wide(SESSION)
}
/// Microsoft-Windows-DXGI.
const DXGI: GUID = GUID::from_u128(0xCA11C036_0102_4A2D_A6AD_F03CFED5D3C9);
/// DXGI Present_Start.
const PRESENT_START: u16 = 42;
/// OpenTraceW's failure value.
const INVALID_TRACE: u64 = u64::MAX;

/// Why FPS is not shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// Not elevated and not in "Performance Log Users".
    NoAccess,
    Failed(u32),
}

/// Maps a StartTrace result. Pure.
pub fn classify(code: u32) -> Result<(), Unavailable> {
    match code {
        0 => Ok(()),
        c if c == ERROR_ACCESS_DENIED.0 => Err(Unavailable::NoAccess),
        c => Err(Unavailable::Failed(c)),
    }
}

/// Properties block with room for the session name after it (ETW writes it there).
#[repr(C)]
struct Props {
    p: EVENT_TRACE_PROPERTIES,
    name: [u16; 64],
}

fn props() -> Box<Props> {
    let mut b = Box::new(Props {
        p: EVENT_TRACE_PROPERTIES::default(),
        name: [0; 64],
    });
    b.p.Wnode.BufferSize = std::mem::size_of::<Props>() as u32;
    b.p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    // QueryPerformanceCounter timestamps.
    b.p.Wnode.ClientContext = 1;
    b.p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
    b.p.LoggerNameOffset = std::mem::offset_of!(Props, name) as u32;
    b
}

/// Stops a session of ours left running by a crash. Harmless when there is none (or no right
/// to see it). Returns true when one was stopped.
pub fn stop_stale() -> bool {
    let mut p = props();
    let name = session_w();
    // SAFETY: the properties block is live, sized as advertised and has room for the name; the
    // name is NUL-terminated and outlives the call.
    let r = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(name.as_ptr()),
            &mut p.p,
            EVENT_TRACE_CONTROL_STOP,
        )
    };
    r.0 == 0
}

// The callback has no state pointer worth the unsafety; one session at a time uses these.
static TARGET_PID: AtomicU32 = AtomicU32::new(0);
static PRESENTS: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    // SAFETY: ETW passes a valid record for the duration of the call.
    let h = unsafe { &(*record).EventHeader };
    if h.EventDescriptor.Id == PRESENT_START
        && h.ProviderId == DXGI
        && h.ProcessId == TARGET_PID.load(Ordering::Relaxed)
    {
        PRESENTS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Presents of the target process counted since the last call (the sampler reads it once a
/// second).
pub fn take_presents() -> u32 {
    PRESENTS.swap(0, Ordering::Relaxed)
}

/// A running FPS session; stopped, drained and joined on drop.
pub struct FpsSession {
    handle: CONTROLTRACE_HANDLE,
    thread: Option<JoinHandle<()>>,
}

impl FpsSession {
    /// Starts the session and its consumer thread, counting the presents of `pid`.
    pub fn start(pid: u32) -> Result<FpsSession, Unavailable> {
        TARGET_PID.store(pid, Ordering::Relaxed);
        PRESENTS.store(0, Ordering::Relaxed);
        let mut handle = CONTROLTRACE_HANDLE::default();
        let mut p = props();
        let name = session_w();
        let name = PCWSTR(name.as_ptr());
        // SAFETY: out-handle and properties are live locals of the advertised size; the name is
        // NUL-terminated and alive for both calls.
        let mut r = unsafe { StartTraceW(&mut handle, name, &mut p.p) };
        if r == ERROR_ALREADY_EXISTS {
            stop_stale();
            let mut p = props();
            // SAFETY: as above.
            r = unsafe { StartTraceW(&mut handle, name, &mut p.p) };
        }
        classify(r.0)?;
        // SAFETY: live session handle; the provider GUID is a static.
        let e = unsafe {
            EnableTraceEx2(
                handle,
                &DXGI,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                0,
                0,
                0,
                None,
            )
        };
        if e.0 != 0 {
            stop(handle);
            return Err(Unavailable::Failed(e.0));
        }
        let thread = std::thread::Builder::new()
            .name("pilox-etw".into())
            .stack_size(128 * 1024)
            .spawn(consume)
            .map_err(|_| {
                stop(handle);
                Unavailable::Failed(0)
            })?;
        crate::log!("fps: ETW session started");
        Ok(FpsSession {
            handle,
            thread: Some(thread),
        })
    }

    /// The foreground process changed while the strip shows.
    pub fn set_pid(&self, pid: u32) {
        TARGET_PID.store(pid, Ordering::Relaxed);
    }
}

fn stop(handle: CONTROLTRACE_HANDLE) {
    let mut p = props();
    // SAFETY: stops the session this handle names; the properties block is live.
    let _ = unsafe { ControlTraceW(handle, PCWSTR::null(), &mut p.p, EVENT_TRACE_CONTROL_STOP) };
}

/// Real-time consumer: blocks in ProcessTrace until the session stops.
fn consume() {
    let mut name = session_w();
    let mut log = EVENT_TRACE_LOGFILEW {
        LoggerName: windows::core::PWSTR(name.as_mut_ptr()),
        ..Default::default()
    };
    log.Anonymous1.ProcessTraceMode =
        PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
    log.Anonymous2.EventRecordCallback = Some(on_event);
    // SAFETY: `log` and `name` outlive OpenTrace/ProcessTrace; the trace handle is closed once.
    unsafe {
        let t = OpenTraceW(&mut log);
        if t.Value == INVALID_TRACE {
            crate::log!("fps: OpenTrace failed");
            return;
        }
        let r: WIN32_ERROR = ProcessTrace(&[t], None, None);
        if r.0 != 0 {
            crate::log!("fps: ProcessTrace ended {}", r.0);
        }
        let _ = CloseTrace(PROCESSTRACE_HANDLE { Value: t.Value });
    }
}

impl Drop for FpsSession {
    fn drop(&mut self) {
        stop(self.handle);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        TARGET_PID.store(0, Ordering::Relaxed);
        crate::log!("fps: ETW session stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_results_map_to_reasons() {
        assert_eq!(classify(0), Ok(()));
        assert_eq!(classify(5), Err(Unavailable::NoAccess));
        assert_eq!(classify(87), Err(Unavailable::Failed(87)));
    }
}
