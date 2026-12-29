//! Monitor selection and window placement (ARCHITECTURE §5.2). Both windows cover the same
//! rectangle, horizontally centred on the chosen monitor's top-centre anchor with their top on
//! the monitor's top edge. Notch vs Floating only moves the island inside that rectangle.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::BOOL;
use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_CMONITORS};

/// Window size: the largest island state (420 x 300 DIP), ears, and the shadow's blur and offset.
pub const WINDOW_W_DIP: f32 = 520.0;
pub const WINDOW_H_DIP: f32 = 360.0;
/// Monitors considered for `MonitorPick::Index`.
const MAX_MONITORS: usize = 16;

/// `--dpi` (pictures of a test instance): everything is drawn for this scale instead of the
/// monitor's. 0: the monitor's.
static DRAW_AT: AtomicU32 = AtomicU32::new(0);

/// Main thread, before the first window.
pub fn draw_at(dpi: u32) {
    DRAW_AT.store(dpi.clamp(96, 960), Ordering::Relaxed);
}

fn drawn_at(monitors: u32) -> u32 {
    match DRAW_AT.load(Ordering::Relaxed) {
        0 => monitors,
        forced => forced,
    }
}

/// Which monitor hosts the island (settings.json `monitor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MonitorPick {
    #[default]
    Primary,
    /// The monitor under the cursor when the layout is computed.
    Cursor,
    /// Zero-based index in enumeration order; falls back to the primary monitor.
    Index(u32),
}

/// Placement of the two windows in physical pixels, plus the DIP scale used inside them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Physical pixels per DIP (dpi / 96).
    pub scale: f32,
}

impl Layout {
    pub fn dpi(&self) -> u32 {
        (self.scale * 96.0).round() as u32
    }
}

/// Pure placement on a monitor rectangle at `dpi`, shifted by `offset_x_dip` (test aid).
pub fn place(monitor: RECT, dpi: u32, offset_x_dip: f32) -> Layout {
    let scale = dpi.max(96) as f32 / 96.0;
    let width = (WINDOW_W_DIP * scale).round() as i32;
    let height = (WINDOW_H_DIP * scale).round() as i32;
    let anchor_x =
        monitor.left + (monitor.right - monitor.left) / 2 + (offset_x_dip * scale).round() as i32;
    Layout {
        x: anchor_x - width / 2,
        y: monitor.top,
        width,
        height,
        scale,
    }
}

/// Displays on the desktop (at least 1).
pub fn count() -> usize {
    // SAFETY: a plain metric query with no pointers.
    let n = unsafe { GetSystemMetrics(SM_CMONITORS) };
    n.max(1) as usize
}

/// Which entry of `count` enumerated monitors `pick` selects (None = use the primary).
pub fn pick_index(pick: MonitorPick, count: usize) -> Option<usize> {
    match pick {
        MonitorPick::Index(i) if (i as usize) < count => Some(i as usize),
        _ => None,
    }
}

struct Found {
    monitors: [HMONITOR; MAX_MONITORS],
    count: usize,
}

unsafe extern "system" fn collect(h: HMONITOR, _dc: HDC, _rc: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `&mut Found` passed to EnumDisplayMonitors below, alive for the
    // whole enumeration, and only this callback touches it.
    let found = unsafe { &mut *(data.0 as *mut Found) };
    if found.count < MAX_MONITORS {
        found.monitors[found.count] = h;
        found.count += 1;
    }
    BOOL(1)
}

/// Every monitor's rectangle `[l, t, r, b]`, physical px (at most MAX_MONITORS).
pub fn all() -> Vec<[i32; 4]> {
    let mut found = Found {
        monitors: [HMONITOR::default(); MAX_MONITORS],
        count: 0,
    };
    // SAFETY: the callback only writes into `found`, which outlives the call.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut found as *mut Found as isize),
        )
    };
    found.monitors[..found.count]
        .iter()
        .filter_map(|&m| {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `info` is a correctly sized MONITORINFO living for the call.
            let ok = unsafe { GetMonitorInfoW(m, &mut info) }.as_bool();
            let r = info.rcMonitor;
            ok.then_some([r.left, r.top, r.right, r.bottom])
        })
        .collect()
}

fn chosen_monitor(pick: MonitorPick) -> HMONITOR {
    match pick {
        MonitorPick::Primary => {}
        MonitorPick::Cursor => {
            let mut pt = POINT::default();
            // SAFETY: out-pointer is a live local.
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                // SAFETY: plain lookup; NEAREST always returns a monitor.
                return unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
            }
        }
        MonitorPick::Index(_) => {
            let mut found = Found {
                monitors: [HMONITOR::default(); MAX_MONITORS],
                count: 0,
            };
            // SAFETY: the callback only writes into `found`, which outlives the call.
            let _ = unsafe {
                EnumDisplayMonitors(
                    None,
                    None,
                    Some(collect),
                    LPARAM(&mut found as *mut Found as isize),
                )
            };
            if let Some(i) = pick_index(pick, found.count) {
                return found.monitors[i];
            }
        }
    }
    // SAFETY: (0,0) with MONITOR_DEFAULTTOPRIMARY always yields the primary monitor handle.
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

/// The chosen monitor's work area (physical pixels) and DIP scale: where desktop widgets live.
pub fn work_layout(pick: MonitorPick) -> Layout {
    let hmon = chosen_monitor(pick);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a correctly sized MONITORINFO living for the duration of the call.
    let rc = if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    };
    let (mut dx, mut dy) = (96u32, 96u32);
    // SAFETY: both out-pointers are locals valid for the call.
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.is_err() {
        dx = 96;
    }
    let dx = drawn_at(dx);
    Layout {
        x: rc.left,
        y: rc.top,
        width: (rc.right - rc.left).max(1),
        height: (rc.bottom - rc.top).max(1),
        scale: dx.max(96) as f32 / 96.0,
    }
}

/// The chosen monitor's full rectangle (physical pixels) and DIP scale: where the bottom notch
/// sits (on the monitor edge, under the auto-hidden taskbar).
pub fn monitor_layout(pick: MonitorPick) -> Layout {
    let hmon = chosen_monitor(pick);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a correctly sized MONITORINFO living for the duration of the call.
    let rc = if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        info.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    let (mut dx, mut dy) = (96u32, 96u32);
    // SAFETY: both out-pointers are locals valid for the call.
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.is_err() {
        dx = 96;
    }
    let dx = drawn_at(dx);
    Layout {
        x: rc.left,
        y: rc.top,
        width: (rc.right - rc.left).max(1),
        height: (rc.bottom - rc.top).max(1),
        scale: dx.max(96) as f32 / 96.0,
    }
}

/// Computes the layout on the chosen monitor.
pub fn current_layout(pick: MonitorPick, offset_x_dip: f32) -> Layout {
    let hmon = chosen_monitor(pick);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a correctly sized MONITORINFO living for the duration of the call.
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool();
    let rc = if ok {
        info.rcMonitor
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };
    let (mut dx, mut dy) = (96u32, 96u32);
    // SAFETY: both out-pointers are locals valid for the call.
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.is_err() {
        dx = 96;
    }
    let dx = drawn_at(dx);
    place(rc, dx, offset_x_dip)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FHD: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    #[test]
    fn placement_is_top_centre_in_physical_pixels() {
        let l = place(FHD, 144, 0.0);
        assert_eq!((l.width, l.height, l.scale), (780, 540, 1.5));
        assert_eq!(l.x + l.width / 2, 960);
        assert_eq!(l.y, 0);
        assert_eq!(l.dpi(), 144);
    }

    #[test]
    fn offset_and_secondary_monitors() {
        let l = place(FHD, 144, 400.0);
        assert_eq!(l.x + l.width / 2, 960 + 600);
        let right = RECT {
            left: 1920,
            top: -200,
            right: 3840,
            bottom: 880,
        };
        let l = place(right, 96, 0.0);
        assert_eq!((l.x + l.width / 2, l.y), (2880, -200));
        assert_eq!(place(FHD, 0, 0.0).scale, 1.0, "bogus DPI clamps to 96");
    }

    #[test]
    fn monitor_index_falls_back_to_primary() {
        assert_eq!(pick_index(MonitorPick::Index(1), 2), Some(1));
        assert_eq!(pick_index(MonitorPick::Index(2), 2), None);
        assert_eq!(pick_index(MonitorPick::Primary, 3), None);
        assert_eq!(pick_index(MonitorPick::Cursor, 3), None);
    }
}
