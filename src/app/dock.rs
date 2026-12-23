// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Docking model.
//!
//! The workspace is two rows:
//!   upper:  | Field 1 (Left) | Field 2 (Center) | Field 3 (Right) |
//!   lower:  | Bottom 1       | Bottom 2         | Bottom 3        |
//!
//! Each field can be divided into sections (up to `MAX_PARTS`), side by side
//! or stacked: a tab dropped on the edge of a field's content makes a new
//! section there. A section exists only while it holds at least one tab (a
//! field with none is gone). Tabs can be dragged between sections; missing
//! fields can be re-created by dropping onto the window edges (Field 1 / 3),
//! the top-centre circle (Field 2) or the bottom strip / lower-row zones
//! (Bottom 1-3).

use super::panels::PanelId;
use crate::gfx::{font, Rect};
use crate::ui::Metrics;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Left,
    Center,
    Right,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl Slot {
    pub const ALL: [Slot; 6] =
        [Slot::Left, Slot::Center, Slot::Right, Slot::BottomLeft, Slot::BottomCenter, Slot::BottomRight];
    pub const UPPER: [Slot; 3] = [Slot::Left, Slot::Center, Slot::Right];
    pub const LOWER: [Slot; 3] = [Slot::BottomLeft, Slot::BottomCenter, Slot::BottomRight];

    pub fn index(self) -> usize {
        self as usize
    }
    pub fn name(self) -> &'static str {
        match self {
            Slot::Left => "Field 1",
            Slot::Center => "Field 2",
            Slot::Right => "Field 3",
            Slot::BottomLeft => "Bottom 1",
            Slot::BottomCenter => "Bottom 2",
            Slot::BottomRight => "Bottom 3",
        }
    }
}

/// Panels used while watching the picture (tracking boxes on it, colour,
/// captions over it, reviewing cuts): with "Panels follow their work" on they
/// never open as a tab covering the Timeline Preview.
pub const WORKS_ON_PICTURE: [PanelId; 4] = [PanelId::Tracking, PanelId::Effects, PanelId::Transcript, PanelId::Areas];

/// The most sections one field can be divided into.
pub const MAX_PARTS: usize = 6;

/// A section of a field: the field and which of its sections (from the left
/// or the top).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub slot: Slot,
    pub part: usize,
}

impl Place {
    pub const fn of(slot: Slot) -> Place {
        Place { slot, part: 0 }
    }
    /// A number for ids (unique per section).
    pub fn key(self) -> usize {
        self.slot.index() * 8 + self.part
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Field {
    pub tabs: Vec<PanelId>,
    pub active: usize,
}

static NO_FIELD: Field = Field { tabs: Vec::new(), active: 0 };

impl Field {
    pub fn active_panel(&self) -> Option<PanelId> {
        self.tabs.get(self.active.min(self.tabs.len().saturating_sub(1))).copied()
    }
    fn remove(&mut self, p: PanelId) -> Option<usize> {
        let i = self.tabs.iter().position(|t| *t == p)?;
        self.tabs.remove(i);
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        Some(i)
    }
}

/// One of the six fields: its sections, their sizes, and which way they are
/// divided.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Region {
    pub parts: Vec<Field>,
    pub weights: Vec<f32>,
    /// Sections side by side (else stacked).
    pub across: bool,
}

impl Region {
    fn visible(&self) -> bool {
        self.parts.iter().any(|f| !f.tabs.is_empty())
    }
    /// Sections with no tabs go (the others share their room).
    fn tidy(&mut self) {
        self.weights.resize(self.parts.len(), 1.0);
        let mut i = 0;
        while i < self.parts.len() {
            if self.parts[i].tabs.is_empty() {
                self.parts.remove(i);
                self.weights.remove(i);
            } else {
                i += 1;
            }
        }
        if self.parts.len() < 2 {
            self.weights = vec![1.0; self.parts.len()];
        }
        // Shares of the field (summing to 1).
        let sum: f32 = self.weights.iter().sum();
        if sum > 0.0 {
            for w in self.weights.iter_mut() {
                *w /= sum;
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SplitKind {
    /// Between two neighbouring fields in the same row.
    Col { a: Slot, b: Slot, px_per_weight: f32 },
    /// Between the upper and lower rows.
    Row { avail_h: i32 },
    /// Between sections `a` and `a + 1` of a field (`across`: side by side).
    Part { slot: Slot, a: usize, across: bool, px_per_weight: f32 },
}

impl SplitKind {
    /// The same splitter (sizes aside).
    pub fn same(&self, o: &SplitKind) -> bool {
        match (self, o) {
            (SplitKind::Row { .. }, SplitKind::Row { .. }) => true,
            (SplitKind::Col { a, b, .. }, SplitKind::Col { a: a2, b: b2, .. }) => a == a2 && b == b2,
            (SplitKind::Part { slot, a, .. }, SplitKind::Part { slot: s2, a: a2, .. }) => slot == s2 && a == a2,
            _ => false,
        }
    }
    /// A bar across (dragged up and down).
    pub fn horizontal_bar(&self) -> bool {
        matches!(self, SplitKind::Row { .. } | SplitKind::Part { across: false, .. })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Splitter {
    pub rect: Rect,
    pub kind: SplitKind,
}

#[derive(Clone, Debug, Default)]
pub struct DockLayout {
    /// Each section shown and where.
    pub fields: Vec<(Place, Rect)>,
    pub splitters: Vec<Splitter>,
    pub upper: Option<Rect>,
    pub lower: Option<Rect>,
    pub workspace: Rect,
}

impl DockLayout {
    pub fn rect(&self, p: Place) -> Option<Rect> {
        self.fields.iter().find(|(q, _)| *q == p).map(|(_, r)| *r)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TabDrag {
    pub panel: PanelId,
    pub start: (i32, i32),
    /// Becomes true once the pointer moved past the drag threshold.
    pub active: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct SplitDrag {
    pub kind: SplitKind,
    pub start: (i32, i32),
    pub w_a: f32,
    pub w_b: f32,
    pub upper: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropShape {
    /// Drop into an existing field (highlight its rect).
    Field(Rect),
    /// Insert at a specific tab position (vertical marker).
    TabMarker(Rect),
    /// Create a missing field from an edge zone.
    Edge(Rect),
    /// Create Field 2 / Bottom 2 from a circle zone (centre x, y, radius).
    Circle(i32, i32, i32),
    /// A new section by a field's edge (the room it would take).
    Split(Rect),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropTarget {
    pub place: Place,
    pub index: usize,
    pub shape: DropShape,
    /// A new section: made at `place.part` (the others move along), the field
    /// then divided side by side (true) or stacked.
    pub split: Option<bool>,
}

pub struct Dock {
    pub regions: [Region; 6],
    pub weights: [f32; 6],
    /// Fraction of the workspace height given to the upper row.
    pub upper_frac: f32,
    /// Where each panel lives / last lived (used when re-showing it).
    pub home: [Place; PanelId::COUNT],
    pub drag: Option<TabDrag>,
    pub split_drag: Option<SplitDrag>,
    pub focus: Place,
    /// The timeline lanes this layout turns on when it is chosen
    /// (`editor::LANES` order; None: left as they are).
    pub lanes: Option<[bool; 4]>,
    /// The Effects panel's tab it opens on (0 Video, 1 Colour, 2 Audio; None: as it is).
    pub fx_tab: Option<u8>,
}

impl Dock {
    /// Nothing in any field (the sizes as usual).
    fn empty() -> Dock {
        Dock {
            regions: Default::default(),
            weights: [0.20, 0.58, 0.22, 0.16, 0.68, 0.16],
            upper_frac: 0.62,
            home: default_homes(),
            drag: None,
            split_drag: None,
            focus: Place::of(Slot::Center),
            lanes: None,
            fx_tab: None,
        }
    }

    /// Field `s` in sections (`across`: side by side, else stacked), each its
    /// panels and its share of the field.
    fn put_parts(&mut self, s: Slot, across: bool, parts: &[(&[PanelId], f32)]) {
        let r = &mut self.regions[s.index()];
        r.parts.clear();
        r.weights.clear();
        r.across = across;
        for (i, (ps, w)) in parts.iter().enumerate() {
            r.parts.push(Field { tabs: ps.to_vec(), active: 0 });
            r.weights.push(*w);
            for p in ps.iter() {
                self.home[p.index()] = Place { slot: s, part: i };
            }
        }
        r.tidy();
    }

    /// Puts `ps` in field `s`'s first section.
    fn put(&mut self, s: Slot, ps: &[PanelId]) {
        let r = &mut self.regions[s.index()];
        if r.parts.is_empty() {
            r.parts.push(Field::default());
            r.weights = vec![1.0];
        }
        for p in ps {
            r.parts[0].tabs.push(*p);
            self.home[p.index()] = Place::of(s);
        }
    }
}

impl Default for Dock {
    fn default() -> Self {
        let mut d = Dock::empty();
        d.put(Slot::Left, &[PanelId::MediaLibrary, PanelId::Effects, PanelId::Transitions, PanelId::Titles]);
        d.put(Slot::Center, &[PanelId::TimelinePreview, PanelId::MediaPreview, PanelId::Tracking]);
        d.put(Slot::Right, &[PanelId::Inspector, PanelId::History, PanelId::Transcript, PanelId::Areas]);
        // (The tools are on the timeline bar; the Tools panel, with the less used
        // tools and actions, is in View and comes back bottom left.)
        d.put(Slot::BottomCenter, &[PanelId::Timeline]);
        d.put(Slot::BottomRight, &[PanelId::AudioMeters]);
        d.home[PanelId::Tools.index()] = Place::of(Slot::BottomLeft);
        d
    }
}

impl Dock {
    pub fn region(&self, s: Slot) -> &Region {
        &self.regions[s.index()]
    }
    pub fn field(&self, p: Place) -> &Field {
        self.regions[p.slot.index()].parts.get(p.part).unwrap_or(&NO_FIELD)
    }
    fn field_mut(&mut self, p: Place) -> Option<&mut Field> {
        self.regions[p.slot.index()].parts.get_mut(p.part)
    }
    pub fn visible(&self, s: Slot) -> bool {
        self.regions[s.index()].visible()
    }
    /// Every section there is.
    pub fn places(&self) -> Vec<Place> {
        Slot::ALL.into_iter().flat_map(|s| (0..self.region(s).parts.len()).map(move |part| Place { slot: s, part })).collect()
    }
    pub fn find(&self, p: PanelId) -> Option<Place> {
        self.places().into_iter().find(|q| self.field(*q).tabs.contains(&p))
    }
    pub fn is_shown(&self, p: PanelId) -> bool {
        self.find(p).is_some()
    }
    /// A section's name: "Field 1", or "Field 1, section 2" in a divided field.
    pub fn place_name(&self, p: Place) -> String {
        if self.region(p.slot).parts.len() > 1 {
            format!("{}, section {}", p.slot.name(), p.part + 1)
        } else {
            p.slot.name().to_string()
        }
    }

    /// Empty sections go; the focus and the panels' homes follow the
    /// sections that moved up.
    fn tidy(&mut self) {
        for s in Slot::ALL {
            let r = &mut self.regions[s.index()];
            let gone: Vec<usize> = (0..r.parts.len()).filter(|i| r.parts[*i].tabs.is_empty()).collect();
            r.tidy();
            if gone.is_empty() {
                continue;
            }
            let n = r.parts.len();
            let fix = |p: &mut Place| {
                if p.slot == s {
                    let below = gone.iter().filter(|g| **g < p.part).count();
                    p.part = (p.part - below).min(n.saturating_sub(1));
                }
            };
            fix(&mut self.focus);
            for h in self.home.iter_mut() {
                fix(h);
            }
        }
    }

    pub fn hide(&mut self, p: PanelId) {
        if let Some(q) = self.find(p) {
            if let Some(f) = self.field_mut(q) {
                f.remove(p);
            }
            self.home[p.index()] = q;
            self.tidy();
        }
    }

    pub fn show(&mut self, p: PanelId) {
        if let Some(q) = self.find(p) {
            self.activate(q, p);
            return;
        }
        let h = self.home[p.index()];
        let r = &mut self.regions[h.slot.index()];
        if r.parts.is_empty() {
            r.parts.push(Field::default());
            r.weights = vec![1.0];
        }
        let q = Place { slot: h.slot, part: h.part.min(r.parts.len() - 1) };
        let f = &mut r.parts[q.part];
        f.tabs.push(p);
        f.active = f.tabs.len() - 1;
        self.home[p.index()] = q;
        self.focus = q;
    }

    /// Shows `p`, and (a panel that works on the picture) if that put it as a
    /// tab over the Timeline Preview, gives it a section of its own beside the
    /// preview instead, so the picture stays in view. True when it did.
    pub fn show_beside_picture(&mut self, p: PanelId) -> bool {
        self.show(p);
        if !WORKS_ON_PICTURE.contains(&p) {
            return false;
        }
        let (Some(at), Some(pv)) = (self.find(p), self.find(PanelId::TimelinePreview)) else { return false };
        let r = self.region(at.slot);
        if at != pv || r.parts.len() >= MAX_PARTS {
            return false;
        }
        let across = if r.parts.len() < 2 { true } else { r.across };
        self.split_panel(p, Place { slot: at.slot, part: at.part + 1 }, across);
        // The preview in front in its own section again.
        if let Some(q) = self.find(PanelId::TimelinePreview) {
            if let Some(f) = self.field_mut(q) {
                if let Some(i) = f.tabs.iter().position(|t| *t == PanelId::TimelinePreview) {
                    f.active = i;
                }
            }
        }
        if let Some(q) = self.find(p) {
            self.focus = q;
        }
        true
    }

    /// The Media Preview is in use: in front in the field last worked in.
    pub fn media_preview_in_use(&self) -> bool {
        self.find(PanelId::MediaPreview).is_some_and(|q| q == self.focus && self.field(q).active_panel() == Some(PanelId::MediaPreview))
    }

    /// Something is done on the timeline: a Media Preview in front of the
    /// Timeline Preview makes way for it. (Subject / tracking stays: it plays
    /// the timeline itself. The focus stays where it is.)
    pub fn preview_the_timeline(&mut self) -> bool {
        let Some(q) = self.find(PanelId::TimelinePreview) else { return false };
        if self.field(q).active_panel() != Some(PanelId::MediaPreview) {
            return false;
        }
        if let Some(f) = self.field_mut(q) {
            f.active = f.tabs.iter().position(|t| *t == PanelId::TimelinePreview).unwrap_or(f.active);
        }
        true
    }

    pub fn activate(&mut self, q: Place, p: PanelId) {
        if let Some(f) = self.field_mut(q) {
            if let Some(i) = f.tabs.iter().position(|t| *t == p) {
                f.active = i;
            }
        }
        self.focus = q;
    }

    /// Move `panel` into `to` at tab position `index`.
    pub fn move_panel(&mut self, panel: PanelId, to: Place, index: usize) {
        let Some(from) = self.find(panel) else { return };
        let removed_at = self.field_mut(from).and_then(|f| f.remove(panel));
        let mut idx = index;
        if from == to {
            if let Some(r) = removed_at {
                if r < idx {
                    idx -= 1;
                }
            }
        }
        let r = &mut self.regions[to.slot.index()];
        if r.parts.is_empty() {
            r.parts.push(Field::default());
            r.weights = vec![1.0];
        }
        let to = Place { slot: to.slot, part: to.part.min(r.parts.len() - 1) };
        let f = &mut r.parts[to.part];
        let idx = idx.min(f.tabs.len());
        f.tabs.insert(idx, panel);
        f.active = idx;
        self.home[panel.index()] = to;
        self.focus = to;
        self.tidy();
    }

    /// Moves `panel` into a new section of `at.slot`, made at `at.part` (the
    /// sections from there move along), the field divided side by side
    /// (`across`) or stacked. The new section gets an even share (sections of
    /// one size stay so: two halves become three thirds).
    pub fn split_panel(&mut self, panel: PanelId, at: Place, across: bool) {
        let Some(from) = self.find(panel) else { return };
        if let Some(f) = self.field_mut(from) {
            f.remove(panel);
        }
        // (The emptied section stays until the new one is in, so places hold.)
        let r = &mut self.regions[at.slot.index()];
        r.weights.resize(r.parts.len(), 1.0);
        if r.parts.len() >= MAX_PARTS {
            // Full: into the nearest section instead.
            let q = Place { slot: at.slot, part: at.part.min(r.parts.len() - 1) };
            let f = &mut r.parts[q.part];
            f.tabs.push(panel);
            f.active = f.tabs.len() - 1;
            self.home[panel.index()] = q;
            self.focus = q;
            self.tidy();
            return;
        }
        let part = at.part.min(r.parts.len());
        let w = if r.weights.is_empty() { 1.0 } else { r.weights.iter().sum::<f32>() / r.weights.len() as f32 };
        r.parts.insert(part, Field { tabs: vec![panel], active: 0 });
        r.weights.insert(part, w);
        if r.parts.len() == 2 || r.parts.len() == 1 {
            r.across = across;
        }
        // Places after the new section in this field move along by one.
        let bump = |p: &mut Place| {
            if p.slot == at.slot && p.part >= part {
                p.part += 1;
            }
        };
        bump(&mut self.focus);
        for h in self.home.iter_mut() {
            bump(h);
        }
        let q = Place { slot: at.slot, part };
        self.home[panel.index()] = q;
        self.focus = q;
        self.tidy();
    }

    // ----- layout ------------------------------------------------------------

    pub fn layout(&self, ws: Rect, m: &Metrics) -> DockLayout {
        let mut out = DockLayout { workspace: ws, ..Default::default() };
        let up = Slot::UPPER.iter().any(|s| self.visible(*s));
        let lo = Slot::LOWER.iter().any(|s| self.visible(*s));
        let sp = m.splitter;
        let (upper, lower) = match (up, lo) {
            (true, true) => {
                let avail = (ws.h - sp).max(0);
                let min_h = (90 * m.s).min(avail / 2);
                let uh = ((avail as f32 * self.upper_frac) as i32).clamp(min_h.min(avail / 2), (avail - min_h).max(avail / 2));
                let u = Rect::new(ws.x, ws.y, ws.w, uh);
                let l = Rect::new(ws.x, ws.y + uh + sp, ws.w, avail - uh);
                out.splitters.push(Splitter {
                    rect: Rect::new(ws.x, u.bottom(), ws.w, sp),
                    kind: SplitKind::Row { avail_h: avail },
                });
                (Some(u), Some(l))
            }
            (true, false) => (Some(ws), None),
            (false, true) => (None, Some(ws)),
            (false, false) => (None, None),
        };
        out.upper = upper;
        out.lower = lower;
        if let Some(r) = upper {
            self.layout_row(r, &Slot::UPPER, sp, m, &mut out);
        }
        if let Some(r) = lower {
            self.layout_row(r, &Slot::LOWER, sp, m, &mut out);
        }
        out
    }

    fn layout_row(&self, r: Rect, slots: &[Slot; 3], sp: i32, m: &Metrics, out: &mut DockLayout) {
        let vis: Vec<Slot> = slots.iter().copied().filter(|s| self.visible(*s)).collect();
        if vis.is_empty() {
            return;
        }
        let n = vis.len() as i32;
        let avail = (r.w - sp * (n - 1)).max(0);
        let total: f32 = vis.iter().map(|s| self.weights[s.index()]).sum::<f32>().max(0.001);
        let ppw = avail as f32 / total;
        let mut x = r.x;
        let min_w = (60 * m.s).min(avail / n);
        for (i, s) in vis.iter().enumerate() {
            let w = if i as i32 == n - 1 {
                r.right() - x
            } else {
                ((self.weights[s.index()] * ppw) as i32).max(min_w)
            };
            self.layout_parts(*s, Rect::new(x, r.y, w, r.h), sp, m, out);
            x += w;
            if (i as i32) < n - 1 {
                out.splitters.push(Splitter {
                    rect: Rect::new(x, r.y, sp, r.h),
                    kind: SplitKind::Col { a: *s, b: vis[i + 1], px_per_weight: ppw },
                });
                x += sp;
            }
        }
    }

    /// A field's sections in its rect `r`, with splitters between them.
    fn layout_parts(&self, s: Slot, r: Rect, sp: i32, m: &Metrics, out: &mut DockLayout) {
        let reg = self.region(s);
        let n = reg.parts.len();
        if n <= 1 {
            out.fields.push((Place::of(s), r));
            return;
        }
        let len = if reg.across { r.w } else { r.h };
        let avail = (len - sp * (n as i32 - 1)).max(0);
        let ws: Vec<f32> = (0..n).map(|i| reg.weights.get(i).copied().unwrap_or(1.0).max(0.001)).collect();
        let total: f32 = ws.iter().sum();
        let ppw = avail as f32 / total;
        let min = (48 * m.s).min(avail / n as i32);
        let mut at = if reg.across { r.x } else { r.y };
        let end = if reg.across { r.right() } else { r.bottom() };
        for (i, w) in ws.iter().enumerate() {
            // Each keeps room for the ones after it.
            let left_after = (n - 1 - i) as i32 * (min + sp);
            let size = if i == n - 1 { end - at } else { ((w * ppw) as i32).max(min).min(end - at - left_after) };
            let rect = if reg.across { Rect::new(at, r.y, size, r.h) } else { Rect::new(r.x, at, r.w, size) };
            out.fields.push((Place { slot: s, part: i }, rect));
            at += size;
            if i < n - 1 {
                let bar = if reg.across { Rect::new(at, r.y, sp, r.h) } else { Rect::new(r.x, at, r.w, sp) };
                out.splitters.push(Splitter { rect: bar, kind: SplitKind::Part { slot: s, a: i, across: reg.across, px_per_weight: ppw } });
                at += sp;
            }
        }
    }

    pub fn begin_split(&mut self, sp: &Splitter, mouse: (i32, i32)) {
        let (w_a, w_b) = match sp.kind {
            SplitKind::Col { a, b, .. } => (self.weights[a.index()], self.weights[b.index()]),
            SplitKind::Row { .. } => (0.0, 0.0),
            SplitKind::Part { slot, a, .. } => {
                let w = &self.region(slot).weights;
                (w.get(a).copied().unwrap_or(1.0), w.get(a + 1).copied().unwrap_or(1.0))
            }
        };
        self.split_drag = Some(SplitDrag { kind: sp.kind, start: mouse, w_a, w_b, upper: self.upper_frac });
    }

    pub fn update_split(&mut self, mouse: (i32, i32), m: &Metrics) {
        let Some(d) = self.split_drag else { return };
        // Two neighbours share their room: the one before gets `dw` more.
        let share = |d: &SplitDrag, moved: i32, ppw: f32, min_px: i32| -> Option<(f32, f32)> {
            if ppw <= 0.0 {
                return None;
            }
            let dw = moved as f32 / ppw;
            let min_w = min_px as f32 / ppw;
            let sum = d.w_a + d.w_b;
            let na = (d.w_a + dw).clamp(min_w.min(sum / 2.0), (sum - min_w).max(sum / 2.0));
            Some((na, sum - na))
        };
        match d.kind {
            SplitKind::Col { a, b, px_per_weight } => {
                if let Some((na, nb)) = share(&d, mouse.0 - d.start.0, px_per_weight, 120 * m.s) {
                    self.weights[a.index()] = na;
                    self.weights[b.index()] = nb;
                }
            }
            SplitKind::Row { avail_h } => {
                if avail_h <= 0 {
                    return;
                }
                let df = (mouse.1 - d.start.1) as f32 / avail_h as f32;
                self.upper_frac = (d.upper + df).clamp(0.15, 0.88);
            }
            SplitKind::Part { slot, a, across, px_per_weight } => {
                let moved = if across { mouse.0 - d.start.0 } else { mouse.1 - d.start.1 };
                if let Some((na, nb)) = share(&d, moved, px_per_weight, 60 * m.s) {
                    let w = &mut self.regions[slot.index()].weights;
                    if a + 1 < w.len() {
                        w[a] = na;
                        w[a + 1] = nb;
                    }
                }
            }
        }
    }

    // ----- tab bar geometry -------------------------------------------------

    /// Rectangles of each tab button in a section's tab bar. Tabs that do not
    /// fit on the current row wrap onto a new row (stacked tab buttons).
    pub fn tab_rects(&self, p: Place, field: Rect, m: &Metrics) -> Vec<Rect> {
        let f = self.field(p);
        let start = field.x + m.s;
        let bar_w = (field.w - 2 * m.s).max(1);
        let mut x = start;
        let mut y = field.y;
        let mut out = Vec::with_capacity(f.tabs.len());
        for p in &f.tabs {
            let w = (font::measure(p.title(), m.s) + 36 * m.s).min(bar_w);
            if x > start && x + w > start + bar_w {
                x = start;
                y += m.tab_h;
            }
            out.push(Rect::new(x, y, w, m.tab_h));
            x += w;
        }
        out
    }

    /// Height of a field's tab bar (grows when tabs wrap).
    pub fn tab_bar_h(tabs: &[Rect], field: Rect, m: &Metrics) -> i32 {
        tabs.last().map(|r| r.bottom() - field.y).unwrap_or(m.tab_h).max(m.tab_h)
    }

    // ----- drop targets -------------------------------------------------------

    /// Centre + radius of the "create Field 2" circle (only when Field 2 is missing).
    pub fn center_circle(&self, lay: &DockLayout, m: &Metrics) -> Option<(i32, i32, i32)> {
        if self.visible(Slot::Center) {
            return None;
        }
        let ws = lay.workspace;
        let r = m.drop_circle_r;
        Some((ws.cx(), ws.y + r + 3 * m.pad, r))
    }

    /// Centre circle for Bottom 2 when the lower row exists but its centre is missing.
    pub fn bottom_circle(&self, lay: &DockLayout, m: &Metrics) -> Option<(i32, i32, i32)> {
        if self.visible(Slot::BottomCenter) {
            return None;
        }
        let lower = lay.lower?;
        // If the lower row fills the whole workspace, keep clear of the Field 2 circle.
        let top = if lay.upper.is_some() {
            lower.y
        } else {
            lower.y + (lower.h as f32 * self.upper_frac) as i32
        };
        let r = (m.drop_circle_r * 3 / 4).min(lower.h / 2 - m.pad).max(8 * m.s);
        Some((lower.cx(), top + r + 2 * m.pad, r))
    }

    /// Edge zones that would create a missing field.
    pub fn edge_zones(&self, lay: &DockLayout, m: &Metrics) -> Vec<(Slot, Rect)> {
        let ws = lay.workspace;
        let ez = m.edge_zone.min(ws.w / 6);
        let mut v = Vec::new();
        let upper_band = lay.upper.unwrap_or_else(|| {
            Rect::new(ws.x, ws.y, ws.w, (ws.h as f32 * self.upper_frac) as i32)
        });
        if !self.visible(Slot::Left) {
            v.push((Slot::Left, Rect::new(ws.x, upper_band.y, ez, upper_band.h)));
        }
        if !self.visible(Slot::Right) {
            v.push((Slot::Right, Rect::new(ws.right() - ez, upper_band.y, ez, upper_band.h)));
        }
        match lay.lower {
            Some(lower) if lay.upper.is_some() => {
                if !self.visible(Slot::BottomLeft) {
                    v.push((Slot::BottomLeft, Rect::new(ws.x, lower.y, ez, lower.h)));
                }
                if !self.visible(Slot::BottomRight) {
                    v.push((Slot::BottomRight, Rect::new(ws.right() - ez, lower.y, ez, lower.h)));
                }
            }
            Some(_) => {
                // Only the lower row exists: it fills the workspace, so put its
                // edge zones in the bottom portion to not collide with upper ones.
                let band = Rect::new(ws.x, upper_band.bottom(), ws.w, ws.bottom() - upper_band.bottom());
                if !self.visible(Slot::BottomLeft) {
                    v.push((Slot::BottomLeft, Rect::new(ws.x, band.y, ez, band.h)));
                }
                if !self.visible(Slot::BottomRight) {
                    v.push((Slot::BottomRight, Rect::new(ws.right() - ez, band.y, ez, band.h)));
                }
            }
            None => {
                // No lower row at all: a strip along the bottom, split in thirds.
                let strip = Rect::new(ws.x + ez, ws.bottom() - ez, ws.w - 2 * ez, ez);
                let third = strip.w / 3;
                v.push((Slot::BottomLeft, Rect::new(strip.x, strip.y, third, strip.h)));
                v.push((Slot::BottomCenter, Rect::new(strip.x + third, strip.y, third, strip.h)));
                v.push((Slot::BottomRight, Rect::new(strip.x + 2 * third, strip.y, strip.w - 2 * third, strip.h)));
            }
        }
        v
    }

    /// Dropping `panel` on the content of section `p` (rect `content`) at
    /// (mx, my): near an edge, a new section there (when the field can be
    /// divided that way); None in the middle.
    fn split_target(&self, panel: PanelId, p: Place, content: Rect, mx: i32, my: i32) -> Option<DropTarget> {
        let reg = self.region(p.slot);
        // Its only tab onto itself: nothing would change.
        if self.field(p).tabs == [panel] || reg.parts.len() >= MAX_PARTS || content.w < 40 || content.h < 40 {
            return None;
        }
        let fx = (mx - content.x) as f32 / content.w as f32;
        let fy = (my - content.y) as f32 / content.h as f32;
        // The nearest edge, if within a quarter of the way in.
        let edges = [(fx, false, true), (1.0 - fx, true, true), (fy, false, false), (1.0 - fy, true, false)];
        let (d, after, across) = edges.into_iter().filter(|e| reg.parts.len() < 2 || e.2 == reg.across).fold((f32::MAX, false, false), |b, e| if e.0 < b.0 { e } else { b });
        if d > 0.25 {
            return None;
        }
        let half = |r: Rect| if across { Rect::new(if after { r.cx() } else { r.x }, r.y, r.w / 2, r.h) } else { Rect::new(r.x, if after { r.cy() } else { r.y }, r.w, r.h / 2) };
        Some(DropTarget { place: Place { slot: p.slot, part: p.part + after as usize }, index: 0, shape: DropShape::Split(half(content)), split: Some(across) })
    }

    /// Where `panel` (when given: the dragged tab, which can also make a new
    /// section) would go if dropped at (mx, my).
    pub fn drop_target_for(&self, panel: Option<PanelId>, lay: &DockLayout, mx: i32, my: i32, m: &Metrics) -> Option<DropTarget> {
        let in_circle = |c: (i32, i32, i32)| {
            let (dx, dy) = ((mx - c.0) as f32, (my - c.1) as f32);
            (dx * dx + dy * dy).sqrt() <= c.2 as f32 * 1.25
        };
        let new_field = |s: Slot, shape| Some(DropTarget { place: Place::of(s), index: 0, shape, split: None });
        if let Some(c) = self.center_circle(lay, m) {
            if in_circle(c) {
                return new_field(Slot::Center, DropShape::Circle(c.0, c.1, c.2));
            }
        }
        if let Some(c) = self.bottom_circle(lay, m) {
            if in_circle(c) {
                return new_field(Slot::BottomCenter, DropShape::Circle(c.0, c.1, c.2));
            }
        }
        for (s, r) in self.edge_zones(lay, m) {
            if r.contains(mx, my) {
                return new_field(s, DropShape::Edge(r));
            }
        }
        for &(p, fr) in &lay.fields {
            if !fr.contains(mx, my) {
                continue;
            }
            let tabs = self.tab_rects(p, fr, m);
            let bar_h = Self::tab_bar_h(&tabs, fr, m);
            if my < fr.y + bar_h {
                // Insert position within the tab row under the pointer.
                let row_y = fr.y + (my - fr.y) / m.tab_h * m.tab_h;
                let in_row: Vec<usize> = (0..tabs.len()).filter(|i| tabs[*i].y == row_y).collect();
                let (idx, line_x) = match in_row.iter().find(|i| mx < tabs[**i].cx()) {
                    Some(i) => (*i, tabs[*i].x),
                    None => match in_row.last() {
                        Some(i) => (*i + 1, tabs[*i].right()),
                        None => (tabs.len(), fr.x + m.s),
                    },
                };
                let marker = Rect::new(line_x - m.s, row_y + 2 * m.s, 2 * m.s, m.tab_h - 4 * m.s);
                return Some(DropTarget { place: p, index: idx, shape: DropShape::TabMarker(marker), split: None });
            }
            let content = Rect::new(fr.x, fr.y + bar_h, fr.w, fr.h - bar_h);
            if let Some(t) = panel.and_then(|pn| self.split_target(pn, p, content, mx, my)) {
                return Some(t);
            }
            return Some(DropTarget { place: p, index: tabs.len(), shape: DropShape::Field(fr), split: None });
        }
        None
    }

    /// Drops `panel` on `t` (a tab position, or a new section).
    pub fn drop_on(&mut self, panel: PanelId, t: DropTarget) {
        match t.split {
            Some(across) => self.split_panel(panel, t.place, across),
            None => self.move_panel(panel, t.place, t.index),
        }
    }
}

// ---------------------------------------------------------------------------
// Workstations: saved layouts (which panels are where, which tab is in front,
// the fields' sizes and sections, and the split between the rows).

/// Built-in workstations (the first is the default layout).
pub const BUILTIN: [&str; 8] = ["Editing", "Colour", "Subtitles", "Tracking", "Social clipping", "Assembly", "Audio mix", "Review & captions"];

/// What each built-in workspace is for (the Workspace menu's tips and the
/// status line when one is chosen).
pub fn builtin_about(name: &str) -> &'static str {
    match name {
        "Editing" => "everything for cutting: media, preview, inspector, tools, timeline and mixer",
"Colour" => "the picture as big as it gets, the Inspector and looks / colour side by side at its left, the timeline below at full width; captions and areas out of the way",
        "Subtitles" => "the preview and the Transcript side by side, the timeline with only its Captions lane",
        "Tracking" => "Subject / tracking big (its own picture, the framing's curve, its settings), the edit's preview and the Inspector beside it",
        "Social clipping" => "areas, highlights and the transcript to find moments, the preview, socials on the timeline",
        "Assembly" => "a rough cut: the Media Library wide, source and edit previews side by side",
        "Audio mix" => "a tall timeline with a wide Mixer; the preview small",
        "Review & captions" => "a big preview with the Transcript and Areas beside it",
        _ => "",
    }
}

/// Where each panel lives in Editing (a panel a workspace leaves out comes
/// back there when shown).
fn default_homes() -> [Place; PanelId::COUNT] {
    let mut h = [Place::of(Slot::Center); PanelId::COUNT];
    for (s, ps) in [
        (Slot::Left, &[PanelId::MediaLibrary, PanelId::Effects, PanelId::Transitions, PanelId::Titles][..]),
        (Slot::Center, &[PanelId::TimelinePreview, PanelId::MediaPreview, PanelId::Tracking][..]),
        (Slot::Right, &[PanelId::Inspector, PanelId::History, PanelId::Transcript, PanelId::Areas][..]),
        (Slot::BottomLeft, &[PanelId::Tools][..]),
        (Slot::BottomCenter, &[PanelId::Timeline][..]),
        (Slot::BottomRight, &[PanelId::AudioMeters][..]),
    ] {
        for p in ps {
            h[p.index()] = Place::of(s);
        }
    }
    h
}

impl Dock {
    /// The layout as text: one line per section ("field=<slot>[.<section>]|<active>|<panel>,<panel>..."),
    /// a divided field's sections ("parts=<slot>|<1 side by side, 0 stacked>|<sizes>"),
    /// then the sizes. (A layout with no divided field reads in older versions too.)
    pub fn to_text(&self) -> String {
        let mut t = String::new();
        for s in Slot::ALL {
            let r = self.region(s);
            if r.parts.is_empty() {
                t += &format!("field={}|0|\n", s.index());
            }
            for (i, f) in r.parts.iter().enumerate() {
                let tabs: Vec<String> = f.tabs.iter().map(|p| p.index().to_string()).collect();
                let at = if i == 0 { s.index().to_string() } else { format!("{}.{}", s.index(), i) };
                t += &format!("field={}|{}|{}\n", at, f.active, tabs.join(","));
            }
            if r.parts.len() > 1 {
                let w: Vec<String> = r.weights.iter().map(|v| format!("{v:.4}")).collect();
                t += &format!("parts={}|{}|{}\n", s.index(), r.across as u8, w.join(","));
            }
        }
        let w: Vec<String> = self.weights.iter().map(|v| format!("{v:.4}")).collect();
        t += &format!("weights={}\nupper={:.4}\n", w.join(","), self.upper_frac);
        if let Some(l) = self.lanes {
            let l: Vec<&str> = l.iter().map(|on| if *on { "1" } else { "0" }).collect();
            t += &format!("lanes={}\n", l.join(","));
        }
        if let Some(f) = self.fx_tab {
            t += &format!("fx_tab={f}\n");
        }
        t
    }

    /// A layout from `to_text` (None when a panel is in it twice or nothing
    /// shows, so a damaged file never breaks the layout).
    pub fn from_text(text: &str) -> Option<Dock> {
        let mut d = Dock::empty();
        let mut seen = [false; PanelId::COUNT];
        let mut part_sizes: Vec<(usize, bool, Vec<f32>)> = Vec::new();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "field" => {
                    let mut p = v.split('|');
                    let tok = p.next()?.trim();
                    let (slot, part) = match tok.split_once('.') {
                        Some((a, b)) => (a.parse::<usize>().ok()?, b.parse::<usize>().ok().filter(|b| *b < MAX_PARTS)?),
                        None => (tok.parse::<usize>().ok()?, 0),
                    };
                    if slot >= 6 {
                        return None;
                    }
                    let active = p.next()?.trim().parse::<usize>().unwrap_or(0);
                    let r = &mut d.regions[slot];
                    while r.parts.len() <= part {
                        r.parts.push(Field::default());
                    }
                    let f = &mut r.parts[part];
                    for idx in p.next().unwrap_or("").split(',').filter(|x| !x.trim().is_empty()) {
                        let i = idx.trim().parse::<usize>().ok().filter(|i| *i < PanelId::COUNT)?;
                        if seen[i] {
                            return None;
                        }
                        seen[i] = true;
                        f.tabs.push(PanelId::ALL[i]);
                        d.home[i] = Place { slot: Slot::ALL[slot], part };
                    }
                    f.active = active.min(f.tabs.len().saturating_sub(1));
                }
                "parts" => {
                    let mut p = v.split('|');
                    let slot = p.next().and_then(|x| x.trim().parse::<usize>().ok()).filter(|s| *s < 6);
                    let across = p.next().map(|x| x.trim() == "1").unwrap_or(false);
                    let w: Vec<f32> = p.next().unwrap_or("").split(',').filter_map(|x| x.trim().parse().ok()).filter(|x: &f32| x.is_finite() && *x > 0.0).collect();
                    if let Some(slot) = slot {
                        part_sizes.push((slot, across, w));
                    }
                }
                "weights" => {
                    let w: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).filter(|x: &f32| x.is_finite() && *x > 0.0).collect();
                    if w.len() == 6 {
                        d.weights.copy_from_slice(&w);
                    }
                }
                "fx_tab" => d.fx_tab = v.trim().parse::<u8>().ok().filter(|f| *f < 3),
                "lanes" => {
                    let l: Vec<bool> = v.split(',').map(|x| x.trim() == "1").collect();
                    if l.len() == 4 {
                        d.lanes = Some([l[0], l[1], l[2], l[3]]);
                    }
                }
                "upper" => {
                    if let Ok(u) = v.trim().parse::<f32>() {
                        d.upper_frac = u.clamp(0.15, 0.9);
                    }
                }
                _ => {}
            }
        }
        for r in d.regions.iter_mut() {
            r.weights = vec![1.0; r.parts.len()];
        }
        for (slot, across, w) in part_sizes {
            let r = &mut d.regions[slot];
            r.across = across;
            if w.len() == r.parts.len() {
                r.weights = w;
            }
        }
        // Sections with nothing in them go (their panels' homes follow).
        let mut empty_home = Vec::new();
        for (i, h) in d.home.iter().enumerate() {
            if !seen[i] && d.regions[h.slot.index()].parts.get(h.part).is_none_or(|f| f.tabs.is_empty()) {
                empty_home.push(i);
            }
        }
        d.tidy();
        for i in empty_home {
            d.home[i].part = 0;
        }
        // Hidden panels are allowed (the View menu brings them back); something must show.
        d.regions.iter().any(|r| r.visible()).then_some(d)
    }

    /// A built-in workstation by name.
    pub fn builtin(name: &str) -> Option<Dock> {
        match name {
            "Editing" => Some(Dock { lanes: Some([true; 4]), fx_tab: Some(0), ..Dock::default() }),
            "Colour" => {
                // The picture as big as it gets (nothing at its right), the
                // Inspector and looks / colour (Effects) side by side at its
                // left, the timeline at full width below (the user's layout).
                let mut d = Dock::empty();
                d.put_parts(Slot::Left, true, &[(&[PanelId::Inspector], 0.358), (&[PanelId::Effects, PanelId::MediaLibrary], 0.642)]);
                d.put(Slot::Center, &[PanelId::TimelinePreview, PanelId::MediaPreview]);
                d.put(Slot::BottomCenter, &[PanelId::Timeline]);
                d.weights = [0.3217, 0.4383, 0.24, 0.1106, 0.8894, 0.16];
                d.upper_frac = 0.678;
                d.lanes = Some([false, false, false, false]);
                d.fx_tab = Some(1);
                Some(d)
            }
            "Subtitles" => {
                // The preview and the Transcript (words, captions, their style)
                // side by side; the timeline with only its Captions lane.
                let mut d = Dock::empty();
                d.put(Slot::Center, &[PanelId::TimelinePreview, PanelId::MediaPreview]);
                d.put(Slot::Right, &[PanelId::Transcript, PanelId::Titles, PanelId::History]);
                d.put(Slot::BottomCenter, &[PanelId::Timeline]);
                d.weights = [0.16, 0.6, 0.4, 0.16, 0.68, 0.16];
                d.upper_frac = 0.66;
                d.lanes = Some([true, false, false, false]);
                Some(d)
            }
            "Tracking" => {
                // Subject / tracking big in the middle (it has its own picture
                // to box the subject on, the framing's curve and its cards),
                // the edit's preview over the Inspector beside it, tools and
                // the timeline below.
                let mut d = Dock::empty();
                d.put(Slot::Center, &[PanelId::Tracking]);
                d.put_parts(Slot::Right, false, &[(&[PanelId::TimelinePreview], 0.45), (&[PanelId::Inspector, PanelId::History], 0.55)]);
                d.put(Slot::BottomCenter, &[PanelId::Timeline]);
                d.home[PanelId::MediaPreview.index()] = Place::of(Slot::Right);
                d.weights = [0.16, 0.6, 0.4, 0.12, 0.88, 0.16];
                d.upper_frac = 0.72;
                d.lanes = Some([false, false, false, false]);
                Some(d)
            }
            "Social clipping" => {
                // Finding moments: areas (highlights, socials) over the
                // transcript, the preview, the clip's settings and titles; the
                // timeline with every lane.
                let mut d = Dock::empty();
                d.put_parts(Slot::Left, false, &[(&[PanelId::Areas], 0.5), (&[PanelId::Transcript], 0.5)]);
                d.put(Slot::Center, &[PanelId::TimelinePreview, PanelId::MediaPreview]);
                d.put(Slot::Right, &[PanelId::Inspector, PanelId::Titles, PanelId::History]);
                d.put(Slot::BottomCenter, &[PanelId::Timeline]);
                d.weights = [0.26, 0.48, 0.26, 0.12, 0.88, 0.16];
                d.upper_frac = 0.62;
                d.lanes = Some([true, true, true, true]);
                Some(d)
            }
            "Assembly" => {
                // A rough cut: the files wide, a file and the edit side by side.
                let mut d = Dock::empty();
                d.put(Slot::Left, &[PanelId::MediaLibrary, PanelId::Titles]);
                d.put_parts(Slot::Center, true, &[(&[PanelId::MediaPreview], 0.5), (&[PanelId::TimelinePreview], 0.5)]);
                d.put(Slot::BottomCenter, &[PanelId::Timeline]);
                d.weights = [0.28, 0.72, 0.22, 0.12, 0.88, 0.16];
                d.upper_frac = 0.58;
                d.lanes = Some([false, true, false, false]);
                Some(d)
            }
            "Audio mix" => {
                // Sound first: a tall timeline and a wide Mixer, the preview small.
                let mut d = Dock::empty();
                d.put(Slot::Left, &[PanelId::MediaLibrary]);
                d.put(Slot::Center, &[PanelId::TimelinePreview]);
                d.put(Slot::Right, &[PanelId::Inspector, PanelId::History]);
                d.put(Slot::BottomCenter, &[PanelId::Timeline]);
                d.put(Slot::BottomRight, &[PanelId::AudioMeters]);
                d.weights = [0.22, 0.5, 0.28, 0.12, 0.6, 0.4];
                d.upper_frac = 0.42;
                d.lanes = Some([false, false, false, false]);
                Some(d)
            }
            "Review & captions" => {
                // A big preview with the Transcript and Areas beside it; the
                // timeline below, no Tools or Mixer.
                let mut d = Dock::empty();
                d.put(Slot::Left, &[PanelId::MediaLibrary, PanelId::Titles]);
                d.put(Slot::Center, &[PanelId::TimelinePreview, PanelId::MediaPreview]);
                d.put(Slot::Right, &[PanelId::Transcript, PanelId::Areas, PanelId::Inspector, PanelId::History]);
                d.put(Slot::BottomCenter, &[PanelId::Timeline]);
                for p in [PanelId::Effects, PanelId::Transitions] {
                    d.home[p.index()] = Place::of(Slot::Left);
                }
                d.home[PanelId::Tools.index()] = Place::of(Slot::BottomLeft);
                d.home[PanelId::AudioMeters.index()] = Place::of(Slot::BottomRight);
                d.weights = [0.16, 0.56, 0.28, 0.16, 0.68, 0.16];
                d.upper_frac = 0.7;
                d.lanes = Some([true, true, false, false]);
                Some(d)
            }
            _ => None,
        }
    }

    /// Whether this layout is the same as `other` (panels, tabs in front, sections, sizes within a hair).
    pub fn same_layout(&self, other: &Dock) -> bool {
        let near = |a: &[f32], b: &[f32]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.005);
        self.regions.iter().zip(&other.regions).all(|(a, b)| {
            a.parts.len() == b.parts.len()
                && a.parts.iter().zip(&b.parts).all(|(a, b)| a.tabs == b.tabs && a.active_panel() == b.active_panel())
                && (a.parts.len() < 2 || (a.across == b.across && near(&a.weights, &b.weights)))
        }) && near(&self.weights, &other.weights)
            && (self.upper_frac - other.upper_frac).abs() < 0.005
    }
}

fn ws_file() -> Option<std::path::PathBuf> {
    super::prefs::config_dir().map(|d| d.join("workstations.txt"))
}

/// Your workstations (name, layout text) and the layout last used (empty
/// name), from workstations.txt: "[name]" then the layout's lines.
fn read_all() -> Vec<(String, String)> {
    let Some(text) = ws_file().and_then(|f| std::fs::read_to_string(f).ok()) else { return Vec::new() };
    let mut v: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            v.push((name.to_string(), String::new()));
        } else if let Some(last) = v.last_mut() {
            last.1 += line;
            last.1.push('\n');
        }
    }
    v
}

fn write_all(v: &[(String, String)]) -> Result<(), String> {
    let f = ws_file().ok_or("no settings folder")?;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let text: String = v.iter().map(|(n, t)| format!("[{n}]\n{t}")).collect();
    crate::app::safe_write::write_atomic(f, text).map_err(|e| e.to_string())
}

/// Your saved workstations' names.
pub fn user_workstations() -> Vec<String> {
    read_all().into_iter().map(|(n, _)| n).filter(|n| !n.is_empty()).collect()
}

/// A workstation by name (built-in or yours).
pub fn workstation(name: &str) -> Option<Dock> {
    Dock::builtin(name).or_else(|| read_all().into_iter().find(|(n, _)| n == name).and_then(|(_, t)| Dock::from_text(&t)))
}

/// Saves `dock` as your workstation `name` (replacing one of that name).
pub fn save_workstation(name: &str, dock: &Dock) -> Result<(), String> {
    let name = name.trim().replace(['[', ']', '\n'], " ");
    if name.trim().is_empty() {
        return Err("Give the workspace a name".into());
    }
    if BUILTIN.iter().any(|b| b.eq_ignore_ascii_case(&name)) {
        return Err("That is a built-in workspace's name: pick another".into());
    }
    let mut v = read_all();
    v.retain(|(n, _)| !n.eq_ignore_ascii_case(&name));
    v.push((name, dock.to_text()));
    write_all(&v)
}

/// Deletes your workstation `name`.
pub fn delete_workstation(name: &str) -> Result<(), String> {
    let mut v = read_all();
    v.retain(|(n, _)| n != name);
    write_all(&v)
}

/// Remembers the layout in use (it comes back next time Tiephoid starts).
pub fn remember_last(dock: &Dock) {
    let mut v = read_all();
    v.retain(|(n, _)| !n.is_empty());
    v.insert(0, (String::new(), dock.to_text()));
    let _ = write_all(&v); // best effort: the layout just isn't remembered
}

/// The layout last used, if any.
pub fn last_layout() -> Option<Dock> {
    read_all().into_iter().find(|(n, _)| n.is_empty()).and_then(|(_, t)| Dock::from_text(&t))
}

/// Which workstation the layout is now (built-in or yours), if any.
pub fn current_name(dock: &Dock) -> Option<String> {
    BUILTIN.iter().map(|s| s.to_string()).chain(user_workstations()).find(|n| workstation(n).is_some_and(|w| w.same_layout(dock)))
}

#[cfg(test)]
mod ws_tests {
    use super::*;

    #[test]
    fn workstations_round_trip_save_and_delete() {
        let d = Dock::default();
        let back = Dock::from_text(&d.to_text()).unwrap();
        assert!(back.same_layout(&d));
        let r = Dock::builtin("Review & captions").unwrap();
        assert!(!r.same_layout(&d) && Dock::from_text(&r.to_text()).unwrap().same_layout(&r));
        assert!(Dock::from_text("field=0|0|1,1\n").is_none(), "a panel twice is refused");
        assert!(Dock::from_text("garbage").is_none());
        let mut mine = Dock::default();
        mine.weights[0] = 0.3;
        mine.upper_frac = 0.5;
        save_workstation("My desk", &mine).unwrap();
        assert!(save_workstation("editing", &mine).is_err(), "built-in names are taken");
        assert!(user_workstations().contains(&"My desk".to_string()));
        assert!(workstation("My desk").unwrap().same_layout(&mine));
        assert_eq!(current_name(&mine).as_deref(), Some("My desk"));
        assert_eq!(current_name(&Dock::default()).as_deref(), Some("Editing"));
        remember_last(&mine);
        assert!(last_layout().unwrap().same_layout(&mine));
        assert!(user_workstations().contains(&"My desk".to_string()), "remembering keeps yours");
        delete_workstation("My desk").unwrap();
        assert!(workstation("My desk").is_none());
    }
}

#[cfg(test)]
mod section_tests {
    use super::*;

    fn lay(d: &Dock) -> DockLayout {
        d.layout(Rect::new(0, 0, 1600, 900), &Metrics::new(1))
    }

    /// A tab dropped on the edge of a field's content makes a new section
    /// there (side by side or stacked); the field is then two sections with
    /// a splitter between them.
    #[test]
    fn a_field_divides_into_sections() {
        let mut d = Dock::default();
        let m = Metrics::new(1);
        let l = lay(&d);
        let fr = l.rect(Place::of(Slot::Left)).unwrap();
        // Near the right edge of Field 1's content: a new section beside it.
        let t = d.drop_target_for(Some(PanelId::Effects), &l, fr.right() - 5, fr.cy(), &m).unwrap();
        assert_eq!((t.split, t.place), (Some(true), Place { slot: Slot::Left, part: 1 }));
        assert!(matches!(t.shape, DropShape::Split(r) if r.x > fr.x && r.right() <= fr.right()));
        // In the middle: into the field as before.
        let t2 = d.drop_target_for(Some(PanelId::Effects), &l, fr.cx(), fr.cy(), &m).unwrap();
        assert_eq!(t2.split, None);
        d.drop_on(PanelId::Effects, t);
        let r = d.region(Slot::Left);
        assert_eq!(r.parts.len(), 2);
        assert!(r.across);
        assert_eq!(r.parts[1].tabs, vec![PanelId::Effects]);
        assert!(!r.parts[0].tabs.contains(&PanelId::Effects));
        assert_eq!(d.find(PanelId::Effects), Some(Place { slot: Slot::Left, part: 1 }));
        let l = lay(&d);
        let (a, b) = (l.rect(Place { slot: Slot::Left, part: 0 }).unwrap(), l.rect(Place { slot: Slot::Left, part: 1 }).unwrap());
        assert!(a.right() <= b.x && a.y == b.y && a.h == b.h, "side by side: {a:?} {b:?}");
        assert!(l.splitters.iter().any(|s| matches!(s.kind, SplitKind::Part { slot: Slot::Left, a: 0, .. })));
        // Divided side by side: the bottom edge doesn't make a stacked section.
        let t3 = d.drop_target_for(Some(PanelId::History), &l, b.cx(), b.bottom() - 4, &m).unwrap();
        assert_ne!(t3.split, Some(false));
        // Its only tab onto its own section: nothing to divide.
        assert_eq!(d.drop_target_for(Some(PanelId::Effects), &l, b.right() - 4, b.cy(), &m).unwrap().split, None);
    }

    /// Up to six sections; a seventh tab goes into one there. The last tab
    /// leaving a section closes it, and the rest close up.
    #[test]
    fn sections_come_and_go() {
        let mut d = Dock::default();
        let ps = [PanelId::Inspector, PanelId::History, PanelId::Transcript, PanelId::Areas, PanelId::Effects, PanelId::Transitions, PanelId::Titles];
        for (i, p) in ps.iter().enumerate() {
            d.split_panel(*p, Place { slot: Slot::Right, part: i + 1 }, false);
        }
        let r = d.region(Slot::Right);
        assert_eq!(r.parts.len(), MAX_PARTS);
        assert!(!r.across);
        assert!(r.parts.iter().all(|f| !f.tabs.is_empty()));
        assert!((r.weights.iter().sum::<f32>() - 1.0).abs() < 0.01, "they share the field: {:?}", r.weights);
        let l = lay(&d);
        let rects: Vec<Rect> = (0..MAX_PARTS).map(|i| l.rect(Place { slot: Slot::Right, part: i }).unwrap()).collect();
        assert!(rects.windows(2).all(|w| w[0].bottom() <= w[1].y && w[0].x == w[1].x), "stacked: {rects:?}");
        // Taking every tab out of the second section closes it.
        let second = d.region(Slot::Right).parts[1].tabs.clone();
        for p in second {
            d.hide(p);
        }
        assert_eq!(d.region(Slot::Right).parts.len(), MAX_PARTS - 1);
        for p in d.places() {
            assert!(!d.field(p).tabs.is_empty());
        }
        // A hidden panel comes back where it was (or the nearest section).
        d.show(PanelId::History);
        assert!(d.is_shown(PanelId::History));
    }

    /// Sections and their sizes are saved with a workstation; layouts saved
    /// before sections existed still read.
    #[test]
    fn sections_are_saved_and_read_back() {
        let mut d = Dock::default();
        d.split_panel(PanelId::Effects, Place { slot: Slot::Left, part: 1 }, false);
        d.split_panel(PanelId::History, Place { slot: Slot::Right, part: 0 }, true);
        d.regions[Slot::Left.index()].weights = vec![0.7, 0.3];
        let t = d.to_text();
        assert!(t.contains("field=0.1|"));
        let back = Dock::from_text(&t).unwrap();
        assert!(back.same_layout(&d), "{t}");
        assert_eq!(back.find(PanelId::History), Some(Place { slot: Slot::Right, part: 0 }));
        assert!(!back.same_layout(&Dock::default()));
        // The old format (one section per field).
        let old = "field=0|0|0,1\nfield=1|0|2\nfield=2|0|\nfield=3|0|\nfield=4|0|\nfield=5|0|\nweights=0.2,0.6,0.2,0.2,0.6,0.2\nupper=0.6\n";
        let o = Dock::from_text(old).unwrap();
        assert_eq!(o.region(Slot::Left).parts.len(), 1);
        assert!(!o.visible(Slot::Right));
        assert!(Dock::from_text(&Dock::default().to_text()).unwrap().same_layout(&Dock::default()));
    }

    /// Dragging the gap between two sections shares their room.
    #[test]
    fn the_gap_between_sections_drags() {
        let mut d = Dock::default();
        let m = Metrics::new(1);
        d.split_panel(PanelId::Effects, Place { slot: Slot::Left, part: 1 }, false);
        let l = lay(&d);
        let sp = *l.splitters.iter().find(|s| matches!(s.kind, SplitKind::Part { .. })).unwrap();
        assert!(sp.kind.horizontal_bar(), "stacked sections: a bar across");
        let a0 = l.rect(Place { slot: Slot::Left, part: 0 }).unwrap().h;
        d.begin_split(&sp, (sp.rect.cx(), sp.rect.cy()));
        d.update_split((sp.rect.cx(), sp.rect.cy() + 100), &m);
        d.split_drag = None;
        let a1 = lay(&d).rect(Place { slot: Slot::Left, part: 0 }).unwrap().h;
        assert!((a1 - a0 - 100).abs() <= 2, "{a0} -> {a1}");
    }
}

#[cfg(test)]
mod workspace_tests {
    use super::*;

    /// Every built-in workspace: each panel in it at most once, something in
    /// the upper and lower rows, its sections and lanes surviving a save, the
    /// menu recognising it, no two the same, and every panel it leaves out
    /// coming back when shown.
    #[test]
    fn built_in_workspaces_are_sound() {
        let all: Vec<Dock> = BUILTIN.iter().map(|n| Dock::builtin(n).unwrap_or_else(|| panic!("{n}"))).collect();
        for (name, d) in BUILTIN.iter().zip(&all) {
            let mut seen = [0; PanelId::COUNT];
            for p in d.places() {
                for t in &d.field(p).tabs {
                    seen[t.index()] += 1;
                }
            }
            assert!(seen.iter().all(|n| *n <= 1), "{name}: a panel twice");
            assert!(d.is_shown(PanelId::TimelinePreview) && d.is_shown(PanelId::Timeline), "{name}: the preview and the timeline");
            assert!(d.lanes.is_some() && !builtin_about(name).is_empty(), "{name}: lanes and a description");
            let back = Dock::from_text(&d.to_text()).unwrap();
            assert!(back.same_layout(d) && back.lanes == d.lanes && back.fx_tab == d.fx_tab, "{name}: saved and read back");
            assert_eq!(current_name(d).as_deref(), Some(*name));
            for p in PanelId::ALL {
                let mut e = Dock::from_text(&d.to_text()).unwrap();
                e.show(p);
                assert!(e.is_shown(p), "{name}: {} comes back", p.title());
            }
        }
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert!(!all[i].same_layout(&all[j]), "{} and {} are the same", BUILTIN[i], BUILTIN[j]);
            }
        }
        // What each is for shows in it.
        let sub = &all[BUILTIN.iter().position(|n| *n == "Subtitles").unwrap()];
        assert_eq!(sub.lanes, Some([true, false, false, false]), "Subtitles: only the Captions lane");
        assert!(sub.is_shown(PanelId::Transcript));
        let tr = &all[BUILTIN.iter().position(|n| *n == "Tracking").unwrap()];
        assert_ne!(tr.find(PanelId::Tracking), tr.find(PanelId::TimelinePreview), "tracking beside the picture");
    }

    /// A panel that works on the picture shown as a tab over the Timeline
    /// Preview gets a section of its own beside it; the preview stays in front.
    /// Other panels open where they were.
    #[test]
    fn panels_that_work_on_the_picture_open_beside_it() {
        let mut d = Dock::default();
        // In Editing, Subject / tracking is a tab behind the preview.
        assert_eq!(d.find(PanelId::Tracking), d.find(PanelId::TimelinePreview));
        assert!(d.show_beside_picture(PanelId::Tracking));
        let (t, p) = (d.find(PanelId::Tracking).unwrap(), d.find(PanelId::TimelinePreview).unwrap());
        assert_eq!((t.slot, p.slot), (Slot::Center, Slot::Center));
        assert_ne!(t, p);
        assert!(d.region(Slot::Center).across, "side by side");
        assert_eq!(d.field(p).active_panel(), Some(PanelId::TimelinePreview));
        assert_eq!(d.focus, t);
        // Already beside it: nothing more.
        assert!(!d.show_beside_picture(PanelId::Tracking));
        // Not a picture panel, or elsewhere: as before.
        let mut d = Dock::default();
        assert!(!d.show_beside_picture(PanelId::MediaPreview));
        assert!(!d.show_beside_picture(PanelId::Effects));
        assert_eq!(d.find(PanelId::Effects), Some(Place::of(Slot::Left)));
    }
}
