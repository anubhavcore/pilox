//! SendInput for the Deck trackpad and Pilox Remote's keys (ARCHITECTURE §9.4). Reached only
//! from what a real phone sent; every path here first asks `may_inject`, so no test and no
//! scripted run ever moves the owner's pointer or types (docs/RULES.md §9). Injected input cannot
//! reach elevated windows (UIPI). The media keys are the fallback for phone and island media
//! commands a session refused.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY, VK_BACK,
    VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
};

use crate::modules::deck::trackpad::{Batch, Button, Combo, KeyCmd, MAX_BUTTONS};

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                // Wheel deltas are signed; the field carries them as their two's complement.
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// One SendInput call for a coalesced batch: the move, the wheels, then the buttons in order.
/// False when nothing was sent (a test or a scripted run).
pub fn send(b: &Batch) -> bool {
    if !may_inject() {
        return false;
    }
    let mut inputs: Vec<INPUT> = Vec::with_capacity(3 + MAX_BUTTONS);
    if b.dx != 0 || b.dy != 0 {
        inputs.push(mouse(b.dx, b.dy, 0, MOUSEEVENTF_MOVE));
    }
    if b.wheel_y != 0 {
        inputs.push(mouse(0, 0, b.wheel_y, MOUSEEVENTF_WHEEL));
    }
    if b.wheel_x != 0 {
        inputs.push(mouse(0, 0, b.wheel_x, MOUSEEVENTF_HWHEEL));
    }
    for btn in b.buttons.iter().take(MAX_BUTTONS) {
        let f = match btn {
            Button::LeftDown => MOUSEEVENTF_LEFTDOWN,
            Button::LeftUp => MOUSEEVENTF_LEFTUP,
            Button::RightDown => MOUSEEVENTF_RIGHTDOWN,
            Button::RightUp => MOUSEEVENTF_RIGHTUP,
        };
        inputs.push(mouse(0, 0, 0, f));
    }
    if inputs.is_empty() {
        return true;
    }
    // SAFETY: a slice of fully initialised mouse INPUT records and their exact size.
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) as usize == inputs.len() }
}

/// Scripted runs (`--demo`) never inject anything: the owner's pointer, keys and media must not
/// move under a test.
static SCRIPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called once at start-up for a `--demo` run.
pub fn set_scripted() {
    SCRIPTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this is a scripted run (callers log what they did not inject).
pub fn scripted() -> bool {
    SCRIPTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The one gate every injection passes: never in a test or a scripted run.
fn may_inject() -> bool {
    !cfg!(test) && !scripted()
}

/// What became of a key command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Injected {
    Sent,
    /// A test or a scripted run: nothing was sent.
    NotRun,
    /// SendInput took fewer events than given (another thread blocked input).
    Refused,
}

fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// The keys of an allowlisted combination, pressed in this order (released in reverse).
fn combo_keys(c: Combo) -> &'static [VIRTUAL_KEY] {
    const D: VIRTUAL_KEY = VIRTUAL_KEY(b'D' as u16);
    const C: VIRTUAL_KEY = VIRTUAL_KEY(b'C' as u16);
    const V: VIRTUAL_KEY = VIRTUAL_KEY(b'V' as u16);
    const Z: VIRTUAL_KEY = VIRTUAL_KEY(b'Z' as u16);
    const X: VIRTUAL_KEY = VIRTUAL_KEY(b'X' as u16);
    const E: VIRTUAL_KEY = VIRTUAL_KEY(b'E' as u16);
    const S: VIRTUAL_KEY = VIRTUAL_KEY(b'S' as u16);
    match c {
        Combo::Esc => &[VK_ESCAPE],
        Combo::Enter => &[VK_RETURN],
        Combo::WinD => &[VK_LWIN, D],
        Combo::AltTab => &[VK_MENU, VK_TAB],
        Combo::CtrlC => &[VK_CONTROL, C],
        Combo::CtrlV => &[VK_CONTROL, V],
        Combo::CtrlZ => &[VK_CONTROL, Z],
        Combo::CtrlX => &[VK_CONTROL, X],
        Combo::WinTab => &[VK_LWIN, VK_TAB],
        Combo::WinE => &[VK_LWIN, E],
        Combo::WinShiftS => &[VK_LWIN, VK_SHIFT, S],
        Combo::CtrlShiftEsc => &[VK_CONTROL, VK_SHIFT, VK_ESCAPE],
    }
}

/// The events of one key command: every key that goes down comes up in the same list, so a
/// modifier can never stay pressed. Pure.
fn key_events(k: &KeyCmd) -> Vec<INPUT> {
    match k {
        KeyCmd::Press(c) => {
            let keys = combo_keys(*c);
            let ext = |vk: VIRTUAL_KEY| {
                if vk == VK_LWIN {
                    KEYEVENTF_EXTENDEDKEY
                } else {
                    KEYBD_EVENT_FLAGS(0)
                }
            };
            let down = keys.iter().map(|&vk| key(vk, 0, ext(vk)));
            let up = keys
                .iter()
                .rev()
                .map(|&vk| key(vk, 0, ext(vk) | KEYEVENTF_KEYUP));
            down.chain(up).collect()
        }
        KeyCmd::Back(n) => (0..*n)
            .flat_map(|_| {
                [
                    key(VK_BACK, 0, KEYBD_EVENT_FLAGS(0)),
                    key(VK_BACK, 0, KEYEVENTF_KEYUP),
                ]
            })
            .collect(),
        // One UTF-16 unit per event pair: a character outside the BMP is its two surrogates.
        KeyCmd::Type(text) => text
            .encode_utf16()
            .flat_map(|u| {
                [
                    key(VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE),
                    key(VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                ]
            })
            .collect(),
    }
}

/// One key command from Pilox Remote, as one SendInput call, on the phone's connection thread.
pub fn keys(k: &KeyCmd) -> Injected {
    if !may_inject() {
        return Injected::NotRun;
    }
    let events = key_events(k);
    // SAFETY: a slice of fully initialised keyboard INPUT records and their exact size.
    let sent = unsafe { SendInput(&events, std::mem::size_of::<INPUT>() as i32) } as usize;
    if sent == events.len() {
        Injected::Sent
    } else {
        Injected::Refused
    }
}

/// A media key press (down and up) for the foreground session's player: the fallback when no
/// media session is listed or the session refused the command (Step 9b). T2. False when it was
/// not sent (a scripted run, or SendInput refused it).
pub fn media_key(c: crate::modules::media::Command) -> bool {
    use crate::modules::media::Command;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
    };
    if !may_inject() {
        return false;
    }
    let vk = match c {
        Command::PlayPause => VK_MEDIA_PLAY_PAUSE,
        Command::Next => VK_MEDIA_NEXT_TRACK,
        Command::Previous => VK_MEDIA_PREV_TRACK,
        Command::Seek(_) => return false,
    };
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP
                } else {
                    KEYEVENTF_EXTENDEDKEY
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [key(false), key(true)];
    // SAFETY: two fully initialised keyboard INPUT records and their exact size.
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) == 2 }
}

/// A pointer action at an absolute position, for screen mirroring's touch control (Step 9c).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Move,
    LeftDown,
    LeftUp,
    RightDown,
    RightUp,
    /// Vertical wheel units (positive scrolls up).
    Wheel(i32),
}

/// SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN: the virtual
/// desktop the absolute coordinates span.
pub fn virtual_screen() -> (i32, i32, i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    // SAFETY: plain metric queries.
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// Moves the pointer to (ax, ay) (0..65535 across the virtual desktop) and performs `p` there,
/// in one SendInput call (a wheel step ignores the position). Reached only from a phone's mirror touch; a scripted run and every
/// test never inject (docs/RULES.md §9). False when nothing was sent.
pub fn pointer_at(ax: i32, ay: i32, p: Pointer) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_VIRTUALDESK,
    };
    if !may_inject() {
        return false;
    }
    // The wheel scrolls where the pointer already is (a two-finger scroll has no point).
    if let Pointer::Wheel(d) = p {
        let wheel = [mouse(0, 0, d, MOUSEEVENTF_WHEEL)];
        // SAFETY: one fully initialised mouse INPUT record and its exact size.
        return unsafe { SendInput(&wheel, std::mem::size_of::<INPUT>() as i32) == 1 };
    }
    let at = mouse(
        ax,
        ay,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    );
    let then = match p {
        Pointer::Move | Pointer::Wheel(_) => None,
        Pointer::LeftDown => Some(mouse(0, 0, 0, MOUSEEVENTF_LEFTDOWN)),
        Pointer::LeftUp => Some(mouse(0, 0, 0, MOUSEEVENTF_LEFTUP)),
        Pointer::RightDown => Some(mouse(0, 0, 0, MOUSEEVENTF_RIGHTDOWN)),
        Pointer::RightUp => Some(mouse(0, 0, 0, MOUSEEVENTF_RIGHTUP)),
    };
    let inputs: [INPUT; 2];
    let list: &[INPUT] = match then {
        Some(t) => {
            inputs = [at, t];
            &inputs
        }
        None => std::slice::from_ref(&at),
    };
    // SAFETY: fully initialised mouse INPUT records and their exact size.
    unsafe { SendInput(list, std::mem::size_of::<INPUT>() as i32) as usize == list.len() }
}

/// Releases the left button where the pointer is: a mirror session that ended mid-drag never
/// leaves it pressed. Same guards as `pointer_at`.
pub fn release_left() -> bool {
    if !may_inject() {
        return false;
    }
    let up = [mouse(0, 0, 0, MOUSEEVENTF_LEFTUP)];
    // SAFETY: one fully initialised mouse INPUT record and its exact size.
    unsafe { SendInput(&up, std::mem::size_of::<INPUT>() as i32) == 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyboard(i: &INPUT) -> (u16, u16, u32) {
        assert_eq!(i.r#type, INPUT_KEYBOARD);
        // SAFETY: every record `key_events` builds is a keyboard record.
        let k = unsafe { i.Anonymous.ki };
        (k.wVk.0, k.wScan, k.dwFlags.0)
    }

    #[test]
    fn every_key_that_goes_down_comes_up() {
        let macros = [
            Combo::CtrlX,
            Combo::WinTab,
            Combo::WinE,
            Combo::WinShiftS,
            Combo::CtrlShiftEsc,
        ];
        for c in Combo::KEYS.into_iter().chain(macros) {
            let ev: Vec<_> = key_events(&KeyCmd::Press(c)).iter().map(keyboard).collect();
            let n = combo_keys(c).len();
            assert_eq!(ev.len(), 2 * n, "{c:?}");
            for (i, (vk, _, flags)) in ev.iter().enumerate() {
                let up = flags & KEYEVENTF_KEYUP.0 != 0;
                assert_eq!(up, i >= n, "{c:?} event {i}");
                // Released in the reverse order of the presses.
                let mirror = ev[2 * n - 1 - i].0;
                assert_eq!(*vk, mirror, "{c:?}");
            }
        }
        let alt_tab: Vec<_> = key_events(&KeyCmd::Press(Combo::AltTab))
            .iter()
            .map(|i| keyboard(i).0)
            .collect();
        assert_eq!(alt_tab, [VK_MENU.0, VK_TAB.0, VK_TAB.0, VK_MENU.0]);
    }

    #[test]
    fn text_is_unicode_without_modifiers() {
        let ev: Vec<_> = key_events(&KeyCmd::Type("a😀".into()))
            .iter()
            .map(keyboard)
            .collect();
        // "a" plus the emoji's two surrogates, each down and up.
        assert_eq!(ev.len(), 6);
        for (vk, _, flags) in &ev {
            assert_eq!(*vk, 0);
            assert!(flags & KEYEVENTF_UNICODE.0 != 0);
        }
        assert_eq!(ev[0].1, u16::from(b'a'));
        assert_eq!((ev[2].1, ev[4].1), (0xD83D, 0xDE00));
        let back = key_events(&KeyCmd::Back(3));
        assert_eq!(back.len(), 6);
        assert!(back.iter().all(|i| keyboard(i).0 == VK_BACK.0));
    }

    #[test]
    fn tests_never_inject() {
        assert_eq!(keys(&KeyCmd::Press(Combo::Esc)), Injected::NotRun);
        assert!(!send(&Batch {
            dx: 1,
            ..Default::default()
        }));
        assert!(!pointer_at(0, 0, Pointer::Move));
    }
}
