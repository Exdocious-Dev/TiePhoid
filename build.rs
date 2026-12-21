// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Build script: embeds the Tiephoid icon and the file details (product name,
//! version) in the Windows .exe.
//!
//! The icon is drawn by src/icon.rs (shared with the app). Here it is
//! rendered at every size and written as a compiled resource file (.res)
//! by hand - no rc.exe, no crates - which the MSVC linker takes directly.

include!("src/icon.rs");

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
    youtube_id();
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return; // Linux sets its window icon at run time (_NET_WM_ICON)
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let res = out.join("tiephoid_icon.res");
    std::fs::write(&res, icon_res()).expect("write icon resource");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

/// Tiephoid's id at Google (for linking a YouTube channel), from the
/// environment or from the file Google gives for it, kept outside the
/// repository as local/youtube-client.json. Without one the program builds as
/// always and says that linking isn't available. (Not a password: every copy
/// of a desktop program carries its id; it opens nobody's channel.)
fn youtube_id() {
    println!("cargo:rerun-if-env-changed=TIEPHOID_YOUTUBE_ID");
    println!("cargo:rerun-if-env-changed=TIEPHOID_YOUTUBE_KEY");
    println!("cargo:rerun-if-env-changed=TIEPHOID_UPLOADS");
    // (Work in progress: without this no build has uploading, nor any id in it.)
    if !std::env::var("TIEPHOID_UPLOADS").is_ok_and(|v| v == "1") {
        return;
    }
    println!("cargo:rustc-env=TIEPHOID_UPLOADS_ON=1");
    if std::path::Path::new("local").is_dir() {
        println!("cargo:rerun-if-changed=local");
    }
    let file = std::fs::read_to_string("local/youtube-client.json").unwrap_or_default();
    let field = |k: &str| {
        let rest = file.split_once(&format!("\"{k}\""))?.1.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        Some(rest.split_once('"')?.0.to_string())
    };
    for (var, k) in [("TIEPHOID_YOUTUBE_ID", "client_id"), ("TIEPHOID_YOUTUBE_KEY", "client_secret")] {
        let v = std::env::var(var).ok().or_else(|| field(k)).unwrap_or_default();
        // (Only what such an id is made of: nothing else gets into the build.)
        if !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
            println!("cargo:rustc-env={var}={v}");
        }
    }
}

/// A .res file: an empty header entry, then for the app's icon (group 1)
/// and each file type's (`FileArt::resource`) one RT_ICON per size and the
/// RT_GROUP_ICON that lists them.
fn icon_res() -> Vec<u8> {
    let mut v = Vec::new();
    // The empty first entry every .res file starts with.
    entry(&mut v, 0, 0, 0, 0, &[]);
    let mut next = 1;
    icon_group(&mut v, 1, &mut next, &|n| icon_pixels(n));
    for art in FILE_ARTS {
        icon_group(&mut v, art.resource(), &mut next, &|n| file_icon_pixels(art, n));
    }
    const RT_VERSION: u16 = 16;
    entry(&mut v, RT_VERSION, 1, 0x0030, 0x0409, &version_info());
    v
}

/// The file details Windows shows under Properties > Details (VS_VERSIONINFO).
/// Code signing checks the product name and version too. The version is Cargo.toml's.
fn version_info() -> Vec<u8> {
    let ver = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let part = |k: &str| std::env::var(k).ok().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
    let high = part("CARGO_PKG_VERSION_MAJOR") << 16 | part("CARGO_PKG_VERSION_MINOR");
    let low = part("CARGO_PKG_VERSION_PATCH") << 16;
    // VS_FIXEDFILEINFO: signature, layout 1.0, file and product version, flags
    // mask, flags, Windows NT, a program, no subtype, no date.
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0u32]
        .iter()
        .flat_map(|n| n.to_le_bytes())
        .collect();
    let texts: Vec<Vec<u8>> = [
        ("CompanyName", "Exdocious"),
        ("FileDescription", "Tiephoid"),
        ("FileVersion", ver.as_str()),
        ("InternalName", "tiephoid"),
        ("LegalCopyright", "Copyright (C) 2026 Exdocious. GNU GPL v3 or later."),
        ("OriginalFilename", "tiephoid.exe"),
        ("ProductName", "Tiephoid"),
        ("ProductVersion", ver.as_str()),
    ]
    .iter()
    .map(|(k, t)| {
        let t: Vec<u8> = t.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect();
        version_node(k, true, &t, &[])
    })
    .collect();
    // US English (0x0409), Unicode (1200 = 0x04B0).
    let table = version_node("040904B0", true, &[], &texts);
    let strings = version_node("StringFileInfo", true, &[], &[table]);
    let lang = version_node("Translation", false, &[0x09, 0x04, 0xB0, 0x04], &[]);
    let vars = version_node("VarFileInfo", true, &[], &[lang]);
    version_node("VS_VERSION_INFO", false, &fixed, &[strings, vars])
}

/// One block of the file details: sizes, kind, name, value, then the blocks
/// inside it, each starting on a 4-byte boundary.
fn version_node(key: &str, text: bool, value: &[u8], inside: &[Vec<u8>]) -> Vec<u8> {
    let pad = |v: &mut Vec<u8>| v.resize(v.len().next_multiple_of(4), 0);
    let value_len = if text { value.len() / 2 } else { value.len() }; // text counts characters
    let mut v = vec![0, 0];
    v.extend_from_slice(&(value_len as u16).to_le_bytes());
    v.extend_from_slice(&(text as u16).to_le_bytes());
    v.extend(key.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()));
    pad(&mut v);
    v.extend_from_slice(value);
    for n in inside {
        pad(&mut v);
        v.extend_from_slice(n);
    }
    let len = v.len() as u16;
    v[..2].copy_from_slice(&len.to_le_bytes());
    v
}

/// One icon (every size) as resource group `id`, its images numbered from `next`.
fn icon_group(v: &mut Vec<u8>, id: u16, next: &mut u16, pixels: &dyn Fn(usize) -> Vec<u32>) {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes()); // reserved
    group.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    group.extend_from_slice(&(ICON_SIZES.len() as u16).to_le_bytes());
    for &n in ICON_SIZES.iter() {
        let dib = dib_of(&pixels(n), n);
        let image = *next;
        *next += 1;
        entry(v, RT_ICON, image, 0x1010, 0x0409, &dib); // MOVEABLE | DISCARDABLE
        let dim = if n >= 256 { 0 } else { n as u8 };
        group.extend_from_slice(&[dim, dim, 0, 0]); // width, height, colours, reserved
        group.extend_from_slice(&1u16.to_le_bytes()); // planes
        group.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        group.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        group.extend_from_slice(&image.to_le_bytes());
    }
    entry(v, RT_GROUP_ICON, id, 0x1030, 0x0409, &group); // MOVEABLE | PURE | DISCARDABLE
}

/// One resource entry with numeric type and name (32-byte header), padded
/// to a 4-byte boundary.
fn entry(v: &mut Vec<u8>, ty: u16, name: u16, flags: u16, lang: u16, data: &[u8]) {
    v.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    v.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    v.extend_from_slice(&[0xFF, 0xFF]);
    v.extend_from_slice(&ty.to_le_bytes());
    v.extend_from_slice(&[0xFF, 0xFF]);
    v.extend_from_slice(&name.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    v.extend_from_slice(&flags.to_le_bytes());
    v.extend_from_slice(&lang.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes()); // Version
    v.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    v.extend_from_slice(data);
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}
