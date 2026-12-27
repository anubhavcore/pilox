//! Streaming multipart/form-data parser for Deck uploads (ARCHITECTURE §9.4). Pure: bytes in,
//! events out, nothing buffered beyond one part head and a delimiter's length, so an upload of
//! any size streams to disk in fixed memory.
//!
//! Strict like `http.rs`: one boundary from the Content-Type header, CRLF line ends, part heads
//! of at most `MAX_PART_HEAD` bytes, at most `MAX_PARTS` parts. Anything else is an error and
//! the upload is abandoned.

/// Bytes of one part's header block; more is an error.
pub const MAX_PART_HEAD: usize = 4 * 1024;
/// Parts per request; more is an error.
pub const MAX_PARTS: usize = 16;
/// RFC 2046: a boundary is 1 to 70 characters.
const MAX_BOUNDARY: usize = 70;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultipartError {
    /// The bytes do not follow the multipart grammar.
    Malformed,
    /// A part head longer than `MAX_PART_HEAD`, or more than `MAX_PARTS` parts.
    TooLarge,
    /// The body ended before the closing delimiter.
    Truncated,
}

/// What the parser found, in stream order.
#[derive(Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// A part begins; `filename` is the raw Content-Disposition filename (None for a plain
    /// form field). The caller sanitises it (`http::sanitise_filename`).
    Start { filename: Option<String> },
    /// Body bytes of the current part (any number of these).
    Data(&'a [u8]),
    /// The current part is complete.
    End,
}

/// The boundary parameter of a `multipart/form-data` Content-Type. Pure.
pub fn boundary(content_type: &str) -> Option<&str> {
    let mut params = content_type.split(';');
    let kind = params.next()?.trim();
    if !kind.eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    let mut found = None;
    for p in params {
        let (k, v) = p.trim().split_once('=')?;
        if k.trim().eq_ignore_ascii_case("boundary") {
            if found.is_some() {
                return None;
            }
            let v = v.trim();
            let v = match v.strip_prefix('"') {
                Some(q) => q.strip_suffix('"')?,
                None => v,
            };
            found = Some(v);
        }
    }
    let b = found?;
    let ok = !b.is_empty()
        && b.len() <= MAX_BOUNDARY
        && !b.ends_with(' ')
        && b.bytes().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    b'\''
                        | b'('
                        | b')'
                        | b'+'
                        | b'_'
                        | b','
                        | b'-'
                        | b'.'
                        | b'/'
                        | b':'
                        | b'='
                        | b'?'
                        | b' '
                )
        });
    ok.then_some(b)
}

/// The filename of a part's `Content-Disposition: form-data; name="…"; filename="…"`. Quoted
/// or bare values; browsers percent-encode a quote in a name, so a backslash is taken as a
/// plain character (and rejected later by the sanitiser). Pure.
pub fn disposition_filename(value: &str) -> Result<Option<String>, MultipartError> {
    let (kind, mut rest) = value.split_once(';').unwrap_or((value, ""));
    if !kind.trim().eq_ignore_ascii_case("form-data") {
        return Err(MultipartError::Malformed);
    }
    let mut filename = None;
    loop {
        rest = rest.trim_start_matches([' ', '\t', ';']);
        if rest.is_empty() {
            return Ok(filename);
        }
        let (key, after) = rest.split_once('=').ok_or(MultipartError::Malformed)?;
        let key = key.trim();
        let after = after.trim_start();
        let (val, next) = if let Some(q) = after.strip_prefix('"') {
            let end = q.find('"').ok_or(MultipartError::Malformed)?;
            (&q[..end], &q[end + 1..])
        } else {
            let end = after.find(';').unwrap_or(after.len());
            (after[..end].trim_end(), &after[end..])
        };
        if key.eq_ignore_ascii_case("filename") {
            if filename.is_some() {
                return Err(MultipartError::Malformed);
            }
            filename = Some(val.to_string());
        }
        rest = next;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Before the first delimiter (the preamble is skipped).
    Preamble,
    /// Right after a delimiter: "--" ends the body, CRLF starts a part.
    AfterDelimiter,
    Head,
    Body,
    Done,
}

pub struct Multipart {
    /// "\r\n--" + boundary.
    delimiter: Vec<u8>,
    pending: Vec<u8>,
    state: State,
    parts: usize,
}

impl Multipart {
    pub fn new(boundary: &str) -> Self {
        let mut delimiter = b"\r\n--".to_vec();
        delimiter.extend_from_slice(boundary.as_bytes());
        Self {
            delimiter,
            // The first delimiter has no CRLF before it; pretend the body starts after one.
            pending: b"\r\n".to_vec(),
            state: State::Preamble,
            parts: 0,
        }
    }

    /// Feeds the next body bytes; `out` receives the events. Data events borrow the parser's
    /// buffer and are valid only during the call.
    pub fn feed(
        &mut self,
        input: &[u8],
        out: &mut dyn FnMut(Event<'_>),
    ) -> Result<(), MultipartError> {
        if self.state == State::Done {
            // The epilogue is ignored.
            return Ok(());
        }
        self.pending.extend_from_slice(input);
        loop {
            match self.state {
                State::Done => {
                    self.pending.clear();
                    return Ok(());
                }
                State::Preamble => match find(&self.pending, &self.delimiter) {
                    Some(i) => {
                        self.pending.drain(..i + self.delimiter.len());
                        self.state = State::AfterDelimiter;
                    }
                    None => {
                        // Keep only what could be the start of a delimiter.
                        let keep = self.delimiter.len() - 1;
                        if self.pending.len() > keep {
                            self.pending.drain(..self.pending.len() - keep);
                        }
                        return Ok(());
                    }
                },
                State::AfterDelimiter => {
                    if self.pending.len() < 2 {
                        return Ok(());
                    }
                    match &self.pending[..2] {
                        b"--" => {
                            self.state = State::Done;
                        }
                        b"\r\n" => {
                            self.pending.drain(..2);
                            self.parts += 1;
                            if self.parts > MAX_PARTS {
                                return Err(MultipartError::TooLarge);
                            }
                            self.state = State::Head;
                        }
                        _ => return Err(MultipartError::Malformed),
                    }
                }
                State::Head => {
                    let Some(end) = find(&self.pending, b"\r\n\r\n") else {
                        if self.pending.len() > MAX_PART_HEAD {
                            return Err(MultipartError::TooLarge);
                        }
                        return Ok(());
                    };
                    if end > MAX_PART_HEAD {
                        return Err(MultipartError::TooLarge);
                    }
                    let filename = part_filename(&self.pending[..end])?;
                    self.pending.drain(..end + 4);
                    out(Event::Start { filename });
                    self.state = State::Body;
                }
                State::Body => match find(&self.pending, &self.delimiter) {
                    Some(i) => {
                        if i > 0 {
                            out(Event::Data(&self.pending[..i]));
                        }
                        out(Event::End);
                        self.pending.drain(..i + self.delimiter.len());
                        self.state = State::AfterDelimiter;
                    }
                    None => {
                        let keep = self.delimiter.len() - 1;
                        if self.pending.len() > keep {
                            let n = self.pending.len() - keep;
                            out(Event::Data(&self.pending[..n]));
                            self.pending.drain(..n);
                        }
                        return Ok(());
                    }
                },
            }
        }
    }

    /// The body ended: it must have closed with the final delimiter.
    pub fn finish(&self) -> Result<(), MultipartError> {
        if self.state == State::Done {
            Ok(())
        } else {
            Err(MultipartError::Truncated)
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The Content-Disposition filename from a part's header block (UTF-8, CRLF separated).
fn part_filename(head: &[u8]) -> Result<Option<String>, MultipartError> {
    let text = std::str::from_utf8(head).map_err(|_| MultipartError::Malformed)?;
    let mut disposition = None;
    for line in text.split("\r\n") {
        if line.contains(['\r', '\n']) || line.chars().any(|c| c.is_control() && c != '\t') {
            return Err(MultipartError::Malformed);
        }
        let (name, value) = line.split_once(':').ok_or(MultipartError::Malformed)?;
        if name.eq_ignore_ascii_case("content-disposition") {
            if disposition.is_some() {
                return Err(MultipartError::Malformed);
            }
            disposition = Some(value.trim());
        }
    }
    disposition_filename(disposition.ok_or(MultipartError::Malformed)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: &str = "----PiloxBoundary7MA4YWxkTrZu0gW";

    fn body(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut v = b"preamble to ignore\r\n".to_vec();
        for (name, data) in parts {
            v.extend_from_slice(format!("--{B}\r\n").as_bytes());
            v.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n")
                    .as_bytes(),
            );
            v.extend_from_slice(data);
            v.extend_from_slice(b"\r\n");
        }
        v.extend_from_slice(format!("--{B}--\r\nepilogue").as_bytes());
        v
    }

    /// (filename, data) per part.
    type Parts = Vec<(Option<String>, Vec<u8>)>;

    /// Runs the parser over `input` in chunks of `chunk` bytes.
    fn run(input: &[u8], chunk: usize) -> Result<Parts, MultipartError> {
        let mut m = Multipart::new(B);
        let mut parts: Vec<(Option<String>, Vec<u8>)> = Vec::new();
        let mut open = false;
        for c in input.chunks(chunk.max(1)) {
            m.feed(c, &mut |e| match e {
                Event::Start { filename } => {
                    assert!(!open);
                    open = true;
                    parts.push((filename, Vec::new()));
                }
                Event::Data(d) => {
                    assert!(open);
                    parts.last_mut().unwrap().1.extend_from_slice(d);
                }
                Event::End => {
                    assert!(open);
                    open = false;
                }
            })?;
        }
        m.finish()?;
        Ok(parts)
    }

    #[test]
    fn boundary_from_content_type() {
        assert_eq!(
            boundary(&format!("multipart/form-data; boundary={B}")),
            Some(B)
        );
        assert_eq!(
            boundary("Multipart/Form-Data;boundary=\"a b'()+_,-./:=?\""),
            Some("a b'()+_,-./:=?")
        );
        for bad in [
            "text/plain; boundary=x",
            "multipart/form-data",
            "multipart/form-data; boundary=",
            "multipart/form-data; boundary=\"\"",
            "multipart/form-data; boundary=\"x",
            "multipart/form-data; boundary=x; boundary=y",
            "multipart/form-data; boundary=a\u{7f}",
            "multipart/form-data; boundary=\"ends with space \"",
            "multipart/form-data; boundary=x;junk",
            "multipart/form-data; boundary=a\"b",
        ] {
            assert_eq!(boundary(bad), None, "{bad:?}");
        }
        let long = "x".repeat(71);
        assert_eq!(
            boundary(&format!("multipart/form-data; boundary={long}")),
            None
        );
    }

    #[test]
    fn filenames_from_disposition() {
        assert_eq!(
            disposition_filename("form-data; name=\"file\"; filename=\"a b.jpg\""),
            Ok(Some("a b.jpg".into()))
        );
        assert_eq!(
            disposition_filename("form-data; name=x; filename=plain.txt"),
            Ok(Some("plain.txt".into()))
        );
        assert_eq!(disposition_filename("form-data; name=\"note\""), Ok(None));
        assert_eq!(
            disposition_filename("form-data; filename=\"Résumé ünï.pdf\""),
            Ok(Some("Résumé ünï.pdf".into()))
        );
        for bad in [
            "attachment; filename=\"x\"",
            "form-data; filename=\"unterminated",
            "form-data; filename=\"a\"; filename=\"b\"",
            "form-data; novalue",
        ] {
            assert!(disposition_filename(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parts_survive_any_chunking() {
        let big: Vec<u8> = (0..70_000u32).map(|i| (i * 31 % 251) as u8).collect();
        // Data that contains CRLF, a dash run and a near-boundary.
        let tricky = format!("line1\r\n--{}\r\n--x\r\n", &B[..B.len() - 1]).into_bytes();
        let input = body(&[
            ("photo.jpg", &big),
            ("notes.txt", &tricky),
            ("empty.bin", b""),
        ]);
        for chunk in [1, 2, 3, 7, 64, 1000, 4096, input.len()] {
            let parts = run(&input, chunk).unwrap_or_else(|e| panic!("chunk {chunk}: {e:?}"));
            assert_eq!(parts.len(), 3, "chunk {chunk}");
            assert_eq!(parts[0], (Some("photo.jpg".into()), big.clone()));
            assert_eq!(parts[1], (Some("notes.txt".into()), tricky.clone()));
            assert_eq!(parts[2], (Some("empty.bin".into()), Vec::new()));
        }
    }

    #[test]
    fn a_plain_field_has_no_filename() {
        let input = format!(
            "--{B}\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhello\r\n--{B}--"
        );
        assert_eq!(
            run(input.as_bytes(), 5),
            Ok(vec![(None, b"hello".to_vec())])
        );
    }

    #[test]
    fn malformed_bodies_are_rejected() {
        let head = |h: &str| format!("--{B}\r\n{h}\r\n\r\ndata\r\n--{B}--");
        // No Content-Disposition, a header line without a colon, two dispositions, a control
        // character, a part head that never ends.
        for bad in [
            head("Content-Type: text/plain"),
            head("Content-Disposition form-data"),
            head("Content-Disposition: form-data\r\nContent-Disposition: form-data"),
            head("Content-Disposition: form-data; filename=\"a\u{1}b\""),
            head("Content-Disposition: attachment; filename=\"x\""),
        ] {
            assert_eq!(
                run(bad.as_bytes(), 3),
                Err(MultipartError::Malformed),
                "{bad:?}"
            );
        }
        // Junk after a delimiter (neither CRLF nor "--").
        let junk = format!("--{B}xx\r\n");
        assert_eq!(run(junk.as_bytes(), 4), Err(MultipartError::Malformed));
        // A head longer than the limit.
        let long = format!("--{B}\r\nX-Pad: {}\r\n", "p".repeat(MAX_PART_HEAD));
        assert_eq!(run(long.as_bytes(), 512), Err(MultipartError::TooLarge));
        // Too many parts.
        let many: Vec<(&str, &[u8])> = (0..=MAX_PARTS).map(|_| ("a.txt", &b"x"[..])).collect();
        assert_eq!(run(&body(&many), 100), Err(MultipartError::TooLarge));
        // Cut before the closing delimiter, or no delimiter at all.
        let full = body(&[("a.txt", b"abc")]);
        assert_eq!(
            run(&full[..full.len() - 12], 9),
            Err(MultipartError::Truncated)
        );
        assert_eq!(
            run(b"no boundary here at all", 4),
            Err(MultipartError::Truncated)
        );
        assert_eq!(run(b"", 4), Err(MultipartError::Truncated));
    }

    #[test]
    fn memory_stays_bounded_while_streaming() {
        let mut m = Multipart::new(B);
        m.feed(
            format!("--{B}\r\nContent-Disposition: form-data; filename=\"x\"\r\n\r\n").as_bytes(),
            &mut |_| {},
        )
        .unwrap();
        let chunk = vec![0x55u8; 64 * 1024];
        for _ in 0..32 {
            m.feed(&chunk, &mut |_| {}).unwrap();
            assert!(
                m.pending.len() < B.len() + 8,
                "only a delimiter's length is kept"
            );
        }
        // A preamble without a delimiter is not kept either.
        let mut p = Multipart::new(B);
        p.feed(&chunk, &mut |_| {}).unwrap();
        assert!(p.pending.len() < B.len() + 8);
    }
}
