//! Player prefs (Unity's PlayerPrefs): small values a game keeps between
//! runs (the volume, the last level, rebound controls) as a RON map in one
//! file. A built game keeps it in the user's data folder
//! ([`user_prefs_path`]); the editor in `<project>/.editor/player_prefs.ron`,
//! apart from the builds' (as Unity does). Written by [`PlayerPrefs::save`]
//! (scripts' `prefs_save()`), and when the app exits with unsaved changes
//! (Unity saves on quit).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// A stored value (Unity's int, float and string, plus true / false).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum PrefValue {
    Int(i64),
    Float(f64),
    Text(String),
    Bool(bool),
}

#[derive(Resource, Debug, Default)]
pub struct PlayerPrefs {
    /// The file; `None` keeps them in memory only (tests, a game without a
    /// user folder).
    path: Option<PathBuf>,
    values: BTreeMap<String, PrefValue>,
    /// Set or deleted something since the last save.
    unsaved: bool,
}

impl PlayerPrefs {
    /// The prefs stored at `path` (none yet when the file doesn't exist; an
    /// unreadable file is reported and starts empty).
    pub fn load(path: PathBuf) -> Self {
        let values = match std::fs::read_to_string(&path) {
            Ok(text) => ron::from_str(&text).unwrap_or_else(|e| {
                warn!("player prefs {}: {e}; starting empty", path.display());
                BTreeMap::new()
            }),
            Err(_) => BTreeMap::new(),
        };
        Self { path: Some(path), values, unsaved: false }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn get(&self, key: &str) -> Option<&PrefValue> {
        self.values.get(key)
    }

    pub fn has(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    pub fn set(&mut self, key: &str, value: PrefValue) {
        if self.values.get(key) != Some(&value) {
            self.values.insert(key.to_string(), value);
            self.unsaved = true;
        }
    }

    pub fn delete(&mut self, key: &str) {
        if self.values.remove(key).is_some() {
            self.unsaved = true;
        }
    }

    pub fn delete_all(&mut self) {
        if !self.values.is_empty() {
            self.values.clear();
            self.unsaved = true;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &PrefValue)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn unsaved(&self) -> bool {
        self.unsaved
    }

    /// Write the file (its folder is made when missing).
    pub fn save(&mut self) -> Result<(), String> {
        let Some(path) = &self.path else {
            self.unsaved = false;
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = ron::ser::to_string_pretty(&self.values, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        self.unsaved = false;
        Ok(())
    }
}

/// Where a built game keeps its prefs: the user's data folder, then the
/// project's name (Windows `%APPDATA%\<name>`, macOS `~/Library/Application
/// Support/<name>`, Linux `$XDG_DATA_HOME/<name>` or `~/.local/share/<name>`).
pub fn user_prefs_path(project_name: &str) -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    }?;
    let folder: String =
        project_name.trim().chars().map(|c| if c.is_alphanumeric() || " _-.".contains(c) { c } else { '_' }).collect();
    let folder = if folder.trim().is_empty() { "BevyGame".to_string() } else { folder.trim().to_string() };
    Some(base.join(folder).join("player_prefs.ron"))
}

/// `Last`: the app is closing (an `AppExit` this frame); keep what wasn't saved.
pub fn save_on_exit(mut exits: MessageReader<AppExit>, prefs: Option<ResMut<PlayerPrefs>>) {
    if exits.read().next().is_none() {
        return;
    }
    if let Some(mut prefs) = prefs
        && prefs.unsaved()
        && let Err(e) = prefs.save()
    {
        error!("player prefs: {e}");
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<PlayerPrefs>().add_systems(Last, save_on_exit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip_through_the_file() {
        let dir = std::env::temp_dir().join(format!("prefs_test_{}", std::process::id()));
        let path = dir.join("player_prefs.ron");
        let mut p = PlayerPrefs::load(path.clone());
        assert!(!p.has("volume"));
        p.set("volume", PrefValue::Float(0.5));
        p.set("level", PrefValue::Int(3));
        p.set("name", PrefValue::Text("Ann".into()));
        assert!(p.unsaved());
        p.save().unwrap();
        assert!(!p.unsaved());
        p.set("level", PrefValue::Int(3));
        assert!(!p.unsaved(), "setting the same value changes nothing");
        let q = PlayerPrefs::load(path.clone());
        assert_eq!(q.get("volume"), Some(&PrefValue::Float(0.5)));
        assert_eq!(q.get("name"), Some(&PrefValue::Text("Ann".into())));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
        assert!(user_prefs_path("My Game: 2").is_none_or(|p| p.ends_with("My Game_ 2/player_prefs.ron")));
    }
}
