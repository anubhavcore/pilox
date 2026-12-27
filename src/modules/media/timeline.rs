//! Playback position (ARCHITECTURE §9.1): the source reports a position and the time it was
//! sampled, so the current position is interpolated rather than polled. Pure; times are
//! Windows ticks (100 ns), wall-clock values are FILETIME ticks.

pub const TICKS_PER_SECOND: i64 = 10_000_000;
pub const TICKS_PER_MS: i64 = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timeline {
    pub start: i64,
    /// 0 when the source does not know the duration.
    pub end: i64,
    pub position: i64,
    /// FILETIME ticks at which `position` was sampled; 0 = unknown.
    pub updated: i64,
    pub rate: f64,
}

impl Timeline {
    pub fn has_duration(&self) -> bool {
        self.end > self.start
    }

    /// Position at wall-clock `now`: `position + (now - updated) * rate` while playing, clamped
    /// to the track.
    pub fn position_at(&self, playing: bool, now: i64) -> i64 {
        let mut p = self.position;
        if playing && self.updated > 0 {
            let dt = (now - self.updated).max(0);
            p = p.saturating_add((dt as f64 * effective_rate(self.rate)) as i64);
        }
        if self.has_duration() {
            p.clamp(self.start, self.end)
        } else {
            p.max(self.start)
        }
    }

    /// Played fraction of the track for a position, 0 when the duration is unknown.
    pub fn fraction(&self, position: i64) -> f32 {
        if !self.has_duration() {
            return 0.0;
        }
        ((position - self.start) as f64 / (self.end - self.start) as f64).clamp(0.0, 1.0) as f32
    }

    /// Absolute position for a scrubber fraction.
    pub fn seek_target(&self, fraction: f32) -> i64 {
        let f = f64::from(fraction.clamp(0.0, 1.0));
        self.start + ((self.end - self.start) as f64 * f) as i64
    }
}

/// A `LastUpdatedTime` later than this past `now` is a bogus clock, not a sample.
const FUTURE_SLACK: i64 = 2 * TICKS_PER_SECOND;
/// Older than this is not a sample of this playback.
const MAX_AGE: i64 = 2 * 3600 * TICKS_PER_SECOND;
/// Extrapolating this far past the track's end means the timestamp is wrong.
const END_SLACK: i64 = 60 * TICKS_PER_SECOND;

/// One raw timeline read as the source reported it, with what it is judged against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub timeline: Timeline,
    pub status: super::Status,
    /// `MediaModule::track_gen` the sample belongs to.
    pub gen: u64,
}

/// What `anchor` did with a sample (for `--log-lyrics`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// The previous anchor stays: the sample repeats a position already anchored.
    Kept,
    /// Anchored on the sample's own (position, LastUpdatedTime).
    Raw,
    /// The sample's timestamp is unusable: anchored on (position, now).
    Now,
}

impl Anchor {
    pub fn name(self) -> &'static str {
        match self {
            Anchor::Kept => "kept",
            Anchor::Raw => "reanchored-raw",
            Anchor::Now => "reanchored-now",
        }
    }
}

fn effective_rate(rate: f64) -> f64 {
    if rate.is_finite() && rate > 0.0 {
        rate
    } else {
        1.0
    }
}

/// Whether a sample's `updated` can anchor extrapolation at `now`. A LastUpdatedTime minutes
/// old is normal (players leave Position and LastUpdatedTime at the track start during smooth
/// playback); only zero, the future, hours old, or one that extrapolates far past the end is not.
pub fn updated_valid(t: &Timeline, now: i64) -> bool {
    if t.updated == 0 || t.updated > now.saturating_add(FUTURE_SLACK) {
        return false;
    }
    let age = now - t.updated;
    if age > MAX_AGE {
        return false;
    }
    let ahead = (age.max(0) as f64 * effective_rate(t.rate)) as i64;
    !(t.has_duration() && t.position.saturating_add(ahead) > t.end.saturating_add(END_SLACK))
}

/// The timeline `position_at` runs on after `raw` arrives: `prev` is the previous raw sample
/// and the anchored timeline built from it. Returns the anchored timeline, what was done and
/// whether `raw.updated` was valid. A sample that only repeats the previous raw position of the
/// same playing track at the same rate keeps the anchor, so a stale Position with a fresh (or
/// zero) LastUpdatedTime never pulls the lyric backwards; a track change, a status or rate
/// change and a genuine position change always re-anchor.
pub fn anchor(
    prev: Option<(&Sample, &Timeline)>,
    raw: &Sample,
    now: i64,
) -> (Timeline, Anchor, bool) {
    let valid = updated_valid(&raw.timeline, now);
    if let Some((p, anchored)) = prev {
        let repeat = p.gen == raw.gen
            && p.status == super::Status::Playing
            && raw.status == super::Status::Playing
            && p.timeline.rate.to_bits() == raw.timeline.rate.to_bits()
            && p.timeline.position == raw.timeline.position;
        if repeat {
            let kept = Timeline {
                position: anchored.position,
                updated: anchored.updated,
                ..raw.timeline
            };
            return (kept, Anchor::Kept, valid);
        }
    }
    if valid {
        (raw.timeline, Anchor::Raw, valid)
    } else {
        let t = Timeline {
            updated: now,
            ..raw.timeline
        };
        (t, Anchor::Now, valid)
    }
}

/// Wall-clock ms until a media-time delay has played at `rate`.
pub fn wall_ms(media_ms: u32, rate: f64) -> u32 {
    (f64::from(media_ms) / effective_rate(rate))
        .round()
        .min(f64::from(u32::MAX)) as u32
}

/// `m:ss` (or `h:mm:ss`) for a non-negative duration; `negative` prefixes a minus sign.
pub fn format(ticks: i64, negative: bool) -> String {
    let s = (ticks.max(0) / TICKS_PER_SECOND) as u64;
    let sign = if negative { "-" } else { "" };
    if s >= 3600 {
        format!("{sign}{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{sign}{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = TICKS_PER_SECOND;

    fn tl() -> Timeline {
        Timeline {
            start: 0,
            end: 200 * S,
            position: 30 * S,
            updated: 1_000 * S,
            rate: 1.0,
        }
    }

    #[test]
    fn interpolates_while_playing_only() {
        let t = tl();
        assert_eq!(t.position_at(true, 1_010 * S), 40 * S);
        assert_eq!(t.position_at(false, 1_010 * S), 30 * S);
        // A clock behind the sample time never moves the position backwards.
        assert_eq!(t.position_at(true, 990 * S), 30 * S);
    }

    /// Step 8b: what the lyric timer relies on across the SMTC snapshot kinds.
    #[test]
    fn snapshots_playing_paused_seek_and_track_change() {
        let playing = tl();
        assert_eq!(
            playing.position_at(true, 1_002 * S + 500 * TICKS_PER_MS),
            32_500 * TICKS_PER_MS
        );
        // Paused: the reported position holds however long ago it was sampled.
        assert_eq!(playing.position_at(false, 5_000 * S), 30 * S);
        // A seek arrives as a new snapshot: new position, new sample time; extrapolation
        // restarts from there, never from the old sample.
        let seek = Timeline {
            position: 120 * S,
            updated: 1_005 * S,
            ..playing
        };
        assert_eq!(seek.position_at(true, 1_006 * S), 121 * S);
        let back = Timeline {
            position: 10 * S,
            updated: 1_007 * S,
            ..playing
        };
        assert_eq!(
            back.position_at(true, 1_008 * S),
            11 * S,
            "seeking backwards"
        );
        // A new track starts over at its own start with its own length.
        let next = Timeline {
            start: 0,
            end: 90 * S,
            position: 0,
            updated: 2_000 * S,
            rate: 1.0,
        };
        assert_eq!(next.position_at(true, 2_003 * S), 3 * S);
        assert_eq!(
            next.position_at(true, 9_000 * S),
            90 * S,
            "clamped to its end"
        );
    }

    #[test]
    fn rate_and_clamping() {
        let t = Timeline { rate: 2.0, ..tl() };
        assert_eq!(t.position_at(true, 1_010 * S), 50 * S);
        assert_eq!(
            t.position_at(true, 9_999 * S),
            200 * S,
            "clamped to the end"
        );
        let bad = Timeline {
            rate: f64::NAN,
            ..tl()
        };
        assert_eq!(bad.position_at(true, 1_001 * S), 31 * S, "invalid rate = 1");
        let unknown = Timeline { updated: 0, ..tl() };
        assert_eq!(unknown.position_at(true, 5_000 * S), 30 * S);
    }

    #[test]
    fn unknown_duration_is_not_clamped_and_has_no_fraction() {
        let t = Timeline { end: 0, ..tl() };
        assert_eq!(t.position_at(true, 2_000 * S), 1_030 * S);
        assert_eq!(t.fraction(50 * S), 0.0);
    }

    #[test]
    fn fraction_and_seek_round_trip() {
        let t = Timeline {
            start: 10 * S,
            end: 110 * S,
            ..tl()
        };
        assert!((t.fraction(60 * S) - 0.5).abs() < 1e-6);
        assert_eq!(t.seek_target(0.25), 35 * S);
        assert_eq!(t.seek_target(-1.0), 10 * S);
        assert_eq!(t.seek_target(7.0), 110 * S);
    }

    #[test]
    fn formatting() {
        assert_eq!(format(0, false), "0:00");
        assert_eq!(format(65 * S, false), "1:05");
        assert_eq!(format(225 * S + S / 2, true), "-3:45");
        assert_eq!(format(3_725 * S, false), "1:02:05");
        assert_eq!(format(-5, false), "0:00");
    }

    // --- Step 8b-sync: the anchor rule ---

    use super::super::Status;

    const MIN: i64 = 60 * S;
    /// 2026-01-01T00:00:00Z as FILETIME ticks (100 ns since 1601-01-01, WinRT DateTime).
    const JAN_2026: i64 = 134_116_992_000_000_000;

    fn sample(position: i64, updated: i64, status: Status, gen: u64) -> Sample {
        Sample {
            timeline: Timeline {
                start: 0,
                end: 240 * S,
                position,
                updated,
                rate: 1.0,
            },
            status,
            gen,
        }
    }

    /// Runs `anchor` from the previous (sample, anchored) pair.
    fn step(prev: &(Sample, Timeline), raw: Sample, now: i64) -> ((Sample, Timeline), Anchor) {
        let (t, a, _) = anchor(Some((&prev.0, &prev.1)), &raw, now);
        ((raw, t), a)
    }

    #[test]
    fn winrt_datetime_is_filetime() {
        // Days 1601-01-01 .. 2026-01-01: 425 years with 103 leap days.
        let days: i64 = 425 * 365 + 103;
        assert_eq!(days * 86_400 * S, JAN_2026);
        // filetime_now is on the same clock: after 2026-01-01, before 2100.
        let now = crate::platform::filetime_now();
        assert!(
            now > JAN_2026 && now < JAN_2026 + 74 * 365 * 86_400 * S,
            "{now}"
        );
    }

    #[test]
    fn validity_window() {
        let now = JAN_2026;
        let t = |position, updated| sample(position, updated, Status::Playing, 1).timeline;
        assert!(!updated_valid(&t(0, 0), now), "zero");
        assert!(!updated_valid(&t(0, now + 3 * S), now), "future");
        assert!(updated_valid(&t(0, now + S), now), "small skew");
        assert!(
            !updated_valid(&t(0, now - 2 * 3600 * S - S), now),
            "over 2 h"
        );
        assert!(
            updated_valid(&t(0, now - 3 * MIN), now),
            "3 minutes old is normal"
        );
        // 200 s in + 100 s since = 60 s past a 240 s end: just inside; more is invalid.
        assert!(updated_valid(&t(200 * S, now - 100 * S), now));
        assert!(!updated_valid(&t(200 * S, now - 101 * S), now));
    }

    #[test]
    fn valid_old_timestamp_is_not_replaced() {
        let now = JAN_2026;
        // The player left Position=0 and LastUpdatedTime at the track start, 3 minutes ago.
        let raw = sample(0, now - 3 * MIN, Status::Playing, 1);
        let (t, a, valid) = anchor(None, &raw, now);
        assert!(valid);
        assert_eq!(a, Anchor::Raw);
        assert_eq!(t.updated, now - 3 * MIN);
        assert_eq!(
            t.position_at(true, now),
            3 * MIN,
            "not snapped back to 0:00"
        );
        // The same read again a second later keeps it.
        let ((_, t2), a2) = step(&(raw, t), raw, now + S);
        assert_eq!(a2, Anchor::Kept);
        assert_eq!(t2.position_at(true, now + S), 3 * MIN + S);
    }

    #[test]
    fn stale_position_with_fresh_timestamp_keeps_the_anchor() {
        let now = JAN_2026;
        let first = sample(30 * S, now - 10 * S, Status::Playing, 1);
        let (t, _, _) = anchor(None, &first, now);
        // 20 s later the player re-sends Position 30 s with a fresh LastUpdatedTime.
        let stale = sample(30 * S, now + 20 * S, Status::Playing, 1);
        let ((_, t2), a) = step(&(first, t), stale, now + 20 * S);
        assert_eq!(a, Anchor::Kept);
        assert_eq!(
            t2.position_at(true, now + 20 * S),
            60 * S,
            "never pulled back to 30 s"
        );
    }

    #[test]
    fn invalid_timestamps_fall_back_to_now() {
        let now = JAN_2026;
        for updated in [0, now + 10 * S, now - 3 * 3600 * S] {
            let raw = sample(45 * S, updated, Status::Playing, 1);
            let (t, a, valid) = anchor(None, &raw, now);
            assert!(!valid);
            assert_eq!(a, Anchor::Now);
            assert_eq!(t.updated, now);
            assert_eq!(
                t.position_at(true, now + 2 * S),
                47 * S,
                "extrapolates, not frozen"
            );
        }
    }

    #[test]
    fn repeat_zero_timestamp_read_keeps_the_anchor() {
        let now = JAN_2026;
        let raw = sample(45 * S, 0, Status::Playing, 1);
        let (t, _, _) = anchor(None, &raw, now);
        let ((_, t2), a) = step(&(raw, t), raw, now + 5 * S);
        assert_eq!(a, Anchor::Kept);
        assert_eq!(t2.updated, now);
        assert_eq!(
            t2.position_at(true, now + 5 * S),
            50 * S,
            "not reset to 45 s"
        );
        // A different position with LastUpdatedTime 0 is a real change: anchored on now.
        let moved = sample(100 * S, 0, Status::Playing, 1);
        let ((_, t3), a3) = step(&(raw, t2), moved, now + 6 * S);
        assert_eq!(a3, Anchor::Now);
        assert_eq!(t3.position_at(true, now + 6 * S), 100 * S);
    }

    #[test]
    fn play_pause_seek_rate_and_track_change_reanchor() {
        let now = JAN_2026;
        let playing = sample(30 * S, now, Status::Playing, 1);
        let start = (playing, playing.timeline);
        // Pause (same position): re-anchored, frozen.
        let paused = sample(30 * S, now + 5 * S, Status::Paused, 1);
        let (_, a) = step(&start, paused, now + 5 * S);
        assert_eq!(a, Anchor::Raw);
        // Resume with the same position.
        let resumed = sample(30 * S, now + 9 * S, Status::Playing, 1);
        let ((_, t), a) = step(&(paused, paused.timeline), resumed, now + 9 * S);
        assert_eq!(a, Anchor::Raw);
        assert_eq!(t.position_at(true, now + 10 * S), 31 * S);
        // Seek backwards.
        let seek = sample(5 * S, now + 2 * S, Status::Playing, 1);
        let ((_, t), a) = step(&start, seek, now + 2 * S);
        assert_eq!(a, Anchor::Raw);
        assert_eq!(t.position_at(true, now + 3 * S), 6 * S);
        // Rate change with the same position.
        let mut fast = sample(30 * S, now + S, Status::Playing, 1);
        fast.timeline.rate = 2.0;
        let (_, a) = step(&start, fast, now + S);
        assert_eq!(a, Anchor::Raw);
        // The next track still carrying the old position: re-anchored, not kept.
        let next = sample(30 * S, now + 3 * S, Status::Playing, 2);
        let (_, a) = step(&start, next, now + 3 * S);
        assert_eq!(a, Anchor::Raw);
    }

    #[test]
    fn timer_delay_follows_the_rate() {
        assert_eq!(wall_ms(2_000, 2.0), 1_000);
        assert_eq!(wall_ms(2_000, 0.5), 4_000);
        assert_eq!(wall_ms(2_000, 1.0), 2_000);
        assert_eq!(wall_ms(2_000, 0.0), 2_000, "invalid rate = 1");
        assert_eq!(wall_ms(2_000, f64::NAN), 2_000);
    }
}
