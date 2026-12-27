//! Artwork decoding (ARCHITECTURE §4 rule 4): WIC decodes the thumbnail bytes straight to the
//! display size, centre-cropped, as premultiplied BGRA. Snips are encoded to PNG. Runs on T2.

use windows::core::{w, Interface, Result, GUID, PCWSTR};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant,
    WICBitmapInterpolationModeHighQualityCubic, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

/// Largest encoded thumbnail accepted (bytes).
pub const MAX_ENCODED: usize = 8 * 1024 * 1024;

/// A calendar day without its year: (month, day).
pub type Day = (u8, u8);

/// Decodes `bytes` into a `size` x `size` premultiplied BGRA image (cover fit, centred).
pub fn decode_square(bytes: &[u8], size: u32) -> Result<Vec<u8>> {
    // SAFETY: WIC calls on objects created here; `bytes` outlives the stream (it is read only
    // inside this function) and the output buffer holds exactly size * size * 4 bytes.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null::<GUID>(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        let (sw, sh) = cover(w, h, size);
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )?;
        let source: IWICBitmapSource = windows::core::Interface::cast(&converter)?;
        let rect = WICRect {
            X: ((sw - size) / 2) as i32,
            Y: ((sh - size) / 2) as i32,
            Width: size as i32,
            Height: size as i32,
        };
        let mut out = vec![0u8; (size * size * 4) as usize];
        source.CopyPixels(&rect, size * 4, &mut out)?;
        Ok(out)
    }
}

/// Decodes an image file into a `size` x `size` premultiplied BGRA image (cover fit, centred),
/// straight from the file (a full-size bitmap never exists), and the (month, day) it was taken
/// when the file says (EXIF). The photo frame. T2 only.
pub fn decode_file_square(path: &std::path::Path, size: u32) -> Result<(Vec<u8>, Option<Day>)> {
    let wide = windows::core::HSTRING::from(path.as_os_str());
    // SAFETY: WIC calls on objects created here; the output buffer holds size * size * 4 bytes.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(
            &wide,
            None,
            windows::Win32::Foundation::GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        let (sw, sh) = cover(w, h, size);
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )?;
        let rect = WICRect {
            X: ((sw - size) / 2) as i32,
            Y: ((sh - size) / 2) as i32,
            Width: size as i32,
            Height: size as i32,
        };
        let mut out = vec![0u8; (size * size * 4) as usize];
        converter.CopyPixels(&rect, size * 4, &mut out)?;
        Ok((out, taken(&frame)))
    }
}

/// EXIF DateTimeOriginal, in a JPEG's APP1 block or at a TIFF / HEIF root.
const TAKEN_QUERIES: [PCWSTR; 2] = [
    w!("/app1/ifd/exif/{ushort=36867}"),
    w!("/ifd/exif/{ushort=36867}"),
];

/// The (month, day) a frame was taken, from its EXIF date; None when it has none.
fn taken(frame: &IWICBitmapFrameDecode) -> Option<Day> {
    // SAFETY: COM calls on a live frame owned by this thread; the PROPVARIANT is a local the
    // reader fills and its Drop clears.
    unsafe {
        let reader = frame.GetMetadataQueryReader().ok()?;
        TAKEN_QUERIES.iter().find_map(|q| {
            let mut v = PROPVARIANT::default();
            reader.GetMetadataByName(*q, &mut v).ok()?;
            exif_day(&v.to_string())
        })
    }
}

/// (month, day) of an EXIF date ("2024:12:04 10:22:33"). Pure.
fn exif_day(s: &str) -> Option<Day> {
    let mut parts = s.get(..10)?.split(':');
    let _year: u16 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some((month, day))
}

/// Largest image a copy-back decodes (the clipboard reader's own cap).
const MAX_EDGE: u32 = 8192;

/// Decodes a stored clipboard image at its own size into straight top-down BGRA (a copy-back
/// puts the original back; it is never kept after the clipboard write).
pub fn decode_full(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    // SAFETY: WIC calls on objects created here; the output buffer holds w * h * 4 bytes.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null::<GUID>(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 || w > MAX_EDGE || h > MAX_EDGE {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )?;
        let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
        converter.CopyPixels(std::ptr::null(), w * 4, &mut out)?;
        Ok((w, h, out))
    }
}

/// Decodes a square sprite with straight alpha (Mochi's faces) into a `size` x `size`
/// premultiplied BGRA image. Premultiplied before scaling, so the filter never pulls the colour
/// of transparent pixels into the anti-aliased edge. T2 only.
pub fn decode_sprite(bytes: &[u8], size: u32) -> Result<Vec<u8>> {
    // SAFETY: WIC calls on objects created here; `bytes` outlives the stream (read only inside
    // this function) and the output buffer holds exactly size * size * 4 bytes.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null::<GUID>(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(
            &converter,
            size,
            size,
            WICBitmapInterpolationModeHighQualityCubic,
        )?;
        let mut out = vec![0u8; (size * size * 4) as usize];
        scaler.CopyPixels(std::ptr::null(), size * 4, &mut out)?;
        Ok(out)
    }
}

/// Writes a top-down BGRA image (alpha 255) to `path` as PNG.
pub fn encode_png(path: &std::path::Path, w: u32, h: u32, pixels: &[u8]) -> Result<()> {
    let wide = windows::core::HSTRING::from(path.as_os_str());
    // SAFETY: WIC calls on objects created here.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&wide, windows::Win32::Foundation::GENERIC_WRITE.0)?;
        write_png(&factory, &stream.cast()?, w, h, pixels)
    }
}

/// Largest PNG `png_bytes` returns (an icon is a few KB).
const MAX_PNG: u64 = 512 * 1024;

/// A top-down straight-alpha BGRA image as PNG bytes, encoded in memory (Pilox Remote's app
/// icons). T2 only.
pub fn png_bytes(w: u32, h: u32, pixels: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Foundation::{E_FAIL, HGLOBAL};
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::Win32::System::Com::{STREAM_SEEK_CUR, STREAM_SEEK_SET};
    // SAFETY: WIC calls on objects created here; the HGLOBAL belongs to the stream (freed on
    // release); `out` has room for the `len` bytes read into it.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        write_png(&factory, &stream, w, h, pixels)?;
        let mut len = 0u64;
        stream.Seek(0, STREAM_SEEK_CUR, Some(&mut len))?;
        if len == 0 || len > MAX_PNG {
            return Err(E_FAIL.into());
        }
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut out = vec![0u8; len as usize];
        let mut read = 0u32;
        stream
            .Read(out.as_mut_ptr().cast(), len as u32, Some(&mut read))
            .ok()?;
        out.truncate(read as usize);
        Ok(out)
    }
}

/// Encodes `pixels` (top-down 32bpp BGRA, straight alpha) into `stream` as PNG.
///
/// # Safety
/// `factory` and `stream` are live COM objects usable on this thread.
unsafe fn write_png(
    factory: &IWICImagingFactory,
    stream: &windows::Win32::System::Com::IStream,
    w: u32,
    h: u32,
    pixels: &[u8],
) -> Result<()> {
    let n = (w as usize) * (h as usize) * 4;
    if pixels.len() < n {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    // SAFETY: the caller's objects; the pixel slice covers h rows of w * 4 bytes.
    unsafe {
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or(windows::core::Error::from(
            windows::Win32::Foundation::E_FAIL,
        ))?;
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut format)?;
        frame.WritePixels(h, w * 4, &pixels[..n])?;
        frame.Commit()?;
        encoder.Commit()
    }
}

/// Scaled size that covers a `size` square while keeping the aspect ratio. Pure.
pub fn cover(w: u32, h: u32, size: u32) -> (u32, u32) {
    let (w, h) = (w.max(1), h.max(1));
    if w >= h {
        (
            ((u64::from(w) * u64::from(size)).div_ceil(u64::from(h)) as u32).max(size),
            size,
        )
    } else {
        (
            size,
            ((u64::from(h) * u64::from(size)).div_ceil(u64::from(w)) as u32).max(size),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{cover, exif_day};

    #[test]
    fn exif_dates_give_the_day() {
        assert_eq!(exif_day("2024:12:04 10:22:33"), Some((12, 4)));
        assert_eq!(exif_day("2019:01:31"), Some((1, 31)));
        assert_eq!(exif_day("    :  :     :  :  "), None);
        assert_eq!(exif_day("2024:13:04 10:22:33"), None);
        assert_eq!(exif_day("0000:00:00 00:00:00"), None);
        assert_eq!(exif_day(""), None);
    }

    #[test]
    fn cover_fits_the_short_side() {
        assert_eq!(cover(300, 300, 96), (96, 96));
        assert_eq!(cover(640, 360, 96), (171, 96));
        assert_eq!(cover(360, 640, 96), (96, 171));
        assert_eq!(cover(0, 0, 96), (96, 96));
        assert_eq!(cover(10, 5, 96), (192, 96), "upscaled when small");
    }
}
