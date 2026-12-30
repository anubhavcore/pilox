//! System conditions that change how the island renders (ARCHITECTURE §8.1 fallback, UI_SPEC
//! §5 reduced motion), the power-setting registration that reports battery saver changes, and
//! the foreground hook that re-asserts topmost (ARCHITECTURE §5.2). All event-driven. Also the
//! readings Pilox Remote's System tab shows (Remote Phase 5B) and the display and lock events
//! its screen time counts from.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::w;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
    HPOWERNOTIFY, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
};
use windows::Win32::System::SystemServices::{
    GUID_CONSOLE_DISPLAY_STATE, GUID_POWER_SAVING_STATUS,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_QUIET_TIME};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SystemParametersInfoW, DEVICE_NOTIFY_WINDOW_HANDLE, EVENT_SYSTEM_FOREGROUND,
    SM_REMOTESESSION, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINEVENT_OUTOFCONTEXT,
};

use super::window::{post_message, Window};

/// Snapshot of the conditions, re-read on WM_SETTINGCHANGE, power and display changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemState {
    pub transparency: bool,
    pub battery_saver: bool,
    pub remote: bool,
    pub animations: bool,
    /// Windows High Contrast: the glass edge becomes a solid rim (Step 7e).
    pub high_contrast: bool,
    /// Windows lets a window show what is behind it (Windows 11).
    pub backdrop: bool,
}

impl SystemState {
    /// Glass recipes need every condition; otherwise the body is a solid tint.
    pub fn glass_allowed(&self) -> bool {
        self.backdrop && self.transparency && !self.battery_saver && !self.remote
    }

    /// Short reason shown in the Settings view.
    pub fn glass_label(&self) -> &'static str {
        if !self.backdrop {
            "Solid (glass needs Windows 11)"
        } else if self.remote {
            "Solid (remote session)"
        } else if self.battery_saver {
            "Solid (battery saver)"
        } else if !self.transparency {
            "Solid (transparency off)"
        } else {
            "On"
        }
    }
}

pub fn query() -> SystemState {
    SystemState {
        transparency: transparency_enabled(),
        battery_saver: battery_saver_on(),
        remote: remote_session(),
        animations: animations_enabled(),
        high_contrast: high_contrast_on(),
        backdrop: super::window::host_backdrop(),
    }
}

fn high_contrast_on() -> bool {
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: SPI_GETHIGHCONTRAST fills the live, correctly sized local (cbSize set); the
    // scheme name pointer it may write points into system memory we never dereference.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some(&mut hc as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    ok && hc.dwFlags.contains(HCF_HIGHCONTRASTON)
}

fn transparency_enabled() -> bool {
    let mut value = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: out-pointers are live locals of the advertised size; the strings are static.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    // A missing value means the Windows default, which is on.
    r.is_err() || value != 0
}

fn battery_saver_on() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: out-pointer is a live local.
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.SystemStatusFlag == 1
}

fn remote_session() -> bool {
    // SAFETY: plain metric query.
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

fn animations_enabled() -> bool {
    let mut on = windows::core::BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL into the live local.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    !ok || on.as_bool()
}

/// Battery-saver change notifications to the proxy window (WM_POWERBROADCAST /
/// PBT_POWERSETTINGCHANGE); unregistered on drop.
pub struct PowerNotify(HPOWERNOTIFY);

impl PowerNotify {
    pub fn register(window: &Window) -> windows::core::Result<Self> {
        Self::setting(window, &GUID_POWER_SAVING_STATUS)
    }

    /// The console display's state (on, off, dimmed) for screen time; Windows reports the
    /// current state at once.
    pub fn display(window: &Window) -> windows::core::Result<Self> {
        Self::setting(window, &GUID_CONSOLE_DISPLAY_STATE)
    }

    fn setting(window: &Window, guid: &windows::core::GUID) -> windows::core::Result<Self> {
        // SAFETY: live window owned by T0; the GUID outlives the call.
        let h = unsafe {
            RegisterPowerSettingNotification(
                HANDLE(window.hwnd().0),
                guid,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )?
        };
        Ok(Self(h))
    }
}

/// A PBT_POWERSETTINGCHANGE's display state: Some(on) for GUID_CONSOLE_DISPLAY_STATE (dimmed
/// counts as on), None for any other setting or a null pointer.
pub fn display_state(lparam: isize) -> Option<bool> {
    use windows::Win32::System::Power::POWERBROADCAST_SETTING;
    let p = lparam as *const POWERBROADCAST_SETTING;
    if p.is_null() {
        return None;
    }
    // SAFETY: for PBT_POWERSETTINGCHANGE lParam points at a POWERBROADCAST_SETTING that lives
    // for the duration of the message; Data holds DataLength bytes (4 for this setting).
    unsafe {
        if (*p).PowerSetting != GUID_CONSOLE_DISPLAY_STATE || (*p).DataLength < 4 {
            return None;
        }
        let data = std::ptr::addr_of!((*p).Data) as *const u8;
        let v = u32::from_le_bytes([*data, *data.add(1), *data.add(2), *data.add(3)]);
        Some(v != 0)
    }
}

/// Session lock and unlock messages (WM_WTSSESSION_CHANGE) to the proxy window, for screen
/// time; unregistered on drop.
pub struct SessionNotify(HWND);

impl SessionNotify {
    pub fn register(window: &Window) -> windows::core::Result<Self> {
        use windows::Win32::System::RemoteDesktop::{
            WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
        };
        let hwnd = window.hwnd();
        // SAFETY: live window owned by T0, which outlives this value.
        unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION)? };
        Ok(Self(hwnd))
    }
}

impl Drop for SessionNotify {
    fn drop(&mut self) {
        use windows::Win32::System::RemoteDesktop::WTSUnRegisterSessionNotification;
        // SAFETY: undoes this value's registration on the same window, exactly once.
        unsafe {
            let _ = WTSUnRegisterSessionNotification(self.0);
        }
    }
}

/// The processor's idle, kernel and user times so far (GetSystemTimes).
pub fn cpu_times() -> Option<crate::modules::deck::system::CpuTimes> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let (mut i, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: three live out-pointers.
    unsafe { GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)) }.ok()?;
    let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    Some(crate::modules::deck::system::CpuTimes {
        idle: t(i),
        kernel: t(k),
        user: t(u),
    })
}

/// Threads on the PC (GetPerformanceInfo). Called on the sampler's reader thread, never T0:
/// Windows walks every process to count them.
pub fn thread_count() -> Option<u32> {
    use windows::Win32::System::ProcessStatus::{K32GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let mut p = PERFORMANCE_INFORMATION {
        cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    // SAFETY: live out-pointer of the size given.
    unsafe { K32GetPerformanceInfo(&mut p, p.cb) }
        .as_bool()
        .then_some(p.ThreadCount)
}

/// The GPU the System tab names (short name, dedicated memory in bytes) and the installed RAM,
/// read once a run on T2. The GPU is the hardware adapter with the most dedicated memory (the
/// discrete one on a hybrid laptop).
pub fn gpu_and_ram() -> (Option<(String, u64)>, Option<u64>) {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    /// Adapters looked at: capped (a PC has one to three, plus the basic render driver).
    const MAX_ADAPTERS: u32 = 16;
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: live out-pointer with its length set.
    let ram = unsafe { GlobalMemoryStatusEx(&mut m) }
        .is_ok()
        .then_some(m.ullTotalPhys)
        .filter(|&b| b > 0);
    let mut best: Option<(String, u64)> = None;
    // SAFETY: plain factory creation; COM objects are released when they drop.
    if let Ok(f) = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        for i in 0..MAX_ADAPTERS {
            // SAFETY: `f` is live; an index past the last adapter returns an error.
            let Ok(a) = (unsafe { f.EnumAdapters1(i) }) else {
                break;
            };
            // SAFETY: `a` is live.
            let Ok(d) = (unsafe { a.GetDesc1() }) else {
                continue;
            };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let len = d
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(d.Description.len());
            let Some(name) = crate::modules::deck::system::gpu_short(&String::from_utf16_lossy(
                &d.Description[..len],
            )) else {
                continue;
            };
            let vram = d.DedicatedVideoMemory as u64;
            if best.as_ref().is_none_or(|b| vram > b.1) {
                best = Some((name, vram));
            }
        }
    }
    (best, ram)
}

impl Drop for PowerNotify {
    fn drop(&mut self) {
        // SAFETY: unregisters the handle this value registered, exactly once.
        unsafe {
            let _ = UnregisterPowerSettingNotification(self.0);
        }
    }
}

/// Where the foreground hook posts its message; 0 when no hook is installed.
static FOREGROUND_TARGET: AtomicIsize = AtomicIsize::new(0);
static FOREGROUND_MSG: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    // Runs on T0 from inside a message retrieval call; it must not touch app state, so it only
    // posts a message that the window procedure handles later.
    let target = FOREGROUND_TARGET.load(Ordering::Acquire);
    let msg = FOREGROUND_MSG.load(Ordering::Acquire) as u32;
    post_message(target, msg, 0, 0);
}

/// EVENT_SYSTEM_FOREGROUND hook (out of context, no polling); unhooked on drop.
pub struct ForegroundHook(HWINEVENTHOOK);

impl ForegroundHook {
    /// `msg` is posted to `window` whenever another window becomes foreground. Pilox's own doing
    /// is not left out: Windows counts an app that a click on the dock brought forward as that.
    pub fn install(window: &Window, msg: u32) -> Option<Self> {
        FOREGROUND_TARGET.store(window.raw(), Ordering::Release);
        FOREGROUND_MSG.store(msg as isize, Ordering::Release);
        // SAFETY: out-of-context hook delivered on this thread's message loop; the callback is
        // a plain function that only posts.
        let h = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if h.is_invalid() {
            FOREGROUND_TARGET.store(0, Ordering::Release);
            return None;
        }
        Some(Self(h))
    }
}

impl Drop for ForegroundHook {
    fn drop(&mut self) {
        // SAFETY: removes the hook this value installed, exactly once.
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
        FOREGROUND_TARGET.store(0, Ordering::Release);
    }
}

/// Milliseconds since the last key or pointer input anywhere in the session.
pub fn idle_ms() -> u32 {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut i = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: a plain query into a local of the size it names.
    unsafe {
        if GetLastInputInfo(&mut i).as_bool() {
            GetTickCount().wrapping_sub(i.dwTime)
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(transparency: bool, battery_saver: bool, remote: bool) -> SystemState {
        SystemState {
            transparency,
            battery_saver,
            remote,
            animations: true,
            high_contrast: false,
            backdrop: true,
        }
    }

    #[test]
    fn glass_needs_every_condition() {
        assert!(s(true, false, false).glass_allowed());
        assert!(!s(false, false, false).glass_allowed());
        assert!(!s(true, true, false).glass_allowed());
        assert!(!s(true, false, true).glass_allowed());
        assert_eq!(s(true, false, false).glass_label(), "On");
        assert_eq!(s(true, true, true).glass_label(), "Solid (remote session)");
        assert_eq!(s(false, true, false).glass_label(), "Solid (battery saver)");
        assert_eq!(
            s(false, false, false).glass_label(),
            "Solid (transparency off)"
        );
        let old = SystemState {
            backdrop: false,
            ..s(true, false, false)
        };
        assert!(!old.glass_allowed());
        assert_eq!(old.glass_label(), "Solid (glass needs Windows 11)");
    }
}

/// Night Light state from the CloudStore blob Windows keeps for it (ARCHITECTURE §10: no public
/// API, so this is a read-only mirror). None when the blob is missing or not understood.
pub fn night_light() -> Option<bool> {
    let mut buf = [0u8; 256];
    let mut size = buf.len() as u32;
    // SAFETY: the buffer and its size are live locals; the strings are static.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current\\default$windows.data.bluelightreduction.bluelightreductionstate\\windows.data.bluelightreduction.bluelightreductionstate"),
            w!("Data"),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if r.is_err() {
        return None;
    }
    night_light_from_blob(&buf[..(size as usize).min(buf.len())])
}

/// Decodes the blue-light-reduction state blob: byte 18 is 0x15 while Night Light is on and
/// 0x13 while it is off (observed format; anything else is "unknown"). Pure.
pub fn night_light_from_blob(data: &[u8]) -> Option<bool> {
    match data.get(18) {
        Some(0x15) => Some(true),
        Some(0x13) => Some(false),
        _ => None,
    }
}

/// Focus (quiet hours / do not disturb) as the shell reports it.
pub fn focus_on() -> Option<bool> {
    // SAFETY: plain query with an out-value.
    let state = unsafe { SHQueryUserNotificationState() }.ok()?;
    Some(state == QUNS_QUIET_TIME)
}

// MessageBeep lives in a feature module Pilox does not otherwise need.
#[link(name = "user32", kind = "raw-dylib")]
extern "system" {
    fn MessageBeep(kind: u32) -> i32;
}

/// The default system sound, asynchronous (Focus complete, only when the owner turned it on).
pub fn beep() -> bool {
    // SAFETY: MB_OK (0) is a valid sound type; the call reads no memory of ours.
    unsafe { MessageBeep(0) != 0 }
}

/// The system battery as Windows reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    /// On the charger (the AC line is online).
    pub ac: bool,
    /// Taking charge now (Windows clears it when full or held by a charge limit).
    pub charging: bool,
    /// Windows' estimate of the time left on battery, s; None on the charger and while it
    /// is still estimating.
    pub secs_left: Option<u32>,
}

impl Battery {
    /// (percent, on the charger): what the controls and the companion read.
    pub fn level(self) -> (u8, bool) {
        (self.percent, self.ac)
    }
}

/// The system battery; None on a PC without one.
pub fn battery() -> Option<Battery> {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: out-pointer is a live local.
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    // 128 = no system battery, 255 = unknown status.
    if s.BatteryFlag & 128 != 0 || s.BatteryFlag == 255 || s.BatteryLifePercent > 100 {
        return None;
    }
    Some(Battery {
        percent: s.BatteryLifePercent,
        ac: s.ACLineStatus == 1,
        // 8 = charging.
        charging: s.BatteryFlag & 8 != 0,
        // u32::MAX = unknown.
        secs_left: (s.BatteryLifeTime != u32::MAX).then_some(s.BatteryLifeTime),
    })
}

#[cfg(test)]
mod night_light_tests {
    use super::*;

    #[test]
    fn blob_byte_18_carries_the_state() {
        let mut on = vec![0u8; 43];
        on[18] = 0x15;
        assert_eq!(night_light_from_blob(&on), Some(true));
        let mut off = vec![0u8; 41];
        off[18] = 0x13;
        assert_eq!(night_light_from_blob(&off), Some(false));
        assert_eq!(night_light_from_blob(&[0u8; 10]), None);
        assert_eq!(night_light_from_blob(&[0u8; 30]), None);
    }
}

const NIGHT_LIGHT_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current\\default$windows.data.bluelightreduction.bluelightreductionstate\\windows.data.bluelightreduction.bluelightreductionstate");

/// The blob with Night Light switched to `on`, or None when its layout is not the one observed
/// (undocumented format, verified on this machine for Step 2). Layout: `43 42 01 00` header;
/// bytes 8..10 `2A 06` then a 5-byte varint of unix seconds (10..15) that the shell compares,
/// so it must change on every write; `2A 2B 0E`; byte 18 the inner record's length (0x13 off,
/// 0x15 on); the inner record starts with its own `43 42 01 00` and, while on, carries `10 00`
/// at 23; three trailing zero bytes. Pure.
pub fn night_light_patch(blob: &[u8], on: bool, now_secs: u64) -> Option<Vec<u8>> {
    const HEADER: [u8; 4] = [0x43, 0x42, 0x01, 0x00];
    let cur = match *blob.get(18)? {
        0x15 => true,
        0x13 => false,
        _ => return None,
    };
    let shape_ok = blob.len() == 22 + usize::from(blob[18])
        && blob[0..4] == HEADER
        && blob[8..10] == [0x2A, 0x06]
        && blob[10..14].iter().all(|b| b & 0x80 != 0)
        && blob[14] & 0x80 == 0
        && blob[15..18] == [0x2A, 0x2B, 0x0E]
        && blob[19..23] == HEADER
        && if cur {
            blob[23..25] == [0x10, 0x00] && blob[25] == 0xD0
        } else {
            blob[23] == 0xD0
        }
        && blob[blob.len() - 3..] == [0, 0, 0];
    if !shape_ok {
        return None;
    }
    let old = blob[10..15]
        .iter()
        .enumerate()
        .fold(0u64, |acc, (i, b)| acc | (u64::from(b & 0x7F) << (7 * i)));
    let ts = now_secs.max(old + 1);
    if !(1u64 << 28..1u64 << 35).contains(&ts) {
        return None;
    }
    let mut out = blob.to_vec();
    for i in 0..5 {
        let part = ((ts >> (7 * i)) & 0x7F) as u8;
        out[10 + i] = if i < 4 { part | 0x80 } else { part };
    }
    match (cur, on) {
        (false, true) => {
            out[18] = 0x15;
            out.splice(23..23, [0x10, 0x00]);
        }
        (true, false) => {
            out[18] = 0x13;
            out.drain(23..25);
        }
        _ => {}
    }
    Some(out)
}

fn night_light_blob() -> Option<Vec<u8>> {
    let mut buf = [0u8; 256];
    let mut size = buf.len() as u32;
    // SAFETY: the buffer and its size are live locals; the strings are static.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            NIGHT_LIGHT_KEY,
            w!("Data"),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    Some(buf[..(size as usize).min(buf.len())].to_vec())
}

/// Why Night Light could not be switched directly (the caller opens its Settings page).
#[derive(Debug)]
pub enum NightLightError {
    Private,
    Unreadable,
    Unrecognised,
    Write(u32),
}

/// Switches Night Light by rewriting its CloudStore blob (undocumented; T2 only).
pub fn set_night_light(on: bool) -> Result<(), NightLightError> {
    if super::package::packaged() {
        // The Store version writes into a private copy of the registry.
        return Err(NightLightError::Private);
    }
    let blob = night_light_blob().ok_or(NightLightError::Unreadable)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let patched = night_light_patch(&blob, on, now).ok_or(NightLightError::Unrecognised)?;
    // SAFETY: the data pointer and length describe the live `patched` vector; strings are static.
    let r = unsafe {
        windows::Win32::System::Registry::RegSetKeyValueW(
            HKEY_CURRENT_USER,
            NIGHT_LIGHT_KEY,
            w!("Data"),
            windows::Win32::System::Registry::REG_BINARY.0,
            Some(patched.as_ptr() as *const core::ffi::c_void),
            patched.len() as u32,
        )
    };
    if r.is_err() {
        return Err(NightLightError::Write(r.0));
    }
    Ok(())
}

#[cfg(test)]
mod night_light_patch_tests {
    use super::*;

    /// The off blob's layout as read on the owner's PC (timestamps replaced).
    fn off() -> Vec<u8> {
        let mut b = vec![
            0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06, 0x80, 0x80, 0x80, 0x80,
            0x06, 0x2A, 0x2B, 0x0E, 0x13, 0x43, 0x42, 0x01, 0x00, 0xD0, 0x0A, 0x02, 0xC6, 0x14,
        ];
        b.extend_from_slice(&[0x81; 8]);
        b.extend_from_slice(&[0x01, 0x00, 0x00, 0x00, 0x00]);
        b
    }

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn off_to_on_and_back() {
        let o = off();
        assert_eq!(o.len(), 41);
        assert_eq!(night_light_from_blob(&o), Some(false));
        let on = night_light_patch(&o, true, NOW).expect("on");
        assert_eq!(on.len(), 43);
        assert_eq!(night_light_from_blob(&on), Some(true));
        assert_eq!(on[23..25], [0x10, 0x00]);
        assert_ne!(on[10..15], o[10..15], "timestamp rewritten");
        let back = night_light_patch(&on, false, NOW + 5).expect("off");
        assert_eq!(back.len(), 41);
        assert_eq!(night_light_from_blob(&back), Some(false));
        assert_eq!(back[15..], o[15..], "only the timestamp differs");
    }

    #[test]
    fn timestamp_always_moves_forward() {
        let o = off();
        let a = night_light_patch(&o, true, NOW).expect("a");
        let b = night_light_patch(&a, true, 0).expect("b");
        assert_ne!(a[10..15], b[10..15]);
        assert_eq!(b.len(), 43, "same state keeps the shape");
    }

    #[test]
    fn unknown_layouts_are_refused() {
        let o = off();
        let mut bad = o.clone();
        bad[0] = 0x44;
        assert_eq!(night_light_patch(&bad, true, NOW), None, "header");
        let mut bad = o.clone();
        bad[18] = 0x14;
        assert_eq!(night_light_patch(&bad, true, NOW), None, "state byte");
        let mut bad = o.clone();
        bad.push(0);
        assert_eq!(night_light_patch(&bad, true, NOW), None, "length");
        let mut bad = o.clone();
        bad[23] = 0x10;
        assert_eq!(night_light_patch(&bad, true, NOW), None, "byte 23");
        let mut on = night_light_patch(&o, true, NOW).expect("on");
        on[24] = 0x01;
        assert_eq!(night_light_patch(&on, false, NOW), None, "on marker");
        let mut bad = o.clone();
        bad[14] = 0x86;
        assert_eq!(night_light_patch(&bad, true, NOW), None, "varint length");
        assert_eq!(night_light_patch(&[0u8; 10], true, NOW), None, "short");
    }
}
