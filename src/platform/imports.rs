//! Tests only: what the program needs from Windows before its first line runs. An import that
//! some Windows lacks keeps the whole program from starting there, so newer functions and the
//! media libraries (absent from N editions) are looked up at run time instead (`compclock`,
//! `mf`). The test binary links the same code as the program.

/// Libraries that Windows N editions come without.
const MEDIA: [&str; 7] = [
    "mf.dll",
    "mfplat.dll",
    "mfreadwrite.dll",
    "mfplay.dll",
    "mfmediaengine.dll",
    "evr.dll",
    "wmvcore.dll",
];

/// Functions that came after Windows 10 22H2 and that code like Pilox's reaches for, and
/// undocumented ones that no Windows promises.
const NEWER: [&str; 6] = [
    "PowerGetEffectiveOverlayScheme",
    "PowerSetActiveOverlayScheme",
    "DCompositionWaitForCompositorClock",
    "DCompositionBoostCompositorClock",
    "DCompositionGetFrameId",
    "DCompositionGetStatistics",
];

fn at<const N: usize>(b: &[u8], o: usize) -> Option<[u8; N]> {
    b.get(o..o.checked_add(N)?)?.try_into().ok()
}

fn u32_at(b: &[u8], o: usize) -> Option<usize> {
    at(b, o).map(|v| u32::from_le_bytes(v) as usize)
}

fn u16_at(b: &[u8], o: usize) -> Option<usize> {
    at(b, o).map(|v| usize::from(u16::from_le_bytes(v)))
}

fn text(b: &[u8], o: usize) -> Option<String> {
    let s = b.get(o..)?;
    let end = s.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&s[..end]).into_owned())
}

/// Every (library, function) in a 64-bit exe's import table; functions by number are left out.
fn imports(b: &[u8]) -> Option<Vec<(String, String)>> {
    let pe = u32_at(b, 0x3C)?;
    let sections = u16_at(b, pe + 6)?;
    let optional = pe + 24;
    let first = optional + u16_at(b, pe + 20)?;
    let place = |rva: usize| {
        (0..sections).find_map(|i| {
            let s = first + 40 * i;
            let (start, size, raw) = (u32_at(b, s + 12)?, u32_at(b, s + 16)?, u32_at(b, s + 20)?);
            (start..start + size)
                .contains(&rva)
                .then(|| raw + rva - start)
        })
    };
    let mut out = Vec::new();
    // The second data directory of a 64-bit optional header, 20 bytes per library.
    let mut dir = place(u32_at(b, optional + 112 + 8)?)?;
    loop {
        let (names, library, calls) = (u32_at(b, dir)?, u32_at(b, dir + 12)?, u32_at(b, dir + 16)?);
        if library == 0 {
            return Some(out);
        }
        let library = text(b, place(library)?)?.to_lowercase();
        let mut entry = place(if names == 0 { calls } else { names })?;
        loop {
            let v = u64::from_le_bytes(at(b, entry)?);
            if v == 0 {
                break;
            }
            if v >> 63 == 0 {
                // Two bytes of hint, then the name.
                out.push((library.clone(), text(b, place(v as usize)? + 2)?));
            }
            entry += 8;
        }
        dir += 20;
    }
}

#[test]
fn nothing_an_older_windows_or_an_n_edition_lacks_is_imported() {
    let exe = std::fs::read(std::env::current_exe().expect("path")).expect("exe");
    let all = imports(&exe).expect("import table");
    // The table was really read: libraries every build needs.
    for library in ["kernel32.dll", "user32.dll", "dwmapi.dll", "winsqlite3.dll"] {
        assert!(all.iter().any(|(l, _)| l == library), "{library}");
    }
    let bad: Vec<_> = all
        .iter()
        .filter(|(l, f)| MEDIA.contains(&l.as_str()) || NEWER.contains(&f.as_str()))
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}
