//! The Calendar card's model (Dot-Matrix Bento, Phase 2): Stitch's 7 x 15 dot matrix as week
//! columns (rows Monday to Sunday) from the week that holds the 1st of this month, so this
//! month is the high-contrast block on the left and the ten or so weeks after it follow
//! quietly, with the days of pending reminders marked; and the footer's summary. Pure: the
//! app passes today and the local days of the pending reminders.

use super::cells::{civil_from_days, days_from_civil, weekday_short};
use super::textclock::LocalTime;

/// Week columns on the card.
pub const WEEKS: usize = 15;
/// Dots on the card, column by column: `week * 7 + row`, row 0 Monday.
pub const CELLS: usize = WEEKS * 7;
/// The row labels down the right edge.
pub const ROWS: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// What one dot shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    /// Before the 1st, in the first column: not drawn.
    #[default]
    Blank,
    /// A day of this month already gone: solid ink.
    Gone,
    /// Today: lime.
    Today,
    /// A day still ahead in this month: the open dot.
    Ahead,
    /// A day after this month: the dim dot.
    Later,
    /// A day still ahead with a pending reminder: rose.
    Event,
}

/// What the Calendar card draws.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarFace {
    /// "Calendar — Dec".
    pub title: String,
    /// "SUN 06".
    pub date: String,
    pub marks: [Mark; CELLS],
    /// Left to right; the first goes when the card cannot fit them all.
    pub footer: Vec<String>,
}

/// A local date as a day number (days since 1970-01-01). Pure.
pub fn day_number(year: i64, month: u8, day: u8) -> i64 {
    days_from_civil(year, month, day)
}

/// The row of day number `day` (0 Monday; 1970-01-01 was a Thursday).
pub fn row_of(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

fn days_in_month(year: i64, month: u8) -> i64 {
    let (ny, nm) = if month >= 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    day_number(ny, nm, 1) - day_number(year, month, 1)
}

/// The ISO 8601 week of day number `day`: the year of its week's Thursday decides.
fn iso_week(day: i64) -> i64 {
    let thursday = day - row_of(day) + 3;
    let (year, _, _) = civil_from_days(thursday);
    (thursday - day_number(year, 1, 1)) / 7 + 1
}

/// The face for `today` with pending reminders on the local day numbers `events` (sorted, one
/// entry per reminder). Pure.
pub fn face(today: &LocalTime, events: &[i64]) -> CalendarFace {
    let (year, month, day) = (i64::from(today.year), today.month.clamp(1, 12), today.day);
    let first = day_number(year, month, 1);
    let now = day_number(year, month, day);
    let end_of_month = first + days_in_month(year, month);
    let start = first - row_of(first);
    let end = start + CELLS as i64;

    let mut marks = [Mark::Blank; CELLS];
    for (i, mark) in marks.iter_mut().enumerate() {
        let d = start + i as i64;
        *mark = if d < first {
            Mark::Blank
        } else if d < now {
            Mark::Gone
        } else if d == now {
            Mark::Today
        } else if events.binary_search(&d).is_ok() {
            Mark::Event
        } else if d < end_of_month {
            Mark::Ahead
        } else {
            Mark::Later
        };
    }

    let mut footer = vec![
        format!("WEEK {}", iso_week(now)),
        format!("DAY {day} OF {}", end_of_month - first),
    ];
    let ahead = &events[events.partition_point(|e| *e < now)..];
    match ahead.first() {
        None => footer.push("NO EVENTS".to_string()),
        Some(&next) => {
            let shown = ahead.iter().take_while(|e| **e < end).count();
            match shown {
                0 => {}
                1 => footer.push("1 EVENT".to_string()),
                n => footer.push(format!("{n} EVENTS")),
            }
            footer.push(next_label(now, next));
        }
    }

    let weekday = weekday_short(((row_of(now) + 1) % 7) as u8);
    CalendarFace {
        title: format!("Calendar \u{2014} {}", MONTHS[usize::from(month) - 1]),
        date: format!("{weekday} {day:02}"),
        marks,
        footer,
    }
}

/// The next reminder's day as the footer names it: "NEXT TODAY", "NEXT WED 09" in this
/// month, "NEXT JAN 14" after it.
fn next_label(now: i64, next: i64) -> String {
    if next == now {
        return "NEXT TODAY".to_string();
    }
    let (_, nm, nd) = civil_from_days(next);
    let (_, m, _) = civil_from_days(now);
    if nm == m && next - now < 31 {
        let weekday = weekday_short(((row_of(next) + 1) % 7) as u8);
        format!("NEXT {weekday} {nd:02}")
    } else {
        let month = MONTHS[usize::from(nm.clamp(1, 12)) - 1].to_ascii_uppercase();
        format!("NEXT {month} {nd:02}")
    }
}

/// Milliseconds to the next local midnight: the card's only wake. Pure.
pub fn ms_to_midnight(t: &LocalTime) -> u32 {
    let elapsed = (u32::from(t.hour.min(23)) * 3600
        + u32::from(t.minute.min(59)) * 60
        + u32::from(t.second.min(59)))
        * 1000
        + u32::from(t.millis.min(999));
    (86_400_000 - elapsed).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: u16, month: u8, day: u8) -> LocalTime {
        LocalTime {
            year,
            month,
            day,
            weekday: 0,
            hour: 9,
            minute: 30,
            second: 0,
            millis: 0,
        }
    }

    fn d(y: i64, m: u8, day: u8) -> i64 {
        day_number(y, m, day)
    }

    #[test]
    fn this_month_starts_the_grid_on_its_weekday_row() {
        // 2026-12-01 is a Tuesday; today is Sunday the 6th.
        let f = face(&at(2026, 12, 6), &[]);
        assert_eq!(f.title, "Calendar \u{2014} Dec");
        assert_eq!(f.date, "SUN 06");
        assert_eq!(f.marks[0], Mark::Blank, "Mon 30 Nov");
        assert!(f.marks[1..6].iter().all(|m| *m == Mark::Gone), "1st to 5th");
        assert_eq!(f.marks[6], Mark::Today);
        // The 31st is a Thursday in the fifth column; 1 January follows, dim.
        assert_eq!(f.marks[4 * 7 + 3], Mark::Ahead);
        assert_eq!(f.marks[4 * 7 + 4], Mark::Later);
        assert_eq!(f.marks[CELLS - 1], Mark::Later);
        assert_eq!(f.marks.iter().filter(|m| **m == Mark::Blank).count(), 1);
    }

    #[test]
    fn a_month_starting_on_monday_has_no_blank_dot() {
        // 2027-03-01 is a Monday.
        let f = face(&at(2027, 3, 1), &[]);
        assert_eq!(f.marks[0], Mark::Today);
        assert!(!f.marks.contains(&Mark::Blank));
        assert!(!f.marks.contains(&Mark::Gone));
    }

    #[test]
    fn reminders_mark_only_the_days_still_ahead() {
        let today = at(2026, 12, 6);
        let events = [
            d(2026, 12, 2),
            d(2026, 12, 6),
            d(2026, 12, 9),
            d(2026, 12, 9),
            d(2027, 1, 14),
            d(2027, 6, 1),
        ];
        let f = face(&today, &events);
        assert_eq!(
            f.marks[2],
            Mark::Gone,
            "an overdue reminder stays a gone day"
        );
        assert_eq!(f.marks[6], Mark::Today);
        assert_eq!(f.marks[9], Mark::Event, "Wed 9");
        let jan14 = (d(2027, 1, 14) - d(2026, 11, 30)) as usize;
        assert_eq!(f.marks[jan14], Mark::Event);
        assert_eq!(f.marks.iter().filter(|m| **m == Mark::Event).count(), 2);
        // Today's, two on the 9th and January's are in the grid; June's is not.
        assert_eq!(
            f.footer,
            ["WEEK 49", "DAY 6 OF 31", "4 EVENTS", "NEXT TODAY"]
        );
    }

    #[test]
    fn the_footer_names_the_next_reminder_or_says_no_events() {
        let today = at(2026, 12, 6);
        assert_eq!(
            face(&today, &[]).footer,
            ["WEEK 49", "DAY 6 OF 31", "NO EVENTS"]
        );
        assert_eq!(
            face(&today, &[d(2026, 12, 2)]).footer,
            ["WEEK 49", "DAY 6 OF 31", "NO EVENTS"],
            "an overdue reminder is not ahead"
        );
        assert_eq!(
            face(&today, &[d(2026, 12, 9)]).footer,
            ["WEEK 49", "DAY 6 OF 31", "1 EVENT", "NEXT WED 09"]
        );
        assert_eq!(face(&today, &[d(2027, 1, 14)]).footer[3], "NEXT JAN 14");
        // Beyond the grid: no count, only when.
        assert_eq!(
            face(&today, &[d(2027, 6, 1)]).footer,
            ["WEEK 49", "DAY 6 OF 31", "NEXT JUN 01"]
        );
    }

    #[test]
    fn iso_weeks_cross_the_year_boundary() {
        assert_eq!(iso_week(d(2026, 12, 6)), 49);
        assert_eq!(iso_week(d(2026, 12, 31)), 53);
        assert_eq!(
            iso_week(d(2027, 1, 3)),
            53,
            "2027's first days are 2026's week 53"
        );
        assert_eq!(iso_week(d(2027, 1, 4)), 1);
        assert_eq!(iso_week(d(2024, 12, 30)), 1, "2025's week 1 starts in 2024");
    }

    #[test]
    fn month_lengths_and_february() {
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(days_in_month(2027, 2), 28);
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(face(&at(2028, 2, 29), &[]).footer[1], "DAY 29 OF 29");
    }

    #[test]
    fn the_only_wake_is_midnight() {
        let mut t = at(2026, 12, 6);
        assert_eq!(ms_to_midnight(&t), (14 * 3600 + 30 * 60) * 1000);
        t.hour = 23;
        t.minute = 59;
        t.second = 59;
        t.millis = 999;
        assert_eq!(ms_to_midnight(&t), 1);
        t.hour = 0;
        t.minute = 0;
        t.second = 0;
        t.millis = 0;
        assert_eq!(ms_to_midnight(&t), 86_400_000);
    }
}
