//! Native screen recording (Step 3b): Windows Graphics Capture frames of one monitor encoded
//! to H.264 in an .mp4 by the Media Foundation sink writer. Cold tier: everything here lives on
//! the recording thread only while a recording runs, and `Recorder`'s Drop releases it in a
//! fixed order (capture, writer, samples, device manager, D3D objects) before `MFShutdown`.
//!
//! Encoding prefers the GPU (hardware MFT fed DXGI surfaces through a device manager); if that
//! cannot be set up, or its first sample is refused, the writer is rebuilt once in software
//! (frames copied through a staging texture into memory buffers, top-down).
//!
//! Step 3c: system audio (WASAPI loopback, `super::loopback`) goes to an AAC stream of the
//! same writer, timed on the video's clock (both are QPC). Audio is best-effort: if the
//! loopback or the AAC stream cannot be set up, or the device goes away, the video still
//! records (silence is written after a device loss so the audio track lasts until Stop).

use std::sync::Arc;

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, D3D11_BIND_FLAG,
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType, IMFSinkWriter,
    MFAudioFormat_AAC, MFAudioFormat_PCM, MFMediaType_Audio, MFMediaType_Video, MFVideoFormat_H264,
    MFVideoFormat_RGB32, MFVideoInterlace_Progressive, MFSTARTUP_LITE, MF_LOW_LATENCY,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_D3D_MANAGER, MF_SINK_WRITER_STATISTICS,
    MF_VERSION,
};

use super::loopback::{self, fill_to, frames_to_hns, place, Loopback, Packet};
use super::mf::{
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer,
    MFCreateMediaBufferWrapper, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFShutdown, MFStartup,
};
use super::wgc::{create_device, RecordCapture, RecordFrame};
use super::Event;
use crate::log;

/// Nominal frame rate written in the stream header; frames are event-driven (VFR).
const FPS: u32 = 60;
/// 100 ns units per nominal frame.
const FRAME_HNS: i64 = 10_000_000 / FPS as i64;
/// A frame closer than this to the last written one is dropped (keeps a 144 Hz desktop ~60 fps).
const MIN_GAP_HNS: i64 = 150_000;
/// Bitrate: 0.1 bit per pixel per frame, within these bounds.
const MIN_BITRATE: u32 = 2_000_000;
/// Frames handed to the writer but not yet out of the encoder. At this many a new frame is
/// dropped instead of queued: each queued frame is a full-size buffer (unbounded, a second of
/// 1080p queued was measured at 700 MB).
const MAX_QUEUED: u64 = 3;
/// After this many drops in a row one frame is queued anyway, so an encoder that holds frames
/// back cannot freeze the video.
const MAX_BITRATE: u32 = 40_000_000;
const MAX_DROPS: u32 = 30;
/// AAC bitrate: 192 kbps.
const AAC_BYTES_PER_SECOND: u32 = 24_000;
/// Silence is padded only up to this far behind now: loopback packets arrive every ~10 ms and
/// are drained up to one wake (25 ms) late, so padding this far back never covers real audio.
const PAD_LAG_HNS: i64 = 500_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodePath {
    Hardware,
    Software,
}

/// Encoded size: the capture size rounded down to even (H.264 4:2:0). Pure.
pub fn even_size(w: u32, h: u32) -> (u32, u32) {
    (w & !1, h & !1)
}

/// Target bitrate for a size at `FPS`. Pure.
pub fn bitrate(w: u32, h: u32) -> u32 {
    let b = f64::from(w) * f64::from(h) * f64::from(FPS) * 0.1;
    (b as u32).clamp(MIN_BITRATE, MAX_BITRATE)
}

/// Sample time and duration (100 ns) of a frame at `time`, or None when it comes too soon after
/// the previous written one. `first` is the first written frame's time. Pure.
pub fn sample_timing(first: Option<i64>, prev: Option<i64>, time: i64) -> Option<(i64, i64)> {
    let first = first.unwrap_or(time);
    match prev {
        None => Some((0, FRAME_HNS)),
        Some(p) if time - p < MIN_GAP_HNS => None,
        Some(p) => Some((time - first, time - p)),
    }
}

/// `MFStartup` for this thread's recording; `MFShutdown` on drop.
struct MfLib(());

impl MfLib {
    fn start() -> Result<Self> {
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        Ok(Self(()))
    }
}

impl Drop for MfLib {
    fn drop(&mut self) {
        // Balances the successful MFStartup; every MF object was released before.
        if let Err(e) = MFShutdown() {
            log!("record: MFShutdown {:?}", e.code());
        }
    }
}

/// One recording: capture session, sink writer and the D3D objects behind them. Every field
/// is an `Option` so Drop can release them in the order Media Foundation needs.
pub struct Recorder {
    capture: Option<RecordCapture>,
    /// System audio source; None when audio is off, unavailable or lost mid-recording.
    loopback: Option<Loopback>,
    writer: Option<IMFSinkWriter>,
    /// The last written frame's buffer, written once more at stop so the file lasts until then.
    last: Option<IMFMediaBuffer>,
    manager: Option<IMFDXGIDeviceManager>,
    /// Software path only: the CPU-readable copy of each frame.
    staging: Option<ID3D11Texture2D>,
    context: Option<ID3D11DeviceContext>,
    device: Option<ID3D11Device>,
    mf: Option<MfLib>,
    url: HSTRING,
    path: EncodePath,
    hw_device: bool,
    stream: u32,
    /// The AAC stream; None when the file is video-only.
    audio: Option<u32>,
    /// 1 s of zero PCM (cap: one second, 192 KB), shared by every silence sample through
    /// wrapper buffers; its content never changes, so the writer may hold it freely.
    zeros: Option<IMFMediaBuffer>,
    /// Audio frames written so far; the next one starts at `frames_to_hns(audio_frames)`.
    audio_frames: u64,
    w: u32,
    h: u32,
    first: Option<i64>,
    prev: Option<i64>,
    pub frames: u64,
    drops: u32,
    finalized: bool,
}

impl Recorder {
    /// Starts MF, the device, the capture of `monitor` and the writer to `file`. Call on the
    /// recording thread after COM (MTA) is initialised there.
    pub fn open(
        monitor: isize,
        file: &std::path::Path,
        arrived: &Arc<Event>,
        audio: bool,
    ) -> Result<Self> {
        let mf = MfLib::start()?;
        let (device, context, hw_device) = match create_device(
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        ) {
            Ok((d, c)) => (d, c, true),
            Err(e) => {
                log!("record: no hardware device {:?}, using WARP", e.code());
                let (d, c) = create_device(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
                (d, c, false)
            }
        };
        // The capture pool, the device manager and this thread all use the device.
        let mt: ID3D11Multithread = device.cast()?;
        // SAFETY: toggles the device's internal lock; returns the previous state only.
        let _ = unsafe { mt.SetMultithreadProtected(true) };
        let mut me = Self {
            capture: None,
            loopback: None,
            writer: None,
            last: None,
            manager: None,
            staging: None,
            context: Some(context),
            device: Some(device),
            mf: Some(mf),
            url: HSTRING::from(file.as_os_str()),
            path: EncodePath::Software,
            hw_device,
            stream: 0,
            audio: None,
            zeros: None,
            audio_frames: 0,
            w: 0,
            h: 0,
            first: None,
            prev: None,
            frames: 0,
            drops: 0,
            finalized: false,
        };
        let device = me.device()?.clone();
        let capture = RecordCapture::start(monitor, &device, arrived)?;
        (me.w, me.h) = even_size(capture.width, capture.height);
        me.capture = Some(capture);
        if me.w == 0 || me.h == 0 {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        if audio {
            match Loopback::open() {
                Ok(l) => me.loopback = Some(l),
                Err(e) => log!("record: no loopback {:?}, video only", e.code()),
            }
        }
        if hw_device {
            match me.open_writer(EncodePath::Hardware) {
                Ok(()) => {
                    me.begin()?;
                    return Ok(me);
                }
                Err(e) => {
                    log!("record: hardware encoder refused {:?}", e.code());
                    me.drop_writer();
                }
            }
        }
        me.open_writer(EncodePath::Software)?;
        me.begin()?;
        Ok(me)
    }

    fn begin(&self) -> Result<()> {
        match &self.capture {
            Some(c) => c.begin(),
            None => Err(E_POINTER.into()),
        }
    }

    pub fn path(&self) -> EncodePath {
        self.path
    }

    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    fn device(&self) -> Result<&ID3D11Device> {
        self.device.as_ref().ok_or_else(|| E_POINTER.into())
    }

    fn context(&self) -> Result<&ID3D11DeviceContext> {
        self.context.as_ref().ok_or_else(|| E_POINTER.into())
    }

    /// Releases the writer side only (the device and capture keep running).
    fn drop_writer(&mut self) {
        self.writer = None;
        self.last = None;
        self.manager = None;
        self.staging = None;
        self.audio = None;
        self.zeros = None;
    }

    /// Opens the writer with an AAC stream when a loopback exists. If the audio stream is what
    /// it refuses, the writer is rebuilt video-only and the loopback dropped.
    fn open_writer(&mut self, path: EncodePath) -> Result<()> {
        if self.loopback.is_none() {
            return self.build_writer(path, false);
        }
        match self.build_writer(path, true) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.drop_writer();
                self.build_writer(path, false)?;
                log!("record: audio stream refused {:?}, video only", e.code());
                self.loopback = None;
                Ok(())
            }
        }
    }

    fn build_writer(&mut self, path: EncodePath, audio: bool) -> Result<()> {
        let attrs = MFCreateAttributes(3)?;
        // One frame in, one out: no B-frame look-ahead holding full-size frames back.
        // SAFETY: plain attribute write on our own store.
        unsafe { attrs.SetUINT32(&MF_LOW_LATENCY, 1)? };
        if path == EncodePath::Hardware {
            // Kept in `self` and released in Drop before the device.
            let (manager, token) = MFCreateDXGIDeviceManager()?;
            // SAFETY: hands our live, multithread-protected device to the manager.
            unsafe {
                manager.ResetDevice(self.device()?, token)?;
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager)?;
            }
            self.manager = Some(manager);
        } else {
            let desc = texture_desc(
                self.w,
                self.h,
                D3D11_USAGE_STAGING,
                D3D11_BIND_FLAG(0),
                true,
            );
            let mut staging = None;
            // SAFETY: a CPU-readable copy target of the encoded size, owned by `self`.
            unsafe {
                self.device()?
                    .CreateTexture2D(&desc, None, Some(&mut staging))?
            };
            self.staging = staging;
        }
        let (w, h) = (self.w, self.h);
        // SAFETY: the URL outlives the call; the media types are local and copied by the writer.
        unsafe {
            let writer = MFCreateSinkWriterFromURL(&self.url, &attrs)?;
            let out = video_type(w, h)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(w, h))?;
            let stream = writer.AddStream(&out)?;
            let input = video_type(w, h)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            // Positive stride: rows are top-down (a negative or missing one flips the video).
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
            writer.SetInputMediaType(stream, &input, None)?;
            let audio_stream = if audio {
                let out = audio_type(MFAudioFormat_AAC, AAC_BYTES_PER_SECOND)?;
                let a = writer.AddStream(&out)?;
                let input = audio_type(MFAudioFormat_PCM, loopback::RATE * loopback::BLOCK)?;
                input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, loopback::BLOCK)?;
                writer.SetInputMediaType(a, &input, None)?;
                Some(a)
            } else {
                None
            };
            writer.BeginWriting()?;
            self.audio = audio_stream;
            self.stream = stream;
            self.writer = Some(writer);
        }
        self.path = path;
        Ok(())
    }

    /// Writes the newest captured frame, if any is due. Returns true when one was written.
    pub fn on_frame(&mut self) -> Result<bool> {
        let Some(frame) = self.capture.as_ref().and_then(RecordCapture::latest) else {
            return Ok(false);
        };
        let Some((time, duration)) = sample_timing(self.first, self.prev, frame.time) else {
            return Ok(false);
        };
        if self.backlog() >= MAX_QUEUED && self.drops < MAX_DROPS {
            self.drops += 1;
            return Ok(false);
        }
        self.drops = 0;
        let r = self.write(&frame, time, duration);
        if let (Err(e), EncodePath::Hardware, 0) = (&r, self.path, self.frames) {
            log!(
                "record: hardware encoder failed its first frame {:?}",
                e.code()
            );
            self.drop_writer();
            self.open_writer(EncodePath::Software)?;
            self.write(&frame, time, duration)?;
        } else {
            r?;
        }
        self.first.get_or_insert(frame.time);
        self.prev = Some(frame.time);
        self.frames += 1;
        Ok(true)
    }

    /// Frames the writer has received that the encoder has not yet put out.
    fn backlog(&self) -> u64 {
        let Some(writer) = &self.writer else {
            return 0;
        };
        let mut s = MF_SINK_WRITER_STATISTICS {
            cb: std::mem::size_of::<MF_SINK_WRITER_STATISTICS>() as u32,
            ..Default::default()
        };
        // SAFETY: `s` is a local sized by `cb`, filled by the writer.
        match unsafe { writer.GetStatistics(self.stream, &mut s) } {
            Ok(()) => s.qwNumSamplesReceived.saturating_sub(s.qwNumSamplesEncoded),
            Err(_) => 0,
        }
    }

    fn write(&mut self, frame: &RecordFrame, time: i64, duration: i64) -> Result<()> {
        let buffer = match self.path {
            EncodePath::Hardware => self.gpu_buffer(frame)?,
            EncodePath::Software => self.cpu_buffer(frame)?,
        };
        self.write_buffer(&buffer, time, duration)?;
        self.last = Some(buffer);
        Ok(())
    }

    fn write_buffer(&self, buffer: &IMFMediaBuffer, time: i64, duration: i64) -> Result<()> {
        let writer = self
            .writer
            .as_ref()
            .ok_or(windows::core::Error::from(E_POINTER))?;
        // SAFETY: a fresh sample over a live buffer; the writer takes its own references.
        unsafe {
            let sample = MFCreateSample()?;
            sample.AddBuffer(buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            writer.WriteSample(self.stream, &sample)
        }
    }

    /// The copy box: the encoded size, cut to what the frame holds.
    fn copy_box(&self, frame: &RecordFrame) -> D3D11_BOX {
        D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: self.w.min(frame.w),
            bottom: self.h.min(frame.h),
            back: 1,
        }
    }

    /// Hardware path: a new GPU texture per frame (the encoder may still read the previous
    /// one), wrapped as a DXGI surface buffer.
    fn gpu_buffer(&self, frame: &RecordFrame) -> Result<IMFMediaBuffer> {
        let desc = texture_desc(
            self.w,
            self.h,
            D3D11_USAGE_DEFAULT,
            D3D11_BIND_FLAG(D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0),
            false,
        );
        let mut copy = None;
        let bx = self.copy_box(frame);
        // SAFETY: both textures are live on our device with the same format; the box lies
        // inside both (cut to the frame's content and the even encoded size).
        unsafe {
            self.device()?
                .CreateTexture2D(&desc, None, Some(&mut copy))?;
            let copy: ID3D11Texture2D = copy.ok_or(windows::core::Error::from(E_POINTER))?;
            self.context()?
                .CopySubresourceRegion(&copy, 0, 0, 0, 0, &frame.texture, 0, Some(&bx));
            let buffer = MFCreateDXGISurfaceBuffer(&copy)?;
            let len = buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?;
            buffer.SetCurrentLength(len)?;
            Ok(buffer)
        }
    }

    /// Software path: staging copy, then top-down rows into a memory buffer.
    fn cpu_buffer(&self, frame: &RecordFrame) -> Result<IMFMediaBuffer> {
        let staging = self
            .staging
            .as_ref()
            .ok_or(windows::core::Error::from(E_POINTER))?;
        let context = self.context()?;
        let row = self.w as usize * 4;
        let size = row * self.h as usize;
        let bx = self.copy_box(frame);
        // SAFETY: the staging texture has the encoded size and the frame's format; the mapping
        // is read inside Map/Unmap only, `row <= RowPitch` per row and `y < h`; the buffer lock
        // covers `size` bytes and is released before the buffer is used.
        unsafe {
            context.CopySubresourceRegion(staging, 0, 0, 0, 0, &frame.texture, 0, Some(&bx));
            let buffer = MFCreateMemoryBuffer(size as u32)?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let mut dst: *mut u8 = std::ptr::null_mut();
            let locked = buffer.Lock(&mut dst, None, None);
            if locked.is_ok() && !dst.is_null() {
                for y in 0..self.h as usize {
                    std::ptr::copy_nonoverlapping(
                        (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                        dst.add(y * row),
                        row,
                    );
                }
                let _ = buffer.Unlock();
            }
            context.Unmap(staging, 0);
            locked?;
            buffer.SetCurrentLength(size as u32)?;
            Ok(buffer)
        }
    }

    /// Ends the recording: the last frame again at `stop_time` (QPC, 100 ns) so a still screen
    /// still lasts until Stop, then the capture closes and the file is finalised.
    pub fn finish(&mut self, stop_time: i64) -> Result<()> {
        self.capture = None;
        if let Some(first) = self.first {
            // Last packets, then silence to the video's end, then the device goes.
            self.on_audio(stop_time);
            self.pad_audio(fill_to(self.audio_frames, stop_time - first + FRAME_HNS));
        }
        self.loopback = None;
        if let (Some(first), Some(prev), Some(last)) = (self.first, self.prev, self.last.as_ref()) {
            if stop_time - prev >= MIN_GAP_HNS {
                if let Err(e) = self.write_buffer(last, stop_time - first, FRAME_HNS) {
                    log!("record: closing frame refused {:?}", e.code());
                }
            }
        }
        self.last = None;
        let writer = self
            .writer
            .take()
            .ok_or(windows::core::Error::from(E_POINTER))?;
        self.finalized = true;
        // SAFETY: the writer is live; Finalize flushes and closes the file.
        unsafe { writer.Finalize() }
    }

    pub fn used_hw_device(&self) -> bool {
        self.hw_device
    }

    /// The file has an audio track (the loop must then wake periodically to feed it).
    pub fn audio_on(&self) -> bool {
        self.audio.is_some()
    }

    /// Drains the loopback and pads silence up to shortly before `now` (QPC, 100 ns). Audio
    /// before the first video frame is discarded. A capture error drops the loopback (logged
    /// once); silence keeps the track going until Stop.
    pub fn on_audio(&mut self, now: i64) {
        if self.audio.is_none() {
            return;
        }
        let first = self.first;
        if let Some(mut lb) = self.loopback.take() {
            let r = lb.drain(|p| {
                if let Some(t0) = first {
                    self.audio_packet(&p, t0, now - t0);
                }
            });
            match r {
                Ok(()) if self.audio.is_some() => self.loopback = Some(lb),
                Ok(()) => {}
                Err(e) => log!("record: loopback lost {:?}, silence until stop", e.code()),
            }
        }
        if let Some(t0) = first {
            self.pad_audio(fill_to(self.audio_frames, now - t0 - PAD_LAG_HNS));
        }
    }

    fn audio_packet(&mut self, p: &Packet, t0: i64, now_rel: i64) {
        let (skip, pad) = place(
            self.audio_frames,
            p.qpc_hns.map(|q| q - t0),
            p.frames,
            now_rel,
        );
        self.pad_audio(pad);
        let n = p.frames - skip;
        if n == 0 {
            return;
        }
        match p.data {
            Some(d) => {
                let from = (skip * loopback::BLOCK) as usize;
                let r = d
                    .get(from..)
                    .ok_or_else(|| E_POINTER.into())
                    .and_then(pcm_buffer);
                self.write_audio(r, n);
            }
            None => self.pad_audio(u64::from(n)),
        }
    }

    /// Writes `n` frames of silence in chunks of at most one second.
    fn pad_audio(&mut self, mut n: u64) {
        while n > 0 && self.audio.is_some() {
            let chunk = n.min(u64::from(loopback::RATE)) as u32;
            let r = self.zero_buffer().and_then(|z| {
                let len = chunk * loopback::BLOCK;
                // SAFETY: a view over the first `len` bytes of our live 1 s zero buffer.
                unsafe {
                    let b = MFCreateMediaBufferWrapper(&z, 0, len)?;
                    b.SetCurrentLength(len)?;
                    Ok(b)
                }
            });
            self.write_audio(r, chunk);
            n -= u64::from(chunk);
        }
    }

    fn zero_buffer(&mut self) -> Result<IMFMediaBuffer> {
        if let Some(z) = &self.zeros {
            return Ok(z.clone());
        }
        let z = pcm_buffer(&[])?;
        self.zeros = Some(z.clone());
        Ok(z)
    }

    /// Writes one audio sample at the running frame count; on any failure the audio stream
    /// is abandoned (logged once) and the video goes on.
    fn write_audio(&mut self, buffer: Result<IMFMediaBuffer>, n: u32) {
        let (Some(stream), Some(writer)) = (self.audio, self.writer.as_ref()) else {
            return;
        };
        let time = frames_to_hns(self.audio_frames);
        let duration = frames_to_hns(self.audio_frames + u64::from(n)) - time;
        // SAFETY: a fresh sample over a live buffer; the writer takes its own references.
        let r = buffer.and_then(|b| unsafe {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&b)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            writer.WriteSample(stream, &sample)
        });
        match r {
            Ok(()) => self.audio_frames += u64::from(n),
            Err(e) => {
                log!("record: audio write failed {:?}, audio stops", e.code());
                self.audio = None;
                self.loopback = None;
            }
        }
    }
}

/// A memory buffer holding `pcm`, or one second of zeros when `pcm` is empty.
fn pcm_buffer(pcm: &[u8]) -> Result<IMFMediaBuffer> {
    let len = if pcm.is_empty() {
        loopback::RATE * loopback::BLOCK
    } else {
        pcm.len() as u32
    };
    // SAFETY: the buffer is created with `len` bytes; exactly `len` bytes are written between
    // Lock and Unlock.
    unsafe {
        let b = MFCreateMemoryBuffer(len)?;
        let mut p = std::ptr::null_mut();
        b.Lock(&mut p, None, None)?;
        if pcm.is_empty() {
            std::ptr::write_bytes(p, 0, len as usize);
        } else {
            std::ptr::copy_nonoverlapping(pcm.as_ptr(), p, len as usize);
        }
        b.Unlock()?;
        b.SetCurrentLength(len)?;
        Ok(b)
    }
}

/// Audio type fields shared by the AAC output and the PCM input (48 kHz, 16-bit, stereo).
fn audio_type(subtype: windows::core::GUID, bytes_per_second: u32) -> Result<IMFMediaType> {
    // SAFETY: a fresh media type owned by the caller; plain attribute writes.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, loopback::RATE)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(loopback::CHANNELS))?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, u32::from(loopback::BITS))?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)?;
        Ok(t)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // Capture and loopback first: the pool holds references to the device, and the audio
        // stream stops before anything else goes.
        self.capture = None;
        self.loopback = None;
        if let Some(w) = self.writer.take() {
            if !self.finalized && self.frames > 0 {
                // SAFETY: the writer is live; this closes a file left open by an error path.
                let _ = unsafe { w.Finalize() };
            }
        }
        self.last = None;
        self.zeros = None;
        self.manager = None;
        self.staging = None;
        if let Some(c) = self.context.take() {
            // SAFETY: unbinds and flushes our own context so the device's objects can go now.
            unsafe {
                c.ClearState();
                c.Flush();
            }
        }
        self.device = None;
        // Last: MFShutdown after every MF and D3D object above is released.
        self.mf = None;
    }
}

fn texture_desc(
    w: u32,
    h: u32,
    usage: D3D11_USAGE,
    bind: D3D11_BIND_FLAG,
    cpu_read: bool,
) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: if cpu_read {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        MiscFlags: 0,
    }
}

/// Video type fields shared by the H.264 output and the RGB32 input.
fn video_type(w: u32, h: u32) -> Result<IMFMediaType> {
    // SAFETY: a fresh media type owned by the caller; plain attribute writes.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(w) << 32) | u64::from(h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(FPS) << 32) | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        Ok(t)
    }
}

/// Now on the `SystemRelativeTime` clock (QPC in 100 ns units).
pub fn qpc_hns() -> i64 {
    let ticks = i128::from(super::qpc_now());
    let freq = i128::from(super::qpc_frequency());
    (ticks * 10_000_000 / freq.max(1)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_even() {
        assert_eq!(even_size(1921, 1081), (1920, 1080));
        assert_eq!(even_size(2560, 1440), (2560, 1440));
        assert_eq!(even_size(1, 1), (0, 0));
    }

    #[test]
    fn bitrate_is_bounded() {
        assert_eq!(bitrate(1920, 1080), 12_441_600);
        assert_eq!(bitrate(7680, 4320), MAX_BITRATE);
        assert_eq!(bitrate(320, 200), MIN_BITRATE);
    }

    #[test]
    fn timing_drops_early_frames_and_follows_the_clock() {
        assert_eq!(sample_timing(None, None, 5_000_000), Some((0, FRAME_HNS)));
        let first = Some(5_000_000);
        assert_eq!(sample_timing(first, first, 5_100_000), None);
        assert_eq!(
            sample_timing(first, first, 5_166_667),
            Some((166_667, 166_667))
        );
        assert_eq!(
            sample_timing(first, Some(6_000_000), 15_000_000),
            Some((10_000_000, 9_000_000))
        );
    }
}
