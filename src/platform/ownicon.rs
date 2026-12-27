//! Pilox's own icon out of its exe (build.rs puts it there under id 1), in the size asked for.

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, LoadImageW, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON,
    SYSTEM_METRICS_INDEX,
};

/// build.rs, RT_GROUP_ICON.
const ID: PCWSTR = PCWSTR(std::ptr::without_provenance(1));

/// An icon of its own size, destroyed on drop.
pub struct Icon(pub HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: made by LoadImageW without LR_SHARED and owned by this value alone.
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}

/// As large as the tray and a title bar want it at the scale of window `hwnd`.
pub fn small(hwnd: isize) -> Result<Icon> {
    load(hwnd, SM_CXSMICON)
}

/// As large as the taskbar and Alt+Tab want it at the scale of window `hwnd`.
pub fn large(hwnd: isize) -> Result<Icon> {
    load(hwnd, SM_CXICON)
}

fn load(hwnd: isize, size: SYSTEM_METRICS_INDEX) -> Result<Icon> {
    // SAFETY: queries on our own window and module; the resource id is in the exe.
    unsafe {
        let dpi = GetDpiForWindow(HWND(hwnd as *mut core::ffi::c_void)).max(96);
        let px = GetSystemMetricsForDpi(size, dpi).max(16);
        let module = GetModuleHandleW(None)?;
        let h = LoadImageW(Some(module.into()), ID, IMAGE_ICON, px, px, LR_DEFAULTCOLOR)?;
        Ok(Icon(HICON(h.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exe_has_its_icon() {
        assert!(!small(0).unwrap().0.is_invalid());
        assert!(!large(0).unwrap().0.is_invalid());
    }
}
