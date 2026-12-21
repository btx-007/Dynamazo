//! The user's preset library (BUILD_PLAN §7): own and imported presets, favourites, recently used presets and
//! Last Edits. Saved as `library.json` next to `prefs.json`. Works like the sister apps' libraries, without
//! personal categories.
//!
//! Preset keys: `b:07` (built-in, by number) and `u:<id>` (own or imported).
//! Category keys: `all`, `fav`, `recent`, the built-in category keys, `mine`, `imported`.

use anyhow::{bail, Context, Result};
use dynamazo_core::presets::{PresetFile, CATEGORIES, PRESETS};
use dynamazo_core::Develop;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_LAST_EDITS: usize = 15;
pub const MAX_RECENT: usize = 20;
/// File extension of exported presets.
pub const EXT: &str = "dynpreset";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserPreset {
    pub file: PresetFile,
    /// Came from Import: listed under "Imported" and not updated by Save.
    pub imported: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LastEdit {
    /// Picture the settings were used on.
    pub picture: String,
    /// Seconds since 1970 (UTC).
    pub when: u64,
    pub settings: Develop,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub presets: Vec<UserPreset>,
    pub favorites: Vec<String>,
    /// Most recent first.
    pub recent: Vec<String>,
    /// Most recent first.
    pub last_edits: Vec<LastEdit>,
    next_id: u64,
}

/// What a name typed in the Save Preset dialog means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameStatus {
    Empty,
    New,
    /// An own preset has this name: saving updates it.
    UpdatesExisting,
    /// A built-in preset has this name: it can't be saved.
    Builtin,
}

/// Category keys in display order.
pub fn category_keys() -> Vec<&'static str> {
    let mut v = vec!["all", "fav", "recent"];
    v.extend(CATEGORIES);
    v.extend(["mine", "imported"]);
    v
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The settings without the picture's own local adjustments: what presets and Last Edits keep.
pub fn look(s: &Develop) -> Develop {
    Develop {
        local: Default::default(),
        ..s.clone()
    }
}

impl Library {
    pub fn path() -> PathBuf {
        crate::prefs::config_dir().join("library.json")
    }

    /// A missing or damaged file gives an empty library.
    pub fn load_from(p: &Path) -> Self {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, p: &Path) -> Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Through a temporary file, so a crash can't leave half a library.
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, p)?;
        Ok(())
    }

    fn new_id(&mut self) -> String {
        self.next_id += 1;
        format!("u-{:x}-{:x}", now(), self.next_id)
    }

    pub fn user(&self, id: &str) -> Option<&UserPreset> {
        self.presets.iter().find(|p| p.file.id == id)
    }

    /// Display name and settings of preset `key`.
    pub fn resolve(&self, key: &str) -> Option<(String, Develop)> {
        if let Some(n) = key.strip_prefix("b:") {
            let n: u8 = n.parse().ok()?;
            let p = PRESETS.iter().find(|p| p.number == n)?;
            Some((p.label(), p.settings()))
        } else {
            let p = self.user(key.strip_prefix("u:")?)?;
            Some((p.file.name.clone(), p.file.settings()))
        }
    }

    /// Preset keys of a category, in display order.
    pub fn members(&self, cat: &str) -> Vec<String> {
        let builtin = |f: &dyn Fn(&str) -> bool| -> Vec<String> {
            PRESETS
                .iter()
                .filter(|p| f(p.category))
                .map(|p| format!("b:{:02}", p.number))
                .collect()
        };
        let own = |imported: bool| -> Vec<String> {
            self.presets
                .iter()
                .filter(|p| p.imported == imported)
                .map(|p| format!("u:{}", p.file.id))
                .collect()
        };
        let known = |v: &Vec<String>| -> Vec<String> {
            v.iter()
                .filter(|k| self.resolve(k).is_some())
                .cloned()
                .collect()
        };
        match cat {
            "all" => {
                let mut v = builtin(&|_| true);
                v.extend(own(false));
                v.extend(own(true));
                v
            }
            "fav" => known(&self.favorites),
            "recent" => known(&self.recent),
            "mine" => own(false),
            "imported" => own(true),
            c => builtin(&|p| p == c),
        }
    }

    pub fn name_status(&self, name: &str) -> NameStatus {
        let n = name.trim();
        if n.is_empty() {
            NameStatus::Empty
        } else if PRESETS
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(n) || p.label().eq_ignore_ascii_case(n))
        {
            NameStatus::Builtin
        } else if self
            .presets
            .iter()
            .any(|p| !p.imported && p.file.name.eq_ignore_ascii_case(n))
        {
            NameStatus::UpdatesExisting
        } else {
            NameStatus::New
        }
    }

    /// Save Preset: a new own preset, or the own preset of that name updated. Returns its key.
    pub fn save_preset(&mut self, name: &str, s: &Develop) -> Result<String> {
        let n = name.trim();
        match self.name_status(n) {
            NameStatus::Empty => bail!("empty name"),
            NameStatus::Builtin => bail!("built-in presets can't be changed"),
            NameStatus::UpdatesExisting => {
                let p = self
                    .presets
                    .iter_mut()
                    .find(|p| !p.imported && p.file.name.eq_ignore_ascii_case(n))
                    .expect("checked above");
                p.file.settings = look(s);
                Ok(format!("u:{}", p.file.id))
            }
            NameStatus::New => {
                let id = self.new_id();
                self.presets.push(UserPreset {
                    file: PresetFile::new(id.clone(), n.to_string(), look(s)),
                    imported: false,
                });
                Ok(format!("u:{id}"))
            }
        }
    }

    /// Overwrites an own preset with the current settings.
    pub fn update(&mut self, key: &str, s: &Develop) -> bool {
        let id = key.strip_prefix("u:").unwrap_or(key);
        match self.presets.iter_mut().find(|p| p.file.id == id) {
            Some(p) if !p.imported => {
                p.file.settings = look(s);
                true
            }
            _ => false,
        }
    }

    pub fn rename(&mut self, key: &str, name: &str) -> Result<()> {
        let n = name.trim();
        if n.is_empty() {
            bail!("empty name");
        }
        if self.name_status(n) == NameStatus::Builtin {
            bail!("built-in presets can't be changed");
        }
        let id = key.strip_prefix("u:").unwrap_or(key);
        let p = self
            .presets
            .iter_mut()
            .find(|p| p.file.id == id)
            .context("unknown preset")?;
        p.file.name = n.to_string();
        Ok(())
    }

    pub fn delete(&mut self, key: &str) {
        let id = key.strip_prefix("u:").unwrap_or(key);
        self.presets.retain(|p| p.file.id != id);
        self.favorites.retain(|k| k != key);
        self.recent.retain(|k| k != key);
    }

    pub fn is_favorite(&self, key: &str) -> bool {
        self.favorites.iter().any(|k| k == key)
    }

    pub fn toggle_favorite(&mut self, key: &str) {
        if let Some(i) = self.favorites.iter().position(|k| k == key) {
            self.favorites.remove(i);
        } else {
            self.favorites.push(key.to_string());
        }
    }

    pub fn mark_used(&mut self, key: &str) {
        self.recent.retain(|k| k != key);
        self.recent.insert(0, key.to_string());
        self.recent.truncate(MAX_RECENT);
    }

    /// Writes an own or imported preset as a preset file.
    pub fn export(&self, key: &str, path: &Path) -> Result<()> {
        let id = key.strip_prefix("u:").unwrap_or(key);
        let p = self.user(id).context("unknown preset")?;
        std::fs::write(path, serde_json::to_string_pretty(&p.file)?)
            .with_context(|| format!("cannot write {}", path.display()))
    }

    /// Writes every own preset into a folder; returns how many.
    pub fn export_all(&self, dir: &Path) -> Result<usize> {
        let mut n = 0;
        for p in self.presets.iter().filter(|p| !p.imported) {
            let path = unique_path(dir, &safe_file_name(&p.file.name), EXT);
            self.export(&p.file.id, &path)?;
            n += 1;
        }
        Ok(n)
    }

    /// Reads preset files into "Imported". Returns how many worked and one message per file that did not.
    pub fn import(&mut self, paths: &[PathBuf]) -> (usize, Vec<String>) {
        let mut ok = 0;
        let mut errors = Vec::new();
        for path in paths {
            let read = std::fs::read_to_string(path)
                .map_err(anyhow::Error::from)
                .and_then(|s| Ok(serde_json::from_str::<PresetFile>(&s)?));
            match read {
                Ok(mut f) if f.is_supported() => {
                    f.id = self.new_id();
                    f.settings = f.settings();
                    self.presets.push(UserPreset {
                        file: f,
                        imported: true,
                    });
                    ok += 1;
                }
                Ok(_) => errors.push(format!("{}: not a Dynamazo preset", path.display())),
                Err(e) => errors.push(format!("{}: {e:#}", path.display())),
            }
        }
        (ok, errors)
    }

    /// Remembers the settings of an exported picture.
    pub fn record_last_edit(&mut self, picture: &str, s: &Develop) {
        let s = &look(s);
        self.last_edits.retain(|e| e.settings != *s);
        self.last_edits.insert(
            0,
            LastEdit {
                picture: picture.to_string(),
                when: now(),
                settings: s.clone(),
            },
        );
        self.last_edits.truncate(MAX_LAST_EDITS);
    }

    pub fn remove_last_edit(&mut self, i: usize) {
        if i < self.last_edits.len() {
            self.last_edits.remove(i);
        }
    }
}

/// "2026-12-21" for seconds since 1970 (UTC; the day is all the list needs).
pub fn date(secs: u64) -> String {
    // Days to a calendar date (the usual civil-calendar conversion).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// A file name made from a preset name.
pub fn safe_file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() {
        "preset".into()
    } else {
        s
    }
}

/// `dir/stem.ext`, or `dir/stem_2.ext` … if that exists.
pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| dir.join(format!("{stem}_{n}.{ext}")))
        .find(|p| !p.exists())
        .expect("unbounded")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dynamazo-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn edited(v: f32) -> Develop {
        Develop {
            shadows: v,
            ..Develop::default()
        }
    }

    #[test]
    fn categories_list_the_right_presets() {
        let lib = Library::default();
        assert_eq!(lib.members("all").len(), 32);
        assert_eq!(lib.members("landscape").len(), 7);
        assert_eq!(lib.members("natural")[0], "b:01");
        assert_eq!(lib.resolve("b:01").unwrap().0, "01 Balanced");
        assert!(lib.members("mine").is_empty());
        let keys = category_keys();
        assert_eq!(keys.len(), 11);
    }

    #[test]
    fn saving_names_favourites_and_deleting() {
        let mut lib = Library::default();
        assert_eq!(lib.name_status(" "), NameStatus::Empty);
        assert_eq!(lib.name_status("golden hour"), NameStatus::Builtin);
        assert!(lib.save_preset("Balanced", &edited(1.0)).is_err());
        let k = lib.save_preset("Mine", &edited(10.0)).unwrap();
        assert_eq!(lib.name_status("mine"), NameStatus::UpdatesExisting);
        assert_eq!(lib.save_preset("MINE", &edited(20.0)).unwrap(), k);
        assert_eq!(lib.resolve(&k).unwrap().1.shadows, 20.0);
        assert!(lib.update(&k, &edited(30.0)));
        lib.toggle_favorite(&k);
        lib.toggle_favorite("b:05");
        lib.mark_used(&k);
        assert_eq!(lib.members("fav"), vec![k.clone(), "b:05".into()]);
        assert_eq!(lib.members("all").len(), 33);
        lib.rename(&k, "Other").unwrap();
        assert_eq!(lib.resolve(&k).unwrap().0, "Other");
        lib.delete(&k);
        assert!(lib.members("mine").is_empty());
        assert_eq!(lib.members("fav"), vec!["b:05".to_string()]);
        assert!(lib.members("recent").is_empty());
    }

    #[test]
    fn export_and_import_give_the_same_settings() {
        let dir = temp_dir("presets");
        let mut lib = Library::default();
        let mut s = edited(40.0);
        s.apply_text("grad_upper=-30, vignette=-20, curve=0:0 0.5:0.6 1:1")
            .unwrap();
        lib.save_preset("Look/1", &s).unwrap();
        assert_eq!(lib.export_all(&dir).unwrap(), 1);
        let file = dir.join(format!("Look_1.{EXT}"));
        assert!(file.exists());
        std::fs::write(dir.join("bad.dynpreset"), "{}").unwrap();
        let mut other = Library::default();
        let (n, errors) = other.import(&[file, dir.join("bad.dynpreset")]);
        assert_eq!((n, errors.len()), (1, 1));
        let key = &other.members("imported")[0];
        assert_eq!(other.resolve(key).unwrap().1, s);
        // Imported presets are not updated by Save.
        assert!(!other.update(key, &edited(0.0)));
    }

    #[test]
    fn last_edits_are_capped_and_kept_once() {
        let mut lib = Library::default();
        for i in 0..20 {
            lib.record_last_edit("a.tif", &edited(i as f32));
        }
        lib.record_last_edit("b.tif", &edited(19.0));
        assert_eq!(lib.last_edits.len(), MAX_LAST_EDITS);
        assert_eq!(lib.last_edits[0].picture, "b.tif");
        lib.remove_last_edit(0);
        assert_eq!(lib.last_edits[0].settings.shadows, 18.0);
    }

    #[test]
    fn the_library_file_round_trip_and_dates() {
        let dir = temp_dir("library");
        let mut lib = Library::default();
        lib.save_preset("A", &edited(5.0)).unwrap();
        lib.toggle_favorite("b:02");
        let p = dir.join("library.json");
        lib.save_to(&p).unwrap();
        assert_eq!(Library::load_from(&p), lib);
        assert_eq!(
            Library::load_from(&dir.join("none.json")),
            Library::default()
        );
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_798_243_200), "2026-12-26");
    }
}
