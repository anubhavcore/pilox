//! Power mode (ARCHITECTURE §9.8): the Settings "power mode" overlay scheme, read and set through
//! powrprof's overlay functions, and the effective-power-mode notification that tells Pilox when
//! it changed (no polling). The callback runs on a system thread and only calls a `fn` sink.
//! Also the phone's power actions (Lock, Display off, Sleep, Restart, Shutdown) and Keep Awake.

use std::ffi::c_void;

use windows::core::{s, w, Result, GUID, HRESULT};
use windows::Win32::Foundation::ERROR_PROC_NOT_FOUND;
use windows::Win32::System::Power::{
    PowerRegisterForEffectivePowerModeNotifications,
    PowerUnregisterFromEffectivePowerModeNotifications, EFFECTIVE_POWER_MODE,
    EFFECTIVE_POWER_MODE_V2,
};

/// powrprof's overlay functions. Microsoft does not document them, so no Windows promises to
/// have them: looked up, not imported.
type GetOverlay = unsafe extern "system" fn(*mut GUID) -> u32;
type SetOverlay = unsafe extern "system" fn(GUID) -> u32;

fn overlay() -> Result<(GetOverlay, SetOverlay)> {
    use super::lookup::{find, library};
    static FOUND: std::sync::OnceLock<Option<(GetOverlay, SetOverlay)>> =
        std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let m = library(w!("powrprof.dll"))?;
            // SAFETY: undocumented; the signatures Pilox has called them with on Windows 11.
            unsafe {
                Some((
                    find(m, s!("PowerGetEffectiveOverlayScheme"))?,
                    find(m, s!("PowerSetActiveOverlayScheme"))?,
                ))
            }
        })
        .ok_or_else(|| ERROR_PROC_NOT_FOUND.to_hresult().into())
}

/// The three segments of the Controls view (UI_SPEC §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerMode {
    /// "Best power efficiency".
    Battery,
    Balanced,
    /// "Best performance".
    Performance,
}

pub const POWER_MODES: [PowerMode; 3] = [
    PowerMode::Battery,
    PowerMode::Balanced,
    PowerMode::Performance,
];

const BETTER_BATTERY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const BALANCED: GUID = GUID::zeroed();
const BEST_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

impl PowerMode {
    pub fn index(self) -> usize {
        match self {
            PowerMode::Battery => 0,
            PowerMode::Balanced => 1,
            PowerMode::Performance => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PowerMode::Battery => "Battery",
            PowerMode::Balanced => "Balanced",
            PowerMode::Performance => "Performance",
        }
    }

    /// Overlay scheme GUID. Pure.
    pub fn guid(self) -> GUID {
        match self {
            PowerMode::Battery => BETTER_BATTERY,
            PowerMode::Balanced => BALANCED,
            PowerMode::Performance => BEST_PERFORMANCE,
        }
    }

    /// The segment an overlay GUID belongs to; an unknown (OEM) overlay shows as Balanced. Pure.
    pub fn from_guid(g: &GUID) -> PowerMode {
        if *g == BETTER_BATTERY {
            PowerMode::Battery
        } else if *g == BEST_PERFORMANCE {
            PowerMode::Performance
        } else {
            PowerMode::Balanced
        }
    }
}

fn win32(code: u32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(HRESULT::from_win32(code).into())
    }
}

/// The current overlay (power mode) for the active power source.
pub fn current() -> Result<PowerMode> {
    let mut g = GUID::zeroed();
    let (get, _) = overlay()?;
    // SAFETY: writes one GUID into a live local.
    win32(unsafe { get(&mut g) })?;
    Ok(PowerMode::from_guid(&g))
}

/// Sets the power mode. Only ever called from the user's click on the segment control.
pub fn set(mode: PowerMode) -> Result<()> {
    let (_, set) = overlay()?;
    // SAFETY: plain value argument.
    win32(unsafe { set(mode.guid()) })
}

/// The phone's Lock (Step 9b, after its two-tap guard). T2.
pub fn lock_workstation() -> bool {
    // SAFETY: no arguments; locks the interactive session like Win+L.
    unsafe { windows::Win32::System::Shutdown::LockWorkStation().is_ok() }
}

/// The phone's Display off: the monitors power down like after the idle timeout; any input
/// wakes them. Posted, never sent, so no window can hold T2 up.
pub fn display_off() -> bool {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, HWND_BROADCAST, SC_MONITORPOWER, WM_SYSCOMMAND,
    };
    // SAFETY: a posted broadcast with value arguments; 2 = power off.
    unsafe {
        PostMessageW(
            Some(HWND_BROADCAST),
            WM_SYSCOMMAND,
            WPARAM(SC_MONITORPOWER as usize),
            LPARAM(2),
        )
        .is_ok()
    }
}

/// The phone's Sleep (suspend, not hibernate; wake events stay enabled). Returns after the PC
/// wakes. T2.
pub fn sleep() -> bool {
    // SAFETY: value arguments only.
    unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) }
}

/// Restart and Shutdown never run in a scripted run (`--demo`) or a test: they would end the
/// owner's session. Pure.
fn may_end_session(scripted: bool) -> bool {
    !scripted && !cfg!(test)
}

/// The phone's Restart or Shutdown (Remote Phase 5B, after its hold and confirm): asks Windows
/// to end the session like the Start menu does, never forced, so an app with unsaved work can
/// still hold it up. False when refused (scripted run, test) or Windows said no. T2.
pub fn end_session(restart: bool) -> bool {
    use windows::Win32::System::Shutdown::{
        ExitWindowsEx, EWX_POWEROFF, EWX_REBOOT, SHTDN_REASON_FLAG_PLANNED,
        SHTDN_REASON_MAJOR_OTHER, SHTDN_REASON_MINOR_OTHER,
    };
    if !may_end_session(super::input::scripted()) {
        crate::log!("power: end session refused (scripted run or test)");
        return false;
    }
    if !enable_shutdown_privilege() {
        return false;
    }
    let how = if restart { EWX_REBOOT } else { EWX_POWEROFF };
    let why = SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_MINOR_OTHER | SHTDN_REASON_FLAG_PLANNED;
    // SAFETY: value arguments; without EWX_FORCE Windows asks every app first.
    unsafe { ExitWindowsEx(how, why) }.is_ok()
}

/// SeShutdownPrivilege on this process's token (held but disabled by default).
fn enable_shutdown_privilege() -> bool {
    use windows::Win32::Foundation::{HANDLE, LUID};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
        SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut raw = HANDLE::default();
    // SAFETY: the pseudo handle needs no closing; the out-pointer is a live local.
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut raw,
        )
    }
    .is_err()
    {
        return false;
    }
    let token = super::OwnedHandle(raw);
    let mut luid = LUID::default();
    // SAFETY: a static privilege name and a live out-pointer.
    if unsafe { LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut luid) }.is_err() {
        return false;
    }
    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: `token` is open with TOKEN_ADJUST_PRIVILEGES; `tp` lives across the call.
    unsafe { AdjustTokenPrivileges(token.raw(), false, Some(&tp), 0, None, None) }.is_ok()
}

/// Keep Awake (Remote Phase 5B): a power request that keeps the system and its display on, as
/// a video player does. Cleared and closed on drop: turned off, the remote off, Pilox's exit.
pub struct KeepAwake(super::OwnedHandle);

impl KeepAwake {
    pub fn start() -> Result<Self> {
        use windows::Win32::System::Power::{
            PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired,
            PowerSetRequest,
        };
        use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
        use windows::Win32::System::Threading::{
            POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
        };
        // `powercfg /requests` shows this text; the buffer outlives the call.
        let mut reason: Vec<u16> = "Pilox Remote: Keep Awake\0".encode_utf16().collect();
        let ctx = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: windows::core::PWSTR(reason.as_mut_ptr()),
            },
        };
        // SAFETY: `ctx` and the string it points at live across the call.
        let h = super::OwnedHandle(unsafe { PowerCreateRequest(&ctx)? });
        // SAFETY: `h` is the request just created.
        unsafe {
            PowerSetRequest(h.raw(), PowerRequestSystemRequired)?;
            PowerSetRequest(h.raw(), PowerRequestDisplayRequired)?;
        }
        Ok(Self(h))
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        use windows::Win32::System::Power::{
            PowerClearRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired,
        };
        // SAFETY: clears the requests this value set; the handle closes after (OwnedHandle).
        unsafe {
            let _ = PowerClearRequest(self.0.raw(), PowerRequestDisplayRequired);
            let _ = PowerClearRequest(self.0.raw(), PowerRequestSystemRequired);
        }
    }
}

pub type ModeSink = fn();

unsafe extern "system" fn on_mode(_mode: EFFECTIVE_POWER_MODE, context: *const c_void) {
    if context.is_null() {
        return;
    }
    // SAFETY: `context` is the `ModeSink` fn pointer passed to the registration below; fn
    // pointers and data pointers have the same size on Windows targets.
    let sink: ModeSink = unsafe { std::mem::transmute::<*const c_void, ModeSink>(context) };
    sink();
}

/// Effective-power-mode notification; unregistered on drop.
pub struct ModeWatch(*mut c_void);

// SAFETY: the registration handle is an opaque token that may be unregistered from any thread.
unsafe impl Send for ModeWatch {}

impl ModeWatch {
    pub fn register(sink: ModeSink) -> Result<Self> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: the callback is a static function; the context is a fn pointer that lives
        // for the whole process; the handle is written into a live local.
        unsafe {
            PowerRegisterForEffectivePowerModeNotifications(
                EFFECTIVE_POWER_MODE_V2,
                Some(on_mode),
                Some(sink as *const c_void),
                &mut handle,
            )?;
        }
        Ok(Self(handle))
    }
}

impl Drop for ModeWatch {
    fn drop(&mut self) {
        // SAFETY: unregisters the handle returned by the registration above, once.
        unsafe {
            let _ = PowerUnregisterFromEffectivePowerModeNotifications(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_and_scripted_runs_never_end_the_session() {
        assert!(!may_end_session(false), "a test build");
        assert!(!may_end_session(true));
        assert!(!end_session(true) && !end_session(false));
    }

    #[test]
    fn modes_round_trip_through_their_guids() {
        for m in POWER_MODES {
            assert_eq!(PowerMode::from_guid(&m.guid()), m);
            assert_eq!(POWER_MODES[m.index()], m);
        }
        let oem = GUID::from_u128(0x1234);
        assert_eq!(PowerMode::from_guid(&oem), PowerMode::Balanced);
    }
}
