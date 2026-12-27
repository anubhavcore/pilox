//! Music visualizer analysis (Step 7c): the last 512 mono samples, Hann-windowed, through a
//! radix-2 FFT, summed into `BANDS` log-spaced bands (the lowest ones a single bin wide) and
//! eased for display. Pure: no OS, no allocation after `new` (every buffer is a fixed array, so
//! the capture loop allocates nothing per frame).

/// Bands analysed (the Audio Visualizer folds them into its columns, visualizer.rs).
pub const BANDS: usize = 36;
/// FFT size: 10.7 ms of audio at 48 kHz, 93.75 Hz per bin.
pub const N: usize = 512;
const LOG2_N: u32 = 9;
/// The lowest and highest band edges, Hz. Below 60 Hz a 512-point FFT has no resolution; above
/// 14 kHz music has little to show.
const LO_HZ: f32 = 60.0;
const HI_HZ: f32 = 14_000.0;
/// Level range shown by the bars below the running peak, dB.
const RANGE_DB: f32 = 45.0;
/// Anything quieter is silence, dBFS.
const FLOOR_DB: f32 = -75.0;
/// Running peak decay per frame (about 4.5 dB/s at 30 frames a second).
const PEAK_DECAY_DB: f32 = 0.15;
/// Music falls by a few dB per octave; this tilt (dB per octave around 1 kHz) keeps the high
/// bars from looking dead.
const TILT_DB_PER_OCTAVE: f32 = 3.0;
/// A rising bar covers this share of the way to its target per frame; a falling one keeps
/// this share of its height.
const ATTACK: f32 = 0.65;
const DECAY: f32 = 0.82;
/// Below this a bar is at rest (decay alone never reaches zero).
const REST: f32 = 0.01;

pub struct Spectrum {
    window: [f32; N],
    /// Sum of the window: a full-scale sine reads amplitude 1.
    window_sum: f32,
    /// The last N samples, `pos` is the oldest.
    ring: [f32; N],
    pos: usize,
    re: [f32; N],
    im: [f32; N],
    /// cos and sin of 2 pi k / N.
    twiddle: [(f32, f32); N / 2],
    bitrev: [u16; N],
    /// First bin of each band; band b covers `edges[b]..edges[b + 1]`.
    edges: [usize; BANDS + 1],
    /// Tilt of each band, dB.
    tilt: [f32; BANDS],
    level: [f32; BANDS],
    peak_db: f32,
}

/// Bin edges of `BANDS` log-spaced bands from `LO_HZ` to `HI_HZ` at `rate`: strictly increasing,
/// so every band owns at least one bin, and never past the Nyquist bin. Pure.
pub fn band_edges(rate: u32) -> [usize; BANDS + 1] {
    let bin_hz = rate.max(8000) as f32 / N as f32;
    let hi = HI_HZ.min(rate.max(8000) as f32 * 0.5);
    let mut e = [0usize; BANDS + 1];
    for (i, edge) in e.iter_mut().enumerate() {
        let f = LO_HZ * (hi / LO_HZ).powf(i as f32 / BANDS as f32);
        *edge = (f / bin_hz).round() as usize;
    }
    // Skip DC; then each band at least one bin wide, from the bottom up.
    e[0] = e[0].max(1);
    for i in 1..=BANDS {
        e[i] = e[i].max(e[i - 1] + 1);
    }
    // Squeeze back under the Nyquist bin from the top down if the low bands pushed it over.
    let top = N / 2;
    if e[BANDS] > top {
        e[BANDS] = top;
        for i in (0..BANDS).rev() {
            e[i] = e[i].min(e[i + 1] - 1);
        }
    }
    e
}

impl Spectrum {
    pub fn new(rate: u32) -> Self {
        let tau = 2.0 * std::f32::consts::PI;
        let mut window = [0.0; N];
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 - 0.5 * (tau * i as f32 / (N - 1) as f32).cos();
        }
        let mut twiddle = [(0.0, 0.0); N / 2];
        for (k, t) in twiddle.iter_mut().enumerate() {
            let a = tau * k as f32 / N as f32;
            *t = (a.cos(), a.sin());
        }
        let mut bitrev = [0u16; N];
        for (i, r) in bitrev.iter_mut().enumerate() {
            *r = ((i as u32).reverse_bits() >> (32 - LOG2_N)) as u16;
        }
        let edges = band_edges(rate);
        let bin_hz = rate.max(8000) as f32 / N as f32;
        let mut tilt = [0.0; BANDS];
        for (b, t) in tilt.iter_mut().enumerate() {
            let centre = (edges[b] + edges[b + 1]) as f32 * 0.5 * bin_hz;
            *t = TILT_DB_PER_OCTAVE * (centre / 1000.0).log2();
        }
        Self {
            window_sum: window.iter().sum(),
            window,
            ring: [0.0; N],
            pos: 0,
            re: [0.0; N],
            im: [0.0; N],
            twiddle,
            bitrev,
            edges,
            tilt,
            level: [0.0; BANDS],
            peak_db: FLOOR_DB + RANGE_DB,
        }
    }

    pub fn push(&mut self, x: f32) {
        self.ring[self.pos] = x;
        self.pos = (self.pos + 1) % N;
    }

    /// 16-bit little-endian stereo frames (the loopback format), mixed to mono.
    pub fn push_pcm16_stereo(&mut self, bytes: &[u8]) {
        for f in bytes.as_chunks::<4>().0 {
            let l = f32::from(i16::from_le_bytes([f[0], f[1]]));
            let r = f32::from(i16::from_le_bytes([f[2], f[3]]));
            self.push((l + r) * (0.5 / 32768.0));
        }
    }

    /// A packet the engine marked silent.
    pub fn push_silence(&mut self, frames: usize) {
        for _ in 0..frames.min(N) {
            self.push(0.0);
        }
    }

    /// Analyses the last N samples: one eased level per bar, 0..=255.
    pub fn frame(&mut self) -> [u8; BANDS] {
        for i in 0..N {
            self.re[i] = self.ring[(self.pos + i) % N] * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im, &self.twiddle, &self.bitrev);
        let scale = 2.0 / self.window_sum;
        let mut db = [f32::NEG_INFINITY; BANDS];
        for (b, d) in db.iter_mut().enumerate() {
            let mut peak = 0.0f32;
            for k in self.edges[b]..self.edges[b + 1] {
                peak = peak.max(self.re[k] * self.re[k] + self.im[k] * self.im[k]);
            }
            let amp = peak.sqrt() * scale;
            let raw = 20.0 * amp.max(1e-9).log10();
            *d = if raw <= FLOOR_DB {
                f32::NEG_INFINITY
            } else {
                raw + self.tilt[b]
            };
        }
        let loudest = db.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        self.peak_db = (self.peak_db - PEAK_DECAY_DB)
            .max(loudest)
            .max(FLOOR_DB + RANGE_DB);
        let mut out = [0u8; BANDS];
        for b in 0..BANDS {
            let target = ((db[b] - (self.peak_db - RANGE_DB)) / RANGE_DB).clamp(0.0, 1.0);
            let l = &mut self.level[b];
            *l = ease(*l, target);
            out[b] = (*l * 255.0).round() as u8;
        }
        out
    }
}

/// One frame of easing towards `target`: quick up, gradual down, exact rest. Pure.
pub fn ease(level: f32, target: f32) -> f32 {
    let next = if target > level {
        level + (target - level) * ATTACK
    } else {
        (level * DECAY).max(target)
    };
    if next < REST {
        0.0
    } else {
        next
    }
}

/// In-place iterative radix-2 FFT (forward). Pure.
fn fft(re: &mut [f32; N], im: &mut [f32; N], tw: &[(f32, f32); N / 2], rev: &[u16; N]) {
    for (i, &r) in rev.iter().enumerate() {
        let j = usize::from(r);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= N {
        let half = len / 2;
        let step = N / len;
        for start in (0..N).step_by(len) {
            for k in 0..half {
                // Multiply by e^(-2 pi i k / len).
                let (c, s) = tw[k * step];
                let (a, b) = (start + k, start + k + half);
                let tr = re[b] * c + im[b] * s;
                let ti = im[b] * c - re[b] * s;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const BIN_HZ: f32 = RATE as f32 / N as f32;

    fn tone(s: &mut Spectrum, hz: f32, amp: f32, start: usize, n: usize) {
        for i in start..start + n {
            let t = i as f32 / RATE as f32;
            s.push(amp * (2.0 * std::f32::consts::PI * hz * t).sin());
        }
    }

    #[test]
    fn fft_finds_a_bin_centred_tone() {
        let s = Spectrum::new(RATE);
        let (mut re, mut im) = ([0.0f32; N], [0.0f32; N]);
        for (i, r) in re.iter_mut().enumerate() {
            *r = (2.0 * std::f32::consts::PI * 37.0 * i as f32 / N as f32).cos();
        }
        fft(&mut re, &mut im, &s.twiddle, &s.bitrev);
        let mag = |k: usize| (re[k] * re[k] + im[k] * im[k]).sqrt();
        assert!((mag(37) - N as f32 / 2.0).abs() < 0.5, "{}", mag(37));
        assert!((0..N / 2).filter(|&k| k != 37).all(|k| mag(k) < 1e-2));
    }

    #[test]
    fn bands_are_log_spaced_and_cover_distinct_bins() {
        for rate in [44_100, 48_000, 96_000, 8_000] {
            let e = band_edges(rate);
            assert!(e[0] >= 1, "no DC");
            assert!(e.windows(2).all(|w| w[1] > w[0]), "{rate}: {e:?}");
            assert!(e[BANDS] <= N / 2, "{rate}: {e:?}");
        }
        let e = band_edges(RATE);
        // Log spacing: the top band spans far more bins than the bottom one.
        assert!(e[BANDS] - e[BANDS - 1] > 10 * (e[1] - e[0]), "{e:?}");
        assert_eq!(e[1] - e[0], 1, "the lowest bands are one bin wide: {e:?}");
        assert!((e[BANDS] as f32 * BIN_HZ - HI_HZ).abs() < BIN_HZ, "{e:?}");
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        let edges = band_edges(RATE);
        for b in [0, 2, 8, 16, 24, 30, 35] {
            let k = (edges[b] + edges[b + 1] - 1) / 2;
            let mut s = Spectrum::new(RATE);
            let mut out = [0u8; BANDS];
            for f in 0..6 {
                tone(&mut s, k as f32 * BIN_HZ, 0.25, f * 1600, 1600);
                out = s.frame();
            }
            let max = (0..BANDS).max_by_key(|&i| out[i]);
            assert_eq!(max, Some(b), "band {b} (bin {k}) -> {out:?}");
            assert!(out[b] > 230, "{out:?}");
        }
    }

    #[test]
    fn silence_is_zero_and_bars_return_to_rest() {
        let mut s = Spectrum::new(RATE);
        assert_eq!(s.frame(), [0; BANDS]);
        s.push_silence(10_000);
        assert_eq!(s.frame(), [0; BANDS]);
        tone(&mut s, 1000.0, 0.5, 0, N);
        assert!(s.frame().iter().any(|&v| v > 150));
        s.push_silence(N);
        let after_one = s.frame();
        assert!(after_one.iter().any(|&v| v > 100), "falls gradually");
        let mut rest = after_one;
        for _ in 0..40 {
            rest = s.frame();
        }
        assert_eq!(rest, [0; BANDS], "silence -> zeros");
    }

    #[test]
    fn easing_rises_fast_and_falls_gradually() {
        let up = ease(0.0, 1.0);
        assert!((up - ATTACK).abs() < 1e-6);
        let down = ease(1.0, 0.0);
        assert!((down - DECAY).abs() < 1e-6);
        assert_eq!(ease(0.005, 0.0), 0.0, "rest is exact");
        assert_eq!(ease(0.9, 0.85), 0.85, "never below the target");
    }

    #[test]
    fn stereo_pcm_is_mixed_to_mono() {
        let mut s = Spectrum::new(RATE);
        let frame = |l: i16, r: i16| {
            let (a, b) = (l.to_le_bytes(), r.to_le_bytes());
            [a[0], a[1], b[0], b[1]]
        };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&frame(16384, 0));
        bytes.extend_from_slice(&frame(-32768, -32768));
        bytes.extend_from_slice(&[1, 2, 3]); // a torn frame is ignored
        s.push_pcm16_stereo(&bytes);
        assert_eq!(s.pos, 2);
        assert!((s.ring[0] - 0.25).abs() < 1e-6);
        assert!((s.ring[1] + 1.0).abs() < 1e-6);
    }
}
