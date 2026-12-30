// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! AAC-LC decoder (ISO/IEC 14496-3 subpart 4, GA). Supports SCE/CPE/LFE,
//! long/short windows, sine/KBD windows, section + scalefactor data,
//! pulse data, M/S and intensity stereo, PNS and TNS. Output is f32 in
//! [-1, 1], interleaved, 1024 samples per channel per frame.

use super::aac_tables as t;
use super::bits::BitReader;
use super::mdct::Imdct;
use super::{err, AudioSpecificConfig, Result};
use std::f64::consts::PI;

const LONG_START: u8 = 1;
const EIGHT_SHORT: u8 = 2;
const LONG_STOP: u8 = 3;

const ZERO_HCB: u8 = 0;
const NOISE_HCB: u8 = 13;
const INTENSITY_HCB2: u8 = 14;
const INTENSITY_HCB: u8 = 15;

/// Binary decoding tree: node = [child0, child1]; child >= 0 is a node,
/// child < 0 is a leaf encoding symbol `-(child + 1)`.
struct Tree {
    nodes: Vec<[i32; 2]>,
    /// The first FAST bits looked up at once: (symbol, length) for codes
    /// that short; (node reached, 0) to go on bit by bit; (-1, 0) invalid.
    fast: Vec<(i32, u8)>,
}

const FAST: u32 = 9;

impl Tree {
    fn build(codes: &[u32], lens: &[u8]) -> Tree {
        let mut nodes = vec![[0i32; 2]];
        for (sym, (&code, &len)) in codes.iter().zip(lens).enumerate() {
            let mut node = 0usize;
            for b in (0..len).rev() {
                let bit = ((code >> b) & 1) as usize;
                if b == 0 {
                    nodes[node][bit] = -(sym as i32) - 1;
                } else {
                    if nodes[node][bit] <= 0 {
                        nodes.push([0, 0]);
                        nodes[node][bit] = (nodes.len() - 1) as i32;
                    }
                    node = nodes[node][bit] as usize;
                }
            }
        }
        let fast = (0..1u32 << FAST)
            .map(|p| {
                let mut node = 0usize;
                for i in 0..FAST {
                    let next = nodes[node][((p >> (FAST - 1 - i)) & 1) as usize];
                    if next < 0 {
                        return (-next - 1, (i + 1) as u8);
                    }
                    if next == 0 {
                        return (-1, 0);
                    }
                    node = next as usize;
                }
                (node as i32, 0)
            })
            .collect();
        Tree { nodes, fast }
    }

    #[inline]
    fn decode(&self, r: &mut BitReader) -> Result<usize> {
        let (v, len) = self.fast[r.peek(FAST) as usize];
        if len > 0 {
            r.skip(len as usize);
            return Ok(v as usize);
        }
        if v < 0 {
            return err("invalid Huffman code");
        }
        r.skip(FAST as usize);
        let mut node = v as usize;
        for _ in FAST..32 {
            let next = self.nodes[node][r.bit() as usize];
            if next < 0 {
                return Ok((-next - 1) as usize);
            }
            if next == 0 {
                return err("invalid Huffman code");
            }
            node = next as usize;
        }
        err("Huffman code too long")
    }
}

struct Tables {
    sf: Tree,
    spec: Vec<Tree>,
    sine_long: Vec<f32>,
    sine_short: Vec<f32>,
    kbd_long: Vec<f32>,
    kbd_short: Vec<f32>,
    pow43: Vec<f32>,
    /// The scalefactor gain 2^((sf - 100) / 4) for sf 0..=255.
    gain: Vec<f32>,
}

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..60 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < 1e-12 * sum {
            break;
        }
    }
    sum
}

/// Full-length (n) KBD window.
fn kbd(n: usize, alpha: f64) -> Vec<f32> {
    let half = n / 2;
    let w: Vec<f64> = (0..=half)
        .map(|i| {
            let r = (2.0 * i as f64 / half as f64) - 1.0;
            bessel_i0(PI * alpha * (1.0 - r * r).max(0.0).sqrt())
        })
        .collect();
    let total: f64 = w.iter().sum();
    let mut out = vec![0f32; n];
    let mut acc = 0.0;
    for i in 0..half {
        acc += w[i];
        let v = (acc / total).sqrt() as f32;
        out[i] = v;
        out[n - 1 - i] = v;
    }
    out
}

fn sine(n: usize) -> Vec<f32> {
    (0..n).map(|i| (PI / n as f64 * (i as f64 + 0.5)).sin() as f32).collect()
}

impl Tables {
    fn new() -> Self {
        let sf = Tree::build(&t::SF_CODES, &t::SF_BITS);
        let spec = (0..11)
            .map(|i| {
                let codes: Vec<u32> = t::SPECTRAL_CODES[i].iter().map(|c| *c as u32).collect();
                Tree::build(&codes, t::SPECTRAL_BITS[i])
            })
            .collect();
        Tables {
            sf,
            spec,
            sine_long: sine(2048),
            sine_short: sine(256),
            kbd_long: kbd(2048, 4.0),
            kbd_short: kbd(256, 6.0),
            pow43: (0..8192).map(|i| (i as f64).powf(4.0 / 3.0) as f32).collect(),
            gain: (0..256).map(|s| 2f32.powf(0.25 * (s - 100) as f32)).collect(),
        }
    }
}

fn tables() -> &'static Tables {
    static T: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
    T.get_or_init(Tables::new)
}

#[derive(Clone, Default)]
struct IcsInfo {
    window_sequence: u8,
    window_shape: u8,
    max_sfb: usize,
    num_windows: usize,
    /// Number of windows in each group.
    group_len: Vec<usize>,
}

#[derive(Clone, Copy, Default)]
struct TnsFilter {
    length: usize,
    order: usize,
    direction: bool,
    lpc: [f32; 21],
}

/// One decoded channel's spectrum + side info, before the filterbank.
struct ChannelData {
    ics: IcsInfo,
    /// Section codebook per (group, sfb).
    cb: Vec<[u8; 64]>,
    /// Scalefactor / intensity position / noise energy per (group, sfb).
    sf: Vec<[i32; 64]>,
    spec: [f32; 1024],
    tns: Vec<Vec<TnsFilter>>, // per window
}

impl ChannelData {
    fn new() -> Self {
        ChannelData { ics: IcsInfo::default(), cb: Vec::new(), sf: Vec::new(), spec: [0.0; 1024], tns: Vec::new() }
    }
}

struct ChannelState {
    overlap: [f32; 1024],
    prev_shape: u8,
}

pub struct AacDecoder {
    pub sample_rate: u32,
    pub channels: usize,
    sf_index: usize,
    states: Vec<ChannelState>,
    imdct_long: Imdct,
    imdct_short: Imdct,
    rng: u32,
    /// HE-AAC: the replication of each element, once it was in a frame.
    sbr: Option<Vec<super::aac_sbr::Sbr>>,
    headers: Vec<Option<super::aac_sbr::Header>>,
    /// It has parametric stereo.
    stereo: bool,
    /// The next frame's number in the stream.
    frame: usize,
    /// The replication gives the core's own rate.
    half: bool,
    /// Scratch
    buf: Vec<f32>,
}

impl AacDecoder {
    pub fn new(asc: &AudioSpecificConfig) -> Result<Self> {
        if asc.object_type != 2 && asc.object_type != 1 && asc.object_type != 4 {
            return err(format!("AAC object type {} not supported (AAC-LC only)", asc.object_type));
        }
        if asc.frame_length != 1024 {
            return err("960-sample AAC frames are not supported");
        }
        let sf_index = t_index(asc.sample_rate);
        let channels = match asc.channels {
            0 => 2, // PCE-defined; assume stereo
            1..=6 => asc.channels as usize,
            7 => 8,
            c => return err(format!("AAC channel configuration {c} not supported")),
        };
        let channels = if asc.ps && channels == 1 { 2 } else { channels };
        tables(); // build tables up front
        Ok(AacDecoder {
            sample_rate: asc.output_rate(),
            channels,
            sf_index,
            states: (0..channels).map(|_| ChannelState { overlap: [0.0; 1024], prev_shape: 0 }).collect(),
            imdct_long: Imdct::new(2048),
            imdct_short: Imdct::new(256),
            rng: 0x1F2E_3D4C,
            sbr: asc.sbr.then(Vec::new),
            headers: Vec::new(),
            stereo: asc.ps,
            frame: 0,
            half: asc.sbr_half,
            buf: vec![0.0; 2048],
        })
    }

    /// Decode one raw AAC frame (an access unit) into interleaved f32.
    pub fn decode(&mut self, data: &[u8], out: &mut Vec<f32>) -> Result<()> {
        let mut data = data;
        // Tolerate ADTS framing.
        if data.len() > 7 && data[0] == 0xFF && data[1] & 0xF0 == 0xF0 {
            let hdr = if data[1] & 1 == 0 { 9 } else { 7 };
            data = &data[hdr.min(data.len())..];
        }
        let mut r = BitReader::new(data);
        let mut decoded: Vec<ChannelData> = Vec::with_capacity(self.channels);
        // Each element's first channel, and its replication data.
        let mut elements: Vec<(usize, Vec<u8>)> = Vec::new();
        loop {
            if r.bits_left() < 3 {
                break;
            }
            let id = r.f(3);
            match id {
                0 | 3 => {
                    // SCE / LFE
                    r.f(4);
                    let mut c = ChannelData::new();
                    self.read_ics(&mut r, &mut c, false)?;
                    elements.push((decoded.len(), Vec::new()));
                    decoded.push(c);
                }
                1 => {
                    // CPE
                    r.f(4);
                    let common = r.flag();
                    let mut l = ChannelData::new();
                    let mut rch = ChannelData::new();
                    let mut ms_mask = 0;
                    let mut ms_used = Vec::new();
                    if common {
                        l.ics = self.read_ics_info(&mut r)?;
                        rch.ics = l.ics.clone();
                        ms_mask = r.f(2);
                        if ms_mask == 1 {
                            for _ in 0..l.ics.group_len.len() {
                                let mut g = [false; 64];
                                for flag in g.iter_mut().take(l.ics.max_sfb) {
                                    *flag = r.flag();
                                }
                                ms_used.push(g);
                            }
                        }
                    }
                    self.read_ics(&mut r, &mut l, common)?;
                    self.read_ics(&mut r, &mut rch, common)?;
                    if common {
                        self.stereo(&mut l, &mut rch, ms_mask, &ms_used);
                    }
                    elements.push((decoded.len(), Vec::new()));
                    decoded.push(l);
                    decoded.push(rch);
                }
                2 => return err("AAC coupling channel elements are not supported"),
                4 => {
                    // DSE
                    r.f(4);
                    let align = r.flag();
                    let mut cnt = r.f(8) as usize;
                    if cnt == 255 {
                        cnt += r.f(8) as usize;
                    }
                    if align {
                        r.byte_align();
                    }
                    r.skip(cnt * 8);
                }
                5 => return err("AAC program config element in stream is not supported"),
                6 => {
                    // FIL: nothing, or HE-AAC's replication of the element before
                    let mut cnt = r.f(4) as usize;
                    if cnt == 15 {
                        cnt += r.f(8) as usize - 1;
                    }
                    match elements.last_mut().filter(|e| self.sbr.is_some() && cnt > 0 && matches!(r.peek(4), 13 | 14) && e.1.is_empty()) {
                        Some(e) if r.bits_left() >= cnt * 8 => e.1 = (0..cnt).map(|_| r.f(8) as u8).collect(),
                        _ => r.skip(cnt * 8),
                    }
                }
                _ => break, // END
            }
        }
        if decoded.is_empty() {
            return err("AAC frame has no audio elements");
        }

        if self.sbr.is_some() {
            return self.replicate(decoded, elements, out);
        }

        // Filterbank per channel.
        let n_out = decoded.len().min(self.channels);
        let base = out.len();
        out.resize(base + 1024 * self.channels, 0.0);
        let mut pcm = [0f32; 1024];
        for (ch, mut c) in decoded.into_iter().enumerate().take(n_out) {
            self.apply_tns(&mut c);
            self.filterbank(ch, &c, &mut pcm);
            for i in 0..1024 {
                out[base + i * self.channels + ch] = pcm[i] * (1.0 / 32768.0);
            }
        }
        Ok(())
    }

    /// Told before the first packet when that isn't the stream's own first:
    /// HE-AAC's header comes only now and then. (From the stream's start, what
    /// comes before the first header has the core's sound alone.)
    /// `frame`: how many came before.
    pub fn starts_inside(&mut self, asc: &AudioSpecificConfig, frame: usize) {
        if frame > asc.sbr_from {
            self.headers = asc.sbr_headers.clone();
        }
        self.frame = frame;
    }

    /// Whether the packets so far had all the next ones build on (`starts_inside`).
    pub fn settled(&self) -> bool {
        self.sbr.as_ref().is_none_or(|s| s.iter().all(|s| s.settled(self.stereo)))
    }

    /// HE-AAC: the core's sound with its high half rebuilt, at twice the rate.
    fn replicate(&mut self, decoded: Vec<ChannelData>, elements: Vec<(usize, Vec<u8>)>, out: &mut Vec<f32>) -> Result<()> {
        let n = decoded.len();
        let mut pcm = vec![[0f32; 1024]; n];
        for (ch, (mut c, pcm)) in decoded.into_iter().zip(&mut pcm).enumerate().take(self.states.len()) {
            self.apply_tns(&mut c);
            self.filterbank(ch, &c, pcm);
        }
        let mut sbr = self.sbr.take().unwrap_or_default();
        let base = out.len();
        out.resize(base + (2048 >> self.half as usize) * self.channels, 0.0);
        let mut made = [Vec::new(), Vec::new()];
        let mut ch = 0;
        for (e, (first, data)) in elements.iter().enumerate() {
            let next = elements.get(e + 1).map_or(n, |x| x.0);
            let count = next - first;
            let header = self.headers.get(e).copied().flatten();
            if sbr.len() <= e {
                sbr.push(super::aac_sbr::Sbr::new(self.sample_rate << self.half as u32, count, header, self.half).starts_at(self.frame));
            }
            let s = &mut sbr[e];
            if s.channels() != count {
                *s = super::aac_sbr::Sbr::new(self.sample_rate << self.half as u32, count, header, self.half).starts_at(self.frame);
            }
            // (Data that can't be read: the frame has the core's sound alone.)
            let _ = s.read(data);
            let core: Vec<&[f32]> = pcm[*first..next].iter().map(|p| &p[..]).collect();
            let given = s.process(&core, &mut made);
            // One channel where the stream was said to have two: on both sides.
            let sides = if n == 1 && self.channels == 2 { 2 } else { given };
            for k in 0..sides.min(self.channels.saturating_sub(ch)) {
                let from = &made[k.min(given - 1)];
                for (o, v) in out[base + ch + k..].iter_mut().step_by(self.channels).zip(from) {
                    *o = v * (1.0 / 32768.0);
                }
            }
            ch += sides;
        }
        self.sbr = Some(sbr);
        self.frame += 1;
        Ok(())
    }

    fn swb(&self, short: bool) -> &'static [u16] {
        if short {
            t::SWB_128[self.sf_index]
        } else {
            t::SWB_1024[self.sf_index]
        }
    }

    fn read_ics_info(&self, r: &mut BitReader) -> Result<IcsInfo> {
        r.f(1); // reserved
        let mut ics = IcsInfo { window_sequence: r.f(2) as u8, window_shape: r.f(1) as u8, ..Default::default() };
        if ics.window_sequence == EIGHT_SHORT {
            ics.max_sfb = r.f(4) as usize;
            let grouping = r.f(7);
            ics.num_windows = 8;
            ics.group_len = vec![1];
            for i in 0..7 {
                if grouping & (1 << (6 - i)) != 0 {
                    *ics.group_len.last_mut().unwrap() += 1;
                } else {
                    ics.group_len.push(1);
                }
            }
        } else {
            ics.max_sfb = r.f(6) as usize;
            ics.num_windows = 1;
            ics.group_len = vec![1];
            if r.flag() {
                return err("AAC Main prediction is not supported");
            }
        }
        let bands = self.swb(ics.window_sequence == EIGHT_SHORT).len() - 1;
        if ics.max_sfb > bands {
            return err("max_sfb exceeds band count");
        }
        Ok(ics)
    }

    fn read_ics(&mut self, r: &mut BitReader, c: &mut ChannelData, common: bool) -> Result<()> {
        let global_gain = r.f(8) as i32;
        if !common {
            c.ics = self.read_ics_info(r)?;
        }
        let short = c.ics.window_sequence == EIGHT_SHORT;
        let groups = c.ics.group_len.len();
        let max_sfb = c.ics.max_sfb;

        // --- section data
        c.cb = vec![[0u8; 64]; groups];
        let (sect_bits, esc) = if short { (3, 7) } else { (5, 31) };
        for g in 0..groups {
            let mut k = 0;
            while k < max_sfb {
                let cb = r.f(4) as u8;
                if cb == 12 {
                    return err("reserved AAC codebook");
                }
                let mut len = 0;
                loop {
                    let inc = r.f(sect_bits) as usize;
                    len += inc;
                    if inc != esc {
                        break;
                    }
                    if r.bits_left() == 0 {
                        return err("truncated section data");
                    }
                }
                if len == 0 || k + len > max_sfb {
                    return err("section exceeds max_sfb");
                }
                for sfb in k..k + len {
                    c.cb[g][sfb] = cb;
                }
                k += len;
            }
        }

        // --- scalefactors
        let tb = tables();
        c.sf = vec![[0i32; 64]; groups];
        let mut sf = global_gain;
        let mut is_pos = 0;
        let mut noise = global_gain - 90;
        let mut noise_pcm = true;
        for g in 0..groups {
            for sfb in 0..max_sfb {
                match c.cb[g][sfb] {
                    ZERO_HCB => c.sf[g][sfb] = 0,
                    INTENSITY_HCB | INTENSITY_HCB2 => {
                        is_pos += tb.sf.decode(r)? as i32 - 60;
                        c.sf[g][sfb] = is_pos;
                    }
                    NOISE_HCB => {
                        if noise_pcm {
                            noise_pcm = false;
                            noise += r.f(9) as i32 - 256;
                        } else {
                            noise += tb.sf.decode(r)? as i32 - 60;
                        }
                        c.sf[g][sfb] = noise;
                    }
                    _ => {
                        sf += tb.sf.decode(r)? as i32 - 60;
                        if !(0..=255).contains(&sf) {
                            return err("scalefactor out of range");
                        }
                        c.sf[g][sfb] = sf;
                    }
                }
            }
        }

        // --- pulse / tns / gain control
        let mut pulse: Option<(usize, Vec<(usize, i32)>)> = None;
        if r.flag() {
            if short {
                return err("pulse data with short windows");
            }
            let n = r.f(2) as usize + 1;
            let start = r.f(6) as usize;
            let v = (0..n).map(|_| (r.f(5) as usize, r.f(4) as i32)).collect();
            pulse = Some((start, v));
        }
        c.tns = vec![Vec::new(); c.ics.num_windows];
        if r.flag() {
            self.read_tns(r, c)?;
        }
        if r.flag() {
            return err("AAC gain control (SSR) is not supported");
        }

        // --- spectral data
        c.spec = [0.0; 1024];
        let swb = self.swb(short);
        let mut q = [0i32; 1024];
        let mut win = 0;
        for g in 0..groups {
            let glen = c.ics.group_len[g];
            for sfb in 0..max_sfb {
                let cb = c.cb[g][sfb];
                let (lo, hi) = (swb[sfb] as usize, swb[sfb + 1] as usize);
                if cb == ZERO_HCB || cb >= NOISE_HCB {
                    continue;
                }
                let tree = &tb.spec[cb as usize - 1];
                let dim = if cb < 5 { 4 } else { 2 };
                let unsigned = matches!(cb, 3 | 4 | 7 | 8 | 9 | 10 | 11);
                for w in 0..glen {
                    let off = (win + w) * 128;
                    let mut k = lo;
                    while k < hi {
                        let idx = tree.decode(r)? as i32;
                        let mut v = [0i32; 4];
                        match cb {
                            1 | 2 => {
                                v = [idx / 27 - 1, (idx / 9) % 3 - 1, (idx / 3) % 3 - 1, idx % 3 - 1];
                            }
                            3 | 4 => v = [idx / 27, (idx / 9) % 3, (idx / 3) % 3, idx % 3],
                            5 | 6 => {
                                v[0] = idx / 9 - 4;
                                v[1] = idx % 9 - 4;
                            }
                            7 | 8 => {
                                v[0] = idx / 8;
                                v[1] = idx % 8;
                            }
                            9 | 10 => {
                                v[0] = idx / 13;
                                v[1] = idx % 13;
                            }
                            _ => {
                                v[0] = idx / 17;
                                v[1] = idx % 17;
                            }
                        }
                        if unsigned {
                            for x in v.iter_mut().take(dim) {
                                if *x != 0 && r.flag() {
                                    *x = -*x;
                                }
                            }
                        }
                        if cb == 11 {
                            for x in v.iter_mut().take(2) {
                                if x.abs() == 16 {
                                    let mut n = 0;
                                    while r.flag() {
                                        n += 1;
                                        if n > 8 {
                                            return err("invalid escape sequence");
                                        }
                                    }
                                    let mag = (1 << (n + 4)) + r.f(n + 4) as i32;
                                    *x = if *x < 0 { -mag } else { mag };
                                }
                            }
                        }
                        let base = if short { off + k } else { k };
                        for (j, x) in v.iter().enumerate().take(dim) {
                            q[base + j] = *x;
                        }
                        k += dim;
                    }
                }
            }
            win += glen;
        }

        if let Some((start, pulses)) = pulse {
            let mut k = *swb.get(start).unwrap_or(&0) as usize;
            for (off, amp) in pulses {
                k += off;
                if k >= 1024 {
                    return err("pulse offset out of range");
                }
                if q[k] > 0 {
                    q[k] += amp;
                } else {
                    q[k] -= amp;
                }
            }
        }

        // --- inverse quantisation + scaling (+ PNS)
        let mut win = 0;
        for g in 0..groups {
            let glen = c.ics.group_len[g];
            for sfb in 0..max_sfb {
                let (lo, hi) = (swb[sfb] as usize, swb[sfb + 1] as usize);
                let cb = c.cb[g][sfb];
                for w in 0..glen {
                    let off = if short { (win + w) * 128 } else { 0 };
                    if cb == NOISE_HCB {
                        let mut energy = 0f32;
                        for k in lo..hi {
                            self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                            let v = (self.rng as i32) as f32;
                            c.spec[off + k] = v;
                            energy += v * v;
                        }
                        let scale = 2f32.powf(0.25 * c.sf[g][sfb] as f32) / energy.max(1e-30).sqrt();
                        for k in lo..hi {
                            c.spec[off + k] *= scale;
                        }
                    } else if cb != ZERO_HCB && cb < NOISE_HCB {
                        let gain = tb.gain[c.sf[g][sfb] as usize];
                        for (o, &v) in c.spec[off + lo..off + hi].iter_mut().zip(&q[off + lo..off + hi]) {
                            let a = v.unsigned_abs() as usize;
                            let m = match tb.pow43.get(a) {
                                Some(m) => *m,
                                None => (a as f32).powf(4.0 / 3.0),
                            };
                            // the sign set from v's without a branch (signs are random)
                            *o = f32::from_bits((m * gain).to_bits() | (v as u32 & 0x8000_0000));
                        }
                    }
                }
            }
            win += glen;
        }
        Ok(())
    }

    fn read_tns(&self, r: &mut BitReader, c: &mut ChannelData) -> Result<()> {
        let short = c.ics.window_sequence == EIGHT_SHORT;
        let (nf_bits, len_bits, ord_bits) = if short { (1, 4, 3) } else { (2, 6, 5) };
        for w in 0..c.ics.num_windows {
            let n_filt = r.f(nf_bits);
            if n_filt == 0 {
                continue;
            }
            let coef_res = r.f(1);
            for _ in 0..n_filt {
                let mut f = TnsFilter { length: r.f(len_bits) as usize, order: r.f(ord_bits) as usize, ..Default::default() };
                if f.order > 20 {
                    return err("TNS order too high");
                }
                if f.order > 0 {
                    f.direction = r.flag();
                    let compress = r.f(1);
                    let res_bits = coef_res + 3;
                    let bits = res_bits - compress;
                    let iqfac = ((1 << (res_bits - 1)) as f64 - 0.5) / (PI / 2.0);
                    let iqfac_m = ((1 << (res_bits - 1)) as f64 + 0.5) / (PI / 2.0);
                    let mut parcor = [0f64; 20];
                    for p in parcor.iter_mut().take(f.order) {
                        let raw = r.f(bits) as i32;
                        // sign-extend `bits` wide value
                        let v = if raw & (1 << (bits - 1)) != 0 { raw - (1 << bits) } else { raw };
                        *p = (v as f64 / if v >= 0 { iqfac } else { iqfac_m }).sin();
                    }
                    // PARCOR -> LPC (step-up recursion)
                    let mut a = [0f64; 21];
                    a[0] = 1.0;
                    for m in 1..=f.order {
                        let mut b = a;
                        for i in 1..m {
                            b[i] = a[i] + parcor[m - 1] * a[m - i];
                        }
                        b[m] = parcor[m - 1];
                        a = b;
                    }
                    for i in 0..=f.order {
                        f.lpc[i] = a[i] as f32;
                    }
                }
                c.tns[w].push(f);
            }
        }
        Ok(())
    }

    fn apply_tns(&self, c: &mut ChannelData) {
        let short = c.ics.window_sequence == EIGHT_SHORT;
        let swb = self.swb(short);
        let num_swb = swb.len() - 1;
        let max_bands = if short { t::TNS_MAX_BANDS_128[self.sf_index] } else { t::TNS_MAX_BANDS_1024[self.sf_index] } as usize;
        let lim = max_bands.min(c.ics.max_sfb);
        for w in 0..c.ics.num_windows {
            let off = if short { w * 128 } else { 0 };
            let mut top = num_swb;
            for f in &c.tns[w] {
                let bottom = top.saturating_sub(f.length);
                if f.order > 0 {
                    let start = swb[bottom.min(lim)] as usize;
                    let end = swb[top.min(lim)] as usize;
                    if end > start {
                        let s = &mut c.spec[off + start..off + end];
                        let n = s.len();
                        let ord = f.order;
                        if f.direction {
                            for m in (0..n).rev() {
                                let mut y = s[m];
                                for i in 1..=ord.min(n - 1 - m) {
                                    y -= f.lpc[i] * s[m + i];
                                }
                                s[m] = y;
                            }
                        } else {
                            for m in 0..n {
                                let mut y = s[m];
                                for i in 1..=ord.min(m) {
                                    y -= f.lpc[i] * s[m - i];
                                }
                                s[m] = y;
                            }
                        }
                    }
                }
                top = bottom;
            }
        }
    }

    fn stereo(&self, l: &mut ChannelData, r: &mut ChannelData, ms_mask: u32, ms_used: &[[bool; 64]]) {
        let short = l.ics.window_sequence == EIGHT_SHORT;
        let swb = self.swb(short);
        let mut win = 0;
        for g in 0..l.ics.group_len.len() {
            let glen = l.ics.group_len[g];
            for sfb in 0..l.ics.max_sfb {
                let used = ms_mask == 2 || (ms_mask == 1 && ms_used.get(g).map(|u| u[sfb]).unwrap_or(false));
                let (lo, hi) = (swb[sfb] as usize, swb[sfb + 1] as usize);
                let rcb = r.cb[g][sfb];
                for w in 0..glen {
                    let off = if short { (win + w) * 128 } else { 0 };
                    if rcb == INTENSITY_HCB || rcb == INTENSITY_HCB2 {
                        let mut scale = 0.5f32.powf(0.25 * r.sf[g][sfb] as f32);
                        if rcb == INTENSITY_HCB2 {
                            scale = -scale;
                        }
                        if ms_mask == 1 && used {
                            scale = -scale;
                        }
                        for k in lo..hi {
                            r.spec[off + k] = l.spec[off + k] * scale;
                        }
                    } else if used && l.cb[g][sfb] != NOISE_HCB && rcb != NOISE_HCB {
                        for k in lo..hi {
                            let (m, s) = (l.spec[off + k], r.spec[off + k]);
                            l.spec[off + k] = m + s;
                            r.spec[off + k] = m - s;
                        }
                    }
                }
            }
            win += glen;
        }
    }

    fn filterbank(&mut self, ch: usize, c: &ChannelData, pcm: &mut [f32; 1024]) {
        let tb = tables();
        let st = &mut self.states[ch];
        let prev = st.prev_shape;
        let cur = c.ics.window_shape;
        let long = |shape: u8| if shape == 1 { &tb.kbd_long } else { &tb.sine_long };
        let shortw = |shape: u8| if shape == 1 { &tb.kbd_short } else { &tb.sine_short };
        let buf = &mut self.buf;
        match c.ics.window_sequence {
            EIGHT_SHORT => {
                buf.iter_mut().for_each(|v| *v = 0.0);
                let mut tmp = [0f32; 256];
                for w in 0..8 {
                    self.imdct_short.run(&c.spec[w * 128..w * 128 + 128], &mut tmp);
                    let left = if w == 0 { shortw(prev) } else { shortw(cur) };
                    let right = shortw(cur);
                    let base = 448 + w * 128;
                    for i in 0..128 {
                        buf[base + i] += tmp[i] * left[i];
                        buf[base + 128 + i] += tmp[128 + i] * right[128 + i];
                    }
                }
            }
            seq => {
                self.imdct_long.run(&c.spec, buf);
                // left half
                if seq == LONG_STOP {
                    let sw = shortw(prev);
                    for i in 0..448 {
                        buf[i] = 0.0;
                    }
                    for i in 0..128 {
                        buf[448 + i] *= sw[i];
                    }
                } else {
                    let lw = long(prev);
                    for i in 0..1024 {
                        buf[i] *= lw[i];
                    }
                }
                // right half
                if seq == LONG_START {
                    let sw = shortw(cur);
                    for i in 0..128 {
                        buf[1472 + i] *= sw[128 + i];
                    }
                    for v in buf[1600..2048].iter_mut() {
                        *v = 0.0;
                    }
                } else {
                    let lw = long(cur);
                    for i in 1024..2048 {
                        buf[i] *= lw[i];
                    }
                }
            }
        }
        for i in 0..1024 {
            pcm[i] = buf[i] + st.overlap[i];
            st.overlap[i] = buf[1024 + i];
        }
        st.prev_shape = cur;
    }
}

/// Whether a stream is HE-AAC, from its first packets: files needn't say so,
/// or say only half of it. What is found is put into `asc`.
pub fn look_for_sbr(asc: &mut AudioSpecificConfig, mut packet: impl FnMut() -> Option<Vec<u8>>) {
    // (Unsaid, it is only done where the core's rate is a low one.)
    if asc.frame_length != 1024 || (!asc.sbr && asc.sample_rate > 24000) {
        return;
    }
    let probe = AudioSpecificConfig { sbr: true, ..asc.clone() };
    let Ok(mut d) = AacDecoder::new(&probe) else { return };
    let mut out = Vec::new();
    // Headers come about twice a second; stereo data every few frames.
    let mut more = 256;
    for n in 0.. {
        if n == more {
            break;
        }
        let Some(p) = packet() else { break };
        out.clear();
        let _ = d.decode(&p, &mut out);
        let Some(s) = &d.sbr else { break };
        let headers: Vec<_> = s.iter().map(|s| s.header()).collect();
        if headers.iter().all(|h| h.is_none()) {
            continue;
        }
        if asc.sbr_headers.is_empty() {
            (asc.sbr, asc.sbr_from, more) = (true, n, n + 24);
        }
        asc.sbr_headers = headers;
        // (A channel that turns out to be two: a little longer.)
        let mono = asc.channels == 1;
        asc.ps |= mono && s.iter().any(|s| s.stereo_from_mono());
        if (asc.ps || !mono) && asc.sbr_headers.iter().all(|h| h.is_some()) {
            break;
        }
    }
}

pub(crate) fn t_index(rate: u32) -> usize {
    // Nearest standard rate (ISO 14496-3 table 4.82 mapping by range).
    let rates = super::AAC_RATES;
    rates.iter().enumerate().min_by_key(|(_, r)| (**r as i64 - rate as i64).abs()).map(|(i, _)| i).unwrap_or(3)
}
