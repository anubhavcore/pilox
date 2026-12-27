//! Pilox Remote's Transfer tab (Remote Phase 4B), the pure parts: clipboard text both ways, the
//! one kind of link the PC opens, the files offered to the phone (Phase 4B.2) and the tab's
//! state. The connection thread parses with these, T0 writes or reads the clipboard and keeps
//! the offers, T2 opens the link and reads the offered files. No text, link or path is ever
//! logged.

use std::path::PathBuf;

use super::{SharedFile, MAX_SHARED};

/// Clipboard text either way, UTF-8 bytes. A larger PC clipboard is refused (413), never cut:
/// a cut-off copy would paste wrong.
pub const MAX_CLIP_BYTES: usize = 64 * 1024;
/// The longest link the PC opens.
pub const MAX_URL: usize = 2048;
/// Files received while the remote is on that the tab lists, newest first.
pub const MAX_RECEIVED: usize = 8;
/// What the phone shows as the target folder (scripted runs write to a test folder instead).
pub const FOLDER_LABEL: &str = "Downloads\\Pilox";

/// A Transfer command the connection thread parsed. Debug names the command, never its text.
#[derive(Clone, PartialEq, Eq)]
pub enum TransferCmd {
    /// Text for the PC clipboard, CRLF line ends, no NUL.
    ClipSend(String),
    /// The PC clipboard's text for the phone (answered on the command's `ack`).
    ClipPull,
    /// A link `web_url` accepted.
    OpenUrl(String),
}

impl TransferCmd {
    pub fn name(&self) -> &'static str {
        match self {
            TransferCmd::ClipSend(_) => "clip/send",
            TransferCmd::ClipPull => "clip/pull",
            TransferCmd::OpenUrl(_) => "url/open",
        }
    }
}

impl std::fmt::Debug for TransferCmd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Phone text -> PC clipboard text: 413 over `MAX_CLIP_BYTES`, 400 when it is blank or holds a
/// NUL (the clipboard would end it there); LF and lone CR become CRLF, as Windows apps expect.
/// Pure.
pub fn clip_in(text: &str) -> Result<String, u16> {
    if text.len() > MAX_CLIP_BYTES {
        return Err(413);
    }
    if text.trim().is_empty() || text.contains('\0') {
        return Err(400);
    }
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            c => out.push(c),
        }
    }
    Ok(out)
}

/// PC clipboard text -> phone text: line ends become LF; 204 when there is nothing but
/// whitespace, 413 over `MAX_CLIP_BYTES` after that. Pure.
pub fn clip_out(text: &str) -> Result<String, u16> {
    if text.trim().is_empty() {
        return Err(204);
    }
    let out = text.replace("\r\n", "\n").replace('\r', "\n");
    if out.len() > MAX_CLIP_BYTES {
        return Err(413);
    }
    Ok(out)
}

/// The only links the PC opens: `http://` or `https://`, a host (letters, digits, `-`, `.`,
/// or a bracketed IPv6 address) with an optional port, and printable ASCII after it (the
/// phone sends `URL.href`, already encoded). No user part (`https://bank.com@evil.example`
/// reads as the bank but goes elsewhere), no space, quote, angle bracket, backslash, caret,
/// backtick, brace or bar. 413 over `MAX_URL`, else 400. Pure.
pub fn web_url(s: &str) -> Result<&str, u16> {
    if s.len() > MAX_URL {
        return Err(413);
    }
    let printable = |b: u8| (0x21..0x7f).contains(&b) && !b"\"<>\\^`{|}".contains(&b);
    if s.is_empty() || !s.bytes().all(printable) {
        return Err(400);
    }
    let (scheme, rest) = s.split_once("://").ok_or(400u16)?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(400);
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if host_port_ok(&rest[..end]) {
        Ok(s)
    } else {
        Err(400)
    }
}

fn host_port_ok(authority: &str) -> bool {
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let Some((addr, after)) = v6.split_once(']') else {
            return false;
        };
        if addr.is_empty() || !addr.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
            return false;
        }
        match after {
            "" => return true,
            p => (None, p.strip_prefix(':')),
        }
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (Some(h), Some(p)),
            None => (Some(authority), None),
        }
    };
    let host_ok = host.is_none_or(|h| {
        !h.is_empty()
            && !h.starts_with(['.', '-'])
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    });
    let port_ok = port.is_none_or(|p| {
        (1..=5).contains(&p.len())
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u32>().is_ok_and(|n| (1..=65535).contains(&n))
    });
    host_ok && port_ok && !(host.is_none() && port.is_none())
}

/// The files offered to the phone, in the order they were added. Ids count up from 1 and are
/// never reused in a run, so a phone holding an old list can never fetch another file by a
/// stale id. Pure: T2 reads the files, T0 keeps this.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offers {
    /// At most MAX_SHARED.
    files: Vec<SharedFile>,
    /// The last id given (0: none yet).
    last_id: u32,
}

impl Offers {
    pub fn files(&self) -> &[SharedFile] {
        &self.files
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Adds the files T2 found (path, size), skipping one already offered and stopping at
    /// MAX_SHARED. Returns how many were added.
    pub fn add(&mut self, found: Vec<(PathBuf, u64)>) -> usize {
        let mut added = 0;
        for (path, bytes) in found {
            if self.files.len() >= MAX_SHARED || self.last_id == u32::MAX {
                break;
            }
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if self.files.iter().any(|f| same_path(&f.path, &path)) {
                continue;
            }
            self.last_id += 1;
            self.files.push(SharedFile {
                id: self.last_id,
                name,
                path,
                bytes,
            });
            added += 1;
        }
        added
    }

    /// Withdraws every file; their ids stay used.
    pub fn clear(&mut self) {
        self.files.clear();
    }

    /// What T2 checks when a phone opens Transfer: each file's id and path.
    pub fn to_check(&self) -> Vec<(u32, PathBuf)> {
        self.files.iter().map(|f| (f.id, f.path.clone())).collect()
    }

    /// T2's check: a gone file (None) drops off, a changed size is taken; an id no longer
    /// offered (cleared meanwhile) is ignored. True when the list changed.
    pub fn apply_check(&mut self, checked: &[(u32, Option<u64>)]) -> bool {
        let before = self.files.clone();
        for &(id, now) in checked {
            match now {
                None => self.files.retain(|f| f.id != id),
                Some(bytes) => {
                    if let Some(f) = self.files.iter_mut().find(|f| f.id == id) {
                        f.bytes = bytes;
                    }
                }
            }
        }
        self.files != before
    }
}

/// Windows paths compare without regard to case.
fn same_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
}

/// The Transfer tab's state: the folder's label, the upload cap, the files received while the
/// remote has been on (newest first) and the files offered to the phone (their id is the
/// `/file/<id>` the phone downloads; the name and size are shown). Pure.
pub fn state_json(cap: u64, received: &[(String, u64)], shared: &[SharedFile]) -> String {
    let received: Vec<serde_json::Value> = received
        .iter()
        .map(|(name, bytes)| serde_json::json!({ "name": name, "bytes": bytes }))
        .collect();
    serde_json::json!({
        "folder": FOLDER_LABEL,
        "cap": cap,
        "received": received,
        "shared": shared_json(shared),
    })
    .to_string()
}

/// Offered files as the phone sees them: id, name and size, never the path. Pure.
pub fn shared_json(shared: &[SharedFile]) -> serde_json::Value {
    shared
        .iter()
        .map(|f| serde_json::json!({ "id": f.id, "name": f.name, "bytes": f.bytes }))
        .collect()
}

/// A received file goes to the front of the list, which keeps `MAX_RECEIVED`. Pure.
pub fn note_received(list: &mut Vec<(String, u64)>, name: String, bytes: u64) {
    list.insert(0, (name, bytes));
    list.truncate(MAX_RECEIVED);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_text_in_is_checked_and_gets_crlf() {
        assert_eq!(clip_in("a\nb\r\nc\rd").as_deref(), Ok("a\r\nb\r\nc\r\nd"));
        assert_eq!(clip_in("héllo 👋").as_deref(), Ok("héllo 👋"));
        assert_eq!(clip_in(""), Err(400));
        assert_eq!(clip_in(" \n\t"), Err(400));
        assert_eq!(clip_in("a\0b"), Err(400));
        assert!(clip_in(&"x".repeat(MAX_CLIP_BYTES)).is_ok());
        assert_eq!(clip_in(&"x".repeat(MAX_CLIP_BYTES + 1)), Err(413));
        // The cap counts bytes, not characters.
        assert_eq!(clip_in(&"é".repeat(MAX_CLIP_BYTES / 2 + 1)), Err(413));
    }

    #[test]
    fn clipboard_text_out_gets_lf_and_is_never_cut() {
        assert_eq!(clip_out("a\r\nb\rc").as_deref(), Ok("a\nb\nc"));
        assert_eq!(clip_out("  \r\n "), Err(204));
        assert_eq!(clip_out(&"x".repeat(MAX_CLIP_BYTES + 1)), Err(413));
        // CRLF shrinks to LF before the cap is applied.
        let crlf = "ab\r\n".repeat(MAX_CLIP_BYTES / 3);
        assert!(crlf.len() > MAX_CLIP_BYTES);
        assert_eq!(clip_out(&crlf).map(|t| t.len()), Ok(MAX_CLIP_BYTES / 3 * 3));
    }

    #[test]
    fn only_plain_web_links_open() {
        for ok in [
            "https://github.com/pilox-remote/agent/releases",
            "http://example.com",
            "HTTPS://Example.COM:8443/a?b=c&d=%20#frag",
            "http://192.168.1.5:47820/x",
            "https://[::1]:8080/",
            "https://[fe80::1]",
            "https://example.com/search?q=a+b&x=~y;z!",
        ] {
            assert_eq!(web_url(ok), Ok(ok), "{ok}");
        }
        for bad in [
            "",
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "ms-settings:privacy",
            "cmd /c calc",
            "ftp://example.com",
            "https:example.com",
            "//example.com",
            "https://",
            "https:///path",
            "https://bank.example@evil.example/",
            "https://user:pw@example.com",
            "https://exa mple.com",
            "https://example.com/a b",
            "https://example.com/\"onload",
            "https://example.com/<script>",
            "https://example.com\\..\\x",
            "https://example.com/{x}",
            "https://example.com/a|b",
            "https://exämple.com",
            "https://example.com/\u{7f}",
            "https://example.com/\t",
            "https://%65xample.com",
            "https://.example.com",
            "https://-example.com",
            "https://example.com:",
            "https://example.com:0",
            "https://example.com:65536",
            "https://example.com:80a",
            "https://[::1",
            "https://[]",
            "https://[::1]x",
            "https://[g::1]",
            "https://:443",
        ] {
            assert_eq!(web_url(bad), Err(400), "{bad:?}");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL));
        assert_eq!(web_url(&long), Err(413));
    }

    #[test]
    fn state_lists_received_and_shared_files() {
        let mut received = Vec::new();
        for i in 0..10u64 {
            note_received(&mut received, format!("f{i}.jpg"), i);
        }
        assert_eq!(received.len(), MAX_RECEIVED);
        assert_eq!(received[0], ("f9.jpg".to_owned(), 9));
        let shared = vec![SharedFile {
            id: 7,
            name: "notes \"1\".txt".into(),
            path: "C:\\private\\notes.txt".into(),
            bytes: 1234,
        }];
        let v: serde_json::Value =
            serde_json::from_str(&state_json(512, &received[..1], &shared)).unwrap();
        assert_eq!(v["folder"], FOLDER_LABEL);
        assert_eq!(v["cap"], 512);
        assert_eq!(v["received"][0]["name"], "f9.jpg");
        assert_eq!(v["received"][0]["bytes"], 9);
        assert_eq!(v["shared"][0]["id"], 7);
        assert_eq!(v["shared"][0]["name"], "notes \"1\".txt");
        assert_eq!(v["shared"][0]["bytes"], 1234);
        // The path never reaches the phone.
        assert!(!state_json(0, &[], &shared).contains("private"));
    }

    #[test]
    fn offers_keep_stable_ids_and_skip_repeats() {
        let mut o = Offers::default();
        let p = |s: &str| PathBuf::from(s);
        let n = o.add(vec![(p(r"C:\a\one.txt"), 3), (p(r"C:\a\two é.bin"), 5)]);
        assert_eq!(n, 2);
        assert_eq!(o.files()[0].id, 1);
        assert_eq!(
            (o.files()[1].id, o.files()[1].name.as_str()),
            (2, "two é.bin")
        );
        // The same file again (any case) is not offered twice; a new one gets the next id.
        assert_eq!(
            o.add(vec![(p(r"c:\A\ONE.txt"), 3), (p(r"C:\b\three"), 0)]),
            1
        );
        assert_eq!(o.files()[2].id, 3);
        // Clear withdraws all; ids are never given again.
        o.clear();
        assert!(o.is_empty());
        assert_eq!(o.add(vec![(p(r"C:\a\one.txt"), 3)]), 1);
        assert_eq!(o.files()[0].id, 4);
        // A path with no file name is skipped.
        assert_eq!(o.add(vec![(p(r"C:\"), 0)]), 0);
    }

    #[test]
    fn offers_stop_at_the_cap() {
        let mut o = Offers::default();
        let many: Vec<(PathBuf, u64)> = (0..MAX_SHARED + 5)
            .map(|i| (PathBuf::from(format!(r"C:\f\{i}.txt")), 1))
            .collect();
        assert_eq!(o.add(many), MAX_SHARED);
        assert_eq!(o.len(), MAX_SHARED);
        assert_eq!(o.add(vec![(PathBuf::from(r"C:\g\x"), 1)]), 0);
    }

    #[test]
    fn a_check_drops_gone_files_and_takes_new_sizes() {
        let mut o = Offers::default();
        let p = |s: &str| PathBuf::from(s);
        o.add(vec![(p(r"C:\a"), 1), (p(r"C:\b"), 2), (p(r"C:\c"), 3)]);
        assert_eq!(o.to_check().len(), 3);
        assert!(!o.apply_check(&[(1, Some(1)), (2, Some(2)), (3, Some(3))]));
        // b is gone, c grew, and id 9 (not offered) is ignored.
        assert!(o.apply_check(&[(2, None), (3, Some(30)), (9, None)]));
        let ids: Vec<(u32, u64)> = o.files().iter().map(|f| (f.id, f.bytes)).collect();
        assert_eq!(ids, vec![(1, 1), (3, 30)]);
    }

    #[test]
    fn debug_never_shows_contents() {
        let c = TransferCmd::ClipSend("secret".into());
        assert_eq!(format!("{c:?}"), "clip/send");
        assert_eq!(
            format!("{:?}", TransferCmd::OpenUrl("https://x.example".into())),
            "url/open"
        );
    }
}
