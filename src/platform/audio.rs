//! WASAPI loopback capture for the waveform (ARCHITECTURE §8.4): an on-demand, event-driven
//! thread that exists only while media plays and the waveform is visible. Six Goertzel bands
//! (not an FFT) 15 times a second, over half of each period at about 22 kHz; a set of levels
//! that moved by the deadband goes to a sink. Joined on drop. While the output is silent WASAPI
//! signals nothing, so the thread sleeps.

use std::sync::Arc;
use std::thread::JoinHandle;

use windows::core::Result;
use windows::Win32::Foundation::{E_FAIL, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::WaitForMultipleObjects;

use super::{ComMta, Event, Wait};

pub const BANDS: usize = 6;
/// Band centres, Hz: sub-bass to presence.
pub const BAND_HZ: [f32; BANDS] = [60.0, 150.0, 400.0, 1000.0, 2500.0, 6000.0];
/// Analysis blocks per second (the bars ease between updates, so 15 is enough).
const RATE_HZ: u32 = 15;
/// After draining the buffer the thread waits this long before listening to the device event
/// again: the device signals every period (10 ms or less), the 200 ms buffer holds the audio
/// meanwhile, and the thread wakes about 12 times a second instead of 100+.
const THROTTLE_MS: u32 = 80;
/// Levels that moved less than this since the last hand-off are not handed off again.
const DEADBAND: f32 = 0.06;
/// Largest analysis block (a 30 Hz block at 192 kHz is 6400 samples; cap the buffer).
const MAX_BLOCK: usize = 4096;
/// Shared-mode buffer, 100 ns units (200 ms).
const BUFFER_HNS: i64 = 2_000_000;
/// Level range shown by the bars, below the running peak (dB).
const RANGE_DB: f32 = 42.0;
/// Anything quieter than this is silence (dBFS).
const FLOOR_DB: f32 = -80.0;
/// Running peak decay per block (dB).
const PEAK_DECAY_DB: f32 = 0.25;

/// The highest band is 6 kHz, so the analyser works at about 22 kHz: consecutive samples are
/// averaged in groups of `rate / DECIMATE_HZ` (a crude low-pass that also keeps content above
/// the new Nyquist out of the bands). Halves the per-sample work at 44.1 / 48 kHz.
const DECIMATE_HZ: u32 = 22_050;
/// Each block analyses the first half of its period and skips the rest: the bars ease over
/// 700 ms, so half the audio is plenty, and the skipped half costs one counter step a sample.
const WINDOW_SHARE: u32 = 2;

/// Mono Goertzel analyser. Pure: feed samples, get `[0, 1]` levels once per block.
pub struct Analyzer {
    coeff: [f32; BANDS],
    window: Vec<f32>,
    block: Vec<f32>,
    peak_db: f32,
    /// Input samples averaged into one analysed sample, and the running sum of a group.
    step: u32,
    acc: f32,
    taken: u32,
    /// Input samples still to skip before the next window, and the skip after each window.
    skip_left: u32,
    gap: u32,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        let step = (sample_rate / DECIMATE_HZ).clamp(1, 8);
        let rate = (sample_rate.max(8000) / step) as f32;
        let len = ((rate as u32 / RATE_HZ / WINDOW_SHARE) as usize).clamp(128, MAX_BLOCK);
        let gap = (sample_rate.max(8000) / RATE_HZ).saturating_sub(len as u32 * step);
        let mut coeff = [0.0; BANDS];
        for (c, f) in coeff.iter_mut().zip(BAND_HZ) {
            *c = 2.0 * (2.0 * std::f32::consts::PI * f.min(rate * 0.45) / rate).cos();
        }
        // Hann window: keeps a loud band from leaking into its neighbours.
        let window = (0..len)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (len - 1) as f32).cos())
            .collect();
        Self {
            coeff,
            window,
            block: Vec::with_capacity(len),
            peak_db: FLOOR_DB + RANGE_DB,
            step,
            acc: 0.0,
            taken: 0,
            skip_left: 0,
            gap,
        }
    }

    /// The next sample would be skipped (the capture loop then does not mix its channels).
    pub fn skipping(&self) -> bool {
        self.skip_left > 0
    }

    /// Adds one mono sample; returns levels when a block completes.
    pub fn push(&mut self, x: f32) -> Option<[f32; BANDS]> {
        if self.skip_left > 0 {
            self.skip_left -= 1;
            return None;
        }
        self.acc += x;
        self.taken += 1;
        if self.taken < self.step {
            return None;
        }
        let x = self.acc / self.step as f32;
        self.acc = 0.0;
        self.taken = 0;
        self.block.push(x);
        if self.block.len() < self.window.len() {
            return None;
        }
        let n = self.block.len() as f32;
        let mut db = [FLOOR_DB; BANDS];
        for (d, c) in db.iter_mut().zip(self.coeff) {
            let (mut s1, mut s2) = (0.0f32, 0.0f32);
            for (x, w) in self.block.iter().zip(&self.window) {
                let s0 = x * w + c * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - c * s1 * s2).max(0.0);
            // Amplitude of a full-scale sine is 1 (Hann window gain 0.5).
            let amp = power.sqrt() * 4.0 / n;
            *d = (20.0 * amp.max(1e-9).log10()).max(FLOOR_DB);
        }
        self.block.clear();
        self.skip_left = self.gap;
        let loudest = db.iter().copied().fold(FLOOR_DB, f32::max);
        self.peak_db = (self.peak_db - PEAK_DECAY_DB)
            .max(loudest)
            .max(FLOOR_DB + RANGE_DB);
        let mut out = [0.0; BANDS];
        for (o, d) in out.iter_mut().zip(db) {
            *o = if d <= FLOOR_DB {
                0.0
            } else {
                ((d - (self.peak_db - RANGE_DB)) / RANGE_DB).clamp(0.0, 1.0)
            };
        }
        Some(out)
    }
}

/// True when any band moved by at least `DEADBAND`. Pure.
pub fn moved(last: &[f32; BANDS], now: &[f32; BANDS]) -> bool {
    last.iter().zip(now).any(|(a, b)| (a - b).abs() >= DEADBAND)
}

/// Running capture thread. Dropping it stops and joins the thread.
pub struct Loopback {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Loopback {
    /// `sink` gets each set of levels, or `None` once if capture is unavailable (the caller
    /// then uses its procedural fallback).
    pub fn start(sink: fn(Option<[f32; BANDS]>)) -> Result<Self> {
        let stop = Arc::new(Event::new(true)?);
        let s = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("pilox-loopback".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                let _com = ComMta::init();
                if let Err(e) = capture(&s, sink) {
                    crate::log!("loopback unavailable: {:?}", e.code());
                    sink(None);
                }
            })
            .map_err(|_| super::spawn_error())?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Frees the CoTaskMem mix format on every exit path.
struct MixFormat(*mut WAVEFORMATEX);

impl Drop for MixFormat {
    fn drop(&mut self) {
        // SAFETY: the pointer came from IAudioClient::GetMixFormat and is freed exactly once.
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
    }
}

/// True for 32-bit float samples (plain or extensible format).
fn is_float(f: *const WAVEFORMATEX) -> bool {
    // SAFETY: `f` is the live mix format; the extensible view is read only when the tag says
    // the structure is a WAVEFORMATEXTENSIBLE.
    unsafe {
        let base = &*f;
        if base.wBitsPerSample != 32 {
            return false;
        }
        match u32::from(base.wFormatTag) {
            WAVE_FORMAT_IEEE_FLOAT => true,
            WAVE_FORMAT_EXTENSIBLE => {
                let ext = &*(f as *const WAVEFORMATEXTENSIBLE);
                let sub = ext.SubFormat;
                sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
            }
            _ => false,
        }
    }
}

fn capture(stop: &Event, sink: fn(Option<[f32; BANDS]>)) -> Result<()> {
    // SAFETY: COM calls on objects created here and used only on this thread; the buffer
    // returned by GetBuffer is read within its frame count before ReleaseBuffer.
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt = MixFormat(client.GetMixFormat()?);
        if !is_float(fmt.0) {
            return Err(E_FAIL.into());
        }
        let channels = usize::from((*fmt.0).nChannels.max(1));
        let mut analyzer = Analyzer::new((*fmt.0).nSamplesPerSec);
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            BUFFER_HNS,
            0,
            fmt.0,
            None,
        )?;
        let ready = Event::new(false)?;
        client.SetEventHandle(ready.raw())?;
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let rate = (*fmt.0).nSamplesPerSec;
        crate::log!("loopback: started ({rate} Hz, {channels} ch)");
        let handles = [stop.raw(), ready.raw()];
        let mut last = [-1.0f32; BANDS];
        loop {
            // The timeout only bounds a missed signal; the thread exists while the waveform
            // is visible, so a 1 s wake is the slowest allowed period (docs/RULES.md §3).
            let w = WaitForMultipleObjects(&handles, false, 1000);
            if w == WAIT_OBJECT_0 {
                break;
            }
            while cap.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let samples: &[f32] = if silent {
                    &[]
                } else {
                    std::slice::from_raw_parts(data as *const f32, frames as usize * channels)
                };
                for i in 0..frames as usize {
                    let x = if silent || analyzer.skipping() {
                        0.0
                    } else {
                        samples[i * channels..(i + 1) * channels]
                            .iter()
                            .sum::<f32>()
                            / channels as f32
                    };
                    if let Some(levels) = analyzer.push(x) {
                        if moved(&last, &levels) {
                            last = levels;
                            sink(Some(levels));
                        }
                    }
                }
                cap.ReleaseBuffer(frames)?;
            }
            if let Wait::Signaled | Wait::Failed = stop.wait(Some(THROTTLE_MS)) {
                break;
            }
        }
        let _ = client.Stop();
        crate::log!("loopback: stopped");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(a: &mut Analyzer, f: f32, amp: f32, rate: u32, seconds: f32) -> [f32; BANDS] {
        let mut last = [0.0; BANDS];
        let n = (rate as f32 * seconds) as usize;
        for i in 0..n {
            let x = amp * (2.0 * std::f32::consts::PI * f * i as f32 / rate as f32).sin();
            if let Some(l) = a.push(x) {
                last = l;
            }
        }
        last
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        for (band, &f) in BAND_HZ.iter().enumerate() {
            let mut a = Analyzer::new(48_000);
            let l = feed(&mut a, f, 0.3, 48_000, 0.5);
            let max = l
                .iter()
                .enumerate()
                .max_by(|x, y| x.1.total_cmp(y.1))
                .map(|(i, _)| i);
            assert_eq!(max, Some(band), "{f} Hz -> {l:?}");
            assert!(l[band] > 0.9, "{l:?}");
        }
    }

    #[test]
    fn quiet_tones_are_normalised_and_silence_is_zero() {
        // The test source plays at volume 0.02 (about -43 dBFS): still a near-full bar.
        let mut a = Analyzer::new(44_100);
        let l = feed(&mut a, 1000.0, 0.37 * 0.02, 44_100, 0.5);
        assert!(
            l[3] > 0.8 && l.iter().enumerate().all(|(i, v)| i == 3 || *v < 0.5),
            "{l:?}"
        );
        let mut s = Analyzer::new(44_100);
        assert_eq!(feed(&mut s, 1000.0, 0.0, 44_100, 0.2), [0.0; BANDS]);
    }

    #[test]
    fn block_rate_is_about_15_per_second() {
        let mut a = Analyzer::new(48_000);
        let blocks = (0..48_000).filter(|_| a.push(0.1).is_some()).count();
        assert_eq!(blocks, 15);
        let mut c = Analyzer::new(44_100);
        let blocks = (0..44_100).filter(|_| c.push(0.1).is_some()).count();
        assert_eq!(blocks, 15, "decimated by two, still 15 blocks a second");
        let mut b = Analyzer::new(384_000);
        let blocks = (0..384_000).filter(|_| b.push(0.1).is_some()).count();
        assert!(
            blocks >= 15,
            "huge rates are capped to smaller blocks: {blocks}"
        );
    }

    #[test]
    fn small_changes_are_not_handed_off() {
        let a = [0.5; BANDS];
        let mut b = a;
        b[2] += 0.02;
        assert!(!moved(&a, &b));
        b[4] -= 0.08;
        assert!(moved(&a, &b));
        assert!(moved(&[-1.0; BANDS], &a), "the first set always goes");
    }
}
