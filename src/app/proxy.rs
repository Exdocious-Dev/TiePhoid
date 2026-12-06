//! Proxies: small edit copies of a video (360 lines tall, same frame rate,
//! same times), made in the background and used by the preview and
//! scrubbing when they exist. Exports always read the original file.
//!
//! With a hardware H.264 encoder the proxy is a small MP4; otherwise
//! Tiephoid's own .tiepx (one JPEG per frame, our own encoder). Proxies live in
//! the settings folder under "proxies", named from the file's path, size and
//! date, so a changed file gets a new one. Made only when asked (SSD wear).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// Proxy height in lines (narrower sources keep their own).
pub const HEIGHT: usize = 360;

/// The proxy height in use (the preview quality picked; HEIGHT by default).
static HEIGHT_NOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(HEIGHT);

pub fn height() -> usize {
    HEIGHT_NOW.load(Ordering::Relaxed)
}

/// Proxies made and looked for from now on are `h` lines tall.
pub fn set_height(h: usize) {
    HEIGHT_NOW.store(h.max(2), Ordering::Relaxed);
}

/// Preview sizes to offer below a source `h` lines tall (never larger).
pub fn sizes_below(h: usize) -> Vec<usize> {
    [1440, 1080, 720, 540, 360].into_iter().filter(|&p| p < h).collect()
}

pub fn dir() -> Option<PathBuf> {
    super::prefs::config_dir().map(|d| d.join("proxies"))
}

/// The name a proxy of `path` (its video stream `stream`) has, without the
/// extension: from the path, size and modification time. `proxy_h` is the
/// proxy height this name is for (360-line proxies keep their usual names).
fn stem_at(path: &Path, stream: usize, proxy_h: usize) -> Option<String> {
    let md = std::fs::metadata(path).ok()?;
    let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    // FNV-1a over the identifying parts.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().to_lowercase().bytes().chain(md.len().to_le_bytes()).chain(mtime.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    let name = path.file_stem().map(|s| s.to_string_lossy().chars().filter(|c| c.is_alphanumeric()).take(24).collect::<String>()).unwrap_or_default();
    let size = if proxy_h == HEIGHT { String::new() } else { format!("-h{proxy_h}") };
    Some(format!("{name}-{h:016x}{size}-s{stream}"))
}

/// A finished proxy of `path` at the current preview height: (proxy file, source stream).
pub fn find(path: &Path) -> Option<(PathBuf, usize)> {
    find_at(path, height())
}

/// A finished proxy of `path` made at `proxy_h` lines.
pub fn find_at(path: &Path, proxy_h: usize) -> Option<(PathBuf, usize)> {
    let d = dir()?;
    if !d.is_dir() {
        return None;
    }
    let info = crate::media::probe(path).ok()?;
    let st = info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Video)?.index;
    let s = stem_at(path, st, proxy_h)?;
    for ext in ["mp4", "tiepx"] {
        let p = d.join(format!("{s}.{ext}"));
        if p.is_file() {
            return Some((p, st));
        }
    }
    None
}

/// Every common proxy height that already exists on disk for `path` (tallest first).
/// One probe for the video stream; then only file-existence checks (no re-probe).
pub fn heights_present(path: &Path) -> Vec<usize> {
    let Some(d) = dir() else { return Vec::new() };
    if !d.is_dir() {
        return Vec::new();
    }
    let Ok(info) = crate::media::probe(path) else { return Vec::new() };
    let Some(st) = info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Video) else { return Vec::new() };
    let mut out = Vec::new();
    for &h in &[1440usize, 1080, 720, 540, 360] {
        let Some(s) = stem_at(path, st.index, h) else { continue };
        if ["mp4", "tiepx"].iter().any(|ext| d.join(format!("{s}.{ext}")).is_file()) {
            out.push(h);
        }
    }
    out
}

/// Deletes the proxy of `path` (if any). True when one was removed.
pub fn delete(path: &Path) -> bool {
    match find(path) {
        Some((p, _)) => std::fs::remove_file(p).is_ok(),
        None => false,
    }
}

/// Every proxy on this PC: (count, bytes).
pub fn usage() -> (usize, u64) {
    let Some(d) = dir() else { return (0, 0) };
    let Ok(rd) = std::fs::read_dir(d) else { return (0, 0) };
    rd.flatten().filter_map(|e| e.metadata().ok().filter(|m| m.is_file())).fold((0, 0), |(n, b), m| (n + 1, b + m.len()))
}

/// Deletes every proxy (unfinished ones too).
pub fn delete_all() -> usize {
    let Some(d) = dir() else { return 0 };
    let Ok(rd) = std::fs::read_dir(d) else { return 0 };
    rd.flatten().filter(|e| std::fs::remove_file(e.path()).is_ok()).count()
}

/// The proxy size for a w x h picture at the current preview height (fewer
/// lines if the source has fewer), width in proportion, both even.
pub fn size_for(w: usize, h: usize) -> (usize, usize) {
    size_for_height(w, h, height())
}

/// Like [`size_for`], but for an explicit proxy height (a job locks this in).
pub fn size_for_height(w: usize, h: usize, proxy_h: usize) -> (usize, usize) {
    let ph = h.clamp(2, proxy_h.max(2)) & !1;
    let pw = ((w * ph + h / 2) / h.max(1)).max(2) & !1;
    (pw, ph)
}

/// A proxy being made.
pub struct Job {
    pub media: u64,
    pub name: String,
    /// Proxy height this job was started for (ignore the file if the preview size moved on).
    pub height: usize,
    /// Thousandths done.
    pub progress: Arc<AtomicU32>,
    pub cancel: Arc<AtomicBool>,
    pub result: Arc<Mutex<Option<Result<PathBuf, String>>>>,
}

impl Job {
    /// A job that never finishes, `f` done (usability checks).
    #[cfg(test)]
    pub fn fake(media: u64, f: f32) -> Job {
        Job {
            media,
            name: "test".into(),
            height: HEIGHT,
            progress: Arc::new(AtomicU32::new((f * 1000.0) as u32)),
            cancel: Arc::new(AtomicBool::new(false)),
            result: Arc::new(Mutex::new(None)),
        }
    }

    pub fn fraction(&self) -> f32 {
        self.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }
    pub fn finished(&self) -> Option<Result<PathBuf, String>> {
        self.result.lock().ok()?.take()
    }
}

/// Starts making a proxy of `path`'s video stream `stream` (`dur` seconds)
/// on its own thread at `proxy_h` lines. `hw`: use the graphics card's H.264
/// encoder when there is one. The height is locked for the file name and size
/// so a later preview-quality change cannot rename a job mid-encode.
pub fn start_at(media: u64, path: PathBuf, stream: usize, codec: crate::media::Codec, dur: f64, hw: bool, proxy_h: usize) -> Job {
    let proxy_h = proxy_h.max(2);
    let job = Job {
        media,
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        height: proxy_h,
        progress: Arc::new(AtomicU32::new(0)),
        cancel: Arc::new(AtomicBool::new(false)),
        result: Arc::new(Mutex::new(None)),
    };
    let (progress, cancel, result) = (job.progress.clone(), job.cancel.clone(), job.result.clone());
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(&path, stream, codec, dur, hw, proxy_h, &progress, &cancel)))
            .unwrap_or_else(|_| Err("making the proxy crashed".into()));
        if let Ok(mut g) = result.lock() {
            *g = Some(r);
        }
    });
    job
}

/// Where a frame of the proxy goes.
enum Out {
    Hw(crate::platform::hwenc::Mp4Writer),
    Own(crate::media::tiepx::Writer),
}

fn make(path: &Path, stream: usize, codec: crate::media::Codec, dur: f64, hw: bool, proxy_h: usize, progress: &AtomicU32, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let d = dir().ok_or("no settings folder")?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let info = crate::media::probe(path).map_err(|e| e.to_string())?;
    let st = info.streams.get(stream).ok_or("no video stream")?;
    let (pw, ph) = size_for_height(st.width as usize, st.height as usize, proxy_h);
    let fps = if st.fps > 1.0 { st.fps.min(60.0) } else { 30.0 };
    let s = stem_at(path, stream, proxy_h).ok_or("cannot read the file")?;
    let mut reader = super::export::FrameReader::open(path, stream, codec)?;
    // The graphics card's encoder (small files), else Tiephoid's own format.
    let mut out = None;
    let mut part = d.join(format!("{s}.part.mp4"));
    let mut fin = d.join(format!("{s}.mp4"));
    if hw && crate::platform::hwenc::VideoCodec::H264.available() {
        let es = crate::platform::hwenc::EncodeSettings {
            width: pw,
            height: ph,
            fps_num: (fps * 1000.0).round() as u32,
            fps_den: 1000,
            video_bitrate: 1_000_000,
            audio_bitrate: 96_000,
            audio: false,
            codec: crate::platform::hwenc::VideoCodec::H264,
            own_encoder: false,
            sound_names: Vec::new(),
        };
        if let Ok(w) = crate::platform::hwenc::Mp4Writer::create(&part, &es) {
            out = Some(Out::Hw(w));
        }
    }
    if out.is_none() {
        part = d.join(format!("{s}.part.tiepx"));
        fin = d.join(format!("{s}.tiepx"));
        out = Some(Out::Own(crate::media::tiepx::Writer::create(&part, pw, ph, fps).map_err(|e| e.to_string())?));
    }
    let mut out = out.ok_or("no proxy writer")?;
    let mut buf = vec![0u8; pw * ph * 3 / 2];
    let mut n: u64 = 0;
    let res: Result<(), String> = (|| {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let t = n as f64 / fps;
            // The source picture showing at t (None past the end).
            let Some(f) = reader.frame_at(t)? else { break };
            super::export::draw_fit_pub(f, &mut buf, pw, ph);
            match &mut out {
                Out::Hw(w) => w.video(&buf, n)?,
                Out::Own(w) => {
                    let (y, rest) = buf.split_at(pw * ph);
                    let (u, v) = rest.split_at(pw * ph / 4);
                    let jpg = crate::media::jpeg_enc::encode_i420(y, u, v, pw, ph, 50);
                    w.frame(&jpg, t).map_err(|e| e.to_string())?;
                }
            }
            n += 1;
            if dur > 0.0 {
                progress.store(((t / dur).clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
            }
            if t > dur + 1.0 && dur > 0.0 {
                break;
            }
        }
        Ok(())
    })();
    let done = match out {
        Out::Hw(w) => res.and_then(|_| w.finish()),
        Out::Own(w) => res.and_then(|_| w.finish().map_err(|e| e.to_string())),
    };
    match done {
        Ok(()) if n > 0 => {
            std::fs::rename(&part, &fin).map_err(|e| e.to_string())?;
            progress.store(1000, Ordering::Relaxed);
            Ok(fin)
        }
        Ok(()) => {
            let _ = std::fs::remove_file(&part);
            Err("no pictures in the video".into())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A proxy in Tiephoid's own format is served to the preview instead of
    /// the file, at its own size; with proxies off, the file again.
    #[test]
    fn the_preview_uses_a_proxy_when_there_is_one() {
        use crate::app::video::{FrameState, VideoCache};
        let d = std::env::temp_dir().join(format!("tie-proxy-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("p.tiepx");
        let (w, h) = (64usize, 36usize);
        let mut wr = crate::media::tiepx::Writer::create(&p, w, h, 10.0).unwrap();
        for n in 0..10 {
            let y = vec![(n * 20) as u8; w * h];
            let c = vec![128u8; w * h / 4];
            wr.frame(&crate::media::jpeg_enc::encode_i420(&y, &c, &c, w, h, 80), n as f64 / 10.0).unwrap();
        }
        wr.finish().unwrap();
        let mut v = VideoCache::default();
        let original = d.join("does-not-exist.mp4");
        v.set_proxy(7, Some((p.clone(), 1)));
        let mut got = None;
        for _ in 0..400 {
            v.poll();
            if let FrameState::Ready(f) = v.frame_at(7, 1, &original, 0.55) {
                got = Some(f);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let f = got.expect("a frame from the proxy");
        assert_eq!((f.frame.width, f.frame.height), (w, h));
        // Frame 5 (t 0.5 to 0.6): brightness 100.
        let y0 = f.frame.planes[0].data[0];
        assert!((y0 as i32 - 100).abs() <= 3, "the frame showing at 0.55 s: {y0}");
        // Another stream of the file, or proxies off: not the proxy.
        v.use_proxies = false;
        assert!(!matches!(v.frame_at(7, 1, &original, 0.55), FrameState::Ready(_)), "the (missing) original is asked for");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn proxy_sizes() {
        assert_eq!(size_for(1920, 1080), (640, 360));
        assert_eq!(size_for(1080, 1920), (202, 360));
        assert_eq!(size_for(320, 240), (320, 240));
    }

    /// Making real proxies: TIEPHOID_PROXY_FILE=<video> cargo test --release
    /// real_proxies -- --nocapture (both kinds; times and sizes printed).
    #[test]
    fn real_proxies() {
        let Ok(f) = std::env::var("TIEPHOID_PROXY_FILE") else { return };
        let path = PathBuf::from(f);
        let info = crate::media::probe(&path).unwrap();
        let st = info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Video).unwrap();
        for hw in [true, false] {
            let _ = delete(&path);
            let t0 = std::time::Instant::now();
            let (prog, cancel) = (AtomicU32::new(0), AtomicBool::new(false));
            let out = make(&path, st.index, st.codec, info.duration, hw, height(), &prog, &cancel).unwrap();
            let size = std::fs::metadata(&out).unwrap().len();
            println!("{}: {:.1} s for {:.1} s of video, {:.1} MB ({:.2} MB a minute)", out.display(), t0.elapsed().as_secs_f64(), info.duration, size as f64 / 1e6, size as f64 / 1e6 / (info.duration / 60.0));
            let idx = crate::media::video::build_key_index(&out, 0).unwrap();
            assert!((idx.width, idx.height) == size_for(st.width as usize, st.height as usize));
            let fr = crate::media::video::decode_key(&idx, idx.times.len() / 2).unwrap();
            assert_eq!(fr.frame.width, idx.width);
            assert_eq!(find(&path).map(|x| x.0), Some(out.clone()));
        }
        let _ = delete(&path);
    }
}

#[cfg(test)]
mod size_tests {
    /// Preview sizes offered are only ever smaller than the source.
    #[test]
    fn only_smaller_sizes_are_offered() {
        assert_eq!(super::sizes_below(1080), vec![720, 540, 360]);
        assert_eq!(super::sizes_below(2160), vec![1440, 1080, 720, 540, 360]);
        assert_eq!(super::sizes_below(480), vec![360]);
        assert!(super::sizes_below(360).is_empty());
    }

    #[test]
    fn heights_present_empty_without_proxy_dir_files() {
        let p = std::env::temp_dir().join(format!("tie-no-proxy-{}", std::process::id()));
        let _ = std::fs::write(&p, b"not a video");
        assert!(super::heights_present(&p).is_empty());
        let _ = std::fs::remove_file(&p);
    }
}
