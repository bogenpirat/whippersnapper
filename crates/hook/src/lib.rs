//! `wsnap_hook64.dll` / `wsnap_hook32.dll`: loaded into the dragged window's
//! process for the duration of one drag via a thread-scoped `WH_CALLWNDPROC`
//! hook.
//!
//! The hook itself cannot change messages (Windows hands it a copy of the
//! rect), so when it sees the drag start it subclasses the dragged window
//! (`SetWindowSubclass`). The subclass procedure rewrites the proposed rect
//! of `WM_MOVING` / `WM_SIZING` so the window's visible frame snaps to the
//! targets in the shared snapshot, and removes itself on `WM_EXITSIZEMOVE`.
//!
//! While subclassed, the DLL holds an extra reference on itself so that
//! removing the hook can never unload code a live subclass still points to.
//! The reference is released by a new thread running `FreeLibrary`, so no
//! code of this DLL runs after the last reference goes away.
//!
//! Rules for code in this crate: never allocate on the hot path, never panic
//! across the FFI boundary, always call `CallNextHookEx`.

mod geometry;
mod mapping;
mod subclass;

use core::ptr::null_mut;
use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};

use shared::{flags, DebugEntry};
use snap_core::{rounding_for, solve, Edges, Mode, Rect, Request, Selection};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use geometry::Geometry;

/// Per-drag state. Only the dragged window's thread touches it, but atomics
/// keep it free of `static mut`.
static DRAG_GENERATION: AtomicU32 = AtomicU32::new(u32::MAX);
static PREV_SELECTION: AtomicU64 = AtomicU64::new(0);
/// Cached min/max frame size for resizes in physical px; `-1` = not queried.
static MIN_W: AtomicI32 = AtomicI32::new(-1);
static MIN_H: AtomicI32 = AtomicI32::new(-1);
static MAX_W: AtomicI32 = AtomicI32::new(-1);
static MAX_H: AtomicI32 = AtomicI32::new(-1);

/// The hook procedure, exported as `CallWndProc` on both architectures.
///
/// # Safety
/// Called by the system as a `HOOKPROC` with a valid `CWPSTRUCT` pointer.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn CallWndProc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam != 0 {
        // SAFETY: for HC_ACTION, lparam points to a CWPSTRUCT.
        let cwp = unsafe { &*(lparam as *const CWPSTRUCT) };
        if matches!(cwp.message, WM_MOVING | WM_SIZING | WM_ENTERSIZEMOVE) {
            let _ = std::panic::catch_unwind(|| unsafe { on_drag_message(cwp) });
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// # Safety
/// Standard DLL entry point.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: HINSTANCE, reason: u32, reserved: *mut core::ffi::c_void) -> i32 {
    match reason {
        DLL_PROCESS_ATTACH => unsafe {
            DisableThreadLibraryCalls(module);
        },
        // On process exit (reserved != null) the OS reclaims everything.
        DLL_PROCESS_DETACH if reserved.is_null() => mapping::release(),
        _ => {}
    }
    1
}

/// Hook side: make sure the dragged window is subclassed for this drag.
unsafe fn on_drag_message(cwp: &CWPSTRUCT) {
    let Some(snap) = mapping::snapshot() else { return };
    let Some(token) = snap.read_begin() else { return };
    if !snap.is_valid() || snap.target_hwnd != cwp.hwnd as usize as u64 || snap.config.enabled == 0 {
        return;
    }
    let generation = snap.generation;
    if !snap.read_valid(token) {
        return;
    }
    if cwp.message == WM_ENTERSIZEMOVE || DRAG_GENERATION.load(Ordering::Relaxed) != generation {
        reset_drag(generation);
    }
    unsafe { subclass::attach(cwp.hwnd) };
}

/// Subclass side: snaps the proposed rect of a `WM_MOVING` / `WM_SIZING`.
///
/// # Safety
/// `rect` must be the message's RECT pointer, on the window's thread.
pub(crate) unsafe fn snap_rect(hwnd: HWND, message: u32, wparam: WPARAM, rect: *mut RECT) {
    if rect.is_null() {
        return;
    }
    let Some(snap) = mapping::snapshot() else { return };
    let Some(token) = snap.read_begin() else { return };
    if !snap.is_valid() || snap.target_hwnd != hwnd as usize as u64 {
        return;
    }
    let cfg = snap.config;
    if cfg.enabled == 0 || (message == WM_SIZING && !cfg.has(flags::RESIZE)) {
        return;
    }
    if DRAG_GENERATION.load(Ordering::Relaxed) != snap.generation {
        reset_drag(snap.generation);
    }
    if cfg.bypass_vk != 0 && unsafe { GetAsyncKeyState(cfg.bypass_vk as i32) } < 0 {
        PREV_SELECTION.store(0, Ordering::Relaxed);
        return;
    }

    let Some(geo) = (unsafe { Geometry::capture(hwnd) }) else { return };
    // SAFETY: WM_MOVING/WM_SIZING carry a pointer to the proposed RECT.
    let proposed = unsafe { &mut *rect };
    let raw = geo.frame_of(proposed);

    let mode = if message == WM_SIZING { Mode::Resize(sizing_edges(wparam as u32)) } else { Mode::Move };
    let (min_size, max_size) = if message == WM_SIZING { unsafe { track_limits(hwnd, &geo) } } else { ((0, 0), (0, 0)) };

    let req = Request {
        raw,
        mode,
        settings: cfg.snap_settings(),
        monitors: snap.monitors(),
        windows: snap.windows(),
        segments: snap.segments(),
        min_size,
        max_size,
        prev: Selection::unpack(PREV_SELECTION.load(Ordering::Relaxed)),
    };
    let out = solve(&req);
    if !snap.read_valid(token) {
        return;
    }
    PREV_SELECTION.store(out.selection().pack(), Ordering::Relaxed);

    if out.x.is_some() || out.y.is_some() {
        let rx = out.x.as_ref().map(rounding_for);
        let ry = out.y.as_ref().map(rounding_for);
        geo.apply_delta(proposed, &raw, &out.rect, rx, ry);
    }

    if cfg.has(flags::DEBUG)
        && let Some(ring) = mapping::debug_ring()
    {
        ring.push(DebugEntry {
            generation: snap.generation,
            message,
            raw,
            out: out.rect,
            x_kind: out.x.map_or(-1, |s| s.kind as i32),
            y_kind: out.y.map_or(-1, |s| s.kind as i32),
            scale_phys: geo.scale.phys,
            scale_logical: geo.scale.logical,
            threshold: out.threshold,
            _pad: 0,
        });
    }
}

fn reset_drag(generation: u32) {
    DRAG_GENERATION.store(generation, Ordering::Relaxed);
    PREV_SELECTION.store(0, Ordering::Relaxed);
    for a in [&MIN_W, &MIN_H, &MAX_W, &MAX_H] {
        a.store(-1, Ordering::Relaxed);
    }
}

fn sizing_edges(wmsz: u32) -> Edges {
    let mut e = Edges::default();
    match wmsz {
        WMSZ_LEFT => e.left = true,
        WMSZ_RIGHT => e.right = true,
        WMSZ_TOP => e.top = true,
        WMSZ_BOTTOM => e.bottom = true,
        WMSZ_TOPLEFT => (e.top, e.left) = (true, true),
        WMSZ_TOPRIGHT => (e.top, e.right) = (true, true),
        WMSZ_BOTTOMLEFT => (e.bottom, e.left) = (true, true),
        WMSZ_BOTTOMRIGHT => (e.bottom, e.right) = (true, true),
        _ => {}
    }
    e
}

/// Minimum and maximum *frame* size in physical px, asked from the window
/// itself once per drag (`WM_GETMINMAXINFO`), so a resize snap never
/// violates the app's limits (the system would clamp by moving the opposite
/// edge, which looks like a jump).
unsafe fn track_limits(hwnd: HWND, geo: &Geometry) -> ((i32, i32), (i32, i32)) {
    if MIN_W.load(Ordering::Relaxed) < 0 {
        let (min, max) = unsafe { geo.query_track_size(hwnd) };
        MIN_W.store(min.0, Ordering::Relaxed);
        MIN_H.store(min.1, Ordering::Relaxed);
        MAX_W.store(max.0, Ordering::Relaxed);
        MAX_H.store(max.1, Ordering::Relaxed);
    }
    (
        (MIN_W.load(Ordering::Relaxed), MIN_H.load(Ordering::Relaxed)),
        (MAX_W.load(Ordering::Relaxed), MAX_H.load(Ordering::Relaxed)),
    )
}

/// Converts a Win32 RECT to the solver's rect.
pub(crate) fn to_rect(r: &RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

