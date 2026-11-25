//! Installing Tiephoid on this computer: the program in its own folder, the
//! `.tieproj` file association (double-click a project to open it), a menu
//! entry, and (Windows) an entry in the installed apps list to uninstall it.
//! No installer program: `tiephoid.exe --install` does it.
//!
//! * Windows: `C:\Program Files\Tiephoid\tiephoid.exe` for all users. Needs
//!   administrator rights, so the app asks Windows to run `--install`
//!   elevated (the usual permission prompt).
//! * Linux: for the current user, no root: `~/.local/bin/tiephoid`, a
//!   `.desktop` menu entry, the `application/x-tiephoid-project` file type
//!   and an icon.
//!
//! Settings stay in the user's settings folder (%APPDATA%\Tiephoid or
//! ~/.config/tiephoid): programs must not write into Program Files.

use std::path::PathBuf;

/// Where an installed Tiephoid lives.
pub fn install_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("Tiephoid"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("bin"))
    }
}

fn installed_exe() -> Option<PathBuf> {
    install_dir().map(|d| d.join(if cfg!(windows) { "tiephoid.exe" } else { "tiephoid" }))
}

/// Is this running copy the installed one?
pub fn is_installed() -> bool {
    let (Ok(me), Some(inst)) = (std::env::current_exe(), installed_exe()) else { return false };
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    inst.exists() && canon(&me) == canon(&inst)
}

/// From the app: install (Windows asks for administrator rights first).
pub fn request_install() -> Result<String, String> {
    #[cfg(windows)]
    {
        win::run_elevated("--install")?;
        Ok("Installing Tiephoid - answer the Windows prompt to continue".into())
    }
    #[cfg(not(windows))]
    {
        install()
    }
}

/// From the app: uninstall.
pub fn request_uninstall() -> Result<String, String> {
    #[cfg(windows)]
    {
        win::run_elevated("--uninstall")?;
        Ok("Uninstalling Tiephoid - answer the Windows prompt to continue".into())
    }
    #[cfg(not(windows))]
    {
        uninstall()
    }
}

/// `--install`: copy the program, register the file type and menu entry.
pub fn install() -> Result<String, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir().ok_or("no install folder")?;
    let exe = installed_exe().ok_or("no install folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let same = std::fs::canonicalize(&me).ok() == std::fs::canonicalize(&exe).ok();
    if !same {
        std::fs::copy(&me, &exe).map_err(|e| format!("copying to {}: {e}", exe.display()))?;
    }
    #[cfg(windows)]
    win::register(&exe)?;
    #[cfg(not(windows))]
    unix::register(&exe)?;
    Ok(format!("Tiephoid is installed in {}.\n.tieproj projects now open in Tiephoid.", dir.display()))
}

/// `--uninstall`: remove the registration, menu entry and program.
pub fn uninstall() -> Result<String, String> {
    #[cfg(windows)]
    win::unregister()?;
    #[cfg(not(windows))]
    unix::unregister()?;
    if let Some(exe) = installed_exe() {
        // A running program file can't be deleted on Windows: removed at the next restart then.
        if std::fs::remove_file(&exe).is_err() {
            #[cfg(windows)]
            win::delete_on_reboot(&exe);
        }
        #[cfg(windows)]
        if let Some(d) = install_dir() {
            if std::fs::remove_dir(&d).is_err() {
                win::delete_on_reboot(&d);
            }
        }
    }
    Ok("Tiephoid is uninstalled. Your settings and projects were kept.".into())
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::null_mut;

    #[allow(clippy::upper_case_acronyms)] // the Windows API's own name
    type HKEY = *mut c_void;
    const HKEY_LOCAL_MACHINE: HKEY = 0x8000_0002u32 as usize as HKEY;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(k: HKEY, sub: *const u16, r: u32, class: *const u16, opt: u32, sam: u32, sa: *const c_void, out: *mut HKEY, disp: *mut u32) -> i32;
        fn RegSetValueExW(k: HKEY, name: *const u16, r: u32, ty: u32, data: *const u8, len: u32) -> i32;
        fn RegCloseKey(k: HKEY) -> i32;
        fn RegDeleteTreeW(k: HKEY, sub: *const u16) -> i32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(h: *mut c_void, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
        fn SHChangeNotify(event: i32, flags: u32, a: *const c_void, b: *const c_void);
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(r: *mut c_void, flags: u32) -> i32;
        fn CoCreateInstance(clsid: *const Guid, outer: *mut c_void, ctx: u32, iid: *const Guid, out: *mut *mut c_void) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn wp(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// Run this program again with administrator rights (the Windows prompt).
    pub fn run_elevated(arg: &str) -> Result<(), String> {
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        let r = unsafe { ShellExecuteW(null_mut(), w("runas").as_ptr(), wp(&me).as_ptr(), w(arg).as_ptr(), null_mut(), 1) };
        if r <= 32 {
            return Err("Windows did not start the installer (permission refused?)".into());
        }
        Ok(())
    }

    fn set(root: HKEY, key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
        unsafe {
            let mut k: HKEY = null_mut();
            let r = RegCreateKeyExW(root, w(key).as_ptr(), 0, null_mut(), 0, KEY_WRITE, null_mut(), &mut k, null_mut());
            if r != 0 {
                return Err(format!("registry {key}: error {r} (administrator rights needed)"));
            }
            let v = w(value);
            let n = name.map(w);
            let r = RegSetValueExW(k, n.as_ref().map_or(null_mut(), |n| n.as_ptr()), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
            RegCloseKey(k);
            if r != 0 {
                return Err(format!("registry {key}: error {r}"));
            }
        }
        Ok(())
    }

    pub fn register(exe: &Path) -> Result<(), String> {
        let e = exe.display().to_string();
        let root = HKEY_LOCAL_MACHINE;
        // File type
        set(root, r"Software\Classes\.tieproj", None, "Tiephoid.Project")?;
        set(root, r"Software\Classes\.tieproj", Some("Content Type"), "application/x-tiephoid-project")?;
        set(root, r"Software\Classes\Tiephoid.Project", None, "Tiephoid Project")?;
        set(root, r"Software\Classes\Tiephoid.Project\DefaultIcon", None, &format!("\"{e}\",0"))?;
        set(root, r"Software\Classes\Tiephoid.Project\shell\open\command", None, &format!("\"{e}\" \"%1\""))?;
        set(root, r"Software\Classes\Applications\tiephoid.exe\shell\open\command", None, &format!("\"{e}\" \"%1\""))?;
        set(root, r"Software\Classes\Applications\tiephoid.exe", Some("FriendlyAppName"), "Tiephoid")?;
        // Installed apps list (uninstall)
        let u = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Tiephoid";
        set(root, u, Some("DisplayName"), "Tiephoid")?;
        set(root, u, Some("DisplayIcon"), &format!("\"{e}\",0"))?;
        set(root, u, Some("DisplayVersion"), env!("CARGO_PKG_VERSION"))?;
        set(root, u, Some("Publisher"), "Tiephoid")?;
        set(root, u, Some("InstallLocation"), &exe.parent().map(|p| p.display().to_string()).unwrap_or_default())?;
        set(root, u, Some("UninstallString"), &format!("\"{e}\" --uninstall"))?;
        // Start menu entry
        if let Some(pd) = std::env::var_os("ProgramData") {
            let lnk = std::path::PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs\Tiephoid.lnk");
            let _ = shortcut(exe, &lnk); // a missing shortcut doesn't stop Tiephoid working
        }
        unsafe { SHChangeNotify(0x0800_0000 /* SHCNE_ASSOCCHANGED */, 0, std::ptr::null(), std::ptr::null()) };
        Ok(())
    }

    pub fn unregister() -> Result<(), String> {
        let root = HKEY_LOCAL_MACHINE;
        unsafe {
            for k in [r"Software\Classes\.tieproj", r"Software\Classes\Tiephoid.Project", r"Software\Classes\Applications\tiephoid.exe", r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Tiephoid"] {
                RegDeleteTreeW(root, w(k).as_ptr());
            }
            SHChangeNotify(0x0800_0000, 0, std::ptr::null(), std::ptr::null());
        }
        if let Some(pd) = std::env::var_os("ProgramData") {
            let _ = std::fs::remove_file(std::path::PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs\Tiephoid.lnk"));
        }
        Ok(())
    }

    pub fn delete_on_reboot(p: &Path) {
        unsafe {
            MoveFileExW(wp(p).as_ptr(), null_mut(), 4 /* MOVEFILE_DELAY_UNTIL_REBOOT */);
        }
    }

    /// A .lnk shortcut through the shell's IShellLinkW / IPersistFile.
    fn shortcut(target: &Path, lnk: &Path) -> Result<(), String> {
        const CLSID_SHELL_LINK: Guid = Guid(0x0002_1401, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        const IID_ISHELL_LINK_W: Guid = Guid(0x0002_14F9, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        const IID_IPERSIST_FILE: Guid = Guid(0x0000_010B, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        unsafe {
            CoInitializeEx(null_mut(), 2 /* COINIT_APARTMENTTHREADED */);
            let mut link: *mut c_void = null_mut();
            if CoCreateInstance(&CLSID_SHELL_LINK, null_mut(), 1 /* CLSCTX_INPROC_SERVER */, &IID_ISHELL_LINK_W, &mut link) < 0 {
                return Err("shell link unavailable".into());
            }
            let vt = *(link as *const *const usize);
            let call = |idx: usize| *vt.add(idx);
            let set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 = std::mem::transmute(call(20));
            let set_desc: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 = std::mem::transmute(call(7));
            let set_icon: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 = std::mem::transmute(call(17));
            let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 = std::mem::transmute(call(0));
            let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(call(2));
            set_path(link, wp(target).as_ptr());
            set_desc(link, w("Tiephoid video editor").as_ptr());
            set_icon(link, wp(target).as_ptr(), 0);
            let mut pf: *mut c_void = null_mut();
            let mut ok = false;
            if qi(link, &IID_IPERSIST_FILE, &mut pf) >= 0 {
                let pvt = *(pf as *const *const usize);
                let save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 = std::mem::transmute(*pvt.add(6));
                let prel: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*pvt.add(2));
                ok = save(pf, wp(lnk).as_ptr(), 1) >= 0;
                prel(pf);
            }
            release(link);
            if ok {
                Ok(())
            } else {
                Err("could not save the shortcut".into())
            }
        }
    }
}

#[cfg(not(windows))]
mod unix {
    use std::path::{Path, PathBuf};

    fn data_home() -> Option<PathBuf> {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
    }

    pub fn register(exe: &Path) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o755));
        let data = data_home().ok_or("no home folder")?;
        let w = |p: PathBuf, text: &[u8]| -> Result<(), String> {
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
        };
        w(
            data.join("applications/tiephoid.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=Tiephoid\nComment=Video editor\nExec=\"{}\" %f\nIcon=tiephoid\nTerminal=false\nCategories=AudioVideo;Video;AudioVideoEditing;\nMimeType=application/x-tiephoid-project;\n",
                exe.display()
            )
            .as_bytes(),
        )?;
        w(
            data.join("mime/packages/tiephoid.xml"),
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n  <mime-type type=\"application/x-tiephoid-project\">\n    <comment>Tiephoid project</comment>\n    <glob pattern=\"*.tieproj\"/>\n  </mime-type>\n</mime-info>\n",
        )?;
        w(data.join("icons/hicolor/256x256/apps/tiephoid.png"), &super::png(&crate::icon::icon_pixels(256), 256))?;
        // Refresh the desktop's caches when the tools are there (no error if not).
        // Desktop integration tools: optional, absent on some systems.
        let _ = std::process::Command::new("update-mime-database").arg(data.join("mime")).status();
        let _ = std::process::Command::new("update-desktop-database").arg(data.join("applications")).status();
        let _ = std::process::Command::new("xdg-mime").args(["default", "tiephoid.desktop", "application/x-tiephoid-project"]).status();
        Ok(())
    }

    pub fn unregister() -> Result<(), String> {
        if let Some(data) = data_home() {
            for f in ["applications/tiephoid.desktop", "mime/packages/tiephoid.xml", "icons/hicolor/256x256/apps/tiephoid.png"] {
                let _ = std::fs::remove_file(data.join(f));
            }
            let _ = std::process::Command::new("update-mime-database").arg(data.join("mime")).status();
        }
        Ok(())
    }
}

/// A minimal PNG (stored, uncompressed deflate) of ARGB pixels.
#[cfg(any(test, not(windows)))]
fn png(px: &[u32], n: usize) -> Vec<u8> {
    png_rect(px, n, n)
}

/// A minimal PNG of a w x h ARGB picture.
#[cfg(any(test, not(windows)))]
pub(crate) fn png_rect(px: &[u32], w: usize, h: usize) -> Vec<u8> {
    let n = w;
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    let mut raw = Vec::with_capacity(h * (n * 4 + 1));
    for y in 0..h {
        raw.push(0);
        for x in 0..n {
            let p = px[y * n + x];
            raw.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]);
        }
    }
    // zlib: stored blocks of up to 65535 bytes, then adler32.
    let mut z = vec![0x78, 0x01];
    for (i, chunk) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        z.push(last as u8);
        let len = chunk.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + v as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut chunk = |ty: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = ty.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc(&c).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn png_header_and_size() {
        let px = vec![0xFF00_FF00u32; 16 * 16];
        let p = super::png(&px, 16);
        assert_eq!(&p[1..4], b"PNG");
        assert!(p.len() > 16 * 16 * 4);
    }
}
