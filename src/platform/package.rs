//! What is different when Pilox comes from the Microsoft Store (an MSIX package made by
//! scripts/store.ps1). Windows then keeps the exe in a folder whose name changes with every
//! version, gives the program private copies of %AppData% and HKCU that no other program sees,
//! and has a startup switch of its own (platform/autostart.rs).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::Packaging::Appx::{
    GetCurrentPackageFamilyName, GetCurrentPackagePath,
};

use super::instance;

/// The name other programs start Pilox by (packaging/store/AppxManifest.xml, the alias).
const ALIAS: &str = "pilox.exe";

/// A string from one of the package calls: the length first, then the text.
fn ask(f: impl Fn(&mut u32, Option<windows::core::PWSTR>) -> bool) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    f(&mut len, Some(windows::core::PWSTR(buf.as_mut_ptr())))
        .then(|| String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1).min(buf.len())]))
}

/// The package this exe belongs to. A Pilox started by another packaged program can carry that
/// program's identity, so the exe has to lie in the package's own folder. Pure.
fn own<'a>(family: &'a str, folder: &str, exe: &Path) -> Option<&'a str> {
    let inside = !folder.is_empty()
        && exe.to_string_lossy().to_lowercase().starts_with(&format!(
            "{}\\",
            folder.trim_end_matches('\\').to_lowercase()
        ));
    (inside && !family.is_empty()).then_some(family)
}

/// The Store package's family name, read once.
pub fn family() -> Option<&'static str> {
    static FAMILY: OnceLock<Option<String>> = OnceLock::new();
    FAMILY
        .get_or_init(|| {
            // SAFETY: both calls write at most `len` characters into the caller's buffer.
            let name = ask(|n, p| unsafe { GetCurrentPackageFamilyName(n, p) } == ERROR_SUCCESS)?;
            // SAFETY: as above.
            let folder = ask(|n, p| unsafe { GetCurrentPackagePath(n, p) } == ERROR_SUCCESS)?;
            own(&name, &folder, &std::env::current_exe().ok()?).map(str::to_owned)
        })
        .as_deref()
}

/// Pilox runs from its Store package.
pub fn packaged() -> bool {
    family().is_some()
}

/// The package's own data folder, which other programs can read too: a wallpaper or a file
/// dragged out of the shelf has to be found by explorer. None outside a package.
pub fn data_root() -> Option<PathBuf> {
    let family = family()?;
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(local)
            .join("Packages")
            .join(family)
            .join("LocalState"),
    )
}

/// The path other programs start Pilox by (the agents' hooks). It stays the same through
/// updates.
pub fn exe_for_others() -> std::io::Result<PathBuf> {
    match (packaged(), std::env::var_os("LOCALAPPDATA")) {
        (true, Some(local)) => Ok(PathBuf::from(local)
            .join("Microsoft\\WindowsApps")
            .join(ALIAS)),
        _ => std::env::current_exe(),
    }
}

/// The first start of the Store version beside an older download of Pilox: the owner's settings
/// and lists come along. Copies files only; the old ones stay. Main thread, before the log.
pub fn move_in() {
    let (Some(root), Some(old)) = (data_root(), std::env::var_os("APPDATA")) else {
        return;
    };
    let name = instance::app_dir_name();
    let (from, to) = (PathBuf::from(old).join(&name), root.join(&name));
    if !to.exists() {
        copy_files(&from, &to);
    }
}

fn copy_files(from: &Path, to: &Path) {
    let Ok(list) = std::fs::read_dir(from) else {
        return;
    };
    if std::fs::create_dir_all(to).is_err() {
        return;
    }
    for e in list.flatten() {
        let name = e.file_name();
        let log = name.to_string_lossy().ends_with(".log");
        if !log && e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::copy(e.path(), to.join(name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_package_the_exe_lies_in_counts() {
        let dir = "C:\\Program Files\\WindowsApps\\Pilox_1.0.0.0_x64__abc";
        let exe = |s: &str| PathBuf::from(s);
        assert_eq!(
            own("Pilox_abc", dir, &exe(&format!("{dir}\\pilox.exe"))),
            Some("Pilox_abc")
        );
        assert_eq!(
            own(
                "Pilox_abc",
                dir,
                &exe(&format!("{}\\PILOX.EXE", dir.to_uppercase()))
            ),
            Some("Pilox_abc")
        );
        // Started by another Store app; a folder that only begins the same.
        assert_eq!(own("Other_x", dir, &exe("D:\\Pilox\\pilox.exe")), None);
        assert_eq!(
            own("Pilox_abc", dir, &exe(&format!("{dir}2\\pilox.exe"))),
            None
        );
        assert_eq!(own("Pilox_abc", "", &exe("C:\\pilox.exe")), None);
    }

    #[test]
    fn outside_a_package_nothing_changes() {
        assert!(!packaged() && data_root().is_none());
        assert_eq!(exe_for_others().unwrap(), std::env::current_exe().unwrap());
    }

    #[test]
    fn an_older_download_brings_its_files_but_not_its_log() {
        let t = std::env::temp_dir().join(format!("pilox-move-{}", std::process::id()));
        let (from, to) = (t.join("old"), t.join("new\\Pilox"));
        std::fs::create_dir_all(from.join("webview")).unwrap();
        std::fs::write(from.join("settings.json"), b"{}").unwrap();
        std::fs::write(from.join("pilox.log"), b"x").unwrap();
        copy_files(&from, &to);
        assert!(to.join("settings.json").is_file() && from.join("settings.json").is_file());
        assert!(!to.join("pilox.log").exists() && !to.join("webview").exists());
        std::fs::remove_dir_all(&t).unwrap();
    }
}
