//! How much of its usage limit each agent has spent, read from what the agents keep on this PC:
//! Codex writes `rate_limits` into its session logs after every turn; Claude Code caches the
//! answer of its own `/usage` in `.claude.json`. Read only, on T2, when the owner opens the
//! Agents tab and after an agent finishes; only percentages and reset times leave this file.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::connect::Agent;

/// The tail of a Codex log looked at: the last turn's counts are near its end.
const TAIL: u64 = 512 * 1024;
/// A larger `.claude.json` than this is left alone.
const CLAUDE_MAX: u64 = 16 * 1024 * 1024;
/// A session may run past midnight: this many of the newest day folders are looked at.
const DAYS: usize = 3;
/// Shares that are worth a word, percent.
pub const WARN_AT: [f32; 2] = [80.0, 95.0];

/// One limit: what is spent of a span that starts over at `resets`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub used: f32,
    pub minutes: u32,
    /// Unix seconds.
    pub resets: i64,
}

/// An agent's limits as of `at` (unix seconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Usage {
    pub windows: [Option<Window>; 2],
    pub at: i64,
}

impl Usage {
    /// The limit closest to its end; None when every span started over since it was read.
    pub fn tightest(&self, now: i64) -> Option<Window> {
        self.windows
            .into_iter()
            .flatten()
            .filter(|w| w.resets > now)
            .max_by(|a, b| a.used.total_cmp(&b.used))
    }
}

/// "5 h", "week", "month": a span in words. Pure.
pub fn span(minutes: u32) -> String {
    match minutes {
        0..=59 => format!("{minutes} min"),
        60..=1439 => format!("{} h", minutes / 60),
        10_080 => "week".to_owned(),
        40_320..=44_640 => "month".to_owned(),
        m => format!("{} days", m / 1440),
    }
}

/// The highest `WARN_AT` step `used` has reached. Pure.
pub fn step(used: f32) -> Option<usize> {
    WARN_AT.iter().rposition(|&w| used >= w)
}

/// What was last said about a span: when it starts over and the step.
pub type Said = Option<(i64, usize)>;
/// The start-over time of one span wanders by seconds from one read to the next.
const SAME_SPAN_S: i64 = 300;

/// The limit to warn about: the most used one at a step nobody was told of. `said` holds a place
/// for each window, so two limits taking turns at the top are not said over and over. Pure.
pub fn warning(u: &Usage, now: i64, said: &mut [Said; 2]) -> Option<Window> {
    let mut worst: Option<(usize, usize, Window)> = None;
    for (i, w) in u.windows.iter().enumerate() {
        let Some(w) = w.filter(|w| w.resets > now) else {
            continue;
        };
        let Some(step) = step(w.used) else {
            continue;
        };
        if let Some((resets, s)) = &mut said[i] {
            if (*resets - w.resets).abs() <= SAME_SPAN_S {
                *resets = w.resets;
                if *s >= step {
                    continue;
                }
            }
        }
        if worst.is_none_or(|(.., b)| w.used > b.used) {
            worst = Some((i, step, w));
        }
    }
    let (i, step, w) = worst?;
    said[i] = Some((w.resets, step));
    Some(w)
}

/// Unix seconds of an ISO 8601 time ("2026-12-04T13:20:00.249+00:00"); its offset is applied.
/// Pure.
pub fn iso_secs(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if !s.is_ascii() || b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let clock = n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days since 1970 (the civil calendar counted from March).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let zone = s[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let shift = match zone.as_bytes() {
        [] | [b'Z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let two = |a: &u8, b: &u8| {
                i64::from(a.wrapping_sub(b'0')) * 10 + i64::from(b.wrapping_sub(b'0'))
            };
            let v = two(h1, h2) * 3600 + two(m1, m2) * 60;
            if *sign == b'+' {
                v
            } else {
                -v
            }
        }
        _ => return None,
    };
    Some(days * 86_400 + clock - shift)
}

fn window(used: f32, minutes: u32, resets: i64) -> Option<Window> {
    used.is_finite().then(|| Window {
        used: used.clamp(0.0, 100.0),
        minutes,
        resets,
    })
}

// ---- Codex -------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct CodexLine {
    timestamp: String,
    payload: CodexPayload,
}

#[derive(Deserialize)]
struct CodexPayload {
    rate_limits: Option<CodexLimits>,
}

#[derive(Deserialize)]
struct CodexLimits {
    primary: Option<CodexWindow>,
    secondary: Option<CodexWindow>,
}

#[derive(Deserialize)]
struct CodexWindow {
    used_percent: f32,
    window_minutes: u32,
    resets_at: i64,
}

/// The newest limits in the end of a Codex session log. Pure.
pub fn codex_tail(text: &str) -> Option<Usage> {
    text.lines()
        .rev()
        .filter(|l| l.contains("\"rate_limits\""))
        .find_map(|l| {
            let l: CodexLine = serde_json::from_str(l).ok()?;
            let r = l.payload.rate_limits?;
            let w = |w: Option<CodexWindow>| {
                w.and_then(|w| window(w.used_percent, w.window_minutes, w.resets_at))
            };
            Some(Usage {
                windows: [w(r.primary), w(r.secondary)],
                at: iso_secs(&l.timestamp)?,
            })
        })
}

/// The entries of `dir`, newest name first (the folders are named by date).
fn by_name(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v
}

/// The Codex session log written last.
fn newest_log(home: &Path) -> Option<PathBuf> {
    by_name(&home.join(".codex").join("sessions"))
        .iter()
        .flat_map(|y| by_name(y))
        .flat_map(|m| by_name(&m))
        .take(DAYS)
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

fn codex(home: &Path) -> Option<Usage> {
    let mut f = File::open(newest_log(home)?).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut b = Vec::new();
    f.take(TAIL).read_to_end(&mut b).ok()?;
    codex_tail(&String::from_utf8_lossy(&b))
}

// ---- Claude Code -------------------------------------------------------------------------------

#[derive(Deserialize)]
struct ClaudeFile {
    #[serde(rename = "cachedUsageUtilization")]
    cached: Option<ClaudeCache>,
}

#[derive(Deserialize)]
struct ClaudeCache {
    #[serde(rename = "fetchedAtMs")]
    fetched_ms: i64,
    utilization: ClaudeWindows,
}

#[derive(Deserialize)]
struct ClaudeWindows {
    five_hour: Option<ClaudeWindow>,
    seven_day: Option<ClaudeWindow>,
}

#[derive(Deserialize)]
struct ClaudeWindow {
    utilization: Option<f32>,
    resets_at: Option<String>,
}

/// The limits Claude Code cached last. Pure.
pub fn claude_cache(json: &str) -> Option<Usage> {
    let c = serde_json::from_str::<ClaudeFile>(json).ok()?.cached?;
    let w = |w: Option<ClaudeWindow>, minutes: u32| {
        let w = w?;
        window(w.utilization?, minutes, iso_secs(w.resets_at.as_deref()?)?)
    };
    Some(Usage {
        windows: [
            w(c.utilization.five_hour, 300),
            w(c.utilization.seven_day, 10_080),
        ],
        at: c.fetched_ms / 1000,
    })
}

fn claude(home: &Path) -> Option<Usage> {
    let p = home.join(".claude.json");
    if std::fs::metadata(&p).ok()?.len() > CLAUDE_MAX {
        return None;
    }
    claude_cache(&std::fs::read_to_string(p).ok()?)
}

/// What `agent` keeps about its limits under `home` (T2).
pub fn read(home: &Path, agent: Agent) -> Option<Usage> {
    match agent {
        Agent::Claude => claude(home),
        Agent::Codex => codex(home),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_limit_is_said_once_a_step() {
        let of = |five: (f32, i64), week: (f32, i64)| Usage {
            windows: [window(five.0, 300, five.1), window(week.0, 10_080, week.1)],
            at: 0,
        };
        let mut said = [None; 2];
        let mut say = |u: Usage, now: i64| warning(&u, now, &mut said).map(|w| w.minutes);
        let week = |used: f32| (used, 600_000);
        assert_eq!(say(of((10.0, 18_000), week(70.0)), 0), None);
        assert_eq!(say(of((10.0, 18_000), week(85.0)), 0), Some(10_080));
        // The short limit passes the long one: its own word, once.
        assert_eq!(say(of((90.0, 18_000), week(85.0)), 0), Some(300));
        assert_eq!(
            say(of((91.0, 18_001), week(86.0)), 0),
            None,
            "a second later"
        );
        assert_eq!(
            say(of((97.0, 18_000), week(86.0)), 0),
            Some(300),
            "next step"
        );
        // It starts over: the week's limit is on top again, and was said.
        assert_eq!(say(of((97.0, 18_000), week(86.0)), 18_000), None);
        assert_eq!(say(of((5.0, 36_000), week(87.0)), 18_100), None);
        assert_eq!(
            say(of((82.0, 36_000), week(88.0)), 30_000),
            Some(300),
            "a new span"
        );
        assert_eq!(say(of((82.0, 36_000), week(96.0)), 30_000), Some(10_080));
    }

    #[test]
    fn iso_times_become_unix_seconds() {
        assert_eq!(iso_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_secs("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(iso_secs("2024-02-29T12:00:00.5Z"), Some(1_709_208_000));
        let utc = iso_secs("2026-12-04T13:20:00.249254+00:00");
        assert_eq!(utc, iso_secs("2026-12-04T18:50:00+05:30"));
        assert_eq!(iso_secs("2026-13-04T13:20:00Z"), None);
        assert_eq!(iso_secs("soon"), None);
    }

    #[test]
    fn codex_takes_the_last_counts_of_the_log() {
        let line = |at: &str, p: f32| {
            format!(
                r#"{{"timestamp":"{at}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":{p},"window_minutes":43200,"resets_at":1783954023}},"secondary":null,"plan_type":"go"}}}}}}"#
            )
        };
        let log = format!(
            "half a line\"rate_limits\"\n{}\n{}\n{{\"payload\":{{\"type\":\"other\"}}}}\n",
            line("2026-06-13T14:59:21.020Z", 13.0),
            line("2026-06-13T15:00:37.885Z", 16.0),
        );
        let u = codex_tail(&log).expect("limits");
        let w = u.tightest(u.at).expect("a window");
        assert_eq!((w.used, w.minutes, w.resets), (16.0, 43_200, 1_783_954_023));
        assert_eq!(span(w.minutes), "month");
        assert_eq!(u.tightest(1_783_954_023), None, "the month started over");
        assert_eq!(codex_tail("nothing here"), None);
    }

    #[test]
    fn claude_reads_its_cached_answer() {
        let j = r#"{"other":{"deep":[1,2]},"cachedUsageUtilization":{"fetchedAtMs":1780000000000,
            "utilization":{"five_hour":{"utilization":86,"resets_at":"2026-12-04T13:20:00.2+00:00"},
            "seven_day":{"utilization":25,"resets_at":"2026-12-09T13:00:00+00:00"},"new_kind":null}}}"#;
        let u = claude_cache(j).expect("limits");
        let five = iso_secs("2026-12-04T13:20:00Z").expect("time");
        let w = u.tightest(five - 60).expect("a window");
        assert_eq!((w.used, span(w.minutes)), (86.0, "5 h".to_owned()));
        let w = u.tightest(five + 60).expect("the week still counts");
        assert_eq!((w.used, span(w.minutes)), (25.0, "week".to_owned()));
        assert_eq!(claude_cache("{}"), None);
        assert_eq!(claude_cache("not json"), None);
    }

    /// Reads this PC's own files: `cargo test limits_on_this_pc -- --ignored --nocapture`.
    #[test]
    #[ignore = "depends on the agents installed here"]
    fn limits_on_this_pc() {
        let home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .expect("a profile");
        for a in [Agent::Claude, Agent::Codex] {
            println!("{}: {:?}", a.name(), read(&home, a));
        }
    }

    #[test]
    fn warnings_come_in_steps() {
        assert_eq!(step(79.9), None);
        assert_eq!(step(80.0), Some(0));
        assert_eq!(step(99.0), Some(1));
    }
}
