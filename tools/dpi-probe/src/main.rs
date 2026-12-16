//! A test window for Whippersnapper.
//!
//! ```text
//! dpi-probe [--awareness unaware|system|pmv1|pmv2] [--frame thick|dialog|custom|borderless] [--behind]
//!           [--rect x,y,w,h] [--min w,h] [--title TEXT] [--verbose]
//! ```
//! `--rect` is in the probe's own (possibly virtualized) coordinates. With
//! `--verbose` every WM_MOVING / WM_SIZING rect is printed to stdout, after
//! any hook has adjusted it.

use core::ptr::null_mut;
use std::cell::Cell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, FillRect, GetSysColorBrush, TextOutW, COLOR_WINDOW, PAINTSTRUCT, InvalidateRect, SetBkMode, TRANSPARENT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static VERBOSE: Cell<bool> = const { Cell::new(false) };
    static CUSTOM: Cell<bool> = const { Cell::new(false) };
    static MIN: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
    static AWARENESS: Cell<&'static str> = const { Cell::new("pmv2") };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn parse_list(s: &str) -> Vec<i32> {
    s.split(',').filter_map(|v| v.trim().parse().ok()).collect()
}

fn rect_str(r: &RECT) -> String {
    format!("({}, {}) - ({}, {})  {}x{}", r.left, r.top, r.right, r.bottom, r.right - r.left, r.bottom - r.top)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if CUSTOM.with(Cell::get) && wparam != 0 => 0,
            WM_NCHITTEST if CUSTOM.with(Cell::get) => {
                let pt = POINT { x: (lparam & 0xffff) as i16 as i32, y: ((lparam >> 16) & 0xffff) as i16 as i32 };
                let mut r = RECT::default();
                GetWindowRect(hwnd, &mut r);
                let b = 6;
                let (l, t, rr, bb) = (pt.x < r.left + b, pt.y < r.top + b, pt.x >= r.right - b, pt.y >= r.bottom - b);
                (match (l, t, rr, bb) {
                    (true, true, _, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, _, true, true) => HTBOTTOMRIGHT,
                    (true, ..) => HTLEFT,
                    (_, true, ..) => HTTOP,
                    (_, _, true, _) => HTRIGHT,
                    (.., true) => HTBOTTOM,
                    _ if pt.y < r.top + 32 => HTCAPTION,
                    _ => HTCLIENT,
                }) as LRESULT
            }
            WM_MOVING | WM_SIZING => {
                if VERBOSE.with(Cell::get) {
                    let r = &*(lparam as *const RECT);
                    println!("{} {}", if msg == WM_MOVING { "moving" } else { "sizing" }, rect_str(r));
                }
                1
            }
            WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED if VERBOSE.with(Cell::get) => {
                let wp = &*(lparam as *const WINDOWPOS);
                if wp.flags & SWP_NOMOVE == 0 {
                    println!("{} x={} y={} cx={} cy={} flags={:#x}", if msg == WM_WINDOWPOSCHANGING { "poschanging" } else { "poschanged" }, wp.x, wp.y, wp.cx, wp.cy, wp.flags);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_GETMINMAXINFO => {
                let (w, h) = MIN.with(Cell::get);
                if w > 0 {
                    let mmi = &mut *(lparam as *mut MINMAXINFO);
                    mmi.ptMinTrackSize = POINT { x: w, y: h };
                }
                0
            }
            WM_MOVE | WM_SIZE | WM_DPICHANGED => {
                if msg == WM_DPICHANGED {
                    let r = &*(lparam as *const RECT);
                    if VERBOSE.with(Cell::get) {
                        println!("dpichanged {} suggested {}", wparam & 0xffff, rect_str(r));
                    }
                    SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                InvalidateRect(hwnd, core::ptr::null(), 1);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                FillRect(dc, &ps.rcPaint, GetSysColorBrush(COLOR_WINDOW));
                SetBkMode(dc, TRANSPARENT as i32);
                let mut wr = RECT::default();
                GetWindowRect(hwnd, &mut wr);
                let mut fr = RECT::default();
                DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut fr as *mut RECT as *mut _, 16);
                let dpi = GetDpiForWindow(hwnd);
                let lines = [
                    format!("awareness: {}   window dpi: {}", AWARENESS.with(Cell::get), dpi),
                    format!("window rect (own coords): {}", rect_str(&wr)),
                    format!("DWM frame (physical):     {}", rect_str(&fr)),
                ];
                let top = if CUSTOM.with(Cell::get) { 40 } else { 8 };
                for (i, l) in lines.iter().enumerate() {
                    let w: Vec<u16> = l.encode_utf16().collect();
                    TextOutW(dc, 8, top + i as i32 * 20, w.as_ptr(), w.len() as i32);
                }
                EndPaint(hwnd, &ps);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let awareness = get("--awareness").unwrap_or_else(|| "pmv2".into());
    let frame = get("--frame").unwrap_or_else(|| "thick".into());
    let rect = get("--rect").map(|s| parse_list(&s)).filter(|v| v.len() == 4).unwrap_or(vec![200, 200, 640, 420]);
    let title = get("--title").unwrap_or_else(|| format!("dpi-probe {awareness} {frame}"));
    if let Some(m) = get("--min").map(|s| parse_list(&s)).filter(|v| v.len() == 2) {
        MIN.with(|c| c.set((m[0], m[1])));
    }
    VERBOSE.with(|c| c.set(args.iter().any(|a| a == "--verbose")));

    let ctx = match awareness.as_str() {
        "unaware" => DPI_AWARENESS_CONTEXT_UNAWARE,
        "system" => DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
        "pmv1" => DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
        _ => DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    AWARENESS.with(|c| c.set(Box::leak(awareness.clone().into_boxed_str())));
    unsafe { SetProcessDpiAwarenessContext(ctx) };

    let style = match frame.as_str() {
        "dialog" => WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_DLGFRAME,
        "custom" => {
            CUSTOM.with(|c| c.set(true));
            WS_POPUP | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX
        }
        "borderless" => WS_POPUP,
        _ => WS_OVERLAPPEDWINDOW,
    };
    // --behind: show without activating, at the bottom of the z-order.
    let behind = args.iter().any(|a| a == "--behind");

    unsafe {
        let hinst = GetModuleHandleW(null_mut());
        let class = wide("WhippersnapperDpiProbe");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide(&title).as_ptr(), style, rect[0], rect[1], rect[2], rect[3], null_mut(), null_mut(), hinst, null_mut());
        if hwnd.is_null() {
            std::process::exit(1);
        }
        if CUSTOM.with(Cell::get) {
            SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        }
        if behind {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        } else {
            ShowWindow(hwnd, SW_SHOWNORMAL);
        }
        println!("hwnd {}", hwnd as usize);
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
