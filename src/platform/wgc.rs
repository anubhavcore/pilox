//! Windows Graphics Capture (Step 3a): one frame of one monitor, copied to the CPU. Cold tier:
//! the D3D11 device, the capture item, the free-threaded frame pool, the session and the
//! staging texture exist only inside `grab_monitor` (called on T2) and are released before it
//! returns. Nothing here is created at start-up. `RecordCapture` (Step 3b) is the recorder's
//! running session on the recorder's own device, alive only while a recording runs.

use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
use std::sync::Arc;

use windows::core::{Interface, Result, HSTRING};
use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL, E_POINTER, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

use super::{Event, Wait};
use crate::log;

/// How long the first frame may take before the grab gives up.
const FRAME_TIMEOUT_MS: u32 = 2000;
/// Largest monitor accepted, px per side (a 16K panel); beyond this the grab is refused.
const MAX_SIDE: i32 = 16384;

/// `GraphicsCaptureSession::IsSupported`, asked once: 0 unknown, 1 yes, 2 no. Each call
/// leaves a kernel handle behind in the OS capture stack (measured), so it is not repeated.
static SUPPORTED: AtomicU8 = AtomicU8::new(0);

/// Whether `IsBorderRequired` exists, asked once: 0 unknown, 1 yes, 2 no.
static BORDERLESS: AtomicU8 = AtomicU8::new(0);

fn supported() -> Result<bool> {
    match SUPPORTED.load(Ordering::Relaxed) {
        1 => Ok(true),
        2 => Ok(false),
        _ => {
            let yes = GraphicsCaptureSession::IsSupported()?;
            SUPPORTED.store(if yes { 1 } else { 2 }, Ordering::Relaxed);
            Ok(yes)
        }
    }
}

/// One captured frame: top-down BGRA, alpha 255.
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame {}x{}", self.w, self.h)
    }
}

/// The monitor holding a window: (HMONITOR as isize, its rectangle in physical pixels).
pub fn monitor_of(hwnd_raw: isize) -> Option<(isize, RECT)> {
    // SAFETY: plain queries on a window handle owned by the caller; `info` is sized correctly.
    unsafe {
        let mon = MonitorFromWindow(HWND(hwnd_raw as *mut _), MONITOR_DEFAULTTONEAREST);
        if mon.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(mon, &mut info)
            .as_bool()
            .then_some((mon.0 as isize, info.rcMonitor))
    }
}

/// `--film` (a test instance): the full-screen window that the glass looks at instead of the
/// screen. Pilox itself is then not in the picture, so it need not hide from captures, and
/// another program can film the glass while it moves. 0: none.
static FILM: AtomicIsize = AtomicIsize::new(0);

/// Main thread, before the first glass.
pub fn film(hwnd: isize) {
    FILM.store(hwnd, Ordering::Relaxed);
}

pub fn filmed() -> bool {
    FILM.load(Ordering::Relaxed) != 0
}

/// The capture item of `monitor` and its size, after the support check and the size bounds.
pub(super) fn monitor_item(monitor: isize) -> Result<(GraphicsCaptureItem, SizeInt32)> {
    let film = FILM.load(Ordering::Relaxed);
    if film != 0 {
        return window_item(film);
    }
    if !supported()? {
        return Err(E_NOTIMPL.into());
    }
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: the HMONITOR came from MonitorFromWindow; an invalid one makes the call fail.
    let item: GraphicsCaptureItem =
        unsafe { interop.CreateForMonitor(HMONITOR(monitor as *mut _))? };
    let size = item.Size()?;
    if size.Width <= 0 || size.Height <= 0 || size.Width > MAX_SIDE || size.Height > MAX_SIDE {
        return Err(E_INVALIDARG.into());
    }
    Ok((item, size))
}

/// The capture item of one window and its size.
pub(super) fn window_item(hwnd: isize) -> Result<(GraphicsCaptureItem, SizeInt32)> {
    if !supported()? {
        return Err(E_NOTIMPL.into());
    }
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: a window handle just looked up; one that is gone makes the call fail.
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(HWND(hwnd as *mut _))? };
    let size = item.Size()?;
    if size.Width <= 0 || size.Height <= 0 || size.Width > MAX_SIDE || size.Height > MAX_SIDE {
        return Err(E_INVALIDARG.into());
    }
    Ok((item, size))
}

/// The WinRT projection of a D3D11 device, which the frame pool takes.
pub(super) fn rt_device(device: &ID3D11Device) -> Result<IDirect3DDevice> {
    let dxgi: IDXGIDevice = device.cast()?;
    // SAFETY: wraps our live DXGI device in its WinRT projection (adds a reference).
    unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()
}

/// Session options shared by the grab and the recording: the cursor as asked, and no yellow
/// border where Windows lets it go. False when the border stays.
pub(super) fn configure_session(session: &GraphicsCaptureSession, cursor: bool) -> bool {
    if let Err(e) = session.SetIsCursorCaptureEnabled(cursor) {
        log!("capture: cursor setting refused {:?}", e.code());
    }
    // The yellow capture border is optional from Windows 11; older builds lack the property.
    // Asked once: like IsSupported, each query can leave a handle behind, and a phone mirror
    // starts a session on every connect (Step 9c).
    let border = match BORDERLESS.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let yes = ApiInformation::IsPropertyPresent(
                &HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession"),
                &HSTRING::from("IsBorderRequired"),
            )
            .unwrap_or(false);
            BORDERLESS.store(if yes { 1 } else { 2 }, Ordering::Relaxed);
            yes
        }
    };
    if !border {
        return false;
    }
    match session.SetIsBorderRequired(false) {
        Ok(()) => true,
        Err(e) => {
            log!("capture: borderless refused {:?}", e.code());
            false
        }
    }
}

/// Grabs one frame of `monitor` (blocking, at most `FRAME_TIMEOUT_MS`). Call on T2 (MTA).
pub fn grab_monitor(monitor: isize) -> Result<Frame> {
    let (item, size) = monitor_item(monitor)?;
    let (device, context) = create_device(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
    let rt_device = rt_device(&device)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &rt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )?;
    let arrived = Arc::new(Event::new(false)?);
    let signal = Arc::clone(&arrived);
    // The handler runs on a capture thread: it only sets the event (docs/RULES.md §3).
    let token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
        signal.set();
        Ok(())
    }))?;
    let result = pool.CreateCaptureSession(&item).and_then(|session| {
        let r = run_session(&session, &pool, &arrived, &device, &context);
        let _ = session.Close();
        r
    });
    let _ = pool.RemoveFrameArrived(token);
    let _ = pool.Close();
    result
}

fn run_session(
    session: &GraphicsCaptureSession,
    pool: &Direct3D11CaptureFramePool,
    arrived: &Event,
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
) -> Result<Frame> {
    configure_session(session, false);
    session.StartCapture()?;
    match arrived.wait(Some(FRAME_TIMEOUT_MS)) {
        Wait::Signaled => {}
        Wait::Timeout | Wait::Failed => {
            return Err(windows::Win32::Foundation::ERROR_TIMEOUT
                .to_hresult()
                .into())
        }
    }
    let frame = pool.TryGetNextFrame()?;
    let r = read_frame(&frame, device, context);
    let _ = frame.Close();
    r
}

/// A running capture of one monitor for the recorder (Step 3b), on the recorder's own device.
/// FrameArrived only sets `arrived`; the recording thread pulls frames. Drop closes the
/// session and the pool and removes the handler.
pub struct RecordCapture {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    token: i64,
    pub width: u32,
    pub height: u32,
}

/// One frame of a recording: its texture, `SystemRelativeTime` (100 ns) and content size.
/// Drop hands the buffer back to the pool.
pub struct RecordFrame {
    frame: Direct3D11CaptureFrame,
    pub texture: ID3D11Texture2D,
    pub time: i64,
    pub w: u32,
    pub h: u32,
}

impl Drop for RecordFrame {
    fn drop(&mut self) {
        let _ = self.frame.Close();
    }
}

impl RecordCapture {
    /// Prepares the capture of `monitor` into a 2-buffer free-threaded pool (see `begin`).
    pub fn start(monitor: isize, device: &ID3D11Device, arrived: &Arc<Event>) -> Result<Self> {
        let (item, size) = monitor_item(monitor)?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &rt_device(device)?,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let signal = Arc::clone(arrived);
        // The handler runs on a capture thread: it only sets the event (docs/RULES.md §3).
        let token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            signal.set();
            Ok(())
        }))?;
        let session = match pool.CreateCaptureSession(&item) {
            Ok(s) => s,
            Err(e) => {
                let _ = pool.RemoveFrameArrived(token);
                let _ = pool.Close();
                return Err(e);
            }
        };
        let me = Self {
            session,
            pool,
            token,
            width: size.Width as u32,
            height: size.Height as u32,
        };
        Ok(me)
    }

    /// Frames start flowing (cursor shown, no border): called once the encoder is ready, so
    /// the first frame is not one queued during its set-up.
    pub fn begin(&self) -> Result<()> {
        configure_session(&self.session, true);
        self.session.StartCapture()
    }

    /// The newest queued frame; older queued ones are handed straight back to the pool.
    pub fn latest(&self) -> Option<RecordFrame> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(f) {
                let _ = old.Close();
            }
        }
        let frame = newest?;
        match record_frame(&frame) {
            Ok((texture, time, w, h)) => Some(RecordFrame {
                frame,
                texture,
                time,
                w,
                h,
            }),
            Err(e) => {
                log!("record: frame unreadable {:?}", e.code());
                let _ = frame.Close();
                None
            }
        }
    }
}

fn record_frame(frame: &Direct3D11CaptureFrame) -> Result<(ID3D11Texture2D, i64, u32, u32)> {
    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
    // SAFETY: the surface is a live D3D11 texture owned by the frame while it is open.
    let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
    let time = frame.SystemRelativeTime()?.Duration;
    let content = frame.ContentSize()?;
    Ok((
        texture,
        time,
        content.Width.max(0) as u32,
        content.Height.max(0) as u32,
    ))
}

impl Drop for RecordCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.pool.Close();
    }
}

/// The grab uses WARP, not the GPU: the frame is copied to the CPU anyway (WARP also draws the
/// artwork surfaces), and a hardware device leaves the GPU driver's user-mode heaps resident
/// after release (measured +14 MB private bytes for good; WARP returns to idle).
pub(super) fn create_device(
    driver: D3D_DRIVER_TYPE,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: out-pointers to locals; the created device and context are owned by the caller
    // and released when they drop.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    match (device, context) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(E_POINTER.into()),
    }
}

/// Copies the frame's texture through a staging texture into top-down BGRA.
fn read_frame(
    frame: &Direct3D11CaptureFrame,
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
) -> Result<Frame> {
    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
    // SAFETY: the surface is a live D3D11 texture owned by the frame for this call.
    let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: fills a local descriptor.
    unsafe { texture.GetDesc(&mut desc) };
    let content = frame.ContentSize()?;
    let w = desc.Width.min(content.Width.max(1) as u32);
    let h = desc.Height.min(content.Height.max(1) as u32);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    desc.MipLevels = 1;
    desc.ArraySize = 1;
    let mut staging = None;
    // SAFETY: a CPU-readable copy target with the frame's size and format, owned locally.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging))? };
    let staging: ID3D11Texture2D = staging.ok_or(windows::core::Error::from(E_POINTER))?;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: both textures are live and identical in size and format; the mapping is read
    // inside the Map/Unmap pair only, row by row within `RowPitch`.
    unsafe {
        context.CopyResource(&staging, &texture);
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
    }
    let row = w as usize * 4;
    let mut pixels = Vec::with_capacity(row * h as usize);
    for y in 0..h as usize {
        // SAFETY: `y < h <= desc.Height` and `row <= RowPitch`, so the slice is in the mapping.
        let src = unsafe {
            std::slice::from_raw_parts(
                (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                row,
            )
        };
        pixels.extend_from_slice(src);
    }
    // SAFETY: matches the Map above.
    unsafe { context.Unmap(&staging, 0) };
    for a in pixels.iter_mut().skip(3).step_by(4) {
        *a = 255;
    }
    Ok(Frame { w, h, pixels })
}
