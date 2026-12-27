//! "Start with Windows" (Phase 8 polish): the value `Pilox` under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Written or removed only when the
//! owner flips the Settings tile; tests cover the pure value builder, never the registry.

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
/// `Pilox` (`Pilox.test` for a test instance, so a test never reads or writes the owner's value).
fn value_name() -> HSTRING {
    HSTRING::from(super::instance::named("Pilox"))
}

/// The Run value for `exe`: the quoted path, no arguments. Pure.
pub fn run_value(exe: &str) -> String {
    format!("\"{exe}\"")
}

/// Whether the Run value starts this exe (the owner may have moved it). Pure.
pub fn is_ours(value: &str, exe: &str) -> bool {
    let v = value.trim();
    let path = v
        .strip_prefix('"')
        .and_then(|r| r.split('"').next())
        .unwrap_or(v);
    path.eq_ignore_ascii_case(exe)
}

/// The current Run value, if any.
pub fn read() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let value = value_name();
    // SAFETY: a local buffer and its byte length; REG_SZ only; the value name outlives the call.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            &value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if r.is_err() {
        return None;
    }
    let chars = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..chars]))
}

/// Writes (on) or removes (off) the Run value: the owner's toggle only.
pub fn set(on: bool, exe: &str) -> bool {
    if on {
        let v = HSTRING::from(run_value(exe));
        let bytes = (v.len() + 1) * 2;
        let value = value_name();
        // SAFETY: NUL-terminated wide strings; the data's byte length includes the NUL.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                &value,
                REG_SZ.0,
                Some(v.as_ptr().cast()),
                bytes as u32,
            )
        }
        .is_ok()
    } else {
        let value = value_name();
        // SAFETY: static key name; the value name outlives the call.
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, &value) };
        r.is_ok() || read().is_none()
    }
}

/// "Start with Windows" of the Store version: a private copy of the Run key would start
/// nothing, so Windows has a task the package declares (packaging/store/AppxManifest.xml).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    On,
    Off,
    /// The owner or a policy switched it off in Windows, and only there it goes on again.
    Blocked,
}

const TASK: &str = "PiloxStart";

fn startup_of(s: StartupTaskState) -> Startup {
    match s {
        StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy => Startup::On,
        StartupTaskState::DisabledByUser | StartupTaskState::DisabledByPolicy => Startup::Blocked,
        _ => Startup::Off,
    }
}

/// Reads the package's task (None) or switches it. Waits for Windows: T2.
pub fn package_task(set: Option<bool>) -> Result<Startup> {
    let task = StartupTask::GetAsync(&HSTRING::from(TASK))?.join()?;
    let now = match set {
        Some(true) => task.RequestEnableAsync()?.join()?,
        Some(false) => {
            task.Disable()?;
            task.State()?
        }
        None => task.State()?,
    };
    Ok(startup_of(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_switched_off_in_windows_cannot_be_switched_on_here() {
        assert_eq!(startup_of(StartupTaskState::Enabled), Startup::On);
        assert_eq!(startup_of(StartupTaskState::Disabled), Startup::Off);
        assert_eq!(
            startup_of(StartupTaskState::DisabledByUser),
            Startup::Blocked
        );
    }

    #[test]
    fn run_values() {
        let exe = "C:\\Users\\me\\Apps\\Pilox\\pilox.exe";
        assert_eq!(run_value(exe), "\"C:\\Users\\me\\Apps\\Pilox\\pilox.exe\"");
        assert!(is_ours(&run_value(exe), exe));
        assert!(is_ours(" \"c:\\users\\ME\\apps\\pilox\\PILOX.exe\" ", exe));
        assert!(
            is_ours("C:\\Users\\me\\Apps\\Pilox\\pilox.exe", exe),
            "unquoted"
        );
        assert!(!is_ours("\"C:\\Other\\pilox.exe\"", exe));
        assert!(!is_ours("", exe));
    }
}
