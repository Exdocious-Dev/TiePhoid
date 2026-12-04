//! Docking model.
//!
//! The workspace is two rows:
//!   upper:  | Field 1 (Left) | Field 2 (Center) | Field 3 (Right) |
//!   lower:  | Bottom 1       | Bottom 2         | Bottom 3        |
//!
//! A field exists only while it holds at least one tab. Tabs can be dragged
//! between fields; empty fields can be re-created by dropping onto the
//! window edges (Field 1 / 3), the top-centre circle (Field 2) or the
//! bottom strip / lower-row zones (Bottom 1-3).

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

#[derive(Clone, Debug, Default)]
pub struct Field {
    pub tabs: Vec<PanelId>,
    pub active: usize,
}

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

#[derive(Clone, Copy, Debug)]
pub enum SplitKind {
    /// Between two neighbouring fields in the same row.
    Col { a: Slot, b: Slot, px_per_weight: f32 },
    /// Between the upper and lower rows.
    Row { avail_h: i32 },
}

#[derive(Clone, Copy, Debug)]
pub struct Splitter {
    pub rect: Rect,
    pub kind: SplitKind,
}

#[derive(Clone, Debug, Default)]
pub struct DockLayout {
    pub fields: [Option<Rect>; 6],
    pub splitters: Vec<Splitter>,
    pub upper: Option<Rect>,
    pub lower: Option<Rect>,
    pub workspace: Rect,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropTarget {
    pub slot: Slot,
    pub index: usize,
    pub shape: DropShape,
}

pub struct Dock {
    pub fields: [Field; 6],
    pub weights: [f32; 6],
    /// Fraction of the workspace height given to the upper row.
    pub upper_frac: f32,
    /// Where each panel lives / last lived (used when re-showing it).
    pub home: [Slot; PanelId::COUNT],
    pub drag: Option<TabDrag>,
    pub split_drag: Option<SplitDrag>,
    pub focus: Slot,
}

impl Default for Dock {
    fn default() -> Self {
        let mut d = Dock {
            fields: Default::default(),
            weights: [0.20, 0.58, 0.22, 0.16, 0.68, 0.16],
            upper_frac: 0.62,
            home: [Slot::Center; PanelId::COUNT],
            drag: None,
            split_drag: None,
            focus: Slot::Center,
        };
        let put = |d: &mut Dock, s: Slot, ps: &[PanelId]| {
            for p in ps {
                d.fields[s.index()].tabs.push(*p);
                d.home[p.index()] = s;
            }
        };
        put(&mut d, Slot::Left, &[PanelId::MediaLibrary, PanelId::Effects, PanelId::Transitions, PanelId::Titles]);
        put(&mut d, Slot::Center, &[PanelId::TimelinePreview, PanelId::MediaPreview, PanelId::Tracking]);
        put(&mut d, Slot::Right, &[PanelId::Inspector, PanelId::History, PanelId::Transcript, PanelId::Areas]);
        put(&mut d, Slot::BottomLeft, &[PanelId::Tools]);
        put(&mut d, Slot::BottomCenter, &[PanelId::Timeline]);
        put(&mut d, Slot::BottomRight, &[PanelId::AudioMeters]);
        d
    }
}

impl Dock {
    pub fn field(&self, s: Slot) -> &Field {
        &self.fields[s.index()]
    }
    pub fn field_mut(&mut self, s: Slot) -> &mut Field {
        &mut self.fields[s.index()]
    }
    pub fn visible(&self, s: Slot) -> bool {
        !self.fields[s.index()].tabs.is_empty()
    }
    pub fn find(&self, p: PanelId) -> Option<Slot> {
        Slot::ALL.into_iter().find(|s| self.field(*s).tabs.contains(&p))
    }
    pub fn is_shown(&self, p: PanelId) -> bool {
        self.find(p).is_some()
    }

    pub fn hide(&mut self, p: PanelId) {
        if let Some(s) = self.find(p) {
            self.field_mut(s).remove(p);
            self.home[p.index()] = s;
        }
    }

    pub fn show(&mut self, p: PanelId) {
        if let Some(s) = self.find(p) {
            self.activate(s, p);
            return;
        }
        let s = self.home[p.index()];
        let f = self.field_mut(s);
        f.tabs.push(p);
        f.active = f.tabs.len() - 1;
        self.focus = s;
    }

    pub fn toggle(&mut self, p: PanelId) {
        if self.is_shown(p) {
            self.hide(p)
        } else {
            self.show(p)
        }
    }

    pub fn activate(&mut self, s: Slot, p: PanelId) {
        let f = self.field_mut(s);
        if let Some(i) = f.tabs.iter().position(|t| *t == p) {
            f.active = i;
        }
        self.focus = s;
    }

    /// Move `panel` into `to` at tab position `index`.
    pub fn move_panel(&mut self, panel: PanelId, to: Slot, index: usize) {
        let from = match self.find(panel) {
            Some(s) => s,
            None => return,
        };
        let removed_at = self.field_mut(from).remove(panel);
        let mut idx = index;
        if from == to {
            if let Some(r) = removed_at {
                if r < idx {
                    idx -= 1;
                }
            }
        }
        let f = self.field_mut(to);
        let idx = idx.min(f.tabs.len());
        f.tabs.insert(idx, panel);
        f.active = idx;
        self.home[panel.index()] = to;
        self.focus = to;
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
            out.fields[s.index()] = Some(Rect::new(x, r.y, w, r.h));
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

    pub fn begin_split(&mut self, sp: &Splitter, mouse: (i32, i32)) {
        let (w_a, w_b) = match sp.kind {
            SplitKind::Col { a, b, .. } => (self.weights[a.index()], self.weights[b.index()]),
            SplitKind::Row { .. } => (0.0, 0.0),
        };
        self.split_drag = Some(SplitDrag { kind: sp.kind, start: mouse, w_a, w_b, upper: self.upper_frac });
    }

    pub fn update_split(&mut self, mouse: (i32, i32), m: &Metrics) {
        let Some(d) = self.split_drag else { return };
        match d.kind {
            SplitKind::Col { a, b, px_per_weight } => {
                if px_per_weight <= 0.0 {
                    return;
                }
                let dw = (mouse.0 - d.start.0) as f32 / px_per_weight;
                let min_w = (120 * m.s) as f32 / px_per_weight;
                let sum = d.w_a + d.w_b;
                let na = (d.w_a + dw).clamp(min_w.min(sum / 2.0), (sum - min_w).max(sum / 2.0));
                self.weights[a.index()] = na;
                self.weights[b.index()] = sum - na;
            }
            SplitKind::Row { avail_h } => {
                if avail_h <= 0 {
                    return;
                }
                let df = (mouse.1 - d.start.1) as f32 / avail_h as f32;
                self.upper_frac = (d.upper + df).clamp(0.15, 0.88);
            }
        }
    }

    // ----- tab bar geometry -------------------------------------------------

    /// Rectangles of each tab button in a field's tab bar. Tabs that do not
    /// fit on the current row wrap onto a new row (stacked tab buttons).
    pub fn tab_rects(&self, s: Slot, field: Rect, m: &Metrics) -> Vec<Rect> {
        let f = self.field(s);
        let start = field.x + m.s;
        let bar_w = (field.w - 2 * m.s).max(1);
        let mut x = start;
        let mut y = field.y;
        let mut out = Vec::with_capacity(f.tabs.len());
        for p in &f.tabs {
            let w = (font::measure(p.title(), m.s) + 30 * m.s).min(bar_w);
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

    pub fn drop_target(&self, lay: &DockLayout, mx: i32, my: i32, m: &Metrics) -> Option<DropTarget> {
        let in_circle = |c: (i32, i32, i32)| {
            let (dx, dy) = ((mx - c.0) as f32, (my - c.1) as f32);
            (dx * dx + dy * dy).sqrt() <= c.2 as f32 * 1.25
        };
        if let Some(c) = self.center_circle(lay, m) {
            if in_circle(c) {
                return Some(DropTarget { slot: Slot::Center, index: 0, shape: DropShape::Circle(c.0, c.1, c.2) });
            }
        }
        if let Some(c) = self.bottom_circle(lay, m) {
            if in_circle(c) {
                return Some(DropTarget {
                    slot: Slot::BottomCenter,
                    index: 0,
                    shape: DropShape::Circle(c.0, c.1, c.2),
                });
            }
        }
        for (s, r) in self.edge_zones(lay, m) {
            if r.contains(mx, my) {
                return Some(DropTarget { slot: s, index: 0, shape: DropShape::Edge(r) });
            }
        }
        for s in Slot::ALL {
            let Some(fr) = lay.fields[s.index()] else { continue };
            if !fr.contains(mx, my) {
                continue;
            }
            let tabs = self.tab_rects(s, fr, m);
            if my < fr.y + Self::tab_bar_h(&tabs, fr, m) {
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
                return Some(DropTarget { slot: s, index: idx, shape: DropShape::TabMarker(marker) });
            }
            return Some(DropTarget { slot: s, index: tabs.len(), shape: DropShape::Field(fr) });
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Workstations: saved layouts (which panels are where, which tab is in front,
// the fields' sizes and the split between the rows).

/// Built-in workstations (the first is the default layout).
pub const BUILTIN: [&str; 2] = ["Editing", "Review & captions"];

impl Dock {
    /// The layout as text: one line per field ("field=<slot>|<active>|<panel>,<panel>..."),
    /// then the sizes.
    pub fn to_text(&self) -> String {
        let mut t = String::new();
        for s in Slot::ALL {
            let f = &self.fields[s.index()];
            let tabs: Vec<String> = f.tabs.iter().map(|p| p.index().to_string()).collect();
            t += &format!("field={}|{}|{}\n", s.index(), f.active, tabs.join(","));
        }
        let w: Vec<String> = self.weights.iter().map(|v| format!("{v:.4}")).collect();
        t += &format!("weights={}\nupper={:.4}\n", w.join(","), self.upper_frac);
        t
    }

    /// A layout from `to_text` (None when a panel is in it twice or nothing
    /// shows, so a damaged file never breaks the layout).
    pub fn from_text(text: &str) -> Option<Dock> {
        let mut d = Dock { fields: Default::default(), ..Dock::default() };
        let mut seen = [false; PanelId::COUNT];
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "field" => {
                    let mut p = v.split('|');
                    let slot = p.next()?.trim().parse::<usize>().ok().filter(|i| *i < 6)?;
                    let active = p.next()?.trim().parse::<usize>().unwrap_or(0);
                    let f = &mut d.fields[slot];
                    for idx in p.next().unwrap_or("").split(',').filter(|x| !x.trim().is_empty()) {
                        let i = idx.trim().parse::<usize>().ok().filter(|i| *i < PanelId::COUNT)?;
                        if seen[i] {
                            return None;
                        }
                        seen[i] = true;
                        f.tabs.push(PanelId::ALL[i]);
                        d.home[i] = Slot::ALL[slot];
                    }
                    f.active = active.min(f.tabs.len().saturating_sub(1));
                }
                "weights" => {
                    let w: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).filter(|x: &f32| x.is_finite() && *x > 0.0).collect();
                    if w.len() == 6 {
                        d.weights.copy_from_slice(&w);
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
        // Hidden panels are allowed (the View menu brings them back); something must show.
        d.fields.iter().any(|f| !f.tabs.is_empty()).then_some(d)
    }

    /// A built-in workstation by name.
    pub fn builtin(name: &str) -> Option<Dock> {
        match name {
            "Editing" => Some(Dock::default()),
            "Review & captions" => {
                // A big preview with the Transcript and Areas beside it; the
                // timeline below, no Tools or Mixer.
                let mut d = Dock { fields: Default::default(), ..Dock::default() };
                let put = |d: &mut Dock, s: Slot, ps: &[PanelId]| {
                    for p in ps {
                        d.fields[s.index()].tabs.push(*p);
                        d.home[p.index()] = s;
                    }
                };
                put(&mut d, Slot::Left, &[PanelId::MediaLibrary, PanelId::Titles]);
                put(&mut d, Slot::Center, &[PanelId::TimelinePreview, PanelId::MediaPreview]);
                put(&mut d, Slot::Right, &[PanelId::Transcript, PanelId::Areas, PanelId::Inspector, PanelId::History]);
                put(&mut d, Slot::BottomCenter, &[PanelId::Timeline]);
                for p in [PanelId::Effects, PanelId::Transitions] {
                    d.home[p.index()] = Slot::Left;
                }
                d.home[PanelId::Tools.index()] = Slot::BottomLeft;
                d.home[PanelId::AudioMeters.index()] = Slot::BottomRight;
                d.weights = [0.16, 0.56, 0.28, 0.16, 0.68, 0.16];
                d.upper_frac = 0.7;
                Some(d)
            }
            _ => None,
        }
    }

    /// Whether this layout is the same as `other` (panels, tabs in front, sizes within a hair).
    pub fn same_layout(&self, other: &Dock) -> bool {
        self.fields.iter().zip(&other.fields).all(|(a, b)| a.tabs == b.tabs && a.active_panel() == b.active_panel())
            && self.weights.iter().zip(&other.weights).all(|(a, b)| (a - b).abs() < 0.005)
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
        return Err("Give the workstation a name".into());
    }
    if BUILTIN.iter().any(|b| b.eq_ignore_ascii_case(&name)) {
        return Err("That is a built-in workstation's name: pick another".into());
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
