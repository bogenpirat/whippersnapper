//! Builds the snap targets for one drag and publishes them in the shared
//! section the hook DLL reads.

use core::ffi::c_void;
use core::ptr::{addr_of_mut, null_mut};

use shared::{DebugEntry, DebugRing, Snapshot, DEBUG_MAGIC, DEBUG_NAME_W, LAYOUT_VERSION, MAGIC, MAX_MONITORS, MAX_SEGMENTS, MAX_WINDOWS, SNAPSHOT_NAME_W};
use snap_core::{edge, visible_segments, Monitor, Rect, Segment};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::security::SecurityDescriptor;
use crate::util::{class_name, frame_rect, is_cloaked};

/// A named, mapped section holding one `T`.
pub struct Section<T> {
    handle: HANDLE,
    view: *mut T,
}

impl<T> Section<T> {
    pub fn create(name: &[u16], sd: Option<&SecurityDescriptor>) -> std::io::Result<Section<T>> {
        let size = size_of::<T>();
        let sa = sd.map(|s| s.attributes());
        let sa_ptr = sa.as_ref().map_or(core::ptr::null(), |s| s as *const _);
        unsafe {
            let handle = CreateFileMappingW(INVALID_HANDLE_VALUE, sa_ptr, PAGE_READWRITE, 0, size as u32, name.as_ptr());
            if handle.is_null() {
                return Err(std::io::Error::from_raw_os_error(GetLastError() as i32));
            }
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);
            if view.Value.is_null() {
                let e = std::io::Error::last_os_error();
                CloseHandle(handle);
                return Err(e);
            }
            Ok(Section { handle, view: view.Value as *mut T })
        }
    }

    pub fn ptr(&self) -> *mut T {
        self.view
    }
}

impl<T> Drop for Section<T> {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view as *mut c_void });
            CloseHandle(self.handle);
        }
    }
}

/// Everything the solver needs about the desktop at drag start.
#[derive(Default, Debug)]
pub struct Scene {
    pub monitors: Vec<Monitor>,
    pub windows: Vec<Rect>,
    pub segments: Vec<Segment>,
}

/// Writer side of the snapshot section.
pub struct SnapshotWriter {
    section: Section<Snapshot>,
    generation: u32,
}

impl SnapshotWriter {
    pub fn new(sd: Option<&SecurityDescriptor>) -> std::io::Result<SnapshotWriter> {
        let section = Section::<Snapshot>::create(&SNAPSHOT_NAME_W, sd)?;
        let p = section.ptr();
        // SAFETY: freshly mapped section of the right size; we are the only writer.
        let generation = unsafe {
            let snap = &*p;
            snap.begin_write();
            addr_of_mut!((*p).magic).write(MAGIC);
            addr_of_mut!((*p).version).write(LAYOUT_VERSION);
            addr_of_mut!((*p).target_hwnd).write(0);
            let g = (*p).generation;
            snap.end_write();
            g
        };
        Ok(SnapshotWriter { section, generation })
    }

    /// Publishes a new drag: targets, config and the dragged window.
    pub fn publish(&mut self, target: HWND, config: shared::Config, scene: &Scene) -> u32 {
        self.generation = self.generation.wrapping_add(1);
        let p = self.section.ptr();
        let mons = &scene.monitors[..scene.monitors.len().min(MAX_MONITORS)];
        let wins = &scene.windows[..scene.windows.len().min(MAX_WINDOWS)];
        // Drop segments whose owner did not fit.
        let segs: Vec<Segment> = scene
            .segments
            .iter()
            .filter(|s| (s.owner as usize) < wins.len())
            .take(MAX_SEGMENTS)
            .copied()
            .collect();
        // SAFETY: single writer; readers validate with the seqlock.
        unsafe {
            let snap = &*p;
            snap.begin_write();
            addr_of_mut!((*p).generation).write(self.generation);
            addr_of_mut!((*p).target_hwnd).write(target as usize as u64);
            addr_of_mut!((*p).config).write(config);
            addr_of_mut!((*p).monitor_count).write(mons.len() as u32);
            addr_of_mut!((*p).window_count).write(wins.len() as u32);
            addr_of_mut!((*p).segment_count).write(segs.len() as u32);
            core::ptr::copy_nonoverlapping(mons.as_ptr(), addr_of_mut!((*p).monitors) as *mut Monitor, mons.len());
            core::ptr::copy_nonoverlapping(wins.as_ptr(), addr_of_mut!((*p).windows) as *mut Rect, wins.len());
            core::ptr::copy_nonoverlapping(segs.as_ptr(), addr_of_mut!((*p).segments) as *mut Segment, segs.len());
            snap.end_write();
        }
        self.generation
    }

    /// Marks the drag as over so a lingering hook does nothing.
    pub fn clear_target(&mut self) {
        let p = self.section.ptr();
        unsafe {
            let snap = &*p;
            snap.begin_write();
            addr_of_mut!((*p).target_hwnd).write(0);
            snap.end_write();
        }
    }
}

/// Reader of the optional debug ring.
pub struct DebugReader {
    section: Section<DebugRing>,
    read: u32,
}

impl DebugReader {
    pub fn new(sd: Option<&SecurityDescriptor>) -> std::io::Result<DebugReader> {
        let section = Section::<DebugRing>::create(&DEBUG_NAME_W, sd)?;
        let p = section.ptr();
        let read = unsafe {
            addr_of_mut!((*p).magic).write(DEBUG_MAGIC);
            addr_of_mut!((*p).version).write(LAYOUT_VERSION);
            (*p).next.load(core::sync::atomic::Ordering::Acquire)
        };
        Ok(DebugReader { section, read })
    }

    /// Entries pushed since the last drain (at most one ring's worth).
    pub fn drain(&mut self) -> Vec<DebugEntry> {
        let ring = unsafe { &*self.section.ptr() };
        let next = ring.next.load(core::sync::atomic::Ordering::Acquire);
        let available = next.wrapping_sub(self.read).min(shared::DEBUG_ENTRIES as u32);
        let start = next.wrapping_sub(available);
        let out = (0..available)
            .map(|i| unsafe { core::ptr::read_volatile(ring.entries.as_ptr().add((start.wrapping_add(i)) as usize % shared::DEBUG_ENTRIES)) })
            .collect();
        self.read = next;
        out
    }
}

// ---- enumeration ----------------------------------------------------------

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn cb(hmon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        let out = unsafe { &mut *(data as *mut Vec<Monitor>) };
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if unsafe { GetMonitorInfoW(hmon, &mut mi) } != 0 {
            let (mut dx, mut dy) = (0u32, 0u32);
            let dpi = if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) } >= 0 { dx } else { 96 };
            out.push(Monitor { bounds: crate::util::rect(&mi.rcMonitor), work: crate::util::rect(&mi.rcWork), dpi });
        }
        1
    }
    let mut out = Vec::new();
    unsafe { EnumDisplayMonitors(null_mut(), core::ptr::null(), Some(cb), &mut out as *mut _ as LPARAM) };
    out
}

/// All top-level windows, top of the z-order first.
pub fn top_level_windows() -> Vec<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, data: LPARAM) -> i32 {
        unsafe { (*(data as *mut Vec<HWND>)).push(hwnd) };
        1
    }
    let mut out = Vec::with_capacity(256);
    unsafe { EnumWindows(Some(cb), &mut out as *mut _ as LPARAM) };
    out
}

/// Shell windows that are never targets or occluders (the taskbar is
/// accounted for by the monitors' work areas).
pub fn is_shell_window(hwnd: HWND) -> bool {
    matches!(class_name(hwnd).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

fn style(hwnd: HWND) -> u32 {
    unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 }
}

fn ex_style(hwnd: HWND) -> u32 {
    unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 }
}

/// True if `hwnd` is owned (directly or transitively) by `owner`.
fn owned_by(mut hwnd: HWND, owner: HWND) -> bool {
    for _ in 0..16 {
        hwnd = unsafe { GetWindow(hwnd, GW_OWNER) };
        if hwnd.is_null() {
            return false;
        }
        if hwnd == owner {
            return true;
        }
    }
    false
}

/// A window the user can see: visible, not minimized, not cloaked, not a
/// click-through or fully transparent overlay. Returns its visible frame.
fn visible_frame(hwnd: HWND) -> Option<Rect> {
    unsafe {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return None;
        }
    }
    let ex = ex_style(hwnd);
    if ex & WS_EX_LAYERED != 0 {
        if ex & WS_EX_TRANSPARENT != 0 {
            return None;
        }
        let mut alpha = 255u8;
        let mut flags = 0u32;
        let ok = unsafe { GetLayeredWindowAttributes(hwnd, null_mut(), &mut alpha, &mut flags) };
        if ok != 0 && flags & LWA_ALPHA != 0 && alpha == 0 {
            return None;
        }
    }
    if is_cloaked(hwnd) || is_shell_window(hwnd) {
        return None;
    }
    frame_rect(hwnd).filter(|r| !r.is_empty())
}

/// Collects monitors and the visible edges of every candidate window,
/// clipped against the windows stacked above them.
pub fn collect_scene(dragged: HWND, ignore_hidden: bool) -> Scene {
    let mut scene = Scene { monitors: monitors(), ..Scene::default() };
    let mut occluders: Vec<Rect> = Vec::with_capacity(128);

    for hwnd in top_level_windows() {
        if hwnd == dragged {
            continue;
        }
        let Some(frame) = visible_frame(hwnd) else { continue };
        let st = style(hwnd);
        let ex = ex_style(hwnd);
        let tool = ex & WS_EX_TOOLWINDOW != 0 && ex & WS_EX_APPWINDOW == 0;
        let maximized = st & WS_MAXIMIZE != 0;
        let is_target = !tool && !maximized && !owned_by(hwnd, dragged) && scene.windows.len() < MAX_WINDOWS;

        if is_target {
            let owner = scene.windows.len() as u16;
            let above: &[Rect] = if ignore_hidden { &occluders } else { &[] };
            for e in [edge::LEFT, edge::TOP, edge::RIGHT, edge::BOTTOM] {
                visible_segments(&frame, e, owner, above.iter().copied(), |s| scene.segments.push(s));
            }
            scene.windows.push(frame);
        }
        occluders.push(frame);
    }
    scene
}
