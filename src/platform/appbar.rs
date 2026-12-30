//! The Windows taskbar and the shell, for Pilox's dock (ARCHITECTURE §9.15) and the launcher:
//! auto-hide state (SHAppBarMessage), hiding and showing it, the dock's own place on the edge
//! (an appbar), the pins and the running apps (on T2), activation, Start, search, quick
//! settings and launching the owner's list (ShellExecuteW, on T2).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ShellExecuteExW, ShellExecuteW, ABM_GETSTATE, ABM_NEW, ABM_REMOVE,
    ABM_SETSTATE, APPBARDATA, SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindow, ShowWindowAsync, GWL_EXSTYLE,
    GW_OWNER, SC_TASKLIST, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNA, SW_SHOWNORMAL, WM_CLOSE,
    WM_SYSCOMMAND, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

use crate::modules::taskbar::{
    is_app_window, link_program, AppEntry, AppWindow, Flyout, Pin, MAX_APPS, MAX_DOCK, MAX_WINDOWS,
};

fn taskbar() -> HWND {
    // SAFETY: static class name; a null result is handled by the callers.
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.unwrap_or_default()
}

/// ABM_GETSTATE: the taskbar's auto-hide and always-on-top bits.
pub fn taskbar_state() -> u32 {
    let mut d = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: taskbar(),
        ..Default::default()
    };
    // SAFETY: a correctly sized APPBARDATA for the call.
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut d) as u32 }
}

/// ABM_SETSTATE with exactly `state` (the owner's original, or it with auto-hide).
pub fn set_taskbar_state(state: u32) {
    let mut d = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: taskbar(),
        lParam: LPARAM(state as isize),
        ..Default::default()
    };
    // SAFETY: a correctly sized APPBARDATA for the call.
    unsafe {
        SHAppBarMessage(ABM_SETSTATE, &mut d);
    }
}

/// Pilox has hidden the Windows taskbar.
static BAR_HIDDEN: AtomicBool = AtomicBool::new(false);

/// Hides or shows the Windows taskbar. Its window belongs to explorer, and this waits for it:
/// T2, the guard, and T0 when the session ends.
pub fn show_taskbar(on: bool) {
    BAR_HIDDEN.store(!on, Ordering::Relaxed);
    // SAFETY: a show command for the shell's taskbar window; a null one fails harmlessly.
    unsafe {
        let _ = ShowWindow(taskbar(), if on { SW_SHOWNA } else { SW_HIDE });
    }
}

/// Explorer brought its taskbar back by itself (it restarted, a display changed): hide it
/// again. Never waits.
pub fn keep_taskbar_hidden() -> bool {
    // Only once T2 has the restore file on disk and hid it the first time.
    if !BAR_HIDDEN.load(Ordering::Relaxed) {
        return false;
    }
    let bar = taskbar();
    // SAFETY: a query and a queued show command for the shell's taskbar window.
    unsafe {
        let back = IsWindowVisible(bar).as_bool();
        if back {
            let _ = ShowWindowAsync(bar, SW_HIDE);
        }
        back
    }
}

/// Asks for the Windows taskbar back, when Pilox hid it, without waiting for explorer: when the
/// dock goes (T2 follows with the owner's state, but it may be busy for a while), and in the
/// panic hook.
pub fn give_taskbar_back() {
    if BAR_HIDDEN.swap(false, Ordering::Relaxed) {
        // SAFETY: a queued show command for the shell's taskbar window.
        unsafe {
            let _ = ShowWindowAsync(taskbar(), SW_SHOWNA);
        }
    }
}

/// Lends the Windows taskbar for its tray: shown and in front (T2). An auto-hiding one only
/// slides in when it is in front, so when this is false (Windows kept another window there) the
/// owner sees no taskbar at all.
pub fn borrow_taskbar() -> bool {
    show_taskbar(true);
    bring_to_front(taskbar().0 as isize)
}

/// Appbar notifications (`wParam` of the callback message).
pub const ABN_FULLSCREENAPP: usize = 2;

/// The dock's relation to the edge of its monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockEdge {
    /// Hear of full-screen windows. No room is kept: a maximised window gets the whole monitor,
    /// and the dock steps aside for it.
    Watch,
    /// The dock is gone.
    Leave,
}

/// Registers a window as an appbar without a place, or takes that back. T2: explorer answers.
pub fn dock_place(hwnd: isize, msg: u32, edge: DockEdge) {
    let mut d = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: HWND(hwnd as *mut core::ffi::c_void),
        uCallbackMessage: msg,
        ..Default::default()
    };
    // SAFETY: a correctly sized APPBARDATA; explorer looks the window up by its handle, so one
    // that is gone already is only forgotten.
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut d);
        if edge == DockEdge::Watch {
            SHAppBarMessage(ABM_NEW, &mut d);
            // Explorer may lay its own bar out again for that and show it.
            keep_taskbar_hidden();
        }
    }
}

/// The apps pinned to the Windows taskbar, in its folder's order (Store apps are pinned
/// without a file and cannot be read). T2.
pub fn pins() -> Vec<Pin> {
    let Some(dir) = std::env::var_os("APPDATA").map(|d| {
        Path::new(&d).join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar")
    }) else {
        return Vec::new();
    };
    let mut links: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| Some(e.ok()?.path()))
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
                .take(MAX_DOCK)
                .collect()
        })
        .unwrap_or_default();
    links.sort();
    let explorer = || {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        format!("{root}\\explorer.exe")
    };
    links
        .into_iter()
        .filter_map(|p| {
            let target = p.to_str()?.to_owned();
            let link = super::launcher::read_link(&target).unwrap_or_default();
            // A link without a file points into the shell's own folders: Explorer opens it.
            let exe = link.exe.unwrap_or_else(explorer);
            let path = link_program(&exe, &link.args);
            Some(Pin {
                name: p.file_stem()?.to_string_lossy().into_owned(),
                key: link.id.map_or_else(|| path.clone(), |id| id.to_lowercase()),
                // Links that share a program (web apps) bring a picture of their own.
                icon: link.icon.as_deref().and_then(own_picture).unwrap_or(exe),
                target,
                path,
            })
        })
        .collect()
}

/// An icon place (`file,index`) that is an `.ico` file on a local disk; None for anything else:
/// a program's icons come from the program itself, and a name on the network would be asked for
/// there. Pure.
fn own_picture(place: &str) -> Option<String> {
    let file = match place.rsplit_once(',') {
        Some((file, index)) if index.trim().parse::<i32>().is_ok() => file,
        _ => place,
    };
    let file = file.trim().trim_matches('"');
    let b = file.as_bytes();
    let local = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let ico = file.len() > 4 && file.to_lowercase().ends_with(".ico");
    (local && ico).then(|| file.to_owned())
}

/// What a window says about its app, for the Windows taskbar's use.
#[derive(Default)]
struct Told {
    /// Its AppUserModelID (Store apps show their windows through a shared frame process, and a
    /// browser its web apps, so the process does not say which app it is).
    id: Option<String>,
    icon: Option<String>,
    name: Option<String>,
}

/// T2.
fn told(hwnd: isize) -> Told {
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, SHGetPropertyStoreForWindow,
    };
    // SAFETY: a window handle from the enumeration (a stale one fails); the store is released
    // here.
    let store: windows::core::Result<IPropertyStore> =
        unsafe { SHGetPropertyStoreForWindow(HWND(hwnd as *mut core::ffi::c_void)) };
    let Ok(store) = store else {
        return Told::default();
    };
    Told {
        id: app_property(&store, APP_ID),
        icon: app_property(&store, APP_ICON)
            .as_deref()
            .and_then(own_picture),
        // A name that starts with "@" is a place in a file, not a name.
        name: app_property(&store, APP_NAME).filter(|n| !n.starts_with('@')),
    }
}

/// The properties of System.AppUserModel used here: ID, RelaunchIconResource,
/// RelaunchDisplayNameResource.
pub(super) const APP_ID: u32 = 5;
const APP_ICON: u32 = 3;
const APP_NAME: u32 = 4;

/// One of a window's or a link's System.AppUserModel texts; None when it has none.
pub(super) fn app_property(
    store: &windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore,
    pid: u32,
) -> Option<String> {
    let key = windows::Win32::Foundation::PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid,
    };
    // SAFETY: a live store and a key that outlives the call.
    let v = unsafe { store.GetValue(&key) }.ok()?;
    let text = windows::core::BSTR::try_from(&v).ok()?.to_string();
    (!text.trim().is_empty()).then_some(text)
}

/// Names already read, by program (T2 lists the windows at every change). Capped.
static NAMES: Mutex<Vec<(String, Option<String>)>> = Mutex::new(Vec::new());
const MAX_NAMES: usize = 64;

/// A program's own name for itself, read once.
fn program_name(path: &str) -> Option<String> {
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, n)) = names.iter().find(|(p, _)| p == path) {
        return n.clone();
    }
    if names.len() >= MAX_NAMES {
        names.remove(0);
    }
    let name = super::procs::file_description(path);
    names.push((path.to_owned(), name.clone()));
    name
}

/// Asks a window to close, as its own close button does: it may still ask to save first.
pub fn close_window(hwnd: isize) {
    super::window::post_message(hwnd, WM_CLOSE, 0, 0);
}

/// The open app windows for the dock, front to back. T2.
pub fn dock_windows() -> Vec<AppWindow> {
    app_windows(MAX_WINDOWS)
        .into_iter()
        .filter_map(|w| {
            let path = super::procs::image_path(w.pid)?;
            let told = told(w.hwnd);
            // A Store app's window belongs to a shared process; its title is the app's name.
            let framed = w.name.eq_ignore_ascii_case("ApplicationFrameHost");
            let (id, name) = if framed {
                (told.id, Some(w.title))
            } else {
                let id = told.id.or_else(|| super::procs::app_user_model_id(w.pid));
                (id, told.name.or_else(|| program_name(&path)))
            };
            // Only a packaged app's id ("family!app") is a place in the shell.
            let open = match id.as_deref().filter(|id| id.contains('!')) {
                Some(id) => format!("shell:AppsFolder\\{id}"),
                None => path.clone(),
            };
            Some(AppWindow {
                hwnd: w.hwnd,
                key: id.as_deref().unwrap_or(&path).to_lowercase(),
                name: name.unwrap_or(w.name),
                icon: told.icon.unwrap_or_else(|| open.clone()),
                path: path.to_lowercase(),
                open,
            })
        })
        .collect()
}

pub fn minimise(hwnd: isize) {
    // SAFETY: a queued show command for a window from the enumeration; a stale one fails.
    unsafe {
        let _ = ShowWindowAsync(HWND(hwnd as *mut core::ffi::c_void), SW_MINIMIZE);
    }
}

struct Collect {
    own_pid: u32,
    hwnds: Vec<HWND>,
}

unsafe extern "system" fn collect(hwnd: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: lParam is the &mut Collect passed to EnumWindows below, live for the call.
    let c = unsafe { &mut *(lp.0 as *mut Collect) };
    // Enough candidates; most windows are filtered out below.
    if c.hwnds.len() < 512 {
        c.hwnds.push(hwnd);
    }
    true.into()
}

/// The running apps in z-order (T2: reads other processes' names), at most MAX_APPS.
pub fn running_apps() -> Vec<AppEntry> {
    app_windows(MAX_APPS)
}

fn app_windows(max: usize) -> Vec<AppEntry> {
    let mut c = Collect {
        own_pid: std::process::id(),
        hwnds: Vec::new(),
    };
    // SAFETY: the callback only pushes into `c`, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut c as *mut Collect as isize));
    }
    // SAFETY: plain query.
    let fg = unsafe { GetForegroundWindow() };
    let mut out = Vec::new();
    for hwnd in c.hwnds {
        if out.len() >= max {
            break;
        }
        let mut pid = 0u32;
        // SAFETY: read-only queries on a window handle from EnumWindows (a window that went
        // away meanwhile just fails them).
        let (visible, cloaked, ex, owned, title) = unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let mut cloak = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloak as *mut u32).cast(), 4);
            (
                IsWindowVisible(hwnd).as_bool(),
                cloak != 0,
                GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
                GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid()),
                GetWindowTextLengthW(hwnd).max(0) as usize,
            )
        };
        if pid == c.own_pid {
            continue;
        }
        let tool = ex & WS_EX_TOOLWINDOW.0 != 0;
        let app = ex & WS_EX_APPWINDOW.0 != 0;
        if !is_app_window(visible, cloaked, tool, owned, app, title) {
            continue;
        }
        let mut buf = [0u16; 256];
        // SAFETY: a local buffer and its length; a window that went away returns 0.
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
        let title: String = String::from_utf16_lossy(&buf[..n.min(buf.len())])
            .chars()
            .take(crate::modules::taskbar::MAX_TITLE)
            .collect();
        out.push(AppEntry {
            hwnd: hwnd.0 as isize,
            name: process_stem(pid).unwrap_or_default(),
            active: hwnd == fg,
            pid,
            title,
        });
    }
    out
}

/// "chrome" for chrome.exe.
fn process_stem(pid: u32) -> Option<String> {
    let path = super::procs::image_path(pid)?;
    Path::new(&path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
}

/// Puts the window that was in front before a menu back there, minimised or not.
pub fn activate_as_is(hwnd: isize) {
    // SAFETY: a handle read from GetForegroundWindow; a stale one fails harmlessly.
    unsafe {
        let _ = SetForegroundWindow(HWND(hwnd as *mut core::ffi::c_void));
    }
}

/// Brings an app window to the front (restoring it when minimised). T0: the click on the dock
/// was the last input, so the foreground may move. Never waits for the window: a hung one would
/// hold the island and the dock.
/// False when Windows kept another window in front.
pub fn activate(hwnd: isize) -> bool {
    let h = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: a window handle from the enumeration; a stale one fails harmlessly.
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        SetForegroundWindow(h).as_bool()
    }
}

/// Brings a window to the front from a thread that did not get the last input (Pilox Remote's
/// Open Windows row, T2): restore it when minimised, ask once, and when Windows' foreground
/// lock refuses, ask again with this thread's input attached to the foreground window's for
/// the call (detached at once). No input is injected. True when the window is in front.
pub fn bring_to_front(hwnd: isize) -> bool {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, PeekMessageW, MSG, PM_NOREMOVE,
    };
    let h = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: a window handle the phone picked from the published list (a stale one fails
    // harmlessly); the attachment is undone before returning; `msg` is a local.
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        if SetForegroundWindow(h).as_bool() && GetForegroundWindow() == h {
            return true;
        }
        // AttachThreadInput needs a message queue on this thread.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let attached =
            fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(h);
        let _ = SetForegroundWindow(h);
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        GetForegroundWindow() == h
    }
}

/// Opens Start the way the Windows key does, without injecting input, or closes the open one.
pub fn open_start() {
    // SAFETY: posts a system command to the shell's taskbar window.
    unsafe {
        let _ = PostMessageW(
            Some(taskbar()),
            WM_SYSCOMMAND,
            WPARAM(SC_TASKLIST as usize),
            LPARAM(0),
        );
    }
}

/// ShellExecute "open" (T2): the owner's launcher entries and the quick-settings URI.
pub fn shell_open(target: &str) -> bool {
    // SAFETY: strings live for the call; no window owner.
    let r = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(target),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute returns a value above 32 on success.
    r.0 as usize > 32
}

/// ShellExecuteEx "open" without the shell's error dialog (T2): a target that does not
/// resolve fails quietly, so the caller can try the next one.
pub fn shell_open_quiet(target: &str) -> bool {
    let file = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to live for the call; no window owner.
    unsafe { ShellExecuteExW(&mut info) }.is_ok()
}

/// Quick settings (Wi-Fi, volume, Bluetooth) through its shell URI.
const QUICK_SETTINGS_URI: &str = "ms-actioncenter:controlcenter/&showFooter=true";

/// Windows' search, as its own shell folder.
pub const SEARCH_TARGET: &str = "shell:::{2559a1f8-21d7-11d4-bdaf-00c04f60b9f0}";
/// Notifications and the calendar (what a click on the Windows clock opens).
const NOTIFICATIONS_URI: &str = "ms-actioncenter:";

/// The window of a panel that is open. It may be without the focus: quick settings is, when
/// Windows keeps another window in front. T2: reads another process' name.
fn open_flyout(which: Flyout) -> Option<isize> {
    let class = HSTRING::from(which.class());
    let mut after = None;
    // Every Store app that runs has a window of the notifications' class.
    for _ in 0..256 {
        let mut pid = 0u32;
        let mut cloaked = 0u32;
        let mut r = RECT::default();
        let mut m = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: a lookup by a class name after a window found the same way, and queries on that
        // window into locals of the advertised sizes; one that is gone fails them.
        let shows = unsafe {
            let h = FindWindowExW(None, after, &class, PCWSTR::null()).ok()?;
            after = Some(h);
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
            GetWindowThreadProcessId(h, Some(&mut pid));
            IsWindowVisible(h).as_bool()
                && cloaked == 0
                && GetWindowRect(h, &mut r).is_ok()
                && GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m).as_bool()
        };
        let monitor = m.rcMonitor.bottom - m.rcMonitor.top;
        if shows
            && which.is(
                &process_stem(pid).unwrap_or_default(),
                r.bottom - r.top,
                monitor,
            )
        {
            return after.map(|h| h.0 as isize);
        }
    }
    None
}

/// Opens quick settings or the notifications, or closes the open one: their address only ever
/// opens them, and a click on the dock (which never takes the focus) does not close them. T2.
pub fn toggle_flyout(which: Flyout) {
    let open = open_flyout(which);
    match open {
        Some(hwnd) => close_window(hwnd),
        None => {
            shell_open(match which {
                Flyout::Quick => QUICK_SETTINGS_URI,
                Flyout::Notifications => NOTIFICATIONS_URI,
            });
        }
    }
    crate::log!(
        "taskbar: {which:?} {}",
        if open.is_some() { "closed" } else { "opened" }
    );
}

/// Focuses the first visible app window owned by `pid` or one of its ancestors (a terminal
/// hosting the agent). T2; the click on the island was the last input, so the foreground may
/// move. Windows Terminal tabs cannot be selected from outside: only the window comes forward.
pub fn focus_process_tree(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let procs = super::procs::snapshot();
    let mut chain = vec![pid];
    chain.extend(
        super::procs::ancestors(&procs, pid, 8)
            .into_iter()
            .map(|(p, _)| p),
    );
    let mut c = Collect {
        own_pid: std::process::id(),
        hwnds: Vec::new(),
    };
    // SAFETY: the callback only pushes into `c`, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut c as *mut Collect as isize));
    }
    for want in chain {
        for &hwnd in &c.hwnds {
            let mut owner = 0u32;
            // SAFETY: read-only queries on a window from EnumWindows.
            let (visible, ex, owned, title) = unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut owner));
                (
                    IsWindowVisible(hwnd).as_bool(),
                    GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
                    GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid()),
                    GetWindowTextLengthW(hwnd).max(0) as usize,
                )
            };
            let tool = ex & WS_EX_TOOLWINDOW.0 != 0;
            let app = ex & WS_EX_APPWINDOW.0 != 0;
            if owner == want
                && owner != c.own_pid
                && is_app_window(visible, false, tool, owned, app, title)
            {
                activate(hwnd.0 as isize);
                return true;
            }
        }
    }
    false
}

/// Registers `window` for shell hook messages (app windows created, destroyed, activated);
/// returns the message id they arrive with (0 when unavailable).
pub fn register_shell_hook(window: &super::window::Window) -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{
        RegisterShellHookWindow, RegisterWindowMessageW,
    };
    // SAFETY: a live window of ours and a static message name.
    unsafe {
        if !RegisterShellHookWindow(window.hwnd()).as_bool() {
            return 0;
        }
        RegisterWindowMessageW(w!("SHELLHOOK"))
    }
}

pub fn deregister_shell_hook(window: &super::window::Window) {
    // SAFETY: a live window of ours, registered by `register_shell_hook`.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::DeregisterShellHookWindow(window.hwnd());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_ico_file_is_a_picture_of_its_own() {
        let ico = r"C:\Users\me\Web Apps\Mail.ico";
        for place in [ico, &format!("{ico},0"), &format!("\"{ico}\",-1")] {
            assert_eq!(own_picture(place).as_deref(), Some(ico), "{place}");
        }
        for place in [
            r"C:\Program Files\App\app.exe,0",
            r"\\server\share\x.ico,0",
            r"//server/share/x.ico",
            r"%SystemRoot%\x.ico",
            "x.ico",
            "",
            ".ico",
        ] {
            assert_eq!(own_picture(place), None, "{place}");
        }
        assert_eq!(
            own_picture(r"D:\a,b.ico").as_deref(),
            Some(r"D:\a,b.ico"),
            "a comma in the name"
        );
    }
}
