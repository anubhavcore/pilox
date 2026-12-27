//! PC Deck request handling, the security-critical pure part (ARCHITECTURE §9.4): HTTP/1.1
//! head parsing, access-token check, upload filename sanitising. No sockets, no file system.
//!
//! The Deck serves only its own page, so the parser is a strict allow-list, not a general
//! HTTP implementation: anything it does not expect is rejected rather than interpreted.

use std::hint::black_box;
use std::time::{Duration, Instant};

/// Bytes read before the blank line that ends the head; more is rejected (431).
pub const MAX_HEAD_BYTES: usize = 8 * 1024;
/// Header lines kept per request; more is rejected (431).
pub const MAX_HEADERS: usize = 32;
/// 128-bit token, lower-case hex.
pub const TOKEN_CHARS: usize = 32;
/// Upload names longer than this are rejected; leaves room for the folder and a " (n)" suffix.
const MAX_NAME_CHARS: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpError {
    BadRequest,
    MethodNotAllowed,
    TooLarge,
    NotImplemented,
    VersionNotSupported,
}

impl HttpError {
    pub fn status(self) -> u16 {
        match self {
            HttpError::BadRequest => 400,
            HttpError::MethodNotAllowed => 405,
            HttpError::TooLarge => 431,
            HttpError::NotImplemented => 501,
            HttpError::VersionNotSupported => 505,
        }
    }
}

/// A parsed request head borrowing from the receive buffer.
#[derive(Debug)]
pub struct Head<'a> {
    pub method: Method,
    /// Path without the query. Only `[A-Za-z0-9._~/-]`, no empty, "." or ".." segment.
    pub path: &'a str,
    pub query: &'a str,
    headers: [(&'a str, &'a str); MAX_HEADERS],
    count: usize,
}

impl<'a> Head<'a> {
    /// First header with this name, compared without case.
    pub fn header(&self, name: &str) -> Option<&'a str> {
        self.headers[..self.count]
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| *v)
    }

    pub fn content_length(&self) -> Option<u64> {
        // Validated as digits in `parse_head`.
        self.header("content-length")?.parse().ok()
    }
}

/// Parses the head at the start of `buf`.
/// `Ok(None)`: the blank line has not arrived yet, read more. `Ok(Some((head, n)))`: the body
/// starts at `buf[n..]`. `Err`: answer with `status()` and close the connection.
pub fn parse_head(buf: &[u8]) -> Result<Option<(Head<'_>, usize)>, HttpError> {
    let window = &buf[..buf.len().min(MAX_HEAD_BYTES)];
    let Some(end) = window.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if buf.len() >= MAX_HEAD_BYTES {
            Err(HttpError::TooLarge)
        } else {
            Ok(None)
        };
    };
    let head = &window[..end];
    // Printable ASCII, tab and line breaks only: no NUL, no 8-bit bytes, nothing to smuggle.
    if !head
        .iter()
        .all(|&b| matches!(b, b'\r' | b'\n' | b'\t' | 0x20..=0x7E))
    {
        return Err(HttpError::BadRequest);
    }
    let text = std::str::from_utf8(head).map_err(|_| HttpError::BadRequest)?;
    let mut lines = text.split("\r\n");
    // A lone CR or LF left inside a line is a split-request attempt.
    if text.split("\r\n").any(|l| l.contains(['\r', '\n'])) {
        return Err(HttpError::BadRequest);
    }

    let request = lines.next().ok_or(HttpError::BadRequest)?;
    let mut parts = request.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(HttpError::BadRequest);
    };
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(if version.starts_with("HTTP/") {
            HttpError::VersionNotSupported
        } else {
            HttpError::BadRequest
        });
    }
    let method = match method {
        "GET" => Method::Get,
        "POST" => Method::Post,
        m if !m.is_empty() && m.bytes().all(|b| b.is_ascii_uppercase()) => {
            return Err(HttpError::MethodNotAllowed)
        }
        _ => return Err(HttpError::BadRequest),
    };
    let (path, query) = split_target(target)?;

    let mut headers = [("", ""); MAX_HEADERS];
    let mut count = 0;
    for line in lines {
        // A line starting with a space is an obsolete folded header: its name is invalid here.
        let (name, value) = line.split_once(':').ok_or(HttpError::BadRequest)?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(HttpError::BadRequest);
        }
        if count == MAX_HEADERS {
            return Err(HttpError::TooLarge);
        }
        headers[count] = (name, value.trim_matches([' ', '\t']));
        count += 1;
    }

    // Chunked request bodies are not supported, and a body length that can be read two ways
    // is how request smuggling starts: one Content-Length value, digits only.
    let mut length: Option<&str> = None;
    for (name, value) in &headers[..count] {
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(HttpError::NotImplemented);
        }
        if name.eq_ignore_ascii_case("content-length") {
            let digits =
                !value.is_empty() && value.len() <= 18 && value.bytes().all(|b| b.is_ascii_digit());
            if !digits || length.is_some_and(|seen| seen != *value) {
                return Err(HttpError::BadRequest);
            }
            length = Some(value);
        }
    }

    Ok(Some((
        Head {
            method,
            path,
            query,
            headers,
            count,
        },
        end + 4,
    )))
}

/// Origin-form target only ("/path?query"). No percent-encoding is accepted: the Deck's own
/// URLs never need it, and refusing it removes every decode-then-traverse trick.
fn split_target(target: &str) -> Result<(&str, &str), HttpError> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path_ok = path.starts_with('/')
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'/' | b'-'))
        && path
            .split('/')
            .skip(1)
            .enumerate()
            .all(|(i, seg)| match seg {
                "." | ".." => false,
                // Only the last segment may be empty ("/dir/").
                "" => i + 2 == path.split('/').count(),
                _ => true,
            });
    let query_ok = query
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'=' | b'&' | b'-'));
    if path_ok && query_ok {
        Ok((path, query))
    } else {
        Err(HttpError::BadRequest)
    }
}

/// "/<token>/rest" -> (token, "/rest"). The token must have the exact shape of ours; whether it
/// is the right one is `token_eq`'s job.
pub fn split_token(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix('/')?;
    let (token, tail) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let shape = token.len() == TOKEN_CHARS
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    shape.then_some((token, tail))
}

/// Compares without an early exit, so response time does not reveal how many leading
/// characters of a guess were right. Time depends only on the expected token's length.
pub fn token_eq(given: &[u8], expected: &[u8]) -> bool {
    let mut diff = u8::from(given.len() != expected.len());
    for (i, &e) in expected.iter().enumerate() {
        diff |= e ^ given.get(i).copied().unwrap_or(0);
    }
    black_box(diff) == 0
}

/// How long a client may take over one part of a request. A read timeout alone starts again with
/// every byte, so a client that sends one now and then would keep its slot for hours. Pure: the
/// caller passes the time in.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    wait: Duration,
    until: Instant,
    /// Bytes that start the wait again; None: it never does.
    step: Option<usize>,
    /// Bytes since it last did.
    got: usize,
}

impl Patience {
    /// `wait` for the whole of it.
    pub fn whole(wait: Duration, now: Instant) -> Self {
        Self {
            wait,
            until: now + wait,
            step: None,
            got: 0,
        }
    }

    /// `wait` for every `step` bytes: a transfer of any size goes on while it moves.
    pub fn moving(wait: Duration, step: usize, now: Instant) -> Self {
        Self {
            step: Some(step),
            ..Self::whole(wait, now)
        }
    }

    /// The time left; None when it is up.
    pub fn left(&self, now: Instant) -> Option<Duration> {
        self.until
            .checked_duration_since(now)
            .filter(|d| !d.is_zero())
    }

    /// `n` bytes arrived.
    pub fn note(&mut self, n: usize, now: Instant) {
        self.got = self.got.saturating_add(n);
        if self.step.is_some_and(|s| self.got >= s) {
            self.got = 0;
            self.until = now + self.wait;
        }
    }
}

/// Wrong PINs in a row before pairing locks.
pub const PIN_TRIES: u32 = 5;
/// How long pairing stays locked after `PIN_TRIES` wrong PINs.
pub const LOCKOUT_MS: u64 = 60_000;

/// A pairing attempt's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pair {
    /// 200: the page address follows.
    Ok,
    /// 401.
    Wrong,
    /// 429: locked; the try that started the lockout also asks for a fresh PIN.
    Locked { rotate: bool },
}

impl Pair {
    pub fn status(self) -> u16 {
        match self {
            Pair::Ok => 200,
            Pair::Wrong => 401,
            Pair::Locked { .. } => 429,
        }
    }
}

/// The PIN check's state: wrong tries in a row and the lockout's end, on a clock the caller
/// passes in (ms). Pure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PinGate {
    wrong: u32,
    locked_until: Option<u64>,
}

impl PinGate {
    /// Checks `given` (the request body) against `pin` in constant time. A malformed body is a
    /// wrong try; every try during the lockout is refused without being compared.
    pub fn check(&mut self, given: &[u8], pin: &[u8], now_ms: u64) -> Pair {
        if let Some(until) = self.locked_until {
            if now_ms < until {
                return Pair::Locked { rotate: false };
            }
            self.locked_until = None;
            self.wrong = 0;
        }
        let digits = pin_body(given);
        if token_eq(digits.unwrap_or(b"x"), pin) && digits.is_some() {
            self.wrong = 0;
            return Pair::Ok;
        }
        self.wrong += 1;
        if self.wrong >= PIN_TRIES {
            self.wrong = 0;
            self.locked_until = Some(now_ms.saturating_add(LOCKOUT_MS));
            return Pair::Locked { rotate: true };
        }
        Pair::Wrong
    }
}

/// The pairing body: six ASCII digits, surrounding whitespace allowed. Pure.
pub fn pin_body(body: &[u8]) -> Option<&[u8]> {
    let start = body.iter().position(|b| !b.is_ascii_whitespace())?;
    let end = body.iter().rposition(|b| !b.is_ascii_whitespace())? + 1;
    let d = &body[start..end];
    (d.len() == crate::store::deck_key::PIN_DIGITS && d.iter().all(u8::is_ascii_digit)).then_some(d)
}

/// Accepts a client-supplied upload name or rejects it. Never repairs a dangerous name into a
/// different one: a name with a path separator, a device name or a control character is refused.
pub fn sanitise_filename(raw: &str) -> Option<String> {
    // Windows drops trailing dots and spaces, which would make two names one file.
    let name = raw.trim_start_matches(' ').trim_end_matches([' ', '.']);
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(forbidden) {
        return None;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    if is_device_name(stem) {
        return None;
    }
    Some(name.to_string())
}

fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        // Direction overrides make "gpj.exe" display as "exe.jpg".
        || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// DOS device names stay reserved in every folder, with any extension.
fn is_device_name(stem: &str) -> bool {
    let up = stem.to_ascii_uppercase();
    if matches!(
        up.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    if up.starts_with("COM") || up.starts_with("LPT") {
        let mut rest = up[3..].chars();
        return matches!(
            (rest.next(), rest.next()),
            (Some('0'..='9' | '¹' | '²' | '³'), None)
        );
    }
    false
}

/// "report.pdf", 2 -> "report (2).pdf", for a name that already exists in the target folder.
pub fn with_suffix(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn err(req: &[u8]) -> HttpError {
        parse_head(req).expect_err("must be rejected")
    }

    #[test]
    fn parses_a_normal_request() {
        let req = b"POST /0123456789abcdef0123456789abcdef/upload?n=1 HTTP/1.1\r\nHost: 192.168.1.5:5001\r\ncontent-LENGTH:  12 \r\nX-Empty:\r\n\r\nhello world!";
        let (head, body) = parse_head(req).unwrap().unwrap();
        assert_eq!(head.method, Method::Post);
        assert_eq!(head.path, "/0123456789abcdef0123456789abcdef/upload");
        assert_eq!(head.query, "n=1");
        assert_eq!(head.header("HOST"), Some("192.168.1.5:5001"));
        assert_eq!(head.header("x-empty"), Some(""));
        assert_eq!(head.header("cookie"), None);
        assert_eq!(head.content_length(), Some(12));
        assert_eq!(&req[body..], b"hello world!");

        let (get, n) = parse_head(b"GET / HTTP/1.0\r\n\r\n").unwrap().unwrap();
        assert_eq!(
            (get.method, get.path, get.query, n),
            (Method::Get, "/", "", 18)
        );
        assert_eq!(get.content_length(), None);
        assert!(parse_head(b"GET /a/ HTTP/1.1\r\n\r\n").unwrap().is_some());
    }

    #[test]
    fn patience_ends_unless_the_transfer_moves() {
        let s = Duration::from_secs;
        let t0 = Instant::now();
        // A head: one byte now and then buys no time.
        let mut head = Patience::whole(s(15), t0);
        for i in 1..15 {
            head.note(1, t0 + s(i));
        }
        assert_eq!(head.left(t0 + s(14)), Some(s(1)));
        assert_eq!(head.left(t0 + s(15)), None);
        // A large upload at 10 KB/s runs for as long as it takes.
        let mut up = Patience::moving(s(15), 64 * 1024, t0);
        for i in 1..=3600 {
            up.note(10 * 1024, t0 + s(i));
            assert!(up.left(t0 + s(i)).is_some(), "second {i}");
        }
        // It stops: 15 s after the last full step it is over. Nothing is saved up.
        let end = t0 + s(3600);
        assert!(up.left(end + s(16)).is_none());
        // One byte a second is not moving.
        let mut slow = Patience::moving(s(15), 64 * 1024, t0);
        for i in 1..=15 {
            slow.note(1, t0 + s(i));
        }
        assert_eq!(slow.left(t0 + s(15)), None);
    }

    #[test]
    fn waits_for_the_rest_then_gives_up_at_the_limit() {
        assert!(parse_head(b"").unwrap().is_none());
        assert!(parse_head(b"GET / HTTP/1.1\r\nHost: x\r\n")
            .unwrap()
            .is_none());
        let mut big = b"GET / HTTP/1.1\r\nX: ".to_vec();
        big.resize(MAX_HEAD_BYTES, b'a');
        assert_eq!(err(&big), HttpError::TooLarge);
        // The terminator beyond the limit does not count.
        big.extend_from_slice(b"\r\n\r\n");
        assert_eq!(err(&big), HttpError::TooLarge);
        let mut many = b"GET / HTTP/1.1\r\n".to_vec();
        for _ in 0..=MAX_HEADERS {
            many.extend_from_slice(b"A: b\r\n");
        }
        many.extend_from_slice(b"\r\n");
        assert_eq!(err(&many), HttpError::TooLarge);
        assert_eq!(HttpError::TooLarge.status(), 431);
    }

    #[test]
    fn rejects_malformed_heads() {
        let bad: &[&[u8]] = &[
            b"\r\n\r\n",
            b"GET /\r\n\r\n",
            b"GET  / HTTP/1.1\r\n\r\n",
            b"GET / HTTP/1.1 extra\r\n\r\n",
            b"get / HTTP/1.1\r\n\r\n",
            b"GET / FTP/1.1\r\n\r\n",
            b"GET / HTTP/1.1\r\nNoColon\r\n\r\n",
            b"GET / HTTP/1.1\r\n: empty\r\n\r\n",
            b"GET / HTTP/1.1\r\nBad Name: x\r\n\r\n",
            b"GET / HTTP/1.1\r\nA: b\r\n folded\r\n\r\n",
            b"GET / HTTP/1.1\r\nA: b\nInjected: 1\r\n\r\n",
            b"GET / HTTP/1.1\r\nA: b\rc\r\n\r\n",
            b"GET / HTTP/1.1\r\nA: \0\r\n\r\n",
            b"GET / HTTP/1.1\r\nA: \xC3\xA9\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: +5\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: \r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: 9999999999999999999\r\n\r\n",
        ];
        for req in bad {
            assert_eq!(
                err(req),
                HttpError::BadRequest,
                "{:?}",
                String::from_utf8_lossy(req)
            );
        }
        // The same length twice is harmless.
        assert!(
            parse_head(b"POST / HTTP/1.1\r\nContent-Length: 5\r\ncontent-length: 5\r\n\r\n")
                .unwrap()
                .is_some()
        );
        assert_eq!(err(b"PUT / HTTP/1.1\r\n\r\n"), HttpError::MethodNotAllowed);
        assert_eq!(
            err(b"GET / HTTP/2.0\r\n\r\n"),
            HttpError::VersionNotSupported
        );
        assert_eq!(
            err(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"),
            HttpError::NotImplemented
        );
        assert_eq!(
            [
                HttpError::BadRequest.status(),
                HttpError::MethodNotAllowed.status(),
                HttpError::NotImplemented.status(),
                HttpError::VersionNotSupported.status()
            ],
            [400, 405, 501, 505]
        );
    }

    #[test]
    fn rejects_every_traversal_spelling() {
        for target in [
            "/../secret",
            "/a/../b",
            "/a/./b",
            "/..",
            "/.",
            "//etc",
            "/a//b",
            "/a\\b",
            "/%2e%2e/x",
            "/a%2fb",
            "/a b",
            "/a;b",
            "/C:/x",
            "a/b",
            "",
            "*",
            "http://evil/x",
            "/ok?q=%2e",
            "/ok?a=b#frag",
            "/caf\u{e9}",
        ] {
            let req = format!("GET {target} HTTP/1.1\r\n\r\n");
            assert_eq!(err(req.as_bytes()), HttpError::BadRequest, "{target:?}");
        }
        for target in ["/", "/a", "/a/b.txt", "/a-b_c~d/", "/x?n=1&m=a.b"] {
            let req = format!("GET {target} HTTP/1.1\r\n\r\n");
            assert!(parse_head(req.as_bytes()).unwrap().is_some(), "{target:?}");
        }
    }

    #[test]
    fn token_routing() {
        let with_tail = format!("/{TOKEN}/ws");
        assert_eq!(split_token(&with_tail), Some((TOKEN, "/ws")));
        let bare = format!("/{TOKEN}");
        assert_eq!(split_token(&bare), Some((TOKEN, "/")));
        let upper = format!("/{}/ws", TOKEN.to_uppercase());
        for bad in ["", "/", "/short/ws", "ws", upper.as_str(), &with_tail[1..]] {
            assert_eq!(split_token(bad), None, "{bad:?}");
        }

        let t = TOKEN.as_bytes();
        assert!(token_eq(t, t));
        let mut last = t.to_vec();
        last[TOKEN_CHARS - 1] ^= 1;
        let mut first = t.to_vec();
        first[0] ^= 1;
        assert!(!token_eq(&last, t) && !token_eq(&first, t));
        assert!(!token_eq(&t[..31], t) && !token_eq(b"", t));
        let mut longer = t.to_vec();
        longer.push(b'0');
        assert!(!token_eq(&longer, t));
        assert!(token_eq(b"", b""));
    }

    #[test]
    fn filenames() {
        for (raw, want) in [
            ("photo.jpg", "photo.jpg"),
            ("  My Report (final).pdf  ", "My Report (final).pdf"),
            ("notes.txt...", "notes.txt"),
            (".gitignore", ".gitignore"),
            ("archive.tar.gz", "archive.tar.gz"),
            ("COM10.txt", "COM10.txt"),
            ("console.log", "console.log"),
            (
                "r\u{e9}sum\u{e9} \u{2014} \u{65e5}\u{672c}.docx",
                "r\u{e9}sum\u{e9} \u{2014} \u{65e5}\u{672c}.docx",
            ),
        ] {
            assert_eq!(sanitise_filename(raw).as_deref(), Some(want), "{raw:?}");
        }
        let long = "a".repeat(MAX_NAME_CHARS + 1);
        for raw in [
            "",
            " ",
            ".",
            "..",
            "...",
            "../x",
            "a/b",
            "a\\b",
            "C:\\x.txt",
            "x:stream",
            "a<b",
            "a>b",
            "a|b",
            "a?b",
            "a*b",
            "a\"b",
            "a\0b",
            "a\nb",
            "a\tb",
            "a\u{7f}b",
            "CON",
            "con",
            "Con.txt",
            "NUL.tar.gz",
            "PRN",
            "AUX.h",
            "COM1",
            "com9.txt",
            "LPT0",
            "COM\u{b9}",
            "CONIN$",
            "conout$.txt",
            "nul .txt",
            "CON ",
            "NUL.",
            "invoice\u{202e}fdp.exe",
            "a\u{2066}b",
            "a\u{200f}b",
            long.as_str(),
        ] {
            assert_eq!(sanitise_filename(raw), None, "{raw:?}");
        }
        assert!(sanitise_filename(&"a".repeat(MAX_NAME_CHARS)).is_some());
    }

    #[test]
    fn pin_gate_locks_after_five_and_reopens() {
        let pin = b"012345";
        let mut g = PinGate::default();
        assert_eq!(g.check(b"012345", pin, 0), Pair::Ok);
        assert_eq!(g.check(b" 012345\r\n", pin, 0), Pair::Ok);
        for i in 0..4 {
            assert_eq!(g.check(b"999999", pin, i), Pair::Wrong, "try {i}");
        }
        assert_eq!(g.check(b"abc", pin, 5), Pair::Locked { rotate: true });
        // Locked: even the right PIN is refused, and nothing rotates again.
        assert_eq!(g.check(b"012345", pin, 6), Pair::Locked { rotate: false });
        assert_eq!(
            g.check(b"012345", pin, 5 + LOCKOUT_MS - 1),
            Pair::Locked { rotate: false }
        );
        assert_eq!(g.check(b"012345", pin, 5 + LOCKOUT_MS), Pair::Ok);
        // A success resets the count.
        for _ in 0..4 {
            assert_eq!(g.check(b"111111", pin, 100_000), Pair::Wrong);
        }
        assert_eq!(g.check(pin, pin, 100_000), Pair::Ok);
        assert_eq!(g.check(b"111111", pin, 100_000), Pair::Wrong);
        assert_eq!(
            [
                Pair::Ok.status(),
                Pair::Wrong.status(),
                Pair::Locked { rotate: true }.status()
            ],
            [200, 401, 429]
        );
        for bad in [&b""[..], b"01234", b"0123456", b"01 2345", b"\xff12345"] {
            assert_eq!(pin_body(bad), None);
        }
    }

    #[test]
    fn collision_suffix() {
        assert_eq!(with_suffix("report.pdf", 2), "report (2).pdf");
        assert_eq!(with_suffix("archive.tar.gz", 3), "archive.tar (3).gz");
        assert_eq!(with_suffix("README", 2), "README (2)");
        assert_eq!(with_suffix(".gitignore", 2), ".gitignore (2)");
    }
}
