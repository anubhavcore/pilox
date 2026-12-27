//! The T2 half of the shelf: storing dropped items (spooling virtual ones), the list, removal,
//! and thumbnails through the shell in a child process (`platform::appicon`, so the shell's
//! caches never stay in Pilox).

use std::path::{Path, PathBuf};

use super::{ShelfEvent, THUMB_PX};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::{self, appicon, dragdrop::Dropped};
use crate::store::db::{self, Store};

/// Folder of spooled virtual items under the data folder.
pub const SHELF_DIR: &str = "shelf";

pub enum ShelfJob {
    Add(Vec<Dropped>),
    /// Start-up: the stored items, only when a database exists; the connection closes at once.
    Load,
    Remove(i64),
    /// Thumbnails for (id, path).
    Thumbs(Vec<(i64, String)>),
}

fn post(ev: ShelfEvent) {
    post_event(AppEvent::Shelf(ev));
}

/// A file name under `dir` for a spooled item that does not overwrite an existing one. Pure
/// apart from the existence check passed in.
pub fn unique_name(name: &str, exists: impl Fn(&str) -> bool) -> String {
    if !exists(name) {
        return name.to_owned();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..1000)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|c| !exists(c))
        .unwrap_or_else(|| format!("{stem} ({}){ext}", platform::filetime_now()))
}

fn spool(dir: &Path, name: &str, bytes: &[u8]) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let n = unique_name(name, |c| dir.join(c).exists());
    let path = dir.join(n);
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

fn list(store: &mut Store) {
    let rows = store
        .conn()
        .and_then(|c| db::shelf_list(c).ok())
        .unwrap_or_default();
    post(ShelfEvent::List(rows));
}

pub fn handle(job: ShelfJob, store: &mut Store) {
    match job {
        ShelfJob::Add(items) => {
            let Some(dir) = store.dir().map(|d| d.join(SHELF_DIR)) else {
                return;
            };
            let mut rows = Vec::with_capacity(items.len());
            let (mut refs, mut spooled) = (0, 0);
            for it in items {
                match it {
                    Dropped::Path(p) => {
                        refs += 1;
                        rows.push((p, false));
                    }
                    Dropped::Virtual { name, bytes } => match spool(&dir, &name, &bytes) {
                        Some(p) => {
                            spooled += 1;
                            rows.push((p.to_string_lossy().into_owned(), true));
                        }
                        None => log!("shelf: spool failed"),
                    },
                }
            }
            if let Some(c) = store.conn() {
                match db::shelf_add(c, &rows, platform::filetime_now()) {
                    Ok(gone) => {
                        for p in gone {
                            // Only files Pilox spooled under shelf\ are ever deleted.
                            if Path::new(&p).starts_with(&dir) {
                                let _ = std::fs::remove_file(p);
                            }
                        }
                    }
                    Err(e) => log!("shelf: store failed {}", e.code),
                }
            }
            log!("shelf: dropped references={refs} spooled={spooled}");
            list(store);
        }
        ShelfJob::Load => {
            if store.exists() {
                list(store);
                store.close();
            }
        }
        ShelfJob::Remove(id) => {
            let dir = store.dir().map(|d| d.join(SHELF_DIR));
            if let Some(c) = store.conn() {
                if let Ok(Some(p)) = db::shelf_remove(c, id) {
                    if dir.is_some_and(|d| Path::new(&p).starts_with(d)) {
                        let _ = std::fs::remove_file(p);
                    }
                }
            }
            list(store);
        }
        ShelfJob::Thumbs(items) => {
            let paths: Vec<&str> = items.iter().map(|(_, p)| p.as_str()).collect();
            let images = appicon::thumbnails_isolated(&paths, THUMB_PX);
            let out = items
                .iter()
                .zip(images)
                .map(|((id, _), img)| (*id, img))
                .collect();
            post(ShelfEvent::Thumbs(out));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spooled_names_never_overwrite() {
        let taken = ["a.png", "a (2).png", "noext"];
        let exists = |n: &str| taken.contains(&n);
        assert_eq!(unique_name("b.png", exists), "b.png");
        assert_eq!(unique_name("a.png", exists), "a (3).png");
        assert_eq!(unique_name("noext", exists), "noext (2)");
    }
}
