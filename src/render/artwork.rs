//! Album artwork and source-app badge surfaces: the only bitmaps in the process, and the reason
//! a graphics device exists at all. The WARP D3D11 device is created on T2 for the first media
//! session with an image and then kept: re-creating it per session leaks inside the WARP runtime
//! (measured, see worker.rs). Warm tier (ARCHITECTURE §4): the composition graphics device, the
//! 96 px artwork surface and the badge surface live on T0 only while a session shows an image;
//! after they are dropped T2 trims the working set. Keeping the composition device as well was
//! measured at +2.5 MB private, so it is not kept. A hardware device would load the GPU driver
//! (about 70 MB measured in Phase 2), so WARP is the only option.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::{Interface, Result};
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11Multithread, ID3D11Texture2D, D3D11_BOX,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice3, IDXGISurface};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorInterop,
};
use windows::UI::Composition::{CompositionDrawingSurface, CompositionGraphicsDevice, Compositor};

/// Thumbnail slots (clipboard page plus shelf page; ARCHITECTURE §4 rule 3).
pub const MAX_SLOTS: usize = 16;
/// Edge of the decoded artwork, px (ARCHITECTURE §4: decoded to 96 px max).
pub const ART_PX: u32 = 96;
/// Badge edge at 100 % scale, DIP (UI_SPEC §4).
const BADGE_DIP: f32 = 20.0;
/// Badge edge in physical pixels for the current scale; T0 writes it on every layout, T2 reads
/// it when it decodes the source app's icon, so the icon is decoded at display size.
static BADGE_PX: AtomicU32 = AtomicU32::new(30);

pub fn set_badge_scale(scale: f32) {
    let px = (BADGE_DIP * scale).round().clamp(16.0, 64.0) as u32;
    BADGE_PX.store(px, Ordering::Relaxed);
}

pub fn badge_px() -> u32 {
    BADGE_PX.load(Ordering::Relaxed)
}

/// A WARP device created on T2 and handed to T0.
pub struct SendDevice(ID3D11Device);

// SAFETY: ID3D11Device is free-threaded (D3D11 device methods may be called from any thread);
// the device is also multithread-protected below before it leaves T2.
unsafe impl Send for SendDevice {}

impl SendDevice {
    /// Another reference to the same device (T2 keeps one, T0 gets one per session).
    pub fn share(&self) -> SendDevice {
        SendDevice(self.0.clone())
    }
}

/// Creates the WARP device with BGRA support (needed by composition). Blocking: T2 only.
pub fn create_device() -> Result<SendDevice> {
    let mut device = None;
    // SAFETY: out-pointer is a live local; no adapter, software module or feature-level list.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    let device = device.ok_or(windows::core::Error::from(
        windows::Win32::Foundation::E_POINTER,
    ))?;
    // The compositor uses the device from its own threads while T0 uploads pixels.
    let mt: ID3D11Multithread = device.cast()?;
    // SAFETY: plain flag on a live device.
    unsafe {
        let _ = mt.SetMultithreadProtected(true);
    }
    Ok(SendDevice(device))
}

/// Gives back what the kept WARP device still holds once T0 has dropped every surface built on
/// it: unbinds all state, submits pending work, then asks DXGI to trim the device's internal
/// allocations (IDXGIDevice3::Trim requires the ClearState first). T2 only.
pub fn trim_device(device: &SendDevice) -> Result<()> {
    let dxgi: IDXGIDevice3 = device.0.cast()?;
    // SAFETY: plain calls on a live device; nothing else uses its immediate context now (T0
    // released the surfaces before posting this job, and uploads happen only while they exist).
    unsafe {
        let context = device.0.GetImmediateContext()?;
        context.ClearState();
        context.Flush();
        dxgi.Trim();
    }
    Ok(())
}

/// The composition graphics device on the shared WARP device, with the artwork and badge
/// surfaces (each created on its first upload). Warm: the surfaces go when the session ends;
/// the graphics device is then parked by the app and reused. Field order is drop order.
pub struct Artwork {
    /// Clipboard and shelf thumbnails of the visible page, by slot (at most
    /// `app::data::THUMB_SLOTS`, each with its pixel size).
    slots: Vec<Option<(CompositionDrawingSurface, u32)>>,
    surface: Option<CompositionDrawingSurface>,
    /// Replaced when the badge size changes (DPI).
    badge: Option<(CompositionDrawingSurface, u32)>,
    /// The photo frame widget's picture, decoded to the frame's pixel size.
    photo: Option<(CompositionDrawingSurface, u32)>,
    graphics: CompositionGraphicsDevice,
    device: ID3D11Device,
}

impl Artwork {
    pub fn new(compositor: &Compositor, device: SendDevice) -> Result<Self> {
        let interop: ICompositorInterop = compositor.cast()?;
        // SAFETY: the device is a live D3D11 device with BGRA support.
        let graphics = unsafe { interop.CreateGraphicsDevice(&device.0)? };
        Ok(Self {
            slots: Vec::new(),
            surface: None,
            badge: None,
            photo: None,
            graphics,
            device: device.0,
        })
    }

    /// Copies `ART_PX` x `ART_PX` premultiplied BGRA pixels into the artwork surface (created
    /// on first use) and returns it.
    pub fn upload(&mut self, pixels: &[u8]) -> Result<&CompositionDrawingSurface> {
        if self.surface.is_none() {
            self.surface = Some(square_surface(&self.graphics, ART_PX)?);
        }
        let Some(surface) = self.surface.as_ref() else {
            return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
        };
        self.upload_to(surface, ART_PX, ART_PX, pixels)?;
        Ok(surface)
    }

    /// Copies a `px` x `px` badge into the badge surface (created or resized as needed) and
    /// returns it.
    pub fn upload_badge(&mut self, px: u32, pixels: &[u8]) -> Result<&CompositionDrawingSurface> {
        if self.badge.as_ref().is_none_or(|(_, p)| *p != px) {
            self.badge = Some((square_surface(&self.graphics, px)?, px));
        }
        let Some((surface, _)) = self.badge.as_ref() else {
            return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
        };
        self.upload_to(surface, px, px, pixels)?;
        Ok(surface)
    }

    /// Copies a `px` x `px` picture into the photo frame's surface (created or resized).
    pub fn upload_photo(&mut self, px: u32, pixels: &[u8]) -> Result<&CompositionDrawingSurface> {
        if self.photo.as_ref().is_none_or(|(_, p)| *p != px) {
            self.photo = Some((square_surface(&self.graphics, px)?, px));
        }
        let Some((surface, _)) = self.photo.as_ref() else {
            return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
        };
        self.upload_to(surface, px, px, pixels)?;
        Ok(surface)
    }

    /// A new `px` x `px` surface holding `pixels`, owned by the caller (Mochi's faces): it lives
    /// on this graphics device, so the app keeps the device while the caller holds it.
    pub fn new_surface(&self, px: u32, pixels: &[u8]) -> Result<CompositionDrawingSurface> {
        let surface = square_surface(&self.graphics, px)?;
        self.upload_to(&surface, px, px, pixels)?;
        Ok(surface)
    }

    /// Drops the artwork and badge surfaces only (the session ended while thumbnails, the photo
    /// frame or Mochi keep the device).
    pub fn release_media(&mut self) {
        self.surface = None;
        self.badge = None;
    }

    /// The artwork surface, while it exists (the desktop Now Playing card shares it).
    pub fn media_surface(&self) -> Option<&CompositionDrawingSurface> {
        self.surface.as_ref()
    }

    /// The photo frame was unpinned.
    pub fn clear_photo(&mut self) {
        self.photo = None;
    }

    /// Copies a `px` x `px` thumbnail into slot `slot` (created or resized as needed).
    pub fn upload_slot(
        &mut self,
        slot: usize,
        px: u32,
        pixels: &[u8],
    ) -> Result<&CompositionDrawingSurface> {
        if slot >= MAX_SLOTS {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        if self.slots.len() <= slot {
            self.slots.resize_with(slot + 1, || None);
        }
        if self.slots[slot].as_ref().is_none_or(|(_, p)| *p != px) {
            self.slots[slot] = Some((square_surface(&self.graphics, px)?, px));
        }
        let Some((surface, _)) = self.slots[slot].as_ref() else {
            return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
        };
        self.upload_to(surface, px, px, pixels)?;
        Ok(surface)
    }

    /// Drops every surface and keeps the graphics device (`App::artwork_parked`), trimmed so its
    /// internal surface allocations go back too.
    pub fn release_surfaces(&mut self) {
        self.slots = Vec::new();
        self.surface = None;
        self.badge = None;
        self.photo = None;
        if let Err(e) = self.graphics.Trim() {
            crate::log!("artwork: graphics device trim failed {:?}", e.code());
        }
    }

    /// Drops every thumbnail surface (collapse trim).
    pub fn clear_slots(&mut self) {
        self.slots = Vec::new();
    }

    fn upload_to(
        &self,
        surface: &CompositionDrawingSurface,
        px: u32,
        py: u32,
        pixels: &[u8],
    ) -> Result<()> {
        let n = (px * py * 4) as usize;
        if pixels.len() < n {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        // SAFETY: BeginDraw/EndDraw are paired on every path after a successful BeginDraw; the
        // box lies inside the surface's update rectangle at the returned offset, and `pixels`
        // holds the full px x py image at a px * 4 byte pitch.
        unsafe {
            let dxgi: IDXGISurface = interop.BeginDraw(None, &mut offset)?;
            let result = (|| -> Result<()> {
                let texture: ID3D11Texture2D = dxgi.cast()?;
                let context = self.device.GetImmediateContext()?;
                let b = D3D11_BOX {
                    left: offset.x as u32,
                    top: offset.y as u32,
                    front: 0,
                    right: offset.x as u32 + px,
                    bottom: offset.y as u32 + py,
                    back: 1,
                };
                context.UpdateSubresource(
                    &texture,
                    0,
                    Some(&b),
                    pixels.as_ptr() as *const _,
                    px * 4,
                    0,
                );
                Ok(())
            })();
            let end = interop.EndDraw();
            result.and(end)
        }
    }
}

fn square_surface(
    graphics: &CompositionGraphicsDevice,
    px: u32,
) -> Result<CompositionDrawingSurface> {
    graphics.CreateDrawingSurface(
        Size {
            Width: px as f32,
            Height: px as f32,
        },
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        DirectXAlphaMode::Premultiplied,
    )
}
