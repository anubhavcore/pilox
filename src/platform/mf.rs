//! Media Foundation's functions, looked up when a recording or a video wallpaper first needs
//! them. Windows N editions come without these libraries (their owners add the Media Feature
//! Pack), and one missing import would keep the whole program from starting. The names and
//! results are those of the windows crate.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::core::{s, w, Interface, Result, Type, BOOL, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_MOD_NOT_FOUND;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSinkWriter,
};

use super::lookup::{find, library};

type Out = *mut *mut c_void;

/// The functions used, with their Windows signatures. The libraries stay loaded: Media
/// Foundation's own threads outlive a session.
struct Table {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    attributes: unsafe extern "system" fn(Out, u32) -> HRESULT,
    device_manager: unsafe extern "system" fn(*mut u32, Out) -> HRESULT,
    surface_buffer: unsafe extern "system" fn(*const GUID, *mut c_void, u32, BOOL, Out) -> HRESULT,
    buffer_wrapper: unsafe extern "system" fn(*mut c_void, u32, u32, Out) -> HRESULT,
    media_type: unsafe extern "system" fn(Out) -> HRESULT,
    memory_buffer: unsafe extern "system" fn(u32, Out) -> HRESULT,
    sample: unsafe extern "system" fn(Out) -> HRESULT,
    sink_writer: unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, Out) -> HRESULT,
}

/// What every call answers on a PC without the libraries.
pub const MISSING: HRESULT = ERROR_MOD_NOT_FOUND.to_hresult();
/// What the user reads then.
pub const MISSING_TEXT: &str = "Needs Windows\u{2019} Media Feature Pack";

fn table() -> Result<&'static Table> {
    static TABLE: OnceLock<Option<Table>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let (plat, rw) = (library(w!("mfplat.dll"))?, library(w!("mfreadwrite.dll"))?);
            // SAFETY: the field types above are the documented signatures of these exports.
            unsafe {
                Some(Table {
                    startup: find(plat, s!("MFStartup"))?,
                    shutdown: find(plat, s!("MFShutdown"))?,
                    attributes: find(plat, s!("MFCreateAttributes"))?,
                    device_manager: find(plat, s!("MFCreateDXGIDeviceManager"))?,
                    surface_buffer: find(plat, s!("MFCreateDXGISurfaceBuffer"))?,
                    buffer_wrapper: find(plat, s!("MFCreateMediaBufferWrapper"))?,
                    media_type: find(plat, s!("MFCreateMediaType"))?,
                    memory_buffer: find(plat, s!("MFCreateMemoryBuffer"))?,
                    sample: find(plat, s!("MFCreateSample"))?,
                    sink_writer: find(rw, s!("MFCreateSinkWriterFromURL"))?,
                })
            }
        })
        .as_ref()
        .ok_or_else(|| MISSING.into())
}

/// Runs a creating call and takes over the object it hands out.
fn made<T: Type<T, Abi = *mut c_void>>(call: impl FnOnce(Out) -> HRESULT) -> Result<T> {
    let mut p = std::ptr::null_mut();
    call(&mut p).ok()?;
    // SAFETY: the call succeeded, so `p` is an owned interface of the type it documents (null
    // becomes an error).
    unsafe { T::from_abi(p) }
}

#[allow(non_snake_case)]
pub fn MFStartup(version: u32, flags: u32) -> Result<()> {
    // SAFETY: plain values.
    unsafe { (table()?.startup)(version, flags) }.ok()
}

#[allow(non_snake_case)]
pub fn MFShutdown() -> Result<()> {
    // SAFETY: balances a successful MFStartup (the callers' guards see to it).
    unsafe { (table()?.shutdown)() }.ok()
}

#[allow(non_snake_case)]
pub fn MFCreateAttributes(size: u32) -> Result<IMFAttributes> {
    let t = table()?;
    // SAFETY: a live out-pointer.
    made(|out| unsafe { (t.attributes)(out, size) })
}

/// The manager and its reset token.
#[allow(non_snake_case)]
pub fn MFCreateDXGIDeviceManager() -> Result<(IMFDXGIDeviceManager, u32)> {
    let t = table()?;
    let mut token = 0u32;
    // SAFETY: live out-pointers.
    let manager = made(|out| unsafe { (t.device_manager)(&mut token, out) })?;
    Ok((manager, token))
}

/// A buffer over `surface`'s first subresource; `S` is the interface it is known by.
#[allow(non_snake_case)]
pub fn MFCreateDXGISurfaceBuffer<S: Interface>(surface: &S) -> Result<IMFMediaBuffer> {
    let t = table()?;
    // SAFETY: a live surface and its own interface id; the buffer takes its own reference.
    made(|out| unsafe { (t.surface_buffer)(&S::IID, surface.as_raw(), 0, BOOL(0), out) })
}

#[allow(non_snake_case)]
pub fn MFCreateMediaBufferWrapper(
    buffer: &IMFMediaBuffer,
    offset: u32,
    len: u32,
) -> Result<IMFMediaBuffer> {
    let t = table()?;
    // SAFETY: a live buffer; the wrapper takes its own reference.
    made(|out| unsafe { (t.buffer_wrapper)(buffer.as_raw(), offset, len, out) })
}

#[allow(non_snake_case)]
pub fn MFCreateMediaType() -> Result<IMFMediaType> {
    let t = table()?;
    // SAFETY: a live out-pointer.
    made(|out| unsafe { (t.media_type)(out) })
}

#[allow(non_snake_case)]
pub fn MFCreateMemoryBuffer(len: u32) -> Result<IMFMediaBuffer> {
    let t = table()?;
    // SAFETY: a live out-pointer.
    made(|out| unsafe { (t.memory_buffer)(len, out) })
}

#[allow(non_snake_case)]
pub fn MFCreateSample() -> Result<IMFSample> {
    let t = table()?;
    // SAFETY: a live out-pointer.
    made(|out| unsafe { (t.sample)(out) })
}

/// A writer to the file `url`.
#[allow(non_snake_case)]
pub fn MFCreateSinkWriterFromURL(url: &HSTRING, attrs: &IMFAttributes) -> Result<IMFSinkWriter> {
    let t = table()?;
    let name = PCWSTR(url.as_ptr());
    // SAFETY: the name and the attributes live for the call; no byte stream is given.
    made(|out| unsafe { (t.sink_writer)(name, std::ptr::null_mut(), attrs.as_raw(), out) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::MediaFoundation::{MFSTARTUP_LITE, MF_VERSION};

    #[test]
    fn the_functions_answer_or_say_what_is_missing() {
        // A build machine may be an N edition itself: then every call refuses the same way.
        match MFStartup(MF_VERSION, MFSTARTUP_LITE) {
            Ok(()) => {
                let buffer = MFCreateMemoryBuffer(64).expect("buffer");
                // SAFETY: within the length it was made with; a wrapper covers used bytes only.
                unsafe { buffer.SetCurrentLength(64) }.expect("length");
                let part = MFCreateMediaBufferWrapper(&buffer, 0, 16).expect("wrapper");
                // SAFETY: a query on a live buffer.
                assert_eq!(unsafe { part.GetMaxLength() }.expect("length"), 16);
                MFCreateMediaType().expect("type");
                MFCreateSample().expect("sample");
                MFCreateAttributes(1).expect("attributes");
                MFCreateDXGIDeviceManager().expect("manager");
                drop((buffer, part));
                MFShutdown().expect("shutdown");
            }
            Err(e) => assert_eq!(e.code(), MISSING),
        }
        assert_eq!(MISSING.0 as u32, 0x8007_007E);
    }
}
