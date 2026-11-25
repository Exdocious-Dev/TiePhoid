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

/// A .res file: an empty header entry, one RT_ICON per size and the
/// RT_GROUP_ICON (id 1) that lists them.
fn icon_res() -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    let mut v = Vec::new();
    // The empty first entry every .res file starts with.
    entry(&mut v, 0, 0, 0, 0, &[]);
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes()); // reserved
    group.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    group.extend_from_slice(&(ICON_SIZES.len() as u16).to_le_bytes());
    for (i, &n) in ICON_SIZES.iter().enumerate() {
        let dib = icon_dib(n);
        let id = i as u16 + 1;
        entry(&mut v, RT_ICON, id, 0x1010, 0x0409, &dib); // MOVEABLE | DISCARDABLE
        let dim = if n >= 256 { 0 } else { n as u8 };
        group.extend_from_slice(&[dim, dim, 0, 0]); // width, height, colours, reserved
        group.extend_from_slice(&1u16.to_le_bytes()); // planes
        group.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        group.extend_from_slice(&(dib.len() as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut v, RT_GROUP_ICON, 1, 0x1030, 0x0409, &group); // MOVEABLE | PURE | DISCARDABLE
    v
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
