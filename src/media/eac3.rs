// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! E-AC-3 (Dolby Digital Plus, ATSC A/52 Annex E) on top of the AC-3
//! decoder: the frame syntax (1, 2, 3 or 6 blocks, frame exponent
//! strategies, reduced sample rates), spectral extension, and the adaptive
//! hybrid transform with vector and gain adaptive quantization.
//!
//! Independent substream 0 is decoded (up to 5.1); dependent substreams and
//! further programs are skipped, as Annex E 3.8.2 asks of decoders giving 5.1
//! or fewer channels. Enhanced coupling is reported as unsupported, and
//! transient pre-noise processing (an optional refinement) is not applied.

use super::*;
use crate::media::eac3_tables::*;

/// An E-AC-3 sync frame at the start of `d`: (bytes, whether it is
/// independent substream 0, the one decoded).
pub(super) fn frame_info(d: &[u8]) -> Option<(usize, bool)> {
    if d.len() < 6 || d[0] != 0x0B || d[1] != 0x77 {
        return None;
    }
    let bsid = d[5] >> 3;
    if !(11..=16).contains(&bsid) {
        return None;
    }
    let strmtyp = d[2] >> 6;
    let substreamid = (d[2] >> 3) & 7;
    let frmsiz = (((d[2] & 7) as usize) << 8) | d[3] as usize;
    Some(((frmsiz + 1) * 2, (strmtyp == 0 || strmtyp == 2) && substreamid == 0))
}

/// (rate, channels, bytes) of an E-AC-3 sync frame.
pub(super) fn probe_frame(d: &[u8]) -> Option<(u32, u16, usize)> {
    let (len, _) = frame_info(d)?;
    let fscod = d[4] >> 6;
    let rate = if fscod == 3 {
        let f2 = (d[4] >> 4) & 3;
        if f2 == 3 {
            return None;
        }
        RATES[f2 as usize] / 2
    } else {
        RATES[fscod as usize]
    };
    let acmod = (d[4] >> 1) & 7;
    let lfe = d[4] & 1 == 1;
    Some((rate, Ac3Decoder::out_channels(acmod, lfe), len))
}

/// The first coefficient of spectral extension sub-band `sb` (Table E3.13).
fn spx_band(sb: usize) -> usize {
    25 + 12 * sb
}

/// A 16-bit two's complement fraction.
fn frac16(v: i32) -> f32 {
    v as u16 as i16 as f32 / 32768.0
}

/// A `bits`-bit two's complement value.
fn sext(v: u32, bits: u32) -> i32 {
    if bits == 0 {
        return 0;
    }
    ((v << (32 - bits)) as i32) >> (32 - bits)
}

/// Spectral extension state (carried from block to block in a frame).
#[derive(Clone, Default)]
struct Spx {
    inu: bool,
    chinspx: [bool; 5],
    begf: i32,
    strtf: usize,
    begin: usize,
    end: usize,
    bndstrc: [bool; 17],
    nbnds: usize,
    bndsz: [usize; 17],
    co: [[f32; 17]; 5],
    nblend: [[f32; 17]; 5],
    sblend: [[f32; 17]; 5],
}

/// What an E-AC-3 frame's header sets for its blocks, and what the blocks
/// carry from one to the next.
struct EState {
    f: Frame,
    strmtyp: u32,
    blkswe: bool,
    dithflage: bool,
    bamode: bool,
    frmfgaincode: bool,
    dbaflde: bool,
    skipflde: bool,
    snroffststr: u32,
    frmcsnr: i32,
    frmfsnr: i32,
    cplstre: [bool; 6],
    cplinu: [bool; 6],
    cplexpstr: [u8; 6],
    chexpstr: [[u8; 5]; 6],
    lfeexpstr: [u8; 6],
    cplahtinu: bool,
    chahtinu: [bool; 5],
    lfeahtinu: bool,
    spxatten: [Option<usize>; 5],
    firstspxcos: [bool; 5],
    firstcplcos: [bool; 5],
    firstcplleak: bool,
    spx: Spx,
    spx_seen: bool,
    cpl_seen: bool,
    cplstrt: usize,
    cplend: usize,
    /// AHT channels (5 fbw, LFE, coupling): the six blocks' values per bin
    /// after the inverse DCT, and which bins had no bits.
    aht: Box<[[[f32; 6]; 256]; 7]>,
    aht_zero: Box<[[bool; 256]; 7]>,
}

impl Ac3Decoder {
    /// A uniform pseudo-random value of unit variance (spectral extension noise).
    fn noise(&mut self) -> f32 {
        self.next_dither() / 0.707 * 1.732_050_8
    }

    /// Decodes one E-AC-3 sync frame (independent substream 0): 256 sample
    /// frames per block are appended to `out`.
    pub(super) fn decode_eframe(&mut self, d: &[u8], out: &mut Vec<f32>) -> Result<(u32, u16), String> {
        let mut b = Bits::new(d);
        b.skip(16);
        let strmtyp = b.get(2);
        b.get(3); // substreamid
        let frmsiz = b.get(11) as usize;
        let len = (frmsiz + 1) * 2;
        if d.len() < len {
            return Err("E-AC-3 frame cut short".into());
        }
        let d = &d[..len];
        let fscod = b.get(2) as usize;
        let (rate, nblkscod, ba_fs) = if fscod == 3 {
            let f2 = b.get(2) as usize;
            if f2 == 3 {
                return Err("reserved E-AC-3 sample rate".into());
            }
            (RATES[f2] / 2, 3, f2)
        } else {
            (RATES[fscod], b.get(2) as usize, fscod)
        };
        let nblk = [1, 2, 3, 6][nblkscod];
        let acmod = b.get(3) as u8;
        let lfeon = b.flag();
        let bsid = b.get(5);
        if !(11..=16).contains(&bsid) {
            return Err(format!("bsid {bsid} is not E-AC-3"));
        }
        // bsi (Table E1.2): everything but what decoding needs is skipped.
        b.get(5); // dialnorm
        if b.flag() {
            b.get(8); // compr
        }
        if acmod == 0 {
            b.get(5);
            if b.flag() {
                b.get(8);
            }
        }
        if strmtyp == 1 && b.flag() {
            b.get(16); // chanmap
        }
        if b.flag() {
            // mixmdate
            if acmod > 2 {
                b.get(2);
            }
            if acmod & 1 != 0 && acmod > 2 {
                b.get(6);
            }
            if acmod & 4 != 0 {
                b.get(6);
            }
            if lfeon && b.flag() {
                b.get(5);
            }
            if strmtyp == 0 {
                if b.flag() {
                    b.get(6);
                }
                if acmod == 0 && b.flag() {
                    b.get(6);
                }
                if b.flag() {
                    b.get(6);
                }
                match b.get(2) {
                    1 => b.skip(5),
                    2 => b.skip(12),
                    3 => {
                        let l = b.get(5) as usize;
                        b.skip((l + 2) * 8);
                    }
                    _ => {}
                }
                if acmod < 2 {
                    if b.flag() {
                        b.get(14);
                    }
                    if acmod == 0 && b.flag() {
                        b.get(14);
                    }
                }
                if b.flag() {
                    if nblkscod == 0 {
                        b.get(5);
                    } else {
                        for _ in 0..nblk {
                            if b.flag() {
                                b.get(5);
                            }
                        }
                    }
                }
            }
        }
        if b.flag() {
            // infomdate
            b.get(5);
            if acmod == 2 {
                b.get(4);
            }
            if acmod >= 6 {
                b.get(2);
            }
            if b.flag() {
                b.get(8);
            }
            if acmod == 0 && b.flag() {
                b.get(8);
            }
            if fscod < 3 {
                b.get(1);
            }
        }
        if strmtyp == 0 && nblkscod != 3 {
            b.get(1); // convsync
        }
        if strmtyp == 2 && (nblkscod == 3 || b.flag()) {
            b.get(6); // frmsizecod
        }
        if b.flag() {
            let l = b.get(6) as usize;
            b.skip((l + 1) * 8);
        }

        // audfrm (Table E1.3)
        let (expstre, ahte) = if nblkscod == 3 { (b.flag(), b.flag()) } else { (true, false) };
        let snroffststr = b.get(2);
        if snroffststr == 3 {
            return Err("reserved E-AC-3 SNR offset strategy".into());
        }
        let transproce = b.flag();
        let blkswe = b.flag();
        let dithflage = b.flag();
        let bamode = b.flag();
        let frmfgaincode = b.flag();
        let dbaflde = b.flag();
        let skipflde = b.flag();
        let spxattene = b.flag();
        let nfchans = [2, 1, 2, 3, 3, 4, 4, 5][acmod as usize];
        let mut cplstre = [false; 6];
        let mut cplinu = [false; 6];
        if acmod > 1 {
            cplstre[0] = true;
            cplinu[0] = b.flag();
            for blk in 1..nblk {
                cplstre[blk] = b.flag();
                cplinu[blk] = if cplstre[blk] { b.flag() } else { cplinu[blk - 1] };
            }
        }
        let mut cplexpstr = [0u8; 6];
        let mut chexpstr = [[0u8; 5]; 6];
        let mut lfeexpstr = [0u8; 6];
        if expstre {
            for blk in 0..nblk {
                if cplinu[blk] {
                    cplexpstr[blk] = b.get(2) as u8;
                }
                for ch in 0..nfchans {
                    chexpstr[blk][ch] = b.get(2) as u8;
                }
            }
        } else {
            let ncplblks = cplinu[..nblk].iter().filter(|x| **x).count();
            if acmod > 1 && ncplblks > 0 {
                let s = b.get(5) as usize;
                cplexpstr[..nblk].copy_from_slice(&FRM_EXPSTR[s][..nblk]);
            }
            for ch in 0..nfchans {
                let s = b.get(5) as usize;
                for blk in 0..nblk {
                    chexpstr[blk][ch] = FRM_EXPSTR[s][blk];
                }
            }
        }
        if lfeon {
            for e in lfeexpstr.iter_mut().take(nblk) {
                *e = b.get(1) as u8;
            }
        }
        if strmtyp == 0 && (nblkscod == 3 || b.flag()) {
            b.skip(5 * nfchans); // convexpstr
        }
        let (mut cplahtinu, mut chahtinu, mut lfeahtinu) = (false, [false; 5], false);
        if ahte {
            let ncplblks = cplinu.iter().filter(|x| **x).count();
            let ncplregs = (0..6).filter(|&k| cplstre[k] || cplexpstr[k] != 0).count();
            if ncplblks == 6 && ncplregs == 1 {
                cplahtinu = b.flag();
            }
            for (ch, a) in chahtinu.iter_mut().enumerate().take(nfchans) {
                if (0..6).filter(|&k| chexpstr[k][ch] != 0).count() == 1 {
                    *a = b.flag();
                }
            }
            if lfeon && (0..6).filter(|&k| lfeexpstr[k] != 0).count() == 1 {
                lfeahtinu = b.flag();
            }
        }
        let (mut frmcsnr, mut frmfsnr) = (0, 0);
        if snroffststr == 0 {
            frmcsnr = b.get(6) as i32;
            frmfsnr = b.get(4) as i32;
        }
        if transproce {
            for _ in 0..nfchans {
                if b.flag() {
                    b.get(18); // transprocloc, transproclen
                }
            }
        }
        let mut spxatten = [None; 5];
        if spxattene {
            for a in spxatten.iter_mut().take(nfchans) {
                if b.flag() {
                    *a = Some(b.get(5) as usize);
                }
            }
        }
        if nblkscod != 0 && b.flag() {
            // blkstrtinfo: (blocks - 1) * (4 + ceil(log2(words)))
            let words = frmsiz + 1;
            let bits = (usize::BITS - (words - 1).leading_zeros()) as usize;
            b.skip((nblk - 1) * (4 + bits));
        }
        let mut st = EState {
            f: Frame {
                acmod,
                nfchans,
                lfeon,
                fscod: ba_fs,
                exp: [[0; 256]; 7],
                bap: [[0; 256]; 7],
                endmant: [0; 7],
                strategy: [0; 7],
                chincpl: [false; 5],
                cplinu: false,
                phsflginu: false,
                cplbegf: 0,
                cplendf: 0,
                cplbndstrc: [false; 18],
                cplco: [[0.0; 18]; 5],
                phsflg: [false; 18],
                rematflg: [false; 4],
                ba: default_ba(),
                csnroffst: 0,
                fsnroffst: [0; 7],
                fgaincod: [4; 7],
                cplleak: (0, 0),
                dba: Default::default(),
                dynrng: [1.0; 2],
            },
            strmtyp,
            blkswe,
            dithflage,
            bamode,
            frmfgaincode,
            dbaflde,
            skipflde,
            snroffststr,
            frmcsnr,
            frmfsnr,
            cplstre,
            cplinu,
            cplexpstr,
            chexpstr,
            lfeexpstr,
            cplahtinu,
            chahtinu,
            lfeahtinu,
            spxatten,
            firstspxcos: [true; 5],
            firstcplcos: [true; 5],
            firstcplleak: true,
            spx: Spx::default(),
            spx_seen: false,
            cpl_seen: false,
            cplstrt: 0,
            cplend: 0,
            aht: Box::new([[[0.0; 6]; 256]; 7]),
            aht_zero: Box::new([[false; 256]; 7]),
        };
        let mut b = Bits { d, pos: b.pos, over: false };
        let och = Self::out_channels(acmod, lfeon) as usize;
        if self.layout != Some((acmod, lfeon)) {
            self.delay = [[0.0; 256]; 6];
            self.layout = Some((acmod, lfeon));
        }
        let start = out.len();
        out.resize(start + 256 * nblk * och, 0.0);
        let order = wav_slots(acmod, lfeon);
        for blk in 0..nblk {
            let mut coef = [[0f32; 256]; 6];
            let short = self.eblock(&mut b, &mut st, blk, &mut coef)?;
            if b.over {
                return Err("E-AC-3 block runs past the frame".into());
            }
            let mut buf = [0f64; 512];
            for (ch, slot) in order.iter().enumerate() {
                let Some(slot) = *slot else { continue };
                let src = if ch < nfchans { ch } else { LFE };
                if src == LFE && !lfeon {
                    continue;
                }
                self.imdct.run(&coef[src], src != LFE && short[src], &mut buf);
                let dl = &mut self.delay[src];
                for n in 0..256 {
                    let v = 2.0 * (buf[n] + dl[n]);
                    dl[n] = buf[256 + n];
                    for &(s, g) in slot {
                        out[start + (blk * 256 + n) * och + s] += (v * g) as f32;
                    }
                }
            }
        }
        Ok((rate, och as u16))
    }

    /// One E-AC-3 audio block (Table E1.4): its coefficients per channel (fbw
    /// in stream order, LFE at 5). Returns the block switch flags.
    fn eblock(&mut self, b: &mut Bits, st: &mut EState, blk: usize, coef: &mut [[f32; 256]; 6]) -> Result<[bool; 5], String> {
        let n = st.f.nfchans;
        let acmod = st.f.acmod;
        let mut blksw = [false; 5];
        let mut dith = [true; 5];
        if st.blkswe {
            for s in blksw.iter_mut().take(n) {
                *s = b.flag();
            }
        }
        if st.dithflage {
            for s in dith.iter_mut().take(n) {
                *s = b.flag();
            }
        }
        for k in 0..(if acmod == 0 { 2 } else { 1 }) {
            if b.flag() {
                st.f.dynrng[k] = dynrng_gain(b.get(8));
            } else if blk == 0 {
                st.f.dynrng[k] = 1.0;
            }
        }
        // Spectral extension strategy.
        if blk == 0 || b.flag() {
            st.spx.inu = b.flag();
            if st.spx.inu {
                if acmod == 1 {
                    st.spx.chinspx[0] = true;
                } else {
                    for c in st.spx.chinspx.iter_mut().take(n) {
                        *c = b.flag();
                    }
                }
                st.spx.strtf = b.get(2) as usize;
                let begf = b.get(3) as usize;
                let endf = b.get(3) as usize;
                st.spx.begf = begf as i32;
                st.spx.begin = if begf < 6 { begf + 2 } else { begf * 2 - 3 };
                st.spx.end = if endf < 3 { endf + 5 } else { endf * 2 + 3 };
                if st.spx.begin >= st.spx.end || st.spx.end > 17 {
                    return Err("bad E-AC-3 spectral extension range".into());
                }
                if b.flag() {
                    for bnd in st.spx.begin + 1..st.spx.end {
                        st.spx.bndstrc[bnd] = b.flag();
                    }
                } else if !st.spx_seen {
                    st.spx.bndstrc = DEF_SPX_BNDSTRC;
                }
                st.spx_seen = true;
                let s = &mut st.spx;
                s.nbnds = 1;
                s.bndsz = [0; 17];
                s.bndsz[0] = 12;
                for bnd in s.begin + 1..s.end {
                    if !s.bndstrc[bnd] {
                        s.bndsz[s.nbnds] = 12;
                        s.nbnds += 1;
                    } else {
                        s.bndsz[s.nbnds - 1] += 12;
                    }
                }
            } else {
                st.spx.chinspx = [false; 5];
                st.firstspxcos = [true; 5];
            }
        }
        // Spectral extension coordinates.
        if st.spx.inu {
            for ch in 0..n {
                if !st.spx.chinspx[ch] {
                    st.firstspxcos[ch] = true;
                    continue;
                }
                let coe = if st.firstspxcos[ch] {
                    st.firstspxcos[ch] = false;
                    true
                } else {
                    b.flag()
                };
                if coe {
                    let blnd = b.get(5) as f32;
                    let mstr = b.get(2) as i32;
                    let s = &mut st.spx;
                    for bnd in 0..s.nbnds {
                        let e = b.get(4) as i32;
                        let m = b.get(2) as f32;
                        let t = if e == 15 { m / 4.0 } else { (m + 4.0) / 8.0 };
                        s.co[ch][bnd] = t * 2f32.powi(-(e + 3 * mstr));
                    }
                    // Blending factors (3.6.4.2.1).
                    let noffset = blnd / 32.0;
                    let mut mant = spx_band(s.begin) as f32;
                    let top = spx_band(s.end) as f32;
                    for bnd in 0..s.nbnds {
                        let size = s.bndsz[bnd] as f32;
                        let ratio = ((mant + 0.5 * size) / top - noffset).clamp(0.0, 1.0);
                        s.nblend[ch][bnd] = ratio.sqrt();
                        s.sblend[ch][bnd] = (1.0 - ratio).sqrt();
                        mant += size;
                    }
                }
            }
        }
        // Coupling strategy.
        if st.cplstre[blk] {
            st.f.cplinu = st.cplinu[blk];
            if st.f.cplinu {
                if b.flag() {
                    return Err(ENHANCED_COUPLING.into());
                }
                if acmod == 2 {
                    st.f.chincpl[0] = true;
                    st.f.chincpl[1] = true;
                } else {
                    for c in st.f.chincpl.iter_mut().take(n) {
                        *c = b.flag();
                    }
                }
                st.f.phsflginu = acmod == 2 && b.flag();
                let begf = b.get(4) as i32;
                let endf = if !st.spx.inu {
                    b.get(4) as i32
                } else if st.spx.begf < 6 {
                    st.spx.begf - 2
                } else {
                    st.spx.begf * 2 - 7
                };
                let nsub = 3 + endf - begf;
                if nsub < 1 {
                    return Err("bad E-AC-3 coupling range".into());
                }
                st.f.cplbegf = begf as usize;
                st.cplstrt = 37 + 12 * begf as usize;
                st.cplend = (37 + 12 * (endf + 3)) as usize;
                if b.flag() {
                    st.f.cplbndstrc = [false; 18];
                    for s in 1..nsub as usize {
                        st.f.cplbndstrc[s] = b.flag();
                    }
                } else if !st.cpl_seen {
                    st.f.cplbndstrc = [false; 18];
                    for s in 1..nsub as usize {
                        st.f.cplbndstrc[s] = DEF_CPL_BNDSTRC.get(begf as usize + s).copied().unwrap_or(false);
                    }
                }
                st.cpl_seen = true;
            } else {
                st.f.chincpl = [false; 5];
                st.firstcplcos = [true; 5];
                st.firstcplleak = true;
                st.f.phsflginu = false;
            }
        }
        let (cplstrt, cplend) = (st.cplstrt, st.cplend);
        let nsub = (cplend.saturating_sub(cplstrt)) / 12;
        let ncplbnd = if st.f.cplinu { (1..nsub).filter(|s| !st.f.cplbndstrc[*s]).count() + 1 } else { 0 };
        // Coupling coordinates and phase flags.
        if st.f.cplinu {
            let mut cplcoe = [false; 5];
            for ch in 0..n {
                if !st.f.chincpl[ch] {
                    st.firstcplcos[ch] = true;
                    continue;
                }
                cplcoe[ch] = if st.firstcplcos[ch] {
                    st.firstcplcos[ch] = false;
                    true
                } else {
                    b.flag()
                };
                if cplcoe[ch] {
                    let mstr = b.get(2) as i32;
                    let mut bnd_co = [0f32; 18];
                    for co in bnd_co.iter_mut().take(ncplbnd) {
                        let e = b.get(4) as i32;
                        let m = b.get(4) as f32;
                        let t = if e == 15 { m / 16.0 } else { (m + 16.0) / 32.0 };
                        *co = t * 2f32.powi(-(e + 3 * mstr));
                    }
                    let mut bnd = 0;
                    for s in 0..nsub {
                        if s > 0 && !st.f.cplbndstrc[s] {
                            bnd += 1;
                        }
                        st.f.cplco[ch][s] = bnd_co[bnd.min(17)];
                    }
                }
            }
            if acmod == 2 && st.f.phsflginu && (cplcoe[0] || cplcoe[1]) {
                let mut flags = [false; 18];
                for fl in flags.iter_mut().take(ncplbnd) {
                    *fl = b.flag();
                }
                let mut bnd = 0;
                for s in 0..nsub {
                    if s > 0 && !st.f.cplbndstrc[s] {
                        bnd += 1;
                    }
                    st.f.phsflg[s] = flags[bnd.min(17)];
                }
            }
        }
        // Rematrixing (with 3.3.2's band count).
        let nremat = if st.f.cplinu {
            if st.f.cplbegf == 0 {
                2
            } else if st.f.cplbegf < 3 {
                3
            } else {
                4
            }
        } else if st.spx.inu {
            if st.spx.begf < 2 {
                3
            } else {
                4
            }
        } else {
            4
        };
        if acmod == 2 && (blk == 0 || b.flag()) {
            st.f.rematflg = [false; 4];
            for r in st.f.rematflg.iter_mut().take(nremat) {
                *r = b.flag();
            }
        }
        // Bandwidths.
        for ch in 0..n {
            if st.chexpstr[blk][ch] != 0 {
                if st.f.chincpl[ch] && st.f.cplinu {
                    st.f.endmant[ch] = cplstrt;
                } else if st.spx.inu && st.spx.chinspx[ch] {
                    st.f.endmant[ch] = spx_band(st.spx.begin);
                } else {
                    let bw = b.get(6) as usize;
                    if bw > 60 {
                        return Err("bad E-AC-3 bandwidth code".into());
                    }
                    st.f.endmant[ch] = (bw + 12) * 3 + 37;
                }
            }
        }
        // Exponents.
        let exps = |b: &mut Bits, absexp: i32, ngrps: usize, gs: usize, out: &mut [u8; 256], first: usize| {
            let mut prev = absexp;
            let mut i = first;
            for _ in 0..ngrps {
                let g = b.get(7) as i32;
                for m in [g / 25, (g % 25) / 5, g % 5] {
                    prev = (prev + m - 2).clamp(0, 24);
                    for _ in 0..gs {
                        if i < 256 {
                            out[i] = prev as u8;
                        }
                        i += 1;
                    }
                }
            }
        };
        let mut fresh = [false; 7];
        if st.f.cplinu && st.cplexpstr[blk] != 0 {
            let gs = [0, 1, 2, 4][st.cplexpstr[blk] as usize];
            let abs = (b.get(4) << 1) as i32;
            let ngrps = (cplend - cplstrt) / (3 * gs);
            exps(b, abs, ngrps, gs, &mut st.f.exp[CPL], cplstrt);
            st.f.endmant[CPL] = cplend;
            fresh[CPL] = true;
        }
        for ch in 0..n {
            let s = st.chexpstr[blk][ch];
            if s != 0 {
                let gs = [0, 1, 2, 4][s as usize];
                let end = st.f.endmant[ch];
                let ngrps = match gs {
                    1 => (end - 1) / 3,
                    2 => (end - 1 + 3) / 6,
                    _ => (end - 1 + 9) / 12,
                };
                let abs = b.get(4) as i32;
                st.f.exp[ch][0] = abs as u8;
                exps(b, abs, ngrps, gs, &mut st.f.exp[ch], 1);
                b.get(2); // gainrng
                fresh[ch] = true;
            }
        }
        if st.f.lfeon && st.lfeexpstr[blk] != 0 {
            let abs = b.get(4) as i32;
            st.f.exp[LFE][0] = abs as u8;
            exps(b, abs, 2, 1, &mut st.f.exp[LFE], 1);
            st.f.endmant[LFE] = 7;
            fresh[LFE] = true;
        }
        // Bit allocation parameters.
        if st.bamode {
            if b.flag() {
                st.f.ba = BaParams { sdecay: SLOWDEC[b.get(2) as usize], fdecay: FASTDEC[b.get(2) as usize], sgain: SLOWGAIN[b.get(2) as usize], dbknee: DBPBTAB[b.get(2) as usize], floor: FLOORTAB[b.get(3) as usize] };
            }
        } else {
            st.f.ba = default_ba();
        }
        if st.snroffststr == 0 {
            st.f.csnroffst = st.frmcsnr;
            st.f.fsnroffst = [st.frmfsnr; 7];
        } else if blk == 0 || b.flag() {
            st.f.csnroffst = b.get(6) as i32;
            if st.snroffststr == 1 {
                st.f.fsnroffst = [b.get(4) as i32; 7];
            } else {
                if st.f.cplinu {
                    st.f.fsnroffst[CPL] = b.get(4) as i32;
                }
                for ch in 0..n {
                    st.f.fsnroffst[ch] = b.get(4) as i32;
                }
                if st.f.lfeon {
                    st.f.fsnroffst[LFE] = b.get(4) as i32;
                }
            }
        }
        if st.frmfgaincode && b.flag() {
            if st.f.cplinu {
                st.f.fgaincod[CPL] = b.get(3) as usize;
            }
            for ch in 0..n {
                st.f.fgaincod[ch] = b.get(3) as usize;
            }
            if st.f.lfeon {
                st.f.fgaincod[LFE] = b.get(3) as usize;
            }
        } else {
            st.f.fgaincod = [4; 7];
        }
        if st.strmtyp == 0 && b.flag() {
            b.get(10); // convsnroffst
        }
        if st.f.cplinu {
            let e = if st.firstcplleak {
                st.firstcplleak = false;
                true
            } else {
                b.flag()
            };
            if e {
                let fl = b.get(3) as i32;
                let sl = b.get(3) as i32;
                st.f.cplleak = ((fl << 8) + 768, (sl << 8) + 768);
            }
        }
        // Delta bit allocation.
        if st.dbaflde && b.flag() {
            let mut how = [0u32; 7];
            if st.f.cplinu {
                how[CPL] = b.get(2);
            }
            for h in how.iter_mut().take(n) {
                *h = b.get(2);
            }
            let read = |b: &mut Bits| {
                let nseg = b.get(3) as usize + 1;
                (0..nseg).map(|_| (b.get(5) as u8, b.get(4) as u8, b.get(3) as u8)).collect::<Vec<_>>()
            };
            let chans: Vec<usize> = if st.f.cplinu { std::iter::once(CPL).chain(0..n).collect() } else { (0..n).collect() };
            for ch in chans {
                match how[ch] {
                    1 => st.f.dba[ch] = Some(read(b)),
                    2 => st.f.dba[ch] = None,
                    3 => return Err("reserved E-AC-3 delta bit allocation".into()),
                    _ => {}
                }
            }
        } else if blk == 0 {
            st.f.dba = Default::default();
        }
        if st.skipflde && b.flag() {
            let l = b.get(9) as usize;
            b.skip(l * 8);
        }
        // Bit allocation (AHT channels once, with the high efficiency table).
        let f = &st.f;
        let all_zero = f.csnroffst == 0 && (0..n).all(|c| f.fsnroffst[c] == 0) && (!f.cplinu || f.fsnroffst[CPL] == 0) && (!f.lfeon || f.fsnroffst[LFE] == 0);
        let snr = |fs: i32| (((f.csnroffst - 15) << 4) + fs) << 2;
        let aht_of = |ch: usize| if ch == CPL { st.cplahtinu } else if ch == LFE { st.lfeahtinu } else { st.chahtinu[ch] };
        let mut baps = Vec::new();
        for ch in (0..n).chain(f.lfeon.then_some(LFE)).chain(f.cplinu.then_some(CPL)) {
            let aht = aht_of(ch);
            if aht && !fresh[ch] {
                continue;
            }
            let mut bap = [0u8; 256];
            if !all_zero {
                let (start, end) = if ch == CPL { (cplstrt, cplend) } else { (0, f.endmant[ch]) };
                let leak = (ch == CPL).then_some(f.cplleak);
                let table = if aht { &HEBAPTAB } else { &BAPTAB };
                bit_alloc_with(&f.exp[ch], start, end, f.fscod, &f.ba, FASTGAIN[f.fgaincod[ch]], snr(f.fsnroffst[ch]), leak, ch == LFE, if ch == LFE { None } else { f.dba[ch].as_deref() }, table, &mut bap);
            }
            baps.push((ch, bap));
        }
        for (ch, bap) in baps {
            st.f.bap[ch] = bap;
        }
        // Mantissas.
        let mut g = Groups::default();
        let mut cplm = [0f32; 256];
        let mut cplzero = [false; 256];
        let mut got_cpl = false;
        for ch in 0..n {
            if st.chahtinu[ch] {
                if fresh[ch] {
                    read_aht(b, st, ch, 0, st.f.endmant[ch]);
                }
                for bin in 0..st.f.endmant[ch] {
                    let m = if st.aht_zero[ch][bin] {
                        if dith[ch] {
                            self.next_dither()
                        } else {
                            0.0
                        }
                    } else {
                        st.aht[ch][bin][blk]
                    };
                    coef[ch][bin] = m * 2f32.powi(-(st.f.exp[ch][bin] as i32));
                }
            } else {
                for bin in 0..st.f.endmant[ch] {
                    let bap = st.f.bap[ch][bin];
                    let m = if bap == 0 {
                        if dith[ch] {
                            self.next_dither()
                        } else {
                            0.0
                        }
                    } else {
                        mantissa(b, &mut g, bap)
                    };
                    coef[ch][bin] = m * 2f32.powi(-(st.f.exp[ch][bin] as i32));
                }
            }
            if st.f.cplinu && st.f.chincpl[ch] && !got_cpl {
                got_cpl = true;
                if st.cplahtinu {
                    if fresh[CPL] {
                        read_aht(b, st, CPL, cplstrt, cplend);
                    }
                    for bin in cplstrt..cplend {
                        cplzero[bin] = st.aht_zero[CPL][bin];
                        cplm[bin] = st.aht[CPL][bin][blk];
                    }
                } else {
                    for bin in cplstrt..cplend {
                        let bap = st.f.bap[CPL][bin];
                        if bap == 0 {
                            cplzero[bin] = true;
                        } else {
                            cplm[bin] = mantissa(b, &mut g, bap);
                        }
                    }
                }
            }
        }
        if st.f.lfeon {
            if st.lfeahtinu {
                if fresh[LFE] {
                    read_aht(b, st, LFE, 0, 7);
                }
                for bin in 0..7 {
                    let m = if st.aht_zero[LFE][bin] { 0.0 } else { st.aht[LFE][bin][blk] };
                    coef[LFE][bin] = m * 2f32.powi(-(st.f.exp[LFE][bin] as i32));
                }
            } else {
                for bin in 0..7 {
                    let bap = st.f.bap[LFE][bin];
                    let m = if bap == 0 { 0.0 } else { mantissa(b, &mut g, bap) };
                    coef[LFE][bin] = m * 2f32.powi(-(st.f.exp[LFE][bin] as i32));
                }
            }
        }
        // Decoupling.
        if st.f.cplinu {
            for ch in 0..n {
                if !st.f.chincpl[ch] {
                    continue;
                }
                for bin in cplstrt..cplend {
                    let s = (bin - cplstrt) / 12;
                    let m = if cplzero[bin] {
                        if dith[ch] {
                            self.next_dither()
                        } else {
                            0.0
                        }
                    } else {
                        cplm[bin]
                    };
                    let mut v = m * 2f32.powi(-(st.f.exp[CPL][bin] as i32)) * st.f.cplco[ch][s] * 8.0;
                    if acmod == 2 && ch == 1 && st.f.phsflginu && st.f.phsflg[s] {
                        v = -v;
                    }
                    coef[ch][bin] = v;
                }
            }
        }
        // Rematrixing.
        if acmod == 2 {
            let top = if st.f.cplinu { cplstrt } else { st.f.endmant[0].min(st.f.endmant[1]) };
            let edges = [13usize, 25, 37, 61, 253];
            for (r, on) in st.f.rematflg.iter().enumerate().take(nremat) {
                if !on {
                    continue;
                }
                let (lo, hi) = (edges[r], if r + 1 == nremat { top } else { edges[r + 1].min(top) });
                for bin in lo..hi {
                    let (l, rr) = (coef[0][bin], coef[1][bin]);
                    coef[0][bin] = l + rr;
                    coef[1][bin] = l - rr;
                }
            }
        }
        // Spectral extension (3.6.4).
        if st.spx.inu {
            for ch in 0..n {
                if st.spx.chinspx[ch] {
                    self.spectral_extension(st, ch, &mut coef[ch]);
                }
            }
        }
        // Dynamic range.
        for (ch, c) in coef.iter_mut().enumerate() {
            let g = if acmod == 0 && ch == 1 { st.f.dynrng[1] } else { st.f.dynrng[0] };
            if g != 1.0 {
                for v in c.iter_mut() {
                    *v *= g;
                }
            }
        }
        Ok(blksw)
    }

    /// High frequency synthesis for one channel: translation, notch filter,
    /// noise blending and scaling (3.6.4).
    fn spectral_extension(&mut self, st: &EState, ch: usize, tc: &mut [f32; 256]) {
        let s = &st.spx;
        let copystart = spx_band(s.strtf);
        let copyend = spx_band(s.begin);
        let mut copy = copystart;
        let mut insert = copyend;
        let mut wrap = [false; 17];
        for bnd in 0..s.nbnds {
            let size = s.bndsz[bnd];
            if copy + size > copyend {
                copy = copystart;
                wrap[bnd] = true;
            }
            for _ in 0..size {
                if copy == copyend {
                    copy = copystart;
                }
                if insert < 256 {
                    tc[insert] = tc[copy];
                }
                insert += 1;
                copy += 1;
            }
        }
        // Banded RMS of the translated coefficients.
        let mut rms = [0f32; 17];
        let mut m = copyend;
        for (bnd, r) in rms.iter_mut().enumerate().take(s.nbnds) {
            let size = s.bndsz[bnd];
            let acc: f32 = tc[m..(m + size).min(256)].iter().map(|v| v * v).sum();
            *r = (acc / size as f32).sqrt();
            m += size;
        }
        // Notch filter at the border and at every wrap point.
        if let Some(code) = st.spxatten[ch] {
            let att = SPX_ATTEN[code];
            let gains = [att[0], att[1], att[2], att[1], att[0]];
            let mut filt = copyend - 2;
            for g in gains {
                tc[filt] *= g;
                filt += 1;
            }
            filt += s.bndsz[0];
            for bnd in 1..s.nbnds {
                if wrap[bnd] {
                    filt -= 5;
                    for g in gains {
                        if filt < 256 {
                            tc[filt] *= g;
                        }
                        filt += 1;
                    }
                }
                filt += s.bndsz[bnd];
            }
        }
        // Noise blending, then the coordinates.
        let mut m = copyend;
        for bnd in 0..s.nbnds {
            let size = s.bndsz[bnd];
            let nscale = rms[bnd] * s.nblend[ch][bnd];
            let sscale = s.sblend[ch][bnd];
            let co = s.co[ch][bnd] * 32.0;
            for _ in 0..size {
                if m < 256 {
                    let noise = self.noise();
                    tc[m] = (tc[m] * sscale + noise * nscale) * co;
                }
                m += 1;
            }
        }
    }
}

/// The bit allocation defaults when bamode is 0 (sdcycod 2, fdcycod 1,
/// sgaincod 1, dbpbcod 2, floorcod 7).
fn default_ba() -> BaParams {
    BaParams { sdecay: SLOWDEC[2], fdecay: FASTDEC[1], sgain: SLOWGAIN[1], dbknee: DBPBTAB[2], floor: FLOORTAB[7] }
}

/// The AHT mantissas of one channel (slot: 0..5 fbw, LFE, CPL) for all six
/// blocks (3.4.4), then the inverse DCT across the blocks (3.4.5).
fn read_aht(b: &mut Bits, st: &mut EState, slot: usize, start: usize, end: usize) {
    let gaqmod = b.get(2);
    let endbap = if gaqmod < 2 { 12 } else { 17 };
    let bap = st.f.bap[slot];
    let active = (start..end).filter(|&i| bap[i] > 7 && bap[i] < endbap).count();
    // Log2 of each active bin's gain (0, 1 or 2).
    let mut gains: Vec<u32> = Vec::new();
    match gaqmod {
        1 | 2 => {
            for _ in 0..active {
                gains.push(if b.flag() { gaqmod } else { 0 });
            }
        }
        3 => {
            for _ in 0..active.div_ceil(3) {
                // Three gains of 0-2 each (a damaged word above 26 keeps them in range).
                let g = b.get(5).min(26);
                gains.extend([g / 9, (g % 9) / 3, g % 3]);
            }
        }
        _ => {}
    }
    let mut gi = 0;
    for bin in start..end {
        let h = bap[bin] as usize;
        let mut pre = [0f32; 6];
        st.aht_zero[slot][bin] = h == 0;
        if h == 0 {
            st.aht[slot][bin] = [0.0; 6];
            continue;
        }
        if h < 8 {
            let idx = b.get(HEBAP_BITS[h]) as usize;
            let v = match h {
                1 => &VQ_HEBAP1[idx],
                2 => &VQ_HEBAP2[idx],
                3 => &VQ_HEBAP3[idx],
                4 => &VQ_HEBAP4[idx],
                5 => &VQ_HEBAP5[idx],
                6 => &VQ_HEBAP6[idx],
                _ => &VQ_HEBAP7[idx],
            };
            for (p, &x) in pre.iter_mut().zip(v) {
                *p = x as f32 / 32768.0;
            }
        } else {
            let m = HEBAP_BITS[h];
            let lg = if gaqmod != 0 && h < endbap as usize {
                let g = gains.get(gi).copied().unwrap_or(0);
                gi += 1;
                g
            } else {
                0
            };
            for p in pre.iter_mut() {
                let gbits = m - lg;
                let code = sext(b.get(gbits), gbits);
                *p = if lg > 0 && code == -(1 << (gbits - 1)) {
                    // A large mantissa follows the tag (dead-zone quantizer, remapped).
                    let mbits = m - 2 + lg;
                    let x = sext(b.get(mbits), mbits) as f32 / (1u32 << (mbits - 1)) as f32;
                    let (a, bp, bn) = GAQ_24[h - 8][lg as usize - 1];
                    x + frac16(a) * x + frac16(if x >= 0.0 { bp } else { bn })
                } else {
                    // Small mantissa (attenuated by its gain), or no gain: symmetric remap.
                    let x = code as f32 / (1u32 << (m - 1)) as f32;
                    if lg == 0 {
                        x + frac16(GAQ_A1[h - 8]) * x
                    } else {
                        x
                    }
                };
            }
        }
        // C(k, m) = sqrt 2 sum_j R_j X(k, j) cos((2m + 1) j pi / 12), R_0 = 1/sqrt 2.
        let mut outv = [0f32; 6];
        for (mi, o) in outv.iter_mut().enumerate() {
            let mut acc = 0f64;
            for (j, &x) in pre.iter().enumerate() {
                let r = if j == 0 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
                acc += r * x as f64 * ((2 * mi + 1) as f64 * j as f64 * std::f64::consts::PI / 12.0).cos();
            }
            *o = (std::f64::consts::SQRT_2 * acc) as f32;
        }
        st.aht[slot][bin] = outv;
    }
}

#[cfg(test)]
mod tests {
    /// TIEPHOID_EAC3_FILE (an .eac3 stream) against TIEPHOID_EAC3_REF (ffmpeg's
    /// decode as f32le, same channels): signal to difference per channel and
    /// the level ratio. (Dither and spectral extension noise are random, so
    /// the match is not to the bit.)
    #[test]
    fn eac3_matches_the_reference_decoder() {
        let (Some(file), Some(refp)) = (std::env::var_os("TIEPHOID_EAC3_FILE"), std::env::var_os("TIEPHOID_EAC3_REF")) else { return };
        let d = std::fs::read(file).unwrap();
        let (rate, ch, ours) = super::super::decode(&d).unwrap();
        let mut r: Vec<f32> = std::fs::read(refp).unwrap().as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        if std::env::var_os("TIEPHOID_EAC3_ALIGN").is_some() {
            // A reference with its own delay: the lag with the best correlation (channel 0).
            let chs = ch as usize;
            let (seg0, seg) = (48000 * 5, 48000);
            let at = |v: &[f32], i: usize| v.get(i * chs).copied().unwrap_or(0.0) as f64;
            let best = (-4096i64..=4096)
                .max_by(|&a, &b| {
                    let dot = |lag: i64| (seg0..seg0 + seg).map(|i| at(&ours, i) * at(&r, (i as i64 + lag).max(0) as usize)).sum::<f64>();
                    dot(a).partial_cmp(&dot(b)).unwrap()
                })
                .unwrap();
            eprintln!("reference lag {best} samples");
            if best > 0 {
                r.drain(..best as usize * chs);
            } else {
                r.splice(0..0, std::iter::repeat_n(0.0, (-best) as usize * chs));
            }
        }
        if let Some(o) = std::env::var_os("TIEPHOID_EAC3_OUT") {
            std::fs::write(o, ours.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        let ch = ch as usize;
        let n = ours.len().min(r.len()) / ch;
        eprintln!("{rate} Hz, {ch} channels, ours {} frames, reference {}", ours.len() / ch, r.len() / ch);
        let mut worst = f64::INFINITY;
        for c in 0..ch {
            let (mut sig, mut diff, mut own) = (0f64, 0f64, 0f64);
            for i in 0..n {
                let (a, b) = (ours[i * ch + c] as f64, r[i * ch + c] as f64);
                sig += b * b;
                own += a * a;
                diff += (a - b) * (a - b);
            }
            if sig < 1e-9 {
                continue;
            }
            let snr = 10.0 * (sig / diff.max(1e-30)).log10();
            // The best single gain for ours, and the match after it.
            let dot: f64 = (0..n).map(|i| ours[i * ch + c] as f64 * r[i * ch + c] as f64).sum();
            let k = dot / own.max(1e-30);
            let d2: f64 = (0..n).map(|i| (k * ours[i * ch + c] as f64 - r[i * ch + c] as f64).powi(2)).sum();
            eprintln!("channel {c}: {snr:.1} dB, level {:.3}; best gain {k:.3} gives {:.1} dB", (own / sig).sqrt(), 10.0 * (sig / d2.max(1e-30)).log10());
            worst = worst.min(snr);
        }
        if std::env::var_os("TIEPHOID_EAC3_FRAMES").is_some() {
            // Per 1536 samples (channel TIEPHOID_EAC3_CH, else 0): where the differences are.
            let c0: usize = std::env::var("TIEPHOID_EAC3_CH").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut line = String::new();
            for (k, i0) in (0..n).step_by(1536).enumerate().take(120) {
                let (mut s2, mut d2) = (0f64, 0f64);
                for i in i0..(i0 + 1536).min(n) {
                    let (a, b) = (ours[i * ch + c0] as f64, r[i * ch + c0] as f64);
                    s2 += b * b;
                    d2 += (a - b) * (a - b);
                }
                let db = 10.0 * (s2.max(1e-12) / d2.max(1e-30)).log10();
                line.push_str(&format!("{:>4.0}", db));
                if k % 20 == 19 {
                    eprintln!("{line}");
                    line.clear();
                }
            }
        }
        let min: f64 = std::env::var("TIEPHOID_EAC3_MIN_DB").ok().and_then(|v| v.parse().ok()).unwrap_or(20.0);
        assert!(worst >= min, "worst channel {worst:.1} dB");
    }
}

#[cfg(test)]
mod seven_tests {
    /// TIEPHOID_EAC3_71: a stream with dependent substreams (7.1) decodes its
    /// 5.1 core: six channels, every frame, sound in each.
    #[test]
    fn a_7_1_stream_gives_its_5_1_core() {
        let Some(f) = std::env::var_os("TIEPHOID_EAC3_71") else { return };
        let d = std::fs::read(f).unwrap();
        let (rate, ch, s) = super::super::decode(&d).unwrap();
        let frames = s.len() / ch as usize;
        let rms: Vec<f64> = (0..ch as usize).map(|c| ((0..frames).map(|i| (s[i * ch as usize + c] as f64).powi(2)).sum::<f64>() / frames as f64).sqrt()).collect();
        eprintln!("{rate} Hz, {ch} channels, {frames} frames, rms {rms:.4?}");
        assert_eq!(ch, 6);
        assert!(rms.iter().all(|&r| r > 1e-5 && r < 0.5), "{rms:?}");
    }
}
