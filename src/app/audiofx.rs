// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Audio effects on a clip, Tiephoid's own: applied the same way while
//! playing and exporting, right after the clip's samples are read, in this
//! order: click removal -> high-pass (rumble) -> hum removal -> low-pass
//! (hiss) -> noise gate -> compressor -> de-esser -> gain -> fades -> limiter.

/// A clip's audio effects; None / 0 = that part is off.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioFx {
    /// Level change (dB).
    pub gain_db: f32,
    /// Fade in / out lengths (seconds).
    pub fade_in: f64,
    pub fade_out: f64,
    /// Fade curve (see `fades::CURVES`; 0 = natural).
    pub fade_curve: u8,
    /// Cut rumble below this (Hz).
    pub highpass: Option<f32>,
    /// Cut hiss above this (Hz).
    pub lowpass: Option<f32>,
    /// Noise gate: opens above this level (dBFS).
    pub gate: Option<f32>,
    /// Compressor: (threshold dBFS, ratio); makes up half the reduction.
    pub comp: Option<(f32, f32)>,
    /// Limiter ceiling (dBFS).
    pub limiter: Option<f32>,
    /// A space / fun effect: (index into SPACE, speed in cycles per second).
    pub space: Option<(u8, f32)>,
    /// Noise reduction strength (0..1): the clip's steady background goes down.
    pub denoise: Option<f32>,
    /// De-esser threshold (dBFS of the 5 kHz-and-up band): sharp "s" sounds are softened above it.
    pub deess: Option<f32>,
    /// Hum removal: the mains frequency (50 or 60 Hz) notched with its overtones.
    pub dehum: Option<f32>,
    /// Click removal strength (0..1).
    pub declick: Option<f32>,
}

/// Space and fun sound effects: (id, label, what it does, default speed (Hz), speed matters).
pub const SPACE: &[(&str, &str, &str, f32, bool)] = &[
    ("s_spin", "Spin around the head", "The sound circles your head; a little quieter while it's behind you.", 0.5, true),
    ("s_pingpong", "Ping-pong", "Jumps hard from one ear to the other.", 2.0, true),
    ("s_wander", "Wander (haunted)", "Drifts around unpredictably between the ears.", 0.4, true),
    ("s_flyright", "Fly-by right", "Passes from left to right over the clip, loudest as it goes past.", 0.0, false),
    ("s_flyleft", "Fly-by left", "Passes from right to left over the clip, loudest as it goes past.", 0.0, false),
    ("s_seesaw", "Seesaw", "One ear gets softer, then the other: they keep trading.", 0.7, true),
    ("s_swap", "Swap ears", "Left and right change places (sliding over at the ends).", 0.0, false),
    ("s_mirror", "Mirror swing", "The two ears swing over into each other's place and back.", 0.3, true),
    ("s_leftear", "Into the left ear", "Pulls the sound into the left ear, as if whispered there.", 0.0, false),
    ("s_rightear", "Into the right ear", "Pulls the sound into the right ear, as if whispered there.", 0.0, false),
    ("s_stutter", "Stutter (helicopter)", "Chops the sound in a rhythm, like helicopter blades.", 12.0, true),
    ("s_ghost", "Ghost", "One ear out of phase: eerie, inside your head (headphones). It cancels out when played in mono (phone speakers, some TVs), so the sound can almost vanish there.", 0.0, false),
    ("s_muffle", "Muffle", "Muffled, like through a wall or underwater.", 0.0, false),
    ("s_radio", "Radio / telephone", "Thin and band-limited, with a little grit: a radio or a phone call.", 0.0, false),
];

/// (out-left from left, out-left from right, out-right from left, out-right from right)
/// of space effect `k` at time `t` of a clip `total` seconds long.
pub fn space_matrix(k: u8, rate: f32, t: f32, total: f32) -> [f32; 4] {
    let th = std::f32::consts::TAU * rate * t;
    // Mono to a position p (-1 left .. 1 right), equal power, with gain g.
    let pan = |p: f32, g: f32| -> [f32; 4] {
        let a = (p.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
        let (l, r) = (a.cos() * 1.2 * g * 0.5, a.sin() * 1.2 * g * 0.5);
        [l, l, r, r]
    };
    // Stereo kept, left / right swapped by amount m (0 = as is, 1 = swapped).
    let swap = |m: f32| -> [f32; 4] { [1.0 - m, m, m, 1.0 - m] };
    let x = if total > 0.0 { (t / total).clamp(0.0, 1.0) } else { 0.5 };
    match SPACE.get(k as usize).map(|s| s.0).unwrap_or("") {
        "s_spin" => pan(th.sin(), 0.75 + 0.25 * th.cos()),
        "s_pingpong" => pan((6.0 * th.sin()).tanh() / 6f32.tanh(), 1.0),
        "s_wander" => pan(0.6 * (th * 0.73).sin() + 0.4 * (th * 1.37 + 1.3).sin(), 1.0),
        "s_flyright" => pan(-1.0 + 2.0 * x, 0.55 + 0.45 * (1.0 - (2.0 * x - 1.0).abs())),
        "s_flyleft" => pan(1.0 - 2.0 * x, 0.55 + 0.45 * (1.0 - (2.0 * x - 1.0).abs())),
        "s_seesaw" => {
            let c = th.cos();
            [0.55 + 0.45 * c, 0.0, 0.0, 0.55 - 0.45 * c]
        }
        "s_swap" => swap((t / 0.4).min((total - t) / 0.4).clamp(0.0, 1.0)),
        "s_mirror" => swap(0.5 - 0.5 * th.cos()),
        "s_leftear" => pan(-0.85, 1.1),
        "s_rightear" => pan(0.85, 1.1),
        "s_stutter" => {
            let g = 0.5 + 0.5 * (5.0 * th.sin()).tanh();
            [g, 0.0, 0.0, g]
        }
        "s_ghost" => [1.0, 0.0, 0.0, -1.0],
        _ => [1.0, 0.0, 0.0, 1.0],
    }
}

impl AudioFx {
    pub fn is_empty(&self) -> bool {
        *self == AudioFx::default()
    }

    /// The parts that are on, in words (for the clip badge / inspector).
    pub fn summary(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.gain_db != 0.0 {
            v.push(format!("Gain {:+.1} dB", self.gain_db));
        }
        if self.fade_in > 0.0 {
            v.push(format!("Fade in {:.1} s", self.fade_in));
        }
        if self.fade_out > 0.0 {
            v.push(format!("Fade out {:.1} s", self.fade_out));
        }
        if let Some(f) = self.highpass {
            v.push(format!("Rumble cut {f:.0} Hz"));
        }
        if let Some(f) = self.lowpass {
            v.push(format!("Hiss cut {f:.0} Hz"));
        }
        if let Some(g) = self.gate {
            v.push(format!("Noise gate {g:.0} dB"));
        }
        if let Some((t, r)) = self.comp {
            v.push(format!("Compressor {t:.0} dB {r:.1}:1"));
        }
        if let Some(c) = self.limiter {
            v.push(format!("Limiter {c:.1} dB"));
        }
        if let Some(d) = self.denoise {
            v.push(format!("Noise reduction {:.0}%", d * 100.0));
        }
        if let Some(t) = self.deess {
            v.push(format!("De-esser {t:.0} dB"));
        }
        if let Some(f) = self.dehum {
            v.push(format!("Hum removal {f:.0} Hz"));
        }
        if let Some(d) = self.declick {
            v.push(format!("Click removal {:.0}%", d * 100.0));
        }
        if let Some((k, r)) = self.space {
            if let Some(sp) = SPACE.get(k as usize) {
                v.push(if sp.4 { format!("{} ({r:.1}/s)", sp.1) } else { sp.1.to_string() });
            }
        }
        v
    }
}

/// The audio effects the Effects panel offers: (id, label, sub-category, description).
pub const AUDIO_EFFECTS: &[(&str, &str, &str, &str)] = &[
    ("a_fade_in", "Fade in", "Fades", "The clip starts from silence (1 s)."),
    ("a_fade_out", "Fade out", "Fades", "The clip ends in silence (1 s)."),
    ("a_fade_both", "Fade in and out", "Fades", "Both ends fade (0.5 s each)."),
    ("a_gain_up", "Louder (+6 dB)", "Volume", "Twice as loud."),
    ("a_gain_down", "Quieter (-6 dB)", "Volume", "Half as loud."),
    ("a_limiter", "Limiter", "Volume", "Nothing goes over -1 dB: no clipping."),
    ("a_highpass", "Rumble cut", "Clean-up", "Removes low hum and handling noise below 80 Hz."),
    ("a_lowpass", "Hiss cut", "Clean-up", "Softens hiss above 10 kHz."),
    ("a_gate", "Noise gate", "Clean-up", "Silences the background between words (opens above -45 dB)."),
    ("a_denoise", "Noise reduction", "Clean-up", "Turns down steady background noise (fans, hiss, room hum) under the voice; measured from the clip itself."),
    ("a_deess", "De-esser", "Clean-up", "Softens sharp \"s\" and \"sh\" sounds (only when they get harsh)."),
    ("a_dehum", "Hum removal", "Clean-up", "Takes out mains hum (50 or 60 Hz, found from the clip) and its overtones; the voice between them stays."),
    ("a_declick", "Click removal", "Clean-up", "Takes out clicks and pops (mouth clicks, crackle, a bumped cable): short jumps are drawn in again from the sound around them."),
    ("a_comp", "Compressor", "Dynamics", "Evens out loud and soft parts (-20 dB, 3:1)."),
    ("a_voice", "Voice clean-up", "Presets", "Rumble cut, noise reduction, de-esser, compressor and limiter for speech."),
    ("a_reset", "Remove audio effects", "Presets", "Takes every audio effect off the clip."),
    ("a_loudness", "Even out loudness", "Volume", "Measures each selected clip (EBU R 128) and sets its gain: talking channels (Voice / CC) to -16 LUFS, everything else to -23 LUFS, under the voices."),
];


/// Applies effect `id` (from AUDIO_EFFECTS) to `fx`; false if unknown.
pub fn apply(id: &str, fx: &mut AudioFx) -> bool {
    match id {
        "a_fade_in" => fx.fade_in = 1.0,
        "a_fade_out" => fx.fade_out = 1.0,
        "a_fade_both" => {
            fx.fade_in = 0.5;
            fx.fade_out = 0.5;
        }
        "a_gain_up" => fx.gain_db = (fx.gain_db + 6.0).min(24.0),
        "a_gain_down" => fx.gain_db = (fx.gain_db - 6.0).max(-40.0),
        "a_limiter" => fx.limiter = Some(-1.0),
        "a_highpass" => fx.highpass = Some(80.0),
        "a_lowpass" => fx.lowpass = Some(10_000.0),
        "a_gate" => fx.gate = Some(-45.0),
        "a_denoise" => fx.denoise = Some(0.5),
        "a_deess" => fx.deess = Some(-30.0),
        "a_dehum" => fx.dehum = Some(fx.dehum.unwrap_or(50.0)),
        "a_declick" => fx.declick = Some(0.5),
        "a_comp" => fx.comp = Some((-20.0, 3.0)),
        "a_voice" => {
            fx.highpass = Some(80.0);
            fx.denoise = Some(0.5);
            fx.deess = Some(-30.0);
            fx.comp = Some((-20.0, 3.0));
            fx.limiter = Some(-1.0);
        }
        "a_reset" => *fx = AudioFx::default(),
        id if id.starts_with("s_") => match SPACE.iter().position(|s| s.0 == id) {
            Some(k) => fx.space = Some((k as u8, SPACE[k].3)),
            None => return false,
        },
        _ => return false,
    }
    true
}

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

/// A 2nd-order filter (RBJ cookbook), one per channel.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    /// A notch at `f` (narrower for a larger `q`).
    pub(crate) fn notch(f: f32, q: f32, rate: f32) -> Biquad {
        let w = std::f32::consts::TAU * (f / rate).clamp(1e-4, 0.49);
        let (sn, cs) = w.sin_cos();
        let alpha = sn / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        Biquad { b: [1.0 / a0, -2.0 * cs / a0, 1.0 / a0], a: [-2.0 * cs / a0, (1.0 - alpha) / a0], z: [0.0; 2] }
    }

    pub(crate) fn new(high: bool, f: f32, rate: f32) -> Biquad {
        let w = std::f32::consts::TAU * (f / rate).clamp(1e-4, 0.49);
        let (sn, cs) = w.sin_cos();
        let alpha = sn / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        let b = if high { [(1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0] } else { [(1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0] };
        Biquad { b: [b[0] / a0, b[1] / a0, b[2] / a0], a: [-2.0 * cs / a0, (1.0 - alpha) / a0], z: [0.0; 2] }
    }
    /// b0, b1, b2, a1, a2 (for filters run elsewhere the same way as `run`).
    pub(crate) fn coefs(&self) -> [f32; 5] {
        [self.b[0], self.b[1], self.b[2], self.a[0], self.a[1]]
    }

    #[inline]
    pub(crate) fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Running state of a clip's effects (filters, envelopes).
#[derive(Clone, Debug, Default)]
pub struct FxState {
    hp: Option<(f32, [Biquad; 2])>,
    lp: Option<(f32, [Biquad; 2])>,
    env: f32,
    gate_gain: f32,
    /// Muffle / radio filters: (effect, [high-pass L, R, low-pass L, R]).
    sp: Option<(u8, [Biquad; 4])>,
    /// De-esser: [detector high-pass L, R, split low-pass L, R] and the band's level.
    ds: Option<[Biquad; 4]>,
    ds_env: f32,
    /// Hum notches (mains frequency, the filters) and click removal's state.
    hum: Option<(f32, Vec<Biquad>)>,
    clicks: super::audiorepair::ClickState,
}

/// Runs `fx` over `buf` (interleaved stereo, -1..1): `first` = frame of the
/// clip the buffer starts at, `len` = the clip's length in frames.
pub fn process(fx: &AudioFx, st: &mut FxState, buf: &mut [f32], first: i64, len: i64, rate: u32) {
    process_in(fx, st, buf, first, len, rate, None);
}

/// Like `process`; with `cycle` (seconds), an effect that goes somewhere (a
/// fly-by) makes one pass per cycle, back and forth, instead of one pass
/// over the whole length (placed effects: longer = more of it, not slower).
pub fn process_in(fx: &AudioFx, st: &mut FxState, buf: &mut [f32], first: i64, len: i64, rate: u32, cycle: Option<f32>) {
    if fx.is_empty() {
        return;
    }
    let r = rate as f32;
    let n = buf.len() / 2;
    if let Some(k) = fx.declick {
        super::audiorepair::declick(&mut st.clicks, buf, k, rate);
    }
    if let Some(f) = fx.highpass {
        if st.hp.as_ref().is_none_or(|(g, _)| *g != f) {
            st.hp = Some((f, [Biquad::new(true, f, r); 2]));
        }
        let (_, q) = st.hp.as_mut().unwrap();
        for i in 0..n {
            buf[i * 2] = q[0].run(buf[i * 2]);
            buf[i * 2 + 1] = q[1].run(buf[i * 2 + 1]);
        }
    }
    if let Some(f) = fx.dehum {
        if st.hum.as_ref().is_none_or(|(g, _)| *g != f) {
            st.hum = Some((f, super::audiorepair::hum_filters(f, r)));
        }
        if let Some((_, q)) = st.hum.as_mut() {
            super::audiorepair::dehum(q, buf);
        }
    }
    if let Some(f) = fx.lowpass {
        if st.lp.as_ref().is_none_or(|(g, _)| *g != f) {
            st.lp = Some((f, [Biquad::new(false, f, r); 2]));
        }
        let (_, q) = st.lp.as_mut().unwrap();
        for i in 0..n {
            buf[i * 2] = q[0].run(buf[i * 2]);
            buf[i * 2 + 1] = q[1].run(buf[i * 2 + 1]);
        }
    }
    if fx.gate.is_some() || fx.comp.is_some() {
        // Peak envelope: fast attack (5 ms), slower release (150 ms).
        let att = (-1.0 / (0.005 * r)).exp();
        let rel = (-1.0 / (0.150 * r)).exp();
        let gate_open = fx.gate.map(db);
        let gate_floor = db(-30.0);
        let gate_step = 1.0 / (0.010 * r); // 10 ms to open / close
        let (ct, cr) = fx.comp.unwrap_or((0.0, 1.0));
        let makeup = if fx.comp.is_some() { db(-ct * (1.0 - 1.0 / cr.max(1.0)) * 0.5) } else { 1.0 };
        if st.gate_gain == 0.0 {
            st.gate_gain = 1.0;
        }
        for i in 0..n {
            let x = buf[i * 2].abs().max(buf[i * 2 + 1].abs());
            let k = if x > st.env { att } else { rel };
            st.env = k * st.env + (1.0 - k) * x;
            let mut g = 1.0;
            if let Some(open) = gate_open {
                let target = if st.env >= open { 1.0 } else { gate_floor };
                st.gate_gain += (target - st.gate_gain).clamp(-gate_step, gate_step);
                g *= st.gate_gain;
            }
            if fx.comp.is_some() {
                let lv = 20.0 * (st.env + 1e-9).log10();
                if lv > ct {
                    g *= db((ct - lv) * (1.0 - 1.0 / cr.max(1.0)));
                }
                g *= makeup;
            }
            buf[i * 2] *= g;
            buf[i * 2 + 1] *= g;
        }
    }
    if let Some(thr) = fx.deess {
        // The band above ~5 kHz is turned down only while it is loud (4:1 over the threshold).
        let q = st.ds.get_or_insert_with(|| [Biquad::new(true, 6000.0, r), Biquad::new(true, 6000.0, r), Biquad::new(false, 5000.0, r), Biquad::new(false, 5000.0, r)]);
        let att = (-1.0 / (0.002 * r)).exp();
        let rel = (-1.0 / (0.060 * r)).exp();
        for i in 0..n {
            let (l, rr) = (buf[i * 2], buf[i * 2 + 1]);
            let d = q[0].run(l).abs().max(q[1].run(rr).abs());
            let k = if d > st.ds_env { att } else { rel };
            st.ds_env = k * st.ds_env + (1.0 - k) * d;
            let lv = 20.0 * (st.ds_env + 1e-9).log10();
            let g = if lv > thr { db((thr - lv) * 0.75) } else { 1.0 };
            // An exact split: the band is what the low-pass leaves out.
            let (ll, lr) = (q[2].run(l), q[3].run(rr));
            buf[i * 2] = ll + (l - ll) * g;
            buf[i * 2 + 1] = lr + (rr - lr) * g;
        }
    }
    let gain = db(fx.gain_db);
    let fi = (fx.fade_in * rate as f64) as i64;
    let fo = (fx.fade_out * rate as f64) as i64;
    if gain != 1.0 || fi > 0 || fo > 0 {
        for i in 0..n {
            let pos = first + i as i64;
            let mut g = gain;
            if fi > 0 && pos < fi {
                g *= super::fades::curve(fx.fade_curve, pos.max(0) as f32 / fi as f32);
            }
            if fo > 0 && pos > len - fo {
                g *= super::fades::curve(fx.fade_curve, (len - pos).max(0) as f32 / fo as f32);
            }
            buf[i * 2] *= g;
            buf[i * 2 + 1] *= g;
        }
    }
    if let Some((k, speed)) = fx.space {
        let id = SPACE.get(k as usize).map(|s| s.0).unwrap_or("");
        if id == "s_muffle" || id == "s_radio" {
            if st.sp.as_ref().is_none_or(|(kk, _)| *kk != k) {
                let (hp, lp) = if id == "s_muffle" { (20.0, 500.0) } else { (450.0, 3200.0) };
                st.sp = Some((k, [Biquad::new(true, hp, r), Biquad::new(true, hp, r), Biquad::new(false, lp, r), Biquad::new(false, lp, r)]));
            }
            let (_, q) = st.sp.as_mut().unwrap();
            let radio = id == "s_radio";
            for i in 0..n {
                for c in 0..2 {
                    let hp = q[c].run(buf[i * 2 + c]);
                    let v = q[2 + c].run(hp);
                    buf[i * 2 + c] = if radio { (v * 2.5).tanh() * 0.6 } else { v * 1.3 };
                }
            }
        } else {
            let total = len as f32 / r;
            let fold = cycle.filter(|p| *p > 0.0 && (id == "s_flyright" || id == "s_flyleft"));
            for i in 0..n {
                let mut t = (first + i as i64) as f32 / r;
                let mut total = total;
                if let Some(p) = fold {
                    let u = (t / p).max(0.0);
                    let f = u.fract();
                    t = if (u as i64) % 2 == 0 { f } else { 1.0 - f } * p;
                    total = p;
                }
                let m = space_matrix(k, speed, t, total);
                let (l, rr) = (buf[i * 2], buf[i * 2 + 1]);
                buf[i * 2] = m[0] * l + m[1] * rr;
                buf[i * 2 + 1] = m[2] * l + m[3] * rr;
            }
        }
    }
    if let Some(c) = fx.limiter {
        let ceil = db(c);
        for v in buf.iter_mut() {
            // Soft knee above 80 % of the ceiling, never over it.
            let a = v.abs();
            if a > ceil * 0.8 {
                let over = (a - ceil * 0.8) / (ceil * 0.2);
                *v = v.signum() * ceil * (0.8 + 0.2 * over.tanh());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The de-esser softens a loud high hiss and leaves a low voice alone.
    #[test]
    fn deesser_softens_only_harsh_highs() {
        let r = 48000.0f32;
        let tone = |f: f32, a: f32, i: usize| a * (std::f32::consts::TAU * f * i as f32 / r).sin();
        let run = |f: f32, a: f32| {
            let fx = AudioFx { deess: Some(-30.0), ..Default::default() };
            let mut st = FxState::default();
            let n = 9600;
            let mut buf: Vec<f32> = (0..n).flat_map(|i| [tone(f, a, i), tone(f, a, i)]).collect();
            process(&fx, &mut st, &mut buf, 0, n as i64, 48000);
            let tail = &buf[4800 * 2..];
            (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt() / (a / 2f32.sqrt())
        };
        assert!(run(8000.0, 0.5) < 0.5, "a loud 8 kHz hiss is turned down: {}", run(8000.0, 0.5));
        assert!((run(300.0, 0.5) - 1.0).abs() < 0.05, "a 300 Hz voice is left alone: {}", run(300.0, 0.5));
        assert!(run(8000.0, 0.01) > 0.8, "quiet highs are left alone: {}", run(8000.0, 0.01));
    }

    #[test]
    fn fades_and_gain() {
        let mut fx = AudioFx::default();
        apply("a_fade_in", &mut fx);
        apply("a_gain_down", &mut fx);
        let mut st = FxState::default();
        let mut buf = vec![1.0f32; 2 * 48000];
        process(&fx, &mut st, &mut buf, 0, 480_000, 48000);
        assert_eq!(buf[0], 0.0);
        assert!((buf[2 * 47999] - 0.501).abs() < 0.01, "{}", buf[2 * 47999]);
    }

    #[test]
    fn rumble_cut_removes_low_hum() {
        let mut fx = AudioFx::default();
        apply("a_highpass", &mut fx);
        let mut st = FxState::default();
        let mut buf: Vec<f32> = (0..48000).flat_map(|i| {
            let v = (i as f32 * std::f32::consts::TAU * 20.0 / 48000.0).sin() * 0.5;
            [v, v]
        }).collect();
        process(&fx, &mut st, &mut buf, 0, 48000, 48000);
        let peak = buf[48000..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak < 0.1, "20 Hz hum mostly gone: {peak}");
    }

    #[test]
    fn limiter_never_goes_over() {
        let fx = AudioFx { limiter: Some(-1.0), gain_db: 12.0, ..Default::default() };
        let mut st = FxState::default();
        let mut buf = vec![0.9f32; 200];
        process(&fx, &mut st, &mut buf, 0, 1000, 48000);
        assert!(buf.iter().all(|v| *v <= db(-1.0) + 1e-6));
    }
}

#[cfg(test)]
mod space_tests {
    use super::*;

    #[test]
    fn space_effects_move_the_sound_between_the_ears() {
        // Spin: at a quarter turn the sound is right, at three quarters left.
        let k = SPACE.iter().position(|e| e.0 == "s_spin").unwrap() as u8;
        let m = space_matrix(k, 1.0, 0.25, 4.0);
        assert!(m[2] > 3.0 * m[0], "right at 90 degrees: {m:?}");
        let m = space_matrix(k, 1.0, 0.75, 4.0);
        assert!(m[0] > 3.0 * m[2], "left at 270 degrees: {m:?}");
        // Ghost flips one ear.
        let g = SPACE.iter().position(|e| e.0 == "s_ghost").unwrap() as u8;
        assert_eq!(space_matrix(g, 0.0, 1.0, 4.0), [1.0, 0.0, 0.0, -1.0]);
        // Through process: fly-by right starts left and ends right.
        let mut fx = AudioFx::default();
        assert!(apply("s_flyright", &mut fx));
        let rate = 48_000u32;
        let len = rate as i64 * 2;
        let mut buf = vec![0.5f32; len as usize * 2];
        process(&fx, &mut FxState::default(), &mut buf, 0, len, rate);
        let (l0, r0) = (buf[200], buf[201]);
        let n = buf.len();
        let (l1, r1) = (buf[n - 202], buf[n - 201]);
        assert!(l0 > r0 * 3.0 && r1 > l1 * 3.0, "start {l0}/{r0} end {l1}/{r1}");
        // Muffle takes out the highs: a 6 kHz tone gets much quieter.
        let mut fx = AudioFx::default();
        apply("s_muffle", &mut fx);
        let mut tone: Vec<f32> = (0..9600).flat_map(|i| {
            let v = (std::f32::consts::TAU * 6000.0 * i as f32 / 48_000.0).sin() * 0.5;
            [v, v]
        }).collect();
        process(&fx, &mut FxState::default(), &mut tone, 0, 4800, 48_000);
        let peak = tone[4800..].iter().fold(0f32, |a, v| a.max(v.abs()));
        assert!(peak < 0.05, "muffled peak {peak}");
    }
}
