//! Installing and removing Pilox for the Windows user who runs it. No administrator rights and
//! no installer program: PiloxSetup.exe (scripts/package.ps1) is pilox.exe with its companions
//! packed into it, and started from anywhere but its installed place it copies itself to
//! %LocalAppData%\Programs\Pilox, with a Start menu entry and an entry in Windows' list of apps.
//! `pilox.exe --install` does the same with the files beside it; `--uninstall` is what Windows'
//! Settings > Apps starts. `--quiet` asks nothing. None of it runs beside the island, so blocking
//! is fine.
//!
//! A test instance (`--test-instance`) uses names of its own everywhere and leaves the agents'
//! settings alone.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::core::{w, Interface, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, WAIT_OBJECT_0};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::{
    FindResourceW, LoadResource, LockResource, SizeofResource,
};
use windows::Win32::System::Registry::{
    RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    REG_DWORD, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONERROR,
    MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE,
    WM_CLOSE,
};

use super::{autostart, instance, procs, window, OwnedHandle};
use crate::modules::agents::connect::{self, Agent};

const INSTALL: &str = "--install";
const UNINSTALL: &str = "--uninstall";
const QUIET: &str = "--quiet";
/// The second half of removing, run from a copy in the temporary folder: a running exe cannot
/// delete itself. `--finish-removal <folder> <pid> [--forget]`.
const FINISH: &str = "--finish-removal";
const FORGET: &str = "--forget";

const EXE: &str = "pilox.exe";
/// What belongs to an installation; nothing else in the folder is ever touched.
const FILES: [&str; 3] = [EXE, "WebView2Loader.dll", "THIRD-PARTY-NOTICES.txt"];
/// The resources PiloxSetup.exe carries the companions in, as `FILES[1..]`.
const PACKED: [u16; 2] = [201, 202];
/// RT_RCDATA.
const RAW: PCWSTR = PCWSTR(std::ptr::without_provenance(10));
/// Windows 10 2004: older ones lack parts Pilox cannot do without.
const OLDEST_BUILD: u32 = 19041;
/// A running Pilox gets this long to close; it saves its settings and gives the taskbar back.
const CLOSES: Duration = Duration::from_secs(10);

/// What `args` ask for. Pure.
#[derive(Debug, PartialEq, Eq)]
enum Task {
    Install {
        quiet: bool,
    },
    Uninstall {
        quiet: bool,
    },
    Finish {
        dir: PathBuf,
        pid: u32,
        forget: bool,
        quiet: bool,
    },
}

/// `setup`: this exe is PiloxSetup.exe and not yet where it installs to.
fn task(args: &[String], setup: bool) -> Option<Task> {
    let has = |f: &str| args.iter().any(|a| a == f);
    let quiet = has(QUIET);
    let known = |a: &String| a == QUIET || a == instance::FLAG;
    if setup && args.iter().all(known) {
        return Some(Task::Install { quiet });
    }
    match args.first()?.as_str() {
        INSTALL => Some(Task::Install { quiet }),
        UNINSTALL => Some(Task::Uninstall { quiet }),
        FINISH => Some(Task::Finish {
            dir: PathBuf::from(args.get(1)?),
            pid: args.get(2)?.parse().ok()?,
            forget: has(FORGET),
            quiet,
        }),
        _ => None,
    }
}

/// Runs what `args` ask for; None: Pilox starts normally.
pub fn main(args: &[String]) -> Option<i32> {
    let setup = packed(0).is_some() && !at_home();
    let task = task(args, setup)?;
    let _com = super::ComMta::init();
    let done = match task {
        Task::Install { quiet } => install(quiet),
        Task::Uninstall { quiet } => uninstall(quiet),
        Task::Finish {
            dir,
            pid,
            forget,
            quiet,
        } => finish(&dir, pid, forget, quiet),
    };
    Some(match done {
        Ok(()) => 0,
        Err(why) => {
            let quiet = args.iter().any(|a| a == QUIET);
            if !quiet && !why.is_empty() {
                say(&why, MB_ICONERROR);
            }
            1
        }
    })
}

/// Companion `i` out of this exe (PiloxSetup.exe, and the installed copy of it).
fn packed(i: usize) -> Option<&'static [u8]> {
    let id = PCWSTR(std::ptr::without_provenance(usize::from(PACKED[i])));
    // SAFETY: resources of our own module, which stays mapped for the life of the process; the
    // slice is as long as Windows says the resource is.
    unsafe {
        let r = FindResourceW(None, id, RAW);
        if r.is_invalid() {
            return None;
        }
        let len = SizeofResource(None, r) as usize;
        let at = LockResource(LoadResource(None, r).ok()?).cast::<u8>();
        (!at.is_null() && len > 0).then(|| std::slice::from_raw_parts(at, len))
    }
}

/// This exe runs from where Pilox is installed.
fn at_home() -> bool {
    let here = std::env::current_exe().ok();
    let here = here.as_deref().and_then(Path::parent);
    home().is_ok_and(|h| here.is_some_and(|d| same(d, &h)))
}

fn same(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn say(text: &str, icon: MESSAGEBOX_STYLE) {
    let (text, title) = (HSTRING::from(text), HSTRING::from(instance::named("Pilox")));
    // SAFETY: strings that live for the call, no owner window.
    unsafe { MessageBoxW(None, &text, &title, MB_OK | MB_SETFOREGROUND | icon) };
}

fn ask(text: &str, no_first: bool) -> bool {
    let (text, title) = (HSTRING::from(text), HSTRING::from(instance::named("Pilox")));
    let mut style = MB_YESNO | MB_SETFOREGROUND | MB_ICONQUESTION;
    if no_first {
        style |= MB_DEFBUTTON2;
    }
    // SAFETY: strings that live for the call, no owner window.
    unsafe { MessageBoxW(None, &text, &title, style) == IDYES }
}

fn folder(var: &str) -> std::result::Result<PathBuf, String> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| format!("Windows does not say where %{var}% is."))
}

/// Where Pilox is installed.
fn home() -> std::result::Result<PathBuf, String> {
    Ok(folder("LOCALAPPDATA")?
        .join("Programs")
        .join(instance::named("Pilox")))
}

fn start_menu_entry() -> std::result::Result<PathBuf, String> {
    Ok(folder("APPDATA")?
        .join("Microsoft\\Windows\\Start Menu\\Programs")
        .join(format!("{}.lnk", instance::named("Pilox"))))
}

/// Pilox's entry in Windows' list of apps, under HKCU.
fn app_key() -> HSTRING {
    HSTRING::from(format!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}",
        instance::named("Pilox")
    ))
}

/// The build in `CurrentBuildNumber`. Pure.
fn build(text: &str) -> Option<u32> {
    text.trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .parse()
        .ok()
}

fn windows_build() -> Option<u32> {
    let mut buf = [0u16; 32];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: static names; a local buffer and its length in bytes; text only.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    r.is_ok()
        .then(|| {
            build(&String::from_utf16_lossy(
                &buf[..(len as usize / 2).min(buf.len())],
            ))
        })
        .flatten()
}

/// The windows of the Pilox to close: all of this user's, but for a test instance only the one
/// that runs from `dir`.
fn running(dir: &Path) -> Vec<(HWND, u32)> {
    let mut found = Vec::new();
    let mut after = None;
    // Bounded: more than a handful would be other programs' windows of the same class.
    for _ in 0..32 {
        // SAFETY: a lookup by a static class name after a window found the same way.
        let Ok(h) = (unsafe { FindWindowExW(None, after, w!("PiloxProxy"), PCWSTR::null()) })
        else {
            break;
        };
        after = Some(h);
        let mut pid = 0;
        // SAFETY: a query on that window into a local.
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        let here = procs::image_path(pid).is_some_and(|p| Path::new(&p).starts_with(dir));
        if here || !instance::test() {
            found.push((h, pid));
        }
    }
    found
}

/// Waits for process `pid` to end. True when it is gone.
fn wait_for(pid: u32, long: Duration) -> bool {
    // SAFETY: a wait-only handle, owned at once; a process that is gone cannot be opened.
    let Ok(h) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return true;
    };
    let h = OwnedHandle(h);
    // SAFETY: a live process handle.
    unsafe { WaitForSingleObject(h.raw(), long.as_millis() as u32) == WAIT_OBJECT_0 }
}

/// Closes the running Pilox as its own Quit does, so it saves and gives the taskbar back.
fn close_running(dir: &Path) -> std::result::Result<(), String> {
    let all = running(dir);
    for (h, _) in &all {
        window::post_message(h.0 as isize, WM_CLOSE, 0, 0);
    }
    let until = Instant::now() + CLOSES;
    for (_, pid) in all {
        if !wait_for(pid, until.saturating_duration_since(Instant::now())) {
            return Err("Pilox is still running. Quit it from its tray icon and try again.".into());
        }
    }
    Ok(())
}

/// Puts `bytes` at `to` in one step, so an interrupted copy leaves the old file whole.
fn replace(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = to.with_extension("new");
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, to).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

fn write_link(link: &Path, exe: &Path) -> Result<()> {
    // SAFETY: a shell link object made and released here; every string lives for its call.
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe))?;
        if let Some(d) = exe.parent() {
            l.SetWorkingDirectory(&HSTRING::from(d))?;
        }
        if instance::test() {
            l.SetArguments(&HSTRING::from(instance::FLAG))?;
        }
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(link), true)
    }
}

fn set_text(name: &str, value: &str) -> bool {
    let (key, name, value) = (app_key(), HSTRING::from(name), HSTRING::from(value));
    // SAFETY: NUL-terminated strings; the length in bytes counts the NUL. Makes the key.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            ((value.len() + 1) * 2) as u32,
        )
    }
    .is_ok()
}

fn set_number(name: &str, value: u32) -> bool {
    let (key, name) = (app_key(), HSTRING::from(name));
    // SAFETY: NUL-terminated strings and a local of the length given.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            REG_DWORD.0,
            Some(std::ptr::from_ref(&value).cast()),
            4,
        )
    }
    .is_ok()
}

/// What Windows' list of apps runs. Pure.
fn command(exe: &Path, task: &str, more: &[&str]) -> String {
    let mut c = format!("\"{}\" {task}", exe.display());
    for m in more {
        c.push(' ');
        c.push_str(m);
    }
    c
}

fn list_app(dir: &Path) -> bool {
    let exe = dir.join(EXE);
    let size: u64 = FILES
        .iter()
        .filter_map(|f| std::fs::metadata(dir.join(f)).ok())
        .map(|m| m.len())
        .sum();
    let test: &[&str] = if instance::test() {
        &[instance::FLAG]
    } else {
        &[]
    };
    let quiet: Vec<&str> = [QUIET].iter().chain(test).copied().collect();
    [
        set_text("DisplayName", &instance::named("Pilox")),
        set_text("DisplayVersion", env!("CARGO_PKG_VERSION")),
        set_text("Publisher", "Pilox"),
        set_text("DisplayIcon", &exe.display().to_string()),
        set_text("InstallLocation", &dir.display().to_string()),
        set_text("UninstallString", &command(&exe, UNINSTALL, test)),
        set_text("QuietUninstallString", &command(&exe, UNINSTALL, &quiet)),
        set_number("EstimatedSize", (size / 1024) as u32),
        set_number("NoModify", 1),
        set_number("NoRepair", 1),
    ]
    .iter()
    .all(|&ok| ok)
}

fn start(exe: &Path, args: &[&str]) -> std::io::Result<()> {
    let mut c = std::process::Command::new(exe);
    c.args(args);
    if instance::test() {
        c.arg(instance::FLAG);
    }
    // Not the folder the installer was unpacked to: Windows could not delete it.
    if let Some(d) = exe.parent() {
        c.current_dir(d);
    }
    c.spawn().map(|_| ())
}

fn install(quiet: bool) -> std::result::Result<(), String> {
    if windows_build().is_some_and(|b| b < OLDEST_BUILD) {
        return Err("Pilox needs Windows 11, or Windows 10 version 2004 or later.".into());
    }
    let dir = home()?;
    let exe = dir.join(EXE);
    let update = exe.is_file();
    let version = env!("CARGO_PKG_VERSION");
    let question = if update {
        format!("Update Pilox to version {version}?\n\nYour settings stay as they are.")
    } else {
        format!(
            "Install Pilox {version} for this Windows account?\n\nNo administrator rights are \
             needed. You can remove it in Settings \u{203A} Apps."
        )
    };
    if !quiet && !ask(&question, false) {
        return Err(String::new());
    }
    // The installer's exe may have any name.
    let me = std::env::current_exe().map_err(|e| failed("find its own files", &e))?;
    let from = me.parent().map(Path::to_path_buf).unwrap_or_default();
    close_running(&dir)?;
    std::fs::create_dir_all(&dir).map_err(|e| failed("make its folder", &e))?;
    if !same(&from, &dir) {
        let whole = |e: std::io::Error| failed("copy its files", &e);
        replace(&exe, &std::fs::read(&me).map_err(whole)?).map_err(whole)?;
        for (i, f) in FILES[1..].iter().enumerate() {
            let bytes = packed(i).map(<[u8]>::to_vec);
            // Missing beside some builds; Pilox runs without the web panels.
            if let Some(b) = bytes.or_else(|| std::fs::read(from.join(f)).ok()) {
                replace(&dir.join(f), &b).map_err(whole)?;
            }
        }
    }
    if let Err(e) = write_link(&start_menu_entry()?, &exe) {
        return Err(format!(
            "Pilox could not make its Start menu entry ({}).",
            e.message()
        ));
    }
    if !list_app(&dir) {
        return Err("Pilox could not add itself to Windows' list of apps.".into());
    }
    if update {
        // It may have run from another folder until now.
        if autostart::read().is_some() {
            autostart::set(true, &exe.display().to_string());
        }
    } else if !quiet
        && ask(
            "Pilox is installed.\n\nStart it together with Windows? You can change this in \
             Pilox's settings.",
            false,
        )
    {
        autostart::set(true, &exe.display().to_string());
    }
    if !quiet {
        start(&exe, &[]).map_err(|e| failed("start", &e))?;
    }
    Ok(())
}

fn failed(what: &str, e: &std::io::Error) -> String {
    format!("Pilox could not {what} ({}).", e.kind())
}

/// Takes Pilox's hooks out of Claude Code's and Codex's settings: they would call an exe that
/// is gone.
fn leave_agents() {
    if let Some(user) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        for agent in [Agent::Claude, Agent::Codex] {
            let _ = connect::disconnect(&user, agent);
        }
    }
}

fn uninstall(quiet: bool) -> std::result::Result<(), String> {
    let dir = home()?;
    let exe = dir.join(EXE);
    if !quiet && !ask("Remove Pilox from this Windows account?", false) {
        return Err(String::new());
    }
    let forget = !quiet
        && ask(
            "Also delete your Pilox settings, reminders and clipboard history?\n\nChoose No to \
             find them again if you install Pilox later.",
            true,
        );
    close_running(&dir)?;
    if autostart::read().is_some_and(|v| autostart::is_ours(&v, &exe.display().to_string())) {
        autostart::set(false, "");
    }
    if !instance::test() {
        leave_agents();
    }
    let _ = std::fs::remove_file(start_menu_entry()?);
    let key = app_key();
    // SAFETY: a NUL-terminated name that outlives the call; only Pilox's own key.
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &key) };
    // The files go once this process has ended.
    let copy = std::env::temp_dir().join(format!("{}-removal.exe", instance::named("Pilox")));
    let me = std::env::current_exe().map_err(|e| failed("find itself", &e))?;
    std::fs::copy(me, &copy).map_err(|e| failed("finish", &e))?;
    let (dir, pid) = (dir.display().to_string(), std::process::id().to_string());
    let mut args = vec![FINISH, &dir, &pid];
    if forget {
        args.push(FORGET);
    }
    if quiet {
        args.push(QUIET);
    }
    start(&copy, &args).map_err(|e| failed("finish", &e))
}

fn finish(dir: &Path, pid: u32, forget: bool, quiet: bool) -> std::result::Result<(), String> {
    // Only ever the one folder Pilox installs to, whatever the arguments say.
    if dir != home()? {
        return Err(String::new());
    }
    wait_for(pid, CLOSES);
    for f in FILES {
        let _ = std::fs::remove_file(dir.join(f));
    }
    // Fails when something else is in there, which is not Pilox's to delete.
    let _ = std::fs::remove_dir(dir);
    if forget {
        if let Some(d) = crate::store::settings::data_dir().filter(|d| d.is_absolute()) {
            let _ = std::fs::remove_dir_all(d);
        }
    }
    if !quiet {
        say("Pilox is removed.", MB_ICONINFORMATION);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_the_first_argument_starts_setup() {
        assert_eq!(
            task(&a(&["--install"]), false),
            Some(Task::Install { quiet: false })
        );
        assert_eq!(
            task(&a(&["--uninstall", "--quiet"]), false),
            Some(Task::Uninstall { quiet: true })
        );
        assert_eq!(task(&a(&["--demo", "--uninstall"]), false), None);
        assert_eq!(task(&[], false), None);
        assert_eq!(
            task(&a(&["--finish-removal", "C:\\x"]), false),
            None,
            "no process"
        );
        assert_eq!(
            task(
                &a(&["--finish-removal", "C:\\x y", "12", "--forget"]),
                false
            ),
            Some(Task::Finish {
                dir: PathBuf::from("C:\\x y"),
                pid: 12,
                forget: true,
                quiet: false
            })
        );
    }

    #[test]
    fn the_setup_program_installs_when_it_is_started() {
        assert_eq!(task(&[], true), Some(Task::Install { quiet: false }));
        assert_eq!(
            task(&a(&["--quiet", "--test-instance"]), true),
            Some(Task::Install { quiet: true })
        );
        // Its other uses stay what they are.
        assert_eq!(task(&a(&["--demo", "5"]), true), None);
        assert_eq!(
            task(&a(&["--uninstall"]), true),
            Some(Task::Uninstall { quiet: false })
        );
        assert!(packed(0).is_none() && packed(1).is_none(), "not packed");
    }

    #[test]
    fn the_last_step_deletes_only_from_its_own_folder() {
        let t = std::env::temp_dir().join("pilox-setup-test");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join(EXE), b"x").unwrap();
        assert!(finish(&t, 0, false, true).is_err());
        assert!(t.join(EXE).is_file());
        std::fs::remove_file(t.join(EXE)).unwrap();
        std::fs::remove_dir(&t).unwrap();
    }

    #[test]
    fn commands_survive_spaces_in_a_user_name() {
        assert_eq!(
            command(Path::new("C:\\Users\\A B\\pilox.exe"), UNINSTALL, &[QUIET]),
            "\"C:\\Users\\A B\\pilox.exe\" --uninstall --quiet"
        );
    }

    #[test]
    fn the_build_number_is_read() {
        assert_eq!(build("26340\0"), Some(26340));
        assert_eq!(build(""), None);
    }

    #[test]
    fn a_replaced_file_is_whole() {
        let t = std::env::temp_dir().join("pilox-setup-replace");
        std::fs::create_dir_all(&t).unwrap();
        let to = t.join("b.exe");
        std::fs::write(&to, b"older").unwrap();
        replace(&to, b"new").unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert!(!t.join("b.new").exists());
        std::fs::remove_file(to).unwrap();
        std::fs::remove_dir(&t).unwrap();
    }
}
