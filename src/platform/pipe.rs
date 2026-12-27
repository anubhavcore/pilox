//! The agents pipe `\\.\pipe\pilox.agents` (ARCHITECTURE §9.2): one inbound instance on its
//! own thread, overlapped, waiting on the connect or the stop event (no CPU while nobody
//! writes). The DACL grants only the current user; remote clients are refused. A client
//! writes one line and closes; the line goes to the sink and the instance takes the next
//! client. The client half (`write_line`) is what `pilox.exe --hook` calls; it speaks only to
//! this same program, never to another one that took the pipe's name while Pilox was closed.
//!
//! Step 8 adds `\\.\pipe\pilox.ask` on the same thread: a PermissionRequest hook connects,
//! writes one request line and waits; the instance is held (one request at a time) until T0's
//! decision arrives through `decide` or the client goes away.

use std::thread::JoinHandle;

use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ,
    GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WIN32_ERROR,
};
use windows::Win32::Security::{
    AddAccessAllowedAce, GetLengthSid, GetTokenInformation, InitializeAcl,
    InitializeSecurityDescriptor, SetSecurityDescriptorDacl, TokenUser, ACL, ACL_REVISION,
    PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, PIPE_ACCESS_INBOUND, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::{wait_any, Event, OwnedHandle, WaitAny};
use crate::modules::agents::hook::{
    ask_line_for, ask_output, is_permission_request, match_decision, needs_line_for, pack_decision,
    AskDecision, ASK_DEADLINE_MS, MAX_LINE,
};

/// The agents pipe's name, suffixed for a test instance (platform/instance.rs).
fn pipe_name() -> Vec<u16> {
    super::instance::wide("\\\\.\\pipe\\pilox.agents")
}
/// The permission pipe (Step 8): one duplex instance; a hook client writes one request line and
/// waits for `allow` / `deny`, or for the connection to end (dismissed: the terminal prompts).
fn ask_name() -> Vec<u16> {
    super::instance::wide("\\\\.\\pipe\\pilox.ask")
}
/// A reply write may take this long.
const WRITE_TIMEOUT_MS: u32 = 500;
/// A connected client has this long to write its line.
const READ_TIMEOUT_MS: u32 = 500;

/// Whether `e` carries the Win32 error `w`.
fn is(e: &windows::core::Error, w: WIN32_ERROR) -> bool {
    e.code() == w.to_hresult()
}

/// The current user's SID and an ACL granting it read and write; kept alive while the pipe
/// exists (the security descriptor points into them).
struct UserOnly {
    _token_user: Vec<u64>,
    _acl: Vec<u64>,
    sd: Box<SECURITY_DESCRIPTOR>,
}

impl UserOnly {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: token query on our own process; buffers are sized from the first call and
        // 8-byte aligned (Vec<u64>); the ACL is built inside its own buffer; the security
        // descriptor points at the ACL, which lives as long as `self`.
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
            let token = OwnedHandle(token);
            let mut len = 0u32;
            let _ = GetTokenInformation(token.raw(), TokenUser, None, 0, &mut len);
            let mut tu = vec![0u64; (len as usize).div_ceil(8).max(1)];
            GetTokenInformation(
                token.raw(),
                TokenUser,
                Some(tu.as_mut_ptr().cast()),
                len,
                &mut len,
            )?;
            let sid = (*(tu.as_ptr() as *const TOKEN_USER)).User.Sid;
            let acl_len = std::mem::size_of::<ACL>() as u32 + 16 + GetLengthSid(sid) + 8;
            let mut acl = vec![0u64; (acl_len as usize).div_ceil(8)];
            let pacl = acl.as_mut_ptr() as *mut ACL;
            InitializeAcl(pacl, acl_len, ACL_REVISION)?;
            AddAccessAllowedAce(
                pacl,
                ACL_REVISION,
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                sid,
            )?;
            let mut sd = Box::new(SECURITY_DESCRIPTOR::default());
            let psd = PSECURITY_DESCRIPTOR(&mut *sd as *mut _ as *mut core::ffi::c_void);
            // SECURITY_DESCRIPTOR_REVISION.
            InitializeSecurityDescriptor(psd, 1)?;
            SetSecurityDescriptorDacl(psd, true, Some(pacl), false)?;
            Ok(Self {
                _token_user: tu,
                _acl: acl,
                sd,
            })
        }
    }
}

/// Where the pipe thread hands its input: hook lines, permission requests (the sink returns
/// false for a malformed one) and the end of a request's connection. Each runs on the pipe
/// thread and only posts an event.
#[derive(Clone, Copy)]
pub struct Sinks {
    pub line: fn(&[u8]),
    pub ask: fn(u32, &[u8]) -> bool,
    pub gone: fn(u32),
}

/// T0's latest answer, `hook::pack_decision(id, decision)`: written by T0 (no lock), read by the
/// pipe thread when `decide` is set. It acts only when the id is the request it holds.
static DECISION: AtomicU64 = AtomicU64::new(0);

pub struct PipeServer {
    stop: std::sync::Arc<Event>,
    decide: std::sync::Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

/// One byte-mode instance named `name` with the user-only DACL, remote clients refused;
/// FIRST_PIPE_INSTANCE fails when the name is already taken, so another process cannot sit in
/// front of us.
fn create(name: &[u16], access: FILE_FLAGS_AND_ATTRIBUTES, out_buf: u32) -> Result<OwnedHandle> {
    let security = UserOnly::new()?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: &*security.sd as *const _ as *mut core::ffi::c_void,
        bInheritHandle: false.into(),
    };
    // SAFETY: a NUL-terminated name and security attributes that live for the call.
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            access | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            out_buf,
            MAX_LINE as u32,
            0,
            Some(&sa as *const SECURITY_ATTRIBUTES),
        )
    };
    if h == INVALID_HANDLE_VALUE || h.is_invalid() {
        return Err(windows::core::Error::from_thread());
    }
    Ok(OwnedHandle(h))
}

impl PipeServer {
    /// Creates the agents pipe (failing when another process already owns the name) and the
    /// ask pipe (optional: without it the island just never shows a permission card), and
    /// starts their thread.
    pub fn start(sinks: Sinks) -> Result<Self> {
        let agents = create(&pipe_name(), PIPE_ACCESS_INBOUND, 0)?;
        let ask = create(&ask_name(), PIPE_ACCESS_DUPLEX, 64).ok();
        let stop = std::sync::Arc::new(Event::new(true)?);
        let decide = std::sync::Arc::new(Event::new(false)?);
        let (s2, d2) = (stop.clone(), decide.clone());
        let thread = std::thread::Builder::new()
            .name("pilox-agents".into())
            .stack_size(64 * 1024)
            .spawn(move || serve(agents, ask, &s2, &d2, sinks))
            .map_err(|_| super::spawn_error())?;
        Ok(Self {
            stop,
            decide,
            thread: Some(thread),
        })
    }

    /// T0: the owner's answer to request `id`. A stale id is ignored by the pipe thread.
    pub fn decide(&self, id: u32, d: AskDecision) {
        DECISION.store(pack_decision(id, d), Ordering::SeqCst);
        self.decide.set();
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Waits for the pending operation on `ov` or the stop event. Returns None on stop, failure
/// or timeout (the operation is then cancelled and drained).
fn finish(
    pipe: HANDLE,
    ov: &mut OVERLAPPED,
    io: &Event,
    stop: &Event,
    ms: Option<u32>,
) -> Option<u32> {
    let r = wait_any(&[io.raw(), stop.raw()], ms);
    let mut n = 0u32;
    if matches!(r, WaitAny::Signaled(0)) {
        // SAFETY: the operation on `ov` completed; reads its byte count (a message longer
        // than the buffer is still data).
        return match unsafe { GetOverlappedResult(pipe, ov, &mut n, false) } {
            Ok(()) => Some(n),
            Err(e) if is(&e, ERROR_MORE_DATA) => Some(n),
            Err(_) => None,
        };
    }
    cancel(pipe, ov);
    None
}

/// Cancels our own pending operation on `ov` and waits for it to be gone, so `ov` and its
/// buffer may be reused or dropped.
fn cancel(pipe: HANDLE, ov: &mut OVERLAPPED) {
    let mut n = 0u32;
    // SAFETY: `ov` belongs to an operation we started on `pipe`; the blocking
    // GetOverlappedResult returns once it is cancelled or completed.
    unsafe {
        let _ = CancelIoEx(pipe, Some(ov));
        let _ = GetOverlappedResult(pipe, ov, &mut n, true);
    }
}

/// Whether the pending operation on `ov` (its event is signalled) succeeded.
fn succeeded(pipe: HANDLE, ov: &OVERLAPPED) -> bool {
    let mut n = 0u32;
    // SAFETY: the event of `ov` is signalled, so the operation is complete; reads its result.
    unsafe { GetOverlappedResult(pipe, ov, &mut n, false) }.is_ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arm {
    /// A client is connected.
    Ready,
    /// The connect waits on the instance's event.
    Pending,
    Failed,
}

/// Starts an overlapped connect on `pipe`; `ov` must stay in place until it completes or is
/// cancelled.
fn connect(pipe: HANDLE, ov: &mut OVERLAPPED, io: &Event) -> Arm {
    *ov = OVERLAPPED {
        hEvent: io.raw(),
        ..Default::default()
    };
    // SAFETY: overlapped connect on our pipe; the caller keeps `ov` alive and unmoved while
    // it is pending (cancelled and drained on stop).
    match unsafe { ConnectNamedPipe(pipe, Some(ov)) } {
        Ok(()) => Arm::Ready,
        Err(e) if is(&e, ERROR_PIPE_CONNECTED) => Arm::Ready,
        Err(e) if is(&e, ERROR_IO_PENDING) => Arm::Pending,
        Err(_) => Arm::Failed,
    }
}

/// Ends the current client's connection and starts waiting for the next. A connect that
/// fails twice in a row (not a client that left early) leaves the instance unused.
fn rearm(pipe: HANDLE, ov: &mut OVERLAPPED, io: &Event) -> Arm {
    for _ in 0..2 {
        // SAFETY: ends any connection on our pipe so the next client can connect.
        let _ = unsafe { DisconnectNamedPipe(pipe) };
        let a = connect(pipe, ov, io);
        if a != Arm::Failed {
            return a;
        }
    }
    Arm::Failed
}

/// Reads one client's line (up to its newline, MAX_LINE, EOF or READ_TIMEOUT_MS) into `line`.
fn read_line(pipe: HANDLE, io: &Event, stop: &Event, buf: &mut [u8], line: &mut Vec<u8>) {
    line.clear();
    loop {
        let mut ov = OVERLAPPED {
            hEvent: io.raw(),
            ..Default::default()
        };
        let room = MAX_LINE + 1 - line.len().min(MAX_LINE);
        // SAFETY: overlapped read into `buf`, which outlives the operation (`finish`).
        let r = unsafe { ReadFile(pipe, Some(&mut buf[..room]), None, Some(&mut ov)) };
        let n = match r {
            Ok(()) => {
                let mut n = 0u32;
                // SAFETY: the read completed synchronously; reads its count.
                let _ = unsafe { GetOverlappedResult(pipe, &ov, &mut n, false) };
                Some(n)
            }
            Err(e) if is(&e, ERROR_IO_PENDING) => {
                finish(pipe, &mut ov, io, stop, Some(READ_TIMEOUT_MS))
            }
            Err(e) if is(&e, ERROR_MORE_DATA) => Some(room as u32),
            // ERROR_BROKEN_PIPE: the client wrote and closed.
            Err(_) => None,
        };
        match n {
            Some(0) | None => break,
            Some(n) => line.extend_from_slice(&buf[..n as usize]),
        }
        if line.len() > MAX_LINE || line.contains(&b'\n') {
            break;
        }
    }
}

/// The line without its newline when it is one (not empty, not over MAX_LINE).
fn line_of(line: &[u8]) -> Option<&[u8]> {
    let end = line.iter().position(|&b| b == b'\n').unwrap_or(line.len());
    (end > 0 && end <= MAX_LINE).then(|| &line[..end])
}

/// The ask instance: waiting for a client, or holding request `id` with a 1-byte read pending
/// (its completion means the client left: answered in the terminal, cancelled, deadline).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Off,
    Connecting,
    Held { id: u32, answered: bool },
}

/// The pipe thread. One wait covers the stop event, T0's decision, the agents connect and the
/// ask connect or pending read; nothing polls.
fn serve(a: OwnedHandle, b: Option<OwnedHandle>, stop: &Event, decide: &Event, sinks: Sinks) {
    let (Ok(a_io), Ok(b_io), Ok(w_io)) = (Event::new(true), Event::new(true), Event::new(true))
    else {
        return;
    };
    let mut buf = vec![0u8; MAX_LINE + 1];
    let mut line: Vec<u8> = Vec::with_capacity(MAX_LINE);
    let mut one = [0u8; 1];
    // These stay in this frame, unmoved, while an operation on them is pending.
    let mut a_ov = OVERLAPPED::default();
    let mut b_ov = OVERLAPPED::default();
    let mut w_ov: OVERLAPPED;
    let mut next_id: u32 = 1;
    let bh = b.as_ref().map(OwnedHandle::raw);
    let mut a_arm = connect(a.raw(), &mut a_ov, &a_io);
    let mut ask = Ask::Off;
    let mut b_arm = Arm::Failed;
    if let Some(bh) = bh {
        b_arm = connect(bh, &mut b_ov, &b_io);
        ask = Ask::Connecting;
    }
    loop {
        if matches!(stop.wait(Some(0)), super::Wait::Signaled) {
            break;
        }
        if a_arm == Arm::Ready {
            read_line(a.raw(), &a_io, stop, &mut buf, &mut line);
            if let Some(l) = line_of(&line) {
                (sinks.line)(l);
            }
            a_arm = rearm(a.raw(), &mut a_ov, &a_io);
            continue;
        }
        if let (Some(bh), Ask::Connecting) = (bh, ask) {
            match b_arm {
                Arm::Ready => {
                    read_line(bh, &b_io, stop, &mut buf, &mut line);
                    let id = next_id;
                    let held = match line_of(&line) {
                        Some(l) if (sinks.ask)(id, l) => {
                            next_id = next_id.wrapping_add(1).max(1);
                            b_ov = OVERLAPPED {
                                hEvent: b_io.raw(),
                                ..Default::default()
                            };
                            // SAFETY: overlapped 1-byte read into `one`, which lives in this
                            // frame; `b_ov` stays in place until it completes or is cancelled.
                            let r = unsafe { ReadFile(bh, Some(&mut one), None, Some(&mut b_ov)) };
                            match r {
                                Err(e) if is(&e, ERROR_IO_PENDING) => true,
                                _ => {
                                    (sinks.gone)(id);
                                    false
                                }
                            }
                        }
                        _ => false,
                    };
                    if held {
                        ask = Ask::Held {
                            id,
                            answered: false,
                        };
                        b_arm = Arm::Pending;
                    } else {
                        b_arm = rearm(bh, &mut b_ov, &b_io);
                        if b_arm == Arm::Failed {
                            ask = Ask::Off;
                        }
                    }
                    continue;
                }
                Arm::Failed => ask = Ask::Off,
                Arm::Pending => {}
            }
        }
        // stop, decide, the agents connect, the ask event.
        let mut handles = [
            stop.raw(),
            decide.raw(),
            HANDLE::default(),
            HANDLE::default(),
        ];
        let mut what = [0u8, 1, 0, 0];
        let mut n = 2;
        if a_arm == Arm::Pending {
            handles[n] = a_io.raw();
            what[n] = 2;
            n += 1;
        }
        if ask != Ask::Off {
            handles[n] = b_io.raw();
            what[n] = 3;
            n += 1;
        }
        let i = match wait_any(&handles[..n], None) {
            WaitAny::Signaled(i) => what[i],
            _ => 0,
        };
        match i {
            1 => {
                let Some(bh) = bh else { continue };
                let Ask::Held {
                    id,
                    answered: false,
                } = ask
                else {
                    continue;
                };
                match match_decision(Some(id), DECISION.load(Ordering::SeqCst)) {
                    Some(d @ (AskDecision::Allow | AskDecision::Deny)) => {
                        let reply: &[u8] = if d == AskDecision::Allow {
                            b"allow\n"
                        } else {
                            b"deny\n"
                        };
                        w_ov = OVERLAPPED {
                            hEvent: w_io.raw(),
                            ..Default::default()
                        };
                        // SAFETY: overlapped write of a static buffer; `w_ov` stays in place
                        // until `finish` sees it complete or cancels and drains it.
                        let r = unsafe { WriteFile(bh, Some(reply), None, Some(&mut w_ov)) };
                        let wrote = match r {
                            Ok(()) => true,
                            Err(e) if is(&e, ERROR_IO_PENDING) => {
                                finish(bh, &mut w_ov, &w_io, stop, Some(WRITE_TIMEOUT_MS)).is_some()
                            }
                            Err(_) => false,
                        };
                        if wrote {
                            // Disconnecting now would drop the unread reply: the pending read
                            // ends when the client has read it and closed.
                            ask = Ask::Held { id, answered: true };
                        } else {
                            cancel(bh, &mut b_ov);
                            b_arm = rearm(bh, &mut b_ov, &b_io);
                            ask = if b_arm == Arm::Failed {
                                Ask::Off
                            } else {
                                Ask::Connecting
                            };
                        }
                    }
                    Some(AskDecision::Dismiss) => {
                        cancel(bh, &mut b_ov);
                        b_arm = rearm(bh, &mut b_ov, &b_io);
                        ask = if b_arm == Arm::Failed {
                            Ask::Off
                        } else {
                            Ask::Connecting
                        };
                    }
                    None => {}
                }
            }
            2 => {
                a_arm = if succeeded(a.raw(), &a_ov) {
                    Arm::Ready
                } else {
                    rearm(a.raw(), &mut a_ov, &a_io)
                };
            }
            3 => {
                let Some(bh) = bh else { continue };
                match ask {
                    Ask::Connecting => {
                        b_arm = if succeeded(bh, &b_ov) {
                            Arm::Ready
                        } else {
                            rearm(bh, &mut b_ov, &b_io)
                        };
                    }
                    Ask::Held { id, .. } => {
                        // The client closed (or wrote more, which it never does): the request
                        // is over.
                        let _ = succeeded(bh, &b_ov);
                        (sinks.gone)(id);
                        b_arm = rearm(bh, &mut b_ov, &b_io);
                        ask = if b_arm == Arm::Failed {
                            Ask::Off
                        } else {
                            Ask::Connecting
                        };
                    }
                    Ask::Off => {}
                }
            }
            _ => break,
        }
    }
    if a_arm == Arm::Pending {
        cancel(a.raw(), &mut a_ov);
    }
    if let (Some(bh), true) = (bh, ask != Ask::Off && b_arm == Arm::Pending) {
        cancel(bh, &mut b_ov);
    }
}

/// Several agents may speak at once, and a lost line would leave a step uncounted.
const WRITE_TRIES: u32 = 4;

/// How the hook client opens a pipe: whoever serves it may learn who we are, not act as us.
const CLIENT_FLAGS: FILE_FLAGS_AND_ATTRIBUTES =
    FILE_FLAGS_AND_ATTRIBUTES(SECURITY_SQOS_PRESENT.0 | SECURITY_IDENTIFICATION.0);

/// Whether the process serving `pipe` is this same program. While Pilox is closed the pipe's
/// name is free: another program, or another account's, could take it and answer an agent's
/// permission request with "allow".
fn served_by_pilox(pipe: HANDLE) -> bool {
    let mut pid = 0u32;
    // SAFETY: `pipe` is a live client handle; writes one u32.
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) }.is_err() {
        return false;
    }
    let path = super::procs::image_path;
    match (path(pid), path(std::process::id())) {
        (Some(server), Some(me)) => server.eq_ignore_ascii_case(&me),
        _ => false,
    }
}

/// The hook client: writes `line` to the pipe. Gives up at once when Pilox is not running,
/// and after a few short waits while other clients hold the instance. Never blocks an agent
/// for long.
pub fn write_line(line: &[u8]) -> bool {
    let name = pipe_name();
    let name = PCWSTR(name.as_ptr());
    for attempt in 0..WRITE_TRIES {
        // SAFETY: opens the pipe by its NUL-terminated name (alive for the loop) for writing;
        // the handle is owned below.
        let h = unsafe {
            CreateFileW(
                name,
                GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                CLIENT_FLAGS,
                None,
            )
        };
        match h {
            Ok(h) => {
                let h = OwnedHandle(h);
                if !served_by_pilox(h.raw()) {
                    return false;
                }
                let mut n = 0u32;
                // SAFETY: synchronous write of a borrowed buffer on our own handle.
                return unsafe { WriteFile(h.raw(), Some(line), Some(&mut n), None) }.is_ok()
                    && n as usize == line.len();
            }
            Err(e) if attempt + 1 < WRITE_TRIES && is(&e, ERROR_PIPE_BUSY) => {
                // SAFETY: the live name above; waits at most 50 ms for the instance.
                if !unsafe { WaitNamedPipeW(name, 50) }.as_bool() {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    false
}

/// The hook client for a permission request: writes `line` to the ask pipe and waits up to
/// `deadline_ms` for Pilox's reply line. None when Pilox is not running, another request holds
/// the instance (no waiting: the terminal prompt is the fallback), or the write fails; the
/// bytes read otherwise (empty on dismiss or deadline). `ask_output` decides what they mean.
pub fn ask(line: &[u8], deadline_ms: u32) -> Option<Vec<u8>> {
    let name = ask_name();
    // SAFETY: opens the pipe by its NUL-terminated name (alive for the call) for overlapped
    // reading and writing; the handle is owned below.
    let h = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            CLIENT_FLAGS | FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .ok()?;
    let h = OwnedHandle(h);
    if !served_by_pilox(h.raw()) {
        return None;
    }
    let io = Event::new(true).ok()?;
    // Never signalled: `finish` waits on the I/O event alone.
    let never = Event::new(true).ok()?;
    let mut ov = OVERLAPPED {
        hEvent: io.raw(),
        ..Default::default()
    };
    // SAFETY: overlapped write of a borrowed buffer that outlives it (`finish` waits for the
    // completion or cancels and drains it).
    match unsafe { WriteFile(h.raw(), Some(line), None, Some(&mut ov)) } {
        Ok(()) => {}
        Err(e) if is(&e, ERROR_IO_PENDING) => {
            finish(h.raw(), &mut ov, &io, &never, Some(WRITE_TIMEOUT_MS))?;
        }
        Err(_) => return None,
    }
    let start = std::time::Instant::now();
    let mut out = Vec::new();
    let mut buf = [0u8; 16];
    loop {
        let spent = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
        let left = deadline_ms.saturating_sub(spent);
        if left == 0 {
            break;
        }
        let mut ov = OVERLAPPED {
            hEvent: io.raw(),
            ..Default::default()
        };
        // SAFETY: overlapped read into `buf`, which outlives the operation (`finish`).
        let n = match unsafe { ReadFile(h.raw(), Some(&mut buf), None, Some(&mut ov)) } {
            Ok(()) => {
                let mut n = 0u32;
                // SAFETY: the read completed synchronously; reads its count.
                let _ = unsafe { GetOverlappedResult(h.raw(), &ov, &mut n, false) };
                Some(n)
            }
            Err(e) if is(&e, ERROR_IO_PENDING) => finish(h.raw(), &mut ov, &io, &never, Some(left)),
            // ERROR_BROKEN_PIPE: Pilox dismissed the card or quit.
            Err(_) => None,
        };
        match n {
            Some(0) | None => break,
            Some(n) => out.extend_from_slice(&buf[..n as usize]),
        }
        if out.contains(&b'\n') || out.len() > 64 {
            break;
        }
    }
    Some(out)
}

/// Hook input read from stdin: capped (a Write tool's input can carry a whole file; only a few
/// fields are read). The rest is drained so the agent never sees a broken pipe.
const MAX_HOOK_INPUT: u64 = 4 * 1024 * 1024;

/// `pilox.exe --hook <agent> [json]`: runs before any window, COM or log set-up. Reads the
/// hook input (stdin, or the last argument of an old Codex `notify` line), writes one line to the pipe, prints nothing
/// and always exits 0 so it can never block or fail an agent. A PermissionRequest instead
/// waits on the ask pipe and prints the owner's decision, or nothing.
pub fn hook_main(args: &[String]) -> i32 {
    use std::io::Read;
    let agent = args.get(1).map(String::as_str).unwrap_or("");
    let notify = args.get(2).filter(|s| s.starts_with('{'));
    let input: Vec<u8> = if let Some(json) = notify {
        json.as_bytes().to_vec()
    } else {
        let mut buf = Vec::new();
        let stdin = std::io::stdin();
        let mut lock = stdin.lock();
        let _ = (&mut lock).take(MAX_HOOK_INPUT).read_to_end(&mut buf);
        let _ = std::io::copy(
            &mut (&mut lock).take(64 * 1024 * 1024),
            &mut std::io::sink(),
        );
        buf
    };
    let procs = super::procs::snapshot();
    let chain = super::procs::ancestors(&procs, std::process::id(), 8);
    let names: Vec<(u32, &str)> = chain.iter().map(|(p, n)| (*p, n.as_str())).collect();
    let pid = crate::modules::agents::hook::agent_pid(&names).unwrap_or(0);
    if notify.is_none() && is_permission_request(&input) {
        // Whatever goes wrong prints nothing: the agent then shows its own prompt.
        let Some(line) = ask_line_for(agent, &input, pid) else {
            if let Some(l) = needs_line_for(agent, &input, pid) {
                write_line(l.as_bytes());
            }
            return 0;
        };
        let reply = ask(line.as_bytes(), ASK_DEADLINE_MS);
        if let Some(out) = ask_output(reply.as_deref()) {
            use std::io::Write;
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(out.as_bytes());
            let _ = o.flush();
        }
        return 0;
    }
    if let Some(line) = crate::modules::agents::hook::line_for(agent, &input, pid) {
        write_line(line.as_bytes());
    }
    0
}
