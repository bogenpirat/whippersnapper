//! Keeps fullscreen apps free of injection.
//!
//! Exclusive fullscreen and borderless "windowed fullscreen" both count. A
//! process counts as fullscreen if any of its windows is fullscreen (see
//! [`classify`]) or if Windows reports exclusive Direct3D fullscreen while
//! its window is in front and fills its monitor. Once seen fullscreen, a
//! process stays on the deny list for the rest of its lifetime (and its
//! executable is remembered on disk by the caller), so a game switched back
//! to windowed mode still never receives the hook DLL. Programs known not to
//! be games are only held back while they are fullscreen.

use std::collections::HashSet;

use snap_core::{majority_monitor, Monitor, Rect};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetForegroundWindow, GetWindowLongPtrW, IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE, GWL_STYLE,
    WS_CAPTION, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
};

use crate::snapshot::{is_shell_window, top_level_windows};
use crate::util::{is_cloaked, window_rect, window_thread_process, Process};

/// Identifies a process across PID reuse.
pub type ProcessKey = (u32, u64);

pub fn process_key(pid: u32) -> Option<ProcessKey> {
    Process::open_limited(pid).map(|p| (pid, p.creation_time()))
}

/// A window may fall short of the monitor by this much and still cover it
/// (some borderless modes leave a pixel free).
const TOLERANCE: i32 = 2;

fn covers(r: &Rect, b: &Rect) -> bool {
    r.left <= b.left + TOLERANCE && r.top <= b.top + TOLERANCE && r.right >= b.right - TOLERANCE && r.bottom >= b.bottom - TOLERANCE
}

/// What [`classify`] needs to know about a window.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// `GetWindowRect`, physical pixels.
    pub window: Rect,
    /// The client area in screen coordinates, physical pixels.
    pub client: Rect,
    /// The style has a title bar (`WS_CAPTION`).
    pub caption: bool,
    pub maximized: bool,
}

/// Whether a window on a monitor with bounds `monitor` is fullscreen.
///
/// - Without a title bar (borderless/popup): fullscreen if it covers the
///   monitor. This is borderless "windowed fullscreen".
/// - Maximized with a title bar: an ordinary maximized window, not
///   fullscreen (browsers keep the style even with their own title bar).
/// - Otherwise with a title bar: fullscreen only if its client area covers
///   the monitor and the title bar has been pushed off the top of it. A
///   normal window that was merely sized to fill the screen keeps its title
///   bar on screen.
pub fn classify(s: &Shape, monitor: &Rect) -> bool {
    if !s.caption {
        return covers(&s.window, monitor);
    }
    if s.maximized {
        return false;
    }
    covers(&s.client, monitor) && s.window.top < monitor.top - TOLERANCE
}

fn shape(hwnd: HWND) -> Option<Shape> {
    let window = window_rect(hwnd)?;
    let mut c = RECT::default();
    let mut origin = POINT { x: 0, y: 0 };
    unsafe {
        if GetClientRect(hwnd, &mut c) == 0 || ClientToScreen(hwnd, &mut origin) == 0 {
            return None;
        }
    }
    let client = Rect::new(origin.x, origin.y, origin.x + c.right, origin.y + c.bottom);
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    Some(Shape { window, client, caption: style & WS_CAPTION == WS_CAPTION, maximized: unsafe { IsZoomed(hwnd) } != 0 })
}

/// The shape of a visible, interactive window and the bounds of the monitor
/// it is mostly on.
fn candidate(hwnd: HWND, monitors: &[Monitor]) -> Option<(Shape, Rect)> {
    unsafe {
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return None;
        }
    }
    if is_cloaked(hwnd) || is_shell_window(hwnd) {
        return None;
    }
    // Overlays (e.g. the GPU driver's) cover the screen but never take
    // keyboard focus or clicks, so they cannot be an app in use.
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if ex & WS_EX_NOACTIVATE != 0 || (ex & WS_EX_LAYERED != 0 && ex & WS_EX_TRANSPARENT != 0) {
        return None;
    }
    let s = shape(hwnd)?;
    let i = majority_monitor(monitors, &s.window)?;
    Some((s, monitors[i].bounds))
}

/// A visible, interactive window that is fullscreen on its monitor.
pub fn is_fullscreen_window(hwnd: HWND, monitors: &[Monitor]) -> bool {
    candidate(hwnd, monitors).is_some_and(|(s, m)| classify(&s, &m))
}

/// Whether Windows' report of an exclusive-mode Direct3D app can be about
/// this window. The report names no window, and it can outlive the game for
/// a moment after switching away from it, so it only counts for a window
/// whose client area fills its monitor, as an exclusive-mode swap chain's
/// does. An ordinary maximized window keeps its title bar outside the client
/// area and never qualifies.
pub fn may_be_exclusive(s: &Shape, monitor: &Rect) -> bool {
    covers(&s.client, monitor)
}

/// Windows reports an exclusive-mode Direct3D app in front.
fn exclusive_d3d_in_front() -> bool {
    let mut state = 0;
    unsafe { SHQueryUserNotificationState(&mut state) >= 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN }
}

/// Which rule found a window fullscreen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Its shape: borderless covering the monitor, or title bar off screen.
    Shape,
    /// Windows reports exclusive Direct3D fullscreen and it is in front.
    ExclusiveD3d,
}

fn fullscreen_reason(hwnd: HWND, monitors: &[Monitor]) -> Option<Why> {
    let (s, monitor) = candidate(hwnd, monitors)?;
    if classify(&s, &monitor) {
        return Some(Why::Shape);
    }
    let in_front = hwnd == unsafe { GetForegroundWindow() };
    (in_front && may_be_exclusive(&s, &monitor) && exclusive_d3d_in_front()).then_some(Why::ExclusiveD3d)
}

/// One line about a window for the log: class, geometry and state.
pub fn describe(hwnd: HWND) -> String {
    let class = crate::util::class_name(hwnd);
    match shape(hwnd) {
        Some(s) => format!(
            "class {class}, window ({},{})-({},{}), client ({},{})-({},{}), caption {}, maximized {}",
            s.window.left,
            s.window.top,
            s.window.right,
            s.window.bottom,
            s.client.left,
            s.client.top,
            s.client.right,
            s.client.bottom,
            s.caption,
            s.maximized
        ),
        None => format!("class {class}"),
    }
}

/// A process newly found fullscreen.
#[derive(Clone, Copy, Debug)]
pub struct Noted {
    pub pid: u32,
    pub hwnd: HWND,
    pub why: Why,
}

#[derive(Default)]
pub struct FullscreenGuard {
    seen: HashSet<ProcessKey>,
}

impl FullscreenGuard {
    /// Notes the owner process of `hwnd` if the window is fullscreen.
    /// Returns it when the process is newly added.
    pub fn observe(&mut self, hwnd: HWND, monitors: &[Monitor]) -> Option<Noted> {
        let why = fullscreen_reason(hwnd, monitors)?;
        let (_, pid) = window_thread_process(hwnd);
        let key = process_key(pid)?;
        self.seen.insert(key).then_some(Noted { pid, hwnd, why })
    }

    /// Notes every fullscreen window on the desktop; returns the processes
    /// newly added.
    pub fn observe_all(&mut self, monitors: &[Monitor]) -> Vec<Noted> {
        top_level_windows().into_iter().filter_map(|h| self.observe(h, monitors)).collect()
    }

    /// True if one of the process's windows is fullscreen now. With
    /// `for_life`, also true if it ever was during the process's lifetime;
    /// that is the rule for anything that may be a game.
    pub fn is_fullscreen_process(&mut self, pid: u32, key: ProcessKey, monitors: &[Monitor], for_life: bool) -> bool {
        if for_life && self.seen.contains(&key) {
            return true;
        }
        let now = top_level_windows()
            .into_iter()
            .any(|h| window_thread_process(h).1 == pid && is_fullscreen_window(h, monitors));
        if now {
            self.seen.insert(key);
        }
        now
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Rect = Rect { left: 0, top: 0, right: 2560, bottom: 1440 };

    fn shape(window: Rect, client: Rect, caption: bool, maximized: bool) -> Shape {
        Shape { window, client, caption, maximized }
    }

    #[test]
    fn borderless_windowed_fullscreen_counts() {
        let s = shape(MON, MON, false, false);
        assert!(classify(&s, &MON));
        // One pixel short still counts.
        let r = Rect::new(0, 0, 2559, 1440);
        assert!(classify(&shape(r, r, false, false), &MON));
        // A maximized popup without a title bar is fullscreen too.
        assert!(classify(&shape(MON, MON, false, true), &MON));
    }

    #[test]
    fn exclusive_style_window_with_caption_off_screen_counts() {
        let window = Rect::new(-8, -31, 2568, 1448);
        assert!(classify(&shape(window, MON, true, false), &MON));
    }

    #[test]
    fn ordinary_windows_do_not_count() {
        // Maximized browser: client covers the monitor (no taskbar there).
        let max = Rect::new(-8, -8, 2568, 1448);
        assert!(!classify(&shape(max, MON, true, true), &MON));
        // Restored window snapped to fill the screen; its invisible borders
        // stick out, its title bar stays on screen.
        let filled = Rect::new(-8, 0, 2568, 1448);
        assert!(!classify(&shape(filled, MON, true, false), &MON));
        let classic_client = Rect::new(0, 31, 2560, 1440);
        assert!(!classify(&shape(filled, classic_client, true, false), &MON));
        // LibreOffice Impress maximized, and the moment while it restores:
        // not zoomed any more, but still at the maximized position.
        let lo_window = Rect::new(-8, -8, 2568, 1448);
        let lo_client = Rect::new(0, 23, 2560, 1440);
        assert!(!classify(&shape(lo_window, lo_client, true, true), &MON));
        assert!(!classify(&shape(lo_window, lo_client, true, false), &MON));
        // Small borderless window.
        let small = Rect::new(100, 100, 900, 700);
        assert!(!classify(&shape(small, small, false, false), &MON));
    }

    #[test]
    fn exclusive_report_only_counts_for_a_window_filling_the_monitor() {
        // An exclusive-mode game: the client area is the monitor.
        assert!(may_be_exclusive(&shape(MON, MON, true, false), &MON));
        // A maximized window in front while a game elsewhere still reports
        // exclusive mode: its title bar is outside the client area.
        let lo = shape(Rect::new(-8, -8, 2568, 1448), Rect::new(0, 23, 2560, 1440), true, true);
        assert!(!may_be_exclusive(&lo, &MON));
        let small = Rect::new(100, 100, 900, 700);
        assert!(!may_be_exclusive(&shape(small, small, true, false), &MON));
    }
}

#[cfg(test)]
mod this_machine {
    use super::*;
    use crate::util::class_name;

    #[test]
    #[ignore = "inspects this machine's windows; run by hand"]
    fn current_windows() {
        let monitors = crate::snapshot::monitors();
        let mut n = 0;
        for h in top_level_windows() {
            if unsafe { IsWindowVisible(h) } == 0 {
                continue;
            }
            n += 1;
            if is_fullscreen_window(h, &monitors) {
                println!("FULLSCREEN: {} pid {}", class_name(h), window_thread_process(h).1);
            }
        }
        println!("{n} visible windows checked; exclusive d3d in front: {}", exclusive_d3d_in_front());
    }
}
