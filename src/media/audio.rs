//! Audio for one stream: timeline-aligned stereo samples (frame 0 is
//! presentation time 0 of the file) plus a peak overview for waveforms.
//!
//! Long recordings are not kept decoded: the compressed AAC packets are read
//! from the file when needed (or stay in memory, where the container doesn't
//! say where each is), and are decoded on demand in chunks of
//! CHUNK packets, with a small cache. AAC-LC frames only depend on the frame
//! before them (the MDCT overlap), so a chunk decodes from one packet earlier
//! and drops that packet's output. The overview (peaks) is built once, split
//! across all CPU cores, and kept on disk with the packets' places
//! (scancache): opening the file again reads none of it.

use super::aac::AacDecoder;
use super::{err, AudioSpecificConfig, Codec, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// Frames (per channel) summarised by one waveform peak.
pub const PEAK_BLOCK: usize = 256;
/// AAC packets per decoded chunk (1024 frames each: ~1.4 s at 48 kHz).
const CHUNK: usize = 64;
/// Decoded chunks kept per stream.
const CACHE_CHUNKS: usize = 24;

pub struct Pcm {
    pub rate: u32,
    /// Max |sample| (0..=255) per PEAK_BLOCK frames, both channels combined.
    pub peaks: Vec<u8>,
    frames: usize,
    store: Store,
}

enum Store {
    /// Fully decoded interleaved stereo (short streams / resampled audio).
    Memory(Vec<i16>),
    /// Compressed packets, decoded on demand.
    Packets(Packets),
}

struct Packets {
    asc: AudioSpecificConfig,
    bytes: Bytes,
    /// Output frame of each packet's first sample (contiguous placement).
    starts: Vec<i64>,
    cache: Mutex<Cache>,
}

/// Where the packets' bytes are.
enum Bytes {
    /// In memory: packet k is data[offsets[k]..offsets[k + 1]].
    Memory { data: Vec<u8>, offsets: Vec<usize> },
    /// In the file: packet k is `spots[k]` (place, length), read when needed.
    File { path: std::path::PathBuf, spots: Vec<(u64, u32)>, file: Mutex<Option<std::fs::File>> },
}

#[derive(Default)]
struct Cache {
    chunks: HashMap<usize, Arc<Vec<i16>>>,
    order: Vec<usize>,
}

impl Pcm {
    /// Decoded interleaved stereo samples as they are (tests, generated audio).
    pub fn from_samples(rate: u32, d: Vec<i16>) -> Pcm {
        let peaks = peaks_of(&d);
        Pcm { rate, peaks, frames: d.len() / 2, store: Store::Memory(d) }
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    /// Its packets are read from the file when needed (not held in memory).
    #[cfg(test)]
    pub fn reads_from_file(&self) -> bool {
        matches!(&self.store, Store::Packets(p) if matches!(p.bytes, Bytes::File { .. }))
    }

    pub fn duration(&self) -> f64 {
        self.frames as f64 / self.rate as f64
    }

    /// Fill `out` (interleaved stereo) with frames starting at `from`;
    /// silence outside the stream.
    pub fn read(&self, from: i64, out: &mut [i16]) {
        let n = out.len() / 2;
        match &self.store {
            Store::Memory(d) => {
                for i in 0..n {
                    let f = from + i as i64;
                    let (l, r) = if f >= 0 && (f as usize) < self.frames { (d[f as usize * 2], d[f as usize * 2 + 1]) } else { (0, 0) };
                    out[i * 2] = l;
                    out[i * 2 + 1] = r;
                }
            }
            Store::Packets(p) => {
                out.iter_mut().for_each(|v| *v = 0);
                let mut i = 0;
                while i < n {
                    let f = from + i as i64;
                    if f < 0 {
                        i += (-f).min((n - i) as i64) as usize;
                        continue;
                    }
                    // Packet holding frame f, then its chunk.
                    let k = p.starts.partition_point(|s| *s <= f);
                    if k == 0 {
                        // before the first packet: silence up to it
                        let gap = (p.starts.first().copied().unwrap_or(i64::MAX) - f).max(1);
                        i += gap.min((n - i) as i64) as usize;
                        continue;
                    }
                    let c = (k - 1) / CHUNK;
                    let first = c * CHUNK;
                    if first >= p.starts.len() {
                        break;
                    }
                    let samples = p.chunk(c);
                    let c0 = p.starts[first];
                    let avail = samples.len() as i64 / 2 - (f - c0);
                    if avail <= 0 {
                        // past the end of this chunk (gap): skip a frame
                        i += 1;
                        continue;
                    }
                    let take = (avail as usize).min(n - i);
                    let s0 = ((f - c0) * 2) as usize;
                    out[i * 2..(i + take) * 2].copy_from_slice(&samples[s0..s0 + take * 2]);
                    i += take;
                }
            }
        }
    }
}

impl Packets {
    /// Packet k (empty where it can't be read: decoded as silence).
    fn packet(&self, k: usize) -> std::borrow::Cow<'_, [u8]> {
        match &self.bytes {
            Bytes::Memory { data, offsets } => std::borrow::Cow::Borrowed(&data[offsets[k]..offsets[k + 1]]),
            Bytes::File { path, spots, file } => {
                use std::io::{Read, Seek, SeekFrom};
                let (o, l) = spots[k];
                let mut f = file.lock().unwrap_or_else(|p| p.into_inner());
                if f.is_none() {
                    *f = std::fs::File::open(path).ok();
                }
                let mut b = vec![0u8; l as usize];
                let ok = f.as_mut().is_some_and(|f| f.seek(SeekFrom::Start(o)).is_ok() && f.read_exact(&mut b).is_ok());
                std::borrow::Cow::Owned(if ok { b } else { Vec::new() })
            }
        }
    }

    /// Decoded chunk `c` (interleaved stereo i16), from the cache if there.
    fn chunk(&self, c: usize) -> Arc<Vec<i16>> {
        if let Some(v) = self.cache.lock().unwrap_or_else(|p| p.into_inner()).chunks.get(&c) {
            return v.clone();
        }
        let first = c * CHUNK;
        let last = ((c + 1) * CHUNK).min(self.starts.len());
        let v = Arc::new(decode_range(self, first, last, |_, l, r| (l, r)).1);
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.chunks.insert(c, v.clone());
        cache.order.retain(|x| *x != c);
        cache.order.push(c);
        while cache.order.len() > CACHE_CHUNKS {
            let old = cache.order.remove(0);
            cache.chunks.remove(&old);
        }
        v
    }
}

fn to_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// Decode packets [first, last) (priming with the packet before `first`).
/// Returns the frame position of `first` and its samples as interleaved
/// stereo i16; `each` sees every output frame (frame index, l, r).
fn decode_range(p: &Packets, first: usize, last: usize, mut each: impl FnMut(i64, i16, i16) -> (i16, i16)) -> (i64, Vec<i16>) {
    let start = p.starts[first];
    let mut out = Vec::with_capacity((last - first) * 1024 * 2);
    let Ok(mut dec) = AacDecoder::new(&p.asc) else { return (start, out) };
    let ch = dec.channels.max(1);
    let mut frame = Vec::with_capacity(1024 * ch);
    if first > 0 {
        let _ = dec.decode(&p.packet(first - 1), &mut frame); // priming only: its output is dropped anyway
    }
    for k in first..last {
        frame.clear();
        if dec.decode(&p.packet(k), &mut frame).is_err() {
            frame.clear();
            frame.resize(1024 * ch, 0.0); // a corrupt frame becomes silence
        }
        // Keep the contiguous layout: packet k starts at starts[k].
        let at = p.starts[k] - start;
        let need = (at as usize + frame.len() / ch) * 2;
        if out.len() < at as usize * 2 {
            out.resize(at as usize * 2, 0);
        }
        out.truncate(at as usize * 2);
        out.reserve(need.saturating_sub(out.len()));
        for i in 0..frame.len() / ch {
            let (l, r) = downmix(&frame[i * ch..i * ch + ch]);
            let (l, r) = each(p.starts[k] + i as i64, to_i16(l), to_i16(r));
            out.push(l);
            out.push(r);
        }
    }
    (start, out)
}

/// Read an audio stream: compressed packets kept in memory plus the
/// waveform overview (decoded once, in parallel). `progress` receives
/// 0..=1000; `cancel` aborts early. Streams not at `out_rate` are decoded
/// fully and resampled.
pub fn decode_stream(path: &Path, stream: usize, out_rate: u32, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Pcm> {
    decode_streams(path, &[stream], out_rate, &[progress], cancel).pop().unwrap_or_else(|| err("no such stream"))
}

/// One audio stream being gathered from the file.
struct Gather {
    stream: usize,
    asc: AudioSpecificConfig,
    rate: u32,
    frame_len: i64,
    data: Vec<u8>,
    offsets: Vec<usize>,
    starts: Vec<i64>,
    next_pos: Option<i64>,
    /// Where each packet is in the file, while every one says.
    spots: Option<Vec<(u64, u32)>>,
}

/// Decode several audio streams of one file, reading the file only once
/// (interleaved files hold every stream's packets side by side; reading it
/// per stream would read all of it again for each). Results are in the
/// order of `streams`; `progress[i]` goes 0..=1000 for stream i.
pub fn decode_streams(path: &Path, streams: &[usize], out_rate: u32, progress: &[&AtomicU32], cancel: &AtomicBool) -> Vec<Result<Pcm>> {
    let mut dmx = match super::open(path) {
        Ok(d) => d,
        // Not a video container: an audio file (WAV, MP3, FLAC, ...) - one stream.
        Err(e) => {
            let audio_file = super::is_audio_file(path) || super::audiofile::probe(path).is_ok();
            return streams
                .iter()
                .enumerate()
                .map(|(i, _)| if audio_file && i == 0 { decode_file(path, out_rate, progress[0]) } else { Err(super::MediaError(e.0.clone())) })
                .collect();
        }
    };
    let info = dmx.info().clone();
    let duration = info.duration.max(0.001);
    let mut results: Vec<Option<Result<Pcm>>> = streams.iter().map(|_| None).collect();
    let mut gathers: Vec<(usize, Gather)> = Vec::new();
    for (i, &stream) in streams.iter().enumerate() {
        let st = match info.streams.get(stream) {
            Some(s) => s,
            None => {
                results[i] = Some(err("no such stream"));
                continue;
            }
        };
        if st.codec == Codec::Mp3 {
            // MPEG Layer III: Tiephoid's own decoder on the stream's packets
            // (Layer II and the like fall through to Windows').
            if let Some(p) = own_mp3(path, stream, out_rate, progress[i]) {
                results[i] = Some(Ok(p));
                continue;
            }
        }
        if st.codec == Codec::Pcm && st.codec_tag.starts_with("lpcm") {
            // LPCM from a transport stream (16-bit samples by then): no decoding needed.
            if let Some(p) = own_lpcm(path, stream, st.sample_rate, st.channels, out_rate, progress[i]) {
                results[i] = Some(Ok(p));
                continue;
            }
        }
        if st.codec == Codec::Ac3 || st.codec == Codec::Eac3 {
            // AC-3 and E-AC-3 (camera files, broadcasts, DVDs, streaming downloads): Tiephoid's own decoder.
            match own_ac3(path, stream, out_rate, progress[i]) {
                Ok(p) => {
                    results[i] = Some(Ok(p));
                    continue;
                }
                // Enhanced coupling: Windows' decoder if it can, else the notice for the user.
                Err(e) if e == super::ac3::ENHANCED_COUPLING => {
                    let nth = info.streams.iter().filter(|s| s.kind == super::StreamKind::Audio && s.index < stream).count();
                    results[i] = Some(decode_with_os(path, nth, st.codec, out_rate, progress[i]).map_err(|_| super::MediaError(e)));
                    continue;
                }
                Err(_) => {}
            }
        }
        if st.codec == Codec::Opus {
            // Opus (WebM / MKV / MP4): Tiephoid's own decoder.
            if let Some(p) = own_opus(path, stream, &st.extradata, out_rate, progress[i]) {
                results[i] = Some(Ok(p));
                continue;
            }
        }
        if st.codec == Codec::Vorbis {
            // Vorbis (WebM / MKV): Tiephoid's own decoder (floor 0 streams fall through to Windows').
            if let Some(p) = own_vorbis(path, stream, &st.extradata, out_rate, progress[i]) {
                results[i] = Some(Ok(p));
                continue;
            }
        }
        if st.codec != Codec::Aac {
            // No decoder of our own: Windows' (it reads the file itself).
            let nth = info.streams.iter().filter(|s| s.kind == super::StreamKind::Audio && s.index < stream).count();
            results[i] = Some(decode_with_os(path, nth, st.codec, out_rate, progress[i]));
            continue;
        }
        let Some(asc) = st.aac.clone() else {
            results[i] = Some(err("missing AAC config"));
            continue;
        };
        match AacDecoder::new(&asc) {
            Ok(dec) => {
                let frame_len = asc.frame_length.max(1) as i64;
                // Read before (and the file unchanged): its overview and where its packets are.
                if dec.sample_rate == out_rate {
                    if let Some(p) = super::scancache::load(path, &format!("aac{stream}")).and_then(|b| read_kept(&b, path, &asc, out_rate)) {
                        progress[i].store(1000, Ordering::Relaxed);
                        results[i] = Some(Ok(p));
                        continue;
                    }
                }
                gathers.push((i, Gather { stream, rate: dec.sample_rate, asc, frame_len, data: Vec::new(), offsets: vec![0], starts: Vec::new(), next_pos: None, spots: Some(Vec::new()) }));
            }
            Err(e) => results[i] = Some(Err(e)),
        }
    }

    // 1. Demux once: keep each stream's packets, placed contiguously from its first timestamp.
    //    The video's key frames are noted on the way (and kept), so showing
    //    the picture need not read the file again.
    let mut keys: Vec<(usize, Vec<f64>, Vec<(u64, u32)>)> = Vec::new();
    let mut reading = None;
    if !gathers.is_empty() && !super::tiepx::is_proxy(path) {
        keys = info.streams.iter().filter(|s| s.kind == super::StreamKind::Video && super::scancache::load(path, &format!("keys{}", s.index)).is_none()).map(|s| (s.index, Vec::new(), Vec::new())).collect();
        if !keys.is_empty() {
            reading = Some(super::scancache::reading(path));
        }
    }
    if !gathers.is_empty() {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return streams.iter().map(|_| err("cancelled")).collect();
            }
            let p = match dmx.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => break,
                Err(e) => {
                    for (i, _) in &gathers {
                        results[*i] = Some(Err(super::MediaError(e.0.clone())));
                    }
                    gathers.clear();
                    break;
                }
            };
            if p.key {
                if let Some(k) = keys.iter_mut().find(|k| k.0 == p.stream) {
                    match p.pos {
                        Some(o) if !p.data.is_empty() => {
                            k.1.push(p.pts.max(0.0));
                            k.2.push((o, p.data.len() as u32));
                        }
                        // Not every place known: the picture's own pass finds them.
                        _ => keys.retain(|k| k.0 != p.stream),
                    }
                }
            }
            let Some((i, g)) = gathers.iter_mut().find(|(_, g)| g.stream == p.stream) else { continue };
            let pos = *g.next_pos.get_or_insert((p.pts * g.rate as f64).round() as i64);
            g.next_pos = Some(pos + g.frame_len);
            g.starts.push(pos);
            match (p.pos, g.spots.as_mut()) {
                (Some(o), Some(s)) if !p.data.is_empty() => s.push((o, p.data.len() as u32)),
                _ => g.spots = None,
            }
            g.data.extend_from_slice(&p.data);
            g.offsets.push(g.data.len());
            progress[*i].store(((p.pts / duration).clamp(0.0, 1.0) * 500.0) as u32, Ordering::Relaxed);
        }
    }
    drop(dmx);
    if !gathers.is_empty() {
        for (stream, times, offsets) in &keys {
            if !times.is_empty() {
                super::scancache::store(path, &format!("keys{stream}"), &super::video::keys_body(times, offsets));
            }
        }
    }
    drop(reading);
    for (i, g) in gathers {
        results[i] = Some(if g.starts.is_empty() {
            err("no audio packets")
        } else {
            let packets = Packets { asc: g.asc, bytes: Bytes::Memory { data: g.data, offsets: g.offsets }, starts: g.starts, cache: Mutex::new(Cache::default()) };
            finish_stream(packets, g.rate, g.frame_len, out_rate, progress[i], cancel).map(|mut pcm| {
                // Every packet's place known: kept on disk, and read from the file from now on.
                if let (Store::Packets(p), Some(spots)) = (&mut pcm.store, g.spots) {
                    if spots.len() == p.starts.len() {
                        super::scancache::store(path, &format!("aac{}", g.stream), &kept_body(pcm.rate, g.frame_len, pcm.frames, &pcm.peaks, &p.starts, &spots));
                        p.bytes = Bytes::File { path: path.to_path_buf(), spots, file: Mutex::new(None) };
                    }
                }
                pcm
            })
        });
    }
    results.into_iter().map(|r| r.unwrap_or_else(|| err("not decoded"))).collect()
}

/// A stream's overview and its packets' places, as kept on disk.
fn kept_body(rate: u32, frame_len: i64, frames: usize, peaks: &[u8], starts: &[i64], spots: &[(u64, u32)]) -> Vec<u8> {
    let mut w = super::scancache::W::new();
    w.u(rate as u64);
    w.u(frame_len as u64);
    w.u(frames as u64);
    w.bytes(peaks);
    w.u(starts.len() as u64);
    let (mut next_start, mut next_pos) = (starts.first().copied().unwrap_or(0), 0u64);
    w.i(next_start);
    for (&s, &(o, l)) in starts.iter().zip(spots) {
        // (Mostly 0 and small: one byte each.)
        w.i(s - next_start);
        w.i(o as i64 - next_pos as i64);
        w.u(l as u64);
        (next_start, next_pos) = (s + frame_len, o + l as u64);
    }
    w.0
}

/// A stream kept on disk, its packets read from `path` when needed.
fn read_kept(b: &[u8], path: &Path, asc: &AudioSpecificConfig, out_rate: u32) -> Option<Pcm> {
    let mut r = super::scancache::R::new(b);
    let rate = r.u()? as u32;
    let frame_len = r.u()? as i64;
    let frames = r.u()? as usize;
    let peaks = r.bytes()?.to_vec();
    let n = r.u()? as usize;
    if rate != out_rate || n == 0 || frame_len <= 0 || peaks.len() != frames.div_ceil(PEAK_BLOCK) {
        return None;
    }
    let (mut starts, mut spots) = (Vec::with_capacity(n.min(1 << 24)), Vec::with_capacity(n.min(1 << 24)));
    let (mut next_start, mut next_pos) = (r.i()?, 0i64);
    for _ in 0..n {
        let s = next_start.checked_add(r.i()?)?;
        let o = next_pos.checked_add(r.i()?)?;
        let l = u32::try_from(r.u()?).ok()?;
        starts.push(s);
        spots.push((u64::try_from(o).ok()?, l));
        (next_start, next_pos) = (s + frame_len, o + l as i64);
    }
    if !r.done() {
        return None;
    }
    let packets = Packets { asc: asc.clone(), bytes: Bytes::File { path: path.to_path_buf(), spots, file: Mutex::new(None) }, starts, cache: Mutex::new(Cache::default()) };
    Some(Pcm { rate, peaks, frames, store: Store::Packets(packets) })
}

/// After demuxing: the waveform overview (or a resampled copy in memory).
fn finish_stream(packets: Packets, rate: u32, frame_len: i64, out_rate: u32, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Pcm> {
    let frames = (packets.starts.last().copied().unwrap_or(0) + frame_len).max(0) as usize;

    if rate != out_rate {
        // Rare: decode everything, resample, keep in memory.
        let (start, s) = decode_range(&packets, 0, packets.starts.len(), |_, l, r| (l, r));
        let mut f: Vec<f32> = vec![0.0; (start.max(0) as usize) * 2];
        let skip = ((-start).max(0) as usize) * 2;
        f.extend(s.iter().skip(skip).map(|v| *v as f32 / 32767.0));
        let f = resample(&f, rate, out_rate);
        let d: Vec<i16> = f.iter().map(|v| to_i16(*v)).collect();
        let peaks = peaks_of(&d);
        progress.store(1000, Ordering::Relaxed);
        return Ok(Pcm { rate: out_rate, peaks, frames: d.len() / 2, store: Store::Memory(d) });
    }

    // 2. Overview: decode in parallel segments (each primed by the packet
    //    before it) and keep only the peaks.
    let n = packets.starts.len();
    let blocks = frames.div_ceil(PEAK_BLOCK);
    let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(4).clamp(1, 16);
    let seg = n.div_ceil(threads).max(CHUNK);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let parts: Vec<(usize, Vec<u8>)> = std::thread::scope(|sc| {
        let handles: Vec<_> = (0..n)
            .step_by(seg)
            .map(|first| {
                let (packets, done) = (&packets, &done);
                sc.spawn(move || {
                    let last = (first + seg).min(n);
                    let b0 = (packets.starts[first].max(0) as usize) / PEAK_BLOCK;
                    let mut local: Vec<u8> = Vec::new();
                    let mut k = first;
                    while k < last {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let e = (k + CHUNK).min(last);
                        decode_range(packets, k, e, |f, l, r| {
                            if f >= 0 {
                                let b = f as usize / PEAK_BLOCK - b0;
                                if local.len() <= b {
                                    local.resize(b + 1, 0);
                                }
                                let m = l.unsigned_abs().max(r.unsigned_abs()) as u32;
                                let v = ((m * 255 + 16383) / 32767).min(255) as u8;
                                local[b] = local[b].max(v);
                            }
                            (l, r)
                        });
                        let total = done.fetch_add(e - k, Ordering::Relaxed) + (e - k);
                        progress.store(500 + (total.min(n) * 500 / n) as u32, Ordering::Relaxed);
                        k = e;
                    }
                    (b0, local)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or((0, Vec::new()))).collect()
    });
    if cancel.load(Ordering::Relaxed) {
        return err("cancelled");
    }
    let mut peaks = vec![0u8; blocks];
    for (b0, local) in parts {
        for (i, v) in local.into_iter().enumerate() {
            if let Some(p) = peaks.get_mut(b0 + i) {
                *p = (*p).max(v);
            }
        }
    }
    progress.store(1000, Ordering::Relaxed);
    Ok(Pcm { rate, peaks, frames, store: Store::Packets(packets) })
}

/// An audio-only file, decoded fully: stereo at `out_rate`, kept in memory.
fn decode_file(path: &Path, out_rate: u32, progress: &AtomicU32) -> Result<Pcm> {
    let (rate, ch, s) = super::audiofile::decode(path, &|f| progress.store((f * 900.0) as u32, Ordering::Relaxed))?;
    Ok(stereo_pcm(rate, ch, &s, out_rate, progress))
}

/// LPCM from a transport stream (its packets are 16-bit little-endian
/// samples), placed from its first time stamp.
fn own_lpcm(path: &Path, stream: usize, rate: u32, ch: u16, out_rate: u32, progress: &AtomicU32) -> Option<Pcm> {
    let mut dmx = super::open(path).ok()?;
    let mut first: Option<f64> = None;
    let mut s: Vec<f32> = Vec::new();
    while let Some(p) = dmx.next_packet().ok()? {
        if p.stream == stream {
            if first.is_none() {
                first = Some(p.pts);
                s.resize((p.pts.max(0.0) * rate as f64) as usize * ch.max(1) as usize, 0.0);
            }
            s.extend(p.data.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0));
        }
    }
    (first.is_some() && rate > 0).then(|| stereo_pcm(rate, ch, &s, out_rate, progress))
}

/// An MP3 stream inside a video file (MKV, MP4, transport stream) with
/// Tiephoid's own decoder, placed from its first time stamp. None when it
/// isn't Layer III or won't decode.
fn own_mp3(path: &Path, stream: usize, out_rate: u32, progress: &AtomicU32) -> Option<Pcm> {
    let mut dmx = super::open(path).ok()?;
    let mut bytes = Vec::new();
    let mut first: Option<f64> = None;
    while let Some(p) = dmx.next_packet().ok()? {
        if p.stream == stream {
            first.get_or_insert(p.pts);
            bytes.extend_from_slice(&p.data);
        }
    }
    // Layer III or Layer II (MP2): the layer bits of the first frame header are 01 / 10.
    let sync = bytes.windows(2).position(|w| w[0] == 0xFF && w[1] & 0xE0 == 0xE0)?;
    if !matches!((bytes[sync + 1] >> 1) & 3, 1 | 2) {
        return None;
    }
    let (rate, ch, s) = super::mp3::decode(&bytes[sync..]).ok()?;
    // Silence before its first time stamp, so it lines up with the picture.
    let lead = (first.unwrap_or(0.0).max(0.0) * rate as f64) as usize * ch.max(1) as usize;
    let mut all = vec![0f32; lead];
    all.extend_from_slice(&s);
    Some(stereo_pcm(rate, ch, &all, out_rate, progress))
}

/// A Vorbis stream inside a video file (its headers from the codec private
/// data), placed from its first time stamp. None if it won't decode.
fn own_vorbis(path: &Path, stream: usize, extradata: &[u8], out_rate: u32, progress: &AtomicU32) -> Option<Pcm> {
    let headers = super::vorbis::split_xiph(extradata)?;
    let mut dmx = super::open(path).ok()?;
    let mut packets = Vec::new();
    let mut first: Option<f64> = None;
    while let Some(p) = dmx.next_packet().ok()? {
        if p.stream == stream {
            first.get_or_insert(p.pts);
            packets.push(p.data);
        }
    }
    let (rate, ch, s) = super::vorbis::decode_packets(headers, packets.iter().map(|p| p.as_slice())).ok()?;
    let lead = (first.unwrap_or(0.0).max(0.0) * rate as f64) as usize * ch.max(1) as usize;
    let mut all = vec![0f32; lead];
    all.extend_from_slice(&s);
    Some(stereo_pcm(rate, ch, &all, out_rate, progress))
}

/// An Opus stream inside a video file (its OpusHead from the codec private
/// data; pre-skip removed), placed from its first time stamp.
fn own_opus(path: &Path, stream: usize, extradata: &[u8], out_rate: u32, progress: &AtomicU32) -> Option<Pcm> {
    let head = super::opus::parse_head(extradata)?;
    let mut dmx = super::open(path).ok()?;
    let mut packets = Vec::new();
    let mut first: Option<f64> = None;
    while let Some(p) = dmx.next_packet().ok()? {
        if p.stream == stream {
            first.get_or_insert(p.pts);
            packets.push(p.data);
        }
    }
    let (rate, ch, s) = super::opus::decode_packets(&head, packets.iter().map(|p| p.as_slice()), None).ok()?;
    let lead = (first.unwrap_or(0.0).max(0.0) * rate as f64) as usize * ch.max(1) as usize;
    let mut all = vec![0f32; lead];
    all.extend_from_slice(&s);
    Some(stereo_pcm(rate, ch, &all, out_rate, progress))
}

/// An AC-3 stream inside a video file: its packets joined (transport streams
/// may split frames across them), decoded, placed from its first time stamp.
fn own_ac3(path: &Path, stream: usize, out_rate: u32, progress: &AtomicU32) -> std::result::Result<Pcm, String> {
    let mut dmx = super::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let mut first: Option<f64> = None;
    while let Some(p) = dmx.next_packet().map_err(|e| e.to_string())? {
        if p.stream == stream {
            first.get_or_insert(p.pts);
            bytes.extend_from_slice(&p.data);
        }
    }
    let (rate, ch, s) = super::ac3::decode(&bytes)?;
    let lead = (first.unwrap_or(0.0).max(0.0) * rate as f64) as usize * ch.max(1) as usize;
    let mut all = vec![0f32; lead];
    all.extend_from_slice(&s);
    Ok(stereo_pcm(rate, ch, &all, out_rate, progress))
}

/// An audio stream of a video file in a format Tiephoid can't decode itself
/// (Opus / Vorbis in WebM, AC-3 in camera files ...): through Windows' decoders.
fn decode_with_os(path: &Path, nth_audio: usize, codec: Codec, out_rate: u32, progress: &AtomicU32) -> Result<Pcm> {
    let (rate, ch, s) = crate::platform::hwaudio::decode_nth(path, nth_audio, &|f| progress.store((f * 900.0) as u32, Ordering::Relaxed))
        .map_err(|e| super::MediaError(format!("{} audio: {e}", codec.name())))?;
    let f: Vec<f32> = s.iter().map(|v| *v as f32 / 32768.0).collect();
    Ok(stereo_pcm(rate, ch, &f, out_rate, progress))
}

/// Interleaved samples (any channel count) folded to stereo at `out_rate`.
fn stereo_pcm(rate: u32, ch: u16, s: &[f32], out_rate: u32, progress: &AtomicU32) -> Pcm {
    let ch = ch.max(1) as usize;
    let mut st: Vec<f32> = Vec::with_capacity(s.len() / ch * 2);
    for f in s.chunks_exact(ch) {
        // WAV / OS channel order: L, R, C, LFE, Ls, Rs -> fold to stereo
        let (l, r) = match ch {
            1 => (f[0], f[0]),
            2 => (f[0], f[1]),
            _ => {
                let c = f.get(2).copied().unwrap_or(0.0) * 0.707;
                let (ls, rs) = (f.get(4).copied().unwrap_or(0.0), f.get(5).copied().unwrap_or(0.0));
                ((f[0] + c + 0.707 * ls) * 0.5, (f[1] + c + 0.707 * rs) * 0.5)
            }
        };
        st.push(l);
        st.push(r);
    }
    let st = if rate != out_rate { resample(&st, rate, out_rate) } else { st };
    let d: Vec<i16> = st.iter().map(|v| to_i16(*v)).collect();
    let peaks = peaks_of(&d);
    progress.store(1000, Ordering::Relaxed);
    Pcm { rate: out_rate, peaks, frames: d.len() / 2, store: Store::Memory(d) }
}

fn peaks_of(data: &[i16]) -> Vec<u8> {
    data.chunks(PEAK_BLOCK * 2)
        .map(|c| {
            let m = c.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            ((m as u32 * 255 + 16383) / 32767).min(255) as u8
        })
        .collect()
}

/// Fold any channel layout into stereo. AAC channel order: C, L, R, Ls, Rs, LFE.
fn downmix(s: &[f32]) -> (f32, f32) {
    match s.len() {
        1 => (s[0], s[0]),
        2 => (s[0], s[1]),
        3 => (s[1] + 0.707 * s[0], s[2] + 0.707 * s[0]),
        _ => {
            let c = 0.707 * s[0];
            let (ls, rs) = (s.get(3).copied().unwrap_or(0.0), s.get(4).copied().unwrap_or(0.0));
            let l = s[1] + c + 0.707 * ls;
            let r = s[2] + c + 0.707 * rs;
            (l * 0.5, r * 0.5)
        }
    }
}

/// Windowed-sinc resampler for interleaved stereo: 32 taps, Blackman window,
/// 256 filter phases (linearly interpolated), low-passed below the lower of
/// the two Nyquist rates so nothing folds back.
fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a.max(1)
    } else {
        gcd(b, a % b)
    }
}

/// Windowed-sinc filter tap `k` of 32 at fractional delay `frac` (Blackman window).
fn sinc_tap(k: usize, frac: f64, cutoff: f64) -> f64 {
    let half = 16.0;
    let t = (k as f64 - (half - 1.0)) - frac;
    let sinc = if t.abs() < 1e-9 { cutoff } else { (std::f64::consts::PI * cutoff * t).sin() / (std::f64::consts::PI * t) };
    let w = if t.abs() >= half { 0.0 } else { 0.42 + 0.5 * (std::f64::consts::PI * t / half).cos() + 0.08 * (2.0 * std::f64::consts::PI * t / half).cos() };
    sinc * w
}

/// Polyphase resampling for an exact up : down ratio (interleaved stereo):
/// each output's phase is (i * down) mod up, so its filter is precomputed
/// exactly and the inner loop has no interpolation or (inside) bounds checks.
fn resample_exact(x: &[f32], n_in: usize, n_out: usize, up: usize, down: usize, cutoff: f64) -> Vec<f32> {
    const TAPS: usize = 32;
    let mut table = vec![0f32; up * TAPS];
    for p in 0..up {
        let frac = p as f64 / up as f64;
        let row: Vec<f64> = (0..TAPS).map(|k| sinc_tap(k, frac, cutoff)).collect();
        let sum: f64 = row.iter().sum();
        for k in 0..TAPS {
            table[p * TAPS + k] = (if sum.abs() > 1e-9 { row[k] / sum } else { row[k] }) as f32;
        }
    }
    let mut out = Vec::with_capacity(n_out * 2);
    let (mut base, mut phase) = (0usize, 0usize);
    for _ in 0..n_out {
        let h = &table[phase * TAPS..(phase + 1) * TAPS];
        let first = base as isize - (TAPS as isize / 2 - 1);
        let (mut l, mut r) = (0f32, 0f32);
        if first >= 0 && first as usize + TAPS <= n_in {
            let xs = &x[first as usize * 2..(first as usize + TAPS) * 2];
            for k in 0..TAPS {
                l += xs[k * 2] * h[k];
                r += xs[k * 2 + 1] * h[k];
            }
        } else {
            for k in 0..TAPS {
                let j = first + k as isize;
                if j >= 0 && (j as usize) < n_in {
                    l += x[j as usize * 2] * h[k];
                    r += x[j as usize * 2 + 1] * h[k];
                }
            }
        }
        out.push(l);
        out.push(r);
        phase += down;
        base += phase / up;
        phase %= up;
    }
    out
}

fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    const TAPS: usize = 32;
    const PHASES: usize = 256;
    let n_in = x.len() / 2;
    if n_in == 0 || from == to || from == 0 || to == 0 {
        return x.to_vec();
    }
    let n_out = (n_in as u64 * to as u64 / from as u64) as usize;
    let cutoff = (to as f64 / from as f64).min(1.0) * 0.95;
    let half = (TAPS / 2) as f64;
    // Exact ratio with few phases (44.1 -> 48 kHz is 147 : 160): one filter per phase.
    let g = gcd(from, to);
    let (up, down) = ((to / g) as usize, (from / g) as usize);
    if up <= 4096 {
        return resample_exact(x, n_in, n_out, up, down, cutoff);
    }
    let mut table = vec![0f32; (PHASES + 1) * TAPS];
    for p in 0..=PHASES {
        let frac = p as f64 / PHASES as f64;
        let row = &mut table[p * TAPS..(p + 1) * TAPS];
        let mut sum = 0.0;
        for (k, h) in row.iter_mut().enumerate() {
            let t = (k as f64 - (half - 1.0)) - frac;
            let sinc = if t.abs() < 1e-9 { cutoff } else { (std::f64::consts::PI * cutoff * t).sin() / (std::f64::consts::PI * t) };
            let w = if t.abs() >= half { 0.0 } else { 0.42 + 0.5 * (std::f64::consts::PI * t / half).cos() + 0.08 * (2.0 * std::f64::consts::PI * t / half).cos() };
            *h = (sinc * w) as f32;
            sum += *h as f64;
        }
        if sum.abs() > 1e-9 {
            for h in row.iter_mut() {
                *h = (*h as f64 / sum) as f32;
            }
        }
    }
    let step = from as f64 / to as f64;
    let mut out = Vec::with_capacity(n_out * 2);
    for i in 0..n_out {
        let pos = i as f64 * step;
        let base = pos.floor() as isize;
        let pf = (pos - base as f64) * PHASES as f64;
        let p0 = (pf as usize).min(PHASES - 1);
        let w = (pf - p0 as f64) as f32;
        let (r0, r1) = (&table[p0 * TAPS..(p0 + 1) * TAPS], &table[(p0 + 1) * TAPS..(p0 + 2) * TAPS]);
        let first = base - (TAPS as isize / 2 - 1);
        let (mut l, mut r) = (0f32, 0f32);
        for k in 0..TAPS {
            let j = first + k as isize;
            if j < 0 || j >= n_in as isize {
                continue;
            }
            let h = r0[k] + (r1[k] - r0[k]) * w;
            l += x[j as usize * 2] * h;
            r += x[j as usize * 2 + 1] * h;
        }
        out.push(l);
        out.push(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On-demand chunk decoding matches one continuous decode.
    /// TIEPHOID_AUDIO_FILE=file (default: ../samples/Sample_1.mkv) and
    /// TIEPHOID_AUDIO_STREAM=n (default 1).
    #[test]
    fn exact_resampling_keeps_a_tone() {
        // A 1 kHz tone at 44.1 kHz comes out at 48 kHz with the same level and pitch.
        let n = 44_100;
        let x: Vec<f32> = (0..n).flat_map(|i| {
            let v = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 44_100.0).sin() * 0.5;
            [v, -v]
        }).collect();
        let y = resample(&x, 44_100, 48_000);
        assert_eq!(y.len() / 2, 48_000);
        let mut err = 0f64;
        for i in 1000..47_000 {
            let want = (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48_000.0).sin() * 0.5;
            err = err.max((y[i * 2] as f64 - want).abs()).max((y[i * 2 + 1] as f64 + want).abs());
        }
        assert!(err < 2e-3, "max error {err}");
    }

    #[test]
    fn chunked_reads_match_a_continuous_decode() {
        let file = std::env::var("TIEPHOID_AUDIO_FILE").unwrap_or_else(|_| "../samples/Sample_1.mkv".into());
        let stream: usize = std::env::var("TIEPHOID_AUDIO_STREAM").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
        let path = std::path::Path::new(&file);
        if !path.exists() {
            return;
        }
        let t0 = std::time::Instant::now();
        let pcm = decode_stream(path, stream, 48000, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        println!("overview of {:.0} s in {:?}", pcm.duration(), t0.elapsed());
        let Store::Packets(p) = &pcm.store else { panic!("expected streaming store") };
        println!("compressed in memory: {:.1} MB (decoded would be {:.1} MB)", match &p.bytes { Bytes::Memory { data, .. } => data.len(), Bytes::File { .. } => 0 } as f64 / 1e6, pcm.frames() as f64 * 4.0 / 1e6);
        // reference: everything decoded in one go (first 60 s)
        let last = p.starts.partition_point(|s| *s < 60 * 48000).min(p.starts.len());
        let (start, reference) = decode_range(p, 0, last, |_, l, r| (l, r));
        let ref_at = |f: i64| -> (i16, i16) {
            let i = (f - start) as usize * 2;
            (reference.get(i).copied().unwrap_or(0), reference.get(i + 1).copied().unwrap_or(0))
        };
        let span = (reference.len() / 2) as i64 + start;
        let mut max_diff = 0i32;
        let mut rng = 12345u64;
        for _ in 0..300 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let f = (rng >> 33) as i64 % (span - 5000).max(1);
            let mut out = vec![0i16; 2 * 3000];
            pcm.read(f, &mut out);
            for i in 0..3000 {
                let (l, r) = ref_at(f + i as i64);
                if f + i as i64 >= 0 {
                    max_diff = max_diff.max((out[i * 2] as i32 - l as i32).abs()).max((out[i * 2 + 1] as i32 - r as i32).abs());
                }
            }
        }
        println!("max sample difference vs continuous decode: {max_diff}");
        // Bit-exact except where AAC noise substitution (PNS) fills bands with
        // random noise: a freshly started decoder draws different noise. That
        // stays far below hearing (64 / 32767 is about -54 dB).
        assert!(max_diff <= 64, "chunked decode differs by {max_diff}");
        assert!(!pcm.peaks.is_empty() && pcm.peaks.iter().any(|v| *v > 0));
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    /// TIEPHOID_AUDIO_FILES="a|b|..." decodes each file as Tiephoid would and
    /// writes <file>.tie.raw (48 kHz stereo s16le) next to it for comparison.
    #[test]
    #[ignore]
    fn decode_audio_files() {
        let Ok(list) = std::env::var("TIEPHOID_AUDIO_FILES") else { return };
        for f in list.split('|') {
            let p = std::path::Path::new(f);
            let t0 = std::time::Instant::now();
            let info = super::super::probe(p);
            match info {
                Err(e) => println!("{f}: probe failed: {e}"),
                Ok(i) => {
                    let st = &i.streams[0];
                    let r = decode_stream(p, 0, 48000, &AtomicU32::new(0), &AtomicBool::new(false));
                    match r {
                        Ok(pcm) => {
                            let mut out = vec![0i16; pcm.frames() * 2];
                            pcm.read(0, &mut out);
                            let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
                            std::fs::write(format!("{f}.tie.raw"), bytes).unwrap();
                            println!("{f}: {} | {} | {:.2} s probed, {:.2} s decoded in {:?}", i.container.name(), st.detail, i.duration, pcm.duration(), t0.elapsed());
                        }
                        Err(e) => println!("{f}: decode failed: {e}"),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod one_pass_tests {
    use super::*;

    /// One read for several streams gives exactly what one read per stream gives.
    /// TIEPHOID_MULTI_AUDIO_FILE=recording.mkv cargo test --release one_pass -- --ignored
    #[test]
    #[ignore]
    fn one_pass_matches_per_stream_decodes() {
        let Ok(f) = std::env::var("TIEPHOID_MULTI_AUDIO_FILE") else { return };
        let path = Path::new(&f);
        let info = crate::media::probe(path).unwrap();
        let streams: Vec<usize> = info.audio().map(|s| s.index).collect();
        assert!(streams.len() > 1, "needs a file with several audio streams");
        let cancel = AtomicBool::new(false);
        let prog: Vec<AtomicU32> = streams.iter().map(|_| AtomicU32::new(0)).collect();
        let refs: Vec<&AtomicU32> = prog.iter().collect();
        let t = std::time::Instant::now();
        let all = decode_streams(path, &streams, 48_000, &refs, &cancel);
        eprintln!("{} streams in one pass: {:.2} s", streams.len(), t.elapsed().as_secs_f64());
        for (s, r) in streams.iter().zip(all) {
            let a = r.unwrap();
            let b = decode_stream(path, *s, 48_000, &AtomicU32::new(0), &cancel).unwrap();
            assert_eq!(a.frames, b.frames, "stream {s}");
            assert_eq!(a.peaks, b.peaks, "stream {s}");
            let mut x = vec![0i16; 48_000 * 2];
            let mut y = x.clone();
            for at in [0i64, 1_000_000, (a.frames as i64 / 2)] {
                a.read(at, &mut x);
                b.read(at, &mut y);
                assert_eq!(x, y, "stream {s} at {at}");
            }
        }
    }
}
