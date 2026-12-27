//! WebView2 child processes of this Pilox (ARCHITECTURE §9.13): after a drawer closes, any
//! `msedgewebview2.exe` whose parent chain leads to this process is terminated by PID. Nothing
//! else is ever touched: other apps' WebView2 processes have other parents. T2 only.

use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, FILETIME, HANDLE, STILL_ACTIVE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};

use super::OwnedHandle;

pub const WEBVIEW_EXE: &str = "msedgewebview2.exe";
/// Processes read from one snapshot: capped.
const MAX_PROCS: usize = 8192;

/// One process: id, parent id, lower-case image name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
}

/// The full path of a process's executable (limited query access: works for most processes
/// of other users too); None when it cannot be read.
pub fn image_path(pid: u32) -> Option<String> {
    // SAFETY: limited query access to read the image name; the handle is owned at once.
    let h =
        OwnedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: a live process handle and a local buffer with its length.
    unsafe {
        QueryFullProcessImageNameW(
            h.raw(),
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// An executable's own name for itself ("Google Chrome" for chrome.exe): the version
/// resource's FileDescription in its first language, else None.
pub fn file_description(path: &str) -> Option<String> {
    use windows::core::{w, HSTRING};
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    /// Version resources are a few KB; a larger one is not read.
    const MAX_VERSION: u32 = 256 * 1024;
    let wide = HSTRING::from(path);
    // SAFETY: the version block is a local buffer of the size the first call reported; every
    // pointer VerQueryValueW returns points into that buffer, which outlives its reads, and is
    // read only within the length it reports.
    unsafe {
        let size = GetFileVersionInfoSizeW(&wide, None);
        if size == 0 || size > MAX_VERSION {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&wide, None, size, block.as_mut_ptr().cast()).ok()?;
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(
            block.as_ptr().cast(),
            w!(r"\VarFileInfo\Translation"),
            &mut p,
            &mut len,
        )
        .as_bool()
            || p.is_null()
            || len < 4
        {
            return None;
        }
        let lang = std::ptr::read_unaligned(p as *const u16);
        let cp = std::ptr::read_unaligned((p as *const u16).add(1));
        let q = HSTRING::from(format!(
            r"\StringFileInfo\{lang:04x}{cp:04x}\FileDescription"
        ));
        if !VerQueryValueW(block.as_ptr().cast(), &q, &mut p, &mut len).as_bool()
            || p.is_null()
            || len == 0
        {
            return None;
        }
        let text = std::slice::from_raw_parts(p as *const u16, len as usize);
        let n = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        let s = String::from_utf16_lossy(&text[..n]).trim().to_owned();
        (!s.is_empty()).then_some(s)
    }
}

/// Whether a process with this id runs (true when Windows will not say). Never blocks.
pub fn alive(pid: u32) -> bool {
    // SAFETY: limited query access; the handle is owned at once.
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => {
            let h = OwnedHandle(h);
            let mut code = 0u32;
            // SAFETY: a live process handle and a local out value.
            unsafe { GetExitCodeProcess(h.raw(), &mut code) }.is_err()
                || code == STILL_ACTIVE.0 as u32
        }
        // An id nobody has is an invalid parameter; anything else (access) says it exists.
        Err(e) => e.code() != ERROR_INVALID_PARAMETER.to_hresult(),
    }
}

/// A packaged app's AppUserModelID for a process (`Claude_pzs8sxrjxfjjc!Claude`), lowercased;
/// None for a process that is not a packaged app or cannot be opened.
pub fn app_user_model_id(pid: u32) -> Option<String> {
    use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    // SAFETY: limited query access; the handle is owned at once.
    let h =
        OwnedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    let mut buf = [0u16; 130];
    let mut len = buf.len() as u32;
    // SAFETY: a live process handle and a local buffer with its length in characters.
    let r = unsafe {
        GetApplicationUserModelId(
            h.raw(),
            &mut len,
            Some(windows::core::PWSTR(buf.as_mut_ptr())),
        )
    };
    if r.is_err() || len == 0 {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]).to_lowercase())
}

/// The WebView2 processes below `root`: children of `root` named `msedgewebview2.exe`, their
/// such children, and so on. A process whose parent id is in the set but was created before
/// that parent (a reused id) is checked by the caller with creation times. Pure.
pub fn webview_descendants(procs: &[Proc], root: u32) -> Vec<u32> {
    let mut found: Vec<u32> = Vec::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for c in procs
            .iter()
            .filter(|c| c.parent == p && c.pid != root && c.name == WEBVIEW_EXE)
        {
            if !found.contains(&c.pid) && found.len() < MAX_PROCS {
                found.push(c.pid);
                frontier.push(c.pid);
            }
        }
    }
    found
}

/// The ancestors of `pid`, nearest first, as (pid, name), at most `max`. A parent id that is
/// reused by a younger process cannot be told apart here; the agents module only uses the
/// chain to find a window to focus. Pure.
pub fn ancestors(procs: &[Proc], pid: u32, max: usize) -> Vec<(u32, String)> {
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut cur = pid;
    while out.len() < max {
        let Some(me) = procs.iter().find(|p| p.pid == cur) else {
            break;
        };
        let Some(parent) = procs.iter().find(|p| p.pid == me.parent) else {
            break;
        };
        if parent.pid == 0 || parent.pid == pid || out.iter().any(|(p, _)| *p == parent.pid) {
            break;
        }
        out.push((parent.pid, parent.name.clone()));
        cur = parent.pid;
    }
    out
}

/// Every process in the system (name lower-cased).
pub fn snapshot() -> Vec<Proc> {
    let mut out = Vec::new();
    // SAFETY: the snapshot handle is wrapped at once; the entry is a correctly sized local.
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let snap = OwnedHandle(h);
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap.raw(), &mut e).is_ok();
        while ok && out.len() < MAX_PROCS {
            let len = e
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(e.szExeFile.len());
            out.push(Proc {
                pid: e.th32ProcessID,
                parent: e.th32ParentProcessID,
                name: String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase(),
            });
            ok = Process32NextW(snap.raw(), &mut e).is_ok();
        }
    }
    out
}

fn creation_time(h: HANDLE) -> Option<u64> {
    let (mut c, mut x, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: a live process handle with query rights; four local out-parameters.
    unsafe { GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u).ok()? };
    Some((u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime))
}

/// This process's creation time.
fn own_creation() -> Option<u64> {
    // SAFETY: the pseudo handle of the current process needs no closing.
    creation_time(unsafe { GetCurrentProcess() })
}

/// Terminates the WebView2 processes below this Pilox. Each is opened by PID and checked to
/// have started after Pilox (a PID reused by an unrelated process is left alone). Returns how
/// many were terminated.
pub fn reap_webview_children() -> usize {
    let Some(born) = own_creation() else {
        return 0;
    };
    let me = std::process::id();
    let mut n = 0;
    for pid in webview_descendants(&snapshot(), me) {
        // SAFETY: OpenProcess by id; the handle is wrapped at once and closed on drop.
        let h = unsafe {
            OpenProcess(
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
        };
        let Ok(h) = h else {
            continue;
        };
        let owned = OwnedHandle(h);
        if creation_time(owned.raw()).is_some_and(|t| t >= born) {
            // SAFETY: a live handle opened with PROCESS_TERMINATE for this exact process.
            if unsafe { TerminateProcess(owned.raw(), 1) }.is_ok() {
                n += 1;
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, name: &str) -> Proc {
        Proc {
            pid,
            parent,
            name: name.into(),
        }
    }

    #[test]
    fn ancestors_walk_up_and_stop_on_cycles() {
        let procs = vec![
            p(10, 9, "pilox.exe"),
            p(9, 8, "bash.exe"),
            p(8, 7, "node.exe"),
            p(7, 1, "windowsterminal.exe"),
            p(1, 0, "explorer.exe"),
            p(20, 21, "a.exe"),
            p(21, 20, "b.exe"),
        ];
        let a = ancestors(&procs, 10, 8);
        let pids: Vec<u32> = a.iter().map(|x| x.0).collect();
        assert_eq!(pids, vec![9, 8, 7, 1]);
        assert_eq!(a[1].1, "node.exe");
        assert_eq!(ancestors(&procs, 10, 2).len(), 2);
        assert_eq!(
            ancestors(&procs, 20, 8),
            vec![(21, "b.exe".to_string())],
            "a cycle ends"
        );
        assert!(ancestors(&procs, 99, 8).is_empty());
    }

    #[test]
    fn only_webview_processes_below_this_pilox() {
        let procs = [
            p(100, 4, "pilox.exe"),
            p(200, 100, WEBVIEW_EXE), // browser
            p(201, 200, WEBVIEW_EXE), // renderer
            p(202, 200, WEBVIEW_EXE), // gpu
            p(203, 201, WEBVIEW_EXE), // nested
            p(300, 100, "pilox.exe"), // sampler child: not WebView2
            p(301, 300, WEBVIEW_EXE), // below a non-WebView2 child: not ours to take
            p(400, 999, WEBVIEW_EXE), // the owner's app's WebView2
            p(401, 400, WEBVIEW_EXE),
            p(500, 5, "msedge.exe"),
        ];
        let mut d = webview_descendants(&procs, 100);
        d.sort_unstable();
        assert_eq!(d, vec![200, 201, 202, 203]);
        assert!(webview_descendants(&procs, 7).is_empty());
        // A cycle of parent ids (reused PIDs) terminates.
        let cyc = [
            p(10, 11, WEBVIEW_EXE),
            p(11, 10, WEBVIEW_EXE),
            p(12, 1, "pilox.exe"),
        ];
        assert_eq!(webview_descendants(&cyc, 10), vec![11]);
    }
}
