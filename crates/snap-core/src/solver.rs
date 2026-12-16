//! The snap solver: given the rect the system proposes during a drag, pick at
//! most one snap per axis and return the adjusted rect.
//!
//! Candidates are gathered per axis, then every X×Y combination (including
//! "no snap" on either axis) is validated against the *final* rect and the
//! best one wins. See `rank` for the ordering.

use crate::dpi::scale_threshold;
use crate::geom::{edge_axis, edge_is_far, majority_monitor, Axis, Monitor, Rect, Segment, Side, Span};

/// What kind of target a snap attaches to. The discriminant is the priority
/// (lower wins on ties).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An edge of a monitor's work area, from the inside.
    Screen = 0,
    /// The opposite edge of another window, from the outside (touching).
    Adjacent = 1,
    /// The same edge of another window that the dragged window touches on
    /// the other axis (flush alignment).
    Align = 2,
}

/// User-facing snap settings, in the units the user entered (100% scaling).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Snap distance at 100% scaling. Scaled by the DPI of the monitor that
    /// holds most of the window.
    pub distance: u32,
    pub screen_edges: bool,
    pub window_edges: bool,
    /// Allow adjacency snaps whose spans only meet in a single point, i.e.
    /// corner-to-corner contact with a diagonal neighbour.
    pub corners: bool,
    pub align: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { distance: 12, screen_edges: true, window_edges: true, corners: true, align: true }
    }
}

/// Which edges a resize moves. A move is `Mode::Move`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Edges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

impl Edges {
    fn moving(&self, axis: Axis, side: Side) -> bool {
        match (axis, side) {
            (Axis::X, Side::Near) => self.left,
            (Axis::X, Side::Far) => self.right,
            (Axis::Y, Side::Near) => self.top,
            (Axis::Y, Side::Far) => self.bottom,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Move,
    Resize(Edges),
}

/// Identifies a snap target stably for the duration of one drag, so the
/// solver can prefer the target it chose on the previous mouse move.
/// Zero means "none".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TargetKey(pub u32);

impl TargetKey {
    pub const NONE: TargetKey = TargetKey(0);

    fn new(kind: Kind, side: Side, target_edge: u8, index: u16) -> TargetKey {
        TargetKey(1 | (kind as u32) << 1 | (side as u32) << 3 | (target_edge as u32 & 3) << 4 | (index as u32) << 16)
    }

    pub fn is_none(&self) -> bool {
        self.0 == 0
    }
}

/// The targets chosen on each axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Selection {
    pub x: TargetKey,
    pub y: TargetKey,
}

impl Selection {
    pub fn pack(&self) -> u64 {
        (self.x.0 as u64) | (self.y.0 as u64) << 32
    }

    pub fn unpack(v: u64) -> Selection {
        Selection { x: TargetKey(v as u32), y: TargetKey((v >> 32) as u32) }
    }

    fn get(&self, axis: Axis) -> TargetKey {
        match axis {
            Axis::X => self.x,
            Axis::Y => self.y,
        }
    }
}

/// Description of the snap applied on one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snap {
    pub kind: Kind,
    /// Which edge of the dragged window drove the snap.
    pub side: Side,
    /// Physical pixels the edge (or the whole window, for moves) moved.
    pub delta: i32,
    pub key: TargetKey,
}

/// Everything the solver needs for one proposed rect.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// The visible frame the system proposes, in physical pixels.
    pub raw: Rect,
    pub mode: Mode,
    pub settings: Settings,
    pub monitors: &'a [Monitor],
    /// Visible frames of other windows; `Segment::owner` indexes this.
    pub windows: &'a [Rect],
    pub segments: &'a [Segment],
    /// Minimum frame size for resizes (physical px); 0 disables the check.
    pub min_size: (i32, i32),
    /// Maximum frame size for resizes (physical px); 0 disables the check.
    pub max_size: (i32, i32),
    /// What the solver chose on the previous message of this drag.
    pub prev: Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub rect: Rect,
    pub x: Option<Snap>,
    pub y: Option<Snap>,
    /// Snap distance in physical px used for this request.
    pub threshold: u32,
}

impl Outcome {
    pub fn selection(&self) -> Selection {
        Selection {
            x: self.x.map_or(TargetKey::NONE, |s| s.key),
            y: self.y.map_or(TargetKey::NONE, |s| s.key),
        }
    }
}

/// How many candidates per axis survive into the combination search.
const MAX_CANDIDATES: usize = 12;

#[derive(Clone, Copy, Debug)]
struct Candidate {
    delta: i32,
    /// |delta| minus the stickiness bonus; what ranking compares.
    effective: i32,
    kind: Kind,
    side: Side,
    key: TargetKey,
    /// Perpendicular extent of the target line.
    span: Span,
    /// Owner window index (alignment only needs it).
    owner: u16,
    order: u16,
}

struct CandidateList {
    items: [Option<Candidate>; MAX_CANDIDATES],
    len: usize,
}

impl CandidateList {
    fn new() -> Self {
        CandidateList { items: [None; MAX_CANDIDATES], len: 0 }
    }

    fn rank(c: &Candidate) -> (i32, u8, u16) {
        (c.effective, c.kind as u8, c.order)
    }

    /// Keeps the best `MAX_CANDIDATES` by (effective distance, kind, order).
    fn push(&mut self, c: Candidate) {
        let r = Self::rank(&c);
        let mut pos = self.len;
        while pos > 0 && Self::rank(self.items[pos - 1].as_ref().unwrap()) > r {
            pos -= 1;
        }
        if pos >= MAX_CANDIDATES {
            return;
        }
        let end = if self.len < MAX_CANDIDATES { self.len } else { MAX_CANDIDATES - 1 };
        let mut i = end;
        while i > pos {
            self.items[i] = self.items[i - 1];
            i -= 1;
        }
        self.items[pos] = Some(c);
        if self.len < MAX_CANDIDATES {
            self.len += 1;
        }
    }

    fn iter(&self) -> impl Iterator<Item = &Candidate> {
        self.items[..self.len].iter().map(|c| c.as_ref().unwrap())
    }
}

/// Solves one request. Never fails: with nothing to snap to, the raw rect
/// comes back unchanged.
pub fn solve(req: &Request) -> Outcome {
    let raw = req.raw;
    let unchanged = |threshold| Outcome { rect: raw, x: None, y: None, threshold };
    if raw.is_empty() {
        return unchanged(0);
    }

    let raw_monitor = majority_monitor(req.monitors, &raw);
    let dpi = raw_monitor.map_or(96, |i| req.monitors[i].dpi);
    let threshold = scale_threshold(req.settings.distance, dpi);
    if threshold == 0 {
        return unchanged(0);
    }
    let bonus = (threshold as i32 / 4).max(1);

    let xs = gather(req, Axis::X, threshold as i32, bonus);
    let ys = gather(req, Axis::Y, threshold as i32, bonus);

    let mut best: Option<(Score, Rect, Option<Candidate>, Option<Candidate>)> = None;
    let none = core::iter::once(None);
    for cx in none.clone().chain(xs.iter().map(Some)) {
        for cy in none.clone().chain(ys.iter().map(Some)) {
            let rect = apply(raw, req.mode, cx, cy);
            if !combination_valid(req, &raw, &rect, raw_monitor, cx, cy) {
                continue;
            }
            let score = Score::of(cx, cy);
            if best.as_ref().is_none_or(|(b, ..)| score < *b) {
                best = Some((score, rect, cx.copied(), cy.copied()));
            }
        }
    }

    match best {
        Some((_, rect, cx, cy)) => Outcome {
            rect,
            x: cx.map(to_snap),
            y: cy.map(to_snap),
            threshold,
        },
        None => unchanged(threshold),
    }
}

fn to_snap(c: Candidate) -> Snap {
    Snap { kind: c.kind, side: c.side, delta: c.delta, key: c.key }
}

/// Lexicographic ranking of a combination; smaller is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    /// Negated number of snapped axes: more snapped axes rank first, so a
    /// corner (two snaps) beats a single edge when both are in reach.
    neg_axes: i32,
    /// Total effective displacement (with the stickiness bonus applied).
    displacement: i32,
    /// Sum of kind priorities: screen < adjacent < align.
    priority: u8,
    order_x: u16,
    order_y: u16,
}

impl Score {
    fn of(cx: Option<&Candidate>, cy: Option<&Candidate>) -> Score {
        let axes = cx.is_some() as i32 + cy.is_some() as i32;
        Score {
            neg_axes: -axes,
            displacement: cx.map_or(0, |c| c.effective) + cy.map_or(0, |c| c.effective),
            priority: cx.map_or(0, |c| c.kind as u8) + cy.map_or(0, |c| c.kind as u8),
            order_x: cx.map_or(0, |c| c.order),
            order_y: cy.map_or(0, |c| c.order),
        }
    }
}

fn sides(mode: Mode, axis: Axis) -> [Option<Side>; 2] {
    match mode {
        Mode::Move => [Some(Side::Near), Some(Side::Far)],
        Mode::Resize(e) => [
            e.moving(axis, Side::Near).then_some(Side::Near),
            e.moving(axis, Side::Far).then_some(Side::Far),
        ],
    }
}

fn gather(req: &Request, axis: Axis, threshold: i32, bonus: i32) -> CandidateList {
    let mut list = CandidateList::new();
    let raw = &req.raw;
    let perp = raw.span(axis.other());
    let prev = req.prev.get(axis);
    let mut order: u16 = 0;

    let mut consider = |list: &mut CandidateList, kind, side, target_edge, index: u16, pos: i32, span: Span, owner| {
        let delta = pos - raw.edge_pos(axis, side);
        if delta.abs() > threshold || perp.gap(&span) > threshold {
            return;
        }
        let key = TargetKey::new(kind, side, target_edge, index);
        let effective = delta.abs() - if key == prev { bonus } else { 0 };
        list.push(Candidate { delta, effective, kind, side, key, span, owner, order });
        order = order.wrapping_add(1);
    };

    for side in sides(req.mode, axis).into_iter().flatten() {
        let far = side == Side::Far;
        if req.settings.screen_edges {
            for (i, m) in req.monitors.iter().enumerate() {
                if m.work.is_empty() {
                    continue;
                }
                let pos = if far { m.work.far(axis) } else { m.work.near(axis) };
                let target_edge = if far { 2 } else { 0 };
                consider(&mut list, Kind::Screen, side, target_edge, i as u16, pos, m.work.span(axis.other()), 0);
            }
        }
        if req.settings.window_edges {
            for s in req.segments {
                if edge_axis(s.edge) != axis || s.owner as usize >= req.windows.len() {
                    continue;
                }
                // Adjacency pairs opposite edges (my right ↔ their left);
                // alignment pairs equal edges (my left ↔ their left).
                let kind = if edge_is_far(s.edge) != far {
                    Kind::Adjacent
                } else if req.settings.align {
                    Kind::Align
                } else {
                    continue;
                };
                consider(&mut list, kind, side, s.edge, s.owner, s.pos, s.span(), s.owner);
            }
        }
    }
    list
}

fn apply(raw: Rect, mode: Mode, cx: Option<&Candidate>, cy: Option<&Candidate>) -> Rect {
    let mut r = raw;
    for (axis, c) in [(Axis::X, cx), (Axis::Y, cy)] {
        if let Some(c) = c {
            match mode {
                Mode::Move => r.translate(axis, c.delta),
                Mode::Resize(_) => r.shift_edge(axis, c.side, c.delta),
            }
        }
    }
    r
}

fn combination_valid(
    req: &Request,
    raw: &Rect,
    rect: &Rect,
    raw_monitor: Option<usize>,
    cx: Option<&Candidate>,
    cy: Option<&Candidate>,
) -> bool {
    if cx.is_none() && cy.is_none() {
        return true;
    }
    for (axis, c) in [(Axis::X, cx), (Axis::Y, cy)] {
        if let Some(c) = c
            && !candidate_valid(req, rect, axis, c)
        {
            return false;
        }
    }
    if let Mode::Resize(_) = req.mode
        && !size_ok(req, raw, rect)
    {
        return false;
    }
    // Majority-monitor guard: never let a snap move the window's majority
    // onto a monitor with a different DPI. Otherwise the DPI change resizes
    // the window, the snap no longer applies, and the window flips back and
    // forth between the two monitors.
    if let Some(from) = raw_monitor
        && let Some(to) = majority_monitor(req.monitors, rect)
        && from != to
        && req.monitors[from].dpi != req.monitors[to].dpi
    {
        return false;
    }
    true
}

fn candidate_valid(req: &Request, rect: &Rect, axis: Axis, c: &Candidate) -> bool {
    let other = axis.other();
    let gap = rect.span(other).gap(&c.span);
    match c.kind {
        Kind::Screen => gap < 0,
        Kind::Adjacent => gap < 0 || (gap == 0 && req.settings.corners),
        Kind::Align => {
            let Some(owner) = req.windows.get(c.owner as usize) else {
                return false;
            };
            let touching = rect.near(other) == owner.far(other) || rect.far(other) == owner.near(other);
            gap <= 0 && touching
        }
    }
}

fn size_ok(req: &Request, raw: &Rect, rect: &Rect) -> bool {
    for axis in [Axis::X, Axis::Y] {
        let size = rect.size(axis);
        if size == raw.size(axis) {
            continue;
        }
        let (min, max) = match axis {
            Axis::X => (req.min_size.0, req.max_size.0),
            Axis::Y => (req.min_size.1, req.max_size.1),
        };
        if size <= 0 || (min > 0 && size < min) || (max > 0 && size > max) {
            return false;
        }
    }
    true
}
