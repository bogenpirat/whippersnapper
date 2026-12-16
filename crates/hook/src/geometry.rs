//! Coordinate conversion between the dragged window's own (possibly
//! DPI-virtualized) coordinates and the physical pixels the solver uses.
//!
//! Captured fresh on every message: after a DPI change mid-drag, the window's
//! size, invisible border width and scale all change, and stale values would
//! make the window jump.

use core::mem::size_of;

use snap_core::{Rect, Rounding, Scale};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, GetWindowDpiAwarenessContext,
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SendMessageW, MINMAXINFO, SM_CXMAXTRACK, SM_CXMINTRACK, SM_CYMAXTRACK, SM_CYMINTRACK,
    WM_GETMINMAXINFO,
};

use crate::to_rect;

pub struct Geometry {
    /// Window rect in the window's own coordinate space.
    pub logical: Rect,
    /// Window rect in physical pixels.
    pub physical: Rect,
    /// Invisible resize borders (physical px): left, top, right, bottom.
    pub insets: (i32, i32, i32, i32),
    pub scale: Scale,
}

/// Restores the thread's DPI awareness when dropped.
struct DpiContextGuard(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);

impl Drop for DpiContextGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: restoring a context previously returned by the system.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

impl Geometry {
    /// # Safety
    /// Must run on the window's own thread (inside the hook).
    pub unsafe fn capture(hwnd: HWND) -> Option<Geometry> {
        unsafe {
            let window_ctx = GetWindowDpiAwarenessContext(hwnd);
            let _restore = DpiContextGuard(SetThreadDpiAwarenessContext(window_ctx));

            let mut logical = RECT::default();
            if GetWindowRect(hwnd, &mut logical) == 0 {
                return None;
            }
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let mut physical = RECT::default();
            if GetWindowRect(hwnd, &mut physical) == 0 {
                return None;
            }
            let mut frame = RECT::default();
            let hr = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                &mut frame as *mut RECT as *mut _,
                size_of::<RECT>() as u32,
            );

            let logical = to_rect(&logical);
            let physical = to_rect(&physical);
            let frame = if hr >= 0 { to_rect(&frame) } else { physical };
            let insets = sane_insets(&physical, &frame);

            let scale = if logical == physical {
                Scale::IDENTITY
            } else {
                let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let (mut dx, mut dy) = (0u32, 0u32);
                let monitor_dpi = if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) >= 0 { dx } else { 0 };
                let s = Scale::from_dpi(monitor_dpi, GetDpiForWindow(hwnd));
                if s.is_identity() && logical.width() > 0 {
                    Scale { phys: physical.width(), logical: logical.width() }
                } else {
                    s
                }
            };
            Some(Geometry { logical, physical, insets, scale })
        }
    }

    fn to_phys_x(&self, x: i32) -> i32 {
        self.physical.left + self.scale.to_phys(x - self.logical.left)
    }

    fn to_phys_y(&self, y: i32) -> i32 {
        self.physical.top + self.scale.to_phys(y - self.logical.top)
    }

    /// The visible frame (physical px) of a proposed window rect given in
    /// the window's coordinates.
    pub fn frame_of(&self, proposed: &RECT) -> Rect {
        let (il, it, ir, ib) = self.insets;
        Rect::new(
            self.to_phys_x(proposed.left) + il,
            self.to_phys_y(proposed.top) + it,
            self.to_phys_x(proposed.right) - ir,
            self.to_phys_y(proposed.bottom) - ib,
        )
    }

    /// Moves the proposed rect's edges by the physical difference between
    /// `raw` and `snapped`, converted to the window's units with the given
    /// per-axis rounding.
    pub fn apply_delta(&self, proposed: &mut RECT, raw: &Rect, snapped: &Rect, rx: Option<Rounding>, ry: Option<Rounding>) {
        let conv = |d: i32, r: Option<Rounding>| if d == 0 { 0 } else { self.scale.to_logical(d, r.unwrap_or(Rounding::Nearest)) };
        proposed.left += conv(snapped.left - raw.left, rx);
        proposed.right += conv(snapped.right - raw.right, rx);
        proposed.top += conv(snapped.top - raw.top, ry);
        proposed.bottom += conv(snapped.bottom - raw.bottom, ry);
    }

    /// Asks the window for its tracking limits and returns them as frame
    /// sizes in physical px: `((min_w, min_h), (max_w, max_h))`.
    ///
    /// # Safety
    /// Must run on the window's own thread.
    pub unsafe fn query_track_size(&self, hwnd: HWND) -> ((i32, i32), (i32, i32)) {
        unsafe {
            let dpi = GetDpiForWindow(hwnd);
            let mut mmi = MINMAXINFO {
                ptMinTrackSize: POINT { x: GetSystemMetricsForDpi(SM_CXMINTRACK, dpi), y: GetSystemMetricsForDpi(SM_CYMINTRACK, dpi) },
                ptMaxTrackSize: POINT { x: GetSystemMetricsForDpi(SM_CXMAXTRACK, dpi), y: GetSystemMetricsForDpi(SM_CYMAXTRACK, dpi) },
                ..Default::default()
            };
            SendMessageW(hwnd, WM_GETMINMAXINFO, 0, &mut mmi as *mut MINMAXINFO as isize);
            let (il, it, ir, ib) = self.insets;
            let w = |v: i32| (self.scale.to_phys(v) - il - ir).max(0);
            let h = |v: i32| (self.scale.to_phys(v) - it - ib).max(0);
            ((w(mmi.ptMinTrackSize.x), h(mmi.ptMinTrackSize.y)), (w(mmi.ptMaxTrackSize.x), h(mmi.ptMaxTrackSize.y)))
        }
    }
}

/// Insets between the window rect and its visible frame; zero if DWM reports
/// something implausible (e.g. a frame outside the window rect).
fn sane_insets(window: &Rect, frame: &Rect) -> (i32, i32, i32, i32) {
    let i = (frame.left - window.left, frame.top - window.top, window.right - frame.right, window.bottom - frame.bottom);
    let ok = |v: i32| (0..=64).contains(&v);
    if ok(i.0) && ok(i.1) && ok(i.2) && ok(i.3) { i } else { (0, 0, 0, 0) }
}
