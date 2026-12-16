//! Plain-old-data geometry shared by the solver, the snapshot layout and the hook.
//!
//! All coordinates are physical screen pixels. Rectangles are half-open:
//! `right` and `bottom` are exclusive, so two frames touch when `a.right == b.left`.

/// Which coordinate axis an operation works on. `X` concerns vertical edges
/// (left/right), `Y` concerns horizontal edges (top/bottom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
}

impl Axis {
    pub const fn other(self) -> Axis {
        match self {
            Axis::X => Axis::Y,
            Axis::Y => Axis::X,
        }
    }
}

/// Identifies one of the four edges of a rectangle.
pub mod edge {
    pub const LEFT: u8 = 0;
    pub const TOP: u8 = 1;
    pub const RIGHT: u8 = 2;
    pub const BOTTOM: u8 = 3;
}

/// The axis an edge constrains: left/right edges are positions on X.
pub const fn edge_axis(e: u8) -> Axis {
    if e == edge::LEFT || e == edge::RIGHT { Axis::X } else { Axis::Y }
}

/// True for the edge with the larger coordinate on its axis (right, bottom).
pub const fn edge_is_far(e: u8) -> bool {
    e == edge::RIGHT || e == edge::BOTTOM
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect { left, top, right, bottom }
    }

    /// Builds a rect from its top-left corner and size.
    pub const fn xywh(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect::new(x, y, x + w, y + h)
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub const fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    /// Coordinate of the near (left/top) edge on `axis`.
    pub const fn near(&self, axis: Axis) -> i32 {
        match axis {
            Axis::X => self.left,
            Axis::Y => self.top,
        }
    }

    /// Coordinate of the far (right/bottom, exclusive) edge on `axis`.
    pub const fn far(&self, axis: Axis) -> i32 {
        match axis {
            Axis::X => self.right,
            Axis::Y => self.bottom,
        }
    }

    /// Extent along `axis`.
    pub const fn size(&self, axis: Axis) -> i32 {
        self.far(axis) - self.near(axis)
    }

    /// The half-open span this rect covers on `axis`.
    pub const fn span(&self, axis: Axis) -> Span {
        Span::new(self.near(axis), self.far(axis))
    }

    /// Moves both edges on `axis` by `delta`.
    pub fn translate(&mut self, axis: Axis, delta: i32) {
        match axis {
            Axis::X => {
                self.left += delta;
                self.right += delta;
            }
            Axis::Y => {
                self.top += delta;
                self.bottom += delta;
            }
        }
    }

    /// Moves a single edge on `axis` by `delta`.
    pub fn shift_edge(&mut self, axis: Axis, side: Side, delta: i32) {
        match (axis, side) {
            (Axis::X, Side::Near) => self.left += delta,
            (Axis::X, Side::Far) => self.right += delta,
            (Axis::Y, Side::Near) => self.top += delta,
            (Axis::Y, Side::Far) => self.bottom += delta,
        }
    }

    pub const fn edge_pos(&self, axis: Axis, side: Side) -> i32 {
        match side {
            Side::Near => self.near(axis),
            Side::Far => self.far(axis),
        }
    }

    /// Area of the intersection with `other`, zero when they do not overlap.
    pub fn intersection_area(&self, other: &Rect) -> i64 {
        let w = self.right.min(other.right) - self.left.max(other.left);
        let h = self.bottom.min(other.bottom) - self.top.max(other.top);
        if w <= 0 || h <= 0 { 0 } else { w as i64 * h as i64 }
    }

    /// Squared distance between the closest points of two rects (0 when overlapping).
    pub fn distance_sq(&self, other: &Rect) -> i64 {
        let dx = (other.left - self.right).max(self.left - other.right).max(0) as i64;
        let dy = (other.top - self.bottom).max(self.top - other.bottom).max(0) as i64;
        dx * dx + dy * dy
    }
}

/// Which edge of the dragged window on a given axis: `Near` is left/top,
/// `Far` is right/bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Near = 0,
    Far = 1,
}

/// A half-open interval `[lo, hi)` on one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub lo: i32,
    pub hi: i32,
}

impl Span {
    pub const fn new(lo: i32, hi: i32) -> Span {
        Span { lo, hi }
    }

    /// Distance between two spans: negative when they overlap, zero when
    /// they touch end to end, positive when there is a gap.
    pub const fn gap(&self, other: &Span) -> i32 {
        let a = other.lo - self.hi;
        let b = self.lo - other.hi;
        if a > b { a } else { b }
    }
}

/// One display: full bounds, work area (taskbar excluded) and effective DPI.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Monitor {
    pub bounds: Rect,
    pub work: Rect,
    pub dpi: u32,
}

/// A visible piece of one edge of another window.
///
/// `pos` is the edge coordinate in the half-open convention (a right edge
/// stores `frame.right`), `lo..hi` is the visible extent along the edge, and
/// `owner` indexes the owning window's frame in the snapshot.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Segment {
    pub pos: i32,
    pub lo: i32,
    pub hi: i32,
    pub owner: u16,
    pub edge: u8,
    pub _pad: u8,
}

impl Segment {
    pub const fn new(edge: u8, pos: i32, lo: i32, hi: i32, owner: u16) -> Segment {
        Segment { pos, lo, hi, owner, edge, _pad: 0 }
    }

    pub const fn span(&self) -> Span {
        Span::new(self.lo, self.hi)
    }
}

/// Index of the monitor that holds the largest part of `rect`, falling back
/// to the nearest one, the way `MonitorFromRect(MONITOR_DEFAULTTONEAREST)` does.
pub fn majority_monitor(monitors: &[Monitor], rect: &Rect) -> Option<usize> {
    let mut best: Option<(usize, i64)> = None;
    for (i, m) in monitors.iter().enumerate() {
        let area = m.bounds.intersection_area(rect);
        if area > 0 && best.is_none_or(|(_, a)| area > a) {
            best = Some((i, area));
        }
    }
    if let Some((i, _)) = best {
        return Some(i);
    }
    let mut nearest: Option<(usize, i64)> = None;
    for (i, m) in monitors.iter().enumerate() {
        let d = m.bounds.distance_sq(rect);
        if nearest.is_none_or(|(_, nd)| d < nd) {
            nearest = Some((i, d));
        }
    }
    nearest.map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_gap_reports_overlap_touch_and_gap() {
        let a = Span::new(0, 10);
        assert!(a.gap(&Span::new(5, 20)) < 0);
        assert_eq!(a.gap(&Span::new(10, 20)), 0);
        assert_eq!(a.gap(&Span::new(13, 20)), 3);
        assert_eq!(Span::new(13, 20).gap(&a), 3);
    }

    #[test]
    fn majority_monitor_prefers_largest_overlap_then_nearest() {
        let mons = [
            Monitor { bounds: Rect::new(0, 0, 100, 100), work: Rect::new(0, 0, 100, 100), dpi: 96 },
            Monitor { bounds: Rect::new(100, 0, 200, 100), work: Rect::new(100, 0, 200, 100), dpi: 120 },
        ];
        assert_eq!(majority_monitor(&mons, &Rect::new(60, 0, 120, 10)), Some(0));
        assert_eq!(majority_monitor(&mons, &Rect::new(80, 0, 140, 10)), Some(1));
        assert_eq!(majority_monitor(&mons, &Rect::new(300, 0, 310, 10)), Some(1));
        assert_eq!(majority_monitor(&[], &Rect::new(0, 0, 1, 1)), None);
    }
}
