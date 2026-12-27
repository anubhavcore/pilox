//! A small safe wrapper over the system SQLite (`winsqlite3.dll`, part of Windows since 10).
//! rusqlite 0.37 / libsqlite3-sys 0.35 no longer offer a `winsqlite3` feature and, without it,
//! link `-lsqlite3`, which does not exist on this GNU target; the
//! dozen functions Pilox needs are declared here through `raw-dylib` instead. No C is compiled.
//! Blocking: T2 only.

use std::cell::Cell;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::path::Path;

#[repr(C)]
struct Sqlite3 {
    _p: [u8; 0],
}

#[repr(C)]
struct Stmt3 {
    _p: [u8; 0],
}

const SQLITE_OK: c_int = 0;
/// The file's contents are damaged, or it is no database at all.
const SQLITE_CORRUPT: c_int = 11;
const SQLITE_NOTADB: c_int = 26;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
#[cfg(test)]
const SQLITE_OPEN_MEMORY: c_int = 0x0000_0080;
const SQLITE_OPEN_NOMUTEX: c_int = 0x0000_8000;
const SQLITE_OPEN_PRIVATECACHE: c_int = 0x0004_0000;
pub const SQLITE_NULL: c_int = 5;
/// `SQLITE_TRANSIENT`: SQLite copies bound text and blobs before the call returns.
const TRANSIENT: isize = -1;

#[link(name = "winsqlite3", kind = "raw-dylib")]
extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        db: *mut *mut Sqlite3,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close_v2(db: *mut Sqlite3) -> c_int;
    fn sqlite3_errmsg(db: *mut Sqlite3) -> *const c_char;
    fn sqlite3_exec(
        db: *mut Sqlite3,
        sql: *const c_char,
        cb: *const c_void,
        arg: *mut c_void,
        err: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite3,
        sql: *const c_char,
        n: c_int,
        stmt: *mut *mut Stmt3,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(stmt: *mut Stmt3) -> c_int;
    fn sqlite3_reset(stmt: *mut Stmt3) -> c_int;
    fn sqlite3_finalize(stmt: *mut Stmt3) -> c_int;
    fn sqlite3_bind_int64(stmt: *mut Stmt3, i: c_int, v: i64) -> c_int;
    fn sqlite3_bind_null(stmt: *mut Stmt3, i: c_int) -> c_int;
    fn sqlite3_bind_text(
        stmt: *mut Stmt3,
        i: c_int,
        v: *const c_char,
        n: c_int,
        destructor: isize,
    ) -> c_int;
    fn sqlite3_bind_blob(
        stmt: *mut Stmt3,
        i: c_int,
        v: *const c_void,
        n: c_int,
        destructor: isize,
    ) -> c_int;
    fn sqlite3_column_type(stmt: *mut Stmt3, i: c_int) -> c_int;
    fn sqlite3_column_int64(stmt: *mut Stmt3, i: c_int) -> i64;
    fn sqlite3_column_text(stmt: *mut Stmt3, i: c_int) -> *const u8;
    fn sqlite3_column_blob(stmt: *mut Stmt3, i: c_int) -> *const c_void;
    fn sqlite3_column_bytes(stmt: *mut Stmt3, i: c_int) -> c_int;
    fn sqlite3_changes(db: *mut Sqlite3) -> c_int;
    fn sqlite3_busy_timeout(db: *mut Sqlite3, ms: c_int) -> c_int;
}

/// An SQLite error: result code and the connection's message (never contains row data
/// unless the SQL itself did; Pilox binds every value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: i32,
    pub message: String,
}

impl Error {
    /// The database file itself is damaged: no later call can succeed on it. Pure.
    pub fn is_damage(&self) -> bool {
        // An extended code keeps the plain one in its low byte.
        matches!(self.code & 0xFF, SQLITE_CORRUPT | SQLITE_NOTADB)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "sqlite {}: {}", self.code, self.message)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// One connection; closed on drop. Not shared between threads (opened with NOMUTEX).
pub struct Connection {
    /// Owned: from a successful sqlite3_open_v2, closed exactly once in Drop.
    raw: *mut Sqlite3,
    /// A call reported that the file is damaged.
    damaged: Cell<bool>,
}

impl Connection {
    /// Opens (creating if needed) the database file at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        let name = path.to_string_lossy().into_owned();
        Self::open_raw(&name, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE)
    }

    /// A private in-memory database (tests).
    #[cfg(test)]
    pub fn open_memory() -> Result<Self> {
        Self::open_raw(
            ":memory:",
            SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_MEMORY,
        )
    }

    fn open_raw(name: &str, flags: c_int) -> Result<Self> {
        let cname = cstring(name)?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: NUL-terminated UTF-8 name; out-pointer is a live local. On failure SQLite may
        // still return a handle that must be closed, which Connection's Drop does.
        let rc = unsafe {
            sqlite3_open_v2(
                cname.as_ptr(),
                &mut raw,
                flags | SQLITE_OPEN_NOMUTEX | SQLITE_OPEN_PRIVATECACHE,
                std::ptr::null(),
            )
        };
        let c = Connection {
            raw,
            damaged: Cell::new(false),
        };
        if rc != SQLITE_OK || raw.is_null() {
            return Err(c.error(rc));
        }
        // SAFETY: live connection.
        unsafe {
            sqlite3_busy_timeout(c.raw, 2000);
        }
        Ok(c)
    }

    fn error(&self, code: c_int) -> Error {
        let message = if self.raw.is_null() {
            String::from("out of memory")
        } else {
            // SAFETY: errmsg returns a NUL-terminated string owned by the live connection,
            // copied before any further call.
            unsafe { CStr::from_ptr(sqlite3_errmsg(self.raw)) }
                .to_string_lossy()
                .into_owned()
        };
        let e = Error { code, message };
        if e.is_damage() {
            self.damaged.set(true);
        }
        e
    }

    /// Whether any call so far found the file damaged.
    pub fn damaged(&self) -> bool {
        self.damaged.get()
    }

    /// Runs one or more statements without parameters.
    pub fn exec(&self, sql: &str) -> Result<()> {
        let csql = cstring(sql)?;
        // SAFETY: live connection, NUL-terminated SQL, no callback, no error-string out.
        let rc = unsafe {
            sqlite3_exec(
                self.raw,
                csql.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if rc == SQLITE_OK {
            Ok(())
        } else {
            Err(self.error(rc))
        }
    }

    pub fn prepare(&self, sql: &str) -> Result<Statement<'_>> {
        let mut raw = std::ptr::null_mut();
        let n = c_int::try_from(sql.len()).map_err(|_| self.error(18))?;
        // SAFETY: the SQL pointer and length describe a live &str; out-pointer is a local.
        let rc = unsafe {
            sqlite3_prepare_v2(
                self.raw,
                sql.as_ptr() as *const c_char,
                n,
                &mut raw,
                std::ptr::null_mut(),
            )
        };
        if rc != SQLITE_OK || raw.is_null() {
            return Err(self.error(rc));
        }
        Ok(Statement { raw, conn: self })
    }

    /// Rows changed by the last INSERT, UPDATE or DELETE.
    pub fn changes(&self) -> i64 {
        // SAFETY: live connection.
        i64::from(unsafe { sqlite3_changes(self.raw) })
    }

    /// `PRAGMA user_version` (the schema version).
    pub fn user_version(&self) -> Result<i64> {
        let mut st = self.prepare("PRAGMA user_version")?;
        Ok(if st.step()? { st.i64(0) } else { 0 })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: owned handle; close_v2 defers the close until statements are finalized,
            // and every Statement borrows the connection, so none outlives it anyway.
            unsafe {
                sqlite3_close_v2(self.raw);
            }
        }
    }
}

/// A prepared statement; finalized on drop. Columns and parameters are zero- and one-based
/// respectively, as in SQLite.
pub struct Statement<'c> {
    /// Owned: from a successful sqlite3_prepare_v2, finalized exactly once in Drop.
    raw: *mut Stmt3,
    conn: &'c Connection,
}

impl Statement<'_> {
    fn check(&self, rc: c_int) -> Result<()> {
        if rc == SQLITE_OK {
            Ok(())
        } else {
            Err(self.conn.error(rc))
        }
    }

    pub fn bind_i64(&mut self, i: i32, v: i64) -> Result<()> {
        // SAFETY: live statement.
        self.check(unsafe { sqlite3_bind_int64(self.raw, i, v) })
    }

    pub fn bind_null(&mut self, i: i32) -> Result<()> {
        // SAFETY: live statement.
        self.check(unsafe { sqlite3_bind_null(self.raw, i) })
    }

    pub fn bind_text(&mut self, i: i32, v: &str) -> Result<()> {
        let n = c_int::try_from(v.len()).map_err(|_| Error {
            code: 18,
            message: "text too big".into(),
        })?;
        // SAFETY: pointer and length describe a live &str; TRANSIENT makes SQLite copy it.
        self.check(unsafe {
            sqlite3_bind_text(self.raw, i, v.as_ptr() as *const c_char, n, TRANSIENT)
        })
    }

    pub fn bind_blob(&mut self, i: i32, v: &[u8]) -> Result<()> {
        let n = c_int::try_from(v.len()).map_err(|_| Error {
            code: 18,
            message: "blob too big".into(),
        })?;
        // SAFETY: pointer and length describe a live slice; TRANSIENT makes SQLite copy it.
        self.check(unsafe {
            sqlite3_bind_blob(self.raw, i, v.as_ptr() as *const c_void, n, TRANSIENT)
        })
    }

    /// Next row: true when a row is available, false when done.
    pub fn step(&mut self) -> Result<bool> {
        // SAFETY: live statement.
        match unsafe { sqlite3_step(self.raw) } {
            SQLITE_ROW => Ok(true),
            SQLITE_DONE => Ok(false),
            rc => self.check(rc).map(|()| false),
        }
    }

    /// Runs a statement that returns no rows, then resets it for another use.
    pub fn run(&mut self) -> Result<()> {
        let r = self.step().map(|_| ());
        self.reset();
        r
    }

    pub fn reset(&mut self) {
        // SAFETY: live statement; the error (if any) was already reported by step.
        unsafe {
            sqlite3_reset(self.raw);
        }
    }

    pub fn is_null(&self, i: i32) -> bool {
        // SAFETY: live statement positioned on a row.
        unsafe { sqlite3_column_type(self.raw, i) == SQLITE_NULL }
    }

    pub fn i64(&self, i: i32) -> i64 {
        // SAFETY: live statement positioned on a row.
        unsafe { sqlite3_column_int64(self.raw, i) }
    }

    pub fn text(&self, i: i32) -> String {
        // SAFETY: the pointer (UTF-8, `bytes` long) is valid until the next step/reset, and is
        // copied at once.
        unsafe {
            let p = sqlite3_column_text(self.raw, i);
            let n = sqlite3_column_bytes(self.raw, i).max(0) as usize;
            if p.is_null() {
                return String::new();
            }
            String::from_utf8_lossy(std::slice::from_raw_parts(p, n)).into_owned()
        }
    }

    pub fn blob(&self, i: i32) -> Vec<u8> {
        // SAFETY: as for `text`.
        unsafe {
            let p = sqlite3_column_blob(self.raw, i) as *const u8;
            let n = sqlite3_column_bytes(self.raw, i).max(0) as usize;
            if p.is_null() {
                return Vec::new();
            }
            std::slice::from_raw_parts(p, n).to_vec()
        }
    }
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        // SAFETY: owned statement, finalized once.
        unsafe {
            sqlite3_finalize(self.raw);
        }
    }
}

fn cstring(s: &str) -> Result<std::ffi::CString> {
    std::ffi::CString::new(s).map_err(|_| Error {
        code: 21,
        message: "NUL in string".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_through_the_system_sqlite() {
        let c = Connection::open_memory().expect("open");
        c.exec("CREATE TABLE t(a INTEGER, b TEXT, c BLOB)")
            .expect("create");
        let mut ins = c.prepare("INSERT INTO t VALUES(?1, ?2, ?3)").expect("prep");
        ins.bind_i64(1, 42).expect("bind");
        ins.bind_text(2, "café ☕").expect("bind");
        ins.bind_blob(3, &[1, 2, 3]).expect("bind");
        ins.run().expect("run");
        ins.bind_i64(1, 7).expect("bind");
        ins.bind_null(2).expect("bind");
        ins.bind_null(3).expect("bind");
        ins.run().expect("run");
        drop(ins);
        let mut q = c
            .prepare("SELECT a, b, c FROM t ORDER BY a DESC")
            .expect("prep");
        assert!(q.step().expect("step"));
        assert_eq!(
            (q.i64(0), q.text(1), q.blob(2)),
            (42, "café ☕".into(), vec![1, 2, 3])
        );
        assert!(q.step().expect("step"));
        assert!(q.is_null(1));
        assert!(!q.step().expect("step"));
        assert!(c.exec("SELECT * FROM missing").is_err());
        assert_eq!(c.user_version().expect("pragma"), 0);
    }
}
