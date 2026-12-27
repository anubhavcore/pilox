//! obs-websocket v5 authentication (protocol.md, "Creating an authentication string") and the
//! standard base64 it is written in. Pure: the SHA-256 is passed in (BCrypt in the app), so the
//! composition is tested on its own.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// RFC 4648 base64 with padding.
pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            // A chunk of k bytes carries k + 1 sextets; the rest are padding.
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `base64(sha256(base64(sha256(password + salt)) + challenge))`. None when hashing failed.
pub fn auth_string(
    password: &str,
    salt: &str,
    challenge: &str,
    sha256: impl Fn(&[u8]) -> Option<[u8; 32]>,
) -> Option<String> {
    let mut first = String::with_capacity(password.len() + salt.len());
    first.push_str(password);
    first.push_str(salt);
    let secret = base64(&sha256(first.as_bytes())?);
    let mut second = secret;
    second.push_str(challenge);
    Some(base64(&sha256(second.as_bytes())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_rfc_4648_vectors() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), want, "{input}");
        }
        assert_eq!(base64(&[0xFB, 0xFF, 0xBF]), "+/+/");
    }

    #[test]
    fn sha256_is_the_fips_180_digest() {
        let d = crate::platform::crypto::sha256(b"abc").expect("BCrypt SHA-256");
        assert_eq!(
            d[..8],
            [0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea],
            "FIPS 180-2 appendix B.1"
        );
        assert_eq!(d[28..], [0xf2, 0x00, 0x15, 0xad]);
    }

    /// The protocol's documented example: password `supersecretpassword` with the Hello
    /// message's salt and challenge. protocol.md gives the inputs but not the result (and its
    /// Identify example carries a string from other inputs); the expected values were computed
    /// independently with .NET's SHA256.
    #[test]
    fn documented_example_authenticates() {
        let sha = crate::platform::crypto::sha256;
        let salt = "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=";
        let challenge = "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=";
        let secret = base64(
            &sha(b"supersecretpasswordlM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=").unwrap(),
        );
        assert_eq!(secret, "H1IfVz1pSREUQzbFTVnX/Tyb+gMhMik5x7yUBCY0PTs=");
        assert_eq!(
            auth_string("supersecretpassword", salt, challenge, sha).as_deref(),
            Some("1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=")
        );
        assert_eq!(auth_string("x", salt, challenge, |_| None), None);
    }
}
