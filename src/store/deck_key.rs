//! `%AppData%\Pilox\deck.key` (Step 9a): the phone remote's 6-digit pairing PIN and the paired
//! phones, each with a key of its own (256 bits), kept out of settings.json so an exported or shared
//! settings file never carries them. New code replaces the PIN; removing a phone takes its key
//! away and leaves the others. Written through a temporary file and a rename. Never logged.
//! Blocking file work: T2 or the Deck's own threads, never T0.
//!
//! Several threads change it (T2 for the owner, a phone's thread when it pairs), so every change
//! goes through `update`: it reads the file, changes it and writes it under one lock. `rev` counts the
//! changes, so whoever holds a copy knows the newer one.

use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "deck.key";
pub const PIN_DIGITS: usize = 6;
/// Paired phones: capped.
pub const MAX_PHONES: usize = 16;
/// A phone's name: what `pairing::phone_name` gives, with a number.
const MAX_NAME: usize = 24;
const ID_CHARS: usize = 16;
const KEY_CHARS: usize = 64;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    /// 64 bits, lower-case hex, never 0: it is said in the open.
    pub id: String,
    /// 256 bits, lower-case hex.
    pub key: String,
    pub name: String,
    /// Unix seconds: when it was paired and when it last connected (to the day).
    #[serde(default)]
    pub paired: i64,
    #[serde(default)]
    pub seen: i64,
}

impl std::fmt::Debug for Phone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Phone({})", self.name)
    }
}

fn hex(s: &str, chars: usize) -> bool {
    s.len() == chars
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Phone {
    fn valid(&self) -> bool {
        hex(&self.id, ID_CHARS)
            && self.number() != 0
            && hex(&self.key, KEY_CHARS)
            && !self.name.is_empty()
            && self.name.len() <= MAX_NAME
    }

    /// The id as the connection's hello carries it; 0 for a malformed one.
    pub fn number(&self) -> u64 {
        u64::from_str_radix(&self.id, 16).unwrap_or(0)
    }

    pub fn secret(&self) -> Option<[u8; 32]> {
        let mut out = [0; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(self.key.get(2 * i..2 * i + 2)?, 16).ok()?;
        }
        Some(out)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeckKey {
    pub pin: String,
    /// In the order they were paired; at most `MAX_PHONES`.
    #[serde(default)]
    pub phones: Vec<Phone>,
    #[serde(default)]
    pub rev: u64,
}

impl std::fmt::Debug for DeckKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the PIN or a phone's key.
        write!(f, "DeckKey(rev {}, {} phones)", self.rev, self.phones.len())
    }
}

/// The file's bytes -> a key; None for a malformed file, without the phones that are. Pure.
pub fn parse(bytes: &[u8]) -> Option<DeckKey> {
    let mut k = serde_json::from_slice::<DeckKey>(bytes).ok()?;
    if k.pin.len() != PIN_DIGITS || !k.pin.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    k.phones.retain(Phone::valid);
    k.phones.truncate(MAX_PHONES);
    Some(k)
}

/// "iPhone", then "iPhone 2" beside one of that name, and so on. Pure.
fn free_name(phones: &[Phone], name: &str) -> String {
    let taken = |n: &str| phones.iter().any(|p| p.name == n);
    if !taken(name) {
        return name.to_owned();
    }
    (2..)
        .map(|i| format!("{name} {i}"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

impl DeckKey {
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    pub fn phone(&self, id: u64) -> Option<&Phone> {
        self.phones.iter().find(|p| p.number() == id)
    }

    /// Pairs a phone called `name` now (Unix seconds): a new id and key. `old`, the id it had
    /// before, goes and leaves it its name. None when the list is full or CNG fails.
    pub fn pair(&mut self, name: &str, old: Option<&str>, now: i64) -> Option<Phone> {
        let before = self
            .phones
            .iter()
            .position(|p| Some(p.id.as_str()) == old && p.name.starts_with(name))
            .map(|i| self.phones.remove(i).name);
        if self.phones.len() >= MAX_PHONES {
            return None;
        }
        let p = Phone {
            id: crate::platform::crypto::random_hex(ID_CHARS / 2)?,
            key: crate::platform::crypto::random_hex(KEY_CHARS / 2)?,
            name: before.unwrap_or_else(|| free_name(&self.phones, name)),
            paired: now,
            seen: now,
        };
        if !p.valid() {
            return None;
        }
        self.phones.push(p.clone());
        Some(p)
    }

    pub fn remove(&mut self, id: u64) {
        self.phones.retain(|p| p.number() != id);
    }
}

/// A uniform number below 10^6 from 32 random bits, or None when the draw falls in the biased
/// tail (above the largest multiple of 10^6). Pure.
pub fn pin_from(bits: u32) -> Option<String> {
    const LIMIT: u32 = 4_294_000_000;
    (bits < LIMIT).then(|| format!("{:06}", bits % 1_000_000))
}

/// A fresh random PIN (system RNG); None when CNG fails.
pub fn fresh_pin() -> Option<String> {
    (0..8).find_map(|_| pin_from(u32::from_le_bytes(crate::platform::crypto::random::<4>()?)))
}

/// A fresh PIN and no phones.
pub fn fresh() -> Option<DeckKey> {
    Some(DeckKey {
        pin: fresh_pin()?,
        phones: Vec::new(),
        rev: 0,
    })
}

fn load(dir: &Path) -> Option<DeckKey> {
    std::fs::read(dir.join(FILE)).ok().and_then(|b| parse(&b))
}

fn save(dir: &Path, key: &DeckKey) {
    if let Err(e) = crate::store::settings::write_named_atomic(dir, FILE, &key.to_json()) {
        crate::log!("deck: key not saved: {}", e.kind());
    }
}

/// One change at a time, whichever thread makes it.
static CHANGE: Mutex<()> = Mutex::new(());

/// Changes the saved key (`held` when there is no folder, or no file in it) and returns it as it
/// is now. A change that cannot be saved still holds until Pilox ends.
pub fn update(dir: Option<&Path>, held: &DeckKey, change: impl FnOnce(&mut DeckKey)) -> DeckKey {
    let _one = CHANGE.lock().unwrap_or_else(|p| p.into_inner());
    let mut k = dir.and_then(load).unwrap_or_else(|| held.clone());
    k.rev = k.rev.max(held.rev);
    change(&mut k);
    k.rev += 1;
    if let Some(d) = dir {
        save(d, &k);
    }
    k
}

/// The saved key, or a new one written now (first start, or an unreadable file).
pub fn load_or_create(dir: &Path) -> Option<DeckKey> {
    let _one = CHANGE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(k) = load(dir) {
        return Some(k);
    }
    let k = fresh()?;
    save(dir, &k);
    Some(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> DeckKey {
        let mut k = fresh().unwrap();
        k.pin = "012345".into();
        k
    }

    #[test]
    fn keys_round_trip_and_reject_bad_shapes() {
        let mut k = key();
        let p = k.pair("iPhone", None, 100).unwrap();
        assert_eq!(parse(&k.to_json()), Some(k.clone()));
        let shown = format!("{k:?} {p:?}");
        assert!(!shown.contains(&p.key) && !shown.contains(&p.id) && !shown.contains("012345"));
        for bad in [
            r#"{"pin":"12345"}"#,
            r#"{"pin":"12a456"}"#,
            r#"{"phones":[]}"#,
            "nonsense",
        ] {
            assert_eq!(parse(bad.as_bytes()), None, "{bad}");
        }
        // A file from before phones had keys: its PIN stays, its token is nobody's.
        let old = parse(br#"{"token":"00112233445566778899aabbccddeeff","pin":"012345"}"#).unwrap();
        assert_eq!((old.pin.as_str(), old.phones.len()), ("012345", 0));
        // A malformed phone goes, the others stay.
        for (field, bad) in [
            ("id", "0000000000000000"),
            ("id", "00FF000000000000"),
            ("id", "12"),
            ("key", "ab"),
            ("name", ""),
        ] {
            let mut j = serde_json::to_value(&k).unwrap();
            let mut broken = j["phones"][0].clone();
            broken[field] = bad.into();
            j["phones"].as_array_mut().unwrap().insert(0, broken);
            let got = parse(j.to_string().as_bytes()).unwrap();
            assert_eq!(got.phones, k.phones, "{field} {bad}");
        }
    }

    #[test]
    fn every_phone_has_its_own_key() {
        let mut k = key();
        let a = k.pair("iPhone", None, 1).unwrap();
        let b = k.pair("iPhone", None, 2).unwrap();
        let c = k.pair("Android", None, 3).unwrap();
        assert_eq!(
            [&*a.name, &*b.name, &*c.name],
            ["iPhone", "iPhone 2", "Android"]
        );
        assert!(a.key != b.key && a.id != b.id);
        assert_eq!(k.phone(b.number()).unwrap().secret().unwrap().len(), 32);
        // Removing one leaves the others as they were.
        k.remove(a.number());
        assert_eq!(k.phones, [b.clone(), c.clone()]);
        assert!(k.phone(a.number()).is_none());
        // A phone that pairs again takes its own place, not another's.
        let b2 = k.pair("iPhone", Some(&b.id), 4).unwrap();
        assert_eq!(b2.name, "iPhone 2");
        assert!(b2.key != b.key && k.phone(b.number()).is_none());
        assert_eq!(k.phones.len(), 2);
        let _ = k.pair("iPhone", Some(&c.id), 5).unwrap();
        assert!(k.phone(c.number()).is_some(), "not an Android's place");
        while k.pair("iPad", None, 6).is_some() {}
        assert_eq!(k.phones.len(), MAX_PHONES);
        assert!(k.phones.iter().all(Phone::valid));
    }

    #[test]
    fn pins_are_uniform_six_digits() {
        assert_eq!(pin_from(0).as_deref(), Some("000000"));
        assert_eq!(pin_from(1_000_007).as_deref(), Some("000007"));
        assert_eq!(pin_from(4_293_999_999).as_deref(), Some("999999"));
        assert_eq!(pin_from(4_294_000_000), None);
        assert_eq!(pin_from(u32::MAX), None);
        assert!(parse(&fresh().unwrap().to_json()).is_some());
    }

    #[test]
    fn a_key_is_created_once_and_changed_by_one_at_a_time() {
        let dir = std::env::temp_dir().join(format!("pilox-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = load_or_create(&dir).unwrap();
        assert_eq!(load_or_create(&dir).unwrap(), first);
        // Phones that pair at the same moment, each from the copy it knew: none is lost.
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    update(Some(&dir), &first, |k| {
                        k.pair("iPhone", None, 1);
                    })
                });
            }
        });
        let now = load_or_create(&dir).unwrap();
        assert_eq!((now.phones.len(), now.rev), (8, first.rev + 8));
        assert_eq!(now.pin, first.pin);
        assert!(!dir.join("deck.key.tmp").exists());
        std::fs::write(dir.join(FILE), b"garbage").unwrap();
        assert!(load_or_create(&dir).unwrap().phones.is_empty());
        // Without a folder it is the held one that changes.
        let k = update(None, &now, |k| k.pin = "999999".into());
        assert_eq!(
            (k.pin.as_str(), k.phones.len(), k.rev),
            ("999999", 8, now.rev + 1)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
