//! The T2 half of clipboard history: hashing, de-duplication, PNG files with 64 px thumbnails,
//! eviction, the view's query and the copy-back read. Contents are never logged.

use std::path::Path;

use super::{hash, is_link, ClipEvent, Restore, THUMB_PX};
use crate::event::{post_event, AppEvent};
use crate::log;
use crate::platform::clipread::{dib_to_bgra, Capture};
use crate::platform::{self, wic};
use crate::store::db::{self, ClipFilter, ClipKind, NewClip, Store};

/// Folder of the image files under the data folder.
pub const CLIP_DIR: &str = "clip";

pub enum ClipJob {
    Capture(Box<Capture>),
    List {
        filter: ClipFilter,
        query: String,
    },
    /// Read an entry back; `paste` is carried through to T0.
    CopyBack {
        id: i64,
        paste: bool,
    },
    Pin {
        id: i64,
        pinned: bool,
    },
    Clear,
}

fn post(ev: ClipEvent) {
    post_event(AppEvent::Clipboard(ev));
}

/// A `px` x `px` premultiplied BGRA thumbnail of a top-down straight BGRA image: centre crop
/// to a square, then an area average (box filter). Pure.
pub fn thumb_square(w: u32, h: u32, bgra: &[u8], px: u32) -> Vec<u8> {
    let (w, h, px) = (w as usize, h as usize, px as usize);
    let mut out = vec![0u8; px * px * 4];
    if w == 0 || h == 0 || bgra.len() < w * h * 4 || px == 0 {
        return out;
    }
    let side = w.min(h);
    let (x0, y0) = ((w - side) / 2, (h - side) / 2);
    for ty in 0..px {
        let sy0 = y0 + ty * side / px;
        let sy1 = (y0 + (ty + 1) * side / px).max(sy0 + 1);
        for tx in 0..px {
            let sx0 = x0 + tx * side / px;
            let sx1 = (x0 + (tx + 1) * side / px).max(sx0 + 1);
            let mut acc = [0u64; 4];
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let p = &bgra[(sy * w + sx) * 4..(sy * w + sx) * 4 + 4];
                    let a = u64::from(p[3]);
                    // Premultiply before averaging so transparent pixels do not bleed colour.
                    acc[0] += u64::from(p[0]) * a;
                    acc[1] += u64::from(p[1]) * a;
                    acc[2] += u64::from(p[2]) * a;
                    acc[3] += a;
                }
            }
            let n = ((sy1 - sy0) * (sx1 - sx0)) as u64;
            let o = &mut out[(ty * px + tx) * 4..(ty * px + tx) * 4 + 4];
            for c in 0..3 {
                o[c] = (acc[c] / (255 * n)) as u8;
            }
            o[3] = (acc[3] / n) as u8;
        }
    }
    out
}

pub fn handle(job: ClipJob, store: &mut Store) {
    match job {
        ClipJob::Capture(c) => capture(*c, store),
        ClipJob::List { filter, query } => {
            let rows = store
                .conn()
                .and_then(|c| db::clip_list(c, filter, &query, super::VIEW_CAP).ok())
                .unwrap_or_default();
            post(ClipEvent::List(rows));
        }
        ClipJob::CopyBack { id, paste } => {
            if let Some(content) = read_back(id, store) {
                post(ClipEvent::Restore {
                    content: Box::new(content),
                    paste,
                });
            }
        }
        ClipJob::Pin { id, pinned } => {
            if let Some(c) = store.conn() {
                if let Err(e) = db::clip_pin(c, id, pinned) {
                    log!("clipboard: pin failed {}", e.code);
                }
            }
        }
        ClipJob::Clear => {
            let dir = store.dir().map(|d| d.join(CLIP_DIR));
            let files = store.conn().and_then(|c| db::clip_clear(c).ok());
            if let (Some(files), Some(dir)) = (files, dir) {
                remove_files(&dir, &files);
                log!("clipboard: cleared ({} images)", files.len());
            }
        }
    }
}

fn remove_files(dir: &Path, names: &[String]) {
    for n in names {
        // Names are generated here (hash.png); nothing from outside is joined.
        let _ = std::fs::remove_file(dir.join(n));
    }
}

fn capture(c: Capture, store: &mut Store) {
    let now = platform::filetime_now();
    let Some(dir) = store.dir().map(Path::to_path_buf) else {
        return;
    };
    let mut image_name = None;
    let mut thumb = None;
    let (kind, body, bytes, w, h, key) = match &c {
        Capture::Text(t) => {
            let kind = if is_link(t) {
                ClipKind::Link
            } else {
                ClipKind::Text
            };
            (
                kind,
                Some(t.as_str()),
                t.chars().count() as i64,
                0,
                0,
                hash(kind, t.as_bytes()),
            )
        }
        Capture::Files(f) => {
            let joined = f.join("\n");
            let key = hash(ClipKind::Files, joined.as_bytes());
            let n = f.len() as i64;
            return store_row(
                store,
                &dir,
                &NewClip {
                    hash: key,
                    kind: ClipKind::Files,
                    body: Some(&joined),
                    image: None,
                    bytes: n,
                    w: 0,
                    h: 0,
                    thumb: None,
                },
                now,
            );
        }
        Capture::Dib(d) => {
            let key = hash(ClipKind::Image, d);
            let Some((w, h, bgra)) = dib_to_bgra(d) else {
                return;
            };
            let name = format!("{:016x}.png", key as u64);
            let clip_dir = dir.join(CLIP_DIR);
            let path = clip_dir.join(&name);
            let size = if path.exists() {
                std::fs::metadata(&path)
                    .map(|m| m.len() as i64)
                    .unwrap_or(0)
            } else {
                if let Err(e) = std::fs::create_dir_all(&clip_dir) {
                    log!("clipboard: image folder failed: {}", e.kind());
                    return;
                }
                if let Err(e) = wic::encode_png(&path, w, h, &bgra) {
                    log!("clipboard: image write failed {:?}", e.code());
                    return;
                }
                std::fs::metadata(&path)
                    .map(|m| m.len() as i64)
                    .unwrap_or(0)
            };
            thumb = Some(thumb_square(w, h, &bgra, THUMB_PX));
            image_name = Some(name);
            (ClipKind::Image, None, size, i64::from(w), i64::from(h), key)
        }
    };
    let row = NewClip {
        hash: key,
        kind,
        body,
        image: image_name.as_deref(),
        bytes,
        w,
        h,
        thumb: thumb.as_deref(),
    };
    store_row(store, &dir, &row, now);
}

fn store_row(store: &mut Store, dir: &Path, row: &NewClip, now: i64) {
    let Some(c) = store.conn() else {
        return;
    };
    let new = match db::clip_upsert(c, row, now) {
        Ok(n) => n,
        Err(e) => {
            log!("clipboard: store failed {}", e.code);
            return;
        }
    };
    match db::clip_evict(c) {
        Ok(files) => remove_files(&dir.join(CLIP_DIR), &files),
        Err(e) => log!("clipboard: eviction failed {}", e.code),
    }
    let (rows, unpinned) = db::clip_count(c).unwrap_or((0, 0));
    post(ClipEvent::Stored {
        new,
        rows,
        unpinned,
    });
}

fn read_back(id: i64, store: &mut Store) -> Option<Restore> {
    let dir = store.dir()?.join(CLIP_DIR);
    let (kind, body, image) = db::clip_get(store.conn()?, id).ok()??;
    Some(match kind {
        ClipKind::Image => {
            let bytes = std::fs::read(dir.join(image?)).ok()?;
            let (w, h, bgra) = wic::decode_full(&bytes).ok()?;
            Restore::Image { w, h, bgra }
        }
        ClipKind::Files => Restore::Files(body.lines().map(str::to_owned).collect()),
        ClipKind::Text | ClipKind::Link => Restore::Text(body),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_are_square_premultiplied_averages() {
        // 4 x 2 image: left half opaque red, right half transparent; the centre crop is the
        // middle 2 x 2 (one red column, one transparent column).
        let mut img = Vec::new();
        for _ in 0..2 {
            for x in 0..4 {
                img.extend_from_slice(if x < 2 {
                    &[0, 0, 255, 255]
                } else {
                    &[255, 255, 255, 0]
                });
            }
        }
        let t = thumb_square(4, 2, &img, 1);
        assert_eq!(t, vec![0, 0, 127, 127], "half coverage, no white bleed");
        let t = thumb_square(4, 2, &img, 2);
        assert_eq!(&t[..4], &[0, 0, 255, 255]);
        assert_eq!(&t[4..8], &[0, 0, 0, 0]);
        assert_eq!(thumb_square(0, 0, &[], 4).len(), 64);
    }
}
