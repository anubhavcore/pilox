//! Windows' own cryptography (CNG), no crate: SHA-256 (the obs-websocket handshake, ARCHITECTURE
//! §9.9) and what the phone remote's sealed connection is made of (§9.4, `modules/deck/seal.rs`):
//! HMAC-SHA-256, X25519 and ChaCha20-Poly1305. The pseudo-handle algorithms need no provider to be
//! opened or closed.

use windows::core::PCWSTR;
use windows::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptDecrypt, BCryptDeriveKey, BCryptDestroyKey,
    BCryptDestroySecret, BCryptEncrypt, BCryptExportKey, BCryptFinalizeKeyPair,
    BCryptGenerateKeyPair, BCryptGenerateSymmetricKey, BCryptHash, BCryptImportKeyPair,
    BCryptOpenAlgorithmProvider, BCryptSecretAgreement, BCryptSetProperty, BCRYPT_ALG_HANDLE,
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
    BCRYPT_CHACHA20_POLY1305_ALG_HANDLE, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECC_CURVE_25519,
    BCRYPT_ECC_CURVE_NAME, BCRYPT_ECDH_ALGORITHM, BCRYPT_ECDH_PUBLIC_GENERIC_MAGIC, BCRYPT_FLAGS,
    BCRYPT_HANDLE, BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_KDF_RAW_SECRET, BCRYPT_KEY_HANDLE,
    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SECRET_HANDLE, BCRYPT_SHA256_ALG_HANDLE,
};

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

/// `N` random bytes from the system RNG; None when CNG fails.
pub fn random<const N: usize>() -> Option<[u8; N]> {
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let mut b = [0u8; N];
    // SAFETY: no algorithm handle with the system-preferred flag; the buffer is a live slice.
    let status = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    status.is_ok().then_some(b)
}

/// HMAC-SHA-256 (RFC 2104); None when CNG reports a failure.
pub fn hmac(key: &[u8], data: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    // SAFETY: as `sha256`, with a live key slice.
    let status = unsafe { BCryptHash(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(key), data, &mut out) };
    status.is_ok().then_some(out)
}

/// The length of an X25519 key and of the secret two of them agree on.
pub const X25519_LEN: usize = 32;
/// BCRYPT_ECCKEY_BLOB: magic and key length, then X and Y (Y is unused on this curve).
const ECC_HEAD: usize = 8;
const ECC_BLOB: usize = ECC_HEAD + 2 * X25519_LEN;

struct Alg(BCRYPT_ALG_HANDLE);

impl Drop for Alg {
    fn drop(&mut self) {
        // SAFETY: a provider handle this type opened and owns.
        let _ = unsafe { BCryptCloseAlgorithmProvider(self.0, 0) };
    }
}

struct Key(BCRYPT_KEY_HANDLE);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a key handle this type was given by CNG and owns.
        let _ = unsafe { BCryptDestroyKey(self.0) };
    }
}

struct Agreed(BCRYPT_SECRET_HANDLE);

impl Drop for Agreed {
    fn drop(&mut self) {
        // SAFETY: a secret handle this type was given by CNG and owns.
        let _ = unsafe { BCryptDestroySecret(self.0) };
    }
}

/// CNG's name for a string property's bytes, its NUL included.
fn wide_bytes(s: PCWSTR) -> Vec<u8> {
    // SAFETY: a NUL-terminated constant of the windows crate.
    let w = unsafe { s.as_wide() };
    w.iter()
        .chain(std::iter::once(&0))
        .flat_map(|c| c.to_le_bytes())
        .collect()
}

/// One side's key pair for one connection (RFC 7748). The private half never leaves CNG.
pub struct X25519 {
    // Before `alg`: a key goes before the provider it came from.
    key: Key,
    alg: Alg,
}

impl X25519 {
    fn provider() -> Option<Alg> {
        let mut h = BCRYPT_ALG_HANDLE::default();
        let curve = wide_bytes(BCRYPT_ECC_CURVE_25519);
        // SAFETY: the out handle is a live local, owned by `Alg` once opened; the property is a
        // NUL-terminated wide string given as bytes.
        unsafe {
            if !BCryptOpenAlgorithmProvider(
                &mut h,
                BCRYPT_ECDH_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
            .is_ok()
            {
                return None;
            }
            let alg = Alg(h);
            BCryptSetProperty(BCRYPT_HANDLE(h.0), BCRYPT_ECC_CURVE_NAME, &curve, 0)
                .is_ok()
                .then_some(alg)
        }
    }

    /// A fresh random pair; None when CNG cannot.
    pub fn new() -> Option<Self> {
        let alg = Self::provider()?;
        let mut h = BCRYPT_KEY_HANDLE::default();
        // SAFETY: a live provider set to the curve; the new key is owned by `Key` at once.
        unsafe {
            if !BCryptGenerateKeyPair(alg.0, &mut h, 255, 0).is_ok() {
                return None;
            }
            let key = Key(h);
            BCryptFinalizeKeyPair(h, 0)
                .is_ok()
                .then_some(Self { key, alg })
        }
    }

    pub fn public(&self) -> Option<[u8; X25519_LEN]> {
        let mut blob = [0u8; ECC_BLOB];
        let mut n = 0u32;
        // SAFETY: a live key; the blob is a live slice of the size this curve needs.
        let status = unsafe {
            BCryptExportKey(
                self.key.0,
                None,
                BCRYPT_ECCPUBLIC_BLOB,
                Some(&mut blob),
                &mut n,
                0,
            )
        };
        (status.is_ok() && n as usize == ECC_BLOB)
            .then(|| blob[ECC_HEAD..ECC_HEAD + X25519_LEN].try_into().ok())?
    }

    /// The secret agreed with the other side's public key. None when CNG fails, and for a
    /// public key that forces the secret to zero (RFC 7748 §6.1).
    pub fn agree(&self, peer: &[u8; X25519_LEN]) -> Option<[u8; X25519_LEN]> {
        let mut blob = [0u8; ECC_BLOB];
        blob[..4].copy_from_slice(&BCRYPT_ECDH_PUBLIC_GENERIC_MAGIC.to_le_bytes());
        blob[4..ECC_HEAD].copy_from_slice(&(X25519_LEN as u32).to_le_bytes());
        blob[ECC_HEAD..ECC_HEAD + X25519_LEN].copy_from_slice(peer);
        let mut out = [0u8; X25519_LEN];
        let mut n = 0u32;
        // SAFETY: live handles, each owned by its guard as soon as CNG gave it; the slices
        // live for the calls.
        unsafe {
            let mut h = BCRYPT_KEY_HANDLE::default();
            if !BCryptImportKeyPair(self.alg.0, None, BCRYPT_ECCPUBLIC_BLOB, &mut h, &blob, 0)
                .is_ok()
            {
                return None;
            }
            let theirs = Key(h);
            let mut s = BCRYPT_SECRET_HANDLE::default();
            if !BCryptSecretAgreement(self.key.0, theirs.0, &mut s, 0).is_ok() {
                return None;
            }
            let s = Agreed(s);
            if !BCryptDeriveKey(s.0, BCRYPT_KDF_RAW_SECRET, None, Some(&mut out), &mut n, 0).is_ok()
            {
                return None;
            }
        }
        // CNG gives the number with its highest byte first; RFC 7748 writes the lowest first.
        out.reverse();
        (n as usize == X25519_LEN && out != [0; X25519_LEN]).then_some(out)
    }
}

/// What ChaCha20-Poly1305 adds to a message.
pub const TAG_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;

/// ChaCha20-Poly1305 (RFC 8439) with one key and no associated data. Windows 11 has it, Windows
/// 10 has not: `new` is None there.
pub struct Cipher(Key);

impl Cipher {
    pub fn new(key: &[u8; 32]) -> Option<Self> {
        let mut h = BCRYPT_KEY_HANDLE::default();
        // SAFETY: a pseudo-handle valid for the process; CNG allocates the key object itself.
        let status = unsafe {
            BCryptGenerateSymmetricKey(BCRYPT_CHACHA20_POLY1305_ALG_HANDLE, &mut h, None, key, 0)
        };
        status.is_ok().then(|| Self(Key(h)))
    }

    /// Encrypts `buf` in place and appends the tag. The nonce must be new for this key.
    #[must_use]
    pub fn seal(&self, mut nonce: [u8; NONCE_LEN], buf: &mut Vec<u8>) -> bool {
        let mut tag = [0u8; TAG_LEN];
        let info = mode(&mut nonce, &mut tag);
        let mut n = 0u32;
        // SAFETY: `info` points at two live locals; CNG allows the same buffer as input and
        // output, and both views have the same length.
        let status = unsafe {
            let input = std::slice::from_raw_parts(buf.as_ptr(), buf.len());
            BCryptEncrypt(
                self.0 .0,
                Some(input),
                Some((&raw const info).cast()),
                None,
                Some(buf.as_mut_slice()),
                &mut n,
                BCRYPT_FLAGS(0),
            )
        };
        buf.extend_from_slice(&tag);
        status.is_ok()
    }

    /// Checks the tag at the end of `buf`, decrypts in place and drops the tag. False leaves
    /// nothing worth reading in `buf`.
    #[must_use]
    pub fn open(&self, mut nonce: [u8; NONCE_LEN], buf: &mut Vec<u8>) -> bool {
        let Some(len) = buf.len().checked_sub(TAG_LEN) else {
            buf.clear();
            return false;
        };
        let mut tag = [0u8; TAG_LEN];
        tag.copy_from_slice(&buf[len..]);
        buf.truncate(len);
        let info = mode(&mut nonce, &mut tag);
        let mut n = 0u32;
        // SAFETY: as in `seal`.
        let status = unsafe {
            let input = std::slice::from_raw_parts(buf.as_ptr(), buf.len());
            BCryptDecrypt(
                self.0 .0,
                Some(input),
                Some((&raw const info).cast()),
                None,
                Some(buf.as_mut_slice()),
                &mut n,
                BCRYPT_FLAGS(0),
            )
        };
        if !status.is_ok() {
            buf.clear();
        }
        status.is_ok()
    }
}

fn mode(
    nonce: &mut [u8; NONCE_LEN],
    tag: &mut [u8; TAG_LEN],
) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: NONCE_LEN as u32,
        pbTag: tag.as_mut_ptr(),
        cbTag: TAG_LEN as u32,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn random_values_are_hex_and_differ() {
        let a = random_hex(16).unwrap();
        assert_eq!(a.len(), 32);
        assert!(a
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, random_hex(16).unwrap());
        assert_ne!(random::<32>().unwrap(), random::<32>().unwrap());
    }

    /// RFC 4231, test case 2.
    #[test]
    fn hmac_example() {
        assert_eq!(
            hmac(b"Jefe", b"what do ya want for nothing?").unwrap(),
            hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")[..]
        );
    }

    /// RFC 8439 §2.8.2's key, nonce and text, without its associated data; the tag was computed
    /// with OpenSSL.
    #[test]
    fn cipher_matches_the_standard_and_refuses_changes() {
        let key: [u8; 32] = core::array::from_fn(|i| 0x80 + i as u8);
        let nonce: [u8; 12] = hex("070000004041424344454647").try_into().unwrap();
        let text = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let c = Cipher::new(&key).expect("Windows 11");
        let mut buf = text.to_vec();
        assert!(c.seal(nonce, &mut buf));
        assert_eq!(
            buf[..text.len()],
            hex(
                "d31a8d34648e60db7b86afbc53ef7ec2 a4aded51296e08fea9e2b5a736ee62d6
                 3dbea45e8ca9671282fafb69da92728b 1a71de0a9e060b2905d6a5b67ecd3b36
                 92ddbd7f2d778b8c9803aee328091b58 fab324e4fad675945585808b4831d7bc
                 3ff4def08e4b7a9de576d26586cec64b 6116"
            )[..]
        );
        assert_eq!(
            buf[text.len()..],
            hex("6a23a4681fd59456aea1d29f82477216")[..]
        );
        let sealed = buf.clone();
        assert!(c.open(nonce, &mut buf));
        assert_eq!(buf, text);
        for i in [0, 40, sealed.len() - 1] {
            let mut bad = sealed.clone();
            bad[i] ^= 1;
            assert!(!c.open(nonce, &mut bad), "byte {i}");
            assert!(bad.is_empty(), "nothing of it is handed on");
        }
        let mut other = nonce;
        other[4] ^= 1;
        assert!(!c.open(other, &mut sealed.clone()));
        assert!(!c.open(nonce, &mut vec![0; TAG_LEN - 1]));
        // An empty message is still sealed.
        let mut empty = Vec::new();
        assert!(c.seal(nonce, &mut empty) && empty.len() == TAG_LEN);
        assert!(c.open(nonce, &mut empty) && empty.is_empty());
    }

    /// X25519 written out after RFC 7748 §5, to check CNG's byte order against: a ladder over
    /// 16-bit limbs, for the tests alone.
    fn ladder(k: [u8; 32], u: [u8; 32]) -> [u8; 32] {
        type Fe = [i64; 16];
        fn carry(o: &mut Fe) {
            for i in 0..16 {
                o[i] += 1 << 16;
                let c = o[i] >> 16;
                if i < 15 {
                    o[i + 1] += c - 1;
                } else {
                    o[0] += 38 * (c - 1);
                }
                o[i] -= c << 16;
            }
        }
        fn mul(a: &Fe, b: &Fe) -> Fe {
            let mut t = [0i64; 31];
            for i in 0..16 {
                for j in 0..16 {
                    t[i + j] += a[i] * b[j];
                }
            }
            let mut o: Fe = core::array::from_fn(|i| t[i] + t.get(i + 16).map_or(0, |v| 38 * v));
            carry(&mut o);
            carry(&mut o);
            o
        }
        let add = |a: &Fe, b: &Fe| -> Fe { core::array::from_fn(|i| a[i] + b[i]) };
        let sub = |a: &Fe, b: &Fe| -> Fe { core::array::from_fn(|i| a[i] - b[i]) };
        let mut k = k;
        k[0] &= 248;
        k[31] = (k[31] & 127) | 64;
        let mut x: Fe =
            core::array::from_fn(|i| i64::from(u[2 * i]) + (i64::from(u[2 * i + 1]) << 8));
        x[15] &= 0x7fff;
        let one: Fe = core::array::from_fn(|i| i64::from(i == 0));
        let a24: Fe = core::array::from_fn(|i| [0xdb41, 1].get(i).copied().unwrap_or(0));
        let (mut a, mut b, mut c, mut d) = (one, x, [0; 16], one);
        for i in (0..255).rev() {
            let bit = k[i / 8] >> (i % 8) & 1 == 1;
            if bit {
                std::mem::swap(&mut a, &mut b);
                std::mem::swap(&mut c, &mut d);
            }
            let (e, f) = (add(&a, &c), sub(&a, &c));
            let (g, h) = (add(&b, &d), sub(&b, &d));
            let (ee, ff) = (mul(&e, &e), mul(&f, &f));
            let (p, q) = (mul(&g, &f), mul(&h, &e));
            let (s, t) = (add(&p, &q), sub(&p, &q));
            let w = sub(&ee, &ff);
            a = mul(&ee, &ff);
            c = mul(&w, &add(&mul(&w, &a24), &ee));
            b = mul(&s, &s);
            d = mul(&mul(&t, &t), &x);
            if bit {
                std::mem::swap(&mut a, &mut b);
                std::mem::swap(&mut c, &mut d);
            }
        }
        let mut inv = c;
        for i in (0..254).rev() {
            inv = mul(&inv, &inv);
            if i != 2 && i != 4 {
                inv = mul(&inv, &c);
            }
        }
        let mut n = mul(&a, &inv);
        for _ in 0..3 {
            carry(&mut n);
        }
        for _ in 0..2 {
            let mut m = [0i64; 16];
            m[0] = n[0] - 0xffed;
            for i in 1..15 {
                m[i] = n[i] - 0xffff - (m[i - 1] >> 16 & 1);
                m[i - 1] &= 0xffff;
            }
            m[15] = n[15] - 0x7fff - (m[14] >> 16 & 1);
            let less = m[15] >> 16 & 1 == 1;
            m[14] &= 0xffff;
            if !less {
                n = m;
            }
        }
        core::array::from_fn(|i| (n[i / 2] >> (8 * (i % 2))) as u8)
    }

    #[test]
    fn agreement_matches_the_standard() {
        let arr = |s: &str| -> [u8; 32] { hex(s).try_into().unwrap() };
        // RFC 7748 §6.1: the ladder above is right.
        let alice = arr("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let mut nine = [0u8; 32];
        nine[0] = 9;
        assert_eq!(
            ladder(alice, nine),
            arr("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
        );
        let bob = arr("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        assert_eq!(
            ladder(alice, ladder(bob, nine)),
            arr("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742")
        );
        // CNG against it, both ways round.
        for _ in 0..8 {
            let ours = X25519::new().unwrap();
            let theirs = random::<32>().unwrap();
            let secret = ours.agree(&ladder(theirs, nine)).unwrap();
            assert_eq!(secret, ladder(theirs, ours.public().unwrap()));
        }
        // A key that would make the secret zero whatever ours is.
        assert_eq!(X25519::new().unwrap().agree(&[0; 32]), None);
    }
}
