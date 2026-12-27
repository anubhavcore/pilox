//! A video as the desktop's wallpaper (ARCHITECTURE §9.17): one child window per monitor inside
//! the shell's desktop window, under the icons and over the picture, and a Media Foundation
//! engine that plays into each, decoded by the GPU, without sound, in a loop.
//!
//! It runs in a child process (`pilox.exe --video <hold> <file>`), alive only while a video is
//! the wallpaper: the decoder and the GPU driver kept 60 MB in Pilox after the first video
//! (measured), and a window inside explorer's shares its input queue, so a hung explorer would
//! hang whoever owns it. Pilox talks to it through its pipes: `hold` and `go` lines in, `log`
//! and `failed` lines out; when its input closes (Pilox stops it, or is gone) it ends.
//!
//! It pauses by itself while a window covers the monitor and while Pilox says so (battery,
//! lock, display off). Looking for a covering window takes one timer a second while the video
//! plays; while it is paused it only waits for window events.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use windows::core::{implement, w, Interface, Result, BOOL, BSTR, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, E_POINTER, HANDLE, HWND, LPARAM, LRESULT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Multithread, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineEx, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
    MFVideoNormalizedRect, MFSTARTUP_LITE, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER,
    MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY, MF_MEDIA_ENGINE_FORCEMUTE,
    MF_MEDIA_ENGINE_PLAYBACK_HWND, MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    FindWindowW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, MsgWaitForMultipleObjectsEx, PeekMessageW, RegisterClassExW, SendMessageTimeoutW,
    SetLayeredWindowAttributes, SetWindowPos, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, HWND_BOTTOM, LWA_ALPHA, MSG,
    MSG_WAIT_FOR_MULTIPLE_OBJECTS_EX_FLAGS, OBJID_WINDOW, PM_REMOVE, QS_ALLINPUT, SMTO_ABORTIFHUNG,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, WINEVENT_OUTOFCONTEXT, WNDCLASSEXW, WS_CHILD, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
};

use super::mf::{MFCreateAttributes, MFCreateDXGIDeviceManager, MFShutdown, MFStartup};
use super::{ComMta, Event};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::modules::wallpaper::{covers, crop, WallpaperEvent};

/// Monitors a video plays on.
const MAX_SCREENS: usize = 4;
/// A covering window is looked for this often while the video plays.
const LOOK_MS: u32 = 1000;
/// After a window event it looks again this often, this many times: explorer lifts its desktop
/// over the windows a moment after "show desktop" says so, without an event of its own.
const AFTER_MS: u32 = 300;
const AFTER_LOOKS: u8 = 3;
/// Explorer restarted: how often and how many times its desktop is looked for again.
const AGAIN_MS: u32 = 2000;
const AGAIN_TRIES: u32 = 20;
/// The child gets this long to end by itself.
const END_MS: u32 = 3000;
const CLASS: PCWSTR = w!("PiloxWallpaper");
static REGISTERED: AtomicBool = AtomicBool::new(false);

/// The child's state.
struct Shared {
    /// Pilox wants it paused (battery, lock, display off).
    hold: AtomicBool,
    /// Something to look at: `hold` changed, or an engine reported.
    wake: Event,
    stop: Event,
    /// First frames shown, and engine errors.
    ready: AtomicU32,
    failed: AtomicBool,
}

/// What Pilox's own thread waits for.
struct Control {
    hold: AtomicBool,
    wake: Event,
    stop: Event,
}

/// A playing wallpaper: the child process and the thread that talks to it.
pub struct VideoWall {
    pub id: u32,
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
}

impl VideoWall {
    /// Plays the file on every monitor.
    pub fn start(id: u32, path: String, hold: bool) -> Result<Self> {
        let control = Arc::new(Control {
            hold: AtomicBool::new(hold),
            wake: Event::new(false)?,
            stop: Event::new(true)?,
        });
        let c = Arc::clone(&control);
        let thread = std::thread::Builder::new()
            .name("wallpaper".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                if let Err(why) = talk(&path, &c) {
                    post_event(AppEvent::Wallpaper(WallpaperEvent::Failed(id, why)));
                }
            })
            .map_err(|_| windows::core::Error::from(E_POINTER))?;
        Ok(Self {
            id,
            control,
            thread: Some(thread),
        })
    }

    pub fn hold(&self, on: bool) {
        if self.control.hold.swap(on, Ordering::AcqRel) != on {
            self.control.wake.set();
        }
    }

    /// Tells the thread to end the child and hands it over (T2 waits for it).
    pub fn stop(mut self) -> Option<JoinHandle<()>> {
        self.control.stop.set();
        self.thread.take()
    }
}

impl Drop for VideoWall {
    fn drop(&mut self) {
        self.control.stop.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The child's exit code on a PC without Media Foundation.
const EXIT_NO_MEDIA: i32 = 2;
/// What Settings says about a file that does not play.
pub const NOT_SHOWN: &str = "This file cannot be shown here.";

/// Runs the child until Pilox stops it, or it gives up (an error: why, for Settings).
fn talk(path: &str, c: &Control) -> std::result::Result<(), &'static str> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::io::AsRawHandle;
    use std::process::{Command, Stdio};
    let hold = |on: bool| if on { "hold" } else { "go" };
    let spawned = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args(["--video", hold(c.hold.load(Ordering::Acquire)), path])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    });
    let mut child = match spawned {
        Ok(p) => p,
        Err(e) => {
            log!("wallpaper: video not started: {}", e.kind());
            return Err(NOT_SHOWN);
        }
    };
    let mut input = child.stdin.take();
    let lines = child.stdout.take().and_then(|out| {
        std::thread::Builder::new()
            .name("wallpaper-log".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                for line in BufReader::new(out)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    log!("wallpaper: {line}");
                }
            })
            .ok()
    });
    let waits = [c.stop.raw(), c.wake.raw(), HANDLE(child.as_raw_handle())];
    let ours = loop {
        match super::wait_any(&waits, None) {
            super::WaitAny::Signaled(1) => {
                let line = hold(c.hold.load(Ordering::Acquire));
                if let Some(i) = input.as_mut() {
                    let _ = writeln!(i, "{line}").and_then(|()| i.flush());
                }
            }
            super::WaitAny::Signaled(2) => break false,
            _ => break true,
        }
    };
    // Its input closes: it ends by itself, or is ended.
    drop(input);
    if let super::WaitAny::Timeout = super::wait_any(&waits[2..], Some(END_MS)) {
        let _ = child.kill();
        log!("wallpaper: video ended by force");
    }
    let code = child.wait().ok().and_then(|s| s.code());
    if let Some(t) = lines {
        let _ = t.join();
    }
    log!("wallpaper: video process gone");
    match (ours, code) {
        (true, _) => Ok(()),
        (false, Some(EXIT_NO_MEDIA)) => Err(super::mf::MISSING_TEXT),
        (false, _) => Err(NOT_SHOWN),
    }
}

/// The child's words go to Pilox's log.
fn say(what: std::fmt::Arguments<'_>) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{what}").and_then(|()| out.flush());
}

/// `pilox.exe --video <hold|go> <file>`: the child half. Returns the exit code.
pub fn child_main(hold: &str, path: &str) -> i32 {
    let (Ok(wake), Ok(stop)) = (Event::new(false), Event::new(true)) else {
        return 1;
    };
    let shared = Arc::new(Shared {
        hold: AtomicBool::new(hold == "hold"),
        wake,
        stop,
        ready: AtomicU32::new(0),
        failed: AtomicBool::new(false),
    });
    let s = Arc::clone(&shared);
    // Reads until the pipe closes: Pilox stopped it, or is gone.
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(std::result::Result::ok) {
            s.hold.store(line.trim() == "hold", Ordering::Release);
            s.wake.set();
        }
        s.stop.set();
    });
    let _com = ComMta::init();
    let mut screens = super::monitor::all();
    screens.truncate(MAX_SCREENS);
    match run(path, &screens, &shared) {
        Ok(()) => 0,
        Err(e) => {
            say(format_args!("video stopped {:?}", e.code()));
            if e.code() == super::mf::MISSING {
                EXIT_NO_MEDIA
            } else {
                1
            }
        }
    }
}

/// `MFStartup` for this thread; `MFShutdown` on drop, after every engine is gone.
struct MfLib(());

impl MfLib {
    fn start() -> Result<Self> {
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        Ok(Self(()))
    }
}

impl Drop for MfLib {
    fn drop(&mut self) {
        // Balances the successful MFStartup.
        if let Err(e) = MFShutdown() {
            say(format_args!("MFShutdown {:?}", e.code()));
        }
    }
}

/// The engine's callback, on Media Foundation's threads: it only sets flags (docs/RULES.md §3).
#[implement(IMFMediaEngineNotify)]
struct Notify(Arc<Shared>);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _p1: usize, _p2: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY.0 as u32 {
            self.0.ready.fetch_add(1, Ordering::AcqRel);
            self.0.wake.set();
        } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.0.failed.store(true, Ordering::Release);
            self.0.wake.set();
        }
        Ok(())
    }
}

/// Owned window inside the shell's desktop.
struct Pane(HWND);

impl Drop for Pane {
    fn drop(&mut self) {
        // SAFETY: created by this thread and destroyed once; gone already when explorer went.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// One monitor's video. The engine goes before its window (field order).
struct Screen {
    engine: Engine,
    pane: Pane,
    rect: [i32; 4],
    playing: bool,
}

struct Engine(IMFMediaEngine);

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: a live engine of ours; Shutdown ends its threads and releases the callback.
        unsafe {
            let _ = self.0.Shutdown();
        }
    }
}

unsafe extern "system" fn pane_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: default processing of an unmodified message.
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

/// The window the panes go into and the one they go right under (None: at the bottom).
fn host() -> Option<(HWND, Option<HWND>)> {
    const SPAWN_WORKER: u32 = 0x052C;
    // SAFETY: lookups with static class names and one message to the shell's desktop window,
    // which gives up when explorer hangs.
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null()).ok()?;
        // The shell then keeps the picture in a window of its own, under the icons.
        SendMessageTimeoutW(
            progman,
            SPAWN_WORKER,
            WPARAM(0xD),
            LPARAM(1),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
        // 24H2 and later: the icons and the picture are both children of Progman.
        if let Ok(icons) =
            FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null())
        {
            return Some((progman, Some(icons)));
        }
        // Older: the icons sit in one top-level WorkerW, the picture in the next.
        let mut worker = None;
        while let Ok(h) = FindWindowExW(None, worker, w!("WorkerW"), PCWSTR::null()) {
            worker = Some(h);
            if FindWindowExW(Some(h), None, w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok() {
                return FindWindowExW(None, Some(h), w!("WorkerW"), PCWSTR::null())
                    .ok()
                    .map(|p| (p, None));
            }
        }
        None
    }
}

fn pane(parent: HWND, under: Option<HWND>, r: [i32; 4]) -> Result<Pane> {
    // SAFETY: a registered class with a static name and our own procedure; the parent is the
    // shell's live window; the new window is owned by the returned value at once.
    unsafe {
        let inst = GetModuleHandleW(PCWSTR::null())?.into();
        if !REGISTERED.swap(true, Ordering::Relaxed) {
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(pane_proc),
                hInstance: inst,
                lpszClassName: CLASS,
                ..Default::default()
            });
        }
        let mut origin = RECT::default();
        GetWindowRect(parent, &mut origin)?;
        // Layered: the desktop window has no surface of its own to draw a plain child into.
        let h = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            CLASS,
            w!("Pilox"),
            WS_CHILD,
            r[0] - origin.left,
            r[1] - origin.top,
            r[2] - r[0],
            r[3] - r[1],
            Some(parent),
            None,
            Some(inst),
            None,
        )?;
        let pane = Pane(h);
        // Hidden until the first frame: the picture stays instead of a black desktop.
        SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA)?;
        SetWindowPos(
            h,
            Some(under.unwrap_or(HWND_BOTTOM)),
            r[0] - origin.left,
            r[1] - origin.top,
            r[2] - r[0],
            r[3] - r[1],
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )?;
        Ok(pane)
    }
}

fn device_manager() -> Result<(ID3D11Device, IMFDXGIDeviceManager)> {
    let (device, _) = super::wgc::create_device(
        D3D_DRIVER_TYPE_HARDWARE,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    )?;
    let mt: ID3D11Multithread = device.cast()?;
    let (manager, token) = MFCreateDXGIDeviceManager()?;
    // SAFETY: the device is live and protected before the decoder's threads get it.
    unsafe {
        let _ = mt.SetMultithreadProtected(true);
        manager.ResetDevice(&device, token)?;
    }
    Ok((device, manager))
}

fn engine(
    manager: &IMFDXGIDeviceManager,
    pane: &Pane,
    path: &str,
    shared: &Arc<Shared>,
) -> Result<Engine> {
    let notify: IMFMediaEngineNotify = Notify(Arc::clone(shared)).into();
    // SAFETY: attributes and engine are created here and owned by the returned value; the
    // window outlives the engine (`Screen`'s field order).
    unsafe {
        let factory: IMFMediaEngineClassFactory =
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
        let attrs = MFCreateAttributes(4)?;
        attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
        attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, manager)?;
        attrs.SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, pane.0 .0 as usize as u64)?;
        attrs.SetUINT32(
            &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
            DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
        )?;
        let e = Engine(factory.CreateInstance(MF_MEDIA_ENGINE_FORCEMUTE.0 as u32, &attrs)?);
        e.0.SetLoop(true)?;
        e.0.SetAutoPlay(false)?;
        e.0.SetSource(&BSTR::from(path))?;
        Ok(e)
    }
}

impl Screen {
    /// Fills the monitor: the video keeps its shape and loses what does not fit.
    fn fit(&self) -> Result<()> {
        let (mut w, mut h) = (0u32, 0u32);
        let r = self.rect;
        let size = (r[2] - r[0], r[3] - r[1]);
        // SAFETY: out-pointers to locals; the rectangles live for the call.
        unsafe {
            self.engine
                .0
                .GetNativeVideoSize(Some(&mut w), Some(&mut h))?;
            let c = crop((w, h), (size.0 as u32, size.1 as u32));
            self.engine.0.cast::<IMFMediaEngineEx>()?.UpdateVideoStream(
                Some(&MFVideoNormalizedRect {
                    left: c[0],
                    top: c[1],
                    right: c[2],
                    bottom: c[3],
                }),
                Some(&RECT {
                    left: 0,
                    top: 0,
                    right: size.0,
                    bottom: size.1,
                }),
                None,
            )
        }
    }

    fn show(&self) -> Result<()> {
        // SAFETY: our own live window.
        unsafe { SetLayeredWindowAttributes(self.pane.0, COLORREF(0), 255, LWA_ALPHA) }
    }

    fn play(&mut self, on: bool) {
        if self.playing == on {
            return;
        }
        self.playing = on;
        // SAFETY: a live engine used on this thread.
        let r = unsafe {
            if on {
                self.engine.0.Play()
            } else {
                self.engine.0.Pause()
            }
        };
        if let Err(e) = r {
            say(format_args!("play={on} {:?}", e.code()));
        }
    }
}

thread_local! {
    /// A window event came in: look for covering windows again.
    static LOOK: Cell<bool> = const { Cell::new(false) };
    /// The window whose moves matter: the one that covers the first monitor.
    static COVER: Cell<isize> = const { Cell::new(0) };
}

unsafe extern "system" fn on_window(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if event == EVENT_OBJECT_LOCATIONCHANGE
        && (object != OBJID_WINDOW.0 || hwnd.0 as isize != COVER.get())
    {
        return;
    }
    LOOK.set(true);
}

struct Hook(HWINEVENTHOOK);

impl Hook {
    /// Events of one window's thread (`of`), or of every window.
    fn new(first: u32, last: u32, of: Option<HWND>) -> Option<Self> {
        let (mut pid, mut tid) = (0, 0);
        // SAFETY: an out-of-context hook whose callback is a plain function run by this
        // thread's message loop; unhooked on drop.
        let h = unsafe {
            if let Some(w) = of {
                tid = GetWindowThreadProcessId(w, Some(&mut pid));
            }
            SetWinEventHook(
                first,
                last,
                None,
                Some(on_window),
                pid,
                tid,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        (!h.is_invalid()).then_some(Self(h))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: installed by this thread and removed once.
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
    }
}

struct Look<'a> {
    screens: &'a [[i32; 4]],
    covered: [Option<HWND>; MAX_SCREENS],
}

unsafe extern "system" fn look_at(h: HWND, lp: LPARAM) -> BOOL {
    // SAFETY: lParam is the &mut Look passed to EnumWindows below, live for the call.
    let look = unsafe { &mut *(lp.0 as *mut Look) };
    let mut r = RECT::default();
    let mut cloaked = 0u32;
    // SAFETY: read-only queries on a live top-level window with locals that outlive them.
    let (zoomed, ok) = unsafe {
        if !IsWindowVisible(h).as_bool()
            || IsIconic(h).as_bool()
            || GetWindowRect(h, &mut r).is_err()
        {
            return true.into();
        }
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
        (IsZoomed(h).as_bool(), cloaked == 0)
    };
    if !ok {
        return true.into();
    }
    let rect = [r.left, r.top, r.right, r.bottom];
    // The cheap test first: only a window that could cover a monitor has its class read.
    for (s, c) in look.screens.iter().zip(&mut look.covered) {
        if c.is_none() && covers(rect, zoomed, *s) {
            let class = super::window::class_of(h.0 as isize);
            // "Show desktop" lifts the desktop over the windows: what comes after it is under it.
            if matches!(class.as_str(), "Progman" | "WorkerW") {
                return false.into();
            }
            // Overlays that let the pointer through show what is under them, and so do Pilox's
            // own layers (the widgets' hit window spans the work area).
            if !class.starts_with("Pilox") && !see_through(h) {
                *c = Some(h);
            }
        }
    }
    true.into()
}

/// A click-through overlay (recording and game overlays): what is under it shows.
fn see_through(h: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_EXSTYLE};
    // SAFETY: reads a live window's style.
    let ex = unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32;
    ex & WS_EX_TRANSPARENT.0 != 0
}

fn look(screens: &[[i32; 4]]) -> [Option<HWND>; MAX_SCREENS] {
    let mut l = Look {
        screens,
        covered: [None; MAX_SCREENS],
    };
    // SAFETY: the callback only writes into `l`, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(look_at), LPARAM(&mut l as *mut Look as isize));
    }
    l.covered
}

enum Over {
    Stopped,
    /// Explorer went, and the windows with it.
    Lost,
}

fn run(path: &str, screens: &[[i32; 4]], shared: &Arc<Shared>) -> Result<()> {
    let _mf = MfLib::start()?;
    let mut tries = 0;
    loop {
        match play(path, screens, shared) {
            Ok(Over::Stopped) => return Ok(()),
            Ok(Over::Lost) => tries = 0,
            // The desktop is not there yet after an explorer restart.
            Err(e) if tries == 0 || tries >= AGAIN_TRIES => return Err(e),
            Err(_) => {}
        }
        tries += 1;
        if let super::Wait::Signaled | super::Wait::Failed = shared.stop.wait(Some(AGAIN_MS)) {
            return Ok(());
        }
    }
}

fn play(path: &str, rects: &[[i32; 4]], shared: &Arc<Shared>) -> Result<Over> {
    let t0 = std::time::Instant::now();
    let (parent, under) = host().ok_or(windows::core::Error::from(E_POINTER))?;
    let (_device, manager) = device_manager()?;
    shared.ready.store(0, Ordering::Release);
    let mut screens = Vec::with_capacity(rects.len());
    for &rect in rects {
        let pane = pane(parent, under, rect)?;
        screens.push(Screen {
            engine: engine(&manager, &pane, path, shared)?,
            pane,
            rect,
            playing: false,
        });
    }
    let _front = Hook::new(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None);
    let _small = Hook::new(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND, None);
    let mut moves: Option<Hook> = None;
    let handles: [HANDLE; 2] = [shared.stop.raw(), shared.wake.raw()];
    let (mut shown, mut said) = (false, None);
    let mut after = 0u8;
    LOOK.set(true);
    loop {
        if LOOK.replace(false) {
            // SAFETY: a query on our own windows.
            if screens
                .iter()
                .any(|s| !unsafe { IsWindow(Some(s.pane.0)) }.as_bool())
            {
                return Ok(Over::Lost);
            }
            let covered = look(rects);
            let hold = shared.hold.load(Ordering::Acquire);
            for (s, c) in screens.iter_mut().zip(covered) {
                // The first frame is wanted in any case, or there is nothing to pause on.
                s.play(!shown || (!hold && c.is_none()));
            }
            let cover = covered.iter().flatten().next().copied();
            let raw = cover.map_or(0, |h| h.0 as isize);
            if COVER.replace(raw) != raw {
                moves = cover.and_then(|h| {
                    Hook::new(
                        EVENT_OBJECT_LOCATIONCHANGE,
                        EVENT_OBJECT_LOCATIONCHANGE,
                        Some(h),
                    )
                });
            }
            let playing = screens.iter().any(|s| s.playing);
            if shown && said != Some(playing) && raw != 0 {
                say(format_args!("covered by {}", super::window::class_of(raw)));
            }
            if shown && said != Some(playing) {
                said = Some(playing);
                say(format_args!(
                    "video {}",
                    match (playing, hold) {
                        (true, _) => "plays",
                        (false, true) => "held",
                        (false, false) => "covered",
                    }
                ));
            }
        }
        let wait = if after > 0 {
            AFTER_MS
        } else if screens.iter().any(|s| s.playing) {
            LOOK_MS
        } else {
            u32::MAX
        };
        // SAFETY: live event handles owned by `shared`, which outlives the call.
        let r = unsafe {
            MsgWaitForMultipleObjectsEx(
                Some(&handles),
                wait,
                QS_ALLINPUT,
                MSG_WAIT_FOR_MULTIPLE_OBJECTS_EX_FLAGS(0),
            )
        };
        match r.0.wrapping_sub(WAIT_OBJECT_0.0) {
            0 => break,
            1 => {
                if shared.failed.swap(false, Ordering::AcqRel) {
                    return Err(
                        windows::Win32::Media::MediaFoundation::MF_E_INVALIDMEDIATYPE.into(),
                    );
                }
                if !shown && shared.ready.load(Ordering::Acquire) >= screens.len() as u32 {
                    shown = true;
                    for s in &screens {
                        s.fit()?;
                        s.show()?;
                    }
                    say(format_args!(
                        "video on {} monitor(s) after {} ms",
                        screens.len(),
                        t0.elapsed().as_millis()
                    ));
                }
                LOOK.set(true);
            }
            2 => {
                let mut msg = MSG::default();
                // SAFETY: this thread's own message queue, drained into a local.
                unsafe {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                }
                if LOOK.get() {
                    after = AFTER_LOOKS;
                }
            }
            _ => {
                after = after.saturating_sub(1);
                LOOK.set(true);
            }
        }
    }
    drop(moves);
    COVER.set(0);
    Ok(Over::Stopped)
}
