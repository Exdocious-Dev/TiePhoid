// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Linking a YouTube channel: OAuth 2.0 for desktop programs (RFC 8252) with
//! PKCE (RFC 7636).
//!
//! How it stays safe though anyone can read this file:
//! - the user signs in on Google's own page in their own browser; Tiephoid
//!   never sees a password;
//! - Google's answer comes back to a door open only on this PC (127.0.0.1),
//!   for a few minutes, that accepts one answer: the one carrying the random
//!   `state` made for this sign-in;
//! - the code in that answer is useless by itself: it is exchanged together
//!   with a random `verifier` that never left this program (Google was only
//!   shown its SHA-256);
//! - only two permissions are asked for: upload videos, and see the
//!   channel's name. Tiephoid can't delete or change what is on the channel;
//! - the lasting key goes only into the system's key store
//!   (`platform::secrets`); short-lived ones stay in memory; none is ever
//!   shown, logged or saved in a project.
//!
//! The program's own Google id is not a secret (every copy carries it); it
//! names the program on Google's page and gives no access to anything.

use super::json::Json;
use crate::app::passphrase::sha256;
use crate::platform::https::{self, Request, Response};
use crate::platform::secrets::{self, Secret};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Tiephoid's id at Google, put in when the program is built (build.rs):
/// without one, linking is switched off and says so.
const CLIENT_ID: &str = match option_env!("TIEPHOID_YOUTUBE_ID") {
    Some(s) => s,
    None => "",
};
/// Google gives desktop programs a "client secret" too and says itself that
/// it isn't treated as one; empty when the id has none.
const CLIENT_KEY: &str = match option_env!("TIEPHOID_YOUTUBE_KEY") {
    Some(s) => s,
    None => "",
};

const UPLOAD: &str = "https://www.googleapis.com/auth/youtube.upload";
const SEE_CHANNEL: &str = "https://www.googleapis.com/auth/youtube.readonly";
/// The name in the system's key store.
const KEPT_AS: &str = "Tiephoid/YouTube";
/// How long the sign-in page may take.
const SIGN_IN_TIME: Duration = Duration::from_secs(300);

/// How a request goes out (tests put their own server here).
pub type Net<'a> = &'a dyn Fn(&Request, &mut dyn FnMut(usize) -> bool) -> Result<Response, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub id: String,
    pub name: String,
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// This build has no id at Google.
    NotAvailable,
    NotLinked,
    /// The browser is open, waiting for the user there.
    SigningIn,
    /// Finishing the link, or removing it.
    Working,
    Linked(Channel),
}

struct Keys {
    channel: Channel,
    refresh: Secret,
    /// The short-lived key and when to stop using it.
    access: Option<(Secret, Instant)>,
}

#[derive(Default)]
struct Inner {
    keys: Option<Keys>,
    /// Looked in the key store.
    looked: bool,
    busy: Option<Status>,
    /// The last thing that went wrong, or a note, for the window.
    note: Option<String>,
}

/// The linked channel (one per running program).
#[derive(Default)]
pub struct Account {
    inner: Mutex<Inner>,
    stop: AtomicBool,
}

/// The program's YouTube account.
pub fn youtube() -> Arc<Account> {
    static A: OnceLock<Arc<Account>> = OnceLock::new();
    A.get_or_init(Default::default).clone()
}

pub fn available() -> bool {
    !CLIENT_ID.is_empty()
}

impl Account {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> Status {
        if !available() {
            return Status::NotAvailable;
        }
        let i = self.lock();
        match (&i.busy, &i.keys) {
            (Some(b), _) => b.clone(),
            (None, Some(k)) => Status::Linked(k.channel.clone()),
            (None, None) => Status::NotLinked,
        }
    }

    pub fn note(&self) -> Option<String> {
        self.lock().note.clone()
    }

    /// A linked channel from last time (the key store only: nothing is sent).
    pub fn look(self: &Arc<Self>) {
        if !available() || cfg!(test) {
            return;
        }
        {
            let mut i = self.lock();
            if i.looked || i.busy.is_some() {
                return;
            }
            i.looked = true;
            i.busy = Some(Status::Working);
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let kept = secrets::load(KEPT_AS).and_then(|s| unpack(s.reveal()));
            let mut i = me.lock();
            i.keys = kept;
            i.busy = None;
        });
    }

    /// Opens Google's sign-in page and waits for its answer in the background.
    pub fn link(self: &Arc<Self>) {
        {
            let mut i = self.lock();
            if !available() || i.busy.is_some() {
                return;
            }
            i.busy = Some(Status::SigningIn);
            i.note = None;
        }
        self.stop.store(false, Ordering::Relaxed);
        let me = self.clone();
        std::thread::spawn(move || {
            let r = me.sign_in(&https::send, &secrets::open_browser);
            let mut i = me.lock();
            match r {
                Ok(k) => {
                    i.note = secrets::store(KEPT_AS, &pack(&k)).err().map(|e| format!("Linked until Tiephoid closes: {e}, and Tiephoid never keeps the key in a plain file."));
                    i.keys = Some(k);
                }
                Err(e) => i.note = Some(e),
            }
            i.busy = None;
        });
    }

    /// Stops waiting for the browser.
    pub fn cancel_link(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Forgets the channel here at once, then tells Google to end the permission.
    pub fn unlink(self: &Arc<Self>) {
        let keys = {
            let mut i = self.lock();
            if i.busy.is_some() {
                return;
            }
            i.note = None;
            let Some(k) = i.keys.take() else { return };
            i.busy = Some(Status::Working);
            k
        };
        let me = self.clone();
        std::thread::spawn(move || {
            secrets::delete(KEPT_AS);
            let gone = secrets::load(KEPT_AS).is_none();
            let body = Secret::new(form(&[("token", keys.refresh.reveal())]));
            let told = post(&https::send, "/revoke", &body).is_ok_and(|r| r.status == 200);
            let mut i = me.lock();
            i.busy = None;
            i.note = Some(if !gone {
                "The key couldn't be removed from this PC's key store. Remove Tiephoid at myaccount.google.com/permissions, so the key no longer works.".into()
            } else if told {
                "Unlinked. The key is gone from this PC and no longer works.".into()
            } else {
                "Unlinked: the key is gone from this PC, but Google couldn't be told. Remove Tiephoid at myaccount.google.com/permissions too.".into()
            });
        });
    }

    fn sign_in(&self, net: Net, open: &dyn Fn(&str) -> Result<(), String>) -> Result<Keys, String> {
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| "This PC didn't allow the sign-in to come back to Tiephoid.")?;
        let port = door.local_addr().map_err(|e| e.to_string())?.port();
        let verifier = Secret::new(base64url(&secrets::random::<32>()?));
        let state = base64url(&secrets::random::<32>()?);
        let back = format!("http://127.0.0.1:{port}");
        open(&sign_in_url(&back, &state, &challenge(verifier.reveal())))?;
        let code = wait_for_answer(&door, port, &state, &self.stop, SIGN_IN_TIME)?;
        drop(door);
        self.lock().busy = Some(Status::Working);
        exchange(net, &code, &verifier, &back)
    }

    /// A key that works now; `fresh`: not the one just refused.
    pub fn access(&self, net: Net, fresh: bool) -> Result<Secret, String> {
        let refresh = {
            let i = self.lock();
            let k = i.keys.as_ref().ok_or("No YouTube channel is linked.")?;
            if let Some((a, until)) = k.access.as_ref().filter(|_| !fresh) {
                if Instant::now() < *until {
                    return Ok(a.clone());
                }
            }
            k.refresh.clone()
        };
        let body = Secret::new(form(&[("client_id", CLIENT_ID), ("client_secret", CLIENT_KEY), ("refresh_token", refresh.reveal()), ("grant_type", "refresh_token")]));
        let r = post(net, "/token", &body)?;
        let j = answer(r);
        if let Some((a, until)) = j.as_ref().and_then(access_of) {
            if let Some(k) = self.lock().keys.as_mut() {
                k.access = Some((a.clone(), until));
            }
            return Ok(a);
        }
        if j.as_ref().and_then(|j| j.text("error")) == Some("invalid_grant") {
            // (Removed at Google, or expired: the kept key is worth nothing now.)
            secrets::delete(KEPT_AS);
            self.lock().keys = None;
            return Err("The link to YouTube has ended. Link the channel again.".into());
        }
        Err("Google didn't renew the link. Try again in a moment.".into())
    }

    /// Asks YouTube which channel this is, right before an upload.
    pub fn verify(&self, net: Net) -> Result<Channel, String> {
        let mut key = self.access(net, false)?;
        let c = match channel_of(net, &key) {
            Err(Lookup::Refused) => {
                key = self.access(net, true)?;
                channel_of(net, &key)
            }
            c => c,
        }
        .map_err(|e| e.text())?;
        let mut i = self.lock();
        let k = i.keys.as_mut().ok_or("No YouTube channel is linked.")?;
        if k.channel.id != c.id {
            return Err("YouTube answered for another channel than the one linked. Unlink it and link again.".into());
        }
        k.channel = c.clone();
        Ok(c)
    }

    #[cfg(test)]
    pub fn for_test(channel: &str) -> Account {
        let a = Account::default();
        a.lock().keys = Some(Keys { channel: Channel { id: "UC1".into(), name: channel.into() }, refresh: Secret::new("R"), access: None });
        a
    }
}

/// What is kept: a version, whose id it was made for, the channel, the key.
fn pack(k: &Keys) -> Secret {
    let line = |s: &str| s.replace(['\n', '\r'], " ");
    Secret::new(format!("1\n{}\n{}\n{}\n{}", CLIENT_ID, line(&k.channel.id), line(&k.channel.name), k.refresh.reveal()))
}

fn unpack(s: &str) -> Option<Keys> {
    let l: Vec<&str> = s.split('\n').collect();
    match l[..] {
        ["1", client, id, name, refresh] if client == CLIENT_ID && !refresh.is_empty() => Some(Keys { channel: Channel { id: id.into(), name: name.into() }, refresh: Secret::new(refresh), access: None }),
        _ => None,
    }
}

/// Base64 for web addresses, without padding (RFC 4648, 5).
fn base64url(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut o = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..=c.len() {
            o.push(A[(n >> (18 - 6 * k)) as usize & 63] as char);
        }
    }
    o
}

fn challenge(verifier: &str) -> String {
    base64url(&sha256(verifier.as_bytes()))
}

/// `s` safe inside a web address or form.
pub fn percent(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn unpercent(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let (mut o, mut i) = (Vec::new(), 0);
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = s.get(i + 1..i + 3).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))?;
                o.push(u8::from_str_radix(h, 16).ok()?);
                i += 3;
            }
            c => {
                o.push(if c == b'+' { b' ' } else { c });
                i += 1;
            }
        }
    }
    String::from_utf8(o).ok()
}

fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", percent(v))).collect::<Vec<_>>().join("&")
}

fn sign_in_url(back: &str, state: &str, challenge: &str) -> String {
    let scope = format!("{UPLOAD} {SEE_CHANNEL}");
    let q = form(&[
        ("client_id", CLIENT_ID),
        ("redirect_uri", back),
        ("response_type", "code"),
        ("scope", &scope),
        ("state", state),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        // (Always the choice of account and channel, never a silent yes.)
        ("prompt", "select_account consent"),
        ("access_type", "offline"),
    ]);
    format!("https://accounts.google.com/o/oauth2/v2/auth?{q}")
}

/// Compared without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// What a request to the door means.
#[derive(Debug, PartialEq, Eq)]
enum Knock {
    Code(Secret),
    /// The user said no (or Google did) on the page.
    Refused,
    /// Not Google's answer to this sign-in: ignored, the wait goes on.
    NotIt,
}

fn read_knock(head: &str, port: u16, state: &str) -> Knock {
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    // (Only to the address given to Google: a web page elsewhere that guesses
    // the port under another name gets nothing.)
    let to_us = lines.filter_map(|l| l.split_once(':')).any(|(k, v)| k.eq_ignore_ascii_case("host") && v.trim() == format!("127.0.0.1:{port}"));
    let Some(q) = target.strip_prefix("/?").filter(|_| method == "GET" && to_us) else { return Knock::NotIt };
    let get = |name: &str| q.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).and_then(|(_, v)| unpercent(v));
    if !get("state").is_some_and(|s| same(&s, state)) {
        return Knock::NotIt;
    }
    match get("code") {
        Some(c) if !c.is_empty() && get("error").is_none() => Knock::Code(Secret::new(c)),
        _ => Knock::Refused,
    }
}

fn wait_for_answer(door: &TcpListener, port: u16, state: &str, stop: &AtomicBool, limit: Duration) -> Result<Secret, String> {
    door.set_nonblocking(true).map_err(|e| e.to_string())?;
    let until = Instant::now() + limit;
    while Instant::now() < until {
        if stop.load(Ordering::Relaxed) {
            return Err("Linking was cancelled.".into());
        }
        let Ok((mut c, from)) = door.accept() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if !from.ip().is_loopback() {
            continue;
        }
        let Some(head) = read_head(&mut c) else { continue };
        match read_knock(&head, port, state) {
            Knock::Code(code) => {
                reply(&mut c, "200 OK", "Your channel is being linked. You can close this page and go back to Tiephoid.");
                return Ok(code);
            }
            Knock::Refused => {
                reply(&mut c, "200 OK", "The channel was not linked. You can close this page.");
                return Err("The channel was not linked: permission wasn't given on Google's page.".into());
            }
            Knock::NotIt => reply(&mut c, "404 Not Found", "Nothing here."),
        }
    }
    Err("Nothing came back from the sign-in page in time. Try linking again.".into())
}

/// A request's first part (at most 8 KB, within 2 seconds in all).
fn read_head(c: &mut TcpStream) -> Option<String> {
    let until = Instant::now() + Duration::from_secs(2);
    c.set_nonblocking(false).ok()?;
    c.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    c.set_write_timeout(Some(Duration::from_millis(500))).ok()?;
    let mut b = Vec::new();
    while b.len() < 8192 && Instant::now() < until {
        let mut part = [0u8; 2048];
        match c.read(&mut part) {
            Ok(0) | Err(_) => return None,
            Ok(n) => b.extend_from_slice(&part[..n]),
        }
        if let Some(e) = b.windows(4).position(|w| w == b"\r\n\r\n") {
            return Some(String::from_utf8_lossy(&b[..e]).into_owned());
        }
    }
    None
}

/// A plain page: fixed text only, nothing from the request in it, no scripts,
/// not stored, and no address passed on (the code is in it).
fn reply(c: &mut TcpStream, status: &str, text: &str) {
    let page = format!("<!doctype html><meta charset=\"utf-8\"><title>Tiephoid</title><p style=\"font:18px sans-serif;margin:3em\">{text}</p>");
    // (The browser may have gone: the answer has been read already.)
    let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\r\n{page}", page.len()).as_bytes());
}

fn post(net: Net, path: &str, body: &Secret) -> Result<Response, String> {
    net(&Request { method: "POST", host: "oauth2.googleapis.com", path, headers: vec![("Content-Type", "application/x-www-form-urlencoded".into())], body: body.reveal().as_bytes() }, &mut |_| true)
}

/// The answer read, its bytes wiped (keys may be in them).
fn answer(mut r: Response) -> Option<Json> {
    let j = Json::parse(&r.body);
    r.body.fill(0);
    j
}

/// The short-lived key in an answer, and until when (a minute early).
fn access_of(j: &Json) -> Option<(Secret, Instant)> {
    let a = j.text("access_token").filter(|a| !a.is_empty())?;
    let secs = j.num("expires_in").unwrap_or(0.0).clamp(0.0, 86_400.0) as u64;
    Some((Secret::new(a), Instant::now() + Duration::from_secs(secs.saturating_sub(60))))
}

fn exchange(net: Net, code: &Secret, verifier: &Secret, back: &str) -> Result<Keys, String> {
    let body = Secret::new(form(&[
        ("client_id", CLIENT_ID),
        ("client_secret", CLIENT_KEY),
        ("code", code.reveal()),
        ("code_verifier", verifier.reveal()),
        ("grant_type", "authorization_code"),
        ("redirect_uri", back),
    ]));
    let j = answer(post(net, "/token", &body)?).ok_or("Google's answer couldn't be read.")?;
    let access = access_of(&j).ok_or("Google didn't accept the sign-in. Try linking again.")?;
    // (Google's page lets each permission be left unticked.)
    let given = j.text("scope").unwrap_or("");
    if ![UPLOAD, SEE_CHANNEL].iter().all(|s| given.split(' ').any(|g| g == *s)) {
        return Err("Both permissions are needed: uploading videos and seeing the channel's name. Link again and leave both ticked.".into());
    }
    let refresh = Secret::new(j.text("refresh_token").ok_or("Google gave no lasting link. Try linking again.")?);
    let channel = channel_of(net, &access.0).map_err(|e| e.text())?;
    Ok(Keys { channel, refresh, access: Some(access) })
}

enum Lookup {
    /// The key wasn't accepted (a new one may be).
    Refused,
    Other(String),
}

impl Lookup {
    fn text(self) -> String {
        match self {
            Lookup::Refused => "YouTube didn't accept the link. Link the channel again.".into(),
            Lookup::Other(s) => s,
        }
    }
}

fn channel_of(net: Net, key: &Secret) -> Result<Channel, Lookup> {
    let r = net(&Request { method: "GET", host: "www.googleapis.com", path: "/youtube/v3/channels?part=snippet&mine=true", headers: vec![("Authorization", format!("Bearer {}", key.reveal()))], body: &[] }, &mut |_| true).map_err(Lookup::Other)?;
    match r.status {
        200 => {}
        401 => return Err(Lookup::Refused),
        _ => return Err(Lookup::Other(super::youtube::said(&r))),
    }
    let j = Json::parse(&r.body).ok_or_else(|| Lookup::Other("YouTube's answer couldn't be read.".into()))?;
    match (j.text("items.0.id"), j.text("items.0.snippet.title")) {
        (Some(id), Some(name)) => Ok(Channel { id: id.into(), name: super::clean_line(name, 100) }),
        _ => Err(Lookup::Other("This Google account has no YouTube channel yet. Create one on youtube.com, then link again.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_the_standards_example() {
        // RFC 7636, appendix B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!((base64url(b"f"), base64url(b"fo"), base64url(b"foo")), ("Zg".into(), "Zm8".into(), "Zm9v".into()));
        assert!((43..=128).contains(&base64url(&[0; 32]).len()));
        let u = sign_in_url("http://127.0.0.1:5", "ST", "CH");
        assert!(u.starts_with("https://accounts.google.com/o/oauth2/v2/auth?") && u.contains("code_challenge_method=S256") && u.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A5&"), "{u}");
        assert!(!u.contains("force-ssl") && !u.contains("auth%2Fyoutube%20") && !u.ends_with("auth%2Fyoutube"), "only the two small permissions");
    }

    #[test]
    fn only_googles_answer_to_this_sign_in_counts() {
        let ask = |line: &str, host: &str| read_knock(&format!("{line} HTTP/1.1\r\nHost: {host}\r\nAccept: */*"), 81, "S1");
        let h = "127.0.0.1:81";
        assert_eq!(ask("GET /?state=S1&code=4%2Fab&scope=x", h), Knock::Code(Secret::new("4/ab")));
        assert_eq!(ask("GET /?error=access_denied&state=S1", h), Knock::Refused);
        for (line, host) in [
            ("GET /?state=S2&code=x", h),
            ("GET /?code=x", h),
            ("GET /?state=S&code=x", h),
            ("GET /favicon.ico", h),
            ("POST /?state=S1&code=x", h),
            ("GET /?state=S1&code=x", "evil.example:81"),
            ("GET /?state=S1&code=x", "127.0.0.1:82"),
            ("", h),
        ] {
            assert_eq!(ask(line, host), Knock::NotIt, "{line} {host}");
        }
    }

    /// The whole sign-in against a pretend Google: a stranger knocks first
    /// (ignored), then the browser comes back; the code is exchanged with the
    /// verifier whose fingerprint was in the page's address.
    #[test]
    fn signing_in_end_to_end() {
        let shown = Mutex::new(String::new());
        let open = |u: &str| {
            *shown.lock().unwrap() = u.to_string();
            let get = |n: &str| unpercent(u.split(['?', '&']).find_map(|p| p.strip_prefix(&format!("{n}="))).unwrap()).unwrap();
            let port: u16 = get("redirect_uri").rsplit(':').next().unwrap().parse().unwrap();
            let state = get("state");
            std::thread::spawn(move || {
                for (target, want) in [("/?state=guess&code=bad".to_string(), "404"), (format!("/?state={state}&code=GOOD"), "200")] {
                    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                    c.write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).unwrap();
                    let mut s = String::new();
                    c.read_to_string(&mut s).unwrap();
                    assert!(s.starts_with(&format!("HTTP/1.1 {want}")) && !s.contains("GOOD"), "{s}");
                }
            });
            Ok(())
        };
        let scope = Mutex::new(format!("{UPLOAD} {SEE_CHANNEL}"));
        let net = |r: &Request, _: &mut dyn FnMut(usize) -> bool| -> Result<Response, String> {
            let body = String::from_utf8_lossy(r.body);
            let json = match r.path {
                "/token" => {
                    assert!(body.contains("code=GOOD") && r.host == "oauth2.googleapis.com");
                    let v = body.split('&').find_map(|p| p.strip_prefix("code_verifier=")).unwrap();
                    assert!(shown.lock().unwrap().contains(&format!("code_challenge={}&", challenge(v))), "the verifier belongs to the page");
                    assert!(!shown.lock().unwrap().contains(v), "and was never shown");
                    format!(r#"{{"access_token":"A","expires_in":3600,"refresh_token":"R","scope":"{}"}}"#, scope.lock().unwrap())
                }
                _ => {
                    assert_eq!(r.headers[0].1, "Bearer A");
                    r#"{"items":[{"id":"UC1","snippet":{"title":"My channel"}}]}"#.into()
                }
            };
            Ok(Response { status: 200, headers: vec![], body: json.into_bytes() })
        };
        let k = Account::default().sign_in(&net, &open).unwrap();
        assert_eq!((k.channel.name.as_str(), k.refresh.reveal()), ("My channel", "R"));
        // Kept and read back.
        let back = unpack(pack(&k).reveal()).unwrap();
        assert_eq!((back.channel, back.refresh), (k.channel, k.refresh));
        assert!(unpack("1\nanother-id\na\nb\nR").is_none(), "a key made for another build isn't used");
        // One permission left out: no link.
        *scope.lock().unwrap() = UPLOAD.into();
        assert!(Account::default().sign_in(&net, &open).err().unwrap().contains("Both permissions"));
    }

    #[test]
    fn waiting_ends_when_cancelled_or_too_late() {
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let e = wait_for_answer(&door, 1, "S", &AtomicBool::new(true), Duration::from_secs(9)).unwrap_err();
        assert!(e.contains("cancelled"));
        let e = wait_for_answer(&door, 1, "S", &AtomicBool::new(false), Duration::from_millis(80)).unwrap_err();
        assert!(e.contains("in time"));
    }

    #[test]
    fn a_link_removed_at_google_is_forgotten_here() {
        let a = Account::for_test("C");
        let net = |_: &Request, _: &mut dyn FnMut(usize) -> bool| -> Result<Response, String> { Ok(Response { status: 400, headers: vec![], body: br#"{"error":"invalid_grant"}"#.to_vec() }) };
        assert!(a.access(&net, false).unwrap_err().contains("Link the channel again"));
        assert!(a.lock().keys.is_none());
    }
}
