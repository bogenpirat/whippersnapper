//! Per-drag subclassing of the dragged window.

use core::ptr::null_mut;
use core::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, FreeLibrary, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
};
use windows_sys::Win32::System::Threading::{CreateThread, LPTHREAD_START_ROUTINE};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_EXITSIZEMOVE, WM_MOVING, WM_NCDESTROY, WM_SIZING};

const SUBCLASS_ID: usize = 0x5753_4e50; // "WSNP"

/// The window currently subclassed (0 = none) and the pinned module handle.
static SUBCLASSED: AtomicUsize = AtomicUsize::new(0);
static PIN: AtomicUsize = AtomicUsize::new(0);

/// Subclasses `hwnd` for the rest of the drag. No-op if already done.
///
/// # Safety
/// Must run on the window's thread.
pub unsafe fn attach(hwnd: HWND) {
    let current = SUBCLASSED.load(Ordering::Relaxed);
    if current == hwnd as usize {
        return;
    }
    if current != 0 {
        // A previous drag's subclass is still in place (its WM_EXITSIZEMOVE
        // never arrived); retire it first.
        unsafe { detach(current as HWND) };
    }
    unsafe {
        // Pin first: once the subclass exists, this DLL must stay loaded.
        let mut module: HMODULE = null_mut();
        if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, subclass_proc as *const u16, &mut module) == 0 {
            return;
        }
        if SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) == 0 {
            // The hook's own reference still holds the DLL, so releasing the
            // pin right here is safe.
            FreeLibrary(module);
            return;
        }
        PIN.store(module as usize, Ordering::Relaxed);
        SUBCLASSED.store(hwnd as usize, Ordering::Relaxed);
    }
}

/// Removes the subclass and releases the pin asynchronously.
unsafe fn detach(hwnd: HWND) {
    unsafe { RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID) };
    SUBCLASSED.store(0, Ordering::Relaxed);
    let module = PIN.swap(0, Ordering::Relaxed);
    if module != 0 {
        unsafe { release_async(module as HMODULE) };
    }
}

/// Drops one reference on this DLL from a fresh thread that runs
/// `FreeLibrary` directly, so that if it is the last reference no code of
/// ours is executing when the DLL unmaps. If the thread cannot be created
/// the reference is kept (the DLL stays loaded; harmless).
unsafe fn release_async(module: HMODULE) {
    // SAFETY: FreeLibrary(HMODULE) -> BOOL has the same ABI as a thread start
    // routine taking one pointer-sized argument and returning a 32-bit value.
    let start: LPTHREAD_START_ROUTINE = unsafe {
        core::mem::transmute::<unsafe extern "system" fn(HMODULE) -> i32, unsafe extern "system" fn(*mut core::ffi::c_void) -> u32>(FreeLibrary)
    }
    .into();
    unsafe {
        let thread = CreateThread(null_mut(), 0, start, module as *const _, 0, null_mut());
        if !thread.is_null() {
            CloseHandle(thread);
        }
    }
}

unsafe extern "system" fn subclass_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    match msg {
        WM_MOVING | WM_SIZING => {
            let _ = std::panic::catch_unwind(|| unsafe { crate::snap_rect(hwnd, msg, wparam, lparam as *mut RECT) });
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        WM_EXITSIZEMOVE | WM_NCDESTROY => {
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            unsafe { detach(hwnd) };
            r
        }
        _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
    }
}
