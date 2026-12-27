//! Local time strings for the clock label, in the user's locale.

use std::cell::RefCell;

use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, ERROR_SUCCESS, FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::System::Time::{
    EnumDynamicTimeZoneInformation, FileTimeToSystemTime, GetDynamicTimeZoneInformation,
    SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime,
    TzSpecificLocalTimeToSystemTimeEx, DYNAMIC_TIME_ZONE_INFORMATION,
};

use crate::modules::reminders::grammar::When;

const TICKS_PER_SECOND: i64 = 10_000_000;

/// 1601 to 1970, seconds (the FILETIME epoch to the unix one).
const UNIX_EPOCH_SECS: i64 = 11_644_473_600;

pub fn now() -> SYSTEMTIME {
    // SAFETY: plain query returning a value.
    unsafe { GetLocalTime() }
}

/// UTC wall-clock time (the world clock widget shifts it by its own offset).
pub fn utc_now() -> SYSTEMTIME {
    // SAFETY: plain query returning a value.
    unsafe { GetSystemTime() }
}

/// Short time without seconds ("14:05" or "2:05 PM", per locale).
pub fn time_string(t: &SYSTEMTIME) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: `t` and `buf` are live for the call; null locale = user default.
    let n = unsafe {
        GetTimeFormatEx(
            PCWSTR::null(),
            TIME_NOSECONDS,
            Some(t),
            PCWSTR::null(),
            Some(&mut buf),
        )
    };
    utf16(&buf, n)
}

/// Weekday, day and month, short, in the owner's language and order ("Wed 23 Dec",
/// "Wed, Dec 23").
pub fn date_string(t: &SYSTEMTIME) -> String {
    date_as(
        t,
        if super::locale::region().month_first {
            "ddd, MMM d"
        } else {
            "ddd d MMM"
        },
    )
}

/// `t`'s date by a Windows date picture, in the owner's language.
fn date_as(t: &SYSTEMTIME, picture: &str) -> String {
    let mut buf = [0u16; 64];
    let picture = windows::core::HSTRING::from(picture);
    // SAFETY: `t`, `picture` and `buf` are live for the call; null locale = user default.
    let n = unsafe {
        windows::Win32::Globalization::GetDateFormatEx(
            PCWSTR::null(),
            Default::default(),
            Some(t),
            &picture,
            Some(&mut buf),
            PCWSTR::null(),
        )
    };
    utf16(&buf, n)
}

fn utf16(buf: &[u16], n: i32) -> String {
    // n counts the terminating NUL.
    utf16_len(buf, n.max(1) as usize - 1)
}

fn utf16_len(buf: &[u16], len: usize) -> String {
    String::from_utf16_lossy(&buf[..len.min(buf.len())])
}

fn to_ticks(ft: FILETIME) -> i64 {
    (i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime)
}

fn from_ticks(t: i64) -> FILETIME {
    FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    }
}

/// Seconds since local midnight. Pure.
pub fn seconds_of_day(t: &SYSTEMTIME) -> u32 {
    u32::from(t.wHour) * 3600 + u32::from(t.wMinute) * 60 + u32::from(t.wSecond)
}

/// UTC FILETIME ticks at which a reminder phrase is due. A duration ("in 20m") counts from
/// now; a clock time ("at 5pm", "tomorrow 9:00") is computed on the local wall clock (the
/// grammar's `delay_secs`) and only then converted to UTC through the time-zone rules, so a
/// daylight-saving change in between lands on the stated local time. None when it has passed.
pub fn due_utc(when: When) -> Option<i64> {
    let now_utc = super::filetime_now();
    if let When::In { secs } = when {
        return Some(now_utc + i64::from(secs) * TICKS_PER_SECOND);
    }
    let local = now();
    let delay = when.delay_secs(seconds_of_day(&local))?;
    let mut whole = local;
    whole.wMilliseconds = 0;
    let mut ft = FILETIME::default();
    // SAFETY: plain conversions between live locals.
    unsafe {
        SystemTimeToFileTime(&whole, &mut ft).ok()?;
        let target = from_ticks(to_ticks(ft) + i64::from(delay) * TICKS_PER_SECOND);
        let mut local_target = SYSTEMTIME::default();
        FileTimeToSystemTime(&target, &mut local_target).ok()?;
        let mut utc = SYSTEMTIME::default();
        TzSpecificLocalTimeToSystemTime(None, &local_target, &mut utc).ok()?;
        let mut out = FILETIME::default();
        SystemTimeToFileTime(&utc, &mut out).ok()?;
        Some(to_ticks(out))
    }
}

/// Local wall-clock time of a UTC FILETIME.
pub fn local_of(utc_ticks: i64) -> Option<SYSTEMTIME> {
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: plain conversions between live locals.
    unsafe {
        FileTimeToSystemTime(&from_ticks(utc_ticks), &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

/// Seconds since 1970.
pub fn unix_now() -> i64 {
    super::filetime_now() / TICKS_PER_SECOND - UNIX_EPOCH_SECS
}

/// The local time of a unix time, seconds.
pub fn local_of_unix(secs: i64) -> Option<SYSTEMTIME> {
    local_of(
        secs.checked_add(UNIX_EPOCH_SECS)?
            .checked_mul(TICKS_PER_SECOND)?,
    )
}

/// Unix seconds of this PC's wall clock `wall` (seconds since 1970 as the clock on the wall
/// counts them), through the time-zone rules.
pub fn unix_of_wall(wall: i64) -> Option<i64> {
    to_unix(None, wall)
}

fn to_unix(zone: Option<&DYNAMIC_TIME_ZONE_INFORMATION>, wall: i64) -> Option<i64> {
    let ticks = wall
        .checked_add(UNIX_EPOCH_SECS)?
        .checked_mul(TICKS_PER_SECOND)?;
    let mut local = SYSTEMTIME::default();
    let mut utc = SYSTEMTIME::default();
    let mut out = FILETIME::default();
    // SAFETY: plain conversions between live locals.
    unsafe {
        FileTimeToSystemTime(&from_ticks(ticks), &mut local).ok()?;
        match zone {
            Some(z) => TzSpecificLocalTimeToSystemTimeEx(Some(z), &local, &mut utc).ok()?,
            None => TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?,
        }
        SystemTimeToFileTime(&utc, &mut out).ok()?;
    }
    Some(to_ticks(out) / TICKS_PER_SECOND - UNIX_EPOCH_SECS)
}

/// Time zones looked up by name and kept: capped (a calendar uses a few).
const MAX_ZONES: usize = 32;
/// Windows has about 140 zones: a stop for a list that never ends.
const MAX_WINDOWS_ZONES: u32 = 1024;

type Zone = Option<Box<DYNAMIC_TIME_ZONE_INFORMATION>>;

thread_local! {
    /// The names this thread asked for; None: Windows does not know the zone.
    static ZONES: RefCell<Vec<(String, Zone)>> = const { RefCell::new(Vec::new()) };
}

/// Unix seconds of the wall clock `wall` in the zone `name`: a Windows name ("W. Europe
/// Standard Time") or an IANA one ("Europe/Berlin"). None for a zone Windows does not know.
/// The first use of a name reads the registry and may load a system library: T2 only.
pub fn unix_in_zone(name: &str, wall: i64) -> Option<i64> {
    ZONES.with_borrow_mut(|known| {
        let i = match known.iter().position(|(n, _)| n == name) {
            Some(i) => i,
            None if name.is_empty() || known.len() >= MAX_ZONES => return None,
            None => {
                let zone = windows_zone(name).or_else(|| windows_zone(&windows_name(name)?));
                known.push((name.to_owned(), zone.map(Box::new)));
                known.len() - 1
            }
        };
        to_unix(Some(known[i].1.as_deref()?), wall)
    })
}

/// The PC's own time zone as one text that changes when the owner sets another one (and not when
/// summer time comes or goes).
pub fn zone() -> String {
    let mut z = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: fills the live struct.
    unsafe { GetDynamicTimeZoneInformation(&mut z) };
    format!(
        "{} {} {}",
        key_name(&z),
        z.Bias,
        z.DynamicDaylightTimeDisabled
    )
}

fn key_name(z: &DYNAMIC_TIME_ZONE_INFORMATION) -> String {
    let key = &z.TimeZoneKeyName;
    utf16_len(key, key.iter().position(|&c| c == 0).unwrap_or(key.len()))
}

/// The rules of the zone with this Windows name.
fn windows_zone(name: &str) -> Option<DYNAMIC_TIME_ZONE_INFORMATION> {
    (0..MAX_WINDOWS_ZONES)
        .map_while(|i| {
            let mut z = DYNAMIC_TIME_ZONE_INFORMATION::default();
            // SAFETY: fills the live struct for one index; any other answer ends the list.
            let r = unsafe { EnumDynamicTimeZoneInformation(i, &mut z) };
            (r == ERROR_SUCCESS.0).then_some(z)
        })
        .find(|z| key_name(z).eq_ignore_ascii_case(name))
}

/// The Windows name of an IANA zone, from Windows' own ICU. Loaded only for this question: the
/// library would otherwise be part of every start.
fn windows_name(iana: &str) -> Option<String> {
    type Lookup = unsafe extern "C" fn(*const u16, i32, *mut u16, i32, *mut i32) -> i32;
    let id: Vec<u16> = iana.encode_utf16().collect();
    let mut out = [0u16; 128];
    let mut status = 0i32;
    // SAFETY: icu.dll comes from System32 only and is freed below, after its last use. The
    // export is `ucal_getWindowsTimeZoneID` with its documented C signature; both buffers are
    // live and their lengths are passed.
    let n = unsafe {
        let icu = LoadLibraryExW(w!("icu.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let n = GetProcAddress(icu, s!("ucal_getWindowsTimeZoneID")).map(|f| {
            let f = std::mem::transmute::<unsafe extern "system" fn() -> isize, Lookup>(f);
            f(
                id.as_ptr(),
                id.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
                &mut status,
            )
        });
        let _ = FreeLibrary(icu);
        n?
    };
    // Above zero is an error; a length of zero is a zone without a Windows name.
    let known = status <= 0 && n > 0;
    known.then(|| utf16_len(&out, n as usize))
}

/// "in 4 min", "Today 17:00", "Tomorrow 09:00", "Mon 17:00"-style label of a due time.
pub fn due_label(utc_ticks: i64) -> String {
    let now_utc = super::filetime_now();
    let mins = (utc_ticks - now_utc) / (60 * TICKS_PER_SECOND);
    if (0..60).contains(&mins) {
        return if mins == 0 {
            "now".to_owned()
        } else {
            format!("in {mins} min")
        };
    }
    let (Some(t), Some(today)) = (local_of(utc_ticks), local_of(now_utc)) else {
        return String::new();
    };
    let day = day_name(&today, &t);
    format!("{day} {}", time_string(&t))
}

/// "Today", "Tomorrow" or the date in the owner's order ("24/12", "12/24"), from two local
/// times.
pub fn day_name(today: &SYSTEMTIME, t: &SYSTEMTIME) -> String {
    let key = |s: &SYSTEMTIME| (s.wYear, s.wMonth, s.wDay);
    if key(t) == key(today) {
        return "Today".to_owned();
    }
    let mut next = *today;
    let mut ft = FILETIME::default();
    // SAFETY: plain conversions between live locals.
    let tomorrow = unsafe {
        SystemTimeToFileTime(&next, &mut ft).is_ok()
            && FileTimeToSystemTime(
                &from_ticks(to_ticks(ft) + 86_400 * TICKS_PER_SECOND),
                &mut next,
            )
            .is_ok()
    };
    if tomorrow && key(t) == key(&next) {
        "Tomorrow".to_owned()
    } else {
        date_as(t, &super::locale::day_month())
    }
}

/// Local time as `YYYY-MM-DD_HH-MM-SS` (capture file names).
pub fn capture_stamp() -> String {
    capture_stamp_of(&now())
}

fn capture_stamp_of(t: &SYSTEMTIME) -> String {
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Milliseconds until the next minute boundary, plus a small margin so the timer fires after
/// the minute has turned. Pure.
pub fn ms_to_next_minute(second: u16, millis: u16) -> u32 {
    let elapsed = u32::from(second.min(59)) * 1000 + u32::from(millis.min(999));
    60_000 - elapsed + 50
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_minute_delay() {
        assert_eq!(ms_to_next_minute(0, 0), 60_050);
        assert_eq!(ms_to_next_minute(59, 999), 51);
        assert_eq!(ms_to_next_minute(30, 500), 29_550);
        assert_eq!(
            ms_to_next_minute(61, 5000),
            51,
            "leap second / bogus input clamps"
        );
    }

    #[test]
    fn file_stamps_sort_by_time() {
        let t = SYSTEMTIME {
            wYear: 2026,
            wMonth: 11,
            wDay: 6,
            wHour: 9,
            wMinute: 5,
            wSecond: 7,
            ..Default::default()
        };
        assert_eq!(capture_stamp_of(&t), "2026-11-06_09-05-07");
    }

    #[test]
    fn due_times_are_absolute_and_in_the_future() {
        let now = crate::platform::filetime_now();
        let d = due_utc(When::In { secs: 5 }).expect("in");
        assert!((d - now - 5 * TICKS_PER_SECOND).abs() < TICKS_PER_SECOND);
        let at = due_utc(When::At {
            day: crate::modules::reminders::grammar::Day::Tomorrow,
            minute_of_day: 9 * 60,
            either_half: false,
        })
        .expect("tomorrow");
        assert!(at > now && at - now <= 48 * 3600 * TICKS_PER_SECOND);
        let local = local_of(at).expect("local");
        assert_eq!((local.wHour, local.wMinute, local.wSecond), (9, 0, 0));
        assert_eq!(due_label(now + 90 * TICKS_PER_SECOND), "in 1 min");
    }

    #[test]
    fn zones_are_known_by_either_name() {
        // 10:00 on 6 July and on 28 October 2026, as the clock on the wall counts them.
        let (july, october) = (1_783_332_000, 1_793_181_600);
        for berlin in ["Europe/Berlin", "W. Europe Standard Time"] {
            assert_eq!(
                unix_in_zone(berlin, july),
                Some(july - 2 * 3600),
                "{berlin}"
            );
            assert_eq!(unix_in_zone(berlin, october), Some(october - 3600));
        }
        // New York keeps summer time a week longer.
        for york in ["America/New_York", "eastern standard time"] {
            assert_eq!(
                unix_in_zone(york, october),
                Some(october + 4 * 3600),
                "{york}"
            );
        }
        assert_eq!(unix_in_zone("Asia/Kolkata", july), Some(july - 19_800));
        for nowhere in ["", "Nowhere/Land", "Customized Time Zone"] {
            assert_eq!(unix_in_zone(nowhere, july), None, "{nowhere}");
        }
        for i in 0..2 * MAX_ZONES {
            unix_in_zone(&format!("Nowhere/{i}"), july);
        }
        assert_eq!(ZONES.with_borrow(Vec::len), MAX_ZONES);
        assert_eq!(unix_in_zone("Asia/Kolkata", july), Some(july - 19_800));
    }

    #[test]
    fn this_pc_has_a_zone_with_a_name() {
        let z = zone();
        assert!(!z.starts_with(' '), "{z}");
        assert_eq!(z, zone());
    }

    #[test]
    fn a_later_day_is_a_date_by_the_owners_picture() {
        let t = SYSTEMTIME {
            wYear: 2027,
            wMonth: 1,
            wDay: 5,
            ..Default::default()
        };
        assert_eq!(date_as(&t, "M/d"), "1/5");
        assert_eq!(date_as(&t, "dd.MM."), "05.01.");
        let next = SYSTEMTIME { wDay: 6, ..t };
        assert_eq!(day_name(&t, &t), "Today");
        assert_eq!(day_name(&t, &next), "Tomorrow");
        let later = day_name(&t, &SYSTEMTIME { wDay: 23, ..t });
        assert!(later.contains("23") && later.contains('1'), "{later}");
    }

    #[test]
    fn strings_are_not_empty() {
        let t = now();
        let time = time_string(&t);
        assert!(!time.is_empty() && time.len() < 32, "{time}");
    }
}
