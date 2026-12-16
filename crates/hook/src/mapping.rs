//! Lazily maps the shared snapshot (read-only) and the optional debug ring.

use core::ffi::c_void;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};

use shared::{DebugRing, Snapshot, DEBUG_MAGIC, DEBUG_NAME_W, SNAPSHOT_NAME_W};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS,
};

static SNAPSHOT: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static DEBUG: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

/// The shared snapshot, or `None` when the app is not running.
pub fn snapshot() -> Option<&'static Snapshot> {
    let p = map(&SNAPSHOT, &SNAPSHOT_NAME_W, FILE_MAP_READ, Snapshot::SIZE)?;
    // SAFETY: the section is at least Snapshot::SIZE bytes and lives as long
    // as the view, which is only unmapped on DLL unload.
    Some(unsafe { &*(p as *const Snapshot) })
}

/// The debug ring, or `None` when logging is off.
pub fn debug_ring() -> Option<&'static DebugRing> {
    let p = map(&DEBUG, &DEBUG_NAME_W, FILE_MAP_READ | FILE_MAP_WRITE, DebugRing::SIZE)?;
    // SAFETY: as above.
    let ring = unsafe { &*(p as *const DebugRing) };
    (ring.magic == DEBUG_MAGIC).then_some(ring)
}

fn map(slot: &AtomicPtr<c_void>, name: &[u16], access: u32, size: usize) -> Option<*mut c_void> {
    let p = slot.load(Ordering::Acquire);
    if !p.is_null() {
        return Some(p);
    }
    // SAFETY: plain Win32 calls with valid arguments; failures return null.
    unsafe {
        let handle = OpenFileMappingW(access, 0, name.as_ptr());
        if handle.is_null() {
            return None;
        }
        let view = MapViewOfFile(handle, access, 0, 0, size);
        // The view keeps the section alive; the handle is no longer needed.
        CloseHandle(handle);
        if view.Value.is_null() {
            return None;
        }
        match slot.compare_exchange(null_mut(), view.Value, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => Some(view.Value),
            Err(existing) => {
                UnmapViewOfFile(view);
                Some(existing)
            }
        }
    }
}

/// Unmaps both views; called on DLL unload.
pub fn release() {
    for slot in [&SNAPSHOT, &DEBUG] {
        let p = slot.swap(null_mut(), Ordering::AcqRel);
        if !p.is_null() {
            // SAFETY: p came from MapViewOfFile.
            unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: p }) };
        }
    }
}
