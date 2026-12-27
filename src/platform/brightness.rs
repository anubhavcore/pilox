//! Display brightness (ARCHITECTURE §9.8). Internal panel: WMI `root\wmi` (`WmiMonitorBrightness`
//! to read, `WmiMonitorBrightnessEvent` to be told, `WmiMonitorBrightnessMethods` to set).
//! External monitor: DDC/CI through dxva2 (`GetMonitorBrightness` / `SetMonitorBrightness`; no
//! change events exist, so it is read when the Controls view opens). Everything here blocks and
//! runs on T2. The WMI event sink is reached through an unsecured-apartment stub, so no
//! process-wide COM security is needed; it only calls a `fn` sink (docs/RULES.md §3).

use windows::core::{implement, Interface, Ref, Result, BSTR, HRESULT, PCWSTR};
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Com::{
    CoCreateInstance, CoSetProxyBlanket, CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{
    VariantClear, VariantToUInt32, VARIANT, VT_BSTR, VT_I4, VT_UI1,
};
use windows::Win32::System::Wmi::{
    IUnsecuredApartment, IWbemClassObject, IWbemLocator, IWbemObjectSink, IWbemObjectSink_Impl,
    IWbemServices, UnsecuredApartment, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

/// Brightness in percent (0..=100).
pub type Level = u8;
pub type LevelSink = fn(Level);

/// Clamps and rounds a slider fraction to a brightness percentage. Pure.
pub fn level_for(fraction: f32) -> Level {
    if fraction.is_finite() {
        (fraction.clamp(0.0, 1.0) * 100.0).round() as Level
    } else {
        0
    }
}

/// Maps a DDC/CI reading onto 0..=100 (monitors report their own min and max). Pure.
pub fn ddc_percent(min: u32, cur: u32, max: u32) -> Level {
    if max <= min {
        return 0;
    }
    let c = cur.clamp(min, max);
    (((c - min) as f32 / (max - min) as f32) * 100.0).round() as Level
}

/// Inverse of `ddc_percent`. Pure.
pub fn ddc_value(min: u32, max: u32, level: Level) -> u32 {
    if max <= min {
        return min;
    }
    min + ((max - min) as f32 * f32::from(level.min(100)) / 100.0).round() as u32
}

fn bstr(s: &str) -> BSTR {
    BSTR::from(s)
}

/// The first object a WQL query returns.
fn first(svc: &IWbemServices, query: &str) -> Result<Option<IWbemClassObject>> {
    // SAFETY: COM calls on a live services proxy; the output array has one slot.
    unsafe {
        let en = svc.ExecQuery(
            &bstr("WQL"),
            &bstr(query),
            WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
            None,
        )?;
        let mut objs = [None];
        let mut n = 0u32;
        en.Next(WBEM_INFINITE, &mut objs, &mut n).ok()?;
        Ok(if n == 0 { None } else { objs[0].take() })
    }
}

fn get_u32(obj: &IWbemClassObject, name: PCWSTR) -> Result<u32> {
    let mut v = VARIANT::default();
    // SAFETY: the VARIANT is a live local, cleared after the conversion.
    unsafe {
        obj.Get(name, 0, &mut v, None, None)?;
        let r = VariantToUInt32(&v);
        let _ = VariantClear(&mut v);
        r
    }
}

fn put_uint(obj: &IWbemClassObject, name: PCWSTR, value: u32, byte: bool) -> Result<()> {
    let mut v = VARIANT::default();
    // SAFETY: writes the discriminant and the matching union member of a local VARIANT that
    // holds no resources, then hands it to Put by pointer.
    unsafe {
        let inner = &mut v.Anonymous.Anonymous;
        if byte {
            inner.vt = VT_UI1;
            inner.Anonymous.bVal = value.min(255) as u8;
        } else {
            // WMI carries CIM uint32 in a VT_I4 VARIANT; VT_UI4 is refused with
            // WBEM_E_TYPE_MISMATCH (0x80041005). That refusal was every "brightness not set"
            // in the owner's first test (Phase 9.1; `wmi_input` below proves the fix).
            inner.vt = VT_I4;
            inner.Anonymous.lVal = value.min(i32::MAX as u32) as i32;
        }
        obj.Put(name, 0, &v, 0)
    }
}

#[implement(IWbemObjectSink)]
struct EventSink {
    sink: LevelSink,
}

impl IWbemObjectSink_Impl for EventSink_Impl {
    fn Indicate(&self, count: i32, objects: *const Option<IWbemClassObject>) -> Result<()> {
        if objects.is_null() || count <= 0 {
            return Ok(());
        }
        // SAFETY: WMI passes `count` valid object slots for the duration of the call.
        let objs = unsafe { std::slice::from_raw_parts(objects, count as usize) };
        if let Some(Some(o)) = objs.last() {
            if let Ok(b) = get_u32(o, windows::core::w!("Brightness")) {
                (self.sink)(b.min(100) as Level);
            }
        }
        Ok(())
    }

    fn SetStatus(
        &self,
        _flags: i32,
        _result: HRESULT,
        _param: &BSTR,
        _object: Ref<IWbemClassObject>,
    ) -> Result<()> {
        Ok(())
    }
}

/// The internal panel's WMI brightness provider with its change subscription; the subscription
/// is cancelled on drop.
pub struct PanelBrightness {
    svc: IWbemServices,
    stub: Option<IWbemObjectSink>,
}

impl PanelBrightness {
    /// Connects to `root\wmi`; Ok(None) when the PC has no WMI-controllable panel (desktops).
    pub fn open(sink: LevelSink) -> Result<Option<Self>> {
        // SAFETY: COM activation and calls on live objects owned by T2 (MTA).
        let svc: IWbemServices = unsafe {
            let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let svc = loc.ConnectServer(
                &bstr("ROOT\\WMI"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )?;
            CoSetProxyBlanket(
                &svc,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            svc
        };
        let mut me = Self { svc, stub: None };
        if me.read().ok().flatten().is_none() {
            return Ok(None);
        }
        // SAFETY: the stub wraps our sink so WMI can call it without process-wide security;
        // it is cancelled in Drop before the services proxy is released.
        unsafe {
            let unsec: IUnsecuredApartment =
                CoCreateInstance(&UnsecuredApartment, None, CLSCTX_LOCAL_SERVER)?;
            let local: IWbemObjectSink = EventSink { sink }.into();
            let stub: IWbemObjectSink = unsec.CreateObjectStub(&local)?.cast()?;
            me.svc.ExecNotificationQueryAsync(
                &bstr("WQL"),
                &bstr("SELECT * FROM WmiMonitorBrightnessEvent"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &stub,
            )?;
            me.stub = Some(stub);
        }
        Ok(Some(me))
    }

    pub fn read(&self) -> Result<Option<Level>> {
        let Some(o) = first(
            &self.svc,
            "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active=TRUE",
        )?
        else {
            return Ok(None);
        };
        Ok(Some(
            get_u32(&o, windows::core::w!("CurrentBrightness"))?.min(100) as Level,
        ))
    }

    /// Prepares a slider drag's writes: the method instance's path and a spawned input object,
    /// built once so each write is one `Put` and one `ExecMethod`. Ok(None) without a panel.
    pub fn writer(&self) -> Result<Option<WmiWriter>> {
        let Some(inst) = first(
            &self.svc,
            "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active=TRUE",
        )?
        else {
            return Ok(None);
        };
        let mut path = VARIANT::default();
        // SAFETY: COM calls on live objects; `__PATH` is a VT_BSTR whose string is copied before
        // the VARIANT is cleared.
        unsafe {
            inst.Get(windows::core::w!("__PATH"), 0, &mut path, None, None)?;
            let inner = &path.Anonymous.Anonymous;
            let p = if inner.vt == VT_BSTR {
                BSTR::from_wide(&inner.Anonymous.bstrVal)
            } else {
                BSTR::new()
            };
            let _ = VariantClear(&mut path);
            if p.is_empty() {
                return Ok(None);
            }
            let mut class = None;
            self.svc.GetObject(
                &bstr("WmiMonitorBrightnessMethods"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut class),
                None,
            )?;
            let class = class.ok_or(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ))?;
            let mut input = None;
            class.GetMethod(
                windows::core::w!("WmiSetBrightness"),
                0,
                &mut input,
                std::ptr::null_mut(),
            )?;
            let input = input
                .ok_or(windows::core::Error::from(
                    windows::Win32::Foundation::E_FAIL,
                ))?
                .SpawnInstance(0)?;
            put_uint(&input, windows::core::w!("Timeout"), 1, false)?;
            Ok(Some(WmiWriter {
                path: p,
                input,
                method: bstr("WmiSetBrightness"),
            }))
        }
    }

    /// One brightness write through a prepared writer. Only ever called from the user's
    /// slider drag.
    pub fn write(&self, w: &WmiWriter, level: Level) -> Result<()> {
        put_uint(
            &w.input,
            windows::core::w!("Brightness"),
            u32::from(level),
            true,
        )?;
        // SAFETY: COM call on the live services proxy with objects the writer owns.
        unsafe {
            self.svc.ExecMethod(
                &w.path,
                &w.method,
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &w.input,
                None,
                None,
            )
        }
    }
}

/// A slider drag's warm WMI state: lives only while the drag does (T2).
pub struct WmiWriter {
    path: BSTR,
    input: IWbemClassObject,
    method: BSTR,
}

impl Drop for PanelBrightness {
    fn drop(&mut self) {
        if let Some(stub) = self.stub.take() {
            // SAFETY: cancels the subscription made with this stub on the same proxy.
            unsafe {
                let _ = self.svc.CancelAsyncCall(&stub);
            }
        }
    }
}

/// The primary monitor's physical monitors for DDC/CI; destroyed on drop.
struct Physical(Vec<PHYSICAL_MONITOR>);

impl Drop for Physical {
    fn drop(&mut self) {
        // SAFETY: the array came from GetPhysicalMonitorsFromHMONITOR and is destroyed once.
        unsafe {
            let _ = DestroyPhysicalMonitors(&self.0);
        }
    }
}

fn physical() -> Result<Physical> {
    // SAFETY: the monitor handle is a value; the array is sized by the count query.
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut n = 0u32;
        GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut n)?;
        let mut v = vec![PHYSICAL_MONITOR::default(); n.min(4) as usize];
        if !v.is_empty() {
            GetPhysicalMonitorsFromHMONITOR(hmon, &mut v)?;
        }
        Ok(Physical(v))
    }
}

/// DDC/CI brightness of the primary monitor (slow: tens of ms). None when unsupported.
pub fn ddc_read() -> Option<Level> {
    let p = physical().ok()?;
    let m = p.0.first()?;
    let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
    // SAFETY: the physical monitor handle is live until `p` drops.
    let ok = unsafe { GetMonitorBrightness(m.hPhysicalMonitor, &mut min, &mut cur, &mut max) };
    (ok != 0).then(|| ddc_percent(min, cur, max))
}

/// A slider drag's warm DDC/CI state: the primary monitor's physical handles and its range,
/// enumerated once per drag (T2).
pub struct DdcWriter {
    monitors: Physical,
    min: u32,
    max: u32,
}

impl DdcWriter {
    /// None when the primary monitor does not answer DDC/CI.
    pub fn open() -> Option<Self> {
        let monitors = physical().ok()?;
        let m = monitors.0.first()?;
        let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
        // SAFETY: the physical monitor handle is live until `monitors` drops.
        let ok = unsafe { GetMonitorBrightness(m.hPhysicalMonitor, &mut min, &mut cur, &mut max) };
        (ok != 0).then_some(Self { monitors, min, max })
    }

    /// One write. Only ever called from the user's slider drag.
    pub fn write(&self, level: Level) -> bool {
        let Some(m) = self.monitors.0.first() else {
            return false;
        };
        // SAFETY: the physical monitor handle is live while `self` is.
        unsafe {
            SetMonitorBrightness(m.hPhysicalMonitor, ddc_value(self.min, self.max, level)) != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds WmiSetBrightness's input exactly as `writer` does, without executing it (the
    /// owner's brightness is never changed by a test). `cargo test -- --ignored wmi_input`.
    #[test]
    #[ignore]
    fn wmi_input() {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        fn noop(_: Level) {}
        let p = PanelBrightness::open(noop).unwrap().expect("panel");
        let mut class = None;
        unsafe {
            p.svc
                .GetObject(
                    &bstr("WmiMonitorBrightnessMethods"),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None,
                    Some(&mut class),
                    None,
                )
                .unwrap();
            let mut input = None;
            class
                .unwrap()
                .GetMethod(
                    windows::core::w!("WmiSetBrightness"),
                    0,
                    &mut input,
                    std::ptr::null_mut(),
                )
                .unwrap();
            let input = input.unwrap().SpawnInstance(0).unwrap();
            let t = put_uint(&input, windows::core::w!("Timeout"), 1, false);
            let b = put_uint(&input, windows::core::w!("Brightness"), 50, true);
            println!("timeout put: {t:?}  brightness put: {b:?}");
            t.unwrap();
            b.unwrap();
        }
    }

    #[test]
    fn slider_fraction_to_percent() {
        assert_eq!(level_for(0.0), 0);
        assert_eq!(level_for(0.426), 43);
        assert_eq!(level_for(1.7), 100);
        assert_eq!(level_for(f32::NAN), 0);
    }

    #[test]
    fn ddc_ranges_map_both_ways() {
        assert_eq!(ddc_percent(0, 50, 100), 50);
        assert_eq!(ddc_percent(10, 10, 60), 0);
        assert_eq!(ddc_percent(10, 60, 60), 100);
        assert_eq!(ddc_percent(10, 99, 60), 100, "clamped");
        assert_eq!(ddc_percent(5, 5, 5), 0, "degenerate range");
        assert_eq!(ddc_value(10, 60, 50), 35);
        assert_eq!(ddc_value(0, 100, 250), 100);
        for l in [0, 13, 50, 99, 100] {
            assert_eq!(ddc_percent(0, ddc_value(0, 255, l), 255), l);
        }
    }
}
