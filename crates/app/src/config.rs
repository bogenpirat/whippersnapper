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
    /// Run elevated (via a scheduled task) so admin windows snap too.
    pub admin_mode: bool,
    pub log: bool,
}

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
            admin_mode: false,
            log: false,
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

    /// Clamps values to their valid ranges.
    pub fn normalized(mut self) -> Config {
        self.snap_distance = self.snap_distance.clamp(MIN_DISTANCE, MAX_DISTANCE);
        self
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_toml() {
        let c = Config { snap_distance: 20, bypass_key: BypassKey::Alt, ..Config::default() };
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
    fn settings_from_older_versions_are_ignored() {
        let old = "snap_distance = 16\nexcluded_apps = [\"game.exe\"]\nstrict_mode = true\nallowed_apps = []\nnot_games = [\"chrome.exe\"]";
        let c: Config = toml::from_str(old).unwrap();
        assert_eq!(c, Config { snap_distance: 16, ..Config::default() });
    }

    #[test]
    fn shared_flags_reflect_toggles() {
        let c = Config { align_edges: false, log: true, ..Config::default() };
        let s = c.to_shared();
        assert!(s.has(flags::SCREEN_EDGES) && s.has(flags::DEBUG) && !s.has(flags::ALIGN));
        assert_eq!(s.bypass_vk, 0x11);
    }
}
