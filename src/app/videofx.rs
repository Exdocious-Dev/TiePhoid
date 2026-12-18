// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Video effects on a clip, Tiephoid's own: brightness, contrast, saturation
//! (black and white = no saturation), blur and sharpen. Applied to the
//! exported frame (planar Y'CbCr 4:2:0) and to the preview (RGB), with the same
//! settings, so what you see is what exports.

/// A clip's picture settings; the defaults change nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoFx {
    /// -1..1 (added light).
    pub brightness: f32,
    /// 0..2 (1 = as is).
    pub contrast: f32,
    /// 0..2 (0 = black and white, 1 = as is).
    pub saturation: f32,
    /// Blur radius in pixels of a 1920-wide frame (0 = off).
    pub blur: f32,
    /// Sharpen amount 0..2 (0 = off).
    pub sharpen: f32,
    /// Colour balance: warmth -1 (cool, blue) .. 1 (warm, orange).
    pub warmth: f32,
    /// Colour balance: tint -1 (green) .. 1 (magenta).
    pub tint: f32,
    /// Tone: lift (+) or deepen (-) the dark parts only, -1..1.
    pub shadows: f32,
    /// Tone: brighten (+) or tame (-) the bright parts only, -1..1.
    pub highlights: f32,
    /// Vibrance -1..1: like saturation, but weak colours change most and
    /// strong ones hardly (so skin and bright colours don't overdo it).
    pub vibrance: f32,
    /// Levels: raise (+) or crush (-) the black point / push (+) or pull (-) the white point, -1..1.
    pub blacks: f32,
    pub whites: f32,
    /// The light level contrast turns around (0.2..0.8; 0.5 = the middle).
    pub pivot: f32,
    /// Light lift (-0.5..0.5, darks), gamma (0.5..2, mids) and gain (0..2, overall).
    pub lift: f32,
    pub gamma: f32,
    pub gain: f32,
    /// Colour wheels: a colour push (Cb, Cr; -1..1) in the shadows, the mids and the highlights.
    pub wheels: [f32; 6],
    /// Tone curve: the light level out for 0, 1/4, 1/2, 3/4 and 1 in (straight = as is).
    pub curve: [f32; 5],
    /// A colour look-up table (.cube file; "" = none) and how much of it (0..1).
    pub lut: String,
    pub lut_mix: f32,
    /// Qualifier: [hue (degrees), width (degrees; 0 = off), hue shift (degrees),
    /// saturation change (-1..1), lightness change (-0.5..0.5), least saturation (0..1)].
    pub qual: [f32; 6],
    /// The grade (all of the above) only inside this shape; None = everywhere.
    pub mask: Option<super::compose::Mask>,
}

/// Warmth and tint that turn colour (r, g, b) (0..1, as the clip shows it
/// without its own balance) neutral grey: its colour difference pushed back.
pub fn neutralise(r: f32, g: f32, b: f32) -> (f32, f32) {
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let (u, v) = ((b - y) / 1.8556, (r - y) / 1.5748);
    let k = 224.0 / (2.0 * BALANCE);
    (((u - v) * k).clamp(-1.0, 1.0), ((-u - v) * k).clamp(-1.0, 1.0))
}

/// The qualifier switched off.
pub const QUAL_OFF: [f32; 6] = [0.0, 0.0, 0.0, 0.0, 0.0, 0.08];

/// The hue (degrees, 0..360) of a colour difference (Cb, Cr).
#[inline]
pub fn hue_of(u: f32, v: f32) -> f32 {
    v.atan2(u).to_degrees().rem_euclid(360.0)
}

/// How much colour difference (u, v) (-0.5..0.5) is inside the qualifier (0..1):
/// fully within half the width of its hue, fading to none at the width, and
/// only where there is some colour.
pub fn qual_matte(q: &[f32; 6], u: f32, v: f32) -> f32 {
    if q[1] <= 0.0 {
        return 0.0;
    }
    let sat = (u * u + v * v).sqrt() * 2.0;
    let d = (hue_of(u, v) - q[0]).rem_euclid(360.0);
    let d = d.min(360.0 - d);
    let half = q[1] / 2.0;
    let mh = (1.0 - (d - half) / half.max(1.0)).clamp(0.0, 1.0);
    let ms = ((sat - q[5] * 0.5) / (q[5] * 0.5).max(1e-3)).clamp(0.0, 1.0);
    mh * ms
}

/// The qualifier applied to (u, v): its colour turned, scaled, and the lightness change (times the matte).
pub fn qual_apply(q: &[f32; 6], u: f32, v: f32) -> (f32, f32, f32) {
    let m = qual_matte(q, u, v);
    if m <= 0.0 {
        return (u, v, 0.0);
    }
    let (sn, cs) = (q[2] * m).to_radians().sin_cos();
    let k = (1.0 + q[3] * m).max(0.0);
    ((u * cs - v * sn) * k, (u * sn + v * cs) * k, q[4] * m)
}

/// The straight tone curve.
pub const CURVE_STRAIGHT: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];

/// The tone curve through its five points at `x` (0..1): smooth (Catmull-Rom
/// between the points), straight beyond them.
pub fn curve_at(c: &[f32; 5], x: f32) -> f32 {
    if *c == CURVE_STRAIGHT {
        return x;
    }
    if x <= 0.0 {
        return c[0] + x * (c[1] - c[0]) * 4.0;
    }
    if x >= 1.0 {
        return c[4] + (x - 1.0) * (c[4] - c[3]) * 4.0;
    }
    let f = x * 4.0;
    let i = (f as usize).min(3);
    let t = f - i as f32;
    let p = |k: isize| c[k.clamp(0, 4) as usize];
    let (p0, p1, p2, p3) = (p(i as isize - 1), p(i as isize), p(i as isize + 1), p(i as isize + 2));
    let (t2, t3) = (t * t, t * t * t);
    0.5 * ((2.0 * p1) + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2 + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

impl VideoFx {
    /// Part way (`e` 0..1) from these settings to `b`'s.
    pub fn lerp(&self, b: &VideoFx, e: f32) -> VideoFx {
        let l = |p: f32, q: f32| p + (q - p) * e;
        VideoFx {
            brightness: l(self.brightness, b.brightness),
            contrast: l(self.contrast, b.contrast),
            saturation: l(self.saturation, b.saturation),
            blur: l(self.blur, b.blur),
            sharpen: l(self.sharpen, b.sharpen),
            warmth: l(self.warmth, b.warmth),
            tint: l(self.tint, b.tint),
            shadows: l(self.shadows, b.shadows),
            highlights: l(self.highlights, b.highlights),
            vibrance: l(self.vibrance, b.vibrance),
            blacks: l(self.blacks, b.blacks),
            whites: l(self.whites, b.whites),
            pivot: l(self.pivot, b.pivot),
            lift: l(self.lift, b.lift),
            gamma: l(self.gamma, b.gamma),
            gain: l(self.gain, b.gain),
            wheels: std::array::from_fn(|k| l(self.wheels[k], b.wheels[k])),
            curve: std::array::from_fn(|k| l(self.curve[k], b.curve[k])),
            // A LUT on one side only fades in / out by its mix (no switch half-way);
            // two different ones still swap half-way.
            lut: match (self.lut.is_empty(), b.lut.is_empty()) {
                (true, _) => b.lut.clone(),
                (false, true) => self.lut.clone(),
                _ if e < 0.5 => self.lut.clone(),
                _ => b.lut.clone(),
            },
            lut_mix: match (self.lut.is_empty(), b.lut.is_empty()) {
                (true, _) => b.lut_mix * e,
                (false, true) => self.lut_mix * (1.0 - e),
                _ => l(self.lut_mix, b.lut_mix),
            },
            qual: std::array::from_fn(|k| l(self.qual[k], b.qual[k])),
            // Two masks glide from one shape to the other.
            mask: match (self.mask, b.mask) {
                (Some(p), Some(q)) => Some(p.lerp(&q, e)),
                (p, q) => if e < 0.5 { p } else { q },
            },
        }
    }
}

/// How much vibrance `v` scales a colour whose chroma strength is `m` (0 grey .. 1 full).
#[inline]
pub fn vibrance_gain(v: f32, m: f32) -> f32 {
    (1.0 + v * (1.0 - m.clamp(0.0, 1.0))).max(0.0)
}

/// Levels (blacks / whites), brightness, contrast about the pivot, shadows /
/// highlights, then lift / gamma / gain, on a 0..1 light value.
pub fn tone(fx: &VideoFx, y: f32) -> f32 {
    let (b0, w0) = (-fx.blacks * 0.2, 1.0 - fx.whites * 0.2);
    let y = (y - b0) / (w0 - b0).max(0.05);
    let mut y = (y - fx.pivot) * fx.contrast + fx.pivot + fx.brightness;
    if fx.shadows != 0.0 {
        let k = (1.0 - y.clamp(0.0, 1.0)).powi(3);
        y += fx.shadows * 0.35 * k;
    }
    if fx.highlights != 0.0 {
        let k = y.clamp(0.0, 1.0).powi(3);
        y += fx.highlights * 0.35 * k;
    }
    y = fx.gain * (y + fx.lift * (1.0 - y));
    if fx.gamma != 1.0 && y > 0.0 {
        y = y.powf(1.0 / fx.gamma.max(0.05));
    }
    curve_at(&fx.curve, y)
}

/// The colour wheels' push (Cb, Cr in -0.5..0.5 units) at light level `y`:
/// shadows weigh most in the darks, highlights in the lights, mids between.
pub fn wheel_shift(fx: &VideoFx, y: f32) -> (f32, f32) {
    let w = &fx.wheels;
    if w.iter().all(|v| *v == 0.0) {
        return (0.0, 0.0);
    }
    let y = y.clamp(0.0, 1.0);
    let (ls, ms, hs) = ((1.0 - y) * (1.0 - y), 4.0 * y * (1.0 - y), y * y);
    const PUSH: f32 = 0.12;
    (PUSH * (w[0] * ls + w[2] * ms + w[4] * hs), PUSH * (w[1] * ls + w[3] * ms + w[5] * hs))
}

impl Default for VideoFx {
    fn default() -> Self {
        VideoFx { brightness: 0.0, contrast: 1.0, saturation: 1.0, blur: 0.0, sharpen: 0.0, warmth: 0.0, tint: 0.0, shadows: 0.0, highlights: 0.0, vibrance: 0.0, blacks: 0.0, whites: 0.0, pivot: 0.5, lift: 0.0, gamma: 1.0, gain: 1.0, wheels: [0.0; 6], curve: CURVE_STRAIGHT, lut: String::new(), lut_mix: 1.0, qual: QUAL_OFF, mask: None }
    }
}

/// Colour balance as chroma shifts (8-bit Cb / Cr units at full strength).
const BALANCE: f32 = 24.0;

impl VideoFx {
    pub fn is_empty(&self) -> bool {
        *self == VideoFx::default()
    }

    pub fn summary(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.brightness != 0.0 {
            v.push(format!("Brightness {:+.0}%", self.brightness * 100.0));
        }
        if self.contrast != 1.0 {
            v.push(format!("Contrast {:.0}%", self.contrast * 100.0));
        }
        if self.saturation == 0.0 {
            v.push("Black and white".into());
        } else if self.saturation != 1.0 {
            v.push(format!("Saturation {:.0}%", self.saturation * 100.0));
        }
        if self.blur > 0.0 {
            v.push(format!("Blur {:.0} px", self.blur));
        }
        if self.sharpen > 0.0 {
            v.push(format!("Sharpen {:.1}", self.sharpen));
        }
        if self.vibrance != 0.0 {
            v.push(format!("Vibrance {:+.0}%", self.vibrance * 100.0));
        }
        if self.warmth != 0.0 {
            v.push(format!("{} {:.0}%", if self.warmth > 0.0 { "Warmer" } else { "Cooler" }, self.warmth.abs() * 100.0));
        }
        if self.tint != 0.0 {
            v.push(format!("Tint {:+.0}%", self.tint * 100.0));
        }
        if self.shadows != 0.0 {
            v.push(format!("Shadows {:+.0}%", self.shadows * 100.0));
        }
        if self.highlights != 0.0 {
            v.push(format!("Highlights {:+.0}%", self.highlights * 100.0));
        }
        if self.blacks != 0.0 || self.whites != 0.0 {
            v.push(format!("Levels {:+.0} / {:+.0}", self.blacks * 100.0, self.whites * 100.0));
        }
        if self.lift != 0.0 || self.gamma != 1.0 || self.gain != 1.0 {
            v.push(format!("Lift / gamma / gain {:+.2} / {:.2} / {:.2}", self.lift, self.gamma, self.gain));
        }
        if self.wheels.iter().any(|w| *w != 0.0) {
            v.push("Colour wheels".into());
        }
        if self.curve != CURVE_STRAIGHT {
            v.push("Tone curve".into());
        }
        if self.qual[1] > 0.0 {
            v.push(format!("Qualifier at {:.0} deg", self.qual[0]));
        }
        if self.mask.is_some() {
            v.push("Grade inside a mask".into());
        }
        if !self.lut.is_empty() {
            let name = std::path::Path::new(&self.lut).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            v.push(format!("LUT {name} {:.0}%", self.lut_mix * 100.0));
        }
        v
    }
}

/// The video effects the Effects panel offers: (id, label, sub-category, description).
pub const VIDEO_EFFECTS: &[(&str, &str, &str, &str)] = &[
    ("v_brighter", "Brighter", "Colour", "Lifts the picture (+15%)."),
    ("v_darker", "Darker", "Colour", "Lowers the picture (-15%)."),
    ("v_contrast", "More contrast", "Colour", "Darks darker, lights lighter (130%)."),
    ("v_flat", "Less contrast", "Colour", "A softer, flatter look (75%)."),
    ("v_saturate", "More colour", "Colour", "Richer colours (140%)."),
    ("v_desaturate", "Less colour", "Colour", "Muted colours (60%)."),
    ("v_bw", "Black and white", "Colour", "No colour at all."),
    ("v_warm", "Warmer", "Colour", "Colour balance toward orange (sunset, candle light)."),
    ("v_cool", "Cooler", "Colour", "Colour balance toward blue (evening, screens)."),
    ("v_green", "Less green", "Colour", "Takes out a green cast (fluorescent lights)."),
    ("v_blur", "Blur", "Picture", "Softens the picture (8 px at 1080p)."),
    ("v_sharpen", "Sharpen", "Picture", "Crisper edges."),
    ("v_floater", "Colour floater", "Picture", "A colour grade over part of the video (blur, exposure, colour...), eased in and out: a blurry waking-up shot, a flash, a dream. Drop it on a clip; select it to set it in the Colour tab."),
    ("v_reset", "Remove video effects", "Picture", "Takes every video effect off the clip."),
    ("v_look_teal", "Teal & orange", "Looks", "The blockbuster grade: warm skin, cool shadows, punchy contrast."),
    ("v_look_golden", "Golden hour", "Looks", "Late-afternoon sun: warm, bright and glowing."),
    ("v_look_film", "Faded film", "Looks", "Soft, lifted and a little warm, like an old print."),
    ("v_look_night", "Cold night", "Looks", "Blue, darker and quieter colours."),
    ("v_look_bleach", "Bleach bypass", "Looks", "Gritty: little colour, hard contrast."),
    ("v_look_vivid", "Vivid", "Looks", "Bold, saturated colour for games and sport."),
    ("v_look_noir", "Noir", "Looks", "Hard black and white, darker mood."),
    ("v_look_sepia", "Sepia", "Looks", "An old brown photograph."),
];

pub const VIDEO_GROUPS: [&str; 3] = ["Looks", "Colour", "Picture"];

/// Applies effect `id` to `fx`; false if unknown.
pub fn apply(id: &str, fx: &mut VideoFx) -> bool {
    match id {
        "v_brighter" => fx.brightness = (fx.brightness + 0.15).min(1.0),
        "v_darker" => fx.brightness = (fx.brightness - 0.15).max(-1.0),
        "v_contrast" => fx.contrast = 1.3,
        "v_flat" => fx.contrast = 0.75,
        "v_saturate" => fx.saturation = 1.4,
        "v_desaturate" => fx.saturation = 0.6,
        "v_bw" => fx.saturation = 0.0,
        "v_warm" => fx.warmth = (fx.warmth + 0.4).min(1.0),
        "v_cool" => fx.warmth = (fx.warmth - 0.4).max(-1.0),
        "v_green" => fx.tint = (fx.tint + 0.3).min(1.0),
        "v_blur" => fx.blur = 8.0,
        "v_sharpen" => fx.sharpen = 0.8,
        "v_reset" => *fx = VideoFx::default(),
        // Looks set a whole grade (keeping blur / sharpen).
        id if id.starts_with("v_look_") => {
            let (b, c, s, w, t) = match id {
                "v_look_teal" => (0.0, 1.18, 1.15, 0.3, -0.08),
                "v_look_golden" => (0.06, 1.05, 1.12, 0.5, 0.05),
                "v_look_film" => (0.07, 0.8, 0.78, 0.12, 0.04),
                "v_look_night" => (-0.12, 1.1, 0.8, -0.5, 0.0),
                "v_look_bleach" => (0.0, 1.38, 0.42, 0.0, 0.0),
                "v_look_vivid" => (0.02, 1.12, 1.55, 0.05, 0.0),
                "v_look_noir" => (-0.05, 1.5, 0.0, 0.0, 0.0),
                "v_look_sepia" => (0.03, 0.95, 0.12, 0.65, 0.08),
                _ => return false,
            };
            (fx.brightness, fx.contrast, fx.saturation, fx.warmth, fx.tint) = (b, c, s, w, t);
        }
        _ => return false,
    }
    true
}

/// Box blur of one plane (w x h, `step` bytes between samples, `off` first
/// sample), radius `r` pixels, three passes (close to a Gaussian). The radius
/// need not be whole: the samples just past the whole part count by its
/// fraction, so the blur grows smoothly from nothing and fades don't step.
/// Rows and columns are shared out over the CPU cores; the column pass keeps a
/// running sum per column and walks the rows in order (memory-friendly).
pub(crate) fn blur_plane(buf: &mut [u8], w: usize, h: usize, step: usize, off: usize, base: usize, r: f32) {
    // Whole part, and the outer samples' weight out of 256.
    let r = r.max(0.0);
    let (mut r0, mut f) = (r.floor() as usize, ((r - r.floor()) * 256.0).round() as u32);
    if f >= 256 {
        (r0, f) = (r0 + 1, 0);
    }
    if (r0 == 0 && f == 0) || w == 0 || h == 0 {
        return;
    }
    // Work on a packed copy of the plane, then put it back.
    let mut p: Vec<u8> = (0..w * h).map(|i| buf[base + i * step + off]).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let div = 256 * (2 * r0 as u32 + 1) + 2 * f;
    let r = r0;
    for _ in 0..3 {
        // Rows, a band of rows per core.
        let band = h.div_ceil(threads);
        std::thread::scope(|sc| {
            for chunk in p.chunks_mut(band * w) {
                sc.spawn(move || {
                    let mut line = vec![0u32; w];
                    let mut tmp = vec![0u8; w];
                    for row in chunk.chunks_mut(w) {
                        for (l, v) in line.iter_mut().zip(row.iter()) {
                            *l = *v as u32;
                        }
                        box_line(&line, &mut tmp, r, f);
                        row.copy_from_slice(&tmp);
                    }
                });
            }
        });
        // Columns: from a copy, a band of columns per core, a running sum per column.
        let src = p.clone();
        let cols = w.div_ceil(threads);
        let out: Vec<(usize, Vec<u8>)> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..w)
                .step_by(cols.max(1))
                .map(|x0| {
                    let src = &src;
                    sc.spawn(move || {
                        let x1 = (x0 + cols).min(w);
                        let n = x1 - x0;
                        let at = |x: usize, y: isize| src[y.clamp(0, h as isize - 1) as usize * w + x] as u32;
                        let ri = r as isize;
                        let mut sum: Vec<u32> = (x0..x1).map(|x| (-ri..=ri).map(|k| at(x, k)).sum()).collect();
                        let mut o = vec![0u8; n * h];
                        for y in 0..h {
                            let yi = y as isize;
                            for k in 0..n {
                                let x = x0 + k;
                                let edge = if f > 0 { at(x, yi - ri - 1) + at(x, yi + ri + 1) } else { 0 };
                                o[y * n + k] = ((sum[k] * 256 + edge * f + div / 2) / div) as u8;
                                sum[k] = sum[k] + at(x, yi + ri + 1) - at(x, yi - ri);
                            }
                        }
                        (x0, o)
                    })
                })
                .collect();
            hs.into_iter().map(|t| t.join().unwrap_or((0, Vec::new()))).collect()
        });
        for (x0, o) in out {
            let n = o.len() / h.max(1);
            for y in 0..h {
                p[y * w + x0..y * w + x0 + n].copy_from_slice(&o[y * n..(y + 1) * n]);
            }
        }
    }
    for (i, v) in p.into_iter().enumerate() {
        buf[base + i * step + off] = v;
    }
}

/// Running-sum box filter of one line (edges repeat): `r` whole samples each
/// side, plus the next one each side at weight `f` / 256.
fn box_line(src: &[u32], dst: &mut [u8], r: usize, f: u32) {
    let n = src.len();
    let at = |i: isize| src[i.clamp(0, n as isize - 1) as usize];
    let ri = r as isize;
    let mut sum: u32 = (-ri..=ri).map(at).sum();
    let div = 256 * (2 * r as u32 + 1) + 2 * f;
    for i in 0..n {
        let ii = i as isize;
        let edge = if f > 0 { at(ii - ri - 1) + at(ii + ri + 1) } else { 0 };
        dst[i] = ((sum * 256 + edge * f + div / 2) / div) as u8;
        sum += at(ii + ri + 1);
        sum -= at(ii - ri);
    }
}

/// Whether `fx` changes the light levels (the tone table is used).
pub(crate) fn tone_on(fx: &VideoFx) -> bool {
    fx.brightness != 0.0 || fx.contrast != 1.0 || fx.shadows != 0.0 || fx.highlights != 0.0 || fx.blacks != 0.0 || fx.whites != 0.0 || fx.lift != 0.0 || fx.gamma != 1.0 || fx.gain != 1.0 || fx.curve != CURVE_STRAIGHT
}

/// The export's light level for each 8-bit luma value.
pub(crate) fn tone_table(fx: &VideoFx) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, l) in lut.iter_mut().enumerate() {
        let y = (i as f32 - 16.0) / 219.0;
        let y = tone(fx, y);
        *l = (16.0 + y * 219.0).round().clamp(0.0, 255.0) as u8;
    }
    lut
}

/// Whether saturation, vibrance or the qualifier change the colour samples.
pub(crate) fn pair_on(fx: &VideoFx) -> bool {
    fx.saturation != 1.0 || fx.vibrance != 0.0 || fx.qual[1] > 0.0
}

/// For every colour sample pair (Cb, Cr): what saturation, vibrance and the
/// qualifier make of it, as `apply_i420` does them one after another, and the
/// qualifier's light change. Two words per pair (index Cb * 256 + Cr):
/// Cb' | Cr' << 8, and the light change's f32 bits.
pub(crate) fn pair_table(fx: &VideoFx) -> Vec<u32> {
    let mut t = vec![0u32; 65536 * 2];
    let sat = |v: u8| -> u8 { if fx.saturation != 1.0 { (128.0 + (v as f32 - 128.0) * fx.saturation).round().clamp(0.0, 255.0) as u8 } else { v } };
    for cb0 in 0..256usize {
        for cr0 in 0..256usize {
            let (mut cb, mut cr) = (sat(cb0 as u8), sat(cr0 as u8));
            if fx.vibrance != 0.0 {
                let (u, v) = ((cb as f32 - 128.0) / 224.0, (cr as f32 - 128.0) / 224.0);
                let k = vibrance_gain(fx.vibrance, (u * u + v * v).sqrt() * 2.0);
                cb = (128.0 + u * 224.0 * k).round().clamp(16.0, 240.0) as u8;
                cr = (128.0 + v * 224.0 * k).round().clamp(16.0, 240.0) as u8;
            }
            let mut dl = 0f32;
            if fx.qual[1] > 0.0 {
                let (u, v) = ((cb as f32 - 128.0) / 224.0, (cr as f32 - 128.0) / 224.0);
                let (nu, nv, d) = qual_apply(&fx.qual, u, v);
                cb = (128.0 + nu * 224.0).round().clamp(16.0, 240.0) as u8;
                cr = (128.0 + nv * 224.0).round().clamp(16.0, 240.0) as u8;
                dl = d;
            }
            let i = cb0 * 256 + cr0;
            t[2 * i] = cb as u32 | (cr as u32) << 8;
            t[2 * i + 1] = dl.to_bits();
        }
    }
    t
}

/// The colour wheels' and the colour balance's tables (1024 words): the
/// wheels' Cb and Cr push (x 224, f32 bits) for each luma value, then the
/// balanced Cb and Cr for each value. Also whether each is in use.
pub(crate) fn wheel_warm_table(fx: &VideoFx) -> (Vec<u32>, bool, bool) {
    let wheels = fx.wheels.iter().any(|v| *v != 0.0);
    let warm = fx.warmth != 0.0 || fx.tint != 0.0;
    let mut t = vec![0u32; 1024];
    for i in 0..256 {
        let l = ((i as f32 - 16.0) / 219.0).clamp(0.0, 1.0);
        let (du, dv) = wheel_shift(fx, l);
        t[i] = (du * 224.0).to_bits();
        t[256 + i] = (dv * 224.0).to_bits();
    }
    let (dcb, dcr) = ((-fx.warmth + fx.tint) * BALANCE, (fx.warmth + fx.tint) * BALANCE);
    for v in 0..256 {
        t[512 + v] = (v as f32 + dcb).round().clamp(16.0, 240.0) as u32;
        t[768 + v] = (v as f32 + dcr).round().clamp(16.0, 240.0) as u32;
    }
    (t, wheels, warm)
}

/// Applies `fx` to an exported frame (planar Y'CbCr 4:2:0: Y, Cb, Cr; limited range).
pub fn apply_i420(fx: &VideoFx, buf: &mut [u8], w: usize, h: usize) {
    if fx.is_empty() {
        return;
    }
    if let Some(m) = fx.mask {
        // Graded inside the shape only: grade a copy, then blend it in by the mask.
        let orig = buf.to_vec();
        apply_i420(&VideoFx { mask: None, ..fx.clone() }, buf, w, h);
        let ysz = w * h;
        let (cw, ch) = (w / 2, h / 2);
        let csz = cw * ch;
        let mix = |o: u8, g: u8, a: f32| (o as f32 + (g as f32 - o as f32) * a).round() as u8;
        for y in 0..h {
            for x in 0..w {
                let a = m.alpha((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
                let i = y * w + x;
                buf[i] = mix(orig[i], buf[i], a);
            }
        }
        for cy in 0..ch {
            for cx in 0..cw {
                let a = m.alpha((cx as f32 + 0.5) / cw as f32, (cy as f32 + 0.5) / ch as f32);
                let i = cy * cw + cx;
                for base in [ysz, ysz + csz] {
                    buf[base + i] = mix(orig[base + i], buf[base + i], a);
                }
            }
        }
        return;
    }
    let ysz = w * h;
    let scale = w as f32 / 1920.0;
    if fx.blur > 0.0 {
        // Not rounded: a fade changes the blur smoothly, not a pixel at a time.
        let r = fx.blur * scale;
        blur_plane(buf, w, h, 1, 0, 0, r);
        let rc = r / 2.0;
        let csz = (w / 2) * (h / 2);
        blur_plane(buf, w / 2, h / 2, 1, 0, ysz, rc);
        blur_plane(buf, w / 2, h / 2, 1, 0, ysz + csz, rc);
    }
    if fx.sharpen > 0.0 {
        let mut soft = buf[..ysz].to_vec();
        blur_plane(&mut soft, w, h, 1, 0, 0, (2.0 * scale).round().max(1.0));
        for (v, s) in buf[..ysz].iter_mut().zip(&soft) {
            let d = *v as f32 - *s as f32;
            *v = (*v as f32 + d * fx.sharpen).round().clamp(0.0, 255.0) as u8;
        }
    }
    if tone_on(fx) {
        let lut = tone_table(fx);
        for v in &mut buf[..ysz] {
            *v = lut[*v as usize];
        }
    }
    if fx.saturation != 1.0 {
        for v in &mut buf[ysz..] {
            *v = (128.0 + (*v as f32 - 128.0) * fx.saturation).round().clamp(0.0, 255.0) as u8;
        }
    }
    if fx.vibrance != 0.0 {
        let csz = (w / 2) * (h / 2);
        let (cbs, crs) = buf[ysz..].split_at_mut(csz);
        for (cb, cr) in cbs.iter_mut().zip(crs.iter_mut()) {
            let (u, v) = ((*cb as f32 - 128.0) / 224.0, (*cr as f32 - 128.0) / 224.0);
            let k = vibrance_gain(fx.vibrance, (u * u + v * v).sqrt() * 2.0);
            *cb = (128.0 + u * 224.0 * k).round().clamp(16.0, 240.0) as u8;
            *cr = (128.0 + v * 224.0 * k).round().clamp(16.0, 240.0) as u8;
        }
    }
    if fx.qual[1] > 0.0 {
        // Qualifier: colour samples of the chosen hue turned / scaled; their pixels' light changed.
        let csz = (w / 2) * (h / 2);
        let cw = (w / 2).max(1);
        for i in 0..csz {
            let (u, v) = ((buf[ysz + i] as f32 - 128.0) / 224.0, (buf[ysz + csz + i] as f32 - 128.0) / 224.0);
            let (nu, nv, dl) = qual_apply(&fx.qual, u, v);
            buf[ysz + i] = (128.0 + nu * 224.0).round().clamp(16.0, 240.0) as u8;
            buf[ysz + csz + i] = (128.0 + nv * 224.0).round().clamp(16.0, 240.0) as u8;
            if dl != 0.0 {
                let (cx, cy) = (i % cw, i / cw);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (x, yy) = ((cx * 2 + dx).min(w - 1), (cy * 2 + dy).min(h - 1));
                    let p = &mut buf[yy * w + x];
                    *p = (*p as f32 + dl * 219.0).round().clamp(16.0, 235.0) as u8;
                }
            }
        }
    }
    if fx.wheels.iter().any(|v| *v != 0.0) {
        // Colour wheels: each colour sample pushed by the light level of its pixels (after the tone curve).
        let csz = (w / 2) * (h / 2);
        let cw = (w / 2).max(1);
        for i in 0..csz {
            let (cx, cy) = (i % cw, i / cw);
            let (x, yy) = ((cx * 2).min(w - 1), (cy * 2).min(h - 1));
            let l = ((buf[yy * w + x] as f32 - 16.0) / 219.0).clamp(0.0, 1.0);
            let (du, dv) = wheel_shift(fx, l);
            buf[ysz + i] = (buf[ysz + i] as f32 + du * 224.0).round().clamp(16.0, 240.0) as u8;
            buf[ysz + csz + i] = (buf[ysz + csz + i] as f32 + dv * 224.0).round().clamp(16.0, 240.0) as u8;
        }
    }
    if fx.warmth != 0.0 || fx.tint != 0.0 {
        // Warm: less blue (Cb down), more red (Cr up). Magenta tint: both up.
        let csz = (w / 2) * (h / 2);
        let (dcb, dcr) = ((-fx.warmth + fx.tint) * BALANCE, (fx.warmth + fx.tint) * BALANCE);
        for v in &mut buf[ysz..ysz + csz] {
            *v = (*v as f32 + dcb).round().clamp(16.0, 240.0) as u8;
        }
        for v in &mut buf[ysz + csz..] {
            *v = (*v as f32 + dcr).round().clamp(16.0, 240.0) as u8;
        }
    }
    if let Some(lut) = (!fx.lut.is_empty() && fx.lut_mix > 0.0).then(|| super::lut::get(&fx.lut)).flatten() {
        // The table works on R'G'B': each 2x2 block through it with its colour sample.
        let (cw, ch) = (w / 2, h / 2);
        let csz = cw * ch;
        let m = fx.lut_mix.clamp(0.0, 1.0);
        for cy in 0..ch {
            for cx in 0..cw {
                let ci = cy * cw + cx;
                let (u, v) = ((buf[ysz + ci] as f32 - 128.0) / 224.0, (buf[ysz + csz + ci] as f32 - 128.0) / 224.0);
                let (mut su, mut sv) = (0f32, 0f32);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let yi = (cy * 2 + dy) * w + cx * 2 + dx;
                    let y = (buf[yi] as f32 - 16.0) / 219.0;
                    let rgb = [y + 1.5748 * v, y - 0.1873 * u - 0.4681 * v, y + 1.8556 * u].map(|c| c.clamp(0.0, 1.0));
                    let o = lut.sample(rgb);
                    let o: [f32; 3] = std::array::from_fn(|k| rgb[k] + (o[k] - rgb[k]) * m);
                    let y2 = 0.2126 * o[0] + 0.7152 * o[1] + 0.0722 * o[2];
                    buf[yi] = (16.0 + y2 * 219.0).round().clamp(0.0, 255.0) as u8;
                    su += (o[2] - y2) / 1.8556;
                    sv += (o[0] - y2) / 1.5748;
                }
                buf[ysz + ci] = (128.0 + su / 4.0 * 224.0).round().clamp(16.0, 240.0) as u8;
                buf[ysz + csz + ci] = (128.0 + sv / 4.0 * 224.0).round().clamp(16.0, 240.0) as u8;
            }
        }
    }
}

/// Applies `fx` to an RGB picture (the preview), scaled down to at most
/// `max_w` wide first. Returns (pixels, w, h).
pub fn apply_rgb(fx: &VideoFx, im: &crate::media::video::Image, max_w: usize) -> (Vec<u32>, usize, usize) {
    if let Some(m) = fx.mask {
        // The same as the export: graded inside the shape only.
        let (g, w, h) = apply_rgb(&VideoFx { mask: None, ..fx.clone() }, im, max_w);
        let (o, _, _) = apply_rgb(&VideoFx::default(), im, max_w);
        let px = (0..w * h)
            .map(|i| {
                let a = m.alpha(((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32);
                let ch = |sh: u32| -> u32 {
                    let (ov, gv) = (((o[i] >> sh) & 255) as f32, ((g[i] >> sh) & 255) as f32);
                    ((ov + (gv - ov) * a).round() as u32) << sh
                };
                0xFF00_0000 | ch(16) | ch(8) | ch(0)
            })
            .collect();
        return (px, w, h);
    }
    let w = im.w.min(max_w).max(1);
    let h = (im.h * w / im.w.max(1)).max(1);
    let mut px = im.shrunk(w, h).px;
    let scale = w as f32 / 1920.0;
    // Planes for blur / sharpen.
    let mut planes: [Vec<u8>; 3] = std::array::from_fn(|c| px.iter().map(|p| (p >> (16 - 8 * c as u32)) as u8).collect());
    if fx.blur > 0.0 {
        let r = fx.blur * scale;
        for pl in planes.iter_mut() {
            blur_plane(pl, w, h, 1, 0, 0, r);
        }
    }
    if fx.sharpen > 0.0 {
        for pl in planes.iter_mut() {
            let mut soft = pl.clone();
            blur_plane(&mut soft, w, h, 1, 0, 0, (2.0 * scale).round().max(1.0));
            for (v, s) in pl.iter_mut().zip(&soft) {
                *v = (*v as f32 + (*v as f32 - *s as f32) * fx.sharpen).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    let lut = (!fx.lut.is_empty() && fx.lut_mix > 0.0).then(|| super::lut::get(&fx.lut)).flatten();
    let lut_mix = fx.lut_mix.clamp(0.0, 1.0);
    for (i, p) in px.iter_mut().enumerate() {
        let (mut r, mut g, mut b) = (planes[0][i] as f32 / 255.0, planes[1][i] as f32 / 255.0, planes[2][i] as f32 / 255.0);
        // Same maths as the export: luma gets brightness / contrast, chroma saturation.
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let y2 = tone(fx, y);
        let (mut dr, mut dg, mut db) = ((r - y) * fx.saturation, (g - y) * fx.saturation, (b - y) * fx.saturation);
        if fx.vibrance != 0.0 {
            // The same chroma strength as the export's (BT.709 Cb / Cr, -0.5..0.5).
            let (u, v) = (db / 1.8556, dr / 1.5748);
            let k = vibrance_gain(fx.vibrance, (u * u + v * v).sqrt() * 2.0);
            (dr, dg, db) = (dr * k, dg * k, db * k);
        }
        let mut y2 = y2;
        if fx.qual[1] > 0.0 {
            // The same qualifier as the export, on the colour difference.
            let (nu, nv, dl) = qual_apply(&fx.qual, db / 1.8556, dr / 1.5748);
            (dr, dg, db) = (1.5748 * nv, -0.1873 * nu - 0.4681 * nv, 1.8556 * nu);
            y2 += dl;
        }
        if fx.wheels.iter().any(|v| *v != 0.0) {
            // The same colour push as the export (by the toned light level).
            let (cb, cr) = wheel_shift(fx, y2);
            dr += 1.5748 * cr;
            dg += -0.1873 * cb - 0.4681 * cr;
            db += 1.8556 * cb;
        }
        if fx.warmth != 0.0 || fx.tint != 0.0 {
            // The same chroma shift as the export, through the BT.709 matrix.
            let (cb, cr) = ((-fx.warmth + fx.tint) * BALANCE / 224.0, (fx.warmth + fx.tint) * BALANCE / 224.0);
            dr += 1.5748 * cr;
            dg += -0.1873 * cb - 0.4681 * cr;
            db += 1.8556 * cb;
        }
        r = y2 + dr;
        g = y2 + dg;
        b = y2 + db;
        if let Some(l) = &lut {
            // The same table, last, as in the export.
            let rgb = [r, g, b].map(|c| c.clamp(0.0, 1.0));
            let o = l.sample(rgb);
            (r, g, b) = (rgb[0] + (o[0] - rgb[0]) * lut_mix, rgb[1] + (o[1] - rgb[1]) * lut_mix, rgb[2] + (o[2] - rgb[2]) * lut_mix);
        }
        let c = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u32;
        *p = 0xFF00_0000 | c(r) << 16 | c(g) << 8 | c(b);
    }
    (px, w, h)
}

/// Scopes of a picture, drawn into a w x h image (0xFFRRGGBB):
/// 1 waveform (light level by column), 2 vectorscope (colour difference,
/// skin-tone line), 3 histogram (red, green, blue and light).
pub fn scope(kind: u8, im: &crate::media::video::Image, w: usize, h: usize) -> Vec<u32> {
    let mut acc = vec![[0u32; 3]; w * h];
    let px = |p: u32| (((p >> 16) & 255) as f32 / 255.0, ((p >> 8) & 255) as f32 / 255.0, (p & 255) as f32 / 255.0);
    let (iw, ih) = (im.w.max(1), im.h.max(1));
    match kind {
        1 => {
            // Every scope column reads its share of the picture's columns.
            for cx in 0..w {
                let (x0, x1) = (cx * iw / w, ((cx + 1) * iw / w).max(cx * iw / w + 1).min(iw));
                for y in 0..ih {
                    for x in x0..x1 {
                        let (r, g, b) = px(im.px[y * iw + x]);
                        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                        let cy = ((1.0 - l.clamp(0.0, 1.0)) * (h - 1) as f32) as usize;
                        acc[cy * w + cx][1] += 1;
                    }
                }
            }
        }
        2 => {
            let rad = (w.min(h) / 2) as f32 - 1.0;
            for p in &im.px {
                let (r, g, b) = px(*p);
                let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let (u, v) = ((b - y) / 1.8556, (r - y) / 1.5748);
                let (cx, cy) = (w as f32 / 2.0 + u * 2.0 * rad, h as f32 / 2.0 - v * 2.0 * rad);
                if cx >= 0.0 && cy >= 0.0 && (cx as usize) < w && (cy as usize) < h {
                    let k = cy as usize * w + cx as usize;
                    acc[k] = [acc[k][0] + 1, acc[k][1] + 1, acc[k][2] + 1];
                }
            }
        }
        _ => {
            let mut hist = [[0u32; 256]; 3];
            for p in &im.px {
                hist[0][((p >> 16) & 255) as usize] += 1;
                hist[1][((p >> 8) & 255) as usize] += 1;
                hist[2][(p & 255) as usize] += 1;
            }
            let top = hist.iter().flat_map(|c| c.iter().copied()).max().unwrap_or(1).max(1) as f32;
            for (c, ch) in hist.iter().enumerate() {
                for x in 0..w {
                    let v = ch[x * 256 / w] as f32 / top;
                    let bar = ((v.sqrt()) * (h - 1) as f32) as usize;
                    for y in (h - 1 - bar)..h {
                        acc[y * w + x][c] += 1;
                    }
                }
            }
            let mut out = vec![0xFF10_1014u32; w * h];
            for (k, a) in acc.iter().enumerate() {
                let q = |v: u32| if v > 0 { 200u32 } else { 0 };
                let (r, g, b) = (q(a[0]), q(a[1]), q(a[2]));
                if r + g + b > 0 {
                    out[k] = 0xFF00_0000 | (r.max(40)) << 16 | (g.max(40)) << 8 | b.max(40);
                }
            }
            return out;
        }
    }
    // Dots brighter where more pixels land (a square-root scale).
    let top = acc.iter().map(|a| a[1]).max().unwrap_or(1).max(1) as f32;
    let mut out = vec![0xFF10_1014u32; w * h];
    for (k, a) in acc.iter().enumerate() {
        if a[1] > 0 {
            let v = (a[1] as f32 / top).sqrt();
            let g = (60.0 + 195.0 * v) as u32;
            out[k] = 0xFF00_0000 | (g * 3 / 4) << 16 | g << 8 | (g * 3 / 4);
        }
    }
    if kind == 1 {
        // Guide lines at 0, 25, 50, 75 and 100%.
        for q in 0..5 {
            let y = (q * (h - 1)) / 4;
            for x in (0..w).step_by(3) {
                if out[y * w + x] == 0xFF10_1014 {
                    out[y * w + x] = 0xFF50_5058;
                }
            }
        }
    } else {
        // The skin-tone line (about 123 degrees in the usual scope view) and the centre.
        let (cxf, cyf) = (w as f32 / 2.0, h as f32 / 2.0);
        let ang = (123.0f32).to_radians();
        for t in 0..(w.min(h) / 2) {
            let (x, y) = (cxf + -(ang.cos() * t as f32), cyf - ang.sin() * t as f32);
            if x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h {
                out[y as usize * w + x as usize] = 0xFF80_6040;
            }
        }
        out[(h / 2) * w + w / 2] = 0xFFFF_FFFF;
    }
    out
}

#[cfg(test)]
mod tests {
    /// Levels, pivot and lift / gamma / gain move the tone curve as named;
    /// the colour wheels push the darks and the lights apart.
    /// A colour table turns a grey picture red in the export and the preview alike.
    #[test]
    fn a_colour_table_applies_in_export_and_preview() {
        let d = std::env::temp_dir().join(format!("tie-lut-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("red.cube");
        // Every colour becomes (r, 0, 0): red channel kept, green and blue gone.
        let mut t = String::from("LUT_3D_SIZE 2
");
        for _b in 0..2 {
            for _g in 0..2 {
                for r in 0..2 {
                    t += &format!("{r} 0 0
");
                }
            }
        }
        std::fs::write(&p, t).unwrap();
        let fx = super::VideoFx { lut: p.to_string_lossy().into_owned(), ..Default::default() };
        // Export: mid grey 2x2.
        let mut i420 = vec![126u8, 126, 126, 126, 128, 128];
        super::apply_i420(&fx, &mut i420, 2, 2);
        assert!(i420[5] > 150 && i420[0] < 80, "red: Cr up, darker: {i420:?}");
        // Preview: the same grey.
        let im = crate::media::video::Image { w: 1, h: 1, px: vec![0xFF80_8080] };
        let (px, _, _) = super::apply_rgb(&fx, &im, 8);
        let (r, g) = ((px[0] >> 16) & 255, (px[0] >> 8) & 255);
        assert!(r > 100 && g < 20, "red in the preview: {:08X}", px[0]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Scopes: a white frame fills the top of the waveform; a grey one sits
    /// in the vectorscope's centre.
    #[test]
    fn scopes_show_light_and_colour() {
        let white = crate::media::video::Image { w: 8, h: 8, px: vec![0xFFFF_FFFF; 64] };
        let wf = super::scope(1, &white, 16, 16);
        assert!((0..16).all(|x| wf[x] != 0xFF10_1014), "100% across the top");
        let grey = crate::media::video::Image { w: 8, h: 8, px: vec![0xFF80_8080; 64] };
        let vs = super::scope(2, &grey, 16, 16);
        assert_eq!(vs.iter().filter(|p| ((**p >> 8) & 255) > 100).count(), 1, "one dot, in the middle");
        let hs = super::scope(3, &grey, 32, 16);
        assert!(hs.iter().any(|p| *p != 0xFF10_1014));
    }

    /// A grade inside an ellipse changes the middle, not the corners, in the export and the preview.
    #[test]
    fn a_masked_grade_stays_inside_its_shape() {
        let fx = super::VideoFx { brightness: 0.3, mask: Some(crate::app::compose::Mask { feather: 0.0, ..crate::app::compose::Mask::new(true) }), ..Default::default() };
        let (w, h) = (16usize, 16usize);
        let mut i420 = vec![100u8; w * h * 3 / 2];
        super::apply_i420(&fx, &mut i420, w, h);
        assert!(i420[8 * w + 8] > 150 && i420[0] == 100, "middle brighter, corner as it was");
        let im = crate::media::video::Image { w, h, px: vec![0xFF64_6464; w * h] };
        let (px, _, _) = super::apply_rgb(&fx, &im, 64);
        assert!((px[8 * w + 8] & 255) > 150 && px[0] == 0xFF64_6464);
    }

    /// The eyedropper's warmth / tint make the picked colour grey again.
    #[test]
    fn picking_white_neutralises_a_cast() {
        // A warm (orange-ish) grey.
        let (r, g, b) = (0.62f32, 0.5, 0.38);
        let (wm, tn) = super::neutralise(r, g, b);
        assert!(wm < 0.0, "a warm cast needs cooling: {wm}");
        let fx = super::VideoFx { warmth: wm, tint: tn, ..Default::default() };
        let q = |c: f32| (c * 255.0) as u32;
        let im = crate::media::video::Image { w: 1, h: 1, px: vec![0xFF00_0000 | q(r) << 16 | q(g) << 8 | q(b)] };
        let (px, _, _) = super::apply_rgb(&fx, &im, 4);
        let (pr, pg, pb) = ((px[0] >> 16) & 255, (px[0] >> 8) & 255, px[0] & 255);
        assert!(pr.abs_diff(pg) <= 3 && pg.abs_diff(pb) <= 3, "grey now: {pr} {pg} {pb}");
    }

    /// The qualifier picks one hue and leaves the others alone.
    #[test]
    fn the_qualifier_changes_only_its_colour() {
        use super::{hue_of, qual_apply, qual_matte};
        // A blue-ish colour difference and a red one.
        let (bu, bv) = (0.3f32, -0.05f32);
        let (ru, rv) = (-0.05f32, 0.3f32);
        let q = [hue_of(bu, bv), 40.0, 0.0, -1.0, 0.0, 0.08];
        assert!(qual_matte(&q, bu, bv) > 0.99 && qual_matte(&q, ru, rv) == 0.0);
        assert!(qual_matte(&q, 0.01, 0.0) < 0.5, "greys are left out");
        let (nu, nv, _) = qual_apply(&q, bu, bv);
        assert!(nu.abs() < 1e-4 && nv.abs() < 1e-4, "blue made grey (saturation -100%)");
        assert_eq!(qual_apply(&q, ru, rv), (ru, rv, 0.0), "red untouched");
        // Export: a blue 2x2 loses its colour; the off qualifier changes nothing.
        let fx = super::VideoFx { qual: q, ..Default::default() };
        let mut i420 = vec![100u8, 100, 100, 100, (128.0 + bu * 224.0) as u8, (128.0 + bv * 224.0) as u8];
        super::apply_i420(&fx, &mut i420, 2, 2);
        assert!((i420[4] as i32 - 128).abs() <= 2 && (i420[5] as i32 - 128).abs() <= 2, "{i420:?}");
    }

    #[test]
    fn levels_lift_gamma_gain_and_wheels() {
        use super::{tone, wheel_shift, VideoFx};
        let d = VideoFx::default();
        for y in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            assert!((tone(&d, y) - y).abs() < 1e-6, "the default changes nothing");
        }
        assert!(tone(&VideoFx { blacks: 1.0, ..d.clone() }, 0.0) > 0.1, "blacks + lifts the black point");
        assert!(tone(&VideoFx { whites: 1.0, ..d.clone() }, 0.8) >= 1.0, "whites + pushes the lights");
        assert!(tone(&VideoFx { lift: 0.3, ..d.clone() }, 0.0) > 0.25 && (tone(&VideoFx { lift: 0.3, ..d.clone() }, 1.0) - 1.0).abs() < 1e-6, "lift: darks only");
        assert!(tone(&VideoFx { gamma: 2.0, ..d.clone() }, 0.25) > 0.45, "gamma brightens the mids");
        assert!((tone(&VideoFx { gain: 0.5, ..d.clone() }, 1.0) - 0.5).abs() < 1e-6);
        // Contrast about a low pivot keeps that level put.
        assert!((tone(&VideoFx { contrast: 1.5, pivot: 0.3, ..d.clone() }, 0.3) - 0.3).abs() < 1e-6);
        // The curve: through its points, smooth between them.
        let c = VideoFx { curve: [0.0, 0.15, 0.5, 0.85, 1.0], ..d.clone() };
        assert!((tone(&c, 0.25) - 0.15).abs() < 1e-5 && (tone(&c, 0.5) - 0.5).abs() < 1e-5, "an S-curve");
        assert!(tone(&c, 0.375) < 0.375 && tone(&c, 0.625) > 0.625);
        // Wheels: shadows push blue into the darks, not the lights.
        let w = VideoFx { wheels: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0], ..d.clone() };
        assert!(wheel_shift(&w, 0.0).0 > 0.1 && wheel_shift(&w, 1.0).0.abs() < 1e-6);
        // Export and preview agree on a dark grey pushed by the shadow wheel.
        let mut i420 = vec![40u8, 40, 40, 40, 128, 128];
        super::apply_i420(&w, &mut i420, 2, 2);
        assert!(i420[4] > 140, "Cb up in the darks: {}", i420[4]);
    }

    #[test]
    fn vibrance_lifts_weak_colours_more_than_strong_ones() {
        assert_eq!(super::vibrance_gain(0.5, 1.0), 1.0, "a full colour stays");
        assert_eq!(super::vibrance_gain(0.5, 0.0), 1.5, "grey-ish colours gain most");
        let fx = super::VideoFx { vibrance: 0.6, ..Default::default() };
        // 2x2 I420: chroma (Cb, Cr) one weak, one strong (both planes 1 sample).
        let mut weak = vec![128u8, 128, 128, 128, 140, 140];
        super::apply_i420(&fx, &mut weak, 2, 2);
        let mut strong = vec![128u8, 128, 128, 128, 220, 40];
        super::apply_i420(&fx, &mut strong, 2, 2);
        let gain = |before: u8, after: u8| (after as f32 - 128.0) / (before as f32 - 128.0);
        assert!(gain(140, weak[4]) > gain(220, strong[4]) + 0.2, "weak {} strong {}", weak[4], strong[4]);
        assert!(super::VideoFx::default().is_empty());
    }

    use super::*;

    #[test]
    fn colour_settings_on_nv12() {
        let (w, h) = (8, 4);
        let mut f = vec![126u8; w * h];
        f.extend(vec![200u8; w * h / 2]);
        let mut fx = VideoFx::default();
        apply("v_bw", &mut fx);
        apply("v_brighter", &mut fx);
        apply_i420(&fx, &mut f, w, h);
        assert!(f[..w * h].iter().all(|v| *v > 126), "brighter");
        assert!(f[w * h..].iter().all(|v| *v == 128), "no colour");
        // Nothing set: untouched.
        let mut g = vec![50u8; w * h * 3 / 2];
        apply_i420(&VideoFx::default(), &mut g, w, h);
        assert!(g.iter().all(|v| *v == 50));
    }

    #[test]
    fn warmer_is_redder_in_both_paths() {
        let (w, h) = (4, 2);
        let mut f = vec![126u8; w * h];
        f.extend(vec![128u8; w * h / 2]);
        let mut fx = VideoFx::default();
        apply("v_warm", &mut fx);
        apply_i420(&fx, &mut f, w, h);
        let csz = (w / 2) * (h / 2);
        assert!(f[w * h] < 128 && f[w * h + csz] > 128, "Cb down, Cr up");
        let im = crate::media::video::Image { w: 1, h: 1, px: vec![0xFF80_8080] };
        let (px, _, _) = apply_rgb(&fx, &im, 8);
        let (r, b) = ((px[0] >> 16) & 255, px[0] & 255);
        assert!(r > 0x80 && b < 0x80, "{:x}", px[0]);
    }

    #[test]
    fn blur_spreads_an_edge() {
        let (w, h) = (64, 4);
        let mut f: Vec<u8> = (0..w * h).map(|i| if i % w < 32 { 16 } else { 235 }).collect();
        f.extend(vec![128u8; w * h / 2]);
        let fx = VideoFx { blur: 120.0, ..Default::default() };
        apply_i420(&fx, &mut f, w, h);
        assert!(f[31] > 16 && f[32] < 235, "{} {}", f[31], f[32]);
    }

    /// A blur fading in or out changes the picture a little each frame, never
    /// in jumps (the radius is not rounded to whole pixels), in the export and
    /// in a small preview alike.
    #[test]
    fn blur_fades_smoothly() {
        let (w, h) = (320, 8);
        let edge: Vec<u8> = (0..w * h).map(|i| if i % w < w / 2 { 16 } else { 235 }).collect();
        let at = |b: f32| {
            let mut f = edge.clone();
            f.extend(vec![128u8; w * h / 2]);
            apply_i420(&VideoFx { blur: b, ..Default::default() }, &mut f, w, h);
            f[..w * h].to_vec()
        };
        // 60 frames of a fade from nothing to the Blur effect's 8 px, at 320 px wide
        // (1.3 px radius there: the old rounding made 0 -> 1 px one big jump).
        let mut last = at(0.0);
        assert_eq!(last, edge, "no blur: unchanged");
        let mut worst = 0;
        for k in 1..=60 {
            let now = at(8.0 * k as f32 / 60.0);
            let d = now.iter().zip(&last).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
            worst = worst.max(d);
            last = now;
        }
        // The old rounding jumped straight from nothing to a whole pixel (6 px
        // of blur at this width); each step now is a small part of that.
        let jump = at(6.0).iter().zip(&edge).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
        assert!(worst * 4 <= jump, "largest change between frames {worst}, a whole-pixel jump {jump}");
        assert!(last[w / 2 - 1] > 40, "and it does blur");
    }
}

#[cfg(test)]
mod blur_bench {
    /// TIEPHOID_BLUR_BENCH=1: time the blur of a 1080p luma plane.
    #[test]
    fn time_blur_1080p() {
        if std::env::var_os("TIEPHOID_BLUR_BENCH").is_none() {
            return;
        }
        let (w, h) = (1920usize, 1080usize);
        let mut buf: Vec<u8> = (0..w * h).map(|i| (i * 7 % 251) as u8).collect();
        let t0 = std::time::Instant::now();
        for _ in 0..10 {
            super::blur_plane(&mut buf, w, h, 1, 0, 0, 8.0);
        }
        eprintln!("blur 1080p luma r=8: {:.1} ms per frame (checksum {})", t0.elapsed().as_secs_f64() * 100.0, buf.iter().map(|v| *v as u64).sum::<u64>());
    }
}
