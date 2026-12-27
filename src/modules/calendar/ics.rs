//! iCalendar (RFC 5545) reduced to what the island needs: the timed events of the next days,
//! with recurrences, time zones, moved and cancelled occurrences, and a link to join. Pure.

use std::collections::HashSet;

use super::{Event, MAX_EVENTS};

const DAY: i64 = 86_400;
/// Longest title kept, characters.
const MAX_TITLE: usize = 80;
/// Days walked at most to count a `COUNT` rule.
const MAX_COUNT_DAYS: i64 = 4000;

/// Hosts whose links join a meeting (and their subdomains).
const MEETING_HOSTS: [&str; 9] = [
    "meet.google.com",
    "zoom.us",
    "zoom.com",
    "teams.microsoft.com",
    "teams.live.com",
    "webex.com",
    "whereby.com",
    "gotomeeting.com",
    "meet.jit.si",
];

/// Days from 1970-01-01 to a civil date. Pure.
fn days_of(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    y.div_euclid(400) * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// The civil date `(year, month, day)` of a day number. Pure.
fn date_of(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + z.div_euclid(146_097) * 400 + i64::from(m <= 2);
    (y, m, doy - (153 * mp + 2) / 5 + 1)
}

/// Monday 0 .. Sunday 6. Pure.
fn weekday(days: i64) -> i64 {
    (days + 3).rem_euclid(7)
}

fn month_len(y: i64, m: i64) -> i64 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    days_of(ny, nm, 1) - days_of(y, m, 1)
}

/// The `nth` (negative: from the end) `wd` of a month, as a day number. Pure.
fn nth_weekday(y: i64, m: i64, nth: i64, wd: i64) -> Option<i64> {
    let first = days_of(y, m, 1);
    let len = month_len(y, m);
    let d = if nth > 0 {
        first + (wd - weekday(first)).rem_euclid(7) + (nth - 1) * 7
    } else {
        let last = first + len - 1;
        last - (weekday(last) - wd).rem_euclid(7) + (nth + 1) * 7
    };
    (d >= first && d < first + len).then_some(d)
}

fn day_code(s: &str) -> Option<i64> {
    ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
        .iter()
        .position(|d| *d == s)
        .map(|i| i as i64)
}

/// `BYDAY` entries: "MO", "2TU", "-1FR" as (nth or 0, weekday).
fn by_days(v: &str) -> Vec<(i64, i64)> {
    v.split(',')
        .filter_map(|p| {
            let cut = p.len().checked_sub(2)?;
            let (n, d) = (p.get(..cut)?, p.get(cut..)?);
            let n = if n.is_empty() { 0 } else { n.parse().ok()? };
            Some((n, day_code(d)?))
        })
        .collect()
}

/// One unfolded property: its name, parameters and value.
struct Prop<'a> {
    name: &'a str,
    params: &'a str,
    value: &'a str,
}

fn prop(line: &str) -> Option<Prop<'_>> {
    // The value starts at the first colon outside quotes.
    let mut quoted = false;
    let colon = line.bytes().position(|b| {
        quoted ^= b == b'"';
        b == b':' && !quoted
    })?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let (name, params) = head.split_once(';').unwrap_or((head, ""));
    Some(Prop {
        name,
        params,
        value,
    })
}

fn param<'a>(params: &'a str, name: &str) -> Option<&'a str> {
    params
        .split(';')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim_matches('"'))
}

/// "20261223T143000" as seconds since 1970 on its own wall clock. A date alone is None: all-day
/// entries are not meetings.
fn wall(v: &str) -> Option<i64> {
    let v = v.strip_suffix('Z').unwrap_or(v);
    if v.len() != 15 || !v.is_ascii() || v.as_bytes()[8] != b'T' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| v.get(r)?.parse::<i64>().ok();
    let (m, d) = (n(4..6)?, n(6..8)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_of(n(0..4)?, m, d) * DAY + n(9..11)? * 3600 + n(11..13)? * 60 + n(13..15)?)
}

/// The last second of a date without a time ("20261225"), on its own wall clock.
fn date_end(v: &str) -> Option<i64> {
    wall(&format!("{v}T235959"))
}

/// "+0530" in seconds.
fn utc_offset(v: &str) -> Option<i64> {
    let (sign, d) = match v.as_bytes().first()? {
        b'-' => (-1, &v[1..]),
        b'+' => (1, &v[1..]),
        _ => (1, v),
    };
    let h: i64 = d.get(0..2)?.parse().ok()?;
    let m: i64 = d.get(2..4)?.parse().ok()?;
    Some(sign * (h * 3600 + m * 60))
}

/// One STANDARD or DAYLIGHT part of a VTIMEZONE.
#[derive(Default)]
struct Shift {
    from_wall: i64,
    before: i64,
    after: i64,
    /// Every year: month, nth, weekday.
    rule: Option<(i64, i64, i64)>,
    /// The rule's last change comes no later (its UNTIL as written).
    until: Option<String>,
}

impl Shift {
    /// Whether the change at `onset` (on the clock before it) still belongs to the rule.
    fn runs(&self, onset: i64) -> bool {
        let Some(u) = &self.until else {
            return true;
        };
        match wall(u) {
            Some(w) if u.ends_with('Z') => onset - self.before <= w,
            Some(w) => onset <= w,
            None => date_end(u).is_none_or(|w| onset <= w),
        }
    }
}

struct Zone {
    id: String,
    shifts: Vec<Shift>,
}

impl Zone {
    /// Seconds east of UTC on this zone's wall clock `w`.
    fn offset(&self, w: i64) -> i64 {
        let (year, ..) = date_of(w.div_euclid(DAY));
        let mut best: Option<(i64, i64)> = None;
        for s in &self.shifts {
            let clock = s.from_wall.rem_euclid(DAY);
            let onsets = match s.rule {
                Some((m, n, wd)) => {
                    // A rule that is over still made the last change of a zone that gave
                    // summer time up: its final years count as well.
                    let end = s.until.as_deref().and_then(|u| u.get(..4)?.parse().ok());
                    let end: i64 = end.unwrap_or(year);
                    [year, year - 1, end, end - 1]
                        .map(|y| nth_weekday(y, m, n, wd).map(|d| d * DAY + clock))
                }
                None => [Some(s.from_wall), None, None, None],
            };
            for o in onsets.into_iter().flatten() {
                let past = o <= w && o >= s.from_wall && s.runs(o);
                if past && best.is_none_or(|(b, _)| o > b) {
                    best = Some((o, s.after));
                }
            }
        }
        best.map_or_else(|| self.shifts.first().map_or(0, |s| s.before), |b| b.1)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

struct Rule {
    freq: Freq,
    every: i64,
    days: Vec<(i64, i64)>,
    month_days: Vec<i64>,
    months: Vec<i64>,
    /// Which of a period's matching days count (1 the first, -1 the last); empty: all.
    positions: Vec<i64>,
    until: Option<String>,
    count: Option<i64>,
    /// Weekday a week starts on.
    week_start: i64,
}

fn rule(v: &str) -> Option<Rule> {
    let get = |k: &str| {
        v.split(';')
            .filter_map(|p| p.split_once('='))
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v)
    };
    let list = |k: &str| -> Vec<i64> {
        get(k)
            .map(|v| v.split(',').filter_map(|n| n.parse().ok()).collect())
            .unwrap_or_default()
    };
    Some(Rule {
        freq: match get("FREQ")? {
            "DAILY" => Freq::Daily,
            "WEEKLY" => Freq::Weekly,
            "MONTHLY" => Freq::Monthly,
            "YEARLY" => Freq::Yearly,
            _ => return None,
        },
        every: get("INTERVAL")
            .and_then(|n| n.parse().ok())
            .unwrap_or(1)
            .max(1),
        days: get("BYDAY").map(by_days).unwrap_or_default(),
        month_days: list("BYMONTHDAY"),
        months: list("BYMONTH"),
        positions: list("BYSETPOS"),
        until: get("UNTIL").map(str::to_owned),
        count: get("COUNT").and_then(|n| n.parse().ok()),
        week_start: get("WKST").and_then(day_code).unwrap_or(0),
    })
}

impl Rule {
    /// Whether the series that began on day `start` has an occurrence on day `d`.
    fn on(&self, start: i64, d: i64) -> bool {
        d >= start && self.matches(start, d) && (self.positions.is_empty() || self.placed(start, d))
    }

    /// Whether `d`, a matching day, stands at one of `positions` among its period's.
    fn placed(&self, start: i64, d: i64) -> bool {
        let (y, m, _) = date_of(d);
        let period = match self.freq {
            Freq::Daily => d..d + 1,
            Freq::Weekly => {
                let first = d - (weekday(d) - self.week_start).rem_euclid(7);
                first..first + 7
            }
            Freq::Monthly => days_of(y, m, 1)..days_of(y, m, 1) + month_len(y, m),
            Freq::Yearly => days_of(y, 1, 1)..days_of(y + 1, 1, 1),
        };
        // The period counts from its own first day, also when the series began later.
        let all: Vec<i64> = period.filter(|&x| self.matches(start, x)).collect();
        let len = all.len() as i64;
        let at = all.iter().position(|&x| x == d).map(|i| i as i64 + 1);
        at.is_some_and(|i| self.positions.iter().any(|&p| p == i || p == i - len - 1))
    }

    /// Whether the rule's parts other than its positions, end and count allow day `d`.
    fn matches(&self, start: i64, d: i64) -> bool {
        let ((sy, sm, sd), (y, m, day)) = (date_of(start), date_of(d));
        if !self.months.is_empty() && !self.months.contains(&m) {
            return false;
        }
        let any_day = |days: &[(i64, i64)]| days.iter().any(|(_, w)| *w == weekday(d));
        // The day of the month a monthly (or yearly) rule lands on.
        let in_month = || {
            if !self.days.is_empty() {
                return self.days.iter().any(|&(n, w)| match n {
                    0 => w == weekday(d),
                    n => nth_weekday(y, m, n, w) == Some(d),
                });
            }
            if !self.month_days.is_empty() {
                let len = month_len(y, m);
                return self
                    .month_days
                    .iter()
                    .any(|&n| day == if n < 0 { len + 1 + n } else { n });
            }
            day == sd
        };
        match self.freq {
            Freq::Daily => {
                (d - start) % self.every == 0 && (self.days.is_empty() || any_day(&self.days))
            }
            Freq::Weekly => {
                let week =
                    |x: i64| (x - (weekday(x) - self.week_start).rem_euclid(7)).div_euclid(7);
                (week(d) - week(start)) % self.every == 0
                    && if self.days.is_empty() {
                        weekday(d) == weekday(start)
                    } else {
                        any_day(&self.days)
                    }
            }
            Freq::Monthly => ((y - sy) * 12 + m - sm) % self.every == 0 && in_month(),
            Freq::Yearly => {
                (y - sy) % self.every == 0 && (!self.months.is_empty() || m == sm) && in_month()
            }
        }
    }
}

/// A wall-clock time and the zone it is told in ("" the PC's, "UTC").
#[derive(Clone, Default)]
struct Stamp {
    wall: i64,
    zone: String,
}

#[derive(Default)]
struct Raw {
    uid: String,
    start: Option<Stamp>,
    end: Option<Stamp>,
    rule: Option<Rule>,
    except: Vec<Stamp>,
    /// This entry replaces the series' occurrence at that time.
    replaces: Option<Stamp>,
    cancelled: bool,
    title: String,
    /// Where a link may be, best first.
    links: [String; 4],
}

fn stamp(p: &Prop<'_>, v: &str) -> Option<Stamp> {
    Some(Stamp {
        wall: wall(v)?,
        zone: if v.ends_with('Z') {
            "UTC".to_owned()
        } else {
            param(p.params, "TZID").unwrap_or("").to_owned()
        },
    })
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(c) => out.push(c),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// The host of an https link. Pure.
fn host(link: &str) -> Option<&str> {
    let rest = link.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let h = &rest[..end];
    // "user@host" and ports are not something a meeting link has.
    (!h.is_empty() && !h.contains(['@', ':', '\\'])).then_some(h)
}

/// The first link in `text` that joins a meeting. Pure.
pub fn meeting_link(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(i) = rest.find("https://") {
        let tail = &rest[i..];
        let end = tail
            .find(|c: char| c.is_whitespace() || c.is_control() || "<>\"'()[]{}|".contains(c))
            .unwrap_or(tail.len());
        let link = tail[..end].trim_end_matches(['.', ',', ';', '!']);
        let joins = host(link).is_some_and(|h| {
            let h = h.to_ascii_lowercase();
            MEETING_HOSTS
                .iter()
                .any(|m| h == *m || h.strip_suffix(m).is_some_and(|s| s.ends_with('.')))
        });
        if joins {
            return Some(link.to_owned());
        }
        rest = &tail[end.max(8)..];
    }
    None
}

/// The timed events that end after `now` and start before `now + span` (unix seconds), soonest
/// first. `clock` turns a wall clock into unix seconds in a zone the calendar only names, or on
/// this PC ("") for times without a zone. Pure.
pub fn upcoming(text: &str, now: i64, span: i64, clock: impl Fn(&str, i64) -> i64) -> Vec<Event> {
    let (raws, zones) = read(text);
    let utc = |s: &Stamp| -> i64 {
        match s.zone.as_str() {
            "UTC" => s.wall,
            z => match zones.iter().find(|x| x.id == z) {
                Some(x) if !x.shifts.is_empty() => s.wall - x.offset(s.wall),
                _ => clock(z, s.wall),
            },
        }
    };
    let moved: HashSet<(&str, i64)> = raws
        .iter()
        .filter_map(|r| Some((r.uid.as_str(), utc(r.replaces.as_ref()?))))
        .collect();
    let mut out: Vec<Event> = Vec::new();
    for r in raws.iter().filter(|r| !r.cancelled) {
        let Some(start) = &r.start else {
            continue;
        };
        let first = utc(start);
        let long = r.end.as_ref().map_or(3600, |e| utc(e) - first).max(0);
        let mut add = |at: i64| {
            if at + long > now && at < now + span {
                out.push(Event {
                    start: at,
                    title: r.title.clone(),
                    link: r.links.iter().find_map(|l| meeting_link(l)),
                });
            }
        };
        let Some(rule) = &r.rule else {
            add(first);
            continue;
        };
        let except: HashSet<i64> = r.except.iter().map(&utc).collect();
        let until = rule.until.as_ref().map(|u| match wall(u) {
            Some(w) => utc(&Stamp {
                wall: w,
                zone: if u.ends_with('Z') {
                    "UTC".into()
                } else {
                    start.zone.clone()
                },
            }),
            // A date: that whole day still counts, on the event's own clock.
            None => date_end(u).map_or(i64::MAX, |wall| {
                utc(&Stamp {
                    wall,
                    ..start.clone()
                })
            }),
        });
        let (day0, time) = (start.wall.div_euclid(DAY), start.wall.rem_euclid(DAY));
        // Zones differ by at most a day either way.
        let from = (now - long).div_euclid(DAY) - 1;
        for d in from.max(day0)..=(now + span).div_euclid(DAY) + 1 {
            // DTSTART is the first occurrence even when the rule itself would skip it.
            if d != day0 && !rule.on(day0, d) {
                continue;
            }
            if let Some(n) = rule.count {
                if d - day0 > MAX_COUNT_DAYS {
                    break;
                }
                let before = (day0..d).filter(|&x| x == day0 || rule.on(day0, x)).count();
                if before as i64 >= n {
                    break;
                }
            }
            let at = utc(&Stamp {
                wall: d * DAY + time,
                ..start.clone()
            });
            let skip = except.contains(&at) || moved.contains(&(r.uid.as_str(), at));
            if !skip && until.is_none_or(|u| at <= u) {
                add(at);
            }
        }
    }
    out.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.title.cmp(&b.title)));
    out.dedup();
    out.truncate(MAX_EVENTS);
    out
}

/// The VEVENTs and VTIMEZONEs of a calendar.
fn read(text: &str) -> (Vec<Raw>, Vec<Zone>) {
    // Long lines continue on the next one after a space or a tab.
    let text = text.replace("\r\n", "\n");
    let text = text.replace("\n ", "").replace("\n\t", "");
    let (mut raws, mut zones) = (Vec::new(), Vec::<Zone>::new());
    let mut ev: Option<Raw> = None;
    let mut shift: Option<Shift> = None;
    // Alarms inside an event have their own properties.
    let mut alarm = false;
    for p in text.lines().filter_map(prop) {
        match (p.name, p.value) {
            ("BEGIN", "VEVENT") => ev = Some(Raw::default()),
            ("END", "VEVENT") => raws.extend(ev.take()),
            ("BEGIN", "VALARM") => alarm = true,
            ("END", "VALARM") => alarm = false,
            ("BEGIN", "VTIMEZONE") => zones.push(Zone {
                id: String::new(),
                shifts: Vec::new(),
            }),
            ("BEGIN", "STANDARD" | "DAYLIGHT") => shift = Some(Shift::default()),
            ("END", "STANDARD" | "DAYLIGHT") => {
                if let (Some(z), Some(s)) = (zones.last_mut(), shift.take()) {
                    z.shifts.push(s);
                }
            }
            _ => {}
        }
        if let Some(s) = &mut shift {
            match p.name {
                "DTSTART" => s.from_wall = wall(p.value).unwrap_or(0),
                "TZOFFSETFROM" => s.before = utc_offset(p.value).unwrap_or(0),
                "TZOFFSETTO" => s.after = utc_offset(p.value).unwrap_or(0),
                "RRULE" => {
                    if let Some(r) = rule(p.value) {
                        s.rule = r
                            .days
                            .first()
                            .zip(r.months.first())
                            .map(|(&(n, wd), &m)| (m, if n == 0 { 1 } else { n }, wd));
                        s.until = r.until;
                    }
                }
                _ => {}
            }
        } else if let (Some(e), false) = (&mut ev, alarm) {
            match p.name {
                "UID" => p.value.clone_into(&mut e.uid),
                "DTSTART" => e.start = stamp(&p, p.value),
                "DTEND" => e.end = stamp(&p, p.value),
                "RRULE" => e.rule = rule(p.value),
                "EXDATE" => e
                    .except
                    .extend(p.value.split(',').filter_map(|v| stamp(&p, v))),
                "RECURRENCE-ID" => e.replaces = stamp(&p, p.value),
                "STATUS" => e.cancelled = p.value.eq_ignore_ascii_case("CANCELLED"),
                "SUMMARY" => {
                    let t = unescape(p.value);
                    e.title = t
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(MAX_TITLE)
                        .collect();
                }
                "X-GOOGLE-CONFERENCE" | "X-MICROSOFT-SKYPETEAMSMEETINGURL" => {
                    e.links[0] = unescape(p.value);
                }
                "LOCATION" => e.links[1] = unescape(p.value),
                "URL" => e.links[2] = unescape(p.value),
                "DESCRIPTION" => e.links[3] = unescape(p.value),
                _ => {}
            }
        } else if let ("TZID", Some(z)) = (p.name, zones.last_mut()) {
            p.value.clone_into(&mut z.id);
        }
    }
    (raws, zones)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3600;

    /// A unix time from UTC parts.
    fn t(y: i64, m: i64, d: i64, h: i64, min: i64) -> i64 {
        days_of(y, m, d) * DAY + h * HOUR + min * 60
    }

    fn cal(events: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\n\
             BEGIN:DAYLIGHT\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nDTSTART:19700329T020000\r\n\
             RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nEND:DAYLIGHT\r\n\
             BEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nDTSTART:19701025T030000\r\n\
             RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
             {events}END:VCALENDAR\r\n"
        )
    }

    fn event(body: &str) -> String {
        format!("BEGIN:VEVENT\r\n{body}\r\nEND:VEVENT\r\n")
    }

    /// The PC is in India: 5:30 ahead.
    fn starts(text: &str, now: i64, span: i64) -> Vec<i64> {
        upcoming(text, now, span, |zone, w| match zone {
            "Eastern Standard Time" => w + 5 * HOUR,
            _ => w - 19_800,
        })
        .iter()
        .map(|e| e.start)
        .collect()
    }

    #[test]
    fn dates_go_both_ways() {
        for d in [-1000, 0, 59, 11_016, 20_810] {
            let (y, m, day) = date_of(d);
            assert_eq!(days_of(y, m, day), d);
        }
        assert_eq!(weekday(days_of(2026, 12, 23)), 2, "a Wednesday");
        let last_friday = nth_weekday(2026, 12, -1, 4);
        assert_eq!(last_friday, Some(days_of(2026, 12, 25)));
        assert_eq!(nth_weekday(2026, 2, 5, 0), None);
    }

    #[test]
    fn single_events_in_every_kind_of_zone() {
        let now = t(2026, 12, 23, 8, 0);
        let z = cal(&event(
            "SUMMARY:A\r\nDTSTART:20261223T090000Z\r\nDTEND:20261223T100000Z",
        ));
        assert_eq!(starts(&z, now, DAY), [t(2026, 12, 23, 9, 0)]);
        let berlin = cal(&event(
            "SUMMARY:A\r\nDTSTART;TZID=Europe/Berlin:20261223T100000",
        ));
        assert_eq!(starts(&berlin, now, DAY), [t(2026, 12, 23, 9, 0)]);
        // No zone at all: this PC's clock.
        let here = cal(&event("SUMMARY:A\r\nDTSTART:20261223T143000"));
        assert_eq!(starts(&here, now, DAY), [t(2026, 12, 23, 9, 0)]);
        // A zone that is only named, as some programs write it.
        let named = cal(&event(
            "SUMMARY:A\r\nDTSTART;TZID=\"Eastern Standard Time\":20261223T040000",
        ));
        assert_eq!(starts(&named, now, DAY), [t(2026, 12, 23, 9, 0)]);
        let all_day = cal(&event("SUMMARY:A\r\nDTSTART;VALUE=DATE:20261223"));
        assert!(starts(&all_day, now, DAY).is_empty());
        let past = cal(&event(
            "SUMMARY:A\r\nDTSTART:20261223T060000Z\r\nDTEND:20261223T070000Z",
        ));
        assert!(starts(&past, now, DAY).is_empty());
        let gone = cal(&event(
            "SUMMARY:A\r\nSTATUS:CANCELLED\r\nDTSTART:20261223T090000Z",
        ));
        assert!(starts(&gone, now, DAY).is_empty());
    }

    #[test]
    fn summer_time_moves_a_weekly_meeting() {
        let body = "SUMMARY:A\r\nDTSTART;TZID=Europe/Berlin:20260105T100000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE";
        let c = cal(&event(body));
        assert_eq!(starts(&c, t(2026, 1, 7, 0, 0), DAY), [t(2026, 1, 7, 9, 0)]);
        assert_eq!(starts(&c, t(2026, 7, 6, 0, 0), DAY), [t(2026, 7, 6, 8, 0)]);
        assert!(
            starts(&c, t(2026, 7, 7, 0, 0), DAY - HOUR).is_empty(),
            "no Tuesday"
        );
    }

    #[test]
    fn series_with_gaps_moves_and_ends() {
        let series = event(
            "UID:x\r\nSUMMARY:A\r\nDTSTART:20261201T090000Z\r\nRRULE:FREQ=DAILY;UNTIL=20261225T235959Z\r\n\
             EXDATE:20261223T090000Z",
        );
        let moved = event(
            "UID:x\r\nSUMMARY:B\r\nRECURRENCE-ID:20261224T090000Z\r\nDTSTART:20261224T150000Z",
        );
        let c = cal(&format!("{series}{moved}"));
        let got = starts(&c, t(2026, 12, 22, 0, 0), 5 * DAY);
        assert_eq!(
            got,
            [
                t(2026, 12, 22, 9, 0),
                t(2026, 12, 24, 15, 0),
                t(2026, 12, 25, 9, 0)
            ]
        );
        let count = cal(&event(
            "SUMMARY:A\r\nDTSTART:20261221T090000Z\r\nRRULE:FREQ=DAILY;COUNT=3",
        ));
        assert_eq!(starts(&count, t(2026, 12, 21, 0, 0), 7 * DAY).len(), 3);
        let fortnight = cal(&event(
            "SUMMARY:A\r\nDTSTART:20261209T090000Z\r\nRRULE:FREQ=WEEKLY;INTERVAL=2",
        ));
        assert_eq!(
            starts(&fortnight, t(2026, 12, 14, 0, 0), 14 * DAY),
            [t(2026, 12, 23, 9, 0)]
        );
        let monthly = cal(&event(
            "SUMMARY:A\r\nDTSTART:20260130T090000Z\r\nRRULE:FREQ=MONTHLY;BYDAY=-1FR",
        ));
        assert_eq!(
            starts(&monthly, t(2026, 12, 20, 0, 0), 7 * DAY),
            [t(2026, 12, 25, 9, 0)]
        );
        let yearly = cal(&event(
            "SUMMARY:A\r\nDTSTART:20201223T090000Z\r\nRRULE:FREQ=YEARLY",
        ));
        assert_eq!(
            starts(&yearly, t(2026, 12, 23, 0, 0), DAY),
            [t(2026, 12, 23, 9, 0)]
        );
    }

    #[test]
    fn titles_and_links_survive_folding_and_escapes() {
        let c = cal(&event(
            "SUMMARY:Design\\, sync\\nweekly\r\nDTSTART:20261223T090000Z\r\n\
             DESCRIPTION:Agenda: https://example.com/a\\nJoin https://us02web.zo\r\n om.us/j/123?pwd=x.\r\n\
             BEGIN:VALARM\r\nDESCRIPTION:https://zoom.us/alarm\r\nEND:VALARM",
        ));
        let e = &upcoming(&c, t(2026, 12, 23, 8, 0), DAY, |_, w| w)[0];
        assert_eq!(e.title, "Design, sync weekly");
        assert_eq!(
            e.link.as_deref(),
            Some("https://us02web.zoom.us/j/123?pwd=x")
        );
    }

    #[test]
    fn only_meeting_hosts_are_joined() {
        assert!(meeting_link("https://meet.google.com/abc-defg-hij").is_some());
        assert!(meeting_link("<https://teams.microsoft.com/l/meetup-join/19%3a>").is_some());
        for bad in [
            "https://zoom.us.evil.example/j/1",
            "https://notzoom.us/j/1",
            "https://zoom.us@evil.example/",
            "http://zoom.us/j/1",
            "https://",
            "no link",
        ] {
            assert_eq!(meeting_link(bad), None, "{bad}");
        }
    }

    /// New York and Sao Paulo as feeds with a zone's whole history give them (RFC 5545 §3.6.5):
    /// a rule that is over says so with UNTIL.
    const HISTORY: &str = "BEGIN:VTIMEZONE\nTZID:America/New_York\n\
        BEGIN:DAYLIGHT\nDTSTART:19870405T020000\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\n\
        RRULE:FREQ=YEARLY;UNTIL=20060402T070000Z;BYMONTH=4;BYDAY=1SU\nEND:DAYLIGHT\n\
        BEGIN:DAYLIGHT\nDTSTART:20070311T020000\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\n\
        RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\nEND:DAYLIGHT\n\
        BEGIN:STANDARD\nDTSTART:19671029T020000\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\n\
        RRULE:FREQ=YEARLY;UNTIL=20061029T060000Z;BYMONTH=10;BYDAY=-1SU\nEND:STANDARD\n\
        BEGIN:STANDARD\nDTSTART:20071104T020000\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\n\
        RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\nEND:STANDARD\nEND:VTIMEZONE\n\
        BEGIN:VTIMEZONE\nTZID:America/Sao_Paulo\n\
        BEGIN:DAYLIGHT\nDTSTART:20081019T000000\nTZOFFSETFROM:-0300\nTZOFFSETTO:-0200\n\
        RRULE:FREQ=YEARLY;UNTIL=20181104T030000Z;BYMONTH=11;BYDAY=1SU\nEND:DAYLIGHT\n\
        BEGIN:STANDARD\nDTSTART:20160221T000000\nTZOFFSETFROM:-0200\nTZOFFSETTO:-0300\n\
        RRULE:FREQ=YEARLY;UNTIL=20190217T020000Z;BYMONTH=2;BYDAY=3SU\nEND:STANDARD\n\
        END:VTIMEZONE\n";

    #[test]
    fn a_zone_rule_that_is_over_no_longer_counts() {
        let at = |zone: &str, day: &str| {
            let e = format!("SUMMARY:A\nDTSTART;TZID={zone}:{day}T100000");
            format!("{HISTORY}{}", event(&e))
        };
        // Until 2006 New York left summer time a week earlier than it does now.
        assert_eq!(
            starts(
                &at("America/New_York", "20261028"),
                t(2026, 10, 28, 0, 0),
                DAY
            ),
            [t(2026, 10, 28, 14, 0)]
        );
        assert_eq!(
            starts(
                &at("America/New_York", "20261103"),
                t(2026, 11, 3, 0, 0),
                DAY
            ),
            [t(2026, 11, 3, 15, 0)]
        );
        // Brazil gave summer time up: the last change stands for good.
        assert_eq!(
            starts(
                &at("America/Sao_Paulo", "20261215"),
                t(2026, 12, 15, 0, 0),
                DAY
            ),
            [t(2026, 12, 15, 13, 0)]
        );
        assert_eq!(
            starts(
                &at("America/Sao_Paulo", "20181215"),
                t(2018, 12, 15, 0, 0),
                DAY
            ),
            [t(2018, 12, 15, 12, 0)]
        );
    }

    #[test]
    fn a_rule_picks_days_by_position() {
        let of = |r: &str, from: i64| {
            let e = format!("SUMMARY:A\r\nDTSTART:20260130T090000Z\r\nRRULE:{r}");
            starts(&cal(&event(&e)), from, 31 * DAY)
        };
        // The last working day of the month, not every working day.
        let last = "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1";
        assert_eq!(of(last, t(2026, 12, 1, 0, 0)), [t(2026, 12, 31, 9, 0)]);
        assert_eq!(of(last, t(2026, 5, 1, 0, 0)), [t(2026, 5, 29, 9, 0)]);
        // The second Tuesday, written the long way.
        let second = "FREQ=MONTHLY;BYDAY=TU;BYSETPOS=2";
        assert_eq!(of(second, t(2026, 12, 1, 0, 0)), [t(2026, 12, 8, 9, 0)]);
        // The first working day of the year.
        let year = "FREQ=YEARLY;BYMONTH=1;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=1";
        assert_eq!(of(year, t(2027, 1, 1, 0, 0)), [t(2027, 1, 1, 9, 0)]);
        // The start itself counts, then the last working days of February and March.
        let three = format!("{last};COUNT=3");
        assert_eq!(of(&three, t(2026, 3, 1, 0, 0)), [t(2026, 3, 31, 9, 0)]);
        assert!(of(&three, t(2026, 4, 1, 0, 0)).is_empty());
    }

    #[test]
    fn a_series_that_ends_on_a_date_ends_that_day() {
        let c = |zone: &str| {
            cal(&event(&format!(
                "SUMMARY:A\r\nDTSTART{zone}:20261221T230000\r\nRRULE:FREQ=DAILY;UNTIL=20261225"
            )))
        };
        // 23:00 on the 25th still happens, 23:00 on the 26th does not, on the event's own clock.
        let berlin = c(";TZID=Europe/Berlin");
        assert_eq!(
            starts(&berlin, t(2026, 12, 25, 0, 0), 5 * DAY),
            [t(2026, 12, 25, 22, 0)]
        );
        assert_eq!(
            starts(&c(""), t(2026, 12, 25, 0, 0), 5 * DAY),
            [t(2026, 12, 25, 17, 30)]
        );
    }

    #[test]
    fn junk_is_no_calendar() {
        assert!(upcoming("<html>404</html>", 0, DAY, |_, w| w).is_empty());
        assert!(upcoming("BEGIN:VEVENT\nDTSTART:soon\nEND:VEVENT", 0, DAY, |_, w| w).is_empty());
    }
}
