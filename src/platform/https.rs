// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Encrypted web requests (HTTPS), used only for what the user asks for
//! (linking a channel, uploading a video, downloading a speech model) and to see
//! whether a newer version is out (`updates`, can be turned off). The encryption and the check that
//! the other end really is who it says are the system's own: WinHTTP on
//! Windows, the OpenSSL that comes with the system on Linux. (The one
//! exception to "no system services for features", agreed 2026-12-21:
//! encryption is kept up to date by the system.)
//!
//! What is fixed here, whatever a caller asks:
//! - only the servers in `HOSTS`, always encrypted (TLS 1.2 or newer), with
//!   the certificate and the server's name checked; there is no switch to
//!   turn that off;
//! - redirects are never followed and no cookies or passwords are sent by
//!   themselves, so a sign-in key can't be led to another server;
//! - answers are limited in size, and every wait has a time limit;
//! - error texts never hold request headers or contents (keys are in them).

/// The only servers Tiephoid talks to.
pub const HOSTS: [&str; 3] = ["oauth2.googleapis.com", "www.googleapis.com", "api.github.com"];
/// Longest answer read.
const MAX_ANSWER: usize = 1 << 20;

pub struct Request<'a> {
    pub method: &'static str,
    pub host: &'a str,
    /// Path and query, already encoded.
    pub path: &'a str,
    pub headers: Vec<(&'static str, String)>,
    pub body: &'a [u8],
}

#[derive(Clone, Debug, Default)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Sends `r` and waits for the answer. `sent` hears how much of the body has
/// gone; false stops it.
pub fn send(r: &Request, sent: &mut dyn FnMut(usize) -> bool) -> Result<Response, String> {
    check(r)?;
    if cfg!(test) {
        return Err("tests don't use the network".into());
    }
    imp::send(r, sent)
}

/// Refuses anything but a well-formed request to one of `HOSTS`.
fn check(r: &Request) -> Result<(), String> {
    if !HOSTS.contains(&r.host) {
        return Err("that server isn't one Tiephoid talks to".into());
    }
    if !r.path.starts_with('/') || !r.path.bytes().all(|b| (0x21..0x7f).contains(&b)) {
        return Err("the web address isn't valid".into());
    }
    // (A line break in a header would let its value add headers of its own.)
    if r.headers.iter().any(|(_, v)| !v.bytes().all(|b| (0x20..0x7f).contains(&b))) {
        return Err("a request header isn't valid".into());
    }
    Ok(())
}

/// Servers model files may be downloaded from (nothing is sent to them but
/// the file's address): Hugging Face and its file servers, GitHub releases.
pub fn download_host_ok(h: &str) -> bool {
    let name_ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    matches!(h, "huggingface.co" | "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com") || h.strip_suffix(".hf.co").is_some_and(name_ok)
}

/// "https://host/path" as (host, path); https only, no user names or ports.
pub fn split_url(u: &str) -> Option<(String, String)> {
    let rest = u.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if host.is_empty() || host.contains(['@', ':']) || !path.bytes().all(|b| (0x21..0x7f).contains(&b)) {
        return None;
    }
    Some((host.to_ascii_lowercase(), path.to_string()))
}

/// Downloads `url` to `to`, checked: at most 5 redirects, each to a server in
/// `download_host_ok`; the file must be `size` bytes with SHA-256 `sha` (hex).
/// It is written as "<to>.part" and renamed only when it checks out (a bad
/// one is deleted). `progress` hears the bytes so far; false stops it.
pub fn download(url: &str, to: &std::path::Path, size: u64, sha: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
    use std::io::Write;
    if cfg!(test) {
        return Err("tests don't use the network".into());
    }
    let part = to.with_extension("part");
    let mut url = url.to_string();
    for _ in 0..6 {
        let (host, path) = split_url(&url).ok_or("the download address isn't valid")?;
        if !download_host_ok(&host) {
            return Err("that server isn't one Tiephoid downloads from".into());
        }
        struct St {
            next: Option<String>,
            file: Option<std::fs::File>,
            hash: crate::app::passphrase::Sha256,
            got: u64,
            failed: Option<String>,
        }
        let st = std::cell::RefCell::new(St { next: None, file: None, hash: crate::app::passphrase::Sha256::new(), got: 0, failed: None });
        let r = imp::get(
            &host,
            &path,
            &mut |status, headers| {
                let mut s = st.borrow_mut();
                if (300..400).contains(&status) {
                    s.next = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v.clone());
                    return false;
                }
                if status != 200 {
                    s.failed = Some(format!("the server answered {status}"));
                    return false;
                }
                match std::fs::File::create(&part) {
                    Ok(f) => s.file = Some(f),
                    Err(e) => s.failed = Some(format!("couldn't write {}: {e}", part.display())),
                }
                s.file.is_some()
            },
            &mut |chunk| {
                let mut s = st.borrow_mut();
                s.got += chunk.len() as u64;
                if s.got > size {
                    s.failed = Some("the file is bigger than it should be".into());
                    return false;
                }
                s.hash.update(chunk);
                if let Some(f) = s.file.as_mut() {
                    if let Err(e) = f.write_all(chunk) {
                        s.failed = Some(format!("couldn't write the file: {e}"));
                        return false;
                    }
                }
                let got = s.got;
                drop(s);
                if !progress(got) {
                    st.borrow_mut().failed = Some("cancelled".into());
                    return false;
                }
                true
            },
        );
        let St { next, file, hash, got, failed } = st.into_inner();
        let wrote = file.is_some();
        drop(file);
        let bad = |e: String| {
            if wrote {
                let _ = std::fs::remove_file(&part);
            }
            Err(e)
        };
        if let Some(e) = failed {
            return bad(e);
        }
        if let Err(e) = r {
            return bad(e);
        }
        if let Some(n) = next {
            // (A relative redirect stays on the same server.)
            url = if n.starts_with('/') { format!("https://{host}{n}") } else { n };
            continue;
        }
        if got != size || crate::app::passphrase::hex_of(&hash.finish()) != sha.to_ascii_lowercase() {
            return bad("the downloaded file didn't check out (damaged or not the right file), so it was deleted".into());
        }
        return std::fs::rename(&part, to).map_err(|e| format!("couldn't keep the file: {e}"));
    }
    Err("too many redirects".into())
}

/// The status, and the "Name: value" lines after it.
fn parse_head(head: &str) -> Option<(u16, Vec<(String, String)>)> {
    let mut lines = head.split("\r\n");
    let status = lines.next()?.strip_prefix("HTTP/")?.split(' ').nth(1)?.parse().ok()?;
    Some((status, lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect()))
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    type H = *mut c_void;

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(agent: *const u16, access: u32, proxy: *const u16, bypass: *const u16, flags: u32) -> H;
        fn WinHttpConnect(s: H, host: *const u16, port: u16, reserved: u32) -> H;
        fn WinHttpOpenRequest(c: H, verb: *const u16, path: *const u16, version: *const u16, referrer: *const u16, accept: *const *const u16, flags: u32) -> H;
        fn WinHttpSetOption(h: H, option: u32, buf: *const c_void, len: u32) -> i32;
        fn WinHttpSetTimeouts(h: H, resolve: i32, connect: i32, send: i32, receive: i32) -> i32;
        fn WinHttpAddRequestHeaders(r: H, headers: *const u16, len: u32, modifiers: u32) -> i32;
        fn WinHttpSendRequest(r: H, headers: *const u16, hlen: u32, optional: *const c_void, olen: u32, total: u32, ctx: usize) -> i32;
        fn WinHttpWriteData(r: H, buf: *const c_void, len: u32, written: *mut u32) -> i32;
        fn WinHttpReceiveResponse(r: H, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(r: H, level: u32, name: *const u16, buf: *mut c_void, len: *mut u32, index: *mut u32) -> i32;
        fn WinHttpReadData(r: H, buf: *mut c_void, len: u32, read: *mut u32) -> i32;
        fn WinHttpCloseHandle(h: H) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLastError() -> u32;
    }

    struct Handle(H);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle is non-null, owned by this value and closed once.
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn fail(what: &str) -> String {
        // SAFETY: reads this thread's last error code.
        let e = unsafe { GetLastError() };
        match e {
            12002 => "the connection timed out".into(),
            12007 | 12029 | 12030 => "no connection to the server (is this PC online?)".into(),
            12175 => "the server's identity couldn't be confirmed, so nothing was sent".into(),
            _ => format!("{what} (network error {e})"),
        }
    }

    fn own(h: H, what: &str) -> Result<Handle, String> {
        if h.is_null() {
            Err(fail(what))
        } else {
            Ok(Handle(h))
        }
    }

    pub fn send(r: &Request, sent: &mut dyn FnMut(usize) -> bool) -> Result<Response, String> {
        const AUTOMATIC_PROXY: u32 = 4;
        const SECURE: u32 = 0x0080_0000;
        const OPT_SECURE_PROTOCOLS: u32 = 84;
        const OPT_DISABLE_FEATURE: u32 = 63;
        const TLS12: u32 = 0x800;
        const TLS13: u32 = 0x2000;
        const NO_COOKIES_REDIRECTS_LOGINS: u32 = 1 | 2 | 4;
        const ADD: u32 = 0x2000_0000;
        const RAW_HEADERS_CRLF: u32 = 22;
        let set = |h: &Handle, opt: u32, v: u32| -> bool {
            // SAFETY: a valid handle; the option takes one u32, read during the call.
            unsafe { WinHttpSetOption(h.0, opt, (&v as *const u32).cast(), 4) != 0 }
        };
        // SAFETY: every string is nul-terminated and outlives its call; handles are checked for null.
        unsafe {
            let ses = own(WinHttpOpen(w("Tiephoid").as_ptr(), AUTOMATIC_PROXY, null(), null(), 0), "starting the connection")?;
            // (Windows without TLS 1.3 takes 1.2 alone.)
            if !set(&ses, OPT_SECURE_PROTOCOLS, TLS12 | TLS13) && !set(&ses, OPT_SECURE_PROTOCOLS, TLS12) {
                return Err(fail("setting up encryption"));
            }
            if WinHttpSetTimeouts(ses.0, 20_000, 20_000, 60_000, 60_000) == 0 {
                return Err(fail("setting up the connection"));
            }
            let con = own(WinHttpConnect(ses.0, w(r.host).as_ptr(), 443, 0), "connecting")?;
            let req = own(WinHttpOpenRequest(con.0, w(r.method).as_ptr(), w(r.path).as_ptr(), null(), null(), null(), SECURE), "preparing the request")?;
            if !set(&req, OPT_DISABLE_FEATURE, NO_COOKIES_REDIRECTS_LOGINS) {
                return Err(fail("preparing the request"));
            }
            for (k, v) in &r.headers {
                if WinHttpAddRequestHeaders(req.0, w(&format!("{k}: {v}\r\n")).as_ptr(), u32::MAX, ADD) == 0 {
                    return Err(fail("preparing the request"));
                }
            }
            let total = u32::try_from(r.body.len()).map_err(|_| "the request is too long")?;
            if WinHttpSendRequest(req.0, null(), 0, null(), 0, total, 0) == 0 {
                return Err(fail("sending"));
            }
            let mut done = 0;
            for piece in r.body.chunks(64 << 10) {
                let mut at = 0;
                while at < piece.len() {
                    let mut n = 0u32;
                    if WinHttpWriteData(req.0, piece[at..].as_ptr().cast(), (piece.len() - at) as u32, &mut n) == 0 {
                        return Err(fail("sending"));
                    }
                    if n == 0 {
                        return Err("sending stopped".into());
                    }
                    at += n as usize;
                }
                done += piece.len();
                if !sent(done) {
                    return Err("cancelled".into());
                }
            }
            if WinHttpReceiveResponse(req.0, null_mut()) == 0 {
                return Err(fail("waiting for the answer"));
            }
            let mut len = 0u32;
            // (Asks for the size only: this call "fails" with it.)
            WinHttpQueryHeaders(req.0, RAW_HEADERS_CRLF, null(), null_mut(), &mut len, null_mut());
            if len == 0 || len > 1 << 18 {
                return Err("the server's answer couldn't be read".into());
            }
            let mut buf = vec![0u16; len as usize / 2 + 1];
            if WinHttpQueryHeaders(req.0, RAW_HEADERS_CRLF, null(), buf.as_mut_ptr().cast(), &mut len, null_mut()) == 0 {
                return Err(fail("reading the answer"));
            }
            let (status, headers) = parse_head(&String::from_utf16_lossy(&buf[..len as usize / 2])).ok_or("the server's answer couldn't be read")?;
            let mut body = Vec::new();
            loop {
                let mut part = [0u8; 8192];
                let mut n = 0u32;
                if WinHttpReadData(req.0, part.as_mut_ptr().cast(), part.len() as u32, &mut n) == 0 {
                    return Err(fail("reading the answer"));
                }
                if n == 0 {
                    break;
                }
                body.extend_from_slice(&part[..n as usize]);
                if body.len() > MAX_ANSWER {
                    return Err("the server's answer is too long".into());
                }
            }
            Ok(Response { status, headers, body })
        }
    }

    /// A GET whose answer is handed on in pieces (downloads); `head` hears the
    /// status and headers and says whether to read the body.
    pub fn get(host: &str, path: &str, head: &mut dyn FnMut(u16, &[(String, String)]) -> bool, data: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
        const AUTOMATIC_PROXY: u32 = 4;
        const SECURE: u32 = 0x0080_0000;
        const OPT_SECURE_PROTOCOLS: u32 = 84;
        const OPT_DISABLE_FEATURE: u32 = 63;
        const TLS12: u32 = 0x800;
        const TLS13: u32 = 0x2000;
        const NO_COOKIES_REDIRECTS_LOGINS: u32 = 1 | 2 | 4;
        const RAW_HEADERS_CRLF: u32 = 22;
        let set = |h: &Handle, opt: u32, v: u32| -> bool {
            // SAFETY: a valid handle; the option takes one u32, read during the call.
            unsafe { WinHttpSetOption(h.0, opt, (&v as *const u32).cast(), 4) != 0 }
        };
        // SAFETY: every string is nul-terminated and outlives its call; handles are checked for null.
        unsafe {
            let ses = own(WinHttpOpen(w("Tiephoid").as_ptr(), AUTOMATIC_PROXY, null(), null(), 0), "starting the connection")?;
            if !set(&ses, OPT_SECURE_PROTOCOLS, TLS12 | TLS13) && !set(&ses, OPT_SECURE_PROTOCOLS, TLS12) {
                return Err(fail("setting up encryption"));
            }
            if WinHttpSetTimeouts(ses.0, 20_000, 20_000, 60_000, 60_000) == 0 {
                return Err(fail("setting up the connection"));
            }
            let con = own(WinHttpConnect(ses.0, w(host).as_ptr(), 443, 0), "connecting")?;
            let req = own(WinHttpOpenRequest(con.0, w("GET").as_ptr(), w(path).as_ptr(), null(), null(), null(), SECURE), "preparing the request")?;
            if !set(&req, OPT_DISABLE_FEATURE, NO_COOKIES_REDIRECTS_LOGINS) {
                return Err(fail("preparing the request"));
            }
            if WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) == 0 {
                return Err(fail("sending"));
            }
            if WinHttpReceiveResponse(req.0, null_mut()) == 0 {
                return Err(fail("waiting for the answer"));
            }
            let mut len = 0u32;
            WinHttpQueryHeaders(req.0, RAW_HEADERS_CRLF, null(), null_mut(), &mut len, null_mut());
            if len == 0 || len > 1 << 18 {
                return Err("the server's answer couldn't be read".into());
            }
            let mut buf = vec![0u16; len as usize / 2 + 1];
            if WinHttpQueryHeaders(req.0, RAW_HEADERS_CRLF, null(), buf.as_mut_ptr().cast(), &mut len, null_mut()) == 0 {
                return Err(fail("reading the answer"));
            }
            let (status, headers) = parse_head(&String::from_utf16_lossy(&buf[..len as usize / 2])).ok_or("the server's answer couldn't be read")?;
            if !head(status, &headers) {
                return Ok(());
            }
            let mut part = vec![0u8; 256 << 10];
            loop {
                let mut n = 0u32;
                if WinHttpReadData(req.0, part.as_mut_ptr().cast(), part.len() as u32, &mut n) == 0 {
                    return Err(fail("reading the answer"));
                }
                if n == 0 {
                    return Ok(());
                }
                if !data(&part[..n as usize]) {
                    return Ok(());
                }
            }
        }
    }
}

/// A whole HTTP/1.1 answer (the connection closes after it), checked to be complete.
#[cfg(any(target_os = "linux", test))]
fn parse_answer(raw: &[u8]) -> Result<Response, String> {
    let bad = || "the server's answer was cut short".to_string();
    let mut raw = raw;
    loop {
        let end = raw.windows(4).position(|x| x == b"\r\n\r\n").ok_or_else(bad)?;
        let (status, headers) = parse_head(&String::from_utf8_lossy(&raw[..end])).ok_or_else(bad)?;
        let rest = &raw[end + 4..];
        if status / 100 == 1 {
            raw = rest; // (an interim answer)
            continue;
        }
        let mut r = Response { status, headers, body: Vec::new() };
        if r.header("Transfer-Encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
            let mut at = rest;
            loop {
                let nl = at.windows(2).position(|x| x == b"\r\n").ok_or_else(bad)?;
                let size = std::str::from_utf8(&at[..nl]).ok().and_then(|l| usize::from_str_radix(l.split(';').next()?.trim(), 16).ok()).ok_or_else(bad)?;
                at = &at[nl + 2..];
                if size == 0 {
                    break;
                }
                if size > MAX_ANSWER || at.len() < size + 2 {
                    return Err(bad());
                }
                r.body.extend_from_slice(&at[..size]);
                at = &at[size + 2..];
            }
        } else {
            let n: usize = match r.header("Content-Length") {
                Some(v) => v.parse().map_err(|_| bad())?,
                None => rest.len(),
            };
            r.body = rest.get(..n).ok_or_else(bad)?.to_vec();
        }
        return Ok(r);
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::ffi::{c_char, c_int, c_long, c_void, CString};
    use std::net::{TcpStream, ToSocketAddrs};
    use std::os::fd::AsRawFd;
    use std::time::Duration;
    type P = *mut c_void;

    #[link(name = "dl")]
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> P;
        fn dlsym(h: P, name: *const c_char) -> P;
    }

    macro_rules! ssl_fns {
        ($($name:ident: fn($($a:ty),*) $(-> $r:ty)?;)*) => {
            #[allow(non_snake_case)]
            struct Ssl { $($name: unsafe extern "C" fn($($a),*) $(-> $r)?,)* }
            impl Ssl {
                fn load() -> Result<Ssl, String> {
                    let lib = [c"libssl.so.3", c"libssl.so.1.1"].iter()
                        // SAFETY: nul-terminated names; the library stays loaded.
                        .map(|n| unsafe { dlopen(n.as_ptr(), 2 /* RTLD_NOW */) })
                        .find(|h| !h.is_null())
                        .ok_or("the system's encryption library (OpenSSL) wasn't found")?;
                    Ok(Ssl { $($name: {
                        const N: &str = concat!(stringify!($name), "\0");
                        // SAFETY: a nul-terminated name in an open library; checked for null; the types are OpenSSL's documented ones.
                        unsafe {
                            let p = dlsym(lib, N.as_ptr().cast());
                            if p.is_null() {
                                return Err("the system's encryption library is too old".into());
                            }
                            std::mem::transmute::<P, unsafe extern "C" fn($($a),*) $(-> $r)?>(p)
                        }
                    },)* })
                }
            }
        };
    }
    ssl_fns! {
        TLS_client_method: fn() -> *const c_void;
        SSL_CTX_new: fn(*const c_void) -> P;
        SSL_CTX_free: fn(P);
        SSL_CTX_ctrl: fn(P, c_int, c_long, P) -> c_long;
        SSL_CTX_set_default_verify_paths: fn(P) -> c_int;
        SSL_CTX_set_verify: fn(P, c_int, P);
        SSL_new: fn(P) -> P;
        SSL_free: fn(P);
        SSL_ctrl: fn(P, c_int, c_long, P) -> c_long;
        SSL_set1_host: fn(P, *const c_char) -> c_int;
        SSL_set_fd: fn(P, c_int) -> c_int;
        SSL_connect: fn(P) -> c_int;
        SSL_get_verify_result: fn(P) -> c_long;
        SSL_write: fn(P, *const c_void, c_int) -> c_int;
        SSL_read: fn(P, P, c_int) -> c_int;
    }

    /// Frees the connection and its settings, in that order.
    struct Con<'a>(&'a Ssl, P, P);
    impl Drop for Con<'_> {
        fn drop(&mut self) {
            // SAFETY: both were made by this library and are freed once (freeing null is allowed).
            unsafe {
                (self.0.SSL_free)(self.2);
                (self.0.SSL_CTX_free)(self.1);
            }
        }
    }

    pub fn send(r: &Request, sent: &mut dyn FnMut(usize) -> bool) -> Result<Response, String> {
        let f = Ssl::load()?;
        let offline = |_| "no connection to the server (is this PC online?)".to_string();
        let limit = Some(Duration::from_secs(60));
        let mut tcp = Err("no connection to the server (is this PC online?)".to_string());
        for a in (r.host, 443).to_socket_addrs().map_err(offline)? {
            tcp = TcpStream::connect_timeout(&a, Duration::from_secs(20)).map_err(offline);
            if tcp.is_ok() {
                break;
            }
        }
        let tcp = tcp?;
        tcp.set_read_timeout(limit).and_then(|_| tcp.set_write_timeout(limit)).map_err(|e| e.to_string())?;
        let host = CString::new(r.host).map_err(|_| "the server's name isn't valid")?;
        let setup = || "setting up encryption failed".to_string();
        const MIN_PROTO: c_int = 123;
        const TLS12: c_long = 0x0303;
        const SNI: c_int = 55;
        // SAFETY: OpenSSL's documented calls on objects made here; buffers outlive each call; `tcp` outlives `con`.
        unsafe {
            let ctx = (f.SSL_CTX_new)((f.TLS_client_method)());
            let mut con = Con(&f, ctx, std::ptr::null_mut());
            if ctx.is_null() || (f.SSL_CTX_ctrl)(ctx, MIN_PROTO, TLS12, std::ptr::null_mut()) != 1 || (f.SSL_CTX_set_default_verify_paths)(ctx) != 1 {
                return Err(setup());
            }
            (f.SSL_CTX_set_verify)(ctx, 1 /* the certificate must be good */, std::ptr::null_mut());
            let ssl = (f.SSL_new)(ctx);
            con.2 = ssl;
            if ssl.is_null() || (f.SSL_ctrl)(ssl, SNI, 0, host.as_ptr() as P) != 1 || (f.SSL_set1_host)(ssl, host.as_ptr()) != 1 || (f.SSL_set_fd)(ssl, tcp.as_raw_fd()) != 1 {
                return Err(setup());
            }
            let ok = (f.SSL_connect)(ssl);
            if (f.SSL_get_verify_result)(ssl) != 0 {
                return Err("the server's identity couldn't be confirmed, so nothing was sent".into());
            }
            if ok != 1 {
                return Err("no encrypted connection to the server".into());
            }
            let write = |mut b: &[u8]| -> Result<(), String> {
                while !b.is_empty() {
                    let n = (f.SSL_write)(ssl, b.as_ptr().cast(), b.len().min(64 << 10) as c_int);
                    if n <= 0 {
                        return Err("the connection was lost while sending".into());
                    }
                    b = &b[n as usize..];
                }
                Ok(())
            };
            let mut head = format!("{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Tiephoid\r\nConnection: close\r\nContent-Length: {}\r\n", r.method, r.path, r.host, r.body.len());
            for (k, v) in &r.headers {
                head += &format!("{k}: {v}\r\n");
            }
            head += "\r\n";
            write(head.as_bytes())?;
            let mut done = 0;
            for piece in r.body.chunks(64 << 10) {
                write(piece)?;
                done += piece.len();
                if !sent(done) {
                    return Err("cancelled".into());
                }
            }
            let mut raw = Vec::new();
            loop {
                let mut part = [0u8; 8192];
                let n = (f.SSL_read)(ssl, part.as_mut_ptr().cast(), part.len() as c_int);
                if n <= 0 {
                    break; // closed (or lost: `parse_answer` takes only a whole answer)
                }
                raw.extend_from_slice(&part[..n as usize]);
                if raw.len() > MAX_ANSWER {
                    return Err("the server's answer is too long".into());
                }
            }
            parse_answer(&raw)
        }
    }

    /// A GET whose answer is handed on in pieces (downloads); `head` hears the
    /// status and headers and says whether to read the body.
    pub fn get(host: &str, path: &str, head: &mut dyn FnMut(u16, &[(String, String)]) -> bool, data: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
        let f = Ssl::load()?;
        let offline = |_| "no connection to the server (is this PC online?)".to_string();
        let limit = Some(Duration::from_secs(60));
        let mut tcp = Err("no connection to the server (is this PC online?)".to_string());
        for a in (host, 443).to_socket_addrs().map_err(offline)? {
            tcp = TcpStream::connect_timeout(&a, Duration::from_secs(20)).map_err(offline);
            if tcp.is_ok() {
                break;
            }
        }
        let tcp = tcp?;
        tcp.set_read_timeout(limit).and_then(|_| tcp.set_write_timeout(limit)).map_err(|e| e.to_string())?;
        let chost = CString::new(host).map_err(|_| "the server's name isn't valid")?;
        let setup = || "setting up encryption failed".to_string();
        const MIN_PROTO: c_int = 123;
        const TLS12: c_long = 0x0303;
        const SNI: c_int = 55;
        // SAFETY: OpenSSL's documented calls on objects made here; buffers outlive each call; `tcp` outlives `con`.
        unsafe {
            let ctx = (f.SSL_CTX_new)((f.TLS_client_method)());
            let mut con = Con(&f, ctx, std::ptr::null_mut());
            if ctx.is_null() || (f.SSL_CTX_ctrl)(ctx, MIN_PROTO, TLS12, std::ptr::null_mut()) != 1 || (f.SSL_CTX_set_default_verify_paths)(ctx) != 1 {
                return Err(setup());
            }
            (f.SSL_CTX_set_verify)(ctx, 1, std::ptr::null_mut());
            let ssl = (f.SSL_new)(ctx);
            con.2 = ssl;
            if ssl.is_null() || (f.SSL_ctrl)(ssl, SNI, 0, chost.as_ptr() as P) != 1 || (f.SSL_set1_host)(ssl, chost.as_ptr()) != 1 || (f.SSL_set_fd)(ssl, tcp.as_raw_fd()) != 1 {
                return Err(setup());
            }
            let ok = (f.SSL_connect)(ssl);
            if (f.SSL_get_verify_result)(ssl) != 0 {
                return Err("the server's identity couldn't be confirmed, so nothing was sent".into());
            }
            if ok != 1 {
                return Err("no encrypted connection to the server".into());
            }
            let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Tiephoid\r\nConnection: close\r\n\r\n");
            if (f.SSL_write)(ssl, req.as_ptr().cast(), req.len() as c_int) != req.len() as c_int {
                return Err("the connection was lost while sending".into());
            }
            let mut buf = Vec::new();
            let mut part = vec![0u8; 256 << 10];
            // The head (interim 1xx answers skipped), then the body as it comes.
            let (status, len, rest) = loop {
                let n = (f.SSL_read)(ssl, part.as_mut_ptr().cast(), part.len() as c_int);
                if n <= 0 {
                    return Err("the server's answer was cut short".into());
                }
                buf.extend_from_slice(&part[..n as usize]);
                if buf.len() > 1 << 18 {
                    return Err("the server's answer couldn't be read".into());
                }
                let Some(end) = buf.windows(4).position(|x| x == b"\r\n\r\n") else { continue };
                let (status, headers) = parse_head(&String::from_utf8_lossy(&buf[..end])).ok_or("the server's answer couldn't be read")?;
                if status / 100 == 1 {
                    buf.drain(..end + 4);
                    continue;
                }
                if !head(status, &headers) {
                    return Ok(());
                }
                if headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked")) {
                    return Err("the server sent the file in a way Tiephoid can't read".into());
                }
                let len: Option<u64> = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse().ok());
                break (status, len, buf[end + 4..].to_vec());
            };
            let _ = status;
            let mut got = rest.len() as u64;
            if !rest.is_empty() && !data(&rest) {
                return Ok(());
            }
            loop {
                if len.is_some_and(|l| got >= l) {
                    return Ok(());
                }
                let n = (f.SSL_read)(ssl, part.as_mut_ptr().cast(), part.len() as c_int);
                if n <= 0 {
                    return if len.is_none() { Ok(()) } else { Err("the download was cut short".into()) };
                }
                got += n as u64;
                if !data(&part[..n as usize]) {
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    pub fn send(_: &super::Request, _: &mut dyn FnMut(usize) -> bool) -> Result<super::Response, String> {
        Err("uploading isn't available on this system yet".into())
    }
    pub fn get(_: &str, _: &str, _: &mut dyn FnMut(u16, &[(String, String)]) -> bool, _: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
        Err("downloading isn't available on this system yet".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_only_from_the_model_servers() {
        for h in ["huggingface.co", "us.aws.cdn.hf.co", "cas-bridge.xethub.hf.co", "github.com", "objects.githubusercontent.com"] {
            assert!(download_host_ok(h), "{h}");
        }
        for h in ["hf.co", ".hf.co", "evil.com", "hf.co.evil.com", "huggingface.co.evil.com", "raw.githubusercontent.com", "a b.hf.co", "www.googleapis.com"] {
            assert!(!download_host_ok(h), "{h}");
        }
        assert_eq!(split_url("https://huggingface.co/a/b.bin?x=1"), Some(("huggingface.co".into(), "/a/b.bin?x=1".into())));
        assert_eq!(split_url("http://huggingface.co/a"), None, "https only");
        assert_eq!(split_url("https://user@huggingface.co/a"), None);
        assert_eq!(split_url("https://huggingface.co:8443/a"), None);
        assert!(download("https://huggingface.co/x", std::path::Path::new("x"), 1, "00", &mut |_| true).is_err(), "tests stay offline");
    }

    #[test]
    fn only_the_listed_servers_and_clean_requests() {
        let r = |host, path, v: &str| check(&Request { method: "GET", host, path, headers: vec![("Authorization", v.to_string())], body: &[] });
        assert!(r("www.googleapis.com", "/youtube/v3/channels?mine=true", "Bearer x").is_ok());
        assert!(r("www.googleapis.com.evil.example", "/", "x").is_err());
        assert!(r("example.com", "/", "x").is_err());
        assert!(r("www.googleapis.com", "/a b", "x").is_err());
        assert!(r("www.googleapis.com", "/a\r\nHost: b", "x").is_err());
        assert!(r("www.googleapis.com", "/", "x\r\nX-More: y").is_err(), "no header inside a header");
    }

    #[test]
    fn answers_are_read_whole_or_not_at_all() {
        let r = parse_answer(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nLocation: https://x/\r\n\r\nhi").unwrap();
        assert_eq!((r.status, r.body.as_slice(), r.header("location")), (200, &b"hi"[..], Some("https://x/")));
        assert!(parse_answer(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhi").is_err());
        let r = parse_answer(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n").unwrap();
        assert_eq!(r.body, b"abcde");
        for bad in [&b""[..], b"HTTP/1.1 200 OK\r\n", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffff\r\nx", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nab"] {
            assert!(parse_answer(bad).is_err());
        }
    }

    /// The real thing (needs the internet, sends nothing personal):
    /// `cargo test live_https -- --ignored`. Google answers; servers with an
    /// expired certificate, another server's or an unknown issuer's are refused.
    #[test]
    #[ignore]
    fn live_https_checks_who_it_talks_to() {
        let get = |host, path| imp::send(&Request { method: "GET", host, path, headers: vec![], body: &[] }, &mut |_| true);
        let r = get("www.googleapis.com", "/youtube/v3/channels?part=snippet&mine=true").expect("Google answers");
        assert!(matches!(r.status, 401 | 403), "asks for a sign-in: {}", r.status);
        assert!(String::from_utf8_lossy(&r.body).contains("error"));
        let post = imp::send(&Request { method: "POST", host: "oauth2.googleapis.com", path: "/token", headers: vec![("Content-Type", "application/x-www-form-urlencoded".into())], body: b"grant_type=none" }, &mut |_| true).expect("answers");
        assert_eq!(post.status, 400);
        for host in ["expired.badssl.com", "wrong.host.badssl.com", "self-signed.badssl.com", "untrusted-root.badssl.com"] {
            let e = get(host, "/").err().unwrap_or_else(|| panic!("{host} was accepted"));
            eprintln!("{host}: {e}");
            assert!(e.contains("identity"), "{host}: {e}");
        }
    }
}
