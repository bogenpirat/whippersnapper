//! Installs and removes the per-drag hook: directly for 64-bit targets, via
//! the 32-bit helper process for WOW64 targets.

use core::ptr::null_mut;

use shared::helper;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, HMODULE, HWND, WAIT_TIMEOUT};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::SystemInformation::IMAGE_FILE_MACHINE_I386;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, IsWow64Process2, WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsWindow, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, HOOKPROC, WH_CALLWNDPROC,
};

use crate::logger::log;
use crate::util::{exe_dir, wide, wide_path, Process};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bitness {
    Native,
    X86,
}

pub fn bitness(process: &Process) -> Option<Bitness> {
    let mut machine = 0u16;
    let mut native = 0u16;
    if unsafe { IsWow64Process2(process.0, &mut machine, &mut native) } == 0 {
        return None;
    }
    match machine {
        0 => Some(Bitness::Native),
        IMAGE_FILE_MACHINE_I386 => Some(Bitness::X86),
        _ => None,
    }
}

enum Active {
    Native(HHOOK),
    Helper,
}

struct Helper {
    process: HANDLE,
    hwnd: HWND,
}

impl Helper {
    fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.process, 0) == WAIT_TIMEOUT }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.process) };
    }
}

pub struct HookManager {
    module: HMODULE,
    proc_: HOOKPROC,
    active: Option<Active>,
    helper: Option<Helper>,
    notify: HWND,
}

impl HookManager {
    /// Loads the 64-bit hook DLL from the executable's directory.
    pub fn new(notify: HWND) -> Result<HookManager, String> {
        let path = exe_dir().join(helper::DLL64_NAME);
        let module = unsafe { LoadLibraryW(wide_path(&path).as_ptr()) };
        if module.is_null() {
            return Err(format!("cannot load {} (error {})", path.display(), unsafe { GetLastError() }));
        }
        let proc_ = unsafe { GetProcAddress(module, c"CallWndProc".as_ptr() as *const u8) };
        if proc_.is_none() {
            return Err(format!("{} does not export CallWndProc", path.display()));
        }
        // SAFETY: CallWndProc has the HOOKPROC signature.
        let proc_: HOOKPROC = unsafe { core::mem::transmute(proc_) };
        Ok(HookManager { module, proc_, active: None, helper: None, notify })
    }

    /// Hooks thread `tid` of a process with the given bitness.
    pub fn install(&mut self, tid: u32, bitness: Bitness) -> Result<(), String> {
        self.remove();
        match bitness {
            Bitness::Native => {
                let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, self.proc_, self.module, tid) };
                if hook.is_null() {
                    return Err(format!("SetWindowsHookExW failed (error {})", unsafe { GetLastError() }));
                }
                self.active = Some(Active::Native(hook));
                Ok(())
            }
            Bitness::X86 => {
                let hwnd = self.helper_window()?;
                if unsafe { PostMessageW(hwnd, helper::WM_HOOK, tid as usize, 0) } == 0 {
                    return Err("cannot reach the 32-bit helper".into());
                }
                self.active = Some(Active::Helper);
                Ok(())
            }
        }
    }

    pub fn remove(&mut self) {
        match self.active.take() {
            Some(Active::Native(h)) => unsafe {
                UnhookWindowsHookEx(h);
            },
            Some(Active::Helper) => {
                if let Some(h) = &self.helper {
                    unsafe { PostMessageW(h.hwnd, helper::WM_UNHOOK, 0, 0) };
                }
            }
            None => {}
        }
    }

    /// Starts the 32-bit helper if it is not running. It reports back with
    /// `helper::WM_READY`.
    pub fn ensure_helper(&mut self) {
        if self.helper.as_ref().is_some_and(Helper::alive) {
            return;
        }
        self.helper = None;
        let exe = exe_dir().join(helper::EXE_NAME);
        if !exe.exists() {
            return;
        }
        let cmd = format!(
            "\"{}\" --parent {} --notify {}",
            exe.display(),
            std::process::id(),
            self.notify as usize
        );
        let mut cmd_w = wide(&cmd);
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        let ok = unsafe {
            CreateProcessW(null_mut(), cmd_w.as_mut_ptr(), null_mut(), null_mut(), 0, CREATE_NO_WINDOW, null_mut(), null_mut(), &si, &mut pi)
        };
        if ok == 0 {
            log!("cannot start 32-bit helper (error {})", unsafe { GetLastError() });
            return;
        }
        unsafe { CloseHandle(pi.hThread) };
        self.helper = Some(Helper { process: pi.hProcess, hwnd: null_mut() });
    }

    /// Called when the helper announces its message window.
    pub fn helper_ready(&mut self, hwnd: HWND) {
        if let Some(h) = &mut self.helper {
            h.hwnd = hwnd;
            log!("32-bit helper ready");
        }
    }

    fn helper_window(&mut self) -> Result<HWND, String> {
        self.ensure_helper();
        match &self.helper {
            Some(h) if !h.hwnd.is_null() && unsafe { IsWindow(h.hwnd) } != 0 => Ok(h.hwnd),
            Some(_) => Err("32-bit helper is still starting".into()),
            None => Err(format!("{} not found next to the executable", helper::EXE_NAME)),
        }
    }
}

impl Drop for HookManager {
    fn drop(&mut self) {
        self.remove();
        // The helper exits on its own when this process ends.
    }
}
