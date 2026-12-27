//! Screen mirroring to the phone (Step 9c): the pure parts. The session itself runs on the
//! mirror WebSocket's own connection thread (`server.rs`), capture and JPEG encoding in
//! `platform::mirror`, input in `platform::input`. Everything here is unit tested: the output
//! size, the touch mapping, the ack pacing and the phone's control messages.

/// The three output heights the phone picks from; 720 lines is the default. A tier is never
/// above the monitor's own height (`out_size` clamps).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    P540,
    #[default]
    P720,
    P1080,
}

impl Quality {
    pub fn height(self) -> u32 {
        match self {
            Quality::P540 => 540,
            Quality::P720 => 720,
            Quality::P1080 => 1080,
        }
    }
}

/// JPEG quality of every frame (WIC's ImageQuality, 0..1; chroma is 4:2:0).
pub const JPEG_QUALITY: f32 = 0.72;
/// Frames are at least this far apart (60 FPS cap).
pub const MIN_INTERVAL_MS: u64 = 16;
/// Frames sent and not yet acknowledged, at most: two hide one network round trip.
pub const MAX_IN_FLIGHT: u8 = 2;
/// A phone that has not acknowledged a frame for this long is gone: the session ends.
pub const ACK_TIMEOUT_MS: u64 = 10_000;
/// An idle session (still desktop, frame acknowledged) pings the phone this often.
pub const PING_MS: u64 = 15_000;
/// Inbound messages are the 1-byte ack and short text controls; anything longer is refused.
pub const MAX_CONTROL: usize = 64;
/// One wheel step from the phone is clamped to this many wheel units (10 notches).
pub const MAX_WHEEL: i32 = 1200;

/// Output size for a `w` x `h` capture at `quality`: aspect kept, never upscaled, both sides
/// even (JPEG chroma subsampling works in 2x2 blocks) and at least 2. Pure.
pub fn out_size(w: u32, h: u32, quality: Quality) -> (u32, u32) {
    let (w, h) = (w.max(2), h.max(2));
    let oh = (quality.height().min(h) & !1).max(2);
    let ow = ((u64::from(w) * u64::from(oh) + u64::from(h)) / (2 * u64::from(h))) as u32 * 2;
    (ow.clamp(2, w & !1), oh)
}

/// A monitor's rectangle in physical pixels (right and bottom exclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PxRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// The pixel under a touch at (nx, ny), the fractions of the shown image (0..1), clamped
/// inside the monitor so an edge touch never lands on the next one. Pure.
pub fn touch_pixel(mon: PxRect, nx: f32, ny: f32) -> (i32, i32) {
    let along = |lo: i32, hi: i32, n: f32| {
        let n = if n.is_finite() {
            n.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = lo as f64 + f64::from(n) * f64::from(hi - lo);
        (p.floor() as i32).clamp(lo, (hi - 1).max(lo))
    };
    (
        along(mon.left, mon.right, nx),
        along(mon.top, mon.bottom, ny),
    )
}

/// SendInput's absolute coordinate (0..65535 across the virtual desktop, with
/// MOUSEEVENTF_VIRTUALDESK) of a pixel; `vs` is SM_X/Y/CX/CYVIRTUALSCREEN. Pure.
pub fn absolute(px: i32, py: i32, vs: (i32, i32, i32, i32)) -> (i32, i32) {
    let (left, top, w, h) = vs;
    let along = |p: i32, lo: i32, len: i32| {
        if len <= 1 {
            return 0;
        }
        let d = i64::from((p - lo).clamp(0, len - 1));
        ((d * 65535 + i64::from(len - 1) / 2) / i64::from(len - 1)) as i32
    };
    (along(px, left, w), along(py, top, h))
}

/// What a touch does on the PC.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touch {
    /// Left click.
    Tap(f32, f32),
    /// Right click (a long press).
    Long(f32, f32),
    /// A one-finger drag: left button down, moves, up.
    Down(f32, f32),
    Move(f32, f32),
    Up(f32, f32),
    /// Two-finger scroll, wheel units (positive scrolls up, as WHEEL_DELTA does).
    Scroll(i32),
}

/// A message from the phone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    /// The phone drew the last frame (the 1-byte binary ack).
    Ready,
    /// Switch the output size; the last frame is sent again at once in the new size.
    Quality(Quality),
    Touch(Touch),
}

/// The ack is one binary byte of value 1.
pub fn parse_binary(b: &[u8]) -> Option<Control> {
    (b == [1]).then_some(Control::Ready)
}

/// Strict parse of a text control: "q 540|720|1080" ("fast" and "sharp", the old page's words,
/// are 540 and 720), "tap x y", "long x y", "down x y",
/// "move x y", "up x y", "scroll dy". Fractions are finite and within -0.5..1.5 (clamped later);
/// anything else is ignored. Pure.
pub fn parse_text(t: &str) -> Option<Control> {
    if t.len() > MAX_CONTROL {
        return None;
    }
    let mut it = t.split(' ');
    let verb = it.next()?;
    let frac = |s: Option<&str>| -> Option<f32> {
        let s = s?;
        if s.is_empty()
            || !s
                .bytes()
                .all(|c| c.is_ascii_digit() || c == b'.' || c == b'-')
        {
            return None;
        }
        let v: f32 = s.parse().ok()?;
        (v.is_finite() && (-0.5..=1.5).contains(&v)).then_some(v)
    };
    let c = match verb {
        "q" => Control::Quality(match it.next()? {
            "540" | "fast" => Quality::P540,
            "720" | "sharp" => Quality::P720,
            "1080" => Quality::P1080,
            _ => return None,
        }),
        "scroll" => {
            let s = it.next()?;
            if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit() || c == b'-') {
                return None;
            }
            let v: i32 = s.parse().ok()?;
            Control::Touch(Touch::Scroll(v.clamp(-MAX_WHEEL, MAX_WHEEL)))
        }
        "tap" | "long" | "down" | "move" | "up" => {
            let (x, y) = (frac(it.next())?, frac(it.next())?);
            Control::Touch(match verb {
                "tap" => Touch::Tap(x, y),
                "long" => Touch::Long(x, y),
                "down" => Touch::Down(x, y),
                "move" => Touch::Move(x, y),
                _ => Touch::Up(x, y),
            })
        }
        _ => return None,
    };
    it.next().is_none().then_some(c)
}

/// What the session does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Encode the newest frame and send it now.
    Send,
    /// Wait for an event, at most this long (ms).
    Wait(u64),
    /// The phone stopped acknowledging: end the session.
    TimedOut,
}

/// Ack pacing with a 2-frame window: a frame goes out only when fewer than `MAX_IN_FLIGHT`
/// frames wait for the phone's ack, a newer frame is pending, and `MIN_INTERVAL_MS` has passed.
/// A frame that arrives inside the interval or while the window is full stays pending and goes
/// out as soon as both allow, so the last change before the desktop goes still always reaches
/// the phone; a still desktop sends nothing. Pure (times are caller milliseconds).
#[derive(Clone, Copy, Debug)]
pub struct Pacer {
    in_flight: u8,
    pending: bool,
    last_sent: Option<u64>,
    /// Since when the session waits for an ack (or was last heard from while idle).
    since: u64,
}

impl Pacer {
    pub fn new(now: u64) -> Self {
        Self {
            in_flight: 0,
            pending: false,
            last_sent: None,
            since: now,
        }
    }

    /// A new desktop frame was staged (or the phone asked for the last one again).
    pub fn frame(&mut self) {
        self.pending = true;
    }

    /// The phone drew a frame. A duplicate or stray ack never goes below zero.
    pub fn ack(&mut self, now: u64) {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.since = now;
    }

    pub fn sent(&mut self, now: u64) {
        if self.in_flight == 0 {
            self.since = now;
        }
        self.in_flight = self.in_flight.saturating_add(1).min(MAX_IN_FLIGHT);
        self.pending = false;
        self.last_sent = Some(now);
    }

    /// Idle pings restart the idle clock.
    pub fn pinged(&mut self, now: u64) {
        self.since = now;
    }

    /// Whether an idle ping is due (nothing in flight, quiet for PING_MS).
    pub fn ping_due(&self, now: u64) -> bool {
        self.in_flight == 0 && now.saturating_sub(self.since) >= PING_MS
    }

    pub fn next(&self, now: u64) -> Next {
        let waited = now.saturating_sub(self.since);
        if self.in_flight > 0 && waited >= ACK_TIMEOUT_MS {
            return Next::TimedOut;
        }
        if self.pending && self.in_flight < MAX_IN_FLIGHT {
            return match self.last_sent {
                Some(t) if now.saturating_sub(t) < MIN_INTERVAL_MS => {
                    Next::Wait(MIN_INTERVAL_MS - now.saturating_sub(t))
                }
                _ => Next::Send,
            };
        }
        if self.in_flight > 0 {
            return Next::Wait(ACK_TIMEOUT_MS - waited);
        }
        Next::Wait(PING_MS.saturating_sub(waited).max(1))
    }
}

/// The pill's line while a phone mirrors the screen (a privacy indicator): "MIRROR", or the
/// recording's word beside it, so an active REC or LIVE never disappears behind the mirror.
/// `base` is the REC/LIVE label when one runs. Fits the 200 DIP pill. Pure.
pub fn pill_badge(base: Option<&str>) -> String {
    match base.and_then(|b| b.split(' ').next()) {
        Some(word) if !word.is_empty() => format!("{word} \u{00B7} MIRROR"),
        _ => "MIRROR".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_keeps_aspect_and_never_upscales() {
        assert_eq!(out_size(1920, 1080, Quality::P540), (960, 540));
        assert_eq!(out_size(1920, 1080, Quality::P720), (1280, 720));
        assert_eq!(out_size(2560, 1600, Quality::P540), (864, 540));
        assert_eq!(out_size(3840, 2160, Quality::P720), (1280, 720));
        // A small monitor is never upscaled.
        assert_eq!(out_size(1024, 600, Quality::P720), (1024, 600));
        assert_eq!(out_size(800, 500, Quality::P540), (800, 500));
        // Odd sizes come out even; portrait keeps its aspect.
        assert_eq!(out_size(1023, 601, Quality::P720), (1022, 600));
        assert_eq!(out_size(1365, 767, Quality::P720), (1282, 720));
        assert_eq!(out_size(1080, 1920, Quality::P540), (304, 540));
        let (w, h) = out_size(3440, 1440, Quality::P540);
        assert_eq!((w % 2, h % 2, h), (0, 0, 540));
        assert_eq!(out_size(0, 0, Quality::P540), (2, 2));
    }

    #[test]
    fn three_tiers_never_exceed_the_monitor() {
        assert_eq!(Quality::default(), Quality::P720);
        assert_eq!(out_size(1920, 1080, Quality::P540), (960, 540));
        assert_eq!(out_size(1920, 1080, Quality::P720), (1280, 720));
        assert_eq!(out_size(1920, 1080, Quality::P1080), (1920, 1080));
        // A monitor shorter than the tier is sent at its own size, never upscaled.
        assert_eq!(out_size(1366, 768, Quality::P1080), (1366, 768));
        assert_eq!(out_size(1366, 768, Quality::P720), (1280, 720));
        assert_eq!(out_size(2560, 1440, Quality::P1080), (1920, 1080));
        assert_eq!(out_size(3840, 2160, Quality::P1080), (1920, 1080));
        assert_eq!(out_size(2560, 1600, Quality::P1080), (1728, 1080));
        assert_eq!(out_size(1280, 720, Quality::P1080), (1280, 720));
    }

    #[test]
    fn touches_land_inside_the_monitor() {
        let main = PxRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(touch_pixel(main, 0.0, 0.0), (0, 0));
        assert_eq!(
            touch_pixel(main, 1.0, 1.0),
            (1919, 1079),
            "n = 1 stays inside"
        );
        assert_eq!(touch_pixel(main, 0.5, 0.5), (960, 540));
        assert_eq!(
            touch_pixel(main, -0.3, 1.4),
            (0, 1079),
            "out of range clamps"
        );
        assert_eq!(touch_pixel(main, f32::NAN, 0.0), (0, 0));
        // A monitor left of the main one (negative x), 150 % scale reports physical pixels.
        let left = PxRect {
            left: -2880,
            top: -200,
            right: 0,
            bottom: 1420,
        };
        assert_eq!(touch_pixel(left, 0.0, 0.0), (-2880, -200));
        assert_eq!(touch_pixel(left, 1.0, 1.0), (-1, 1419));
        assert_eq!(touch_pixel(left, 0.5, 0.25), (-1440, 205));
        // A zoomed tap at the very top-right corner hits the monitor's last column, top row.
        assert_eq!(touch_pixel(main, 1.0, 0.0), (1919, 0));
        assert_eq!(touch_pixel(left, 1.0, 0.0), (-1, -200));
    }

    #[test]
    fn absolute_spans_the_virtual_desktop() {
        // Main 1920x1080 at 0,0 and a 2880x1620 monitor at -2880,-200.
        let vs = (-2880, -200, 4800, 1620);
        assert_eq!(absolute(-2880, -200, vs), (0, 0));
        assert_eq!(absolute(1919, 1419, vs), (65535, 65535));
        let (ax, _) = absolute(0, 0, vs);
        assert_eq!(ax, 39329, "rounded to nearest");
        assert_eq!(absolute(5000, 5000, vs), (65535, 65535), "clamped");
        assert_eq!(absolute(0, 0, (0, 0, 1, 1)), (0, 0));
        // One monitor: the far pixel is exactly 65535.
        assert_eq!(absolute(1919, 1079, (0, 0, 1920, 1080)), (65535, 65535));
    }

    #[test]
    fn controls_parse_strictly() {
        assert_eq!(parse_binary(&[1]), Some(Control::Ready));
        assert_eq!(parse_binary(&[0]), None);
        assert_eq!(parse_binary(&[1, 1]), None);
        assert_eq!(parse_text("q fast"), Some(Control::Quality(Quality::P540)));
        assert_eq!(parse_text("q sharp"), Some(Control::Quality(Quality::P720)));
        assert_eq!(parse_text("q 540"), Some(Control::Quality(Quality::P540)));
        assert_eq!(parse_text("q 720"), Some(Control::Quality(Quality::P720)));
        assert_eq!(parse_text("q 1080"), Some(Control::Quality(Quality::P1080)));
        assert_eq!(
            parse_text("tap 0.5 0.25"),
            Some(Control::Touch(Touch::Tap(0.5, 0.25)))
        );
        assert_eq!(
            parse_text("long 1 0"),
            Some(Control::Touch(Touch::Long(1.0, 0.0)))
        );
        assert_eq!(
            parse_text("down 0.1 0.2"),
            Some(Control::Touch(Touch::Down(0.1, 0.2)))
        );
        assert_eq!(
            parse_text("move 0.1 0.2"),
            Some(Control::Touch(Touch::Move(0.1, 0.2)))
        );
        assert_eq!(
            parse_text("up 0.1 0.2"),
            Some(Control::Touch(Touch::Up(0.1, 0.2)))
        );
        assert_eq!(
            parse_text("scroll -240"),
            Some(Control::Touch(Touch::Scroll(-240)))
        );
        assert_eq!(
            parse_text("scroll 99999"),
            Some(Control::Touch(Touch::Scroll(MAX_WHEEL)))
        );
        for bad in [
            "",
            "q",
            "q slow",
            "q fast extra",
            "q 1440",
            "q 0720",
            "q 720p",
            "q 1080 1",
            "tap 0.5",
            "tap 0.5 0.5 0.5",
            "tap 2 0.5",
            "tap NaN 0.5",
            "tap inf 0",
            "tap 1e0 0",
            "tap  0.5 0.5",
            "scroll",
            "scroll 1.5",
            "scroll +5",
            "click 0.5 0.5",
            "TAP 0.5 0.5",
        ] {
            assert_eq!(parse_text(bad), None, "{bad:?}");
        }
        assert_eq!(
            parse_text(&format!("tap 0.5 0.{}", "1".repeat(80))),
            None,
            "too long"
        );
    }

    #[test]
    fn pacing_keeps_two_frames_in_flight() {
        let mut p = Pacer::new(0);
        // A still desktop sends nothing (only the idle ping clock runs).
        assert_eq!(p.next(0), Next::Wait(PING_MS));
        assert!(!p.ping_due(PING_MS - 1) && p.ping_due(PING_MS));
        // The first frame goes out at once.
        p.frame();
        assert_eq!(p.next(5), Next::Send);
        p.sent(5);
        // A second frame goes out without an ack, but not inside the 16 ms interval.
        p.frame();
        assert_eq!(p.next(10), Next::Wait(11));
        assert_eq!(p.next(21), Next::Send);
        p.sent(21);
        // The window is full: a third frame waits for an ack, however long it has been.
        p.frame();
        assert_eq!(p.next(100), Next::Wait(ACK_TIMEOUT_MS - 95));
        assert!(
            !p.ping_due(5 + PING_MS),
            "no ping while frames are in flight"
        );
        p.ack(120);
        assert_eq!(p.next(120), Next::Send);
        p.sent(120);
        // Acks for everything, then duplicate and stray acks: never below zero.
        p.ack(130);
        p.ack(131);
        p.ack(132);
        p.ack(133);
        assert_eq!(p.next(133), Next::Wait(PING_MS));
        // After the stray acks the window is still two frames, not more.
        p.frame();
        assert_eq!(p.next(200), Next::Send);
        p.sent(200);
        p.frame();
        assert_eq!(p.next(216), Next::Send);
        p.sent(216);
        p.frame();
        assert!(matches!(p.next(300), Next::Wait(_)), "a third frame waits");
        // The last change before the desktop goes still is delivered once the window opens.
        p.ack(400);
        assert_eq!(p.next(400), Next::Send);
        p.sent(400);
        assert!(matches!(p.next(400), Next::Wait(_)));
        // The ack clock runs only while frames are in flight: 10 s without an ack ends it.
        assert_eq!(p.next(400 + ACK_TIMEOUT_MS - 1), Next::Wait(1));
        assert_eq!(p.next(400 + ACK_TIMEOUT_MS), Next::TimedOut);
        p.ack(500);
        p.ack(501);
        assert_eq!(
            p.next(501 + ACK_TIMEOUT_MS * 3),
            Next::Wait(1),
            "idle: no timeout"
        );
        assert!(p.ping_due(501 + PING_MS));
    }

    #[test]
    fn pending_frame_waits_out_the_interval() {
        assert_eq!(MIN_INTERVAL_MS, 16);
        assert_eq!(MAX_IN_FLIGHT, 2);
        let mut p = Pacer::new(0);
        p.frame();
        p.sent(0);
        p.ack(3);
        // A change 4 ms later waits the rest of the 16 ms, then goes out with nothing new.
        p.frame();
        assert_eq!(p.next(4), Next::Wait(12));
        assert_eq!(p.next(15), Next::Wait(1));
        assert_eq!(p.next(16), Next::Send);
        p.sent(16);
        p.ack(20);
        assert_eq!(p.next(20), Next::Wait(PING_MS));
    }

    #[test]
    fn badge_keeps_rec_visible() {
        assert_eq!(pill_badge(None), "MIRROR");
        assert_eq!(pill_badge(Some("REC 1:09")), "REC \u{00B7} MIRROR");
        assert_eq!(pill_badge(Some("LIVE 1:02:03")), "LIVE \u{00B7} MIRROR");
    }
}
