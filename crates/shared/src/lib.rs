//! Shared-memory layout between `whippersnapper.exe` (writer) and the hook
//! DLLs running inside dragged applications (readers).
//!
//! The layout uses only fixed-width integers and no pointers (window handles
//! are stored as `u64`), so the 32-bit and 64-bit DLLs see identical bytes.
//! `tests` pin sizes and offsets; the same assertions run on both targets.
#![no_std]

use core::sync::atomic::{AtomicU32, Ordering};

pub use snap_core::{Monitor, Rect, Segment};

/// Name of the snapshot section (session-local).
pub const SNAPSHOT_NAME: &str = "Local\\Whippersnapper.Snapshot.v1";
/// Name of the optional debug ring section, created only when logging is on.
pub const DEBUG_NAME: &str = "Local\\Whippersnapper.Debug.v1";

pub const MAGIC: u32 = u32::from_le_bytes(*b"WSNP");
pub const DEBUG_MAGIC: u32 = u32::from_le_bytes(*b"WSDB");
pub const LAYOUT_VERSION: u32 = 1;

pub const MAX_MONITORS: usize = 16;
pub const MAX_WINDOWS: usize = 512;
pub const MAX_SEGMENTS: usize = 4096;
pub const DEBUG_ENTRIES: usize = 1024;

/// Bits of [`Config::flags`].
pub mod flags {
    pub const SCREEN_EDGES: u32 = 1 << 0;
    pub const WINDOW_EDGES: u32 = 1 << 1;
    pub const CORNERS: u32 = 1 << 2;
    pub const ALIGN: u32 = 1 << 3;
    pub const RESIZE: u32 = 1 << 4;
    pub const DEBUG: u32 = 1 << 5;
}

/// The settings the hook needs, copied into every snapshot.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub enabled: u32,
    /// Snap distance at 100% scaling.
    pub distance: u32,
    pub flags: u32,
    /// Virtual-key code that disables snapping while held; 0 for none.
    pub bypass_vk: u32,
    pub _reserved: [u32; 4],
}

impl Config {
    pub fn has(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    pub fn snap_settings(&self) -> snap_core::Settings {
        snap_core::Settings {
            distance: self.distance,
            screen_edges: self.has(flags::SCREEN_EDGES),
            window_edges: self.has(flags::WINDOW_EDGES),
            corners: self.has(flags::CORNERS),
            align: self.has(flags::ALIGN),
        }
    }
}

/// Everything the hook needs to snap one drag. Written by the app at the
/// start of each drag, before the hook is installed; read under a seqlock.
#[repr(C)]
pub struct Snapshot {
    pub magic: u32,
    pub version: u32,
    /// Seqlock counter: odd while the writer is updating.
    pub seq: AtomicU32,
    /// Increments once per drag; lets the hook reset per-drag state.
    pub generation: u32,
    /// The window being dragged (HWND as integer); 0 when idle.
    pub target_hwnd: u64,
    pub config: Config,
    pub monitor_count: u32,
    pub window_count: u32,
    pub segment_count: u32,
    pub _pad: u32,
    pub monitors: [Monitor; MAX_MONITORS],
    pub windows: [Rect; MAX_WINDOWS],
    pub segments: [Segment; MAX_SEGMENTS],
}

impl Snapshot {
    pub const SIZE: usize = core::mem::size_of::<Snapshot>();

    /// Marks the start of a write. The caller must be the only writer.
    pub fn begin_write(&self) {
        self.seq.fetch_add(1, Ordering::AcqRel);
        core::sync::atomic::fence(Ordering::Release);
    }

    /// Marks the end of a write.
    pub fn end_write(&self) {
        core::sync::atomic::fence(Ordering::Release);
        self.seq.fetch_add(1, Ordering::AcqRel);
    }

    /// Starts a read; `None` while a write is in progress.
    pub fn read_begin(&self) -> Option<u32> {
        let s = self.seq.load(Ordering::Acquire);
        (s & 1 == 0).then_some(s)
    }

    /// True if nothing was written since `read_begin` returned `token`.
    pub fn read_valid(&self, token: u32) -> bool {
        core::sync::atomic::fence(Ordering::Acquire);
        self.seq.load(Ordering::Acquire) == token
    }

    pub fn is_valid(&self) -> bool {
        self.magic == MAGIC && self.version == LAYOUT_VERSION
    }

    pub fn monitors(&self) -> &[Monitor] {
        &self.monitors[..(self.monitor_count as usize).min(MAX_MONITORS)]
    }

    pub fn windows(&self) -> &[Rect] {
        &self.windows[..(self.window_count as usize).min(MAX_WINDOWS)]
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments[..(self.segment_count as usize).min(MAX_SEGMENTS)]
    }
}

/// One hook decision, for the opt-in debug log.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DebugEntry {
    pub generation: u32,
    /// `WM_MOVING` or `WM_SIZING`.
    pub message: u32,
    /// Proposed visible frame (physical px).
    pub raw: Rect,
    /// Frame after snapping (physical px).
    pub out: Rect,
    /// `snap_core::Kind` per axis, or -1 for no snap.
    pub x_kind: i32,
    pub y_kind: i32,
    /// Logical→physical scale of the window (equal values: per-monitor aware).
    pub scale_phys: i32,
    pub scale_logical: i32,
    pub threshold: u32,
    pub _pad: u32,
}

/// Ring buffer of debug entries, written by hooks and drained by the app.
#[repr(C)]
pub struct DebugRing {
    pub magic: u32,
    pub version: u32,
    /// Total entries ever pushed; the slot is `next % DEBUG_ENTRIES`.
    pub next: AtomicU32,
    pub _pad: u32,
    pub entries: [DebugEntry; DEBUG_ENTRIES],
}

impl DebugRing {
    pub const SIZE: usize = core::mem::size_of::<DebugRing>();

    /// Appends an entry. Concurrent writers each get their own slot; a reader
    /// racing a writer may see a torn entry, which is acceptable for logging.
    pub fn push(&self, entry: DebugEntry) {
        let i = self.next.fetch_add(1, Ordering::AcqRel) as usize % DEBUG_ENTRIES;
        // SAFETY: entries live in shared memory owned by no Rust object; each
        // slot is plain data and torn reads are tolerated by design.
        unsafe {
            let slot = self.entries.as_ptr().add(i) as *mut DebugEntry;
            core::ptr::write_volatile(slot, entry);
        }
    }
}

/// Encodes `s` as a NUL-terminated UTF-16 array at compile time.
pub const fn wide<const N: usize>(s: &str) -> [u16; N] {
    let bytes = s.as_bytes();
    assert!(bytes.len() + 1 == N, "wide: N must be len + 1");
    let mut out = [0u16; N];
    let mut i = 0;
    while i < bytes.len() {
        assert!(bytes[i] < 0x80, "wide: ASCII only");
        out[i] = bytes[i] as u16;
        i += 1;
    }
    out
}

pub const SNAPSHOT_NAME_W: [u16; SNAPSHOT_NAME.len() + 1] = wide(SNAPSHOT_NAME);
pub const DEBUG_NAME_W: [u16; DEBUG_NAME.len() + 1] = wide(DEBUG_NAME);

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    #[test]
    fn layout_is_identical_on_32_and_64_bit() {
        assert_eq!(size_of::<Rect>(), 16);
        assert_eq!(size_of::<Monitor>(), 36);
        assert_eq!(size_of::<Segment>(), 16);
        assert_eq!(size_of::<Config>(), 32);
        assert_eq!(offset_of!(Snapshot, target_hwnd), 16);
        assert_eq!(offset_of!(Snapshot, config), 24);
        assert_eq!(offset_of!(Snapshot, monitor_count), 56);
        assert_eq!(offset_of!(Snapshot, monitors), 72);
        assert_eq!(offset_of!(Snapshot, windows), 72 + 36 * MAX_MONITORS);
        assert_eq!(offset_of!(Snapshot, segments), 72 + 36 * MAX_MONITORS + 16 * MAX_WINDOWS);
        assert_eq!(Snapshot::SIZE, 72 + 36 * MAX_MONITORS + 16 * MAX_WINDOWS + 16 * MAX_SEGMENTS);
        assert_eq!(size_of::<DebugEntry>(), 64);
        assert_eq!(DebugRing::SIZE, 16 + 64 * DEBUG_ENTRIES);
    }

    #[test]
    fn wide_names_are_nul_terminated() {
        assert_eq!(SNAPSHOT_NAME_W[0], b'L' as u16);
        assert_eq!(*SNAPSHOT_NAME_W.last().unwrap(), 0);
        assert_eq!(SNAPSHOT_NAME_W.len(), SNAPSHOT_NAME.len() + 1);
    }

    #[test]
    fn config_maps_flags_to_settings() {
        let c = Config { enabled: 1, distance: 9, flags: flags::SCREEN_EDGES | flags::ALIGN, ..Config::default() };
        let s = c.snap_settings();
        assert_eq!(s.distance, 9);
        assert!(s.screen_edges && s.align && !s.window_edges && !s.corners);
    }
}

/// Messages between `whippersnapper.exe` and the 32-bit helper.
pub mod helper {
    const WM_APP: u32 = 0x8000;
    /// App → helper: install the 32-bit hook on thread `wParam`.
    pub const WM_HOOK: u32 = WM_APP + 0x101;
    /// App → helper: remove the current hook.
    pub const WM_UNHOOK: u32 = WM_APP + 0x102;
    /// Helper → app: ready, `lParam` is the helper's message window.
    pub const WM_READY: u32 = WM_APP + 0x110;
    /// Helper → app: hooking thread `wParam` failed with error `lParam`.
    pub const WM_FAILED: u32 = WM_APP + 0x111;
    pub const EXE_NAME: &str = "whippersnapper-x86.exe";
    pub const DLL32_NAME: &str = "wsnap_hook32.dll";
    pub const DLL64_NAME: &str = "wsnap_hook64.dll";
}
