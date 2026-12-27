//! WebView2 host (ARCHITECTURE §9.13), Cold tier: the loader DLL is loaded with LoadLibrary on
//! T2 when a drawer opens and freed again after the last one closed, so the idle process never
//! maps it (the import table has no WebView2 entry; `webview2-com`'s link to the loader is never
//! used). The environment, controllers and drawer windows live on T0. WebView2 callbacks only
//! post an event and return (docs/RULES.md §3); the drawer windows' procedure does the same.

use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2Controller, ICoreWebView2Controller2, ICoreWebView2Environment,
    ICoreWebView2Environment5, ICoreWebView2EnvironmentOptions, COREWEBVIEW2_COLOR,
    COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
};
use webview2_com::{
    BrowserProcessExitedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    NewWindowRequestedEventHandler,
};
use windows::core::{s, w, Interface, Result, HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    FreeLibrary, E_POINTER, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW, DWMWA_CLOAK,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    GetWindowRect, LoadCursorW, RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND, WM_NCACTIVATE, WM_SIZE,
    WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

/// Next to pilox.exe (copied there by build.rs from the `webview2-com-sys` crate).
pub const LOADER_DLL: &str = "WebView2Loader.dll";
/// Browser switches: no background traffic of the runtime's own (component updates, field
/// trials) while a drawer is open; pages the user opens still load normally.
const BROWSER_ARGS: &str = "--disable-background-networking --disable-component-update";

type CreateEnvFn = unsafe extern "system" fn(PCWSTR, PCWSTR, *mut c_void, *mut c_void) -> HRESULT;
type VersionFn = unsafe extern "system" fn(PCWSTR, *mut PWSTR) -> HRESULT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// WebView2Loader.dll is not next to pilox.exe.
    NoLoader,
    /// No WebView2 runtime is installed (nothing is downloaded).
    NoRuntime,
}

impl LoadError {
    /// What the Web view says.
    pub fn text(self) -> &'static str {
        match self {
            LoadError::NoLoader => "A file of Pilox is missing. Install Pilox again",
            LoadError::NoRuntime => "Needs Microsoft\u{2019}s WebView2 Runtime",
        }
    }
}

/// The loaded WebView2Loader.dll; freed on drop (T2).
pub struct Loader {
    module: HMODULE,
    create: CreateEnvFn,
}

// SAFETY: a module handle and a function pointer into it are process-wide values; the loader
// is loaded and freed on T2 and only its function is called on T0 in between.
unsafe impl Send for Loader {}

impl std::fmt::Debug for Loader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Loader")
    }
}

impl Loader {
    /// T2: loads the DLL by full path (no search order) and checks for an installed runtime.
    pub fn load() -> std::result::Result<Self, LoadError> {
        let path = std::env::current_exe()
            .map_err(|_| LoadError::NoLoader)?
            .with_file_name(LOADER_DLL);
        // SAFETY: a full path; its dependencies resolve from its own folder and System32 only.
        let module = unsafe {
            LoadLibraryExW(
                &HSTRING::from(path.as_os_str()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        }
        .map_err(|_| LoadError::NoLoader)?;
        // SAFETY: looking up exports of the module just loaded and calling the version query
        // with its documented signature; the returned string is freed with CoTaskMemFree.
        let found = unsafe {
            let create = GetProcAddress(module, s!("CreateCoreWebView2EnvironmentWithOptions"));
            let version =
                GetProcAddress(module, s!("GetAvailableCoreWebView2BrowserVersionString"));
            match (create, version) {
                (Some(create), Some(version)) => {
                    let version: VersionFn = std::mem::transmute(version);
                    let mut v = PWSTR::null();
                    let ok = version(PCWSTR::null(), &mut v).is_ok() && !v.is_null();
                    if !v.is_null() {
                        CoTaskMemFree(Some(v.0 as *const c_void));
                    }
                    if ok {
                        Ok(std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            CreateEnvFn,
                        >(create))
                    } else {
                        Err(LoadError::NoRuntime)
                    }
                }
                _ => Err(LoadError::NoLoader),
            }
        };
        match found {
            Ok(create) => Ok(Self { module, create }),
            Err(e) => {
                // SAFETY: balances the LoadLibraryExW above; nothing from it is in use.
                unsafe {
                    let _ = FreeLibrary(module);
                }
                Err(e)
            }
        }
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // SAFETY: balances the LoadLibraryExW above; T0 has released every object first.
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Whether a module of this name is mapped in the process (log line for the Cold-tier check).
pub fn loader_mapped() -> bool {
    // SAFETY: a lookup by name; no reference is taken.
    unsafe { GetModuleHandleW(&HSTRING::from(LOADER_DLL)) }.is_ok()
}

/// T0: starts creating the environment (user data in `user_data`); `sink` gets the result on
/// T0 from WebView2's own message.
pub fn create_environment(
    loader: &Loader,
    user_data: &Path,
    sink: fn(Result<ICoreWebView2Environment>),
) -> Result<()> {
    let opts = CoreWebView2EnvironmentOptions::default();
    // SAFETY: plain setter on a local options object before it is handed out.
    unsafe { opts.set_additional_browser_arguments(BROWSER_ARGS.to_owned()) };
    let options: ICoreWebView2EnvironmentOptions = opts.into();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |hr: Result<()>, env: Option<ICoreWebView2Environment>| {
            sink(hr.and_then(|()| env.ok_or_else(|| E_POINTER.into())));
            Ok(())
        },
    ));
    let folder = HSTRING::from(user_data.as_os_str());
    // SAFETY: the loader's documented export; the strings and interfaces live for the call and
    // the loader takes its own references to the options and the handler.
    unsafe {
        (loader.create)(
            PCWSTR::null(),
            PCWSTR(folder.as_ptr()),
            options.as_raw(),
            handler.as_raw(),
        )
        .ok()
    }
}

/// The environment with its BrowserProcessExited registration (removed on drop).
pub struct Env {
    env: ICoreWebView2Environment,
    exit_token: Option<i64>,
}

impl Env {
    /// Takes the created environment and listens for its browser process to exit.
    pub fn adopt(env: ICoreWebView2Environment, exited: fn()) -> Self {
        let token = env.cast::<ICoreWebView2Environment5>().ok().and_then(|e5| {
            let handler = BrowserProcessExitedEventHandler::create(Box::new(move |_, _| {
                exited();
                Ok(())
            }));
            let mut token = 0i64;
            // SAFETY: registering a handler on a live environment; the token is removed in Drop.
            unsafe { e5.add_BrowserProcessExited(&handler, &mut token) }
                .ok()
                .map(|()| token)
        });
        Self {
            env,
            exit_token: token,
        }
    }

    /// Starts creating a controller in `parent`; `sink(tag, result)` runs on T0.
    pub fn create_controller(
        &self,
        parent: HWND,
        tag: usize,
        sink: fn(usize, Result<ICoreWebView2Controller>),
    ) -> Result<()> {
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |hr: Result<()>, c: Option<ICoreWebView2Controller>| {
                sink(tag, hr.and_then(|()| c.ok_or_else(|| E_POINTER.into())));
                Ok(())
            },
        ));
        // SAFETY: a live environment and a live window owned by T0.
        unsafe { self.env.CreateCoreWebView2Controller(parent, &handler) }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        if let (Some(t), Ok(e5)) = (
            self.exit_token,
            self.env.cast::<ICoreWebView2Environment5>(),
        ) {
            // SAFETY: removes the registration made in `adopt`.
            unsafe {
                let _ = e5.remove_BrowserProcessExited(t);
            }
        }
    }
}

/// Drawer window style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    /// No caption: the rounded drop-down under the island.
    Drop,
    /// A tool-window caption: moved and resized by the user (the chat drawer).
    Movable,
}

/// What a drawer window tells the app (posted by its window procedure).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowNote {
    Close,
    Resized,
}

static WINDOW_SINK: OnceLock<fn(usize, WindowNote)> = OnceLock::new();
static CLASS: OnceLock<bool> = OnceLock::new();
const CLASS_NAME: PCWSTR = w!("PiloxDrawer");

/// The drawer windows' procedure: never touches app state, only posts.
unsafe extern "system" fn drawer_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: USERDATA holds tag + 1, set right after creation (0 before that).
    let tag = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as usize;
    let note = |n: WindowNote| {
        if let (Some(f), true) = (WINDOW_SINK.get(), tag > 0) {
            f(tag - 1, n);
        }
    };
    match msg {
        WM_CLOSE => {
            note(WindowNote::Close);
            return LRESULT(0);
        }
        WM_SIZE => note(WindowNote::Resized),
        WM_ERASEBKGND => return LRESULT(1),
        // The drop-down drawer (tag 1) keeps its active look when another window takes the
        // focus: an inactive transient-window backdrop falls back to a flat light grey that
        // does not belong under the island.
        WM_NCACTIVATE if tag == 1 => {
            // SAFETY: the default procedure with "active" for our own window.
            return unsafe { DefWindowProcW(hwnd, msg, WPARAM(1), lp) };
        }
        WM_DPICHANGED => {
            // SAFETY: lParam is the suggested RECT, valid for this message.
            let r = unsafe { *(lp.0 as *const RECT) };
            // SAFETY: our own live window.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: forwarding the unmodified message.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn register_class() -> Result<()> {
    if CLASS.get().is_some() {
        return Ok(());
    }
    // SAFETY: the exe's own module handle and a stock cursor.
    let (inst, cursor) = unsafe {
        (
            GetModuleHandleW(PCWSTR::null())?,
            LoadCursorW(None, IDC_ARROW)?,
        )
    };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(drawer_proc),
        hInstance: inst.into(),
        hCursor: cursor,
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    // SAFETY: a fully initialised class description with a static name.
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    let _ = CLASS.set(true);
    Ok(())
}

fn dwm_u32(hwnd: HWND, attr: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE, v: u32) {
    // SAFETY: a live window and a 4-byte value for a documented 4-byte attribute.
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, attr, (&v as *const u32).cast(), 4);
    }
}

/// A drawer's top-level window (ARCHITECTURE §6.4: rounded corners and the transient-window
/// backdrop from DWM). Created hidden at its final size; destroyed on drop.
pub struct DrawerWindow {
    hwnd: HWND,
}

impl DrawerWindow {
    /// `rect` is (x, y, width, height) in physical pixels.
    pub fn create(
        frame: Frame,
        tag: usize,
        title: &str,
        rect: (i32, i32, i32, i32),
        sink: fn(usize, WindowNote),
    ) -> Result<Self> {
        let _ = WINDOW_SINK.set(sink);
        register_class()?;
        let style = match frame {
            Frame::Drop => WS_POPUP | WS_CLIPCHILDREN,
            Frame::Movable => WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_CLIPCHILDREN,
        };
        let ex =
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0 | WS_EX_NOREDIRECTIONBITMAP.0);
        // SAFETY: registered class, a title string for the call, no parent; wrapped at once.
        let hwnd = unsafe {
            CreateWindowExW(
                ex,
                CLASS_NAME,
                &HSTRING::from(title),
                WINDOW_STYLE(style.0),
                rect.0,
                rect.1,
                rect.2,
                rect.3,
                None,
                None,
                Some(GetModuleHandleW(PCWSTR::null())?.into()),
                None,
            )?
        };
        let w = Self { hwnd };
        // SAFETY: our live window; the tag is a plain integer.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, (tag + 1) as isize) };
        dwm_u32(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
        dwm_u32(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            DWM_WINDOW_CORNER_PREFERENCE(DWMWCP_ROUND.0).0 as u32,
        );
        dwm_u32(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            DWM_SYSTEMBACKDROP_TYPE(DWMSBT_TRANSIENTWINDOW.0).0 as u32,
        );
        // The backdrop shows through the whole client area until the page paints.
        let m = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        // SAFETY: our live window and a local MARGINS.
        unsafe {
            let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
        }
        Ok(w)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Client rectangle (physical pixels).
    pub fn client(&self) -> RECT {
        let mut r = RECT::default();
        // SAFETY: our live window and a local RECT.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        r
    }

    /// Window rectangle on screen (x, y, w, h), physical pixels.
    pub fn placement(&self) -> (i32, i32, i32, i32) {
        let mut r = RECT::default();
        // SAFETY: our live window and a local RECT.
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    fn show(&self) {
        // SAFETY: our live window; shown once at its final size, activated for typing.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
            );
        }
    }

    fn hide(&self) {
        // SAFETY: our live window.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for DrawerWindow {
    fn drop(&mut self) {
        // SAFETY: created by this thread, destroyed exactly once; the tag is cleared first so
        // no note is posted while it goes.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Closes a controller that never got its pane (its window went first).
pub fn close_controller(c: &ICoreWebView2Controller) {
    // SAFETY: a live controller on its own thread.
    unsafe {
        let _ = c.Close();
    }
}

/// One open drawer: its window, controller and web view. Field order is drop order.
pub struct Pane {
    webview: ICoreWebView2,
    controller: ICoreWebView2Controller,
    window: DrawerWindow,
    new_window_token: Option<i64>,
}

impl Pane {
    /// Fits the controller into the window and sets the page defaults (transparent default
    /// background so the backdrop shows while loading, no dev tools or status bar, links that
    /// open a new window load in the drawer itself).
    pub fn new(window: DrawerWindow, controller: ICoreWebView2Controller) -> Result<Self> {
        // SAFETY: calls on a live controller and its web view, on T0 (their thread).
        unsafe {
            let webview = controller.CoreWebView2()?;
            if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                    A: 0,
                    R: 0,
                    G: 0,
                    B: 0,
                });
            }
            if let Ok(s) = webview.Settings() {
                let _ = s.SetAreDevToolsEnabled(false);
                let _ = s.SetIsStatusBarEnabled(false);
            }
            let handler = NewWindowRequestedEventHandler::create(Box::new(
                |sender: Option<ICoreWebView2>, args| {
                    if let (Some(wv), Some(a)) = (sender, args) {
                        let a: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2NewWindowRequestedEventArgs = a;
                        let mut uri = PWSTR::null();
                        a.Uri(&mut uri)?;
                        a.SetHandled(true)?;
                        if !uri.is_null() {
                            let r = wv.Navigate(PCWSTR(uri.0));
                            CoTaskMemFree(Some(uri.0 as *const c_void));
                            r?;
                        }
                    }
                    Ok(())
                },
            ));
            let mut token = 0i64;
            let new_window_token = webview
                .add_NewWindowRequested(&handler, &mut token)
                .ok()
                .map(|()| token);
            let p = Self {
                webview,
                controller,
                window,
                new_window_token,
            };
            p.fit();
            Ok(p)
        }
    }

    /// Controller bounds = the window's client area (after creation and WM_SIZE).
    pub fn fit(&self) {
        // SAFETY: a live controller on its thread.
        unsafe {
            let _ = self.controller.SetBounds(self.window.client());
        }
    }

    pub fn navigate(&self, url: &str) -> Result<()> {
        // SAFETY: a live web view; the string lives for the call.
        unsafe { self.webview.Navigate(&HSTRING::from(url)) }
    }

    pub fn navigate_string(&self, html: &str) -> Result<()> {
        // SAFETY: as above.
        unsafe { self.webview.NavigateToString(&HSTRING::from(html)) }
    }

    /// The browser process id (logged as a number only).
    pub fn browser_pid(&self) -> u32 {
        let mut pid = 0u32;
        // SAFETY: a live web view and a local out-parameter.
        unsafe {
            let _ = self.webview.BrowserProcessId(&mut pid);
        }
        pid
    }

    pub fn window(&self) -> &DrawerWindow {
        &self.window
    }

    /// Shows the window once, at its final size, and gives the page the keyboard.
    pub fn show(&self) {
        self.window.show();
        // SAFETY: a live controller on its thread.
        unsafe {
            let _ = self.controller.SetIsVisible(true);
            let _ = self
                .controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    /// Takes the window off the screen through DWM only: no visibility change reaches the web
    /// view, so nothing runs on T0 for it while the island's spring animates (measured: hiding
    /// and closing during the collapse kept T0 from a tick for up to 148 ms).
    pub fn cloak(&self) {
        dwm_u32(self.window.hwnd, DWMWA_CLOAK, 1);
    }

    /// Hides the window and closes the controller (ARCHITECTURE §9.13); the window is
    /// destroyed when `self` drops.
    pub fn close(self) {
        self.window.hide();
        // SAFETY: a live controller and web view; Close() ends this web view's processes'
        // use of it.
        unsafe {
            if let Some(t) = self.new_window_token {
                let _ = self.webview.remove_NewWindowRequested(t);
            }
            let _ = self.controller.SetIsVisible(false);
            let _ = self.controller.Close();
        }
    }
}
