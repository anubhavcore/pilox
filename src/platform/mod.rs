//! Safe wrappers over the Win32 calls the rest of the app needs. Every `unsafe` block lives here
//! or in `render/`.

pub mod appbar;
pub mod appicon;
pub mod audio;
pub mod autostart;
pub mod brightness;
pub mod btbattery;
pub mod capture;
pub mod clipboard;
pub mod clipread;
pub mod compclock;
pub mod crypto;
pub mod dirwatch;
pub mod dragdrop;
pub mod endpoint;
pub mod etw;
mod feed;
pub mod filepick;
pub mod firewall;
pub mod focus_session;
pub mod fullscreen;
pub mod guard;
pub mod hotkeys;
#[cfg(test)]
mod imports;
pub mod input;
pub mod instance;
pub mod launcher;
pub mod lens;
pub mod locale;
pub mod lookup;
pub mod loopback;
pub mod mf;
pub mod mf_record;
pub mod mirror;
pub mod monitor;
pub mod net;
pub mod overlay;
pub mod ownicon;
pub mod pace;
pub mod package;
pub mod panes;
pub mod pipe;
pub mod power;
pub mod procs;
pub mod radios;
pub mod sessions;
pub mod setup;
pub mod sqlite;
pub mod system;
pub mod telemetry;
pub mod textinput;
pub mod time;
pub mod timer;
pub mod tray;
pub mod tray_popup;
pub mod videowall;
pub mod wallpaper;
pub mod webview;
pub mod wgc;
pub mod wic;
pub mod window;

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentThread, SetEvent, SetThreadPriority, WaitForSingleObject,
    INFINITE, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

/// Owner of a kernel handle; closes it on drop.
pub struct OwnedHandle(HANDLE);

impl OwnedHandle {
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle was returned by a successful Create* call and is owned exclusively.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// SAFETY: kernel handles are process-wide values; the kernel objects they name (events,
// mutexes) are thread-safe by design.
unsafe impl Send for OwnedHandle {}
// SAFETY: as above; `&OwnedHandle` only exposes the raw value for thread-safe kernel calls.
unsafe impl Sync for OwnedHandle {}

/// Kernel event object.
pub struct Event(OwnedHandle);

pub enum Wait {
    Signaled,
    Timeout,
    Failed,
}

impl Event {
    pub fn new(manual_reset: bool) -> Result<Self> {
        // SAFETY: unnamed event, default security; the returned handle is wrapped immediately.
        let h = unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null())? };
        Ok(Self(OwnedHandle(h)))
    }

    pub fn raw(&self) -> HANDLE {
        self.0.raw()
    }

    pub fn set(&self) {
        // SAFETY: the handle is a live event owned by `self`.
        unsafe {
            let _ = SetEvent(self.0.raw());
        }
    }

    pub fn reset(&self) {
        // SAFETY: the handle is a live event owned by `self`.
        unsafe {
            let _ = windows::Win32::System::Threading::ResetEvent(self.0.raw());
        }
    }

    /// `None` waits forever.
    pub fn wait(&self, timeout_ms: Option<u32>) -> Wait {
        // SAFETY: the handle is a live event owned by `self`.
        let r = unsafe { WaitForSingleObject(self.0.raw(), timeout_ms.unwrap_or(INFINITE)) };
        if r == WAIT_OBJECT_0 {
            Wait::Signaled
        } else if r == WAIT_TIMEOUT {
            Wait::Timeout
        } else {
            Wait::Failed
        }
    }
}

pub enum WaitAny {
    /// Index of the signalled handle.
    Signaled(usize),
    Timeout,
    Failed,
}

/// Waits until one of `handles` (at most 64) is signalled; `None` waits forever.
pub fn wait_any(handles: &[HANDLE], timeout_ms: Option<u32>) -> WaitAny {
    // SAFETY: every handle is a live waitable object owned by the caller for the call.
    let r = unsafe {
        windows::Win32::System::Threading::WaitForMultipleObjects(
            handles,
            false,
            timeout_ms.unwrap_or(INFINITE),
        )
    };
    let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    if i < handles.len() {
        WaitAny::Signaled(i)
    } else if r == WAIT_TIMEOUT {
        WaitAny::Timeout
    } else {
        WaitAny::Failed
    }
}

/// Named mutex held for the process lifetime so a second launch exits immediately.
pub struct SingleInstance {
    _mutex: OwnedHandle,
}

impl SingleInstance {
    /// `Ok(None)` when another instance already owns the name.
    pub fn acquire() -> Result<Option<Self>> {
        let name = instance::wide("Local\\Pilox.SingleInstance");
        // SAFETY: NUL-terminated name that outlives the call; the handle is wrapped before any
        // early return.
        let h = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr()))? };
        // SAFETY: reads the calling thread's last-error value set by CreateMutexW above.
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let owned = OwnedHandle(h);
        if existed {
            return Ok(None);
        }
        Ok(Some(Self { _mutex: owned }))
    }
}

/// OLE (STA) for T0; uninitialised on drop.
pub struct OleApartment(());

impl OleApartment {
    pub fn init() -> Result<Self> {
        // SAFETY: called once on T0 before any COM/WinRT object is created.
        unsafe { OleInitialize(None)? };
        Ok(Self(()))
    }
}

impl Drop for OleApartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful OleInitialize on the same thread.
        unsafe { OleUninitialize() };
    }
}

/// Pilox has no text input on T0: no IME and no Text Services Framework windows. Without this
/// the first focusable window (a tool overlay) makes the system create "IME" / "MSCTFIME UI"
/// windows and their GDI objects for the thread, which then outlive the overlay.
pub fn disable_ime_for_thread() {
    // SAFETY: plain per-thread switches (0 = calling thread), called on T0 before any window.
    unsafe {
        let _ = windows::Win32::UI::Input::Ime::ImmDisableTextFrameService(0);
        let _ = windows::Win32::UI::Input::Ime::ImmDisableIME(0);
    }
}

/// Fallback for the manifest's PerMonitorV2 declaration. Fails harmlessly (access denied) when
/// the manifest already set it.
pub fn ensure_per_monitor_v2() {
    // SAFETY: process-wide setting with no pointer arguments.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Error for a failed `std::thread::Builder::spawn` (the OS reason is not exposed by std).
pub fn spawn_error() -> windows::core::Error {
    windows::core::Error::from_hresult(windows::Win32::Foundation::E_OUTOFMEMORY)
}

/// Asks the OS to trim the working set (ARCHITECTURE §4 rule 2). Pages come back on use.
pub fn trim_working_set() {
    // Freed blocks of a heap stay committed (private bytes) until the heap is compacted: after
    // a media session about 0.5 MB of the process heap comes back this way
    // (measured). Trims are rare (collapse, artwork release), so this is cheap. The
    // segment heap (app.manifest) gives most free pages back by itself; the NT heap kept
    // 1.8 MB of freed blocks committed after the first media session.
    // Only the process heap: the others belong to system DLLs and drivers, which use them from
    // their own threads, some without a lock, and destroy them. Compacting one of those crashed
    // Pilox with heap corruption (0xC0000374, 2026-11-27 and 2026-12-23).
    // SAFETY: the process heap is serialised and lives as long as the process.
    unsafe {
        use windows::Win32::System::Memory::{GetProcessHeap, HeapCompact, HEAP_FLAGS};
        if let Ok(h) = GetProcessHeap() {
            let _ = HeapCompact(h, HEAP_FLAGS(0));
        }
    }
    // SAFETY: pseudo-handle of the current process; (-1, -1) is the documented "trim" request.
    unsafe {
        let _ = windows::Win32::System::Threading::SetProcessWorkingSetSize(
            windows::Win32::System::Threading::GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
        );
    }
}

fn known_folder(id: &windows::core::GUID) -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: the returned CoTaskMem string is copied and freed exactly once.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s.map(std::path::PathBuf::from)
    }
}

/// The user's Pictures folder (T2: may touch the shell's known-folder store).
pub fn known_pictures() -> Option<std::path::PathBuf> {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Pictures)
}

/// The user's Videos folder (the recording thread: may touch the shell's known-folder store).
pub fn known_videos() -> Option<std::path::PathBuf> {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Videos)
}

/// The user's Documents folder (T2), where Media Encoder keeps its log.
pub fn known_documents() -> Option<std::path::PathBuf> {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Documents)
}

/// Whether this process runs with a package identity (an MSIX or sparse package), which
/// reading other apps' notifications needs.
pub fn has_package_identity() -> bool {
    use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
    let mut len = 0u32;
    // SAFETY: a length query: no buffer is given, the length goes into a local.
    unsafe { GetCurrentPackageFullName(&mut len, None) != APPMODEL_ERROR_NO_PACKAGE }
}

/// Says that Pilox could not start: there is nothing else on screen that could.
pub fn start_failed_box() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
    };
    // SAFETY: static strings and no owner window.
    unsafe {
        MessageBoxW(
            None,
            w!("Pilox could not start.\n\nRestart the PC and try again. If that does not help, update Windows and the graphics driver."),
            w!("Pilox"),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// Wall clock as FILETIME ticks (100 ns since 1601), the unit of GSMTC timestamps.
pub fn filetime_now() -> i64 {
    // SAFETY: no arguments; returns a value.
    let ft = unsafe { windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime() };
    (i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime)
}

/// Scheduling class of one of Pilox's two frame-critical threads.
#[derive(Clone, Copy)]
pub enum FrameThread {
    /// T1: does next to no work per wake-up, so it may sit at the top of the normal range.
    Clock,
    /// T0: blocks in GetMessageW at idle; while animating it must run the moment a tick is
    /// posted instead of queueing behind other applications' threads.
    Ui,
}

/// Raises the calling thread for its frame role (measured). Stays inside the normal priority class; nothing is elevated.
pub fn raise_current_thread(role: FrameThread) -> bool {
    let level = match role {
        FrameThread::Clock => THREAD_PRIORITY_TIME_CRITICAL,
        FrameThread::Ui => THREAD_PRIORITY_HIGHEST,
    };
    // SAFETY: the pseudo handle of the calling thread is always valid.
    unsafe { SetThreadPriority(GetCurrentThread(), level).is_ok() }
}

/// High-resolution clock in counter ticks.
pub fn qpc_now() -> i64 {
    let mut v = 0i64;
    // SAFETY: writes one i64 into a local; cannot fail on Windows XP and later.
    unsafe {
        let _ = QueryPerformanceCounter(&mut v);
    }
    v
}

pub fn qpc_frequency() -> i64 {
    let mut v = 0i64;
    // SAFETY: writes one i64 into a local; cannot fail on Windows XP and later.
    unsafe {
        let _ = QueryPerformanceFrequency(&mut v);
    }
    v.max(1)
}

/// COM in the multithreaded apartment for a worker thread; uninitialised on drop.
pub struct ComMta(bool);

impl ComMta {
    pub fn init() -> Self {
        // SAFETY: initialises COM for the calling thread only; balanced in Drop when it worked.
        Self(
            unsafe {
                windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_MULTITHREADED,
                )
            }
            .is_ok(),
        )
    }
}

impl Drop for ComMta {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx on this thread.
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

/// COM in a single-threaded apartment for a short-lived thread (a picker, a shell call);
/// uninitialised on drop.
pub struct ComSta(bool);

impl ComSta {
    pub fn init() -> Self {
        use windows::Win32::System::Com::{
            CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };
        // SAFETY: initialises COM for the calling thread only; balanced in Drop when it worked.
        Self(
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
                .is_ok(),
        )
    }
}

impl Drop for ComSta {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx on this thread.
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

/// Unloads COM DLLs nothing uses any more (the encoder MFTs after a recording): the worker
/// keeps the MTA alive, so they would otherwise stay loaded with their heaps.
pub fn free_unused_libraries() {
    // SAFETY: no arguments to uphold; COM only unloads DLLs whose DllCanUnloadNow agrees.
    unsafe { windows::Win32::System::Com::CoFreeUnusedLibrariesEx(0, None) };
}

/// Writes `text` to the console the user started Pilox from (`--version`). A windows-subsystem
/// exe has no console of its own: with stdout redirected the text goes there, otherwise it is
/// written to the parent's console. Returns false when there is neither.
pub fn console_print(text: &str) -> bool {
    use std::io::Write;
    use windows::Win32::System::Console::{
        AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE,
    };
    // SAFETY: plain queries and an attach to the parent's console; no handle is kept.
    let redirected =
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
    if redirected {
        let mut out = std::io::stdout();
        return out
            .write_all(text.as_bytes())
            .and_then(|()| out.flush())
            .is_ok();
    }
    // SAFETY: attaching to the parent process's console, if it has one.
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_err() {
        return false;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .open("CONOUT$")
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .is_ok()
}

/// The user's Downloads folder (T2), where Deck uploads go (`Downloads\Pilox`).
pub fn known_downloads() -> Option<std::path::PathBuf> {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Downloads)
}
