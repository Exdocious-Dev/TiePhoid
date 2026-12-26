// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! A video's details for YouTube and the upload itself (YouTube Data API v3,
//! `videos.insert` with a resumable upload): the file goes in pieces, and
//! after a lost connection it carries on where YouTube got to.

use super::json::{quoted, Json};
use super::link::{Account, Net};
use crate::platform::https::{self, Request, Response};
use crate::platform::secrets::Secret;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const MAX_TITLE: usize = 100;
/// Bytes, as YouTube counts them.
pub const MAX_DESCRIPTION: usize = 5000;
pub const MAX_TAGS: usize = 500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Visibility {
    #[default]
    Private,
    Unlisted,
    Public,
    /// Private until a time, then public.
    Scheduled,
}

impl Visibility {
    pub const ALL: [Visibility; 4] = [Visibility::Private, Visibility::Unlisted, Visibility::Public, Visibility::Scheduled];
    pub fn label(self) -> &'static str {
        ["Private", "Unlisted", "Public", "Scheduled"][self as usize]
    }
}

/// YouTube's categories: (id, name).
pub const CATEGORIES: [(u32, &str); 15] = [
    (22, "People & Blogs"),
    (1, "Film & Animation"),
    (2, "Autos & Vehicles"),
    (10, "Music"),
    (15, "Pets & Animals"),
    (17, "Sports"),
    (19, "Travel & Events"),
    (20, "Gaming"),
    (23, "Comedy"),
    (24, "Entertainment"),
    (25, "News & Politics"),
    (26, "Howto & Style"),
    (27, "Education"),
    (28, "Science & Technology"),
    (29, "Nonprofits & Activism"),
];

/// Languages offered: (code, name); "" leaves it out.
pub const LANGUAGES: [(&str, &str); 20] = [
    ("", "Not set"),
    ("en", "English"),
    ("af", "Afrikaans"),
    ("ar", "Arabic"),
    ("zh", "Chinese"),
    ("cs", "Czech"),
    ("nl", "Dutch"),
    ("fr", "French"),
    ("de", "German"),
    ("el", "Greek"),
    ("hi", "Hindi"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("es", "Spanish"),
    ("tr", "Turkish"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    pub title: String,
    pub description: String,
    pub visibility: Visibility,
    /// "2026-12-31" and "18:00", on this PC's clock (Scheduled).
    pub date: String,
    pub time: String,
    /// The user has to say (it is a legal question): None until then.
    pub made_for_kids: Option<bool>,
    pub tags: String,
    pub category: u32,
    pub language: &'static str,
    pub audio_language: &'static str,
    /// Realistic altered or made-up content.
    pub synthetic: bool,
    pub paid_promotion: bool,
    pub creative_commons: bool,
    pub embeddable: bool,
    pub show_likes: bool,
    pub notify: bool,
    /// "2026-12-21" or empty.
    pub recorded: String,
}

impl Default for Details {
    fn default() -> Self {
        Details {
            title: String::new(),
            description: String::new(),
            visibility: Visibility::Private,
            date: String::new(),
            time: String::new(),
            made_for_kids: None,
            tags: String::new(),
            category: CATEGORIES[0].0,
            language: "",
            audio_language: "",
            synthetic: false,
            paid_promotion: false,
            creative_commons: false,
            embeddable: true,
            show_likes: true,
            notify: true,
            recorded: String::new(),
        }
    }
}

/// "2026-12-31" as (year, month, day), if there is such a day.
fn date(s: &str) -> Option<(i32, i32, i32)> {
    let p: Vec<&str> = s.trim().split('-').collect();
    let [y, m, d] = p[..] else { return None };
    let n = |t: &str, len: usize| if t.len() == len && t.bytes().all(|b| b.is_ascii_digit()) { t.parse::<i32>().ok() } else { None };
    let (y, m, d) = (n(y, 4)?, n(m, 2)?, n(d, 2)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    ((1970..=2100).contains(&y) && (1..=12).contains(&m) && d >= 1 && d <= days[m as usize - 1]).then_some((y, m, d))
}

fn clock(s: &str) -> Option<(i32, i32)> {
    let (h, m) = s.trim().split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// A time on this PC's clock (summer time and all) as seconds since 1970.
fn local_time((y, m, d): (i32, i32, i32), (h, mi): (i32, i32)) -> Option<i64> {
    /// The C library's broken-down time (room for the extra fields some have).
    #[repr(C)]
    struct Tm {
        f: [i32; 9],
        more: [i64; 4],
    }
    extern "C" {
        #[cfg_attr(windows, link_name = "_mktime64")]
        fn mktime(t: *mut Tm) -> i64;
    }
    let mut t = Tm { f: [0, mi, h, d, m - 1, y - 1900, 0, 0, -1], more: [0; 4] };
    // SAFETY: `t` is at least as big as the C library's struct tm and laid out like it.
    let s = unsafe { mktime(&mut t) };
    (s > 0).then_some(s)
}

/// Seconds since 1970 as "2026-12-31T17:00:00Z".
fn utc(s: i64) -> String {
    let (days, r) = (s.div_euclid(86_400), s.rem_euclid(86_400));
    // Days to a date (counted from 1 March of year 0, 400 years at a time).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", r / 3600, r / 60 % 60, r % 60)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Details {
    pub fn tag_list(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in self.tags.split([',', '\n']).map(|t| t.trim().trim_start_matches('#').trim()).filter(|t| !t.is_empty()) {
            if !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
                out.push(t.to_string());
            }
        }
        out
    }

    /// As YouTube counts it: a comma between tags, quotes round one with a space.
    pub fn tags_len(&self) -> usize {
        let t = self.tag_list();
        t.iter().map(|t| t.chars().count() + if t.contains(' ') { 2 } else { 0 }).sum::<usize>() + t.len().saturating_sub(1)
    }

    fn publish_at(&self) -> Option<i64> {
        local_time(date(&self.date)?, clock(&self.time)?)
    }

    /// What must be put right before it can go (in the form's order).
    pub fn problems(&self) -> Vec<String> {
        let mut p = Vec::new();
        let angle = |s: &str| s.contains(['<', '>']);
        if self.title.trim().is_empty() {
            p.push("Give the video a title.".to_string());
        }
        if self.title.trim().chars().count() > MAX_TITLE {
            p.push(format!("The title is longer than {MAX_TITLE} characters."));
        }
        if self.description.len() > MAX_DESCRIPTION {
            p.push(format!("The description is too long ({} of {MAX_DESCRIPTION}).", self.description.len()));
        }
        if angle(&self.title) || angle(&self.description) || angle(&self.tags) {
            p.push("YouTube doesn't take < or > in the title, description or tags.".into());
        }
        if self.visibility == Visibility::Scheduled {
            match self.publish_at() {
                None => p.push("Give the date as 2026-12-31 and the time as 18:00.".into()),
                Some(t) if t < now() + 300 => p.push("The scheduled time has to be in the future.".into()),
                _ => {}
            }
        }
        if self.tags_len() > MAX_TAGS {
            p.push(format!("The tags are too long ({} of {MAX_TAGS} characters).", self.tags_len()));
        }
        if !self.recorded.trim().is_empty() && date(&self.recorded).is_none() {
            p.push("Give the recording date as 2026-12-31, or leave it empty.".into());
        }
        p
    }

    /// The details as they go when the user hasn't finished them: private.
    pub fn held_private(mut self) -> Details {
        self.visibility = Visibility::Private;
        self
    }

    /// Query string and JSON of the request that opens the upload.
    pub fn request(&self) -> (String, String) {
        let list = |v: &[String]| format!("[{}]", v.iter().map(|t| quoted(t)).collect::<Vec<_>>().join(","));
        let mut snippet = vec![format!("\"title\":{}", quoted(self.title.trim())), format!("\"description\":{}", quoted(self.description.trim())), format!("\"categoryId\":\"{}\"", self.category)];
        let tags = self.tag_list();
        if !tags.is_empty() {
            snippet.push(format!("\"tags\":{}", list(&tags)));
        }
        if !self.language.is_empty() {
            snippet.push(format!("\"defaultLanguage\":{}", quoted(self.language)));
        }
        if !self.audio_language.is_empty() {
            snippet.push(format!("\"defaultAudioLanguage\":{}", quoted(self.audio_language)));
        }
        let privacy = match self.visibility {
            Visibility::Public => "public",
            Visibility::Unlisted => "unlisted",
            _ => "private",
        };
        // (Always said: left out, YouTube makes a video public.)
        let mut status = vec![
            format!("\"privacyStatus\":\"{privacy}\""),
            format!("\"embeddable\":{}", self.embeddable),
            format!("\"publicStatsViewable\":{}", self.show_likes),
            format!("\"license\":\"{}\"", if self.creative_commons { "creativeCommon" } else { "youtube" }),
            format!("\"containsSyntheticMedia\":{}", self.synthetic),
        ];
        if let Some(k) = self.made_for_kids {
            status.push(format!("\"selfDeclaredMadeForKids\":{k}"));
        }
        if let Some(t) = self.publish_at().filter(|_| self.visibility == Visibility::Scheduled) {
            status.push(format!("\"publishAt\":\"{}\"", utc(t)));
        }
        let mut parts = vec!["snippet", "status"];
        let mut body = format!("{{\"snippet\":{{{}}},\"status\":{{{}}}", snippet.join(","), status.join(","));
        if self.paid_promotion {
            parts.push("paidProductPlacementDetails");
            body += ",\"paidProductPlacementDetails\":{\"hasPaidProductPlacement\":true}";
        }
        if let Some((y, m, d)) = date(&self.recorded) {
            parts.push("recordingDetails");
            body += &format!(",\"recordingDetails\":{{\"recordingDate\":\"{y:04}-{m:02}-{d:02}T00:00:00Z\"}}");
        }
        body.push('}');
        let notify = self.notify && matches!(self.visibility, Visibility::Public | Visibility::Scheduled);
        (format!("uploadType=resumable&part={}&notifySubscribers={notify}", parts.join(",")), body)
    }
}

/// What YouTube said went wrong, in plain words (its own words when unknown).
pub fn said(r: &Response) -> String {
    let j = Json::parse(&r.body);
    let reason = j.as_ref().and_then(|j| j.text("error.errors.0.reason")).unwrap_or("");
    match reason {
        "quotaExceeded" | "rateLimitExceeded" | "dailyLimitExceeded" => "Tiephoid's uploads to YouTube are used up for today (YouTube limits each program). Try again tomorrow, or upload the finished file on youtube.com.".into(),
        "uploadLimitExceeded" => "YouTube says this channel has uploaded as much as it may for now. Try again tomorrow.".into(),
        "youtubeSignupRequired" => "This Google account has no YouTube channel yet. Create one on youtube.com, then link again.".into(),
        "insufficientPermissions" | "forbidden" => "The link doesn't allow this. Unlink the channel and link it again.".into(),
        "invalidTitle" => "YouTube didn't accept the title.".into(),
        "invalidDescription" => "YouTube didn't accept the description.".into(),
        "invalidTags" => "YouTube didn't accept the tags.".into(),
        "invalidPublishAt" => "YouTube didn't accept the scheduled time.".into(),
        _ => match j.as_ref().and_then(|j| j.text("error.message")) {
            Some(m) => format!("YouTube said: {} ({})", super::clean_line(m, 160), r.status),
            None => format!("YouTube didn't accept it (answer {}).", r.status),
        },
    }
}

/// How an upload is doing (shared with the window).
#[derive(Default)]
pub struct Progress {
    pub sent: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    /// "Waiting for the connection..." and the like; empty while sending.
    pub note: Mutex<String>,
    pub result: Mutex<Option<Result<String, String>>>,
    /// When the first piece went.
    began: std::sync::OnceLock<std::time::Instant>,
}

impl Progress {
    fn say(&self, s: &str) {
        *self.note.lock().unwrap_or_else(|e| e.into_inner()) = s.into();
    }
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    /// Seconds since the first piece went.
    pub fn secs(&self) -> f64 {
        self.began.get().map_or(0.0, |t| t.elapsed().as_secs_f64())
    }
    pub fn fraction(&self) -> f32 {
        (self.sent.load(Ordering::Relaxed) as f64 / self.total.load(Ordering::Relaxed).max(1) as f64) as f32
    }
}

/// Uploads `file` in the background; the result is the video's id.
pub fn start(account: Arc<Account>, file: PathBuf, d: Details) -> Arc<Progress> {
    let p = Arc::new(Progress::default());
    let q = p.clone();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let key = |fresh| account.access(&https::send, fresh);
            upload(&https::send, &key, &file, &d, &q, &|s| {
                for _ in 0..s * 10 {
                    if q.stopped() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
        }));
        *q.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.unwrap_or_else(|_| Err("The upload stopped unexpectedly.".into())));
    });
    p
}

const HOST: &str = "www.googleapis.com";
/// The size of a piece (YouTube wants a multiple of 256 KB).
const PIECE: usize = 8 << 20;
const TRIES: u32 = 8;
const CANCELLED: &str = "Upload cancelled.";

/// Where the upload stands after an answer.
enum Now {
    At(u64),
    Done(String),
    /// Try again after a pause.
    Again,
    NewKey,
    Failed(String),
}

fn read_answer(r: Result<Response, String>, size: u64) -> Now {
    let Ok(r) = r else { return Now::Again };
    match r.status {
        200 | 201 => match Json::parse(&r.body).as_ref().and_then(|j| j.text("id")).filter(|i| video_id(i)) {
            Some(id) => Now::Done(id.into()),
            None => Now::Failed("The video was sent, but YouTube's answer couldn't be read. Look for it in YouTube Studio.".into()),
        },
        // "bytes=0-N": it has up to N. No header: nothing yet.
        308 => match r.header("Range") {
            None => Now::At(0),
            Some(v) => match v.rsplit('-').next().and_then(|n| n.trim().parse::<u64>().ok()).filter(|n| *n < size) {
                Some(n) => Now::At(n + 1),
                None => Now::Failed("YouTube's answer couldn't be read.".into()),
            },
        },
        401 => Now::NewKey,
        404 | 410 => Now::Failed("YouTube closed this upload. Start it again.".into()),
        429 | 500..=599 => Now::Again,
        _ => Now::Failed(said(&r)),
    }
}

/// A video id is letters, digits, - and _ (it goes into web addresses).
fn video_id(s: &str) -> bool {
    (6..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The page to look at or change an uploaded video.
pub fn studio_url(id: &str) -> Option<String> {
    video_id(id).then(|| format!("https://studio.youtube.com/video/{id}/edit"))
}

fn upload(net: Net, key: &dyn Fn(bool) -> Result<Secret, String>, file: &Path, d: &Details, p: &Progress, pause: &dyn Fn(u64)) -> Result<String, String> {
    let mut f = std::fs::File::open(file).map_err(|e| format!("The finished video can't be opened: {e}"))?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    if size == 0 {
        return Err("The finished video is empty.".into());
    }
    p.total.store(size, Ordering::Relaxed);
    let bearer = |k: &Secret| ("Authorization", format!("Bearer {}", k.reveal()));
    let mut k = key(false)?;
    // Open the upload: the details go first, the answer says where the file goes.
    let (query, body) = d.request();
    let path = format!("/upload/youtube/v3/videos?{query}");
    let (mut tries, mut renewed) = (0, false);
    let session = loop {
        if p.stopped() {
            return Err(CANCELLED.into());
        }
        let r = net(
            &Request {
                method: "POST",
                host: HOST,
                path: &path,
                headers: vec![bearer(&k), ("Content-Type", "application/json; charset=UTF-8".into()), ("X-Upload-Content-Length", size.to_string()), ("X-Upload-Content-Type", "video/mp4".into())],
                body: body.as_bytes(),
            },
            &mut |_| true,
        );
        match r {
            // (Only an address on the same server is taken: the key goes with every piece.)
            Ok(r) if r.status == 200 => match r.header("Location").and_then(|l| l.strip_prefix("https://www.googleapis.com")).filter(|l| l.starts_with("/upload/youtube/")) {
                Some(l) => break l.to_string(),
                None => return Err("YouTube's answer couldn't be read.".into()),
            },
            Ok(r) if r.status == 401 && !renewed => {
                renewed = true;
                k = key(true)?;
            }
            Ok(r) if r.status < 500 => return Err(said(&r)),
            other => {
                tries += 1;
                if tries > 3 {
                    return Err(other.map_or_else(|e| format!("The upload couldn't start: {e}"), |r| said(&r)));
                }
                p.say("Waiting for YouTube...");
                pause(1 << tries);
            }
        }
    };
    p.say("");
    let _ = p.began.set(std::time::Instant::now());
    let give_up = |k: &Secret| {
        // (Best effort: an unfinished upload never becomes a video anyway.)
        let _ = net(&Request { method: "DELETE", host: HOST, path: &session, headers: vec![bearer(k)], body: &[] }, &mut |_| true);
    };
    let mut buf = vec![0u8; PIECE.min(size as usize)];
    let mut at = 0u64;
    // Ask where it stands instead of sending (after trouble).
    let mut ask = false;
    let mut tries = 0;
    let mut renewed = false;
    loop {
        if p.stopped() {
            give_up(&k);
            return Err(CANCELLED.into());
        }
        p.sent.store(at, Ordering::Relaxed);
        let r = if ask || at >= size {
            net(&Request { method: "PUT", host: HOST, path: &session, headers: vec![bearer(&k), ("Content-Range", format!("bytes */{size}"))], body: &[] }, &mut |_| true)
        } else {
            let n = (size - at).min(PIECE as u64) as usize;
            let read = f.metadata().and_then(|m| if m.len() == size { f.seek(SeekFrom::Start(at)).and_then(|_| f.read_exact(&mut buf[..n])) } else { Err(std::io::Error::other("it changed")) });
            if read.is_err() {
                give_up(&k);
                return Err("The finished video was changed or removed during the upload.".into());
            }
            net(&Request { method: "PUT", host: HOST, path: &session, headers: vec![bearer(&k), ("Content-Type", "video/mp4".into()), ("Content-Range", format!("bytes {at}-{}/{size}", at + n as u64 - 1))], body: &buf[..n] }, &mut |done| {
                p.sent.store(at + done as u64, Ordering::Relaxed);
                !p.stopped()
            })
        };
        let was_asking = ask || at >= size;
        ask = false;
        match read_answer(r, size) {
            Now::Done(id) => {
                p.sent.store(size, Ordering::Relaxed);
                return Ok(id);
            }
            Now::At(n) => {
                if n > at {
                    (tries, renewed) = (0, false);
                    p.say("");
                } else if !was_asking || at >= size {
                    tries += 1; // (it took nothing of a whole piece)
                }
                at = n;
            }
            Now::NewKey if !renewed => {
                renewed = true;
                k = key(true)?;
                ask = true;
            }
            Now::NewKey => return Err("YouTube no longer accepts the link. Link the channel again.".into()),
            Now::Failed(e) => return Err(e),
            Now::Again => {
                if p.stopped() {
                    continue;
                }
                tries += 1;
                ask = true;
                p.say("The connection was lost; trying again...");
                pause((1 << tries.min(6)) as u64);
            }
        }
        if tries > TRIES {
            return Err("The upload didn't get through. Check the connection and try again.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn good() -> Details {
        Details { title: "My \"trip\"".into(), description: "One\ntwo".into(), ..Default::default() }
    }

    #[test]
    fn details_are_private_unless_said_otherwise() {
        let (q, b) = good().request();
        assert!(b.contains("\"privacyStatus\":\"private\"") && q.ends_with("notifySubscribers=false"), "{q} {b}");
        let j = Json::parse(b.as_bytes()).expect("valid JSON");
        assert_eq!(j.text("snippet.title"), Some("My \"trip\""));
        assert_eq!(j.text("snippet.description"), Some("One\ntwo"));
        assert_eq!(j.at("status.selfDeclaredMadeForKids"), None, "never answered for the user");
        let d = Details { visibility: Visibility::Public, made_for_kids: Some(false), paid_promotion: true, recorded: "2026-12-21".into(), tags: "#cat, Two words,CAT,,".into(), ..good() };
        let (q, b) = d.request();
        let j = Json::parse(b.as_bytes()).unwrap();
        assert_eq!((j.text("status.privacyStatus"), j.text("snippet.tags.1"), j.at("snippet.tags.2")), (Some("public"), Some("Two words"), None));
        assert_eq!(j.text("recordingDetails.recordingDate"), Some("2026-12-21T00:00:00Z"));
        assert!(q.contains("part=snippet,status,paidProductPlacementDetails,recordingDetails") && q.ends_with("=true"));
        assert_eq!(d.tags_len(), 3 + 1 + 11);
        let (q, b) = d.held_private().request();
        assert!(b.contains("\"privacyStatus\":\"private\"") && q.ends_with("=false"));
    }

    #[test]
    fn problems_are_found_before_anything_is_sent() {
        assert!(good().problems().is_empty());
        assert_eq!(Details::default().problems().len(), 1);
        let n = |d: Details| d.problems().len();
        assert_eq!(n(Details { title: "x".repeat(101), ..good() }), 1);
        assert_eq!(n(Details { title: "é".repeat(100), ..good() }), 0);
        assert_eq!(n(Details { description: "é".repeat(2501), ..good() }), 1);
        assert_eq!(n(Details { description: "a <b>".into(), ..good() }), 1);
        assert_eq!(n(Details { tags: "word,".to_string() + &"y".repeat(500), ..good() }), 1);
        let at = |d: &str, t: &str| n(Details { visibility: Visibility::Scheduled, date: d.into(), time: t.into(), ..good() });
        assert_eq!((at("2099-02-28", "18:00"), at("2099-02-29", "18:00"), at("2020-01-01", "18:00"), at("2099-01-01", "24:00"), at("", "")), (0, 1, 1, 1, 1));
        assert_eq!(n(Details { recorded: "yesterday".into(), ..good() }), 1);
    }

    #[test]
    fn times_go_out_in_utc() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(4_102_444_799), "2099-12-31T23:59:59Z");
        // Half a year apart, whatever this PC's summer time does: within an hour or two.
        let (a, b) = (local_time((2027, 1, 1), (12, 0)).unwrap(), local_time((2027, 7, 1), (12, 0)).unwrap());
        assert!((b - a - 181 * 86_400).abs() <= 7200);
        assert!((a - 1_798_804_800).abs() <= 14 * 3600, "noon on 1 January 2027 somewhere on Earth: {a}");
    }

    /// A pretend YouTube that takes the file in pieces.
    struct Server {
        got: RefCell<Vec<u8>>,
        calls: Cell<usize>,
        /// Call number -> what goes wrong.
        trouble: fn(usize) -> Option<Result<u16, String>>,
        location: &'static str,
    }

    fn run(s: &Server, file: &Path, p: &Progress) -> Result<String, String> {
        let net = |r: &Request, sent: &mut dyn FnMut(usize) -> bool| -> Result<Response, String> {
            let n = s.calls.get();
            s.calls.set(n + 1);
            let mut a = Response { status: 200, ..Default::default() };
            let range = r.headers.iter().find(|h| h.0 == "Content-Range").map(|h| h.1.clone());
            let bad = (s.trouble)(n);
            if r.method == "POST" {
                a.headers.push(("Location".into(), s.location.into()));
            } else if let Some((span, size)) = range.as_deref().and_then(|v| v.strip_prefix("bytes ")).and_then(|v| v.split_once('/')) {
                let mut got = s.got.borrow_mut();
                if let Some((from, _)) = span.split_once('-') {
                    assert_eq!(from.parse::<usize>().unwrap(), got.len(), "carries on where the server is");
                    // (Trouble: half the piece arrived before it.)
                    let take = if bad.is_some() { (r.body.len() / 2) & !0xFFFF } else { r.body.len() };
                    got.extend_from_slice(&r.body[..take]);
                    if !sent(take) {
                        return Err("cancelled".into());
                    }
                }
                if got.len() == size.parse::<usize>().unwrap() {
                    a.body = br#"{"id":"abcDEF_-123"}"#.to_vec();
                } else {
                    a.status = 308;
                    if !got.is_empty() {
                        a.headers.push(("Range".into(), format!("bytes=0-{}", got.len() - 1)));
                    }
                }
            }
            match bad {
                Some(Ok(status)) => Ok(Response { status, ..Default::default() }),
                Some(Err(e)) => Err(e),
                None => Ok(a),
            }
        };
        upload(&net, &|_| Ok(Secret::new("K")), file, &good(), p, &|_| {})
    }

    #[test]
    fn uploads_whole_files_through_lost_connections() {
        let file = std::env::temp_dir().join(format!("tie-up-{}.mp4", std::process::id()));
        let data: Vec<u8> = (0..PIECE * 2 + 12_345).map(|i| (i * 7 + i / 999) as u8).collect();
        std::fs::write(&file, &data).unwrap();
        let ok = "https://www.googleapis.com/upload/youtube/v3/videos?upload_id=1";
        let server = |trouble, location| Server { got: Default::default(), calls: Default::default(), trouble, location };
        let mut results = Vec::new();
        for trouble in [
            (|_| None) as fn(usize) -> Option<Result<u16, String>>,
            |n| (n == 2).then(|| Err("lost".into())),
            |n| (n == 1 || n == 3 || n == 4).then_some(Ok(503)),
            |n| (n == 2).then_some(Ok(401)),
        ] {
            let s = server(trouble, ok);
            let p = Progress::default();
            results.push((run(&s, &file, &p), *s.got.borrow() == data, p.fraction()));
        }
        let elsewhere = run(&server(|_| None, "https://evil.example/upload/youtube/"), &file, &Progress::default());
        let never = run(&server(|n| (n > 0).then(|| Err("lost".into())), ok), &file, &Progress::default());
        let refused = run(&server(|n| (n == 1).then_some(Ok(403)), ok), &file, &Progress::default());
        let p = Progress::default();
        p.cancel.store(true, Ordering::Relaxed);
        let cancelled = run(&server(|_| None, ok), &file, &p);
        let _ = std::fs::remove_file(&file);
        for (r, same, frac) in results {
            assert_eq!((r.as_deref(), same, frac), (Ok("abcDEF_-123"), true, 1.0));
        }
        assert!(elsewhere.is_err(), "an address elsewhere is never used");
        assert!(never.unwrap_err().contains("didn't get through"), "it gives up in the end");
        assert!(refused.is_err());
        assert_eq!(cancelled.unwrap_err(), CANCELLED);
    }

    #[test]
    fn only_real_video_ids_become_links() {
        assert!(studio_url("abcDEF_-123").is_some());
        assert!(studio_url("a/../b?x=").is_none() && studio_url("").is_none());
    }
}
