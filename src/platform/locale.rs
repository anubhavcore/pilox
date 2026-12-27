//! The user's regional formats, as Windows' Region settings hold them: 12 or 24 hours, whether
//! the month or the day comes first, and degrees F or C. They dress what the user has not
//! chosen yet: the first run, Reset defaults and a new clock or widget.

use windows::core::PCWSTR;
use windows::Win32::Globalization::{
    GetLocaleInfoEx, LOCALE_SISO3166CTRYNAME, LOCALE_SSHORTDATE, LOCALE_SSHORTTIME,
};

use crate::modules::widgets::textclock::{Command, TextClock};
use crate::store::settings::Settings;

/// Where weather is told in degrees Fahrenheit (CLDR's list). Windows has no setting for it.
const FAHRENHEIT: [&str; 13] = [
    "US", "PR", "GU", "VI", "AS", "MP", "UM", "BS", "BZ", "KY", "PW", "FM", "MH",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub twelve_hour: bool,
    pub month_first: bool,
    pub fahrenheit: bool,
}

fn info(what: u32) -> String {
    let mut buf = [0u16; 80];
    // SAFETY: a live buffer that carries its length; a null name is the user's own locale.
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), what, Some(&mut buf)) };
    // The count includes the terminating NUL; 0 is a failure.
    String::from_utf16_lossy(&buf[..usize::try_from(n - 1).unwrap_or(0).min(buf.len())])
}

/// What Windows says now.
pub fn region() -> Region {
    from(
        &info(LOCALE_SSHORTTIME),
        &info(LOCALE_SSHORTDATE),
        &info(LOCALE_SISO3166CTRYNAME),
    )
}

/// The day and month of a short date in the user's order ("M/d", "dd.MM."), for
/// GetDateFormatEx.
pub fn day_month() -> String {
    without_year(&info(LOCALE_SSHORTDATE))
}

/// Pure core of [`region`]: the short time and date pictures and the country code.
fn from(time: &str, date: &str, country: &str) -> Region {
    Region {
        twelve_hour: unquoted(time).any(|c| c == 'h'),
        month_first: month_first(date),
        fahrenheit: FAHRENHEIT.contains(&country),
    }
}

/// The picture's characters outside its quoted words.
fn unquoted(picture: &str) -> impl Iterator<Item = char> + '_ {
    let mut quoted = false;
    picture.chars().filter(move |&c| {
        quoted ^= c == '\'';
        !quoted && c != '\''
    })
}

fn month_first(date: &str) -> bool {
    unquoted(date).find(|c| matches!(c, 'M' | 'd')) == Some('M')
}

/// A short date picture without its year, its quoted words and the marks they leave behind;
/// "dd/MM" when nothing of a date is left. Pure.
fn without_year(date: &str) -> String {
    let rest: String = unquoted(date).filter(|c| !matches!(c, 'y' | 'g')).collect();
    // A closing dot belongs to the month or day ("24.12."), the other marks stood by the year.
    let rest = rest
        .trim_start_matches(|c: char| !c.is_alphabetic())
        .trim_end_matches(|c: char| !c.is_alphabetic() && c != '.');
    if rest.contains('d') && rest.contains('M') {
        rest.to_owned()
    } else {
        "dd/MM".to_owned()
    }
}

impl Region {
    /// A new clock or widget takes the user's hours and date order.
    pub fn dress(self, look: &mut TextClock) {
        look.apply(Command::Hour12(self.twelve_hour));
        if self.month_first {
            look.month_first();
        }
    }

    /// Settings nobody has touched yet (the first run, Reset defaults).
    pub fn dress_settings(self, s: &mut Settings) {
        s.weather.fahrenheit = self.fahrenheit;
        s.clocks.iter_mut().for_each(|c| self.dress(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_are_read_from_windows_pictures() {
        let r = |t, d, c| {
            let r = from(t, d, c);
            (r.twelve_hour, r.month_first, r.fahrenheit)
        };
        assert_eq!(r("h:mm tt", "M/d/yyyy", "US"), (true, true, true));
        assert_eq!(r("HH:mm", "dd.MM.yyyy", "DE"), (false, false, false));
        assert_eq!(r("hh:mm tt", "dd-MM-yyyy", "IN"), (true, false, false));
        assert_eq!(r("tt h:mm", "yyyy-MM-dd", "KR"), (true, true, false));
        // French Canada writes its hour mark as a quoted word: still 24 hours.
        assert_eq!(r("HH 'h' mm", "yyyy-MM-dd", "CA"), (false, true, false));
        assert_eq!(r("", "", ""), (false, false, false));
    }

    #[test]
    fn the_year_leaves_no_marks_behind() {
        for (picture, want) in [
            ("M/d/yyyy", "M/d"),
            ("dd/MM/yyyy", "dd/MM"),
            ("dd.MM.yyyy", "dd.MM."),
            ("d. M. yyyy", "d. M."),
            ("yyyy-MM-dd", "MM-dd"),
            ("yyyy. MM. dd.", "MM. dd."),
            ("dd.MM.yyyy 'г.'", "dd.MM."),
            ("yyyy", "dd/MM"),
            ("", "dd/MM"),
        ] {
            assert_eq!(without_year(picture), want, "{picture}");
        }
    }

    #[test]
    fn untouched_settings_take_the_region() {
        let t = crate::modules::widgets::textclock::LocalTime {
            year: 2026,
            month: 12,
            day: 5,
            weekday: 6,
            hour: 17,
            minute: 5,
            second: 0,
            millis: 0,
        };
        let lines = |r: Region| {
            let mut s = Settings::default();
            r.dress_settings(&mut s);
            let l = &s.clocks[0].lines;
            (l[1].text(&t), l[2].text(&t), s.weather.fahrenheit)
        };
        let us = from("h:mm tt", "M/d/yyyy", "US");
        let want = ("DECEMBER  05,  2026.".into(), "- 5:05 PM -".into(), true);
        assert_eq!(lines(us), want);
        let de = from("HH:mm", "dd.MM.yyyy", "DE");
        let want = ("05  DECEMBER,  2026.".into(), "- 17:05 -".into(), false);
        assert_eq!(lines(de), want);
    }

    #[test]
    fn windows_answers() {
        assert!(day_month().contains('d') && day_month().contains('M'));
        let _ = region();
    }
}
