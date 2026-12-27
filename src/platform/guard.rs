//! Gives the Windows taskbar back whatever happens to Pilox (ARCHITECTURE §9.15): the restore
//! rule with its file, and the guard, a child process (`pilox.exe --guard <pid> <folder>`) that
//! is there only while the dock is on. A crash inside a DLL or an end by Task Manager runs none
//! of Pilox's code, and would leave the owner with neither a dock nor a taskbar. The guard waits
//! for Pilox's process to end; when the restore file is still there then, it does what Pilox
//! would have done at its exit. No window, no COM, no threads of its own, no log.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};

use super::{appbar, instance, procs, OwnedHandle};
use crate::log;
use crate::modules::taskbar::{
    bar_shows, decide, parse_restore, restore_json, Trigger, RESTORE_FILE,
};

pub const FLAG: &str = "--guard";

/// The restore rule, applied: the Windows taskbar's auto-hide state, whether it shows, and the
/// file in `dir` that remembers the owner's state. `original` is that state as this run knows it,
/// for a file that is gone or cannot be read. Asks explorer and waits for it: T2, the guard, and
/// T0 only when Windows ends the session. False when nothing was done, because the file could not
/// be written: without it a crash could not be repaired.
pub fn apply(trigger: Trigger, enabled: bool, dir: &Path, original: &mut Option<u32>) -> bool {
    let file = dir.join(RESTORE_FILE);
    let left = std::fs::read(&file).ok();
    let read = left.as_deref().and_then(parse_restore);
    let saved = read.or(*original);
    let current = appbar::taskbar_state();
    let d = decide(trigger, enabled, saved, current);
    let shows = bar_shows(trigger, enabled, left.is_some());
    // A file that went away or was damaged while the dock was on is written again.
    let again = saved.filter(|_| shows == Some(false) && read.is_none());
    let save = d.save.or(again);
    if let Some(state) = save {
        let _ = std::fs::create_dir_all(dir);
        if let Err(e) = std::fs::write(&file, restore_json(state)) {
            log!("taskbar: restore file not written: {}", e.kind());
            return false;
        }
    }
    *original = if d.clear { None } else { save.or(saved) };
    if let Some(state) = d.set_state {
        appbar::set_taskbar_state(state);
    }
    // The state first: explorer may show the bar again when it changes.
    if let Some(on) = shows {
        appbar::show_taskbar(on);
    }
    if d.clear || shows == Some(true) {
        let _ = std::fs::remove_file(&file);
    }
    log!(
        "taskbar: {trigger:?} enabled={enabled} state {current} -> {} saved={saved:?}",
        appbar::taskbar_state()
    );
    true
}

/// T2's hold on the Windows taskbar while the dock is on.
#[derive(Default)]
pub struct Bar {
    /// The owner's own state (see `apply`).
    original: Option<u32>,
    guard: Option<Guard>,
}

impl Bar {
    /// `apply`, with the guard there for as long as the taskbar is hidden.
    pub fn rule(&mut self, trigger: Trigger, enabled: bool, dir: &Path) {
        let hides = bar_shows(trigger, enabled, false) == Some(false);
        if hides && !self.guard.as_mut().is_some_and(Guard::alive) {
            // Before the taskbar goes: from then on somebody has to bring it back.
            match Guard::start(dir) {
                Ok(g) => self.guard = Some(g),
                Err(e) => log!("taskbar: guard not started: {}", e.kind()),
            }
        }
        let done = apply(trigger, enabled, dir, &mut self.original);
        if !(hides && done) {
            self.guard = None;
        }
    }
}

/// The running guard of this process; it ends with this value.
struct Guard(Child);

impl Guard {
    /// `dir`: where the restore file is.
    fn start(dir: &Path) -> std::io::Result<Self> {
        let mut c = Command::new(std::env::current_exe()?);
        c.arg(FLAG).arg(std::process::id().to_string()).arg(dir);
        if instance::test() {
            c.arg(instance::FLAG);
        }
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(Self)
    }

    fn alive(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The process and the folder in the guard's arguments. Pure.
fn parse(args: &[String]) -> Option<(u32, PathBuf)> {
    match args {
        [flag, pid, dir, ..] if flag == FLAG && !dir.is_empty() => {
            Some((pid.parse().ok()?, PathBuf::from(dir)))
        }
        _ => None,
    }
}

/// `pilox.exe --guard <pid> <folder>`: the child half. Returns the exit code.
pub fn child_main(args: &[String]) -> i32 {
    let Some((pid, dir)) = parse(args) else {
        return 2;
    };
    if let Some(pilox) = running(pid) {
        // It only waits from here on: what start-up touched goes back.
        super::trim_working_set();
        super::wait_any(&[pilox.raw()], None);
    }
    // Pilox removes the file when it has put the taskbar back itself.
    if dir.join(RESTORE_FILE).is_file() {
        apply(Trigger::Exit, false, &dir, &mut None);
    }
    0
}

/// Pilox's process, None when it is gone already (the number may belong to another program by
/// then).
fn running(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: asks for a handle that can only be waited on; it is owned at once.
    let h: HANDLE = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok()?;
    let h = OwnedHandle(h);
    let me = procs::image_path(std::process::id())?;
    let it = procs::image_path(pid)?;
    me.eq_ignore_ascii_case(&it).then_some(h)
}

/// What Windows starts Pilox with after a crash; it changes nothing but a line in the log.
pub const RESTARTED: &str = "--restarted";

/// Windows starts Pilox again after a crash or a hang it had to end (not after a restart of the
/// PC: "Start with Windows" is the owner's own switch).
pub fn restart_after_crash() {
    use windows::core::HSTRING;
    use windows::Win32::System::Recovery::{RegisterApplicationRestart, RESTART_NO_REBOOT};
    let args = HSTRING::from(RESTARTED);
    // SAFETY: the string lives for the call; Windows keeps the request with this process.
    if let Err(e) = unsafe { RegisterApplicationRestart(&args, RESTART_NO_REBOOT) } {
        log!("restart after a crash not registered: {:?}", e.code());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guards_arguments() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse(&a(&["--guard", "42", "C:\\Pilox data", "--test-instance"])),
            Some((42, PathBuf::from("C:\\Pilox data")))
        );
        for bad in [
            &["--guard"][..],
            &["--guard", "42"],
            &["--guard", "x", "C:\\d"],
            &["--guard", "42", ""],
            &["--video", "42", "C:\\d"],
        ] {
            assert_eq!(parse(&a(bad)), None, "{bad:?}");
        }
    }

    /// The guard in this process, on a folder of the test's own: Pilox "ended" already. Without
    /// a restore file it must not touch the taskbar, so this runs on any PC.
    #[test]
    fn without_a_restore_file_the_guard_leaves_the_taskbar_alone() {
        let dir = std::env::temp_dir().join(format!("pilox-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let args = [FLAG, "0", dir.to_str().unwrap()].map(String::from);
        assert_eq!(child_main(&args), 0);
        assert_eq!(child_main(&args[..2]), 2, "no folder");
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn only_a_live_process_of_this_program_is_waited_for() {
        assert!(running(std::process::id()).is_some());
        // The System process: never this program.
        assert!(running(4).is_none());
        assert!(running(0).is_none());
    }
}
