// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid's own TrueType reader and anti-aliased rasteriser (no FreeType):
//! enough of the format for the interface text - `head`, `maxp`, `hhea`,
//! `hmtx`, `cmap` (formats 4 and 12), `loca`, `glyf` (simple and composite
//! glyphs, quadratic curves), legacy `kern` format 0, and OpenType GPOS
//! PairPos (`kern` feature, formats 1 / 2 and type-9 extensions) for fonts
//! that only ship GPOS. Glyphs are filled by signed-area accumulation, which
//! gives exact coverage per pixel. No hinting: positions are kept on whole
//! pixels instead (baseline, pen), which reads well at UI sizes.

use std::collections::HashMap;

pub struct Font {
    data: Vec<u8>,
    upem: f32,
    num_glyphs: u16,
    long_loca: bool,
    loca: usize,
    glyf: usize,
    hmtx: usize,
    n_hmetrics: u16,
    cmap: Cmap,
    /// Horizontal kern pairs from the `kern` table (format 0), font units.
    kern: HashMap<(u16, u16), i16>,
    pub ascender: f32,
    pub descender: f32,
    /// Cap height in font units (from 'H').
    pub cap: f32,
}

enum Cmap {
    /// Offset of a format 4 subtable.
    F4(usize),
    /// Offset of a format 12 subtable.
    F12(usize),
}

fn u16_at(d: &[u8], o: usize) -> u16 {
    d.get(o..o + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
}
fn i16_at(d: &[u8], o: usize) -> i16 {
    u16_at(d, o) as i16
}
fn u32_at(d: &[u8], o: usize) -> u32 {
    d.get(o..o + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Horizontal format-0 pairs from a `kern` table (Apple Fixed or Windows USHORT header).
fn parse_kern(d: &[u8], o: usize) -> HashMap<(u16, u16), i16> {
    let mut out = HashMap::new();
    if d.len() < o + 4 {
        return out;
    }
    // Windows: USHORT version (0) + nTables. Apple: Fixed 0x00010000 + nTables.
    let (n_tables, mut p) = if u32_at(d, o) == 0x0001_0000 {
        (u16_at(d, o + 4) as usize, o + 6)
    } else {
        (u16_at(d, o + 2) as usize, o + 4)
    };
    for _ in 0..n_tables.min(32) {
        if p + 6 > d.len() {
            break;
        }
        let length = u16_at(d, p + 2) as usize;
        let coverage = u16_at(d, p + 4);
        let format = coverage >> 8;
        // Horizontal (bit 0), not cross-stream (bit 2), format 0.
        let horizontal = coverage & 1 != 0;
        let cross = coverage & 4 != 0;
        let body = p + 6;
        if format == 0 && horizontal && !cross && body + 8 <= d.len() {
            let n_pairs = u16_at(d, body) as usize;
            let mut q = body + 8;
            for _ in 0..n_pairs {
                if q + 6 > d.len() {
                    break;
                }
                let left = u16_at(d, q);
                let right = u16_at(d, q + 2);
                let value = i16_at(d, q + 4);
                out.insert((left, right), value);
                q += 6;
            }
        }
        if length < 6 {
            break;
        }
        p += length;
    }
    out
}

fn value_record_size(fmt: u16) -> usize {
    (fmt.count_ones() as usize) * 2
}

/// XAdvance from a ValueRecord (0 when that bit is off).
fn value_x_advance(d: &[u8], o: usize, fmt: u16) -> i16 {
    if fmt & 0x0004 == 0 {
        return 0;
    }
    let mut off = o;
    if fmt & 0x0001 != 0 {
        off += 2;
    }
    if fmt & 0x0002 != 0 {
        off += 2;
    }
    i16_at(d, off)
}

/// Class id for a glyph (format 1 array or format 2 ranges); 0 = class 0.
fn class_of(d: &[u8], class_def: usize, glyph: u16) -> u16 {
    if class_def + 2 > d.len() {
        return 0;
    }
    match u16_at(d, class_def) {
        1 => {
            let start = u16_at(d, class_def + 2);
            let n = u16_at(d, class_def + 4) as usize;
            let base = class_def + 6;
            if glyph < start || base + n * 2 > d.len() {
                return 0;
            }
            let i = (glyph - start) as usize;
            if i >= n {
                return 0;
            }
            u16_at(d, base + i * 2)
        }
        2 => {
            let n = u16_at(d, class_def + 2) as usize;
            let base = class_def + 4;
            if base + n * 6 > d.len() {
                return 0;
            }
            let mut lo = 0usize;
            let mut hi = n;
            while lo < hi {
                let mid = (lo + hi) / 2;
                let start = u16_at(d, base + mid * 6);
                let end = u16_at(d, base + mid * 6 + 2);
                if glyph < start {
                    hi = mid;
                } else if glyph > end {
                    lo = mid + 1;
                } else {
                    return u16_at(d, base + mid * 6 + 4);
                }
            }
            0
        }
        _ => 0,
    }
}

fn apply_pair_subtable(d: &[u8], sub: usize, out: &mut HashMap<(u16, u16), i16>) {
    if sub + 2 > d.len() {
        return;
    }
    match u16_at(d, sub) {
        1 => {
            if sub + 10 > d.len() {
                return;
            }
            let cov = sub + u16_at(d, sub + 2) as usize;
            let vf1 = u16_at(d, sub + 4);
            let vf2 = u16_at(d, sub + 6);
            let n_sets = u16_at(d, sub + 8) as usize;
            let v1s = value_record_size(vf1);
            let v2s = value_record_size(vf2);
            let rec = 2 + v1s + v2s;
            if vf1 & 0x0004 == 0 && vf2 & 0x0004 == 0 {
                return; // no XAdvance to harvest
            }
            let sets_base = sub + 10;
            if sets_base + n_sets * 2 > d.len() {
                return;
            }
            // Walk coverage glyphs in order (index i → glyph).
            let glyphs = coverage_glyphs(d, cov, n_sets);
            for (i, &left) in glyphs.iter().enumerate() {
                if i >= n_sets {
                    break;
                }
                let pair_set = sub + u16_at(d, sets_base + i * 2) as usize;
                if pair_set + 2 > d.len() {
                    continue;
                }
                let n_pairs = u16_at(d, pair_set) as usize;
                let mut q = pair_set + 2;
                for _ in 0..n_pairs {
                    if q + rec > d.len() {
                        break;
                    }
                    let right = u16_at(d, q);
                    let mut adj = value_x_advance(d, q + 2, vf1);
                    adj = adj.wrapping_add(value_x_advance(d, q + 2 + v1s, vf2));
                    if adj != 0 {
                        out.entry((left, right)).or_insert(adj);
                    }
                    q += rec;
                }
            }
        }
        2 => {
            if sub + 16 > d.len() {
                return;
            }
            let cov = sub + u16_at(d, sub + 2) as usize;
            let vf1 = u16_at(d, sub + 4);
            let vf2 = u16_at(d, sub + 6);
            let class1 = sub + u16_at(d, sub + 8) as usize;
            let class2 = sub + u16_at(d, sub + 10) as usize;
            let c1n = u16_at(d, sub + 12) as usize;
            let c2n = u16_at(d, sub + 14) as usize;
            let v1s = value_record_size(vf1);
            let v2s = value_record_size(vf2);
            let rec = v1s + v2s;
            if vf1 & 0x0004 == 0 && vf2 & 0x0004 == 0 {
                return;
            }
            let matrix = sub + 16;
            if matrix + c1n * c2n * rec > d.len() || c1n == 0 || c2n == 0 {
                return;
            }
            // Expand class×class into glyph pairs via coverage (left glyphs only).
            let lefts = coverage_glyphs(d, cov, 4096);
            // Build class2 → glyphs by scanning a generous glyph id range is too
            // heavy; instead store class-pair advances and resolve at kern lookup
            // time. For the overnight map we expand lefts × a class2 glyph list
            // gathered from ClassDef2 ranges / array.
            let rights_by_class = class_glyphs(d, class2, c2n);
            for &left in &lefts {
                let c1 = class_of(d, class1, left) as usize;
                if c1 >= c1n {
                    continue;
                }
                for c2 in 0..c2n {
                    let off = matrix + (c1 * c2n + c2) * rec;
                    let mut adj = value_x_advance(d, off, vf1);
                    adj = adj.wrapping_add(value_x_advance(d, off + v1s, vf2));
                    if adj == 0 {
                        continue;
                    }
                    for &right in &rights_by_class[c2] {
                        out.entry((left, right)).or_insert(adj);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Glyphs listed in a Coverage table (capped).
fn coverage_glyphs(d: &[u8], cov: usize, cap: usize) -> Vec<u16> {
    let mut out = Vec::new();
    if cov + 4 > d.len() {
        return out;
    }
    match u16_at(d, cov) {
        1 => {
            let n = (u16_at(d, cov + 2) as usize).min(cap);
            let base = cov + 4;
            if base + n * 2 > d.len() {
                return out;
            }
            for i in 0..n {
                out.push(u16_at(d, base + i * 2));
            }
        }
        2 => {
            let n = u16_at(d, cov + 2) as usize;
            let base = cov + 4;
            if base + n * 6 > d.len() {
                return out;
            }
            for i in 0..n {
                let start = u16_at(d, base + i * 6);
                let end = u16_at(d, base + i * 6 + 2);
                for g in start..=end {
                    out.push(g);
                    if out.len() >= cap {
                        return out;
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Per-class glyph lists from a ClassDef (class 0 stays empty — unused in PairPos2).
fn class_glyphs(d: &[u8], class_def: usize, class_count: usize) -> Vec<Vec<u16>> {
    let mut out = vec![Vec::new(); class_count];
    if class_def + 2 > d.len() || class_count == 0 {
        return out;
    }
    match u16_at(d, class_def) {
        1 => {
            let start = u16_at(d, class_def + 2);
            let n = u16_at(d, class_def + 4) as usize;
            let base = class_def + 6;
            if base + n * 2 > d.len() {
                return out;
            }
            for i in 0..n {
                let c = u16_at(d, base + i * 2) as usize;
                if c > 0 && c < class_count {
                    out[c].push(start.wrapping_add(i as u16));
                }
            }
        }
        2 => {
            let n = u16_at(d, class_def + 2) as usize;
            let base = class_def + 4;
            if base + n * 6 > d.len() {
                return out;
            }
            for i in 0..n {
                let start = u16_at(d, base + i * 6);
                let end = u16_at(d, base + i * 6 + 2);
                let c = u16_at(d, base + i * 6 + 4) as usize;
                if c == 0 || c >= class_count {
                    continue;
                }
                for g in start..=end {
                    out[c].push(g);
                    if out[c].len() > 4096 {
                        break;
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn apply_pair_lookup(d: &[u8], lookup: usize, out: &mut HashMap<(u16, u16), i16>) {
    if lookup + 6 > d.len() {
        return;
    }
    let lookup_type = u16_at(d, lookup);
    let flag = u16_at(d, lookup + 2);
    let n_sub = u16_at(d, lookup + 4) as usize;
    let offs = lookup + 6;
    if offs + n_sub * 2 > d.len() {
        return;
    }
    // MarkFilteringSet present when bit 4 of lookupFlag is set — skip past it later if needed.
    let _ = flag;
    for i in 0..n_sub {
        let sub = lookup + u16_at(d, offs + i * 2) as usize;
        match lookup_type {
            2 => apply_pair_subtable(d, sub, out),
            9 => {
                // Extension positioning: posFormat, extensionLookupType, Offset32.
                if sub + 8 > d.len() || u16_at(d, sub) != 1 {
                    continue;
                }
                let ext_type = u16_at(d, sub + 2);
                let ext = sub + u32_at(d, sub + 4) as usize;
                if ext_type == 2 {
                    apply_pair_subtable(d, ext, out);
                }
            }
            _ => {}
        }
    }
}

/// Horizontal pair XAdvances from the GPOS `kern` feature (PairPos only).
fn parse_gpos_kern(d: &[u8], gpos: usize) -> HashMap<(u16, u16), i16> {
    let mut out = HashMap::new();
    if gpos + 10 > d.len() || u16_at(d, gpos) != 1 {
        return out;
    }
    let script_list = gpos + u16_at(d, gpos + 4) as usize;
    let feature_list = gpos + u16_at(d, gpos + 6) as usize;
    let lookup_list = gpos + u16_at(d, gpos + 8) as usize;
    if script_list + 2 > d.len() || feature_list + 2 > d.len() || lookup_list + 2 > d.len() {
        return out;
    }
    // Prefer Latin default LangSys; else first script's default.
    let n_scripts = u16_at(d, script_list) as usize;
    let mut lang = None;
    let mut fallback = None;
    for i in 0..n_scripts {
        let rec = script_list + 2 + i * 6;
        if rec + 6 > d.len() {
            break;
        }
        let tag = [d[rec], d[rec + 1], d[rec + 2], d[rec + 3]];
        let script = script_list + u16_at(d, rec + 4) as usize;
        if script + 2 > d.len() {
            continue;
        }
        let def = u16_at(d, script);
        if def == 0 {
            continue;
        }
        let ls = script + def as usize;
        if tag == *b"latn" {
            lang = Some(ls);
            break;
        }
        if fallback.is_none() {
            fallback = Some(ls);
        }
    }
    let Some(lang) = lang.or(fallback) else {
        return out;
    };
    if lang + 6 > d.len() {
        return out;
    }
    let n_feat = u16_at(d, lang + 4) as usize;
    let feat_idx_base = lang + 6;
    if feat_idx_base + n_feat * 2 > d.len() {
        return out;
    }
    let n_features = u16_at(d, feature_list) as usize;
    let mut kern_lookups: Vec<u16> = Vec::new();
    for i in 0..n_feat {
        let fi = u16_at(d, feat_idx_base + i * 2) as usize;
        if fi >= n_features {
            continue;
        }
        let frec = feature_list + 2 + fi * 6;
        if frec + 6 > d.len() {
            continue;
        }
        let tag = [d[frec], d[frec + 1], d[frec + 2], d[frec + 3]];
        if tag != *b"kern" {
            continue;
        }
        let feature = feature_list + u16_at(d, frec + 4) as usize;
        if feature + 4 > d.len() {
            continue;
        }
        let n_look = u16_at(d, feature + 2) as usize;
        let lbase = feature + 4;
        if lbase + n_look * 2 > d.len() {
            continue;
        }
        for j in 0..n_look {
            kern_lookups.push(u16_at(d, lbase + j * 2));
        }
    }
    let n_lookups = u16_at(d, lookup_list) as usize;
    for li in kern_lookups {
        let i = li as usize;
        if i >= n_lookups {
            continue;
        }
        let off_pos = lookup_list + 2 + i * 2;
        if off_pos + 2 > d.len() {
            continue;
        }
        let lookup = lookup_list + u16_at(d, off_pos) as usize;
        apply_pair_lookup(d, lookup, &mut out);
    }
    out
}

/// A rendered glyph: coverage (0..255) in a w x h box placed at (ox, oy)
/// from the pen on the baseline; `adv` = advance in pixels.
#[derive(Clone, Debug, Default)]
pub struct Bitmap {
    pub w: i32,
    pub h: i32,
    pub ox: i32,
    pub oy: i32,
    pub adv: f32,
    pub a: Vec<u8>,
}

impl Font {
    pub fn parse(data: Vec<u8>) -> Option<Font> {
        let d = &data;
        // A collection: use its first font.
        let base = if d.get(0..4) == Some(b"ttcf") { u32_at(d, 12) as usize } else { 0 };
        let n = u16_at(d, base + 4) as usize;
        let mut tables: HashMap<[u8; 4], usize> = HashMap::new();
        for i in 0..n {
            let r = base + 12 + i * 16;
            let tag: [u8; 4] = d.get(r..r + 4)?.try_into().ok()?;
            tables.insert(tag, u32_at(d, r + 8) as usize);
        }
        let t = |tag: &[u8; 4]| tables.get(tag).copied();
        let head = t(b"head")?;
        let maxp = t(b"maxp")?;
        let hhea = t(b"hhea")?;
        let cmap = t(b"cmap")?;
        let upem = u16_at(d, head + 18) as f32;
        if upem <= 0.0 {
            return None;
        }
        // Prefer the full Unicode table (3,10) format 12, then BMP (3,1 / 0,x) format 4.
        let mut best: Option<(u8, Cmap)> = None;
        for i in 0..u16_at(d, cmap + 2) as usize {
            let r = cmap + 4 + i * 8;
            let (pid, eid) = (u16_at(d, r), u16_at(d, r + 2));
            let off = cmap + u32_at(d, r + 4) as usize;
            let fmt = u16_at(d, off);
            let rank = match (pid, eid, fmt) {
                (3, 10, 12) | (0, _, 12) => 3,
                (3, 1, 4) => 2,
                (0, _, 4) => 1,
                _ => 0,
            };
            if rank > 0 && best.as_ref().is_none_or(|b| rank > b.0) {
                best = Some((rank, if fmt == 12 { Cmap::F12(off) } else { Cmap::F4(off) }));
            }
        }
        // GPOS PairPos first (modern fonts); legacy `kern` overrides on conflict.
        let mut kern = t(b"GPOS").map(|o| parse_gpos_kern(d, o)).unwrap_or_default();
        if let Some(o) = t(b"kern") {
            for (k, v) in parse_kern(d, o) {
                kern.insert(k, v);
            }
        }
        let mut f = Font {
            upem,
            num_glyphs: u16_at(d, maxp + 4),
            long_loca: i16_at(d, head + 50) == 1,
            loca: t(b"loca")?,
            glyf: t(b"glyf")?,
            hmtx: t(b"hmtx")?,
            n_hmetrics: u16_at(d, hhea + 34),
            cmap: best?.1,
            kern,
            ascender: i16_at(d, hhea + 4) as f32,
            descender: i16_at(d, hhea + 6) as f32,
            cap: 0.0,
            data,
        };
        let h = f.glyph_index('H');
        f.cap = f.bbox(h).map_or(f.ascender * 0.7, |b| b.3 as f32);
        Some(f)
    }

    pub fn glyph_index(&self, c: char) -> u16 {
        let d = &self.data;
        let c = c as u32;
        match self.cmap {
            Cmap::F12(o) => {
                let n = u32_at(d, o + 12) as usize;
                for g in 0..n {
                    let r = o + 16 + g * 12;
                    let (a, b) = (u32_at(d, r), u32_at(d, r + 4));
                    if c >= a && c <= b {
                        return (u32_at(d, r + 8) + (c - a)) as u16;
                    }
                }
                0
            }
            Cmap::F4(o) => {
                if c > 0xFFFF {
                    return 0;
                }
                let segs = u16_at(d, o + 6) as usize / 2;
                let ends = o + 14;
                let starts = ends + segs * 2 + 2;
                let deltas = starts + segs * 2;
                let ranges = deltas + segs * 2;
                for i in 0..segs {
                    let end = u16_at(d, ends + i * 2) as u32;
                    if end < c {
                        continue;
                    }
                    let start = u16_at(d, starts + i * 2) as u32;
                    if start > c {
                        return 0;
                    }
                    let delta = u16_at(d, deltas + i * 2) as u32;
                    let ro = u16_at(d, ranges + i * 2) as usize;
                    if ro == 0 {
                        return ((c + delta) & 0xFFFF) as u16;
                    }
                    let addr = ranges + i * 2 + ro + 2 * (c - start) as usize;
                    let g = u16_at(d, addr) as u32;
                    return if g == 0 { 0 } else { ((g + delta) & 0xFFFF) as u16 };
                }
                0
            }
        }
    }

    /// Units per em.
    pub fn em(&self) -> f32 {
        self.upem
    }

    pub fn has(&self, c: char) -> bool {
        self.glyph_index(c) != 0
    }

    fn advance(&self, g: u16) -> f32 {
        let i = g.min(self.n_hmetrics.saturating_sub(1)) as usize;
        u16_at(&self.data, self.hmtx + i * 4) as f32
    }

    /// Kerning between two characters in font units (0 when the pair is absent).
    pub fn kern_units(&self, left: char, right: char) -> f32 {
        let (a, b) = (self.glyph_index(left), self.glyph_index(right));
        self.kern.get(&(a, b)).copied().unwrap_or(0) as f32
    }

    /// Kerning in pixels at `px` pixels per em.
    pub fn kern_px(&self, left: char, right: char, px: f32) -> f32 {
        self.kern_units(left, right) * px / self.upem
    }

    /// Byte range of glyph g in `glyf` (None = empty glyph).
    fn range(&self, g: u16) -> Option<(usize, usize)> {
        if g >= self.num_glyphs {
            return None;
        }
        let (a, b) = if self.long_loca {
            (u32_at(&self.data, self.loca + g as usize * 4) as usize, u32_at(&self.data, self.loca + g as usize * 4 + 4) as usize)
        } else {
            (u16_at(&self.data, self.loca + g as usize * 2) as usize * 2, u16_at(&self.data, self.loca + g as usize * 2 + 2) as usize * 2)
        };
        (b > a).then_some((self.glyf + a, self.glyf + b))
    }

    fn bbox(&self, g: u16) -> Option<(i16, i16, i16, i16)> {
        let (o, _) = self.range(g)?;
        let d = &self.data;
        Some((i16_at(d, o + 2), i16_at(d, o + 4), i16_at(d, o + 6), i16_at(d, o + 8)))
    }

    /// Outline of glyph g as closed polygons (font units, curves flattened).
    fn outline(&self, g: u16, depth: u32, out: &mut Vec<Vec<(f32, f32)>>) {
        let Some((o, end)) = self.range(g) else { return };
        if depth > 6 {
            return;
        }
        let d = &self.data;
        let nc = i16_at(d, o);
        if nc >= 0 {
            let nc = nc as usize;
            let mut ends = Vec::with_capacity(nc);
            for i in 0..nc {
                ends.push(u16_at(d, o + 10 + i * 2) as usize);
            }
            let npts = ends.last().map_or(0, |e| e + 1);
            let ins = u16_at(d, o + 10 + nc * 2) as usize;
            let mut p = o + 12 + nc * 2 + ins;
            let mut flags = Vec::with_capacity(npts);
            while flags.len() < npts && p < end {
                let f = d[p];
                p += 1;
                flags.push(f);
                if f & 8 != 0 && p < end {
                    let r = d[p];
                    p += 1;
                    for _ in 0..r {
                        flags.push(f);
                    }
                }
            }
            flags.truncate(npts);
            let mut xs = Vec::with_capacity(npts);
            let mut v = 0i32;
            for &f in &flags {
                if f & 2 != 0 {
                    let dx = *d.get(p).unwrap_or(&0) as i32;
                    p += 1;
                    v += if f & 16 != 0 { dx } else { -dx };
                } else if f & 16 == 0 {
                    v += i16_at(d, p) as i32;
                    p += 2;
                }
                xs.push(v);
            }
            let mut ys = Vec::with_capacity(npts);
            v = 0;
            for &f in &flags {
                if f & 4 != 0 {
                    let dy = *d.get(p).unwrap_or(&0) as i32;
                    p += 1;
                    v += if f & 32 != 0 { dy } else { -dy };
                } else if f & 32 == 0 {
                    v += i16_at(d, p) as i32;
                    p += 2;
                }
                ys.push(v);
            }
            if xs.len() < npts || ys.len() < npts {
                return;
            }
            let mut s = 0;
            for &e in &ends {
                if e < s || e >= npts {
                    break;
                }
                let pts: Vec<(f32, f32, bool)> = (s..=e).map(|i| (xs[i] as f32, ys[i] as f32, flags[i] & 1 != 0)).collect();
                out.push(flatten(&pts));
                s = e + 1;
            }
        } else {
            // Composite: parts, each moved (and maybe scaled).
            let mut p = o + 10;
            loop {
                let flags = u16_at(d, p);
                let gi = u16_at(d, p + 2);
                p += 4;
                let (dx, dy) = if flags & 1 != 0 {
                    let r = (i16_at(d, p) as f32, i16_at(d, p + 2) as f32);
                    p += 4;
                    r
                } else {
                    let r = (d.get(p).copied().unwrap_or(0) as i8 as f32, d.get(p + 1).copied().unwrap_or(0) as i8 as f32);
                    p += 2;
                    r
                };
                let (dx, dy) = if flags & 2 != 0 { (dx, dy) } else { (0.0, 0.0) };
                let f2 = |o: usize| i16_at(d, o) as f32 / 16384.0;
                let (mut a, mut b, mut c, mut e) = (1.0, 0.0, 0.0, 1.0);
                if flags & 8 != 0 {
                    a = f2(p);
                    e = a;
                    p += 2;
                } else if flags & 0x40 != 0 {
                    a = f2(p);
                    e = f2(p + 2);
                    p += 4;
                } else if flags & 0x80 != 0 {
                    a = f2(p);
                    b = f2(p + 2);
                    c = f2(p + 4);
                    e = f2(p + 6);
                    p += 8;
                }
                let mut part = Vec::new();
                self.outline(gi, depth + 1, &mut part);
                for poly in part {
                    out.push(poly.into_iter().map(|(x, y)| (a * x + c * y + dx, b * x + e * y + dy)).collect());
                }
                if flags & 0x20 == 0 || p >= end {
                    break;
                }
            }
        }
    }

    /// Glyph for `c` at `px` pixels per em (`x_shift` = sub-pixel start, 0..1).
    pub fn render(&self, c: char, px: f32, embolden: f32) -> Bitmap {
        let g = self.glyph_index(c);
        let sc = px / self.upem;
        let adv = self.advance(g) * sc;
        let mut polys = Vec::new();
        self.outline(g, 0, &mut polys);
        if polys.is_empty() {
            return Bitmap { adv, ..Default::default() };
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in &polys {
            for &(x, y) in p {
                x0 = x0.min(x * sc);
                x1 = x1.max(x * sc);
                y0 = y0.min(-y * sc);
                y1 = y1.max(-y * sc);
            }
        }
        // A size out of a damaged file (not a number, or larger than any picture): nothing to draw.
        let fits = |a: f32, b: f32| a.abs() < 100_000.0 && b.abs() < 100_000.0 && b - a < 16_384.0;
        if !px.is_finite() || !fits(x0, x1) || !fits(y0, y1) {
            return Bitmap { adv: if adv.is_finite() { adv } else { 0.0 }, ..Default::default() };
        }
        let pad = embolden.ceil() as i32 + 1;
        let (bx, by) = (x0.floor() as i32 - pad, y0.floor() as i32 - pad);
        let w = (x1.ceil() as i32 + pad - bx).max(1);
        let h = (y1.ceil() as i32 + pad - by).max(1);
        let mut r = Raster::new(w as usize, h as usize);
        for p in &polys {
            let n = p.len();
            for i in 0..n {
                let (ax, ay) = p[i];
                let (cx, cy) = p[(i + 1) % n];
                r.line((ax * sc - bx as f32, -ay * sc - by as f32), (cx * sc - bx as f32, -cy * sc - by as f32));
            }
        }
        let mut a = r.coverage();
        if embolden > 0.0 {
            // Thicken a touch (max with the neighbours, weighted).
            let src = a.clone();
            let k = embolden.min(1.0);
            for y in 0..h as usize {
                for x in 1..w as usize {
                    let i = y * w as usize + x;
                    let m = src[i].max((src[i - 1] as f32 * k) as u8);
                    a[i] = m;
                }
            }
        }
        Bitmap { w, h, ox: bx, oy: by, adv, a }
    }
}

/// A TrueType contour (on / off-curve points) as a flattened polygon.
fn flatten(pts: &[(f32, f32, bool)]) -> Vec<(f32, f32)> {
    let n = pts.len();
    let mut out = Vec::new();
    if n == 0 {
        return out;
    }
    let mid = |a: (f32, f32, bool), b: (f32, f32, bool)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    // Start on an on-curve point (or the midpoint of two off-curve ones).
    let first = (0..n).find(|&i| pts[i].2);
    let (start, order): ((f32, f32), Vec<usize>) = match first {
        Some(i) => ((pts[i].0, pts[i].1), (1..=n).map(|k| (i + k) % n).collect()),
        None => (mid(pts[n - 1], pts[0]), (0..n).collect()),
    };
    out.push(start);
    let mut cur = start;
    let mut ctrl: Option<(f32, f32)> = None;
    let quad = |out: &mut Vec<(f32, f32)>, a: (f32, f32), c: (f32, f32), b: (f32, f32)| {
        let len = ((c.0 - a.0).abs() + (c.1 - a.1).abs() + (b.0 - c.0).abs() + (b.1 - c.1).abs()).max(1.0);
        let steps = ((len / 60.0).sqrt() * 3.0).ceil().clamp(2.0, 16.0) as usize;
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let u = 1.0 - t;
            out.push((u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0, u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1));
        }
    };
    for i in order {
        let p = pts[i];
        if p.2 {
            match ctrl.take() {
                Some(c) => quad(&mut out, cur, c, (p.0, p.1)),
                None => out.push((p.0, p.1)),
            }
            cur = (p.0, p.1);
        } else {
            if let Some(c) = ctrl {
                let m = ((c.0 + p.0) / 2.0, (c.1 + p.1) / 2.0);
                quad(&mut out, cur, c, m);
                cur = m;
            }
            ctrl = Some((p.0, p.1));
        }
    }
    if let Some(c) = ctrl {
        quad(&mut out, cur, c, start);
    }
    out
}

/// Signed-area accumulation rasteriser.
pub(crate) struct Raster {
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Raster {
    pub(crate) fn new(w: usize, h: usize) -> Raster {
        Raster { w, h, a: vec![0.0; w * h + 4] }
    }

    pub(crate) fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        if (p0.1 - p1.1).abs() <= f32::EPSILON {
            return;
        }
        let (dir, p0, p1) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        let y0 = p0.1.max(0.0) as usize;
        if p0.1 < 0.0 {
            x -= p0.1 * dxdy;
        }
        let w = self.w;
        let ymax = self.h.min(p1.1.ceil().max(0.0) as usize);
        for y in y0..ymax {
            let ls = y * w;
            let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (xa, xb) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let xa = xa.max(0.0);
            let xb = xb.max(0.0).min(w as f32);
            let xaf = xa.floor();
            let xai = xaf as usize;
            let xbc = xb.ceil();
            let xbi = xbc as usize;
            let alen = self.a.len();
            let idx = move |i: usize| (ls + i).min(alen - 1);
            if xbi <= xai + 1 {
                let xmf = (0.5 * (x + xnext)).clamp(0.0, w as f32) - xaf;
                let i0 = idx(xai);
                self.a[i0] += d - d * xmf;
                let i1 = idx(xai + 1);
                self.a[i1] += d * xmf;
            } else {
                let s = (xb - xa).recip();
                let x0f = xa - xaf;
                let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
                let x1f = xb - xbc + 1.0;
                let am = 0.5 * s * x1f * x1f;
                let i0 = idx(xai);
                self.a[i0] += d * a0;
                if xbi == xai + 2 {
                    let i1 = idx(xai + 1);
                    self.a[i1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - x0f);
                    let i1 = idx(xai + 1);
                    self.a[i1] += d * (a1 - a0);
                    for xi in xai + 2..xbi - 1 {
                        let i = idx(xi);
                        self.a[i] += d * s;
                    }
                    let a2 = a1 + (xbi - xai - 3) as f32 * s;
                    let i2 = idx(xbi - 1);
                    self.a[i2] += d * (1.0 - a2 - am);
                }
                let i3 = idx(xbi);
                self.a[i3] += d * am;
            }
            x = xnext;
        }
    }

    pub(crate) fn coverage(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.w * self.h];
        for y in 0..self.h {
            let mut acc = 0.0f32;
            for x in 0..self.w {
                acc += self.a[y * self.w + x];
                out[y * self.w + x] = (acc.abs().min(1.0) * 255.0 + 0.5) as u8;
            }
        }
        out
    }
}

/// The interface font from the system, if one is found (Windows: Segoe UI;
/// Linux: DejaVu Sans, Noto Sans, Liberation Sans, ...).
pub fn system_font() -> Option<Font> {
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    if cfg!(windows) {
        let win = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        for f in ["seguisb.ttf", "segoeui.ttf", "tahoma.ttf", "arial.ttf"] {
            paths.push(win.join("Fonts").join(f));
        }
    } else {
        for f in [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf",
            "/usr/share/fonts/TTF/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        ] {
            paths.push(f.into());
        }
    }
    paths.into_iter().find_map(|p| std::fs::read(p).ok().and_then(Font::parse).filter(|f| f.has('A') && f.has('a')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasteriser_fills_a_square_exactly() {
        let mut r = Raster::new(8, 8);
        let sq = [(1.5, 1.0), (5.5, 1.0), (5.5, 5.0), (1.5, 5.0)];
        for i in 0..4 {
            r.line(sq[i], sq[(i + 1) % 4]);
        }
        let c = r.coverage();
        assert_eq!(c[2 * 8 + 3], 255);
        assert_eq!(c[2 * 8 + 1], 128, "half-covered column");
        assert_eq!(c[6 * 8 + 3], 0);
    }

    #[test]
    fn quadratic_contours_close() {
        // One on-curve point and three off-curve: a rounded shape, closed.
        let p = flatten(&[(0.0, 0.0, true), (10.0, 0.0, false), (10.0, 10.0, false), (0.0, 10.0, false)]);
        assert!(p.len() > 6);
        assert_eq!(p[0], (0.0, 0.0));
    }

    #[test]
    fn system_font_renders_when_present() {
        let Some(f) = system_font() else { return };
        let g = f.render('H', 16.0, 0.0);
        assert!(g.w > 4 && g.h > 6, "{}x{}", g.w, g.h);
        assert!(g.a.iter().filter(|v| **v > 200).count() > 10);
        assert!(f.render(' ', 16.0, 0.0).adv > 2.0);
        for px in [f32::NAN, f32::INFINITY, 1e30, -1e30, 1e7] {
            assert!(f.render('H', px, 0.0).a.is_empty(), "a size from a damaged file draws nothing");
        }
    }

    #[test]
    fn punctuation_renders() {
        let Some(f) = system_font() else { return };
        for c in ['\'', '"', ',', '.', '-', 'i', 'j'] {
            let g = f.render(c, 16.0, 0.0);
            let ink = g.a.iter().filter(|v| **v > 100).count();
            eprintln!("{c:?}: glyph {} {}x{} at ({}, {}) ink {ink}", f.glyph_index(c), g.w, g.h, g.ox, g.oy);
            assert!(ink > 0, "{c:?} has no ink");
        }
    }

    #[test]
    fn thin_strokes_keep_their_ink() {
        // A narrow rectangle (an apostrophe) keeps full coverage on its right side.
        let mut r = Raster::new(4, 6);
        let q = [(2.98, 1.97), (2.98, 4.46), (1.96, 4.46), (1.96, 1.97)];
        for i in 0..4 {
            r.line(q[i], q[(i + 1) % 4]);
        }
        let c = r.coverage();
        assert!(c[2 * 4 + 2] > 240, "{:?}", &c[8..12]);
        let Some(f) = system_font() else { return };
        let g = f.render('\'', 8.0 * f.em() / f.cap, 0.0);
        assert!(g.a.iter().any(|v| *v > 200), "apostrophe has solid ink");
    }

    /// System fonts that ship a legacy `kern` table expose a common pair.
    #[test]
    fn kern_table_loads_when_present() {
        let Some(f) = system_font() else { return };
        // Arial / Tahoma / Segoe typically kern "AV" or "To".
        let pairs = [('A', 'V'), ('T', 'o'), ('W', 'A'), ('L', 'T')];
        let hit = pairs.iter().copied().find(|&(a, b)| f.kern_units(a, b) != 0.0);
        let Some((a, b)) = hit else { return };
        assert_eq!(f.kern_px(a, b, f.em()), f.kern_units(a, b));
    }

    /// GPOS-only proportional fonts (Carlito / Caladea) still kern via PairPos.
    #[test]
    fn gpos_kern_loads_when_no_kern_table() {
        let paths = [
            r"C:\Windows\Fonts\Carlito-Regular.ttf",
            r"C:\Windows\Fonts\Caladea-Regular.ttf",
        ];
        let Some(data) = paths.iter().find_map(|p| std::fs::read(p).ok()) else {
            return;
        };
        let Some(f) = Font::parse(data) else { return };
        let pairs = [('A', 'V'), ('T', 'o'), ('W', 'A'), ('L', 'T'), ('A', 'T'), ('F', 'A')];
        let hit = pairs.iter().copied().find(|&(a, b)| f.kern_units(a, b) != 0.0);
        assert!(hit.is_some(), "expected a GPOS kern pair in a GPOS-only font");
    }
}
