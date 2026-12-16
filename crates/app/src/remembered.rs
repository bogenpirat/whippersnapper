//! Programs that were seen fullscreen (exclusive or borderless), remembered
//! across restarts so a game that is later started in a window is still
//! never touched.
//!
//! Stored as plain text, one executable path per line, next to the config.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::games::{file_name, normalize};

const HEADER: &str = "# Programs Whippersnapper saw fullscreen; it never hooks them.\n\
                      # One path per line. Remove a line (or use Settings > Forget) to allow a program again.\n";

pub struct RememberedGames {
    file: PathBuf,
    paths: BTreeSet<String>,
}

impl RememberedGames {
    /// The list stored beside `config_path`.
    pub fn beside(config_path: &Path) -> RememberedGames {
        let file = config_path.with_file_name("remembered-fullscreen.txt");
        let paths = std::fs::read_to_string(&file)
            .map(|text| parse(&text))
            .unwrap_or_default();
        RememberedGames { file, paths }
    }

    /// True if `exe` (or a program with the same file name) is remembered.
    /// Matching the name as well keeps a game protected after an update
    /// moves it to a new folder.
    pub fn contains(&self, exe: &Path) -> bool {
        let path = normalize(&exe.to_string_lossy());
        let name = file_name(&path);
        self.paths.contains(&path) || self.paths.iter().any(|p| file_name(p) == name)
    }

    /// Adds `exe`; returns true if it was new. Saves immediately.
    pub fn add(&mut self, exe: &Path) -> std::io::Result<bool> {
        let added = self.paths.insert(normalize(&exe.to_string_lossy()));
        if added {
            self.save()?;
        }
        Ok(added)
    }

    /// Removes the given (normalized) paths. Saves immediately.
    pub fn remove(&mut self, paths: &[String]) -> std::io::Result<()> {
        let before = self.paths.len();
        for p in paths {
            self.paths.remove(&normalize(p));
        }
        if self.paths.len() != before { self.save() } else { Ok(()) }
    }

    pub fn list(&self) -> Vec<String> {
        self.paths.iter().cloned().collect()
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut text = String::from(HEADER);
        for p in &self.paths {
            text.push_str(p);
            text.push('\n');
        }
        let tmp = self.file.with_extension("txt.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &self.file)
    }
}

fn parse(text: &str) -> BTreeSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(normalize)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_matches_by_path_or_name() {
        let dir = std::env::temp_dir().join(format!("wsnap-remembered-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = dir.join("config.toml");

        let mut r = RememberedGames::beside(&config);
        assert!(r.add(Path::new(r"C:\Games\Foo\v1\Foo.exe")).unwrap());
        assert!(!r.add(Path::new(r"c:/games/foo/v1/foo.exe")).unwrap());

        let r = RememberedGames::beside(&config);
        assert!(r.contains(Path::new(r"C:\Games\Foo\v1\Foo.exe")));
        assert!(r.contains(Path::new(r"C:\Games\Foo\v2\FOO.exe")), "same name after an update");
        assert!(!r.contains(Path::new(r"C:\Games\Foo\v1\Launcher.exe")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_forgets_and_comments_are_ignored() {
        let dir = std::env::temp_dir().join(format!("wsnap-remembered-rm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("remembered-fullscreen.txt"), "# note\nC:\\A\\a.exe\n\nC:\\B\\b.exe\n").unwrap();
        let mut r = RememberedGames::beside(&dir.join("config.toml"));
        assert_eq!(r.list(), vec![r"c:\a\a.exe".to_string(), r"c:\b\b.exe".to_string()]);
        r.remove(&[r"C:\A\a.exe".into()]).unwrap();
        let r = RememberedGames::beside(&dir.join("config.toml"));
        assert_eq!(r.list(), vec![r"c:\b\b.exe".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
