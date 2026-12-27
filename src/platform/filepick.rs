//! The Open dialog (`IFileOpenDialog`) on a short-lived STA thread of its own: the launcher's
//! Add App, the Photo card's Choose photo and Choose folder, Send to phone's files. Its result
//! comes back through a callback that posts an event, so T0 never runs the dialog's modal loop
//! or waits on it.

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_NODEREFERENCELINKS, FOS_PICKFOLDERS,
    SIGDN_FILESYSPATH,
};

use crate::log;

/// What the dialog offers: its title and one file-type filter (name, pattern list).
pub struct Filter {
    pub title: &'static str,
    pub name: PCWSTR,
    pub spec: PCWSTR,
}

// SAFETY: the two PCWSTRs point at static strings (`w!` literals), read only by the dialog.
unsafe impl Send for Filter {}

/// A file of one type, a folder (its title), or any number of files of any type (its title and
/// how many are kept).
enum Ask {
    File(Filter),
    Folder(&'static str),
    Files(&'static str, usize),
}

/// The item's file-system path.
///
/// # Safety
/// `item` is a live shell item on this STA thread.
unsafe fn path_of(item: &IShellItem) -> Option<String> {
    // SAFETY: the caller's invariant; the returned string is freed with CoTaskMemFree once
    // copied.
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        path
    }
}

fn run(owner: isize, ask: &Ask) -> windows::core::Result<Vec<String>> {
    let _com = super::ComSta::init();
    // SAFETY: COM calls on a dialog object created and used on this STA thread only; the
    // filter strings are static; the returned path is freed with CoTaskMemFree once copied.
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let opts = dlg.GetOptions()?
            | FOS_NOCHANGEDIR
            | FOS_FORCEFILESYSTEM
            | FOS_FILEMUSTEXIST
            | FOS_NODEREFERENCELINKS;
        let title = match ask {
            Ask::File(f) => {
                dlg.SetOptions(opts)?;
                let filters = [COMDLG_FILTERSPEC {
                    pszName: f.name,
                    pszSpec: f.spec,
                }];
                dlg.SetFileTypes(&filters)?;
                f.title
            }
            Ask::Folder(title) => {
                dlg.SetOptions(opts | FOS_PICKFOLDERS)?;
                title
            }
            Ask::Files(title, _) => {
                dlg.SetOptions(opts | FOS_ALLOWMULTISELECT)?;
                title
            }
        };
        dlg.SetTitle(&HSTRING::from(title))?;
        let parent = (owner != 0).then_some(HWND(owner as *mut core::ffi::c_void));
        if dlg.Show(parent).is_err() {
            // Cancelled (or closed): nothing chosen.
            return Ok(Vec::new());
        }
        if let Ask::Files(_, max) = ask {
            let items = dlg.GetResults()?;
            let n = (items.GetCount()? as usize).min(*max);
            let mut paths = Vec::with_capacity(n);
            for i in 0..n {
                if let Some(p) = path_of(&items.GetItemAt(i as u32)?) {
                    paths.push(p);
                }
            }
            return Ok(paths);
        }
        Ok(path_of(&dlg.GetResult()?).into_iter().collect())
    }
}

/// Opens the dialog on its own STA thread and returns at once; `done` gets the chosen path
/// (None: cancelled or failed) on that thread. `owner` is a window of ours (raw value, owned
/// by T0 for the process lifetime; the dialog only parents itself to it) or 0. False when the
/// thread could not start.
pub fn open(owner: isize, f: Filter, done: impl FnOnce(Option<String>) + Send + 'static) -> bool {
    spawn(owner, Ask::File(f), |v| done(v.into_iter().next()))
}

/// The same dialog choosing a folder (titled `title`); `done` gets its path.
pub fn open_folder(
    owner: isize,
    title: &'static str,
    done: impl FnOnce(Option<String>) + Send + 'static,
) -> bool {
    spawn(owner, Ask::Folder(title), |v| done(v.into_iter().next()))
}

/// The same dialog choosing any number of files of any type (titled `title`); `done` gets the
/// first `max` paths (none: cancelled or failed).
pub fn open_files(
    owner: isize,
    title: &'static str,
    max: usize,
    done: impl FnOnce(Vec<String>) + Send + 'static,
) -> bool {
    spawn(owner, Ask::Files(title, max), done)
}

fn spawn(owner: isize, ask: Ask, done: impl FnOnce(Vec<String>) + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name("pilox-pick".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let chosen = run(owner, &ask).unwrap_or_else(|e| {
                log!("filepick: dialog failed {:?}", e.code());
                Vec::new()
            });
            done(chosen);
        })
        .is_ok()
}
