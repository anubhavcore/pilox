//! Reminder phrase grammar (ARCHITECTURE §9.10): text -> (when, what). Pure: no clock, no OS.
//!
//! Accepted time phrases, at the start or at the end of the input:
//!   in 20m | in 1h30m | in 90 minutes | in an hour
//!   at 5pm | at 5:30 pm | at 17:00 | at 5        (bare hour = next 5 o'clock, am or pm)
//!   today at 6pm | tomorrow | tomorrow 9:00 | tomorrow at 9am
//! Everything else in the input is the reminder text.

/// Reminder text is user input stored in SQLite and drawn as glyph geometry: capped.
const MAX_TEXT_CHARS: usize = 200;
const DAY_SECS: u32 = 86_400;
/// A typo such as "in 9999d" must not arm a timer years away.
const MAX_DELAY_SECS: u32 = 366 * DAY_SECS;
/// "tomorrow" with no time.
const DEFAULT_MORNING_MIN: u16 = 9 * 60;
/// Longest time phrase tried, in words ("in 1 hour 30 minutes 10 seconds" is 7).
const MAX_PHRASE_TOKENS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Day {
    /// No day given: the next time the clock shows this time.
    Next,
    Today,
    Tomorrow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    In {
        secs: u32,
    },
    At {
        day: Day,
        minute_of_day: u16,
        /// Bare hour such as "at 5": `minute_of_day` is the morning time and the evening one
        /// (12 h later) is equally valid; whichever comes first wins.
        either_half: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    pub when: When,
    /// May be empty; the caller supplies a default label.
    pub text: String,
}

impl When {
    /// Seconds from now until the reminder is due, given the local time of day in seconds.
    /// `None` for "today at <time already past>". Wall-clock arithmetic: a daylight-saving
    /// change between now and the due time shifts the result by that hour.
    pub fn delay_secs(self, now_secs_of_day: u32) -> Option<u32> {
        let now = now_secs_of_day % DAY_SECS;
        match self {
            When::In { secs } => Some(secs),
            When::At {
                day,
                minute_of_day,
                either_half,
            } => {
                let target = u32::from(minute_of_day) * 60;
                match day {
                    Day::Today => target.checked_sub(now).filter(|d| *d > 0),
                    Day::Tomorrow => Some(DAY_SECS - now + target),
                    Day::Next => {
                        let until = |t: u32| if t > now { t - now } else { t + DAY_SECS - now };
                        let first = until(target);
                        Some(if either_half {
                            first.min(until(target + DAY_SECS / 2))
                        } else {
                            first
                        })
                    }
                }
            }
        }
    }
}

/// Parses one line of user input. `None` when it contains no time phrase.
pub fn parse(input: &str) -> Option<Reminder> {
    let words: Vec<&str> = input.split_whitespace().collect();
    // Matching copy: lower case, sentence punctuation dropped ("call mom at 5pm.").
    let lowered: Vec<String> = words
        .iter()
        .map(|w| {
            w.trim_end_matches(['.', ',', '!', '?'])
                .to_ascii_lowercase()
        })
        .collect();
    let lower: Vec<&str> = lowered.iter().map(String::as_str).collect();
    let n = words.len();

    // Longest phrase at the start, so "in 1 h 30 m tea" does not stop at "in 1 h".
    for k in (1..=n.min(MAX_PHRASE_TOKENS)).rev() {
        if let Some(when) = phrase(&lower[..k]) {
            return Some(build(when, &words[k..]));
        }
    }
    // Then the longest phrase at the end that leaves some text before it.
    for i in n.saturating_sub(MAX_PHRASE_TOKENS).max(1)..n {
        if let Some(when) = phrase(&lower[i..]) {
            return Some(build(when, &words[..i]));
        }
    }
    None
}

fn build(when: When, words: &[&str]) -> Reminder {
    let text = words.join(" ").chars().take(MAX_TEXT_CHARS).collect();
    Reminder { when, text }
}

/// A complete time phrase; every token must be consumed.
fn phrase(t: &[&str]) -> Option<When> {
    let (first, rest) = t.split_first()?;
    match *first {
        "in" => duration(rest).map(|secs| When::In { secs }),
        "at" => clock(rest, false).map(|(minute_of_day, either_half)| When::At {
            day: Day::Next,
            minute_of_day,
            either_half,
        }),
        "today" => day_time(Day::Today, rest),
        "tomorrow" => day_time(Day::Tomorrow, rest),
        _ => None,
    }
}

fn day_time(day: Day, rest: &[&str]) -> Option<When> {
    let rest = match rest {
        ["at", r @ ..] => r,
        r => r,
    };
    if rest.is_empty() {
        // "today" alone names no time; "tomorrow" alone means tomorrow morning.
        return (day == Day::Tomorrow).then_some(When::At {
            day,
            minute_of_day: DEFAULT_MORNING_MIN,
            either_half: false,
        });
    }
    // With a day named, a bare hour is read on the 24-hour clock ("tomorrow 9" = 09:00).
    clock(rest, true).map(|(minute_of_day, _)| When::At {
        day,
        minute_of_day,
        either_half: false,
    })
}

/// "5pm", "5:30pm", "5 pm", "17:00", "9" -> (minute of day, bare-hour ambiguity).
fn clock(t: &[&str], literal_24h: bool) -> Option<(u16, bool)> {
    let (digits, pm) = match *t {
        [one] => match (one.strip_suffix("am"), one.strip_suffix("pm")) {
            (Some(d), _) => (d, Some(false)),
            (_, Some(d)) => (d, Some(true)),
            _ => (one, None),
        },
        [d, "am"] => (d, Some(false)),
        [d, "pm"] => (d, Some(true)),
        _ => return None,
    };
    let (h, m, colon) = match digits.split_once(':') {
        Some((h, m)) if m.len() == 2 => (num(h)?, num(m)?, true),
        Some(_) => return None,
        None => (num(digits)?, 0, false),
    };
    if m > 59 {
        return None;
    }
    match pm {
        Some(pm) if (1..=12).contains(&h) => {
            Some(((h % 12 + if pm { 12 } else { 0 }) * 60 + m, false))
        }
        Some(_) => None,
        None if h > 23 => None,
        None if !colon && !literal_24h && (1..=12).contains(&h) => Some((h % 12 * 60, true)),
        None => Some((h * 60 + m, false)),
    }
}

/// One or two ASCII digits.
fn num(s: &str) -> Option<u16> {
    if s.is_empty() || s.len() > 2 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// "20m", "1h30m", "90 minutes", "an hour", and sequences of those -> seconds.
fn duration(t: &[&str]) -> Option<u32> {
    let mut total = 0u64;
    let mut i = 0;
    while i < t.len() {
        let count = match t[i] {
            "a" | "an" => Some(1),
            s if s.len() <= 6 && !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
                s.parse::<u64>().ok()
            }
            _ => None,
        };
        if let Some(n) = count {
            let u = unit(t.get(i + 1)?)?;
            total = total.saturating_add(n * u64::from(u));
            i += 2;
        } else {
            total = total.saturating_add(compound(t[i])?);
            i += 1;
        }
    }
    u32::try_from(total)
        .ok()
        .filter(|s| (1..=MAX_DELAY_SECS).contains(s))
}

/// Digits and unit letters glued together, repeated: "20m", "1h30m", "90min".
fn compound(tok: &str) -> Option<u64> {
    let b = tok.as_bytes();
    let mut total = 0u64;
    let mut i = 0;
    while i < b.len() {
        let digits_from = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == digits_from || i - digits_from > 6 {
            return None;
        }
        let unit_from = i;
        while i < b.len() && b[i].is_ascii_alphabetic() {
            i += 1;
        }
        // Only ASCII bytes were consumed, so both indices are character boundaries.
        let n: u64 = tok[digits_from..unit_from].parse().ok()?;
        total = total.saturating_add(n * u64::from(unit(&tok[unit_from..i])?));
    }
    (total > 0).then_some(total)
}

fn unit(s: &str) -> Option<u32> {
    match s {
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(60),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(3600),
        "d" | "day" | "days" => Some(DAY_SECS),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: Day, h: u16, m: u16) -> When {
        When::At {
            day,
            minute_of_day: h * 60 + m,
            either_half: false,
        }
    }

    fn bare(h: u16) -> When {
        When::At {
            day: Day::Next,
            minute_of_day: h * 60,
            either_half: true,
        }
    }

    #[test]
    fn grammar_table() {
        let cases: &[(&str, When, &str)] = &[
            ("in 20m", When::In { secs: 1200 }, ""),
            ("in 20m stretch", When::In { secs: 1200 }, "stretch"),
            ("IN 20M Stretch", When::In { secs: 1200 }, "Stretch"),
            ("Call Mom in 2h", When::In { secs: 7200 }, "Call Mom"),
            ("in 1h30m tea", When::In { secs: 5400 }, "tea"),
            ("in 1 h 30 m tea", When::In { secs: 5400 }, "tea"),
            ("in 90 minutes", When::In { secs: 5400 }, ""),
            (
                "in an hour check oven",
                When::In { secs: 3600 },
                "check oven",
            ),
            ("in 45s", When::In { secs: 45 }, ""),
            ("in 2 days renew", When::In { secs: 172_800 }, "renew"),
            (
                "meet in the lobby in 20m",
                When::In { secs: 1200 },
                "meet in the lobby",
            ),
            ("at 5pm", at(Day::Next, 17, 0), ""),
            ("at 5:30 PM gym", at(Day::Next, 17, 30), "gym"),
            ("at 17:00", at(Day::Next, 17, 0), ""),
            ("at 9:05 call", at(Day::Next, 9, 5), "call"),
            ("at 12am", at(Day::Next, 0, 0), ""),
            ("at 12pm lunch", at(Day::Next, 12, 0), "lunch"),
            ("at 0", at(Day::Next, 0, 0), ""),
            ("at 5 leave", bare(5), "leave"),
            ("at 12", bare(0), ""),
            ("call mom at 5pm.", at(Day::Next, 17, 0), "call mom"),
            ("today at 6pm pay rent", at(Day::Today, 18, 0), "pay rent"),
            ("tomorrow 9:00 standup", at(Day::Tomorrow, 9, 0), "standup"),
            ("tomorrow at 9am", at(Day::Tomorrow, 9, 0), ""),
            ("tomorrow 5", at(Day::Tomorrow, 5, 0), ""),
            ("tomorrow standup", at(Day::Tomorrow, 9, 0), "standup"),
            (
                "submit report tomorrow",
                at(Day::Tomorrow, 9, 0),
                "submit report",
            ),
            ("café ☕ in 5m", When::In { secs: 300 }, "café ☕"),
        ];
        for (input, when, text) in cases {
            let r = parse(input).unwrap_or_else(|| panic!("no parse: {input:?}"));
            assert_eq!((r.when, r.text.as_str()), (*when, *text), "{input:?}");
        }
    }

    #[test]
    fn rejects_input_without_a_valid_time() {
        for input in [
            "",
            "   ",
            "hello",
            "in",
            "in 5",
            "in 0m",
            "in 5x",
            "in m",
            "in 400d",
            "in 9999999h",
            "at",
            "at 25:00",
            "at 13pm",
            "at 0pm",
            "at 5:7",
            "at 9:60",
            "at 123",
            "at pm",
            "today",
            "today lunch",
            "buy milk",
            "in ٣m",
        ] {
            assert_eq!(parse(input), None, "{input:?}");
        }
    }

    #[test]
    fn text_is_capped_on_a_character_boundary() {
        let long = "é".repeat(300);
        let r = parse(&format!("{long} in 5m")).unwrap();
        assert_eq!(r.text.chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn delays() {
        let h = |h: u32, m: u32| h * 3600 + m * 60;
        assert_eq!(When::In { secs: 90 }.delay_secs(h(23, 59)), Some(90));
        // Explicit time still ahead today, and already past (rolls to tomorrow).
        assert_eq!(at(Day::Next, 17, 0).delay_secs(h(10, 0)), Some(h(7, 0)));
        assert_eq!(at(Day::Next, 17, 0).delay_secs(h(18, 0)), Some(h(23, 0)));
        assert_eq!(at(Day::Next, 17, 0).delay_secs(h(17, 0)), Some(h(24, 0)));
        // Bare hour: the nearer of 05:00 and 17:00.
        assert_eq!(bare(5).delay_secs(h(10, 0)), Some(h(7, 0)));
        assert_eq!(bare(5).delay_secs(h(18, 0)), Some(h(11, 0)));
        assert_eq!(bare(5).delay_secs(h(3, 0)), Some(h(2, 0)));
        assert_eq!(bare(0).delay_secs(h(11, 30)), Some(h(0, 30)));
        assert_eq!(at(Day::Today, 18, 0).delay_secs(h(17, 30)), Some(h(0, 30)));
        assert_eq!(at(Day::Today, 18, 0).delay_secs(h(18, 0)), None);
        assert_eq!(at(Day::Today, 18, 0).delay_secs(h(19, 0)), None);
        assert_eq!(at(Day::Tomorrow, 9, 0).delay_secs(h(23, 0)), Some(h(10, 0)));
        assert_eq!(at(Day::Tomorrow, 9, 0).delay_secs(0), Some(h(33, 0)));
    }
}
