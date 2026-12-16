//! Detects other tools that also snap windows while they are dragged. Two
//! such tools fight over every mouse move (each rewrites the other's rect),
//! which looks like the window jumping back and forth.

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

use crate::util::from_wide;

/// (lower-case executable name, product name)
const KNOWN: &[(&str, &str)] = &[
    ("aquasnap.daemon.exe", "AquaSnap"),
    ("aquasnap.daemon.x64.exe", "AquaSnap"),
    ("winsnap.exe", "WinSnap"),
    ("altsnap.exe", "AltSnap"),
];

/// Names of running tools that snap windows during drags, deduplicated.
pub fn running_snap_tools() -> Vec<&'static str> {
    let mut found: Vec<&'static str> = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok {
            let name = from_wide(&entry.szExeFile).to_lowercase();
            if let Some((_, product)) = KNOWN.iter().find(|(exe, _)| *exe == name)
                && !found.contains(product)
            {
                found.push(product);
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
}
