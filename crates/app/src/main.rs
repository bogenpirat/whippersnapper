//! Whippersnapper: magnetic window-edge snapping for Windows 11.
//!
//! The app itself never moves windows. When a drag starts it collects the
//! snap targets, publishes them in shared memory and hooks the dragged
//! window's thread; the hook DLL adjusts the system's proposed rect.
#![windows_subsystem = "windows"]

mod autostart;
mod config;
mod conflicts;
mod hooks;
mod logger;
mod security;
mod settings;
mod snapshot;
mod tray;
mod util;

use core::ptr::null_mut;
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, ERROR_ACCESS_DENIED, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::Controls::{InitCommonControlsEx, ICC_STANDARD_CLASSES, ICC_UPDOWN_CLASS, INITCOMMONCONTROLSEX};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use config::Config;
use hooks::HookManager;
use logger::log;
use security::SecurityDescriptor;
use settings::{SettingsResult, WM_SETTINGS_APPLY};
use snapshot::{DebugReader, SnapshotWriter};
use tray::{MenuCommand, Tray, WM_TRAY};
use util::{wide, Process};

const CLASS_NAME: &str = "WhippersnapperTray";
const SHOW_SETTINGS_MSG: &str = "Whippersnapper.ShowSettings";
const MUTEX_NAME: &str = "Local\\Whippersnapper.Instance";

struct Args {
    config: PathBuf,
    debug: bool,
    from_task: bool,
    settings: bool,
}

impl Args {
    fn parse() -> Args {
        let mut a = Args { config: Config::default_path(), debug: false, from_task: false, settings: false };
        let mut it = std::env::args().skip(1);
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--config" => {
                    if let Some(p) = it.next() {
                        a.config = PathBuf::from(p);
                    }
                }
                "--debug" => a.debug = true,
                "--from-task" => a.from_task = true,
                "--settings" => a.settings = true,
                _ => {}
            }
        }
        a
    }
}

struct Drag {
    hwnd: HWND,
    generation: u32,
    started: Instant,
}

struct App {
    hwnd: HWND,
    config: Config,
    config_path: PathBuf,
    debug_flag: bool,
    elevated: bool,
    own_integrity: u32,
    sd: Option<SecurityDescriptor>,
    writer: SnapshotWriter,
    hooks: HookManager,
    tray: Tray,
    debug: Option<DebugReader>,
    drag: Option<Drag>,
    win_events: Vec<HWINEVENTHOOK>,
    taskbar_created: u32,
    show_settings: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app state unless it is already borrowed (re-entrancy from
/// a modal loop), in which case the event is dropped.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(_) => None,
    })
}

impl App {
    fn apply_logging(&mut self) {
        let on = self.config.log || self.debug_flag;
        logger::set_enabled(on);
        if on && self.debug.is_none() {
            self.debug = DebugReader::new(self.sd.as_ref()).map_err(|e| log!("debug ring unavailable: {e}")).ok();
        } else if !on {
            self.debug = None;
        }
    }

    fn shared_config(&self) -> shared::Config {
        let mut c = self.config.to_shared();
        if self.debug_flag {
            c.flags |= shared::flags::DEBUG;
        }
        c
    }

    fn drag_start(&mut self, hwnd: HWND) {
        self.drag_end();
        if !self.config.enabled || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
            return;
        }
        let t0 = Instant::now();
        let (tid, pid) = util::window_thread_process(hwnd);
        // Holding the bypass key when the drag starts means hands off: no
        // hook at all, not just no snapping.
        let vk = self.config.bypass_key.vk();
        if vk != 0 && unsafe { GetAsyncKeyState(vk as i32) } < 0 {
            log!("skip process {pid}: {} held at drag start", self.config.bypass_key.label());
            return;
        }
        let Some(process) = Process::open_limited(pid) else {
            log!("skip hwnd {hwnd:?}: cannot open process {pid}");
            return;
        };
        let name = process
            .image_path()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
            .unwrap_or_else(|| format!("process {pid}"));
        if !self.elevated {
            match security::integrity_of(process.0) {
                Some(il) if il <= self.own_integrity => {}
                _ => {
                    log!("skip {name}: runs with higher privileges");
                    return;
                }
            }
        }
        let Some(bitness) = hooks::bitness(&process) else {
            log!("skip {name}: unsupported architecture");
            return;
        };

        let scene = snapshot::collect_scene(hwnd, self.config.ignore_hidden_edges);
        let generation = self.writer.publish(hwnd, self.shared_config(), &scene);
        match self.hooks.install(tid, bitness) {
            Ok(()) => {
                log!(
                    "drag {generation}: {name} ({bitness:?}) {} monitors, {} windows, {} segments, prepared in {:?}",
                    scene.monitors.len(),
                    scene.windows.len(),
                    scene.segments.len(),
                    t0.elapsed()
                );
                self.drag = Some(Drag { hwnd, generation, started: t0 });
            }
            Err(e) => {
                log!("drag {generation}: {name}: {e}");
                self.writer.clear_target();
            }
        }
    }

    fn drag_end(&mut self) {
        let Some(drag) = self.drag.take() else { return };
        self.hooks.remove();
        self.writer.clear_target();
        if let Some(debug) = &mut self.debug {
            for e in debug.drain().iter().filter(|e| e.generation == drag.generation) {
                log!(
                    "  {} raw {:?} -> {:?} x={} y={} scale {}/{} thr {}",
                    if e.message == WM_SIZING { "size" } else { "move" },
                    (e.raw.left, e.raw.top, e.raw.right, e.raw.bottom),
                    (e.out.left, e.out.top, e.out.right, e.out.bottom),
                    e.x_kind,
                    e.y_kind,
                    e.scale_phys,
                    e.scale_logical,
                    e.threshold
                );
            }
        }
        log!("drag {} ended after {:?} (hwnd {:?})", drag.generation, drag.started.elapsed(), drag.hwnd);
    }

    fn settings_snapshot(&self) -> SettingsResult {
        let start = if self.config.admin_mode { autostart::task_exists() && self.config_autostart_task() } else { autostart::run_key_enabled() };
        SettingsResult { config: self.config.clone(), start_with_windows: start }
    }

    /// Whether the admin-mode task starts at logon. Recorded as a marker file
    /// next to the config when the task is created, which avoids parsing the
    /// task definition back.
    fn config_autostart_task(&self) -> bool {
        self.config_path.with_file_name("autostart-task").exists()
    }

    fn save_config(&self) {
        if let Err(e) = self.config.save(&self.config_path) {
            log!("cannot save config: {e}");
        }
    }

    fn refresh_tray(&mut self) {
        self.tray.show(self.config.enabled, self.elevated);
    }
}

/// Applies settings that change autostart or elevation. Runs outside the app
/// borrow because it may show a UAC prompt (a modal wait).
fn apply_settings(result: SettingsResult) {
    let Some((old, elevated, path)) = with_app(|app| (app.config.clone(), app.elevated, app.config_path.clone())) else {
        return;
    };
    let new = result.config.clone();
    let exe = std::env::current_exe().unwrap_or_default();
    let marker = path.with_file_name("autostart-task");
    let mut admin_mode = new.admin_mode;
    let mut errors = Vec::new();

    if new.admin_mode {
        let had_task = autostart::task_exists();
        let trigger_changed = marker.exists() != result.start_with_windows;
        if !had_task || trigger_changed || !old.admin_mode {
            match security::user_sid_string() {
                Some(sid) => {
                    if let Err(e) = autostart::create_task(&exe, &sid, result.start_with_windows, elevated) {
                        errors.push(e);
                        admin_mode = false;
                    }
                }
                None => {
                    errors.push("cannot determine the current user".into());
                    admin_mode = false;
                }
            }
        }
        if admin_mode {
            let _ = if result.start_with_windows { std::fs::write(&marker, b"") } else { std::fs::remove_file(&marker) };
            let _ = autostart::set_run_key(false, &exe);
        }
    } else {
        if old.admin_mode
            && let Err(e) = autostart::delete_task(elevated)
        {
            errors.push(e);
        }
        let _ = std::fs::remove_file(&marker);
    }
    if !admin_mode && let Err(e) = autostart::set_run_key(result.start_with_windows, &exe) {
        errors.push(e);
    }

    let relaunch = admin_mode && !elevated;
    with_app(|app| {
        app.config = Config { admin_mode, ..new };
        app.save_config();
        app.apply_logging();
        app.refresh_tray();
        for e in &errors {
            log!("settings: {e}");
        }
    });
    if !errors.is_empty() {
        message_box(&errors.join("\n"), MB_ICONWARNING);
    }
    if relaunch && autostart::run_task() {
        log!("relaunching elevated via scheduled task");
        unsafe { PostQuitMessage(0) };
    }
}

fn message_box(text: &str, icon: MESSAGEBOX_STYLE) {
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("Whippersnapper").as_ptr(), MB_OK | icon) };
}

unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW || id_child != CHILDID_SELF as i32 || hwnd.is_null() {
        return;
    }
    with_app(|app| match event {
        EVENT_SYSTEM_MOVESIZESTART => app.drag_start(hwnd),
        EVENT_SYSTEM_MOVESIZEEND => app.drag_end(),
        _ => {}
    });
}

fn open_settings(hwnd: HWND) {
    if let Some(initial) = with_app(|app| app.settings_snapshot()) {
        settings::open(hwnd, initial);
    }
}

fn handle_menu(hwnd: HWND, pt: POINT) {
    let Some((enabled, log_on)) = with_app(|app| (app.config.enabled, logger::enabled())) else { return };
    // The menu runs a modal loop: no app borrow may be held here.
    match tray::show_menu(hwnd, pt, enabled, log_on) {
        Some(MenuCommand::ToggleEnabled) => {
            with_app(|app| {
                app.config.enabled = !app.config.enabled;
                app.save_config();
                app.refresh_tray();
            });
        }
        Some(MenuCommand::Settings) => open_settings(hwnd),
        Some(MenuCommand::OpenLog) => unsafe {
            ShellExecuteW(null_mut(), wide("open").as_ptr(), util::wide_path(&logger::path()).as_ptr(), null_mut(), null_mut(), SW_SHOWNORMAL);
        },
        Some(MenuCommand::Exit) => unsafe {
            DestroyWindow(hwnd);
        },
        None => {}
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let registered = with_app(|app| (app.taskbar_created, app.show_settings));
    if let Some((taskbar_created, show_settings)) = registered {
        if msg == taskbar_created && msg != 0 {
            with_app(|app| {
                app.tray.reset();
                app.refresh_tray();
            });
            return 0;
        }
        if msg == show_settings && msg != 0 {
            open_settings(hwnd);
            return 0;
        }
    }
    match msg {
        WM_TRAY => {
            let event = util::loword(lparam as usize);
            let pt = POINT { x: (wparam & 0xffff) as i16 as i32, y: ((wparam >> 16) & 0xffff) as i16 as i32 };
            match event {
                WM_CONTEXTMENU => handle_menu(hwnd, pt),
                WM_LBUTTONDBLCLK | NIN_SELECT | NIN_KEYSELECT => open_settings(hwnd),
                _ => {}
            }
            0
        }
        WM_SETTINGS_APPLY => {
            apply_settings(unsafe { settings::take_result(lparam) });
            0
        }
        shared::helper::WM_READY => {
            with_app(|app| app.hooks.helper_ready(lparam as HWND));
            0
        }
        shared::helper::WM_FAILED => {
            log!("32-bit hook on thread {wparam} failed (error {lparam})");
            0
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            with_app(App::refresh_tray);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DESTROY => {
            settings::close();
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER + 1;

/// Acquires the single-instance mutex. With `wait`, retries for a few
/// seconds (an elevated relaunch waits for the old instance to exit).
fn acquire_instance(wait: bool) -> Option<HANDLE> {
    let name = wide(MUTEX_NAME);
    let deadline = Instant::now() + std::time::Duration::from_secs(if wait { 10 } else { 0 });
    loop {
        let h = unsafe { CreateMutexW(core::ptr::null(), 1, name.as_ptr()) };
        let err = unsafe { GetLastError() };
        if !h.is_null() && err != ERROR_ALREADY_EXISTS {
            return Some(h);
        }
        if !h.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
        }
        let _ = ERROR_ACCESS_DENIED; // an elevated instance holds it
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn signal_running_instance() {
    let msg = unsafe { RegisterWindowMessageW(wide(SHOW_SETTINGS_MSG).as_ptr()) };
    let hwnd = unsafe { FindWindowW(wide(CLASS_NAME).as_ptr(), null_mut()) };
    if !hwnd.is_null() && msg != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX);
            PostMessageW(hwnd, msg, 0, 0);
        }
    }
}

fn main() {
    let args = Args::parse();
    let (config, config_error) = Config::load(&args.config);
    let elevated = security::is_elevated();

    // Admin mode: hand over to the elevated instance started by the task.
    if config.admin_mode && !elevated && !args.from_task && autostart::task_exists() && autostart::run_task() {
        return;
    }

    let Some(_instance) = acquire_instance(args.from_task) else {
        signal_running_instance();
        return;
    };

    logger::set_enabled(config.log || args.debug);
    log!("start: version {} elevated={elevated} config={}", env!("CARGO_PKG_VERSION"), args.config.display());
    if let Some(e) = &config_error {
        log!("{e}");
    }

    unsafe {
        let icc = INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_STANDARD_CLASSES | ICC_UPDOWN_CLASS };
        InitCommonControlsEx(&icc);
    }

    let hinst = unsafe { GetModuleHandleW(null_mut()) };
    let class = wide(CLASS_NAME);
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst,
        lpszClassName: class.as_ptr(),
        hIcon: unsafe { LoadIconW(hinst, 1 as *const u16) },
        ..Default::default()
    };
    unsafe { RegisterClassExW(&wc) };
    let hwnd = unsafe {
        CreateWindowExW(0, class.as_ptr(), wide("Whippersnapper").as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null_mut())
    };
    if hwnd.is_null() {
        message_box("Whippersnapper could not create its window.", MB_ICONERROR);
        return;
    }

    let sd = SecurityDescriptor::for_sections();
    let writer = match SnapshotWriter::new(sd.as_ref()) {
        Ok(w) => w,
        Err(e) => {
            message_box(&format!("Whippersnapper could not create its shared memory: {e}"), MB_ICONERROR);
            return;
        }
    };
    let hooks = match HookManager::new(hwnd) {
        Ok(h) => h,
        Err(e) => {
            message_box(&format!("Whippersnapper could not load its hook library:\n{e}"), MB_ICONERROR);
            return;
        }
    };

    let taskbar_created = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    let show_settings = unsafe { RegisterWindowMessageW(wide(SHOW_SETTINGS_MSG).as_ptr()) };
    // Let a non-elevated second instance and Explorer reach an elevated us.
    unsafe {
        for m in [taskbar_created, show_settings, shared::helper::WM_READY, shared::helper::WM_FAILED] {
            ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, null_mut());
        }
    }

    let mut app = App {
        hwnd,
        config,
        config_path: args.config.clone(),
        debug_flag: args.debug,
        elevated,
        own_integrity: security::own_integrity(),
        sd,
        writer,
        hooks,
        tray: Tray::new(hwnd),
        debug: None,
        drag: None,
        win_events: Vec::new(),
        taskbar_created,
        show_settings,
    };
    app.apply_logging();
    app.refresh_tray();
    app.hooks.ensure_helper();
    let (lo, hi) = (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND);
    let h = unsafe { SetWinEventHook(lo, hi, null_mut(), Some(win_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
    if h.is_null() {
        log!("SetWinEventHook({lo:#x}) failed");
    } else {
        app.win_events.push(h);
    }
    let others = conflicts::running_snap_tools();
    if !others.is_empty() {
        let names = others.join(", ");
        log!("other snapping tools running: {names}");
        app.tray.notify(
            "Another snapping tool is running",
            &format!("{names} also snaps windows while you drag them. The two will fight over each move; quit {names} for smooth snapping."),
        );
    }
    let _ = app.hwnd;
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    if args.settings || config_error.is_some() {
        open_settings(hwnd);
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        let dlg = settings::current();
        if !dlg.is_null() && unsafe { IsDialogMessageW(dlg, &msg) } != 0 {
            continue;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    APP.with(|cell| {
        if let Some(mut app) = cell.borrow_mut().take() {
            app.drag_end();
            for h in app.win_events.drain(..) {
                unsafe { UnhookWinEvent(h) };
            }
            log!("exit");
        }
    });
}
