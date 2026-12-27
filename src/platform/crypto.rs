//! SHA-256 through CNG (the obs-websocket handshake, ARCHITECTURE §9.9). No crate: BCrypt's
//! pseudo-handle algorithm needs no provider to be opened or closed.

use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

/// One-shot SHA-256; None when CNG reports a failure.
pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    // SAFETY: the pseudo-handle is a constant valid for the process; input and output are live
    // slices for the call and the output has exactly the digest length.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    status.is_ok().then_some(out)
}

/// `n` random bytes from the system RNG as lower-case hex (the Deck token); None when CNG
/// fails.
pub fn random_hex(n: usize) -> Option<String> {
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let mut bytes = vec![0u8; n];
    // SAFETY: no algorithm handle with the system-preferred flag; the buffer is a live slice.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if !status.is_ok() {
        return None;
    }
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod random_tests {
    #[test]
    fn tokens_are_hex_and_differ() {
        let a = super::random_hex(16).unwrap();
        let b = super::random_hex(16).unwrap();
        assert_eq!(a.len(), 32);
        assert!(a
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, b);
        assert!(crate::modules::deck::http::split_token(&format!("/{a}/")).is_some());
    }
}
