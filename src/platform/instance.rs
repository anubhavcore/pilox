//! Test instances (Phase 9.2 step 0). The owner runs a copy of Pilox while builders test, so a
//! scripted run started with `--test-instance` must share nothing with it: every name Pilox owns
//! across processes (the single-instance mutex, the agents pipe, the ETW session, the Run value)
//! and the data folder (settings, log) carry a suffix. Without the flag nothing changes.

use std::sync::atomic::{AtomicBool, Ordering};

static TEST: AtomicBool = AtomicBool::new(false);

/// The flag the scripts pass, anywhere in the arguments (the `--hook` client takes it after its
/// own arguments).
pub const FLAG: &str = "--test-instance";

/// Reads the flag once, before the log, the hook client or any named object. Main thread.
pub fn init(args: &[String]) {
    TEST.store(is_test(args), Ordering::Relaxed);
}

/// Whether `args` ask for a test instance. Pure.
pub fn is_test(args: &[String]) -> bool {
    args.iter().any(|a| a == FLAG)
}

pub fn test() -> bool {
    TEST.load(Ordering::Relaxed)
}

/// `name` with the test suffix appended when this is a test instance. Pure over the flag.
pub fn named(name: &str) -> String {
    suffixed(name, test())
}

/// Pure core of [`named`].
pub fn suffixed(name: &str, test: bool) -> String {
    if test {
        format!("{name}.test")
    } else {
        name.to_owned()
    }
}

/// `named` as a NUL-terminated wide string for Win32.
pub fn wide(name: &str) -> Vec<u16> {
    named(name).encode_utf16().chain(Some(0)).collect()
}

/// The folder under %AppData%: `Pilox`, or `Pilox.test` for a test instance.
pub fn app_dir_name() -> String {
    named("Pilox")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_anywhere_in_the_arguments() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_test(&a(&["--demo", "10", "--test-instance"])));
        assert!(is_test(&a(&["--hook", "codex", "{}", "--test-instance"])));
        assert!(!is_test(&a(&["--demo", "10"])));
        assert!(!is_test(&a(&["--test-instance-x"])));
    }

    #[test]
    fn suffix_only_for_tests() {
        assert_eq!(
            suffixed("Local\\Pilox.SingleInstance", false),
            "Local\\Pilox.SingleInstance"
        );
        assert_eq!(
            suffixed("Local\\Pilox.SingleInstance", true),
            "Local\\Pilox.SingleInstance.test"
        );
        assert_eq!(
            suffixed(r"\\.\pipe\pilox.agents", true),
            r"\\.\pipe\pilox.agents.test"
        );
    }
}
