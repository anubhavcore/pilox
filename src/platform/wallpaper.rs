//! The desktop picture through Windows itself (`IDesktopWallpaper`, ARCHITECTURE §9.17): Pilox
//! hands a file over and has no part in showing it. The owner's own wallpaper is written to
//! `wallpaper-original.json` before the first change, with a copy of the picture as Windows
//! keeps it, and put back exactly. T2 only: every call goes to explorer.

use std::path::{Path, PathBuf};

use windows::core::{Result, HSTRING, PCWSTR, PWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_LOCAL_SERVER};
use windows::Win32::UI::Shell::{
    DesktopWallpaper, IDesktopWallpaper, DESKTOP_WALLPAPER_POSITION, DWPOS_FILL,
};

use crate::log;
use crate::modules::wallpaper::{original_json, parse_original, Original};

const FILE: &str = "wallpaper-original.json";
const COPY: &str = "wallpaper-original.img";

/// A string the shell allocated, copied and freed.
///
/// # Safety
/// `p` came from a COM call that hands its memory over.
unsafe fn taken(p: PWSTR) -> String {
    // SAFETY: the caller's invariant; read once, then freed once.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    }
}

fn desktop() -> Result<IDesktopWallpaper> {
    // SAFETY: a plain activation of the shell's object.
    unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_LOCAL_SERVER) }
}

fn read(d: &IDesktopWallpaper) -> Result<Original> {
    let mut o = Original::default();
    // SAFETY: calls on a live object; every returned string is taken over by `taken`.
    unsafe {
        if let Ok(p) = d.GetWallpaper(PCWSTR::null()) {
            o.all = taken(p);
        }
        for i in 0..d.GetMonitorDevicePathCount()?.min(16) {
            // A monitor that is remembered but not attached has no picture to read.
            let Ok(id) = d.GetMonitorDevicePathAt(i) else {
                continue;
            };
            let id = taken(id);
            if let Ok(p) = d.GetWallpaper(&HSTRING::from(id.as_str())) {
                o.pictures.push((id, taken(p)));
            }
        }
        o.position = d.GetPosition()?.0;
    }
    Ok(o)
}

/// The picture as Windows keeps it, in case the owner's file is gone by the time it is wanted.
fn kept_copy() -> Option<PathBuf> {
    let p = Path::new(&std::env::var_os("APPDATA")?)
        .join("Microsoft\\Windows\\Themes\\TranscodedWallpaper");
    p.is_file().then_some(p)
}

/// Shows `file` on every monitor. The owner's own wallpaper is saved in `dir` first; without
/// that nothing is changed.
pub fn set(file: &str, dir: &Path) -> Result<()> {
    let d = desktop()?;
    let kept = dir.join(FILE);
    let saved = std::fs::read(&kept).ok().and_then(|b| parse_original(&b));
    let mut o = match saved {
        Some(o) => o,
        None => {
            let _ = std::fs::create_dir_all(dir);
            if let Some(c) = kept_copy() {
                let _ = std::fs::copy(c, dir.join(COPY));
            }
            read(&d)?
        }
    };
    o.ours = file.to_owned();
    std::fs::write(&kept, original_json(&o))
        .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_ACCESSDENIED))?;
    // SAFETY: calls on a live object with strings that outlive them; a null monitor is all.
    unsafe {
        d.SetWallpaper(PCWSTR::null(), &HSTRING::from(file))?;
        d.SetPosition(DWPOS_FILL)
    }
}

/// Puts the owner's own wallpaper back, unless the owner has chosen another in Windows since.
/// Does nothing when Pilox changed nothing.
pub fn restore(dir: &Path) -> Result<()> {
    let kept = dir.join(FILE);
    let Some(o) = std::fs::read(&kept).ok().and_then(|b| parse_original(&b)) else {
        return Ok(());
    };
    let d = desktop()?;
    let now = read(&d)?;
    let still_ours = now
        .pictures
        .iter()
        .any(|(_, p)| p.eq_ignore_ascii_case(&o.ours));
    if still_ours {
        let copy = dir.join(COPY);
        // The owner's file, or Windows' copy of it when the file is gone.
        let source = |p: &str| {
            if p.is_empty() || Path::new(p).is_file() {
                Some(HSTRING::from(p))
            } else {
                copy.is_file().then(|| HSTRING::from(copy.as_path()))
            }
        };
        if !o.all.is_empty() {
            if let Some(p) = source(&o.all) {
                // SAFETY: a call on a live object with a string that outlives it.
                unsafe { d.SetWallpaper(PCWSTR::null(), &p)? };
            }
        } else {
            for (monitor, picture) in &o.pictures {
                let Some(p) = source(picture) else {
                    continue;
                };
                // SAFETY: as above.
                if let Err(e) = unsafe { d.SetWallpaper(&HSTRING::from(monitor.as_str()), &p) } {
                    // A monitor that is not attached now.
                    log!("wallpaper: one monitor not restored {:?}", e.code());
                }
            }
        }
        // SAFETY: as above.
        unsafe { d.SetPosition(DESKTOP_WALLPAPER_POSITION(o.position))? };
    }
    let _ = std::fs::remove_file(&kept);
    log!("wallpaper: the owner's own is back (was ours={still_ours})");
    Ok(())
}
