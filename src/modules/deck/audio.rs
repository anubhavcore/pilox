//! Phone speaker (Step 9c-audio): the PC's sound on `/<token>/ws/audio`, opt-in from the
//! mirror dock. The connection thread captures the default render endpoint in its own mix
//! format (no engine resampling), converts here to 16-bit little-endian stereo at the same
//! rate and sends whole 20 ms packets as binary messages; a JSON header (text) announces the
//! rate first and again after a device change. Pure and unit tested.

use crate::platform::loopback::{MixFormat, Sample};

/// Phones listening at once; a second listener gets 409.
pub const MAX_AUDIO: usize = 1;
/// Audio older than this is dropped rather than queued behind a slow phone.
pub const MAX_PENDING_MS: u32 = 200;
/// The longest text message a phone sends (`mute 1`).
pub const MAX_CONTROL: usize = 64;
/// Bytes per output frame (2 channels, 16 bits).
pub const OUT_BLOCK: usize = 4;

/// 20 ms of frames at `rate`.
pub fn frames_per_packet(rate: u32) -> usize {
    (rate / 50).max(1) as usize
}

/// The text message that tells the page how to play what follows and whether the PC's
/// speakers are muted for this session.
pub fn header_json(rate: u32, pc_muted: bool) -> String {
    format!("{{\"sampleRate\":{rate},\"channels\":2,\"bits\":16,\"pcMuted\":{pc_muted}}}")
}

/// The reply to a mute control: the PC's actual state, so the dock button follows a failed
/// engage too. No `sampleRate`, so playback keeps its schedule.
pub fn mute_json(pc_muted: bool) -> String {
    format!("{{\"pcMuted\":{pc_muted}}}")
}

/// The audio socket's query: empty leaves the PC's speakers alone (scripted runs), `mute=1`
/// mutes them for the session from the first packet. Anything else is refused (`None`).
pub fn parse_query(q: &str) -> Option<bool> {
    match q {
        "" => Some(false),
        "mute=1" => Some(true),
        _ => None,
    }
}

/// What a phone may say on the audio socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// Mute the PC's speakers while listening (true) or restore them (false).
    Mute(bool),
}

pub fn parse_text(t: &str) -> Option<Control> {
    match t.trim() {
        "mute 1" => Some(Control::Mute(true)),
        "mute 0" => Some(Control::Mute(false)),
        _ => None,
    }
}

/// One sample as signed 16-bit.
fn sample16(b: &[u8], kind: Sample) -> i16 {
    match kind {
        Sample::F32 => {
            let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            // NaN becomes 0; everything else is clamped first.
            let v = if v.is_nan() { 0.0 } else { v.clamp(-1.0, 1.0) };
            (v * 32767.0).round() as i16
        }
        Sample::I16 => i16::from_le_bytes([b[0], b[1]]),
        Sample::I24 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 16) as i16,
        Sample::I32 => (i32::from_le_bytes([b[0], b[1], b[2], b[3]]) >> 16) as i16,
    }
}

/// Appends `src` (whole frames in `fmt`) to `out` as 16-bit LE stereo: mono is duplicated,
/// more than two channels keep front left and front right. A trailing partial frame is
/// ignored.
pub fn to_s16_stereo(src: &[u8], fmt: &MixFormat, out: &mut Vec<u8>) {
    let block = usize::from(fmt.block_align);
    let ch = usize::from(fmt.channels);
    if block == 0 || ch == 0 {
        return;
    }
    let bytes = block / ch;
    out.reserve(src.len() / block * OUT_BLOCK);
    for f in src.chunks_exact(block) {
        let l = sample16(&f[..bytes], fmt.sample);
        let r = if ch == 1 {
            l
        } else {
            sample16(&f[bytes..bytes * 2], fmt.sample)
        };
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
}

/// Collects converted audio and hands out whole 20 ms packets. Its buffer is capped at one
/// packet plus `MAX_PENDING_MS` (older audio is dropped from the front).
pub struct Framer {
    buf: Vec<u8>,
    packet: usize,
    cap: usize,
}

impl Framer {
    pub fn new(rate: u32) -> Self {
        let packet = frames_per_packet(rate) * OUT_BLOCK;
        let cap = packet + (rate as usize * MAX_PENDING_MS as usize / 1000) * OUT_BLOCK;
        Self {
            buf: Vec::with_capacity(packet * 2),
            packet,
            cap,
        }
    }

    /// The buffer converted audio is appended to (then call `take`).
    pub fn input(&mut self) -> &mut Vec<u8> {
        &mut self.buf
    }

    /// Hands every whole packet to `f`, in order, and keeps the partial rest.
    pub fn take(&mut self, mut f: impl FnMut(&[u8])) {
        if self.buf.len() > self.cap {
            // Whole frames only, so the stereo pairs stay aligned.
            let over = (self.buf.len() - self.cap) / OUT_BLOCK * OUT_BLOCK;
            self.buf.drain(..over);
        }
        let whole = self.buf.len() / self.packet * self.packet;
        for p in self.buf[..whole].chunks_exact(self.packet) {
            f(p);
        }
        self.buf.drain(..whole);
    }

    /// Forgets a partial packet (after silence, so stale audio is never sent).
    pub fn reset(&mut self) {
        self.buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(sample: Sample, channels: u16, bytes: u16) -> MixFormat {
        MixFormat {
            rate: 48_000,
            channels,
            sample,
            block_align: channels * bytes,
        }
    }

    fn pairs(out: &[u8]) -> Vec<(i16, i16)> {
        out.as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                (
                    i16::from_le_bytes([c[0], c[1]]),
                    i16::from_le_bytes([c[2], c[3]]),
                )
            })
            .collect()
    }

    #[test]
    fn float_is_clamped_and_scaled() {
        let mut src = Vec::new();
        for v in [1.0f32, -1.0, 2.0, -3.0, 0.5, f32::NAN] {
            src.extend_from_slice(&v.to_le_bytes());
        }
        let mut out = Vec::new();
        to_s16_stereo(&src, &fmt(Sample::F32, 2, 4), &mut out);
        assert_eq!(
            pairs(&out),
            vec![(32767, -32767), (32767, -32767), (16384, 0)]
        );
    }

    #[test]
    fn mono_is_duplicated_and_surround_keeps_front() {
        let mut out = Vec::new();
        let src: Vec<u8> = [100i16, -200]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        to_s16_stereo(&src, &fmt(Sample::I16, 1, 2), &mut out);
        assert_eq!(pairs(&out), vec![(100, 100), (-200, -200)]);
        // 5.1: FL, FR, C, LFE, SL, SR; only the first two survive.
        out.clear();
        let src: Vec<u8> = [1i16, 2, 3, 4, 5, 6]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        to_s16_stereo(&src, &fmt(Sample::I16, 6, 2), &mut out);
        assert_eq!(pairs(&out), vec![(1, 2)]);
    }

    #[test]
    fn integer_widths_keep_the_top_bits() {
        let mut out = Vec::new();
        // 24-bit: 0x7FFFFF and -0x800000.
        let src = [0xFF, 0xFF, 0x7F, 0x00, 0x00, 0x80];
        to_s16_stereo(&src, &fmt(Sample::I24, 2, 3), &mut out);
        assert_eq!(pairs(&out), vec![(32767, -32768)]);
        out.clear();
        let src: Vec<u8> = [0x1234_5678i32, -0x0001_0000]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        to_s16_stereo(&src, &fmt(Sample::I32, 2, 4), &mut out);
        assert_eq!(pairs(&out), vec![(0x1234, -1)]);
        // A trailing partial frame is ignored.
        out.clear();
        to_s16_stereo(&[0, 0, 0], &fmt(Sample::I16, 2, 2), &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn framer_emits_whole_20ms_packets() {
        assert_eq!(frames_per_packet(48_000), 960);
        assert_eq!(frames_per_packet(44_100), 882);
        let mut fr = Framer::new(48_000);
        assert_eq!(fr.packet, 3840);
        fr.input().extend(std::iter::repeat_n(1u8, 3840 + 100));
        let mut n = 0;
        fr.take(|p| {
            assert_eq!(p.len(), 3840);
            n += 1;
        });
        assert_eq!(n, 1);
        fr.input().extend(std::iter::repeat_n(2u8, 3740));
        let mut got = Vec::new();
        fr.take(|p| got.extend_from_slice(p));
        assert_eq!(got.len(), 3840);
        assert!(got[..100].iter().all(|&b| b == 1) && got[100..].iter().all(|&b| b == 2));
        // A reset drops a partial packet.
        fr.input().extend([0u8; 400]);
        fr.reset();
        let mut any = false;
        fr.take(|_| any = true);
        assert!(!any);
    }

    #[test]
    fn framer_drops_audio_past_the_cap() {
        let mut fr = Framer::new(48_000);
        // One second arrives at once: only the newest packet + 200 ms survive.
        fr.input().extend(std::iter::repeat_n(0u8, 48_000 * 4));
        let mut n = 0;
        fr.take(|_| n += 1);
        assert_eq!(n, 11);
    }

    #[test]
    fn header_and_controls() {
        assert_eq!(
            header_json(44_100, false),
            r#"{"sampleRate":44100,"channels":2,"bits":16,"pcMuted":false}"#
        );
        assert_eq!(
            header_json(48_000, true),
            r#"{"sampleRate":48000,"channels":2,"bits":16,"pcMuted":true}"#
        );
        assert_eq!(mute_json(true), r#"{"pcMuted":true}"#);
        assert_eq!(mute_json(false), r#"{"pcMuted":false}"#);
        assert_eq!(parse_text("mute 1"), Some(Control::Mute(true)));
        assert_eq!(parse_text("mute 0"), Some(Control::Mute(false)));
        assert_eq!(parse_text("mute"), None);
        assert_eq!(parse_text("mute 2"), None);
    }

    #[test]
    fn query_mutes_only_on_the_exact_flag() {
        assert_eq!(parse_query(""), Some(false));
        assert_eq!(parse_query("mute=1"), Some(true));
        for bad in ["mute=0", "mute=1&x=1", "mute", "MUTE=1", "v=1"] {
            assert_eq!(parse_query(bad), None, "{bad}");
        }
    }
}
