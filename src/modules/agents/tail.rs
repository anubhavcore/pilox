//! The generic agent log tail (ARCHITECTURE §9.2): a file other CLIs append hook lines to
//! (settings.json `agents.log_file`). T2 watches the file's folder with ReadDirectoryChangesW
//! (platform/dirwatch.rs) and reads only what was appended since the last change; each complete
//! line goes through the same parser as the pipe's. Cold: exists only while a file is named.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::hook::{self, MAX_LINE};
use super::AgentEvent;
use crate::event::{post_event, AppEvent};
use crate::platform::dirwatch::DirWatch;

/// Bytes read per change: capped (a burst beyond it is read on the next change).
const MAX_READ: usize = 64 * 1024;

pub struct Tail {
    watch: DirWatch,
    path: PathBuf,
    /// Where the next read starts; lines already in the file when the tail opened are skipped.
    offset: u64,
    /// The start of a line whose end has not been written yet (at most MAX_LINE bytes).
    partial: Vec<u8>,
}

/// Splits `buf` (after `partial`) into complete lines; what follows the last newline becomes
/// the new partial. Lines longer than MAX_LINE are dropped. Pure.
pub fn split_lines(partial: &mut Vec<u8>, buf: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for &b in buf {
        if b == b'\n' {
            let mut line = std::mem::take(partial);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if !line.is_empty() && line.len() <= MAX_LINE {
                out.push(line);
            }
        } else if partial.len() <= MAX_LINE {
            partial.push(b);
        }
    }
    out
}

impl Tail {
    pub fn open(path: &Path) -> Option<Tail> {
        let dir = path.parent()?;
        let name = path.file_name()?.to_str()?;
        let watch = DirWatch::new(dir, name).ok()?;
        let offset = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        Some(Tail {
            watch,
            path: path.to_path_buf(),
            offset,
            partial: Vec::new(),
        })
    }

    pub fn event(&self) -> windows::Win32::Foundation::HANDLE {
        self.watch.event()
    }

    /// The watch fired: reads what was appended and posts its lines. False when the watch
    /// failed (the tail then goes).
    pub fn on_signal(&mut self) -> bool {
        match self.watch.changed() {
            Ok(true) => self.read_new(),
            Ok(false) => {}
            Err(_) => return false,
        }
        true
    }

    fn read_new(&mut self) {
        let Ok(mut f) = std::fs::File::open(&self.path) else {
            return;
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            // Truncated or replaced: start again from its beginning.
            self.offset = 0;
            self.partial.clear();
        }
        if f.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut buf = Vec::with_capacity(MAX_READ.min((len - self.offset) as usize));
        let n = (&mut f)
            .take(MAX_READ as u64)
            .read_to_end(&mut buf)
            .unwrap_or(0);
        self.offset += n as u64;
        for line in split_lines(&mut self.partial, &buf) {
            if let Some(l) = hook::parse_line(&line) {
                post_event(AppEvent::Agents(AgentEvent::Line(l)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_across_reads() {
        let mut p = Vec::new();
        assert!(split_lines(&mut p, b"{\"a\":1}\r\n{\"b\"").len() == 1);
        assert_eq!(p, b"{\"b\"");
        let l = split_lines(&mut p, b":2}\n\n");
        assert_eq!(l, vec![b"{\"b\":2}".to_vec()]);
        assert!(p.is_empty());
        let long = vec![b'x'; MAX_LINE + 10];
        assert!(split_lines(&mut p, &long).is_empty());
        assert!(
            split_lines(&mut p, b"\n").is_empty(),
            "an overlong line is dropped"
        );
        assert_eq!(split_lines(&mut p, b"ok\n"), vec![b"ok".to_vec()]);
    }
}
