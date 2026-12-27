//! The phone's discrete controls (Step 9b, ARCHITECTURE §9.4; since Remote Phase 5 reached only
//! through a Pilox Remote `cmd`). Pure: the connection threads parse every action here (short
//! arguments, bounded numbers) and hold power actions behind a two-tap guard. The app turns a
//! parsed action into the same calls the island's own controls make (`app::deck`).

/// An action's argument is a number or nothing; anything longer is refused (413).
pub const MAX_ACTION_BODY: u64 = 16;
/// A power action runs only when its second tap comes within this long of the first.
pub const POWER_CONFIRM_MS: u64 = 4_000;
/// Restart and Shutdown refuse a second tap sooner than this after the first (Remote Phase
/// 5B): the System tab arms them with a 1 s hold, and a confirm this fast is a bounce, not a
/// decision.
pub const POWER_SETTLE_MS: u64 = 700;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    DisplayOff,
    Sleep,
    /// The System tab's Power card (Remote Phase 5B); never forced.
    Restart,
    Shutdown,
}

impl PowerAction {
    /// Ends the session: its confirm must also wait `POWER_SETTLE_MS`.
    pub fn ends_session(self) -> bool {
        matches!(self, PowerAction::Restart | PowerAction::Shutdown)
    }
}

/// What a phone asked for. Debug output names the action, never a value worth hiding (a
/// level, a request id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteAction {
    Media(MediaKey),
    /// Percent.
    Volume(u8),
    MuteToggle,
    /// Percent.
    Brightness(u8),
    /// A Focus session of this many minutes (1..=180, Step 9d).
    FocusStart(u16),
    FocusPause,
    FocusResume,
    FocusEnd,
    /// Only after `PowerGuard` confirmed it.
    Power(PowerAction),
    /// Pilox Remote (`proto::remote_cmd`): seconds from the track's start.
    SeekTo(u32),
    /// Pilox Remote: `THEMES[n]`.
    IslandTheme(u8),
    /// Pilox Remote: game mode on (the mode it had before Off, else Strip) or Off.
    GameGate(bool),
    /// Pilox Remote: the island hidden (as Ctrl+Alt+H) or shown.
    HideIsland(bool),
    /// Pilox Remote: complete this pending reminder.
    ReminderDone(i64),
}

/// A parsed action: one to run, or a power action for the guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(RemoteAction),
    Power(PowerAction),
}

/// An argument of ASCII digits with an optional leading '-', at most 6 characters. Pure.
fn number(body: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(body).ok()?;
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty() || s.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn ranged<T: TryFrom<i64>>(body: &[u8], lo: i64, hi: i64) -> Result<T, u16> {
    number(body)
        .filter(|n| (lo..=hi).contains(n))
        .and_then(|n| T::try_from(n).ok())
        .ok_or(400)
}

fn empty(body: &[u8], a: Parsed) -> Result<Parsed, u16> {
    if body.is_empty() {
        Ok(a)
    } else {
        Err(400)
    }
}

/// `op` is the action's name ("media/next"), `body` its whole argument. 404 for an unknown
/// action, 400 for an argument that does not fit it. Pure.
pub fn parse_action(op: &str, body: &[u8]) -> Result<Parsed, u16> {
    use Parsed::Run;
    use RemoteAction as A;
    match op {
        "media/play-pause" => empty(body, Run(A::Media(MediaKey::PlayPause))),
        "media/next" => empty(body, Run(A::Media(MediaKey::Next))),
        "media/previous" => empty(body, Run(A::Media(MediaKey::Previous))),
        "volume" => ranged(body, 0, 100).map(|v| Run(A::Volume(v))),
        "mute" => empty(body, Run(A::MuteToggle)),
        "brightness" => ranged(body, 0, 100).map(|v| Run(A::Brightness(v))),
        "focus/start" => ranged(
            body,
            i64::from(crate::modules::focus::MIN_MINUTES),
            i64::from(crate::modules::focus::MAX_MINUTES),
        )
        .map(|m| Run(A::FocusStart(m))),
        "focus/pause" => empty(body, Run(A::FocusPause)),
        "focus/resume" => empty(body, Run(A::FocusResume)),
        "focus/end" => empty(body, Run(A::FocusEnd)),
        "power/lock" => empty(body, Parsed::Power(PowerAction::Lock)),
        "power/display-off" => empty(body, Parsed::Power(PowerAction::DisplayOff)),
        "power/sleep" => empty(body, Parsed::Power(PowerAction::Sleep)),
        "power/restart" => empty(body, Parsed::Power(PowerAction::Restart)),
        "power/shutdown" => empty(body, Parsed::Power(PowerAction::Shutdown)),
        _ => Err(404),
    }
}

/// What a power tap did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guarded {
    /// First tap: armed; the page asks for a second tap (202).
    Armed,
    /// Second tap of the same action in time: run it (200).
    Confirmed,
    /// A Restart or Shutdown confirm within `POWER_SETTLE_MS` of its arm: refused (425), and
    /// the arm stands.
    TooSoon,
}

/// Every power action needs two taps of the same action within `POWER_CONFIRM_MS`; a tap of
/// another action (or a late one) arms afresh. A confirmed action disarms. Restart and
/// Shutdown also refuse a confirm sooner than `POWER_SETTLE_MS`. Pure.
#[derive(Debug, Default)]
pub struct PowerGuard {
    armed: Option<(PowerAction, u64)>,
}

impl PowerGuard {
    pub fn press(&mut self, a: PowerAction, now_ms: u64) -> Guarded {
        match self.armed {
            Some((was, at)) if was == a && now_ms.saturating_sub(at) <= POWER_CONFIRM_MS => {
                if a.ends_session() && now_ms.saturating_sub(at) < POWER_SETTLE_MS {
                    return Guarded::TooSoon;
                }
                self.armed = None;
                Guarded::Confirmed
            }
            _ => {
                self.armed = Some((a, now_ms));
                Guarded::Armed
            }
        }
    }
}

/// The artwork as a 24-bit bottom-up BMP: the app already holds it decoded at display size
/// (`px` × `px` premultiplied BGRA); un-premultiplied over black is the same as dropping
/// alpha for opaque covers. No full-size bitmap is kept or made. None for a wrong buffer.
/// Pure.
pub fn art_bmp(bgra: &[u8], px: u32) -> Option<Vec<u8>> {
    let n = px as usize;
    if n == 0 || bgra.len() != n * n * 4 {
        return None;
    }
    let row = (n * 3 + 3) & !3;
    let data = row * n;
    let total = 54 + data;
    let mut b = Vec::with_capacity(total);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&(total as u32).to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(px as i32).to_le_bytes());
    b.extend_from_slice(&(px as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&(data as u32).to_le_bytes());
    b.extend_from_slice(&2835u32.to_le_bytes());
    b.extend_from_slice(&2835u32.to_le_bytes());
    b.extend_from_slice(&[0; 8]);
    for y in (0..n).rev() {
        let src = &bgra[y * n * 4..(y + 1) * n * 4];
        for p in src.as_chunks::<4>().0 {
            b.extend_from_slice(&p[..3]);
        }
        b.resize(b.len() + (row - n * 3), 0);
    }
    Some(b)
}

/// The art route's query: exactly `v=<digits>` (the generation, which makes the URL change
/// with the cover so the phone may cache it for good). Pure.
pub fn art_query_ok(query: &str) -> bool {
    query
        .strip_prefix("v=")
        .is_some_and(|g| !g.is_empty() && g.len() <= 20 && g.bytes().all(|b| b.is_ascii_digit()))
}

/// The position for an absolute seek to `secs`, 100 ns ticks: clamped to the track (only to
/// its start when the duration is unknown: a source that reports no length must not snap to
/// 0:00). Pure.
pub fn seek_abs(secs: u32, start: i64, end: i64) -> i64 {
    let t =
        start.saturating_add(i64::from(secs) * crate::modules::media::timeline::TICKS_PER_SECOND);
    if end > start {
        t.min(end)
    } else {
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::media::timeline::TICKS_PER_SECOND as S;

    #[test]
    fn arguments_are_validated_strictly() {
        use Parsed::Run;
        use RemoteAction as A;
        assert_eq!(
            parse_action("media/next", b""),
            Ok(Run(A::Media(MediaKey::Next)))
        );
        assert_eq!(
            parse_action("media/next", b"x"),
            Err(400),
            "no body expected"
        );
        assert_eq!(parse_action("volume", b"0"), Ok(Run(A::Volume(0))));
        assert_eq!(parse_action("volume", b"100"), Ok(Run(A::Volume(100))));
        assert_eq!(parse_action("volume", b"101"), Err(400));
        assert_eq!(parse_action("volume", b"-1"), Err(400));
        assert_eq!(parse_action("volume", b"0000050"), Err(400), "too long");
        for bad in [&b"+10"[..], b" 10", b"10\n", b"", b"-", b"1e1"] {
            assert_eq!(parse_action("volume", bad), Err(400), "{bad:?}");
        }
        assert_eq!(
            parse_action("brightness", b"37"),
            Ok(Run(A::Brightness(37)))
        );
        assert_eq!(
            parse_action("focus/start", b"25"),
            Ok(Run(A::FocusStart(25)))
        );
        assert_eq!(parse_action("focus/start", b"1"), Ok(Run(A::FocusStart(1))));
        assert_eq!(
            parse_action("focus/start", b"180"),
            Ok(Run(A::FocusStart(180)))
        );
        assert_eq!(parse_action("focus/start", b"0"), Err(400));
        assert_eq!(parse_action("focus/start", b"181"), Err(400));
        assert_eq!(parse_action("focus/start", b""), Err(400));
        assert_eq!(parse_action("focus/start", b"-5"), Err(400));
        assert_eq!(parse_action("focus/pause", b""), Ok(Run(A::FocusPause)));
        assert_eq!(parse_action("focus/resume", b""), Ok(Run(A::FocusResume)));
        assert_eq!(parse_action("focus/end", b""), Ok(Run(A::FocusEnd)));
        assert_eq!(parse_action("focus/end", b"1"), Err(400), "no body");
        assert_eq!(
            parse_action("power/sleep", b""),
            Ok(Parsed::Power(PowerAction::Sleep))
        );
        assert_eq!(
            parse_action("power/restart", b""),
            Ok(Parsed::Power(PowerAction::Restart))
        );
        assert_eq!(
            parse_action("power/shutdown", b""),
            Ok(Parsed::Power(PowerAction::Shutdown))
        );
        assert_eq!(parse_action("power/shutdown", b"1"), Err(400));
        assert_eq!(parse_action("mute", b""), Ok(Run(A::MuteToggle)));
        // The classic Deck's actions went with its page (Remote Phase 5).
        for gone in [
            "seek",
            "launch",
            "widget",
            "record/start",
            "record/stop",
            "ai/allow",
            "ai/deny",
            "focus/extend",
            "timer",
            "power/reboot",
            "power/restart-now",
            "/api/media/next",
        ] {
            assert_eq!(parse_action(gone, b"1"), Err(404), "{gone}");
            assert_eq!(parse_action(gone, b""), Err(404), "{gone}");
        }
    }

    #[test]
    fn power_needs_two_taps_in_time() {
        let mut g = PowerGuard::default();
        assert_eq!(g.press(PowerAction::Lock, 1_000), Guarded::Armed);
        assert_eq!(g.press(PowerAction::Lock, 2_000), Guarded::Confirmed);
        assert_eq!(
            g.press(PowerAction::Lock, 2_100),
            Guarded::Armed,
            "disarmed after a run"
        );
        assert_eq!(
            g.press(PowerAction::Sleep, 2_200),
            Guarded::Armed,
            "another action re-arms"
        );
        assert_eq!(g.press(PowerAction::Lock, 2_300), Guarded::Armed);
        assert_eq!(
            g.press(PowerAction::Lock, 2_300 + POWER_CONFIRM_MS + 1),
            Guarded::Armed,
            "too late"
        );
        assert_eq!(
            g.press(PowerAction::Lock, 2_300 + POWER_CONFIRM_MS + 2),
            Guarded::Confirmed
        );
    }

    #[test]
    fn restart_and_shutdown_refuse_a_bounce() {
        let mut g = PowerGuard::default();
        for a in [PowerAction::Restart, PowerAction::Shutdown] {
            assert_eq!(g.press(a, 10_000), Guarded::Armed);
            assert_eq!(g.press(a, 10_000 + POWER_SETTLE_MS - 1), Guarded::TooSoon);
            assert_eq!(
                g.press(a, 10_000 + POWER_SETTLE_MS),
                Guarded::Confirmed,
                "the arm stood through the refused tap"
            );
        }
        // Lock, Display off and Sleep keep the plain two taps.
        assert_eq!(g.press(PowerAction::Sleep, 20_000), Guarded::Armed);
        assert_eq!(g.press(PowerAction::Sleep, 20_001), Guarded::Confirmed);
        // A late confirm re-arms, as for the others.
        assert_eq!(g.press(PowerAction::Shutdown, 30_000), Guarded::Armed);
        assert_eq!(
            g.press(PowerAction::Shutdown, 30_000 + POWER_CONFIRM_MS + 1),
            Guarded::Armed
        );
    }

    #[test]
    fn art_is_a_small_bmp() {
        let px = 3u32;
        let mut bgra = vec![0u8; 36];
        bgra[0..4].copy_from_slice(&[1, 2, 3, 255]);
        let b = art_bmp(&bgra, px).unwrap();
        let row = 12; // 9 bytes padded to 4
        assert_eq!(&b[..2], b"BM");
        assert_eq!(b.len(), 54 + row * 3);
        // Bottom-up: the first pixel of the image is the first pixel of the last row.
        assert_eq!(&b[54 + row * 2..54 + row * 2 + 3], &[1, 2, 3]);
        assert!(art_bmp(&bgra[1..], px).is_none());
        assert!(art_query_ok("v=12") && !art_query_ok("v=") && !art_query_ok("x=1&v=2"));
    }

    #[test]
    fn seek_clamps_to_the_track() {
        assert_eq!(
            seek_abs(30, 7 * S, 200 * S),
            37 * S,
            "from the track's start"
        );
        assert_eq!(seek_abs(999, 0, 200 * S), 200 * S, "never past a known end");
        assert_eq!(seek_abs(999, 0, 0), 999 * S, "unknown length: as asked");
    }
}
