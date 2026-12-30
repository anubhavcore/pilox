//! The surface window (pixels, always click-through) and the hit-proxy window (input inside its
//! region only), ARCHITECTURE §5.1 / §6.1. Both are owned by T0.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAKED,
    DWMWA_COLOR_NONE, DWMWA_USE_HOSTBACKDROPBRUSH, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::Graphics::Gdi::{
    CreatePolyPolygonRgn, CreatePolygonRgn, DeleteObject, SetWindowRgn, HGDIOBJ, WINDING,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CreateWindowExW, DefWindowProcW, DeferWindowPos, DestroyWindow,
    DispatchMessageW, EndDeferWindowPos, EnumWindows, FindWindowExW, FindWindowW, GetClassNameW,
    GetClientRect, GetMessageW, GetWindow, GetWindowLongPtrW, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, KillTimer,
    LoadCursorW, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, CS_DBLCLKS, GWLP_USERDATA, GWL_EXSTYLE, GW_HWNDNEXT, GW_HWNDPREV, GW_OWNER,
    HTCAPTION, HTCLIENT, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, ICON_BIG, ICON_SMALL,
    IDC_ARROW, LWA_ALPHA, MSG, PM_REMOVE, SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW,
    SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOWPOS, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_COMMAND, WM_NCHITTEST, WM_SETICON, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WNDCLASS_STYLES,
    WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
};

use super::monitor::Layout;
use super::ownicon::{self, Icon};
use super::tray;

const SURFACE_EX: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_TOPMOST.0
        | WS_EX_TOOLWINDOW.0
        | WS_EX_LAYERED.0
        | WS_EX_TRANSPARENT.0
        | WS_EX_NOREDIRECTIONBITMAP.0
        | WS_EX_NOACTIVATE.0,
);
const PROXY_EX: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0 | WS_EX_NOACTIVATE.0,
);

/// Desktop widget layer: click-through like the surface, but not topmost (it sits at the bottom
/// of the z-order unless the user is editing or asked for it on top).
const WIDGET_EX: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_TOOLWINDOW.0
        | WS_EX_LAYERED.0
        | WS_EX_TRANSPARENT.0
        | WS_EX_NOREDIRECTIONBITMAP.0
        | WS_EX_NOACTIVATE.0,
);

/// The dock (ARCHITECTURE §9.15): topmost, never activated, takes clicks.
const NOTCH_EX: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0 | WS_EX_NOACTIVATE.0,
);
const NOTCH_CLASS: PCWSTR = w!("PiloxNotch");
/// The dock's class is registered on its first use only.
static NOTCH_REGISTERED: AtomicBool = AtomicBool::new(false);

/// The Settings window (Step 5a): a normal top-level window (taskbar, Alt-Tab, activatable),
/// frameless, drawn by composition only.
const SETTINGS_EX: WINDOW_EX_STYLE =
    WINDOW_EX_STYLE(WS_EX_APPWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0);
const SETTINGS_STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_POPUP.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);
const SETTINGS_CLASS: PCWSTR = w!("PiloxSettings");
static SETTINGS_REGISTERED: AtomicBool = AtomicBool::new(false);
/// Height of the Settings window's drag strip, DIP.
pub const SETTINGS_CAPTION_DIP: f32 = 48.0;
/// The close button in the strip's right end, DIP (not part of the drag area).
pub const SETTINGS_CLOSE_DIP: f32 = 48.0;

const SURFACE_CLASS: PCWSTR = w!("PiloxSurface");
const WIDGET_CLASS: PCWSTR = w!("PiloxWidgets");
/// The widget layer's hit proxy (Step 7a): no pixels, input only inside its region.
const WIDGET_HIT_CLASS: PCWSTR = w!("PiloxWidgetHit");
static WIDGET_HIT_REGISTERED: AtomicBool = AtomicBool::new(false);
/// Like the island's proxy (§5.1) but not topmost: it follows the layer's z-order.
const WIDGET_HIT_EX: WINDOW_EX_STYLE =
    WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0 | WS_EX_NOACTIVATE.0);
/// Rectangles one widget hit region can hold (every clock and widget kind, with room).
pub const MAX_HIT_RECTS: usize = 16;
const PROXY_CLASS: PCWSTR = w!("PiloxProxy");

/// What a sink wants the window procedure to do after it handled a message.
pub enum Reply {
    Handled(LRESULT),
    Default,
    /// Run the tray menu's modal loop with no borrow of the sink alive, then call
    /// `Sink::menu_command` with the result (0: dismissed).
    TrayMenu(Box<tray::MenuModel>),
    /// Run the shelf drag-out (`DoDragDrop`, a modal loop) for these paths with no borrow of
    /// the sink alive.
    DragOut(Vec<String>),
}

/// T0 state that receives window messages. The window procedure borrows it only for messages
/// listed by `wants`, and never while another handler runs (see `route`).
pub trait Sink {
    fn wants(msg: u32) -> bool;
    fn handle(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Reply;
    fn menu_command(&mut self, id: u32);
    /// A pointer-free replacement for `msg` that can be posted and handled after the running
    /// handler returns. Messages whose parameters point into the sender's stack (WM_DPICHANGED,
    /// WM_SETTINGCHANGE) must be translated here; the rest are re-posted unchanged.
    fn substitute(msg: u32, wparam: WPARAM, lparam: LPARAM) -> (u32, WPARAM, LPARAM);
    /// Called when a deferred message could not be re-posted (queue full), so whatever its
    /// parameters own can be released.
    fn discard(msg: u32, wparam: WPARAM, lparam: LPARAM);
}

/// How the window procedure treats one message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Not a message the sink handles: DefWindowProcW.
    Default,
    /// Borrow the sink and run its handler.
    Dispatch,
    /// A handler is already running on this thread (a Win32 call inside it sent this message
    /// synchronously). Post a substitute and return, so the sink is never borrowed twice.
    Defer,
}

/// Pure re-entrancy decision (docs/RULES.md §6), unit tested.
pub fn route(wanted: bool, in_handler: bool) -> Route {
    match (wanted, in_handler) {
        (false, _) => Route::Default,
        (true, false) => Route::Dispatch,
        (true, true) => Route::Defer,
    }
}

/// True while a sink handler runs. Window procedures run only on T0; the atomic is just a
/// `Sync` cell.
static IN_HANDLER: AtomicBool = AtomicBool::new(false);

/// The message a second launch sends to the running Pilox (0 until `create_windows`). Windows
/// numbers it by its name, which carries the test suffix, so a test instance and the owner's
/// Pilox never answer each other.
static OPEN_MSG: AtomicU32 = AtomicU32::new(0);

fn open_message() -> u32 {
    let name = super::instance::wide("Pilox.Open");
    // SAFETY: a NUL-terminated name that outlives the call.
    unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
}

/// A second launch: asks the running Pilox to open the island. The class is shared by every
/// instance, so each gets the message and only the one that knows it acts.
pub fn ask_to_open() {
    let msg = open_message();
    let mut after = None;
    // Two at most: the owner's and a test's.
    for _ in 0..4 {
        // SAFETY: a lookup by a static class name, and a posted message without pointers.
        unsafe {
            let Ok(h) = FindWindowExW(None, after, PROXY_CLASS, None) else {
                return;
            };
            if msg != 0 {
                let _ = PostMessageW(Some(h), msg, WPARAM(0), LPARAM(0));
            }
            after = Some(h);
        }
    }
}

/// Owner of a top-level window; destroys it on drop.
pub struct Window {
    hwnd: HWND,
    /// The Settings window's own, small and large: destroyed after the window (`Drop` runs first).
    icons: Option<[Icon; 2]>,
}

impl Window {
    /// Pilox's icon for the taskbar button and Alt+Tab. On the window and not on its class: a
    /// class keeps its icons (6 GDI and 2 USER objects) when the window is gone.
    fn set_icons(&mut self) {
        let hwnd = self.hwnd.0 as isize;
        let icons = match (ownicon::small(hwnd), ownicon::large(hwnd)) {
            (Ok(small), Ok(large)) => [small, large],
            (Err(e), _) | (_, Err(e)) => {
                crate::log!("settings: icon {:?}", e.code());
                return;
            }
        };
        for (which, icon) in [ICON_SMALL, ICON_BIG].into_iter().zip(&icons) {
            // SAFETY: our own live window; both icons outlive it (`icons` drops after it).
            unsafe {
                SendMessageW(
                    self.hwnd,
                    WM_SETICON,
                    Some(WPARAM(which as usize)),
                    Some(LPARAM(icon.0 .0 as isize)),
                );
            }
        }
        self.icons = Some(icons);
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Value usable from other threads to post messages to this window.
    pub fn raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    /// Installs the sink pointer the window procedure dispatches to. Pass null to detach.
    ///
    /// # Safety
    /// `sink` must stay valid until it is detached, and must only be used on this thread.
    unsafe fn attach<S: Sink>(&self, sink: *mut S) {
        // SAFETY: the window is alive (owned by self); the caller guarantees pointer validity.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, sink as isize);
        }
    }

    /// `attach` for a window created after the message loop started (the dock).
    ///
    /// # Safety
    /// As `attach`: `sink` is the sink the loop runs (it outlives the window, which detaches
    /// itself in Drop), used on this thread only.
    pub unsafe fn attach_late<S: Sink>(&self, sink: *mut S) {
        // SAFETY: forwarded from the caller.
        unsafe { self.attach(sink) }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window was created by this thread and is destroyed exactly once.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Clears IN_HANDLER when the handler scope ends.
struct HandlerScope;

impl HandlerScope {
    /// Also tells the stall watchdog which message T0 is running (Phase 9.1).
    fn enter(msg: u32) -> Self {
        IN_HANDLER.store(true, Ordering::Relaxed);
        crate::diag::watchdog::enter(msg);
        HandlerScope
    }
}

impl Drop for HandlerScope {
    fn drop(&mut self) {
        crate::diag::watchdog::leave();
        IN_HANDLER.store(false, Ordering::Relaxed);
    }
}

unsafe extern "system" fn wndproc<S: Sink>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg != 0 && msg == OPEN_MSG.load(Ordering::Relaxed) {
        crate::event::post_event(crate::event::AppEvent::OpenAsked);
        return LRESULT(0);
    }
    match route(S::wants(msg), IN_HANDLER.load(Ordering::Relaxed)) {
        Route::Default => {}
        Route::Defer => {
            let (m, w, l) = S::substitute(msg, wparam, lparam);
            // SAFETY: posting to our own live window; the parameters carry no borrowed pointer.
            if unsafe { PostMessageW(Some(hwnd), m, w, l) }.is_err() {
                S::discard(m, w, l);
            }
            return LRESULT(0);
        }
        Route::Dispatch => {
            // SAFETY: GWLP_USERDATA holds either 0 or a `*mut S` installed by `attach`, valid
            // until detached; T0 is the only thread that runs this procedure.
            let sink = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut S;
            if !sink.is_null() {
                let reply = {
                    let _scope = HandlerScope::enter(msg);
                    // SAFETY: see above. IN_HANDLER was false, so no other borrow of the sink
                    // exists; any message sent to us while this borrow lives is deferred.
                    unsafe { (*sink).handle(hwnd, msg, wparam, lparam) }
                };
                match reply {
                    Reply::Handled(r) => return r,
                    Reply::Default => {}
                    Reply::DragOut(paths) => {
                        let dropped = super::dragdrop::drag_out(hwnd, &paths);
                        crate::log!("shelf: drag out done accepted={dropped}");
                        return LRESULT(0);
                    }
                    Reply::TrayMenu(model) => {
                        // The modal loop dispatches messages normally: no borrow is alive.
                        let id = tray::run_menu(hwnd, &model);
                        // SAFETY: re-read after the modal loop; same validity argument.
                        let sink = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut S;
                        if !sink.is_null() {
                            let _scope = HandlerScope::enter(WM_COMMAND);
                            // SAFETY: as above; IN_HANDLER is false after the modal loop.
                            unsafe { (*sink).menu_command(id) };
                        }
                        return LRESULT(0);
                    }
                }
            }
        }
    }
    // SAFETY: forwarding the unmodified message to the default procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn hinstance() -> Result<HINSTANCE> {
    // SAFETY: null module name returns the exe's own module handle, never freed.
    Ok(unsafe { GetModuleHandleW(PCWSTR::null())? }.into())
}

fn register_class<S: Sink>(class: PCWSTR, inst: HINSTANCE) -> Result<()> {
    register_class_with(class, inst, wndproc::<S>, WNDCLASS_STYLES(0))
}

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

fn register_class_with(
    class: PCWSTR,
    inst: HINSTANCE,
    proc: WndProc,
    style: WNDCLASS_STYLES,
) -> Result<()> {
    // SAFETY: loading a stock system cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW)? };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style,
        lpfnWndProc: Some(proc),
        hInstance: inst,
        hCursor: cursor,
        lpszClassName: class,
        ..Default::default()
    };
    // SAFETY: `wc` is fully initialised and lives for the call; the class name is static.
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(())
}

fn create(ex: WINDOW_EX_STYLE, class: PCWSTR, inst: HINSTANCE, l: &Layout) -> Result<Window> {
    // SAFETY: registered class, static strings, no parent; the HWND is wrapped immediately.
    let hwnd = unsafe {
        CreateWindowExW(
            ex,
            class,
            w!("Pilox"),
            WS_POPUP,
            l.x,
            l.y,
            l.width,
            l.height,
            None,
            None,
            Some(inst),
            None,
        )?
    };
    Ok(Window { hwnd, icons: None })
}

/// Creates the surface and proxy windows over the same rectangle. Neither is shown yet.
pub fn create_windows<S: Sink>(layout: &Layout) -> Result<(Window, Window)> {
    let inst = hinstance()?;
    register_class::<S>(SURFACE_CLASS, inst)?;
    register_class::<S>(PROXY_CLASS, inst)?;
    let surface = create(SURFACE_EX, SURFACE_CLASS, inst, layout)?;
    // A layered window shows nothing until its layering mode is set; full alpha leaves the
    // composition content untouched.
    // SAFETY: live window owned by `surface`.
    unsafe { SetLayeredWindowAttributes(surface.hwnd, COLORREF(0), 255, LWA_ALPHA)? };
    let proxy = create(PROXY_EX, PROXY_CLASS, inst, layout)?;
    OPEN_MSG.store(open_message(), Ordering::Relaxed);
    Ok((surface, proxy))
}

/// Creates the desktop widget layer window, hidden, with no size yet.
pub fn create_widget_window<S: Sink>() -> Result<Window> {
    let inst = hinstance()?;
    register_class_with(WIDGET_CLASS, inst, widget_wndproc::<S>, WNDCLASS_STYLES(0))?;
    let nowhere = Layout {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        scale: 1.0,
    };
    let window = create(WIDGET_EX, WIDGET_CLASS, inst, &nowhere)?;
    // SAFETY: live window owned by `window`; see `create_windows` for why this is needed.
    unsafe { SetLayeredWindowAttributes(window.hwnd, COLORREF(0), 255, LWA_ALPHA)? };
    Ok(window)
}

/// Creates the widget layer's hit proxy, hidden. A window region clips what a window shows, so
/// the layer itself cannot be shaped to its draggable cells without clipping the locked ones;
/// this window, which shows nothing, takes the region instead (the island's two-window model,
/// ARCHITECTURE §5.1). Warm: exists only while an unlocked cell is shown or edit mode is on.
pub fn create_widget_hit_window<S: Sink>() -> Result<Window> {
    let inst = hinstance()?;
    if !WIDGET_HIT_REGISTERED.swap(true, Ordering::Relaxed) {
        // Double-clicks only here: a double-click on a widget opens its Settings page.
        register_class_with(WIDGET_HIT_CLASS, inst, widget_wndproc::<S>, CS_DBLCLKS)?;
    }
    let nowhere = Layout {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        scale: 1.0,
    };
    create(WIDGET_HIT_EX, WIDGET_HIT_CLASS, inst, &nowhere)
}

/// Creates the dock's window, hidden (Cold: only while the dock is on).
pub fn create_notch_window<S: Sink>() -> Result<Window> {
    let inst = hinstance()?;
    if !NOTCH_REGISTERED.swap(true, Ordering::Relaxed) {
        register_class::<S>(NOTCH_CLASS, inst)?;
    }
    let nowhere = Layout {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        scale: 1.0,
    };
    create(NOTCH_EX, NOTCH_CLASS, inst, &nowhere)
}

/// True where a Settings-window point (client DIP) drags the window: the top strip, except
/// the close button at its right end. Pure.
pub fn settings_caption_hit(p: (f32, f32), width: f32) -> bool {
    p.1 >= 0.0 && p.1 < SETTINGS_CAPTION_DIP && p.0 >= 0.0 && p.0 < width - SETTINGS_CLOSE_DIP
}

/// The Settings class's procedure: answers WM_NCHITTEST itself (pure, no app state, so it is
/// safe while a handler runs and is never deferred) and hands everything else to `wndproc`.
unsafe extern "system" fn settings_wndproc<S: Sink>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCHITTEST {
        // SAFETY: default processing of an unmodified message.
        let r = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        if r.0 != HTCLIENT as isize {
            return r;
        }
        let mut pt = POINT {
            x: (lparam.0 & 0xFFFF) as i16 as i32,
            y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
        };
        let mut rc = RECT::default();
        // SAFETY: plain queries on our own live window with locals that outlive the calls.
        let (dpi, ok) = unsafe {
            let ok =
                ScreenToClient(hwnd, &mut pt).as_bool() && GetClientRect(hwnd, &mut rc).is_ok();
            (GetDpiForWindow(hwnd), ok)
        };
        let s = dpi.max(96) as f32 / 96.0;
        if ok && settings_caption_hit((pt.x as f32 / s, pt.y as f32 / s), rc.right as f32 / s) {
            return LRESULT(HTCAPTION as isize);
        }
        return r;
    }
    // SAFETY: forwarded unchanged to the shared procedure.
    unsafe { wndproc::<S>(hwnd, msg, wparam, lparam) }
}

/// Creates the Settings window, hidden, at (x, y, w, h) physical pixels: DWM rounded corners,
/// host backdrop on (for the glass material), dark title-bar mode (all Pilox bodies are dark).
pub fn create_settings_window<S: Sink>(x: i32, y: i32, w: i32, h: i32) -> Result<Window> {
    let inst = hinstance()?;
    if !SETTINGS_REGISTERED.swap(true, Ordering::Relaxed) {
        register_class_with(
            SETTINGS_CLASS,
            inst,
            settings_wndproc::<S>,
            WNDCLASS_STYLES(0),
        )?;
    }
    // SAFETY: registered class, static strings, no parent; the HWND is wrapped immediately.
    let hwnd = unsafe {
        CreateWindowExW(
            SETTINGS_EX,
            SETTINGS_CLASS,
            w!("Pilox Settings"),
            SETTINGS_STYLE,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(inst),
            None,
        )?
    };
    let mut window = Window { hwnd, icons: None };
    window.set_icons();
    let round = DWMWCP_ROUND;
    let on = windows::core::BOOL(1);
    // SAFETY: live window owned by `window`; each attribute value is a local read during the
    // call with its exact size. A failure only loses the cosmetic, so it is logged.
    unsafe {
        let r = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const core::ffi::c_void,
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        if let Err(e) = r {
            crate::log!("settings: corner preference {:?}", e.code());
        }
        let r = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &on as *const _ as *const core::ffi::c_void,
            size_of::<windows::core::BOOL>() as u32,
        );
        if let Err(e) = r {
            crate::log!("settings: dark mode {:?}", e.code());
        }
        // No system border: the view draws the glass rim on that pixel (Step 7e), which the
        // 1 DIP DWM border would otherwise cover.
        let none = DWMWA_COLOR_NONE;
        let r = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &none as *const _ as *const core::ffi::c_void,
            size_of::<u32>() as u32,
        );
        if let Err(e) = r {
            crate::log!("settings: border colour {:?}", e.code());
        }
    }
    allow_host_backdrop(&window);
    Ok(window)
}

/// Windows refused `DWMWA_USE_HOSTBACKDROPBRUSH` (it came with Windows 11): glass has nothing
/// to show, so every theme takes its solid body (`SystemState::glass_allowed`).
static NO_BACKDROP: AtomicBool = AtomicBool::new(false);

/// Whether windows may show what is behind them. True until a window was refused it.
pub fn host_backdrop() -> bool {
    !NO_BACKDROP.load(Ordering::Relaxed)
}

/// Lets the host backdrop brush sample what is behind `window`, which it does only when the
/// window opts in (ARCHITECTURE §6.4).
pub fn allow_host_backdrop(window: &Window) {
    let on = BOOL(1);
    // SAFETY: live window; the attribute is a 4-byte BOOL read during the call.
    let r = unsafe {
        DwmSetWindowAttribute(
            window.hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            &on as *const _ as *const core::ffi::c_void,
            size_of::<BOOL>() as u32,
        )
    };
    if let Err(e) = r {
        crate::log!("glass: no host backdrop {:?}, solid themes", e.code());
        NO_BACKDROP.store(true, Ordering::Relaxed);
    }
}

/// Shows the Settings window (restored if minimised) and brings it to the front.
pub fn focus_settings(window: &Window) {
    // SAFETY: live window owned by the caller.
    unsafe {
        let cmd = if IsIconic(window.hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindow(window.hwnd, cmd);
        let _ = SetForegroundWindow(window.hwnd);
    }
}

/// Places and shows the dock's window (physical pixels), topmost, not activated.
pub fn place_dock(window: &Window, [x, y, w, h]: [i32; 4]) {
    // SAFETY: live window owned by the caller.
    unsafe {
        let _ = SetWindowPos(
            window.hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSENDCHANGING,
        );
    }
}

pub fn hide_dock(window: &Window) {
    // SAFETY: live window owned by the caller.
    unsafe {
        let _ = ShowWindow(window.hwnd, SW_HIDE);
    }
}

/// Shows the widget layer over `area` without activating it: above every window when
/// `on_top`, otherwise directly above the shell's desktop host (`desktop_slot`).
pub fn place_widget(window: &Window, area: &Layout, on_top: bool) {
    WIDGET_ON_TOP.store(on_top, Ordering::Relaxed);
    let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOSENDCHANGING;
    // SAFETY: live window owned by the caller.
    unsafe {
        if !on_top {
            // Leaving the topmost band takes its own call; an insert-after slot alone keeps
            // the flag.
            let _ = SetWindowPos(
                window.hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOSENDCHANGING,
            );
        }
        let after = if on_top {
            HWND_TOPMOST
        } else {
            // No shell desktop at all (explorer not running): nothing to sink under.
            desktop_slot(window.hwnd).unwrap_or(HWND_BOTTOM)
        };
        let _ = SetWindowPos(
            window.hwnd,
            Some(after),
            area.x,
            area.y,
            area.width,
            area.height,
            flags,
        );
    }
}

/// Whether the widget layer already sits where `place_widget(.., on_top)` would put it: in the
/// right band, its hit window (if any) directly above it, and, outside the topmost band,
/// directly above the shell's desktop host. Reads the z-order only.
pub fn widget_stacked(layer: &Window, hit: Option<&Window>, on_top: bool) -> bool {
    // SAFETY: z-order and style reads of live windows owned by the caller.
    unsafe {
        let topmost = |h: HWND| GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        if topmost(layer.hwnd) != on_top {
            return false;
        }
        if let Some(hit) = hit {
            if topmost(hit.hwnd) != on_top
                || GetWindow(layer.hwnd, GW_HWNDPREV).ok() != Some(hit.hwnd)
            {
                return false;
            }
        }
        if on_top {
            return true;
        }
        match desktop_host() {
            Some(host) => GetWindow(layer.hwnd, GW_HWNDNEXT).ok() == Some(host),
            None => true,
        }
    }
}

/// True while the widget layer is in its topmost mode (edit mode or "on top"). Written by
/// `place_widget` on T0, read by `widget_wndproc` without touching app state (§6).
static WIDGET_ON_TOP: AtomicBool = AtomicBool::new(false);

/// What sits directly above the desktop host in the z-order, walking up (`GW_HWNDPREV`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Above {
    /// One of Pilox's own windows (skipped: the layer is about to move).
    pub ours: bool,
    /// The widget layer's hit window (the layer stays directly below it).
    pub hit: bool,
    pub topmost: bool,
}

/// Where the layer goes so it lands directly above the desktop host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot<T> {
    /// Insert after (i.e. directly below) this window, which is just above the host.
    After(T),
    /// The host is the highest non-topmost window: the top of the normal band is above it.
    Top,
}

/// Longest walk up from the host (our own windows are the only ones skipped, at most four).
const MAX_SLOT_WALK: usize = 8;

/// Pure choice of the insert-after slot from the windows above the host, nearest first.
/// Inserting after the host itself would put the layer under it (24H2+ `Progman` is a
/// full-screen top-level window), so the slot is always the window above the host. The layer
/// (`under_hit`) goes directly below its hit window when that is already there, so a move of
/// the layer alone keeps the hit window above it.
pub fn pick_slot<T>(above: impl IntoIterator<Item = (T, Above)>, under_hit: bool) -> Slot<T> {
    for (h, a) in above.into_iter().take(MAX_SLOT_WALK) {
        if under_hit && a.hit {
            return Slot::After(h);
        }
        if a.ours {
            continue;
        }
        return if a.topmost { Slot::Top } else { Slot::After(h) };
    }
    Slot::Top
}

/// The top-level window that owns `SHELLDLL_DefView`: `Progman` normally (on 24H2+ the
/// WorkerW and DefView are its children), a top-level WorkerW on older builds or while the
/// wallpaper host is raised. Resolved on every placement, never cached (explorer restarts).
fn desktop_host() -> Option<HWND> {
    // SAFETY: plain window lookups with static class names; nothing is retained.
    unsafe {
        if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) {
            if FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok() {
                return Some(progman);
            }
            let mut found = HWND::default();
            let _ = EnumWindows(
                Some(find_defview_worker),
                LPARAM(&mut found as *mut HWND as isize),
            );
            return Some(if found.is_invalid() { progman } else { found });
        }
    }
    None
}

/// Whether an app's window (or Pilox's Settings) shows over `area`, above the desktop host: what
/// a layer in the topmost band would cover. Reads the z-order only.
pub fn app_over_desktop(area: &Layout) -> bool {
    /// More windows than stand between any desktop and the top; the walk ends at the top anyway.
    const MAX_WALK: usize = 1024;
    let Some(host) = desktop_host() else {
        return false;
    };
    // SAFETY: GetWindow reads the z-order of live windows only.
    let up = |h: HWND| unsafe { GetWindow(h, GW_HWNDPREV) }.ok();
    std::iter::successors(up(host), |&h| up(h))
        .take(MAX_WALK)
        .any(|h| {
            // SAFETY: plain queries on a window from the walk (one that is gone fails them) into
            // locals of the advertised sizes.
            unsafe {
                if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
                    return false;
                }
                let mut r = RECT::default();
                if GetWindowRect(h, &mut r).is_err() || !overlaps(&r, area) {
                    return false;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                if pid == GetCurrentProcessId() {
                    return class_is(h, SETTINGS_CLASS);
                }
                let mut cloaked = 0u32;
                let _ = DwmGetWindowAttribute(
                    h,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    size_of::<u32>() as u32,
                );
                let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
                crate::modules::taskbar::is_app_window(
                    true,
                    cloaked != 0,
                    ex & WS_EX_TOOLWINDOW.0 != 0,
                    GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()),
                    ex & WS_EX_APPWINDOW.0 != 0,
                    GetWindowTextLengthW(h).max(0) as usize,
                )
            }
        })
}

/// Pure.
fn overlaps(r: &RECT, area: &Layout) -> bool {
    r.left < area.x + area.width
        && r.right > area.x
        && r.top < area.y + area.height
        && r.bottom > area.y
}

/// Whether `hwnd` is one of Pilox's windows that lie over the others (all but Settings, which is
/// a window like any app's).
pub fn own_overlay(hwnd: isize) -> bool {
    let h = HWND(hwnd as *mut core::ffi::c_void);
    let mut pid = 0u32;
    // SAFETY: a query on any window handle (a null or stale one leaves 0) into a local.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
        pid == GetCurrentProcessId() && !class_is(h, SETTINGS_CLASS)
    }
}

/// The shell's desktop window (wallpaper and icons, on every monitor) and its rectangle.
pub fn desktop_window() -> Option<(isize, windows::Win32::Foundation::RECT)> {
    let host = desktop_host()?;
    let mut r = windows::Win32::Foundation::RECT::default();
    // SAFETY: a query on a window just looked up, into a local.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(host, &mut r) }.ok()?;
    Some((host.0 as isize, r))
}

unsafe extern "system" fn find_defview_worker(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut class = [0u16; 16];
    // SAFETY: live top-level window from EnumWindows; the buffer outlives the call.
    let n = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
    // SAFETY: `w!` yields a static NUL-terminated string.
    if class[..n.min(class.len())] != *unsafe { w!("WorkerW").as_wide() } {
        return BOOL(1);
    }
    // SAFETY: as above; FindWindowExW only reads.
    if unsafe { FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null()) }.is_ok() {
        // SAFETY: lparam is the `&mut HWND` desktop_host passed, alive for the enumeration.
        unsafe { *(lparam.0 as *mut HWND) = hwnd };
        return BOOL(0);
    }
    BOOL(1)
}

/// The insert-after handle that puts widget window `mover` directly above the desktop host, or
/// None when there is no shell desktop. Event-driven only (placement, z-order requests).
fn desktop_slot(mover: HWND) -> Option<HWND> {
    let host = desktop_host()?;
    let under_hit = class_is(mover, WIDGET_CLASS);
    // SAFETY: GetCurrentProcessId has no preconditions.
    let me = unsafe { GetCurrentProcessId() };
    let above = std::iter::successors(
        // SAFETY: GetWindow reads the z-order of live windows only.
        unsafe { GetWindow(host, GW_HWNDPREV) }.ok(),
        // SAFETY: as above.
        |&h| unsafe { GetWindow(h, GW_HWNDPREV) }.ok(),
    )
    .map(|h| {
        let mut pid = 0u32;
        // SAFETY: reads of a live window's owner and style; `pid` outlives the call.
        let (ex, _) = unsafe {
            (
                GetWindowLongW(h, GWL_EXSTYLE) as u32,
                GetWindowThreadProcessId(h, Some(&mut pid)),
            )
        };
        let ours = pid == me;
        let a = Above {
            ours,
            hit: ours && class_is(h, WIDGET_HIT_CLASS),
            topmost: ex & WS_EX_TOPMOST.0 != 0,
        };
        (h, a)
    });
    Some(match pick_slot(above, under_hit) {
        Slot::After(h) => h,
        Slot::Top => HWND_TOP,
    })
}

/// Whether `hwnd`'s window class is `class` (one of ours: short static names).
fn class_is(hwnd: HWND, class: PCWSTR) -> bool {
    let mut buf = [0u16; 32];
    // SAFETY: a live window; the buffer outlives the call.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    // SAFETY: our class names are static NUL-terminated strings from `w!`.
    buf[..n.min(buf.len())] == *unsafe { class.as_wide() }
}

/// The widget layer's and hit window's procedure: keeps anyone (the shell after Win+D, an
/// app restoring) from pushing them to HWND_BOTTOM, which on 24H2+ is under the full-screen
/// `Progman`. Reads only `WIDGET_ON_TOP` and the z-order, never app state, so it is safe at
/// any re-entrancy depth; everything else goes to `wndproc`.
unsafe extern "system" fn widget_wndproc<S: Sink>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGING && lparam.0 != 0 && !WIDGET_ON_TOP.load(Ordering::Relaxed) {
        // SAFETY: WM_WINDOWPOSCHANGING's lparam is a live, writable WINDOWPOS for this call.
        let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
        if pos.flags & SWP_NOZORDER == SET_WINDOW_POS_FLAGS(0) && pos.hwndInsertAfter == HWND_BOTTOM
        {
            match desktop_slot(hwnd) {
                Some(after) => pos.hwndInsertAfter = after,
                None => pos.flags |= SWP_NOZORDER,
            }
        }
    }
    // SAFETY: forwarded unchanged (apart from the WINDOWPOS edit above).
    unsafe { wndproc::<S>(hwnd, msg, wparam, lparam) }
}

/// Shows one of the island's windows again (the proxy after game mode hid it), topmost, not
/// activated.
pub fn show_one(window: &Window, l: &Layout) {
    // SAFETY: live window owned by the caller.
    unsafe {
        let _ = ShowWindow(window.hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            window.hwnd,
            Some(HWND_TOPMOST),
            l.x,
            l.y,
            l.width,
            l.height,
            SWP_NOACTIVATE | SWP_NOSENDCHANGING,
        );
    }
}

pub fn hide_one(window: &Window) {
    // SAFETY: live window owned by the caller.
    unsafe {
        let _ = ShowWindow(window.hwnd, SW_HIDE);
    }
}

/// Shows both windows without activating them, proxy above surface.
pub fn show(surface: &Window, proxy: &Window, l: &Layout) {
    for w in [surface, proxy] {
        // SAFETY: live windows owned by the caller.
        unsafe {
            let _ = ShowWindow(w.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                w.hwnd,
                Some(HWND_TOPMOST),
                l.x,
                l.y,
                l.width,
                l.height,
                SWP_NOACTIVATE | SWP_NOSENDCHANGING,
            );
        }
    }
}

/// Hides both windows (Hidden state): nothing drawn, nothing hit.
pub fn hide(surface: &Window, proxy: &Window) {
    for w in [proxy, surface] {
        // SAFETY: live windows owned by the caller.
        unsafe {
            let _ = ShowWindow(w.hwnd, SW_HIDE);
        }
    }
}

/// Moves both windows together in one batch.
pub fn move_both(surface: &Window, proxy: &Window, l: &Layout) -> Result<()> {
    // SAFETY: live windows; the HDWP chain is consumed by EndDeferWindowPos.
    unsafe {
        let mut dwp = BeginDeferWindowPos(2)?;
        for w in [surface, proxy] {
            dwp = DeferWindowPos(
                dwp,
                w.hwnd,
                Some(HWND_TOPMOST),
                l.x,
                l.y,
                l.width,
                l.height,
                SWP_NOACTIVATE,
            )?;
        }
        EndDeferWindowPos(dwp)
    }
}

/// Puts both windows back on top of the topmost band without moving or activating them.
pub fn reassert_topmost(surface: &Window, proxy: &Window) {
    for w in [surface, proxy] {
        // SAFETY: live windows owned by the caller.
        unsafe {
            let _ = SetWindowPos(
                w.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
}
/// Excludes the surface window from screen capture (true) or includes it again (false).
pub fn set_capture_excluded(surface: &Window, excluded: bool) -> Result<()> {
    let affinity = if excluded {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    // SAFETY: live window owned by the caller.
    unsafe { SetWindowDisplayAffinity(surface.hwnd, affinity) }
}

/// Where the window's client area starts on screen (px), and whether it is minimised.
pub fn client_origin(window: &Window) -> ((i32, i32), bool) {
    let mut p = POINT::default();
    // SAFETY: plain queries on a live window owned by the caller; `p` outlives the call.
    unsafe {
        let _ = ClientToScreen(window.hwnd, &mut p);
        ((p.x, p.y), IsIconic(window.hwnd).as_bool())
    }
}

/// Most outline points `set_polygon_region` takes (the outline has `shape::REGION_POINTS`).
const MAX_REGION_POINTS: usize = 124;

/// Twice the signed area of a closed polygon (its orientation). Pure.
fn area2(p: &[POINT]) -> i64 {
    let n = p.len();
    (0..n)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % n]);
            a.x as i64 * b.y as i64 - b.x as i64 * a.y as i64
        })
        .sum()
}

/// The outline followed by the rectangle `[left, top, right, bottom]`, wound the same way, so
/// a WINDING fill is their union. Returns the point count (outline + 4). Pure, no allocation.
fn with_rect(points: &[POINT], r: [i32; 4], out: &mut [POINT; MAX_REGION_POINTS + 4]) -> usize {
    let n = points.len();
    out[..n].copy_from_slice(points);
    let [l, t, rr, b] = r;
    let mut rect = [
        POINT { x: l, y: t },
        POINT { x: rr, y: t },
        POINT { x: rr, y: b },
        POINT { x: l, y: b },
    ];
    if (area2(&rect) > 0) != (area2(points) > 0) {
        rect.reverse();
    }
    out[n..n + 4].copy_from_slice(&rect);
    n + 4
}

/// Replaces the proxy's window region with a polygon, joined with the rectangle `extra`
/// (`[left, top, right, bottom]`) when given (client coordinates, physical pixels). One GDI
/// region either way. Allocation-free; safe to call from the tick.
pub fn set_polygon_region(proxy: &Window, points: &[POINT], extra: Option<[i32; 4]>) -> bool {
    if points.len() < 3 || points.len() > MAX_REGION_POINTS {
        return false;
    }
    let mut all = [POINT::default(); MAX_REGION_POINTS + 4];
    // SAFETY: the point slices are live for the calls and `counts` sums to the points passed.
    // On success SetWindowRgn transfers ownership of the region to the system (it must not be
    // deleted); on failure we still own it.
    unsafe {
        let rgn = match extra {
            None => CreatePolygonRgn(points, WINDING),
            Some(r) => {
                let n = with_rect(points, r, &mut all);
                let counts = [points.len() as i32, (n - points.len()) as i32];
                CreatePolyPolygonRgn(all.as_ptr(), &counts, WINDING)
            }
        };
        if rgn.is_invalid() {
            return false;
        }
        if SetWindowRgn(proxy.hwnd, Some(rgn), false) == 0 {
            let _ = DeleteObject(HGDIOBJ(rgn.0));
            return false;
        }
    }
    true
}

/// Replaces `window`'s region with the union of `rects` (`[left, top, right, bottom]`, client
/// physical pixels; at most `MAX_HIT_RECTS`). One GDI region, owned by the system once set.
/// Returns false (region unchanged) for no rectangle or a refused region.
pub fn set_rects_region(window: &Window, rects: &[[i32; 4]]) -> bool {
    if rects.is_empty() || rects.len() > MAX_HIT_RECTS {
        return false;
    }
    let mut points = [POINT::default(); MAX_HIT_RECTS * 4];
    let counts = [4i32; MAX_HIT_RECTS];
    for (i, &[l, t, r, b]) in rects.iter().enumerate() {
        points[i * 4..i * 4 + 4].copy_from_slice(&[
            POINT { x: l, y: t },
            POINT { x: r, y: t },
            POINT { x: r, y: b },
            POINT { x: l, y: b },
        ]);
    }
    // SAFETY: `points` holds 4 points per entry of `counts[..n]`, both live for the call. On
    // success SetWindowRgn transfers ownership of the region to the system (it must not be
    // deleted); on failure we still own it and delete it.
    unsafe {
        let rgn = CreatePolyPolygonRgn(points.as_ptr(), &counts[..rects.len()], WINDING);
        if rgn.is_invalid() {
            return false;
        }
        if SetWindowRgn(window.hwnd, Some(rgn), false) == 0 {
            let _ = DeleteObject(HGDIOBJ(rgn.0));
            return false;
        }
    }
    true
}

/// Removes `window`'s region: it takes input over its whole rectangle again.
pub fn clear_region(window: &Window) {
    // SAFETY: live window owned by the caller; a null region frees the one the system held.
    unsafe {
        let _ = SetWindowRgn(window.hwnd, None, false);
    }
}

/// True while Esc is held (asked once per pointer message during a widget drag, which takes no
/// keyboard focus; not polled).
pub fn escape_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
    // SAFETY: plain query of the asynchronous key state.
    let state = unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) };
    state < 0
}

/// The foreground window as a raw value (the window a paste goes back to).
pub fn foreground() -> isize {
    // SAFETY: plain query.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize
}

/// The class of any window ("" when it is gone).
pub fn class_of(hwnd: isize) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: reads a window's class into a buffer that outlives the call.
    let n = unsafe { GetClassNameW(HWND(hwnd as *mut core::ffi::c_void), &mut buf) }.max(0);
    String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())])
}

/// Requests one WM_MOUSELEAVE for a window.
pub fn track_mouse_leave(hwnd: HWND) {
    let mut t = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: `t` is a correctly sized local for the duration of the call.
    unsafe {
        let _ = TrackMouseEvent(&mut t);
    }
}

/// WM_MOUSEHOVER after the pointer rests `hover_ms` inside `hwnd`, and WM_MOUSELEAVE when it
/// leaves (the auto-hide dwell on the tucked strip). One-shot; the caller arms it once per pass.
pub fn track_mouse_hover(hwnd: HWND, hover_ms: u32) {
    let mut t = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_HOVER | TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: hover_ms,
    };
    // SAFETY: `t` is a correctly sized local for the duration of the call.
    unsafe {
        let _ = TrackMouseEvent(&mut t);
    }
}

/// Routes all pointer input to the proxy until `release_capture` (scrubber drag).
pub fn set_capture(window: &Window) {
    // SAFETY: live window owned by T0; the previous capture window (if any) is not needed.
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(window.hwnd);
    }
}

/// A screen point (physical pixels) in `window`'s client coordinates; None if the call fails.
pub fn screen_to_client(window: &Window, p: (i32, i32)) -> Option<(i32, i32)> {
    let mut pt = POINT { x: p.0, y: p.1 };
    // SAFETY: live window owned by T0; `pt` is a local that outlives the call.
    let ok = unsafe { ScreenToClient(window.hwnd, &mut pt).as_bool() };
    ok.then_some((pt.x, pt.y))
}

pub fn release_capture() {
    // SAFETY: releases a capture this thread may hold; harmless when it holds none.
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
    }
}

/// Arms (or re-arms) window timer `id` to fire once after `ms`. The handler calls
/// `kill_timer` first, which is what makes it one-shot.
pub fn set_timer(window: &Window, id: usize, ms: u32) -> bool {
    // SAFETY: live window owned by T0; no callback, so WM_TIMER is delivered to the window.
    unsafe { SetTimer(Some(window.hwnd), id, ms, None) != 0 }
}

/// `set_timer` for a hook's callback, which knows its window by the raw handle only. T0.
pub fn set_timer_raw(hwnd: isize, id: usize, ms: u32) {
    if hwnd != 0 {
        // SAFETY: a window of this thread (a stale handle fails); no callback.
        unsafe {
            SetTimer(Some(HWND(hwnd as *mut core::ffi::c_void)), id, ms, None);
        }
    }
}

pub fn kill_timer(window: &Window, id: usize) {
    // SAFETY: live window owned by T0; killing a timer that is not armed just fails.
    unsafe {
        let _ = KillTimer(Some(window.hwnd), id);
    }
}

/// Posts a message to a window by raw handle value. Callable from any thread.
pub fn post_message(hwnd_raw: isize, msg: u32, wparam: usize, lparam: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    // SAFETY: PostMessageW validates the handle; a stale handle just fails.
    unsafe {
        PostMessageW(
            Some(HWND(hwnd_raw as *mut _)),
            msg,
            WPARAM(wparam),
            LPARAM(lparam),
        )
        .is_ok()
    }
}

pub fn post_quit(code: i32) {
    // SAFETY: posts WM_QUIT to the calling thread's queue.
    unsafe { PostQuitMessage(code) };
}

/// Attaches sink to its windows, runs the message loop until WM_QUIT, detaches, and hands the
/// sink back with the exit code. The sink lives behind a raw pointer for the duration of the
/// loop because the window procedure re-enters it for every message.
pub fn run_attached<S: Sink>(sink: Box<S>, windows: fn(&S) -> [&Window; 3]) -> (i32, Box<S>) {
    let ptr = Box::into_raw(sink);
    // SAFETY: ptr comes from Box::into_raw and stays valid until Box::from_raw below; the
    // shared borrow used to reach the windows ends before any message is dispatched.
    unsafe {
        for w in windows(&*ptr) {
            w.attach(ptr);
        }
    }
    let code = run_message_loop();
    // SAFETY: the loop has ended, so no window procedure holds the pointer; detach both
    // windows before reclaiming ownership.
    unsafe {
        for w in windows(&*ptr) {
            w.attach::<S>(std::ptr::null_mut());
        }
        (code, Box::from_raw(ptr))
    }
}

/// Blocks in GetMessageW until WM_QUIT; returns its exit code.
fn run_message_loop() -> i32 {
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a valid out-pointer for every iteration.
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
        if r == 0 {
            return msg.wParam.0 as i32;
        }
        if r == -1 {
            return 1;
        }
        // SAFETY: dispatching the message just retrieved.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Removes every queued message in `[first, last]` for this thread, handing their parameters to
/// the caller so it can release whatever they carry.
pub fn drain_messages(first: u32, last: u32, mut f: impl FnMut(u32, usize, isize)) {
    let mut msg = MSG::default();
    // SAFETY: `msg` is a valid out-pointer; only removes, never dispatches.
    while unsafe { PeekMessageW(&mut msg, None, first, last, PM_REMOVE) }.as_bool() {
        f(msg.message, msg.wParam.0, msg.lParam.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: Above = Above {
        ours: true,
        hit: false,
        topmost: false,
    };
    const HIT: Above = Above {
        ours: true,
        hit: true,
        topmost: false,
    };
    const APP: Above = Above {
        ours: false,
        hit: false,
        topmost: false,
    };
    const PINNED: Above = Above {
        ours: false,
        hit: false,
        topmost: true,
    };

    #[test]
    fn slot_is_directly_above_the_desktop_host() {
        // z-order above the host, nearest first.
        assert_eq!(
            pick_slot([("editor", APP), ("browser", APP)], false),
            Slot::After("editor")
        );
        // Our own layer and hit window already sit there: skip them, never insert after self.
        assert_eq!(
            pick_slot([("layer", OURS), ("hit", HIT), ("editor", APP)], false),
            Slot::After("editor")
        );
        // The layer alone goes directly below its hit window.
        assert_eq!(
            pick_slot([("layer", OURS), ("hit", HIT), ("editor", APP)], true),
            Slot::After("hit")
        );
        assert_eq!(
            pick_slot([("editor", APP), ("hit", HIT)], true),
            Slot::After("editor")
        );
        // Only topmost windows (island, taskbar) above the host: top of the normal band.
        assert_eq!(
            pick_slot([("hit", HIT), ("taskbar", PINNED)], false),
            Slot::Top
        );
        assert_eq!(
            pick_slot(std::iter::empty::<(&str, Above)>(), true),
            Slot::Top
        );
        assert_eq!(pick_slot([("layer", OURS)], false), Slot::Top);
    }

    #[test]
    fn rect_joins_the_outline_wound_the_same_way() {
        let p = |x, y| POINT { x, y };
        let cw = [p(0, 0), p(100, 0), p(100, 40), p(0, 40)];
        let ccw = [p(0, 0), p(0, 40), p(100, 40), p(100, 0)];
        for outline in [cw, ccw] {
            let mut out = [POINT::default(); MAX_REGION_POINTS + 4];
            let n = with_rect(&outline, [10, 0, 50, 60], &mut out);
            assert_eq!(n, 8);
            assert_eq!(&out[..4], &outline);
            assert_eq!(area2(&out[4..8]) > 0, area2(&outline) > 0);
            assert_eq!(area2(&out[4..8]).abs(), 2 * 40 * 60);
        }
        const { assert!(crate::render::shape::REGION_POINTS <= MAX_REGION_POINTS) };
    }

    #[test]
    fn unwanted_messages_go_to_the_default_procedure() {
        assert_eq!(route(false, false), Route::Default);
        assert_eq!(route(false, true), Route::Default);
    }

    #[test]
    fn wanted_message_dispatches_only_when_no_handler_runs() {
        assert_eq!(route(true, false), Route::Dispatch);
        assert_eq!(route(true, true), Route::Defer);
    }

    #[test]
    fn handler_scope_sets_and_clears_the_flag() {
        assert!(!IN_HANDLER.load(Ordering::Relaxed));
        {
            let _s = HandlerScope::enter(0);
            assert_eq!(
                route(true, IN_HANDLER.load(Ordering::Relaxed)),
                Route::Defer
            );
        }
        assert!(!IN_HANDLER.load(Ordering::Relaxed));
    }
}
