// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Title designs: layers of text and pictures moved by keyframes. Each
//! keyframe holds a layer's place (its centre, as a share of the frame - it
//! can sit outside the frame and fly in), scale and opacity, and how it moves
//! on to the next keyframe. Text uses any TrueType font (our own reader);
//! pictures are PNG files (our own decoder). A design renders the same way
//! into the preview and into exports, and saves as a small text file
//! (presets in the settings folder: titles\*.tietitle).

use crate::gfx::ttf;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How a keyframe moves on to the next one.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Ease {
    #[default]
    Linear,
    /// Starts slowly.
    In,
    /// Settles gently (the usual one for flying in).
    Out,
    InOut,
    /// Overshoots a little, then settles (a pop).
    Back,
    /// Stays put, then jumps at the next keyframe.
    Hold,
}

pub const EASES: [(Ease, &str); 6] = [(Ease::Linear, "Linear"), (Ease::In, "Ease in"), (Ease::Out, "Ease out"), (Ease::InOut, "In and out"), (Ease::Back, "Pop"), (Ease::Hold, "Hold")];

impl Ease {
    pub fn apply(self, k: f32) -> f32 {
        let k = k.clamp(0.0, 1.0);
        match self {
            Ease::Linear => k,
            Ease::In => k * k * k,
            Ease::Out => 1.0 - (1.0 - k).powi(3),
            Ease::InOut => k * k * (3.0 - 2.0 * k),
            Ease::Back => {
                let c = 1.70158;
                let x = k - 1.0;
                1.0 + (c + 1.0) * x * x * x + c * x * x
            }
            Ease::Hold => 0.0,
        }
    }
    fn id(self) -> &'static str {
        match self {
            Ease::Linear => "linear",
            Ease::In => "in",
            Ease::Out => "out",
            Ease::InOut => "inout",
            Ease::Back => "back",
            Ease::Hold => "hold",
        }
    }
    fn from_id(s: &str) -> Ease {
        EASES.iter().map(|e| e.0).find(|e| e.id() == s).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// Seconds from the title's start.
    pub t: f64,
    /// Centre, as a share of the frame (0..1 is inside; outside is off-screen).
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub opacity: f32,
    /// Turn in degrees, clockwise.
    pub rot: f32,
    pub ease: Ease,
    /// Letter colour at this keyframe (0xAARRGGBB; 0 = the layer's own),
    /// blended between keyframes.
    pub color: u32,
    /// Width and height on top of `scale` (1 = as drawn): a layer can be
    /// made wider or taller than it is, each on its own.
    pub sx: f32,
    pub sy: f32,
}

impl Default for Key {
    fn default() -> Self {
        Key { t: 0.0, x: 0.5, y: 0.5, scale: 1.0, opacity: 1.0, rot: 0.0, ease: Ease::Out, color: 0, sx: 1.0, sy: 1.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text {
        text: String,
        /// A .ttf file; empty = the interface font.
        font: String,
        /// Letter size (em) as a share of the frame height, at scale 1.
        size: f32,
        color: u32,
        /// Outline colour (0 = none) and width as a share of the letter size.
        outline: u32,
        outline_w: f32,
        /// Drop shadow: behind the letters, as if cast on a wall.
        shadow: Shadow,
        /// Inner shadow: inside the letters, cast from their edges.
        inner: Shadow,
        /// Box behind the text (0 = none; the top byte is its opacity).
        boxed: u32,
        bold: bool,
        /// 0 left, 1 centre, 2 right, 3 justified (each line but the last
        /// spread to the full width).
        align: u8,
        /// Per line: its own alignment (0 left, 1 centre, 2 right, 3 = the
        /// layer's, 4 justified) and a shift sideways in letter sizes (- left, + right).
        lines: Vec<(u8, f32)>,
        /// Selected words with their own placing (see `Span`).
        spans: Vec<Span>,
    },
    /// A box: a panel to put other layers in (or behind), with rounded
    /// corners and an outline. It can fit itself around what is placed inside it.
    Shape {
        /// Width and height as shares of the frame height, at scale 1.
        w: f32,
        h: f32,
        /// Its fill (0xAARRGGBB; 0 = none) and outline (0 = none), the
        /// outline's width as a share of the frame height.
        fill: u32,
        outline: u32,
        outline_w: f32,
        /// Corner rounding, a share of the shorter side (0 square, 0.5 round ends).
        round: f32,
        /// Sized to what is placed inside it, `pad` (a share of the frame height) all round.
        fit: bool,
        pad: f32,
        /// (Not fitting:) what is placed inside it is made smaller when it
        /// would stick out, to fit within `pad` of its edges.
        squeeze: bool,
    },
    /// A tick box: empty, crossed (not done) or ticked (done), changing at
    /// set times (a checklist of goals in a video).
    Check {
        /// Its side, a share of the frame height, at scale 1.
        size: f32,
        /// The box's fill and edge, the tick's and the cross's colours (0xAARRGGBB).
        fill: u32,
        edge: u32,
        tick: u32,
        cross: u32,
        /// From each time on (sorted): 0 empty, 1 crossed, 2 ticked. Empty before the first.
        marks: Vec<(f64, u8)>,
    },
    Picture {
        path: String,
        /// Height as a share of the frame height, at scale 1.
        size: f32,
        /// A colour laid over the picture (0xAARRGGBB, its alpha the strength; 0 = none).
        tint: u32,
        /// Mirrored left to right.
        flip: bool,
        /// Width and height can change on their own (else it keeps its shape).
        stretch: bool,
    },
}

/// A shadow on text (a drop shadow or an inner shadow). Lengths are in
/// letter sizes, so it scales with the text (preview and export match).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub on: bool,
    /// Its colour; the top byte is how strong it is.
    pub color: u32,
    /// Which way it falls, in degrees (0 = right, 90 = down).
    pub angle: f32,
    /// How far it falls.
    pub distance: f32,
    /// How much bigger than the letters the shape it is cast from is.
    pub size: f32,
    /// Softness: how far its edge fades out.
    pub fade: f32,
    /// A further nudge across (+ right) and down (+ down).
    pub dx: f32,
    pub dy: f32,
}

impl Shadow {
    /// The drop shadow as it always was (down-right, 60%, a hard edge).
    pub const DROP: Shadow = Shadow { on: false, color: 0x9900_0000, angle: 45.0, distance: 0.085, size: 0.0, fade: 0.0, dx: 0.0, dy: 0.0 };
    pub const INNER: Shadow = Shadow { on: false, color: 0xA000_0000, angle: 45.0, distance: 0.04, size: 0.0, fade: 0.04, dx: 0.0, dy: 0.0 };
    /// Soft centred halo (art-pack glow): no offset, grown + faded, ~70% white.
    pub const GLOW: Shadow = Shadow { on: true, color: 0xB3FF_FFFF, angle: 0.0, distance: 0.0, size: 0.06, fade: 0.12, dx: 0.0, dy: 0.0 };

    /// Where it falls, in pixels for letters `em` pixels big.
    pub fn offset(&self, em: f32) -> (f32, f32) {
        let a = self.angle.to_radians();
        ((a.cos() * self.distance + self.dx) * em, (a.sin() * self.distance + self.dy) * em)
    }

    /// How far it can reach past the letters, in pixels.
    pub fn reach(&self, em: f32) -> f32 {
        if !self.on {
            return 0.0;
        }
        let (x, y) = self.offset(em);
        x.abs().max(y.abs()) + (self.size + self.fade * 3.0) * em + 2.0
    }

    /// "on color angle distance size fade dx dy".
    pub fn to_text(self) -> String {
        format!("{} {:08X} {} {} {} {} {} {}", self.on as u8, self.color, self.angle, self.distance, self.size, self.fade, self.dx, self.dy)
    }

    /// Reads `to_text`; a plain "1" / "0" (older files) is `base` on or off.
    pub fn from_text(v: &str, base: Shadow) -> Shadow {
        let p: Vec<&str> = v.split_whitespace().collect();
        if p.len() < 8 {
            return Shadow { on: v.trim() == "1", ..base };
        }
        let f = |i: usize, def: f32, lo: f32, hi: f32| p[i].parse::<f32>().unwrap_or(def).clamp(lo, hi);
        Shadow {
            on: p[0] == "1",
            color: u32::from_str_radix(p[1], 16).unwrap_or(base.color),
            angle: f(2, base.angle, -360.0, 720.0).rem_euclid(360.0),
            distance: f(3, base.distance, 0.0, 2.0),
            size: f(4, base.size, 0.0, 1.0),
            fade: f(5, base.fade, 0.0, 2.0),
            dx: f(6, 0.0, -2.0, 2.0),
            dy: f(7, 0.0, -2.0, 2.0),
        }
    }
}

/// `src` grown by `r` pixels (a square brush).
fn grow(src: &[u8], bw: i32, bh: i32, r: i32) -> Vec<u8> {
    if r <= 0 {
        return src.to_vec();
    }
    let mut tmp = vec![0u8; src.len()];
    for y in 0..bh {
        for x in 0..bw {
            let mut v = 0u8;
            for d in -r..=r {
                let xx = x + d;
                if xx >= 0 && xx < bw {
                    v = v.max(src[(y * bw + xx) as usize]);
                }
            }
            tmp[(y * bw + x) as usize] = v;
        }
    }
    let mut out = vec![0u8; src.len()];
    for y in 0..bh {
        for x in 0..bw {
            let mut v = 0u8;
            for d in -r..=r {
                let yy = y + d;
                if yy >= 0 && yy < bh {
                    v = v.max(tmp[(yy * bw + x) as usize]);
                }
            }
            out[(y * bw + x) as usize] = v;
        }
    }
    out
}

/// A shadow's shape: `src` grown by its size and softened by its fade.
fn shadow_shape(src: &[u8], bw: i32, bh: i32, sh: &Shadow, em: f32) -> Vec<u8> {
    let mut g = grow(src, bw, bh, (sh.size * em).round() as i32);
    let r = sh.fade * em / 2.0;
    if r > 0.0 {
        crate::app::videofx::blur_plane(&mut g, bw as usize, bh as usize, 1, 0, 0, r);
    }
    g
}

/// `v` (bw x bh) at a point between pixels (bilinear); `outside` past the edges.
fn sample(v: &[u8], bw: i32, bh: i32, x: f32, y: f32, outside: f32) -> f32 {
    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |xx: i32, yy: i32| if xx < 0 || yy < 0 || xx >= bw || yy >= bh { outside } else { v[(yy * bw + xx) as usize] as f32 };
    let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1, y0) * fx;
    let bot = at(x0, y0 + 1) * (1.0 - fx) + at(x0 + 1, y0 + 1) * fx;
    top * (1.0 - fy) + bot * fy
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// Its label (empty: named after its words / picture).
    pub name: String,
    pub content: Content,
    /// By time; never empty. For a layer placed by another one (`anchor`),
    /// x and y are a nudge from that place (0, 0: right on it).
    pub keys: Vec<Key>,
    /// Its own number in the design (what anchors point to; 0 = not given yet).
    pub id: u32,
    /// Placed by another layer (inside it or against it) instead of on the frame.
    pub anchor: Option<Anchor>,
    /// Turned off: not drawn anywhere (nor what is placed by it).
    pub hidden: bool,
    /// Can't be picked or dragged on the stage.
    pub locked: bool,
}

/// Where a layer sits by another one (its parent), the way interface
/// toolkits place things: at one of nine points inside it, or outside it
/// against one side, with a gap. It follows the parent wherever it goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    /// The parent (its `id`).
    pub to: u32,
    /// 0 top left, 1 top, 2 top right, 3 left, 4 centre, 5 right, 6 bottom left, 7 bottom, 8 bottom right.
    pub point: u8,
    /// Outside the parent: above it (top row), below it (bottom row) or beside
    /// it (left / right), lined up with its edge or middle that way.
    pub outside: bool,
    /// Room between them (inside: from the edges), a share of the frame height.
    pub gap: f32,
}

/// The nine points' names, in `Anchor::point` order.
pub const POINT_NAMES: [&str; 9] = ["Top left", "Top", "Top right", "Left", "Centre", "Right", "Bottom left", "Bottom", "Bottom right"];

/// Where a `cw` x `ch` box goes by parent box `p` (x, y, w, h) with `a`
/// (`gap` already in pixels): its top-left corner.
pub fn anchor_place(p: [f32; 4], cw: f32, ch: f32, point: u8, outside: bool, gap: f32) -> (f32, f32) {
    let (col, row) = ((point % 3) as i32, (point / 3).min(2) as i32);
    let [px, py, pw, ph] = p;
    // Lined up inside along an axis: an edge (with the gap) or the middle.
    let inside = |k: i32, a: f32, len: f32, own: f32, gap: f32| match k {
        0 => a + gap,
        2 => a + len - own - gap,
        _ => a + (len - own) / 2.0,
    };
    if !outside || point == 4 {
        return (inside(col, px, pw, cw, gap), inside(row, py, ph, ch, gap));
    }
    match (col, row) {
        // Above / below: flush with the parent's left edge, middle or right edge.
        (_, 0) => (inside(col, px, pw, cw, 0.0), py - gap - ch),
        (_, 2) => (inside(col, px, pw, cw, 0.0), py + ph + gap),
        // Beside, in the middle.
        (0, _) => (px - gap - cw, inside(1, py, ph, ch, 0.0)),
        _ => (px + pw + gap, inside(1, py, ph, ch, 0.0)),
    }
}

/// Where an anchor holds a layer, for drawing it: the point on the parent box
/// `p` it hangs from, the layer's box where the anchor alone puts it (with the
/// gap, before its keyframes nudge it), and the layer's own point there that
/// meets the parent's (inside: the same point, the gap apart; outside: the
/// facing edge). Boxes are (x, y, w, h); the layer's size is `c`'s.
pub fn anchor_guide(p: [f32; 4], c: [f32; 4], a: &Anchor, gap: f32) -> ((f32, f32), [f32; 4], (f32, f32)) {
    let (tx, ty) = anchor_place(p, c[2], c[3], a.point, a.outside, gap);
    let rest = [tx, ty, c[2], c[3]];
    let (col, row) = ((a.point % 3) as f32, (a.point / 3).min(2) as f32);
    let at = |b: [f32; 4], col: f32, row: f32| (b[0] + b[2] * col / 2.0, b[1] + b[3] * row / 2.0);
    let spot = at(p, col, row);
    let own = if !a.outside || a.point == 4 {
        at(rest, col, row)
    } else if row != 1.0 {
        at(rest, col, 2.0 - row) // above: its bottom edge; below: its top
    } else {
        at(rest, 2.0 - col, 1.0) // beside: its facing side
    };
    (spot, rest, own)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Design {
    pub name: String,
    pub layers: Vec<Layer>,
    /// Length when placed (seconds).
    pub len: f64,
    /// Credits roll: the first text layer scrolls up through the frame at this
    /// many frame heights a second, and the length follows its line count
    /// (0 = off).
    pub roll: f32,
    /// Sounds at chosen moments (seconds from the title's start).
    pub sounds: Vec<TitleSound>,
    /// The category a custom title is listed under (Titles > Custom); empty
    /// for built-in ones. A category exists while a title is in it.
    pub category: String,
}

/// A sound in a title: a file in the sounds folder, at `t` seconds, at `db`.
#[derive(Clone, Debug, PartialEq)]
pub struct TitleSound {
    pub t: f64,
    pub name: String,
    pub db: f32,
}

impl Layer {
    pub fn text(name: &str, text: &str, size: f32, color: u32) -> Layer {
        Layer {
            name: name.to_string(),
            content: Content::Text { text: text.to_string(), font: String::new(), size, color, outline: 0, outline_w: 0.08, shadow: Shadow::DROP, inner: Shadow::INNER, boxed: 0, bold: false, align: 1, lines: Vec::new(), spans: Vec::new() },
            keys: vec![Key::default()],
            id: 0,
            anchor: None,
            hidden: false,
            locked: false,
        }
    }

    /// A box layer (a panel), `w` x `h` frame heights.
    /// A tick box `size` (a share of the frame height) square, empty.
    pub fn check(name: &str, size: f32) -> Layer {
        let mut l = Layer::text(name, "", 0.1, 0);
        l.content = Content::Check { size, fill: 0x9010_1418, edge: 0xFFFF_FFFF, tick: 0xFF39_E66A, cross: 0xFFFF_4A4A, marks: Vec::new() };
        l
    }

    pub fn shape(name: &str, w: f32, h: f32, fill: u32) -> Layer {
        let mut l = Layer::text(name, "", 0.1, 0);
        l.content = Content::Shape { w, h, fill, outline: 0, outline_w: 0.004, round: 0.15, fit: false, pad: 0.02, squeeze: false };
        l
    }

    /// What it is called in lists: its label, else its words or picture.
    /// The name typed for it (empty: none, or the automatic names older
    /// versions gave: "Text", "Picture", "Box").
    pub fn own_name(&self) -> &str {
        let generic = matches!((self.name.trim(), &self.content), ("Text", Content::Text { .. }) | ("Picture", Content::Picture { .. }) | ("Box", Content::Shape { .. }) | ("Tick box", Content::Check { .. }));
        if generic {
            ""
        } else {
            &self.name
        }
    }

    pub fn label(&self) -> String {
        if !self.own_name().is_empty() {
            return self.name.clone();
        }
        match &self.content {
            Content::Text { text, .. } => {
                let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                if first.is_empty() { "Text".into() } else { first.to_string() }
            }
            Content::Picture { path, .. } => file_name(path),
            Content::Shape { .. } => "Box".into(),
            Content::Check { .. } => "Tick box".into(),
        }
    }

    /// The layer's place, scale and opacity at `t` (keyframes eased in between).
    pub fn state(&self, t: f64) -> Key {
        let k = &self.keys;
        if k.is_empty() {
            return Key::default();
        }
        let i = k.partition_point(|x| x.t <= t);
        if i == 0 {
            return Key { t, ..k[0] };
        }
        if i >= k.len() {
            return Key { t, ..k[k.len() - 1] };
        }
        let (a, b) = (k[i - 1], k[i]);
        let f = a.ease.apply(((t - a.t) / (b.t - a.t).max(1e-6)) as f32);
        let l = |p: f32, q: f32| p + (q - p) * f;
        Key { t, x: l(a.x, b.x), y: l(a.y, b.y), scale: l(a.scale, b.scale), opacity: l(a.opacity, b.opacity).clamp(0.0, 1.0), rot: l(a.rot, b.rot), ease: a.ease, color: mix_color(a.color, b.color, self.base_color(), f), sx: l(a.sx, b.sx), sy: l(a.sy, b.sy) }
    }

    /// The layer's own letter colour (text), else white.
    pub fn base_color(&self) -> u32 {
        match &self.content {
            Content::Text { color, .. } => *color,
            _ => 0xFFFF_FFFF,
        }
    }

    /// Index of a keyframe within half a frame (1/120 s) of `t`.
    pub fn key_at(&self, t: f64) -> Option<usize> {
        self.keys.iter().position(|k| (k.t - t).abs() < 1.0 / 120.0)
    }

    /// Puts `k` in at its time (replacing one there).
    pub fn set_key(&mut self, k: Key) {
        match self.key_at(k.t) {
            Some(i) => self.keys[i] = k,
            None => {
                self.keys.push(k);
                self.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Rendering

thread_local! {
    static FONTS: std::cell::RefCell<HashMap<String, Option<Arc<ttf::Font>>>> = Default::default();
    static GLYPHS: std::cell::RefCell<HashMap<(String, char, u32, bool), Arc<ttf::Bitmap>>> = Default::default();
    static PICTURES: std::cell::RefCell<HashMap<String, Option<Arc<crate::media::png::Png>>>> = Default::default();
}

fn font(path: &str) -> Option<Arc<ttf::Font>> {
    FONTS.with(|m| {
        m.borrow_mut()
            .entry(path.to_string())
            .or_insert_with(|| if path.is_empty() { ttf::system_font() } else { std::fs::read(path).ok().and_then(ttf::Font::parse) }.or_else(ttf::system_font).map(Arc::new))
            .clone()
    })
}

fn glyph(path: &str, f: &ttf::Font, c: char, px: f32, bold: bool) -> Arc<ttf::Bitmap> {
    let q = (px * 4.0).round() as u32;
    GLYPHS.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 4000 {
            m.clear();
        }
        m.entry((path.to_string(), c, q, bold)).or_insert_with(|| Arc::new(f.render(c, q as f32 / 4.0, if bold { 0.04 } else { 0.0 }))).clone()
    })
}

pub fn picture(path: &str) -> Option<Arc<crate::media::png::Png>> {
    PICTURES.with(|m| {
        m.borrow_mut()
            .entry(path.to_string())
            .or_insert_with(|| {
                let d = std::fs::read(path).ok()?;
                // PNG (with transparency) or JPEG.
                crate::media::png::decode(&d).ok().or_else(|| crate::media::jpeg::decode(&d).ok().map(|j| crate::media::png::Png { w: j.w, h: j.h, px: j.px })).map(Arc::new)
            })
            .clone()
    })
}

/// A rendered layer: straight-alpha 0xAARRGGBB pixels in a box at (x, y) of the frame.
pub struct Patch {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

/// Every layer of `d` at time `t` drawn for a w x h frame, bottom first.
pub fn render(d: &Design, t: f64, w: i32, h: i32) -> Vec<Patch> {
    render_all(d, t, w, h).into_iter().flatten().map(|(p, _)| p).collect()
}

/// A layer drawn: its pixels, and its own box in the frame (x, y, w, h: the
/// letters, picture or box, without the room kept for shadows and outlines).
pub type Placed = (Patch, [f32; 4]);

/// Every layer of `d` at `t` for a w x h frame (by layer, None: not shown),
/// each placed by its parent when it has one: parents first, boxes that fit
/// what is inside them sized to it. Hidden layers and fully faded ones are
/// None (and what is placed by them too); a parent's fade carries to its children.
pub fn render_all(d: &Design, t: f64, w: i32, h: i32) -> Vec<Option<Placed>> {
    render_all_scaled(d, t, w, h).0
}

/// `render_all`, and how much each layer was made smaller to fit a squeezing
/// box (1: not at all; its anchor gap and nudges are that much smaller too).
pub fn render_all_scaled(d: &Design, t: f64, w: i32, h: i32) -> (Vec<Option<Placed>>, Vec<f32>) {
    let n = d.layers.len();
    let par = d.parents();
    let order = d.order(&par);
    let st: Vec<Key> = d.layers.iter().map(|l| l.state(t)).collect();
    let mut op = vec![1.0f32; n];
    let mut hid = vec![false; n];
    for &i in &order {
        let (po, ph) = par[i].map_or((1.0, false), |p| (op[p], hid[p]));
        op[i] = st[i].opacity * po;
        hid[i] = d.layers[i].hidden || ph;
    }
    // Boxes that squeeze what is in them: laid out, then again with what
    // sticks out made smaller (a box inside another settles in a few goes).
    let mut ks = vec![1.0f32; n];
    let squeezers: Vec<usize> = order.iter().copied().filter(|&i| !hid[i] && matches!(d.layers[i].content, Content::Shape { fit: false, squeeze: true, .. })).collect();
    for _ in 0..3 {
        let mut out = lay_out(d, &par, &order, &st, &op, &hid, &ks, w, h);
        let mut again = false;
        for &i in &squeezers {
            let (Some((_, c)), Content::Shape { pad, .. }) = (&out[i], &d.layers[i].content) else { continue };
            let pad = pad * h as f32 * ks[i];
            let Some(u) = union_within(d, &par, &out, i) else { continue };
            let k = ((c[2] - 2.0 * pad).max(1.0) / u[2].max(1.0)).min((c[3] - 2.0 * pad).max(1.0) / u[3].max(1.0));
            if k < 0.995 {
                for j in (0..n).filter(|&j| d.is_within(j, i, &par)) {
                    ks[j] *= k;
                }
                again = true;
            }
        }
        if !again {
            for i in 0..n {
                if hid[i] || op[i] <= 0.003 {
                    out[i] = None;
                }
            }
            return (out, ks);
        }
    }
    let mut out = lay_out(d, &par, &order, &st, &op, &hid, &ks, w, h);
    for i in 0..n {
        if hid[i] || op[i] <= 0.003 {
            out[i] = None;
        }
    }
    (out, ks)
}

/// The box round the cores of everything placed in layer `i` (x, y, w, h).
fn union_within(d: &Design, par: &[Option<usize>], out: &[Option<Placed>], i: usize) -> Option<[f32; 4]> {
    let mut u: Option<[f32; 4]> = None;
    for j in (0..out.len()).filter(|&j| j != i && d.is_within(j, i, par)) {
        if let Some((_, c)) = &out[j] {
            u = Some(u.map_or(*c, |u| {
                let (x0, y0) = (u[0].min(c[0]), u[1].min(c[1]));
                [x0, y0, (u[0] + u[2]).max(c[0] + c[2]) - x0, (u[1] + u[3]).max(c[1] + c[3]) - y0]
            }));
        }
    }
    u
}

/// Every layer drawn and placed, each `ks` times its size (squeezed into a box).
#[allow(clippy::too_many_arguments)]
fn lay_out(d: &Design, par: &[Option<usize>], order: &[usize], st: &[Key], op: &[f32], hid: &[bool], ks: &[f32], w: i32, h: i32) -> Vec<Option<Placed>> {
    let n = d.layers.len();
    let fh = h as f32;
    // Drawn even when faded out (kept nearly clear): children need its box.
    let draw = |i: usize, size: Option<(f32, f32)>| {
        let mut k = st[i];
        k.opacity = op[i].max(0.004);
        k.scale *= ks[i];
        render_placed(&d.layers[i], k, w, h, size)
    };
    let fit_pad = |i: usize| match d.layers[i].content {
        Content::Shape { fit: true, pad, .. } => Some(pad * fh * ks[i]),
        _ => None,
    };
    let mut out: Vec<Option<Placed>> = (0..n).map(|i| if hid[i] || fit_pad(i).is_some() { None } else { draw(i, None) }).collect();
    let fits: Vec<usize> = order.iter().copied().filter(|&i| !hid[i] && fit_pad(i).is_some()).collect();
    let mut size: Vec<(f32, f32)> = (0..n).map(|i| fit_pad(i).map_or((0.0, 0.0), |p| (2.0 * p, 2.0 * p))).collect();
    // A box that fits around what is inside it: its place can depend on its
    // size and its children's on its place, so a few rounds settle it.
    for round in 0..if fits.is_empty() { 1 } else { 4 } {
        for &i in &fits {
            out[i] = draw(i, Some(size[i]));
        }
        place_children(d, par, order, st, ks, &mut out, w, h);
        if round == 3 {
            break;
        }
        for &i in &fits {
            let pad = fit_pad(i).unwrap_or(0.0);
            let u = union_within(d, par, &out, i);
            size[i] = u.map_or((2.0 * pad, 2.0 * pad), |u| (u[2] + 2.0 * pad, u[3] + 2.0 * pad));
        }
    }
    out
}

/// Moves each layer placed by a parent to its place (parents first).
#[allow(clippy::too_many_arguments)]
fn place_children(d: &Design, par: &[Option<usize>], order: &[usize], st: &[Key], ks: &[f32], out: &mut [Option<Placed>], w: i32, h: i32) {
    let (fw, fh) = (w as f32, h as f32);
    for &i in order {
        let (Some(p), Some(a)) = (par[i], d.layers[i].anchor) else { continue };
        let Some(pc) = out[p].as_ref().map(|x| x.1) else { continue };
        let Some((patch, c)) = out[i].as_mut() else { continue };
        let (tx, ty) = anchor_place(pc, c[2], c[3], a.point, a.outside, a.gap * fh * ks[i]);
        // Its keyframes nudge it from there.
        let (dx, dy) = ((tx + st[i].x * fw * ks[i] - c[0]).round(), (ty + st[i].y * fh * ks[i] - c[1]).round());
        patch.x += dx as i32;
        patch.y += dy as i32;
        c[0] += dx;
        c[1] += dy;
    }
}

/// What Shorts, Reels and TikTok draw over a vertical video (the name and text
/// at the bottom, the buttons at the right, the tabs at the top), as shares of
/// the frame: left, top, right, bottom. Nothing to read belongs under it.
pub const SOCIAL_EDGES: [f32; 4] = [60.0 / 1080.0, 250.0 / 1920.0, 180.0 / 1080.0, 480.0 / 1920.0];

/// A frame as tall as phone videos are (9:16, or near it).
pub fn is_vertical(w: usize, h: usize) -> bool {
    h * 2 >= w * 3
}

/// Where text stays readable in a w x h frame: (left, top, right, bottom).
pub fn text_area(w: usize, h: usize) -> (f32, f32, f32, f32) {
    let e = if is_vertical(w, h) { SOCIAL_EDGES } else { [0.05; 4] };
    let (w, h) = (w as f32, h as f32);
    (w * e[0], h * e[1], w * (1.0 - e[2]), h * (1.0 - e[3]))
}

/// How a layer made for one frame shape is drawn in another.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LayerFit {
    /// Fills the frame (a full-frame picture): its middle shows.
    Cover,
    /// A bar from side to side: `scale` of the size, moved down by `dy` frame heights.
    Bar { scale: f32, dy: f32 },
    /// `scale` of the size, moved by (dx, dy) frame widths / heights.
    Group { scale: f32, dx: f32, dy: f32 },
}

/// A title made for a `seq`-shaped frame placed in an `out`-shaped one (a
/// widescreen title in a vertical Social): layers that touch stay together,
/// shrink only as far as needed and move inside the part that stays readable.
/// Found once per title, so its own movement (flying in, rolling) stays.
pub struct TitleFit {
    layers: Vec<LayerFit>,
    /// Layers with many keyframes (following a subject) are placed afresh at each time.
    moving: bool,
    aspect: f32,
}

impl TitleFit {
    /// None: the shapes are the same, nothing to fit.
    pub fn new(d: &Design, len: f64, seq: (usize, usize), out: (usize, usize)) -> Option<TitleFit> {
        let aspect = seq.0.max(1) as f32 / seq.1.max(1) as f32;
        let oa = out.0.max(1) as f32 / out.1.max(1) as f32;
        if (aspect / oa - 1.0).abs() < 0.02 {
            return None;
        }
        let times: Vec<f64> = [0.5, 0.4, 0.6, 0.3, 0.7, 0.2, 0.8, 0.1, 0.9].iter().map(|k| k * len).collect();
        let moving = d.layers.iter().any(|l| l.keys.len() > 8);
        Some(TitleFit { layers: fit_layers(d, &times, aspect, out), moving, aspect })
    }

    /// Every layer of `d` at `t`, for a w x h frame of `out`'s shape, bottom first.
    pub fn render(&self, d: &Design, t: f64, w: i32, h: i32) -> Vec<Patch> {
        let fresh;
        let fits = if self.moving {
            fresh = fit_layers(d, &[t], self.aspect, (w.max(1) as usize, h.max(1) as usize));
            &fresh
        } else {
            &self.layers
        };
        let (fw, fh) = (w as f32, h as f32);
        // Drawn at each size the fits ask for (layers placed by others with them).
        let mut drawn: Vec<(f32, Vec<Option<Placed>>)> = Vec::new();
        fits.iter()
            .enumerate()
            .filter_map(|(i, fit)| {
                let k = match *fit {
                    // (As big as covers the frame.)
                    LayerFit::Cover => (fw / (fh * self.aspect)).max(1.0),
                    LayerFit::Bar { scale, .. } | LayerFit::Group { scale, .. } => scale,
                };
                let (vw, vh) = (fh * self.aspect * k, fh * k);
                let at = match drawn.iter().position(|(dk, _)| (dk - k).abs() < 1e-4) {
                    Some(j) => j,
                    None => {
                        drawn.push((k, render_all(d, t, vw.round() as i32, vh.round() as i32)));
                        drawn.len() - 1
                    }
                };
                let mut p = drawn[at].1.get_mut(i)?.take()?.0;
                let (dx, dy) = match *fit {
                    LayerFit::Cover => ((fw - vw) / 2.0, (fh - vh) / 2.0),
                    LayerFit::Bar { dy, .. } => {
                        if (p.w as f32) < fw {
                            p = stretch_patch(&p, fw / p.w.max(1) as f32, 1.0)?;
                        }
                        ((fw - vw) / 2.0, dy * fh)
                    }
                    LayerFit::Group { dx, dy, .. } => (dx * fw, dy * fh),
                };
                p.x += dx.round() as i32;
                p.y += dy.round() as i32;
                Some(p)
            })
            .collect()
    }
}

/// How each layer goes into an `out`-shaped frame, going by where it is at
/// the first of `times` it is in view.
fn fit_layers(d: &Design, times: &[f64], aspect: f32, out: (usize, usize)) -> Vec<LayerFit> {
    // Measured small: 360 high.
    let fh = 360.0f32;
    let fw = fh * out.0 as f32 / out.1 as f32;
    let (vw, vh) = (fh * aspect, fh);
    // Each layer's box (left, top, right, bottom) where it rests.
    let all: Vec<Vec<Option<Placed>>> = times.iter().map(|&t| render_all(d, t, vw as i32, vh as i32)).collect();
    let boxes: Vec<Option<[f32; 4]>> = d
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let mut got: Option<[f32; 4]> = None;
            for (ti, &t) in times.iter().enumerate() {
                if l.state(t).opacity < 0.05 {
                    continue;
                }
                let Some((p, _)) = &all[ti][i] else { continue };
                // (A pixel spare: measured small, edges round.)
                let (hw, hh) = (p.w as f32 / 2.0 + 1.0, p.h as f32 / 2.0 + 1.0);
                let (cx, cy) = (p.x as f32 + p.w as f32 / 2.0, p.y as f32 + p.h as f32 / 2.0);
                if !(0.0..=vw).contains(&cx) || !(0.0..=vh).contains(&cy) {
                    continue;
                }
                got = Some(match got {
                    None => [cx - hw, cy - hh, cx + hw, cy + hh],
                    // (Growing as it shows: room for its biggest.)
                    Some(b) => {
                        let (bx, by) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
                        let (hw, hh) = (hw.max((b[2] - b[0]) / 2.0), hh.max((b[3] - b[1]) / 2.0));
                        [bx - hw, by - hh, bx + hw, by + hh]
                    }
                });
            }
            got
        })
        .collect();
    let wide = |b: &[f32; 4]| b[2] - b[0] >= vw * 0.9;
    let full = |b: &[f32; 4]| wide(b) && b[3] - b[1] >= vh * 0.9;
    let picture = |i: usize| matches!(d.layers[i].content, Content::Picture { .. });
    // Layers that touch (or nearly) form a group.
    let n = boxes.len();
    let mut group: Vec<usize> = (0..n).collect();
    let near = vh * 0.03;
    for i in 0..n {
        for j in 0..i {
            let (Some(a), Some(b)) = (&boxes[i], &boxes[j]) else { continue };
            if (picture(i) && full(a)) || (picture(j) && full(b)) {
                continue;
            }
            if a[0] < b[2] + near && b[0] < a[2] + near && a[1] < b[3] + near && b[1] < a[3] + near {
                let (from, to) = (group[i], group[j]);
                for g in group.iter_mut().filter(|g| **g == from) {
                    *g = to;
                }
            }
        }
    }
    // A layer placed by another goes with it.
    let par = d.parents();
    for i in 0..n {
        let mut root = i;
        while let Some(p) = par[root] {
            root = p;
            if d.depth(root, &par) == 0 {
                break;
            }
        }
        if group[i] != group[root] {
            let (from, to) = (group[i], group[root]);
            for g in group.iter_mut().filter(|g| **g == from) {
                *g = to;
            }
        }
    }
    let (x0, y0, x1, y1) = text_area(out.0, out.1);
    let k = fh / out.1 as f32;
    let (x0, y0, x1, y1) = (x0 * k, y0 * k, x1 * k, y1 * k);
    let inside = |v: f32, half: f32, a: f32, b: f32| if half * 2.0 >= b - a { (a + b) / 2.0 } else { v.clamp(a + half, b - half) };
    (0..n)
        .map(|i| {
            let Some(own) = &boxes[i] else { return LayerFit::Group { scale: 1.0, dx: (fw - vw) / 2.0 / fw, dy: 0.0 } };
            if picture(i) && full(own) {
                return LayerFit::Cover;
            }
            let bar = picture(i) && wide(own);
            // The group's box, without the bars that go from side to side.
            let mut g: Option<[f32; 4]> = None;
            for j in (0..n).filter(|&j| group[j] == group[i]) {
                let Some(b) = &boxes[j] else { continue };
                if picture(j) && wide(b) {
                    continue;
                }
                g = Some(g.map_or(*b, |g| [g[0].min(b[0]), g[1].min(b[1]), g[2].max(b[2]), g[3].max(b[3])]));
            }
            let alone = g.is_none();
            let g = g.unwrap_or(*own);
            let (gw, gh) = ((g[2] - g[0]).max(1.0), (g[3] - g[1]).max(1.0));
            let (cx, cy) = ((g[0] + g[2]) / 2.0, (g[1] + g[3]) / 2.0);
            // (A roll taller than the picture keeps rolling: only its width is fitted.)
            let tall = gh > vh;
            let mut scale = if alone { 1.0 } else { ((x1 - x0) / gw).min(1.0) };
            if !tall {
                scale = scale.min((y1 - y0) / gh);
            }
            let tx = inside(x0 + cx / vw * (x1 - x0), gw * scale / 2.0, x0, x1);
            let ty = if tall { cy } else { inside(cy, gh * scale / 2.0, y0, y1) };
            let dy = (ty - cy * scale) / fh;
            if bar {
                LayerFit::Bar { scale, dy }
            } else {
                LayerFit::Group { scale, dx: (tx - cx * scale) / fw, dy }
            }
        })
        .collect()
}

fn over(dst: &mut u32, col: u32, a: f32) {
    if a <= 0.0 {
        return;
    }
    let da = (*dst >> 24) as f32 / 255.0;
    let oa = a + da * (1.0 - a);
    if oa <= 0.0 {
        return;
    }
    let ch = |sh: u32| -> u32 {
        let s = ((col >> sh) & 255) as f32;
        let d = ((*dst >> sh) & 255) as f32;
        ((s * a + d * da * (1.0 - a)) / oa).round().clamp(0.0, 255.0) as u32
    };
    *dst = ((oa * 255.0).round() as u32) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0);
}

pub fn render_layer(l: &Layer, t: f64, w: i32, h: i32) -> Option<Patch> {
    render_placed(l, l.state(t), w, h, None).map(|x| x.0)
}

/// One layer drawn in state `st` where its keyframes put it (a box of
/// `size` pixels when given), with its own box in the frame.
fn render_placed(l: &Layer, st: Key, w: i32, h: i32, size: Option<(f32, f32)>) -> Option<Placed> {
    let (mut p, c) = render_upright(l, st, w, h, size)?;
    let mut core = [p.x as f32 + c[0], p.y as f32 + c[1], c[2], c[3]];
    if (st.sx - 1.0).abs() > 0.002 || (st.sy - 1.0).abs() > 0.002 {
        let (cx, cy) = (p.x as f32 + p.w as f32 / 2.0, p.y as f32 + p.h as f32 / 2.0);
        p = stretch_patch(&p, st.sx, st.sy)?;
        core = [cx + (core[0] - cx) * st.sx, cy + (core[1] - cy) * st.sy, core[2] * st.sx, core[3] * st.sy];
    }
    let r = st.rot.rem_euclid(360.0);
    if r.min(360.0 - r) < 0.05 {
        return Some((p, core));
    }
    let p = rotate_patch(&p, st.rot);
    let core = [p.x as f32, p.y as f32, p.w as f32, p.h as f32];
    Some((p, core))
}

/// A tick box's mark at `t` (0 empty, 1 crossed, 2 ticked) and how long it
/// has shown (seconds; long ago before the first change).
pub fn mark_at(marks: &[(f64, u8)], t: f64) -> (u8, f64) {
    match marks.iter().rev().find(|m| m.0 <= t + 1e-9) {
        Some(&(at, m)) => (m, t - at),
        None => (0, 1e9),
    }
}

/// A tick box `side` pixels square: a rounded box (fill, edge) and its mark
/// (`ink`), which pops in over a fifth of a second after it changes.
fn check_pixels(side: i32, fill: u32, edge: u32, ink: u32, mark: u8, since: f64, op: f32) -> Vec<u32> {
    let s = side as f32;
    let ew = (s * 0.09).max(1.0);
    let mut px = shape_pixels(side, side, fill, edge, ew, 0.22, op);
    if mark == 0 {
        return px;
    }
    // Popping in: from small and faint to a touch past full size, then settling.
    let p = (since / 0.2).clamp(0.0, 1.0) as f32;
    // (Ease out with a little overshoot: 0 at the start, about 1.1 past the
    // middle, 1 at the end.)
    let back = 1.0 + 2.70158 * (p - 1.0).powi(3) + 1.70158 * (p - 1.0).powi(2);
    let grow = 0.3 + 0.7 * back;
    let fade = (p * 2.5).min(1.0);
    let c = s / 2.0;
    let at = |u: f32, v: f32| (c + (u - 0.5) * s * grow, c + (v - 0.5) * s * grow);
    let segs: Vec<((f32, f32), (f32, f32))> = if mark == 2 {
        vec![(at(0.24, 0.53), at(0.43, 0.72)), (at(0.43, 0.72), at(0.78, 0.30))]
    } else {
        vec![(at(0.29, 0.29), at(0.71, 0.71)), (at(0.71, 0.29), at(0.29, 0.71))]
    };
    let half = s * 0.065 * grow;
    for y in 0..side {
        for x in 0..side {
            let q = (x as f32 + 0.5, y as f32 + 0.5);
            let d = segs.iter().map(|&(a, b)| seg_dist(q, a, b)).fold(f32::MAX, f32::min) - half;
            let a = cover(d);
            if a > 0.0 {
                over(&mut px[(y * side + x) as usize], ink | 0xFF00_0000, a * (ink >> 24) as f32 / 255.0 * op * fade);
            }
        }
    }
    px
}

/// Distance from `p` to the segment `a`-`b`.
fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = (dx * dx + dy * dy).max(1e-6);
    let k = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0);
    let (ex, ey) = (p.0 - a.0 - k * dx, p.1 - a.1 - k * dy);
    (ex * ex + ey * ey).sqrt()
}

/// Coverage of a pixel at distance `d` from an edge (inside negative).
fn cover(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

/// A rounded box `bw` x `bh` (whole pixels): its fill and outline, smooth edges.
fn shape_pixels(bw: i32, bh: i32, fill: u32, outline: u32, ow: f32, round: f32, op: f32) -> Vec<u32> {
    let (hw, hh) = (bw as f32 / 2.0, bh as f32 / 2.0);
    let rad = round.clamp(0.0, 0.5) * 2.0 * hw.min(hh);
    let mut px = vec![0u32; (bw * bh).max(0) as usize];
    for y in 0..bh {
        for x in 0..bw {
            // Distance to the rounded box's edge.
            let (qx, qy) = ((x as f32 + 0.5 - hw).abs() - (hw - rad), (y as f32 + 0.5 - hh).abs() - (hh - rad));
            let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - rad;
            let o = &mut px[(y * bw + x) as usize];
            let (inner, all) = if outline != 0 && ow > 0.0 { (cover(d + ow), cover(d)) } else { (cover(d), cover(d)) };
            if fill != 0 && inner > 0.0 {
                over(o, fill | 0xFF00_0000, inner * (fill >> 24) as f32 / 255.0 * op);
            }
            if outline != 0 && all - inner > 0.0 {
                over(o, outline | 0xFF00_0000, (all - inner) * (outline >> 24) as f32 / 255.0 * op);
            }
        }
    }
    px
}

/// A keyframe colour between `a` and `b` (0 = the layer's `base`) at `f` (0..1).
fn mix_color(a: u32, b: u32, base: u32, f: f32) -> u32 {
    if a == 0 && b == 0 {
        return 0;
    }
    let (a, b) = (if a == 0 { base } else { a }, if b == 0 { base } else { b });
    let ch = |sh: u32| {
        let (x, y) = (((a >> sh) & 255) as f32, ((b >> sh) & 255) as f32);
        ((x + (y - x) * f.clamp(0.0, 1.0)).round() as u32) << sh
    };
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// `p` made `sx` times as wide and `sy` times as tall about its centre (smooth).
pub fn stretch_patch(p: &Patch, sx: f32, sy: f32) -> Option<Patch> {
    let (sx, sy) = (sx.clamp(0.02, 50.0), sy.clamp(0.02, 50.0));
    let (nw, nh) = (((p.w as f32 * sx).round() as i32).max(1), ((p.h as f32 * sy).round() as i32).max(1));
    if nw as i64 * nh as i64 > 40_000_000 {
        return None;
    }
    let get = |x: i32, y: i32| -> [f32; 4] {
        let (x, y) = (x.clamp(0, p.w - 1), y.clamp(0, p.h - 1));
        let c = p.px[(y * p.w + x) as usize];
        let a = (c >> 24) as f32 / 255.0;
        [a, ((c >> 16) & 255) as f32 * a, ((c >> 8) & 255) as f32 * a, (c & 255) as f32 * a]
    };
    let mut px = vec![0u32; (nw * nh) as usize];
    for y in 0..nh {
        let fy = (y as f32 + 0.5) / sy - 0.5;
        let y0 = fy.floor() as i32;
        let ty = fy - y0 as f32;
        for x in 0..nw {
            let fx = (x as f32 + 0.5) / sx - 0.5;
            let x0 = fx.floor() as i32;
            let tx = fx - x0 as f32;
            let (a, b, c, d) = (get(x0, y0), get(x0 + 1, y0), get(x0, y0 + 1), get(x0 + 1, y0 + 1));
            let mut o = [0f32; 4];
            for i in 0..4 {
                o[i] = (a[i] * (1.0 - tx) + b[i] * tx) * (1.0 - ty) + (c[i] * (1.0 - tx) + d[i] * tx) * ty;
            }
            if o[0] <= 0.002 {
                continue;
            }
            let ch = |v: f32| (v / o[0]).round().clamp(0.0, 255.0) as u32;
            px[(y * nw + x) as usize] = ((o[0] * 255.0).round() as u32) << 24 | ch(o[1]) << 16 | ch(o[2]) << 8 | ch(o[3]);
        }
    }
    let (cx, cy) = (p.x as f32 + p.w as f32 / 2.0, p.y as f32 + p.h as f32 / 2.0);
    Some(Patch { x: (cx - nw as f32 / 2.0).round() as i32, y: (cy - nh as f32 / 2.0).round() as i32, w: nw, h: nh, px })
}

/// `p` turned `deg` degrees clockwise about its centre (smooth edges).
pub fn rotate_patch(p: &Patch, deg: f32) -> Patch {
    let (sn, cs) = deg.to_radians().sin_cos();
    let (hw, hh) = (p.w as f32 / 2.0, p.h as f32 / 2.0);
    // The box that holds every turned corner.
    let ext_w = hw * cs.abs() + hh * sn.abs();
    let ext_h = hw * sn.abs() + hh * cs.abs();
    let (nw, nh) = ((ext_w * 2.0).ceil() as i32 + 2, (ext_h * 2.0).ceil() as i32 + 2);
    let (ncx, ncy) = (nw as f32 / 2.0, nh as f32 / 2.0);
    // Premultiplied samples, so transparent pixels don't darken the edges.
    let get = |x: i32, y: i32| -> [f32; 4] {
        if x < 0 || y < 0 || x >= p.w || y >= p.h {
            return [0.0; 4];
        }
        let c = p.px[(y * p.w + x) as usize];
        let a = (c >> 24) as f32 / 255.0;
        [a, ((c >> 16) & 255) as f32 * a, ((c >> 8) & 255) as f32 * a, (c & 255) as f32 * a]
    };
    let mut px = vec![0u32; (nw * nh).max(0) as usize];
    for y in 0..nh {
        for x in 0..nw {
            // Back into the upright patch (inverse turn).
            let (dx, dy) = (x as f32 + 0.5 - ncx, y as f32 + 0.5 - ncy);
            let sx = dx * cs + dy * sn + hw - 0.5;
            let sy = -dx * sn + dy * cs + hh - 0.5;
            if sx < -1.0 || sy < -1.0 || sx > p.w as f32 || sy > p.h as f32 {
                continue;
            }
            let (x0, y0) = (sx.floor() as i32, sy.floor() as i32);
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            let (a, b, c, d) = (get(x0, y0), get(x0 + 1, y0), get(x0, y0 + 1), get(x0 + 1, y0 + 1));
            let mut o = [0f32; 4];
            for i in 0..4 {
                o[i] = (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy;
            }
            if o[0] <= 0.002 {
                continue;
            }
            let ch = |v: f32| (v / o[0]).round().clamp(0.0, 255.0) as u32;
            px[(y * nw + x) as usize] = ((o[0] * 255.0).round() as u32) << 24 | ch(o[1]) << 16 | ch(o[2]) << 8 | ch(o[3]);
        }
    }
    let (cx, cy) = (p.x as f32 + hw, p.y as f32 + hh);
    Patch { x: (cx - ncx).round() as i32, y: (cy - ncy).round() as i32, w: nw, h: nh, px }
}

/// A layer upright and unstretched, centred where its keyframe puts it, and
/// its own box within the patch (x, y, w, h).
fn render_upright(l: &Layer, st: Key, w: i32, h: i32, size: Option<(f32, f32)>) -> Option<Placed> {
    if st.opacity <= 0.003 || st.scale <= 0.001 {
        return None;
    }
    let (cx, cy) = (st.x * w as f32, st.y * h as f32);
    match &l.content {
        Content::Shape { w: sw, h: sh, fill, outline, outline_w, round, .. } => {
            let (pw, ph) = size.unwrap_or((sw * h as f32 * st.scale, sh * h as f32 * st.scale));
            let (bw, bh) = (pw.round().max(1.0) as i32, ph.round().max(1.0) as i32);
            if bw as i64 * bh as i64 > 40_000_000 {
                return None;
            }
            // A keyframed colour fills it, when the keyframes have one.
            let fill = if st.color != 0 { st.color } else { *fill };
            let px = shape_pixels(bw, bh, fill, *outline, outline_w * h as f32, *round, st.opacity);
            Some((Patch { x: (cx - bw as f32 / 2.0).round() as i32, y: (cy - bh as f32 / 2.0).round() as i32, w: bw, h: bh, px }, [0.0, 0.0, bw as f32, bh as f32]))
        }
        Content::Check { size, fill, edge, tick, cross, marks } => {
            let side = (size * h as f32 * st.scale).max(2.0);
            let bw = side.round() as i32;
            if bw as i64 * bw as i64 > 40_000_000 {
                return None;
            }
            let (mark, since) = mark_at(marks, st.t);
            let px = check_pixels(bw, *fill, *edge, if mark == 2 { *tick } else { *cross }, mark, since, st.opacity);
            Some((Patch { x: (cx - bw as f32 / 2.0).round() as i32, y: (cy - bw as f32 / 2.0).round() as i32, w: bw, h: bw, px }, [0.0, 0.0, bw as f32, bw as f32]))
        }
        Content::Picture { path, size, tint, flip, .. } => {
            let img = picture(path)?;
            let ph = (size * h as f32 * st.scale).max(1.0);
            let pw = ph * img.w as f32 / img.h.max(1) as f32;
            let (x0, y0) = ((cx - pw / 2.0) as i32, (cy - ph / 2.0) as i32);
            let (bw, bh) = ((pw.ceil() as i32).saturating_add(1), (ph.ceil() as i32).saturating_add(1));
            if bw as i64 * bh as i64 > 40_000_000 {
                return None;
            }
            let mut px = vec![0u32; (bw * bh) as usize];
            for y in 0..bh {
                let sy = ((y as f32 / ph) * img.h as f32) as usize;
                if sy >= img.h {
                    continue;
                }
                for x in 0..bw {
                    let sx = ((x as f32 / pw) * img.w as f32) as usize;
                    if sx >= img.w {
                        continue;
                    }
                    let sx = if *flip { img.w - 1 - sx } else { sx };
                    let mut p = img.px[sy * img.w + sx];
                    if *tint != 0 {
                        // The tint over the picture's own colours, by its strength.
                        let k = (*tint >> 24) as f32 / 255.0;
                        let ch = |sh: u32| {
                            let (a, b) = (((p >> sh) & 255) as f32, ((*tint >> sh) & 255) as f32);
                            ((a + (a * b / 255.0 - a) * k).round().clamp(0.0, 255.0) as u32) << sh
                        };
                        p = (p & 0xFF00_0000) | ch(16) | ch(8) | ch(0);
                    }
                    let a = ((p >> 24) as f32 / 255.0) * st.opacity;
                    over(&mut px[(y * bw + x) as usize], p | 0xFF00_0000, a);
                }
            }
            Some((Patch { x: x0, y: y0, w: bw, h: bh, px }, [0.0, 0.0, pw, ph]))
        }
        Content::Text { text, font: fp, size, color, outline, outline_w, shadow, inner, boxed, bold, align, lines: line_fmt, spans } => {
            if text.trim().is_empty() {
                return None;
            }
            // A keyframed colour, when the keyframes have one.
            let keyed = st.color;
            let color = if keyed != 0 { &keyed } else { color };
            let f = font(fp)?;
            let em = (size * h as f32 * st.scale).max(1.0);
            if em > 16_384.0 {
                return None; // larger than any picture (a damaged file)
            }
            let sc = em / f.em().max(1.0);
            let asc = f.ascender * sc;
            let line_h = (f.ascender - f.descender) * sc * 1.1;
            let lines: Vec<&str> = text.split('\n').collect();
            // Each line's letters: (char, advance, its span), and where the line starts in the text.
            let mut at = 0usize;
            let rows: Vec<Vec<(char, f32, Option<Span>)>> = lines
                .iter()
                .map(|ln| {
                    let chars: Vec<char> = ln.chars().collect();
                    let row = chars
                        .iter()
                        .enumerate()
                        .map(|(k, &c)| {
                            let mut adv = glyph(fp, &f, c, em, *bold).adv;
                            if k > 0 {
                                adv += f.kern_px(chars[k - 1], c, em);
                            }
                            (c, adv, spans.iter().find(|sp| at + k >= sp.a && at + k < sp.b).copied())
                        })
                        .collect();
                    at += chars.len() + 1;
                    row
                })
                .collect();
            let lifted = |sp: &Option<Span>| sp.is_some_and(|sp| sp.align < 3);
            // Line widths without the words placed on their own; those words' runs.
            let widths: Vec<f32> = rows.iter().map(|r| r.iter().filter(|g| !lifted(&g.2)).map(|g| g.1).sum()).collect();
            let runs: Vec<Vec<(Span, f32, Vec<char>)>> = rows
                .iter()
                .map(|r| {
                    let mut out: Vec<(Span, f32, Vec<char>)> = Vec::new();
                    for g in r.iter().filter(|g| lifted(&g.2)) {
                        let sp = g.2.unwrap_or(Span { a: 0, b: 0, align: 3, shift: 0.0 });
                        match out.last_mut() {
                            Some(l) if l.0 == sp => {
                                l.1 += g.1;
                                l.2.push(g.0);
                            }
                            _ => out.push((sp, g.1, vec![g.0])),
                        }
                    }
                    out
                })
                .collect();
            // Shifted lines and words make the block wider on that side.
            let shift_of = |li: usize| line_fmt.get(li).map_or(0.0, |l| l.1) * em;
            let shifts: Vec<f32> = (0..lines.len()).flat_map(|li| std::iter::once(shift_of(li)).chain(spans.iter().map(move |sp| shift_of(li) + sp.shift * em))).collect();
            let left_room = shifts.iter().map(|v| (-v).max(0.0)).fold(0.0, f32::max);
            let right_room = shifts.iter().map(|v| v.max(0.0)).fold(0.0, f32::max);
            // Each line as three groups side by side, never on top of each other:
            // its words placed on the left, the rest (with words placed in the
            // middle after it), its words placed on the right; at least a space
            // between groups. The block is as wide as the widest line needs.
            let gap = glyph(fp, &f, ' ', em, *bold).adv.max(em * 0.25);
            let group_w = |li: usize, al: u8| {
                let ws: Vec<f32> = runs[li].iter().filter(|r| r.0.align == al).map(|r| r.1).collect();
                if ws.is_empty() { 0.0 } else { ws.iter().sum::<f32>() + gap * (ws.len() - 1) as f32 }
            };
            let groups: Vec<(f32, f32, f32, f32)> = (0..rows.len())
                .map(|li| {
                    // (Text of only spaces between placed words takes no room.)
                    let uw = if rows[li].iter().any(|g| !lifted(&g.2) && !g.0.is_whitespace()) { widths[li] } else { 0.0 };
                    let cw = group_w(li, 1);
                    let mw = uw + cw + if uw > 0.0 && cw > 0.0 { gap } else { 0.0 };
                    (group_w(li, 0), mw, group_w(li, 2), uw)
                })
                .collect();
            let need = |g: &(f32, f32, f32, f32)| {
                let n = [g.0, g.1, g.2].iter().filter(|w| **w > 0.0).count();
                g.0 + g.1 + g.2 + gap * n.saturating_sub(1) as f32
            };
            let tw0 = widths.iter().cloned().chain(groups.iter().map(need)).fold(0.0, f32::max);
            let tw = tw0 + left_room + right_room;
            let th = line_h * lines.len() as f32;
            let ow = if *outline != 0 { (outline_w * em).max(1.0) } else { 0.0 };
            let pad = if *boxed != 0 { em * 0.3 } else { 0.0 };
            // Room around the letters for the outline, the box and the drop shadow.
            let margin = (ow + pad + em * 0.12).max(shadow.reach(em)).ceil() as i32 + 2;
            let (bw, bh) = (tw.ceil() as i32 + 2 * margin, th.ceil() as i32 + 2 * margin);
            if bw as i64 * bh as i64 > 40_000_000 {
                return None;
            }
            // Letters as coverage.
            let mut mask = vec![0u8; (bw * bh) as usize];
            let mut put = |c: char, pen: f32, base: f32| {
                let g = glyph(fp, &f, c, em, *bold);
                {
                    let (gx, gy) = (pen.round() as i32 + g.ox, base.round() as i32 + g.oy);
                    for yy in 0..g.h {
                        let y = gy + yy;
                        if y < 0 || y >= bh {
                            continue;
                        }
                        for xx in 0..g.w {
                            let x = gx + xx;
                            if x < 0 || x >= bw {
                                continue;
                            }
                            let v = g.a[(yy * g.w + xx) as usize];
                            let m = &mut mask[(y * bw + x) as usize];
                            *m = (*m).max(v);
                        }
                    }
                }
            };
            for (li, row) in rows.iter().enumerate() {
                let a = line_fmt.get(li).map_or(3, |l| l.0);
                let a = match a {
                    3 => *align,
                    4 => 3,
                    a => a,
                };
                // Justified: each line but the last spread across the block (the
                // spaces between its words grow); a line without spaces stays left.
                let (lw, mw, rw, uw) = groups[li];
                let has_runs = !runs[li].is_empty();
                // The middle group's room: between the left and right groups.
                let ms = if lw > 0.0 { lw + gap } else { 0.0 };
                let me = tw0 - if rw > 0.0 { rw + gap } else { 0.0 };
                let room = (me - ms).max(0.0);
                let spaces = row.iter().filter(|g| !lifted(&g.2) && g.0 == ' ').count();
                let (a, widen) = match a {
                    3 if li + 1 < rows.len() && spaces > 0 && !has_runs => (0, (tw0 - widths[li]) / spaces as f32),
                    3 => (0, 0.0),
                    // (Only words placed in the middle: they sit in the middle.)
                    _ if uw == 0.0 && mw > 0.0 => (1, 0.0),
                    a => (a, 0.0),
                };
                let place_in = |a: u8, w: f32| match a {
                    0 => 0.0,
                    2 => room - w,
                    _ => (room - w) / 2.0,
                };
                let x0 = margin as f32 + left_room + shift_of(li);
                let base = margin as f32 + li as f32 * line_h + asc;
                let mid_x = x0 + ms + place_in(a, if has_runs { mw } else { widths[li] });
                let mut pen = mid_x;
                for (c, adv, sp) in row {
                    if lifted(sp) {
                        continue;
                    }
                    put(*c, pen + sp.map_or(0.0, |sp| sp.shift * em), base);
                    pen += adv;
                    if *c == ' ' {
                        pen += widen;
                    }
                }
                // Words placed on their own: from the left edge, after the middle
                // text, or from the right group's start, one after another.
                let (mut at_l, mut at_c, mut at_r) = (x0, mid_x + if uw > 0.0 { uw + gap } else { 0.0 }, x0 + tw0 - rw);
                for (sp, w, chars) in &runs[li] {
                    let slot = match sp.align {
                        0 => &mut at_l,
                        2 => &mut at_r,
                        _ => &mut at_c,
                    };
                    let mut pen = *slot + sp.shift * em;
                    *slot += w + gap;
                    let mut prev: Option<char> = None;
                    for c in chars {
                        if let Some(p) = prev {
                            pen += f.kern_px(p, *c, em);
                        }
                        put(*c, pen, base);
                        pen += glyph(fp, &f, *c, em, *bold).adv;
                        prev = Some(*c);
                    }
                }
            }
            let mut px = vec![0u32; (bw * bh) as usize];
            let op = st.opacity;
            if *boxed != 0 {
                let ba = (*boxed >> 24) as f32 / 255.0 * op;
                let (x0, y0) = ((margin as f32 - pad) as i32, (margin as f32 - pad * 0.6) as i32);
                let (x1, y1) = ((margin as f32 + tw + pad) as i32, (margin as f32 + th + pad * 0.6) as i32);
                for y in y0.max(0)..y1.min(bh) {
                    for x in x0.max(0)..x1.min(bw) {
                        over(&mut px[(y * bw + x) as usize], *boxed | 0xFF00_0000, ba);
                    }
                }
            }
            // Outline: the letters grown by the outline width.
            let thick = if ow > 0.0 { Some(grow(&mask, bw, bh, ow.ceil() as i32)) } else { None };
            // Drop shadow: the letters (with their outline) grown by its size,
            // softened by its fade, cast to one side.
            if shadow.on {
                let shape = shadow_shape(thick.as_ref().unwrap_or(&mask), bw, bh, shadow, em);
                let (ox, oy) = shadow.offset(em);
                let sa = (shadow.color >> 24) as f32 / 255.0 * op;
                for y in 0..bh {
                    for x in 0..bw {
                        let v = sample(&shape, bw, bh, x as f32 - ox, y as f32 - oy, 0.0);
                        if v > 0.0 {
                            over(&mut px[(y * bw + x) as usize], shadow.color | 0xFF00_0000, v / 255.0 * sa);
                        }
                    }
                }
            }
            if let Some(g) = &thick {
                for (i, v) in g.iter().enumerate() {
                    over(&mut px[i], *outline | 0xFF00_0000, *v as f32 / 255.0 * op);
                }
            }
            let ca = (*color >> 24) as f32 / 255.0;
            for (i, v) in mask.iter().enumerate() {
                over(&mut px[i], *color | 0xFF00_0000, *v as f32 / 255.0 * op * ca);
            }
            // Inner shadow: what is outside the letters, grown and softened,
            // cast inwards; drawn only on the letters.
            if inner.on {
                let outside: Vec<u8> = mask.iter().map(|v| 255 - v).collect();
                let shape = shadow_shape(&outside, bw, bh, inner, em);
                let (ox, oy) = inner.offset(em);
                let ia = (inner.color >> 24) as f32 / 255.0 * op * ca;
                for y in 0..bh {
                    for x in 0..bw {
                        let i = (y * bw + x) as usize;
                        if mask[i] == 0 {
                            continue;
                        }
                        let v = sample(&shape, bw, bh, x as f32 - ox, y as f32 - oy, 255.0);
                        if v > 0.0 {
                            over(&mut px[i], inner.color | 0xFF00_0000, v / 255.0 * mask[i] as f32 / 255.0 * ia);
                        }
                    }
                }
            }
            // Its own box: the letters (with their box behind them, when there is one).
            let core = [margin as f32 - pad, margin as f32 - pad * 0.6, tw + 2.0 * pad, th + 1.2 * pad];
            Some((Patch { x: (cx - bw as f32 / 2.0) as i32, y: (cy - bh as f32 / 2.0) as i32, w: bw, h: bh, px }, core))
        }
    }
}

/// Blends a rendered patch into a planar 4:2:0 frame.
pub fn blend_patch_i420(buf: &mut [u8], w: usize, h: usize, p: &Patch) {
    let ysz = w * h;
    let csz = (w / 2) * (h / 2);
    {
        for yy in 0..p.h {
            let fy = p.y + yy;
            if fy < 0 || fy >= h as i32 {
                continue;
            }
            for xx in 0..p.w {
                let fx = p.x + xx;
                if fx < 0 || fx >= w as i32 {
                    continue;
                }
                let c = p.px[(yy * p.w + xx) as usize];
                let a = (c >> 24) as f32 / 255.0;
                if a <= 0.0 {
                    continue;
                }
                let (r, g, b) = (((c >> 16) & 255) as f32, ((c >> 8) & 255) as f32, (c & 255) as f32);
                let (y, u, v) = (16.0 + 0.1826 * r + 0.6142 * g + 0.0620 * b, 128.0 - 0.1006 * r - 0.3386 * g + 0.4392 * b, 128.0 + 0.4392 * r - 0.3989 * g - 0.0403 * b);
                let i = fy as usize * w + fx as usize;
                buf[i] = (buf[i] as f32 + (y - buf[i] as f32) * a).round() as u8;
                if fx % 2 == 0 && fy % 2 == 0 {
                    let ci = (fy as usize / 2) * (w / 2) + fx as usize / 2;
                    for (base, val) in [(ysz, u), (ysz + csz, v)] {
                        let o = buf[base + ci] as f32;
                        buf[base + ci] = (o + (val - o) * a).round() as u8;
                    }
                }
            }
        }
    }
}

/// Draws a design over the picture in `frame` on the interface canvas (the preview).
pub fn draw_canvas(c: &mut crate::gfx::Canvas, frame: crate::gfx::Rect, d: &Design, t: f64) {
    c.push_clip(frame);
    for p in render(d, t, frame.w, frame.h) {
        c.blit_argb_rect(frame.x + p.x, frame.y + p.y, p.w, p.h, &p.px);
    }
    c.pop_clip();
}

// ---------------------------------------------------------------------------
// Saving: a small text file, one setting per line.

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unesc(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => o.push('\n'),
                Some(x) => o.push(x),
                None => {}
            }
        } else {
            o.push(c);
        }
    }
    o
}

impl Design {
    /// Gives every layer its own id (new ones, and copies that share one).
    pub fn give_ids(&mut self) {
        let mut used = std::collections::HashSet::new();
        let mut next = self.layers.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        for l in &mut self.layers {
            if l.id == 0 || !used.insert(l.id) {
                l.id = next;
                used.insert(next);
                next += 1;
            }
        }
    }

    /// The layer with id `id`.
    pub fn index_of(&self, id: u32) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id && id != 0)
    }

    /// Each layer's parent (the layer it is placed by), never going round in a circle.
    pub fn parents(&self) -> Vec<Option<usize>> {
        let n = self.layers.len();
        let direct: Vec<Option<usize>> = self.layers.iter().map(|l| l.anchor.and_then(|a| self.index_of(a.to))).collect();
        (0..n)
            .map(|i| {
                let p = direct[i]?;
                // Following the parents up must end, without coming back here.
                let mut at = Some(p);
                for _ in 0..=n {
                    match at {
                        None => return Some(p),
                        Some(j) if j == i => return None,
                        Some(j) => at = direct[j],
                    }
                }
                None
            })
            .collect()
    }

    /// Puts the layers in their order: each one right after what places it
    /// (drawn behind what it holds, and above it in the list), keeping the
    /// order among layers at the same level. Whether anything moved.
    pub fn tidy(&mut self) -> bool {
        let order = self.walk(false);
        if order.iter().enumerate().all(|(k, &i)| k == i) {
            return false;
        }
        let mut old: Vec<Option<Layer>> = std::mem::take(&mut self.layers).into_iter().map(Some).collect();
        self.layers = order.iter().filter_map(|&i| old[i].take()).collect();
        true
    }

    /// The layer list's order: the front one at the top, each layer followed
    /// by what it holds (indented under it).
    pub fn list_order(&self) -> Vec<usize> {
        self.walk(true)
    }

    /// Every layer once: each followed by what it holds; at each level in
    /// their order (`front_first`: the other way round).
    fn walk(&self, front_first: bool) -> Vec<usize> {
        let par = self.parents();
        let n = self.layers.len();
        let mut kids: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut roots = Vec::new();
        for (i, p) in par.iter().enumerate() {
            match p {
                Some(p) => kids[*p].push(i),
                None => roots.push(i),
            }
        }
        if front_first {
            roots.reverse();
            kids.iter_mut().for_each(|k| k.reverse());
        }
        let mut order = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let mut stack: Vec<usize> = roots.into_iter().rev().collect();
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            order.push(i);
            stack.extend(kids[i].iter().rev());
        }
        order.extend((0..n).filter(|&i| !seen[i]));
        order
    }

    /// How many parents up a layer has.
    pub fn depth(&self, i: usize, par: &[Option<usize>]) -> usize {
        let mut d = 0;
        let mut at = par.get(i).copied().flatten();
        while let Some(j) = at {
            d += 1;
            if d > par.len() {
                break;
            }
            at = par[j];
        }
        d
    }

    /// Layers in placing order: parents before their children.
    pub fn order(&self, par: &[Option<usize>]) -> Vec<usize> {
        let mut o: Vec<usize> = (0..self.layers.len()).collect();
        o.sort_by_key(|&i| self.depth(i, par));
        o
    }

    /// Whether layer `i` is placed by `of` (directly or through others).
    pub fn is_within(&self, i: usize, of: usize, par: &[Option<usize>]) -> bool {
        let mut at = par.get(i).copied().flatten();
        for _ in 0..=par.len() {
            match at {
                Some(j) if j == of => return true,
                Some(j) => at = par[j],
                None => return false,
            }
        }
        false
    }

    /// The first moment all of it is in view (a title that flies in starts outside the frame).
    pub fn shows_at(&self) -> f64 {
        let mut times: Vec<f64> = self.layers.iter().flat_map(|l| l.keys.iter().map(|k| k.t)).chain([0.0]).filter(|t| *t <= self.len).collect();
        times.sort_by(f64::total_cmp);
        let seen = |t: f64| {
            self.layers.iter().all(|l| {
                let k = l.state(t);
                k.opacity > 0.5 && k.scale > 0.4 && (l.anchor.is_some() || ((0.0..=1.0).contains(&k.x) && (0.0..=1.0).contains(&k.y)))
            })
        };
        times.into_iter().find(|&t| seen(t)).unwrap_or(0.0)
    }

    /// A credits roll fitted to its words: the first text layer starts just
    /// below the frame and leaves over the top at `roll` frame heights a
    /// second; the length is however long that takes. Nothing changes when
    /// `roll` is 0.
    pub fn fit_roll(&mut self) {
        if self.roll <= 0.0 {
            return;
        }
        let speed = self.roll.max(0.01);
        let Some(l) = self.layers.iter_mut().find(|l| matches!(l.content, Content::Text { .. })) else { return };
        let Content::Text { text, size, .. } = &l.content else { return };
        let lines = text.lines().count().max(1) as f32;
        // Line height as a share of the frame height (as the renderer spaces lines).
        let h = lines * size * 1.35;
        let (y0, y1) = (1.0 + h / 2.0 + 0.02, -h / 2.0 - 0.02);
        let len = ((y0 - y1) / speed) as f64;
        let x = l.keys.first().map_or(0.5, |k| k.x);
        l.keys = vec![
            Key { t: 0.0, x, y: y0, scale: 1.0, opacity: 1.0, rot: 0.0, ease: Ease::Linear, color: 0, sx: 1.0, sy: 1.0 },
            Key { t: len, x, y: y1, scale: 1.0, opacity: 1.0, rot: 0.0, ease: Ease::Linear, color: 0, sx: 1.0, sy: 1.0 },
        ];
        self.len = len.clamp(0.5, 600.0);
    }

    pub fn to_text(&self) -> String {
        let mut o = format!("TIETITLE 1\nname={}\nlen={}\n", esc(&self.name), self.len);
        if !self.category.trim().is_empty() {
            o += &format!("category={}\n", esc(self.category.trim()));
        }
        if self.roll > 0.0 {
            o += &format!("roll={}\n", self.roll);
        }
        for snd in &self.sounds {
            o += &format!("sound={} {} {}\n", snd.t, snd.db, esc(&snd.name));
        }
        for l in &self.layers {
            match &l.content {
                Content::Text { text, font, size, color, outline, outline_w, shadow, inner, boxed, bold, align, lines, spans } => {
                    o += &format!("text={}\n", esc(&l.name));
                    if lines.iter().any(|l| l.0 < 3 || l.1 != 0.0) {
                        o += &format!("lines={}\n", lines.iter().map(|(a, sft)| format!("{a}:{sft}")).collect::<Vec<_>>().join(","));
                    }
                    if !spans.is_empty() {
                        o += &format!("spans={}\n", spans.iter().map(|sp| format!("{}-{}:{}:{}", sp.a, sp.b, sp.align, sp.shift)).collect::<Vec<_>>().join(","));
                    }
                    o += &format!("words={}\nfont={}\nsize={size}\ncolor={color:08X}\noutline={outline:08X} {outline_w}\nshadow={}\ninner={}\nbox={boxed:08X}\nbold={}\nalign={align}\n", esc(text), esc(font), shadow.to_text(), inner.to_text(), *bold as u8);
                }
                Content::Shape { w, h, fill, outline, outline_w, round, fit, pad, squeeze } => {
                    o += &format!("shape={}\nbox_size={w} {h}\nfill={fill:08X}\nedge={outline:08X} {outline_w}\nround={round}\n", esc(&l.name));
                    if *fit {
                        o += &format!("fit={pad}\n");
                    } else if *squeeze {
                        o += &format!("squeeze={pad}\n");
                    }
                }
                Content::Check { size, fill, edge, tick, cross, marks } => {
                    o += &format!("check={}\ncheck_size={size}\ncheck_colors={fill:08X} {edge:08X} {tick:08X} {cross:08X}\n", esc(&l.name));
                    if !marks.is_empty() {
                        o += &format!("marks={}\n", marks.iter().map(|(t, m)| format!("{t}:{m}")).collect::<Vec<_>>().join(","));
                    }
                }
                Content::Picture { path, size, tint, flip, stretch } => {
                    o += &format!("picture={}\npath={}\nsize={size}\n", esc(&l.name), esc(path));
                    if *stretch {
                        o += "stretch=1\n";
                    }
                    if *tint != 0 {
                        o += &format!("tint={tint:08X}\n");
                    }
                    if *flip {
                        o += "flip=1\n";
                    }
                }
            }
            if l.id != 0 {
                o += &format!("id={}\n", l.id);
            }
            if let Some(a) = l.anchor {
                o += &format!("anchor={} {} {} {}\n", a.to, a.point, if a.outside { "out" } else { "in" }, a.gap);
            }
            if l.hidden {
                o += "hidden=1\n";
            }
            if l.locked {
                o += "locked=1\n";
            }
            for k in &l.keys {
                o += &format!("key={} {} {} {} {} {} {} {:08X} {} {}\n", k.t, k.x, k.y, k.scale, k.opacity, k.ease.id(), k.rot, k.color, k.sx, k.sy);
            }
        }
        o
    }

    pub fn from_text(s: &str) -> Option<Design> {
        let mut lines = s.lines();
        if !lines.next()?.starts_with("TIETITLE") {
            return None;
        }
        let mut d = Design { category: String::new(), name: String::new(), layers: Vec::new(), len: 4.0, roll: 0.0, sounds: Vec::new() };
        for line in lines {
            let Some((k, v)) = line.split_once('=') else { continue };
            let last = d.layers.last_mut();
            match (k, last) {
                ("name", _) => d.name = unesc(v),
                ("category", _) => d.category = unesc(v),
                ("len", _) => d.len = v.parse().unwrap_or(4.0f64).clamp(0.2, 600.0),
                ("roll", _) => d.roll = v.parse().unwrap_or(0.0f32).clamp(0.0, 2.0),
                ("sound", _) => {
                    let mut it = v.splitn(3, ' ');
                    let t = it.next().and_then(|x| x.parse::<f64>().ok());
                    let db = it.next().and_then(|x| x.parse::<f32>().ok());
                    if let (Some(t), Some(db), Some(n)) = (t, db, it.next()) {
                        d.sounds.push(TitleSound { t: t.max(0.0), name: unesc(n), db: db.clamp(-40.0, 12.0) });
                    }
                }
                ("text", _) => {
                    let mut l = Layer::text(&unesc(v), "", 0.08, 0xFFFF_FFFF);
                    l.keys.clear();
                    d.layers.push(l);
                }
                ("picture", _) => {
                    let mut l = Layer::text(&unesc(v), "", 0.1, 0);
                    l.content = Content::Picture { path: String::new(), size: 0.3, tint: 0, flip: false, stretch: false };
                    l.keys.clear();
                    d.layers.push(l);
                }
                ("shape", _) => {
                    let mut l = Layer::shape(&unesc(v), 0.4, 0.12, 0);
                    l.keys.clear();
                    d.layers.push(l);
                }
                ("check", _) => {
                    let mut l = Layer::check(&unesc(v), 0.05);
                    l.keys.clear();
                    d.layers.push(l);
                }
                ("id", Some(l)) => l.id = v.parse().unwrap_or(0),
                ("hidden", Some(l)) => l.hidden = v == "1",
                ("locked", Some(l)) => l.locked = v == "1",
                ("anchor", Some(l)) => {
                    let p: Vec<&str> = v.split(' ').collect();
                    if let (Some(to), Some(point)) = (p.first().and_then(|x| x.parse::<u32>().ok()), p.get(1).and_then(|x| x.parse::<u8>().ok())) {
                        let gap = p.get(3).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0).clamp(-2.0, 2.0);
                        l.anchor = Some(Anchor { to, point: point.min(8), outside: p.get(2) == Some(&"out"), gap });
                    }
                }
                ("key", Some(l)) => {
                    let p: Vec<&str> = v.split(' ').collect();
                    let f = |i: usize, def: f32| p.get(i).and_then(|x| x.parse().ok()).unwrap_or(def);
                    l.keys.push(Key { t: p.first().and_then(|x| x.parse().ok()).unwrap_or(0.0), x: f(1, 0.5), y: f(2, 0.5), scale: f(3, 1.0).max(0.0), opacity: f(4, 1.0).clamp(0.0, 1.0), rot: f(6, 0.0).clamp(-36000.0, 36000.0), ease: Ease::from_id(p.get(5).unwrap_or(&"")), color: p.get(7).and_then(|x| u32::from_str_radix(x, 16).ok()).unwrap_or(0), sx: f(8, 1.0).clamp(0.05, 20.0), sy: f(9, 1.0).clamp(0.05, 20.0) });
                }
                (k, Some(l)) => match &mut l.content {
                    Content::Text { text, font, size, color, outline, outline_w, shadow, inner, boxed, bold, align, lines, spans } => match k {
                        "spans" => {
                            *spans = v
                                .split(',')
                                .filter_map(|p| {
                                    let mut it = p.split(':');
                                    let (a, b) = it.next()?.split_once('-')?;
                                    let (a, b) = (a.parse::<usize>().ok()?, b.parse::<usize>().ok()?);
                                    let align = it.next()?.parse::<u8>().ok()?.min(3);
                                    let shift = it.next()?.parse::<f32>().ok()?.clamp(-10.0, 10.0);
                                    (b > a).then_some(Span { a, b, align, shift })
                                })
                                .collect()
                        }
                        "lines" => *lines = v.split(',').filter_map(|p| p.split_once(':').and_then(|(a, sft)| Some((a.parse::<u8>().ok()?.min(4), sft.parse::<f32>().ok()?.clamp(-10.0, 10.0))))).collect(),
                        "words" => *text = unesc(v),
                        "font" => *font = unesc(v),
                        "size" => *size = v.parse().unwrap_or(0.08f32).clamp(0.005, 2.0),
                        "color" => *color = u32::from_str_radix(v, 16).unwrap_or(0xFFFF_FFFF),
                        "outline" => {
                            let (c, wd) = v.split_once(' ').unwrap_or((v, "0.08"));
                            *outline = u32::from_str_radix(c, 16).unwrap_or(0);
                            *outline_w = wd.parse().unwrap_or(0.08f32).clamp(0.0, 0.5);
                        }
                        "shadow" => *shadow = Shadow::from_text(v, Shadow::DROP),
                        "inner" => *inner = Shadow::from_text(v, Shadow::INNER),
                        "box" => *boxed = u32::from_str_radix(v, 16).unwrap_or(0),
                        "bold" => *bold = v == "1",
                        "align" => *align = v.parse().unwrap_or(1u8).min(3),
                        _ => {}
                    },
                    Content::Check { size, fill, edge, tick, cross, marks } => match k {
                        "check_size" => *size = v.parse().unwrap_or(0.05f32).clamp(0.002, 2.0),
                        "check_colors" => {
                            let c: Vec<u32> = v.split(' ').filter_map(|x| u32::from_str_radix(x, 16).ok()).collect();
                            if let [a, b, c, e] = c[..] {
                                (*fill, *edge, *tick, *cross) = (a, b, c, e);
                            }
                        }
                        "marks" => {
                            *marks = v
                                .split(',')
                                .filter_map(|m| {
                                    let (t, s) = m.split_once(':')?;
                                    Some((t.parse::<f64>().ok()?.max(0.0), s.parse::<u8>().ok()?.min(2)))
                                })
                                .collect();
                            marks.sort_by(|a, b| a.0.total_cmp(&b.0));
                        }
                        _ => {}
                    },
                    Content::Shape { w, h, fill, outline, outline_w, round, fit, pad, squeeze } => match k {
                        "box_size" => {
                            let (a, b) = v.split_once(' ').unwrap_or((v, v));
                            *w = a.parse().unwrap_or(0.4f32).clamp(0.002, 4.0);
                            *h = b.parse().unwrap_or(0.12f32).clamp(0.002, 4.0);
                        }
                        "fill" => *fill = u32::from_str_radix(v, 16).unwrap_or(0),
                        "edge" => {
                            let (c, wd) = v.split_once(' ').unwrap_or((v, "0.004"));
                            *outline = u32::from_str_radix(c, 16).unwrap_or(0);
                            *outline_w = wd.parse().unwrap_or(0.004f32).clamp(0.0, 0.2);
                        }
                        "round" => *round = v.parse().unwrap_or(0.0f32).clamp(0.0, 0.5),
                        "fit" => {
                            *fit = true;
                            *pad = v.parse().unwrap_or(0.02f32).clamp(0.0, 1.0);
                        }
                        "squeeze" => {
                            *squeeze = true;
                            *pad = v.parse().unwrap_or(0.02f32).clamp(0.0, 1.0);
                        }
                        _ => {}
                    },
                    Content::Picture { path, size, tint, flip, stretch } => match k {
                        "stretch" => *stretch = v == "1",
                        "path" => *path = unesc(v),
                        "size" => *size = v.parse().unwrap_or(0.3f32).clamp(0.005, 3.0),
                        "tint" => *tint = u32::from_str_radix(v, 16).unwrap_or(0),
                        "flip" => *flip = v == "1",
                        _ => {}
                    },
                },
                _ => {}
            }
        }
        for l in &mut d.layers {
            if l.keys.is_empty() {
                l.keys.push(Key::default());
            }
            l.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
        }
        d.give_ids();
        d.tidy();
        Some(d)
    }
}

// ---------------------------------------------------------------------------
// Presets: built in, and saved by the user.

/// Tests that save or list custom titles hold this, so they never run at the
/// same time in the one test settings folder (one's titles would move the
/// other's tiles).
#[cfg(test)]
pub(crate) fn presets_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where saved presets live (settings folder\titles).
pub fn presets_dir() -> Option<PathBuf> {
    super::prefs::config_dir().map(|d| d.join("titles"))
}

/// Saved presets: (file, design), by name.
pub fn saved_presets() -> Vec<(PathBuf, Design)> {
    let Some(dir) = presets_dir() else { return Vec::new() };
    let mut v: Vec<(PathBuf, Design)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "tietitle"))
        .filter_map(|p| std::fs::read_to_string(&p).ok().and_then(|s| Design::from_text(&s)).map(|d| (p, d)))
        .collect();
    v.sort_by_key(|a| a.1.name.to_lowercase());
    v
}

/// Saves `d` as a preset named `name` (replacing one of that name); returns its file.
pub fn save_preset(d: &Design, name: &str) -> std::io::Result<PathBuf> {
    let dir = presets_dir().ok_or_else(|| std::io::Error::other("no settings folder"))?;
    std::fs::create_dir_all(&dir)?;
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' }).collect();
    let path = dir.join(format!("{}.tietitle", safe.trim()));
    let mut d = d.clone();
    d.name = name.to_string();
    crate::app::safe_write::write_atomic(&path, d.to_text())?;
    Ok(path)
}

/// Exdocious Base Black (`#0A120E`) as an ARGB fill / outline.
pub const BASE_BLACK: u32 = 0xFF0A_120E;

/// The built-in presets.
pub fn builtin_presets() -> Vec<Design> {
    let key = |t: f64, x: f32, y: f32, scale: f32, opacity: f32, ease: Ease| Key { t, x, y, scale, opacity, rot: 0.0, ease, color: 0, sx: 1.0, sy: 1.0 };
    let text = |words: &str, size: f32, color: u32, outline: u32, boxed: u32, keys: Vec<Key>| -> Layer {
        let mut l = Layer::text("", words, size, color);
        if let Content::Text { outline: o, boxed: b, shadow, .. } = &mut l.content {
            *o = outline;
            *b = boxed;
            shadow.on = outline == 0 && boxed == 0;
        }
        l.keys = keys;
        l
    };
    let mut all = vec![
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Fly in".into(),
            len: 4.0,
            layers: vec![text("Your title", 0.12, 0xFFFF_FFFF, BASE_BLACK, 0, vec![key(0.0, -0.4, 0.5, 1.0, 1.0, Ease::Out), key(0.7, 0.5, 0.5, 1.0, 1.0, Ease::Linear), key(3.4, 0.5, 0.5, 1.0, 1.0, Ease::In), key(4.0, 1.4, 0.5, 1.0, 1.0, Ease::Linear)])],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Lower third".into(),
            len: 5.0,
            layers: vec![
                text("Name", 0.06, 0xFFFF_FFFF, 0, 0xD00A_120E, vec![key(0.0, -0.2, 0.8, 1.0, 1.0, Ease::Out), key(0.5, 0.22, 0.8, 1.0, 1.0, Ease::Linear), key(4.5, 0.22, 0.8, 1.0, 1.0, Ease::Linear), key(5.0, 0.22, 0.8, 1.0, 0.0, Ease::Linear)]),
                text("What they do", 0.035, 0xFFFF_D23C, 0, 0xD00A_120E, vec![key(0.15, -0.2, 0.88, 1.0, 1.0, Ease::Out), key(0.65, 0.2, 0.88, 1.0, 1.0, Ease::Linear), key(4.5, 0.2, 0.88, 1.0, 1.0, Ease::Linear), key(5.0, 0.2, 0.88, 1.0, 0.0, Ease::Linear)]),
            ],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Pop".into(),
            len: 3.0,
            layers: vec![text("WOW!", 0.18, 0xFFFF_D23C, BASE_BLACK, 0, vec![key(0.0, 0.5, 0.5, 0.2, 0.0, Ease::Back), key(0.35, 0.5, 0.5, 1.0, 1.0, Ease::Linear), key(2.6, 0.5, 0.5, 1.0, 1.0, Ease::In), key(3.0, 0.5, 0.5, 0.3, 0.0, Ease::Linear)])],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Fade".into(),
            len: 4.0,
            layers: vec![text("Chapter one", 0.09, 0xFFFF_FFFF, 0, 0, vec![key(0.0, 0.5, 0.5, 1.0, 0.0, Ease::InOut), key(0.8, 0.5, 0.5, 1.0, 1.0, Ease::Linear), key(3.2, 0.5, 0.5, 1.0, 1.0, Ease::InOut), key(4.0, 0.5, 0.5, 1.0, 0.0, Ease::Linear)])],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Rise".into(),
            len: 4.0,
            layers: vec![text("Rising up", 0.09, 0xFFFF_FFFF, BASE_BLACK, 0, vec![key(0.0, 0.5, 0.65, 1.0, 0.0, Ease::Out), key(0.6, 0.5, 0.5, 1.0, 1.0, Ease::Linear), key(3.4, 0.5, 0.5, 1.0, 1.0, Ease::In), key(4.0, 0.5, 0.35, 1.0, 0.0, Ease::Linear)])],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Thumbnail".into(),
            len: 1.0,
            layers: vec![text("Your title", 0.14, 0xFFFF_FFFF, BASE_BLACK, 0, vec![key(0.0, 0.5, 0.5, 1.0, 1.0, Ease::Linear)])],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Neon".into(),
            len: 4.0,
            layers: vec![text("NEON", 0.14, 0xFF3C_C8FF, 0xFFFF_64DC, 0, vec![key(0.0, 0.5, 0.5, 0.9, 0.0, Ease::Out), key(0.5, 0.5, 0.5, 1.0, 1.0, Ease::Linear), key(3.5, 0.5, 0.5, 1.0, 1.0, Ease::Linear), key(4.0, 0.5, 0.5, 1.1, 0.0, Ease::Linear)])],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Top banner".into(),
            len: 4.0,
            layers: vec![text("Breaking news", 0.05, BASE_BLACK, 0, 0xF0FF_D23C, vec![key(0.0, 0.5, -0.1, 1.0, 1.0, Ease::Out), key(0.5, 0.5, 0.1, 1.0, 1.0, Ease::Linear), key(3.5, 0.5, 0.1, 1.0, 1.0, Ease::In), key(4.0, 0.5, -0.1, 1.0, 1.0, Ease::Linear)])],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Corner tag".into(),
            len: 4.0,
            layers: vec![text("@yourname", 0.04, 0xFFFF_FFFF, 0, 0x9000_0000, vec![key(0.0, 0.88, 0.08, 1.0, 0.0, Ease::Linear), key(0.4, 0.88, 0.08, 1.0, 1.0, Ease::Linear), key(3.6, 0.88, 0.08, 1.0, 1.0, Ease::Linear), key(4.0, 0.88, 0.08, 1.0, 0.0, Ease::Linear)])],
        },
        name_card(),
        checklist(),
    ];
    for d in &mut all {
        d.give_ids();
    }
    all
}

/// A name card: a rounded box that fits its words, the name in it and the
/// role under the name, placed by the box (they slide in and fade with it).
/// A checklist of goals: a box with a heading and three tick boxes with
/// their words beside them (each row placed under the one before); the first
/// is ticked, the second crossed, as the title plays.
pub fn checklist() -> Design {
    let at = |x: f32, y: f32| vec![Key { x, y, ..Key::default() }];
    let mut card = Layer::shape("Card", 0.4, 0.3, 0xD80A_120E);
    card.id = 1;
    if let Content::Shape { outline, outline_w, round, fit, pad, .. } = &mut card.content {
        *outline = 0xFF39_FF6A;
        *outline_w = 0.003;
        *round = 0.12;
        *fit = true;
        *pad = 0.03;
    }
    card.keys = vec![
        Key { t: 0.0, x: -0.2, y: 0.32, ease: Ease::Out, ..Key::default() },
        Key { t: 0.6, x: 0.2, y: 0.32, ..Key::default() },
        Key { t: 5.4, x: 0.2, y: 0.32, ..Key::default() },
        Key { t: 6.0, x: 0.2, y: 0.32, opacity: 0.0, ..Key::default() },
    ];
    let text = |id: u32, name: &str, words: &str, size: f32, to: u32, point: u8, outside: bool, gap: f32| {
        let mut l = Layer::text(name, words, size, 0xFFFF_FFFF);
        l.id = id;
        l.anchor = Some(Anchor { to, point, outside, gap });
        l.keys = at(0.0, 0.0);
        if let Content::Text { align, shadow, bold, .. } = &mut l.content {
            *align = 0;
            shadow.on = false;
            *bold = id == 2;
        }
        l
    };
    let check = |id: u32, to: u32, inside: bool, marks: Vec<(f64, u8)>| {
        let mut l = Layer::check(&format!("Tick {}", (id - 1) / 2), 0.052);
        l.id = id;
        l.anchor = Some(Anchor { to, point: 6, outside: !inside, gap: 0.018 });
        l.keys = at(0.0, 0.0);
        if let Content::Check { marks: m, .. } = &mut l.content {
            *m = marks;
        }
        l
    };
    // (In this order the list reads: tick 1, goal 1, tick 2, goal 2...)
    let layers = vec![
        card,
        text(2, "Heading", "Goals", 0.065, 1, 0, false, 0.0),
        check(3, 2, false, vec![(1.6, 2)]),
        check(5, 3, false, vec![(3.0, 1)]),
        check(7, 5, false, Vec::new()),
        text(8, "Goal 3", "Find the secret room", 0.045, 7, 5, true, 0.018),
        text(6, "Goal 2", "No deaths", 0.045, 5, 5, true, 0.018),
        text(4, "Goal 1", "Beat the first boss", 0.045, 3, 5, true, 0.018),
    ];
    let mut d = Design { category: String::new(), name: "Checklist".into(), len: 6.0, roll: 0.0, sounds: Vec::new(), layers };
    // (The heading sits inside the card, at its top-left.)
    if let Some(a) = d.layers[1].anchor.as_mut() {
        a.gap = 0.0;
    }
    d.tidy();
    d
}

pub fn name_card() -> Design {
    let key = |t: f64, x: f32, y: f32, opacity: f32, ease: Ease| Key { t, x, y, scale: 1.0, opacity, rot: 0.0, ease, color: 0, sx: 1.0, sy: 1.0 };
    let mut card = Layer::shape("Card", 0.5, 0.15, 0xE00A_120E);
    card.id = 1;
    if let Content::Shape { outline, outline_w, round, fit, pad, .. } = &mut card.content {
        *outline = 0xFF39_FF6A;
        *outline_w = 0.003;
        *round = 0.2;
        *fit = true;
        *pad = 0.025;
    }
    card.keys = vec![key(0.0, -0.25, 0.8, 1.0, Ease::Out), key(0.6, 0.27, 0.8, 1.0, Ease::Linear), key(4.4, 0.27, 0.8, 1.0, Ease::Linear), key(5.0, 0.27, 0.8, 0.0, Ease::Linear)];
    let mut name = Layer::text("Name", "Your Name", 0.06, 0xFFFF_FFFF);
    name.id = 2;
    name.anchor = Some(Anchor { to: 1, point: 0, outside: false, gap: 0.025 });
    name.keys = vec![Key { x: 0.0, y: 0.0, ..Key::default() }];
    let mut role = Layer::text("Role", "What they do", 0.035, 0xFFFF_D23C);
    role.id = 3;
    role.anchor = Some(Anchor { to: 2, point: 6, outside: true, gap: 0.004 });
    role.keys = vec![Key { x: 0.0, y: 0.0, ..Key::default() }];
    for l in [&mut name, &mut role] {
        if let Content::Text { align, shadow, bold, .. } = &mut l.content {
            *align = 0;
            shadow.on = false;
            *bold = l.id == 2;
        }
    }
    Design { category: String::new(), name: "Name card".into(), len: 5.0, roll: 0.0, sounds: Vec::new(), layers: vec![card, name, role] }
}

/// Ready-made titles for videos (subscribe, newsletter, credits, like and
/// comment): starting points to change and save as your own.
pub fn template_presets() -> Vec<Design> {
    let key = |t: f64, x: f32, y: f32, scale: f32, opacity: f32, ease: Ease| Key { t, x, y, scale, opacity, rot: 0.0, ease, color: 0, sx: 1.0, sy: 1.0 };
    let text = |name: &str, words: &str, size: f32, color: u32, boxed: u32, bold: bool, keys: Vec<Key>| -> Layer {
        let mut l = Layer::text(name, words, size, color);
        if let Content::Text { boxed: b, bold: bd, shadow, .. } = &mut l.content {
            *b = boxed;
            *bd = bold;
            shadow.on = boxed == 0;
        }
        l.keys = keys;
        l
    };
    let mut credits = Design { category: String::new(),
        roll: 0.12,
        sounds: Vec::new(),
        name: "Credits roll".into(),
        len: 10.0,
        layers: vec![text(
            "Credits",
            "Thanks for watching\n\nEdited by\nYour name\n\nCamera\nYour friend\n\nMusic\nThe artist\n\nSee you next time!",
            0.055,
            0xFFFF_FFFF,
            0,
            false,
            vec![key(0.0, 0.5, 1.3, 1.0, 1.0, Ease::Linear)],
        )],
    };
    credits.fit_roll();
    vec![
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Subscribe".into(),
            len: 5.0,
            layers: vec![
                text("Button", " SUBSCRIBE ", 0.06, 0xFFFF_FFFF, 0xF0E0_2828, true, vec![key(0.0, 0.78, 0.8, 0.2, 0.0, Ease::Back), key(0.4, 0.78, 0.8, 1.0, 1.0, Ease::Linear), key(1.6, 0.78, 0.8, 1.0, 1.0, Ease::Back), key(1.8, 0.78, 0.8, 0.9, 1.0, Ease::Back), key(2.1, 0.78, 0.8, 1.0, 1.0, Ease::Linear), key(4.5, 0.78, 0.8, 1.0, 1.0, Ease::In), key(5.0, 0.78, 0.8, 0.6, 0.0, Ease::Linear)]),
                text("Line", "New videos every week", 0.032, 0xFFFF_FFFF, 0, false, vec![key(0.3, 0.78, 0.9, 1.0, 0.0, Ease::Out), key(0.8, 0.78, 0.885, 1.0, 1.0, Ease::Linear), key(4.5, 0.78, 0.885, 1.0, 1.0, Ease::Linear), key(5.0, 0.78, 0.885, 1.0, 0.0, Ease::Linear)]),
            ],
        },
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Newsletter".into(),
            len: 6.0,
            layers: vec![
                text("Title", "Join the newsletter", 0.055, 0xFFFF_FFFF, 0xD01C_2A48, true, vec![key(0.0, -0.3, 0.78, 1.0, 1.0, Ease::Out), key(0.6, 0.26, 0.78, 1.0, 1.0, Ease::Linear), key(5.4, 0.26, 0.78, 1.0, 1.0, Ease::In), key(6.0, -0.3, 0.78, 1.0, 1.0, Ease::Linear)]),
                text("Link", "Link in the description", 0.034, 0xFF3C_C8FF, 0xD01C_2A48, false, vec![key(0.15, -0.3, 0.87, 1.0, 1.0, Ease::Out), key(0.75, 0.22, 0.87, 1.0, 1.0, Ease::Linear), key(5.4, 0.22, 0.87, 1.0, 1.0, Ease::In), key(6.0, -0.3, 0.87, 1.0, 1.0, Ease::Linear)]),
            ],
        },
        credits,
        Design { category: String::new(),
            roll: 0.0,
            sounds: Vec::new(),
            name: "Like and comment".into(),
            len: 4.0,
            layers: vec![text("Text", "Like  -  Comment  -  Share", 0.06, 0xFFFF_D23C, 0, true, vec![key(0.0, 0.5, 0.92, 1.0, 0.0, Ease::Out), key(0.5, 0.5, 0.85, 1.0, 1.0, Ease::Linear), key(3.5, 0.5, 0.85, 1.0, 1.0, Ease::In), key(4.0, 0.5, 0.92, 1.0, 0.0, Ease::Linear)])],
        },
    ]
}

/// TrueType fonts of the system: (name, file).
pub fn system_fonts() -> Vec<(String, String)> {
    let dir: PathBuf = if cfg!(windows) {
        std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts")
    } else {
        PathBuf::from("/usr/share/fonts")
    };
    let mut out = Vec::new();
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ttf")) {
                let name = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                out.push((name, p.to_string_lossy().to_string()));
            }
        }
    }
    out.sort_by_key(|a| a.0.to_lowercase());
    out
}

pub fn file_name(p: &str) -> String {
    Path::new(p).file_name().map_or(p.to_string(), |n| n.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    /// Inside: at a corner (with the gap) or the middle. Outside: above, below
    /// or beside, lined up flush along the other edge (as LVGL's OUT_ places do).
    #[test]
    fn anchors_place_inside_and_outside() {
        let p = [100.0, 50.0, 200.0, 100.0];
        assert_eq!(anchor_place(p, 20.0, 10.0, 0, false, 5.0), (105.0, 55.0), "inside top-left");
        assert_eq!(anchor_place(p, 20.0, 10.0, 8, false, 5.0), (275.0, 135.0), "inside bottom-right");
        assert_eq!(anchor_place(p, 20.0, 10.0, 4, true, 5.0), (190.0, 95.0), "the middle is always inside");
        assert_eq!(anchor_place(p, 20.0, 10.0, 6, true, 5.0), (100.0, 155.0), "below, flush left");
        assert_eq!(anchor_place(p, 20.0, 10.0, 2, true, 5.0), (280.0, 35.0), "above, flush right");
        assert_eq!(anchor_place(p, 20.0, 10.0, 3, true, 5.0), (75.0, 95.0), "to the left, in the middle");
        assert_eq!(anchor_place(p, 20.0, 10.0, 5, true, 5.0), (305.0, 95.0), "to the right, in the middle");
    }

    /// The Name card: its box fits around the name and the role, the name sits
    /// inside at the top-left, the role butts up under the name; moving the box
    /// moves both; hiding or fading the box hides them; a loop of parents
    /// neither hangs nor crashes.
    #[test]
    fn layers_follow_what_places_them() {
        let (w, h) = (1280, 720);
        let mut d = name_card();
        let all = render_all(&d, 2.0, w, h);
        let core = |i: usize, all: &[Option<Placed>]| all[i].as_ref().map(|x| x.1).unwrap();
        let (card, name, role) = (core(0, &all), core(1, &all), core(2, &all));
        let pad = 0.025 * h as f32;
        let gap = 0.025 * h as f32;
        assert!((name[0] - (card[0] + gap)).abs() <= 1.0 && (name[1] - (card[1] + gap)).abs() <= 1.0, "name at the top-left inside: {card:?} {name:?}");
        assert!((role[0] - name[0]).abs() <= 1.0, "role flush left with the name: {name:?} {role:?}");
        assert!(role[1] >= name[1] + name[3] - 1.0 && role[1] <= name[1] + name[3] + 0.004 * h as f32 + 1.5, "role just under the name: {name:?} {role:?}");
        assert!(card[0] + card[2] >= role[0].max(name[0]) + role[2].max(name[2]) + pad - 2.0, "the box is wide enough: {card:?}");
        assert!(card[1] + card[3] >= role[1] + role[3] + pad - 2.0, "the box is tall enough: {card:?} {role:?}");
        // Moved: everything goes with it.
        for k in &mut d.layers[0].keys {
            k.x += 0.1;
        }
        let moved = render_all(&d, 2.0, w, h);
        for i in 0..3 {
            let dx = core(i, &moved)[0] - core(i, &all)[0];
            assert!((dx - 128.0).abs() <= 1.0, "layer {i} moved {dx}");
        }
        // A nudge from the keyframes moves that layer from its place (the box,
        // fitting round it, grows about its middle).
        d.layers[2].keys[0].x = 0.05;
        let nudged = render_all(&d, 2.0, w, h);
        let off = |all: &[Option<Placed>]| core(2, all)[0] - core(1, all)[0];
        assert!((off(&nudged) - off(&moved) - 64.0).abs() <= 1.0, "nudged: {} -> {}", off(&moved), off(&nudged));
        // Faded out (the end) and hidden: the words go too.
        assert!(render_all(&d, 5.0, w, h).iter().all(|x| x.is_none()), "faded with the box");
        d.layers[0].hidden = true;
        assert!(render_all(&d, 2.0, w, h).iter().all(|x| x.is_none()), "hidden with the box");
        d.layers[0].hidden = false;
        // A loop (the box placed by the role placed by the name placed by the box).
        d.layers[0].anchor = Some(Anchor { to: 3, point: 4, outside: false, gap: 0.0 });
        let _ = render_all(&d, 2.0, w, h);
        let _ = fit_layers(&d, &[2.0], 16.0 / 9.0, (1080, 1920));
    }

    /// Boxes, what places a layer, and hidden / locked are saved; old files
    /// (no ids) get ids when read.
    #[test]
    fn boxes_and_placement_are_saved() {
        let mut d = name_card();
        d.layers[1].hidden = true;
        d.layers[2].locked = true;
        if let Content::Text { align, lines, .. } = &mut d.layers[1].content {
            *align = 3;
            *lines = vec![(4, 0.0), (0, 0.0)];
        }
        let back = Design::from_text(&d.to_text()).unwrap();
        assert_eq!(back, d);
        let mut old = d.clone();
        for l in &mut old.layers {
            l.id = 0;
            l.anchor = None;
        }
        let back = Design::from_text(&old.to_text()).unwrap();
        let mut ids: Vec<u32> = back.layers.iter().map(|l| l.id).collect();
        ids.dedup();
        assert!(ids.len() == 3 && ids.iter().all(|&i| i > 0), "ids given: {ids:?}");
    }

    /// Justified: every line but the last reaches the right edge of the block
    /// (the widest line's), the last stays left.
    #[test]
    fn justified_lines_reach_both_edges() {
        let lit_cols = |align: u8| {
            let mut l = Layer::text("", "a b c\nwide wide wide wide\nx y", 0.08, 0xFFFF_FFFF);
            if let Content::Text { align: a, shadow, .. } = &mut l.content {
                *a = align;
                shadow.on = false;
            }
            l.keys = vec![Key { x: 0.5, y: 0.5, ..Key::default() }];
            let p = render_layer(&l, 0.0, 1280, 720).unwrap();
            // Per line (thirds of the patch): the first and last lit column.
            (0..3)
                .map(|band| {
                    let (y0, y1) = (p.h * band / 3, p.h * (band + 1) / 3);
                    let cols: Vec<i32> = (0..p.w).filter(|&x| (y0..y1).any(|y| (p.px[(y * p.w + x) as usize] >> 24) > 128)).collect();
                    (cols[0], *cols.last().unwrap())
                })
                .collect::<Vec<_>>()
        };
        let (left, just) = (lit_cols(0), lit_cols(3));
        assert!(just[0].1 > left[0].1 + 50, "the first line spread out: {left:?} {just:?}");
        assert!((just[0].0 - left[0].0).abs() <= 2 && (just[0].1 - just[1].1).abs() <= 6, "edge to edge: {just:?}");
        assert_eq!(just[2], left[2], "the last line stays left");
    }

    /// A layer always comes right after what places it (behind what it holds,
    /// above it in the list), whatever order a file has them in; the list shows
    /// the front at the top with what each layer holds under it.
    #[test]
    fn layers_are_kept_in_their_tree_order() {
        let src = "TIETITLE 1\nname=t\nlen=4\ntext=\nwords=Inside\nid=1\nanchor=2 4 in 0.02\nkey=0 0 0 1 1 linear 0 00000000 1 1\ntext=\nwords=On top\nid=3\nkey=0 0.5 0.2 1 1 linear 0 00000000 1 1\nshape=Panel\nbox_size=0.6 0.16\nid=2\nkey=0 0.5 0.5 1 1 linear 0 00000000 1 1\n";
        let d = Design::from_text(src).unwrap();
        let ids: Vec<u32> = d.layers.iter().map(|l| l.id).collect();
        assert_eq!(ids, vec![3, 2, 1], "the box right before what is in it");
        assert_eq!(d.list_order(), vec![1, 2, 0], "the box at the top, its text under it, then the one behind");
        let c = checklist();
        let names: Vec<String> = c.list_order().iter().map(|&i| c.layers[i].label()).collect();
        assert_eq!(names, ["Card", "Heading", "Tick 1", "Goal 1", "Tick 2", "Goal 2", "Tick 3", "Goal 3"]);
        let mut again = c.clone();
        assert!(!again.tidy(), "already in order");
    }

    /// The anchor guide: the parent's point, the place the anchor alone gives
    /// (the gap in from the edge, or out from it) and the layer's own point there.
    #[test]
    fn anchor_guides_show_where_the_anchor_holds() {
        let p = [100.0, 100.0, 200.0, 100.0];
        let c = [0.0, 0.0, 40.0, 20.0];
        let a = |point, outside| Anchor { to: 1, point, outside, gap: 0.0 };
        // Centre: the middles meet.
        let (spot, rest, own) = anchor_guide(p, c, &a(4, false), 10.0);
        assert_eq!((spot, own), ((200.0, 150.0), (200.0, 150.0)));
        assert_eq!(rest, [180.0, 140.0, 40.0, 20.0]);
        // Top left inside: its corner the gap in from the parent's.
        let (spot, rest, own) = anchor_guide(p, c, &a(0, false), 10.0);
        assert_eq!((spot, own, [rest[0], rest[1]]), ((100.0, 100.0), (110.0, 110.0), [110.0, 110.0]));
        // Below: the parent's bottom middle, its top middle the gap under it.
        let (spot, _, own) = anchor_guide(p, c, &a(7, true), 10.0);
        assert_eq!((spot, own), ((200.0, 200.0), (200.0, 210.0)));
        // Right, outside: its left side's middle the gap past the parent's right.
        let (spot, _, own) = anchor_guide(p, c, &a(5, true), 10.0);
        assert_eq!((spot, own), ((300.0, 150.0), (310.0, 150.0)));
    }

    /// Tick boxes: empty before their first change, then what each change
    /// says; drawn with a green tick or a red cross; saved and read back.
    #[test]
    fn tick_boxes_change_at_their_times() {
        assert_eq!(mark_at(&[(1.0, 2), (2.0, 1)], 0.5).0, 0);
        assert_eq!(mark_at(&[(1.0, 2), (2.0, 1)], 1.5), (2, 0.5));
        assert_eq!(mark_at(&[(1.0, 2), (2.0, 1)], 9.0).0, 1);
        let mut l = Layer::check("", 0.2);
        if let Content::Check { marks, .. } = &mut l.content {
            *marks = vec![(1.0, 2), (2.0, 1)];
        }
        l.keys = vec![Key { x: 0.5, y: 0.5, ..Key::default() }];
        let ink = |t: f64| {
            let p = render_layer(&l, t, 640, 360).unwrap();
            let green = p.px.iter().filter(|&&c| (c >> 24) > 200 && (c >> 8 & 255) > 180 && (c >> 16 & 255) < 120).count();
            let red = p.px.iter().filter(|&&c| (c >> 24) > 200 && (c >> 16 & 255) > 200 && (c >> 8 & 255) < 120).count();
            (green, red)
        };
        assert_eq!(ink(0.5), (0, 0), "empty");
        let (g, r) = ink(1.5);
        assert!(g > 50 && r == 0, "ticked: {g} {r}");
        let (g, r) = ink(2.5);
        assert!(r > 50 && g == 0, "crossed: {g} {r}");
        // Just after a change it is still popping in: less of it.
        assert!(ink(1.03).0 < ink(1.5).0, "pops in");
        let d = Design { category: String::new(), name: "t".into(), len: 3.0, roll: 0.0, sounds: Vec::new(), layers: vec![l] };
        assert_eq!(Design::from_text(&d.to_text()).unwrap(), {
            let mut d = d.clone();
            d.give_ids();
            d
        });
    }

    /// A box that squeezes what is in it: words too wide for it are made
    /// smaller to fit inside its padding; a box that doesn't leaves them.
    #[test]
    fn a_squeezing_box_makes_what_is_in_it_fit() {
        let mut d = Design { category: String::new(), name: "t".into(), len: 3.0, roll: 0.0, sounds: Vec::new(), layers: Vec::new() };
        let mut b = Layer::shape("", 0.3, 0.1, 0xFF00_0000);
        b.id = 1;
        b.keys = vec![Key { x: 0.5, y: 0.5, ..Key::default() }];
        let mut t = Layer::text("", "A long line of words in a small box", 0.08, 0xFFFF_FFFF);
        t.id = 2;
        t.anchor = Some(Anchor { to: 1, point: 4, outside: false, gap: 0.0 });
        t.keys = vec![Key { x: 0.0, y: 0.0, ..Key::default() }];
        d.layers = vec![b, t];
        let (w, h) = (1280, 720);
        let loose = render_all(&d, 0.0, w, h)[1].as_ref().unwrap().1;
        assert!(loose[2] > 0.3 * h as f32, "too wide for the box: {loose:?}");
        if let Content::Shape { squeeze, pad, .. } = &mut d.layers[0].content {
            *squeeze = true;
            *pad = 0.01;
        }
        let all = render_all(&d, 0.0, w, h);
        let (bx, tx) = (all[0].as_ref().unwrap().1, all[1].as_ref().unwrap().1);
        let pad = 0.01 * h as f32;
        assert!(tx[0] >= bx[0] + pad - 2.0 && tx[0] + tx[2] <= bx[0] + bx[2] - pad + 2.0, "inside across: {bx:?} {tx:?}");
        assert!(tx[1] >= bx[1] + pad - 2.0 && tx[1] + tx[3] <= bx[1] + bx[3] - pad + 2.0, "inside down: {bx:?} {tx:?}");
        assert!(((tx[0] + tx[2] / 2.0) - (bx[0] + bx[2] / 2.0)).abs() < 2.0, "still in the middle");
        let back = Design::from_text(&d.to_text()).unwrap();
        assert!(matches!(back.layers[0].content, Content::Shape { squeeze: true, fit: false, .. }), "saved");
    }

    /// A layer is called by its label; without one (or with the old automatic
    /// names), by its first line of words, its file, or "Box".
    #[test]
    fn layers_are_called_by_their_label() {
        let mut l = Layer::text("", "Hello there\nsecond", 0.1, 0);
        assert_eq!(l.label(), "Hello there");
        l.name = "Text".into();
        assert_eq!(l.label(), "Hello there");
        l.name = "Main title".into();
        assert_eq!(l.label(), "Main title");
        assert_eq!(Layer::shape("", 0.2, 0.1, 0).label(), "Box");
        assert_eq!(Layer::shape("Panel", 0.2, 0.1, 0).label(), "Panel");
    }

    /// Width / height stretch and a picture's tint and mirror are saved; an
    /// older key line (without them) reads as the layer's own shape.
    #[test]
    fn stretch_tint_and_mirror_are_saved() {
        use super::{Content, Design, Key, Layer};
        let mut d = Design { category: String::new(), name: "t".into(), layers: Vec::new(), len: 3.0, roll: 0.0, sounds: Vec::new() };
        let mut l = Layer::text("Pic", "", 0.1, 0);
        l.content = Content::Picture { path: "C:/x.png".into(), size: 0.4, tint: 0x80FF_0000, flip: true, stretch: true };
        l.keys = vec![Key { sx: 2.0, sy: 0.5, ..Key::default() }];
        d.layers.push(l);
        let back = Design::from_text(&d.to_text()).unwrap();
        assert_eq!(back.layers[0].keys[0].sx, 2.0);
        assert_eq!(back.layers[0].keys[0].sy, 0.5);
        assert!(matches!(back.layers[0].content, Content::Picture { tint: 0x80FF_0000, flip: true, stretch: true, .. }));
        let old = d.to_text().replace(" 2 0.5\n", "\n");
        let old = Design::from_text(&old).unwrap();
        assert_eq!((old.layers[0].keys[0].sx, old.layers[0].keys[0].sy), (1.0, 1.0));
    }

    /// A stretched patch is that much wider / taller, about the same centre.
    #[test]
    fn stretching_keeps_the_centre() {
        let p = super::Patch { x: 100, y: 50, w: 40, h: 20, px: vec![0xFFFF_FFFF; 800] };
        let q = super::stretch_patch(&p, 2.0, 0.5).unwrap();
        assert_eq!((q.w, q.h), (80, 10));
        assert_eq!((q.x + q.w / 2, q.y + q.h / 2), (120, 60));
        assert!(q.px.iter().all(|c| *c == 0xFFFF_FFFF));
    }

    #[test]
    fn glow_shadow_is_a_soft_centred_halo() {
        use super::{render_layer, Content, Layer, Shadow};
        let mut l = Layer::text("a", "I", 0.5, 0xFFFF_FFFF);
        if let Content::Text { shadow, .. } = &mut l.content {
            *shadow = Shadow::GLOW;
        }
        let p = render_layer(&l, 0.0, 400, 400).unwrap();
        // Soft white around the letter: many partial-alpha light pixels.
        let soft = p.px.iter().filter(|c| {
            let a = **c >> 24;
            let (r, g, b) = ((**c >> 16) & 255, (**c >> 8) & 255, **c & 255);
            a > 20 && a < 230 && r > 200 && g > 200 && b > 200
        }).count();
        assert!(soft > 80, "glow halo: {soft}");
        assert_eq!(Shadow::GLOW.distance, 0.0);
        const { assert!(Shadow::GLOW.fade > 0.0 && Shadow::GLOW.on) };
    }

    /// Drop and inner shadows: each lands where its direction and distance put
    /// it, in its colour; both are saved; older files ("shadow=1") open with
    /// the drop shadow as it always was.
    #[test]
    fn drop_and_inner_shadows_render_and_save() {
        use super::{render_layer, Content, Design, Layer, Shadow};
        let make = |drop: Shadow, inner: Shadow| {
            let mut l = Layer::text("a", "I", 0.5, 0xFFFF_FFFF);
            if let Content::Text { shadow, inner: i, .. } = &mut l.content {
                *shadow = drop;
                *i = inner;
            }
            l
        };
        let (w, h) = (400, 400);
        let plain = render_layer(&make(Shadow::DROP, Shadow::INNER), 0.0, w, h).unwrap();
        // A red drop shadow straight down (90 deg), half a letter away: red pixels below the letter.
        let red = Shadow { on: true, color: 0xFFFF_0000, angle: 90.0, distance: 0.5, ..Shadow::DROP };
        let p = render_layer(&make(red, Shadow::INNER), 0.0, w, h).unwrap();
        assert!(p.h > plain.h, "room made for the shadow: {} > {}", p.h, plain.h);
        let reds = |p: &super::Patch, top: bool| {
            p.px.iter().enumerate().filter(|(i, c)| {
                let y = *i as i32 / p.w;
                (if top { y < p.h / 3 } else { y > p.h * 2 / 3 }) && (**c >> 24) > 200 && (**c >> 16 & 255) > 200 && (**c >> 8 & 255) < 60
            }).count()
        };
        assert!(reds(&p, false) > 50, "the shadow is below");
        assert_eq!(reds(&p, true), 0, "and not above");
        // A soft one (fade) has in-between strengths at its edge.
        let soft = Shadow { fade: 0.2, ..red };
        let q = render_layer(&make(soft, Shadow::INNER), 0.0, w, h).unwrap();
        let partial = q.px.iter().filter(|c| { let a = **c >> 24; a > 20 && a < 200 && (**c >> 16 & 255) > 200 }).count();
        assert!(partial > 50, "a soft edge: {partial}");
        // Inner shadow: dark inside the white letter on the side it falls from.
        let dark = Shadow { on: true, color: 0xFF00_0000, angle: 0.0, distance: 0.06, ..Shadow::INNER };
        let r = render_layer(&make(Shadow::DROP, dark), 0.0, w, h).unwrap();
        let darkened = r.px.iter().zip(&plain.px).filter(|(a, b)| (**b >> 24) > 250 && (**b & 0xFF) > 240 && (**a & 0xFF) < 150).count();
        assert!(darkened > 20, "inner shadow inside the letter: {darkened}");
        // Saved and read back; an old file's "shadow=1" is the classic drop shadow.
        let mut d = Design { category: String::new(), name: "t".into(), layers: vec![make(soft, dark)], len: 2.0, roll: 0.0, sounds: Vec::new() };
        let back = Design::from_text(&d.to_text()).unwrap();
        assert_eq!(back.layers[0].content, d.layers[0].content);
        let old = d.to_text().lines().map(|l| if l.starts_with("shadow=") { "shadow=1".to_string() } else if l.starts_with("inner=") { String::new() } else { l.to_string() }).collect::<Vec<_>>().join("
");
        d = Design::from_text(&old).unwrap();
        if let Content::Text { shadow, inner, .. } = &d.layers[0].content {
            assert_eq!(*shadow, Shadow { on: true, ..Shadow::DROP });
            assert!(!inner.on);
        }
    }

    /// A selected word placed on its own: shifted, or at the block's edge;
    /// it follows typing and is saved.
    #[test]
    fn selected_words_shift_align_follow_and_save() {
        use super::{follow_spans, render_layer, Content, Design, Layer, Span};
        let with = |spans: Vec<Span>| {
            let mut l = Layer::text("a", "aaa bbb ccc", 0.1, 0xFFFF_FFFF);
            if let Content::Text { spans: sp, .. } = &mut l.content {
                *sp = spans;
            }
            l
        };
        let plain = render_layer(&with(vec![]), 0.0, 640, 360).expect("text draws");
        // "ccc" two letter sizes to the right: the block grows on the right by about that.
        let shifted = render_layer(&with(vec![Span { a: 8, b: 11, align: 3, shift: 2.0 }]), 0.0, 640, 360).unwrap();
        let em = 0.1 * 360.0;
        assert!((shifted.w - plain.w) as f32 > 1.5 * em, "{} vs {}", shifted.w, plain.w);
        // "aaa" lifted out to the right edge: it draws differently, and the rest of
        // the line keeps its room beside it (never under it).
        let lifted = render_layer(&with(vec![Span { a: 0, b: 3, align: 2, shift: 0.0 }]), 0.0, 640, 360).unwrap();
        assert!(lifted.w >= plain.w - 2 && lifted.px != plain.px, "{} vs {}", lifted.w, plain.w);
        // A short line over "Testing" (left) and "Things" (right): the block
        // widens so both fit side by side with a space between, as wide as the
        // words written out on one line.
        let mut two = Layer::text("a", "Hi\nTesting Things", 0.1, 0xFFFF_FFFF);
        if let Content::Text { spans, .. } = &mut two.content {
            *spans = vec![Span { a: 3, b: 10, align: 0, shift: 0.0 }, Span { a: 11, b: 17, align: 2, shift: 0.0 }];
        }
        let split = render_layer(&two, 0.0, 640, 360).unwrap();
        let one = render_layer(&Layer::text("a", "Testing Things", 0.1, 0xFFFF_FFFF), 0.0, 640, 360).unwrap();
        assert!(split.w >= one.w - 2, "{} vs {}", split.w, one.w);
        // Typing before a word moves its span; deleting into it shrinks it; deleting it all removes it.
        let mut sp = vec![Span { a: 4, b: 7, align: 1, shift: 0.0 }];
        follow_spans(&mut sp, "aaa bbb ccc", "xx aaa bbb ccc");
        assert_eq!((sp[0].a, sp[0].b), (7, 10));
        follow_spans(&mut sp, "xx aaa bbb ccc", "xx aaa bb ccc");
        assert_eq!((sp[0].a, sp[0].b), (7, 9));
        follow_spans(&mut sp, "xx aaa bb ccc", "xx aaa  ccc");
        assert!(sp.is_empty());
        // Saved and read back.
        let d = Design { category: String::new(), name: "t".into(), layers: vec![with(vec![Span { a: 8, b: 11, align: 0, shift: -0.5 }])], len: 3.0, roll: 0.0, sounds: Vec::new() };
        let back = Design::from_text(&d.to_text()).unwrap();
        let Content::Text { spans, .. } = &back.layers[0].content else { panic!("text") };
        assert_eq!(spans, &vec![Span { a: 8, b: 11, align: 0, shift: -0.5 }]);
    }

    #[test]
    fn line_formatting_saves() {
        let mut l = super::Layer::text("a", "Left
Right", 0.1, 0xFFFF_FFFF);
        if let super::Content::Text { lines, .. } = &mut l.content {
            *lines = vec![(0, -0.5), (2, 0.25)];
        }
        let d = super::Design { category: String::new(), name: "t".into(), layers: vec![l], len: 3.0, roll: 0.0, sounds: Vec::new() };
        let back = super::Design::from_text(&d.to_text()).unwrap();
        let super::Content::Text { lines, .. } = &back.layers[0].content else { panic!("text") };
        assert_eq!(lines, &vec![(0u8, -0.5f32), (2, 0.25)]);
    }

    #[test]
        fn keyframed_colour_blends_and_title_sounds_save() {
        let mut l = super::Layer::text("a", "Hi", 0.1, 0xFFFF_FFFF);
        l.keys = vec![super::Key { t: 0.0, color: 0xFFFF_0000, ease: super::Ease::Linear, ..Default::default() }, super::Key { t: 2.0, color: 0xFF00_00FF, ..Default::default() }];
        let mid = l.state(1.0).color;
        assert!((mid >> 16) & 255 > 60 && mid & 255 > 60, "between red and blue: {mid:08X}");
        // No keyframe colour: the layer's own.
        let plain = super::Layer::text("a", "Hi", 0.1, 0xFFFF_FFFF);
        assert_eq!(plain.state(0.5).color, 0);
        let mut d = super::Design { category: String::new(), name: "t".into(), layers: vec![l], len: 3.0, roll: 0.0, sounds: Vec::new() };
        d.sounds.push(super::TitleSound { t: 0.5, name: "Whoosh up.wav".into(), db: -6.0 });
        let back = super::Design::from_text(&d.to_text()).unwrap();
        assert_eq!(back.sounds, d.sounds);
        assert_eq!(back.layers[0].keys[1].color, 0xFF00_00FF);
    }

    #[test]
    fn a_credits_roll_is_as_long_as_its_lines() {
        let mut d = super::template_presets().into_iter().find(|d| d.roll > 0.0).expect("credits");
        let short = d.len;
        if let super::Content::Text { text, .. } = &mut d.layers[0].content {
            *text = format!("{text}\nOne more\nAnd another\nAnd a third");
        }
        d.fit_roll();
        assert!(d.len > short + 1.0, "{} vs {short}", d.len);
        let k = &d.layers[0].keys;
        assert!(k[0].y > 1.0 && k[1].y < 0.0, "starts below the frame, ends above it");
        assert!((k[1].t - d.len).abs() < 1e-6);
        // Saved and read back, it is still a roll.
        let back = super::Design::from_text(&d.to_text()).unwrap();
        assert_eq!(back.roll, d.roll);
    }

    #[test]
    fn rotation_turns_and_keeps_centre() {
        // A wide bar turned 90 degrees becomes a tall bar about the same centre.
        let p = super::Patch { x: 100, y: 50, w: 40, h: 10, px: vec![0xFFFF_0000; 400] };
        let r = super::rotate_patch(&p, 90.0);
        assert!(r.h > r.w, "{}x{}", r.w, r.h);
        let (cx, cy) = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
        assert!((cx - 120.0).abs() <= 1.0 && (cy - 55.0).abs() <= 1.0);
        let solid = r.px.iter().filter(|&&c| c >> 24 > 250).count();
        assert!((solid as i32 - 400).abs() < 60, "{solid}");
        assert!(r.px.iter().all(|&c| c >> 24 == 0 || c & 0xFFFFFF == 0xFF0000));
        // Saved and read back.
        let mut d = super::Design { category: String::new(), name: "t".into(), layers: vec![super::Layer::text("a", "Hi", 0.1, 0xFFFF_FFFF)], len: 2.0, roll: 0.0, sounds: Vec::new() };
        d.layers[0].keys[0].rot = 33.0;
        let back = super::Design::from_text(&d.to_text()).unwrap();
        assert_eq!(back.layers[0].keys[0].rot, 33.0);
    }

    use super::*;

    #[test]
    fn keyframes_ease_between_and_designs_save_and_load() {
        let d = &builtin_presets()[0];
        let l = &d.layers[0];
        assert!(l.state(0.0).x < 0.0, "starts off the left edge");
        assert!((l.state(0.7).x - 0.5).abs() < 1e-6, "in place at 0.7 s");
        assert!(l.state(0.35).x > 0.05, "ease-out moves fast first: {}", l.state(0.35).x);
        let back = Design::from_text(&d.to_text()).unwrap();
        assert_eq!(&back, d);
        // Renders into a frame: something over the middle at 1 s, nothing at the very start corner.
        let (w, h) = (320usize, 180usize);
        let mut f = vec![60u8; w * h * 3 / 2];
        render(d, 1.0, w as i32, h as i32).iter().for_each(|p| blend_patch_i420(&mut f, w, h, p));
        let mid = &f[(h / 2 - 8) * w..(h / 2 + 8) * w];
        assert!(mid.iter().any(|v| *v > 180), "white letters drawn");
        assert_eq!(f[0], 60);
    }

    #[test]
    fn thumbnail_preset_outlines_in_base_black() {
        let thumb = builtin_presets().into_iter().find(|d| d.name == "Thumbnail").expect("Thumbnail preset");
        let Content::Text { outline, .. } = &thumb.layers[0].content else { panic!("text") };
        assert_eq!(*outline, BASE_BLACK);
        assert_eq!(BASE_BLACK & 0x00FF_FFFF, 0x000A_120E);
    }
}

/// Characters a..b of a text layer (counted in the whole text, b not
/// included, within one line) placed on their own: `align` 0 / 1 / 2 puts
/// them at the left edge, centre or right edge of the text block on their
/// line (the rest of the line closes up), 3 leaves them in the line;
/// `shift` moves them sideways in letter sizes (- left, + right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub a: usize,
    pub b: usize,
    pub align: u8,
    pub shift: f32,
}

/// Spans after the text changed from `old` to `new` (one edit): those after
/// the edit move with it, those it touches grow or shrink, emptied ones go.
pub fn follow_spans(spans: &mut Vec<Span>, old: &str, new: &str) {
    let (o, n): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let pre = o.iter().zip(&n).take_while(|(x, y)| x == y).count();
    let max_suf = o.len().min(n.len()) - pre;
    let suf = o.iter().rev().zip(n.iter().rev()).take(max_suf).take_while(|(x, y)| x == y).count();
    let (old_end, new_end) = (o.len() - suf, n.len() - suf);
    let map = |p: usize, is_end: bool| -> usize {
        if p < pre || (p == pre && !is_end) {
            p
        } else if p >= old_end {
            p - old_end + new_end
        } else if is_end {
            new_end
        } else {
            pre
        }
    };
    for sp in spans.iter_mut() {
        sp.a = map(sp.a, false);
        sp.b = map(sp.b, true);
    }
    // Emptied, or now across a line break: gone.
    spans.retain(|sp| sp.b > sp.a && sp.b <= n.len() && !n[sp.a..sp.b].contains(&'\n'));
}
