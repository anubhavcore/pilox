//! The island's real Liquid Glass (ARCHITECTURE §8.1): the desktop behind the island, captured
//! and bent by a pixel shader. DWM's own effects can only blur what is behind a window, so this
//! runs in Pilox: one thread owns a D3D11 device, a capture of the island's monitor and a
//! composition swap chain the size of the island's window, which T0 shows as the body's
//! material.
//!
//! Warm tier: the thread, the device and the capture exist only while the glass is on screen
//! (`app/glass.rs`); `Lens::drop` stops the thread and joins it. It sleeps until the desktop
//! behind the island changes, the island moves, or the pointer lights the glass. The island's
//! window is left out of captures meanwhile, or the glass would show itself; its area is still
//! reported as changed after every present, so the GPU compares each capture with the last one
//! and an unchanged desktop is not drawn again (without that the glass drove itself at 80 Hz).
//!
//! The dock and the Settings window have lenses of their own. All of them share one device
//! (`Core::lease`) and one recording of the screen (`platform/feed.rs`); a lens keeps only the
//! desktop around its window and takes it again when the window moves.
//!
//! The desktop widgets share one lens with many panes (`platform/panes.rs`), built from the same
//! device, shaders and passes (`Core`).

use std::sync::atomic::{fence, AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;

use windows::core::{Interface, Result};
use windows::Win32::Foundation::{E_NOTIMPL, E_POINTER, HANDLE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Buffer, ID3D11Device, ID3D11Device4, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11PixelShader, ID3D11Query, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_BUFFER_DESC, D3D11_COMPARISON_NEVER, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE,
    D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_QUERY_DESC,
    D3D11_QUERY_OCCLUSION_PREDICATE, D3D11_RASTERIZER_DESC, D3D11_SAMPLER_DESC,
    D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice1, IDXGIDevice3, IDXGIFactory2, IDXGISwapChain1,
    DXGI_ERROR_DEVICE_REMOVED, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

use super::feed::{Box4, Shot, Tap};
use super::mirror::CaptureItem;
use super::pace::Pace;
use super::wgc::create_device;
use super::{wait_any, ComMta, Event, WaitAny};
use crate::event::{post_event, AppEvent};
use crate::log;

const VS: &[u8] = include_bytes!("../../assets/shaders/lens_vs.cso");
const PS_BLUR: &[u8] = include_bytes!("../../assets/shaders/lens_blur.cso");
const PS_DIFF: &[u8] = include_bytes!("../../assets/shaders/lens_diff.cso");
const PS_GLASS: &[u8] = include_bytes!("../../assets/shaders/lens_glass.cso");

/// Desktop kept around the island's window, px: what the lens and the blur read past its edge.
const PAD: i32 = 64;
/// Glass is drawn this far past the body, px: a body that grew since the last frame shows glass.
const MARGIN: f32 = 48.0;
/// The comparison's answer is awaited without sleeping for this many polls (it is often there
/// at once), then in short sleeps, and after `QUERY_LIMIT` the frame counts as changed.
const QUERY_SPINS: u32 = 40;
const QUERY_NAP: std::time::Duration = std::time::Duration::from_micros(400);
const QUERY_LIMIT: std::time::Duration = std::time::Duration::from_millis(100);
pub(super) const BGRA: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
/// The blur kernel's own standard deviation, in steps.
const KERNEL_SIGMA: f32 = 2.2;
/// A wider step than this (px) shows the samples, so the blur runs again instead.
const MAX_STEP: f32 = 2.4;
/// Frost beyond this (standard deviation, DIP) hides fine motion behind the glass.
const FROSTED: f32 = 5.0;
/// Share of the way the pointer's light goes each frame.
pub(super) const GLOW_RATE: f32 = 0.16;

/// Everything the shader needs that T0 decides. Lengths are physical pixels in the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Look {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub top: f32,
    pub bottom: f32,
    /// Ear radius, or -1 when the island floats.
    pub ear: f32,
    /// Corner curve: 2 a circle, more a squircle.
    pub power: f32,
    pub scale: f32,
    pub tint: [f32; 3],
    /// Tint alpha over a dark and over a white desktop.
    pub alpha: [f32; 2],
    pub saturation: f32,
    pub gain: f32,
    /// Blur of the flat glass (standard deviation, px) and how much of it shows.
    pub sigma: f32,
    pub softness: f32,
    pub sheen: f32,
    pub rim: f32,
    pub pointer: [f32; 2],
    /// The light the pointer should have, 0..=1.
    pub glow: f32,
    /// How far the auto-hide slide moved the whole window's content, px (0 or negative).
    pub slide: f32,
}

const FIELDS: usize = std::mem::size_of::<Look>() / 4;

/// `Look` from T0 to the lens thread without a lock: one writer, and a reader that retries when
/// it met a write (`seq` is odd during one).
struct Mail {
    seq: AtomicU32,
    v: [AtomicU32; FIELDS],
}

impl Mail {
    fn new() -> Self {
        Self {
            seq: AtomicU32::new(0),
            v: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    fn write(&self, l: &Look) {
        // SAFETY: `Look` is `repr(C)` and made of f32 only, so it is FIELDS u32 words with no
        // padding, and every bit pattern is a valid u32.
        let words: [u32; FIELDS] = unsafe { std::mem::transmute(*l) };
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        for (a, w) in self.v.iter().zip(words) {
            a.store(w, Ordering::Relaxed);
        }
        self.seq.store(s.wrapping_add(2), Ordering::Release);
    }

    fn read(&self) -> Look {
        loop {
            let s = self.seq.load(Ordering::Acquire);
            let words: [u32; FIELDS] = std::array::from_fn(|i| self.v[i].load(Ordering::Relaxed));
            fence(Ordering::Acquire);
            if s & 1 == 0 && self.seq.load(Ordering::Relaxed) == s {
                // SAFETY: as in `write`; every u32 is a valid f32.
                return unsafe { std::mem::transmute::<[u32; FIELDS], Look>(words) };
            }
            std::hint::spin_loop();
        }
    }
}

struct Shared {
    mail: Mail,
    /// Window origin on the monitor (`pack`).
    at: AtomicI64,
    /// A new `Look` is in the mail.
    dirty: Event,
    stop: Event,
}

/// The swap chain on its way to T0, which only wraps it in a composition surface.
pub struct Chain(pub IDXGISwapChain1);

// SAFETY: DXGI swap chains are free-threaded; T0 makes one surface from it and never presents.
unsafe impl Send for Chain {}

impl std::fmt::Debug for Chain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Chain")
    }
}

#[derive(Debug)]
pub enum LensEvent {
    /// The first frame is in the swap chain of lens `id`.
    Ready(u32, Chain),
    /// Lens `id` cannot go on (no GPU, capture refused, device lost): the plain material stays.
    Failed(u32),
}

/// Where the lens looks: the monitor's capture item, the window's place on it and its size.
#[derive(Debug)]
pub struct Place {
    pub item: CaptureItem,
    /// Window origin relative to the monitor, px.
    pub at: (i32, i32),
    pub size: (u32, u32),
}

/// Both coordinates in one word, so the lens never sees half a move. Pure.
fn pack((x, y): (i32, i32)) -> i64 {
    (i64::from(x) << 32) | i64::from(y as u32)
}

fn unpack(v: i64) -> (i32, i32) {
    ((v >> 32) as i32, v as i32)
}

/// A running lens. Drop stops its thread and waits for it.
pub struct Lens {
    pub id: u32,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Lens {
    /// `still`: keep the first frame and let the capture go (screenshots of the glass).
    pub fn start(id: u32, place: Place, look: &Look, still: bool) -> Result<Self> {
        let shared = Arc::new(Shared {
            mail: Mail::new(),
            at: AtomicI64::new(pack(place.at)),
            dirty: Event::new(false)?,
            stop: Event::new(true)?,
        });
        shared.mail.write(look);
        let s = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("lens".into())
            .spawn(move || {
                let com = ComMta::init();
                if let Err(e) = run(id, &place, &s, still) {
                    log!("lens: stopped {:?}", e.code());
                    post_event(AppEvent::Lens(LensEvent::Failed(id)));
                }
                super::free_unused_libraries();
                drop(com);
            })
            .map_err(|_| windows::core::Error::from(E_POINTER))?;
        Ok(Self {
            id,
            shared,
            thread: Some(thread),
        })
    }

    /// Tells the thread to end and hands it over: closing the device takes some milliseconds,
    /// which T2 waits out instead of a frame.
    pub fn stop(mut self) -> Option<JoinHandle<()>> {
        self.shared.stop.set();
        self.thread.take()
    }

    /// The window is at `at` on its monitor now (a roaming lens only).
    pub fn move_to(&self, at: (i32, i32)) {
        self.shared.at.store(pack(at), Ordering::Release);
        self.shared.dirty.set();
    }

    /// T0, also from the tick: a few atomic stores and one event.
    pub fn show(&self, look: &Look) {
        self.shared.mail.write(look);
        self.shared.dirty.set();
    }
}

impl Drop for Lens {
    fn drop(&mut self) {
        self.shared.stop.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The shader's constant buffer, in `lens.hlsl`'s order.
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Constants {
    body: [f32; 4],
    corner: [f32; 4],
    optics: [f32; 4],
    tint: [f32; 4],
    tone: [f32; 4],
    light: [f32; 4],
    pointer: [f32; 4],
    frame: [f32; 4],
    step: [f32; 4],
}

/// The bezel's width and the lens's strength for a body, px: a pill is a thin lens, a card a
/// thick slab with a wide edge. Pure.
pub fn optics(w: f32, h: f32, scale: f32) -> (f32, f32) {
    let side = w.min(h);
    let bezel = (side * 0.42).min(26.0 * scale);
    (bezel, bezel * 1.35)
}

/// The light's direction: from the upper left on a pill, swinging over the top as the body
/// widens, and leaning towards the pointer. Pure.
pub fn light(l: &Look, glow: f32) -> [f32; 2] {
    let wide = ((l.w / l.scale - 76.0) / 344.0).clamp(0.0, 1.0);
    let lean = ((l.pointer[0] - (l.x + l.w * 0.5)) / l.w.max(1.0)).clamp(-0.5, 0.5);
    let a = -2.35 + 0.55 * wide + 0.9 * lean * glow;
    [a.cos(), a.sin()]
}

/// The blur's runs for a standard deviation, px: the step at half size, and for a wide one the
/// runs and their step at quarter size, which adds the rest there at a fraction of the cost.
/// Pure.
fn blur_plan(sigma: f32) -> (f32, Option<(u32, f32)>) {
    let step = sigma / KERNEL_SIGMA;
    if step <= MAX_STEP {
        return (step, None);
    }
    // Variances add up. A picture of half the size takes twice the step.
    let rest = (sigma * sigma - (MAX_STEP * KERNEL_SIGMA).powi(2)).sqrt() / KERNEL_SIGMA;
    let n = (rest / (2.0 * MAX_STEP)).powi(2).ceil().clamp(1.0, 4.0);
    (MAX_STEP, Some((n as u32, rest / n.sqrt())))
}

/// The part of the window a frame draws, `[left, top, right, bottom]` px. Pure.
fn drawn(l: &Look, (w, h): (u32, u32)) -> [i32; 4] {
    let side = MARGIN + l.ear.max(0.0);
    [
        ((l.x - side).floor() as i32).clamp(0, w as i32),
        ((l.y - MARGIN).floor() as i32).clamp(0, h as i32),
        ((l.x + l.w + side).ceil() as i32).clamp(0, w as i32),
        ((l.y + l.h + MARGIN).ceil() as i32).clamp(0, h as i32),
    ]
}

/// The desktop a window at `at` reads, monitor px. Pure.
fn around(at: (i32, i32), size: (u32, u32)) -> [i32; 4] {
    [
        at.0 - PAD,
        at.1 - PAD,
        at.0 + size.0 as i32 + PAD,
        at.1 + size.1 as i32 + PAD,
    ]
}

/// A texture that is drawn to and read from.
pub(super) struct Layer {
    pub(super) tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
    pub(super) size: (u32, u32),
}

pub(super) fn layer(d: &ID3D11Device, size: (u32, u32), format: DXGI_FORMAT) -> Result<Layer> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let (mut t, mut r, mut s) = (None, None, None);
    // SAFETY: plain creations from filled descriptors into locals; the views hold the texture.
    unsafe {
        d.CreateTexture2D(&desc, None, Some(&mut t))?;
        let tex: ID3D11Texture2D = t.ok_or(windows::core::Error::from(E_POINTER))?;
        d.CreateRenderTargetView(&tex, None, Some(&mut r))?;
        d.CreateShaderResourceView(&tex, None, Some(&mut s))?;
        Ok(Layer {
            tex,
            rtv: r.ok_or(windows::core::Error::from(E_POINTER))?,
            srv: s.ok_or(windows::core::Error::from(E_POINTER))?,
            size,
        })
    }
}

/// What a device draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// The graphics chip.
    Chip,
    /// The CPU (WARP): about 12 ms of it per widget drawn, but only a tenth of the memory, for
    /// glass over a desktop that keeps still (`platform/panes.rs`).
    Still,
}

/// Microsoft's software adapter, which Windows also offers as "hardware" when there is no
/// driver for the graphics chip (a virtual machine, a fresh install).
const SOFTWARE_ADAPTER: (u32, u32) = (0x1414, 0x8C);

/// This PC cannot have the glass: no graphics driver, or every recording gets a yellow frame.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Nothing is tried again until `reconsider`: making a device only to find out costs too much.
pub(super) fn refuse() {
    if !REFUSED.swap(true, Ordering::Relaxed) {
        log!("lens: not possible on this PC");
    }
}

pub fn refused() -> bool {
    REFUSED.load(Ordering::Relaxed)
}

/// The displays changed: a graphics driver may have come.
pub fn reconsider() {
    REFUSED.store(false, Ordering::Relaxed);
}

/// The device with the shaders and states every lens draws with. There is one for all of them
/// (`Core::lease`): a device costs about 25 MB with an integrated graphics driver.
pub(super) struct Core {
    /// Held from the first state a draw sets to the draw itself: the lenses' threads share one
    /// context. Never taken on T0.
    gate: Mutex<()>,
    pub(super) ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    blur_ps: ID3D11PixelShader,
    glass: ID3D11PixelShader,
    diff: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    constants: ID3D11Buffer,
    factory: IDXGIFactory2,
    /// Set when the device is lost (a driver update, a reset): a lens at rest draws nothing and
    /// would not notice. The cookie takes the registration back.
    pub(super) lost: Event,
    lost_cookie: Option<u32>,
    pub(super) device: ID3D11Device,
}

/// The devices while a lens uses them, by `Kind`.
static CORE: [Mutex<Weak<Core>>; 2] = [const { Mutex::new(Weak::new()) }; 2];

/// Whether the device runs already, so another lens costs next to nothing. T0: never waits (a
/// device being made counts as none).
pub fn warm() -> bool {
    CORE[Kind::Chip as usize]
        .try_lock()
        .is_ok_and(|c| c.strong_count() > 0)
}

/// A lens's share of the device, dropped after the lens's own textures: it lets go of whatever
/// of them the context still holds.
pub(super) struct Lease(Arc<Core>);

impl std::ops::Deref for Lease {
    type Target = Core;
    fn deref(&self) -> &Core {
        &self.0
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _gate = self.0.gate();
        // SAFETY: calls on our own live context; the next draw sets every state it needs.
        unsafe {
            self.0.ctx.ClearState();
            self.0.ctx.Flush();
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let (Some(c), Ok(d)) = (self.lost_cookie, self.device.cast::<ID3D11Device4>()) {
            // SAFETY: our own live device and the cookie it gave out.
            unsafe { d.UnregisterDeviceRemoved(c) };
        }
    }
}

impl Core {
    /// The running device, or a new one when there is none (or it was lost).
    pub(super) fn lease(kind: Kind) -> Result<Lease> {
        let mut slot = CORE[kind as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(c) = slot.upgrade() {
            // SAFETY: a query on a live device.
            if unsafe { c.device.GetDeviceRemovedReason() }.is_ok() {
                return Ok(Lease(c));
            }
        }
        let c = Arc::new(Self::new(kind)?);
        *slot = Arc::downgrade(&c);
        Ok(Lease(c))
    }

    fn gate(&self) -> std::sync::MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn new(kind: Kind) -> Result<Self> {
        let driver = match kind {
            Kind::Chip => D3D_DRIVER_TYPE_HARDWARE,
            Kind::Still => D3D_DRIVER_TYPE_WARP,
        };
        let (device, ctx) = create_device(driver, D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            // SAFETY: a flag on our live device (the capture stack uses it from its threads).
            let _ = unsafe { mt.SetMultithreadProtected(true) };
        }
        let dxgi: IDXGIDevice1 = device.cast()?;
        let missing = || windows::core::Error::from(E_POINTER);
        let lost = Event::new(true)?;
        let (mut vs, mut blur, mut glass, mut diff) = (None, None, None, None);
        let (mut sampler, mut raster, mut constants) = (None, None, None);
        // SAFETY: device calls with embedded, compiled shader code and filled descriptors; every
        // out-pointer is a local and every object is owned by the returned value.
        unsafe {
            let adapter: IDXGIAdapter = dxgi.GetAdapter()?;
            if kind == Kind::Chip {
                let d = adapter.GetDesc()?;
                if (d.VendorId, d.DeviceId) == SOFTWARE_ADAPTER {
                    // Moving glass drawn by the CPU takes several cores of it.
                    refuse();
                    return Err(E_NOTIMPL.into());
                }
            }
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            device.CreateVertexShader(VS, None, Some(&mut vs))?;
            device.CreatePixelShader(PS_BLUR, None, Some(&mut blur))?;
            device.CreatePixelShader(PS_GLASS, None, Some(&mut glass))?;
            device.CreatePixelShader(PS_DIFF, None, Some(&mut diff))?;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ScissorEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster),
            )?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Constants>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;
            // Older than Windows 10 1809: a loss shows at the next draw.
            let lost_cookie = device
                .cast::<ID3D11Device4>()
                .and_then(|d| d.RegisterDeviceRemovedEvent(HANDLE(lost.raw().0)))
                .ok();
            Ok(Self {
                gate: Mutex::new(()),
                ctx,
                vs: vs.ok_or_else(missing)?,
                blur_ps: blur.ok_or_else(missing)?,
                glass: glass.ok_or_else(missing)?,
                diff: diff.ok_or_else(missing)?,
                sampler: sampler.ok_or_else(missing)?,
                raster: raster.ok_or_else(missing)?,
                constants: constants.ok_or_else(missing)?,
                factory,
                lost,
                lost_cookie,
                device,
            })
        }
    }

    /// Gives back what the device keeps of textures that are gone. The next draw sets every
    /// state it needs.
    pub(super) fn trim(&self) {
        let _gate = self.gate();
        // SAFETY: calls on our own live context and device; nothing is being drawn.
        unsafe {
            self.ctx.ClearState();
            self.ctx.Flush();
            if let Ok(d) = self.device.cast::<IDXGIDevice3>() {
                d.Trim();
            }
        }
    }

    /// A lens's own question whether two pictures differ.
    pub(super) fn query(&self) -> Result<ID3D11Query> {
        let mut q = None;
        // SAFETY: a filled descriptor on our own live device, into a local.
        unsafe {
            self.device.CreateQuery(
                &D3D11_QUERY_DESC {
                    Query: D3D11_QUERY_OCCLUSION_PREDICATE,
                    MiscFlags: 0,
                },
                Some(&mut q),
            )?;
        }
        q.ok_or_else(|| windows::core::Error::from(E_POINTER))
    }

    pub(super) fn chain(&self, size: (u32, u32)) -> Result<IDXGISwapChain1> {
        // SAFETY: a filled descriptor on our own live device.
        unsafe {
            self.factory.CreateSwapChainForComposition(
                &self.device,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: size.0,
                    Height: size.1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    ..Default::default()
                },
                None,
            )
        }
    }

    /// Whether two scenes differ inside `clip` (their px). Waits for the GPU's answer, well
    /// under a millisecond.
    pub(super) fn differ(
        &self,
        [a, b]: [&Layer; 2],
        (marks, differs): (&Layer, &ID3D11Query),
        clip: [i32; 4],
    ) -> Result<bool> {
        // SAFETY: a query of our own device around our own draw; its answer is read into a local
        // of the size asked for.
        unsafe {
            let gate = self.gate();
            self.ctx.Begin(differs);
            self.pass(
                &self.diff,
                (&marks.rtv, marks.size),
                [Some(a.srv.clone()), Some(b.srv.clone())],
                clip,
                &Constants::default(),
            );
            self.ctx.End(differs);
            drop(gate);
            let mut yes = windows::core::BOOL(0);
            let t = std::time::Instant::now();
            let mut tries = 0u32;
            while t.elapsed() < QUERY_LIMIT {
                // S_FALSE (not ready yet) leaves the answer alone, so the call is made raw.
                let r = (Interface::vtable(&self.ctx).GetData)(
                    Interface::as_raw(&self.ctx),
                    Interface::as_raw(differs),
                    std::ptr::from_mut(&mut yes).cast(),
                    std::mem::size_of_val(&yes) as u32,
                    0,
                );
                if r == windows::Win32::Foundation::S_OK {
                    return Ok(yes.as_bool());
                }
                r.ok()?;
                tries += 1;
                if tries < QUERY_SPINS {
                    std::thread::yield_now();
                } else {
                    // A busy graphics chip takes milliseconds: no core is burnt meanwhile.
                    std::thread::sleep(QUERY_NAP);
                }
            }
        }
        Ok(true)
    }

    /// Both axes of the blur, `step` px of the scene apart, from `from` into `to` (its second
    /// layer holds the result), inside `clip` (`to`'s px). `scene`: the scene's size, px.
    fn blur(&self, from: &Layer, to: &[Layer; 2], clip: Box4, step: f32, scene: (u32, u32)) {
        let mut c = Constants::default();
        for (from, to, along) in [
            (from, &to[0], [step / scene.0 as f32, 0.0]),
            (&to[0], &to[1], [0.0, step / scene.1 as f32]),
        ] {
            c.step = [along[0], along[1], 0.0, 0.0];
            let from = [Some(from.srv.clone()), None];
            self.pass(&self.blur_ps, (&to.rtv, to.size), from, clip, &c);
        }
    }

    /// Draws the glass of `l` into the next buffer of `chain` (`size` px) and shows it. `at`:
    /// where the chain's (0, 0) lies in the scene. `bezel`
    /// and `strength`: the lens (`optics`).
    pub(super) fn show(
        &self,
        (chain, size): (&IDXGISwapChain1, (u32, u32)),
        [scene, soft]: [&Layer; 2],
        l: &Look,
        at: (f32, f32),
        (glow, bezel, strength): (f32, f32, f32),
        pace: bool,
    ) -> Result<()> {
        let dir = light(l, glow);
        let c = Constants {
            body: [l.x, l.y, l.w, l.h],
            corner: [l.top, l.bottom, l.ear, l.power],
            optics: [l.scale, bezel, strength, 0.07],
            tint: [l.tint[0], l.tint[1], l.tint[2], l.alpha[0]],
            tone: [l.alpha[1], l.saturation, l.gain, l.softness],
            light: [dir[0], dir[1], l.rim, l.sheen],
            pointer: [l.pointer[0], l.pointer[1], glow, 0.0],
            frame: [scene.size.0 as f32, scene.size.1 as f32, at.0, at.1],
            step: [0.0; 4],
        };
        let gate = self.gate();
        let mut rtv = None;
        // SAFETY: the current back buffer of our own chain; the view is dropped before Present.
        unsafe {
            let back: ID3D11Texture2D = chain.GetBuffer(0)?;
            self.device
                .CreateRenderTargetView(&back, None, Some(&mut rtv))?;
        }
        let rtv = rtv.ok_or(windows::core::Error::from(E_POINTER))?;
        self.pass(
            &self.glass,
            (&rtv, size),
            [Some(scene.srv.clone()), Some(soft.srv.clone())],
            drawn(l, size),
            &c,
        );
        drop(rtv);
        drop(gate);
        // At once, so a moving body and its glass meet in the same refresh. What nothing else
        // paces then waits for DWM's next frame (not inside Present, which would hold up the
        // other lenses on this device).
        // SAFETY: presents our own chain; DwmFlush only waits.
        unsafe {
            chain.Present(0, DXGI_PRESENT(0)).ok()?;
            if pace {
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
        }
        Ok(())
    }

    /// One full-target triangle with `ps` into `to`, inside `clip`.
    fn pass(
        &self,
        ps: &ID3D11PixelShader,
        to: (&ID3D11RenderTargetView, (u32, u32)),
        from: [Option<ID3D11ShaderResourceView>; 2],
        clip: [i32; 4],
        c: &Constants,
    ) {
        let (rtv, (w, h)) = to;
        // SAFETY: every bound object is live for the call; the constants are copied by
        // UpdateSubresource, whose source is a local of the buffer's exact size.
        unsafe {
            let ctx = &self.ctx;
            // A texture may not be read and written at once: the old inputs go first.
            ctx.PSSetShaderResources(0, Some(&[None, None]));
            ctx.UpdateSubresource(&self.constants, 0, None, std::ptr::from_ref(c).cast(), 0, 0);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: w as f32,
                Height: h as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            ctx.RSSetScissorRects(Some(&[RECT {
                left: clip[0],
                top: clip[1],
                right: clip[2],
                bottom: clip[3],
            }]));
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.PSSetShaderResources(0, Some(&from));
            ctx.Draw(3, 0);
        }
    }
}

/// The frosted desktop of a lens.
pub(super) struct Frost {
    half: [Layer; 2],
    /// Only for a wide blur, made when one is asked for.
    quarter: Option<[Layer; 2]>,
    deep: bool,
}

impl Frost {
    /// For a scene `size` px large.
    pub(super) fn new(core: &Core, size: (u32, u32)) -> Result<Self> {
        Ok(Self {
            half: Self::pair(core, size, 2)?,
            quarter: None,
            deep: false,
        })
    }

    fn pair(core: &Core, (w, h): (u32, u32), n: u32) -> Result<[Layer; 2]> {
        let size = (w.div_ceil(n), h.div_ceil(n));
        let d = &core.device;
        Ok([layer(d, size, BGRA)?, layer(d, size, BGRA)?])
    }

    /// Blurs `scene` inside `clip` (scene px).
    pub(super) fn make(
        &mut self,
        core: &Core,
        scene: &Layer,
        clip: Box4,
        sigma: f32,
    ) -> Result<()> {
        let part = |n: i32| {
            [
                clip[0].div_euclid(n),
                clip[1].div_euclid(n),
                clip[2].div_euclid(n) + 1,
                clip[3].div_euclid(n) + 1,
            ]
        };
        let (step, wide) = blur_plan(sigma);
        if wide.is_some() && self.quarter.is_none() {
            self.quarter = Some(Self::pair(core, scene.size, 4)?);
        }
        let _gate = core.gate();
        core.blur(scene, &self.half, part(2), step, scene.size);
        self.deep = wide.is_some();
        if let (Some((n, step)), Some(q)) = (wide, &self.quarter) {
            for i in 0..n {
                let from = if i == 0 { &self.half[1] } else { &q[1] };
                core.blur(from, q, part(4), step, scene.size);
            }
        }
        Ok(())
    }

    pub(super) fn layer(&self) -> &Layer {
        match &self.quarter {
            Some(q) if self.deep => &q[1],
            _ => &self.half[1],
        }
    }
}

struct Gpu {
    chain: IDXGISwapChain1,
    differs: ID3D11Query,
    /// The desktop around the window: the one shown (`now`) and the one it is compared with.
    scenes: [Layer; 2],
    now: usize,
    /// Where the comparison draws; nobody reads it.
    marks: Layer,
    frost: Frost,
    size: (u32, u32),
    /// Last: it lets go of the textures above.
    core: Lease,
}

/// How to fill `gap` lines by repeating the one next to them, `(lines, copied so far)`: what is
/// filled already is copied again, twice as much each time. Pure.
fn doublings(gap: i32) -> impl Iterator<Item = (i32, i32)> {
    let mut n = 0;
    std::iter::from_fn(move || {
        let k = n.max(1).min(gap - n);
        (k > 0).then(|| {
            n += k;
            (k, n - k)
        })
    })
}

/// Copies `from` (a part of a captured picture, px; it may reach past its edges) to the left top
/// of `to`. False when none of it is in the picture.
pub(super) fn copy_part(core: &Core, shot: &Shot, from: Box4, to: &Layer) -> Result<bool> {
    let src = shot.texture()?;
    // SAFETY: the picture's texture lives as long as `shot`; the box is clamped to it and lands
    // inside `to`; Flush submits the copy before the picture is given back.
    unsafe {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        src.GetDesc(&mut d);
        let [x, y, ..] = from;
        let (l, t) = (x.max(0), y.max(0));
        let (r, b) = (from[2].min(d.Width as i32), from[3].min(d.Height as i32));
        if r <= l || b <= t {
            return Ok(false);
        }
        let part = |b: Box4| D3D11_BOX {
            left: b[0] as u32,
            top: b[1] as u32,
            front: 0,
            right: b[2] as u32,
            bottom: b[3] as u32,
            back: 1,
        };
        let put = |at: (i32, i32), src: &ID3D11Texture2D, b: Box4| {
            let (x, y) = (at.0 as u32, at.1 as u32);
            core.ctx
                .CopySubresourceRegion(&to.tex, 0, x, y, 0, src, 0, Some(&part(b)));
        };
        put((l - x, t - y), &src, [l, t, r, b]);
        // Past the monitor's edges there is no desktop: its last rows and columns go on there.
        // The copies inside `to` never overlap.
        let (w, h) = (from[2] - x, from[3] - y);
        let [l, t, r, b] = [l - x, t - y, r - x, b - y];
        for (k, n) in doublings(t) {
            let edge = t - n;
            put((l, edge - k), &to.tex, [l, edge, r, edge + k]);
        }
        for (k, n) in doublings(h - b) {
            let edge = b + n;
            put((l, edge), &to.tex, [l, edge - k, r, edge]);
        }
        for (k, n) in doublings(l) {
            let edge = l - n;
            put((edge - k, 0), &to.tex, [edge, 0, edge + k, h]);
        }
        for (k, n) in doublings(w - r) {
            let edge = r + n;
            put((edge, 0), &to.tex, [edge - k, 0, edge, h]);
        }
        core.ctx.Flush();
    }
    Ok(true)
}

impl Gpu {
    fn new(size: (u32, u32)) -> Result<Self> {
        let core = Core::lease(Kind::Chip)?;
        let whole = (size.0 + 2 * PAD as u32, size.1 + 2 * PAD as u32);
        let d = &core.device;
        Ok(Self {
            chain: core.chain(size)?,
            differs: core.query()?,
            scenes: [layer(d, whole, BGRA)?, layer(d, whole, BGRA)?],
            now: 0,
            marks: layer(d, whole, DXGI_FORMAT_R8_UNORM)?,
            frost: Frost::new(&core, whole)?,
            size,
            core,
        })
    }

    fn scene(&self) -> &Layer {
        &self.scenes[self.now]
    }

    /// Takes the desktop around the window at `at` into the spare scene and shows that one from
    /// now on. Whether the glass would look different inside `clip` (window px), or `anyway`;
    /// None when that desktop is not in the picture.
    fn take(
        &mut self,
        shot: &Shot,
        at: (i32, i32),
        clip: Box4,
        anyway: bool,
    ) -> Result<Option<bool>> {
        let spare = &self.scenes[1 - self.now];
        if !copy_part(&self.core, shot, around(at, self.size), spare)? {
            return Ok(None);
        }
        let clip = clip.map(|v| v + PAD);
        let new = anyway
            || self
                .core
                .differ([self.scene(), spare], (&self.marks, &self.differs), clip)?;
        self.now = 1 - self.now;
        Ok(Some(new))
    }

    fn draw(&mut self, l: &Look, glow: f32, soften: bool, pace: bool) -> Result<()> {
        if soften {
            let scene = &self.scenes[self.now];
            let (w, h) = scene.size;
            let whole = [0, 0, w as i32, h as i32];
            self.frost.make(&self.core, scene, whole, l.sigma)?;
        }
        let (bezel, strength) = optics(l.w, l.h, l.scale);
        self.core.show(
            (&self.chain, self.size),
            [self.scene(), self.frost.layer()],
            l,
            (PAD as f32, PAD as f32 + l.slide),
            (glow, bezel, strength),
            pace,
        )
    }
}

fn run(id: u32, place: &Place, shared: &Shared, still: bool) -> Result<()> {
    let t0 = std::time::Instant::now();
    let mut gpu = Gpu::new(place.size)?;
    let first = shared.mail.read();
    let mut pace = Pace::new(&gpu.core.device, first.sigma > FROSTED * first.scale);
    log!("lens: looks {pace}");
    let tap = Tap::join(&gpu.core, &place.item, pace.every())?;
    let arrived = Arc::clone(&tap.arrived);
    let mut tap = Some(tap);
    let waits = [
        shared.stop.raw(),
        arrived.raw(),
        gpu.core.lost.raw(),
        shared.dirty.raw(),
    ];
    let (mut have, mut stale, mut told) = (false, true, false);
    let mut glow = 0.0f32;
    // The blur's strength it was made for, and the window's place the scene was taken for.
    let mut soft_for = f32::NAN;
    let mut taken_at = place.at;
    let (mut frames, mut draws) = (0u32, 0u32);
    let mut easing = false;
    loop {
        let mut draw = false;
        let waiting = tap.as_ref().is_some_and(Tap::waiting);
        let timeout = if easing {
            Some(0)
        } else if waiting {
            Some(pace.wait().map_or(0, |d| d.as_millis() as u32 + 1))
        } else {
            let patience = tap.as_ref().and_then(Tap::patience);
            patience.map(|d| d.as_millis() as u32 + 1)
        };
        match wait_any(&waits, timeout) {
            WaitAny::Signaled(0) | WaitAny::Failed => break,
            WaitAny::Signaled(1) => {}
            WaitAny::Signaled(2) => return Err(DXGI_ERROR_DEVICE_REMOVED.into()),
            WaitAny::Signaled(_) => draw = have,
            WaitAny::Timeout => draw = have && easing,
        }
        let l = shared.mail.read();
        let at = unpack(shared.at.load(Ordering::Acquire));
        if let Some(t) = &mut tap {
            let clip = drawn(&l, gpu.size);
            if t.waiting() && pace.wait().is_none() {
                let began = std::time::Instant::now();
                if let Some((shot, changes)) = t.look() {
                    let near = [
                        clip[0] + at.0,
                        clip[1] + at.1,
                        clip[2] + at.0,
                        clip[3] + at.1,
                    ];
                    let anyway = !have || at != taken_at;
                    if anyway || changes.touch(around(at, gpu.size)) {
                        // Drawn only when the glass itself would look different; a change
                        // elsewhere in the window waits for the body to reach it.
                        let close = anyway || changes.touch(near);
                        if let Some(new) = gpu.take(&shot, at, clip, anyway || !close)? {
                            draw |= new && close;
                            taken_at = at;
                            (have, stale) = (true, true);
                        }
                        frames += 1;
                        if pace.looked(began) {
                            log!("lens: looks {pace}");
                            t.pace(pace.every());
                        }
                    }
                }
            } else if have && at != taken_at {
                // The window moved over a screen that did not change: the last picture again.
                if let Some(shot) = t.latest() {
                    // Wholly on another monitor for a moment: the old picture stays.
                    if gpu.take(&shot, at, clip, true)?.is_some() {
                        (draw, stale) = (true, true);
                    }
                    taken_at = at;
                }
            }
        }
        if !draw {
            continue;
        }
        glow += (l.glow - glow) * pace.glow(GLOW_RATE);
        // DWM's frames pace the easing.
        easing = (l.glow - glow).abs() > 0.004;
        if !easing {
            glow = l.glow;
        }
        gpu.draw(&l, glow, stale || soft_for != l.sigma, easing)?;
        draws += 1;
        stale = false;
        soft_for = l.sigma;
        if !told {
            told = true;
            log!("lens: first frame after {} ms", t0.elapsed().as_millis());
            if still {
                tap = None;
            }
            post_event(AppEvent::Lens(LensEvent::Ready(
                id,
                Chain(gpu.chain.clone()),
            )));
        }
    }
    log!(
        "lens: off after {} s, desktop frames {frames}, drawn {draws}",
        t0.elapsed().as_secs()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_reads_the_desktop_around_it() {
        for at in [(0, 0), (-40, 25), (1900, -3)] {
            assert_eq!(unpack(pack(at)), at);
        }
        assert_eq!(around((300, 200), (900, 600)), [236, 136, 1264, 864]);
    }

    #[test]
    fn a_gap_is_filled_without_overlapping_copies() {
        for gap in [0, 1, 2, 3, 64, 900] {
            let mut done = 0;
            for (k, n) in doublings(gap) {
                assert_eq!(n, done);
                assert!(k <= n.max(1), "reads only what is there");
                done += k;
            }
            assert_eq!(done, gap);
        }
        assert!(doublings(900).count() < 12);
        assert_eq!(doublings(-5).count(), 0);
    }

    #[test]
    fn the_mail_carries_every_field() {
        let m = Mail::new();
        let l = Look {
            x: 1.0,
            power: 2.6,
            tint: [0.1, 0.2, 0.3],
            glow: 0.5,
            ..Default::default()
        };
        m.write(&l);
        assert_eq!(m.read(), l);
        m.write(&Look { h: 9.0, ..l });
        assert_eq!(m.read().h, 9.0);
        assert_eq!(std::mem::size_of::<Constants>() % 16, 0);
    }

    #[test]
    fn a_pill_is_a_thin_lens_and_a_card_a_thick_one() {
        let (pill, a) = optics(300.0, 54.0, 1.5);
        let (card, b) = optics(630.0, 450.0, 1.5);
        assert!(
            pill * 2.0 < 54.0,
            "the two edges leave flat glass between them"
        );
        assert!(card > pill && b > a);
        assert_eq!(card, 39.0);
    }

    #[test]
    fn a_wide_blur_moves_to_a_smaller_picture() {
        let (step, wide) = blur_plan(4.0);
        assert!(wide.is_none() && (step * KERNEL_SIGMA - 4.0).abs() < 1e-3);
        for sigma in [5.5f32, 7.0, 10.5, 14.0, 21.0] {
            let (step, wide) = blur_plan(sigma);
            let (n, more) = wide.unwrap();
            assert!(step <= MAX_STEP && more <= 2.0 * MAX_STEP + 1e-3, "{sigma}");
            // Variances add up to the one asked for.
            let all = (step * KERNEL_SIGMA).powi(2) + n as f32 * (more * KERNEL_SIGMA).powi(2);
            assert!((all.sqrt() - sigma).abs() < 1e-2, "{sigma}: {}", all.sqrt());
        }
        // The Settings window's at 150 %: one run instead of three more.
        assert_eq!(blur_plan(10.5).1.unwrap().0, 1);
    }

    #[test]
    fn only_the_glass_and_its_margin_are_drawn() {
        let l = Look {
            x: 400.0,
            w: 300.0,
            h: 54.0,
            ear: 12.0,
            ..Default::default()
        };
        assert_eq!(drawn(&l, (1170, 810)), [340, 0, 760, 102]);
    }

    #[test]
    fn the_light_comes_from_above() {
        let mut l = Look {
            w: 114.0,
            scale: 1.5,
            ..Default::default()
        };
        for w in [114.0, 300.0, 630.0] {
            l.w = w;
            for p in [-500.0, 0.0, 900.0] {
                l.pointer = [p, 10.0];
                let d = light(&l, 1.0);
                assert!(d[1] < -0.3, "{w} {p}: {d:?}");
            }
        }
    }
}
