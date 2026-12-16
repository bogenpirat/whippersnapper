//! Recognises games, game launchers and anti-cheat-protected programs, so
//! the hook DLL is never loaded into them.
//!
//! Every rule works from information that needs nothing from the process
//! beyond its image path: the file system, the registry and window class
//! names. Nothing here reads a game's memory, sends it messages or loads
//! anything into it.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND};
use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ,
    KEY_WOW64_64KEY, RRF_RT_REG_SZ,
};

use crate::snapshot::top_level_windows;
use crate::util::{class_name, from_wide, wide, window_thread_process};

/// Why a program is never touched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A Riot Games program (VALORANT, League of Legends, Riot Client,
    /// Vanguard), recognised by the named signal.
    Riot(&'static str),
    /// Windows' own list of games (Game Bar / Game Mode).
    WindowsGameList,
    /// Installed in a game store's or launcher's folder.
    GameFolder(&'static str),
    /// Ships with anti-cheat software; the marker file or folder found.
    AntiCheat(String),
    /// Has a window of a game engine; the window class.
    EngineWindow(String),
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Riot(how) => write!(f, "Riot Games program ({how})"),
            Reason::WindowsGameList => write!(f, "on Windows' list of games"),
            Reason::GameFolder(store) => write!(f, "installed in a {store} folder"),
            Reason::AntiCheat(marker) => write!(f, "ships with anti-cheat ({marker})"),
            Reason::EngineWindow(class) => write!(f, "game engine window ({class})"),
        }
    }
}

/// Riot executables, wherever they are installed.
const RIOT_EXES: &[&str] = &[
    "valorant.exe",
    "valorant-win64-shipping.exe",
    "riotclientservices.exe",
    "riotclientux.exe",
    "riotclientuxrender.exe",
    "riot client.exe",
    "riotclientcrashhandler.exe",
    "leagueclient.exe",
    "leagueclientux.exe",
    "leagueclientuxrender.exe",
    "league of legends.exe",
    "lor.exe",
    "vgc.exe",
    "vgm.exe",
    "vgtray.exe",
];

/// Folder names (whole path components) that only Riot uses.
const RIOT_FOLDERS: &[&str] = &["riot games", "riot vanguard", "riot client"];

/// Folder names (whole path components) of game stores and launchers, with
/// the name shown in the log.
const GAME_FOLDERS: &[(&str, &str)] = &[
    ("steam", "Steam"),
    ("steamapps", "Steam"),
    ("steamlibrary", "Steam"),
    ("epic games", "Epic Games"),
    ("battle.net", "Battle.net"),
    ("ea games", "EA"),
    ("ea desktop", "EA"),
    ("electronic arts", "EA"),
    ("origin games", "EA"),
    ("ubisoft", "Ubisoft"),
    ("ubisoft game launcher", "Ubisoft"),
    ("gog galaxy", "GOG"),
    ("gog games", "GOG"),
    ("xboxgames", "Xbox"),
    ("modifiablewindowsapps", "Xbox"),
    ("rockstar games", "Rockstar"),
    ("battlestate games", "Battlestate"),
    ("amazon games", "Amazon Games"),
    ("wargaming.net", "Wargaming"),
];

/// Files and folders that anti-cheat systems install next to a game.
const ANTI_CHEAT_MARKERS: &[&str] = &[
    // Easy Anti-Cheat
    "easyanticheat",
    "easyanticheat_eos",
    "easyanticheat_x64.dll",
    "easyanticheat_x86.dll",
    "easyanticheat_eos_setup.exe",
    "start_protected_game.exe",
    // BattlEye
    "battleye",
    "beclient.dll",
    "beclient_x64.dll",
    "beservice.exe",
    "beservice_x64.exe",
    // EA AntiCheat
    "eaanticheat.gameservicelauncher.exe",
    "eaanticheat.installer.exe",
    // Riot Vanguard
    "vgk.sys",
    "vgc.exe",
    // Tencent ACE
    "anticheatexpert",
    // nProtect GameGuard
    "gameguard",
    "gameguard.des",
    "nprotect",
    // XIGNCODE3
    "xigncode",
    "x3.xem",
    // PunkBuster
    "pnkbstra.exe",
    "pnkbstrb.exe",
    // HoYoverse
    "mhypbase.dll",
    "mhyprot2.sys",
    // generic
    "anticheat",
];

/// Folders too general to search for anti-cheat markers: one there says
/// nothing about the program being checked.
const CONTAINER_FOLDERS: &[&str] = &[
    "program files",
    "program files (x86)",
    "programdata",
    "windows",
    "users",
    "appdata",
    "local",
    "roaming",
    "programs",
    "common",
    "games",
    "apps",
    "tools",
];

/// Window classes used by game engines.
const ENGINE_CLASSES: &[&str] = &[
    "unitywndclass",
    "unrealwindow",
    "launchunrealuwindowsclient",
    "sdl_app",
    "glfw30",
    "valve001",
    "cryengine",
    "lwjgl",
];

/// How long registry-derived lists are trusted before being re-read.
const LIST_TTL: Duration = Duration::from_secs(15);

/// Lower-cased path with backslashes and no trailing separator.
pub fn normalize(path: &str) -> String {
    let mut p = path.trim().replace('/', "\\").to_lowercase();
    while p.ends_with('\\') && p.len() > 3 {
        p.pop();
    }
    p
}

fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('\\').filter(|c| !c.is_empty())
}

/// Lower-cased file name of a normalized path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

/// Rules that need only the (normalized) path.
pub fn check_path(path: &str) -> Option<Reason> {
    let name = file_name(path);
    if RIOT_EXES.contains(&name) {
        return Some(Reason::Riot("executable name"));
    }
    let dirs: Vec<&str> = components(path).collect();
    let dirs = &dirs[..dirs.len().saturating_sub(1)];
    if dirs.iter().any(|c| RIOT_FOLDERS.contains(c)) {
        return Some(Reason::Riot("install folder"));
    }
    for c in dirs {
        if let Some((_, store)) = GAME_FOLDERS.iter().find(|(f, _)| f == c) {
            return Some(Reason::GameFolder(store));
        }
    }
    None
}

/// Looks for anti-cheat files in the executable's folder and up to three
/// folders above it, stopping at general-purpose folders.
pub fn anti_cheat_marker(exe: &Path) -> Option<String> {
    let mut dir = exe.parent();
    for _ in 0..4 {
        let d = dir?;
        let name = d.file_name()?.to_string_lossy().to_lowercase();
        let depth = d.components().filter(|c| matches!(c, std::path::Component::Normal(_))).count();
        let parent_is_users = d
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("users"));
        if depth < 2 || CONTAINER_FOLDERS.contains(&name.as_str()) || parent_is_users {
            return None;
        }
        if let Ok(entries) = std::fs::read_dir(d) {
            for entry in entries.flatten().take(4096) {
                let n = entry.file_name().to_string_lossy().to_lowercase();
                if ANTI_CHEAT_MARKERS.contains(&n.as_str()) {
                    return Some(n);
                }
            }
        }
        dir = d.parent();
    }
    None
}

/// The `CompanyName` from an executable's version information.
fn company_name(exe: &Path) -> Option<String> {
    let path = crate::util::wide_path(exe);
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), core::ptr::null_mut());
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut ptr = core::ptr::null_mut();
        let mut len = 0u32;
        let mut langs: Vec<(u16, u16)> = Vec::new();
        if VerQueryValueW(data.as_ptr().cast(), wide("\\VarFileInfo\\Translation").as_ptr(), &mut ptr, &mut len) != 0 && !ptr.is_null() {
            let pairs = std::slice::from_raw_parts(ptr as *const u16, (len / 2) as usize);
            langs.extend(pairs.chunks_exact(2).map(|p| (p[0], p[1])));
        }
        langs.extend([(0x0409, 0x04b0), (0x0409, 0x04e4), (0x0000, 0x04b0)]);
        for (lang, cp) in langs {
            let key = wide(&format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\CompanyName"));
            if VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) != 0 && !ptr.is_null() && len > 0 {
                let s = from_wide(std::slice::from_raw_parts(ptr as *const u16, len as usize));
                if !s.trim().is_empty() {
                    return Some(s);
                }
            }
        }
        None
    }
}

/// An engine window class among the process's top-level windows.
fn engine_window(pid: u32) -> Option<String> {
    top_level_windows()
        .into_iter()
        .filter(|&h| window_thread_process(h).1 == pid)
        .map(|h: HWND| class_name(h))
        .find(|c| ENGINE_CLASSES.contains(&c.to_lowercase().as_str()))
}

struct RegKey(HKEY);

impl RegKey {
    fn open(root: HKEY, path: &str, extra: u32) -> Option<RegKey> {
        let mut h = core::ptr::null_mut();
        let rc = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ | extra, &mut h) };
        (rc == ERROR_SUCCESS).then_some(RegKey(h))
    }

    fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0.. {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            let rc = unsafe {
                RegEnumKeyExW(self.0, i, buf.as_mut_ptr(), &mut len, core::ptr::null(), core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut())
            };
            if rc != ERROR_SUCCESS {
                break;
            }
            out.push(from_wide(&buf[..len as usize]));
        }
        out
    }

    fn string(&self, subkey: &str, value: &str) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut bytes = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(self.0, wide(subkey).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, core::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes)
        };
        (rc == ERROR_SUCCESS).then(|| from_wide(&buf))
    }
}

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

/// Lists read from the registry.
#[derive(Default)]
struct Lists {
    /// Executables Windows has identified as games.
    game_exes: HashSet<String>,
    /// Install folders registered by Riot Games.
    riot_dirs: Vec<String>,
}

impl Lists {
    fn read() -> Lists {
        let mut lists = Lists::default();
        if let Some(k) = RegKey::open(HKEY_CURRENT_USER, "System\\GameConfigStore\\Children", 0) {
            for sub in k.subkeys() {
                if let Some(p) = k.string(&sub, "MatchedExeFullPath").filter(|p| !p.trim().is_empty()) {
                    lists.game_exes.insert(normalize(&p));
                }
            }
        }
        let uninstall = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
        let roots = [
            (HKEY_CURRENT_USER, uninstall, 0),
            (HKEY_LOCAL_MACHINE, uninstall, KEY_WOW64_64KEY),
            (HKEY_LOCAL_MACHINE, "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall", 0),
        ];
        for (root, path, extra) in roots {
            let Some(k) = RegKey::open(root, path, extra) else { continue };
            for sub in k.subkeys() {
                let publisher = k.string(&sub, "Publisher").unwrap_or_default().to_lowercase();
                if !publisher.starts_with("riot games") {
                    continue;
                }
                if let Some(loc) = k.string(&sub, "InstallLocation").map(|l| normalize(&l)).filter(|l| l.len() > 3) {
                    lists.riot_dirs.push(loc);
                }
            }
        }
        lists
    }

    fn riot_dir_contains(&self, path: &str) -> bool {
        self.riot_dirs.iter().any(|d| path.strip_prefix(d.as_str()).is_some_and(|rest| rest.starts_with('\\')))
    }
}

/// Decides whether a program is a game (or otherwise protected).
#[derive(Default)]
pub struct GameRules {
    /// File-system verdicts per normalized path (they rarely change).
    files: HashMap<String, Option<Reason>>,
    lists: Lists,
    lists_read: Option<Instant>,
}

impl GameRules {
    /// The reason the program at `exe` (process `pid`) must never be
    /// touched, or `None` if it may be hooked.
    pub fn check(&mut self, exe: &Path, pid: u32) -> Option<Reason> {
        let path = normalize(&exe.to_string_lossy());
        if let Some(r) = check_path(&path) {
            return Some(r);
        }
        if self.lists_read.is_none_or(|t| t.elapsed() > LIST_TTL) {
            self.lists = Lists::read();
            self.lists_read = Some(Instant::now());
        }
        if self.lists.game_exes.contains(&path) {
            return Some(Reason::WindowsGameList);
        }
        if self.lists.riot_dir_contains(&path) {
            return Some(Reason::Riot("registered install folder"));
        }
        let cached = self.files.entry(path).or_insert_with(|| {
            if company_name(exe).is_some_and(|c| c.to_lowercase().starts_with("riot games")) {
                return Some(Reason::Riot("publisher"));
            }
            anti_cheat_marker(exe).map(Reason::AntiCheat)
        });
        if let Some(r) = cached {
            return Some(r.clone());
        }
        engine_window(pid).map(Reason::EngineWindow)
    }

    /// Number of entries in Windows' game list (for the log).
    pub fn windows_game_count(&mut self) -> usize {
        if self.lists_read.is_none() {
            self.lists = Lists::read();
            self.lists_read = Some(Instant::now());
        }
        self.lists.game_exes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn riot_programs_are_recognised_anywhere() {
        for p in [
            r"C:\Riot Games\VALORANT\live\VALORANT.exe",
            r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe",
            r"D:\Somewhere\Else\VALORANT.exe",
            r"E:\x\RiotClientServices.exe",
            r"C:\Riot Games\Riot Client\RiotClientElectron\Riot Client.exe",
            r"C:\Program Files\Riot Vanguard\vgtray.exe",
            r"C:\Riot Games\League of Legends\LeagueClient.exe",
            r"C:\Riot Games\Some Future Game\Game.exe",
        ] {
            assert!(matches!(check_path(&normalize(p)), Some(Reason::Riot(_))), "{p}");
        }
    }

    #[test]
    fn store_folders_match_whole_components_only() {
        let steam = normalize(r"C:\Program Files (x86)\Steam\steamapps\common\Phasmophobia\Phasmophobia.exe");
        assert!(matches!(check_path(&steam), Some(Reason::GameFolder("Steam"))));
        let r6 = normalize(r"C:\Users\me\AppData\Local\Ubisoft\r6s\RainbowSix.exe");
        assert!(matches!(check_path(&r6), Some(Reason::GameFolder("Ubisoft"))));
        assert_eq!(check_path(&normalize(r"C:\Program Files\Notepad++\notepad++.exe")), None);
        assert_eq!(check_path(&normalize(r"C:\Tools\steamy\steam-ish.exe")), None);
        // A file called like a folder does not count.
        assert_eq!(check_path(&normalize(r"C:\Tools\steam")), None);
    }

    #[test]
    fn normalize_unifies_separators_and_case() {
        assert_eq!(normalize("C:/Riot Games/VALORANT/live/"), r"c:\riot games\valorant\live");
        assert_eq!(normalize(r"C:\"), r"c:\");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wsnap-games-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_anti_cheat_folders_above_the_executable() {
        let root = scratch("eac");
        let game = root.join("Shooter");
        let bin = game.join("Game").join("Binaries").join("Win64");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(game.join("EasyAntiCheat")).unwrap();
        let exe = bin.join("Game-Win64-Shipping.exe");
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(anti_cheat_marker(&exe).as_deref(), Some("easyanticheat"));

        let other = root.join("Editor");
        std::fs::create_dir_all(&other).unwrap();
        let tool = other.join("editor.exe");
        std::fs::write(&tool, b"").unwrap();
        assert_eq!(anti_cheat_marker(&tool), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn markers_in_general_folders_do_not_count() {
        // EAC's service lives in "Program Files (x86)\EasyAntiCheat"; that
        // must not mark every program installed beside it.
        let root = scratch("container");
        let pf = root.join("Program Files (x86)");
        std::fs::create_dir_all(pf.join("EasyAntiCheat")).unwrap();
        std::fs::create_dir_all(pf.join("Editor")).unwrap();
        let exe = pf.join("Editor").join("editor.exe");
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(anti_cheat_marker(&exe), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn riot_install_folders_match_by_prefix() {
        let lists = Lists { riot_dirs: vec![normalize("D:/Games/Valo/live/")], ..Lists::default() };
        assert!(lists.riot_dir_contains(&normalize(r"D:\Games\Valo\live\ShooterGame\x.exe")));
        assert!(!lists.riot_dir_contains(&normalize(r"D:\Games\Valo\liveother\x.exe")));
    }
}

#[cfg(test)]
mod this_machine {
    use super::*;

    #[test]
    #[ignore = "reads this machine's games; run by hand"]
    fn verdicts() {
        let mut rules = GameRules::default();
        println!("windows game list: {}", rules.windows_game_count());
        // Default install locations, plus any paths listed in WSNAP_VERDICT_PATHS (separated by ';').
        let extra = std::env::var("WSNAP_VERDICT_PATHS").unwrap_or_default();
        let defaults = [
            r"C:\Riot Games\VALORANT\live\VALORANT.exe",
            r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe",
            r"C:\Riot Games\Riot Client\RiotClientServices.exe",
            r"C:\Program Files\Riot Vanguard\vgtray.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Windows\explorer.exe",
            r"C:\Windows\System32\notepad.exe",
        ];
        for p in defaults.into_iter().chain(extra.split(';').filter(|s| !s.is_empty())) {
            let exists = Path::new(p).exists();
            println!("{:<6} {:<95} {:?}", if exists { "" } else { "(miss)" }, p, rules.check(Path::new(p), 0));
            println!("       anti-cheat files: {:?}", anti_cheat_marker(Path::new(p)));
        }
        let t = Instant::now();
        rules.lists_read = None;
        let _ = rules.check(Path::new(r"C:\Windows\System32\notepad.exe"), 0);
        println!("check with registry refresh: {:?}", t.elapsed());
    }
}
