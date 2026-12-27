//! `pilox.db` (ARCHITECTURE §4 "SQLite", §9.3, §9.5, §9.10): schema, migrations and the
//! queries of the clipboard, shelf and reminder modules. T2 only. The connection is opened on
//! demand and closed after `IDLE_CLOSE` unused (`Store`), so no handle to the file exists at
//! idle. Row contents (clipboard text, shelf paths, reminder text) are never logged.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::log;
use crate::platform::sqlite::{Connection, Result};

pub const FILE: &str = "pilox.db";
/// Where a damaged database goes (the last one), so a new one can start.
pub const DAMAGED_FILE: &str = "pilox.damaged.db";
/// Notices (one line of an alert): the lists start over, and a new entry that was lost.
pub const REPLACED_TEXT: &str = "Saved clips and reminders were lost";
pub const NOT_SAVED_TEXT: &str = "The reminder could not be saved";
/// `PRAGMA user_version` this build writes.
pub const SCHEMA_VERSION: i64 = 3;
/// The connection closes this long after its last use.
pub const IDLE_CLOSE: Duration = Duration::from_secs(30);
/// Unpinned clipboard rows kept (ARCHITECTURE §4 rule 3).
pub const CLIP_MAX_ROWS: usize = 500;
/// Bytes of clipboard image files kept (ARCHITECTURE §9.5).
pub const CLIP_MAX_IMAGE_BYTES: i64 = 64 * 1024 * 1024;
/// Shelf items (ARCHITECTURE §4 rule 3).
pub const SHELF_MAX: usize = 64;
/// Pending reminders kept; a new one beyond this is refused.
pub const REMINDERS_MAX: usize = 200;
/// Open to-do items kept (the desktop to-do widget); a new one beyond this is refused.
pub const TODO_MAX: usize = 100;
/// Completed reminders and items are kept this many days (the Reminders card's two weeks of
/// completion dots), then deleted.
pub const DONE_KEEP_DAYS: i64 = 14;
/// Completed rows read back at most (newest first): the day's list and the two weeks' dots.
pub const DONE_ROWS: usize = 200;

/// Schema steps; entry `i` takes the database from version `i` to `i + 1`.
const MIGRATIONS: [&str; 3] = [
    "
    CREATE TABLE clip(
        id INTEGER PRIMARY KEY,
        hash INTEGER NOT NULL UNIQUE,
        kind INTEGER NOT NULL,
        created INTEGER NOT NULL,
        used INTEGER NOT NULL,
        pinned INTEGER NOT NULL DEFAULT 0,
        body TEXT,
        image TEXT,
        bytes INTEGER NOT NULL,
        w INTEGER NOT NULL DEFAULT 0,
        h INTEGER NOT NULL DEFAULT 0,
        thumb BLOB);
    CREATE INDEX clip_used ON clip(used);
    CREATE TABLE shelf(
        id INTEGER PRIMARY KEY,
        path TEXT NOT NULL,
        spooled INTEGER NOT NULL,
        added INTEGER NOT NULL);
    CREATE TABLE reminder(
        id INTEGER PRIMARY KEY,
        due INTEGER NOT NULL,
        body TEXT NOT NULL,
        created INTEGER NOT NULL);
    CREATE INDEX reminder_due ON reminder(due);
",
    "
    CREATE TABLE todo(
        id INTEGER PRIMARY KEY,
        body TEXT NOT NULL,
        created INTEGER NOT NULL);
",
    // Completion is kept (`done`: its UTC FILETIME, NULL while open) instead of deleting the
    // row, and a reminder keeps the time it was first due (snoozing moves only `due`), so a
    // snoozed one reads as overdue at its missed time.
    "
    ALTER TABLE reminder ADD COLUMN done INTEGER;
    ALTER TABLE reminder ADD COLUMN first_due INTEGER;
    ALTER TABLE todo ADD COLUMN done INTEGER;
    CREATE INDEX reminder_done ON reminder(done);
    CREATE INDEX todo_done ON todo(done);
",
];

const _: () = assert!(MIGRATIONS.len() as i64 == SCHEMA_VERSION);

/// Brings an open database to `SCHEMA_VERSION`, one transaction per step.
pub fn migrate(c: &Connection) -> Result<()> {
    let mut v = c.user_version()?;
    while (v as usize) < MIGRATIONS.len() {
        let step = MIGRATIONS[v as usize];
        c.exec(&format!(
            "BEGIN; {step}; PRAGMA user_version = {}; COMMIT;",
            v + 1
        ))
        .inspect_err(|_| {
            let _ = c.exec("ROLLBACK");
        })?;
        v += 1;
    }
    Ok(())
}

fn open(dir: &Path) -> Result<Connection> {
    if let Err(e) = std::fs::create_dir_all(dir) {
        log!("store: data folder not created: {}", e.kind());
    }
    let c = Connection::open(&dir.join(FILE))?;
    c.exec("PRAGMA journal_mode=WAL; PRAGMA cache_size=-512; PRAGMA synchronous=NORMAL;")?;
    migrate(&c)?;
    Ok(c)
}

/// The on-demand connection (Warm tier). `conn` opens it; the worker calls `close_if_idle`
/// when its receive times out.
pub struct Store {
    dir: Option<PathBuf>,
    conn: Option<Connection>,
    last_use: Instant,
    /// A damaged database was replaced and nobody was told yet (`take_replaced`).
    replaced: bool,
}

impl Store {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            conn: None,
            last_use: Instant::now(),
            replaced: false,
        }
    }

    /// Whether a damaged database was replaced since the last call: the user hears of it once.
    pub fn take_replaced(&mut self) -> bool {
        std::mem::take(&mut self.replaced)
    }

    /// Moves the damaged file out of the way (nothing has it open), so the next open starts a
    /// new one. Its write-ahead log goes with it. False when it could not be moved.
    fn set_aside(&mut self) -> bool {
        let Some(dir) = self.dir.as_deref() else {
            return false;
        };
        let to = |ext: &str| {
            let (from, to) = (format!("{FILE}{ext}"), format!("{DAMAGED_FILE}{ext}"));
            std::fs::rename(dir.join(from), dir.join(to))
        };
        let moved = to("").inspect_err(|e| log!("store: damaged, not moved: {}", e.kind()));
        if moved.is_err() {
            return false;
        }
        // An old log beside the new file would be read as part of it. Neither has to exist.
        let _ = to("-wal");
        let _ = std::fs::remove_file(dir.join(format!("{FILE}-shm")));
        log!("store: damaged, set aside");
        self.replaced = true;
        true
    }

    /// Closes the connection; a file it found damaged is set aside.
    fn drop_conn(&mut self) {
        let damaged = self.conn.take().is_some_and(|c| c.damaged());
        if damaged {
            self.set_aside();
        }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// The connection, opened if needed.
    pub fn conn(&mut self) -> Option<&Connection> {
        self.last_use = Instant::now();
        if self.conn.as_ref().is_some_and(Connection::damaged) {
            self.drop_conn();
        }
        if self.conn.is_none() {
            let dir = self.dir.clone()?;
            let mut opened = open(&dir);
            if opened.as_ref().is_err_and(|e| e.is_damage()) && self.set_aside() {
                opened = open(&dir);
            }
            match opened {
                Ok(c) => {
                    log!("store: opened");
                    self.conn = Some(c);
                }
                Err(e) => {
                    log!("store: open failed {}", e.code);
                    return None;
                }
            }
        }
        self.conn.as_ref()
    }

    /// The database file exists (nothing to load at start-up otherwise).
    pub fn exists(&self) -> bool {
        self.dir.as_deref().is_some_and(|d| d.join(FILE).exists())
    }

    /// Closes the connection now (after the start-up load, so no handle stays open at idle).
    pub fn close(&mut self) {
        if self.conn.is_some() {
            self.drop_conn();
            log!("store: closed");
        }
    }

    /// How long the worker may block before the connection should close (None: closed).
    pub fn wait(&self) -> Option<Duration> {
        self.conn
            .as_ref()
            .map(|_| IDLE_CLOSE.saturating_sub(self.last_use.elapsed()))
    }

    pub fn close_if_idle(&mut self) {
        if self.conn.is_some() && self.last_use.elapsed() >= IDLE_CLOSE {
            self.drop_conn();
            log!("store: closed");
        }
    }
}

// ---- clipboard -----------------------------------------------------------------------------

/// Clipboard entry kinds (stored as integers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipKind {
    Text = 0,
    Link = 1,
    Image = 2,
    Files = 3,
}

impl ClipKind {
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => ClipKind::Link,
            2 => ClipKind::Image,
            3 => ClipKind::Files,
            _ => ClipKind::Text,
        }
    }
}

/// A new clipboard entry as T2 stores it.
pub struct NewClip<'a> {
    pub hash: i64,
    pub kind: ClipKind,
    /// Text, link, or file paths joined by '\n'; None for images.
    pub body: Option<&'a str>,
    /// File name of the PNG under `clip\` (images).
    pub image: Option<&'a str>,
    /// Text length in characters, or image bytes on disk.
    pub bytes: i64,
    pub w: i64,
    pub h: i64,
    /// 64 px premultiplied BGRA thumbnail (images).
    pub thumb: Option<&'a [u8]>,
}

/// Inserts an entry, or marks an identical one (same hash) as used now. Returns true when the
/// entry is new.
pub fn clip_upsert(c: &Connection, e: &NewClip, now: i64) -> Result<bool> {
    let mut up = c.prepare("UPDATE clip SET used = ?2 WHERE hash = ?1")?;
    up.bind_i64(1, e.hash)?;
    up.bind_i64(2, now)?;
    up.run()?;
    if c.changes() > 0 {
        return Ok(false);
    }
    let mut ins = c.prepare(
        "INSERT INTO clip(hash, kind, created, used, body, image, bytes, w, h, thumb)
         VALUES(?1, ?2, ?3, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    ins.bind_i64(1, e.hash)?;
    ins.bind_i64(2, e.kind as i64)?;
    ins.bind_i64(3, now)?;
    match e.body {
        Some(b) => ins.bind_text(4, b)?,
        None => ins.bind_null(4)?,
    }
    match e.image {
        Some(i) => ins.bind_text(5, i)?,
        None => ins.bind_null(5)?,
    }
    ins.bind_i64(6, e.bytes)?;
    ins.bind_i64(7, e.w)?;
    ins.bind_i64(8, e.h)?;
    match e.thumb {
        Some(t) => ins.bind_blob(9, t)?,
        None => ins.bind_null(9)?,
    }
    ins.run()?;
    Ok(true)
}

/// One row as the eviction rule sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvictRow {
    pub id: i64,
    pub pinned: bool,
    /// Bytes of the image file, for image rows.
    pub image_bytes: Option<i64>,
}

/// Rows to delete, given every row newest first: unpinned rows beyond `max_rows`, then the
/// oldest unpinned images while all image files together exceed `max_image_bytes`. Pinned
/// rows are never deleted (their images still count). Pure.
pub fn evict(rows: &[EvictRow], max_rows: usize, max_image_bytes: i64) -> Vec<i64> {
    let mut out = Vec::new();
    let mut unpinned = 0usize;
    let mut kept: Vec<&EvictRow> = Vec::with_capacity(rows.len());
    for r in rows {
        if !r.pinned {
            unpinned += 1;
            if unpinned > max_rows {
                out.push(r.id);
                continue;
            }
        }
        kept.push(r);
    }
    let mut total: i64 = kept.iter().filter_map(|r| r.image_bytes).sum();
    for r in kept.iter().rev() {
        if total <= max_image_bytes {
            break;
        }
        if let (false, Some(b)) = (r.pinned, r.image_bytes) {
            out.push(r.id);
            total -= b;
        }
    }
    out
}

/// Applies `evict`; returns the image file names of the deleted rows (the caller deletes the
/// files).
pub fn clip_evict(c: &Connection) -> Result<Vec<String>> {
    let mut rows = Vec::new();
    {
        let mut q = c.prepare("SELECT id, pinned, image, bytes FROM clip ORDER BY used DESC")?;
        while q.step()? {
            rows.push(EvictRow {
                id: q.i64(0),
                pinned: q.i64(1) != 0,
                image_bytes: (!q.is_null(2)).then(|| q.i64(3)),
            });
        }
    }
    let ids = evict(&rows, CLIP_MAX_ROWS, CLIP_MAX_IMAGE_BYTES);
    let mut files = Vec::new();
    let mut get = c.prepare("SELECT image FROM clip WHERE id = ?1")?;
    let mut del = c.prepare("DELETE FROM clip WHERE id = ?1")?;
    c.exec("BEGIN")?;
    for id in ids {
        get.bind_i64(1, id)?;
        if get.step()? && !get.is_null(0) {
            files.push(get.text(0));
        }
        get.reset();
        del.bind_i64(1, id)?;
        del.run()?;
    }
    c.exec("COMMIT")?;
    Ok(files)
}

/// Filter chips of the Clipboard view (UI_SPEC §4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipFilter {
    #[default]
    All,
    Text,
    Links,
    Images,
    /// Pinned entries.
    Snippets,
}

impl ClipFilter {
    pub const ALL: [ClipFilter; 5] = [
        ClipFilter::All,
        ClipFilter::Text,
        ClipFilter::Links,
        ClipFilter::Images,
        ClipFilter::Snippets,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ClipFilter::All => "All",
            ClipFilter::Text => "Text",
            ClipFilter::Links => "Links",
            ClipFilter::Images => "Images",
            ClipFilter::Snippets => "Snippets",
        }
    }

    fn sql(self) -> &'static str {
        match self {
            ClipFilter::All => "1",
            ClipFilter::Text => "kind IN (0, 3)",
            ClipFilter::Links => "kind = 1",
            ClipFilter::Images => "kind = 2",
            ClipFilter::Snippets => "pinned = 1",
        }
    }
}

/// A card's data (UI_SPEC §4 Clipboard).
#[derive(Clone, Debug, PartialEq)]
pub struct ClipRow {
    pub id: i64,
    pub kind: ClipKind,
    pub used: i64,
    pub pinned: bool,
    /// The first lines of text (capped by the query), empty for images.
    pub preview: String,
    pub bytes: i64,
    pub w: i64,
    pub h: i64,
    pub thumb: Vec<u8>,
}

/// Characters of text a card preview needs (5 lines of about 20 characters, with margin).
pub const PREVIEW_CHARS: i64 = 240;

/// `LIKE` pattern for a search: the query with `%`, `_` and `\` escaped.
pub fn like_pattern(query: &str) -> String {
    let mut p = String::with_capacity(query.len() + 2);
    p.push('%');
    for ch in query.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            p.push('\\');
        }
        p.push(ch);
    }
    p.push('%');
    p
}

/// Newest entries first, at most `limit`.
pub fn clip_list(
    c: &Connection,
    filter: ClipFilter,
    query: &str,
    limit: usize,
) -> Result<Vec<ClipRow>> {
    let sql = format!(
        "SELECT id, kind, used, pinned, substr(body, 1, {PREVIEW_CHARS}), bytes, w, h, thumb
         FROM clip WHERE {} AND (?1 = '' OR body LIKE ?2 ESCAPE '\\')
         ORDER BY pinned DESC, used DESC LIMIT ?3",
        filter.sql()
    );
    let mut q = c.prepare(&sql)?;
    q.bind_text(1, query)?;
    q.bind_text(2, &like_pattern(query))?;
    q.bind_i64(3, limit as i64)?;
    let mut out = Vec::with_capacity(limit.min(64));
    while q.step()? {
        out.push(ClipRow {
            id: q.i64(0),
            kind: ClipKind::from_i64(q.i64(1)),
            used: q.i64(2),
            pinned: q.i64(3) != 0,
            preview: q.text(4),
            bytes: q.i64(5),
            w: q.i64(6),
            h: q.i64(7),
            thumb: q.blob(8),
        });
    }
    Ok(out)
}

/// The full content of one entry: (kind, body, image file name).
pub fn clip_get(c: &Connection, id: i64) -> Result<Option<(ClipKind, String, Option<String>)>> {
    let mut q = c.prepare("SELECT kind, body, image FROM clip WHERE id = ?1")?;
    q.bind_i64(1, id)?;
    if !q.step()? {
        return Ok(None);
    }
    let image = (!q.is_null(2)).then(|| q.text(2));
    Ok(Some((ClipKind::from_i64(q.i64(0)), q.text(1), image)))
}

pub fn clip_pin(c: &Connection, id: i64, pinned: bool) -> Result<()> {
    let mut q = c.prepare("UPDATE clip SET pinned = ?2 WHERE id = ?1")?;
    q.bind_i64(1, id)?;
    q.bind_i64(2, i64::from(pinned))?;
    q.run()
}

/// Deletes every unpinned entry; returns their image file names.
pub fn clip_clear(c: &Connection) -> Result<Vec<String>> {
    let mut files = Vec::new();
    {
        let mut q = c.prepare("SELECT image FROM clip WHERE pinned = 0 AND image IS NOT NULL")?;
        while q.step()? {
            files.push(q.text(0));
        }
    }
    c.exec("DELETE FROM clip WHERE pinned = 0")?;
    Ok(files)
}

pub fn clip_count(c: &Connection) -> Result<(i64, i64)> {
    let mut q = c.prepare("SELECT COUNT(*), COALESCE(SUM(pinned = 0), 0) FROM clip")?;
    q.step()?;
    Ok((q.i64(0), q.i64(1)))
}

// ---- shelf ---------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShelfRow {
    pub id: i64,
    pub path: String,
    pub spooled: bool,
}

/// Adds items (oldest dropped beyond `SHELF_MAX`); returns the paths of spooled items that
/// fell off (the caller deletes those files).
pub fn shelf_add(c: &Connection, items: &[(String, bool)], now: i64) -> Result<Vec<String>> {
    let mut ins = c.prepare("INSERT INTO shelf(path, spooled, added) VALUES(?1, ?2, ?3)")?;
    c.exec("BEGIN")?;
    for (path, spooled) in items {
        ins.bind_text(1, path)?;
        ins.bind_i64(2, i64::from(*spooled))?;
        ins.bind_i64(3, now)?;
        ins.run()?;
    }
    c.exec("COMMIT")?;
    let mut gone = Vec::new();
    {
        let mut q = c.prepare(
            "SELECT id, path, spooled FROM shelf ORDER BY added DESC, id DESC LIMIT -1 OFFSET ?1",
        )?;
        q.bind_i64(1, SHELF_MAX as i64)?;
        let mut ids = Vec::new();
        while q.step()? {
            ids.push(q.i64(0));
            if q.i64(2) != 0 {
                gone.push(q.text(1));
            }
        }
        drop(q);
        let mut del = c.prepare("DELETE FROM shelf WHERE id = ?1")?;
        for id in ids {
            del.bind_i64(1, id)?;
            del.run()?;
        }
    }
    Ok(gone)
}

pub fn shelf_list(c: &Connection) -> Result<Vec<ShelfRow>> {
    let mut q = c.prepare("SELECT id, path, spooled FROM shelf ORDER BY added DESC, id DESC")?;
    let mut out = Vec::with_capacity(SHELF_MAX);
    while q.step()? && out.len() < SHELF_MAX {
        out.push(ShelfRow {
            id: q.i64(0),
            path: q.text(1),
            spooled: q.i64(2) != 0,
        });
    }
    Ok(out)
}

/// Removes one item; returns its path when it was spooled (the caller deletes the file).
pub fn shelf_remove(c: &Connection, id: i64) -> Result<Option<String>> {
    let mut q = c.prepare("SELECT path, spooled FROM shelf WHERE id = ?1")?;
    q.bind_i64(1, id)?;
    let spooled = if q.step()? && q.i64(1) != 0 {
        Some(q.text(0))
    } else {
        None
    };
    drop(q);
    let mut del = c.prepare("DELETE FROM shelf WHERE id = ?1")?;
    del.bind_i64(1, id)?;
    del.run()?;
    Ok(spooled)
}

// ---- reminders -----------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReminderRow {
    pub id: i64,
    /// UTC FILETIME ticks (the alert's time: a snooze moves it).
    pub due: i64,
    /// When it was first due, UTC FILETIME ticks (a snooze leaves it).
    pub first: i64,
    pub text: String,
}

fn count(c: &Connection, sql: &str) -> Result<usize> {
    let mut n = c.prepare(sql)?;
    n.step()?;
    Ok(n.i64(0).max(0) as usize)
}

const OPEN_REMINDERS: &str = "SELECT COUNT(*) FROM reminder WHERE done IS NULL";
const OPEN_TODOS: &str = "SELECT COUNT(*) FROM todo WHERE done IS NULL";

/// Adds a reminder; None when `REMINDERS_MAX` are already pending.
pub fn reminder_add(c: &Connection, due: i64, text: &str, now: i64) -> Result<Option<i64>> {
    if count(c, OPEN_REMINDERS)? >= REMINDERS_MAX {
        return Ok(None);
    }
    let mut ins =
        c.prepare("INSERT INTO reminder(due, first_due, body, created) VALUES(?1, ?1, ?2, ?3)")?;
    ins.bind_i64(1, due)?;
    ins.bind_text(2, text)?;
    ins.bind_i64(3, now)?;
    ins.run()?;
    let mut id = c.prepare("SELECT last_insert_rowid()")?;
    id.step()?;
    Ok(Some(id.i64(0)))
}

/// Pending reminders, soonest first, at most `limit`.
pub fn reminder_list(c: &Connection, limit: usize) -> Result<Vec<ReminderRow>> {
    let mut q = c.prepare(
        "SELECT id, due, COALESCE(first_due, due), body FROM reminder WHERE done IS NULL \
         ORDER BY due, id LIMIT ?1",
    )?;
    q.bind_i64(1, limit as i64)?;
    let mut out = Vec::with_capacity(limit.min(16));
    while q.step()? {
        out.push(ReminderRow {
            id: q.i64(0),
            due: q.i64(1),
            first: q.i64(2),
            text: q.text(3),
        });
    }
    Ok(out)
}

/// Every pending reminder's due time, soonest first (the Calendar card's marks); at most
/// `REMINDERS_MAX`, the store's own cap.
pub fn reminder_dues(c: &Connection) -> Result<Vec<i64>> {
    let mut q = c.prepare("SELECT due FROM reminder WHERE done IS NULL ORDER BY due LIMIT ?1")?;
    q.bind_i64(1, REMINDERS_MAX as i64)?;
    let mut out = Vec::new();
    while q.step()? {
        out.push(q.i64(0));
    }
    Ok(out)
}

/// Pending reminders in all (the Reminders card's count).
pub fn reminder_count(c: &Connection) -> Result<usize> {
    count(c, OPEN_REMINDERS)
}

/// Open to-do items in all.
pub fn todo_count(c: &Connection) -> Result<usize> {
    count(c, OPEN_TODOS)
}

pub fn reminder_snooze(c: &Connection, id: i64, due: i64) -> Result<()> {
    let mut q = c.prepare("UPDATE reminder SET due = ?2 WHERE id = ?1")?;
    q.bind_i64(1, id)?;
    q.bind_i64(2, due)?;
    q.run()
}

/// Marks a reminder completed at `now` (kept `DONE_KEEP_DAYS` for the completion dots).
pub fn reminder_done(c: &Connection, id: i64, now: i64) -> Result<()> {
    let mut q = c.prepare("UPDATE reminder SET done = ?2 WHERE id = ?1 AND done IS NULL")?;
    q.bind_i64(1, id)?;
    q.bind_i64(2, now)?;
    q.run()
}

/// Opens a completed reminder again; false (and nothing changed) when `REMINDERS_MAX` are
/// already pending.
pub fn reminder_undo(c: &Connection, id: i64) -> Result<bool> {
    if count(c, OPEN_REMINDERS)? >= REMINDERS_MAX {
        return Ok(false);
    }
    let mut q = c.prepare("UPDATE reminder SET done = NULL WHERE id = ?1")?;
    q.bind_i64(1, id)?;
    q.run()?;
    Ok(true)
}

/// A completed reminder or to-do item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoneRow {
    pub id: i64,
    /// When it was first due (UTC FILETIME ticks); None for an untimed item.
    pub due: Option<i64>,
    pub text: String,
    /// When it was completed, UTC FILETIME ticks.
    pub done: i64,
}

/// Rows of both stores completed at or after `since`, newest first, at most `DONE_ROWS`.
pub fn done_since(c: &Connection, since: i64) -> Result<Vec<DoneRow>> {
    let mut q = c.prepare(
        "SELECT id, COALESCE(first_due, due), body, done FROM reminder WHERE done >= ?1 \
         UNION ALL SELECT id, NULL, body, done FROM todo WHERE done >= ?1 \
         ORDER BY 4 DESC LIMIT ?2",
    )?;
    q.bind_i64(1, since)?;
    q.bind_i64(2, DONE_ROWS as i64)?;
    let mut out = Vec::new();
    while q.step()? {
        out.push(DoneRow {
            id: q.i64(0),
            due: (!q.is_null(1)).then(|| q.i64(1)),
            text: q.text(2),
            done: q.i64(3),
        });
    }
    Ok(out)
}

/// Deletes the rows of both stores completed before `before`.
pub fn done_prune(c: &Connection, before: i64) -> Result<()> {
    for sql in [
        "DELETE FROM reminder WHERE done < ?1",
        "DELETE FROM todo WHERE done < ?1",
    ] {
        let mut q = c.prepare(sql)?;
        q.bind_i64(1, before)?;
        q.run()?;
    }
    Ok(())
}

// ---- to-do -----------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoRow {
    pub id: i64,
    pub text: String,
}

/// Adds an item; None when `TODO_MAX` are already open.
pub fn todo_add(c: &Connection, text: &str, now: i64) -> Result<Option<i64>> {
    if count(c, OPEN_TODOS)? >= TODO_MAX {
        return Ok(None);
    }
    let mut ins = c.prepare("INSERT INTO todo(body, created) VALUES(?1, ?2)")?;
    ins.bind_text(1, text)?;
    ins.bind_i64(2, now)?;
    ins.run()?;
    let mut id = c.prepare("SELECT last_insert_rowid()")?;
    id.step()?;
    Ok(Some(id.i64(0)))
}

/// Open items, oldest first, at most `limit`.
pub fn todo_list(c: &Connection, limit: usize) -> Result<Vec<TodoRow>> {
    let mut q =
        c.prepare("SELECT id, body FROM todo WHERE done IS NULL ORDER BY created, id LIMIT ?1")?;
    q.bind_i64(1, limit as i64)?;
    let mut out = Vec::with_capacity(limit.min(16));
    while q.step()? {
        out.push(TodoRow {
            id: q.i64(0),
            text: q.text(1),
        });
    }
    Ok(out)
}

/// Marks an item completed at `now` (kept `DONE_KEEP_DAYS` for the completion dots).
pub fn todo_done(c: &Connection, id: i64, now: i64) -> Result<()> {
    let mut q = c.prepare("UPDATE todo SET done = ?2 WHERE id = ?1 AND done IS NULL")?;
    q.bind_i64(1, id)?;
    q.bind_i64(2, now)?;
    q.run()
}

/// Opens a completed item again; false (and nothing changed) when `TODO_MAX` are open.
pub fn todo_undo(c: &Connection, id: i64) -> Result<bool> {
    if count(c, OPEN_TODOS)? >= TODO_MAX {
        return Ok(false);
    }
    let mut q = c.prepare("UPDATE todo SET done = NULL WHERE id = ?1")?;
    q.bind_i64(1, id)?;
    q.run()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_items_are_listed_oldest_first_and_capped() {
        let c = mem();
        assert_eq!(todo_add(&c, "milk", 2).expect("add"), Some(1));
        assert_eq!(todo_add(&c, "post", 1).expect("add"), Some(2));
        let l = todo_list(&c, 3).expect("list");
        assert_eq!(
            l.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            ["post", "milk"]
        );
        todo_done(&c, 2, 50).expect("done");
        assert_eq!(todo_list(&c, 3).expect("list").len(), 1);
        assert_eq!(todo_count(&c).expect("count"), 1);
        for i in 0..TODO_MAX {
            let _ = todo_add(&c, "x", 10 + i as i64).expect("add");
        }
        assert_eq!(todo_add(&c, "over", 999).expect("add"), None);
    }

    fn mem() -> Connection {
        let c = Connection::open_memory().expect("open");
        migrate(&c).expect("migrate");
        c
    }

    /// An empty folder of this test's own.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pilox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("folder");
        dir
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_a_new_one_works_at_once() {
        let dir = folder("db-notadb");
        std::fs::write(dir.join(FILE), vec![b'x'; 4096]).expect("write");
        let mut s = Store::new(Some(dir.clone()));
        let c = s.conn().expect("a new database");
        reminder_add(c, 100, "a", 0).expect("add").expect("id");
        assert!(s.take_replaced());
        assert!(!s.take_replaced(), "told once");
        let old = std::fs::read(dir.join(DAMAGED_FILE)).expect("kept");
        assert_eq!(old, vec![b'x'; 4096]);
        s.close();
        let c = s.conn().expect("reopen");
        assert_eq!(reminder_count(c).expect("count"), 1);
        assert!(!s.take_replaced());
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damage_found_by_a_query_replaces_the_file_at_the_next_use() {
        let dir = folder("db-corrupt");
        let mut s = Store::new(Some(dir.clone()));
        let c = s.conn().expect("open");
        for i in 0..200 {
            let body = format!("clip {i} {}", "y".repeat(200));
            clip_upsert(c, &text(i, &body), i).expect("ins");
        }
        // Everything into the main file, then its pages after the first become nonsense: it
        // still opens.
        c.exec("PRAGMA wal_checkpoint(TRUNCATE)").expect("flush");
        s.close();
        let path = dir.join(FILE);
        let mut b = std::fs::read(&path).expect("read");
        assert!(b.len() > 3 * 4096);
        b[4096..].fill(0xA5);
        std::fs::write(&path, b).expect("write");
        let c = s.conn().expect("the header is whole");
        let e = clip_list(c, ClipFilter::All, "", 500).expect_err("damaged");
        assert!(e.is_damage(), "{e}");
        assert!(!s.take_replaced());
        let c = s.conn().expect("a new database");
        assert_eq!(clip_count(c).expect("count"), (0, 0));
        assert!(s.take_replaced());
        drop(s);
        assert!(dir.join(DAMAGED_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn other_failures_keep_the_file() {
        for (code, damage) in [(11, true), (26, true), (267, true), (5, false), (13, false)] {
            let e = crate::platform::sqlite::Error {
                code,
                message: String::new(),
            };
            assert_eq!(e.is_damage(), damage, "{code}");
        }
        // A folder in the file's place cannot be opened, and is no damaged database.
        let dir = folder("db-cantopen");
        std::fs::create_dir(dir.join(FILE)).expect("folder");
        let mut s = Store::new(Some(dir.clone()));
        assert!(s.conn().is_none() && !s.take_replaced());
        assert!(dir.join(FILE).is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schema_migrates_from_an_empty_file_and_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("pilox-db-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        {
            let c = open(&dir).expect("open");
            assert_eq!(c.user_version().expect("v"), SCHEMA_VERSION);
            c.exec("INSERT INTO reminder(due, body, created) VALUES(1, 'x', 0)")
                .expect("insert");
        }
        let c = open(&dir).expect("reopen");
        assert_eq!(c.user_version().expect("v"), SCHEMA_VERSION);
        assert_eq!(
            reminder_list(&c, 5).expect("list").len(),
            1,
            "data survives"
        );
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn text<'a>(hash: i64, body: &'a str) -> NewClip<'a> {
        NewClip {
            hash,
            kind: ClipKind::Text,
            body: Some(body),
            image: None,
            bytes: body.chars().count() as i64,
            w: 0,
            h: 0,
            thumb: None,
        }
    }

    #[test]
    fn clipboard_dedupes_by_hash() {
        let c = mem();
        assert!(clip_upsert(&c, &text(1, "a"), 10).expect("ins"));
        assert!(clip_upsert(&c, &text(2, "b"), 11).expect("ins"));
        assert!(!clip_upsert(&c, &text(1, "a"), 12).expect("dup"));
        let rows = clip_list(&c, ClipFilter::All, "", 10).expect("list");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].preview, "a", "re-copied entry moves to the front");
        assert_eq!(rows[0].used, 12);
    }

    #[test]
    fn eviction_rule() {
        let r = |id, pinned, image_bytes| EvictRow {
            id,
            pinned,
            image_bytes,
        };
        // Newest first: 3 unpinned rows over a cap of 2 drops the oldest unpinned.
        let rows = [
            r(5, false, None),
            r(4, true, None),
            r(3, false, None),
            r(2, false, None),
        ];
        assert_eq!(evict(&rows, 2, 100), vec![2]);
        // Images: total 90 over 50 -> oldest unpinned images go until it fits (the pinned 30
        // still counts, so the newest unpinned one goes too); pinned stays.
        let rows = [
            r(9, false, Some(30)),
            r(8, true, Some(30)),
            r(7, false, Some(20)),
            r(6, false, Some(10)),
        ];
        assert_eq!(evict(&rows, 10, 50), vec![6, 7, 9]);
        // Rows dropped by count no longer count toward the image total.
        let rows = [
            r(3, false, Some(40)),
            r(2, false, Some(40)),
            r(1, false, Some(40)),
        ];
        assert_eq!(evict(&rows, 2, 80), vec![1]);
        assert!(evict(&[], 2, 0).is_empty());
    }

    #[test]
    fn clipboard_row_cap_holds() {
        let c = mem();
        let bodies: Vec<String> = (0..(CLIP_MAX_ROWS + 20)).map(|i| format!("t{i}")).collect();
        for (i, b) in bodies.iter().enumerate() {
            clip_upsert(&c, &text(i as i64, b), i as i64).expect("ins");
        }
        // Row ids start at 1: the oldest entry.
        clip_pin(&c, 1, true).expect("pin");
        let files = clip_evict(&c).expect("evict");
        assert!(files.is_empty());
        let (all, unpinned) = clip_count(&c).expect("count");
        assert_eq!(unpinned, CLIP_MAX_ROWS as i64);
        assert_eq!(all, CLIP_MAX_ROWS as i64 + 1, "the pinned oldest survives");
        let pinned = clip_list(&c, ClipFilter::Snippets, "", 5).expect("list");
        assert_eq!(pinned.len(), 1);
        assert_eq!(
            clip_list(&c, ClipFilter::All, "t519", 5).expect("q").len(),
            1
        );
    }

    #[test]
    fn search_patterns_escape_wildcards() {
        assert_eq!(like_pattern("a%b_c\\"), "%a\\%b\\_c\\\\%");
        let c = mem();
        clip_upsert(&c, &text(1, "100% sure"), 1).expect("ins");
        clip_upsert(&c, &text(2, "1000 sure"), 2).expect("ins");
        let r = clip_list(&c, ClipFilter::Text, "0%", 5).expect("q");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].preview, "100% sure");
    }

    #[test]
    fn shelf_is_capped_and_reports_spooled_overflow() {
        let c = mem();
        let mut items: Vec<(String, bool)> = (0..SHELF_MAX)
            .map(|i| (format!("C:\\f{i}"), false))
            .collect();
        items[0].1 = true;
        assert!(shelf_add(&c, &items, 1).expect("add").is_empty());
        let gone = shelf_add(&c, &[("C:\\new".into(), false)], 2).expect("add");
        assert_eq!(gone, vec!["C:\\f0".to_string()]);
        let list = shelf_list(&c).expect("list");
        assert_eq!(list.len(), SHELF_MAX);
        assert_eq!(list[0].path, "C:\\new");
        assert_eq!(shelf_remove(&c, list[0].id).expect("rm"), None);
    }

    #[test]
    fn reminders_order_snooze_and_done() {
        let c = mem();
        let a = reminder_add(&c, 300, "b", 0).expect("add").expect("id");
        let b = reminder_add(&c, 100, "a", 0).expect("add").expect("id");
        let l = reminder_list(&c, 5).expect("list");
        assert_eq!(l[0].id, b);
        assert_eq!(reminder_dues(&c).expect("dues"), [100, 300]);
        reminder_snooze(&c, b, 500).expect("snooze");
        assert_eq!(reminder_dues(&c).expect("dues"), [300, 500]);
        assert_eq!(reminder_list(&c, 1).expect("list")[0].id, a);
        reminder_done(&c, a, 700).expect("done");
        assert_eq!(reminder_list(&c, 5).expect("list").len(), 1);
        assert_eq!(reminder_count(&c).expect("count"), 1);
        assert_eq!(
            reminder_dues(&c).expect("dues"),
            [500],
            "the Calendar marks open ones"
        );
    }

    #[test]
    fn a_snooze_keeps_the_first_due_time() {
        let c = mem();
        let id = reminder_add(&c, 100, "a", 0).expect("add").expect("id");
        reminder_snooze(&c, id, 900).expect("snooze");
        let r = &reminder_list(&c, 1).expect("list")[0];
        assert_eq!((r.due, r.first), (900, 100));
    }

    #[test]
    fn completion_is_kept_undone_and_pruned() {
        let c = mem();
        let r = reminder_add(&c, 100, "call", 0).expect("add").expect("id");
        let t = todo_add(&c, "milk", 0).expect("add").expect("id");
        reminder_done(&c, r, 1_000).expect("done");
        todo_done(&c, t, 2_000).expect("done");
        // A second Done keeps the first completion time.
        todo_done(&c, t, 3_000).expect("done");
        let d = done_since(&c, 0).expect("done");
        assert_eq!(
            d,
            [
                DoneRow {
                    id: t,
                    due: None,
                    text: "milk".into(),
                    done: 2_000
                },
                DoneRow {
                    id: r,
                    due: Some(100),
                    text: "call".into(),
                    done: 1_000
                },
            ],
            "newest first, untimed without a due time"
        );
        assert_eq!(done_since(&c, 1_500).expect("done").len(), 1);
        assert!(reminder_list(&c, 5).expect("list").is_empty());
        assert!(reminder_undo(&c, r).expect("undo"));
        assert_eq!(reminder_list(&c, 5).expect("list")[0].id, r);
        assert!(todo_undo(&c, t).expect("undo"));
        assert_eq!(todo_list(&c, 5).expect("list").len(), 1);
        assert!(done_since(&c, 0).expect("done").is_empty());
        reminder_done(&c, r, 1_000).expect("done");
        todo_done(&c, t, 5_000).expect("done");
        done_prune(&c, 2_000).expect("prune");
        assert_eq!(
            done_since(&c, 0).expect("done").len(),
            1,
            "only the old one goes"
        );
        assert_eq!(
            reminder_count(&c).expect("count") + todo_count(&c).expect("count"),
            0
        );
    }

    #[test]
    fn undo_respects_the_open_cap() {
        let c = mem();
        let first = todo_add(&c, "x", 0).expect("add").expect("id");
        todo_done(&c, first, 1).expect("done");
        for i in 0..TODO_MAX {
            let _ = todo_add(&c, "y", 2 + i as i64).expect("add");
        }
        assert!(!todo_undo(&c, first).expect("undo"));
        assert_eq!(todo_count(&c).expect("count"), TODO_MAX);
    }

    #[test]
    fn a_version_2_database_keeps_its_rows() {
        let c = Connection::open_memory().expect("open");
        for (v, step) in MIGRATIONS.iter().take(2).enumerate() {
            c.exec(&format!("{step}; PRAGMA user_version = {};", v + 1))
                .expect("old step");
        }
        c.exec("INSERT INTO reminder(due, body, created) VALUES(42, 'old', 0)")
            .expect("insert");
        migrate(&c).expect("migrate");
        let r = &reminder_list(&c, 1).expect("list")[0];
        assert_eq!((r.due, r.first, r.text.as_str()), (42, 42, "old"));
    }
}
