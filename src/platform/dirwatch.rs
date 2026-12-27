//! One overlapped ReadDirectoryChangesW on a folder, owned by T2 (the export watch, ARCHITECTURE
//! §9.9). T2 waits on `event()` next to its job queue; `changed()` reports whether the watched
//! file name was touched and re-arms the read. Dropping cancels the read and closes the folder.

use std::path::Path;

use windows::core::{Result, HSTRING};
use windows::Win32::Foundation::{ERROR_IO_INCOMPLETE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::ResetEvent;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::{Event, OwnedHandle};

/// Notification buffer in DWORDs (4 KB; FILE_NOTIFY_INFORMATION needs DWORD alignment). An
/// overflow (more changes than fit) is reported as "changed".
const BUF_WORDS: usize = 1024;

pub struct DirWatch {
    // Field order is drop order after `Drop::drop` has cancelled the read.
    folder: OwnedHandle,
    event: Event,
    /// Boxed so their addresses stay fixed while the kernel writes to them.
    ov: Box<OVERLAPPED>,
    buf: Box<[u32; BUF_WORDS]>,
    /// Lower-case file name compared against the notifications.
    name: String,
    pending: bool,
}

/// True when a FILE_NOTIFY_INFORMATION chain in `bytes` names `name` (case-insensitive).
/// Pure over the buffer; tested with a hand-built chain.
pub fn names_file(bytes: &[u8], name: &str) -> bool {
    let header = std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName);
    let mut off = 0usize;
    loop {
        if off + header > bytes.len() {
            return false;
        }
        let word = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let next = word(off) as usize;
        let len = word(off + 8) as usize;
        let start = off + header;
        if start + len > bytes.len() {
            return false;
        }
        let units: Vec<u16> = bytes[start..start + len]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        if String::from_utf16_lossy(&units).to_lowercase() == name {
            return true;
        }
        if next == 0 {
            return false;
        }
        off += next;
    }
}

impl DirWatch {
    /// Watches `dir` for size, write-time and name changes of `file_name`.
    pub fn new(dir: &Path, file_name: &str) -> Result<Self> {
        // SAFETY: a NUL-terminated path for the call; the handle is wrapped immediately.
        let h = unsafe {
            CreateFileW(
                &HSTRING::from(dir.as_os_str()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )?
        };
        let folder = OwnedHandle(h);
        let event = Event::new(true)?;
        let mut w = Self {
            folder,
            ov: Box::new(OVERLAPPED {
                hEvent: event.raw(),
                ..Default::default()
            }),
            event,
            buf: Box::new([0; BUF_WORDS]),
            name: file_name.to_lowercase(),
            pending: false,
        };
        w.arm()?;
        Ok(w)
    }

    pub fn event(&self) -> HANDLE {
        self.event.raw()
    }

    fn arm(&mut self) -> Result<()> {
        // SAFETY: the event is a live manual-reset event owned by self.
        unsafe { ResetEvent(self.event.raw())? };
        let filter =
            FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME;
        // SAFETY: the folder was opened for overlapped listing; the buffer and OVERLAPPED are
        // boxed and outlive the read (Drop cancels and waits for it before freeing them).
        unsafe {
            ReadDirectoryChangesW(
                self.folder.raw(),
                self.buf.as_mut_ptr().cast(),
                (BUF_WORDS * 4) as u32,
                false,
                filter,
                None,
                Some(&mut *self.ov),
                None,
            )?;
        }
        self.pending = true;
        Ok(())
    }

    /// After the event signalled: whether the file was touched (or the buffer overflowed).
    /// Re-arms the read. Ok(false) when the read has not completed.
    pub fn changed(&mut self) -> Result<bool> {
        let mut n = 0u32;
        // SAFETY: the OVERLAPPED belongs to the read issued by `arm` on this handle.
        let r = unsafe { GetOverlappedResult(self.folder.raw(), &*self.ov, &mut n, false) };
        if let Err(e) = r {
            if e.code() == ERROR_IO_INCOMPLETE.to_hresult() {
                return Ok(false);
            }
            self.pending = false;
            return Err(e);
        }
        self.pending = false;
        let hit = if n == 0 {
            true
        } else {
            // SAFETY: the kernel wrote `n` bytes into the buffer, which is BUF_WORDS * 4 long.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    self.buf.as_ptr().cast::<u8>(),
                    (n as usize).min(BUF_WORDS * 4),
                )
            };
            names_file(bytes, &self.name)
        };
        self.arm()?;
        Ok(hit)
    }
}

impl Drop for DirWatch {
    fn drop(&mut self) {
        if self.pending {
            let mut n = 0u32;
            // SAFETY: cancels this handle's own read, then waits for its completion so the
            // kernel no longer writes into the buffer that is about to be freed.
            unsafe {
                let _ = CancelIoEx(self.folder.raw(), Some(&*self.ov));
                let _ = GetOverlappedResult(self.folder.raw(), &*self.ov, &mut n, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(next: u32, name: &str) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut b = Vec::new();
        b.extend_from_slice(&next.to_le_bytes());
        b.extend_from_slice(&3u32.to_le_bytes()); // FILE_ACTION_MODIFIED
        b.extend_from_slice(&((units.len() * 2) as u32).to_le_bytes());
        for u in units {
            b.extend_from_slice(&u.to_le_bytes());
        }
        while b.len() % 4 != 0 {
            b.push(0);
        }
        b
    }

    #[test]
    fn notification_chains_are_matched_by_name() {
        let first = record(0, "other.txt");
        let mut chain = record(first.len() as u32, "other.txt");
        chain.extend(record(0, "Final Cut.MP4"));
        assert!(names_file(&chain, "final cut.mp4"));
        assert!(!names_file(&first, "final cut.mp4"));
        assert!(
            !names_file(&chain[..10], "final cut.mp4"),
            "truncated header"
        );
        let mut bad = record(0, "final cut.mp4");
        bad[8] = 0xFF; // a length past the end
        assert!(!names_file(&bad, "final cut.mp4"));
        assert!(!names_file(&[], "x"));
    }
}
