//! Preferences, saved as `prefs.json` in the config folder.

use azo_ui::view::CompareMode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// `en`, `de` or `es`; a change applies on the next start.
    pub language: String,
    pub compare: CompareMode,
    pub show_loupe: bool,
    pub last_folder: Option<PathBuf>,
    /// Delete local adjustments without asking.
    pub skip_local_delete_confirm: bool,
    /// Closing the window keeps Dynamazo in the notification area (Ctrl+Alt+D answers at once).
    pub keep_in_tray: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            language: "en".into(),
            compare: CompareMode::Single,
            show_loupe: true,
            last_folder: None,
            skip_local_delete_confirm: false,
            keep_in_tray: false,
        }
    }
}

pub fn config_dir() -> PathBuf {
    match directories::ProjectDirs::from("org", "dynamazo", "Dynamazo") {
        Some(d) => d.config_dir().to_path_buf(),
        None => std::env::temp_dir().join("Dynamazo"),
    }
}

impl Prefs {
    pub fn path() -> PathBuf {
        config_dir().join("prefs.json")
    }

    /// A missing or damaged file gives the defaults.
    pub fn load_from(p: &Path) -> Self {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, p: &Path) -> anyhow::Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, p)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_survive_saving_and_damage() {
        let dir = std::env::temp_dir().join(format!("dynamazo-prefs-{}", std::process::id()));
        let p = dir.join("prefs.json");
        let mine = Prefs {
            language: "de".into(),
            compare: CompareMode::Split,
            show_loupe: false,
            last_folder: Some("C:/photos".into()),
            skip_local_delete_confirm: true,
            keep_in_tray: true,
        };
        mine.save_to(&p).unwrap();
        assert_eq!(Prefs::load_from(&p), mine);
        std::fs::write(&p, "{ not json").unwrap();
        assert_eq!(Prefs::load_from(&p), Prefs::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
