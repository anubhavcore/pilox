//! Cold-tier tool overlays (ARCHITECTURE §9.14): region snip and eyedropper. On the hotkey the
//! virtual screen is copied once into a DIB section, a topmost popup covering it shows that
//! frozen copy, and the pointer picks a rectangle (snip) or a pixel (eyedropper, with a
//! magnifier). The window, its class, both memory DCs and both bitmaps exist only between the
//! hotkey and completion; nothing here runs at idle. The window procedure touches only the
//! overlay's own state (never app state) and reports completion through a `fn` sink once.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, BeginPaint, BitBlt, CreateCompatibleDC, CreateDCW, CreateDIBSection,
    CreateSolidBrush, DeleteDC, DeleteObject, EndPaint, FillRect, FrameRect, InvalidateRect,
    SelectObject, SetStretchBltMode, StretchBlt, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, CAPTUREBLT, COLORONCOLOR, DIB_RGB_COLORS, HBITMAP, HBRUSH, HDC, HGDIOBJ,
    PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, GetWindowLongPtrW,
    LoadCursorW, RegisterClassExW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    UnregisterClassW, CS_OWNDC, GWLP_USERDATA, IDC_CROSS, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, WM_ACTIVATE, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const CLASS: PCWSTR = w!("PiloxTool");
/// Largest virtual screen accepted (pixels per side); beyond this the snapshot is refused.
const MAX_SIDE: i32 = 16384;
/// Smallest snip, px per side; anything smaller is a click, not a selection.
const MIN_SNIP: i32 = 4;
/// Magnifier: source pixels per side and zoom.
const MAG_SRC: i32 = 11;
const MAG_ZOOM: i32 = 12;
const MAG_LABEL: i32 = 22;
const MAG_OFFSET: i32 = 24;
/// Dimming of the area outside the snip selection (0..=255).
const DIM_ALPHA: u8 = 110;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Snip,
    Eyedropper,
}

pub enum ToolResult {
    /// Top-down BGRA, alpha 255.
    Snip {
        w: u32,
        h: u32,
        pixels: Vec<u8>,
    },
    /// 0xRRGGBB.
    Colour(u32),
    Cancelled,
}

impl std::fmt::Debug for ToolResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ToolResult::Snip { w, h, .. } => write!(f, "Snip {w}x{h}"),
            ToolResult::Colour(c) => write!(f, "Colour #{c:06X}"),
            ToolResult::Cancelled => f.write_str("Cancelled"),
        }
    }
}

pub type ToolSink = fn(ToolResult);

/// What a pointer or key message means to an open overlay; `--demo` fires the same intents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayIntent {
    Move((i32, i32)),
    Press((i32, i32)),
    Release((i32, i32)),
    Cancel,
}

/// Translates an overlay window message into an intent (None: not input, or ignored). Pure.
pub fn intent(msg: u32, wp: usize, lp: isize) -> Option<OverlayIntent> {
    let p = point(LPARAM(lp));
    match msg {
        WM_MOUSEMOVE => Some(OverlayIntent::Move(p)),
        WM_LBUTTONDOWN => Some(OverlayIntent::Press(p)),
        WM_LBUTTONUP => Some(OverlayIntent::Release(p)),
        WM_RBUTTONUP => Some(OverlayIntent::Cancel),
        WM_KEYDOWN if wp == usize::from(VK_ESCAPE.0) => Some(OverlayIntent::Cancel),
        // Another window took the foreground: the tool ends rather than linger.
        WM_ACTIVATE if wp & 0xFFFF == 0 => Some(OverlayIntent::Cancel),
        _ => None,
    }
}

/// Normalised rectangle between two points, clamped to `w` x `h`. Pure.
pub fn selection(a: (i32, i32), b: (i32, i32), w: i32, h: i32) -> RECT {
    RECT {
        left: a.0.min(b.0).clamp(0, w),
        top: a.1.min(b.1).clamp(0, h),
        right: a.0.max(b.0).clamp(0, w),
        bottom: a.1.max(b.1).clamp(0, h),
    }
}

/// "#RRGGBB". Pure.
pub fn hex(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0xFF_FFFF)
}

/// Magnifier box for a pointer at `p` inside a `w` x `h` overlay: offset down-right of the
/// pointer, flipped to the other side near an edge. Pure.
pub fn magnifier_rect(p: (i32, i32), w: i32, h: i32) -> RECT {
    let side = MAG_SRC * MAG_ZOOM;
    let total_h = side + MAG_LABEL;
    let mut x = p.0 + MAG_OFFSET;
    let mut y = p.1 + MAG_OFFSET;
    if x + side > w {
        x = p.0 - MAG_OFFSET - side;
    }
    if y + total_h > h {
        y = p.1 - MAG_OFFSET - total_h;
    }
    RECT {
        left: x,
        top: y,
        right: x + side,
        bottom: y + total_h,
    }
}

/// A DIB section selected into its own memory DC; both released on drop.
struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

/// A display DC created for the snapshot and deleted on drop. Memory DCs are made compatible
/// with it rather than with NULL: `CreateCompatibleDC(NULL)` leaves a cached screen DC in the
/// process for good (measured: one GDI object per process after the first tool).
struct DisplayDc(HDC);

impl Drop for DisplayDc {
    fn drop(&mut self) {
        // SAFETY: the DC came from CreateDCW and is deleted once.
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

impl Dib {
    fn new(display: &DisplayDc, w: i32, h: i32) -> Result<Self> {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: a memory DC and a DIB section created here and owned by the returned value;
        // `bits` receives the section's pixel pointer, valid until the bitmap is deleted.
        unsafe {
            let dc = CreateCompatibleDC(Some(display.0));
            let bmp = match CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e);
                }
            };
            let old = SelectObject(dc, bmp.into());
            Ok(Self {
                dc,
                bmp,
                old,
                bits: bits as *mut u8,
                w,
                h,
            })
        }
    }

    fn pixel(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return 0;
        }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        // SAFETY: (x, y) is inside the w x h top-down 32 bpp section.
        let p = unsafe { std::slice::from_raw_parts(self.bits.add(i), 3) };
        (u32::from(p[2]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[0])
    }

    fn copy(&self, r: &RECT) -> Vec<u8> {
        let (w, h) = ((r.right - r.left) as usize, (r.bottom - r.top) as usize);
        let mut out = Vec::with_capacity(w * h * 4);
        for y in r.top..r.bottom {
            let start = (y as usize * self.w as usize + r.left as usize) * 4;
            // SAFETY: the rectangle is clamped to the section, so the row slice is in bounds.
            let row = unsafe { std::slice::from_raw_parts(self.bits.add(start), w * 4) };
            out.extend_from_slice(row);
        }
        for a in out.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
        out
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: restores the DC's original bitmap, then deletes the section and the DC once.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Everything the window procedure reads; owned by `Overlay`, referenced from GWLP_USERDATA.
struct State {
    kind: ToolKind,
    snap: Dib,
    /// 1 x 1 black pixel blended over the area outside the selection.
    dim: Dib,
    frame: HBRUSH,
    anchor: Option<(i32, i32)>,
    cursor: (i32, i32),
    sink: ToolSink,
    finished: bool,
}

impl State {
    fn finish(&mut self, r: ToolResult) {
        if !self.finished {
            self.finished = true;
            (self.sink)(r);
        }
    }

    fn sel(&self) -> Option<RECT> {
        self.anchor
            .map(|a| selection(a, self.cursor, self.snap.w, self.snap.h))
    }

    fn complete_snip(&mut self, r: RECT) {
        if r.right - r.left < MIN_SNIP || r.bottom - r.top < MIN_SNIP {
            self.finish(ToolResult::Cancelled);
            return;
        }
        let pixels = self.snap.copy(&r);
        self.finish(ToolResult::Snip {
            w: (r.right - r.left) as u32,
            h: (r.bottom - r.top) as u32,
            pixels,
        });
    }

    fn complete_pick(&mut self, p: (i32, i32)) {
        let c = self.snap.pixel(p.0, p.1);
        self.finish(ToolResult::Colour(c));
    }

    /// Applies one intent; returns the areas to repaint.
    fn apply(&mut self, i: OverlayIntent) -> [Option<RECT>; 2] {
        match i {
            OverlayIntent::Move(p) => {
                let before = dirty(self);
                self.cursor = p;
                return [before, dirty(self)];
            }
            OverlayIntent::Press(p) => {
                self.cursor = p;
                match self.kind {
                    ToolKind::Snip => self.anchor = Some(p),
                    ToolKind::Eyedropper => self.complete_pick(p),
                }
            }
            OverlayIntent::Release(p) => {
                self.cursor = p;
                if let Some(r) = self.sel() {
                    self.complete_snip(r);
                }
            }
            OverlayIntent::Cancel => self.finish(ToolResult::Cancelled),
        }
        [None, None]
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // SAFETY: the brush was created by CreateSolidBrush for this state and is deleted once.
        unsafe {
            let _ = DeleteObject(self.frame.into());
        }
    }
}

/// A live overlay. Dropping it destroys the window, the class and every GDI object.
pub struct Overlay {
    /// Owned: destroyed in Drop before `state` is freed.
    hwnd: HWND,
    instance: HINSTANCE,
    state: Box<State>,
}

impl Overlay {
    /// Snapshots the virtual screen and shows the overlay over it.
    pub fn open(kind: ToolKind, sink: ToolSink) -> Result<Self> {
        // SAFETY: plain metric queries.
        let (x0, y0, w, h) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        if w <= 0 || h <= 0 || w > MAX_SIDE || h > MAX_SIDE {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        // SAFETY: a display DC owned by `DisplayDc` (deleted when this function returns; not
        // GetDC, whose cached screen DC would outlive the tool); the copy targets our section.
        let display = unsafe {
            DisplayDc(CreateDCW(
                w!("DISPLAY"),
                PCWSTR::null(),
                PCWSTR::null(),
                None,
            ))
        };
        if display.0.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        let snap = Dib::new(&display, w, h)?;
        let dim = Dib::new(&display, 1, 1)?;
        // SAFETY: both DCs are live for the call.
        unsafe {
            BitBlt(
                snap.dc,
                0,
                0,
                w,
                h,
                Some(display.0),
                x0,
                y0,
                SRCCOPY | CAPTUREBLT,
            )?;
        }
        drop(display);
        Self::show(kind, (x0, y0), snap, dim, sink)
    }

    /// Shows the overlay over an already captured frame (top-down BGRA, `w` x `h`) whose
    /// top-left is at `origin` in virtual-screen pixels. The pixels are copied into the
    /// overlay's own section, so the caller can free its buffer at once.
    pub fn open_frame(
        kind: ToolKind,
        origin: (i32, i32),
        size: (i32, i32),
        pixels: &[u8],
        sink: ToolSink,
    ) -> Result<Self> {
        let (w, h) = size;
        if w <= 0 || h <= 0 || w > MAX_SIDE || h > MAX_SIDE || pixels.len() != (w * h * 4) as usize
        {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        // SAFETY: a display DC owned by `DisplayDc`, deleted when this function returns.
        let display = unsafe {
            DisplayDc(CreateDCW(
                w!("DISPLAY"),
                PCWSTR::null(),
                PCWSTR::null(),
                None,
            ))
        };
        if display.0.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        let snap = Dib::new(&display, w, h)?;
        let dim = Dib::new(&display, 1, 1)?;
        drop(display);
        // SAFETY: the section is w x h x 4 bytes, the same length as `pixels` (checked above).
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), snap.bits, pixels.len());
        }
        Self::show(kind, origin, snap, dim, sink)
    }

    fn show(
        kind: ToolKind,
        origin: (i32, i32),
        snap: Dib,
        dim: Dib,
        sink: ToolSink,
    ) -> Result<Self> {
        let (x0, y0) = origin;
        let (w, h) = (snap.w, snap.h);
        // SAFETY: a solid brush owned by `State` (deleted in its Drop).
        let frame = unsafe { CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00FF_FFFF)) };
        let mut state = Box::new(State {
            kind,
            snap,
            dim,
            frame,
            anchor: None,
            cursor: (w / 2, h / 2),
            sink,
            finished: false,
        });
        // SAFETY: registers the class (undone in Drop) and creates the popup; the state pointer
        // stored in GWLP_USERDATA stays valid until DestroyWindow in Drop, which runs before the
        // Box is freed.
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            // CS_OWNDC: painting uses the window's own DC, destroyed with the window, instead
            // of a cached DC that would outlive the tool. The class cursor is the crosshair.
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_OWNDC,
                lpfnWndProc: Some(wndproc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_CROSS)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                return Err(windows::core::Error::from_thread());
            }
            let hwnd = match CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                w!("Pilox tool"),
                WS_POPUP,
                x0,
                y0,
                w,
                h,
                None,
                None,
                Some(instance),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = UnregisterClassW(CLASS, Some(instance));
                    return Err(e);
                }
            };
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut State as isize);
            let _ = ShowWindow(hwnd, SW_SHOW);
            // Allowed: the hotkey that opened the overlay was the last input event.
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            Ok(Self {
                hwnd,
                instance,
                state,
            })
        }
    }

    pub fn kind(&self) -> ToolKind {
        self.state.kind
    }

    /// `--demo`: completes the tool as a pointer would, at overlay-local pixels: a drag from
    /// `a` to `b` (snip) or a click at `a` (eyedropper).
    pub fn complete_at(&mut self, a: (i32, i32), b: (i32, i32)) {
        let s = &mut *self.state;
        s.apply(OverlayIntent::Press(a));
        s.apply(OverlayIntent::Release(b));
    }

    /// `--demo`: what Esc does.
    pub fn cancel(&mut self) {
        self.state.apply(OverlayIntent::Cancel);
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // SAFETY: the window and class were created by `open`; the window procedure stops
        // seeing the state pointer once the window is destroyed.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

fn point(l: LPARAM) -> (i32, i32) {
    let x = (l.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((l.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

fn inflate(r: RECT, d: i32) -> RECT {
    RECT {
        left: r.left - d,
        top: r.top - d,
        right: r.right + d,
        bottom: r.bottom + d,
    }
}

/// The area the next paint must refresh for the current pointer state.
fn dirty(s: &State) -> Option<RECT> {
    match s.kind {
        ToolKind::Snip => s.sel().map(|r| inflate(r, 3)),
        ToolKind::Eyedropper => Some(inflate(magnifier_rect(s.cursor, s.snap.w, s.snap.h), 2)),
    }
}

unsafe fn paint(hwnd: HWND, s: &State) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: BeginPaint/EndPaint pair on our own window; all drawing targets its DC and reads
    // from the state's memory DCs.
    unsafe {
        let dc = BeginPaint(hwnd, &mut ps);
        let r = ps.rcPaint;
        let _ = BitBlt(
            dc,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            Some(s.snap.dc),
            r.left,
            r.top,
            SRCCOPY,
        );
        match s.kind {
            ToolKind::Snip => {
                let sel = s.sel().unwrap_or_default();
                let (w, h) = (s.snap.w, s.snap.h);
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: DIM_ALPHA,
                    AlphaFormat: 0,
                };
                let around = [
                    RECT {
                        left: 0,
                        top: 0,
                        right: w,
                        bottom: sel.top,
                    },
                    RECT {
                        left: 0,
                        top: sel.bottom,
                        right: w,
                        bottom: h,
                    },
                    RECT {
                        left: 0,
                        top: sel.top,
                        right: sel.left,
                        bottom: sel.bottom,
                    },
                    RECT {
                        left: sel.right,
                        top: sel.top,
                        right: w,
                        bottom: sel.bottom,
                    },
                ];
                for a in around {
                    let c = RECT {
                        left: a.left.max(r.left),
                        top: a.top.max(r.top),
                        right: a.right.min(r.right),
                        bottom: a.bottom.min(r.bottom),
                    };
                    if c.right > c.left && c.bottom > c.top {
                        let _ = AlphaBlend(
                            dc,
                            c.left,
                            c.top,
                            c.right - c.left,
                            c.bottom - c.top,
                            s.dim.dc,
                            0,
                            0,
                            1,
                            1,
                            blend,
                        );
                    }
                }
                if sel.right > sel.left {
                    FrameRect(dc, &sel, s.frame);
                }
            }
            ToolKind::Eyedropper => {
                let m = magnifier_rect(s.cursor, s.snap.w, s.snap.h);
                let side = MAG_SRC * MAG_ZOOM;
                SetStretchBltMode(dc, COLORONCOLOR);
                let _ = StretchBlt(
                    dc,
                    m.left,
                    m.top,
                    side,
                    side,
                    Some(s.snap.dc),
                    s.cursor.0 - MAG_SRC / 2,
                    s.cursor.1 - MAG_SRC / 2,
                    MAG_SRC,
                    MAG_SRC,
                    SRCCOPY,
                );
                let centre = RECT {
                    left: m.left + (MAG_SRC / 2) * MAG_ZOOM,
                    top: m.top + (MAG_SRC / 2) * MAG_ZOOM,
                    right: m.left + (MAG_SRC / 2 + 1) * MAG_ZOOM,
                    bottom: m.top + (MAG_SRC / 2 + 1) * MAG_ZOOM,
                };
                FrameRect(dc, &centre, s.frame);
                // The label band is a swatch of the colour under the pointer (no GDI text: a
                // realised font would stay in the process); the hex shows in the HUD on pick.
                let label = RECT {
                    left: m.left,
                    top: m.top + side,
                    right: m.right,
                    bottom: m.bottom,
                };
                let c = s.snap.pixel(s.cursor.0, s.cursor.1);
                let bgr = ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF);
                let swatch = CreateSolidBrush(windows::Win32::Foundation::COLORREF(bgr));
                FillRect(dc, &label, swatch);
                let _ = DeleteObject(swatch.into());
                FrameRect(dc, &m, s.frame);
            }
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA is either 0 or the `State` owned by the live `Overlay`, which
    // clears it before destroying the window; messages arrive on T0 only, one at a time, and
    // nothing in a handler below re-enters this window procedure.
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        let Some(s) = ptr.as_mut() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        if msg == WM_PAINT {
            paint(hwnd, s);
            return LRESULT(0);
        }
        match intent(msg, wp.0, lp.0) {
            Some(i) => {
                for r in s.apply(i).into_iter().flatten() {
                    let _ = InvalidateRect(Some(hwnd), Some(&r), false);
                }
                LRESULT(0)
            }
            None => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selections_are_normalised_and_clamped() {
        let r = selection((50, 40), (10, 90), 100, 80);
        assert_eq!((r.left, r.top, r.right, r.bottom), (10, 40, 50, 80));
        let r = selection((-5, -5), (5, 5), 100, 80);
        assert_eq!((r.left, r.top), (0, 0));
    }

    #[test]
    fn input_maps_to_intents() {
        let lp = |x: i32, y: i32| ((y as u16 as isize) << 16) | (x as u16 as isize);
        assert_eq!(
            intent(WM_LBUTTONDOWN, 0, lp(10, 20)),
            Some(OverlayIntent::Press((10, 20)))
        );
        assert_eq!(
            intent(WM_LBUTTONUP, 0, lp(-3, 5)),
            Some(OverlayIntent::Release((-3, 5)))
        );
        assert_eq!(
            intent(WM_MOUSEMOVE, 0, lp(7, 8)),
            Some(OverlayIntent::Move((7, 8)))
        );
        let esc = usize::from(VK_ESCAPE.0);
        assert_eq!(intent(WM_KEYDOWN, esc, 0), Some(OverlayIntent::Cancel));
        assert_eq!(intent(WM_KEYDOWN, 0x41, 0), None);
        assert_eq!(intent(WM_RBUTTONUP, 0, 0), Some(OverlayIntent::Cancel));
        assert_eq!(intent(WM_ACTIVATE, 0, 0), Some(OverlayIntent::Cancel));
        assert_eq!(intent(WM_ACTIVATE, 1, 0), None);
        assert_eq!(intent(WM_PAINT, 0, 0), None);
    }

    #[test]
    fn hex_is_upper_case_rgb() {
        assert_eq!(hex(0x00AB_CDEF), "#ABCDEF");
        assert_eq!(hex(0xFF00_0001), "#000001");
    }

    #[test]
    fn magnifier_flips_near_edges() {
        let side = MAG_SRC * MAG_ZOOM;
        let m = magnifier_rect((100, 100), 1920, 1080);
        assert_eq!((m.left, m.top), (124, 124));
        let m = magnifier_rect((1900, 1070), 1920, 1080);
        assert!(m.right <= 1900 && m.bottom <= 1070);
        assert_eq!(m.right - m.left, side);
    }
}
