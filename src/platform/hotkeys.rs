//! Table-driven global hotkeys (ARCHITECTURE §9.14). A binding another application already owns
//! is remembered as a conflict and shown in the tray menu; Pilox keeps running without it.
//!
//! Windows sends AltGr as Ctrl+Alt, so Ctrl+Alt with a letter that an installed keyboard layout
//! types with AltGr (Polish n, s and c) would take that letter from every application. Such a
//! binding gets another combination (`chord`); the UI always names the one in use.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayoutList, MapVirtualKeyExW, RegisterHotKey, ToUnicodeEx, UnregisterHotKey, HKL,
    HOT_KEY_MODIFIERS, MAPVK_VK_TO_VSC, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    VK_CONTROL, VK_LCONTROL, VK_MENU, VK_RMENU, VK_SHIFT,
};

use super::overlay::ToolKind;
use super::window::Window;
use crate::intent::Intent;

pub struct Binding {
    /// WM_HOTKEY wParam.
    pub id: i32,
    /// The letter's virtual key.
    pub letter: u8,
    /// What it does, for the tray menu.
    pub what: &'static str,
    pub action: Action,
}

/// What a global hotkey does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Island(Intent),
    /// Play / pause the current media session (ARCHITECTURE §9.1).
    MediaPlayPause,
    /// Mute / restore every capture endpoint (ARCHITECTURE §9.7).
    MicToggle,
    /// Open a tool overlay (ARCHITECTURE §9.14).
    Tool(ToolKind),
}

/// Without MOD_NOREPEAT a held key would toggle in a loop.
const CTRL_ALT: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0);

/// The modifiers of a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chord {
    /// Ctrl+Alt alone.
    Plain,
    Shift,
    Win,
}

impl Chord {
    fn mods(self) -> HOT_KEY_MODIFIERS {
        match self {
            Chord::Plain => CTRL_ALT,
            Chord::Shift => HOT_KEY_MODIFIERS(CTRL_ALT.0 | MOD_SHIFT.0),
            Chord::Win => HOT_KEY_MODIFIERS(CTRL_ALT.0 | MOD_WIN.0),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Chord::Plain => "Ctrl+Alt",
            Chord::Shift => "Ctrl+Shift+Alt",
            Chord::Win => "Ctrl+Alt+Win",
        }
    }
}

/// The combination for a letter that some layout types with AltGr (`plain`) or with Shift and
/// AltGr (`shifted`: the capital of the same letter, usually). Nothing is typed while the
/// Windows key is down. Pure.
fn chord(plain: bool, shifted: bool) -> Chord {
    match (plain, shifted) {
        (false, _) => Chord::Plain,
        (true, false) => Chord::Shift,
        (true, true) => Chord::Win,
    }
}

/// The Indian English layout types marks for writing Indian languages in Latin letters with
/// AltGr. It is on most PCs in India and hardly anybody there types them, so it does not cost
/// the short combinations; the switch in Settings gives the letters back.
const ENGLISH_INDIA: u16 = 0x4009;

/// Whether a layout's AltGr letters count. The handle's high word is the layout, its low word
/// only the language it is used for (often US English with the Indian layout). Pure.
fn counts(handle: usize) -> bool {
    (handle >> 16) as u16 != ENGLISH_INDIA
}

/// Installed keyboard layouts looked at: capped.
const MAX_LAYOUTS: usize = 32;

/// The keyboard layouts installed for this user.
fn layouts() -> Vec<HKL> {
    let mut list = [HKL::default(); MAX_LAYOUTS];
    // SAFETY: the list carries its length; the call only fills it.
    let n = unsafe { GetKeyboardLayoutList(Some(&mut list)) };
    list[..usize::try_from(n).unwrap_or(0).min(MAX_LAYOUTS)].to_vec()
}

/// Whether `layout` types a character (or starts an accent) with AltGr and `letter`.
fn types(layout: HKL, letter: u8, shift: bool) -> bool {
    /// ToUnicodeEx leaves the keyboard's state, a waiting accent included, as it is.
    const KEEP_STATE: u32 = 1 << 2;
    let mut keys = [0u8; 256];
    for vk in [VK_CONTROL, VK_LCONTROL, VK_MENU, VK_RMENU] {
        keys[usize::from(vk.0)] = 0x80;
    }
    if shift {
        keys[usize::from(VK_SHIFT.0)] = 0x80;
    }
    let mut out = [0u16; 8];
    // SAFETY: plain translations of a virtual key by an installed layout into a local buffer.
    let n = unsafe {
        let scan = MapVirtualKeyExW(u32::from(letter), MAPVK_VK_TO_VSC, Some(layout));
        ToUnicodeEx(
            u32::from(letter),
            scan,
            &keys,
            &mut out,
            KEEP_STATE,
            Some(layout),
        )
    };
    typed(n, out[0])
}

/// ToUnicodeEx's answer: an accent (below 0) or a character that is not a control code. Pure.
fn typed(n: i32, first: u16) -> bool {
    n < 0 || (n > 0 && char::from_u32(u32::from(first)).is_none_or(|c| !c.is_control()))
}

/// The combination of every binding with the keyboard layouts installed now.
fn chords() -> [Chord; BINDINGS.len()] {
    let mut layouts = layouts();
    layouts.retain(|l| counts(l.0 as usize));
    let any = |letter, shift| layouts.iter().any(|&l| types(l, letter, shift));
    std::array::from_fn(|i| {
        let l = BINDINGS[i].letter;
        chord(any(l, false), any(l, true))
    })
}

/// Ids of the bindings the UI names.
pub const OPEN: i32 = 1;
pub const HIDE: i32 = 2;
pub const PLAY: i32 = 3;
pub const MIC: i32 = 4;
pub const SNIP: i32 = 5;
pub const PICK: i32 = 6;

pub const BINDINGS: [Binding; 6] = [
    Binding {
        id: OPEN,
        letter: b'N',
        what: "open / close",
        action: Action::Island(Intent::ToggleOpen),
    },
    Binding {
        id: HIDE,
        letter: b'H',
        what: "hide / show",
        action: Action::Island(Intent::ToggleHidden),
    },
    Binding {
        id: PLAY,
        letter: b'P',
        what: "play / pause",
        action: Action::MediaPlayPause,
    },
    Binding {
        id: MIC,
        letter: b'M',
        what: "mic mute",
        action: Action::MicToggle,
    },
    Binding {
        id: SNIP,
        letter: b'S',
        what: "snip",
        action: Action::Tool(ToolKind::Snip),
    },
    Binding {
        id: PICK,
        letter: b'C',
        what: "eyedropper",
        action: Action::Tool(ToolKind::Eyedropper),
    },
];

/// Maps a WM_HOTKEY wParam to its action. Pure; ids not in the table are ignored.
pub fn action_for(id: usize) -> Option<Action> {
    BINDINGS
        .iter()
        .find(|b| usize::try_from(b.id).ok() == Some(id))
        .map(|b| b.action)
}

/// Ctrl+Alt+Left / Ctrl+Alt+Right move between tabs; registered only while the card is open
/// (UI_SPEC §3), so they never shadow other applications' shortcuts at rest.
pub const CARD_PREV: i32 = 10;
pub const CARD_NEXT: i32 = 11;
const VK_LEFT: u32 = 0x25;
const VK_RIGHT: u32 = 0x27;

/// Tab step for a card hotkey id. Pure.
pub fn card_step_for(id: usize) -> Option<i32> {
    match i32::try_from(id).ok()? {
        CARD_PREV => Some(-1),
        CARD_NEXT => Some(1),
        _ => None,
    }
}

/// The two card hotkeys; unregistered on drop.
pub struct CardKeys {
    /// Not owned: the proxy window outlives this value.
    hwnd: HWND,
    registered: [bool; 2],
}

impl CardKeys {
    pub fn register(window: &Window) -> Self {
        let mut k = Self {
            hwnd: window.hwnd(),
            registered: [false; 2],
        };
        for (i, (id, vk)) in [(CARD_PREV, VK_LEFT), (CARD_NEXT, VK_RIGHT)]
            .into_iter()
            .enumerate()
        {
            // SAFETY: live window owned by T0; ids are unique.
            k.registered[i] = unsafe { RegisterHotKey(Some(k.hwnd), id, CTRL_ALT, vk) }.is_ok();
        }
        k
    }

    pub fn all_registered(&self) -> bool {
        self.registered.iter().all(|r| *r)
    }
}

impl Drop for CardKeys {
    fn drop(&mut self) {
        for (id, ok) in [CARD_PREV, CARD_NEXT].into_iter().zip(self.registered) {
            if ok {
                // SAFETY: unregisters an id this value registered; the window outlives it.
                unsafe {
                    let _ = UnregisterHotKey(Some(self.hwnd), id);
                }
            }
        }
    }
}

/// The global bindings; every successful registration is undone on drop.
pub struct Hotkeys {
    /// Not owned: the proxy window belongs to a `Window` that is dropped after this value.
    hwnd: HWND,
    /// The combinations registered now; None while the hotkeys are off.
    chords: Option<[Chord; BINDINGS.len()]>,
    registered: [bool; BINDINGS.len()],
    /// HRESULT of the failed registration, per binding.
    conflict: [Option<i32>; BINDINGS.len()],
}

impl Hotkeys {
    /// Nothing is registered until `set`.
    pub fn new(window: &Window) -> Self {
        Self {
            hwnd: window.hwnd(),
            chords: None,
            registered: [false; BINDINGS.len()],
            conflict: [None; BINDINGS.len()],
        }
    }

    /// Registers every binding (`on`), or none. Called again it only acts when that or the
    /// installed keyboard layouts changed; returns whether it did.
    pub fn set(&mut self, on: bool) -> bool {
        let want = on.then(chords);
        if want == self.chords {
            return false;
        }
        self.release();
        self.chords = want;
        let Some(chords) = want else {
            return true;
        };
        for (i, (b, c)) in BINDINGS.iter().zip(chords).enumerate() {
            // SAFETY: live window owned by T0; the id is unique within the table.
            match unsafe { RegisterHotKey(Some(self.hwnd), b.id, c.mods(), u32::from(b.letter)) } {
                Ok(()) => self.registered[i] = true,
                Err(e) => self.conflict[i] = Some(e.code().0),
            }
        }
        true
    }

    fn release(&mut self) {
        for (b, ok) in BINDINGS.iter().zip(std::mem::take(&mut self.registered)) {
            if ok {
                // SAFETY: unregisters an id this value registered; the window outlives it.
                unsafe {
                    let _ = UnregisterHotKey(Some(self.hwnd), b.id);
                }
            }
        }
        self.conflict = [None; BINDINGS.len()];
    }

    /// Binding `id` as the UI names it, "Ctrl+Alt+N", and whether it works (another application
    /// may own it). None while the hotkeys are off.
    pub fn text(&self, id: i32) -> Option<(String, bool)> {
        let i = BINDINGS.iter().position(|b| b.id == id)?;
        let name = self.chords?[i].name();
        let text = format!("{name}+{}", char::from(BINDINGS[i].letter));
        Some((text, self.registered[i]))
    }

    /// Bindings that could not be registered: what the tray menu says, and the HRESULT (for
    /// the log).
    pub fn conflicts(&self) -> impl Iterator<Item = (String, i32)> + '_ {
        BINDINGS.iter().zip(self.conflict).filter_map(|(b, c)| {
            let (text, _) = self.text(b.id)?;
            Some((format!("{text} ({})", b.what), c?))
        })
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_maps_every_binding_and_nothing_else() {
        assert_eq!(action_for(1), Some(Action::Island(Intent::ToggleOpen)));
        assert_eq!(action_for(2), Some(Action::Island(Intent::ToggleHidden)));
        assert_eq!(action_for(3), Some(Action::MediaPlayPause));
        assert_eq!(action_for(4), Some(Action::MicToggle));
        assert_eq!(action_for(5), Some(Action::Tool(ToolKind::Snip)));
        assert_eq!(action_for(6), Some(Action::Tool(ToolKind::Eyedropper)));
        assert_eq!(action_for(0), None);
        assert_eq!(action_for(7), None);
        assert_eq!(action_for(usize::MAX), None);
    }

    #[test]
    fn card_keys_map_to_steps_and_do_not_clash() {
        assert_eq!(card_step_for(CARD_PREV as usize), Some(-1));
        assert_eq!(card_step_for(CARD_NEXT as usize), Some(1));
        assert_eq!(card_step_for(1), None);
        for b in &BINDINGS {
            assert!(b.id != CARD_PREV && b.id != CARD_NEXT);
            assert_eq!(action_for(CARD_PREV as usize), None);
        }
    }

    #[test]
    fn the_indian_layout_costs_no_short_combination() {
        assert!(!counts(0x4009_4009) && !counts(0x4009_0409));
        // US, US-International (a layout of its own under US English), Polish.
        assert!(counts(0x0409_0409) && counts(0xF001_0409_u32 as usize) && counts(0x0415_0415));
        // The language alone says nothing.
        assert!(counts(0x0409_4009));
    }

    #[test]
    fn ids_are_unique_and_positive() {
        for (i, a) in BINDINGS.iter().enumerate() {
            assert!(a.id > 0 && a.letter.is_ascii_uppercase());
            for b in &BINDINGS[i + 1..] {
                assert!(a.id != b.id && a.letter != b.letter);
            }
        }
        for c in [Chord::Plain, Chord::Shift, Chord::Win] {
            assert!(
                c.mods().0 & MOD_NOREPEAT.0 != 0,
                "auto-repeat would toggle in a loop"
            );
            assert_eq!(
                c.name().split('+').count(),
                if c == Chord::Plain { 2 } else { 3 }
            );
        }
    }

    #[test]
    fn a_letter_somebody_types_is_never_taken() {
        // US English types nothing with AltGr.
        assert_eq!(chord(false, false), Chord::Plain);
        assert_eq!(chord(false, true), Chord::Plain);
        // German m is a micro sign, and nothing with Shift.
        assert_eq!(chord(true, false), Chord::Shift);
        // Polish n: the small letter, and its capital with Shift.
        assert_eq!(chord(true, true), Chord::Win);
    }

    #[test]
    fn translation_results_are_read_right() {
        assert!(typed(1, 0x0144), "a letter");
        assert!(typed(-1, 0x00B4), "an accent that waits for its letter");
        assert!(!typed(0, 0), "nothing on that key");
        assert!(!typed(1, 0x000E), "Ctrl+N's control code is no text");
    }

    #[test]
    fn the_layouts_of_this_pc_can_be_asked() {
        let mut layouts = layouts();
        assert!(!layouts.is_empty());
        // Whatever is installed: no combination may type anything on one that counts.
        layouts.retain(|l| counts(l.0 as usize));
        for (b, c) in BINDINGS.iter().zip(chords()) {
            let shift = match c {
                Chord::Plain => false,
                Chord::Shift => true,
                Chord::Win => continue,
            };
            assert!(!layouts.iter().any(|&l| types(l, b.letter, shift)));
        }
    }
}
