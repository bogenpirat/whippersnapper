//! Modeless settings dialog (template in `assets/settings.rc`).
//!
//! The dialog only reads and writes its own controls; results go to the
//! main window as a posted `WM_SETTINGS_APPLY` carrying a boxed
//! [`SettingsResult`], so the dialog never touches app state directly.

use core::ptr::null_mut;
use std::cell::Cell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::UI::Controls::{CheckDlgButton, IsDlgButtonChecked, UDM_SETPOS32, UDM_SETRANGE32};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::config::{BypassKey, Config, MAX_DISTANCE, MIN_DISTANCE};
use crate::util::{from_wide, loword, wide};

pub const WM_SETTINGS_APPLY: u32 = WM_APP + 2;

const DIALOG_ID: u16 = 101;

mod ids {
    pub const ENABLED: i32 = 1001;
    pub const DISTANCE: i32 = 1002;
    pub const DISTANCE_SPIN: i32 = 1003;
    pub const SCREEN: i32 = 1004;
    pub const WINDOWS: i32 = 1005;
    pub const CORNERS: i32 = 1006;
    pub const ALIGN: i32 = 1007;
    pub const RESIZE: i32 = 1008;
    pub const HIDDEN: i32 = 1009;
    pub const BYPASS: i32 = 1010;
    pub const EXCLUDED: i32 = 1011;
    pub const AUTOSTART: i32 = 1012;
    pub const ADMIN: i32 = 1013;
    pub const LOG: i32 = 1014;
    pub const APPLY: i32 = 1015;
    pub const STRICT: i32 = 1016;
    pub const ALLOWED: i32 = 1017;
    pub const REMEMBERED: i32 = 1018;
    pub const FORGET: i32 = 1019;
    pub const OK: i32 = 1;
    pub const CANCEL: i32 = 2;
}

/// What the dialog hands back to the app.
#[derive(Clone, Debug)]
pub struct SettingsResult {
    pub config: Config,
    pub start_with_windows: bool,
    /// Programs remembered as fullscreen (shown in the dialog).
    pub remembered: Vec<String>,
    /// Remembered programs the user chose to forget.
    pub forget: Vec<String>,
}

struct State {
    initial: SettingsResult,
    main: HWND,
    /// Forgotten in the dialog but not yet applied.
    forget: Vec<String>,
}

thread_local! {
    static DIALOG: Cell<HWND> = const { Cell::new(null_mut()) };
}

/// The open dialog, if any (for `IsDialogMessageW` in the message loop).
pub fn current() -> HWND {
    DIALOG.with(Cell::get)
}

/// Opens the dialog, or brings the open one to the front.
pub fn open(main: HWND, initial: SettingsResult) {
    let existing = current();
    if !existing.is_null() && unsafe { IsWindow(existing) } != 0 {
        unsafe {
            ShowWindow(existing, SW_SHOWNORMAL);
            SetForegroundWindow(existing);
        }
        return;
    }
    let state = Box::into_raw(Box::new(State { initial, main, forget: Vec::new() }));
    let hinst = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null_mut()) };
    let dlg = unsafe { CreateDialogParamW(hinst, DIALOG_ID as usize as *const u16, null_mut(), Some(dialog_proc), state as LPARAM) };
    if dlg.is_null() {
        drop(unsafe { Box::from_raw(state) });
        return;
    }
    DIALOG.with(|d| d.set(dlg));
    unsafe {
        ShowWindow(dlg, SW_SHOWNORMAL);
        SetForegroundWindow(dlg);
    }
}

/// Closes the dialog if it is open.
pub fn close() {
    let dlg = current();
    if !dlg.is_null() {
        unsafe { DestroyWindow(dlg) };
    }
}

fn item(dlg: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(dlg, id) }
}

fn set_check(dlg: HWND, id: i32, on: bool) {
    unsafe { CheckDlgButton(dlg, id, if on { 1 } else { 0 }) };
}

fn checked(dlg: HWND, id: i32) -> bool {
    unsafe { IsDlgButtonChecked(dlg, id) == 1 }
}

fn set_text(dlg: HWND, id: i32, text: &str) {
    unsafe { SetDlgItemTextW(dlg, id, wide(text).as_ptr()) };
}

fn text(dlg: HWND, id: i32) -> String {
    let h = item(dlg, id);
    let len = unsafe { GetWindowTextLengthW(h) }.max(0) as usize;
    let mut buf = vec![0u16; len + 1];
    unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide(&buf)
}

fn fill(dlg: HWND, s: &SettingsResult) {
    let c = &s.config;
    set_check(dlg, ids::ENABLED, c.enabled);
    unsafe {
        SendMessageW(item(dlg, ids::DISTANCE_SPIN), UDM_SETRANGE32, MIN_DISTANCE as usize, MAX_DISTANCE as isize);
        SendMessageW(item(dlg, ids::DISTANCE_SPIN), UDM_SETPOS32, 0, c.snap_distance as isize);
    }
    set_text(dlg, ids::DISTANCE, &c.snap_distance.to_string());
    set_check(dlg, ids::SCREEN, c.screen_edges);
    set_check(dlg, ids::WINDOWS, c.window_edges);
    set_check(dlg, ids::CORNERS, c.corners);
    set_check(dlg, ids::ALIGN, c.align_edges);
    set_check(dlg, ids::RESIZE, c.snap_on_resize);
    set_check(dlg, ids::HIDDEN, c.ignore_hidden_edges);
    let combo = item(dlg, ids::BYPASS);
    unsafe { SendMessageW(combo, CB_RESETCONTENT, 0, 0) };
    for (i, k) in BypassKey::ALL.iter().enumerate() {
        unsafe { SendMessageW(combo, CB_ADDSTRING, 0, wide(k.label()).as_ptr() as LPARAM) };
        if *k == c.bypass_key {
            unsafe { SendMessageW(combo, CB_SETCURSEL, i, 0) };
        }
    }
    set_text(dlg, ids::EXCLUDED, &c.excluded_apps.join("\r\n"));
    set_check(dlg, ids::AUTOSTART, s.start_with_windows);
    set_check(dlg, ids::ADMIN, c.admin_mode);
    set_check(dlg, ids::LOG, c.log);
    set_check(dlg, ids::STRICT, c.strict_mode);
    set_text(dlg, ids::ALLOWED, &c.allowed_apps.join("\r\n"));
    let list = item(dlg, ids::REMEMBERED);
    unsafe { SendMessageW(list, LB_RESETCONTENT, 0, 0) };
    for p in &s.remembered {
        unsafe { SendMessageW(list, LB_ADDSTRING, 0, wide(p).as_ptr() as LPARAM) };
    }
}

/// Moves the selected remembered programs to the pending "forget" list.
fn forget_selected(dlg: HWND, st: &mut State) {
    let list = item(dlg, ids::REMEMBERED);
    let count = unsafe { SendMessageW(list, LB_GETCOUNT, 0, 0) };
    for i in (0..count.max(0)).rev() {
        if unsafe { SendMessageW(list, LB_GETSEL, i as usize, 0) } > 0 {
            let len = unsafe { SendMessageW(list, LB_GETTEXTLEN, i as usize, 0) }.max(0) as usize;
            let mut buf = vec![0u16; len + 1];
            unsafe { SendMessageW(list, LB_GETTEXT, i as usize, buf.as_mut_ptr() as LPARAM) };
            st.forget.push(from_wide(&buf));
            unsafe { SendMessageW(list, LB_DELETESTRING, i as usize, 0) };
        }
    }
}

fn read(dlg: HWND, base: &Config) -> SettingsResult {
    let distance = text(dlg, ids::DISTANCE).trim().parse::<u32>().unwrap_or(base.snap_distance);
    let sel = unsafe { SendMessageW(item(dlg, ids::BYPASS), CB_GETCURSEL, 0, 0) };
    let bypass = BypassKey::ALL.get(sel.max(0) as usize).copied().unwrap_or(base.bypass_key);
    let excluded = text(dlg, ids::EXCLUDED).lines().map(str::to_string).collect();
    let allowed = text(dlg, ids::ALLOWED).lines().map(str::to_string).collect();
    let config = Config {
        enabled: checked(dlg, ids::ENABLED),
        snap_distance: distance,
        screen_edges: checked(dlg, ids::SCREEN),
        window_edges: checked(dlg, ids::WINDOWS),
        corners: checked(dlg, ids::CORNERS),
        align_edges: checked(dlg, ids::ALIGN),
        snap_on_resize: checked(dlg, ids::RESIZE),
        ignore_hidden_edges: checked(dlg, ids::HIDDEN),
        bypass_key: bypass,
        excluded_apps: excluded,
        admin_mode: checked(dlg, ids::ADMIN),
        log: checked(dlg, ids::LOG),
        strict_mode: checked(dlg, ids::STRICT),
        allowed_apps: allowed,
        not_games: base.not_games.clone(),
    }
    .normalized();
    SettingsResult { config, start_with_windows: checked(dlg, ids::AUTOSTART), remembered: Vec::new(), forget: Vec::new() }
}

fn state(dlg: HWND) -> Option<&'static mut State> {
    let p = unsafe { GetWindowLongPtrW(dlg, GWLP_USERDATA) } as *mut State;
    (!p.is_null()).then(|| unsafe { &mut *p })
}

fn apply(dlg: HWND) {
    let Some(st) = state(dlg) else { return };
    let mut result = read(dlg, &st.initial.config);
    // Reflect normalization (e.g. clamped distance) back into the dialog.
    set_text(dlg, ids::DISTANCE, &result.config.snap_distance.to_string());
    result.forget = std::mem::take(&mut st.forget);
    result.remembered = st.initial.remembered.iter().filter(|p| !result.forget.contains(p)).cloned().collect();
    st.initial = SettingsResult { forget: Vec::new(), ..result.clone() };
    let boxed = Box::into_raw(Box::new(result));
    if unsafe { PostMessageW(st.main, WM_SETTINGS_APPLY, 0, boxed as LPARAM) } == 0 {
        drop(unsafe { Box::from_raw(boxed) });
    }
}

/// Takes ownership of the result posted with `WM_SETTINGS_APPLY`.
///
/// # Safety
/// `lparam` must come from a `WM_SETTINGS_APPLY` message.
pub unsafe fn take_result(lparam: LPARAM) -> SettingsResult {
    *unsafe { Box::from_raw(lparam as *mut SettingsResult) }
}

unsafe extern "system" fn dialog_proc(dlg: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, lparam) };
            if let Some(st) = state(dlg) {
                fill(dlg, &st.initial);
            }
            1
        }
        WM_COMMAND => {
            match loword(wparam) as i32 {
                ids::OK => {
                    apply(dlg);
                    unsafe { DestroyWindow(dlg) };
                }
                ids::CANCEL => unsafe {
                    DestroyWindow(dlg);
                },
                ids::APPLY => apply(dlg),
                ids::FORGET => {
                    if let Some(st) = state(dlg) {
                        forget_selected(dlg, st);
                    }
                }
                _ => return 0,
            }
            1
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(dlg) };
            1
        }
        WM_NCDESTROY => {
            let p = unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, 0) } as *mut State;
            if !p.is_null() {
                drop(unsafe { Box::from_raw(p) });
            }
            DIALOG.with(|d| {
                if d.get() == dlg {
                    d.set(null_mut());
                }
            });
            0
        }
        _ => 0,
    }
}
