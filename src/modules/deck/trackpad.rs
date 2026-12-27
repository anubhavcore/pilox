//! Deck trackpad frames and keys (ARCHITECTURE §9.4). Pure: the WebSocket thread
//! decodes each binary frame here, adds it to a `Coalescer`, and turns one coalesced batch per
//! 8 ms into one SendInput call (`platform::input`). Pilox Remote's keys (Remote Phase 3) are
//! an allowlist of fixed combinations and plain text, never a key code the phone chooses.
//! Tests and scripted runs never reach SendInput (`platform::input` refuses them).

/// A binary frame is exactly `[kind u8, dx i16 LE, dy i16 LE]`.
pub const FRAME_LEN: usize = 5;
/// Frames arriving within this long are sent as one SendInput.
pub const COALESCE_MS: u64 = 8;
/// One frame moves at most this far (a phone sends small deltas; anything larger is not a
/// finger).
const MAX_STEP: i16 = 512;
/// Button events kept per batch; more in 8 ms is not a person tapping.
pub const MAX_BUTTONS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    LeftDown,
    LeftUp,
    RightDown,
    RightUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pad {
    Move {
        dx: i16,
        dy: i16,
    },
    /// Wheel notches in 1/120 units (positive scrolls up), and horizontal.
    Scroll {
        dx: i16,
        dy: i16,
    },
    Button(Button),
}

/// Decodes one binary frame; None for a wrong length, an unknown kind or an out-of-range
/// delta. Pure.
pub fn decode(frame: &[u8]) -> Option<Pad> {
    let [kind, a, b, c, d] = <[u8; FRAME_LEN]>::try_from(frame).ok()?;
    let dx = i16::from_le_bytes([a, b]);
    let dy = i16::from_le_bytes([c, d]);
    let small = |v: i16| (-MAX_STEP..=MAX_STEP).contains(&v);
    let button = |btn| (dx == 0 && dy == 0).then_some(Pad::Button(btn));
    match kind {
        0 if small(dx) && small(dy) => Some(Pad::Move { dx, dy }),
        1 if small(dx) && small(dy) => Some(Pad::Scroll { dx, dy }),
        2 => button(Button::LeftDown),
        3 => button(Button::LeftUp),
        4 => button(Button::RightDown),
        5 => button(Button::RightUp),
        _ => None,
    }
}

/// What one SendInput call carries.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Batch {
    pub dx: i32,
    pub dy: i32,
    pub wheel_x: i32,
    pub wheel_y: i32,
    /// In arrival order; a move before a button is applied before it.
    pub buttons: Vec<Button>,
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.dx == 0
            && self.dy == 0
            && self.wheel_x == 0
            && self.wheel_y == 0
            && self.buttons.is_empty()
    }
}

/// Sums frames until the batch is due. Pure.
#[derive(Debug, Default)]
pub struct Coalescer {
    batch: Batch,
    /// Monotonic ms of the first frame in the batch.
    since: Option<u64>,
}

impl Coalescer {
    /// Adds a frame at `now_ms`. A button ends the batch early: the move before it must land
    /// before the click (returns the batch to send now, which then includes the button).
    pub fn push(&mut self, p: Pad, now_ms: u64) -> Option<Batch> {
        self.since.get_or_insert(now_ms);
        let b = &mut self.batch;
        match p {
            Pad::Move { dx, dy } => {
                b.dx = b.dx.saturating_add(i32::from(dx));
                b.dy = b.dy.saturating_add(i32::from(dy));
            }
            Pad::Scroll { dx, dy } => {
                b.wheel_x = b.wheel_x.saturating_add(i32::from(dx));
                b.wheel_y = b.wheel_y.saturating_add(i32::from(dy));
            }
            Pad::Button(btn) => {
                if b.buttons.len() < MAX_BUTTONS {
                    b.buttons.push(btn);
                }
                return self.take();
            }
        }
        None
    }

    /// Milliseconds until the pending batch is due (0: now); None with nothing pending.
    pub fn due_in(&self, now_ms: u64) -> Option<u64> {
        self.since.map(|s| (s + COALESCE_MS).saturating_sub(now_ms))
    }

    /// The pending batch (None when empty), clearing it.
    pub fn take(&mut self) -> Option<Batch> {
        self.since = None;
        let b = std::mem::take(&mut self.batch);
        (!b.is_empty()).then_some(b)
    }
}

/// The buttons a phone holds down. A session that ends mid-drag (the phone went away between
/// down and up) releases them, so the PC is never left with a pressed button. Pure.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    left: bool,
    right: bool,
}

impl Held {
    pub fn note(&mut self, p: Pad) {
        match p {
            Pad::Button(Button::LeftDown) => self.left = true,
            Pad::Button(Button::LeftUp) => self.left = false,
            Pad::Button(Button::RightDown) => self.right = true,
            Pad::Button(Button::RightUp) => self.right = false,
            Pad::Move { .. } | Pad::Scroll { .. } => {}
        }
    }

    /// The batch that lets go of every held button (None when nothing is held), clearing it.
    pub fn release(&mut self) -> Option<Batch> {
        let mut b = Batch::default();
        if std::mem::take(&mut self.left) {
            b.buttons.push(Button::LeftUp);
        }
        if std::mem::take(&mut self.right) {
            b.buttons.push(Button::RightUp);
        }
        (!b.is_empty()).then_some(b)
    }
}

/// The key combinations Pilox Remote may press: the Control tab's chips and the typing bar's
/// Enter (`KEYS`, Remote Phase 3, the only ones `key/press` can name), and the few more the
/// Macro Deck's allowlisted tiles press (Remote Phase 4A; reachable only through
/// `apps::Macro`). Each is pressed and released in one SendInput call, so no key is ever left
/// down. Nothing else can be named: no Win+R, Win+L, Alt+F4 or Ctrl+Alt+Del.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combo {
    Esc,
    Enter,
    WinD,
    AltTab,
    CtrlC,
    CtrlV,
    CtrlZ,
    CtrlX,
    WinTab,
    WinE,
    WinShiftS,
    CtrlShiftEsc,
}

impl Combo {
    /// What `key/press` accepts (the Control tab).
    pub const KEYS: [Combo; 7] = [
        Combo::Esc,
        Combo::Enter,
        Combo::WinD,
        Combo::AltTab,
        Combo::CtrlC,
        Combo::CtrlV,
        Combo::CtrlZ,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Combo::Esc => "esc",
            Combo::Enter => "enter",
            Combo::WinD => "win-d",
            Combo::AltTab => "alt-tab",
            Combo::CtrlC => "ctrl-c",
            Combo::CtrlV => "ctrl-v",
            Combo::CtrlZ => "ctrl-z",
            Combo::CtrlX => "ctrl-x",
            Combo::WinTab => "win-tab",
            Combo::WinE => "win-e",
            Combo::WinShiftS => "win-shift-s",
            Combo::CtrlShiftEsc => "ctrl-shift-esc",
        }
    }

    /// A `key/press` name: only the Control tab's `KEYS`.
    pub fn from_name(s: &str) -> Option<Combo> {
        Combo::KEYS.into_iter().find(|c| c.name() == s)
    }
}

/// Backspaces in one command at most (the typing bar's diff after an autocorrection, or a
/// selection the phone deleted).
pub const MAX_BACKSPACES: u8 = 64;

/// What one key command does on the PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyCmd {
    Press(Combo),
    /// Backspace this many times (1..=`MAX_BACKSPACES`).
    Back(u8),
    /// Characters typed as Unicode input: no modifier is ever held, so text can never form a
    /// shortcut. At most the command argument's bytes; never logged.
    Type(String),
}

/// Text the phone may type: at least one character and no control character (C0, DEL, C1:
/// a newline or a tab is a key of its own). Pure.
pub fn text_ok(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: u8, dx: i16, dy: i16) -> Vec<u8> {
        let mut v = vec![kind];
        v.extend_from_slice(&dx.to_le_bytes());
        v.extend_from_slice(&dy.to_le_bytes());
        v
    }

    #[test]
    fn frames_decode_and_malformed_ones_do_not() {
        assert_eq!(decode(&frame(0, 3, -4)), Some(Pad::Move { dx: 3, dy: -4 }));
        assert_eq!(
            decode(&frame(1, 0, 120)),
            Some(Pad::Scroll { dx: 0, dy: 120 })
        );
        assert_eq!(decode(&frame(2, 0, 0)), Some(Pad::Button(Button::LeftDown)));
        assert_eq!(decode(&frame(5, 0, 0)), Some(Pad::Button(Button::RightUp)));
        assert_eq!(
            decode(&frame(0, -512, 512)),
            Some(Pad::Move { dx: -512, dy: 512 })
        );
        for bad in [
            vec![],
            vec![0],
            vec![0, 1, 2, 3],
            vec![0, 1, 0, 1, 0, 0],
            frame(6, 0, 0),
            frame(255, 0, 0),
            frame(0, 513, 0),
            frame(0, 0, i16::MIN),
            frame(1, i16::MAX, 0),
            frame(2, 1, 0),
        ] {
            assert_eq!(decode(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn moves_coalesce_and_a_button_flushes_with_them() {
        let mut c = Coalescer::default();
        assert_eq!(c.due_in(0), None);
        assert_eq!(c.push(Pad::Move { dx: 2, dy: 1 }, 100), None);
        assert_eq!(c.push(Pad::Move { dx: 3, dy: -4 }, 103), None);
        assert_eq!(c.push(Pad::Scroll { dx: 0, dy: -120 }, 104), None);
        assert_eq!(c.due_in(104), Some(4));
        assert_eq!(c.due_in(200), Some(0));
        let b = c.take().unwrap();
        assert_eq!((b.dx, b.dy, b.wheel_y), (5, -3, -120));
        assert_eq!(c.take(), None, "taken once");
        c.push(Pad::Move { dx: 1, dy: 1 }, 300);
        let b = c.push(Pad::Button(Button::LeftDown), 301).unwrap();
        assert_eq!(
            (b.dx, b.dy, b.buttons.clone()),
            (1, 1, vec![Button::LeftDown])
        );
        assert_eq!(c.due_in(302), None);
    }

    #[test]
    fn sums_saturate() {
        let mut c = Coalescer::default();
        for i in 0..200_000u64 {
            c.push(Pad::Move { dx: 512, dy: -512 }, i / 1000);
        }
        let b = c.take().unwrap();
        assert!(b.dx > 0 && b.dy < 0);
    }

    #[test]
    fn held_buttons_are_released_once() {
        let mut h = Held::default();
        assert_eq!(h.release(), None);
        h.note(Pad::Move { dx: 1, dy: 1 });
        h.note(Pad::Button(Button::LeftDown));
        h.note(Pad::Button(Button::RightDown));
        h.note(Pad::Button(Button::RightUp));
        let b = h.release().unwrap();
        assert_eq!(b.buttons, vec![Button::LeftUp]);
        assert_eq!((b.dx, b.dy), (0, 0));
        assert_eq!(h.release(), None, "released once");
        h.note(Pad::Button(Button::LeftDown));
        h.note(Pad::Button(Button::LeftUp));
        assert_eq!(h.release(), None, "a finished click holds nothing");
        h.note(Pad::Button(Button::LeftDown));
        h.note(Pad::Button(Button::RightDown));
        assert_eq!(
            h.release().unwrap().buttons,
            vec![Button::LeftUp, Button::RightUp]
        );
    }

    #[test]
    fn combos_are_an_allowlist() {
        for c in Combo::KEYS {
            assert_eq!(Combo::from_name(c.name()), Some(c));
        }
        for bad in [
            "ctrl-x",
            "win-tab",
            "win-e",
            "win-shift-s",
            "ctrl-shift-esc",
            "",
            "ESC",
            "Esc",
            "win-r",
            "win-l",
            "win",
            "ctrl-alt-del",
            "alt-f4",
            "ctrl-w",
            "backspace",
            "tab",
            "esc ",
            "win-d\n",
        ] {
            assert_eq!(Combo::from_name(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn typed_text_has_no_control_characters() {
        for ok in ["a", "Hello, world!", "é", "नमस्ते", "😀", " "] {
            assert!(text_ok(ok), "{ok:?}");
        }
        for bad in [
            "", "\n", "a\tb", "\r", "\u{1b}[A", "\u{7f}", "\u{85}", "x\u{0}",
        ] {
            assert!(!text_ok(bad), "{bad:?}");
        }
    }
}
