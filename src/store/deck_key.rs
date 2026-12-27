//! `%AppData%\Pilox\deck.key` (Step 9a): the phone remote's access token (128-bit, lower-case
//! hex, created once per install) and its 6-digit pairing PIN, kept out of settings.json so an
//! exported or shared settings file never carries them. Rotated together by Regenerate, the
//! PIN alone after a pairing lockout; written through a temporary file and a rename. Never
//! logged. Blocking file work: T2 or the Deck's own threads, never T0.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "deck.key";
pub const PIN_DIGITS: usize = 6;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeckKey {
    pub token: String,
    pub pin: String,
}

impl std::fmt::Debug for DeckKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the token or the PIN.
        f.write_str("DeckKey(..)")
    }
}

/// A token of the Deck's shape and a PIN of six digits. Pure.
pub fn valid(k: &DeckKey) -> bool {
    crate::modules::deck::http::split_token(&format!("/{}/", k.token)).is_some()
        && k.pin.len() == PIN_DIGITS
        && k.pin.bytes().all(|b| b.is_ascii_digit())
}

/// The file's bytes -> a key; None for anything malformed. Pure.
pub fn parse(bytes: &[u8]) -> Option<DeckKey> {
    serde_json::from_slice::<DeckKey>(bytes).ok().filter(valid)
}

impl DeckKey {
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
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
    for _ in 0..8 {
        let hex = crate::platform::crypto::random_hex(4)?;
        if let Some(p) = pin_from(u32::from_str_radix(&hex, 16).ok()?) {
            return Some(p);
        }
    }
    None
}

/// A fresh token and PIN.
pub fn fresh() -> Option<DeckKey> {
    Some(DeckKey {
        token: crate::platform::crypto::random_hex(16)?,
        pin: fresh_pin()?,
    })
}

/// Writes the key atomically.
pub fn save(dir: &Path, key: &DeckKey) -> std::io::Result<()> {
    crate::store::settings::write_named_atomic(dir, FILE, &key.to_json())
}

/// The saved key, or a new one written now (first start, or an unreadable file).
pub fn load_or_create(dir: &Path) -> Option<DeckKey> {
    if let Some(k) = std::fs::read(dir.join(FILE)).ok().and_then(|b| parse(&b)) {
        return Some(k);
    }
    let k = fresh()?;
    if let Err(e) = save(dir, &k) {
        crate::log!("deck: key not saved: {}", e.kind());
    }
    Some(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_reject_bad_shapes() {
        let k = DeckKey {
            token: "00112233445566778899aabbccddeeff".into(),
            pin: "012345".into(),
        };
        assert_eq!(parse(&k.to_json()), Some(k.clone()));
        assert!(!format!("{k:?}").contains("0011") && !format!("{k:?}").contains("012345"));
        for bad in [
            r#"{"token":"00112233445566778899AABBCCDDEEFF","pin":"012345"}"#,
            r#"{"token":"0011","pin":"012345"}"#,
            r#"{"token":"00112233445566778899aabbccddeeff","pin":"12345"}"#,
            r#"{"token":"00112233445566778899aabbccddeeff","pin":"12a456"}"#,
            r#"{"token":"00112233445566778899aabbccddeeff"}"#,
            "nonsense",
        ] {
            assert_eq!(parse(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn pins_are_uniform_six_digits() {
        assert_eq!(pin_from(0).as_deref(), Some("000000"));
        assert_eq!(pin_from(1_000_007).as_deref(), Some("000007"));
        assert_eq!(pin_from(4_293_999_999).as_deref(), Some("999999"));
        assert_eq!(pin_from(4_294_000_000), None);
        assert_eq!(pin_from(u32::MAX), None);
        let a = fresh().unwrap();
        assert!(valid(&a));
        assert_ne!(a, fresh().unwrap());
    }

    #[test]
    fn a_key_is_created_once_and_kept() {
        let dir = std::env::temp_dir().join(format!("pilox-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = load_or_create(&dir).unwrap();
        assert_eq!(load_or_create(&dir).unwrap(), first);
        let next = fresh().unwrap();
        save(&dir, &next).unwrap();
        assert_eq!(load_or_create(&dir).unwrap(), next);
        assert!(!dir.join("deck.key.tmp").exists());
        std::fs::write(dir.join(FILE), b"garbage").unwrap();
        assert_ne!(
            load_or_create(&dir).unwrap(),
            next,
            "a broken file is replaced"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
