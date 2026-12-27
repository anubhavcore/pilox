//! QR code encoder for the Deck's address (ARCHITECTURE §9.4), after ISO/IEC 18004: numeric,
//! alphanumeric and byte mode, error correction levels L, M and Q, versions 1 to 10. The
//! Deck encodes its URL in byte mode at level M (up to 213 bytes; the URL is under 70). Pure.
//!
//! ARCHITECTURE names the `qrcodegen` crate; it is not in this machine's cargo cache and the
//! build may not download anything, so this is a small encoder of the same construction
//! (Reed-Solomon over GF(256) with 0x11D, interleaved blocks, the eight masks scored by the
//! standard penalty rules). Phase 9.1 proves it against published worked examples (tests
//! below): ISO 18004's "01234567" 1-M, the "HELLO WORLD" 1-M and 1-Q symbols, a 5-Q symbol's
//! four interleaved blocks, and the format and version information examples.

/// Largest version encoded.
const MAX_VERSION: usize = 10;

/// Error correction level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ecl {
    /// Only the worked examples use L (the Deck boosts M to Q, never down).
    #[cfg(test)]
    L,
    M,
    Q,
}

impl Ecl {
    fn row(self) -> usize {
        match self {
            #[cfg(test)]
            Ecl::L => 0,
            Ecl::M => 1,
            Ecl::Q => 2,
        }
    }

    /// The two format bits (ISO 18004 table 12: L 01, M 00, Q 11; H, 10, is not used).
    pub fn format_bits(self) -> u32 {
        match self {
            #[cfg(test)]
            Ecl::L => 1,
            Ecl::M => 0,
            Ecl::Q => 3,
        }
    }
}

/// ECC codewords per block, [level][version] (ISO 18004 table 9).
const ECC_PER_BLOCK: [[usize; MAX_VERSION + 1]; 3] = [
    [0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18],
    [0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26],
    [0, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24],
];
/// Error correction blocks, [level][version] (ISO 18004 table 9).
const BLOCKS: [[usize; MAX_VERSION + 1]; 3] = [
    [0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4],
    [0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5],
    [0, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8],
];

/// Data mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Numeric,
    Alphanumeric,
    Byte,
}

const ALNUM: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

impl Mode {
    fn indicator(self) -> u32 {
        match self {
            Mode::Numeric => 0b0001,
            Mode::Alphanumeric => 0b0010,
            Mode::Byte => 0b0100,
        }
    }

    /// Character count bits for versions 1..=9 and 10..=26 (ISO 18004 table 3).
    fn count_bits(self, ver: usize) -> usize {
        let small = ver <= 9;
        match self {
            Mode::Numeric => {
                if small {
                    10
                } else {
                    12
                }
            }
            Mode::Alphanumeric => {
                if small {
                    9
                } else {
                    11
                }
            }
            Mode::Byte => {
                if small {
                    8
                } else {
                    16
                }
            }
        }
    }
}

/// A finished symbol: `size` x `size` modules, row-major, true = dark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qr {
    pub version: usize,
    pub ecl: Ecl,
    pub size: usize,
    pub mask: u8,
    modules: Vec<bool>,
}

impl Qr {
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.modules[y * self.size + x]
    }

    /// Dark runs per row as (x, y, width) in modules: what the view draws as rectangles.
    pub fn runs(&self) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        for y in 0..self.size {
            let mut x = 0;
            while x < self.size {
                if self.dark(x, y) {
                    let start = x;
                    while x < self.size && self.dark(x, y) {
                        x += 1;
                    }
                    out.push((start, y, x - start));
                } else {
                    x += 1;
                }
            }
        }
        out
    }
}

/// The most compact mode that carries every character of `data`. Pure.
pub fn mode_for(data: &[u8]) -> Mode {
    if data.iter().all(u8::is_ascii_digit) {
        Mode::Numeric
    } else if data.iter().all(|c| ALNUM.contains(c)) {
        Mode::Alphanumeric
    } else {
        Mode::Byte
    }
}

/// The Deck's encoding: the most compact mode, the smallest version that holds `data` at level
/// M, boosted to Q when that still fits the same version (more of the code may be damaged or
/// glared on a laptop screen). None when it does not fit version 10.
pub fn encode(data: &[u8]) -> Option<Qr> {
    let mode = mode_for(data);
    let m = encode_with(mode, data, Ecl::M, None)?;
    match encode_with(mode, data, Ecl::Q, None) {
        Some(q) if q.version == m.version => Some(q),
        _ => Some(m),
    }
}

/// Encodes `data` in `mode` at `ecl` in the smallest version that holds it, with the mask the
/// penalty rules choose (or `mask`). None when it does not fit or `data` has characters the
/// mode cannot carry.
pub fn encode_with(mode: Mode, data: &[u8], ecl: Ecl, mask: Option<u8>) -> Option<Qr> {
    let (version, codewords) =
        (1..=MAX_VERSION).find_map(|v| data_bytes_for(mode, data, v, ecl).map(|d| (v, d)))?;
    let codewords = add_ecc_and_interleave(&codewords, version, ecl);
    let mut m = Matrix::new(version);
    m.draw_function_patterns();
    m.draw_codewords(&codewords);
    let mask = match mask {
        Some(k) if k < 8 => k,
        Some(_) => return None,
        None => {
            let mut best: Option<(u32, u8)> = None;
            for k in 0..8u8 {
                m.apply_mask(k);
                m.draw_format_bits(ecl, k);
                let p = m.penalty();
                if best.is_none_or(|(bp, _)| p < bp) {
                    best = Some((p, k));
                }
                m.apply_mask(k); // XOR again undoes it
            }
            best?.1
        }
    };
    m.apply_mask(mask);
    m.draw_format_bits(ecl, mask);
    Some(Qr {
        version,
        ecl,
        size: m.size,
        mask,
        modules: m.modules,
    })
}

fn raw_data_modules(ver: usize) -> usize {
    let mut r = (16 * ver + 128) * ver + 64;
    if ver >= 2 {
        let align = ver / 7 + 2;
        r -= (25 * align - 10) * align - 55;
        if ver >= 7 {
            r -= 36;
        }
    }
    r
}

/// Data codewords of a symbol. Pure.
pub fn data_codewords(ver: usize, ecl: Ecl) -> usize {
    raw_data_modules(ver) / 8 - ECC_PER_BLOCK[ecl.row()][ver] * BLOCKS[ecl.row()][ver]
}

/// The segment's bits (mode, count, data), or None when a character does not fit the mode.
fn segment_bits(mode: Mode, data: &[u8], ver: usize) -> Option<Vec<bool>> {
    let mut bits = Vec::new();
    let push = |v: u32, n: usize, bits: &mut Vec<bool>| {
        for i in (0..n).rev() {
            bits.push((v >> i) & 1 == 1);
        }
    };
    let count_bits = mode.count_bits(ver);
    if data.len() >= 1 << count_bits {
        return None;
    }
    push(mode.indicator(), 4, &mut bits);
    push(data.len() as u32, count_bits, &mut bits);
    match mode {
        Mode::Numeric => {
            for chunk in data.chunks(3) {
                let mut v = 0u32;
                for &c in chunk {
                    if !c.is_ascii_digit() {
                        return None;
                    }
                    v = v * 10 + u32::from(c - b'0');
                }
                push(v, chunk.len() * 3 + 1, &mut bits);
            }
        }
        Mode::Alphanumeric => {
            let value = |c: u8| ALNUM.iter().position(|&a| a == c).map(|i| i as u32);
            for chunk in data.chunks(2) {
                match chunk {
                    [a, b] => push(value(*a)? * 45 + value(*b)?, 11, &mut bits),
                    [a] => push(value(*a)?, 6, &mut bits),
                    _ => {}
                }
            }
        }
        Mode::Byte => {
            for &b in data {
                push(u32::from(b), 8, &mut bits);
            }
        }
    }
    Some(bits)
}

/// Mode, count, data, terminator and padding as data codewords; None when it does not fit
/// version `ver` at `ecl`. Pure.
pub fn data_bytes_for(mode: Mode, data: &[u8], ver: usize, ecl: Ecl) -> Option<Vec<u8>> {
    let cap = data_codewords(ver, ecl) * 8;
    let mut bits = segment_bits(mode, data, ver)?;
    if bits.len() > cap {
        return None;
    }
    let term = (cap - bits.len()).min(4);
    bits.extend(std::iter::repeat_n(false, term));
    let pad = (8 - bits.len() % 8) % 8;
    bits.extend(std::iter::repeat_n(false, pad));
    let mut out: Vec<u8> = bits
        .chunks(8)
        .map(|c| c.iter().fold(0u8, |a, &b| (a << 1) | u8::from(b)))
        .collect();
    let mut fill = [0xEC, 0x11].into_iter().cycle();
    while out.len() < cap / 8 {
        out.push(fill.next().unwrap_or(0xEC));
    }
    Some(out)
}

/// Splits the data codewords into blocks, appends each block's ECC and interleaves them
/// (ISO 18004 §7.6). Pure.
pub fn add_ecc_and_interleave(data: &[u8], ver: usize, ecl: Ecl) -> Vec<u8> {
    let blocks = BLOCKS[ecl.row()][ver];
    let ecc_len = ECC_PER_BLOCK[ecl.row()][ver];
    let raw = raw_data_modules(ver) / 8;
    let short_blocks = blocks - raw % blocks;
    let short_len = raw / blocks;
    let divisor = rs_divisor(ecc_len);
    let mut all: Vec<Vec<u8>> = Vec::with_capacity(blocks);
    let mut k = 0;
    for i in 0..blocks {
        let len = short_len - ecc_len + usize::from(i >= short_blocks);
        let dat = &data[k..k + len];
        k += len;
        let ecc = rs_remainder(dat, &divisor);
        let mut b = dat.to_vec();
        if i < short_blocks {
            b.push(0);
        }
        b.extend_from_slice(&ecc);
        all.push(b);
    }
    let mut out = Vec::with_capacity(raw);
    for i in 0..all[0].len() {
        for (j, b) in all.iter().enumerate() {
            if i != short_len - ecc_len || j >= short_blocks {
                out.push(b[i]);
            }
        }
    }
    out
}

/// GF(256) product modulo x^8 + x^4 + x^3 + x^2 + 1. Pure.
pub fn rs_mul(x: u8, y: u8) -> u8 {
    let mut z: u32 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11D);
        z ^= ((u32::from(y) >> i) & 1) * u32::from(x);
    }
    z as u8
}

/// Generator polynomial coefficients of degree `degree` (leading 1 omitted). Pure.
pub fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut r = vec![0u8; degree];
    r[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            r[j] = rs_mul(r[j], root);
            if j + 1 < degree {
                r[j] ^= r[j + 1];
            }
        }
        root = rs_mul(root, 0x02);
    }
    r
}

/// Error correction codewords of `data`. Pure.
pub fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut r = vec![0u8; divisor.len()];
    for &b in data {
        let factor = b ^ r[0];
        r.rotate_left(1);
        let last = r.len() - 1;
        r[last] = 0;
        for (x, &y) in r.iter_mut().zip(divisor) {
            *x ^= rs_mul(y, factor);
        }
    }
    r
}

/// The 15 format bits for `ecl` and `mask`. Pure.
pub fn format_bits(ecl: Ecl, mask: u8) -> u32 {
    let data = (ecl.format_bits() << 3) | u32::from(mask);
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    ((data << 10) | rem) ^ 0x5412
}

/// The 18 version information bits (versions 7 and up). Pure.
pub fn version_bits(version: usize) -> u32 {
    let v = version as u32;
    let mut rem = v;
    for _ in 0..12 {
        rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
    }
    (v << 12) | rem
}

struct Matrix {
    version: usize,
    size: usize,
    modules: Vec<bool>,
    function: Vec<bool>,
}

impl Matrix {
    fn new(version: usize) -> Self {
        let size = version * 4 + 17;
        Self {
            version,
            size,
            modules: vec![false; size * size],
            function: vec![false; size * size],
        }
    }

    fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    fn set_function(&mut self, x: usize, y: usize, dark: bool) {
        self.modules[y * self.size + x] = dark;
        self.function[y * self.size + x] = true;
    }

    fn draw_function_patterns(&mut self) {
        let s = self.size;
        for i in 0..s {
            self.set_function(6, i, i % 2 == 0);
            self.set_function(i, 6, i % 2 == 0);
        }
        self.draw_finder(3, 3);
        self.draw_finder(s - 4, 3);
        self.draw_finder(3, s - 4);
        let pos = alignment_positions(self.version);
        let n = pos.len();
        for i in 0..n {
            for j in 0..n {
                let corner = (i == 0 && j == 0) || (i == 0 && j == n - 1) || (i == n - 1 && j == 0);
                if !corner {
                    self.draw_alignment(pos[i], pos[j]);
                }
            }
        }
        // Reserve the format areas (overwritten by draw_format_bits).
        self.draw_format_bits(Ecl::M, 0);
        self.draw_version();
    }

    fn draw_finder(&mut self, x: usize, y: usize) {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let dist = dx.abs().max(dy.abs());
                let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                if (0..self.size as i32).contains(&xx) && (0..self.size as i32).contains(&yy) {
                    self.set_function(xx as usize, yy as usize, dist != 2 && dist != 4);
                }
            }
        }
    }

    fn draw_alignment(&mut self, x: usize, y: usize) {
        for dy in -2i32..=2 {
            for dx in -2i32..=2 {
                let dark = dx.abs().max(dy.abs()) != 1;
                self.set_function((x as i32 + dx) as usize, (y as i32 + dy) as usize, dark);
            }
        }
    }

    fn draw_format_bits(&mut self, ecl: Ecl, mask: u8) {
        let bits = format_bits(ecl, mask);
        let bit = |i: usize| (bits >> i) & 1 == 1;
        let s = self.size;
        for i in 0..=5 {
            self.set_function(8, i, bit(i));
        }
        self.set_function(8, 7, bit(6));
        self.set_function(8, 8, bit(7));
        self.set_function(7, 8, bit(8));
        for i in 9..15 {
            self.set_function(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.set_function(s - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set_function(8, s - 15 + i, bit(i));
        }
        self.set_function(8, s - 8, true);
    }

    fn draw_version(&mut self) {
        if self.version < 7 {
            return;
        }
        let bits = version_bits(self.version);
        for i in 0..18 {
            let dark = (bits >> i) & 1 == 1;
            let (a, b) = (self.size - 11 + i % 3, i / 3);
            self.set_function(a, b, dark);
            self.set_function(b, a, dark);
        }
    }

    fn draw_codewords(&mut self, data: &[u8]) {
        let s = self.size;
        let total = data.len() * 8;
        let mut i = 0;
        let mut right = s as i32 - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for vert in 0..s {
                for j in 0..2 {
                    let x = (right - j) as usize;
                    let upward = (right + 1) & 2 == 0;
                    let y = if upward { s - 1 - vert } else { vert };
                    if !self.function[y * s + x] && i < total {
                        self.modules[y * s + x] = (data[i >> 3] >> (7 - (i & 7))) & 1 == 1;
                        i += 1;
                    }
                }
            }
            right -= 2;
        }
    }

    fn apply_mask(&mut self, mask: u8) {
        let s = self.size;
        for y in 0..s {
            for x in 0..s {
                let invert = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                if invert && !self.function[y * s + x] {
                    self.modules[y * s + x] ^= true;
                }
            }
        }
    }

    /// The standard penalty (lower is easier to read).
    fn penalty(&self) -> u32 {
        let s = self.size;
        let mut p = 0u32;
        let line = |get: &dyn Fn(usize) -> bool| -> u32 {
            let mut p = 0;
            let mut run = 1;
            for i in 1..s {
                if get(i) == get(i - 1) {
                    run += 1;
                    if run == 5 {
                        p += 3;
                    } else if run > 5 {
                        p += 1;
                    }
                } else {
                    run = 1;
                }
            }
            // Finder-like 1:1:3:1:1 with four light modules on one side (light outside).
            let at = |i: i32| i >= 0 && (i as usize) < s && get(i as usize);
            for i in -4..s as i32 {
                let core = at(i)
                    && !at(i + 1)
                    && at(i + 2)
                    && at(i + 3)
                    && at(i + 4)
                    && !at(i + 5)
                    && at(i + 6);
                if core && ((1..=4).all(|k| !at(i - k)) || (7..=10).all(|k| !at(i + k))) {
                    p += 40;
                }
            }
            p
        };
        for y in 0..s {
            p += line(&|x| self.get(x, y));
        }
        for x in 0..s {
            p += line(&|y| self.get(x, y));
        }
        for y in 0..s - 1 {
            for x in 0..s - 1 {
                let c = self.get(x, y);
                if c == self.get(x + 1, y) && c == self.get(x, y + 1) && c == self.get(x + 1, y + 1)
                {
                    p += 3;
                }
            }
        }
        let total = (s * s) as u32;
        let dark = self.modules.iter().filter(|&&d| d).count() as u32;
        let k = (dark * 20).abs_diff(total * 10).div_ceil(total) - 1;
        p + k * 10
    }
}

fn alignment_positions(ver: usize) -> Vec<usize> {
    if ver == 1 {
        return Vec::new();
    }
    let n = ver / 7 + 2;
    let size = ver * 4 + 17;
    let step = (ver * 8 + n * 3 + 5) / (n * 4 - 4) * 2;
    let mut r: Vec<usize> = (0..n - 1).map(|i| size - 7 - i * step).collect();
    r.push(6);
    r.reverse();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reed_solomon_matches_the_standard_example() {
        // ISO 18004 / Thonky "HELLO WORLD" 1-M: 16 data codewords, 10 ECC codewords.
        let data = [
            32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17,
        ];
        let ecc = rs_remainder(&data, &rs_divisor(10));
        assert_eq!(ecc, vec![196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
        assert_eq!(rs_mul(0, 0x53), 0);
        assert_eq!(rs_mul(1, 0x53), 0x53);
        assert_eq!(rs_mul(2, 0x80), 0x1D, "x^8 reduces by 0x11D");
    }

    #[test]
    fn byte_mode_bits_terminator_and_padding() {
        let d = data_bytes_for(Mode::Byte, b"a", 1, Ecl::M).unwrap();
        assert_eq!(d.len(), 16);
        assert_eq!(&d[..5], &[0x40, 0x16, 0x10, 0xEC, 0x11]);
        assert_eq!(d[15], 0xEC, "pad bytes alternate EC 11 from index 3");
    }

    #[test]
    fn version_grows_with_the_data_and_has_a_limit() {
        assert_eq!(encode(b"").map(|q| q.version), Some(1));
        assert_eq!(encode(&[b'x'; 14]).map(|q| q.version), Some(1));
        assert_eq!(encode(&[b'x'; 15]).map(|q| q.version), Some(2));
        let url = b"http://192.168.100.200:65535/0123456789abcdef0123456789abcdef/";
        let q = encode(url).unwrap();
        assert_eq!((q.version, q.size), (4, 33));
        assert_eq!(encode(&[b'x'; 213]).map(|q| q.version), Some(10));
        assert_eq!(encode(&[b'x'; 214]), None);
    }

    #[test]
    fn symbol_structure_and_format_bits_read_back() {
        let q = encode(b"http://127.0.0.1:50123/00112233445566778899aabbccddeeff/").unwrap();
        let s = q.size;
        // Finder pattern centres and their light separators.
        for (x, y) in [(3, 3), (s - 4, 3), (3, s - 4)] {
            assert!(q.dark(x, y) && !q.dark(x + 2, y) && q.dark(x + 3, y));
        }
        assert!(q.dark(8, s - 8), "the dark module");
        // Timing pattern.
        assert!((8..s - 8).all(|i| q.dark(i, 6) == (i % 2 == 0)));
        // First copy of the format bits, read back like a scanner.
        let mut bits = 0u32;
        let read = |x, y| u32::from(q.dark(x, y));
        for i in 0..=5 {
            bits |= read(8, i) << i;
        }
        bits |= read(8, 7) << 6 | read(8, 8) << 7 | read(7, 8) << 8;
        for i in 9..15 {
            bits |= read(14 - i, 8) << i;
        }
        assert_eq!(bits, format_bits(q.ecl, q.mask));
        let unmasked = bits ^ 0x5412;
        assert_eq!(unmasked >> 13, q.ecl.format_bits(), "the level read back");
        assert_eq!(((unmasked >> 10) & 7) as u8, q.mask);
        // Every format word differs from every other in at least 7 bits (BCH 15,5).
        for a in 0..8u8 {
            for b in a + 1..8 {
                assert!((format_bits(Ecl::M, a) ^ format_bits(Ecl::M, b)).count_ones() >= 7);
            }
        }
        // Rows of runs cover exactly the dark modules.
        let dark = (0..s * s).filter(|i| q.dark(i % s, i / s)).count();
        assert_eq!(q.runs().iter().map(|r| r.2).sum::<usize>(), dark);
        assert_eq!(encode(b"same"), encode(b"same"), "deterministic");
    }

    /// Reads the 15 format bits of the first copy, like a scanner.
    fn read_format(q: &Qr) -> u32 {
        let read = |x, y| u32::from(q.dark(x, y));
        let mut bits = 0u32;
        for i in 0..=5 {
            bits |= read(8, i) << i;
        }
        bits |= read(8, 7) << 6 | read(8, 8) << 7 | read(7, 8) << 8;
        for i in 9..15 {
            bits |= read(14 - i, 8) << i;
        }
        bits
    }

    fn bin(s: &str) -> u32 {
        u32::from_str_radix(s, 2).unwrap()
    }

    #[test]
    fn iso_18004_numeric_example_01234567_1m() {
        // ISO/IEC 18004 annex worked example: "01234567", version 1, level M, numeric mode.
        let data = data_bytes_for(Mode::Numeric, b"01234567", 1, Ecl::M).unwrap();
        assert_eq!(
            data,
            vec![16, 32, 12, 86, 97, 128, 236, 17, 236, 17, 236, 17, 236, 17, 236, 17]
        );
        let all = add_ecc_and_interleave(&data, 1, Ecl::M);
        assert_eq!(&all[16..], &[165, 36, 212, 193, 237, 54, 199, 135, 44, 85]);
        assert_eq!(
            encode_with(Mode::Numeric, b"01234567", Ecl::M, None)
                .unwrap()
                .version,
            1
        );
    }

    #[test]
    fn hello_world_1q() {
        // The widely published "HELLO WORLD" 1-Q (thonky.com QR tutorial, alphanumeric mode):
        // 13 data codewords, 13 error correction codewords, mask 0.
        let data = data_bytes_for(Mode::Alphanumeric, b"HELLO WORLD", 1, Ecl::Q).unwrap();
        assert_eq!(
            data,
            vec![32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236]
        );
        let all = add_ecc_and_interleave(&data, 1, Ecl::Q);
        assert_eq!(
            &all[13..],
            &[168, 72, 22, 82, 217, 54, 156, 0, 46, 15, 180, 122, 16]
        );
        let q = encode_with(Mode::Alphanumeric, b"HELLO WORLD", Ecl::Q, None).unwrap();
        assert_eq!((q.version, q.size), (1, 21));
        assert_eq!(q.mask, 0, "the tutorial's lowest-penalty mask");
        // Q (11) with mask 0 (000), BCH and the 101010000010010 mask: ISO 18004 table C.1.
        assert_eq!(format_bits(Ecl::Q, 0), bin("011010101011111"));
        assert_eq!(read_format(&q), format_bits(Ecl::Q, 0));
    }

    #[test]
    fn hello_world_1m() {
        let data = data_bytes_for(Mode::Alphanumeric, b"HELLO WORLD", 1, Ecl::M).unwrap();
        assert_eq!(
            data,
            vec![32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17]
        );
        let all = add_ecc_and_interleave(&data, 1, Ecl::M);
        assert_eq!(&all[16..], &[196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
    }

    #[test]
    fn five_q_blocks_interleave_like_the_tutorial() {
        // thonky.com "Structure Final Message": version 5-Q, two groups of two blocks
        // (15 and 16 data codewords), 18 ECC codewords each.
        let blocks: [&[u8]; 4] = [
            &[67, 85, 70, 134, 87, 38, 85, 194, 119, 50, 6, 18, 6, 103, 38],
            &[
                246, 246, 66, 7, 118, 134, 242, 7, 38, 86, 22, 198, 199, 146, 6,
            ],
            &[
                182, 230, 247, 119, 50, 7, 118, 134, 87, 38, 82, 6, 134, 151, 50, 7,
            ],
            &[
                70, 247, 118, 86, 194, 6, 151, 50, 224, 236, 17, 236, 17, 236, 17, 236,
            ],
        ];
        let data: Vec<u8> = blocks.concat();
        assert_eq!(data.len(), data_codewords(5, Ecl::Q));
        let all = add_ecc_and_interleave(&data, 5, Ecl::Q);
        let expect: Vec<u8> = vec![
            67, 246, 182, 70, 85, 246, 230, 247, 70, 66, 247, 118, 134, 7, 119, 86, 87, 118, 50,
            194, 38, 134, 7, 6, 85, 242, 118, 151, 194, 7, 134, 50, 119, 38, 87, 224, 50, 86, 38,
            236, 6, 22, 82, 17, 18, 198, 6, 236, 6, 199, 134, 17, 103, 146, 151, 236, 38, 6, 50,
            17, 7, 236, 213, 87, 148, 140, 199, 204, 116, 100, 11, 96, 177, 250, 45, 60, 212, 247,
            115, 202, 76, 108, 247, 182, 133, 131, 241, 124, 75, 37, 223, 157, 242, 104, 229, 200,
            238, 253, 248, 134, 76, 113, 154, 27, 195, 111, 117, 129, 230, 235, 154, 209, 189, 197,
            111, 17, 10, 83, 86, 163, 108, 6, 161, 163, 240, 205, 111, 120, 192, 89, 39, 133, 141,
            74,
        ];
        assert_eq!(all, expect);
        // 7 remainder bits: the 134 codewords leave them to the matrix as light modules.
        assert_eq!(raw_data_modules(5) - all.len() * 8, 7);
    }

    #[test]
    fn format_and_version_information_examples() {
        // thonky.com "Format and Version Information": L with mask 4, and version 7.
        assert_eq!(format_bits(Ecl::L, 4), bin("110011000101111"));
        assert_eq!(version_bits(7), bin("000111110010010100"));
        // ISO 18004 table D.1, first rows.
        assert_eq!(version_bits(8), bin("001000010110111100"));
        assert_eq!(version_bits(10), bin("001010010011010011"));
    }

    #[test]
    fn alignment_pattern_positions() {
        assert_eq!(alignment_positions(1), Vec::<usize>::new());
        assert_eq!(alignment_positions(2), vec![6, 18]);
        assert_eq!(alignment_positions(7), vec![6, 22, 38]);
        assert_eq!(alignment_positions(10), vec![6, 28, 50]);
    }
}
