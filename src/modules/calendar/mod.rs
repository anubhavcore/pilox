//! The next calendar event (Round 2). The owner pastes their calendar's private iCal address in
//! Settings; T2 fetches it now and then and keeps the coming events only. Off without an
//! address: no timer, no request. The address and the titles are never logged.

pub mod ics;

/// Events kept.
pub const MAX_EVENTS: usize = 16;
/// How far ahead events are kept, seconds.
pub const SPAN: i64 = 2 * 86_400;
/// The calendar is read again after this long.
pub const REFRESH_S: i64 = 30 * 60;
/// A read that failed is tried again after this long, then after twice that, and so on up to
/// `REFRESH_S`: at logon Pilox is often up before the Wi-Fi.
const RETRY_S: i64 = 60;
/// The island speaks up this long before an event, seconds.
const LEAD_S: i64 = 5 * 60;
/// "Later" at the start itself asks again after this long.
const AGAIN_S: i64 = 5 * 60;
/// An event this long past its start is no news.
const STALE_S: i64 = 10 * 60;
const MAX_LINK: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// Unix seconds.
    pub start: i64,
    pub title: String,
    /// Joins its meeting (https, a known meeting host).
    pub link: Option<String>,
}

/// The address of a calendar feed out of what the owner pasted ("webcal://" is https). Pure.
pub fn feed_address(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = t
        .strip_prefix("webcal://")
        .or_else(|| t.strip_prefix("https://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let ok = t.len() <= MAX_LINK
        && host.contains('.')
        && !t.contains(|c: char| c.is_whitespace() || c.is_control());
    ok.then(|| format!("https://{rest}"))
}

#[derive(Default)]
pub struct Calendar {
    /// Soonest first, at most `MAX_EVENTS`.
    pub events: Vec<Event>,
    /// When the calendar was last asked for (unix seconds).
    pub asked: i64,
    /// The PC's time zone then (`platform::time::zone`).
    pub zone: String,
    /// The last answer was a calendar.
    pub ok: Option<bool>,
    /// Reads that failed in a row.
    failed: u32,
    /// Events already announced, with when to speak up next (None: never again).
    told: Vec<(Event, Option<i64>)>,
}

impl Calendar {
    /// When to speak up about `e` next.
    fn due(&self, e: &Event) -> Option<i64> {
        match self.told.iter().find(|(t, _)| t == e) {
            Some((_, at)) => *at,
            None => Some(e.start - LEAD_S),
        }
    }

    /// The event to announce at `now`.
    pub fn announce(&self, now: i64) -> Option<&Event> {
        self.events
            .iter()
            .filter(|e| now < e.start + STALE_S)
            .find(|e| self.due(e).is_some_and(|d| d <= now))
    }

    /// It was announced: "Later" brings it back at its start, or a little after that.
    pub fn told(&mut self, e: &Event, later: bool, now: i64) {
        let next = later.then(|| {
            if now < e.start {
                e.start
            } else {
                now + AGAIN_S
            }
        });
        self.told.retain(|(t, _)| t != e && t.start + STALE_S > now);
        self.told.push((e.clone(), next));
    }

    /// An answer came; `ok`: it was a calendar.
    pub fn answered(&mut self, ok: bool) {
        self.ok = Some(ok);
        self.failed = if ok { 0 } else { self.failed.saturating_add(1) };
    }

    /// When the calendar is read next.
    fn refresh_at(&self) -> i64 {
        let pause = match self.failed {
            0 => REFRESH_S,
            n => (RETRY_S << (n - 1).min(8)).min(REFRESH_S),
        };
        self.asked + pause
    }

    /// Time to read the calendar again, on a PC that is in `zone`. A clock set back leaves `asked`
    /// in the future: what was read then left out everything before it. In another zone the times
    /// that name none mean other moments.
    pub fn stale(&self, now: i64, zone: &str) -> bool {
        now < self.asked || now >= self.refresh_at() || zone != self.zone
    }

    /// Seconds until something has to happen: an announcement or the next refresh.
    pub fn wait(&self, now: i64) -> i64 {
        let next = self
            .events
            .iter()
            .filter(|e| now < e.start + STALE_S)
            .filter_map(|e| self.due(e))
            .min()
            .unwrap_or(i64::MAX);
        next.min(self.refresh_at())
            .saturating_sub(now)
            .clamp(1, REFRESH_S)
    }

    /// The next event that has not started.
    pub fn next(&self, now: i64) -> Option<&Event> {
        self.events.iter().find(|e| e.start > now)
    }
}

/// "in 5 min", "now". Pure.
pub fn when(start: i64, now: i64) -> String {
    let min = (start - now + 59).div_euclid(60);
    match min {
        i64::MIN..=0 => "now".to_owned(),
        1..=59 => format!("in {min} min"),
        m => format!("in {} h", (m + 30) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(start: i64) -> Event {
        Event {
            start,
            title: "Sync".into(),
            link: None,
        }
    }

    #[test]
    fn an_address_is_https_or_webcal() {
        let google = "https://calendar.google.com/calendar/ical/x/private-1/basic.ics";
        assert_eq!(
            feed_address(&format!("  {google}\n")).as_deref(),
            Some(google)
        );
        assert_eq!(
            feed_address("webcal://p1.icloud.com/x").as_deref(),
            Some("https://p1.icloud.com/x")
        );
        for bad in [
            "",
            "http://a.example/x.ics",
            "https://localhost",
            "https://a.b/ c",
            "hello",
        ] {
            assert_eq!(feed_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_event_is_announced_once_and_later_brings_it_back() {
        let mut c = Calendar {
            events: vec![ev(10_000)],
            asked: 9_000,
            ..Default::default()
        };
        assert_eq!(c.announce(9_699), None);
        assert_eq!(c.wait(9_000), 700);
        assert_eq!(c.announce(9_700), Some(&ev(10_000)));
        c.told(&ev(10_000), true, 9_700);
        assert_eq!(c.announce(9_701), None);
        assert_eq!(c.wait(9_701), 299);
        assert!(c.announce(10_000).is_some());
        c.told(&ev(10_000), true, 10_000);
        assert_eq!(c.announce(10_299), None);
        assert!(c.announce(10_300).is_some());
        c.told(&ev(10_000), false, 10_300);
        assert_eq!(c.announce(10_400), None);
        // Nothing left to say: only the refresh is waited for.
        assert_eq!(c.wait(10_400), 9_000 + REFRESH_S - 10_400);
        // Found out late, but still worth saying; long past, not.
        c.events = vec![ev(20_000)];
        assert!(c.announce(20_100).is_some());
        assert_eq!(c.announce(20_000 + STALE_S), None);
    }

    #[test]
    fn a_failed_read_is_tried_again_soon_and_then_less_often() {
        let mut c = Calendar {
            events: vec![ev(100_000)],
            asked: 10_000,
            ..Default::default()
        };
        c.answered(false);
        assert_eq!(c.ok, Some(false));
        assert_eq!((c.wait(10_000), c.stale(10_059, "")), (60, false));
        assert!(c.stale(10_060, ""));
        let mut waits = Vec::new();
        for _ in 0..40 {
            c.answered(false);
            waits.push(c.wait(10_000));
        }
        assert_eq!(waits[..6], [120, 240, 480, 960, REFRESH_S, REFRESH_S]);
        assert_eq!(waits[39 - 1], REFRESH_S);
        // One good answer and the usual half hour is back; what was known stayed.
        c.answered(true);
        assert_eq!(c.wait(10_000), REFRESH_S);
        assert_eq!(c.events.len(), 1);
    }

    #[test]
    fn a_clock_set_back_or_another_zone_makes_the_calendar_stale() {
        let c = Calendar {
            asked: 50_000,
            zone: "India".into(),
            ok: Some(true),
            ..Default::default()
        };
        let stale = |now: i64| c.stale(now, "India");
        assert!(!stale(50_000) && !stale(50_000 + REFRESH_S - 1));
        assert!(stale(50_000 + REFRESH_S), "half an hour on, or set forward");
        assert!(stale(50_000 - 5 * 3600), "read by a clock five hours ahead");
        assert!(c.stale(50_001, "Berlin"), "the owner landed");
    }

    #[test]
    fn times_in_words() {
        assert_eq!(when(1000, 1000), "now");
        assert_eq!(when(1000, 1300), "now");
        assert_eq!(when(1300, 1000), "in 5 min");
        assert_eq!(when(1000 + 7200, 1000), "in 2 h");
    }
}
