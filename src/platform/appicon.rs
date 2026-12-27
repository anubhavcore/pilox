//! The icon of a media session's source app, decoded straight to the badge size (UI_SPEC §4,
//! ARCHITECTURE §4 rule 4). GSMTC reports an AppUserModelID: packaged and Start-menu apps
//! resolve through `shell:AppsFolder\<AUMID>`; a bare executable name (what some desktop
//! players report) is found on the search path.
//!
//! The shell lookup runs in a short-lived child process (`pilox.exe --icon <px> <id>`): the
//! AppsFolder namespace and icon caches it loads stayed resident for the life of the process
//! (measured +2.5 MB private bytes and 40 GDI objects after one lookup). T2 starts the child, reads the pixels from its stdout and waits for it to exit.

use windows::core::{Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::Storage::FileSystem::SearchPathW;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT,
};

/// Longest source id looked at (AUMIDs are far shorter; anything longer is not one).
const MAX_ID: usize = 512;

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: the bitmap was returned to us by GetImage and is owned exclusively.
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: the DC came from CreateCompatibleDC and is deleted once.
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

/// Parsing names to try for a source id, most specific first. Pure.
pub fn candidates(id: &str) -> Vec<String> {
    let id = id.trim();
    if id.is_empty() || id.len() > MAX_ID {
        return Vec::new();
    }
    let mut out = vec![format!("shell:AppsFolder\\{id}")];
    if id.contains(":\\") {
        out.push(id.to_owned());
    }
    out
}

/// True for a bare executable name such as `Spotify.exe`. Pure.
pub fn is_exe_name(id: &str) -> bool {
    let id = id.trim();
    id.len() > 4
        && id.len() < 260
        && id[id.len() - 4..].eq_ignore_ascii_case(".exe")
        && !id.contains(['\\', '/', ':'])
}

/// Premultiplied BGRA `px` x `px` icon of the source app, or None when it cannot be resolved.
fn source_icon(id: &str, px: u32) -> Option<Vec<u8>> {
    let mut names = candidates(id);
    if is_exe_name(id) {
        if let Some(path) = search_path(id.trim()) {
            names.push(path);
        }
    }
    names
        .iter()
        .find_map(|n| image_for(n, px, SIIGBF_ICONONLY).ok().flatten())
}

/// Bytes of a badge of `px` pixels.
/// Largest image side a helper makes (Pilox Remote's app icons; badges and thumbnails are
/// smaller).
pub const MAX_PX: u32 = 128;

fn badge_len(px: u32) -> usize {
    let side = px.clamp(16, MAX_PX) as usize;
    side * side * 4
}

/// The source app's icon, resolved in a child process so the shell's caches never live in
/// Pilox. Blocking (T2 only). None when the app cannot be resolved or the child fails.
pub fn source_icon_isolated(id: &str, px: u32) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    if candidates(id).is_empty() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let mut child = Command::new(exe)
        .args(["--icon", &px.to_string(), id])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let want = badge_len(px);
    let mut pixels = Vec::with_capacity(want);
    let read = child
        .stdout
        .take()
        .map(|out| out.take(want as u64).read_to_end(&mut pixels));
    let status = child.wait().ok()?;
    (status.success() && matches!(read, Some(Ok(n)) if n == want)).then_some(pixels)
}

/// Most files thumbnailed by one child (the shelf page).
pub const MAX_THUMBS: usize = 16;

/// Shell thumbnails (or icons) of files, `px` square, made in one child process
/// (`pilox.exe --thumbs <px>`, paths on stdin, one line each; per item one status byte then the
/// pixels). Blocking (T2 only). One entry per path, None where the shell had no image.
pub fn thumbnails_isolated(paths: &[&str], px: u32) -> Vec<Option<Vec<u8>>> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let paths = &paths[..paths.len().min(MAX_THUMBS)];
    let none = || paths.iter().map(|_| None).collect();
    let Ok(exe) = std::env::current_exe() else {
        return none();
    };
    let Ok(mut child) = Command::new(exe)
        .args(["--thumbs", &px.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return none();
    };
    if let Some(mut input) = child.stdin.take() {
        let list: String = paths.iter().map(|p| format!("{p}\n")).collect();
        let _ = input.write_all(list.as_bytes());
    }
    let len = badge_len(px);
    let mut out = Vec::with_capacity(paths.len());
    if let Some(mut stdout) = child.stdout.take() {
        for _ in paths {
            let mut flag = [0u8; 1];
            if stdout.read_exact(&mut flag).is_err() {
                break;
            }
            if flag[0] == 1 {
                let mut pixels = vec![0u8; len];
                if stdout.read_exact(&mut pixels).is_err() {
                    break;
                }
                out.push(Some(pixels));
            } else {
                out.push(None);
            }
        }
    }
    let _ = child.wait();
    out.resize_with(paths.len(), || None);
    out
}

/// `pilox.exe --thumbs <px>`: the child half of `thumbnails_isolated`.
fn thumbs_main(px: u32) -> i32 {
    use std::io::{BufRead, Write};
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines().take(MAX_THUMBS) {
        let Ok(path) = line else {
            break;
        };
        let img = image_for(path.trim(), px, SIIGBF_RESIZETOFIT)
            .ok()
            .flatten();
        let r = match img {
            Some(p) if p.len() == badge_len(px) => {
                out.write_all(&[1]).and_then(|()| out.write_all(&p))
            }
            _ => out.write_all(&[0]),
        };
        if r.is_err() {
            return 1;
        }
    }
    i32::from(out.flush().is_err())
}

/// `pilox.exe --icon <px> <id>`: the child half of `source_icon_isolated`. Returns the exit
/// code when the arguments ask for it (0: the pixels were written to stdout), None otherwise.
/// Runs before the logger and the single-instance guard: it writes nothing but stdout.
pub fn helper_main(args: &[String]) -> Option<i32> {
    use std::io::Write;
    if let [flag] = args {
        if flag == "--apps" {
            let _com = super::ComMta::init();
            return Some(super::launcher::apps_main());
        }
    }
    if let [flag, px] = args {
        if flag == "--sampler" {
            let (temp, net, slow) = super::telemetry::parse_child_flags(px)?;
            return Some(super::telemetry::child_main(temp, net, slow));
        }
        if flag == "--thumbs" {
            let px: u32 = px.parse().ok()?;
            let _com = super::ComMta::init();
            return Some(thumbs_main(px));
        }
    }
    let [flag, px, id] = args else {
        return None;
    };
    if flag == "--video" {
        return Some(super::videowall::child_main(px, id));
    }
    if flag != "--icon" {
        return None;
    }
    let px: u32 = px.parse().ok()?;
    let _com = super::ComMta::init();
    let code = match source_icon(id, px) {
        Some(p) if p.len() == badge_len(px) => {
            let mut out = std::io::stdout().lock();
            if out.write_all(&p).and_then(|()| out.flush()).is_ok() {
                0
            } else {
                1
            }
        }
        _ => 1,
    };
    Some(code)
}

fn search_path(exe: &str) -> Option<String> {
    let name = HSTRING::from(exe);
    let mut buf = [0u16; 260];
    // SAFETY: `name` is NUL-terminated and outlives the call; the buffer length is passed.
    let n = unsafe { SearchPathW(PCWSTR::null(), &name, PCWSTR::null(), Some(&mut buf), None) };
    let n = n as usize;
    (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
}

/// The shell's image of `name` (`flags`: icon only, or thumbnail resized to fit), centred on a
/// transparent `px` square, premultiplied BGRA.
fn image_for(name: &str, px: u32, flags: SIIGBF) -> Result<Option<Vec<u8>>> {
    let name = HSTRING::from(name);
    let side = px.clamp(16, MAX_PX) as i32;
    // SAFETY: shell calls with a NUL-terminated name; the returned bitmap is owned by `Bitmap`
    // and the memory DC by `MemoryDc`, both released on every path; GetDIBits writes at most
    // side * side * 4 bytes into a buffer of exactly that size.
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&name, None)?;
        let bmp = Bitmap(factory.GetImage(SIZE { cx: side, cy: side }, flags)?);
        let mut info = BITMAP::default();
        let got = GetObjectW(
            bmp.0.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut info as *mut _ as *mut _),
        );
        let (bw, bh) = (info.bmWidth, info.bmHeight.abs());
        if got == 0 || bw <= 0 || bh <= 0 || bw > side || bh > side {
            return Ok(None);
        }
        let dc = MemoryDc(CreateCompatibleDC(None));
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bw,
                biHeight: -bh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (bw * bh * 4) as usize];
        let lines = GetDIBits(
            dc.0,
            bmp.0,
            0,
            bh as u32,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bi,
            DIB_RGB_COLORS,
        );
        if lines != bh {
            return Ok(None);
        }
        premultiply(&mut pixels);
        Ok(Some(letterbox(
            &pixels,
            bw as usize,
            bh as usize,
            side as usize,
        )))
    }
}

/// A `w` x `h` image centred on a transparent `side` square (w, h <= side). Pure.
pub fn letterbox(px: &[u8], w: usize, h: usize, side: usize) -> Vec<u8> {
    if w == side && h == side {
        return px.to_vec();
    }
    let mut out = vec![0u8; side * side * 4];
    let (x0, y0) = ((side - w) / 2, (side - h) / 2);
    for y in 0..h {
        let src = &px[y * w * 4..(y + 1) * w * 4];
        let at = ((y0 + y) * side + x0) * 4;
        out[at..at + w * 4].copy_from_slice(src);
    }
    out
}

/// Shell icon bitmaps arrive premultiplied, straight, or (old icons) without alpha. Makes
/// them premultiplied BGRA. Pure.
pub fn premultiply(px: &mut [u8]) {
    let (quads, _) = px.as_chunks_mut::<4>();
    let has_alpha = quads.iter().any(|p| p[3] != 0);
    if !has_alpha {
        for p in quads.iter_mut() {
            p[3] = 255;
        }
        return;
    }
    let straight = quads.iter().any(|p| p[0].max(p[1]).max(p[2]) > p[3]);
    if straight {
        for p in quads.iter_mut() {
            let a = u16::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
}

/// Premultiplied BGRA back to straight alpha (a PNG for the phone). Pure.
pub fn unpremultiply(px: &mut [u8]) {
    for p in px.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpremultiply_restores_straight_alpha() {
        let mut px = [100, 50, 0, 128, 9, 9, 9, 0, 10, 20, 30, 255];
        unpremultiply(&mut px);
        assert_eq!(px, [199, 100, 0, 128, 9, 9, 9, 0, 10, 20, 30, 255]);
    }

    #[test]
    fn source_ids_map_to_parsing_names() {
        assert_eq!(
            candidates("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
            vec!["shell:AppsFolder\\Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"]
        );
        assert_eq!(
            candidates("C:\\Apps\\player.exe"),
            vec![
                "shell:AppsFolder\\C:\\Apps\\player.exe",
                "C:\\Apps\\player.exe"
            ]
        );
        assert!(candidates("  ").is_empty());
        assert!(candidates(&"x".repeat(600)).is_empty());
    }

    #[test]
    fn bare_executable_names_are_recognised() {
        assert!(is_exe_name("Spotify.exe"));
        assert!(is_exe_name("powershell.EXE"));
        assert!(!is_exe_name("C:\\x\\a.exe"));
        assert!(!is_exe_name("Chrome"));
        assert!(!is_exe_name(".exe"));
    }

    #[test]
    fn letterboxing_centres_the_image() {
        let img = [9u8; 8];
        let out = letterbox(&img, 2, 1, 4);
        assert_eq!(out.len(), 64);
        assert_eq!(&out[20..28], &[9; 8], "row 1, columns 1-2");
        assert_eq!(&out[..16], &[0; 16]);
        assert_eq!(letterbox(&[1; 16], 2, 2, 2), vec![1; 16]);
    }

    #[test]
    fn helper_arguments() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(helper_main(&a(&[])), None);
        assert_eq!(helper_main(&a(&["--demo", "5", "x"])), None);
        assert_eq!(helper_main(&a(&["--icon", "big", "x"])), None);
        assert_eq!(badge_len(30), 30 * 30 * 4);
        assert_eq!(badge_len(500), 128 * 128 * 4);
    }

    #[test]
    fn alpha_handling() {
        // Straight alpha: half-transparent white becomes premultiplied grey.
        let mut s = [255, 255, 255, 128];
        premultiply(&mut s);
        assert_eq!(s, [128, 128, 128, 128]);
        // Already premultiplied: unchanged.
        let mut p = [100, 50, 20, 128, 0, 0, 0, 0];
        premultiply(&mut p);
        assert_eq!(p, [100, 50, 20, 128, 0, 0, 0, 0]);
        // No alpha at all: opaque.
        let mut o = [10, 20, 30, 0];
        premultiply(&mut o);
        assert_eq!(o, [10, 20, 30, 255]);
    }
}
