//! `whippersnapper-x86.exe`: a 64-bit process cannot load a 32-bit DLL into a
//! 32-bit process, so this helper installs `wsnap_hook32.dll` on behalf of
//! the main app. It does no filtering of its own: it hooks exactly the thread
//! the app names and exits when the app exits.
#![windows_subsystem = "windows"]

use core::ptr::null_mut;

use shared::helper::{DLL32_NAME, WM_FAILED, WM_HOOK, WM_READY, WM_UNHOOK};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HWND, WAIT_OBJECT_0};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn arg_value(name: &str) -> Option<usize> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok())
}

fn main() {
    let (Some(parent_pid), Some(notify)) = (arg_value("--parent"), arg_value("--notify")) else { return };
    let notify = notify as HWND;

    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default();
    let dll = wide(&dir.join(DLL32_NAME).display().to_string());
    let module = unsafe { LoadLibraryW(dll.as_ptr()) };
    if module.is_null() {
        return;
    }
    let Some(proc_) = (unsafe { GetProcAddress(module, c"CallWndProc".as_ptr() as *const u8) }) else { return };
    // SAFETY: CallWndProc has the HOOKPROC signature.
    let hook_proc: HOOKPROC = unsafe { core::mem::transmute(Some(proc_)) };

    let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent_pid as u32) };
    if parent.is_null() {
        return;
    }

    // Message-only window: receives commands from the app.
    let window = unsafe {
        CreateWindowExW(0, wide("STATIC").as_ptr(), null_mut(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), null_mut(), null_mut())
    };
    if window.is_null() {
        return;
    }
    unsafe {
        for m in [WM_HOOK, WM_UNHOOK] {
            ChangeWindowMessageFilterEx(window, m, MSGFLT_ALLOW, null_mut());
        }
        PostMessageW(notify, WM_READY, 0, window as isize);
    }

    let mut hook: HHOOK = null_mut();
    let mut msg = MSG::default();
    loop {
        // Wake for messages or when the app process exits.
        let r = unsafe { MsgWaitForMultipleObjects(1, &parent, 0, u32::MAX, QS_ALLINPUT) };
        if r == WAIT_OBJECT_0 {
            break;
        }
        while unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            match msg.message {
                WM_QUIT => {
                    unhook(&mut hook);
                    unsafe { CloseHandle(parent) };
                    return;
                }
                WM_HOOK if msg.hwnd == window => {
                    unhook(&mut hook);
                    let tid = msg.wParam as u32;
                    hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, hook_proc, module, tid) };
                    if hook.is_null() {
                        unsafe { PostMessageW(notify, WM_FAILED, tid as usize, GetLastError() as isize) };
                    }
                }
                WM_UNHOOK if msg.hwnd == window => unhook(&mut hook),
                _ => unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
        }
    }
    unhook(&mut hook);
    unsafe { CloseHandle(parent) };
}

fn unhook(hook: &mut HHOOK) {
    if !hook.is_null() {
        unsafe { UnhookWindowsHookEx(*hook) };
        *hook = null_mut();
    }
}
