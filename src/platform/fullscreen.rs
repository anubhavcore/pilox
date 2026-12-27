//! Foreground window state for the game strip and smart hiding (ARCHITECTURE §9.6). Event
//! driven, no polling: the resident EVENT_SYSTEM_FOREGROUND hook (platform/system.rs) makes T0
//! read the new foreground here; while a fullscreen application is in front, two more WinEvent
//! hooks exist: EVENT_OBJECT_LOCATIONCHANGE on the foreground window only (it may leave
//! fullscreen without losing the foreground) and the cursor's show / hide events (the strip
//! hides its pointer target while a game hides the cursor). Every callback only posts, or arms a
//! timer. While the dock is on, one more hook follows the window in front (`FrontWatch`).

use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::SHQueryUserNotificationState;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetCursorInfo, GetCursorPos, GetForegroundWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, CURSORINFO,
    CURSOR_SHOWING, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW,
    GA_ROOTOWNER, GWL_STYLE, OBJID_CURSOR, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WS_CAPTION,
};

use super::window::{self, post_message, Window};
use crate::modules::game::classify::{Foreground, Quns, RectI};

/// The foreground window and its process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub hwnd: isize,
    pub pid: u32,
    pub fg: Foreground,
    /// The shell's desktop (Progman / WorkerW) is in front: "show desktop" (Win+D).
    pub desktop: bool,
    /// Window class (logged when the window is classified fullscreen; never its title).
    pub class: [u16; 64],
}

fn rect(r: RECT) -> RectI {
    RectI {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// Window classes of the shell that span a monitor without being applications. Pure.
pub fn shell_class(name: &str) -> (bool, bool) {
    let desktop = matches!(name, "Progman" | "WorkerW");
    let shell = desktop || matches!(name, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd");
    (shell, desktop)
}

/// Reads the current foreground. None when there is no foreground window.
pub fn snapshot() -> Option<Snapshot> {
    // SAFETY: plain queries on the foreground window handle; every out-pointer is a live local
    // of the advertised size. A window that dies meanwhile makes the calls fail harmlessly.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut wr = RECT::default();
        // A window that went away between the calls is no foreground worth classifying.
        if pid == 0 || GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut class).max(0) as usize;
        let name = String::from_utf16_lossy(&class[..n.min(class.len())]);
        let (shell, desktop) = shell_class(&name);
        let mut pt = POINT::default();
        // The desktop's window is on every monitor: the click that brought it was on one.
        let mon = if desktop && GetCursorPos(&mut pt).is_ok() {
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
        };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let quns = SHQueryUserNotificationState()
            .map(|q| Quns::from_raw(q.0))
            .unwrap_or(Quns::Unknown);
        Some(Snapshot {
            hwnd: hwnd.0 as isize,
            pid,
            desktop,
            class,
            fg: Foreground {
                window: rect(wr),
                monitor: rect(mi.rcMonitor),
                maximised: IsZoomed(hwnd).as_bool(),
                captioned: GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0,
                shell,
                own: pid == std::process::id(),
                hidden: !IsWindowVisible(hwnd).as_bool() || cloaked != 0,
                quns,
            },
        })
    }
}

impl Snapshot {
    /// The window it belongs to, when it is a dialog or a tool window of one that shows.
    pub fn owner(&self) -> Option<RectI> {
        let hwnd = HWND(self.hwnd as *mut core::ffi::c_void);
        let mut r = RECT::default();
        // SAFETY: plain queries into a local; a window that is gone fails them.
        unsafe {
            let of = GetAncestor(hwnd, GA_ROOTOWNER);
            let shows = of != hwnd && IsWindowVisible(of).as_bool() && !IsIconic(of).as_bool();
            (shows && GetWindowRect(of, &mut r).is_ok()).then(|| rect(r))
        }
    }

    pub fn class_name(&self) -> String {
        let n = self.class.iter().position(|&c| c == 0);
        String::from_utf16_lossy(&self.class[..n.unwrap_or(self.class.len())])
    }
}

/// Whether the window of `then` still covers its monitor as it did: it may stay in full screen
/// on one monitor while the owner works on another.
pub fn still_covers(then: &Snapshot) -> bool {
    let hwnd = HWND(then.hwnd as *mut core::ffi::c_void);
    let mut r = RECT::default();
    // SAFETY: plain queries into a local; a window that is gone fails them.
    unsafe {
        IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && GetWindowRect(hwnd, &mut r).is_ok()
            && rect(r) == then.fg.window
    }
}

/// True when the system cursor is hidden right now.
pub fn cursor_hidden() -> bool {
    let mut ci = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: out-pointer is a live local with cbSize set.
    unsafe { GetCursorInfo(&mut ci) }.is_ok() && ci.flags.0 & CURSOR_SHOWING.0 == 0
}

static TARGET: AtomicIsize = AtomicIsize::new(0);
static MOVE_MSG: AtomicIsize = AtomicIsize::new(0);
static MOVE_HWND: AtomicIsize = AtomicIsize::new(0);
static CURSOR_MSG: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn on_location(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    // Only the watched window itself moving or resizing, not its carets and children.
    if object == OBJID_WINDOW.0 && hwnd.0 as isize == MOVE_HWND.load(Ordering::Acquire) {
        post_message(
            TARGET.load(Ordering::Acquire),
            MOVE_MSG.load(Ordering::Acquire) as u32,
            0,
            0,
        );
    }
}

unsafe extern "system" fn on_cursor(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if object == OBJID_CURSOR.0 {
        post_message(
            TARGET.load(Ordering::Acquire),
            CURSOR_MSG.load(Ordering::Acquire) as u32,
            usize::from(event == EVENT_OBJECT_HIDE),
            0,
        );
    }
}

static FRONT: AtomicIsize = AtomicIsize::new(0);
static FRONT_TARGET: AtomicIsize = AtomicIsize::new(0);
static FRONT_TIMER: AtomicUsize = AtomicUsize::new(0);
/// A window that is dragged or maximised says so at every step: only its rest counts.
const REST_MS: u32 = 120;

unsafe extern "system" fn on_front_moved(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if object == OBJID_WINDOW.0 && hwnd.0 as isize == FRONT.load(Ordering::Acquire) {
        window::set_timer_raw(
            FRONT_TARGET.load(Ordering::Acquire),
            FRONT_TIMER.load(Ordering::Acquire),
            REST_MS,
        );
    }
}

/// Follows the window in front: when it has moved or changed its size (nothing else says that a
/// window was maximised), a one-shot timer fires on T0. Removed on drop.
pub struct FrontWatch {
    hook: HWINEVENTHOOK,
    pub hwnd: isize,
}

impl FrontWatch {
    pub fn install(target: &Window, timer: usize, snap: &Snapshot) -> Option<Self> {
        FRONT_TARGET.store(target.hwnd().0 as isize, Ordering::Release);
        FRONT_TIMER.store(timer, Ordering::Release);
        FRONT.store(snap.hwnd, Ordering::Release);
        // SAFETY: an out-of-context hook delivered on this thread's message loop, limited to the
        // window's process; the callback only arms a timer.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(on_front_moved),
                snap.pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        (!hook.is_invalid()).then_some(Self {
            hook,
            hwnd: snap.hwnd,
        })
    }
}

impl Drop for FrontWatch {
    fn drop(&mut self) {
        // SAFETY: the hook was installed by this thread and is removed once.
        unsafe {
            let _ = UnhookWinEvent(self.hook);
        }
    }
}

/// The two game-mode hooks; both removed on drop.
pub struct GameHooks {
    location: HWINEVENTHOOK,
    cursor: HWINEVENTHOOK,
}

impl GameHooks {
    /// Watches `snap`'s window for moves (posting `move_msg`) and the cursor for show / hide
    /// (posting `cursor_msg` with wParam 1 = hidden) to `target`.
    pub fn install(target: isize, snap: &Snapshot, move_msg: u32, cursor_msg: u32) -> Option<Self> {
        TARGET.store(target, Ordering::Release);
        MOVE_MSG.store(move_msg as isize, Ordering::Release);
        CURSOR_MSG.store(cursor_msg as isize, Ordering::Release);
        MOVE_HWND.store(snap.hwnd, Ordering::Release);
        // SAFETY: out-of-context hooks delivered on this thread's message loop; the callbacks
        // are plain functions that only post. The location hook is limited to the game's
        // process.
        unsafe {
            let location = SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(on_location),
                snap.pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            let cursor = SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_HIDE,
                None,
                Some(on_cursor),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            if location.is_invalid() || cursor.is_invalid() {
                if !location.is_invalid() {
                    let _ = UnhookWinEvent(location);
                }
                if !cursor.is_invalid() {
                    let _ = UnhookWinEvent(cursor);
                }
                return None;
            }
            Some(Self { location, cursor })
        }
    }
}

impl Drop for GameHooks {
    fn drop(&mut self) {
        // SAFETY: removes the hooks this value installed, exactly once each.
        unsafe {
            let _ = UnhookWinEvent(self.location);
            let _ = UnhookWinEvent(self.cursor);
        }
        MOVE_HWND.store(0, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_windows_are_not_applications() {
        assert_eq!(shell_class("Progman"), (true, true));
        assert_eq!(shell_class("WorkerW"), (true, true));
        assert_eq!(shell_class("Shell_TrayWnd"), (true, false));
        assert_eq!(shell_class("UnrealWindow"), (false, false));
    }
}
