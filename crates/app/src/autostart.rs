//! Start-with-Windows (Run key) and admin mode (scheduled task with highest
//! privileges, which also lets the app relaunch itself elevated without a
//! UAC prompt).

use std::path::Path;
use std::process::Command;
use std::os::windows::process::CommandExt;

use core::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    KEY_SET_VALUE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, CREATE_NO_WINDOW, INFINITE};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::util::wide;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "Whippersnapper";
pub const TASK_NAME: &str = "Whippersnapper";

struct Key(HKEY);

impl Key {
    fn open(access: u32) -> Option<Key> {
        let mut h = null_mut();
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, access, &mut h) };
        (rc == ERROR_SUCCESS).then_some(Key(h))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

pub fn run_key_enabled() -> bool {
    let Some(k) = Key::open(KEY_READ) else { return false };
    unsafe { RegQueryValueExW(k.0, wide(VALUE).as_ptr(), null_mut(), null_mut(), null_mut(), null_mut()) == ERROR_SUCCESS }
}

pub fn set_run_key(enable: bool, exe: &Path) -> Result<(), String> {
    let k = Key::open(KEY_SET_VALUE).ok_or("cannot open the Run key")?;
    let rc = if enable {
        let data = wide(&format!("\"{}\"", exe.display()));
        unsafe { RegSetValueExW(k.0, wide(VALUE).as_ptr(), 0, REG_SZ, data.as_ptr() as *const u8, (data.len() * 2) as u32) }
    } else {
        let rc = unsafe { RegDeleteValueW(k.0, wide(VALUE).as_ptr()) };
        if rc == 2 { ERROR_SUCCESS } else { rc } // already absent
    };
    if rc == ERROR_SUCCESS { Ok(()) } else { Err(format!("registry error {rc}")) }
}

fn schtasks(args: &[&str]) -> std::io::Result<std::process::ExitStatus> {
    Command::new("schtasks.exe").args(args).creation_flags(CREATE_NO_WINDOW).status()
}

pub fn task_exists() -> bool {
    schtasks(&["/Query", "/TN", TASK_NAME]).is_ok_and(|s| s.success())
}

/// Starts the elevated instance through the task (no UAC prompt).
pub fn run_task() -> bool {
    schtasks(&["/Run", "/TN", TASK_NAME]).is_ok_and(|s| s.success())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn task_xml(exe: &Path, user_sid: &str, at_logon: bool) -> String {
    let trigger = if at_logon {
        format!("<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user_sid}</UserId></LogonTrigger></Triggers>")
    } else {
        String::new()
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Whippersnapper with administrator rights, so windows of elevated apps snap too.</Description></RegistrationInfo>
  {trigger}
  <Principals>
    <Principal id="Author">
      <UserId>{user_sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>{exe}</Command><Arguments>--from-task</Arguments></Exec>
  </Actions>
</Task>
"#,
        exe = xml_escape(&exe.display().to_string())
    )
}

/// Runs `schtasks.exe` with `args`, elevated through a UAC prompt unless
/// this process already is elevated. Returns true on success.
fn schtasks_elevated(args: &str, elevated: bool) -> bool {
    if elevated {
        let parts: Vec<String> = split_args(args);
        let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
        return schtasks(&refs).is_ok_and(|s| s.success());
    }
    let verb = wide("runas");
    let file = wide("schtasks.exe");
    let params = wide(args);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut sei) == 0 || sei.hProcess.is_null() {
            return false; // includes the user declining the UAC prompt
        }
        WaitForSingleObject(sei.hProcess, INFINITE);
        let mut code = 1u32;
        GetExitCodeProcess(sei.hProcess, &mut code);
        CloseHandle(sei.hProcess);
        code == 0
    }
}

/// Splits a command line made of plain tokens and double-quoted tokens.
fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Creates or replaces the scheduled task.
pub fn create_task(exe: &Path, user_sid: &str, at_logon: bool, elevated: bool) -> Result<(), String> {
    let xml = task_xml(exe, user_sid, at_logon);
    let path = std::env::temp_dir().join("whippersnapper-task.xml");
    // schtasks expects UTF-16 with a BOM for this declaration.
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let ok = schtasks_elevated(&format!("/Create /TN {TASK_NAME} /XML \"{}\" /F", path.display()), elevated);
    let _ = std::fs::remove_file(&path);
    if ok { Ok(()) } else { Err("creating the scheduled task failed or was cancelled".into()) }
}

pub fn delete_task(elevated: bool) -> Result<(), String> {
    if !task_exists() {
        return Ok(());
    }
    if schtasks_elevated(&format!("/Delete /TN {TASK_NAME} /F"), elevated) {
        Ok(())
    } else {
        Err("removing the scheduled task failed or was cancelled".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_escapes_path_and_toggles_trigger() {
        let x = task_xml(Path::new(r"C:\A&B\w.exe"), "S-1-5-21-1", true);
        assert!(x.contains(r"C:\A&amp;B\w.exe"));
        assert!(x.contains("<LogonTrigger>"));
        assert!(x.contains("HighestAvailable"));
        let x = task_xml(Path::new(r"C:\w.exe"), "S-1-5-21-1", false);
        assert!(!x.contains("<Triggers>"));
    }

    #[test]
    fn split_args_handles_quotes() {
        assert_eq!(split_args(r#"/Create /TN X /XML "C:\a b\t.xml" /F"#), vec!["/Create", "/TN", "X", "/XML", r"C:\a b\t.xml", "/F"]);
    }
}
