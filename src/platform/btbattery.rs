//! Bluetooth headset battery (ARCHITECTURE §9.8): `DEVPKEY_Bluetooth_Battery` on present devices
//! through SetupAPI. Read on T2 when an audio device changes and when the Controls view opens;
//! never on a timer.

use windows::core::GUID;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDevicePropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA,
};
use windows::Win32::Devices::Properties::{DEVPROPTYPE, DEVPROP_TYPE_BYTE};
use windows::Win32::Foundation::DEVPROPKEY;

/// {104EA319-6EE2-4701-BD47-8DDBF425BBE5}, 2 (devpkey.h).
const DEVPKEY_BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};
/// Devices inspected at most (a PC lists a few hundred).
const MAX_DEVICES: u32 = 4096;

struct DevInfo(HDEVINFO);

impl Drop for DevInfo {
    fn drop(&mut self) {
        // SAFETY: the list came from SetupDiGetClassDevsW and is destroyed once.
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

/// DEVPKEY_NAME: what Device Manager calls the device.
const DEVPKEY_NAME: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
    pid: 10,
};

/// The lowest battery level (percent) among present Bluetooth devices that report one; None
/// when no device does.
pub fn lowest() -> Option<u8> {
    level(None)
}

/// The battery level of the device whose name contains `name`.
pub fn named(name: &str) -> Option<u8> {
    level(Some(name))
}

/// The lowest level among the devices that match.
fn level(name: Option<&str>) -> Option<u8> {
    // SAFETY: SetupAPI calls on a device list owned by `DevInfo`; the property buffer is one
    // byte, the size the BYTE property type needs.
    unsafe {
        let list =
            DevInfo(SetupDiGetClassDevsW(None, None, None, DIGCF_PRESENT | DIGCF_ALLCLASSES).ok()?);
        let mut lowest: Option<u8> = None;
        for i in 0..MAX_DEVICES {
            let mut dev = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInfo(list.0, i, &mut dev).is_err() {
                break;
            }
            let mut ty = DEVPROPTYPE::default();
            let mut buf = [0u8; 1];
            let got = SetupDiGetDevicePropertyW(
                list.0,
                &dev,
                &DEVPKEY_BLUETOOTH_BATTERY,
                &mut ty,
                Some(&mut buf),
                None,
                0,
            );
            let ok = got.is_ok() && ty == DEVPROP_TYPE_BYTE && buf[0] <= 100;
            if ok && name.is_none_or(|n| device_name(&list, &dev).contains(n)) {
                lowest = Some(lowest.map_or(buf[0], |l| l.min(buf[0])));
            }
        }
        lowest
    }
}

fn device_name(list: &DevInfo, dev: &SP_DEVINFO_DATA) -> String {
    let mut ty = DEVPROPTYPE::default();
    let mut buf = [0u8; 256];
    // SAFETY: a query on a live device list into a local whose size the slice carries.
    let got = unsafe {
        SetupDiGetDevicePropertyW(list.0, dev, &DEVPKEY_NAME, &mut ty, Some(&mut buf), None, 0)
    };
    if got.is_err() {
        return String::new();
    }
    let wide: Vec<u16> = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16_lossy(&wide)
}
