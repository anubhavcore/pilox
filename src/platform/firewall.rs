//! Windows Firewall diagnostics for the phone remote (Step 9a): whether inbound connections to
//! this exe can arrive on the current network profile(s), read through `INetFwPolicy2` (read
//! only), and the owner's "Allow in Firewall" button: one elevated `cmd /c netsh …` that
//! replaces Pilox's inbound rules with one allow rule for private and domain networks, local
//! subnet only. The decision is pure (`decide`) and tested with fake rule lists; the elevated
//! command line is built by a pure, tested function. Blocking: T2 only.

use std::path::Path;

use windows::core::{Interface, BSTR, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, NetFwPolicy2, NET_FW_ACTION_ALLOW, NET_FW_ACTION_BLOCK,
    NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC, NET_FW_PROFILE_TYPE2,
    NET_FW_RULE_DIR_IN,
};
use windows::Win32::System::Com::{CoCreateInstance, IDispatch, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_DISPATCH};

/// The rule the Allow button writes (and replaces on every click).
pub const RULE_NAME: &str = "Pilox Remote";
/// Firewall rules scanned: capped (a PC has a few hundred).
const MAX_RULES: usize = 8192;
/// How long T2 waits for the elevated netsh to finish once the owner said yes.
const ALLOW_WAIT_MS: u32 = 30_000;
const PROTO_TCP: i32 = 6;
const PROTO_ANY: i32 = 256;

/// Whether a phone's connection reaches Pilox through the firewall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FwStatus {
    /// The firewall is off on every current profile.
    Off,
    Allowed,
    /// An explicit block rule (a past "Cancel" at the first-run prompt) or "block all incoming".
    Blocked,
    /// No rule for this exe: Windows asks on the first LAN start, a phone hangs until then.
    NoRule,
    Unknown,
}

/// One firewall rule, as far as the decision needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FwRule {
    pub app: String,
    pub inbound: bool,
    pub enabled: bool,
    pub allow: bool,
    /// NET_FW_PROFILE_TYPE2 bits.
    pub profiles: i32,
    /// IP protocol number (256: any).
    pub protocol: i32,
}

/// The current profiles' state: (firewall on in at least one current profile, "block all
/// incoming" on in a current profile whose firewall is on, the current profile bits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FwPolicy {
    pub on: bool,
    pub block_all: bool,
    pub current: i32,
}

/// The status for `exe` from the policy and its rules: a block rule wins over an allow rule,
/// and "block all incoming" overrides every allow rule. Rules count only when they are
/// inbound, enabled, TCP (or any protocol), for this exe (case-insensitive) and on a current
/// profile. Pure.
pub fn decide(policy: FwPolicy, exe: &str, rules: &[FwRule]) -> FwStatus {
    if !policy.on {
        return FwStatus::Off;
    }
    if policy.block_all {
        return FwStatus::Blocked;
    }
    let mine = rules.iter().filter(|r| {
        r.inbound
            && r.enabled
            && (r.protocol == PROTO_TCP || r.protocol == PROTO_ANY)
            && r.profiles & policy.current != 0
            && r.app.eq_ignore_ascii_case(exe)
    });
    let (mut allow, mut block) = (false, false);
    for r in mine {
        if r.allow {
            allow = true;
        } else {
            block = true;
        }
    }
    match (block, allow) {
        (true, _) => FwStatus::Blocked,
        (false, true) => FwStatus::Allowed,
        _ => FwStatus::NoRule,
    }
}

/// The arguments of the one elevated `cmd.exe` that replaces Pilox's inbound rules with the
/// Allow rule. None for a path cmd would mangle (a quote or a percent sign). Pure.
pub fn allow_command(exe: &str) -> Option<String> {
    if exe.is_empty() || exe.contains(['"', '%', '\r', '\n']) {
        return None;
    }
    let fw = "netsh advfirewall firewall";
    Some(format!(
        "/d /c {fw} delete rule name=\"{RULE_NAME}\" & {fw} delete rule name=all program=\"{exe}\" dir=in & {fw} add rule name=\"{RULE_NAME}\" dir=in action=allow program=\"{exe}\" protocol=TCP profile=private,domain remoteip=LocalSubnet enable=yes"
    ))
}

/// The firewall status for this exe on the current profile(s). Read only; T2 (MTA) only.
pub fn status(exe: &Path) -> FwStatus {
    match read(exe) {
        Ok(s) => s,
        Err(e) => {
            crate::log!("firewall: read failed 0x{:08X}", e.code().0 as u32);
            FwStatus::Unknown
        }
    }
}

fn read(exe: &Path) -> windows::core::Result<FwStatus> {
    let exe = exe.to_string_lossy();
    // SAFETY: COM calls on live interfaces owned by this function (T2, MTA); each VARIANT is a
    // local cleared after use, and the dispatch pointer is cloned (AddRef) before the clear.
    unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let current = policy.CurrentProfileTypes()?;
        let mut p = FwPolicy {
            on: false,
            block_all: false,
            current,
        };
        for bit in [
            NET_FW_PROFILE2_DOMAIN,
            NET_FW_PROFILE2_PRIVATE,
            NET_FW_PROFILE2_PUBLIC,
        ] {
            if current & bit.0 == 0 {
                continue;
            }
            let prof = NET_FW_PROFILE_TYPE2(bit.0);
            if policy.get_FirewallEnabled(prof)?.as_bool() {
                p.on = true;
                p.block_all |= policy.get_BlockAllInboundTraffic(prof)?.as_bool();
            }
        }
        if !p.on || p.block_all {
            return Ok(decide(p, &exe, &[]));
        }
        let rules = policy.Rules()?;
        let en: IEnumVARIANT = rules._NewEnum()?.cast()?;
        let mut list = Vec::new();
        for _ in 0..MAX_RULES {
            let mut v = [VARIANT::default()];
            let mut n = 0u32;
            if en.Next(&mut v, &mut n).is_err() || n == 0 {
                break;
            }
            let disp: Option<IDispatch> = if v[0].Anonymous.Anonymous.vt == VT_DISPATCH {
                (*v[0].Anonymous.Anonymous.Anonymous.pdispVal).clone()
            } else {
                None
            };
            let _ = VariantClear(&mut v[0]);
            let Some(rule) = disp.and_then(|d| d.cast::<INetFwRule>().ok()) else {
                continue;
            };
            let app: BSTR = rule.ApplicationName().unwrap_or_default();
            // Most rules name another program (or none): skip them before more COM calls.
            if !app.to_string().eq_ignore_ascii_case(&exe) {
                continue;
            }
            list.push(FwRule {
                app: app.to_string(),
                inbound: rule.Direction()? == NET_FW_RULE_DIR_IN,
                enabled: rule.Enabled()?.as_bool(),
                allow: match rule.Action()? {
                    NET_FW_ACTION_ALLOW => true,
                    NET_FW_ACTION_BLOCK => false,
                    _ => false,
                },
                profiles: rule.Profiles()?,
                protocol: rule.Protocol()?,
            });
        }
        Ok(decide(p, &exe, &list))
    }
}

/// "Firewall & network protection" in Windows Security.
const FIREWALL_PAGE: &str = "windowsdefender://network";

/// What the Allow button's elevated command did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllowOutcome {
    /// netsh ran and exited with this code.
    Ran(u32),
    /// The owner said no at the UAC prompt.
    Cancelled,
    Failed,
}

/// Owner of a process handle from ShellExecuteExW.
struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle came from ShellExecuteExW (SEE_MASK_NOCLOSEPROCESS) and is owned here.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Runs the Allow command elevated (the UAC prompt is the owner's step) and waits for it.
/// Changes the system's firewall rules: only ever from the owner's click. T2 only.
pub fn allow(exe: &Path) -> AllowOutcome {
    if super::package::packaged() {
        // The Store takes no app that asks for administrator rights, and its package brings the
        // rule along; what is left is Windows' own page.
        let opened = super::appbar::shell_open(FIREWALL_PAGE);
        crate::log!("firewall: opened {FIREWALL_PAGE} ok={opened}");
        return AllowOutcome::Cancelled;
    }
    use windows::Win32::Foundation::{GetLastError, ERROR_CANCELLED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let Some(args) = allow_command(&exe.to_string_lossy()) else {
        return AllowOutcome::Failed;
    };
    let cmd = std::env::var_os("SystemRoot").map_or_else(
        || "cmd.exe".into(),
        |r| Path::new(&r).join("System32").join("cmd.exe"),
    );
    let (verb, file, params) = (
        HSTRING::from("runas"),
        HSTRING::from(cmd.as_os_str()),
        HSTRING::from(args),
    );
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to live for the call.
    if unsafe { ShellExecuteExW(&mut info) }.is_err() {
        // SAFETY: reads this thread's last error right after the failed call.
        let e = unsafe { GetLastError() };
        return if e == ERROR_CANCELLED {
            AllowOutcome::Cancelled
        } else {
            crate::log!("firewall: allow not started ({})", e.0);
            AllowOutcome::Failed
        };
    }
    if info.hProcess.is_invalid() {
        return AllowOutcome::Failed;
    }
    let proc = Process(info.hProcess);
    // SAFETY: `proc` owns a live process handle for both calls; `code` is a live local.
    unsafe {
        if WaitForSingleObject(proc.0, ALLOW_WAIT_MS) != WAIT_OBJECT_0 {
            return AllowOutcome::Failed;
        }
        let mut code = 0u32;
        if GetExitCodeProcess(proc.0, &mut code).is_err() {
            return AllowOutcome::Failed;
        }
        AllowOutcome::Ran(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\me\Pilox\pilox.exe";
    const PRIVATE: i32 = 2;
    const PUBLIC: i32 = 4;

    fn rule(allow: bool, profiles: i32) -> FwRule {
        FwRule {
            app: EXE.to_uppercase(),
            inbound: true,
            enabled: true,
            allow,
            profiles,
            protocol: PROTO_TCP,
        }
    }

    fn on(current: i32) -> FwPolicy {
        FwPolicy {
            on: true,
            block_all: false,
            current,
        }
    }

    #[test]
    fn block_wins_and_profiles_must_overlap() {
        assert_eq!(decide(on(PRIVATE), EXE, &[]), FwStatus::NoRule);
        assert_eq!(
            decide(on(PRIVATE), EXE, &[rule(true, PRIVATE)]),
            FwStatus::Allowed
        );
        // A past first-run "Cancel" leaves a block rule beside a later allow.
        assert_eq!(
            decide(
                on(PRIVATE),
                EXE,
                &[rule(true, PRIVATE), rule(false, PRIVATE | PUBLIC)]
            ),
            FwStatus::Blocked
        );
        // Rules for another profile do not count.
        assert_eq!(
            decide(on(PUBLIC), EXE, &[rule(true, PRIVATE)]),
            FwStatus::NoRule
        );
        assert_eq!(
            decide(
                on(PRIVATE),
                EXE,
                &[rule(false, PUBLIC), rule(true, 0x7FFF_FFFF)]
            ),
            FwStatus::Allowed
        );
    }

    #[test]
    fn rules_that_do_not_apply_are_ignored() {
        let mut other = rule(false, PRIVATE);
        other.app = r"C:\other.exe".into();
        let mut disabled = rule(false, PRIVATE);
        disabled.enabled = false;
        let mut outbound = rule(false, PRIVATE);
        outbound.inbound = false;
        let mut udp = rule(false, PRIVATE);
        udp.protocol = 17;
        let mut any = rule(true, PRIVATE);
        any.protocol = PROTO_ANY;
        assert_eq!(
            decide(on(PRIVATE), EXE, &[other, disabled, outbound, udp, any]),
            FwStatus::Allowed
        );
    }

    #[test]
    fn off_and_block_all_override() {
        let off = FwPolicy {
            on: false,
            block_all: false,
            current: PRIVATE,
        };
        assert_eq!(decide(off, EXE, &[rule(false, PRIVATE)]), FwStatus::Off);
        let all = FwPolicy {
            on: true,
            block_all: true,
            current: PRIVATE,
        };
        assert_eq!(decide(all, EXE, &[rule(true, PRIVATE)]), FwStatus::Blocked);
    }

    #[test]
    fn the_allow_command_quotes_the_path() {
        let c = allow_command(r"C:\Program Files\Pilox & Co\pilox.exe").unwrap();
        assert!(
            c.starts_with("/d /c netsh advfirewall firewall delete rule name=\"Pilox Remote\" & ")
        );
        assert!(c.contains(
            "delete rule name=all program=\"C:\\Program Files\\Pilox & Co\\pilox.exe\" dir=in & "
        ));
        assert!(c.ends_with(
            "add rule name=\"Pilox Remote\" dir=in action=allow program=\"C:\\Program Files\\Pilox & Co\\pilox.exe\" protocol=TCP profile=private,domain remoteip=LocalSubnet enable=yes"
        ));
        assert_eq!(
            c.matches(" & ").count(),
            2 + 2,
            "two separators plus two in the path"
        );
        for bad in ["", "C:\\a\"b.exe", "C:\\%TEMP%\\x.exe", "C:\\a\nb.exe"] {
            assert_eq!(allow_command(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_status_reads_without_changing_anything() {
        // Read only; COM may be uninitialised on a test thread (then Unknown).
        let exe = std::env::current_exe().unwrap();
        let s = status(&exe);
        assert!(matches!(
            s,
            FwStatus::Off
                | FwStatus::Allowed
                | FwStatus::Blocked
                | FwStatus::NoRule
                | FwStatus::Unknown
        ));
    }
}
