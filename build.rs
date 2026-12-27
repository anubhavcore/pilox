//! Puts the resources into the exe: app.manifest (PerMonitorV2, UTF-8 code page, asInvoker,
//! Win10/11 supportedOS), the icon (assets/pilox.ico, drawn by scripts/app_icon.py) and the
//! version Explorer and Task Manager show. They are written as a .res file, which the linker
//! (rust-lld) takes as it is, so no resource compiler is needed.
//!
//! Also places WebView2Loader.dll next to the built exe (Phase 7): the web drawer loads it with
//! LoadLibrary only while a drawer is open (ARCHITECTURE §9.13). The file is the x64 loader that
//! ships inside the `webview2-com-sys` crate in cargo's registry; nothing is downloaded here.

use std::path::{Path, PathBuf};

/// Keep in step with the `webview2-com` version in Cargo.toml (its `-sys` crate shares it).
const WEBVIEW2_SYS: &str = "webview2-com-sys-0.39.1";
const LOADER: &str = "WebView2Loader.dll";

fn registry_loader() -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".cargo")))?;
    std::fs::read_dir(home.join("registry").join("src"))
        .ok()?
        .flatten()
        .map(|e| e.path().join(WEBVIEW2_SYS).join("x64").join(LOADER))
        .find(|p| p.is_file())
}

fn copy_loader() {
    let Some(src) = registry_loader() else {
        println!("cargo:warning={LOADER} not found in the cargo registry; the web drawer will report it missing");
        return;
    };
    println!("cargo:rerun-if-changed={}", src.display());
    // OUT_DIR lies below target\<profile>\build\ (pilox-<hash>\out, or pilox\<hash>\out in
    // newer cargo layouts): the exe's folder is the parent of that `build` folder.
    let Some(exe_dir) = std::env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .and_then(|o| {
            o.ancestors()
                .find(|a| a.file_name().is_some_and(|n| n == "build"))
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        })
    else {
        return;
    };
    let dst = exe_dir.join(LOADER);
    let same = std::fs::metadata(&dst)
        .ok()
        .zip(std::fs::metadata(&src).ok())
        .is_some_and(|(a, b)| a.len() == b.len());
    if !same {
        if let Err(e) = std::fs::copy(&src, &dst) {
            println!("cargo:warning=copying {LOADER} failed: {e}");
        }
    }
}

const COMPANY: &str = "Pilox";
const DESCRIPTION: &str = "Pilox";

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const NEUTRAL: u16 = 0;
const ENGLISH: u16 = 0x0409;

fn pad(v: &mut Vec<u8>) {
    v.resize(v.len().next_multiple_of(4), 0);
}

/// One entry of a .res file.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, language: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for ordinal in [kind, id] {
        out.extend(0xFFFFu16.to_le_bytes());
        out.extend(ordinal.to_le_bytes());
    }
    out.extend([0; 4]); // data version
    out.extend(0x1030u16.to_le_bytes()); // movable, pure, discardable
    out.extend(language.to_le_bytes());
    out.extend([0; 8]); // version, characteristics
    out.extend(data);
    pad(out);
}

/// A block of the version resource: its length, its value, its children.
fn block(key: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0; 2];
    let len = if text { value.len() / 2 } else { value.len() };
    b.extend((len as u16).to_le_bytes());
    b.extend(u16::from(text).to_le_bytes());
    b.extend(wide(key));
    pad(&mut b);
    b.extend(value);
    for c in children {
        pad(&mut b);
        b.extend(c);
    }
    let n = b.len() as u16;
    b[..2].copy_from_slice(&n.to_le_bytes());
    b
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(Some(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn version_info(version: &str) -> Vec<u8> {
    let mut n = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let mut next = || n.next().unwrap_or(0);
    let (major, minor, patch) = (next(), next(), next());
    let (high, low) = (major << 16 | minor, patch << 16);
    let fixed: Vec<u8> = [
        0xFEEF_04BD, // signature
        0x0001_0000,
        high,
        low,
        high,
        low,
        0x3F,        // flags mask
        0,           // flags
        0x0004_0004, // Windows NT
        1,           // an application
        0,
        0,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", COMPANY),
        ("FileDescription", DESCRIPTION),
        ("FileVersion", version),
        ("InternalName", "pilox"),
        ("OriginalFilename", "pilox.exe"),
        ("ProductName", "Pilox"),
        ("ProductVersion", version),
    ]
    .iter()
    .map(|(k, v)| block(k, &wide(v), true, &[]))
    .collect();
    let table = block("040904B0", &[], true, &strings);
    let translation = block(
        "Translation",
        &[ENGLISH, 0x04B0].map(u16::to_le_bytes).concat(),
        false,
        &[],
    );
    block(
        "VS_VERSION_INFO",
        &fixed,
        false,
        &[
            block("StringFileInfo", &[], true, &[table]),
            block("VarFileInfo", &[], true, &[translation]),
        ],
    )
}

fn resources() -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    resource(&mut out, 0, 0, 0, &[]); // the mark of a 32-bit .res file
    let ico = std::fs::read("assets/pilox.ico")?;
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    // The group is the file's own directory with each picture's id in place of its offset.
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let e = &ico[6 + 16 * usize::from(i)..][..16];
        let field = |at: usize| u32::from_le_bytes([e[at], e[at + 1], e[at + 2], e[at + 3]]);
        let (len, at) = (field(8) as usize, field(12) as usize);
        resource(&mut out, RT_ICON, i + 1, NEUTRAL, &ico[at..at + len]);
        group.extend(&e[..12]);
        group.extend((i + 1).to_le_bytes());
    }
    // Id 1: Explorer shows the first group; `platform::app_icon` loads it by this number.
    resource(&mut out, RT_GROUP_ICON, 1, NEUTRAL, &group);
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    resource(&mut out, RT_VERSION, 1, ENGLISH, &version_info(&version));
    let manifest = std::fs::read("app.manifest")?;
    resource(&mut out, RT_MANIFEST, 1, ENGLISH, &manifest);
    Ok(out)
}

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/pilox.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let res = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"))
            .join("pilox.res");
        if let Err(e) = resources().and_then(|r| std::fs::write(&res, r)) {
            panic!("writing the exe's resources failed: {e}");
        }
        println!("cargo:rustc-link-arg={}", res.display());
        copy_loader();
    }
}
