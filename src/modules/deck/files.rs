//! Files between the phone and the PC (Remote Phase 4B), each on a sealed connection of its own:
//! `Open::Upload` streams one file from the phone to the upload folder, `Open::File` one
//! offered file to the phone. Nothing is held in memory beyond one piece.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tungstenite::Message;

use super::http;
use super::seal::Sealed;
use super::SharedFile;

/// What one message carries; the phone's pieces may be this large too.
pub const PIECE: usize = 64 * 1024;
/// A phone that sends nothing for this long has gone.
const QUIET: Duration = Duration::from_secs(15);

/// A file being received: gone again unless it is kept.
struct Part {
    path: PathBuf,
    file: Option<std::fs::File>,
    keep: bool,
}

impl Drop for Part {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Receives `size` bytes as `name` into `dir`: 200 tells the phone to begin. Ok: the saved name
/// (a name taken already gets " (2)"), the file marked as from the web. Err: the code for the
/// phone; a file that failed or broke off leaves nothing behind.
pub fn receive(
    ws: &mut Sealed,
    dir: &Path,
    name: &str,
    size: u64,
    cap: u64,
) -> Result<String, u16> {
    if size > cap {
        return Err(413);
    }
    let name = http::sanitise_filename(name).ok_or(400u16)?;
    std::fs::create_dir_all(dir).map_err(|_| 503u16)?;
    let (path, name, file) = create_unique(dir, &name).ok_or(503u16)?;
    let mut part = Part {
        path,
        file: Some(file),
        keep: false,
    };
    ws.set_max(PIECE);
    let _ = ws.get_ref().set_read_timeout(Some(QUIET));
    ws.code(200).map_err(|_| 400u16)?;
    let mut left = size;
    while left > 0 {
        let b = match ws.read() {
            Ok(Message::Binary(b)) => b,
            Ok(Message::Ping(_) | Message::Pong(_)) => continue,
            _ => return Err(400),
        };
        left = left.checked_sub(b.len() as u64).ok_or(400u16)?;
        if b.is_empty() || part.file.as_mut().is_none_or(|f| f.write_all(&b).is_err()) {
            return Err(503);
        }
    }
    part.keep = true;
    drop(part.file.take());
    mark_from_web(&part.path);
    Ok(name)
}

/// Sends an offered file: its name and size, then the bytes. A file that is gone is 404.
pub fn send(ws: &mut Sealed, file: &SharedFile) -> u16 {
    let Some((mut f, len)) = std::fs::File::open(&file.path)
        .ok()
        .and_then(|f| f.metadata().ok().map(|m| (f, m.len())))
    else {
        let _ = ws.code(404);
        return 404;
    };
    let first = serde_json::json!({ "code": 200, "name": file.name, "bytes": len }).to_string();
    if ws.send(Message::Text(first.into())).is_err() {
        return 400;
    }
    let mut left = len;
    while left > 0 {
        let mut piece = Vec::with_capacity(PIECE + super::seal::OVERHEAD);
        let want = left.min(PIECE as u64);
        // Shorter than it was: the phone sees that some of it is missing.
        if (&mut f).take(want).read_to_end(&mut piece).is_err() || piece.is_empty() {
            return 503;
        }
        left -= piece.len() as u64;
        if ws.send(Message::Binary(piece.into())).is_err() {
            return 400;
        }
    }
    200
}

/// The mark browsers give downloads (Zone 3, the Internet): SmartScreen and Office's Protected
/// View then warn before a received program or document runs. A volume without alternate
/// streams (FAT, exFAT) leaves the file unmarked.
fn mark_from_web(path: &Path) {
    let mut zone = path.as_os_str().to_owned();
    zone.push(":Zone.Identifier");
    let _ = std::fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

/// Creates `name` in `dir`, or "name (2)" and so on when it exists; never overwrites.
fn create_unique(dir: &Path, name: &str) -> Option<(PathBuf, String, std::fs::File)> {
    for n in 1..1000u32 {
        let candidate = if n == 1 {
            name.to_string()
        } else {
            http::with_suffix(name, n)
        };
        let path = dir.join(&candidate);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => return Some((path, candidate, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}
