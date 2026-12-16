//! DPI helpers: threshold scaling and converting snap deltas between the
//! physical pixels the solver works in and a window's logical coordinates.

use crate::solver::{Kind, Snap};
use crate::geom::Side;

/// The baseline DPI (100% scaling).
pub const BASE_DPI: u32 = 96;

/// Scales a distance given at 100% scaling to a monitor with `dpi`,
/// rounding half up: 10 px at 120 DPI (125%) becomes 13 px.
pub const fn scale_threshold(distance: u32, dpi: u32) -> u32 {
    let dpi = if dpi == 0 { BASE_DPI } else { dpi };
    (distance * dpi + BASE_DPI / 2) / BASE_DPI
}

/// Rounding direction for converting a physical delta to logical units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    Floor,
    Ceil,
    Nearest,
}

/// Picks the rounding that leaves the snapped edge touching its target or
/// overlapping it by under one logical unit, never leaving a gap.
///
/// A near (left/top) edge whose target lies outward should end at or beyond
/// the target, so the delta rounds towards minus infinity; a far edge rounds
/// towards plus infinity. Alignment has no "outside", so it rounds to nearest.
pub fn rounding_for(snap: &Snap) -> Rounding {
    match (snap.kind, snap.side) {
        (Kind::Align, _) => Rounding::Nearest,
        (_, Side::Near) => Rounding::Floor,
        (_, Side::Far) => Rounding::Ceil,
    }
}

/// A linear scale between logical and physical units on one axis:
/// `physical = logical * phys / logical_units`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scale {
    pub phys: i32,
    pub logical: i32,
}

impl Scale {
    pub const IDENTITY: Scale = Scale { phys: 1, logical: 1 };

    /// Scale from a window's DPI (what it believes) to its monitor's DPI.
    pub const fn from_dpi(monitor_dpi: u32, window_dpi: u32) -> Scale {
        if monitor_dpi == 0 || window_dpi == 0 || monitor_dpi == window_dpi {
            Scale::IDENTITY
        } else {
            Scale { phys: monitor_dpi as i32, logical: window_dpi as i32 }
        }
    }

    pub const fn is_identity(&self) -> bool {
        self.phys == self.logical
    }

    /// Logical → physical delta, rounded to nearest.
    pub fn to_phys(&self, logical: i32) -> i32 {
        if self.is_identity() {
            return logical;
        }
        div_round(logical as i64 * self.phys as i64, self.logical as i64, Rounding::Nearest) as i32
    }

    /// Physical → logical delta with an explicit rounding direction.
    pub fn to_logical(&self, phys: i32, rounding: Rounding) -> i32 {
        if self.is_identity() {
            return phys;
        }
        div_round(phys as i64 * self.logical as i64, self.phys as i64, rounding) as i32
    }
}

fn div_round(num: i64, den: i64, rounding: Rounding) -> i64 {
    debug_assert!(den > 0);
    let floor = num.div_euclid(den);
    let rem = num.rem_euclid(den);
    match rounding {
        Rounding::Floor => floor,
        Rounding::Ceil => {
            if rem == 0 { floor } else { floor + 1 }
        }
        Rounding::Nearest => {
            if rem * 2 >= den { floor + 1 } else { floor }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_scales_with_dpi() {
        assert_eq!(scale_threshold(10, 96), 10);
        assert_eq!(scale_threshold(10, 120), 13);
        assert_eq!(scale_threshold(12, 120), 15);
        assert_eq!(scale_threshold(12, 144), 18);
        assert_eq!(scale_threshold(12, 0), 12);
    }

    #[test]
    fn identity_scale_is_exact() {
        let s = Scale::from_dpi(120, 120);
        assert!(s.is_identity());
        assert_eq!(s.to_logical(-7, Rounding::Floor), -7);
        assert_eq!(s.to_phys(9), 9);
    }

    #[test]
    fn virtualized_scale_rounds_in_requested_direction() {
        // Unaware window on a 125% monitor: 1 logical px = 1.25 physical px.
        let s = Scale::from_dpi(120, 96);
        // -4 physical = -3.2 logical
        assert_eq!(s.to_logical(-4, Rounding::Floor), -4);
        assert_eq!(s.to_logical(-4, Rounding::Ceil), -3);
        assert_eq!(s.to_logical(-4, Rounding::Nearest), -3);
        // +4 physical = +3.2 logical
        assert_eq!(s.to_logical(4, Rounding::Ceil), 4);
        assert_eq!(s.to_logical(4, Rounding::Floor), 3);
        assert_eq!(s.to_phys(4), 5);
    }

    #[test]
    fn floor_never_leaves_a_gap_for_near_edges() {
        let s = Scale::from_dpi(120, 96);
        for d in -40..=40 {
            let logical = s.to_logical(d, Rounding::Floor);
            // Mapped back, the edge lands on or beyond (smaller than) the target.
            let back = logical as f64 * 1.25;
            assert!(back <= d as f64 + 1e-9, "d={d} logical={logical} back={back}");
            assert!(back > d as f64 - 1.25 - 1e-9);
        }
    }
}
