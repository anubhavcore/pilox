//! Clipboard writes for the tools (ARCHITECTURE §9.14): text (eyedropper hex) and a DIB (snip).
//! T0 only; the clipboard is opened for the duration of one call.

use windows::core::Result;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;

/// Owner of a clipboard open; closes it on drop.
struct Open;

impl Open {
    fn new(owner: HWND) -> Result<Self> {
        // SAFETY: `owner` is a live window owned by T0.
        unsafe { OpenClipboard(Some(owner))? };
        Ok(Self)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: balances the successful OpenClipboard.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Copies `bytes` into a movable global block and hands it to the clipboard.
fn put(owner: HWND, format: u32, bytes: &[u8]) -> Result<()> {
    let _open = Open::new(owner)?;
    // SAFETY: the block is allocated with the exact size, filled while locked, and either
    // owned by the clipboard after SetClipboardData succeeds or freed here when it fails.
    unsafe {
        EmptyClipboard()?;
        let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(mem));
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(mem);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(mem.0))) {
            let _ = GlobalFree(Some(mem));
            return Err(e);
        }
    }
    Ok(())
}

pub fn set_text(owner: HWND, text: &str) -> Result<()> {
    let mut bytes = Vec::with_capacity((text.len() + 1) * 2);
    for u in text.encode_utf16().chain(std::iter::once(0)) {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    put(owner, CF_UNICODETEXT, &bytes)
}

/// Packed DIB (bottom-up, 32 bpp) of a top-down BGRA image. Pure.
pub fn dib_bytes(w: u32, h: u32, top_down_bgra: &[u8]) -> Vec<u8> {
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: h as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: w * h * 4,
        ..Default::default()
    };
    let hsize = std::mem::size_of::<BITMAPINFOHEADER>();
    let mut out = Vec::with_capacity(hsize + (w * h * 4) as usize);
    // SAFETY: BITMAPINFOHEADER is plain old data; its bytes are copied as-is.
    out.extend_from_slice(unsafe {
        std::slice::from_raw_parts(&header as *const _ as *const u8, hsize)
    });
    let row = (w * 4) as usize;
    for y in (0..h as usize).rev() {
        out.extend_from_slice(&top_down_bgra[y * row..(y + 1) * row]);
    }
    out
}

pub fn set_dib(owner: HWND, w: u32, h: u32, top_down_bgra: &[u8]) -> Result<()> {
    if top_down_bgra.len() < (w * h * 4) as usize {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    put(owner, CF_DIB, &dib_bytes(w, h, top_down_bgra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_is_bottom_up_after_the_header() {
        // 1 x 2 image: top row red, bottom row blue (BGRA).
        let px = [0, 0, 255, 255, 255, 0, 0, 255];
        let d = dib_bytes(1, 2, &px);
        let h = std::mem::size_of::<BITMAPINFOHEADER>();
        assert_eq!(d.len(), h + 8);
        assert_eq!(&d[h..h + 4], &[255, 0, 0, 255], "bottom row first");
        assert_eq!(&d[h + 4..], &[0, 0, 255, 255]);
    }
}
