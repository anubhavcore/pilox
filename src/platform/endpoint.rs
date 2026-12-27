//! Audio endpoint wrappers (ARCHITECTURE §9.7, §9.8): the default render endpoint's volume with
//! its change callback, and device-change notifications. Built once and used by the Music view's
//! volume bar, the Controls slider and the volume HUD. Every object here lives on T2 (MTA); the
//! callbacks run on audio-service RPC threads and only hand a value to a `fn` sink, which posts
//! an `AppEvent` (docs/RULES.md §3). Registrations are undone on drop.

use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eConsole, eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

/// Master volume (0..=1) and mute of an endpoint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VolumeState {
    pub scalar: f32,
    pub muted: bool,
}

/// Sink for a render-volume change (called on an RPC thread).
pub type VolumeSink = fn(VolumeState);
/// Sink for "the set of audio devices or a default device changed" (called on an RPC thread).
pub type DeviceSink = fn();

pub fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: plain in-process COM activation on a thread with COM initialised (T2, MTA).
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    sink: VolumeSink,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if data.is_null() {
            return Ok(());
        }
        // SAFETY: the audio service passes a structure valid for the duration of this call.
        let d = unsafe { &*data };
        (self.sink)(VolumeState {
            scalar: d.fMasterVolume.clamp(0.0, 1.0),
            muted: d.bMuted.as_bool(),
        });
        Ok(())
    }
}

/// The default render endpoint's volume control with its registered callback.
pub struct RenderVolume {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl RenderVolume {
    pub fn open(en: &IMMDeviceEnumerator, sink: VolumeSink) -> Result<Self> {
        // SAFETY: COM calls on live objects owned by this thread; the callback object is kept
        // alive by `self` until it is unregistered in Drop.
        unsafe {
            let device = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let callback: IAudioEndpointVolumeCallback = VolumeCallback { sink }.into();
            volume.RegisterControlChangeNotify(&callback)?;
            Ok(Self { volume, callback })
        }
    }

    pub fn state(&self) -> Result<VolumeState> {
        // SAFETY: getters on a live endpoint volume object.
        unsafe {
            Ok(VolumeState {
                scalar: self.volume.GetMasterVolumeLevelScalar()?.clamp(0.0, 1.0),
                muted: self.volume.GetMute()?.as_bool(),
            })
        }
    }

    pub fn set_scalar(&self, v: f32) -> Result<()> {
        // SAFETY: setter on a live object; a null event context is allowed.
        unsafe {
            self.volume
                .SetMasterVolumeLevelScalar(v.clamp(0.0, 1.0), std::ptr::null())
        }
    }

    pub fn set_mute(&self, mute: bool) -> Result<()> {
        // SAFETY: setter on a live object; a null event context is allowed.
        unsafe { self.volume.SetMute(mute, std::ptr::null()) }
    }
}

impl Drop for RenderVolume {
    fn drop(&mut self) {
        // SAFETY: unregisters the callback registered in `open` on the same object.
        unsafe {
            let _ = self.volume.UnregisterControlChangeNotify(&self.callback);
        }
    }
}

#[implement(IMMNotificationClient)]
struct DeviceCallback {
    sink: DeviceSink,
}

impl IMMNotificationClient_Impl for DeviceCallback_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
        (self.sink)();
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
        (self.sink)();
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
        (self.sink)();
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, _flow: EDataFlow, role: ERole, _id: &PCWSTR) -> Result<()> {
        // One notification per role; the console role is the one Pilox follows.
        if role == eConsole {
            (self.sink)();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        // Property changes (names, formats, battery levels on some drivers) are frequent and
        // carry nothing Pilox shows from this callback.
        Ok(())
    }
}

/// IMMNotificationClient registration on an enumerator.
pub struct DeviceWatch {
    en: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl DeviceWatch {
    pub fn register(en: &IMMDeviceEnumerator, sink: DeviceSink) -> Result<Self> {
        let client: IMMNotificationClient = DeviceCallback { sink }.into();
        // SAFETY: the client object is kept alive by `self` until unregistered in Drop.
        unsafe { en.RegisterEndpointNotificationCallback(&client)? };
        Ok(Self {
            en: en.clone(),
            client,
        })
    }
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        // SAFETY: unregisters the client registered in `register` on the same enumerator.
        unsafe {
            let _ = self.en.UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}

/// An active render endpoint: its id (for `set_default_output`) and friendly name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub id: String,
    pub name: String,
}

/// Render endpoints listed at most (a hard cap: the list comes from the OS).
pub const MAX_OUTPUTS: usize = 16;

/// PKEY_Device_FriendlyName ({a45c254e-df1c-4efd-8020-67d146a850e0}, 14), declared here so no
/// extra feature is needed for one key.
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// The active render endpoints (at most `MAX_OUTPUTS`) and the index of the default one.
pub fn outputs(en: &IMMDeviceEnumerator) -> Result<(Vec<Output>, Option<usize>)> {
    use windows::Win32::Media::Audio::DEVICE_STATE_ACTIVE;
    use windows::Win32::System::Com::StructuredStorage::{
        PropVariantClear, PropVariantToStringAlloc,
    };
    use windows::Win32::System::Com::STGM_READ;
    // SAFETY: COM calls on live objects owned by this thread (T2, MTA); every string the
    // calls allocate is freed with CoTaskMemFree and the PROPVARIANT is cleared.
    unsafe {
        let all = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let n = (all.GetCount()? as usize).min(MAX_OUTPUTS);
        let default_id = en
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .and_then(|d| take_pwstr(d.GetId()?))
            .ok();
        let mut list = Vec::with_capacity(n);
        for i in 0..n {
            let d = all.Item(i as u32)?;
            let id = take_pwstr(d.GetId()?)?;
            let name = d
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| {
                    let mut v = store.GetValue(&FRIENDLY_NAME)?;
                    let s = PropVariantToStringAlloc(&v);
                    let _ = PropVariantClear(&mut v);
                    take_pwstr(s?)
                })
                .unwrap_or_default();
            list.push(Output { id, name });
        }
        let current = default_id.and_then(|d| list.iter().position(|o| o.id == d));
        Ok((list, current))
    }
}

/// PKEY_AudioEndpoint_FormFactor ({1da5d803-d492-4edd-8c23-e0c0ffee7f0e}, 0).
const FORM_FACTOR: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e),
    pid: 0,
};

/// Whether output `id` is worn: headphones or a headset (EndpointFormFactor 3 and 5).
pub fn is_worn(en: &IMMDeviceEnumerator, id: &str) -> bool {
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToUInt32};
    use windows::Win32::System::Com::STGM_READ;
    let wide = windows::core::HSTRING::from(id);
    // SAFETY: COM calls on live objects owned by this thread (T2, MTA); the PROPVARIANT is
    // cleared after its number is read.
    let form = unsafe {
        en.GetDevice(&wide)
            .and_then(|d| d.OpenPropertyStore(STGM_READ))
            .and_then(|store| {
                let mut v = store.GetValue(&FORM_FACTOR)?;
                let n = PropVariantToUInt32(&v);
                let _ = PropVariantClear(&mut v);
                n
            })
    };
    matches!(form, Ok(3 | 5))
}

/// What to call an output Windows names "Headphones (WH-1000XM5 Stereo)": the product, or the
/// kind when the brackets only hold the sound chip. Pure.
pub fn product(name: &str) -> String {
    let (kind, inner) = match name.split_once('(') {
        Some((k, r)) => (k.trim(), r.trim().strip_suffix(')').unwrap_or(r).trim()),
        None => (name.trim(), ""),
    };
    let mut p = inner;
    for tail in [" Hands-Free AG Audio", " Hands-Free", " Stereo"] {
        p = p.strip_suffix(tail).unwrap_or(p);
    }
    let chip = ["Audio", "Realtek", "High Definition", "Sound"];
    if p.is_empty() || chip.iter().any(|c| p.contains(c)) {
        kind.to_owned()
    } else {
        p.trim().to_owned()
    }
}

/// Copies a COM-allocated string and frees it.
///
/// # Safety
/// `p` is null or a string allocated with CoTaskMemAlloc that nothing else frees.
unsafe fn take_pwstr(p: windows::core::PWSTR) -> Result<String> {
    if p.is_null() {
        return Ok(String::new());
    }
    // SAFETY: the caller passes a live NUL-terminated string it owns.
    let s = unsafe { p.to_string() }.unwrap_or_default();
    // SAFETY: allocated by COM for the caller; freed once here.
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _)) };
    Ok(s)
}

/// The COM declaration lives in its own module: Windows' method names are kept verbatim.
#[allow(non_snake_case)]
mod policy {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::ERole;

    /// The undocumented-but-stable policy interface Windows' own sound settings use to change the
    /// default endpoint (as EarTrumpet and SoundSwitch do). Only `SetDefaultEndpoint` is called;
    /// the earlier slots are declared with opaque pointers to keep the vtable order.
    #[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: windows::core::IUnknown {
        fn GetMixFormat(
            &self,
            id: PCWSTR,
            format: *mut *mut core::ffi::c_void,
        ) -> windows::core::HRESULT;
        fn GetDeviceFormat(
            &self,
            id: PCWSTR,
            default: i32,
            format: *mut *mut core::ffi::c_void,
        ) -> windows::core::HRESULT;
        fn ResetDeviceFormat(&self, id: PCWSTR) -> windows::core::HRESULT;
        fn SetDeviceFormat(
            &self,
            id: PCWSTR,
            endpoint: *mut core::ffi::c_void,
            mix: *mut core::ffi::c_void,
        ) -> windows::core::HRESULT;
        fn GetProcessingPeriod(
            &self,
            id: PCWSTR,
            default: i32,
            def: *mut i64,
            min: *mut i64,
        ) -> windows::core::HRESULT;
        fn SetProcessingPeriod(&self, id: PCWSTR, period: *mut i64) -> windows::core::HRESULT;
        fn GetShareMode(&self, id: PCWSTR, mode: *mut core::ffi::c_void) -> windows::core::HRESULT;
        fn SetShareMode(&self, id: PCWSTR, mode: *mut core::ffi::c_void) -> windows::core::HRESULT;
        fn GetPropertyValue(
            &self,
            id: PCWSTR,
            fx: i32,
            key: *const PROPERTYKEY,
            value: *mut core::ffi::c_void,
        ) -> windows::core::HRESULT;
        fn SetPropertyValue(
            &self,
            id: PCWSTR,
            fx: i32,
            key: *const PROPERTYKEY,
            value: *mut core::ffi::c_void,
        ) -> windows::core::HRESULT;
        fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> windows::core::HRESULT;
        fn SetEndpointVisibility(&self, id: PCWSTR, visible: i32) -> windows::core::HRESULT;
    }

    /// CPolicyConfigClient.
    const POLICY_CONFIG_CLIENT: windows::core::GUID =
        windows::core::GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    /// Makes endpoint `id` the default output for every role (console, multimedia,
    /// communications). Runs on T2 (MTA).
    pub fn set_default_output(id: &str) -> windows::core::Result<()> {
        use windows::Win32::Media::Audio::{eCommunications, eMultimedia};
        let wide = windows::core::HSTRING::from(id);
        // SAFETY: in-process COM activation on a thread with COM initialised; `wide` outlives
        // every call that reads it.
        unsafe {
            let policy: IPolicyConfig = windows::Win32::System::Com::CoCreateInstance(
                &POLICY_CONFIG_CLIENT,
                None,
                windows::Win32::System::Com::CLSCTX_ALL,
            )?;
            for role in [
                windows::Win32::Media::Audio::eConsole,
                eMultimedia,
                eCommunications,
            ] {
                policy
                    .SetDefaultEndpoint(PCWSTR(wide.as_ptr()), role)
                    .ok()?;
            }
        }
        Ok(())
    }
}
pub use policy::set_default_output;

/// The output after `current` in `list`, wrapping; None when there is no other. Pure.
pub fn next_output(len: usize, current: Option<usize>) -> Option<usize> {
    match (len, current) {
        (0, _) => None,
        (1, Some(0)) => None,
        (n, Some(i)) => Some((i + 1) % n),
        (_, None) => Some(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outputs_are_called_by_their_product() {
        assert_eq!(product("Headphones (WH-1000XM5 Stereo)"), "WH-1000XM5");
        assert_eq!(
            product("Headset (Buds Pro Hands-Free AG Audio)"),
            "Buds Pro"
        );
        assert_eq!(product("Headphones (Realtek(R) Audio)"), "Headphones");
        assert_eq!(product("Headphones"), "Headphones");
        assert_eq!(
            product("Headphones (High Definition Audio Device)"),
            "Headphones"
        );
    }

    #[test]
    fn the_device_pill_cycles_through_the_outputs() {
        assert_eq!(next_output(0, None), None);
        assert_eq!(next_output(1, Some(0)), None, "nothing else to switch to");
        assert_eq!(next_output(1, None), Some(0));
        assert_eq!(next_output(3, Some(0)), Some(1));
        assert_eq!(next_output(3, Some(2)), Some(0));
        assert_eq!(next_output(2, None), Some(0));
    }
}
