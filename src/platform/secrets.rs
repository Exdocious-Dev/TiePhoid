// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Unguessable random numbers, the system's key store (Windows Credential
//! Manager; the Secret Service on Linux) for the few things that must stay
//! secret, and opening a web page in the user's own browser.
//!
//! A linked channel's key is kept only there, encrypted by the system for
//! this user account: never in the settings folder, a project or a log. Where
//! there is no key store it isn't kept at all (the link lasts until Tiephoid
//! closes); there is no plain-file fallback.

/// `N` random bytes from the system's generator for secrets. An error is an
/// error: there is no weaker fallback.
pub fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(alg: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
        }
        // SAFETY: writes N bytes into `b`; flag 2: the system's preferred generator.
        if unsafe { BCryptGenRandom(std::ptr::null_mut(), b.as_mut_ptr(), N as u32, 2) } != 0 {
            return Err("the system gave no random numbers".into());
        }
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|_| "the system gave no random numbers")?;
    }
    Ok(b)
}

/// A secret text: never shown by `{:?}`, wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }
    /// The text itself (only where it is sent or stored).
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(secret)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8; volatile so the wipe isn't optimised away.
        unsafe {
            for b in self.0.as_bytes_mut() {
                std::ptr::write_volatile(b, 0);
            }
        }
    }
}

/// Keeps `value` under `name`; an error where there is no key store.
pub fn store(name: &str, value: &Secret) -> Result<(), String> {
    imp::store(name, value.reveal())
}

pub fn load(name: &str) -> Option<Secret> {
    imp::load(name).map(Secret::new)
}

pub fn delete(name: &str) {
    imp::delete(name)
}

/// Tests keep "secrets" in memory: never the user's real key store.
#[cfg(test)]
mod imp {
    thread_local!(static KEPT: std::cell::RefCell<std::collections::HashMap<String, String>> = Default::default());
    pub fn store(name: &str, v: &str) -> Result<(), String> {
        KEPT.with(|k| k.borrow_mut().insert(name.into(), v.into()));
        Ok(())
    }
    pub fn load(name: &str) -> Option<String> {
        KEPT.with(|k| k.borrow().get(name).cloned())
    }
    pub fn delete(name: &str) {
        KEPT.with(|k| k.borrow_mut().remove(name));
    }
}

#[cfg(all(windows, not(test)))]
mod imp {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    #[repr(C)]
    struct Credential {
        flags: u32,
        kind: u32,
        target: *mut u16,
        comment: *mut u16,
        written: [u32; 2],
        size: u32,
        blob: *mut u8,
        persist: u32,
        attributes: u32,
        attribute: *mut c_void,
        alias: *mut u16,
        user: *mut u16,
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn CredWriteW(c: *const Credential, flags: u32) -> i32;
        fn CredReadW(target: *const u16, kind: u32, flags: u32, c: *mut *mut Credential) -> i32;
        fn CredDeleteW(target: *const u16, kind: u32, flags: u32) -> i32;
        fn CredFree(p: *mut c_void);
    }
    const GENERIC: u32 = 1;
    /// This user on this PC (not copied to other PCs).
    const THIS_PC: u32 = 2;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub fn store(name: &str, v: &str) -> Result<(), String> {
        let (mut target, mut user) = (w(name), w("Tiephoid"));
        let c = Credential {
            flags: 0,
            kind: GENERIC,
            target: target.as_mut_ptr(),
            comment: null_mut(),
            written: [0; 2],
            size: v.len() as u32,
            blob: v.as_ptr() as *mut u8,
            persist: THIS_PC,
            attributes: 0,
            attribute: null_mut(),
            alias: null_mut(),
            user: user.as_mut_ptr(),
        };
        // SAFETY: every pointer is valid for the call, which only reads them.
        if unsafe { CredWriteW(&c, 0) } == 0 {
            return Err("Windows' key store didn't take it".into());
        }
        Ok(())
    }

    pub fn load(name: &str) -> Option<String> {
        let mut c: *mut Credential = null_mut();
        // SAFETY: on success `c` points to a credential that is read here and freed once.
        unsafe {
            if CredReadW(w(name).as_ptr(), GENERIC, 0, &mut c) == 0 || c.is_null() {
                return None;
            }
            let v = if (*c).blob.is_null() { Vec::new() } else { std::slice::from_raw_parts((*c).blob, (*c).size as usize).to_vec() };
            CredFree(c.cast());
            String::from_utf8(v).ok()
        }
    }

    pub fn delete(name: &str) {
        // SAFETY: a nul-terminated name. (Nothing kept under it: nothing to do.)
        unsafe {
            CredDeleteW(w(name).as_ptr(), GENERIC, 0);
        }
    }
}

#[cfg(all(target_os = "linux", not(test)))]
mod imp {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::ptr::{null, null_mut};
    type P = *mut c_void;

    #[link(name = "dl")]
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> P;
        fn dlsym(h: P, name: *const c_char) -> P;
    }

    /// One attribute of a `Schema`: its name and type (0: text).
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Attribute(*const c_char, c_int);

    /// libsecret's description of what is kept.
    #[repr(C)]
    struct Schema {
        name: *const c_char,
        flags: c_int,
        attributes: [Attribute; 32],
        reserved: c_int,
        more: [P; 7],
    }

    type StoreFn = unsafe extern "C" fn(*const Schema, *const c_char, *const c_char, *const c_char, P, *mut P, ...) -> c_int;
    type LookupFn = unsafe extern "C" fn(*const Schema, P, *mut P, ...) -> *mut c_char;
    type ClearFn = unsafe extern "C" fn(*const Schema, P, *mut P, ...) -> c_int;
    type FreeFn = unsafe extern "C" fn(*mut c_char);

    fn schema() -> Schema {
        let mut a = [Attribute(null(), 0); 32];
        a[0] = Attribute(c"what".as_ptr(), 0);
        Schema { name: c"com.tiephoid.Secret".as_ptr(), flags: 0, attributes: a, reserved: 0, more: [null_mut(); 7] }
    }

    fn sym(name: &CStr) -> Option<P> {
        // SAFETY: nul-terminated names; the library stays loaded.
        let p = unsafe {
            let lib = dlopen(c"libsecret-1.so.0".as_ptr(), 2 /* RTLD_NOW */);
            if lib.is_null() {
                return None;
            }
            dlsym(lib, name.as_ptr())
        };
        (!p.is_null()).then_some(p)
    }

    pub fn store(name: &str, v: &str) -> Result<(), String> {
        let none = || "this system has no key store running".to_string();
        let f = sym(c"secret_password_store_sync").ok_or_else(none)?;
        let (n, v) = (CString::new(name).map_err(|_| none())?, CString::new(v).map_err(|_| none())?);
        // SAFETY: libsecret's documented signature; a null-ended attribute list; strings outlive the call.
        let ok = unsafe { std::mem::transmute::<P, StoreFn>(f)(&schema(), null(), c"Tiephoid: linked channel".as_ptr(), v.as_ptr(), null_mut(), null_mut(), c"what".as_ptr(), n.as_ptr(), null::<c_char>()) };
        if ok == 0 {
            Err(none())
        } else {
            Ok(())
        }
    }

    pub fn load(name: &str) -> Option<String> {
        let (f, free) = (sym(c"secret_password_lookup_sync")?, sym(c"secret_password_free")?);
        let n = CString::new(name).ok()?;
        // SAFETY: as in `store`; the text returned is copied, then freed once.
        unsafe {
            let p = std::mem::transmute::<P, LookupFn>(f)(&schema(), null_mut(), null_mut(), c"what".as_ptr(), n.as_ptr(), null::<c_char>());
            if p.is_null() {
                return None;
            }
            let v = CStr::from_ptr(p).to_str().ok().map(String::from);
            std::mem::transmute::<P, FreeFn>(free)(p);
            v
        }
    }

    pub fn delete(name: &str) {
        let (Some(f), Ok(n)) = (sym(c"secret_password_clear_sync"), CString::new(name)) else { return };
        // SAFETY: as in `store`.
        unsafe {
            std::mem::transmute::<P, ClearFn>(f)(&schema(), null_mut(), null_mut(), c"what".as_ptr(), n.as_ptr(), null::<c_char>());
        }
    }
}

#[cfg(all(not(any(windows, target_os = "linux")), not(test)))]
mod imp {
    pub fn store(_: &str, _: &str) -> Result<(), String> {
        Err("this system has no key store Tiephoid can use".into())
    }
    pub fn load(_: &str) -> Option<String> {
        None
    }
    pub fn delete(_: &str) {}
}

/// Opens an https page in the user's own browser (nothing else is ever opened).
pub fn open_browser(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") || !url.bytes().all(|b| (0x21..0x7f).contains(&b) && b != b'"') {
        return Err("that isn't a web page".into());
    }
    if cfg!(test) {
        return Ok(()); // (nothing opens on the desktop from a test)
    }
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(h: *mut std::ffi::c_void, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
        }
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (op, page) = (w("open"), w(url));
        // SAFETY: nul-terminated strings that outlive the call.
        if unsafe { ShellExecuteW(null_mut(), op.as_ptr(), page.as_ptr(), null(), null(), 1) } <= 32 {
            return Err("the browser didn't open".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    std::process::Command::new("xdg-open").arg(url).spawn().map(|_| ()).map_err(|_| "the browser didn't open".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_random_and_never_printed() {
        let (a, b) = (random::<32>().unwrap(), random::<32>().unwrap());
        assert_ne!(a, b);
        assert_ne!(a, [0; 32]);
        assert_eq!(format!("{:?}", Secret::new("hunter2")), "(secret)");
    }

    #[test]
    fn only_web_pages_open() {
        assert!(open_browser("https://www.youtube.com/t/terms").is_ok());
        for bad in ["http://a.example", "file:///c:/x", "calc.exe", "https://a b", "https://a\"b", ""] {
            assert!(open_browser(bad).is_err(), "{bad}");
        }
    }
}
