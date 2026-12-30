// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Parametric stereo (HE-AAC v2; ISO/IEC 14496-3, 8.6.4): one channel and,
//! for up to 20 frequency ranges, how loud it is on either side and how alike
//! the sides are. A second, unlike channel is made from the first by delays
//! and all-pass filters, and the two are mixed as asked.
//!
//! The baseline form: 20 ranges (34 sent are brought down to them), without
//! the optional phase differences, which players may leave out.

use super::aac_sbr::{codes, Bands, AHEAD, C, SLOTS};
use super::bits::BitReader;
use std::sync::OnceLock;

/// Ranges with their own numbers, and the bands they are made of: the lowest
/// three of the 64 bands are split into ten.
const RANGES: usize = 20;
const BANDS: usize = 71;
/// Bands with the all-pass filters; from there a long delay; then a short one.
const ALLPASS: usize = 30;
const LONG_DELAY: usize = 42;
/// The delays of the three all-pass filters, in slots.
const LINKS: [usize; 3] = [3, 4, 5];
/// Slots of the past kept.
const PAST: usize = 14;

/// The range of each band.
const RANGE: [u8; BANDS] = {
    let mut r = [19u8; BANDS];
    let first = [1u8, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 14, 15, 15, 15, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18, 18];
    let mut i = 0;
    while i < first.len() {
        r[i] = first[i];
        i += 1;
    }
    r
};

/// Differences in level (dB), coarse and fine, and likeness, by their numbers.
const LEVEL: [f32; 15] = [-25.0, -18.0, -14.0, -10.0, -7.0, -4.0, -2.0, 0.0, 2.0, 4.0, 7.0, 10.0, 14.0, 18.0, 25.0];
const LEVEL_FINE: [f32; 31] = [
    -50.0, -45.0, -40.0, -35.0, -30.0, -25.0, -22.0, -19.0, -16.0, -13.0, -10.0, -8.0, -6.0, -4.0, -2.0, 0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 13.0, 16.0, 19.0, 22.0, 25.0, 30.0, 35.0, 40.0, 45.0, 50.0,
];
const LIKENESS: [f32; 8] = [1.0, 0.937, 0.84118, 0.60092, 0.36764, 0.0, -0.589, -1.0];

/// Splitting the lowest band in eight, and the next two in two (13 taps, the middle one last).
const EIGHT: [f64; 7] = [0.00746082949812, 0.02270420949825, 0.04546865930473, 0.07266113929591, 0.09885108575264, 0.11793710567217, 0.125];
const TWO: [f64; 7] = [0.0, 0.01899487526049, 0.0, -0.07293139167538, 0.0, 0.30596630545168, 0.5];

struct Fixed {
    /// The eight filters of the lowest band.
    eight: [[C; 13]; 8],
    two: [f32; 13],
    /// Per band: the phase before the filters, and in each of them.
    phase: [C; ALLPASS],
    link_phase: [[C; 3]; ALLPASS],
    /// Per band: how strongly each filter answers.
    decay: [[f32; 3]; ALLPASS],
}

fn fixed() -> &'static Fixed {
    static T: OnceLock<Fixed> = OnceLock::new();
    T.get_or_init(|| {
        use std::f64::consts::PI;
        let turn = |a: f64| [a.cos() as f32, a.sin() as f32];
        // Each band's middle, in bands of the 64.
        let centre = |k: usize| if k < 10 { [-3.0, -1.0, 1.0, 3.0, 5.0, 7.0, 10.0, 14.0, 18.0, 22.0][k] / 8.0 } else { k as f64 - 6.5 };
        Fixed {
            eight: std::array::from_fn(|q| {
                std::array::from_fn(|n| {
                    let a = PI / 4.0 * (q as f64 + 0.5) * (n as f64 - 6.0);
                    let g = EIGHT[n.min(12 - n)];
                    [(g * a.cos()) as f32, (g * a.sin()) as f32]
                })
            }),
            two: std::array::from_fn(|n| TWO[n.min(12 - n)] as f32),
            phase: std::array::from_fn(|k| turn(-PI * 0.39 * centre(k))),
            link_phase: std::array::from_fn(|k| [0.43, 0.75, 0.347].map(|q| turn(-PI * q * centre(k)))),
            decay: std::array::from_fn(|k| [0.65143905753106, 0.56471812200776, 0.48954165955695].map(|a: f64| (a * (1.0 - 0.05 * (k as f64 - 10.0).max(0.0)).max(0.0)) as f32)),
        }
    })
}

/// What a header (sent now and then) says.
#[derive(Clone, Copy, Default)]
struct Form {
    level: bool,
    level_mode: u8,
    like: bool,
    like_mode: u8,
    extra: bool,
}

/// One set of numbers, valid until its end (a slot).
#[derive(Clone, Copy)]
struct Set {
    end: usize,
    level: [i8; 34],
    like: [i8; 34],
}

/// How the two channels are mixed from the first and the made-up one:
/// left from (first, second), right from (first, second).
type Mix = [f32; 4];

pub struct Ps {
    form: Option<Form>,
    sets: Vec<Set>,
    /// The last numbers, for the next frame's differences.
    last: ([i8; 34], [i8; 34]),
    /// The frame's bands (band, then slot), with `PAST` slots before them.
    s: Vec<[C; PAST + SLOTS]>,
    /// The lowest three bands' past, for the splitting.
    past: [[C; 6]; 3],
    /// The all-pass filters' past: band, filter, slot (the last five).
    links: Vec<[[C; 5]; 3]>,
    /// Transients: per range the peak falling away, its distance, the level.
    peak: [f32; RANGES],
    fall: [f32; RANGES],
    level: [f32; RANGES],
    mix: [Mix; RANGES],
    out: [Bands; 2],
    /// Levels and likeness were sent whole since the start.
    whole: [bool; 2],
}

const NUMBERS: [usize; 6] = [10, 20, 34, 10, 20, 34];

impl Ps {
    pub fn new() -> Ps {
        Ps {
            form: None,
            sets: Vec::new(),
            last: ([0; 34], [0; 34]),
            s: vec![[[0.0; 2]; PAST + SLOTS]; BANDS],
            past: [[[0.0; 2]; 6]; 3],
            links: vec![[[[0.0; 2]; 5]; 3]; ALLPASS],
            peak: [0.0; RANGES],
            fall: [0.0; RANGES],
            level: [0.0; RANGES],
            mix: [[1.0, 0.0, 1.0, 0.0]; RANGES],
            out: [vec![[[0.0; 2]; 64]; SLOTS], vec![[[0.0; 2]; 64]; SLOTS]],
            whole: [false; 2],
        }
    }

    /// Nothing is missing from before (see `Sbr::settled`).
    pub(super) fn settled(&self) -> bool {
        self.form.is_some() && self.whole == [true; 2]
    }

    /// The numbers of the next frame (ps_data).
    pub fn read(&mut self, r: &mut BitReader) {
        self.sets.clear();
        if r.flag() {
            let mut f = Form { level: r.flag(), ..Default::default() };
            if f.level {
                f.level_mode = r.f(3) as u8;
            }
            f.like = r.flag();
            if f.like {
                f.like_mode = r.f(3) as u8;
            }
            f.extra = r.flag();
            if f.level_mode > 5 || f.like_mode > 5 {
                self.form = None;
                return;
            }
            self.form = Some(f);
        }
        let Some(f) = self.form else { return };
        let placed = r.flag();
        let n = [[0usize, 1, 2, 4], [1, 2, 3, 4]][placed as usize][r.f(2) as usize];
        let ends: Vec<usize> = if placed { (0..n).map(|_| r.f(5) as usize + 1).collect() } else { (1..=n).map(|e| e * SLOTS / n).collect() };
        let codes = codes();
        let read = |r: &mut BitReader, whole: &mut bool, last: &mut [i8; 34], count: usize, most: (i32, i32), book: &dyn Fn(bool, &mut BitReader) -> i32| -> Vec<[i8; 34]> {
            (0..n)
                .map(|_| {
                    let time = r.flag();
                    *whole |= !time;
                    let mut v = 0;
                    for l in last.iter_mut().take(count) {
                        v = book(time, r) + if time { *l as i32 } else { v };
                        *l = v.clamp(most.0, most.1) as i8;
                    }
                    *last
                })
                .collect()
        };
        let levels = if f.level {
            let fine = f.level_mode > 2;
            let most = if fine { 15 } else { 7 };
            read(r, &mut self.whole[0], &mut self.last.0, NUMBERS[f.level_mode as usize], (-most, most), &|t, r| codes.iid(fine, t, r))
        } else {
            (self.last.0, self.whole[0]) = ([0; 34], true);
            vec![[0; 34]; n]
        };
        let likes = if f.like {
            read(r, &mut self.whole[1], &mut self.last.1, NUMBERS[f.like_mode as usize], (0, 7), &|t, r| codes.icc(t, r))
        } else {
            (self.last.1, self.whole[1]) = ([0; 34], true);
            vec![[0; 34]; n]
        };
        if f.extra {
            // (Phase differences: not used by the baseline form.)
            let mut c = r.f(4) as usize;
            if c == 15 {
                c += r.f(8) as usize;
            }
            r.skip(8 * c);
        }
        let mut from = 0;
        for ((end, level), like) in ends.into_iter().zip(levels).zip(likes) {
            if end > from {
                self.sets.push(Set { end, level, like });
                from = end;
            }
        }
    }

    /// Ten or 34 numbers as 20.
    fn to_ranges(v: &[i8; 34], sent: usize) -> [i8; RANGES] {
        let p = |i: usize| v[i] as i32;
        match sent {
            10 => std::array::from_fn(|k| v[k / 2]),
            34 => [
                (2 * p(0) + p(1)) / 3,
                (p(1) + 2 * p(2)) / 3,
                (2 * p(3) + p(4)) / 3,
                (p(4) + 2 * p(5)) / 3,
                (p(6) + p(7)) / 2,
                (p(8) + p(9)) / 2,
                p(10),
                p(11),
                (p(12) + p(13)) / 2,
                (p(14) + p(15)) / 2,
                p(16),
                p(17),
                p(18),
                p(19),
                (p(20) + p(21)) / 2,
                (p(22) + p(23)) / 2,
                (p(24) + p(25)) / 2,
                (p(26) + p(27)) / 2,
                (p(28) + p(29) + p(30) + p(31)) / 4,
                (p(32) + p(33)) / 2,
            ]
            .map(|v| v as i8),
            _ => std::array::from_fn(|k| v[k]),
        }
    }

    fn mixes(f: &Form, set: &Set) -> [Mix; RANGES] {
        let level = Self::to_ranges(&set.level, NUMBERS[f.level_mode as usize]);
        let like = Self::to_ranges(&set.like, NUMBERS[f.like_mode as usize]);
        std::array::from_fn(|k| {
            let db = if f.level_mode > 2 { LEVEL_FINE[(level[k] + 15) as usize] } else { LEVEL[(level[k] + 7) as usize] };
            let c = 10f32.powf(db / 20.0);
            let rho = LIKENESS[like[k] as usize];
            if f.like_mode < 3 {
                let right = (2.0 / (1.0 + c * c)).sqrt();
                let left = c * right;
                let a = 0.5 * rho.acos();
                let b = a * (right - left) * std::f32::consts::FRAC_1_SQRT_2;
                [left * (b + a).cos(), left * (b + a).sin(), right * (b - a).cos(), right * (b - a).sin()]
            } else {
                let rho = rho.max(0.05);
                let a = 0.5 * (2.0 * c * rho).atan2(c * c - 1.0);
                let mu = c + 1.0 / c;
                let mu = (1.0 + (4.0 * rho * rho - 4.0) / (mu * mu)).max(0.0).sqrt();
                let g = ((1.0 - mu) / (1.0 + mu)).max(0.0).sqrt().atan();
                let r2 = std::f32::consts::SQRT_2;
                [r2 * a.cos() * g.cos(), -r2 * a.sin() * g.sin(), r2 * a.sin() * g.cos(), r2 * a.cos() * g.sin()]
            }
        })
    }

    /// The frame's bands, one channel (`x`: with `AHEAD` slots of the next for
    /// the lowest three; `used` hold anything), as two.
    pub fn process(&mut self, x: &Bands, used: usize) -> (&Bands, &Bands) {
        let t = fixed();
        // Bands into finer ones.
        for b in &mut self.s {
            b.copy_within(SLOTS.., 0);
        }
        for (b, past) in self.past.iter_mut().enumerate() {
            let mut line = [[0f32; 2]; 6 + SLOTS + AHEAD];
            line[..6].copy_from_slice(past);
            for (o, x) in line[6..].iter_mut().zip(x) {
                *o = x[b];
            }
            past.copy_from_slice(&line[SLOTS..SLOTS + 6]);
            for l in 0..SLOTS {
                // 13 slots, the middle one the slot itself (the newest first in the filter).
                let w = &line[l..l + 13];
                let at = PAST + l;
                if b == 0 {
                    let mut q = [[0f32; 2]; 8];
                    for (q, f) in q.iter_mut().zip(&t.eight) {
                        for (w, f) in w.iter().rev().zip(f) {
                            q[0] += w[0] * f[0] - w[1] * f[1];
                            q[1] += w[0] * f[1] + w[1] * f[0];
                        }
                    }
                    let add = |a: C, b: C| [a[0] + b[0], a[1] + b[1]];
                    for (k, v) in [q[6], q[7], q[0], q[1], add(q[2], q[5]), add(q[3], q[4])].into_iter().enumerate() {
                        self.s[k][at] = v;
                    }
                } else {
                    let mid = [w[6][0] * t.two[6], w[6][1] * t.two[6]];
                    let mut odd = [0f32; 2];
                    for n in (1..13).step_by(2) {
                        odd[0] += w[n][0] * t.two[n];
                        odd[1] += w[n][1] * t.two[n];
                    }
                    let (sum, diff) = ([mid[0] + odd[0], mid[1] + odd[1]], [mid[0] - odd[0], mid[1] - odd[1]]);
                    // (The second band's halves run the other way round.)
                    let k = 4 + 2 * b;
                    (self.s[k][at], self.s[k + 1][at]) = if b == 1 { (diff, sum) } else { (sum, diff) };
                }
            }
        }
        for (l, x) in x.iter().enumerate().take(SLOTS) {
            for (s, x) in self.s[10..].iter_mut().zip(&x[3..]) {
                s[PAST + l] = *x;
            }
        }
        let bands = (used.max(3) + 7).min(BANDS);
        // Transients are kept out of the made-up channel.
        let mut power = [[0f32; RANGES]; SLOTS];
        for (s, r) in self.s.iter().zip(RANGE).take(bands) {
            for (p, s) in power.iter_mut().zip(&s[PAST..]) {
                p[r as usize] += s[0] * s[0] + s[1] * s[1];
            }
        }
        let mut hold = [[1f32; RANGES]; SLOTS];
        for r in 0..RANGES {
            for l in 0..SLOTS {
                let p = power[l][r];
                self.peak[r] = p.max(self.peak[r] * 0.765_928_3);
                self.level[r] += 0.25 * (p - self.level[r]);
                self.fall[r] += 0.25 * (self.peak[r] - p - self.fall[r]);
                let fall = 1.5 * self.fall[r];
                if fall > self.level[r] {
                    hold[l][r] = self.level[r] / fall;
                }
            }
        }
        // The made-up channel, then both mixed, slot by slot.
        let sets = std::mem::take(&mut self.sets);
        let form = self.form.unwrap_or_default();
        let (mut mix, mut step, mut end, mut next) = (self.mix, [[0f32; 4]; RANGES], 0, 0);
        let mut target = self.mix;
        for l in 0..SLOTS {
            if l == end {
                mix = target;
                step = [[0.0; 4]; RANGES];
                match sets.get(next) {
                    Some(s) => {
                        target = Self::mixes(&form, s);
                        let n = (s.end - end) as f32;
                        for ((d, t), m) in step.iter_mut().zip(&target).zip(&mix) {
                            *d = std::array::from_fn(|i| (t[i] - m[i]) / n);
                        }
                        end = s.end;
                        next += 1;
                    }
                    None => end = SLOTS,
                }
            }
            for (m, d) in mix.iter_mut().zip(&step) {
                for (m, d) in m.iter_mut().zip(d) {
                    *m += d;
                }
            }
            let at = PAST + l;
            let (mut a, mut b) = ([[0f32; 2]; 64], [[0f32; 2]; 64]);
            for k in 0..bands {
                let r = RANGE[k] as usize;
                let mut d = if k < ALLPASS {
                    let mul = |a: C, b: C| [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]];
                    let mut v = mul(self.s[k][at - 2], t.phase[k]);
                    for (m, past) in self.links[k].iter_mut().enumerate() {
                        let g = t.decay[k][m];
                        // (`past` holds the last five, the newest first.)
                        let w = mul(past[LINKS[m] - 1], t.link_phase[k][m]);
                        let o = [w[0] - g * v[0], w[1] - g * v[1]];
                        past.copy_within(0..4, 1);
                        past[0] = [v[0] + g * o[0], v[1] + g * o[1]];
                        v = o;
                    }
                    v
                } else if k < LONG_DELAY {
                    self.s[k][at - PAST]
                } else {
                    self.s[k][at - 1]
                };
                d = [d[0] * hold[l][r], d[1] * hold[l][r]];
                let (s, m) = (self.s[k][at], &mix[r]);
                let to = match k {
                    0..=5 => 0,
                    6 | 7 => 1,
                    8 | 9 => 2,
                    k => k - 7,
                };
                for i in 0..2 {
                    a[to][i] += m[0] * s[i] + m[1] * d[i];
                    b[to][i] += m[2] * s[i] + m[3] * d[i];
                }
            }
            (self.out[0][l], self.out[1][l]) = (a, b);
        }
        self.mix = target;
        let [a, b] = &self.out;
        (a, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Splitting the lowest bands and putting them together changes nothing
    /// (as long as nothing says how the sides differ).
    #[test]
    fn splitting_is_undone() {
        let mut ps = Ps::new();
        let mut seed = 1u32;
        let mut all: Bands = Vec::new();
        for _ in 0..SLOTS * 4 {
            let mut x = [[0f32; 2]; 64];
            for v in x.iter_mut().flatten() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                *v = (seed >> 16) as f32 / 65536.0 - 0.5;
            }
            all.push(x);
        }
        for f in 0..3 {
            let x = all[f * SLOTS..(f + 1) * SLOTS + AHEAD].to_vec();
            let (a, b) = ps.process(&x, 64);
            for l in 0..SLOTS {
                // (Both sides are the one channel: nothing sent, all alike.)
                assert_eq!(a[l], b[l]);
                if f == 0 && l < 6 {
                    continue; // (the filters' past was silence)
                }
                for k in 0..64 {
                    for i in 0..2 {
                        assert!((a[l][k][i] - x[l][k][i]).abs() < 1e-4, "band {k}: {} for {}", a[l][k][i], x[l][k][i]);
                    }
                }
            }
        }
    }
}
