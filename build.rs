// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Build script: embeds the Tiephoid icon in the Windows .exe.
//!
//! The icon is drawn by src/icon.rs (shared with the app). Here it is
//! rendered at every size and written as a compiled resource file (.res)
//! by hand - no rc.exe, no crates - which the MSVC linker takes directly.

include!("src/icon.rs");

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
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
