//! Text entry (reminder phrases, clipboard search). T0 runs with IME and the text services
//! framework switched off (`disable_ime_for_thread`, Phase 4: their windows outlived the tool
//! overlays). Text input therefore lives on its own short-lived thread, which keeps IME and TSF:
//! a 1 x 1 px, nearly transparent popup at the caret takes the keyboard focus, turns keys and
//! committed IME text into `TextEvent`s and posts them to T0, which owns the edit buffer and
//! draws it. The thread and its window exist only while an input is open; when it closes, the
//! system's IME windows for that thread go with it, so nothing outlives the input.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::thread::JoinHandle;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{
    ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT, COMPOSITIONFORM,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT,
    VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetLayeredWindowAttributes, ShowWindow,
    TranslateMessage, LWA_ALPHA, MSG, SW_SHOWNORMAL, WM_APP, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_KEYDOWN, WM_KILLFOCUS, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::event::{post_event, AppEvent};

const CLASS: PCWSTR = w!("PiloxTextInput");
/// Asks the input thread to close its window.
const WM_INPUT_CLOSE: u32 = WM_APP + 40;

/// A key or character from the input window. The edit itself is `modules::text::edit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEvent {
    Char(char),
    Enter,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Up,
    Down,
    /// The input lost the keyboard focus (the user clicked another app) or closed.
    Closed,
}

/// The key a WM_KEYDOWN stands for, when the edit cares about it. Pure.
pub fn key_event(vk: u16) -> Option<TextEvent> {
    Some(match VIRTUAL_KEY(vk) {
        VK_RETURN => TextEvent::Enter,
        VK_ESCAPE => TextEvent::Escape,
        VK_BACK => TextEvent::Backspace,
        VK_DELETE => TextEvent::Delete,
        VK_LEFT => TextEvent::Left,
        VK_RIGHT => TextEvent::Right,
        VK_HOME => TextEvent::Home,
        VK_END => TextEvent::End,
        VK_UP => TextEvent::Up,
        VK_DOWN => TextEvent::Down,
        _ => return None,
    })
}

/// The character a WM_CHAR carries, without control characters (their keys arrive as
/// WM_KEYDOWN). Surrogate halves are paired by `Utf16`. Pure.
pub fn char_event(unit: u16, pending_high: &mut Option<u16>) -> Option<TextEvent> {
    if (0xD800..0xDC00).contains(&unit) {
        *pending_high = Some(unit);
        return None;
    }
    let c = if (0xDC00..0xE000).contains(&unit) {
        let hi = pending_high.take()?;
        char::decode_utf16([hi, unit]).next()?.ok()?
    } else {
        *pending_high = None;
        char::from_u32(u32::from(unit))?
    };
    (!c.is_control()).then_some(TextEvent::Char(c))
}

/// The `slot` value that asks an input thread to close (its window is not stored, or no longer
/// stored, so the thread destroys it itself).
const CLOSE_REQUESTED: isize = -1;

/// Every input gets its own number; its events carry it, so an event an earlier input posted
/// while it closed (its WM_KILLFOCUS) can never close the next one.
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

thread_local! {
    /// The id of the input this thread serves (input threads only).
    static INPUT_ID: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn post(ev: TextEvent) {
    post_event(AppEvent::Text(INPUT_ID.with(|i| i.get()), ev));
}

/// What a close request does with the window slot. Pure (unit tested).
#[derive(Debug, PartialEq, Eq)]
enum CloseStep {
    /// The window exists: post it WM_INPUT_CLOSE.
    PostTo(isize),
    /// The window does not exist yet (or is gone): the request is left in the slot, and the
    /// thread destroys its window as soon as it sees it.
    Leave,
}

fn close_step(previous: isize) -> CloseStep {
    if previous > 0 {
        CloseStep::PostTo(previous)
    } else {
        CloseStep::Leave
    }
}

/// An open input. Closing never waits on T0: the 12:34 hang (Phase 9.1) was T0 joining an
/// input thread that had not stored its window yet, so no close message could reach it and
/// the join never returned; a join could also deadlock on the activation messages the input
/// thread sends to T0's windows while it destroys its focused window. `close` hands the
/// thread to the caller (T2 joins it); dropping without `close` detaches it after the request.
pub struct TextInput {
    id: u32,
    /// The input window (owned by the input thread), 0 before it exists, `CLOSE_REQUESTED`
    /// once a close was asked.
    hwnd: std::sync::Arc<AtomicIsize>,
    thread: Option<JoinHandle<()>>,
}

impl TextInput {
    /// Opens the input with its caret at `caret` (physical screen pixels), where the IME
    /// candidate window will appear.
    pub fn open(caret: (i32, i32)) -> Result<Self> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let hwnd = std::sync::Arc::new(AtomicIsize::new(0));
        let h = std::sync::Arc::clone(&hwnd);
        let thread = std::thread::Builder::new()
            .name("pilox-input".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                INPUT_ID.with(|i| i.set(id));
                run(caret, &h);
            })
            .map_err(|_| super::spawn_error())?;
        Ok(Self {
            id,
            hwnd,
            thread: Some(thread),
        })
    }

    /// The number this input's events carry.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Asks the input thread to close and returns it, for T2 to join. Never blocks.
    pub fn close(mut self) -> Option<JoinHandle<()>> {
        self.request_close();
        self.thread.take()
    }

    fn request_close(&self) {
        if let CloseStep::PostTo(h) = close_step(self.hwnd.swap(CLOSE_REQUESTED, Ordering::AcqRel))
        {
            // SAFETY: posting a private message to the input thread's window; if the window is
            // already gone the post fails harmlessly.
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(h as *mut _)),
                    WM_INPUT_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

impl Drop for TextInput {
    fn drop(&mut self) {
        if self.thread.is_some() {
            // Not closed through `close`: ask, and let the thread end on its own.
            self.request_close();
        }
    }
}

fn run(caret: (i32, i32), slot: &AtomicIsize) {
    // SAFETY: class registration and window creation on this thread; the window is destroyed
    // on this thread before it exits; the message loop ends with WM_QUIT from WM_DESTROY.
    unsafe {
        let Ok(inst) = GetModuleHandleW(PCWSTR::null()) else {
            post(TextEvent::Closed);
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(input_proc),
            hInstance: inst.into(),
            hbrBackground: HBRUSH::default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // A second registration (the input opened again) fails with "class exists": harmless.
        RegisterClassExW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
            CLASS,
            w!("Pilox input"),
            WS_POPUP,
            caret.0,
            caret.1,
            1,
            1,
            None,
            None,
            Some(inst.into()),
            None,
        ) else {
            post(TextEvent::Closed);
            return;
        };
        // Alpha 1 of 255: invisible in practice, but a shown window that can take the focus.
        let _ = SetLayeredWindowAttributes(hwnd, Default::default(), 1, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        // Allowed: the click that opened the input was this process's last input event.
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        let imc = ImmGetContext(hwnd);
        if !imc.is_invalid() {
            let form = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: POINT { x: 0, y: 0 },
                rcArea: RECT::default(),
            };
            let _ = ImmSetCompositionWindow(imc, &form);
            let _ = ImmReleaseContext(hwnd, imc);
        }
        if slot
            .compare_exchange(0, hwnd.0 as isize, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            // Closed before the window existed: nobody can post to it, so end here.
            let _ = DestroyWindow(hwnd);
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = slot.compare_exchange(hwnd.0 as isize, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

thread_local! {
    static HIGH: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // Ctrl+V: the clipboard's first line, as if it were typed.
        WM_CHAR if wp.0 == 0x16 => {
            use super::clipread::{paste_text, TextRead};
            if let TextRead::Text(text) = paste_text(hwnd) {
                for c in crate::edit::pasted(&text) {
                    post(TextEvent::Char(c));
                }
            }
            return LRESULT(0);
        }
        WM_CHAR => {
            let mut high = HIGH.with(|h| h.get());
            if let Some(ev) = char_event(wp.0 as u16, &mut high) {
                post(ev);
            }
            HIGH.with(|h| h.set(high));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if let Some(ev) = key_event(wp.0 as u16) {
                post(ev);
                return LRESULT(0);
            }
        }
        WM_KILLFOCUS => post(TextEvent::Closed),
        WM_INPUT_CLOSE | WM_CLOSE => {
            // SAFETY: our own window, destroyed on its thread.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: forwarding the unmodified message.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_before_the_window_exists_is_left_for_the_thread() {
        // The 12:34 hang: a close that found no window posted nothing and then waited.
        assert_eq!(close_step(0), CloseStep::Leave);
        assert_eq!(close_step(CLOSE_REQUESTED), CloseStep::Leave);
        assert_eq!(close_step(0x1234), CloseStep::PostTo(0x1234));
    }

    #[test]
    fn keys_and_characters() {
        assert_eq!(key_event(VK_RETURN.0), Some(TextEvent::Enter));
        assert_eq!(key_event(VK_ESCAPE.0), Some(TextEvent::Escape));
        assert_eq!(key_event(0x41), None, "letters arrive as WM_CHAR");
        let mut hi = None;
        assert_eq!(
            char_event(u16::from(b'a'), &mut hi),
            Some(TextEvent::Char('a'))
        );
        assert_eq!(
            char_event(0x08, &mut hi),
            None,
            "backspace is a key, not a char"
        );
        assert_eq!(char_event(0x00E9, &mut hi), Some(TextEvent::Char('é')));
        // U+2615 HOT BEVERAGE is one unit; U+1F600 needs a surrogate pair.
        assert_eq!(char_event(0x2615, &mut hi), Some(TextEvent::Char('☕')));
        assert_eq!(char_event(0xD83D, &mut hi), None);
        assert_eq!(char_event(0xDE00, &mut hi), Some(TextEvent::Char('😀')));
        assert_eq!(char_event(0xDE00, &mut hi), None, "lone low surrogate");
    }
}
