//! The edit buffer behind every text input (reminder phrase, clipboard search): pure, unit
//! tested; `platform::textinput` only delivers the keys.

use crate::platform::textinput::TextEvent;

/// Longest text an input holds, characters (the reminder grammar caps its text at 200).
pub const MAX_CHARS: usize = 240;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    text: String,
    /// Caret position in characters.
    caret: usize,
}

/// What an event did to the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Unchanged,
    Changed,
    /// Enter.
    Submit,
    /// Escape, or the input lost the focus.
    Cancel,
    /// Up / Down (list selection), -1 or +1.
    Move(i32),
}

impl Edit {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
    }

    fn byte(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map_or(self.text.len(), |(b, _)| b)
    }

    pub fn apply(&mut self, ev: TextEvent) -> Outcome {
        let n = self.text.chars().count();
        match ev {
            TextEvent::Char(c) => {
                if n >= MAX_CHARS {
                    return Outcome::Unchanged;
                }
                let b = self.byte(self.caret);
                self.text.insert(b, c);
                self.caret += 1;
                Outcome::Changed
            }
            TextEvent::Backspace if self.caret > 0 => {
                let b = self.byte(self.caret - 1);
                self.text.remove(b);
                self.caret -= 1;
                Outcome::Changed
            }
            TextEvent::Delete if self.caret < n => {
                let b = self.byte(self.caret);
                self.text.remove(b);
                Outcome::Changed
            }
            TextEvent::Left if self.caret > 0 => {
                self.caret -= 1;
                Outcome::Changed
            }
            TextEvent::Right if self.caret < n => {
                self.caret += 1;
                Outcome::Changed
            }
            TextEvent::Home if self.caret > 0 => {
                self.caret = 0;
                Outcome::Changed
            }
            TextEvent::End if self.caret < n => {
                self.caret = n;
                Outcome::Changed
            }
            TextEvent::Up => Outcome::Move(-1),
            TextEvent::Down => Outcome::Move(1),
            TextEvent::Enter => Outcome::Submit,
            TextEvent::Escape | TextEvent::Closed => Outcome::Cancel,
            _ => Outcome::Unchanged,
        }
    }

    /// `with_caret` for a secret: a dot per character.
    pub fn dots_with_caret(&self) -> String {
        let dots = Edit {
            text: "\u{2022}".repeat(self.text.chars().count()),
            caret: self.caret,
        };
        dots.with_caret()
    }

    /// The text with a caret bar inserted, for drawing.
    pub fn with_caret(&self) -> String {
        let b = self.byte(self.caret);
        let mut s = String::with_capacity(self.text.len() + 3);
        s.push_str(&self.text[..b]);
        s.push('|');
        s.push_str(&self.text[b..]);
        s
    }
}

/// What a paste puts into a one-line field: the text's first line, without control characters;
/// the edit caps its length. Pure.
pub fn pasted(text: &str) -> impl Iterator<Item = char> + '_ {
    let line = text.trim().lines().next().unwrap_or("");
    line.chars().filter(|c| !c.is_control()).take(MAX_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use TextEvent::*;

    fn typed(s: &str) -> Edit {
        let mut e = Edit::default();
        for c in s.chars() {
            assert_eq!(e.apply(Char(c)), Outcome::Changed);
        }
        e
    }

    #[test]
    fn a_paste_is_one_plain_line() {
        let text = |s: &str| pasted(s).collect::<String>();
        assert_eq!(text("  kT9x\tQ2\r\nnext"), "kT9xQ2");
        assert_eq!(text("\r\n"), "");
        let long = "x".repeat(5_000);
        assert_eq!(text(&long).len(), MAX_CHARS);
    }

    #[test]
    fn typing_and_caret_moves() {
        let mut e = typed("in 5m té");
        assert_eq!(e.text(), "in 5m té");
        assert_eq!(e.apply(Backspace), Outcome::Changed);
        assert_eq!(e.text(), "in 5m t");
        assert_eq!(e.apply(Home), Outcome::Changed);
        assert_eq!(e.apply(Left), Outcome::Unchanged);
        assert_eq!(e.apply(Backspace), Outcome::Unchanged);
        assert_eq!(e.apply(Delete), Outcome::Changed);
        assert_eq!(e.text(), "n 5m t");
        e.apply(Char('☕'));
        assert_eq!(e.with_caret(), "☕|n 5m t");
        assert_eq!(e.dots_with_caret(), "•|••••••");
        assert_eq!(e.apply(End), Outcome::Changed);
        assert_eq!(e.apply(Right), Outcome::Unchanged);
        assert_eq!(e.apply(Enter), Outcome::Submit);
        assert_eq!(e.apply(Escape), Outcome::Cancel);
        assert_eq!(e.apply(Closed), Outcome::Cancel);
        assert_eq!(e.apply(Down), Outcome::Move(1));
        e.clear();
        assert_eq!(e.with_caret(), "|");
    }

    #[test]
    fn length_is_capped() {
        let mut e = typed(&"x".repeat(MAX_CHARS));
        assert_eq!(e.apply(Char('y')), Outcome::Unchanged);
        assert_eq!(e.text().chars().count(), MAX_CHARS);
    }
}
