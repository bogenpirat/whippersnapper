//! End-to-end snapping tests on the real desktop.
//!
//! **Moves the real mouse.** Leave the machine alone while it runs (about a
//! minute). Run `cargo xtask dist --debug` (or `dist`) first.
//!
//! ```text
//! cargo run -p e2e -- [--dist dist\whippersnapper] [--filter NAME]
//! ```
//!
//! Each scenario starts dpi-probe windows (topmost, so nothing else gets
//! clicked), drags them by their title bar or border with `SendInput`, and
//! asserts on the DWM frame bounds in physical pixels. The monitor layout
//! assumptions match the development machine: a 96-DPI screen at x=0..2560
//! and a 120-DPI screen to its right starting at x=2560.


use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

impl Rect {
    fn xywh(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { l: x, t: y, r: x + w, b: y + h }
    }
    fn w(&self) -> i32 {
        self.r - self.l
    }
}

fn frame(hwnd: HWND) -> Rect {
    let mut r = RECT::default();
    unsafe { DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut RECT as *mut _, 16) };
    Rect { l: r.left, t: r.top, r: r.right, b: r.bottom }
}

fn window_rect(hwnd: HWND) -> Rect {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) };
    Rect { l: r.left, t: r.top, r: r.right, b: r.bottom }
}

struct Probe {
    child: Child,
    hwnd: HWND,
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Env {
    probe64: PathBuf,
    probe32: PathBuf,
}

impl Env {
    fn probe(&self, args: &[&str], x86: bool) -> Probe {
        let exe = if x86 { &self.probe32 } else { &self.probe64 };
        let mut child = Command::new(exe).args(args).stdout(Stdio::piped()).spawn().expect("spawn dpi-probe");
        let mut line = String::new();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        reader.read_line(&mut line).expect("probe hwnd");
        // Keep draining stdout (verbose probes print every message).
        let tag = args.join(" ");
        std::thread::spawn(move || {
            for l in reader.lines().map_while(Result::ok) {
                if std::env::var_os("E2E_TRACE").is_some() {
                    println!("    [{tag}] {l}");
                }
            }
        });
        let hwnd = line.trim().strip_prefix("hwnd ").and_then(|v| v.parse::<usize>().ok()).expect("hwnd line") as HWND;
        sleep(Duration::from_millis(150));
        Probe { child, hwnd }
    }
}

/// Positions a window so its visible frame is exactly `target` (physical).
fn place(hwnd: HWND, target: Rect) {
    for _ in 0..4 {
        let w = window_rect(hwnd);
        let f = frame(hwnd);
        let (il, it, ir, ib) = (f.l - w.l, f.t - w.t, w.r - f.r, w.b - f.b);
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                target.l - il,
                target.t - it,
                target.w() + il + ir,
                (target.b - target.t) + it + ib,
                SWP_SHOWWINDOW,
            )
        };
        sleep(Duration::from_millis(120));
        if frame(hwnd) == target {
            return;
        }
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
}

fn key(vk: u16, up: bool) {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 },
        },
    };
    unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
}

fn cursor(x: i32, y: i32) {
    unsafe { SetCursorPos(x, y) };
    // A zero relative move makes sure a mouse-move event is generated.
    mouse(MOUSEEVENTF_MOVE);
}

/// Drags from `from` by (dx, dy) in `steps` steps, calling `each` after
/// every step. Holds `hold` (a virtual key) during the drag if given.
fn drag(from: POINT, dx: i32, dy: i32, steps: i32, hold: Option<u16>, mut each: impl FnMut()) {
    // Activate the window first with a click in its client area (not the
    // caption, which would turn into a double-click): on an inactive window
    // the move loop starts late and loses the first pixels of movement.
    let hwnd = unsafe { WindowFromPoint(from) };
    if !hwnd.is_null() {
        let f = frame(unsafe { GetAncestor(hwnd, GA_ROOT) });
        cursor((f.l + f.r) / 2, (f.t + f.b) / 2 + 20);
        mouse(MOUSEEVENTF_LEFTDOWN);
        sleep(Duration::from_millis(30));
        mouse(MOUSEEVENTF_LEFTUP);
        sleep(Duration::from_millis(150));
    }
    cursor(from.x, from.y);
    sleep(Duration::from_millis(60));
    if let Some(vk) = hold {
        key(vk, false);
    }
    mouse(MOUSEEVENTF_LEFTDOWN);
    sleep(Duration::from_millis(120));
    for i in 1..=steps {
        cursor(from.x + dx * i / steps, from.y + dy * i / steps);
        sleep(Duration::from_millis(12));
        each();
    }
    sleep(Duration::from_millis(80));
    mouse(MOUSEEVENTF_LEFTUP);
    if let Some(vk) = hold {
        key(vk, true);
    }
    sleep(Duration::from_millis(200));
}

/// A point in the caption, away from the system buttons.
fn caption(hwnd: HWND) -> POINT {
    let f = frame(hwnd);
    POINT { x: f.l + f.w() / 3, y: f.t + 12 }
}

struct Report {
    passed: u32,
    failed: Vec<String>,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool, detail: String) {
        if ok {
            self.passed += 1;
            println!("PASS {name}");
        } else {
            println!("FAIL {name}: {detail}");
            self.failed.push(name.to_string());
        }
    }
}

const DIST: i32 = 10; // distance written to the test config

/// Moves a probe so one edge ends `gap` px from a target and checks the result.
fn scenario_screen_edge(env: &Env, rep: &mut Report, label: &str, probe_args: &[&str], x86: bool) {
    let p = env.probe(probe_args, x86);
    let start = Rect::xywh(400, 300, 700, 450);
    place(p.hwnd, start);
    let start = frame(p.hwnd);
    // Left edge to 6 px from the screen edge (x=0): snaps.
    drag(caption(p.hwnd), -(start.l - 6), 0, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check(&format!("{label}: left screen edge snaps"), f.l == 0, format!("{f:?}"));
    // Beyond the distance: does not snap.
    place(p.hwnd, start);
    let start = frame(p.hwnd);
    drag(caption(p.hwnd), -(start.l - (DIST + 3)), 0, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check(&format!("{label}: no snap beyond distance"), f.l == DIST + 3, format!("{f:?}"));
}

/// True if `got` equals `want`, or, for DPI-virtualized windows (whose
/// positions lie on a coarser grid), overlaps it by at most one pixel in the
/// direction given by `overlap_sign` (0 = either direction, for alignment).
fn near(got: i32, want: i32, virtualized: bool, overlap_sign: i32) -> bool {
    if got == want {
        return true;
    }
    virtualized && (got - want).abs() <= 1 && (overlap_sign == 0 || (got - want).signum() == overlap_sign)
}

fn scenario_adjacent(env: &Env, rep: &mut Report, label: &str, probe_args: &[&str], x86: bool, base_x: i32) {
    // Unaware/system-aware windows on the 125% screen are bitmap-scaled.
    let virt = base_x >= 2560 && probe_args.iter().any(|a| *a == "unaware" || *a == "system");
    let a = env.probe(&["--title", "target"], false);
    place(a.hwnd, Rect::xywh(base_x + 300, 250, 600, 500));
    let af = frame(a.hwnd);
    let p = env.probe(probe_args, x86);
    place(p.hwnd, Rect::xywh(base_x + 1100, 350, 500, 350));
    let pf = frame(p.hwnd);
    // Bring the dragged window's left edge to 5 px right of A's right edge.
    drag(caption(p.hwnd), (af.r + 5) - pf.l, 0, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check(&format!("{label}: touches neighbour"), near(f.l, af.r, virt, -1), format!("dragged {f:?} target {af:?}"));

    // Corner to corner: diagonal below-right of A, 6 px off on both axes.
    let pf = frame(p.hwnd);
    place(p.hwnd, Rect::xywh(base_x + 1100, 900, pf.w(), 300));
    let pf = frame(p.hwnd);
    drag(caption(p.hwnd), (af.r + 6) - pf.l, (af.b + 6) - pf.t, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check(&format!("{label}: corner to corner"), near(f.l, af.r, virt, -1) && near(f.t, af.b, virt, -1), format!("dragged {f:?} target {af:?}"));

    // Alignment: below A, top touching, left 4 px off A's left.
    place(p.hwnd, Rect::xywh(base_x + 1100, 950, 400, 250));
    let pf = frame(p.hwnd);
    drag(caption(p.hwnd), (af.l + 4) - pf.l, (af.b + 3) - pf.t, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check(&format!("{label}: aligns left edges"), near(f.l, af.l, virt, 0) && near(f.t, af.b, virt, -1), format!("dragged {f:?} target {af:?}"));

    // Bypass key held: no snap.
    place(p.hwnd, Rect::xywh(base_x + 1100, 350, 500, 350));
    let pf = frame(p.hwnd);
    drag(caption(p.hwnd), (af.r + 5) - pf.l, 0, 30, Some(VK_CONTROL), || {});
    let f = frame(p.hwnd);
    rep.check(&format!("{label}: bypass key disables snapping"), f.l == af.r + 5, format!("dragged {f:?} target {af:?}"));
}

fn scenario_resize(env: &Env, rep: &mut Report) {
    let a = env.probe(&["--title", "target"], false);
    place(a.hwnd, Rect::xywh(1300, 250, 600, 500));
    let af = frame(a.hwnd);
    let p = env.probe(&["--title", "resize me"], false);
    place(p.hwnd, Rect::xywh(400, 300, 700, 400));
    let pf = frame(p.hwnd);
    // Grab the right border (just outside the visible frame, inside the
    // invisible resize border) and pull it to 6 px before A's left edge.
    let grab = POINT { x: pf.r + 2, y: (pf.t + pf.b) / 2 };
    drag(grab, (af.l - 6) - pf.r, 0, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check("resize: right edge snaps to neighbour", f.r == af.l && f.l == pf.l, format!("{f:?} target {af:?}"));

    // Bottom-right corner to the screen's bottom-right of DISPLAY2.
    place(p.hwnd, Rect::xywh(1500, 800, 700, 400));
    let pf = frame(p.hwnd);
    let grab = POINT { x: pf.r + 2, y: pf.b + 2 };
    drag(grab, (2560 - 5) - pf.r, (1440 - 4) - pf.b, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check("resize: corner snaps to screen corner", f.r == 2560 && f.b == 1440, format!("{f:?}"));
}

/// Drags a window across the 96|120 DPI boundary in 2 px steps and checks
/// that it does not oscillate: the frame moves in one direction except for
/// at most one jump caused by Windows' own DPI rescale.
fn scenario_crossing(env: &Env, rep: &mut Report, label: &str, probe_args: &[&str]) {
    let a = env.probe(&["--title", "target"], false);
    // A neighbour whose edge lies near the window's midpoint while crossing.
    place(a.hwnd, Rect::xywh(2900, 250, 500, 900));
    let mut a2: Vec<&str> = probe_args.to_vec();
    if std::env::var_os("E2E_TRACE").is_some() {
        a2.push("--verbose");
    }
    let p = env.probe(&a2, false);
    place(p.hwnd, Rect::xywh(1900, 400, 700, 400));
    let mut lefts = Vec::new();
    let mut dpis = Vec::new();
    let mut trace = Vec::new();
    drag(caption(p.hwnd), 900, 0, 450, None, || {
        let f = frame(p.hwnd);
        lefts.push(f.l);
        dpis.push(unsafe { GetDpiForWindow(p.hwnd) });
        trace.push((f.l, f.r, window_rect(p.hwnd).l, window_rect(p.hwnd).r));
    });
    if std::env::var_os("E2E_TRACE").is_some() {
        for t in trace.iter().filter(|t| (2500..2700).contains(&t.0)) {
            println!("  frame {}..{} window {}..{}", t.0, t.1, t.2, t.3);
        }
    }
    let backward = lefts.windows(2).filter(|w| w[1] < w[0]).count();
    let dpi_flips = dpis.windows(2).filter(|w| w[0] != w[1]).count();
    rep.check(
        &format!("{label}: crossing 96->120 DPI without oscillation"),
        backward <= 1 && dpi_flips <= 1,
        format!("backward steps {backward}, dpi flips {dpi_flips}, lefts {lefts:?}"),
    );
}

fn scenario_high_dpi(env: &Env, rep: &mut Report) {
    // DISPLAY3 (120 DPI) starts at x=2560: distance 10 → 13 physical px.
    let p = env.probe(&["--title", "hi-dpi"], false);
    place(p.hwnd, Rect::xywh(3200, 400, 700, 400));
    let pf = frame(p.hwnd);
    drag(caption(p.hwnd), (2560 + 12) - pf.l, 0, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check("120 DPI: scaled distance (12 px) snaps", f.l == 2560, format!("{f:?}"));
    place(p.hwnd, Rect::xywh(3200, 400, 700, 400));
    let pf = frame(p.hwnd);
    drag(caption(p.hwnd), (2560 + 14) - pf.l, 0, 30, None, || {});
    let f = frame(p.hwnd);
    rep.check("120 DPI: 14 px does not snap", f.l == 2574, format!("{f:?}"));
}

fn write_config(path: &Path) {
    std::fs::write(path, format!("enabled = true\nsnap_distance = {DIST}\nbypass_key = \"ctrl\"\nlog = true\n")).unwrap();
}

fn main() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let args: Vec<String> = std::env::args().collect();
    let get = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dist = get("--dist").map(PathBuf::from).unwrap_or_else(|| root.join("dist").join("whippersnapper"));
    let tools = dist.parent().unwrap().join("tools");
    let filter = get("--filter");
    let env = Env { probe64: tools.join("dpi-probe.exe"), probe32: tools.join("dpi-probe-x86.exe") };

    // Another snapping tool rewrites the same WM_MOVING rect after us; the
    // crossing scenario then shows the two fighting, not our behaviour.
    let tasks = Command::new("tasklist").output().map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase()).unwrap_or_default();
    for tool in ["aquasnap", "winsnap", "altsnap"] {
        if tasks.contains(tool) {
            println!("WARNING: {tool} is running and also snaps dragged windows; results (especially crossing) are unreliable.\n");
        }
    }

    let config = std::env::temp_dir().join("whippersnapper-e2e.toml");
    write_config(&config);
    let mut app = Command::new(dist.join("whippersnapper.exe"))
        .args(["--config", &config.display().to_string(), "--debug"])
        .spawn()
        .expect("start whippersnapper.exe");
    sleep(Duration::from_millis(800));

    let mut rep = Report { passed: 0, failed: Vec::new() };
    let run = |name: &str| filter.as_deref().is_none_or(|f| name.contains(f));

    let variants: [(&str, &[&str], bool); 6] = [
        ("pmv2/thick", &["--awareness", "pmv2"], false),
        ("pmv1/thick", &["--awareness", "pmv1"], false),
        ("system/thick", &["--awareness", "system"], false),
        ("unaware/thick", &["--awareness", "unaware"], false),
        ("pmv2/dialog", &["--awareness", "pmv2", "--frame", "dialog"], false),
        ("pmv2/custom", &["--awareness", "pmv2", "--frame", "custom"], false),
    ];
    for (label, a, x86) in variants {
        if run(label) {
            scenario_screen_edge(&env, &mut rep, label, a, x86);
            scenario_adjacent(&env, &mut rep, label, a, x86, 0);
        }
    }
    if run("x86") {
        scenario_screen_edge(&env, &mut rep, "x86 pmv2", &["--awareness", "pmv2"], true);
        scenario_adjacent(&env, &mut rep, "x86 pmv2", &["--awareness", "pmv2"], true, 0);
    }
    if run("unaware-hidpi") {
        scenario_adjacent(&env, &mut rep, "unaware-hidpi", &["--awareness", "unaware"], false, 2600);
    }
    if run("resize") {
        scenario_resize(&env, &mut rep);
    }
    if run("hidpi") {
        scenario_high_dpi(&env, &mut rep);
    }
    if run("crossing/pmv2") {
        scenario_crossing(&env, &mut rep, "crossing/pmv2", &["--awareness", "pmv2"]);
    }
    if run("crossing/unaware") {
        scenario_crossing(&env, &mut rep, "crossing/unaware", &["--awareness", "unaware"]);
    }

    let _ = app.kill();
    let _ = app.wait();
    println!("\n{} passed, {} failed", rep.passed, rep.failed.len());
    for f in &rep.failed {
        println!("  failed: {f}");
    }
    std::process::exit(if rep.failed.is_empty() { 0 } else { 1 });
}
