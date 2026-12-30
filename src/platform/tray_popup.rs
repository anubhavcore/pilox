//! Windows' own popup with the hidden tray icons, opened over Pilox's dock while the Windows
//! taskbar stays hidden (ARCHITECTURE §9.15). There is no API to read tray icons, but the
//! taskbar's arrow is an ordinary button to screen readers, and it works while the bar is
//! hidden: this presses it through UI Automation (no input is injected) and puts the popup over
//! the dock's own arrow. T2 only: explorer answers, about 0.1 s.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows::core::{w, Result, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElementArray, IUIAutomationInvokePattern,
    TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_InvokePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumChildWindows, FindWindowExW, FindWindowW, GetWindowRect,
    IsWindowVisible, SetWindowPos, ASFW_ANY, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
};

use super::appbar;
use crate::log;

/// The popup has to be there this soon after the press.
const APPEARS: Duration = Duration::from_millis(900);
/// The tray's buttons are back this soon after Start closed (21 to 34 ms, measured on 26340), and
/// Start is open this soon after it was asked for.
const BUTTONS_BACK: Duration = Duration::from_millis(400);
/// Explorer lays the popup out once more while it opens: its place is kept for this long.
const SETTLES: Duration = Duration::from_millis(350);
const STEP: Duration = Duration::from_millis(8);
/// Air kept to the monitor's edges, px.
const EDGE: i32 = 8;

/// The class of the tray's plain buttons: the arrow, the emoji panel, the pen menu, the input
/// language.
const PLAIN: &str = "SystemTray.NormalButton";
/// The pictures the arrow may show: what UI Automation reads on 26340, and the chevrons of
/// Windows' icon font, up and down (it turns while the popup is open).
const ARROWS: [char; 9] = [
    '\u{ED14}', '\u{E70E}', '\u{E70D}', '\u{E971}', '\u{E972}', '\u{E96D}', '\u{E96E}', '\u{E098}',
    '\u{E099}',
];
/// Pictures of the other plain buttons: emoji (read on 26340), the touch keyboards, the pen menu
/// and the touchpad.
const OTHERS: [char; 6] = [
    '\u{F353}', '\u{E765}', '\u{E92E}', '\u{EDC6}', '\u{E76D}', '\u{EFA5}',
];

/// A tray button as a screen reader sees it.
#[derive(Clone, Default)]
struct Button {
    name: String,
    class: String,
    /// What is drawn on it: one picture, or a word (the input language).
    face: String,
}

impl Button {
    fn shows(&self, pictures: &[char]) -> bool {
        self.face.chars().any(|c| pictures.contains(&c))
    }
}

/// The arrow among the tray's buttons, in the order explorer keeps them (the arrow first, also
/// where the taskbar is mirrored). Its picture is the same in every language; then its English
/// name; then `opened`, the button that opened the popup that is open now. Without any of them:
/// in English no icon is hidden, so there is nothing to press; in another language the first
/// plain button that is not known to be something else. Pure.
fn arrow(buttons: &[Button], english: bool, opened: Option<usize>) -> Option<usize> {
    let known = buttons
        .iter()
        .position(|b| b.class == PLAIN && b.shows(&ARROWS))
        .or_else(|| {
            buttons
                .iter()
                .position(|b| b.name.eq_ignore_ascii_case("Show Hidden Icons"))
        })
        .or(opened.filter(|&i| buttons.get(i).is_some_and(|b| b.class == PLAIN)));
    if known.is_some() || english {
        return known;
    }
    // Pictures are private characters of the icon font.
    let word = |b: &Button| {
        let picture = |c| ('\u{E000}'..='\u{F8FF}').contains(&c);
        !b.face.chars().all(picture)
    };
    buttons
        .iter()
        .position(|b| b.class == PLAIN && !word(b) && !b.shows(&OTHERS))
}

/// The popup's left top for a size `w` x `h`: centred over `cx` with its bottom at `bottom`,
/// inside the monitor. Pure.
fn place((cx, bottom): (i32, i32), (w, h): (i32, i32), m: [i32; 4]) -> (i32, i32) {
    let x = (cx - w / 2).min(m[2] - w - EDGE).max(m[0] + EDGE);
    (x, (bottom - h).max(m[1] + EDGE))
}

/// The open popup.
fn popup() -> Option<HWND> {
    let mut after = None;
    // Explorer keeps several of them; at most one shows.
    for _ in 0..8 {
        // SAFETY: a lookup by a static class name after a window found the same way.
        let h = unsafe {
            FindWindowExW(None, after, w!("TopLevelWindowForOverflowXamlIsland"), None).ok()?
        };
        // SAFETY: a query on that window.
        if unsafe { IsWindowVisible(h) }.as_bool() {
            return Some(h);
        }
        after = Some(h);
    }
    None
}

unsafe extern "system" fn find_bridge(h: HWND, out: LPARAM) -> BOOL {
    const NAME: &str = "Windows.UI.Composition.DesktopWindowContentBridge";
    if super::window::class_of(h.0 as isize) != NAME {
        return true.into();
    }
    // SAFETY: lParam is the `&mut HWND` passed to EnumChildWindows below, live for the call.
    unsafe { *(out.0 as *mut HWND) = h };
    false.into()
}

/// The part of the taskbar that holds the tray's buttons.
fn bridge() -> Option<HWND> {
    let mut bridge = HWND::default();
    // SAFETY: a lookup by a static class name; the callback writes into `bridge`, which outlives
    // the enumeration.
    unsafe {
        let bar = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        let _ = EnumChildWindows(
            Some(bar),
            Some(find_bridge),
            LPARAM(&mut bridge as *mut HWND as isize),
        );
    }
    (!bridge.is_invalid()).then_some(bridge)
}

/// While Start is open explorer keeps the taskbar in a band above all windows, and there nobody
/// else sees its buttons (measured on 26340). Start closes first, then, as it does for a click on
/// the Windows taskbar's own arrow; only its own command puts the taskbar back every time (after a
/// WM_CLOSE it stayed up in three of four). A taskbar that was left up without Start comes down
/// the same way, once Start has opened and closed again.
fn reach_buttons() {
    // Closed; or opened and closed; or, from search, over to Start and closed.
    for _ in 0..3 {
        if bridge().is_some() {
            return;
        }
        appbar::open_start();
        log!("tray: no buttons, Start toggled");
        let t = Instant::now();
        while bridge().is_none() && t.elapsed() < BUTTONS_BACK {
            std::thread::sleep(STEP);
        }
    }
}

/// The tray's buttons as they are now, and explorer's own objects for them.
struct Tray {
    elements: IUIAutomationElementArray,
    buttons: Vec<Button>,
}

fn read() -> Result<Tray> {
    let missing = || windows::core::Error::from(windows::Win32::Foundation::E_POINTER);
    let bridge = bridge().ok_or_else(missing)?;
    // SAFETY: COM is initialised on T2 (MTA); every interface is released by its owner.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let id = VARIANT::from("SystemTrayIcon");
        let which = uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &id)?;
        let elements = uia
            .ElementFromHandle(bridge)?
            .FindAll(TreeScope_Descendants, &which)?;
        let raw = uia.RawViewWalker()?;
        let text = |s: Result<windows::core::BSTR>| s.map_or(String::new(), |s| s.to_string());
        let mut buttons = Vec::new();
        for i in 0..elements.Length()?.min(64) {
            let e = elements.GetElement(i)?;
            let mut b = Button {
                name: text(e.CurrentName()),
                class: text(e.CurrentClassName()),
                face: String::new(),
            };
            // What is drawn on it is only in the raw view: a few texts, most of them empty.
            let mut part = (b.class == PLAIN)
                .then(|| raw.GetFirstChildElement(&e).ok())
                .flatten();
            for _ in 0..8 {
                let Some(p) = part else { break };
                b.face.push_str(&text(p.CurrentName()));
                part = raw.GetNextSiblingElement(&p).ok();
            }
            buttons.push(b);
        }
        Ok(Tray { elements, buttons })
    }
}

/// The button pressed last (`usize::MAX`: none yet).
static PRESSED: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Presses the taskbar's arrow. `open`: the popup is there now.
fn press(open: bool) -> Result<bool> {
    let tray = read()?;
    // SAFETY: no arguments. The primary language of LANG_ENGLISH is 9.
    let english = unsafe { GetUserDefaultUILanguage() } & 0x3FF == 9;
    let last = open.then(|| PRESSED.load(Ordering::Relaxed));
    let Some(i) = arrow(&tray.buttons, english, last) else {
        return Ok(false);
    };
    PRESSED.store(i, Ordering::Relaxed);
    // SAFETY: COM is initialised on T2; the element is live, and an index into the array it was
    // read from.
    unsafe {
        // The popup closes by itself when it loses the foreground, so it has to get it.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        tray.elements
            .GetElement(i as i32)?
            .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
            .Invoke()?;
    }
    Ok(true)
}

/// Opens the popup with its bottom centre at `at` (screen px), or closes the open one. False
/// when it did not come: the caller lends the whole taskbar instead.
pub fn toggle(at: (i32, i32)) -> bool {
    let was = popup().is_some();
    if !was {
        reach_buttons();
    }
    match press(was) {
        Ok(true) => {}
        Ok(false) => return false,
        Err(e) => {
            log!("tray: arrow not pressed {:?}", e.code());
            return false;
        }
    }
    if was {
        return true;
    }
    let t = Instant::now();
    let h = loop {
        if let Some(h) = popup() {
            break h;
        }
        if t.elapsed() > APPEARS {
            log!("tray: no popup");
            return false;
        }
        std::thread::sleep(STEP);
    };
    let t = Instant::now();
    while t.elapsed() < SETTLES {
        let mut r = RECT::default();
        let mut m = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: queries into locals and a move of explorer's popup, which may be gone by
        // then: every call then fails harmlessly.
        unsafe {
            if !IsWindowVisible(h).as_bool() || GetWindowRect(h, &mut r).is_err() {
                break;
            }
            let p = windows::Win32::Foundation::POINT { x: at.0, y: at.1 };
            let _ = GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut m);
            let mon = m.rcMonitor;
            let to = place(
                at,
                (r.right - r.left, r.bottom - r.top),
                [mon.left, mon.top, mon.right, mon.bottom],
            );
            if to != (r.left, r.top) {
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(h, None, to.0, to.1, 0, 0, flags);
            }
        }
        std::thread::sleep(STEP);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(name: &str, class: &str, face: &str) -> Button {
        Button {
            name: name.into(),
            class: format!("SystemTray.{class}"),
            face: face.into(),
        }
    }

    #[test]
    fn the_arrow_is_found_by_its_picture_in_any_language() {
        // The tray of 26340, as read there.
        let tray = [
            button(
                "Ausgeblendete Symbole einblenden",
                "NormalButton",
                "\u{ED14}",
            ),
            button("Emoji", "NormalButton", "\u{F353}"),
            button("Eingabeanzeige", "NormalButton", "DEU DE"),
            button("Uhr", "OmniButton", ""),
        ];
        for english in [false, true] {
            assert_eq!(arrow(&tray, english, None), Some(0));
            assert_eq!(arrow(&tray[1..], english, None), None, "nothing is hidden");
            assert_eq!(arrow(&[], english, None), None);
        }
        // Wherever it is among the others.
        let mut other = tray.to_vec();
        other.reverse();
        assert_eq!(arrow(&other, false, None), Some(3));
        // Another build's picture, and one more for the open popup.
        for face in ["\u{E70E}", "\u{E70D}"] {
            other[3].face = face.into();
            assert_eq!(arrow(&other, false, None), Some(3));
        }
    }

    #[test]
    fn an_arrow_with_an_unknown_picture_is_still_found() {
        let mut tray = [
            button("Show Hidden Icons", "NormalButton", "\u{F8F0}"),
            button("Emoji", "NormalButton", "\u{F353}"),
            button("Clock", "OmniButton", ""),
        ];
        assert_eq!(arrow(&tray, true, None), Some(0), "by its name");
        tray[0].name = "Afficher les ic\u{F4}nes cach\u{E9}es".into();
        assert_eq!(arrow(&tray, false, None), Some(0), "the first plain one");
        assert_eq!(arrow(&tray, true, None), None);
        assert_eq!(arrow(&tray, true, Some(0)), Some(0), "it opened the popup");
        assert_eq!(arrow(&tray, true, Some(2)), None);
        assert_eq!(arrow(&tray, true, Some(usize::MAX)), None);
        // A build whose raw view shows no pictures.
        let plain = [
            button("Uhr", "OmniButton", ""),
            button("Ausgeblendete Symbole einblenden", "NormalButton", ""),
            button("Emoji", "NormalButton", ""),
        ];
        assert_eq!(arrow(&plain, false, None), Some(1));
    }

    /// Reads the tray of the PC the test runs on and presses nothing: `cargo test -- --ignored`.
    #[test]
    #[ignore = "reads the taskbar of this PC"]
    fn the_arrow_of_this_pc() {
        let _com = super::super::ComMta::init();
        let tray = read().expect("the taskbar answers");
        let seen: Vec<_> = tray
            .buttons
            .iter()
            .map(|b| (b.class.as_str(), b.face.escape_unicode().to_string()))
            .collect();
        println!("{seen:?}");
        let by_name = tray
            .buttons
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case("Show Hidden Icons"));
        assert!(by_name.is_some(), "an English Windows with hidden icons");
        assert_eq!(arrow(&tray.buttons, false, None), by_name);
    }

    #[test]
    fn the_popup_stays_on_its_monitor() {
        let m = [0, 0, 1920, 1080];
        assert_eq!(place((1000, 980), (350, 170), m), (825, 810));
        assert_eq!(place((1900, 980), (350, 170), m).0, 1920 - 350 - EDGE);
        assert_eq!(
            place((-1900, 980), (350, 170), [-1920, 0, 0, 1080]).0,
            -1912
        );
        assert_eq!(place((1000, 100), (350, 170), m).1, EDGE);
    }
}
