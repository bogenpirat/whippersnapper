//! Geometry and snap solving for Whippersnapper.
//!
//! This crate has no OS dependencies and does not allocate, so the hook DLL
//! can run it inside a foreign process (32- or 64-bit) on every `WM_MOVING`.
#![no_std]

pub mod dpi;
pub mod geom;
pub mod occlusion;
pub mod solver;

pub use dpi::{rounding_for, scale_threshold, Rounding, Scale};
pub use geom::{edge, majority_monitor, Axis, Monitor, Rect, Segment, Side, Span};
pub use occlusion::visible_segments;
pub use solver::{solve, Edges, Kind, Mode, Outcome, Request, Selection, Settings, Snap, TargetKey};

#[cfg(test)]
mod solver_tests;
