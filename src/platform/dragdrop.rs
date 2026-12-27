//! File shelf drag and drop (ARCHITECTURE §9.3). The proxy window is an OLE drop target; its
//! callbacks run on T0 inside OLE's message handling and only read the dropped data and post an
//! `AppEvent` (docs/RULES.md §3). File-system items are kept as paths (no copy); virtual items
//! (FileGroupDescriptorW + FileContents: browser images, mail attachments) are read into memory
//! during the drop, because their source may not outlive it, and written to disk by T2.
//! Drag-out builds a shell data object from the items' PIDLs and runs `DoDragDrop`, which is a
//! modal loop: the window procedure runs it outside any app-state borrow (`Reply::DragOut`).

use windows::core::{implement, Ref, Result, BOOL, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HGLOBAL, HWND, POINTL, S_OK,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT, FORMATETC, STGMEDIUM,
    TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK,
    DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, CLSID_DragDropHelper, IDragSourceHelper, ILFree, IShellItemArray,
    SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
};

use super::clipread::parse_hdrop;

const CF_HDROP: u16 = 15;
/// Items read from one drop (the shelf keeps 64).
pub const MAX_ITEMS: usize = 64;
/// Bytes read from virtual items in one drop.
pub const MAX_VIRTUAL_BYTES: usize = 64 * 1024 * 1024;
/// Size of one FILEDESCRIPTORW (packed).
const DESCRIPTOR: usize = 592;

/// One dropped item.
pub enum Dropped {
    /// A file-system item, kept by reference.
    Path(String),
    /// A virtual item's name (file name only) and contents, spooled by T2.
    Virtual { name: String, bytes: Vec<u8> },
}

/// A pointer place, screen px.
pub type Place = (i32, i32);

/// What the drop target reports (posted as `AppEvent`s by the sink).
pub enum DropEvent {
    Enter(Place),
    /// The drag moved a few pixels on.
    Over(Place),
    Leave,
    Dropped(Vec<Dropped>, Place),
}

impl std::fmt::Debug for DropEvent {
    // Counts only: dropped paths never reach the log (docs/RULES.md §7).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DropEvent::Enter(_) => f.write_str("Enter"),
            DropEvent::Over(_) => f.write_str("Over"),
            DropEvent::Leave => f.write_str("Leave"),
            DropEvent::Dropped(items, _) => write!(f, "Dropped({})", items.len()),
        }
    }
}

pub type Sink = fn(DropEvent);

#[implement(IDropTarget)]
struct Target {
    sink: Sink,
    /// Where the last `Enter` or `Over` was reported (OLE calls DragOver without a pause).
    at: std::cell::Cell<Place>,
}

/// Moves shorter than this are not reported, px.
const STEP: i32 = 4;

fn set_effect(p: *mut DROPEFFECT, e: DROPEFFECT) {
    if !p.is_null() {
        // SAFETY: OLE passes a valid in/out pointer for the duration of the call.
        unsafe { *p = e };
    }
}

// The shelf references files: it accepts a drop as copy (or link), never as a move.
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        _data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        set_effect(effect, DROPEFFECT_COPY);
        self.at.set((pt.x, pt.y));
        (self.sink)(DropEvent::Enter((pt.x, pt.y)));
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        set_effect(effect, DROPEFFECT_COPY);
        let (x, y) = self.at.get();
        if (pt.x - x).abs() >= STEP || (pt.y - y).abs() >= STEP {
            self.at.set((pt.x, pt.y));
            (self.sink)(DropEvent::Over((pt.x, pt.y)));
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        (self.sink)(DropEvent::Leave);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let items = data.ok().map(read_items).unwrap_or_default();
        set_effect(
            effect,
            if items.is_empty() {
                DROPEFFECT_NONE
            } else {
                DROPEFFECT_COPY
            },
        );
        (self.sink)(DropEvent::Dropped(items, (pt.x, pt.y)));
        Ok(())
    }
}

/// RegisterDragDrop on the proxy; revoked on drop.
pub struct Registration {
    /// The proxy window, owned by the app, which drops this before its windows.
    hwnd: HWND,
    target: IDropTarget,
}

impl Registration {
    pub fn register(hwnd: HWND, sink: Sink) -> Result<Self> {
        let target: IDropTarget = Target {
            sink,
            at: std::cell::Cell::new((0, 0)),
        }
        .into();
        // SAFETY: live proxy window on this (OLE-initialised STA) thread.
        unsafe { RegisterDragDrop(hwnd, &target)? };
        Ok(Self { hwnd, target })
    }

    /// The registered target (the shelf demo feeds it a data object, as OLE would).
    pub fn target(&self) -> &IDropTarget {
        &self.target
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: balances the successful RegisterDragDrop on the same window.
        unsafe {
            let _ = RevokeDragDrop(self.hwnd);
        }
    }
}

fn format(cf: u16, tymed: i32, index: i32) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: index,
        tymed: tymed as u32,
    }
}

/// Copies an HGLOBAL medium's bytes (capped).
fn global_bytes(h: HGLOBAL, max: usize) -> Option<Vec<u8>> {
    // SAFETY: the medium is live until ReleaseStgMedium; read only while locked, within size.
    unsafe {
        let n = GlobalSize(h);
        if n == 0 || n > max {
            return None;
        }
        let p = GlobalLock(h) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, n).to_vec();
        let _ = GlobalUnlock(h);
        Some(v)
    }
}

/// GetData for one HGLOBAL format.
fn hglobal_data(data: &IDataObject, cf: u16, index: i32, max: usize) -> Option<Vec<u8>> {
    let f = format(cf, TYMED_HGLOBAL.0, index);
    // SAFETY: the medium returned by GetData is released exactly once below.
    unsafe {
        let mut m: STGMEDIUM = data.GetData(&f).ok()?;
        let r = if m.tymed == TYMED_HGLOBAL.0 as u32 {
            global_bytes(m.u.hGlobal, max)
        } else {
            None
        };
        ReleaseStgMedium(&mut m);
        r
    }
}

/// Reads up to `max` bytes of FileContents item `index` (HGLOBAL or IStream).
fn file_contents(data: &IDataObject, cf: u16, index: i32, max: usize) -> Option<Vec<u8>> {
    let f = format(cf, TYMED_HGLOBAL.0 | TYMED_ISTREAM.0, index);
    // SAFETY: the medium returned by GetData is released exactly once below; the stream is
    // only read through its own interface while the medium is alive.
    unsafe {
        let mut m: STGMEDIUM = data.GetData(&f).ok()?;
        let r = if m.tymed == TYMED_HGLOBAL.0 as u32 {
            global_bytes(m.u.hGlobal, max)
        } else if m.tymed == TYMED_ISTREAM.0 as u32 {
            m.u.pstm.as_ref().and_then(|s| {
                let mut out = Vec::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let mut got = 0u32;
                    let hr = s.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut got));
                    if hr.is_err() || got == 0 || out.len() + got as usize > max {
                        break;
                    }
                    out.extend_from_slice(&buf[..got as usize]);
                }
                (!out.is_empty()).then_some(out)
            })
        } else {
            None
        };
        ReleaseStgMedium(&mut m);
        r
    }
}

fn clipboard_format(name: PCWSTR) -> u16 {
    // SAFETY: constant NUL-terminated name.
    unsafe { RegisterClipboardFormatW(name) as u16 }
}

/// File names of a FILEGROUPDESCRIPTORW (bytes). Names are reduced to their last component
/// and cleaned of path characters (they become file names under `shelf\`). Pure.
pub fn parse_group_descriptor(b: &[u8]) -> Vec<String> {
    if b.len() < 4 {
        return Vec::new();
    }
    let n = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
    (0..n.min(MAX_ITEMS))
        .map_while(|i| {
            let start = 4 + i * DESCRIPTOR + 72;
            let raw = b.get(start..start + 520)?;
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .take_while(|u| *u != 0)
                .collect();
            Some(safe_name(&String::from_utf16_lossy(&units)))
        })
        .collect()
}

/// The last path component with characters Windows forbids in names replaced; never empty,
/// never a dot name. Pure.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['\\', '/']).next().unwrap_or("");
    let cleaned: String = last
        .chars()
        .map(|c| {
            if "<>:\"|?*".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '.') {
        "item".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Reads a drop: CF_HDROP paths, else virtual items.
pub fn read_items(data: &IDataObject) -> Vec<Dropped> {
    if let Some(paths) =
        hglobal_data(data, CF_HDROP, -1, 4 * 1024 * 1024).and_then(|b| parse_hdrop(&b))
    {
        return paths
            .into_iter()
            .take(MAX_ITEMS)
            .map(Dropped::Path)
            .collect();
    }
    let group = clipboard_format(windows::core::w!("FileGroupDescriptorW"));
    let contents = clipboard_format(windows::core::w!("FileContents"));
    let Some(desc) = hglobal_data(data, group, -1, 1024 * 1024) else {
        return Vec::new();
    };
    let mut budget = MAX_VIRTUAL_BYTES;
    let mut out = Vec::new();
    for (i, name) in parse_group_descriptor(&desc).into_iter().enumerate() {
        if let Some(bytes) = file_contents(data, contents, i as i32, budget) {
            budget -= bytes.len();
            out.push(Dropped::Virtual { name, bytes });
        }
    }
    out
}

/// A shell data object for `paths` (the drag-out payload; also the shelf demo's drop).
pub fn data_object(paths: &[String]) -> Result<IDataObject> {
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::with_capacity(paths.len());
    let result = (|| {
        for p in paths.iter().take(MAX_ITEMS) {
            let mut pidl = std::ptr::null_mut();
            // SAFETY: NUL-terminated name; the PIDL is freed below with ILFree.
            unsafe { SHParseDisplayName(&HSTRING::from(p.as_str()), None, &mut pidl, 0, None)? };
            pidls.push(pidl);
        }
        let list: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
        // SAFETY: every PIDL is a live absolute PIDL from SHParseDisplayName.
        let array: IShellItemArray = unsafe { SHCreateShellItemArrayFromIDLists(&list)? };
        // SAFETY: plain shell call on a live item array.
        unsafe { array.BindToHandler(None, &BHID_DataObject) }
    })();
    for p in pidls {
        // SAFETY: each PIDL came from SHParseDisplayName and is freed once.
        unsafe { ILFree(Some(p as *const _)) };
    }
    result
}

#[implement(IDropSource)]
struct Source;

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Runs the drag-out modal loop for `paths` (T0, outside any app-state borrow). Returns true
/// when something accepted the drop.
pub fn drag_out(hwnd: HWND, paths: &[String]) -> bool {
    let Ok(data) = data_object(paths) else {
        return false;
    };
    // The drag image comes from the shell helper (a generic file image for the items).
    // SAFETY: in-process COM activation on the STA; the helper only reads the data object.
    if let Ok(helper) = unsafe {
        CoCreateInstance::<_, IDragSourceHelper>(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)
    } {
        // SAFETY: live window and data object.
        let _ = unsafe { helper.InitializeFromWindow(Some(hwnd), None, &data) };
    }
    let source: IDropSource = Source.into();
    let mut effect = DROPEFFECT_NONE;
    // SAFETY: modal OLE loop on this STA thread with live data object and source.
    let hr = unsafe {
        DoDragDrop(
            &data,
            &source,
            DROPEFFECT_COPY | DROPEFFECT_LINK,
            &mut effect,
        )
    };
    hr == DRAGDROP_S_DROP && effect != DROPEFFECT_NONE
}

/// Feeds a data object to the registered target as OLE would for a drop (enter, over, drop):
/// the scripted half of the shelf gate (no input injection).
pub fn simulate_drop(target: &IDropTarget, data: &IDataObject) -> Result<()> {
    let pt = POINTL::default();
    let mut effect = DROPEFFECT_COPY | DROPEFFECT_LINK;
    // SAFETY: in-process calls on our own target with a live data object.
    unsafe {
        target.DragEnter(data, MK_LBUTTON, pt, &mut effect)?;
        target.DragOver(MK_LBUTTON, pt, &mut effect)?;
        target.Drop(data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_file_names() {
        assert_eq!(safe_name("photo.jpg"), "photo.jpg");
        assert_eq!(safe_name("C:\\a\\b\\c.txt"), "c.txt");
        assert_eq!(safe_name("..\\..\\evil"), "evil");
        assert_eq!(safe_name("what?.png"), "what_.png");
        assert_eq!(safe_name(".."), "item");
        assert_eq!(safe_name("  "), "item");
        assert_eq!(safe_name("name. "), "name");
    }

    #[test]
    fn group_descriptor_names() {
        let mut b = 2u32.to_le_bytes().to_vec();
        for name in ["a.png", "sub\\b.txt"] {
            let mut d = vec![0u8; DESCRIPTOR];
            for (i, u) in name.encode_utf16().enumerate() {
                d[72 + i * 2..74 + i * 2].copy_from_slice(&u.to_le_bytes());
            }
            b.extend_from_slice(&d);
        }
        assert_eq!(parse_group_descriptor(&b), vec!["a.png", "b.txt"]);
        assert!(parse_group_descriptor(&b[..10]).is_empty());
    }
}
