//! What the window keeps between two sessions, in a folder of its own:
//!
//! * `<tool>.md` / `prad-rti-gen.toml` - the settings of each tab, written
//!   in the tool's own format. It is also the configuration file a run
//!   gives the tool (`--config`), so the settings of the last run are
//!   always there to look at.
//! * `rds-pct-gui.toml` - the inputs, output folder and options of each tab,
//!   the tab on screen, the appearance.
//!
//! The folder: `%LOCALAPPDATA%\RDS.pCT-package` (not the installation
//! folder, `%LOCALAPPDATA%\Programs\…`, which an update replaces),
//! `~/.config/rust-dicom-station-pct-package` (`$XDG_CONFIG_HOME`; in the
//! snap the snap's own), `~/Library/Application Support/RDS.pCT-package`.

use crate::tools::Files;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn dir() -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    #[cfg(windows)]
    if let Some(d) = var("LOCALAPPDATA") {
        return PathBuf::from(d).join("RDS.pCT-package");
    }
    #[cfg(target_os = "macos")]
    if let Some(h) = var("HOME") {
        return PathBuf::from(h).join("Library/Application Support/RDS.pCT-package");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(d) = var("XDG_CONFIG_HOME") {
            return PathBuf::from(d).join("rust-dicom-station-pct-package");
        }
        if let Some(h) = var("HOME") {
            return PathBuf::from(h).join(".config/rust-dicom-station-pct-package");
        }
    }
    std::env::temp_dir().join("rust-dicom-station-pct-package")
}

const SESSION_FILE: &str = "rds-pct-gui.toml";

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Session {
    /// The tab on screen, by tool name.
    pub tab: String,
    /// `dark`, `light` or `system`.
    pub theme: String,
    pub tools: BTreeMap<String, ToolSession>,
}

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ToolSession {
    pub files: Files,
    /// The settings file last loaded or saved, to start the next dialog in
    /// its folder and to name it on the tab.
    pub source: Option<PathBuf>,
}

impl Session {
    /// The last session; a fresh one when there is none. A file that cannot
    /// be read is said, not fatal.
    pub fn load(dir: &Path) -> (Session, Option<String>) {
        let path = dir.join(SESSION_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return (Session::default(), None);
            }
            Err(e) => return (Session::default(), Some(format!("{}: {e}", path.display()))),
        };
        match toml::from_str(&text) {
            Ok(s) => (s, None),
            Err(e) => (
                Session::default(),
                Some(format!("{}: {e}; starting afresh", path.display())),
            ),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        write(&dir.join(SESSION_FILE), &text)
    }
}

/// Write a file of the window's folder, making the folder first.
pub fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn theme_name(t: eframe::egui::ThemePreference) -> &'static str {
    match t {
        eframe::egui::ThemePreference::Dark => "dark",
        eframe::egui::ThemePreference::Light => "light",
        eframe::egui::ThemePreference::System => "system",
    }
}

/// Dark unless the session says otherwise, as Rust DICOM Station.
pub fn theme_of(name: &str) -> eframe::egui::ThemePreference {
    match name {
        "light" => eframe::egui::ThemePreference::Light,
        "system" => eframe::egui::ThemePreference::System,
        _ => eframe::egui::ThemePreference::Dark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_saved_and_read_back() {
        let dir = std::env::temp_dir().join(format!("rds-pct-gui-session-{}", std::process::id()));
        let mut s = Session {
            tab: "pct-recon".into(),
            theme: "light".into(),
            ..Session::default()
        };
        let mut files = Files {
            inputs: vec![PathBuf::from("/data/scan.root")],
            out_dir: "/out".into(),
            ..Files::default()
        };
        files.switches.insert("--force".into(), true);
        s.tools.insert(
            "pct-recon".into(),
            ToolSession {
                files,
                source: Some("/cfg/pct-recon.md".into()),
            },
        );
        s.save(&dir).unwrap();
        let (back, note) = Session::load(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(note, None);
        assert_eq!(back, s);
    }

    #[test]
    fn no_session_file_is_a_fresh_start_and_a_broken_one_is_said() {
        let dir = std::env::temp_dir().join(format!("rds-pct-gui-broken-{}", std::process::id()));
        assert_eq!(Session::load(&dir), (Session::default(), None));
        write(&dir.join(SESSION_FILE), "tab = [").unwrap();
        let (s, note) = Session::load(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(s, Session::default());
        assert!(note.unwrap().contains("starting afresh"));
    }
}
