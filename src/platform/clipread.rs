//! Clipboard history input (ARCHITECTURE §9.5): the format listener on the proxy window, the
//! quick read of one clipboard change on T0 (text, file list or bitmap; nothing is decoded or
//! written here), the password-manager exclusion formats, and the writes that copy an entry
//! back. Contents are never logged.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardOwner, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
/// Longest text stored, UTF-16 units (a larger copy is skipped, not truncated: a cut-off
/// entry would paste back wrong).
pub const MAX_TEXT_UNITS: usize = 1 << 20;
/// Most files in one CF_HDROP entry.
pub const MAX_FILES: usize = 256;
/// Largest bitmap edge and byte size read.
pub const MAX_IMAGE_EDGE: u32 = 8192;
const MAX_DIB_BYTES: usize = 160 * 1024 * 1024;

/// AddClipboardFormatListener on the proxy; removed on drop.
pub struct Listener {
    /// The proxy window, owned by the app; the app drops this listener before its windows.
    hwnd: HWND,
}

impl Listener {
    pub fn add(hwnd: HWND) -> Result<Self> {
        // SAFETY: `hwnd` is the live proxy window owned by T0.
        unsafe { AddClipboardFormatListener(hwnd)? };
        Ok(Self { hwnd })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: balances the successful AddClipboardFormatListener on the same window.
        unsafe {
            let _ = RemoveClipboardFormatListener(self.hwnd);
        }
    }
}

/// One clipboard change, as read on T0.
#[derive(Debug, PartialEq)]
pub enum Capture {
    Text(String),
    Files(Vec<String>),
    /// A packed DIB (header, optional masks, pixels) exactly as the clipboard holds it.
    Dib(Vec<u8>),
}

#[derive(Debug, PartialEq)]
pub enum Read {
    /// Marked by the source as not for history (password managers).
    Excluded,
    /// Pilox itself put it there (a copy-back).
    Own,
    /// Nothing Pilox keeps (another format or too large).
    Nothing,
    /// Another process had the clipboard open (another clipboard reader reacting to the same
    /// change); the caller retries shortly.
    Busy,
    Capture(Capture),
}

struct Open;

impl Open {
    fn new(owner: HWND) -> Result<Self> {
        // SAFETY: `owner` is a live window of the calling thread.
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

fn format(name: PCWSTR) -> u32 {
    // SAFETY: constant NUL-terminated name.
    unsafe { RegisterClipboardFormatW(name) }
}

fn available(f: u32) -> bool {
    // SAFETY: plain query.
    f != 0 && unsafe { IsClipboardFormatAvailable(f).is_ok() }
}

/// Copies the bytes of clipboard data in format `f` (the clipboard must be open).
fn bytes_of(f: u32, max: usize) -> Option<Vec<u8>> {
    // SAFETY: the handle belongs to the open clipboard and is only read while locked; the
    // copy never exceeds GlobalSize.
    unsafe {
        let h = GetClipboardData(f).ok()?;
        let mem = HGLOBAL(h.0);
        let n = GlobalSize(mem);
        if n == 0 || n > max {
            return None;
        }
        let p = GlobalLock(mem) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, n).to_vec();
        let _ = GlobalUnlock(mem);
        Some(v)
    }
}

/// The exclusion rule (ARCHITECTURE §9.5). Pure: `exclude` = ExcludeClipboardContentFrom
/// MonitorProcessing or "Clipboard Viewer Ignore" present; `history` = the DWORD of
/// CanIncludeInClipboardHistory when present.
pub fn excluded(exclude: bool, history: Option<u32>) -> bool {
    exclude || history == Some(0)
}

/// Whether the open clipboard's source marked it private (`excluded`).
fn marked_private() -> bool {
    let exclude = available(format(w!("ExcludeClipboardContentFromMonitorProcessing")))
        || available(format(w!("Clipboard Viewer Ignore")));
    let hist_f = format(w!("CanIncludeInClipboardHistory"));
    let history = if available(hist_f) {
        bytes_of(hist_f, 64)
            .filter(|b| b.len() >= 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    } else {
        None
    };
    excluded(exclude, history)
}

/// Reads the current clipboard quickly (T0, on WM_CLIPBOARDUPDATE).
pub fn read(owner: HWND) -> Read {
    // SAFETY: plain query.
    if unsafe { GetClipboardOwner() }.is_ok_and(|o| o == owner) {
        return Read::Own;
    }
    let Ok(_open) = Open::new(owner) else {
        return Read::Busy;
    };
    if marked_private() {
        return Read::Excluded;
    }
    if available(CF_HDROP) {
        if let Some(files) = bytes_of(CF_HDROP, 4 * 1024 * 1024).and_then(|b| parse_hdrop(&b)) {
            return Read::Capture(Capture::Files(files));
        }
    }
    if available(CF_UNICODETEXT) {
        return match bytes_of(CF_UNICODETEXT, (MAX_TEXT_UNITS + 1) * 2).map(|b| utf16_text(&b)) {
            Some(t) if !t.trim().is_empty() => Read::Capture(Capture::Text(t)),
            _ => Read::Nothing,
        };
    }
    for f in [CF_DIBV5, CF_DIB] {
        if available(f) {
            if let Some(dib) = bytes_of(f, MAX_DIB_BYTES) {
                if dib_info(&dib).is_some() {
                    return Read::Capture(Capture::Dib(dib));
                }
            }
        }
    }
    Read::Nothing
}

/// The clipboard's text as Pilox Remote's Pull takes it.
#[derive(Debug, PartialEq)]
pub enum TextRead {
    Text(String),
    /// The source marked it private (password managers): never handed out.
    Private,
    /// No text (files, an image, or nothing).
    NoText,
    /// Over `MAX_TEXT_UNITS`.
    TooLarge,
    /// Another process has the clipboard open.
    Busy,
}

/// The clipboard's text whoever put it there, Pilox included (T0, on a phone's Pull). The
/// history's privacy rule applies: marked content is never read.
pub fn read_text(owner: HWND) -> TextRead {
    text(owner, true)
}

/// The clipboard's text for a Ctrl+V into one of Pilox's own fields. What a password manager
/// marks as private is not for programs that watch the clipboard; here its owner pastes it.
pub fn paste_text(owner: HWND) -> TextRead {
    text(owner, false)
}

fn text(owner: HWND, private_stays: bool) -> TextRead {
    let Ok(_open) = Open::new(owner) else {
        return TextRead::Busy;
    };
    if private_stays && marked_private() {
        return TextRead::Private;
    }
    if !available(CF_UNICODETEXT) {
        return TextRead::NoText;
    }
    match bytes_of(CF_UNICODETEXT, (MAX_TEXT_UNITS + 1) * 2) {
        Some(b) => TextRead::Text(utf16_text(&b)),
        None => TextRead::TooLarge,
    }
}

/// UTF-16LE bytes up to the first NUL. Pure.
pub fn utf16_text(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|u| *u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// DROPFILES (20-byte header) followed by NUL-separated wide paths. Pure.
pub fn parse_hdrop(b: &[u8]) -> Option<Vec<String>> {
    if b.len() < 20 {
        return None;
    }
    let off = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
    let wide = u32::from_le_bytes([b[16], b[17], b[18], b[19]]) != 0;
    if !wide || off < 20 || off >= b.len() {
        return None;
    }
    let units: Vec<u16> = b[off..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let files: Vec<String> = units
        .split(|u| *u == 0)
        .take_while(|s| !s.is_empty())
        .take(MAX_FILES)
        .map(String::from_utf16_lossy)
        .collect();
    (!files.is_empty()).then_some(files)
}

/// DROPFILES bytes for `paths` (wide). Pure.
pub fn hdrop_bytes(paths: &[String]) -> Vec<u8> {
    let mut b = Vec::with_capacity(20 + paths.iter().map(|p| p.len() * 2 + 2).sum::<usize>() + 2);
    b.extend_from_slice(&20u32.to_le_bytes());
    b.extend_from_slice(&[0; 12]);
    b.extend_from_slice(&1u32.to_le_bytes());
    for p in paths {
        for u in p.encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b.extend_from_slice(&[0, 0]);
    }
    b.extend_from_slice(&[0, 0]);
    b
}

/// Geometry of a packed DIB this module can convert: (width, height, top_down, bits, pixel
/// offset). 32 bpp (BI_RGB or BI_BITFIELDS) and 24 bpp BI_RGB. Pure.
pub fn dib_info(b: &[u8]) -> Option<(u32, u32, bool, u16, usize)> {
    if b.len() < 40 {
        return None;
    }
    let rd32 = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let header = rd32(0) as usize;
    let w = rd32(4) as i32;
    let h = rd32(8) as i32;
    let bits = u16::from_le_bytes([b[14], b[15]]);
    let compression = rd32(16);
    let used = rd32(32) as usize;
    if header < 40 || w <= 0 || h == 0 || w as u32 > MAX_IMAGE_EDGE {
        return None;
    }
    let (hh, top_down) = if h < 0 {
        (h.unsigned_abs(), true)
    } else {
        (h as u32, false)
    };
    if hh > MAX_IMAGE_EDGE {
        return None;
    }
    let masks = match (compression, header) {
        (0, _) => 0,
        // BI_BITFIELDS with a 40-byte header: three masks follow it.
        (3, 40) => 12,
        (3, _) => 0,
        _ => return None,
    };
    if !(bits == 32 || bits == 24 && compression == 0) {
        return None;
    }
    let palette = used * 4;
    let offset = header + masks + palette;
    let stride = (w as usize * bits as usize).div_ceil(32) * 4;
    if b.len() < offset + stride * hh as usize {
        return None;
    }
    Some((w as u32, hh, top_down, bits, offset))
}

/// Top-down straight BGRA of a packed DIB; images without any alpha become opaque. Pure.
pub fn dib_to_bgra(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, top_down, bits, offset) = dib_info(b)?;
    let (wu, hu) = (w as usize, h as usize);
    let stride = (wu * bits as usize).div_ceil(32) * 4;
    let mut out = vec![0u8; wu * hu * 4];
    let mut any_alpha = false;
    for y in 0..hu {
        let src_y = if top_down { y } else { hu - 1 - y };
        let row = &b[offset + src_y * stride..offset + src_y * stride + stride];
        let dst = &mut out[y * wu * 4..(y + 1) * wu * 4];
        for x in 0..wu {
            let (bl, g, r, a) = if bits == 32 {
                (row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3])
            } else {
                (row[x * 3], row[x * 3 + 1], row[x * 3 + 2], 255)
            };
            any_alpha |= a != 0;
            dst[x * 4..x * 4 + 4].copy_from_slice(&[bl, g, r, a]);
        }
    }
    if !any_alpha {
        for p in out.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
    }
    Some((w, h, out))
}

/// Puts one format on the clipboard (copy-back), as the proxy window.
fn put(owner: HWND, format: u32, bytes: &[u8]) -> Result<()> {
    let _open = Open::new(owner)?;
    // SAFETY: the block is allocated with the exact size, filled while locked, and either
    // owned by the clipboard after SetClipboardData succeeds or freed here when it fails.
    unsafe {
        EmptyClipboard()?;
        let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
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

/// Gives the focus back to `window` (raw HWND) and sends Ctrl+V to it: Enter in the clipboard
/// search pastes the chosen entry where the user was typing. Only on that key press.
pub fn paste_into(window: isize) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        VIRTUAL_KEY, VK_CONTROL,
    };
    if window == 0 {
        return;
    }
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let v = VIRTUAL_KEY(u16::from(b'V'));
    let inputs = [
        key(VK_CONTROL, false),
        key(v, false),
        key(v, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: a window value from GetForegroundWindow; SendInput reads the local array.
    unsafe {
        let _ =
            windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(HWND(window as *mut _));
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn put_files(owner: HWND, paths: &[String]) -> Result<()> {
    put(owner, CF_HDROP, &hdrop_bytes(paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusion_formats_are_honoured() {
        assert!(excluded(true, None));
        assert!(excluded(false, Some(0)));
        assert!(!excluded(false, Some(1)));
        assert!(!excluded(false, None));
    }

    #[test]
    fn hdrop_round_trip() {
        let paths = vec!["C:\\a b\\c.txt".to_string(), "D:\\é.png".to_string()];
        assert_eq!(parse_hdrop(&hdrop_bytes(&paths)), Some(paths));
        assert_eq!(parse_hdrop(&[0; 8]), None);
        assert_eq!(parse_hdrop(&hdrop_bytes(&[])), None);
    }

    #[test]
    fn utf16_stops_at_nul() {
        let b = [b'h', 0, b'i', 0, 0, 0, b'x', 0];
        assert_eq!(utf16_text(&b), "hi");
    }

    fn dib(w: i32, h: i32, bits: u16, pixels: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [40u32, w as u32, h as u32] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        b.extend_from_slice(&[0; 24]);
        b.extend_from_slice(pixels);
        b
    }

    #[test]
    fn dibs_become_top_down_bgra() {
        // 1 x 2, bottom-up, 32 bpp without alpha: rows swap and alpha becomes opaque.
        let d = dib(1, 2, 32, &[1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(
            dib_to_bgra(&d),
            Some((1, 2, vec![4, 5, 6, 255, 1, 2, 3, 255]))
        );
        // Top-down with alpha: unchanged.
        let d = dib(1, -1, 32, &[1, 2, 3, 128]);
        assert_eq!(dib_to_bgra(&d), Some((1, 1, vec![1, 2, 3, 128])));
        // 24 bpp rows are padded to 4 bytes.
        let d = dib(1, 1, 24, &[7, 8, 9, 0]);
        assert_eq!(dib_to_bgra(&d), Some((1, 1, vec![7, 8, 9, 255])));
        // Truncated or unsupported.
        assert_eq!(dib_to_bgra(&dib(2, 2, 32, &[0; 8])), None);
        assert_eq!(dib_to_bgra(&dib(1, 1, 8, &[0; 4])), None);
        assert_eq!(dib_to_bgra(&dib(0, 1, 32, &[0; 4])), None);
    }
}
