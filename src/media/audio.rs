// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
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
/// Frames per speech level (10 ms at 48 kHz).
pub const SPEECH_BLOCK: usize = 480;

/// A speech level as dB (0.5 dB steps; 0 = -127.5 dB or quieter).
pub fn speech_db(v: u8) -> f32 {
    v as f32 / 2.0 - 127.5
}

fn speech_code(mean_square: f64) -> u8 {
    let db = 10.0 * (mean_square + 1e-18).log10();
    ((db + 127.5) * 2.0).round().clamp(0.0, 255.0) as u8
}

/// The overview's three measures of decoded stereo, in one pass: waveform
/// peaks per PEAK_BLOCK frames, the speech band's (200-3800 Hz of the mono
/// mix) energy per SPEECH_BLOCK and the K-weighted energy per 100 ms step
/// (what `loudness::integrated` measures). The filters run side by side as
/// lanes: left and right K-weighting, the speech band, one unused.
struct Meters {
    /// Per stage: b0, b1, b2, a1, a2 of each lane.
    c: [[[f32; 4]; 5]; 2],
    /// Per stage: the two state values of each lane.
    z: [[[f32; 4]; 2]; 2],
    step: usize,
    /// The first peak block, speech block and step kept.
    p0: usize,
    b0: usize,
    s0: usize,
    peaks: Vec<u8>,
    speech: Vec<(f64, u32)>,
    loud: Vec<f64>,
}

impl Meters {
    /// Measures kept from frame `first` on.
    fn new(rate: u32, first: usize) -> Meters {
        let r = rate.max(1) as f32;
        let sp = [crate::app::audiofx::Biquad::new(true, 200.0, r).coefs(), crate::app::audiofx::Biquad::new(false, 3800.0, r).coefs()];
        let k = super::loudness::k_coefs(rate);
        let mut c = [[[0f32; 4]; 5]; 2];
        for s in 0..2 {
            for j in 0..5 {
                c[s][j] = [k[s][j], k[s][j], sp[s][j], 0.0];
            }
        }
        let step = super::loudness::step_frames(rate);
        Meters { c, z: [[[0.0; 4]; 2]; 2], step, p0: first / PEAK_BLOCK, b0: first / SPEECH_BLOCK, s0: first / step, peaks: Vec::new(), speech: Vec::new(), loud: Vec::new() }
    }

    /// One frame through the filters: the lanes' outputs.
    #[inline(always)]
    fn filter(c: &[[[f32; 4]; 5]; 2], z: &mut [[[f32; 4]; 2]; 2], x: &[i16; 2]) -> [f32; 4] {
        let (l, r) = (x[0] as f32, x[1] as f32);
        let mut v = [l / 32768.0, r / 32768.0, (l + r) * (0.5 / 32768.0), 0.0];
        for (cs, zs) in c.iter().zip(z.iter_mut()) {
            let mut y = [0f32; 4];
            for j in 0..4 {
                y[j] = cs[0][j] * v[j] + zs[0][j];
                zs[0][j] = cs[1][j] * v[j] - cs[3][j] * y[j] + zs[1][j];
                zs[1][j] = cs[2][j] * v[j] - cs[4][j] * y[j];
            }
            v = y;
        }
        v
    }

    /// Frames that only settle the filters (the sound just before a part).
    fn warm(&mut self, d: &[i16]) {
        let (c, mut z) = (self.c, self.z);
        for x in d.as_chunks::<2>().0 {
            Self::filter(&c, &mut z, x);
        }
        self.z = z;
    }

    /// Interleaved stereo frames `d`, the first being frame `f0` (frames
    /// before 0 only run through the filters).
    fn add(&mut self, f0: i64, d: &[i16]) {
        let fr = d.as_chunks::<2>().0;
        let c = self.c;
        let mut z = self.z;
        let (mut es, mut ns, mut ek) = (0f64, 0u32, 0f64);
        let mut i = 0;
        while i < fr.len() {
            // Up to the next block, step or peak end (or to frame 0).
            let at = f0 + i as i64;
            let end = if at < 0 {
                (i as i64 - at) as usize
            } else {
                let a = at as usize;
                i + (SPEECH_BLOCK - a % SPEECH_BLOCK).min(self.step - a % self.step).min(PEAK_BLOCK - a % PEAK_BLOCK)
            }
            .min(fr.len());
            let mut top = 0u16;
            for x in &fr[i..end] {
                let v = Self::filter(&c, &mut z, x);
                ek += (v[0] * v[0] + v[1] * v[1]) as f64;
                es += v[2] as f64 * v[2] as f64;
                top = top.max(x[0].unsigned_abs()).max(x[1].unsigned_abs());
            }
            ns += (end - i) as u32;
            if at < 0 {
                (es, ns, ek) = (0.0, 0, 0.0);
            } else {
                let (a, e) = (at as usize, at as usize + (end - i));
                if let Some(b) = (a / PEAK_BLOCK).checked_sub(self.p0) {
                    if self.peaks.len() <= b {
                        self.peaks.resize(b + 1, 0);
                    }
                    let v = ((top as u32 * 255 + 16383) / 32767).min(255) as u8;
                    self.peaks[b] = self.peaks[b].max(v);
                }
                if e % SPEECH_BLOCK == 0 || end == fr.len() {
                    if let Some(b) = (a / SPEECH_BLOCK).checked_sub(self.b0) {
                        if self.speech.len() <= b {
                            self.speech.resize(b + 1, (0.0, 0));
                        }
                        self.speech[b].0 += es;
                        self.speech[b].1 += ns;
                    }
                    (es, ns) = (0.0, 0);
                }
                if e % self.step == 0 || end == fr.len() {
                    if let Some(s) = (a / self.step).checked_sub(self.s0) {
                        if self.loud.len() <= s {
                            self.loud.resize(s + 1, 0.0);
                        }
                        self.loud[s] += ek;
                    }
                    ek = 0.0;
                }
            }
            i = end;
        }
        self.z = z;
    }

    /// The measures of `frames` frames from parts that cover them (a block
    /// across two parts: both halves count): peaks, speech levels and mean
    /// squares per step.
    fn finish(parts: Vec<Meters>, frames: usize) -> (Vec<u8>, Vec<u8>, Vec<f32>) {
        let step = parts.first().map_or(1, |m| m.step);
        let mut peaks = vec![0u8; frames.div_ceil(PEAK_BLOCK)];
        let mut sums = vec![(0f64, 0u32); frames.div_ceil(SPEECH_BLOCK)];
        let mut ksums = vec![0f64; frames.div_ceil(step)];
        for m in parts {
            for (i, v) in m.peaks.into_iter().enumerate() {
                if let Some(p) = peaks.get_mut(m.p0 + i) {
                    *p = (*p).max(v);
                }
            }
            for (i, (e, n)) in m.speech.into_iter().enumerate() {
                if let Some(s) = sums.get_mut(m.b0 + i) {
                    s.0 += e;
                    s.1 += n;
                }
            }
            for (i, e) in m.loud.into_iter().enumerate() {
                if let Some(s) = ksums.get_mut(m.s0 + i) {
                    *s += e;
                }
            }
        }
        let speech = sums.iter().map(|(e, n)| speech_code(e / (*n).max(1) as f64)).collect();
        let loud = ksums.iter().map(|e| (e / step as f64) as f32).collect();
        (peaks, speech, loud)
    }
}

/// Peaks, speech levels and loudness steps of interleaved stereo in memory.
fn measures(d: &[i16], rate: u32) -> (Vec<u8>, Vec<u8>, Vec<f32>) {
    let mut m = Meters::new(rate, 0);
    m.add(0, d);
    Meters::finish(vec![m], d.len() / 2)
}

/// AAC packets per decoded chunk (1024 frames each: ~1.4 s at 48 kHz).
const CHUNK: usize = 64;
/// Decoded chunks kept per stream.
const CACHE_CHUNKS: usize = 24;

pub struct Pcm {
    pub rate: u32,
    /// Max |sample| (0..=255) per PEAK_BLOCK frames, both channels combined.
    pub peaks: Vec<u8>,
    /// Speech-band level per SPEECH_BLOCK frames (see `speech_db`): found with
    /// the overview, so listening for quiet times decodes nothing again.
    pub speech: Vec<u8>,
    /// K-weighted mean square per 100 ms step (`loudness::from_steps`): a
    /// clip's loudness without decoding it again.
    pub loud: Vec<f32>,
    frames: usize,
    store: Store,
}

enum Store {
    /// Fully decoded interleaved stereo (short streams / resampled audio).
    Memory(Vec<i16>),
    /// Compressed packets, decoded on demand.
    Packets(Box<Packets>),
}

struct Packets {
    kind: Kind,
    bytes: Bytes,
    /// Output frame of each packet's first sample (contiguous placement).
    starts: Vec<i64>,
    cache: Mutex<Cache>,
    /// AC-3: a frame used enhanced coupling (the stream goes to another decoder).
    enhanced: AtomicBool,
}

/// A stream Tiephoid decodes a packet at a time (its packets read when
/// needed): the codec and what it needs to start.
#[derive(Clone)]
enum Kind {
    Aac(AudioSpecificConfig),
    Opus(super::opus::Head),
    /// Identification and setup headers.
    Vorbis(Arc<(Vec<u8>, Vec<u8>)>),
    /// AC-3 and E-AC-3.
    Ac3,
    /// MPEG audio Layer III / II.
    Mp3,
    /// Uncompressed.
    Pcm(super::pcm::Format),
    /// Apple Lossless.
    Alac(super::alac::Config),
    /// Channels and bits.
    Flac(u16, u32),
}

impl Kind {
    /// The stream's kind, if it can be decoded a packet at a time.
    fn of(st: &super::StreamInfo) -> Option<Kind> {
        match st.codec {
            Codec::Aac => st.aac.clone().map(Kind::Aac),
            Codec::Opus => super::opus::parse_head(&st.extradata).map(Kind::Opus),
            Codec::Vorbis => {
                let h = super::vorbis::split_xiph(&st.extradata)?;
                // (Floor 0 streams don't open: they go to Windows' decoder.)
                super::vorbis::Decoder::new(h[0], h[2]).ok()?;
                Some(Kind::Vorbis(Arc::new((h[0].to_vec(), h[2].to_vec()))))
            }
            Codec::Ac3 | Codec::Eac3 => Some(Kind::Ac3),
            Codec::Mp3 => Some(Kind::Mp3),
            Codec::Pcm => st.pcm.filter(|_| st.sample_rate > 0).map(Kind::Pcm),
            Codec::Alac => super::alac::Config::parse(&st.extradata).map(Kind::Alac),
            Codec::Flac => super::flac::stream_info(&st.extradata).filter(|i| i.0 == st.sample_rate).map(|i| Kind::Flac(i.1, i.2)),
            _ => None,
        }
    }

    /// Its entries' name in the media cache.
    fn name(&self) -> &'static str {
        match self {
            Kind::Aac(a) if a.sbr => "heaac",
            Kind::Aac(_) => "aac",
            Kind::Opus(_) => "opus",
            Kind::Vorbis(_) => "vorbis",
            Kind::Ac3 => "ac3",
            Kind::Mp3 => "mp3",
            Kind::Pcm(_) => "pcm",
            Kind::Alac(_) => "alac",
            Kind::Flac(..) => "flac",
        }
    }

    /// The usual samples per packet.
    fn nominal(&self) -> i64 {
        match self {
            Kind::Aac(a) => (a.frame_length.max(1) as i64) << (a.sbr && !a.sbr_half) as i64,
            Kind::Opus(_) => 960,
            Kind::Vorbis(_) => 1024,
            Kind::Ac3 => 1536,
            Kind::Mp3 => 1152,
            Kind::Pcm(_) => super::pcm::PACKET as i64,
            Kind::Alac(c) => c.frame_length as i64,
            Kind::Flac(..) => 4096,
        }
    }
}

/// A decoder for one of the kinds, giving stereo.
enum Dec {
    Aac(Box<AacDecoder>),
    Opus(Box<super::opus::Stream>, usize),
    Vorbis(Box<super::vorbis::Decoder>),
    Ac3(Box<super::ac3::Ac3Decoder>),
    Mp3(Box<super::mp3::FrameDecoder>),
    Pcm(super::pcm::Format),
    Alac(Box<super::alac::Decoder>),
    Flac(u16, u32),
}

impl Dec {
    fn new(k: &Kind) -> Option<Dec> {
        Some(match k {
            Kind::Aac(a) => Dec::Aac(Box::new(AacDecoder::new(a).ok()?)),
            Kind::Opus(h) => Dec::Opus(Box::new(super::opus::Stream::new(h)), h.channels),
            Kind::Vorbis(h) => Dec::Vorbis(Box::new(super::vorbis::Decoder::new(&h.0, &h.1).ok()?)),
            Kind::Ac3 => Dec::Ac3(Box::default()),
            Kind::Mp3 => Dec::Mp3(Box::default()),
            Kind::Pcm(f) => Dec::Pcm(*f),
            Kind::Alac(c) => Dec::Alac(Box::new(super::alac::Decoder::new(*c))),
            Kind::Flac(ch, bits) => Dec::Flac(*ch, *bits),
        })
    }

    /// One packet, its samples appended to `st` as stereo (`raw` is scratch).
    /// Err(true): AC-3 enhanced coupling.
    fn decode(&mut self, pkt: &[u8], raw: &mut Vec<f32>, st: &mut Vec<f32>) -> std::result::Result<(), bool> {
        raw.clear();
        let push = |st: &mut Vec<f32>, (l, r): (f32, f32)| {
            st.push(l);
            st.push(r);
        };
        match self {
            Dec::Aac(d) => {
                d.decode(pkt, raw).map_err(|_| false)?;
                raw.chunks_exact(d.channels.max(1)).for_each(|f| push(st, downmix(f)));
            }
            Dec::Opus(d, ch) => {
                d.decode(pkt, raw).map_err(|_| false)?;
                raw.chunks_exact((*ch).max(1)).for_each(|f| push(st, fold(f)));
            }
            Dec::Vorbis(d) => {
                d.decode(pkt, raw).map_err(|_| false)?;
                // Vorbis' channel order to WAV's (L R C LFE Ls Rs).
                let order: &[usize] = match d.channels {
                    3 => &[0, 2, 1],
                    5 => &[0, 2, 1, 3, 4],
                    6 => &[0, 2, 1, 5, 3, 4],
                    _ => &[],
                };
                let mut w = [0f32; 8];
                for f in raw.chunks_exact(d.channels.max(1)) {
                    if order.is_empty() || f.len() > 8 {
                        push(st, fold(f));
                    } else {
                        for (j, &i) in order.iter().enumerate() {
                            w[j] = f[i];
                        }
                        push(st, fold(&w[..f.len()]));
                    }
                }
            }
            Dec::Ac3(d) => {
                let ch = d.decode_packet(pkt, raw).map_err(|e| e == super::ac3::ENHANCED_COUPLING)?;
                raw.chunks_exact(ch.max(1) as usize).for_each(|f| push(st, fold(f)));
            }
            Dec::Mp3(d) => {
                if !d.decode_packet(pkt, raw) {
                    return Err(false);
                }
                raw.chunks_exact(d.channels.max(1)).for_each(|f| push(st, fold(f)));
            }
            Dec::Alac(d) => {
                d.decode(pkt, raw).map_err(|_| false)?;
                raw.chunks_exact(d.channels()).for_each(|f| push(st, fold(f)));
            }
            Dec::Flac(ch, bits) => {
                super::flac::frame(pkt, *ch, *bits, raw).ok_or(false)?;
                raw.chunks_exact(*ch as usize).for_each(|f| push(st, fold(f)));
            }
            Dec::Pcm(p) => {
                p.decode(pkt, raw);
                raw.chunks_exact(p.channels as usize).for_each(|f| push(st, fold(f)));
            }
        }
        Ok(())
    }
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
        let (peaks, speech, loud) = measures(&d, rate);
        Pcm { rate, peaks, speech, loud, frames: d.len() / 2, store: Store::Memory(d) }
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    /// Bytes it holds in memory (decoded samples or compressed packets).
    #[cfg(test)]
    pub fn held_bytes(&self) -> usize {
        match &self.store {
            Store::Memory(d) => d.len() * 2,
            Store::Packets(p) => match &p.bytes {
                Bytes::Memory { data, .. } => data.len(),
                Bytes::File { spots, .. } => spots.len() * 12,
            },
        }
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

    /// Packet k's length in bytes.
    fn len(&self, k: usize) -> usize {
        match &self.bytes {
            Bytes::Memory { offsets, .. } => offsets[k + 1] - offsets[k],
            Bytes::File { spots, .. } => spots[k].1 as usize,
        }
    }

    /// The first packet decoded (output dropped) before packet `first`, so
    /// that it comes out as in one decode of the whole stream: the packet
    /// before (the overlap of the transforms); MP3 enough before for its
    /// bit reservoir (up to 511 bytes back); Opus 0.5 s (RFC 7845's 80 ms
    /// pre-roll settles it to within 35 dB, 0.5 s to the very sample).
    fn prime_from(&self, first: usize) -> usize {
        let mut j = first.saturating_sub(1);
        match self.kind {
            Kind::Mp3 => {
                let mut bytes = 0;
                while j > 0 && first - j < 16 && (bytes < 1024 || first - j < 2) {
                    bytes += self.len(j);
                    j -= 1;
                }
            }
            Kind::Opus(_) => {
                while j > 0 && first - j < 64 && self.starts[first] - self.starts[j] < 24000 {
                    j -= 1;
                }
            }
            // HE-AAC's high band is told by differences from frame to frame,
            // told anew a few times a second.
            Kind::Aac(ref a) if a.sbr => j = first.saturating_sub(24),
            _ => {}
        }
        j
    }

    /// Decoded chunk `c` (interleaved stereo i16), from the cache if there.
    fn chunk(&self, c: usize) -> Arc<Vec<i16>> {
        if let Some(v) = self.cache.lock().unwrap_or_else(|p| p.into_inner()).chunks.get(&c) {
            return v.clone();
        }
        let first = c * CHUNK;
        let last = ((c + 1) * CHUNK).min(self.starts.len());
        let v = Arc::new(decode_range(self, first, last, true, |_, _| {}).1);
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

/// Decode packets [first, last) (primed with the packets before `first`, see
/// `prime_from`). Returns the frame position of `first` and its samples as
/// interleaved stereo i16 (none unless `keep`); `each` sees every packet's
/// samples (its first frame, interleaved stereo).
fn decode_range(p: &Packets, first: usize, last: usize, keep: bool, mut each: impl FnMut(i64, &[i16])) -> (i64, Vec<i16>) {
    let start = p.starts[first];
    let mut out = Vec::with_capacity(if keep { (last - first) * p.kind.nominal() as usize * 2 } else { 0 });
    let Some(mut dec) = Dec::new(&p.kind) else { return (start, out) };
    let (mut raw, mut st, mut pk) = (Vec::new(), Vec::new(), Vec::new());
    let mut prime = p.prime_from(first);
    loop {
        if let (Dec::Aac(d), Kind::Aac(a), true) = (&mut dec, &p.kind, prime > 0) {
            d.starts_inside(a, prime);
        }
        for k in prime..first {
            st.clear();
            let _ = dec.decode(&p.packet(k), &mut raw, &mut st); // priming only: its output is dropped
        }
        // (HE-AAC streams that seldom send all their numbers: from further back.)
        let back = first - prime;
        if prime == 0 || back >= 384 || matches!(&dec, Dec::Aac(d) if d.settled()) || !matches!(dec, Dec::Aac(_)) {
            break;
        }
        prime = first.saturating_sub(back * 4);
        dec = match Dec::new(&p.kind) {
            Some(d) => d,
            None => return (start, out),
        };
    }
    for k in first..last {
        st.clear();
        if let Err(enhanced) = dec.decode(&p.packet(k), &mut raw, &mut st) {
            if enhanced {
                p.enhanced.store(true, Ordering::Relaxed);
            }
            // A corrupt packet becomes silence.
            let n = if k + 1 < p.starts.len() { p.starts[k + 1] - p.starts[k] } else { p.kind.nominal() };
            st.clear();
            st.resize(n.max(0) as usize * 2, 0.0);
        }
        pk.clear();
        pk.extend(st.iter().map(|v| to_i16(*v)));
        each(p.starts[k], &pk);
        if !keep {
            continue;
        }
        // Keep the contiguous layout: packet k starts at starts[k].
        let at = p.starts[k] - start;
        let need = (at as usize + st.len() / 2) * 2;
        if out.len() < at as usize * 2 {
            out.resize(at as usize * 2, 0);
        }
        out.truncate(at as usize * 2);
        out.reserve(need.saturating_sub(out.len()));
        out.extend_from_slice(&pk);
    }
    (start, out)
}

/// HE-AAC in an AAC stream, which the file may not say (`aac::look_for_sbr`).
pub fn find_he_aac(path: &Path, stream: usize, a: &mut AudioSpecificConfig) {
    let mut dmx = None;
    super::aac::look_for_sbr(a, || {
        if dmx.is_none() {
            dmx = Some(super::open(path).ok()?);
        }
        let d = dmx.as_mut()?;
        loop {
            let p = d.next_packet().ok()??;
            if p.stream == stream {
                return Some(p.data.to_vec());
            }
        }
    });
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
    kind: Kind,
    /// 0 until the first packet says (AC-3, MP3).
    rate: u32,
    /// Samples taken off the start (Opus pre-skip).
    skip: i64,
    /// Vorbis: a decoder that reads packets' block sizes, and the last size.
    vorbis: Option<(super::vorbis::Decoder, Option<usize>)>,
    /// The last packet's samples.
    last_len: i64,
    /// Can't be decoded a packet at a time after all (an MP3 with a gapless
    /// tag frame): the whole-stream decoder instead.
    whole: bool,
    /// The usual samples per packet (AAC: every packet's).
    frame_len: i64,
    data: Vec<u8>,
    offsets: Vec<usize>,
    starts: Vec<i64>,
    next_pos: Option<i64>,
    /// Where each packet is in the file, while every one says.
    spots: Option<Vec<(u64, u32)>>,
    /// Packets handed to the overview's workers so far.
    sent: usize,
    /// The bytes of packets [k * JOB, (k + 1) * JOB) for each k so far, shared
    /// with the workers (`data` holds the packets after them).
    chunks: Vec<Arc<Vec<u8>>>,
}

/// Packets per part of the overview decoded while the file is still read
/// (tests: small, so short fixtures are made of several parts).
const JOB: usize = if cfg!(test) { 128 } else { 4096 };
/// Packets before a part that only settle the meters' filters (~0.17 s).
const WARM: usize = 8;
/// The most packets any codec primes with (`Packets::prime_from`).
const PRIME_MAX: usize = 64;
// (A part's priming packets are all in the chunk before it.)
const _: () = assert!(JOB > PRIME_MAX + WARM);

/// A part of a stream's overview: its packets (chunk `cur`) with those
/// before it (the end of chunk `prev`) that prime the decoder and settle
/// the filters.
struct Job {
    /// The gather and the result it is for.
    gi: usize,
    ri: usize,
    rate: u32,
    kind: Kind,
    /// The part's first packets' bytes in `prev` start at `prev_from`.
    prev: Option<Arc<Vec<u8>>>,
    prev_from: usize,
    cur: Arc<Vec<u8>>,
    /// From the first packet before the part on.
    offsets: Vec<usize>,
    starts: Vec<i64>,
    warm_from: usize,
    first: usize,
    last: usize,
}

impl Job {
    fn run(self) -> (usize, Meters, bool) {
        let mut data = self.prev.as_ref().map_or_else(Vec::new, |p| p[self.prev_from..].to_vec());
        data.extend_from_slice(&self.cur);
        let packets = Packets { kind: self.kind, bytes: Bytes::Memory { data, offsets: self.offsets }, starts: self.starts, cache: Mutex::new(Cache::default()), enhanced: AtomicBool::new(false) };
        let s0 = packets.starts[self.first];
        let mut m = Meters::new(self.rate, s0.max(0) as usize);
        decode_range(&packets, self.warm_from, self.last, false, |f0, d| if f0 < s0 { m.warm(d) } else { m.add(f0, d) });
        (self.gi, m, packets.enhanced.load(Ordering::Relaxed))
    }
}

impl Gather {
    /// Whether its overview is made while the file is read (else afterwards).
    fn in_parts(&self, out_rate: u32) -> bool {
        self.rate == out_rate && !self.whole
    }

    /// A packet's bytes are in: a full chunk is closed.
    fn added(&mut self, out_rate: u32) {
        if self.starts.len().is_multiple_of(JOB) && self.in_parts(out_rate) && self.starts.len() / JOB > self.chunks.len() {
            self.chunks.push(Arc::new(std::mem::take(&mut self.data)));
        }
    }

    /// The next part for a worker: a chunk once the packet after it is in
    /// (its start known), or what is left at the `end`.
    fn job(&mut self, gi: usize, ri: usize, out_rate: u32, end: bool) -> Option<Job> {
        let n = self.starts.len();
        if !self.in_parts(out_rate) || n == self.sent || (!end && n - self.sent <= JOB) {
            return None;
        }
        let k = self.sent / JOB;
        if k == self.chunks.len() {
            // (the end: the packets after the last full chunk)
            self.chunks.push(Arc::new(std::mem::take(&mut self.data)));
        }
        let (a, b) = (self.sent, (self.sent + JOB).min(n));
        self.sent = b;
        let base = a.saturating_sub(PRIME_MAX + WARM);
        let o0 = self.offsets[base];
        let prev = if base < a { self.chunks.get(k.wrapping_sub(1)).cloned() } else { None };
        let prev_from = if prev.is_some() { o0 - self.offsets[a - JOB] } else { 0 };
        Some(Job {
            gi,
            ri,
            rate: self.rate,
            kind: self.kind.clone(),
            prev,
            prev_from,
            cur: self.chunks[k].clone(),
            offsets: self.offsets[base..=b].iter().map(|o| o - o0).collect(),
            // (with the next packet's start when known: a damaged last packet's length)
            starts: self.starts[base..(b + 1).min(n)].to_vec(),
            warm_from: a.saturating_sub(WARM) - base,
            first: a - base,
            last: b - base,
        })
    }

    /// All its packets' bytes, in order.
    fn bytes(&mut self) -> Vec<u8> {
        if self.chunks.is_empty() {
            return std::mem::take(&mut self.data);
        }
        let mut d = Vec::with_capacity(self.offsets.last().copied().unwrap_or(0));
        for c in self.chunks.drain(..) {
            d.extend_from_slice(&c);
        }
        d.append(&mut self.data);
        d
    }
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
        if st.codec == Codec::Pcm && info.container == super::Container::Ts {
            // LPCM from a transport stream (16-bit samples by then): no decoding needed.
            if let Some(p) = own_lpcm(path, stream, st.sample_rate, st.channels, out_rate, progress[i]) {
                results[i] = Some(Ok(p));
                continue;
            }
        }
        // Decoded a packet at a time, its packets read from the file when needed
        // (transport streams and AVI files may split AC-3 / MP3 frames across
        // packets: those are decoded whole).
        let kind = Kind::of(st).filter(|k| !matches!(info.container, super::Container::Ts | super::Container::Avi) || matches!(k, Kind::Aac(_) | Kind::Pcm(_)));
        let Some(mut kind) = kind else {
            results[i] = Some(decode_whole(path, &info, stream, out_rate, progress[i]));
            continue;
        };
        if let Kind::Aac(a) = &mut kind {
            find_he_aac(path, stream, a);
        }
        let rate = match &kind {
            Kind::Aac(a) => match AacDecoder::new(a) {
                Ok(d) => d.sample_rate,
                Err(e) => {
                    results[i] = Some(Err(e));
                    continue;
                }
            },
            Kind::Opus(_) => 48000,
            Kind::Vorbis(h) => super::vorbis::Decoder::new(&h.0, &h.1).map(|d| d.rate).unwrap_or(0),
            Kind::Ac3 | Kind::Mp3 => 0,
            Kind::Pcm(_) | Kind::Flac(..) => st.sample_rate,
            Kind::Alac(c) => c.rate,
        };
        // Read before (and the file unchanged): its overview and where its packets are.
        if rate == 0 || rate == out_rate {
            if let Some(p) = super::scancache::load(path, &format!("{}{stream}k", kind.name())).and_then(|b| read_kept(&b, path, &kind, out_rate)) {
                progress[i].store(1000, Ordering::Relaxed);
                results[i] = Some(Ok(p));
                continue;
            }
        }
        let skip = if let Kind::Opus(h) = &kind { h.pre_skip as i64 } else { 0 };
        let vorbis = if let Kind::Vorbis(h) = &kind { super::vorbis::Decoder::new(&h.0, &h.1).ok().map(|d| (d, None)) } else { None };
        let frame_len = kind.nominal();
        gathers.push((i, Gather { stream, kind, rate, skip, vorbis, last_len: frame_len, whole: false, frame_len, data: Vec::new(), offsets: vec![0], starts: Vec::new(), next_pos: None, spots: Some(Vec::new()), sent: 0, chunks: Vec::new() }));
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
    // The overview is decoded while the file is still read: each JOB packets
    // of a stream go to a worker as soon as they are in.
    let mut cancelled = false;
    let mut parts: Vec<Vec<Meters>> = gathers.iter().map(|_| Vec::new()).collect();
    let mut enhanced = vec![false; gathers.len()];
    if !gathers.is_empty() {
        let workers = std::thread::available_parallelism().map_or(4, |t| t.get()).clamp(2, 16) - 1;
        let totals: Vec<std::sync::atomic::AtomicUsize> = gathers.iter().map(|_| std::sync::atomic::AtomicUsize::new(usize::MAX)).collect();
        let done: Vec<std::sync::atomic::AtomicUsize> = gathers.iter().map(|_| std::sync::atomic::AtomicUsize::new(0)).collect();
        // (The read never waits for them: the jobs share the packets' bytes.)
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let rx = Mutex::new(rx);
        std::thread::scope(|sc| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let (rx, totals, done) = (&rx, &totals, &done);
                    sc.spawn(move || {
                        let mut out = Vec::new();
                        loop {
                            let job = match rx.lock() {
                                Ok(r) => r.recv(),
                                Err(_) => break,
                            };
                            let Ok(job) = job else { break };
                            if cancel.load(Ordering::Relaxed) {
                                continue;
                            }
                            let (gi, ri, n) = (job.gi, job.ri, job.last - job.first);
                            out.push(job.run());
                            // After the read: 500..1000 as the parts are done.
                            let d = done[gi].fetch_add(n, Ordering::Relaxed) + n;
                            let t = totals[gi].load(Ordering::Relaxed);
                            if t != usize::MAX {
                                progress[ri].store(500 + (d.min(t) * 500 / t.max(1)) as u32, Ordering::Relaxed);
                            }
                        }
                        out
                    })
                })
                .collect();
            loop {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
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
                let Some(gi) = gathers.iter().position(|(_, g)| g.stream == p.stream) else { continue };
                let (i, g) = &mut gathers[gi];
                // The samples it holds, from its headers alone.
                let len = match &g.kind {
                    Kind::Aac(_) => g.frame_len,
                    Kind::Pcm(f) => (p.data.len() / f.frame_bytes()) as i64,
                    Kind::Alac(c) => c.packet_samples(&p.data) as i64,
                    Kind::Flac(..) => super::flac::packet_samples(&p.data) as i64,
                    Kind::Opus(_) => super::opus::packet_samples(&p.data) as i64,
                    Kind::Vorbis(_) => match g.vorbis.as_mut() {
                        Some((d, last)) => match d.block_size(&p.data) {
                            Some(n) => (last.replace(n).map_or(0, |l| l / 4 + n / 4)) as i64,
                            None => 0,
                        },
                        None => 0,
                    },
                    Kind::Ac3 => {
                        if g.rate == 0 {
                            g.rate = super::ac3::probe(&p.data).map_or(0, |x| x.0);
                        }
                        super::ac3::packet_samples(&p.data) as i64
                    }
                    Kind::Mp3 => {
                        let (n, tag, rate) = super::mp3::packet_samples(&p.data);
                        g.whole |= tag && g.starts.is_empty();
                        if g.rate == 0 {
                            g.rate = rate;
                        }
                        n as i64
                    }
                };
                if g.rate == 0 {
                    continue; // (nothing to place it by yet)
                }
                let pos = *g.next_pos.get_or_insert((p.pts * g.rate as f64).round() as i64 - g.skip);
                g.next_pos = Some(pos + len);
                g.last_len = len;
                g.starts.push(pos);
                match (p.pos, g.spots.as_mut()) {
                    (Some(o), Some(s)) if !p.data.is_empty() => s.push((o, p.data.len() as u32)),
                    _ => g.spots = None,
                }
                g.data.extend_from_slice(&p.data);
                g.offsets.push(g.offsets.last().copied().unwrap_or(0) + p.data.len());
                g.added(out_rate);
                progress[*i].store(((p.pts / duration).clamp(0.0, 1.0) * 500.0) as u32, Ordering::Relaxed);
                if let Some(job) = g.job(gi, *i, out_rate, false) {
                    let _ = tx.send(job);
                }
            }

            drop(dmx);
            // The read is done: its key frames kept, the picture's wait over
            // (while the workers finish).
            if !cancelled && !gathers.is_empty() {
                for (stream, times, offsets) in &keys {
                    if !times.is_empty() {
                        super::scancache::store(path, &format!("keys{stream}"), &super::video::keys_body(times, offsets));
                    }
                }
            }
            drop(reading.take());
            if !cancelled {
                for (gi, (i, g)) in gathers.iter_mut().enumerate() {
                    totals[gi].store(g.starts.len(), Ordering::Relaxed);
                    if let Some(job) = g.job(gi, *i, out_rate, true) {
                        let _ = tx.send(job);
                    }
                }
            }
            drop(tx);
            for h in handles {
                for (gi, m, e) in h.join().unwrap_or_default() {
                    parts[gi].push(m);
                    enhanced[gi] |= e;
                }
            }
        });
    }
    if cancelled || cancel.load(Ordering::Relaxed) {
        return streams.iter().map(|_| err("cancelled")).collect();
    }
    for (gi, (i, mut g)) in gathers.into_iter().enumerate() {
        if g.whole {
            results[i] = Some(decode_whole(path, &info, g.stream, out_rate, progress[i]));
            continue;
        }
        let name = g.kind.name();
        let r = if g.starts.is_empty() {
            err("no audio packets")
        } else {
            let frames = (g.starts.last().copied().unwrap_or(0) + g.last_len).max(0) as usize;
            // (Read from the file from now on when every packet's place is known.)
            let bytes = match &g.spots {
                Some(spots) if spots.len() == g.starts.len() && g.sent > 0 => Bytes::File { path: path.to_path_buf(), spots: spots.clone(), file: Mutex::new(None) },
                _ => Bytes::Memory { data: g.bytes(), offsets: std::mem::take(&mut g.offsets) },
            };
            let packets = Packets { kind: g.kind, bytes, starts: g.starts, cache: Mutex::new(Cache::default()), enhanced: AtomicBool::new(false) };
            let made = if enhanced[gi] {
                err(super::ac3::ENHANCED_COUPLING)
            } else if g.sent > 0 {
                // Its overview made while the file was read.
                let (peaks, speech, loud) = Meters::finish(std::mem::take(&mut parts[gi]), frames);
                progress[i].store(1000, Ordering::Relaxed);
                Ok(Pcm { rate: g.rate, peaks, speech, loud, frames, store: Store::Packets(Box::new(packets)) })
            } else {
                finish_stream(packets, g.rate, g.last_len, out_rate, progress[i], cancel)
            };
            made.map(|mut pcm| {
                // Every packet's place known: kept on disk, and read from the file from now on.
                if let (Store::Packets(p), Some(spots)) = (&mut pcm.store, g.spots) {
                    if spots.len() == p.starts.len() {
                        super::scancache::store(path, &format!("{name}{}k", g.stream), &kept_body(pcm.rate, g.frame_len, pcm.frames, &pcm.peaks, &pcm.speech, &pcm.loud, &p.starts, &spots));
                        p.bytes = Bytes::File { path: path.to_path_buf(), spots, file: Mutex::new(None) };
                    }
                }
                pcm
            })
        };
        // AC-3 with enhanced coupling: Windows' decoder (or the notice).
        results[i] = Some(match r {
            Err(e) if e.0 == super::ac3::ENHANCED_COUPLING => decode_whole(path, &info, g.stream, out_rate, progress[i]),
            r => r,
        });
    }
    results.into_iter().map(|r| r.unwrap_or_else(|| err("not decoded"))).collect()
}

/// A stream's overview and its packets' places, as kept on disk.
#[allow(clippy::too_many_arguments)]
fn kept_body(rate: u32, frame_len: i64, frames: usize, peaks: &[u8], speech: &[u8], loud: &[f32], starts: &[i64], spots: &[(u64, u32)]) -> Vec<u8> {
    let mut w = super::scancache::W::new();
    w.u(rate as u64);
    w.u(frame_len as u64);
    w.u(frames as u64);
    w.bytes(peaks);
    w.bytes(speech);
    w.bytes(&loud.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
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
fn read_kept(b: &[u8], path: &Path, kind: &Kind, out_rate: u32) -> Option<Pcm> {
    let mut r = super::scancache::R::new(b);
    let rate = r.u()? as u32;
    let frame_len = r.u()? as i64;
    let frames = r.u()? as usize;
    let peaks = r.bytes()?.to_vec();
    let speech = r.bytes()?.to_vec();
    let lb = r.bytes()?;
    let loud: Vec<f32> = lb.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let n = r.u()? as usize;
    if rate != out_rate || n == 0 || frame_len <= 0 || peaks.len() != frames.div_ceil(PEAK_BLOCK) || speech.len() > frames.div_ceil(SPEECH_BLOCK) || lb.len() % 4 != 0 || loud.len() > frames.div_ceil(super::loudness::step_frames(rate)) {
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
    let packets = Packets { kind: kind.clone(), bytes: Bytes::File { path: path.to_path_buf(), spots, file: Mutex::new(None) }, starts, cache: Mutex::new(Cache::default()), enhanced: AtomicBool::new(false) };
    Some(Pcm { rate, peaks, speech, loud, frames, store: Store::Packets(Box::new(packets)) })
}

/// After demuxing: the waveform overview (or a resampled copy in memory).
fn finish_stream(packets: Packets, rate: u32, last_len: i64, out_rate: u32, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Pcm> {
    let pcm = finish_overview(packets, rate, last_len, out_rate, progress, cancel)?;
    match &pcm.store {
        Store::Packets(p) if p.enhanced.load(Ordering::Relaxed) => Err(super::MediaError(super::ac3::ENHANCED_COUPLING.into())),
        _ => Ok(pcm),
    }
}

fn finish_overview(packets: Packets, rate: u32, last_len: i64, out_rate: u32, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Pcm> {
    let frames = (packets.starts.last().copied().unwrap_or(0) + last_len).max(0) as usize;

    if rate != out_rate {
        // Rare: decode everything, resample, keep in memory.
        let (start, s) = decode_range(&packets, 0, packets.starts.len(), true, |_, _| {});
        if packets.enhanced.load(Ordering::Relaxed) {
            return Err(super::MediaError(super::ac3::ENHANCED_COUPLING.into()));
        }
        let mut f: Vec<f32> = vec![0.0; (start.max(0) as usize) * 2];
        let skip = ((-start).max(0) as usize) * 2;
        f.extend(s.iter().skip(skip).map(|v| *v as f32 / 32767.0));
        let f = resample(&f, rate, out_rate);
        let d: Vec<i16> = f.iter().map(|v| to_i16(*v)).collect();
        let (peaks, speech, loud) = measures(&d, out_rate);
        progress.store(1000, Ordering::Relaxed);
        return Ok(Pcm { rate: out_rate, peaks, speech, loud, frames: d.len() / 2, store: Store::Memory(d) });
    }

    // 2. Overview: decode in parallel segments (each primed by the packet
    //    before it) and keep only the peaks.
    let n = packets.starts.len();
    let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(4).clamp(1, 16);
    let seg = n.div_ceil(threads).max(CHUNK);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let parts: Vec<Meters> = std::thread::scope(|sc| {
        let handles: Vec<_> = (0..n)
            .step_by(seg)
            .map(|first| {
                let (packets, done) = (&packets, &done);
                sc.spawn(move || {
                    let last = (first + seg).min(n);
                    let mut m = Meters::new(rate, packets.starts[first].max(0) as usize);
                    let mut k = first;
                    while k < last {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let e = (k + CHUNK).min(last);
                        decode_range(packets, k, e, false, |f0, d| m.add(f0, d));
                        let total = done.fetch_add(e - k, Ordering::Relaxed) + (e - k);
                        progress.store(500 + (total.min(n) * 500 / n) as u32, Ordering::Relaxed);
                        k = e;
                    }
                    m
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Meters::new(rate, 0))).collect()
    });
    if cancel.load(Ordering::Relaxed) {
        return err("cancelled");
    }
    let (peaks, speech, loud) = Meters::finish(parts, frames);
    progress.store(1000, Ordering::Relaxed);
    Ok(Pcm { rate, peaks, speech, loud, frames, store: Store::Packets(Box::new(packets)) })
}

/// A stream of a video file decoded whole (kept in memory): transport
/// streams' AC-3 / MP3, MP3 with a gapless tag frame, AC-3 with enhanced
/// coupling, and codecs Tiephoid has no decoder of its own for (Windows').
fn decode_whole(path: &Path, info: &super::MediaInfo, stream: usize, out_rate: u32, progress: &AtomicU32) -> Result<Pcm> {
    let Some(st) = info.streams.get(stream) else { return err("no such stream") };
    let nth = info.streams.iter().filter(|s| s.kind == super::StreamKind::Audio && s.index < stream).count();
    match st.codec {
        Codec::Aac => err("missing AAC config"),
        // MPEG Layer III / II (anything else falls through to Windows').
        Codec::Mp3 => own_mp3(path, stream, out_rate, progress).map_or_else(|| decode_with_os(path, nth, st.codec, out_rate, progress), Ok),
        Codec::Ac3 | Codec::Eac3 => match own_ac3(path, stream, out_rate, progress) {
            Ok(p) => Ok(p),
            // Enhanced coupling: Windows' decoder if it can, else the notice for the user.
            Err(e) if e == super::ac3::ENHANCED_COUPLING => decode_with_os(path, nth, st.codec, out_rate, progress).map_err(|_| super::MediaError(e)),
            Err(_) => decode_with_os(path, nth, st.codec, out_rate, progress),
        },
        Codec::Opus => own_opus(path, stream, &st.extradata, out_rate, progress).map_or_else(|| decode_with_os(path, nth, st.codec, out_rate, progress), Ok),
        // (Floor 0 streams fall through to Windows'.)
        Codec::Vorbis => own_vorbis(path, stream, &st.extradata, out_rate, progress).map_or_else(|| decode_with_os(path, nth, st.codec, out_rate, progress), Ok),
        // No decoder of our own: Windows' (it reads the file itself).
        c => decode_with_os(path, nth, c, out_rate, progress),
    }
}

/// An audio-only file, decoded fully: stereo at `out_rate`, kept in memory.
fn decode_file(path: &Path, out_rate: u32, progress: &AtomicU32) -> Result<Pcm> {
    let (rate, ch, s) = super::audiofile::decode(path, &|f| progress.store((f * 900.0) as u32, Ordering::Relaxed))?;
    Ok(stereo_pcm(rate, ch, &s, out_rate, progress))
}

/// Samples that begin at `t` seconds, from 0 on: silence first, or (begun
/// before the picture) without what comes before it.
fn placed(t: f64, rate: u32, ch: u16, s: &[f32]) -> Vec<f32> {
    let n = (t.abs() * rate as f64).round() as usize * ch.max(1) as usize;
    if t < 0.0 {
        return s.get(n..).unwrap_or(&[]).to_vec();
    }
    let mut all = vec![0f32; n];
    all.extend_from_slice(s);
    all
}

/// LPCM from a transport stream (its packets are 16-bit little-endian
/// samples), placed from its first time stamp.
fn own_lpcm(path: &Path, stream: usize, rate: u32, ch: u16, out_rate: u32, progress: &AtomicU32) -> Option<Pcm> {
    let mut dmx = super::open(path).ok()?;
    let mut first: Option<f64> = None;
    let mut s: Vec<f32> = Vec::new();
    while let Some(p) = dmx.next_packet().ok()? {
        if p.stream == stream {
            first.get_or_insert(p.pts);
            s.extend(p.data.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0));
        }
    }
    let first = first.filter(|_| rate > 0)?;
    Some(stereo_pcm(rate, ch, &placed(first, rate, ch, &s), out_rate, progress))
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
    let all = placed(first.unwrap_or(0.0), rate, ch, &s);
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
    let all = placed(first.unwrap_or(0.0), rate, ch, &s);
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
        let (l, r) = fold(f);
        st.push(l);
        st.push(r);
    }
    let st = if rate != out_rate { resample(&st, rate, out_rate) } else { st };
    let d: Vec<i16> = st.iter().map(|v| to_i16(*v)).collect();
    let (peaks, speech, loud) = measures(&d, out_rate);
    progress.store(1000, Ordering::Relaxed);
    Pcm { rate: out_rate, peaks, speech, loud, frames: d.len() / 2, store: Store::Memory(d) }
}

/// One frame in WAV / OS channel order (L, R, C, LFE, Ls, Rs) folded to stereo.
fn fold(f: &[f32]) -> (f32, f32) {
    match f.len() {
        0 => (0.0, 0.0),
        1 => (f[0], f[0]),
        2 => (f[0], f[1]),
        _ => {
            let c = f.get(2).copied().unwrap_or(0.0) * 0.707;
            // (Five have no LFE before the surrounds, seven a centre one.)
            let at = [4, 3, 4, 5][f.len() & 3];
            let (ls, rs) = (f.get(at).copied().unwrap_or(0.0), f.get(at + 1).copied().unwrap_or(0.0));
            ((f[0] + c + 0.707 * ls) * 0.5, (f[1] + c + 0.707 * rs) * 0.5)
        }
    }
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

    /// Opus, Vorbis, AC-3, E-AC-3 and MP3 in a video file are decoded a
    /// packet at a time (read from the file when needed, kept in the media
    /// cache) and sound as one decode of the whole stream: the same samples
    /// (AC-3 within its random dither), and the same opened again.
    #[test]
    fn packet_at_a_time_matches_the_whole_stream() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs");
        for (name, min_db) in [("long_opus.mkv", 120.0), ("long_vorbis.mkv", 120.0), ("long_ac3.mkv", 65.0), ("long_eac3.mkv", 65.0), ("long_mp3.mkv", 120.0)] {
            let path = dir.join(name);
            let info = super::super::probe(&path).unwrap();
            let s = info.streams.iter().find(|s| s.kind == super::super::StreamKind::Audio).unwrap().index;
            let read = |p: &Pcm| {
                let mut v = vec![0i16; (p.frames() + 2000) * 2];
                p.read(-1000, &mut v);
                v
            };
            let whole = decode_whole(&path, &info, s, 48000, &AtomicU32::new(0)).unwrap();
            let first = decode_stream(&path, s, 48000, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
            let again = decode_stream(&path, s, 48000, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
            assert!(first.reads_from_file() && again.reads_from_file(), "{name}: not read from the file");
            assert_eq!((again.frames(), &again.peaks), (first.frames(), &first.peaks), "{name}: opened again");
            assert_eq!(read(&again), read(&first), "{name}: opened again");
            let (a, b) = (read(&whole), read(&first));
            assert!(whole.frames().abs_diff(first.frames()) <= 1152, "{name}: {} frames, whole {}", first.frames(), whole.frames());
            let (mut sig, mut err) = (0f64, 0f64);
            for (x, y) in a.iter().zip(&b) {
                sig += (*x as f64).powi(2);
                err += (*x as f64 - *y as f64).powi(2);
            }
            let db = 10.0 * (sig / err.max(1e-9)).log10();
            // The speech levels found in parallel pieces with the overview are
            // those of the whole decode (within a step or two at the joins).
            assert_eq!(first.speech.len(), first.frames().div_ceil(SPEECH_BLOCK), "{name}");
            let worst = first.speech.iter().zip(&whole.speech).filter(|(_, w)| speech_db(**w) > -90.0).map(|(a, w)| a.abs_diff(*w)).max().unwrap_or(0);
            assert!(worst <= 2, "{name}: speech levels {worst} steps apart");
            // The same for the 100 ms loudness steps (within 2 %, away from the very start).
            assert_eq!(first.loud.len(), whole.loud.len(), "{name}");
            let off = first.loud.iter().zip(&whole.loud).skip(2).filter(|(_, w)| **w > 1e-6).map(|(a, w)| (a / w - 1.0).abs()).fold(0f32, f32::max);
            assert!(off < 0.02, "{name}: loudness steps {off} apart");
            println!("{name}: {db:.1} dB, {} frames", first.frames());
            assert!(db >= min_db, "{name}: {db:.1} dB from the whole stream's decode");
        }
    }

    /// TIEPHOID_STREAM_BENCH=<file>: its first sound stream decoded whole
    /// (as before) and a packet at a time (first open, again).
    #[test]
    fn packet_at_a_time_bench() {
        let Ok(f) = std::env::var("TIEPHOID_STREAM_BENCH") else { return };
        let path = std::path::Path::new(&f);
        let info = super::super::probe(path).unwrap();
        let s = info.streams.iter().find(|s| s.kind == super::super::StreamKind::Audio).unwrap().index;
        let t = std::time::Instant::now();
        let w = decode_whole(path, &info, s, 48000, &AtomicU32::new(0)).unwrap();
        println!("whole: {:?}, {:.1} MB held", t.elapsed(), w.held_bytes() as f64 / 1e6);
        drop(w);
        for round in ["first", "again"] {
            let t = std::time::Instant::now();
            let p = decode_stream(path, s, 48000, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
            println!("{round}: {:?}, {:.2} MB held", t.elapsed(), p.held_bytes() as f64 / 1e6);
            let t = std::time::Instant::now();
            let mut out = vec![0i16; 48000 * 2];
            p.read(600 * 48000, &mut out);
            println!("  one second from the middle: {:?}", t.elapsed());
        }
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
        // (At its own rate, else it is held in memory.)
        let rate = if std::env::var("TIEPHOID_AUDIO_RATE").is_ok_and(|r| r == "44100") { 44100 } else { 48000 };
        let pcm = decode_stream(path, stream, rate, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        println!("overview of {:.0} s in {:?}", pcm.duration(), t0.elapsed());
        let Store::Packets(p) = &pcm.store else { panic!("expected streaming store") };
        println!("compressed in memory: {:.1} MB (decoded would be {:.1} MB)", match &p.bytes { Bytes::Memory { data, .. } => data.len(), Bytes::File { .. } => 0 } as f64 / 1e6, pcm.frames() as f64 * 4.0 / 1e6);
        // reference: everything decoded in one go (first 60 s)
        let last = p.starts.partition_point(|s| *s < 60 * 48000).min(p.starts.len());
        let (start, reference) = decode_range(p, 0, last, true, |_, _| {});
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
