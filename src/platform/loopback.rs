//! System audio for screen recording (Step 3c): WASAPI loopback of the default render endpoint,
//! converted by the audio engine to 48 kHz / 16-bit / stereo PCM so no conversion code exists
//! here. Cold tier: created on the recording thread when a recording starts and dropped with it.
//! Polled (no event callback: loopback + EVENTCALLBACK is refused by many drivers); the
//! recording loop drains it on every wake.

use windows::core::Result;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

pub const RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;
pub const BITS: u16 = 16;
/// Bytes per frame (one sample of every channel).
pub const BLOCK: u32 = (CHANNELS as u32) * (BITS as u32 / 8);
/// Engine-side buffer: 1 s, far above the recording loop's wake period, so nothing is lost.
const BUFFER_HNS: i64 = 10_000_000;

/// One drained packet. `data` is None when the engine marked it silent (write zeros);
/// `qpc_hns` is None when the engine flagged its timestamp as unreliable.
pub struct Packet<'a> {
    pub data: Option<&'a [u8]>,
    pub frames: u32,
    pub qpc_hns: Option<i64>,
}

/// The loopback client; `Drop` stops the stream before the COM objects are released.
pub struct Loopback {
    client: IAudioClient,
    cap: IAudioCaptureClient,
    /// Bytes per frame of the stream's format.
    block: u32,
}

impl Loopback {
    /// Opens and starts the loopback stream. Call on a COM-initialised thread.
    pub fn open() -> Result<Self> {
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * BLOCK,
            nBlockAlign: BLOCK as u16,
            wBitsPerSample: BITS,
            cbSize: 0,
        };
        // SAFETY: COM objects created here and used only on this thread; `fmt` outlives the
        // Initialize call, which copies it.
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_HNS,
                0,
                &fmt,
                None,
            )?;
            let cap: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Self {
                client,
                cap,
                block: BLOCK,
            })
        }
    }

    /// Hands every waiting packet to `f`, in order, then releases it.
    pub fn drain(&mut self, mut f: impl FnMut(Packet)) -> Result<()> {
        // SAFETY: the buffer from GetBuffer is read only within `frames * block` bytes and
        // only before the matching ReleaseBuffer.
        unsafe {
            while self.cap.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                let mut qpc = 0u64;
                self.cap
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let bad_time = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                let bytes = (frames * self.block) as usize;
                f(Packet {
                    data: (!silent).then(|| std::slice::from_raw_parts(data as *const u8, bytes)),
                    frames,
                    qpc_hns: (!bad_time).then_some(qpc as i64),
                });
                self.cap.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Loopback {
    /// Opens and starts the loopback stream in the endpoint's own mix format (Step 9c-audio:
    /// the phone speaker), so the engine does no resampling; the caller converts. Call on a
    /// COM-initialised thread. A format other than float or integer PCM is an error.
    pub fn open_native() -> Result<(Self, MixFormat)> {
        // SAFETY: COM objects created here and used only on this thread; the mix format stays
        // owned by `TaskMem` (freed on every path) and outlives Initialize, which copies it.
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let raw = TaskMem(client.GetMixFormat()?);
            let fmt = parse_mix(raw.0).ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                BUFFER_HNS,
                0,
                raw.0,
                None,
            )?;
            let cap: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            let block = u32::from(fmt.block_align);
            Ok((Self { client, cap, block }, fmt))
        }
    }
}

/// Sample encoding of a native mix format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    F32,
    I16,
    /// 24 valid bits packed in 3 bytes.
    I24,
    /// 32-bit container (24 or 32 valid bits, left-justified).
    I32,
}

/// The endpoint's mix format as the converter needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MixFormat {
    pub rate: u32,
    pub channels: u16,
    pub sample: Sample,
    pub block_align: u16,
}

/// Frees a CoTaskMem mix format on every exit path.
struct TaskMem(*mut WAVEFORMATEX);

impl Drop for TaskMem {
    fn drop(&mut self) {
        // SAFETY: the pointer came from IAudioClient::GetMixFormat and is freed exactly once.
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
    }
}

/// Reads a mix format; None for anything but float / integer PCM.
fn parse_mix(f: *const WAVEFORMATEX) -> Option<MixFormat> {
    if f.is_null() {
        return None;
    }
    // SAFETY: `f` is the live mix format; the extensible view is read only when the tag says
    // the structure is a WAVEFORMATEXTENSIBLE and cbSize confirms its tail exists.
    let (tag, valid, base) = unsafe {
        let base = std::ptr::read_unaligned(f);
        let tag = u32::from(base.wFormatTag);
        if tag == WAVE_FORMAT_EXTENSIBLE {
            if base.cbSize < 22 {
                return None;
            }
            let ext = std::ptr::read_unaligned(f as *const WAVEFORMATEXTENSIBLE);
            let sub = ext.SubFormat;
            let valid = ext.Samples.wValidBitsPerSample;
            let kind = if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                WAVE_FORMAT_IEEE_FLOAT
            } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
                WAVE_FORMAT_PCM
            } else {
                return None;
            };
            (kind, valid, base)
        } else {
            (tag, base.wBitsPerSample, base)
        }
    };
    let sample = sample_kind(tag, base.wBitsPerSample, valid)?;
    let (rate, channels, block_align) = (base.nSamplesPerSec, base.nChannels, base.nBlockAlign);
    let bytes: u32 = match sample {
        Sample::F32 | Sample::I32 => 4,
        Sample::I16 => 2,
        Sample::I24 => 3,
    };
    let ok = rate > 0 && channels > 0 && u32::from(block_align) == u32::from(channels) * bytes;
    ok.then_some(MixFormat {
        rate,
        channels,
        sample,
        block_align,
    })
}

/// The sample encoding for a (plain) format tag, container bits and valid bits. Pure.
fn sample_kind(tag: u32, bits: u16, valid: u16) -> Option<Sample> {
    match (tag, bits) {
        (WAVE_FORMAT_IEEE_FLOAT, 32) => Some(Sample::F32),
        (WAVE_FORMAT_PCM, 16) => Some(Sample::I16),
        (WAVE_FORMAT_PCM, 24) => Some(Sample::I24),
        (WAVE_FORMAT_PCM, 32) if valid == 0 || valid > 16 => Some(Sample::I32),
        _ => None,
    }
}

/// Mutes the default render endpoint while it is engaged (the phone's "Mute PC"): `engage`
/// records the mute state and mutes; `release` or Drop puts the recorded state back, only if
/// it engaged. It lives on the audio session's thread, so every way the session ends
/// restores the PC's speakers.
#[derive(Default)]
pub struct MuteGuard {
    volume: Option<(IAudioEndpointVolume, bool)>,
}

impl MuteGuard {
    /// Mutes the current default render endpoint (no-op when already engaged).
    pub fn engage(&mut self) -> Result<()> {
        if self.volume.is_some() {
            return Ok(());
        }
        // SAFETY: COM objects created here and used only on this (COM-initialised) thread.
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let was = volume.GetMute()?.as_bool();
            volume.SetMute(true, std::ptr::null())?;
            self.volume = Some((volume, was));
        }
        Ok(())
    }

    /// Whether this guard holds the PC muted (what the phone's dock button shows).
    pub fn engaged(&self) -> bool {
        self.volume.is_some()
    }

    /// Puts the recorded mute state back (no-op when not engaged).
    pub fn release(&mut self) {
        if let Some((volume, was)) = self.volume.take() {
            // SAFETY: the endpoint volume interface was obtained on this thread in `engage`.
            if let Err(e) = unsafe { volume.SetMute(was, std::ptr::null()) } {
                crate::log!("loopback: mute restore failed {:?}", e.code());
            }
        }
    }
}

impl Drop for MuteGuard {
    fn drop(&mut self) {
        self.release();
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        // SAFETY: stops our own started stream; the interfaces are released after this.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Frames to 100 ns units, from the stream start (exact, so a running count never drifts).
pub fn frames_to_hns(n: u64) -> i64 {
    (i128::from(n) * 10_000_000 / i128::from(RATE)) as i64
}

/// 100 ns units to frames (rounded down; negative stays negative).
pub fn hns_to_frames(h: i64) -> i64 {
    (i128::from(h) * i128::from(RATE)).div_euclid(10_000_000) as i64
}

/// Timestamp jitter tolerated before a packet is re-anchored (10 ms).
const JITTER_FRAMES: i64 = RATE as i64 / 100;
/// A timestamp this far past now is garbage, not a gap.
const FUTURE_HNS: i64 = 10_000_000;

/// Where a packet goes in a stream that has `written` frames: (frames to drop from its start,
/// zero frames to write before it). `rel` is its start relative to the video's first frame
/// (None: unreliable, write it contiguously); `now_rel` is the wall clock on that base.
/// Within the jitter tolerance it is written contiguously; earlier than that (audio before the
/// video started, overlap with padded silence, a clock step back) the overlap is dropped;
/// later (a gap, a discontinuity) the gap is filled with silence. Pure.
pub fn place(written: u64, rel: Option<i64>, frames: u32, now_rel: i64) -> (u32, u64) {
    let Some(rel) = rel.filter(|&r| r <= now_rel + FUTURE_HNS) else {
        return (0, 0);
    };
    let start = hns_to_frames(rel);
    let w = written as i64;
    if start < w - JITTER_FRAMES {
        ((w - start).min(i64::from(frames)) as u32, 0)
    } else if start > w + JITTER_FRAMES {
        (0, (start - w) as u64)
    } else {
        (0, 0)
    }
}

/// Zero frames needed so a stream with `written` frames reaches `until` (relative 100 ns). Pure.
pub fn fill_to(written: u64, until: i64) -> u64 {
    (hns_to_frames(until) - written as i64).max(0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_formats_parse() {
        assert_eq!(
            sample_kind(WAVE_FORMAT_IEEE_FLOAT, 32, 32),
            Some(Sample::F32)
        );
        assert_eq!(sample_kind(WAVE_FORMAT_PCM, 16, 16), Some(Sample::I16));
        assert_eq!(sample_kind(WAVE_FORMAT_PCM, 24, 24), Some(Sample::I24));
        assert_eq!(sample_kind(WAVE_FORMAT_PCM, 32, 24), Some(Sample::I32));
        assert_eq!(sample_kind(WAVE_FORMAT_PCM, 32, 32), Some(Sample::I32));
        assert_eq!(sample_kind(WAVE_FORMAT_PCM, 8, 8), None);
        assert_eq!(sample_kind(WAVE_FORMAT_IEEE_FLOAT, 64, 64), None);
        assert_eq!(sample_kind(0x55, 16, 16), None);
    }

    #[test]
    fn frame_clock_is_exact() {
        assert_eq!(frames_to_hns(48_000), 10_000_000);
        assert_eq!(hns_to_frames(10_000_000), 48_000);
        assert_eq!(hns_to_frames(-1), -1);
        // A running count never drifts: 1000 s of frames is exactly 1000 s.
        assert_eq!(frames_to_hns(48_000 * 1000), 10_000_000_000);
    }

    #[test]
    fn audio_before_video_is_dropped() {
        // Packet of 480 frames starting 20 ms before t0: all of it goes.
        assert_eq!(place(0, Some(-200_000), 480, 0), (480, 0));
        // Starting 15 ms before: the first 720 frames are dropped (clamped to the packet).
        assert_eq!(place(0, Some(-150_000), 1000, 0), (720, 0));
    }

    #[test]
    fn jitter_is_written_contiguously() {
        assert_eq!(place(48_000, Some(10_000_000 + 50_000), 480, 0), (0, 0));
        assert_eq!(place(48_000, Some(10_000_000 - 50_000), 480, 0), (0, 0));
        assert_eq!(place(48_000, None, 480, 0), (0, 0));
    }

    #[test]
    fn gaps_are_padded_and_overlaps_cut() {
        // 100 ms gap after 1 s written.
        assert_eq!(place(48_000, Some(11_000_000), 480, 11_000_000), (0, 4_800));
        // Packet 50 ms behind (padded silence got ahead): its first 2400 frames go.
        assert_eq!(place(48_000, Some(9_500_000), 4_800, 0), (2_400, 0));
        // A timestamp far in the future is treated as unreliable, not as a huge gap.
        assert_eq!(place(48_000, Some(100_000_000), 480, 11_000_000), (0, 0));
    }

    #[test]
    fn fill_reaches_the_target_and_never_goes_back() {
        assert_eq!(fill_to(0, 10_000_000), 48_000);
        assert_eq!(fill_to(48_000, 10_000_000), 0);
        assert_eq!(fill_to(48_000, 5_000_000), 0);
        assert_eq!(fill_to(0, -5), 0);
    }
}
