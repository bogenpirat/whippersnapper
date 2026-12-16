//! Notification-area icon and its context menu.

use core::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::util::wide;

pub const WM_TRAY: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    ToggleEnabled,
    Settings,
    OpenLog,
    Exit,
}

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    added: bool,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Tray {
        Tray { hwnd, icon: null_mut(), added: false }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    /// Adds the icon (or re-adds it after Explorer restarted) and updates
    /// image and tooltip to reflect `enabled` and `elevated`.
    pub fn show(&mut self, enabled: bool, elevated: bool) {
        let old = self.icon;
        self.icon = make_icon(enabled);
        let mut d = self.data();
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.icon;
        let tip = format!(
            "Whippersnapper: snapping {}{}",
            if enabled { "on" } else { "off" },
            if elevated { " (admin)" } else { "" }
        );
        let w = wide(&tip);
        let n = w.len().min(d.szTip.len() - 1);
        d.szTip[..n].copy_from_slice(&w[..n]);
        unsafe {
            if self.added && Shell_NotifyIconW(NIM_MODIFY, &d) != 0 {
                // updated in place
            } else {
                self.added = Shell_NotifyIconW(NIM_ADD, &d) != 0;
                d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &d);
            }
            if !old.is_null() {
                DestroyIcon(old);
            }
        }
    }

    /// Shows a balloon notification from the tray icon.
    pub fn notify(&self, title: &str, text: &str) {
        if !self.added {
            return;
        }
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_WARNING;
        let t = wide(title);
        let n = t.len().min(d.szInfoTitle.len() - 1);
        d.szInfoTitle[..n].copy_from_slice(&t[..n]);
        let b = wide(text);
        let n = b.len().min(d.szInfo.len() - 1);
        d.szInfo[..n].copy_from_slice(&b[..n]);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    /// Forgets the icon so the next `show` adds it again (after
    /// `TaskbarCreated`).
    pub fn reset(&mut self) {
        self.added = false;
    }

    pub fn remove(&mut self) {
        if self.added {
            let d = self.data();
            unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
            self.added = false;
        }
    }

}

/// Shows the tray context menu at `pt` and returns the chosen command.
pub fn show_menu(hwnd: HWND, pt: POINT, enabled: bool, log_enabled: bool) -> Option<MenuCommand> {
    {
        unsafe {
            let menu = CreatePopupMenu();
            let check = if enabled { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(menu, MF_STRING | check, 1, wide("Snapping &enabled").as_ptr());
            AppendMenuW(menu, MF_STRING, 2, wide("&Settings…").as_ptr());
            if log_enabled {
                AppendMenuW(menu, MF_STRING, 3, wide("Open debug &log").as_ptr());
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
            AppendMenuW(menu, MF_STRING, 4, wide("E&xit").as_ptr());
            SetMenuDefaultItem(menu, 2, 0);
            // Required so the menu closes when the user clicks elsewhere.
            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenuEx(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, hwnd, null_mut());
            DestroyMenu(menu);
            match cmd {
                1 => Some(MenuCommand::ToggleEnabled),
                2 => Some(MenuCommand::Settings),
                3 => Some(MenuCommand::OpenLog),
                4 => Some(MenuCommand::Exit),
                _ => None,
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        if !self.icon.is_null() {
            unsafe { DestroyIcon(self.icon) };
        }
    }
}

/// True when the taskbar uses the light theme.
fn taskbar_is_light() -> bool {
    let mut v: u32 = 0;
    let mut size = 4u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(),
            wide("SystemUsesLightTheme").as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut v as *mut u32 as *mut _,
            &mut size,
        )
    };
    rc == 0 && v != 0
}

/// Renders the tray glyph at the small-icon size for the taskbar's DPI.
fn make_icon(enabled: bool) -> HICON {
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.max(16) as u32;
    let style = if taskbar_is_light() { icon_art::Style::Dark } else { icon_art::Style::Light };
    let pixels = icon_art::render(size, style, if enabled { 1.0 } else { 0.4 });
    create_icon(size, &pixels)
}

/// Builds an HICON from top-down BGRA pixels with straight alpha.
pub fn create_icon(size: u32, bgra: &[u8]) -> HICON {
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        let color = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if color.is_null() || bits.is_null() {
            return null_mut();
        }
        core::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, bgra.len());
        let mask_bytes = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, mask_bytes.as_ptr() as *const _);
        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}
