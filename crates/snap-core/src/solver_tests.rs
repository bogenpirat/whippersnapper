//! Scenario tests for the solver. Monitor layout mirrors the development
//! machine: two 96-DPI screens and a 120-DPI 4K screen to the right.

extern crate std;
use std::vec::Vec;

use crate::geom::{edge, Monitor, Rect, Segment, Side};
use crate::occlusion::visible_segments;
use crate::solver::*;

fn mon(bounds: Rect, work: Rect, dpi: u32) -> Monitor {
    Monitor { bounds, work, dpi }
}

fn desk() -> Vec<Monitor> {
    std::vec![
        mon(Rect::new(-2560, 0, 0, 1440), Rect::new(-2560, 0, 0, 1400), 96),
        mon(Rect::new(0, 0, 2560, 1440), Rect::new(0, 0, 2560, 1440), 96),
        mon(Rect::new(2560, 0, 6400, 2160), Rect::new(2560, 0, 6400, 2160), 120),
    ]
}

struct Scene {
    monitors: Vec<Monitor>,
    windows: Vec<Rect>,
    segments: Vec<Segment>,
    settings: Settings,
    min_size: (i32, i32),
}

impl Scene {
    fn new() -> Scene {
        Scene {
            monitors: desk(),
            windows: Vec::new(),
            segments: Vec::new(),
            settings: Settings { distance: 10, ..Settings::default() },
            min_size: (0, 0),
        }
    }

    /// Adds a window as a target. Windows are given top-most first, and each
    /// one's edges are clipped by the windows added before it.
    fn window(mut self, frame: Rect) -> Scene {
        let owner = self.windows.len() as u16;
        let above: Vec<Rect> = self.windows.clone();
        for e in [edge::LEFT, edge::TOP, edge::RIGHT, edge::BOTTOM] {
            visible_segments(&frame, e, owner, above.iter().copied(), |s| self.segments.push(s));
        }
        self.windows.push(frame);
        self
    }

    fn settings(mut self, f: impl FnOnce(&mut Settings)) -> Scene {
        f(&mut self.settings);
        self
    }

    fn request(&self, raw: Rect, mode: Mode, prev: Selection) -> Request<'_> {
        Request {
            raw,
            mode,
            settings: self.settings,
            monitors: &self.monitors,
            windows: &self.windows,
            segments: &self.segments,
            min_size: self.min_size,
            max_size: (0, 0),
            prev,
        }
    }

    fn drag(&self, raw: Rect) -> Outcome {
        solve(&self.request(raw, Mode::Move, Selection::default()))
    }

    fn resize(&self, raw: Rect, edges: Edges) -> Outcome {
        solve(&self.request(raw, Mode::Resize(edges), Selection::default()))
    }
}

// ---- screen edges -------------------------------------------------------

#[test]
fn snaps_left_screen_edge_within_distance() {
    let out = Scene::new().drag(Rect::xywh(7, 300, 800, 600));
    assert_eq!(out.rect, Rect::xywh(0, 300, 800, 600));
    let x = out.x.unwrap();
    assert_eq!((x.kind, x.side, x.delta), (Kind::Screen, Side::Near, -7));
    assert!(out.y.is_none());
}

#[test]
fn snaps_at_exact_distance_but_not_one_beyond() {
    let s = Scene::new();
    assert_eq!(s.drag(Rect::xywh(10, 300, 800, 600)).rect.left, 0);
    assert_eq!(s.drag(Rect::xywh(11, 300, 800, 600)).rect.left, 11);
    assert_eq!(s.drag(Rect::xywh(-10, 300, 800, 600)).rect.left, 0);
}

#[test]
fn snaps_to_taskbar_edge_of_work_area() {
    // DISPLAY1's work area ends at y=1400.
    let out = Scene::new().drag(Rect::xywh(-1500, 1400 - 500 + 6, 800, 500));
    assert_eq!(out.rect.bottom, 1400);
}

#[test]
fn screen_corner_snaps_both_axes() {
    let out = Scene::new().drag(Rect::xywh(2560 - 800 + 4, 1440 - 600 - 3, 800, 600));
    assert_eq!(out.rect, Rect::xywh(1760, 840, 800, 600));
}

#[test]
fn threshold_scales_on_high_dpi_monitor() {
    // 10 px at 120 DPI → 13 px.
    let s = Scene::new();
    assert_eq!(s.drag(Rect::xywh(2560 + 13, 300, 800, 600)).rect.left, 2560);
    assert_eq!(s.drag(Rect::xywh(2560 + 14, 300, 800, 600)).rect.left, 2574);
    assert_eq!(s.drag(Rect::xywh(2560 + 13, 300, 800, 600)).threshold, 13);
}

#[test]
fn screen_edge_ignored_when_monitor_does_not_span_the_window() {
    // Window below DISPLAY2's bottom (1440) on DISPLAY3: DISPLAY2's right edge
    // at 2560 must not attract its right edge; DISPLAY3's left edge attracts
    // its left edge instead.
    let out = Scene::new().drag(Rect::xywh(2566, 1600, 400, 300));
    assert_eq!(out.rect.left, 2560);
    let out = Scene::new().drag(Rect::xywh(2560 - 400 + 5, 1600, 400, 300));
    // Right edge at 2565 is only near DISPLAY2's right edge, which does not
    // span y=1600..1900; the window's left edge is nowhere near anything.
    assert!(out.x.is_none());
}

// ---- window adjacency ---------------------------------------------------

#[test]
fn snaps_to_neighbouring_window_edge() {
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500)); // right = 1100
    let out = s.drag(Rect::xywh(1106, 400, 400, 300));
    assert_eq!(out.rect.left, 1100);
    assert_eq!(out.x.unwrap().kind, Kind::Adjacent);

    let out = s.drag(Rect::xywh(500 - 400 - 4, 400, 400, 300));
    assert_eq!(out.rect.right, 500);
}

#[test]
fn no_window_snap_without_perpendicular_overlap() {
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500)); // y 300..800
    let out = s.drag(Rect::xywh(1104, 900, 400, 300)); // y 900..1200, gap 100
    assert!(out.x.is_none());
}

#[test]
fn window_edge_hidden_behind_another_window_is_ignored() {
    // Top-most window covers the right edge of the target for y 250..900.
    let s = Scene::new()
        .window(Rect::xywh(1000, 250, 400, 650)) // occluder, columns 1000..1400
        .window(Rect::xywh(500, 300, 600, 500)); // target, right edge column 1099
    let out = s.drag(Rect::xywh(1500 + 3, 400, 300, 200));
    // Occluder's own right edge is at 1400, not near 1503; target edge hidden.
    assert!(out.x.is_none());
    // Near the occluder's right edge it does snap.
    let out = s.drag(Rect::xywh(1404, 400, 300, 200));
    assert_eq!(out.rect.left, 1400);
}

#[test]
fn partially_hidden_edge_snaps_only_where_visible() {
    let s = Scene::new()
        .window(Rect::xywh(900, 300, 400, 250)) // hides target's right edge for y 300..550
        .window(Rect::xywh(500, 300, 600, 500)); // target right edge 1100, y 300..800
    // Dragged window sits at y 300..500: only the hidden part is adjacent.
    // (Its left edge is near the occluder's interior, not an edge.)
    let out = s.drag(Rect::xywh(1104, 300 + 20, 150, 180));
    assert_ne!(out.rect.left, 1100);
    // At y 600..700 the edge is visible.
    let out = s.drag(Rect::xywh(1104, 600, 150, 100));
    assert_eq!(out.rect.left, 1100);
}

// ---- corners -------------------------------------------------------------

#[test]
fn diagonal_neighbour_snaps_corner_to_corner() {
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500)); // br corner (1100, 800)
    let out = s.drag(Rect::xywh(1105, 806, 300, 200));
    assert_eq!(out.rect, Rect::xywh(1100, 800, 300, 200));
    assert_eq!(out.x.unwrap().kind, Kind::Adjacent);
    assert_eq!(out.y.unwrap().kind, Kind::Adjacent);
}

#[test]
fn corner_snapping_can_be_disabled() {
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500)).settings(|s| s.corners = false);
    let out = s.drag(Rect::xywh(1105, 806, 300, 200));
    assert_eq!(out.rect, Rect::xywh(1105, 806, 300, 200));
}

#[test]
fn corner_beats_single_closer_edge() {
    // W's bottom-right corner is 8 px away diagonally; V's left edge is only
    // 1 px from the dragged window's right edge. Two snapped axes outrank one.
    let s = Scene::new()
        .window(Rect::xywh(500, 300, 600, 500)) // W: right 1100, bottom 800
        .window(Rect::xywh(1409, 700, 300, 400)); // V: left 1409, spans y 700..1100
    let out = s.drag(Rect::xywh(1108, 808, 300, 200));
    assert_eq!((out.rect.left, out.rect.top), (1100, 800));
    // With corners disabled, the single nearby edge wins instead.
    let s = s.settings(|s| s.corners = false);
    let out = s.drag(Rect::xywh(1108, 808, 300, 200));
    assert_eq!(out.rect, Rect::xywh(1109, 808, 300, 200));
}

// ---- alignment ---------------------------------------------------------------

#[test]
fn stacked_window_aligns_left_edges() {
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500)); // bottom 800, left 500
    let out = s.drag(Rect::xywh(504, 805, 400, 200));
    assert_eq!(out.rect, Rect::xywh(500, 800, 400, 200));
    assert_eq!(out.x.unwrap().kind, Kind::Align);
    assert_eq!(out.y.unwrap().kind, Kind::Adjacent);
}

#[test]
fn side_by_side_window_aligns_tops() {
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500)); // right 1100, top 300
    let out = s.drag(Rect::xywh(1102, 296, 400, 200));
    assert_eq!(out.rect, Rect::xywh(1100, 300, 400, 200));
    assert_eq!(out.y.unwrap().kind, Kind::Align);
}

#[test]
fn no_alignment_unless_windows_touch() {
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500));
    // Far below the window: left edges are close but the windows don't touch.
    let out = s.drag(Rect::xywh(504, 900, 400, 200));
    assert!(out.x.is_none());
}

#[test]
fn alignment_can_be_disabled() {
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500)).settings(|s| s.align = false);
    let out = s.drag(Rect::xywh(504, 805, 400, 200));
    assert_eq!(out.rect, Rect::xywh(504, 800, 400, 200));
}

// ---- conflicts -------------------------------------------------------------

#[test]
fn nearer_of_two_targets_wins() {
    let s = Scene::new()
        .window(Rect::xywh(100, 300, 300, 500)) // right 400
        .window(Rect::xywh(1000, 300, 300, 500)); // left 1000
    // Width 590: left 404 (4 from 400), right 994 (6 from 1000).
    let out = s.drag(Rect::xywh(404, 400, 590, 200));
    assert_eq!(out.rect.left, 400);
    // Shifted: left 408 (8), right 998 (2).
    let out = s.drag(Rect::xywh(408, 400, 590, 200));
    assert_eq!(out.rect.right, 1000);
}

#[test]
fn gap_exactly_window_width_fills_it() {
    let s = Scene::new()
        .window(Rect::xywh(100, 300, 300, 500)) // right 400
        .window(Rect::xywh(1000, 300, 300, 500)); // left 1000
    let out = s.drag(Rect::xywh(403, 400, 600, 200));
    assert_eq!((out.rect.left, out.rect.right), (400, 1000));
}

#[test]
fn coincident_screen_and_window_edges_prefer_screen() {
    // A window whose right edge sits on the monitor boundary.
    let s = Scene::new().window(Rect::xywh(2000, 300, 560, 500));
    let out = s.drag(Rect::xywh(2560 - 300 + 3, 400, 300, 200));
    assert_eq!(out.rect.right, 2560);
    assert_eq!(out.x.unwrap().kind, Kind::Screen);
}

#[test]
fn previous_target_is_sticky_against_slightly_closer_rival() {
    let s = Scene::new()
        .window(Rect::xywh(100, 300, 300, 500)) // right 400
        .window(Rect::xywh(1000, 300, 300, 500)); // left 1000
    let raw = Rect::xywh(405, 400, 590, 200); // left 5 from 400, right 5 from 1000
    let first = solve(&s.request(raw, Mode::Move, Selection::default()));
    let chosen = first.x.unwrap().side;
    // Jiggle by one pixel towards the other target: the previous choice holds.
    let jiggle = match chosen {
        Side::Near => Rect::xywh(406, 400, 590, 200),
        Side::Far => Rect::xywh(404, 400, 590, 200),
    };
    let second = solve(&s.request(jiggle, Mode::Move, first.selection()));
    assert_eq!(second.x.unwrap().side, chosen);
    // Without the history, the closer rival would win.
    let fresh = solve(&s.request(jiggle, Mode::Move, Selection::default()));
    assert_ne!(fresh.x.unwrap().side, chosen);
}

#[test]
fn snapping_is_stateless_and_releases_beyond_distance() {
    let s = Scene::new();
    let mut prev = Selection::default();
    for left in (0..=30).rev() {
        let out = solve(&s.request(Rect::xywh(left, 300, 400, 300), Mode::Move, prev));
        // Stickiness never extends the reach beyond the distance.
        assert_eq!(out.rect.left, if left <= 10 { 0 } else { left });
        prev = out.selection();
    }
}

// ---- mixed DPI --------------------------------------------------------------

#[test]
fn majority_guard_blocks_cross_dpi_pull() {
    // Neighbour right edge at 2565; dragged window 1000 wide with left edge at
    // 2058 → spans 2058..3058, 502 on DISPLAY2 vs 498 on DISPLAY3: majority 96.
    // Its right edge (3058) is nowhere near anything; its left edge is far
    // from 2565. Use a neighbour whose LEFT edge pulls the dragged right edge.
    let s = Scene::new().window(Rect::xywh(3062, 300, 400, 500)); // left 3062
    let raw = Rect::xywh(2058, 400, 1000, 200); // right 3058, 4 px from 3062
    // Snapping right edge to 3062 shifts by +4: 2062..3062 → 498|502 → DISPLAY3.
    let out = s.drag(raw);
    assert!(out.x.is_none(), "snap would flip DPI: {:?}", out);
    assert_eq!(out.rect, raw);
}

#[test]
fn majority_guard_allows_crossing_between_equal_dpi_monitors() {
    // Same construction across the DISPLAY1|DISPLAY2 boundary (both 96).
    let s = Scene::new().window(Rect::xywh(502, 300, 400, 500)); // left 502
    let raw = Rect::xywh(-502, 400, 1000, 200); // right 498, 4 px from 502
    let out = s.drag(raw);
    assert_eq!(out.rect.right, 502);
}

// ---- resizing --------------------------------------------------------------

#[test]
fn resize_snaps_only_the_moving_edge() {
    let s = Scene::new().window(Rect::xywh(1000, 300, 300, 500)); // left 1000
    let edges = Edges { right: true, ..Edges::default() };
    let out = s.resize(Rect::new(400, 400, 994, 600), edges);
    assert_eq!(out.rect, Rect::new(400, 400, 1000, 600));
    // Left edge near the screen edge is not moving and stays put.
    let out = s.resize(Rect::new(4, 400, 700, 600), edges);
    assert_eq!(out.rect.left, 4);
}

#[test]
fn resize_corner_snaps_both_axes() {
    let s = Scene::new();
    let edges = Edges { right: true, bottom: true, ..Edges::default() };
    let out = s.resize(Rect::new(1000, 600, 2556, 1435), edges);
    assert_eq!(out.rect, Rect::new(1000, 600, 2560, 1440));
}

#[test]
fn resize_snap_respects_minimum_size() {
    let mut s = Scene::new().window(Rect::xywh(1000, 300, 300, 500)); // right 1300
    s.min_size = (200, 100);
    let edges = Edges { left: true, ..Edges::default() };
    // Left edge at 1306 → snapping to 1300 would grow, fine.
    let out = s.resize(Rect::new(1306, 400, 1505, 600), edges);
    assert_eq!(out.rect.left, 1300);
    // Left edge at 1294 with right at 1495: snapping to 1300 shrinks to 195 < 200.
    let out = s.resize(Rect::new(1294, 400, 1495, 600), edges);
    assert_eq!(out.rect.left, 1294);
}

#[test]
fn resize_never_moves_the_opposite_edge() {
    let s = Scene::new().window(Rect::xywh(1000, 300, 300, 500));
    let edges = Edges { left: true, ..Edges::default() };
    let out = s.resize(Rect::new(1296, 400, 1800, 600), edges);
    assert_eq!(out.rect.right, 1800);
    assert_eq!(out.rect.left, 1300);
}

// ---- toggles & degenerate input --------------------------------------------

#[test]
fn screen_and_window_toggles_disable_their_targets() {
    let s = Scene::new().settings(|s| s.screen_edges = false);
    assert!(s.drag(Rect::xywh(5, 300, 400, 300)).x.is_none());
    let s = Scene::new().window(Rect::xywh(500, 300, 600, 500)).settings(|s| s.window_edges = false);
    assert!(s.drag(Rect::xywh(1104, 400, 400, 300)).x.is_none());
}

#[test]
fn zero_distance_or_empty_rect_is_a_no_op() {
    let s = Scene::new().settings(|s| s.distance = 0);
    let raw = Rect::xywh(3, 3, 400, 300);
    assert_eq!(s.drag(raw).rect, raw);
    let s = Scene::new();
    let empty = Rect::new(10, 10, 10, 50);
    assert_eq!(s.drag(empty).rect, empty);
}

#[test]
fn many_targets_stay_bounded_and_pick_nearest() {
    let mut s = Scene::new();
    for i in 0..100 {
        s = s.window(Rect::xywh(100 + i * 2, 2000, 10, 10)); // all far away in y
    }
    s = s.window(Rect::xywh(1500, 300, 200, 200)); // right 1700
    let out = s.drag(Rect::xywh(1703, 350, 100, 100));
    assert_eq!(out.rect.left, 1700);
}
