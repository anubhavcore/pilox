//! The sealed connection between Pilox Remote and this PC (ARCHITECTURE §9.4, "The sealed
//! connection"; the phone's half is assets/remote/seal.js). A page from plain HTTP cannot use the
//! browser's TLS, so every WebSocket is encrypted inside: both sides make a fresh X25519 pair, and
//! HKDF-SHA-256 turns the agreed secret, the phone's own key and everything said in the open into one
//! ChaCha20-Poly1305 key per direction. Whoever records the Wi-Fi learns nothing, not even with the
//! phone's key found later; a message that was changed, repeated or left out ends the connection.
//!
//! In the open: `[1, phone id (8), public key (32)]` from the phone, `[1, public key (32)]` from the
//! PC. Everything after that is one sealed message per WebSocket message: the text or bytes, one
//! byte that says which (0 text, 1 bytes), and the tag. The phone's first one says what the
//! connection is for (`Open`), which also proves that it has the key; the PC answers `{code}`.

use std::io::{Error as IoError, ErrorKind};
use std::net::TcpStream;

use serde::Deserialize;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::CloseFrame;
use tungstenite::{Error, Message, WebSocket};

use crate::platform::crypto::{hmac, random, sha256, Cipher, NONCE_LEN, X25519, X25519_LEN};

const VERSION: u8 = 1;
const LABEL: &str = "pilox remote 1";
const ID_LEN: usize = 8;
const HELLO_LEN: usize = 1 + ID_LEN + X25519_LEN;
/// What a message grows by: its kind and the tag.
pub const OVERHEAD: usize = 17;
/// The largest message before the phone has shown its key: the hello, then a sealed `Open`.
pub const MAX_OPEN: usize = 1024;
/// The close code that says "this phone is not paired" (it cannot be sealed: there is no key).
const NOT_PAIRED: u16 = 4401;
/// A phone's key.
pub type PhoneKey = [u8; 32];
/// The phone id of one that wants to pair.
pub const NOBODY: u64 = 0;

/// What a connection is for: the phone's first sealed message.
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "open", rename_all = "lowercase", deny_unknown_fields)]
pub enum Open {
    /// Pilox Remote's messages (`proto.rs`).
    Remote {},
    /// Trackpad frames.
    Pad {},
    /// The live screen.
    Mirror {},
    /// The PC's sound; `mute` silences its speakers from the first packet.
    Audio {
        #[serde(default)]
        mute: bool,
    },
    /// One file from the phone: `size` bytes follow.
    Upload { name: String, size: u64 },
    /// One offered file.
    File { id: u32 },
    /// Only from `NOBODY`: the PIN, and the id this phone had before.
    Pair {
        pin: String,
        #[serde(default)]
        old: Option<String>,
    },
}

/// One direction: its key, and a nonce that counts the messages.
struct Direction {
    cipher: Cipher,
    n: u64,
}

impl Direction {
    fn new(key: &[u8; 32]) -> Option<Self> {
        Some(Self {
            cipher: Cipher::new(key)?,
            n: 0,
        })
    }

    fn nonce(&mut self) -> [u8; NONCE_LEN] {
        let mut b = [0; NONCE_LEN];
        b[4..].copy_from_slice(&self.n.to_le_bytes());
        self.n += 1;
        b
    }

    fn seal(&mut self, mut data: Vec<u8>, kind: u8) -> Option<Vec<u8>> {
        data.push(kind);
        let nonce = self.nonce();
        self.cipher.seal(nonce, &mut data).then_some(data)
    }

    fn open(&mut self, mut data: Vec<u8>) -> Option<Message> {
        let nonce = self.nonce();
        if !self.cipher.open(nonce, &mut data) {
            return None;
        }
        match data.pop()? {
            0 => Some(Message::Text(String::from_utf8(data).ok()?.into())),
            1 => Some(Message::Binary(data.into())),
            _ => None,
        }
    }
}

/// The phone's and the PC's key. Pure.
fn schedule(
    phone: &PhoneKey,
    shared: &[u8; X25519_LEN],
    said: &[u8],
    answer: &[u8],
) -> Option<[[u8; 32]; 2]> {
    let salt = sha256(&[LABEL.as_bytes(), said, answer].concat())?;
    // HKDF (RFC 5869) with one block of output per key.
    let prk = hmac(&salt, &[&phone[..], shared].concat())?;
    let key = |who: &str| hmac(&prk, &[LABEL.as_bytes(), who.as_bytes(), &[1]].concat());
    Some([key(" phone")?, key(" pc")?])
}

/// Whether this Windows has what the connection needs (Windows 10 has not).
pub fn available() -> bool {
    Cipher::new(&[0; 32]).is_some()
}

/// A connection whose phone has said its name but not proven it.
pub struct Greeted {
    ws: WebSocket<TcpStream>,
    said: Vec<u8>,
    /// Who it says it is; `NOBODY` wants to pair.
    pub phone: u64,
}

/// Reads the phone's hello. None: it is not one, or the phone left.
pub fn greet(mut ws: WebSocket<TcpStream>) -> Option<Greeted> {
    let said = next_binary(&mut ws)?;
    if said.len() != HELLO_LEN || said[0] != VERSION {
        return None;
    }
    let id = said[1..1 + ID_LEN].try_into().ok()?;
    Some(Greeted {
        ws,
        said,
        phone: u64::from_be_bytes(id),
    })
}

fn next_binary(ws: &mut WebSocket<TcpStream>) -> Option<Vec<u8>> {
    loop {
        match ws.read() {
            Ok(Message::Binary(b)) => return Some(b.into()),
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            _ => return None,
        }
    }
}

impl Greeted {
    /// Answers the hello and reads what the connection is for. `key`: this phone's, zeros for
    /// `NOBODY`, None for a phone that is not paired: it is let as far as one with a wrong key,
    /// then told. None: refused, or gone.
    pub fn finish(mut self, key: Option<PhoneKey>) -> Option<(Sealed, Open)> {
        let key = key.or_else(random)?;
        let ours = X25519::new()?;
        let answer = [&[VERSION][..], &ours.public()?].concat();
        let theirs = self.said[1 + ID_LEN..].try_into().ok()?;
        let shared = ours.agree(&theirs)?;
        let [phone, pc] = schedule(&key, &shared, &self.said, &answer)?;
        self.ws.send(Message::Binary(answer.into())).ok()?;
        let mut from = Direction::new(&phone)?;
        let first = next_binary(&mut self.ws)?;
        let open = match from.open(first) {
            Some(Message::Text(t)) => serde_json::from_str(t.as_str()).ok()?,
            _ => {
                let _ = self.ws.close(Some(CloseFrame {
                    code: CloseCode::Library(NOT_PAIRED),
                    reason: "".into(),
                }));
                let _ = self.ws.flush();
                return None;
            }
        };
        let sealed = Sealed {
            ws: self.ws,
            from,
            to: Direction::new(&pc)?,
        };
        Some((sealed, open))
    }
}

/// A WebSocket whose messages are sealed: used like tungstenite's own.
pub struct Sealed {
    ws: WebSocket<TcpStream>,
    from: Direction,
    to: Direction,
}

impl Sealed {
    pub fn get_ref(&self) -> &TcpStream {
        self.ws.get_ref()
    }

    /// The largest message taken from now on, before it is sealed.
    pub fn set_max(&mut self, bytes: usize) {
        self.ws.set_config(|c| {
            c.max_message_size = Some(bytes + OVERHEAD);
            c.max_frame_size = Some(bytes + OVERHEAD);
        });
    }

    /// As tungstenite's; a message that does not open is an error, and nothing after it is read.
    pub fn read(&mut self) -> Result<Message, Error> {
        let broken = || Error::Io(IoError::from(ErrorKind::InvalidData));
        match self.ws.read()? {
            Message::Binary(b) => self.from.open(b.into()).ok_or_else(broken),
            Message::Text(_) => Err(broken()),
            other => Ok(other),
        }
    }

    pub fn send(&mut self, m: Message) -> Result<(), Error> {
        let (data, kind) = match m {
            Message::Text(t) => (t.as_str().as_bytes().to_vec(), 0),
            Message::Binary(b) => (b.into(), 1),
            other => return self.ws.send(other),
        };
        let sealed = self
            .to
            .seal(data, kind)
            .ok_or_else(|| Error::Io(IoError::from(ErrorKind::Other)))?;
        self.ws.send(Message::Binary(sealed.into()))
    }

    /// The PC's first message, and the last word of a transfer.
    pub fn code(&mut self, code: u16) -> Result<(), Error> {
        self.send(Message::Text(format!("{{\"code\":{code}}}").into()))
    }

    pub fn flush(&mut self) -> Result<(), Error> {
        self.ws.flush()
    }

    pub fn close(&mut self, frame: Option<CloseFrame>) -> Result<(), Error> {
        self.ws.close(frame)
    }
}

/// The phone's half in Rust, for the server's tests.
#[cfg(test)]
pub mod client {
    use super::*;
    use std::net::Ipv4Addr;
    use std::time::Duration;

    /// Why a connection did not open.
    #[derive(Debug, PartialEq, Eq)]
    pub enum Refused {
        /// The WebSocket itself was refused with this status.
        Http(u16),
        /// Closed before a word: this phone is not paired (true), or something else.
        Closed(bool),
        /// The PC's first message had this code.
        Code(u16),
    }

    /// Connects as `phone`, says `open`, and gives the connection with the PC's first message.
    pub fn connect(
        port: u16,
        phone: u64,
        key: &PhoneKey,
        open: &str,
    ) -> Result<(Sealed, serde_json::Value), Refused> {
        let s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let url = format!("ws://127.0.0.1:{port}/ws");
        let mut ws = match tungstenite::client(url, s) {
            Ok((ws, _)) => ws,
            Err(tungstenite::HandshakeError::Failure(Error::Http(r))) => {
                return Err(Refused::Http(r.status().as_u16()))
            }
            Err(e) => panic!("{e:?}"),
        };
        let ours = X25519::new().unwrap();
        let said = [
            &[VERSION][..],
            &phone.to_be_bytes(),
            &ours.public().unwrap(),
        ]
        .concat();
        ws.send(Message::Binary(said.clone().into())).unwrap();
        let answer = next_binary(&mut ws).unwrap();
        let shared = ours.agree(answer[1..].try_into().unwrap()).unwrap();
        let [to, from] = schedule(key, &shared, &said, &answer).unwrap();
        let mut c = Sealed {
            ws,
            from: Direction::new(&from).unwrap(),
            to: Direction::new(&to).unwrap(),
        };
        c.send(Message::Text(open.into())).unwrap();
        let first = match c.read() {
            Ok(Message::Text(t)) => serde_json::from_str::<serde_json::Value>(&t).unwrap(),
            Ok(Message::Close(f)) => {
                let code = f.map(|f| u16::from(f.code));
                return Err(Refused::Closed(code == Some(NOT_PAIRED)));
            }
            _ => return Err(Refused::Closed(false)),
        };
        match first["code"].as_u64() {
            Some(200) => Ok((c, first)),
            code => Err(Refused::Code(code.unwrap_or(0) as u16)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// The same connection as in scripts/seal.mjs: the page and the PC make the same bytes.
    #[test]
    fn a_whole_connection() {
        let said = hex(
            "0100112233445566778520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a",
        );
        let answer = hex("01de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let shared: [u8; 32] =
            hex("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742")
                .try_into()
                .unwrap();
        let key: PhoneKey = core::array::from_fn(|i| i as u8);
        let [phone, pc] = schedule(&key, &shared, &said, &answer).unwrap();
        let first = hex("49def997905c409a92b408a3c04708792770612c0fe16e25ce79e55e2dcb6cdd0c0a");
        let second = hex("69e937f62b58bda52a57764e707f6f0ffa547d3c");
        let reply = hex("40591af719d969fbb4d3f69dcb02c340a968c87c0de6699f3372d34ac7");
        let from = || Direction::new(&phone).unwrap();
        let mut d = from();
        assert_eq!(
            d.open(first.clone()),
            Some(Message::Text(r#"{"open":"remote"}"#.into()))
        );
        assert_eq!(
            d.open(second.clone()),
            Some(Message::Binary(vec![1, 2, 3].into()))
        );
        let mut to = Direction::new(&pc).unwrap();
        assert_eq!(to.seal(br#"{"code":200}"#.to_vec(), 0), Some(reply.clone()));
        // Repeated, left out, changed, sent back to its sender, or nothing at all.
        let mut d = from();
        assert!(d.open(first.clone()).is_some());
        assert_eq!(d.open(first.clone()), None);
        assert_eq!(from().open(second), None);
        let mut bad = first;
        bad[3] ^= 1;
        assert_eq!(from().open(bad), None);
        assert_eq!(from().open(reply), None);
        assert_eq!(from().open(Vec::new()), None);
        // Another key, another secret or another word in the open: other keys.
        let base = [phone, pc];
        let mut k2 = key;
        k2[0] ^= 1;
        let mut s2 = shared;
        s2[0] ^= 1;
        let mut a2 = answer.clone();
        a2[5] ^= 1;
        for other in [
            schedule(&k2, &shared, &said, &answer),
            schedule(&key, &s2, &said, &answer),
            schedule(&key, &shared, &said, &a2),
        ] {
            let other = other.unwrap();
            assert!(other[0] != base[0] && other[1] != base[1]);
        }
        assert_ne!(phone, pc);
    }

    #[test]
    fn a_connection_says_what_it_is_for() {
        let p = |s: &str| serde_json::from_str::<Open>(s).ok();
        assert_eq!(p(r#"{"open":"remote"}"#), Some(Open::Remote {}));
        assert_eq!(p(r#"{"open":"audio"}"#), Some(Open::Audio { mute: false }));
        assert_eq!(
            p(r#"{"open":"upload","name":"a.txt","size":3}"#),
            Some(Open::Upload {
                name: "a.txt".into(),
                size: 3
            })
        );
        assert_eq!(p(r#"{"open":"file","id":7}"#), Some(Open::File { id: 7 }));
        for bad in [
            "",
            "{}",
            r#"{"open":"shell"}"#,
            r#"{"open":"remote","x":1}"#,
            r#"{"open":"file","id":-1}"#,
            r#"{"open":"upload","name":"a"}"#,
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }
}
