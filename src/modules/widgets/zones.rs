//! The World Time card's places: the cities its "Add time zone" list offers and the summer
//! time rules some of them follow. Pure tables and date arithmetic, no OS time zone data, so a
//! row reads the same in tests, the demo and on the desktop. "This PC's time" is the one row
//! that follows Windows (its local time).

use serde::{Deserialize, Serialize};

use super::cells::{days_from_civil, shifted, Zone};
use super::textclock::LocalTime;

/// When a place's clock is an hour ahead for summer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dst {
    #[default]
    None,
    /// USA and Canada: 02:00 on the second Sunday of March to 02:00 on the first Sunday of
    /// November.
    Us,
    /// The EU, UK and Ukraine: 01:00 UTC on the last Sundays of March and October.
    Eu,
    /// South-east Australia: 02:00 on the first Sunday of October to 03:00 on the first
    /// Sunday of April.
    Au,
    /// New Zealand: 02:00 on the last Sunday of September to 03:00 on the first Sunday of
    /// April.
    Nz,
}

/// One entry of the "Add time zone" list.
pub struct City {
    pub name: &'static str,
    /// The card's label: a short code, like Stitch's NYC / LON / TYO.
    pub code: &'static str,
    /// Minutes east of UTC outside summer time.
    pub offset_min: i32,
    pub dst: Dst,
    /// Index into `REGIONS`.
    pub region: usize,
}

impl City {
    pub fn zone(&self) -> Zone {
        Zone {
            place: self.code.to_string(),
            utc_offset_min: self.offset_min,
            dst: self.dst,
            local: false,
        }
    }
}

/// The list's submenus.
pub const REGIONS: [&str; 4] = ["Americas", "Europe & Africa", "Asia", "Oceania"];

const fn city(region: usize, name: &'static str, code: &'static str, h: i32, dst: Dst) -> City {
    City {
        name,
        code,
        offset_min: h,
        dst,
        region,
    }
}

const AM: usize = 0;
const EU: usize = 1;
const AS: usize = 2;
const OC: usize = 3;

/// West to east inside each region. Places whose summer rule is none of `Dst`'s (Chile,
/// Egypt, ...) are left out rather than shown an hour wrong half the year.
pub const CITIES: &[City] = &[
    city(AM, "Honolulu", "HNL", -600, Dst::None),
    city(AM, "Anchorage", "ANC", -540, Dst::Us),
    city(AM, "Los Angeles", "LAX", -480, Dst::Us),
    city(AM, "Vancouver", "YVR", -480, Dst::Us),
    city(AM, "Denver", "DEN", -420, Dst::Us),
    city(AM, "Phoenix", "PHX", -420, Dst::None),
    city(AM, "Chicago", "CHI", -360, Dst::Us),
    city(AM, "Mexico City", "MEX", -360, Dst::None),
    city(AM, "New York", "NYC", -300, Dst::Us),
    city(AM, "Toronto", "YYZ", -300, Dst::Us),
    city(AM, "Bogotá", "BOG", -300, Dst::None),
    city(AM, "Lima", "LIM", -300, Dst::None),
    city(AM, "Caracas", "CCS", -240, Dst::None),
    city(AM, "Halifax", "YHZ", -240, Dst::Us),
    city(AM, "São Paulo", "SAO", -180, Dst::None),
    city(AM, "Buenos Aires", "BUE", -180, Dst::None),
    city(EU, "Reykjavík", "REK", 0, Dst::None),
    city(EU, "London", "LON", 0, Dst::Eu),
    city(EU, "Dublin", "DUB", 0, Dst::Eu),
    city(EU, "Lisbon", "LIS", 0, Dst::Eu),
    city(EU, "Lagos", "LOS", 60, Dst::None),
    city(EU, "Paris", "PAR", 60, Dst::Eu),
    city(EU, "Berlin", "BER", 60, Dst::Eu),
    city(EU, "Madrid", "MAD", 60, Dst::Eu),
    city(EU, "Rome", "ROM", 60, Dst::Eu),
    city(EU, "Amsterdam", "AMS", 60, Dst::Eu),
    city(EU, "Stockholm", "STO", 60, Dst::Eu),
    city(EU, "Warsaw", "WAW", 60, Dst::Eu),
    city(EU, "Athens", "ATH", 120, Dst::Eu),
    city(EU, "Helsinki", "HEL", 120, Dst::Eu),
    city(EU, "Kyiv", "IEV", 120, Dst::Eu),
    city(EU, "Johannesburg", "JNB", 120, Dst::None),
    city(EU, "Istanbul", "IST", 180, Dst::None),
    city(EU, "Moscow", "MOW", 180, Dst::None),
    city(EU, "Nairobi", "NBO", 180, Dst::None),
    city(AS, "Tehran", "THR", 210, Dst::None),
    city(AS, "Dubai", "DXB", 240, Dst::None),
    city(AS, "Karachi", "KHI", 300, Dst::None),
    city(AS, "Delhi", "DEL", 330, Dst::None),
    city(AS, "Mumbai", "BOM", 330, Dst::None),
    city(AS, "Kolkata", "CCU", 330, Dst::None),
    city(AS, "Bengaluru", "BLR", 330, Dst::None),
    city(AS, "Kathmandu", "KTM", 345, Dst::None),
    city(AS, "Dhaka", "DAC", 360, Dst::None),
    city(AS, "Bangkok", "BKK", 420, Dst::None),
    city(AS, "Jakarta", "JKT", 420, Dst::None),
    city(AS, "Singapore", "SIN", 480, Dst::None),
    city(AS, "Hong Kong", "HKG", 480, Dst::None),
    city(AS, "Shanghai", "SHA", 480, Dst::None),
    city(AS, "Taipei", "TPE", 480, Dst::None),
    city(AS, "Manila", "MNL", 480, Dst::None),
    city(AS, "Seoul", "SEL", 540, Dst::None),
    city(AS, "Tokyo", "TYO", 540, Dst::None),
    city(OC, "Perth", "PER", 480, Dst::None),
    city(OC, "Adelaide", "ADL", 570, Dst::Au),
    city(OC, "Brisbane", "BNE", 600, Dst::None),
    city(OC, "Sydney", "SYD", 600, Dst::Au),
    city(OC, "Melbourne", "MEL", 600, Dst::Au),
    city(OC, "Auckland", "AKL", 720, Dst::Nz),
];

/// The list's entries in menu order: this PC's time, UTC, then `CITIES`.
pub const PICKS: usize = 2 + CITIES.len();
pub const PICK_LOCAL: usize = 0;
pub const PICK_UTC: usize = 1;

/// The row entry `i` of the list adds.
pub fn pick(i: usize) -> Option<Zone> {
    match i {
        PICK_LOCAL => Some(Zone::local()),
        PICK_UTC => Some(Zone::utc()),
        _ => CITIES.get(i - 2).map(City::zone),
    }
}

/// The list entry of the city coded `code`.
pub fn pick_of(code: &str) -> Option<usize> {
    CITIES.iter().position(|c| c.code == code).map(|i| i + 2)
}

/// The rule of a row saved before rows had one: the listed city with its code and offset.
pub fn rule_of(place: &str, offset_min: i32) -> Dst {
    CITIES
        .iter()
        .find(|c| c.offset_min == offset_min && c.code.eq_ignore_ascii_case(place.trim()))
        .map_or(Dst::None, |c| c.dst)
}

/// Whether summer time is on at `utc` in a place `std_min` east of UTC that follows `dst`.
pub fn summer(dst: Dst, std_min: i32, utc: &LocalTime) -> bool {
    // Every rule is two moments of the place's standard time: (month, day, minute of day).
    let t = shifted(utc, std_min);
    let y = i64::from(t.year);
    let now = (t.month, t.day, u16::from(t.hour) * 60 + u16::from(t.minute));
    let between = |on: (u8, u8, u16), off: (u8, u8, u16)| {
        if on < off {
            on <= now && now < off
        } else {
            // The southern summer spans the new year.
            now >= on || now < off
        }
    };
    match dst {
        Dst::None => false,
        // Back at 02:00 summer time, 01:00 standard.
        Dst::Us => between((3, sunday(y, 3, 2), 120), (11, sunday(y, 11, 1), 60)),
        Dst::Eu => {
            let at = (60 + std_min).clamp(0, 1439) as u16;
            between((3, last_sunday(y, 3), at), (10, last_sunday(y, 10), at))
        }
        // Back at 03:00 summer time, 02:00 standard.
        Dst::Au => between((10, sunday(y, 10, 1), 120), (4, sunday(y, 4, 1), 120)),
        Dst::Nz => between((9, last_sunday(y, 9), 120), (4, sunday(y, 4, 1), 120)),
    }
}

/// Weekday of a day number (days since 1970-01-01, a Thursday): 0 = Sunday.
fn weekday(days: i64) -> u8 {
    (days + 4).rem_euclid(7) as u8
}

/// Day of the month of its `n`th Sunday (n >= 1).
fn sunday(year: i64, month: u8, n: u8) -> u8 {
    let first = weekday(days_from_civil(year, month, 1));
    1 + (7 - first) % 7 + 7 * (n - 1)
}

fn last_sunday(year: i64, month: u8) -> u8 {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let last = days_from_civil(ny, nm, 1) - 1;
    let len = (last - days_from_civil(year, month, 1) + 1) as u8;
    len - weekday(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(month: u8, day: u8, hour: u8, minute: u8) -> LocalTime {
        LocalTime {
            year: 2026,
            month,
            day,
            weekday: 0,
            hour,
            minute,
            second: 0,
            millis: 0,
        }
    }

    #[test]
    fn sundays_of_2026() {
        assert_eq!(sunday(2026, 3, 2), 8);
        assert_eq!(sunday(2026, 11, 1), 1);
        assert_eq!(sunday(2026, 4, 1), 5);
        assert_eq!(sunday(2026, 10, 1), 4);
        assert_eq!(last_sunday(2026, 3), 29);
        assert_eq!(last_sunday(2026, 9), 27);
        assert_eq!(last_sunday(2026, 10), 25);
        assert_eq!(last_sunday(2026, 12), 27);
    }

    #[test]
    fn summer_starts_and_ends_on_the_minute() {
        let on = |dst, std, t: LocalTime| summer(dst, std, &t);
        // New York (UTC-5): 02:00 EST on 8 Mar is 07:00 UTC; back at 06:00 UTC on 1 Nov.
        assert!(!on(Dst::Us, -300, at(3, 8, 6, 59)) && on(Dst::Us, -300, at(3, 8, 7, 0)));
        assert!(on(Dst::Us, -300, at(11, 1, 5, 59)) && !on(Dst::Us, -300, at(11, 1, 6, 0)));
        assert!(on(Dst::Us, -300, at(7, 4, 12, 0)) && !on(Dst::Us, -300, at(12, 5, 12, 0)));
        // London and Paris both move at 01:00 UTC.
        for std in [0, 60] {
            assert!(!on(Dst::Eu, std, at(3, 29, 0, 59)) && on(Dst::Eu, std, at(3, 29, 1, 0)));
            assert!(on(Dst::Eu, std, at(10, 25, 0, 59)) && !on(Dst::Eu, std, at(10, 25, 1, 0)));
        }
        // Sydney (UTC+10): summer over the new year, 02:00 standard is 16:00 UTC the day before.
        assert!(on(Dst::Au, 600, at(1, 15, 0, 0)) && !on(Dst::Au, 600, at(7, 1, 0, 0)));
        assert!(!on(Dst::Au, 600, at(10, 3, 15, 59)) && on(Dst::Au, 600, at(10, 3, 16, 0)));
        assert!(on(Dst::Au, 600, at(4, 4, 15, 59)) && !on(Dst::Au, 600, at(4, 4, 16, 0)));
        // Auckland (UTC+12): from 02:00 on 27 Sep, 14:00 UTC on the 26th.
        assert!(!on(Dst::Nz, 720, at(9, 26, 13, 59)) && on(Dst::Nz, 720, at(9, 26, 14, 0)));
        assert!(!on(Dst::None, 330, at(7, 1, 0, 0)));
    }

    #[test]
    fn the_list_is_ordered_and_its_codes_are_unique() {
        assert!(CITIES
            .windows(2)
            .all(|w| (w[0].region, w[0].offset_min) <= (w[1].region, w[1].offset_min)));
        for (i, c) in CITIES.iter().enumerate() {
            assert!(c.region < REGIONS.len() && (3..=4).contains(&c.code.len()));
            assert!(
                CITIES[i + 1..].iter().all(|d| d.code != c.code),
                "{}",
                c.code
            );
        }
        const { assert!(PICKS < 70, "fits the menu's id range") };
        assert_eq!(pick(PICK_LOCAL), Some(Zone::local()));
        assert_eq!(pick(PICK_UTC), Some(Zone::utc()));
        assert_eq!(pick(pick_of("DEL").unwrap()).unwrap().utc_offset_min, 330);
        assert_eq!(pick(PICKS), None);
        assert_eq!(rule_of("nyc", -300), Dst::Us);
        assert_eq!(rule_of("NYC", -240), Dst::None);
        assert_eq!(rule_of("Delhi", 330), Dst::None);
    }
}
