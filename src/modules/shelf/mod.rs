//! File shelf (ARCHITECTURE §9.3). Files dragged onto the island are kept by reference (their
//! paths; the drag-out rebuilds PIDLs from them), virtual items are spooled to `shelf\` by T2.
//! Thumbnails (48 px) are made on T2 for the visible page only and dropped on the collapse
//! trim. Paths are never logged.

pub mod backend;

use windows::core::Result;

use super::{Ctx, Module, ModuleId};
use crate::event::AppEvent;
use crate::store::db::ShelfRow;
use crate::worker::Job;

/// Items on one page of the view (5 x 2 tiles).
pub const PAGE: usize = 10;
/// Thumbnail edge, px (48 px).
pub const THUMB_PX: u32 = 48;

pub enum ShelfEvent {
    /// The items in the store after a change (newest first, at most `db::SHELF_MAX`).
    List(Vec<ShelfRow>),
    /// Thumbnails for item ids (premultiplied BGRA, `THUMB_PX` square; None: no image).
    Thumbs(Vec<(i64, Option<Vec<u8>>)>),
}

impl std::fmt::Debug for ShelfEvent {
    // Counts only: shelf paths never reach the log (docs/RULES.md §7).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShelfEvent::List(r) => write!(f, "List({})", r.len()),
            ShelfEvent::Thumbs(t) => write!(f, "Thumbs({})", t.len()),
        }
    }
}

/// The name a tile shows: the last path component. Pure.
pub fn display_name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
}

/// Fits a tile label into `max_w` DIP by cutting its middle, so the start and the extension
/// stay readable ("Report.pdf.txt" -> "Repo…df.txt"). `measure` returns a string's shaped
/// width; widths are assumed to grow with the kept character count, which a binary search
/// over that count relies on (about log2(n) shapes per label). Pure.
pub fn middle_ellipsis(name: &str, max_w: f32, measure: impl Fn(&str) -> f32) -> String {
    if measure(name) <= max_w {
        return name.to_owned();
    }
    let chars: Vec<char> = name.chars().collect();
    // Characters of the extension, its dot included, when it is a short one.
    let ext = chars
        .iter()
        .rposition(|&c| c == '.')
        .map(|i| chars.len() - i)
        .filter(|&n| n > 1 && n <= 6)
        .unwrap_or(0);
    let cut = |k: usize| -> String {
        let tail = (k / 2).max(ext + 2).min(k);
        let head = k - tail;
        let mut s: String = chars[..head].iter().collect();
        s.push('…');
        s.extend(&chars[chars.len() - tail..]);
        s
    };
    // Largest kept count whose label fits; 0 leaves the ellipsis alone.
    let (mut lo, mut hi) = (0usize, chars.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&cut(mid)) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    cut(lo)
}

pub struct ShelfModule {
    /// Every item (the store's cap, 64), newest first; kept while the process runs because
    /// the drag-out needs the paths, but thumbnails are panel-only.
    pub items: Vec<ShelfRow>,
    pub page: usize,
    /// A drag is over the island (the proxy region covers the whole expanded outline).
    pub dragging: bool,
}

impl ShelfModule {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            page: 0,
            dragging: false,
        }
    }

    pub fn visible(&self) -> &[ShelfRow] {
        let start = (self.page * PAGE).min(self.items.len());
        let end = (start + PAGE).min(self.items.len());
        &self.items[start..end]
    }

    pub fn on_list(&mut self, rows: Vec<ShelfRow>) {
        self.items = rows;
        if self.page * PAGE >= self.items.len() {
            self.page = 0;
        }
    }

    pub fn next_page(&mut self) {
        let pages = self.items.len().div_ceil(PAGE).max(1);
        self.page = (self.page + 1) % pages;
    }
}

impl Module for ShelfModule {
    fn id(&self) -> ModuleId {
        ModuleId::Shelf
    }

    fn start(&mut self, ctx: &Ctx) -> Result<()> {
        ctx.worker.send(Job::Shelf(backend::ShelfJob::Load));
        Ok(())
    }

    fn on_event(&mut self, _ev: &AppEvent, _ctx: &Ctx) {}

    fn stop(&mut self, _ctx: &Ctx) {
        self.items.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_pages() {
        assert_eq!(display_name("C:\\a\\b\\report.pdf"), "report.pdf");
        assert_eq!(display_name("C:\\a\\folder\\"), "folder");
        assert_eq!(display_name("C:\\"), "C:");
        // 6 DIP per character.
        let w = |s: &str| s.chars().count() as f32 * 6.0;
        assert_eq!(middle_ellipsis("a.txt", 64.0, w), "a.txt", "fits untouched");
        assert_eq!(middle_ellipsis("Report.pdf.txt", 66.0, w), "Repo…df.txt");
        assert_eq!(middle_ellipsis("Report.pdf.txt", 60.0, w), "Rep…df.txt");
        // Without an extension the cut sits in the middle.
        assert_eq!(middle_ellipsis("abcdefghijklmnop", 42.0, w), "abc…nop");
        // Never wider than asked while one character still fits beside the ellipsis.
        for max in [12.0f32, 20.0, 33.0, 50.0, 70.0] {
            let s = middle_ellipsis("Quarterly results 2026.xlsx", max, w);
            assert!(w(&s) <= max, "{s} wider than {max}");
            assert!(s.contains('…'));
        }
        assert_eq!(middle_ellipsis("Report.pdf.txt", 1.0, w), "…");
        let mut m = ShelfModule::new();
        m.on_list(
            (0..12)
                .map(|i| ShelfRow {
                    id: i,
                    path: format!("C:\\f{i}"),
                    spooled: false,
                })
                .collect(),
        );
        assert_eq!(m.visible().len(), PAGE);
        m.next_page();
        assert_eq!(m.visible().len(), 2);
        m.next_page();
        assert_eq!(m.page, 0);
        m.on_list(Vec::new());
        assert!(m.visible().is_empty());
    }
}
