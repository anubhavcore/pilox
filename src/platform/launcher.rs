//! Settings › Remote › Launcher apps (Step 9b): which common apps this PC has (read on T2, for
//! the quick-add chips) and the Add App picker, the Open dialog on a short-lived STA thread of
//! its own (platform/filepick.rs) whose result comes back as an event (T0 never waits on a
//! modal loop).

use windows::core::{w, PWSTR};
use windows::Win32::UI::Shell::{
    AssocQueryStringW, ASSOCF_IS_PROTOCOL, ASSOCSTR, ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME,
};

use super::filepick::{self, Filter};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::modules::deck::DeckEvent;
use crate::store::settings::LaunchItem;

/// The quick-add candidates, in chip order: (name, where to look). Capped by its length.
pub const COMMON: [&str; 6] = [
    "Browser",
    "Terminal",
    "File Explorer",
    "VS Code",
    "Notepad",
    "Calculator",
];

fn env_path(var: &str, rest: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(var).map(|v| std::path::PathBuf::from(v).join(rest))
}

fn first_existing(paths: &[Option<std::path::PathBuf>]) -> Option<String> {
    paths
        .iter()
        .flatten()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

fn assoc(what: ASSOCSTR) -> Option<String> {
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    // SAFETY: the buffer and its length in characters are live locals for the call.
    let r = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            what,
            w!("http"),
            w!("open"),
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if r.is_err() {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n]))
}

/// The common apps installed here, each with the target the launcher opens. T2 (file
/// existence checks and one association query).
pub fn common_apps() -> Vec<LaunchItem> {
    let mut out = Vec::with_capacity(COMMON.len());
    for name in COMMON {
        let target = match name {
            // The default http handler: whatever the owner browses with.
            "Browser" => assoc(ASSOCSTR_EXECUTABLE).filter(|p| std::path::Path::new(p).is_file()),
            "Terminal" => {
                first_existing(&[env_path("LOCALAPPDATA", "Microsoft\\WindowsApps\\wt.exe")])
            }
            "File Explorer" => first_existing(&[env_path("WINDIR", "explorer.exe")]),
            "VS Code" => first_existing(&[
                env_path("LOCALAPPDATA", "Programs\\Microsoft VS Code\\Code.exe"),
                env_path("ProgramFiles", "Microsoft VS Code\\Code.exe"),
            ]),
            "Notepad" => first_existing(&[
                env_path("LOCALAPPDATA", "Microsoft\\WindowsApps\\notepad.exe"),
                env_path("WINDIR", "System32\\notepad.exe"),
            ]),
            "Calculator" => first_existing(&[env_path("WINDIR", "System32\\calc.exe")]),
            _ => None,
        };
        if let Some(target) = target {
            let name = match name {
                "Browser" => assoc(ASSOCSTR_FRIENDLYAPPNAME).unwrap_or_else(|| name.to_owned()),
                _ => name.to_owned(),
            };
            out.push(LaunchItem { name, target });
        }
    }
    log!("launcher: common apps found={}", out.len());
    out
}

/// Folders walked below each Start menu `Programs` folder, at most.
const MAX_DEPTH: usize = 3;
/// Directory entries looked at in one walk, at most (a guard against a huge tree).
const MAX_VISITED: usize = 4000;

/// Pilox Remote's Add sheet (Remote Phase 4A): the common apps found here, then every Start
/// menu shortcut (this user's and all users') and every other app in Start's All apps (Store
/// apps such as Claude have no shortcut file), one per name, sorted by name, at most `max`.
/// Uninstallers, documents and web links are left out. Only what this PC lists can be pinned
/// from the phone. T2.
pub fn catalog(max: usize) -> Vec<LaunchItem> {
    let mut out = common_apps();
    let mut links = Vec::new();
    let mut visited = 0;
    for root in [
        env_path("APPDATA", r"Microsoft\Windows\Start Menu\Programs"),
        env_path("ProgramData", r"Microsoft\Windows\Start Menu\Programs"),
    ]
    .into_iter()
    .flatten()
    {
        walk(&root, 0, &mut visited, &mut links);
    }
    let shortcuts = links.len();
    links.extend(
        all_apps_isolated()
            .iter()
            .filter_map(|(name, id)| all_apps_item(name, id)),
    );
    links.sort_by_key(|l: &LaunchItem| l.name.to_lowercase());
    for l in links {
        if out.len() >= max {
            break;
        }
        if !out.iter().any(|o| o.name.eq_ignore_ascii_case(&l.name)) {
            out.push(l);
        }
    }
    out.truncate(max);
    log!(
        "launcher: catalog apps={} shortcuts={shortcuts} all_apps={}",
        out.len(),
        links_from_all_apps(&out)
    );
    out
}

/// How many entries came from Start's All apps (their target is an AppsFolder parsing name).
fn links_from_all_apps(list: &[LaunchItem]) -> usize {
    list.iter()
        .filter(|l| l.target.starts_with(APPS_FOLDER))
        .count()
}

/// What ShellExecute opens for an app of Start's All apps: its parsing name below this.
const APPS_FOLDER: &str = r"shell:AppsFolder\";
/// Apps read from Start's All apps at most, and the helper's output at most (bytes).
const MAX_ALL_APPS: usize = 600;
const MAX_ALL_APPS_BYTES: u64 = 256 * 1024;

/// A launcher entry for one app of Start's All apps (name, parsing name), or None for what is
/// not an app to pin: an uninstaller, a web link, a document. A packaged app's id
/// (`Claude_pzs8sxrjxfjjc!Claude`) or a registered app id (`Microsoft.Windows.Explorer`) is
/// kept; a path is kept only when it names an executable. Pure.
pub fn all_apps_item(name: &str, id: &str) -> Option<LaunchItem> {
    let (name, id) = (name.trim(), id.trim());
    let bad = |s: &str| s.is_empty() || s.chars().any(char::is_control);
    if bad(name) || bad(id) || id.contains("://") || name.to_lowercase().contains("uninstall") {
        return None;
    }
    if id.contains('\\') || id.contains('/') {
        let ext = std::path::Path::new(id)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        if ext.as_deref() != Some("exe") {
            return None;
        }
    }
    Some(LaunchItem {
        name: name.to_owned(),
        target: format!("{APPS_FOLDER}{id}"),
    })
}

/// Start's All apps as (name, parsing name), read in a child process (`pilox.exe --apps`):
/// the AppsFolder namespace stays resident in the process that loads it, so it never loads in Pilox. Blocking (T2); empty when the child fails.
fn all_apps_isolated() -> Vec<(String, String)> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let Ok(exe) = std::env::current_exe() else {
        return Vec::new();
    };
    let Ok(mut child) = Command::new(exe)
        .arg("--apps")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let mut text = String::new();
    if let Some(out) = child.stdout.take() {
        let _ = out.take(MAX_ALL_APPS_BYTES).read_to_string(&mut text);
    }
    let _ = child.wait();
    text.lines()
        .take(MAX_ALL_APPS)
        .filter_map(|l| l.split_once('\t'))
        .map(|(n, id)| (n.to_owned(), id.to_owned()))
        .collect()
}

/// `pilox.exe --apps`: the child half of `all_apps_isolated`, one "name<TAB>parsing name" line
/// per app of Start's All apps (at most `MAX_ALL_APPS`). Exit code 0 when the folder could be
/// read.
pub fn apps_main() -> i32 {
    use std::io::Write;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem,
        KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    };
    let clean = |s: String| s.replace(['\t', '\n', '\r'], " ");
    // SAFETY: shell calls on objects created here; every string GetDisplayName allocates is
    // copied and freed once with CoTaskMemFree.
    let read = |item: &IShellItem, sigdn| unsafe {
        item.GetDisplayName(sigdn).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        })
    };
    // SAFETY: as above; `one` has room for the single item Next returns.
    let items: IEnumShellItems = match unsafe {
        SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
            .and_then(|f| f.BindToHandler(None, &BHID_EnumItems))
    } {
        Ok(i) => i,
        Err(_) => return 1,
    };
    let mut out = std::io::stdout().lock();
    for _ in 0..MAX_ALL_APPS {
        let mut one = [None];
        let mut got = 0u32;
        // SAFETY: one slot and its count.
        let _ = unsafe { items.Next(&mut one, Some(&mut got)) };
        let Some(item) = one[0].take().filter(|_| got == 1) else {
            break;
        };
        let (Some(name), Some(id)) = (
            read(&item, SIGDN_NORMALDISPLAY),
            read(&item, SIGDN_PARENTRELATIVEPARSING),
        ) else {
            continue;
        };
        if writeln!(out, "{}\t{}", clean(name), clean(id)).is_err() {
            return 1;
        }
    }
    i32::from(out.flush().is_err())
}

fn walk(dir: &std::path::Path, depth: usize, visited: &mut usize, out: &mut Vec<LaunchItem>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        *visited += 1;
        if *visited > MAX_VISITED {
            return;
        }
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() && depth < MAX_DEPTH => walk(&path, depth + 1, visited, out),
            Ok(t) if t.is_file() => {
                if let Some(item) = path.to_str().and_then(item_for) {
                    if !item.name.to_lowercase().contains("uninstall") {
                        out.push(item);
                    }
                }
            }
            _ => {}
        }
    }
}

/// What a launcher entry starts: a shortcut's target, an executable itself; None for anything
/// else (a URI, a packaged app). T2 (a shell link object for shortcuts).
pub fn exe_of(target: &str) -> Option<String> {
    let lower = target.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        return Some(target.to_owned());
    }
    if !lower.ends_with(".lnk") {
        return None;
    }
    read_link(target)?.exe
}

/// What a `.lnk` file says about the app it starts.
#[derive(Default)]
pub struct Link {
    /// None: it points into the shell's own folders.
    pub exe: Option<String>,
    pub args: String,
    /// The place of its picture, `file,index`.
    pub icon: Option<String>,
    /// Its AppUserModelID.
    pub id: Option<String>,
}

/// Reads a `.lnk` file; None when it is not one. T2.
pub fn read_link(target: &str) -> Option<Link> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let text = |buf: &[u16]| {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n]))
    };
    let mut buf = [0u16; 1024];
    // SAFETY: a shell link object created and released here; every call writes at most the
    // buffer's length, NUL-terminated; no find-data is asked for.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(target), STGM_READ)
            .ok()?;
        let read = |ok: windows::core::Result<()>, buf: &mut [u16]| {
            let t = ok.ok().and_then(|()| text(buf));
            buf.fill(0);
            t
        };
        let ok = link.GetPath(&mut buf, std::ptr::null_mut(), 0);
        let exe = read(ok, &mut buf);
        let ok = link.GetArguments(&mut buf);
        let args = read(ok, &mut buf).unwrap_or_default();
        let mut index = 0;
        let ok = link.GetIconLocation(&mut buf, &mut index);
        let icon = read(ok, &mut buf).map(|file| format!("{file},{index}"));
        let id = link
            .cast::<IPropertyStore>()
            .ok()
            .and_then(|s| super::appbar::app_property(&s, super::appbar::APP_ID));
        Some(Link {
            exe,
            args,
            icon,
            id,
        })
    }
}

/// Which of these launcher targets runs now: by executable name, or for a Store app (its
/// target names a package's app id) by the app id of a process that owns one of these app
/// windows. T2.
pub fn running(targets: &[String], window_pids: &[u32]) -> Vec<bool> {
    let procs = super::procs::snapshot();
    let packaged = targets.iter().any(|t| store_app_id(t).is_some());
    let ids: Vec<String> = if packaged {
        window_pids
            .iter()
            .filter_map(|&pid| super::procs::app_user_model_id(pid))
            .collect()
    } else {
        Vec::new()
    };
    targets
        .iter()
        .map(|t| {
            if let Some(id) = store_app_id(t) {
                return ids.contains(&id);
            }
            exe_of(t)
                .and_then(|exe| {
                    std::path::Path::new(&exe)
                        .file_name()
                        .map(|f| f.to_string_lossy().to_lowercase())
                })
                .is_some_and(|name| procs.iter().any(|p| p.name == name))
        })
        .collect()
}

/// A Store app's AppUserModelID from its launcher target (`shell:AppsFolder\<family>!<app>`),
/// lowercased; None for any other target. Pure.
pub fn store_app_id(target: &str) -> Option<String> {
    let (head, id) = (
        target.get(..APPS_FOLDER.len())?,
        target.get(APPS_FOLDER.len()..)?,
    );
    (head.eq_ignore_ascii_case(APPS_FOLDER) && id.contains('!') && !id.contains('\\'))
        .then(|| id.to_lowercase())
}

/// The entry a picked file becomes: its name without the extension, and its path. Pure.
pub fn item_for(path: &str) -> Option<LaunchItem> {
    let p = std::path::Path::new(path);
    let ext = p.extension()?.to_string_lossy().to_ascii_lowercase();
    if ext != "exe" && ext != "lnk" {
        return None;
    }
    let name = p.file_stem()?.to_string_lossy().into_owned();
    (!name.is_empty()).then(|| LaunchItem {
        name,
        target: path.to_owned(),
    })
}

/// Opens the picker on its own STA thread and returns at once; the choice (or None) arrives
/// as `DeckEvent::LauncherPicked`. `owner` is the Settings window (raw value, owned by T0 for
/// the process lifetime; the dialog only parents itself to it). False when the thread could
/// not start.
pub fn pick(owner: isize) -> bool {
    let apps = Filter {
        title: "Add an app to the launcher",
        name: w!("Apps and shortcuts"),
        spec: w!("*.exe;*.lnk"),
    };
    filepick::open(owner, apps, |p| {
        let chosen = p.and_then(|p| item_for(&p));
        log!("launcher: picker closed chosen={}", chosen.is_some());
        post_event(AppEvent::Deck(DeckEvent::LauncherPicked(chosen)));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_app_ids_come_from_apps_folder_targets() {
        assert_eq!(
            store_app_id(r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude").as_deref(),
            Some("claude_pzs8sxrjxfjjc!claude")
        );
        assert_eq!(
            store_app_id(r"shell:AppsFolder\Microsoft.Windows.Explorer"),
            None
        );
        assert_eq!(store_app_id(r"C:\Tools\a!b.exe"), None);
        assert_eq!(store_app_id("shell:"), None);
    }

    #[test]
    fn all_apps_keep_apps_and_drop_the_rest() {
        let claude = all_apps_item("Claude", "Claude_pzs8sxrjxfjjc!Claude").unwrap();
        assert_eq!(
            claude.target,
            r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude"
        );
        assert!(all_apps_item("File Explorer", "Microsoft.Windows.Explorer").is_some());
        let exe = r"{6D809377-6AF0-444B-8957-A3773F02200E}\Tool\tool.exe";
        assert!(all_apps_item("Tool", exe).is_some());
        for (name, id) in [
            (
                "Help",
                r"{6D809377-6AF0-444B-8957-A3773F02200E}\Tool\readme.txt",
            ),
            ("Website", "https://example.com/"),
            ("Uninstall Tool", "Tool.Uninstall"),
            ("", "App!App"),
            ("App", ""),
            ("Bad\nName", "App!App"),
        ] {
            assert!(all_apps_item(name, id).is_none(), "{name:?} {id:?}");
        }
    }

    #[test]
    fn picked_files_become_entries() {
        let i = item_for("C:\\Tools\\My App.exe").unwrap();
        assert_eq!(
            (i.name.as_str(), i.target.as_str()),
            ("My App", "C:\\Tools\\My App.exe")
        );
        assert_eq!(item_for("C:\\x\\Shortcut.LNK").unwrap().name, "Shortcut");
        assert!(item_for("C:\\x\\notes.txt").is_none());
        assert!(item_for("C:\\x\\noext").is_none());
    }
}
