//! Opt-in file log at `%LOCALAPPDATA%\Whippersnapper\log.txt`.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

static LOG: Mutex<Option<File>> = Mutex::new(None);

pub fn path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("Whippersnapper").join("log.txt")
}

pub fn set_enabled(on: bool) {
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if on && guard.is_none() {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        *guard = OpenOptions::new().create(true).append(true).open(p).ok();
    } else if !on {
        *guard = None;
    }
}

pub fn enabled() -> bool {
    LOG.lock().map(|g| g.is_some()).unwrap_or(false)
}

pub fn write(args: std::fmt::Arguments) {
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = guard.as_mut() {
        let mut t = Default::default();
        unsafe { GetLocalTime(&mut t) };
        let t: windows_sys::Win32::Foundation::SYSTEMTIME = t;
        let _ = writeln!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, args
        );
    }
}

macro_rules! log {
    ($($arg:tt)*) => { $crate::logger::write(format_args!($($arg)*)) };
}
pub(crate) use log;
