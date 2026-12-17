//! User configuration, stored as TOML in `%APPDATA%\Whippersnapper\config.toml`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shared::flags;

pub const MIN_DISTANCE: u32 = 1;
pub const MAX_DISTANCE: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BypassKey {
    None,
    Shift,
    #[default]
    Ctrl,
    Alt,
}

impl BypassKey {
    pub const ALL: [BypassKey; 4] = [BypassKey::None, BypassKey::Shift, BypassKey::Ctrl, BypassKey::Alt];

    pub fn label(self) -> &'static str {
        match self {
            BypassKey::None => "(none)",
            BypassKey::Shift => "Shift",
            BypassKey::Ctrl => "Ctrl",
            BypassKey::Alt => "Alt",
        }
    }

    /// Virtual-key code (generic, matches either left or right key).
    pub fn vk(self) -> u32 {
        match self {
            BypassKey::None => 0,
            BypassKey::Shift => 0x10,
            BypassKey::Ctrl => 0x11,
            BypassKey::Alt => 0x12,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    /// Snap distance in pixels at 100% scaling; scaled per monitor DPI.
    pub snap_distance: u32,
    pub screen_edges: bool,
    pub window_edges: bool,
    pub corners: bool,
    pub align_edges: bool,
    pub snap_on_resize: bool,
    pub ignore_hidden_edges: bool,
    pub bypass_key: BypassKey,
    /// Executable names (e.g. `game.exe`) that never get the hook DLL.
    pub excluded_apps: Vec<String>,
    /// Run elevated (via a scheduled task) so admin windows snap too.
    pub admin_mode: bool,
    pub log: bool,
    /// Strict mode: only programs on `allowed_apps` ever get the hook DLL.
    pub strict_mode: bool,
    /// Executable names allowed in strict mode.
    pub allowed_apps: Vec<String>,
    /// Executable names that are not games: when one goes fullscreen it is
    /// left alone only until it exits instead of being remembered for good.
    pub not_games: Vec<String>,
}

/// Programs that often go fullscreen without being games.
pub const DEFAULT_NOT_GAMES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "vlc.exe",
    "mpv.exe",
    "mpc-hc64.exe",
    "mpc-be64.exe",
    "potplayermini64.exe",
    "microsoft.media.player.exe",
    "photos.exe",
    "powerpnt.exe",
    "soffice.bin",
    "soffice.exe",
    "acrobat.exe",
    "acrord32.exe",
    "sumatrapdf.exe",
    "windowsterminal.exe",
    "code.exe",
    "mstsc.exe",
    "vncviewer.exe",
    "explorer.exe",
];

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            snap_distance: 12,
            screen_edges: true,
            window_edges: true,
            corners: true,
            align_edges: true,
            snap_on_resize: true,
            ignore_hidden_edges: true,
            bypass_key: BypassKey::Ctrl,
            excluded_apps: Vec::new(),
            admin_mode: false,
            log: false,
            strict_mode: false,
            allowed_apps: Vec::new(),
            not_games: DEFAULT_NOT_GAMES.iter().map(|s| s.to_string()).collect(),
        }
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join("Whippersnapper").join("config.toml")
    }

    /// Loads the config; a missing or unreadable file yields defaults.
    pub fn load(path: &Path) -> (Config, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match toml::from_str::<Config>(&text) {
                Ok(c) => (c.normalized(), None),
                Err(e) => (Config::default(), Some(format!("config error in {}: {e}", path.display()))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
            Err(e) => (Config::default(), Some(format!("cannot read {}: {e}", path.display()))),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    /// Clamps values and normalizes the program lists.
    pub fn normalized(mut self) -> Config {
        self.snap_distance = self.snap_distance.clamp(MIN_DISTANCE, MAX_DISTANCE);
        for list in [&mut self.excluded_apps, &mut self.allowed_apps, &mut self.not_games] {
            *list = normalize_names(list);
        }
        self
    }

    pub fn is_excluded(&self, image_name: &str) -> bool {
        contains_name(&self.excluded_apps, image_name)
    }

    pub fn is_allowed(&self, image_name: &str) -> bool {
        contains_name(&self.allowed_apps, image_name)
    }

    pub fn is_not_game(&self, image_name: &str) -> bool {
        contains_name(&self.not_games, image_name)
    }

    /// The part of the config the hook DLL needs.
    pub fn to_shared(&self) -> shared::Config {
        let mut f = 0;
        for (on, bit) in [
            (self.screen_edges, flags::SCREEN_EDGES),
            (self.window_edges, flags::WINDOW_EDGES),
            (self.corners, flags::CORNERS),
            (self.align_edges, flags::ALIGN),
            (self.snap_on_resize, flags::RESIZE),
            (self.log, flags::DEBUG),
        ] {
            if on {
                f |= bit;
            }
        }
        shared::Config {
            enabled: self.enabled as u32,
            distance: self.snap_distance,
            flags: f,
            bypass_vk: self.bypass_key.vk(),
            _reserved: [0; 4],
        }
    }
}

/// Lower-cased, trimmed, sorted, without blanks or duplicates.
fn normalize_names(list: &[String]) -> Vec<String> {
    let mut v: Vec<String> = list.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect();
    v.sort();
    v.dedup();
    v
}

fn contains_name(list: &[String], image_name: &str) -> bool {
    let name = image_name.to_lowercase();
    list.iter().any(|e| *e == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_toml() {
        let c = Config { snap_distance: 20, excluded_apps: vec!["game.exe".into()], ..Config::default() };
        let text = toml::to_string_pretty(&c).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), c);
    }

    #[test]
    fn missing_keys_take_defaults_and_values_are_clamped() {
        let c: Config = toml::from_str("snap_distance = 500\nbypass_key = \"shift\"").unwrap();
        let c = c.normalized();
        assert_eq!(c.snap_distance, MAX_DISTANCE);
        assert_eq!(c.bypass_key, BypassKey::Shift);
        assert!(c.screen_edges);
    }

    #[test]
    fn exclusions_are_case_insensitive() {
        let c = Config { excluded_apps: vec!["  Game.EXE ".into(), "".into()], ..Config::default() }.normalized();
        assert_eq!(c.excluded_apps, vec!["game.exe".to_string()]);
        assert!(c.is_excluded("GAME.exe"));
        assert!(!c.is_excluded("notepad.exe"));
    }

    #[test]
    fn protection_lists_default_and_normalize() {
        let c: Config = toml::from_str("strict_mode = true\nallowed_apps = [\" Notepad.EXE\"]").unwrap();
        let c = c.normalized();
        assert!(c.strict_mode && c.is_allowed("notepad.exe") && !c.is_allowed("game.exe"));
        assert!(c.is_not_game("Chrome.exe"), "browsers are not games by default");
        assert!(!c.is_not_game("valorant.exe"));
    }

    #[test]
    fn shared_flags_reflect_toggles() {
        let c = Config { align_edges: false, log: true, ..Config::default() };
        let s = c.to_shared();
        assert!(s.has(flags::SCREEN_EDGES) && s.has(flags::DEBUG) && !s.has(flags::ALIGN));
        assert_eq!(s.bypass_vk, 0x11);
    }
}
