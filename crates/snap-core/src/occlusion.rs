//! Clipping of window edges against the windows stacked above them, so that
//! only edges the user can actually see become snap targets.

use crate::geom::{edge, Rect, Segment};

/// Most visible pieces one edge can be split into. When more occluders cut an
/// edge, the extra occluders are ignored and that part counts as visible.
const MAX_PIECES: usize = 32;

/// Emits the visible pieces of edge `which` of `frame` (owned by window
/// `owner`) after removing every part covered by one of `occluders`.
///
/// An occluder hides the edge where it covers the edge's outermost pixel row
/// or column: `frame.left` for a left edge, `frame.right - 1` for a right edge.
pub fn visible_segments<I, F>(frame: &Rect, which: u8, owner: u16, occluders: I, mut emit: F)
where
    I: IntoIterator<Item = Rect>,
    F: FnMut(Segment),
{
    let (pos, line, lo, hi) = match which {
        edge::LEFT => (frame.left, frame.left, frame.top, frame.bottom),
        edge::RIGHT => (frame.right, frame.right - 1, frame.top, frame.bottom),
        edge::TOP => (frame.top, frame.top, frame.left, frame.right),
        _ => (frame.bottom, frame.bottom - 1, frame.left, frame.right),
    };
    if hi <= lo {
        return;
    }
    let vertical = which == edge::LEFT || which == edge::RIGHT;

    let mut pieces = [(0i32, 0i32); MAX_PIECES];
    pieces[0] = (lo, hi);
    let mut count = 1usize;

    for occ in occluders {
        let (covers_line, cut_lo, cut_hi) = if vertical {
            (occ.left <= line && line < occ.right, occ.top, occ.bottom)
        } else {
            (occ.top <= line && line < occ.bottom, occ.left, occ.right)
        };
        if !covers_line || cut_hi <= cut_lo {
            continue;
        }
        count = subtract(&mut pieces, count, cut_lo, cut_hi);
        if count == 0 {
            return;
        }
    }

    for &(a, b) in &pieces[..count] {
        emit(Segment::new(which, pos, a, b, owner));
    }
}

/// Removes `[cut_lo, cut_hi)` from the sorted, disjoint `pieces[..count]` and
/// returns the new count. If a split would overflow the buffer, the cut is
/// skipped for that piece (it stays visible).
fn subtract(pieces: &mut [(i32, i32); MAX_PIECES], count: usize, cut_lo: i32, cut_hi: i32) -> usize {
    let mut out = [(0i32, 0i32); MAX_PIECES];
    let mut n = 0usize;
    for &(a, b) in &pieces[..count] {
        if cut_hi <= a || b <= cut_lo {
            out[n] = (a, b);
            n += 1;
            continue;
        }
        let left = (a, cut_lo.min(b));
        let right = (cut_hi.max(a), b);
        let keep_left = left.1 > left.0;
        let keep_right = right.1 > right.0;
        let needed = keep_left as usize + keep_right as usize;
        if n + needed > MAX_PIECES {
            out[n] = (a, b);
            n += 1;
            continue;
        }
        if keep_left {
            out[n] = left;
            n += 1;
        }
        if keep_right {
            out[n] = right;
            n += 1;
        }
    }
    *pieces = out;
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(frame: Rect, which: u8, occ: &[Rect]) -> ([(i32, i32, i32); 8], usize) {
        let mut out = [(0, 0, 0); 8];
        let mut n = 0;
        visible_segments(&frame, which, 7, occ.iter().copied(), |s| {
            assert_eq!(s.owner, 7);
            assert_eq!(s.edge, which);
            out[n] = (s.pos, s.lo, s.hi);
            n += 1;
        });
        (out, n)
    }

    #[test]
    fn unoccluded_edge_is_fully_visible() {
        let (s, n) = collect(Rect::new(100, 100, 300, 400), edge::RIGHT, &[]);
        assert_eq!(&s[..n], &[(300, 100, 400)]);
    }

    #[test]
    fn occluder_in_the_middle_splits_the_edge() {
        let occ = [Rect::new(250, 200, 350, 250)];
        let (s, n) = collect(Rect::new(100, 100, 300, 400), edge::RIGHT, &occ);
        assert_eq!(&s[..n], &[(300, 100, 200), (300, 250, 400)]);
    }

    #[test]
    fn occluder_ending_exactly_at_the_edge_does_not_hide_it() {
        // Occluder covers columns 200..299? No: it ends at 299, so column 299 stays visible.
        let occ = [Rect::new(200, 0, 299, 1000)];
        let (s, n) = collect(Rect::new(100, 100, 300, 400), edge::RIGHT, &occ);
        assert_eq!(&s[..n], &[(300, 100, 400)]);
        // Touching on the outside does not hide the edge either.
        let occ = [Rect::new(300, 0, 400, 1000)];
        let (s, n) = collect(Rect::new(100, 100, 300, 400), edge::RIGHT, &occ);
        assert_eq!(&s[..n], &[(300, 100, 400)]);
    }

    #[test]
    fn fully_covered_edge_emits_nothing() {
        let occ = [Rect::new(0, 0, 1000, 1000)];
        let (_, n) = collect(Rect::new(100, 100, 300, 400), edge::TOP, &occ);
        assert_eq!(n, 0);
    }

    #[test]
    fn several_occluders_merge_correctly() {
        let occ = [Rect::new(0, 50, 150, 120), Rect::new(0, 100, 150, 200), Rect::new(0, 380, 150, 500)];
        let (s, n) = collect(Rect::new(100, 0, 300, 400), edge::LEFT, &occ);
        assert_eq!(&s[..n], &[(100, 0, 50), (100, 200, 380)]);
    }

    #[test]
    fn bottom_edge_uses_last_row() {
        let occ = [Rect::new(0, 399, 150, 500)];
        let (s, n) = collect(Rect::new(100, 0, 300, 400), edge::BOTTOM, &occ);
        assert_eq!(&s[..n], &[(400, 150, 300)]);
    }
}
