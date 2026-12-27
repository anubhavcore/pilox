//! Screen mirroring's capture and encoder (Step 9c, HD in 9c-mirror-hd), on the mirror
//! WebSocket's connection thread (COM MTA). Cold tier: the D3D11 device, the 2-buffer
//! free-threaded frame pool, the session, our copy of the last frame, the video processor and
//! its targets, the WIC factory and the output stream exist only while a phone watches; Drop
//! closes the session and the pool, removes the handler and releases every GPU object.
//!
//! A frame is taken from the pool as soon as it arrives, copied on the GPU into our own texture
//! and handed back at once, so the pool never stalls and the newest desktop image is always the
//! one sent. That copy is the last frame kept outside WGC: a quality switch processes it again
//! without waiting for the desktop to change (WGC sends nothing while the desktop is still).
//!
//! Scaling runs on the GPU (`ID3D11VideoProcessor`, BGRA in, BGRA out at the target size), so
//! only target-size pixels cross to the CPU for the JPEG. A hardware device, because WARP would
//! scale on the CPU anyway; the driver keeps a one-time cache resident after the first session
//! (about +14 MB private, owner-accepted for mirroring). When the adapter has no usable video
//! processor, the full frame is read back and WIC scales it on the CPU, as Step 9c did.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{Interface, Result, GUID, PWSTR};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_NOTIMPL, E_POINTER, HGLOBAL, POINT, RECT,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, HMONITOR, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGR, IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICJpegYCrCbSubsampling420,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, PROPBAG2};
use windows::Win32::System::Com::{
    CoCreateInstance, IStream, CLSCTX_INPROC_SERVER, STREAM_SEEK_CUR, STREAM_SEEK_SET,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;

use super::wgc::{configure_session, create_device, monitor_item, rt_device, window_item};
use super::Event;

/// A frame larger than this once encoded is refused (a 1080-line JPEG is a few hundred KB).
const MAX_JPEG: u64 = 8 * 1024 * 1024;
/// Buffers in the capture pool: one being copied while WGC fills the other.
const POOL_BUFFERS: i32 = 2;
/// Every texture here is BGRA, the format WGC is asked for.
const FORMAT: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;

/// The monitor to mirror and its rectangle in physical pixels: `monitor` when it is still a
/// monitor, otherwise the primary one (the island's monitor went away).
pub fn monitor_rect(monitor: isize) -> Option<(isize, RECT)> {
    let info = |m: HMONITOR| {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: a plain query; an invalid handle makes it fail; `info` is sized correctly.
        unsafe { GetMonitorInfoW(m, &mut info) }
            .as_bool()
            .then_some((m.0 as isize, info.rcMonitor))
    };
    if monitor != 0 {
        if let Some(r) = info(HMONITOR(monitor as *mut _)) {
            return Some(r);
        }
    }
    // SAFETY: a plain query with a constant point.
    let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    info(primary)
}

/// The video processor's interfaces on our device (absent when the adapter has none).
struct Video {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
}

/// One input size to one output size on the GPU: the processor, its input view on our copy of
/// the last frame, the target-size render target with its output view, and the target-size
/// CPU-readable copy. Rebuilt whole when either size or our frame texture changes.
struct Scaler {
    src: (u32, u32),
    out: (u32, u32),
    // Field order is release order: views before the processor and the enumerator.
    input: ID3D11VideoProcessorInputView,
    output: ID3D11VideoProcessorOutputView,
    processor: ID3D11VideoProcessor,
    _enumerator: ID3D11VideoProcessorEnumerator,
    target: ID3D11Texture2D,
    staging: ID3D11Texture2D,
}

/// A monitor's capture item, handed from T0 to the mirror's connection thread
/// (GraphicsCaptureItem is agile).
#[derive(Clone)]
pub struct CaptureItem {
    item: GraphicsCaptureItem,
    size: SizeInt32,
}

impl CaptureItem {
    pub(super) fn item(&self) -> &GraphicsCaptureItem {
        &self.item
    }

    /// As it is now: the item outlives a change of resolution.
    pub(super) fn size(&self) -> SizeInt32 {
        self.item
            .Size()
            .ok()
            .filter(|s| s.Width > 0 && s.Height > 0)
            .unwrap_or(self.size)
    }
}

impl std::fmt::Debug for CaptureItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CaptureItem {}x{}", self.size.Width, self.size.Height)
    }
}

/// The mirror's capture item, kept by T0 from the first mirror session until the Remote turns
/// off. Windows leaves one ALPC port handle behind every time the last capture item of the
/// process is released (measured: +1 handle per mirror session on WARP and hardware alike; six
/// items in one session still +1; making the item on T0 alone did not help). Keeping one item
/// for the Remote's lifetime makes repeated mirror sessions reuse it. Made lazily (never when
/// the Remote turns on); dropped with the Remote; replaced when its monitor goes away
/// (`Closed`), when a session targets another monitor, or when a capture with it fails.
pub struct CachedItem {
    item: CaptureItem,
    monitor: isize,
    /// Set by `Closed` (a WinRT thread: it only sets the flag, docs/RULES.md §3).
    closed: Arc<AtomicBool>,
    token: i64,
}

impl CachedItem {
    /// The item of `monitor` (T0; a quick synchronous call, nothing is awaited).
    pub fn new(monitor: isize) -> Option<Self> {
        Self::keep(monitor, monitor_item(monitor))
    }

    /// The item of one window (the desktop's, for the widgets' glass): `serves` then takes the
    /// window's handle. T0, like `new`.
    pub fn of_window(hwnd: isize) -> Option<Self> {
        Self::keep(hwnd, window_item(hwnd))
    }

    fn keep(
        monitor: isize,
        made: windows::core::Result<(GraphicsCaptureItem, SizeInt32)>,
    ) -> Option<Self> {
        let made = made.and_then(|(item, size)| {
            let closed = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&closed);
            let token = item.Closed(&TypedEventHandler::new(move |_, _| {
                flag.store(true, Ordering::Relaxed);
                Ok(())
            }))?;
            Ok(Self {
                item: CaptureItem { item, size },
                monitor,
                closed,
                token,
            })
        });
        match made {
            Ok(c) => Some(c),
            Err(e) => {
                crate::log!("capture: item unavailable {:?}", e.code());
                None
            }
        }
    }

    /// Whether this item still serves `monitor` (same monitor, not closed).
    pub fn serves(&self, monitor: isize) -> bool {
        self.monitor == monitor && !self.closed.load(Ordering::Relaxed)
    }

    pub fn item(&self) -> CaptureItem {
        self.item.clone()
    }
}

impl Drop for CachedItem {
    fn drop(&mut self) {
        let _ = self.item.item.RemoveClosed(self.token);
    }
}

/// A running capture of one monitor for a phone, plus its scaler and JPEG encoder.
pub struct MirrorSource {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    token: i64,
    /// The GPU scaler for the current sizes (None until the first encode or after a change).
    scaler: Option<Scaler>,
    /// None once the video processor proved unusable here: WIC then scales on the CPU.
    video: Option<Video>,
    /// Full-size CPU-readable copy, only on the WIC path.
    full: Option<ID3D11Texture2D>,
    /// Our copy of the last frame (GPU only, the pool's size); its content size is `w` x `h`.
    last: Option<ID3D11Texture2D>,
    w: u32,
    h: u32,
    /// The pool's buffer size (recreated when the monitor's size changes).
    size: SizeInt32,
    hardware: bool,
    rt: IDirect3DDevice,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    factory: IWICImagingFactory,
    /// The encoder's output, reused for every frame (its memory grows to the largest frame).
    stream: IStream,
}

/// A `w` x `h` BGRA texture owned by the caller.
fn texture(
    device: &ID3D11Device,
    (w, h): (u32, u32),
    usage: D3D11_USAGE,
    bind: u32,
    cpu: u32,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: FORMAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind,
        CPUAccessFlags: cpu,
        MiscFlags: 0,
    };
    let mut t = None;
    // SAFETY: a plain creation from a filled descriptor; the texture is owned by the caller.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut t))? };
    t.ok_or(E_POINTER.into())
}

/// The video processor and its views for `src` -> `out` (BGRA both ways, progressive, the whole
/// source onto the whole target: `out_size` already kept the aspect).
fn build_scaler(
    device: &ID3D11Device,
    video: &Video,
    last: &ID3D11Texture2D,
    src: (u32, u32),
    out: (u32, u32),
) -> Result<Scaler> {
    let rate = DXGI_RATIONAL {
        Numerator: 60,
        Denominator: 1,
    };
    let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: rate,
        InputWidth: src.0,
        InputHeight: src.1,
        OutputFrameRate: rate,
        OutputWidth: out.0,
        OutputHeight: out.1,
        Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
    };
    // SAFETY: video device calls with filled descriptors and out-pointers to locals; every
    // created object is owned by the returned Scaler.
    unsafe {
        let enumerator = video.device.CreateVideoProcessorEnumerator(&content)?;
        let support = enumerator.CheckVideoProcessorFormat(FORMAT)?;
        let need = (D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0
            | D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0) as u32;
        if support & need != need {
            return Err(E_NOTIMPL.into());
        }
        let processor = video.device.CreateVideoProcessor(&enumerator, 0)?;
        let target = texture(
            device,
            out,
            D3D11_USAGE_DEFAULT,
            D3D11_BIND_RENDER_TARGET.0 as u32,
            0,
        )?;
        let staging = texture(
            device,
            out,
            D3D11_USAGE_STAGING,
            0,
            D3D11_CPU_ACCESS_READ.0 as u32,
        )?;
        let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input = None;
        video.device.CreateVideoProcessorInputView(
            last,
            &enumerator,
            &in_desc,
            Some(&mut input),
        )?;
        let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output = None;
        video.device.CreateVideoProcessorOutputView(
            &target,
            &enumerator,
            &out_desc,
            Some(&mut output),
        )?;
        let (Some(input), Some(output)) = (input, output) else {
            return Err(E_POINTER.into());
        };
        let full = |(w, h): (u32, u32)| RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        let ctx = &video.context;
        ctx.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
        ctx.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&full(src)));
        ctx.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&full(out)));
        ctx.VideoProcessorSetOutputTargetRect(&processor, true, Some(&full(out)));
        // A plain scale: no driver "enhancements" between the desktop and the phone.
        ctx.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
        Ok(Scaler {
            src,
            out,
            input,
            output,
            processor,
            _enumerator: enumerator,
            target,
            staging,
        })
    }
}

impl MirrorSource {
    /// Starts capturing `item` (cursor shown, no border where Windows allows it); `arrived`
    /// is set from the capture thread for every new frame.
    pub fn start(item: CaptureItem, arrived: &Arc<Event>) -> Result<Self> {
        let CaptureItem { item, size } = item;
        let (device, context, hardware) = match create_device(
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        ) {
            Ok((d, c)) => (d, c, true),
            Err(e) => {
                crate::log!(
                    "deck: mirror hardware device unavailable {:?}, using warp",
                    e.code()
                );
                let (d, c) = create_device(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
                (d, c, false)
            }
        };
        // The capture stack touches the device from its own threads too.
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            // SAFETY: a flag on our live device; the previous value is not needed.
            let _ = unsafe { mt.SetMultithreadProtected(true) };
        }
        let video = match (
            device.cast::<ID3D11VideoDevice>(),
            context.cast::<ID3D11VideoContext>(),
        ) {
            (Ok(device), Ok(context)) => Some(Video { device, context }),
            (Err(e), _) | (_, Err(e)) => {
                crate::log!(
                    "deck: mirror video processor unavailable {:?}, using wic",
                    e.code()
                );
                None
            }
        };
        let rt = rt_device(&device)?;
        // SAFETY: creates COM objects owned by the returned value; the HGLOBAL is allocated
        // and freed by the stream itself (delete on release).
        let (factory, stream): (IWICImagingFactory, IStream) = unsafe {
            (
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
                CreateStreamOnHGlobal(HGLOBAL::default(), true)?,
            )
        };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &rt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_BUFFERS,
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
            scaler: None,
            video,
            full: None,
            last: None,
            w: 0,
            h: 0,
            size,
            hardware,
            rt,
            context,
            device,
            factory,
            stream,
        };
        configure_session(&me.session, true);
        me.session.StartCapture()?;
        Ok(me)
    }

    /// "hardware" or "warp", for the log.
    pub fn device_kind(&self) -> &'static str {
        if self.hardware {
            "hardware"
        } else {
            "warp"
        }
    }

    /// "gpu" while the video processor scales, "wic" once it proved unusable.
    pub fn scaler_kind(&self) -> &'static str {
        if self.video.is_some() {
            "gpu"
        } else {
            "wic"
        }
    }

    /// The capture's content size (0 until the first frame).
    pub fn frame_size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    /// Takes the newest queued frame into our texture and hands every frame straight back.
    /// True when a new frame was kept.
    pub fn pull(&mut self) -> Result<bool> {
        let mut newest: Option<Direct3D11CaptureFrame> = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(frame) {
                let _ = old.Close();
            }
        }
        let Some(frame) = newest else {
            return Ok(false);
        };
        let r = self.keep(&frame);
        // The copy is queued on our context; the buffer goes back to WGC now.
        let _ = frame.Close();
        match r? {
            Some(s) => {
                // The monitor changed size: new buffers; the next frame arrives in the new size.
                self.pool.Recreate(
                    &self.rt,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    POOL_BUFFERS,
                    s,
                )?;
                self.size = s;
                Ok(false)
            }
            None => Ok(true),
        }
    }

    /// Copies one frame into our texture on the GPU. Some(size) when the content no longer
    /// matches the pool's buffers (the frame is not kept; the pool is recreated).
    fn keep(&mut self, frame: &Direct3D11CaptureFrame) -> Result<Option<SizeInt32>> {
        let content = frame.ContentSize()?;
        if content.Width != self.size.Width || content.Height != self.size.Height {
            if content.Width <= 0 || content.Height <= 0 {
                return Ok(None);
            }
            return Ok(Some(content));
        }
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the surface is a live D3D11 texture owned by the frame while it is open; our
        // reference is dropped when this function returns, before the caller closes the frame.
        let wgc: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: fills a local descriptor.
        unsafe { wgc.GetDesc(&mut desc) };
        let fits = self.last.as_ref().is_some_and(|s| {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: fills a local descriptor from our live texture.
            unsafe { s.GetDesc(&mut d) };
            d.Width == desc.Width && d.Height == desc.Height
        });
        if !fits {
            if desc.Format != FORMAT {
                return Err(E_INVALIDARG.into());
            }
            // Everything built on the old texture goes first.
            self.scaler = None;
            self.full = None;
            self.last = None;
            self.last = Some(texture(
                &self.device,
                (desc.Width, desc.Height),
                D3D11_USAGE_DEFAULT,
                (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                0,
            )?);
        }
        let Some(last) = &self.last else {
            return Err(E_POINTER.into());
        };
        // SAFETY: both textures are live and identical in size and format; Flush submits the
        // copy before WGC gets the buffer back.
        unsafe {
            self.context.CopyResource(last, &wgc);
            self.context.Flush();
        }
        self.w = desc.Width.min(content.Width as u32);
        self.h = desc.Height.min(content.Height as u32);
        Ok(None)
    }

    /// The kept frame scaled to `ow` x `oh` (aspect kept by the caller) as a JPEG of
    /// `quality` (0..1, 4:2:0). On the GPU path only target-size pixels are read back.
    pub fn encode(&mut self, ow: u32, oh: u32, quality: f32) -> Result<Vec<u8>> {
        let (w, h) = (self.w, self.h);
        if self.last.is_none() || w == 0 || h == 0 || ow == 0 || oh == 0 || ow > w || oh > h {
            return Err(E_INVALIDARG.into());
        }
        if self.video.is_some() {
            match self.scale_gpu(ow, oh) {
                Ok(staging) => return self.jpeg(&staging, (ow, oh), (ow, oh), quality),
                Err(e) => {
                    crate::log!(
                        "deck: mirror video processor unusable {:?}, using wic",
                        e.code()
                    );
                    self.scaler = None;
                    self.video = None;
                    // SAFETY: drops the context's references to the released objects.
                    unsafe { self.context.ClearState() };
                }
            }
        }
        let Some(last) = self.last.clone() else {
            return Err(E_FAIL.into());
        };
        let full = match &self.full {
            Some(f) => f.clone(),
            None => {
                let mut d = D3D11_TEXTURE2D_DESC::default();
                // SAFETY: fills a local descriptor from our live texture.
                unsafe { last.GetDesc(&mut d) };
                let f = texture(
                    &self.device,
                    (d.Width, d.Height),
                    D3D11_USAGE_STAGING,
                    0,
                    D3D11_CPU_ACCESS_READ.0 as u32,
                )?;
                self.full = Some(f.clone());
                f
            }
        };
        // SAFETY: both live, same size and format (the staging copy is made from `last`).
        unsafe { self.context.CopyResource(&full, &last) };
        self.jpeg(&full, (w, h), (ow, oh), quality)
    }

    /// Runs the video processor from our frame texture to the target-size render target and
    /// copies that to the target-size staging texture, which is returned.
    fn scale_gpu(&mut self, ow: u32, oh: u32) -> Result<ID3D11Texture2D> {
        let src = (self.w, self.h);
        if self
            .scaler
            .as_ref()
            .is_none_or(|s| s.src != src || s.out != (ow, oh))
        {
            // The old views and targets go before the new ones are made.
            self.scaler = None;
            let (Some(video), Some(last)) = (&self.video, &self.last) else {
                return Err(E_FAIL.into());
            };
            self.scaler = Some(build_scaler(&self.device, video, last, src, (ow, oh))?);
        }
        let (Some(video), Some(s)) = (&self.video, &self.scaler) else {
            return Err(E_FAIL.into());
        };
        let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(s.input.clone())),
            ..Default::default()
        }];
        // SAFETY: the processor, the views and the textures are live and were made for these
        // sizes; the stream's extra input-view reference is released right after the call and
        // `streams` is not used again.
        let r = unsafe {
            let r = video
                .context
                .VideoProcessorBlt(&s.processor, &s.output, 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            r
        };
        r?;
        // SAFETY: same size and format (both made for `ow` x `oh`).
        unsafe { self.context.CopyResource(&s.staging, &s.target) };
        Ok(s.staging.clone())
    }

    /// Maps `tex` (CPU-readable, content `w` x `h`), scales to `ow` x `oh` with WIC only when
    /// the sizes differ, and encodes a JPEG into the reused stream.
    fn jpeg(
        &self,
        tex: &ID3D11Texture2D,
        (w, h): (u32, u32),
        (ow, oh): (u32, u32),
        quality: f32,
    ) -> Result<Vec<u8>> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the texture is live and CPU-readable; the mapping is read inside the
        // Map/Unmap pair only, within h rows of RowPitch bytes (the last row w * 4 bytes, and
        // w <= the texture width, so w * 4 <= RowPitch). WIC copies the pixels.
        let bitmap = unsafe {
            self.context
                .Map(tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let len = pitch * (h as usize - 1) + w as usize * 4;
            let bytes = std::slice::from_raw_parts(mapped.pData as *const u8, len);
            let b = self.factory.CreateBitmapFromMemory(
                w,
                h,
                &GUID_WICPixelFormat32bppBGR,
                mapped.RowPitch,
                bytes,
            );
            self.context.Unmap(tex, 0);
            b?
        };
        // SAFETY: WIC calls on objects created here or owned by `self`; the output vector is
        // sized to the stream's length before the read fills it.
        unsafe {
            let source: IWICBitmapSource = if (ow, oh) == (w, h) {
                bitmap.cast()?
            } else {
                let scaler = self.factory.CreateBitmapScaler()?;
                scaler.Initialize(&bitmap, ow, oh, WICBitmapInterpolationModeFant)?;
                scaler.cast()?
            };
            let converter = self.factory.CreateFormatConverter()?;
            converter.Initialize(
                &source,
                &GUID_WICPixelFormat24bppBGR,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            self.stream.SetSize(0)?;
            self.stream.Seek(0, STREAM_SEEK_SET, None)?;
            let encoder = self
                .factory
                .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null::<GUID>())?;
            encoder.Initialize(&self.stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            let mut bag = None;
            encoder.CreateNewFrame(&mut frame, &mut bag)?;
            let frame = frame.ok_or(windows::core::Error::from(E_FAIL))?;
            if let Some(bag) = &bag {
                let names = [
                    windows::core::w!("ImageQuality"),
                    windows::core::w!("JpegYCrCbSubsampling"),
                ];
                let props = names.map(|n| PROPBAG2 {
                    pstrName: PWSTR(n.as_ptr() as *mut u16),
                    ..Default::default()
                });
                let values = [
                    VARIANT::from(quality.clamp(0.0, 1.0)),
                    VARIANT::from(WICJpegYCrCbSubsampling420.0 as u8),
                ];
                bag.Write(2, props.as_ptr(), values.as_ptr())?;
            }
            frame.Initialize(bag.as_ref())?;
            frame.SetSize(ow, oh)?;
            let mut format = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format)?;
            frame.WriteSource(&converter, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
            let mut len = 0u64;
            self.stream.Seek(0, STREAM_SEEK_CUR, Some(&mut len))?;
            if len == 0 || len > MAX_JPEG {
                return Err(E_FAIL.into());
            }
            self.stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut out = vec![0u8; len as usize];
            let mut read = 0u32;
            self.stream
                .Read(out.as_mut_ptr().cast(), len as u32, Some(&mut read))
                .ok()?;
            out.truncate(read as usize);
            Ok(out)
        }
    }
}

impl Drop for MirrorSource {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.pool.Close();
        self.scaler = None;
        self.full = None;
        self.last = None;
        // SAFETY: unbinds everything from our context and submits the pending releases, so
        // the driver frees the textures now rather than at its next idle point.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
        }
    }
}
