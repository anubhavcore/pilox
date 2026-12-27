//! Clipboard history (ARCHITECTURE §9.5). T0 reads a clipboard change quickly
//! (`platform::clipread`), T2 hashes, de-duplicates, writes images as PNG with a 64 px thumbnail,
//! inserts and evicts (`backend`). The view fetches at most `VIEW_CAP` rows while it is open
//! and drops them on the collapse trim. Contents are never logged.

pub mod backend;

use windows::core::Result;

use super::{Ctx, Module, ModuleId};
use crate::edit::Edit;
use crate::event::AppEvent;
use crate::store::db::{ClipFilter, ClipKind, ClipRow};
use crate::worker::Job;

/// Rows fetched for the view (ARCHITECTURE §4 rule 3).
pub const VIEW_CAP: usize = 60;
/// Cards on screen at once (UI_SPEC §4: a row of 120 DIP cards).
pub const PAGE: usize = 3;
/// Thumbnail edge, px (64 px thumbs).
pub const THUMB_PX: u32 = 64;

/// Content to put back on the clipboard.
pub enum Restore {
    Text(String),
    Files(Vec<String>),
    /// Top-down BGRA, decoded from the stored PNG.
    Image {
        w: u32,
        h: u32,
        bgra: Vec<u8>,
    },
}

pub enum ClipEvent {
    /// Rows for the view.
    List(Vec<ClipRow>),
    /// A capture was stored (new) or matched an existing row; row counts after eviction.
    Stored { new: bool, rows: i64, unpinned: i64 },
    /// Content of an entry to copy back; `paste` also pastes it into the previous window.
    Restore { content: Box<Restore>, paste: bool },
}

impl std::fmt::Debug for ClipEvent {
    // Counts only: clipboard contents never reach the log (docs/RULES.md §7).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClipEvent::List(r) => write!(f, "List({})", r.len()),
            ClipEvent::Stored { new, rows, .. } => write!(f, "Stored(new={new}, rows={rows})"),
            ClipEvent::Restore { paste, .. } => write!(f, "Restore(paste={paste})"),
        }
    }
}

/// True for text that is one URL. Pure.
pub fn is_link(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty()
        && !t.contains(char::is_whitespace)
        && ["http://", "https://", "www.", "mailto:", "ftp://"]
            .iter()
            .any(|p| t.len() > p.len() && t[..p.len()].eq_ignore_ascii_case(p))
}

/// FNV-1a 64 over a kind tag and the content bytes: the de-duplication key. Pure.
pub fn hash(kind: ClipKind, bytes: &[u8]) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ kind as u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h as i64
}

/// Up to `lines` lines of at most `width` characters for a card preview: hard line breaks are
/// kept, long lines are cut at a space when one is near, tabs become spaces. Pure.
pub fn preview_lines(text: &str, width: usize, lines: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(lines);
    for raw in text.lines() {
        let mut rest: Vec<char> = raw.replace('\t', " ").trim_end().chars().collect();
        if rest.is_empty() && out.is_empty() {
            continue;
        }
        loop {
            if out.len() == lines {
                return out;
            }
            if rest.len() <= width {
                out.push(rest.iter().collect());
                break;
            }
            let cut = rest[..=width]
                .iter()
                .rposition(|c| *c == ' ')
                .filter(|p| *p > width / 2)
                .unwrap_or(width);
            out.push(rest[..cut].iter().collect::<String>().trim_end().to_owned());
            rest.drain(..cut);
            while rest.first() == Some(&' ') {
                rest.remove(0);
            }
        }
    }
    out
}

/// Footer text of a card: "615 × 303", "9353 chars", "3 files". Pure.
pub fn size_label(r: &ClipRow) -> String {
    match r.kind {
        ClipKind::Image => format!("{} × {}", r.w, r.h),
        ClipKind::Files => {
            let n = r.preview.lines().count().max(1);
            if n == 1 {
                "1 file".to_owned()
            } else {
                format!("{n} files")
            }
        }
        ClipKind::Text | ClipKind::Link => {
            if r.bytes == 1 {
                "1 char".to_owned()
            } else {
                format!("{} chars", r.bytes)
            }
        }
    }
}

/// "now", "5m", "3h", "2d" from FILETIME ticks. Pure.
pub fn relative_time(now: i64, then: i64) -> String {
    let s = (now - then).max(0) / 10_000_000;
    match s {
        0..=59 => "now".to_owned(),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

/// Kind label in the card header.
pub fn kind_label(k: ClipKind) -> &'static str {
    match k {
        ClipKind::Text => "Text",
        ClipKind::Link => "Link",
        ClipKind::Image => "Image",
        ClipKind::Files => "Files",
    }
}

/// The page after `page` for `count` rows, wrapping to the first. Pure.
pub fn next_page(page: usize, count: usize) -> usize {
    let pages = count.div_ceil(PAGE).max(1);
    (page + 1) % pages
}

pub struct ClipboardModule {
    /// Rows of the open view, at most `VIEW_CAP`; empty while the view is closed.
    pub items: Vec<ClipRow>,
    pub filter: ClipFilter,
    pub search: Edit,
    pub page: usize,
    /// Keyboard selection (index into `items`) while the search input is open.
    pub selected: usize,
}

impl ClipboardModule {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            filter: ClipFilter::All,
            search: Edit::default(),
            page: 0,
            selected: 0,
        }
    }

    /// Asks T2 for the rows of the current filter and search.
    pub fn refresh(&self, ctx: &Ctx) {
        ctx.worker.send(Job::Clipboard(backend::ClipJob::List {
            filter: self.filter,
            query: self.search.text().to_owned(),
        }));
    }

    pub fn on_list(&mut self, mut rows: Vec<ClipRow>) {
        rows.truncate(VIEW_CAP);
        self.items = rows;
        let pages = self.items.len().div_ceil(PAGE).max(1);
        if self.page >= pages {
            self.page = 0;
        }
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }

    /// The rows of the visible page.
    pub fn visible(&self) -> &[ClipRow] {
        let start = (self.page * PAGE).min(self.items.len());
        let end = (start + PAGE).min(self.items.len());
        &self.items[start..end]
    }

    /// Moves the keyboard selection, keeping it on the visible page.
    pub fn move_selection(&mut self, d: i32) {
        if self.items.is_empty() {
            return;
        }
        let n = self.items.len() as i32;
        self.selected = (self.selected as i32 + d).clamp(0, n - 1) as usize;
        self.page = self.selected / PAGE;
    }
}

impl Module for ClipboardModule {
    fn id(&self) -> ModuleId {
        ModuleId::Clipboard
    }

    fn start(&mut self, _ctx: &Ctx) -> Result<()> {
        // The format listener lives on the proxy window (app/data.rs).
        Ok(())
    }

    fn on_event(&mut self, ev: &AppEvent, _ctx: &Ctx) {
        // Panel-only data (ARCHITECTURE §4 rule 2).
        if matches!(ev, AppEvent::Trim) {
            self.items = Vec::new();
            self.page = 0;
        }
    }

    fn stop(&mut self, _ctx: &Ctx) {
        self.items = Vec::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_single_urls() {
        assert!(is_link("https://example.com/a?b=c"));
        assert!(is_link("  www.example.com "));
        assert!(!is_link("see https://example.com"));
        assert!(!is_link("https://"));
        assert!(!is_link("hello"));
    }

    #[test]
    fn hashes_depend_on_kind_and_content() {
        assert_eq!(hash(ClipKind::Text, b"a"), hash(ClipKind::Text, b"a"));
        assert_ne!(hash(ClipKind::Text, b"a"), hash(ClipKind::Text, b"b"));
        assert_ne!(hash(ClipKind::Text, b"a"), hash(ClipKind::Link, b"a"));
    }

    #[test]
    fn previews_wrap_and_cap() {
        assert_eq!(preview_lines("hello world", 20, 5), vec!["hello world"]);
        assert_eq!(
            preview_lines("the quick brown fox jumps", 10, 5),
            vec!["the quick", "brown fox", "jumps"]
        );
        assert_eq!(
            preview_lines("abcdefghijkl", 5, 5),
            vec!["abcde", "fghij", "kl"]
        );
        assert_eq!(preview_lines("a\nb\nc\nd\ne\nf", 5, 5).len(), 5);
        assert_eq!(preview_lines("\n\nx", 5, 5), vec!["x"]);
        assert_eq!(preview_lines("é☕é☕é☕", 4, 5), vec!["é☕é☕", "é☕"]);
    }

    #[test]
    fn labels() {
        let row = |kind, preview: &str, bytes, w, h| ClipRow {
            id: 1,
            kind,
            used: 0,
            pinned: false,
            preview: preview.into(),
            bytes,
            w,
            h,
            thumb: Vec::new(),
        };
        assert_eq!(
            size_label(&row(ClipKind::Image, "", 9, 615, 303)),
            "615 × 303"
        );
        assert_eq!(
            size_label(&row(ClipKind::Text, "x", 9353, 0, 0)),
            "9353 chars"
        );
        assert_eq!(
            size_label(&row(ClipKind::Files, "a\nb\nc", 3, 0, 0)),
            "3 files"
        );
        assert_eq!(relative_time(600_000_000, 0), "1m");
        assert_eq!(relative_time(0, 5), "now");
        assert_eq!(relative_time(2 * 86_400 * 10_000_000, 0), "2d");
        assert_eq!(next_page(0, 7), 1);
        assert_eq!(next_page(2, 7), 0);
        assert_eq!(next_page(0, 0), 0);
    }

    #[test]
    fn selection_follows_pages() {
        let mut m = ClipboardModule::new();
        m.on_list(
            (0..7)
                .map(|i| ClipRow {
                    id: i,
                    kind: ClipKind::Text,
                    used: 0,
                    pinned: false,
                    preview: String::new(),
                    bytes: 0,
                    w: 0,
                    h: 0,
                    thumb: Vec::new(),
                })
                .collect(),
        );
        assert_eq!(m.visible().len(), PAGE);
        m.move_selection(4);
        assert_eq!((m.selected, m.page), (4, 1));
        m.move_selection(10);
        assert_eq!((m.selected, m.page), (6, 2));
        assert_eq!(m.visible().len(), 1);
        m.move_selection(-100);
        assert_eq!((m.selected, m.page), (0, 0));
    }
}
