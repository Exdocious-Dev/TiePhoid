// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Colour look-up tables (.cube files: a 3D or 1D table of output colours),
//! read with Tiephoid's own parser from the published text format, kept once
//! loaded, and applied with trilinear interpolation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug)]
pub struct Lut {
    /// Points per side (3D) or entries (1D).
    size: usize,
    three_d: bool,
    /// Output colours, red changing fastest (3D) / by entry (1D).
    data: Vec<[f32; 3]>,
    dmin: [f32; 3],
    dmax: [f32; 3],
}

/// Reads a .cube table.
pub fn parse(text: &str) -> Result<Lut, String> {
    let (mut size, mut three_d) = (0usize, true);
    let (mut dmin, mut dmax) = ([0f32; 3], [1f32; 3]);
    let mut data = Vec::new();
    let three = |p: &[&str]| -> Option<[f32; 3]> { Some([p.first()?.parse().ok()?, p.get(1)?.parse().ok()?, p.get(2)?.parse().ok()?]) };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let p: Vec<&str> = line.split_whitespace().collect();
        match p[0] {
            "TITLE" => {}
            "LUT_3D_SIZE" => {
                size = p.get(1).and_then(|v| v.parse().ok()).ok_or("bad LUT_3D_SIZE")?;
                three_d = true;
            }
            "LUT_1D_SIZE" => {
                size = p.get(1).and_then(|v| v.parse().ok()).ok_or("bad LUT_1D_SIZE")?;
                three_d = false;
            }
            "DOMAIN_MIN" => dmin = three(&p[1..]).ok_or("bad DOMAIN_MIN")?,
            "DOMAIN_MAX" => dmax = three(&p[1..]).ok_or("bad DOMAIN_MAX")?,
            // Other keywords (LUT_3D_INPUT_RANGE ...) are left alone.
            _ => {
                if let Some(v) = three(&p) {
                    data.push(v)
                }
            }
        }
    }
    // (The size is checked before it is cubed: a huge one can't overflow.)
    if !(2..=256).contains(&size) {
        return Err(format!("unsupported LUT size {size} (2 to 256)"));
    }
    let want = if three_d { size.pow(3) } else { size };
    if data.len() != want {
        return Err(format!("expected {want} colours, found {}", data.len()));
    }
    Ok(Lut { size, three_d, data, dmin, dmax })
}

impl Lut {
    /// The table as it is held: points per side, 3D or not, the colours, the domain.
    pub(crate) fn raw(&self) -> (usize, bool, &[[f32; 3]], [f32; 3], [f32; 3]) {
        (self.size, self.three_d, &self.data, self.dmin, self.dmax)
    }

    /// The table's colour for (r, g, b) in 0..1.
    pub fn sample(&self, c: [f32; 3]) -> [f32; 3] {
        let n = self.size;
        let pos: [f32; 3] = std::array::from_fn(|k| ((c[k] - self.dmin[k]) / (self.dmax[k] - self.dmin[k]).max(1e-6)).clamp(0.0, 1.0) * (n - 1) as f32);
        if !self.three_d {
            return std::array::from_fn(|k| {
                let (i, f) = ((pos[k] as usize).min(n - 2), pos[k] - (pos[k] as usize).min(n - 2) as f32);
                self.data[i][k] * (1.0 - f) + self.data[i + 1][k] * f
            });
        }
        let i: [usize; 3] = std::array::from_fn(|k| (pos[k] as usize).min(n - 2));
        let f: [f32; 3] = std::array::from_fn(|k| pos[k] - i[k] as f32);
        let at = |r: usize, g: usize, b: usize| self.data[(b * n + g) * n + r];
        let mut out = [0f32; 3];
        for (dr, wr) in [(0, 1.0 - f[0]), (1, f[0])] {
            for (dg, wg) in [(0, 1.0 - f[1]), (1, f[1])] {
                for (db, wb) in [(0, 1.0 - f[2]), (1, f[2])] {
                    let w = wr * wg * wb;
                    let v = at(i[0] + dr, i[1] + dg, i[2] + db);
                    for k in 0..3 {
                        out[k] += v[k] * w;
                    }
                }
            }
        }
        out
    }
}

/// The table in file `path` (read once; None if it can't be read).
pub fn get(path: &str) -> Option<Arc<Lut>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Lut>>>>> = OnceLock::new();
    let c = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = c.lock().ok()?;
    g.entry(path.to_string()).or_insert_with(|| std::fs::read_to_string(path).ok().and_then(|t| parse(&t).ok()).map(Arc::new)).clone()
}

#[cfg(test)]
mod tests {
    #[test]
    fn huge_or_tiny_sizes_are_refused() {
        for size in ["10000000", "18446744073709551615", "1", "0", "257"] {
            assert!(super::parse(&format!("LUT_3D_SIZE {size}
0 0 0
")).is_err(), "{size}");
        }
    }

    #[test]
    fn reads_and_applies_a_cube() {
        // A 2-point 3D table that swaps red and blue.
        let mut t = String::from("TITLE \"swap\"\nLUT_3D_SIZE 2\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    t += &format!("{} {} {}\n", b, g, r);
                }
            }
        }
        let l = super::parse(&t).unwrap();
        let o = l.sample([0.8, 0.5, 0.2]);
        assert!((o[0] - 0.2).abs() < 1e-5 && (o[1] - 0.5).abs() < 1e-5 && (o[2] - 0.8).abs() < 1e-5, "{o:?}");
        // 1D: a curve per channel (here: everything halved).
        let l1 = super::parse("LUT_1D_SIZE 2\n0 0 0\n0.5 0.5 0.5\n").unwrap();
        assert!((l1.sample([1.0, 0.5, 0.0])[1] - 0.25).abs() < 1e-5);
        assert!(super::parse("LUT_3D_SIZE 2\n0 0 0\n").is_err(), "too few colours");
    }
}
