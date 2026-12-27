//! LRC lyrics (ARCHITECTURE §9.1): `[mm:ss.xx]` time tags, several per line allowed, and an
//! optional `[offset:±ms]` header. Pure and unit tested; malformed tags are skipped, never fatal.

/// Lines kept from one file (a long live recording has a few hundred).
pub const MAX_LINES: usize = 2000;
/// Characters kept per line; the view clips anything wider anyway.
pub const MAX_LINE_CHARS: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Time of the line from the start of the track, ms.
    pub ms: u32,
    pub text: String,
}

/// Parses an LRC document into lines sorted by time (stable for equal times).
pub fn parse(src: &str) -> Vec<Line> {
    let mut offset: i64 = 0;
    let mut out: Vec<Line> = Vec::new();
    for raw in src.lines() {
        let mut rest = raw.trim_start_matches('\u{feff}').trim();
        let mut stamps: [u32; 8] = [0; 8];
        let mut n = 0;
        while let Some(body) = rest.strip_prefix('[') {
            let Some(end) = body.find(']') else { break };
            let tag = &body[..end];
            rest = &body[end + 1..];
            if let Some(ms) = time_tag(tag) {
                if n < stamps.len() {
                    stamps[n] = ms;
                    n += 1;
                }
            } else if let Some(v) = tag.strip_prefix("offset:") {
                offset = v.trim().parse::<i64>().unwrap_or(0);
            }
        }
        if n == 0 {
            continue;
        }
        let text: String = rest.trim().chars().take(MAX_LINE_CHARS).collect();
        for &ms in &stamps[..n] {
            if out.len() >= MAX_LINES {
                break;
            }
            out.push(Line {
                ms,
                text: text.clone(),
            });
        }
    }
    // A positive offset makes the lyrics appear sooner.
    for l in &mut out {
        l.ms = (i64::from(l.ms) - offset).clamp(0, i64::from(u32::MAX)) as u32;
    }
    out.sort_by_key(|l| l.ms);
    out
}

/// `mm:ss`, `mm:ss.x`, `mm:ss.xx`, `mm:ss.xxx` (also `:` before the fraction) to ms.
fn time_tag(tag: &str) -> Option<u32> {
    let (min, rest) = tag.split_once(':')?;
    if min.is_empty() || min.len() > 3 || !min.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (sec, frac) = match rest.find(['.', ':']) {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    };
    if sec.len() != 2 || !sec.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let s: u32 = sec.parse().ok()?;
    if s >= 60 {
        return None;
    }
    let m: u32 = min.parse().ok()?;
    let f: u32 = if frac.is_empty() {
        0
    } else {
        frac.parse::<u32>().ok()? * 10u32.pow(3 - frac.len() as u32)
    };
    Some((m * 60 + s) * 1000 + f)
}

/// Parsed lyrics: synced (LRC time tags) or plain text whose lines carry no time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    pub synced: bool,
}

/// Paced length of one plain line when the track's duration is unknown, ms.
pub const PLAIN_LINE_MS: u32 = 4000;

/// Plain (unsynced) lyrics: one line per non-blank text line, `ms` left at 0 (`plain_at`
/// paces them). Same caps as `parse`.
pub fn parse_plain(src: &str) -> Vec<Line> {
    src.lines()
        .map(|l| l.trim_start_matches('\u{feff}').trim())
        .filter(|l| !l.is_empty())
        .take(MAX_LINES)
        .map(|l| Line {
            ms: 0,
            text: l.chars().take(MAX_LINE_CHARS).collect(),
        })
        .collect()
}

/// Plain lyrics have no times, so they are paced evenly over the track (the first line at 0,
/// the last ending with the track): an approximation, but each line holds steadily for the
/// same time instead of flashing or jumping. Returns the line at `pos_ms` and the ms until the
/// next one (None on the last).
pub fn plain_at(n: usize, pos_ms: u32, duration_ms: u32) -> Option<(usize, Option<u32>)> {
    if n == 0 {
        return None;
    }
    let (n, pos) = (n as u64, u64::from(pos_ms));
    let start = |i: u64| -> u64 {
        if duration_ms == 0 {
            i * u64::from(PLAIN_LINE_MS)
        } else {
            i * u64::from(duration_ms) / n
        }
    };
    // Largest i with start(i) <= pos (start is monotonic; n is capped at MAX_LINES).
    let mut i = if duration_ms == 0 {
        pos / u64::from(PLAIN_LINE_MS)
    } else {
        pos * n / u64::from(duration_ms)
    }
    .min(n - 1);
    while i > 0 && start(i) > pos {
        i -= 1;
    }
    while i + 1 < n && start(i + 1) <= pos {
        i += 1;
    }
    let next = (i + 1 < n).then(|| (start(i + 1) - pos) as u32);
    Some((i as usize, next))
}

/// Index of the line showing at `pos_ms` (the last one at or before it).
pub fn line_at(lines: &[Line], pos_ms: u32) -> Option<usize> {
    let i = lines.partition_point(|l| l.ms <= pos_ms);
    i.checked_sub(1)
}

/// Time of the first line after `pos_ms`.
pub fn next_after(lines: &[Line], pos_ms: u32) -> Option<u32> {
    let i = lines.partition_point(|l| l.ms <= pos_ms);
    lines.get(i).map(|l| l.ms)
}

/// The synced line a live pill shows at `pos_ms` and the ms until the next time tag. A blank
/// line (an instrumental gap) or a position before the first line shows nothing, so the pill
/// never carries an empty "notes only" line. Pure.
pub fn live_at(lines: &[Line], pos_ms: u32) -> (Option<usize>, Option<u32>) {
    let next = next_after(lines, pos_ms).map(|n| n - pos_ms);
    let i = line_at(lines, pos_ms).filter(|&i| !lines[i].text.trim().is_empty());
    (i, next)
}

/// The live line's time tags around a position, ms from the track start.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LineTime {
    /// The line's own time tag.
    pub start: u32,
    /// The playback position.
    pub pos: u32,
    /// The next time tag, None on the last line.
    pub next: Option<u32>,
}

/// The time tags of the line `live_at` shows at `pos_ms` (None in a gap). Pure.
pub fn live_time(lines: &[Line], pos_ms: u32) -> Option<LineTime> {
    let (i, _) = live_at(lines, pos_ms);
    Some(LineTime {
        start: lines[i?].ms,
        pos: pos_ms,
        next: next_after(lines, pos_ms),
    })
}

/// A last line has no next tag: its karaoke sweep takes this long, ms.
pub const LAST_LINE_MS: u32 = 4000;
/// A sweep is never faster than this, ms (a rapid line still reads as a sweep).
pub const MIN_SWEEP_MS: u32 = 300;

/// The karaoke sweep of a line: the lit fraction now and the ms left to light the rest.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sweep {
    pub fraction: f32,
    pub remaining_ms: u32,
}

/// Where the sweep of the line `t` stands: the line lasts until the next tag (LAST_LINE_MS
/// for the last line), at least MIN_SWEEP_MS. Pure.
pub fn sweep(t: LineTime) -> Sweep {
    let dur = t
        .next
        .map_or(LAST_LINE_MS, |n| n.saturating_sub(t.start))
        .max(MIN_SWEEP_MS);
    let elapsed = t.pos.saturating_sub(t.start).min(dur);
    Sweep {
        fraction: elapsed as f32 / dur as f32,
        remaining_ms: dur - elapsed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_spans_the_line_from_its_position() {
        let t = |start, pos, next| sweep(LineTime { start, pos, next });
        // A 4 s line at its start, and mid-line after a seek.
        assert_eq!(
            t(2000, 2000, Some(6000)),
            Sweep {
                fraction: 0.0,
                remaining_ms: 4000
            }
        );
        assert_eq!(
            t(2000, 4000, Some(6000)),
            Sweep {
                fraction: 0.5,
                remaining_ms: 2000
            }
        );
        // A rapid 120 ms line still sweeps over MIN_SWEEP_MS.
        assert_eq!(
            t(1000, 1000, Some(1120)),
            Sweep {
                fraction: 0.0,
                remaining_ms: 300
            }
        );
        // The last line: LAST_LINE_MS, and fully lit once that has passed.
        assert_eq!(
            t(9000, 10_000, None),
            Sweep {
                fraction: 0.25,
                remaining_ms: 3000
            }
        );
        assert_eq!(
            t(9000, 60_000, None),
            Sweep {
                fraction: 1.0,
                remaining_ms: 0
            }
        );
        // A paused position freezes the same fraction (no time passes in the snapshot).
        assert_eq!(t(2000, 3000, Some(6000)).fraction, 0.25);
    }

    #[test]
    fn live_time_is_the_shown_line() {
        let l = parse(
            "[00:02.00]First
[00:04.50]
[00:06.00]Second",
        );
        assert_eq!(live_time(&l, 1000), None, "intro");
        assert_eq!(
            live_time(&l, 3000),
            Some(LineTime {
                start: 2000,
                pos: 3000,
                next: Some(4500)
            })
        );
        assert_eq!(live_time(&l, 5000), None, "blank line");
        assert_eq!(
            live_time(&l, 7000),
            Some(LineTime {
                start: 6000,
                pos: 7000,
                next: None
            })
        );
    }

    #[test]
    fn live_line_follows_time_tags_and_skips_gaps() {
        let l = parse("[00:02.00]First\n[00:04.50]\n[00:06.00]Second\n[00:09.00]Last");
        assert_eq!(
            live_at(&l, 0),
            (None, Some(2000)),
            "intro: nothing, timer to line 1"
        );
        assert_eq!(live_at(&l, 2000), (Some(0), Some(2500)));
        assert_eq!(live_at(&l, 4400), (Some(0), Some(100)));
        assert_eq!(live_at(&l, 4500), (None, Some(1500)), "blank line: gap");
        assert_eq!(live_at(&l, 6000), (Some(2), Some(3000)), "transition");
        assert_eq!(
            live_at(&l, 60_000),
            (Some(3), None),
            "last line holds, no timer"
        );
        assert_eq!(live_at(&[], 1000), (None, None));
    }

    #[test]
    fn plain_lyrics_pace_evenly() {
        let lines = parse_plain("\u{feff}One\n\n  Two \nThree\n");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].text, "Two");
        // 3 lines over 30 s: 10 s each.
        assert_eq!(plain_at(3, 0, 30_000), Some((0, Some(10_000))));
        assert_eq!(plain_at(3, 12_000, 30_000), Some((1, Some(8_000))));
        assert_eq!(plain_at(3, 29_000, 30_000), Some((2, None)));
        assert_eq!(plain_at(3, 99_000, 30_000), Some((2, None)));
        // Unknown duration: a fixed pace.
        assert_eq!(plain_at(3, 4_500, 0), Some((1, Some(3_500))));
        assert_eq!(plain_at(0, 0, 0), None);
    }

    fn times(l: &[Line]) -> Vec<u32> {
        l.iter().map(|x| x.ms).collect()
    }

    #[test]
    fn plain_lines_and_fraction_widths() {
        let l = parse("[00:01.5]a\n[00:02.25]b\n[00:03.125]c\n[01:04]d\n[100:00.00]e");
        assert_eq!(times(&l), [1500, 2250, 3125, 64000, 6_000_000]);
        assert_eq!(l[0].text, "a");
        assert_eq!(l[3].text, "d");
    }

    #[test]
    fn multi_timestamp_lines_expand_and_sort() {
        let l = parse("[00:10.00][00:02.00]chorus\n[00:05.00]verse");
        assert_eq!(times(&l), [2000, 5000, 10000]);
        assert_eq!(l[0].text, "chorus");
        assert_eq!(l[2].text, "chorus");
    }

    #[test]
    fn offset_shifts_every_line_and_clamps_at_zero() {
        let l = parse("[offset:+500]\n[00:01.00]a\n[00:00.20]b");
        assert_eq!(times(&l), [0, 500]);
        let l = parse("[offset:-250]\n[00:01.00]a");
        assert_eq!(times(&l), [1250]);
    }

    #[test]
    fn malformed_input_is_skipped() {
        let src = "[ar:Someone]\n[ti:Title]\nno tags here\n[00:61.00]bad sec\n[0a:10.00]bad\n\
                   [00:10.1234]too fine\n[00:05.00\n[]\n[00:07.00]ok\n[:10]x\n[00:08]  spaced  ";
        let l = parse(src);
        assert_eq!(times(&l), [7000, 8000]);
        assert_eq!(l[1].text, "spaced");
        assert!(parse("").is_empty());
        assert!(parse("\u{feff}[00:01.00]bom")[0].text == "bom");
    }

    #[test]
    fn caps_hold() {
        let long = format!("[00:01.00]{}", "x".repeat(500));
        assert_eq!(parse(&long)[0].text.chars().count(), MAX_LINE_CHARS);
        let many: String = (0..3000)
            .map(|i| format!("[{:02}:{:02}.00]l\n", i / 60 % 100, i % 60))
            .collect();
        assert_eq!(parse(&many).len(), MAX_LINES);
    }

    #[test]
    fn lookup_current_and_next_line() {
        let l = parse("[00:01.00]a\n[00:03.00]b\n[00:05.00]c");
        assert_eq!(line_at(&l, 0), None);
        assert_eq!(line_at(&l, 1000), Some(0));
        assert_eq!(line_at(&l, 4999), Some(1));
        assert_eq!(line_at(&l, 9000), Some(2));
        assert_eq!(next_after(&l, 0), Some(1000));
        assert_eq!(next_after(&l, 1000), Some(3000));
        assert_eq!(next_after(&l, 5000), None);
    }
}
