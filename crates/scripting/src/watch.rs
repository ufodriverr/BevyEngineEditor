//! Script hot reload from the OS's change reports. The editor turns it on
//! ([`crate::ScriptingPlugin::hot_reload`]); a built game reads each script
//! once. A changed `.rhai` file's compiled AST (or compile error) and its
//! declared parameters are forgotten, so the next use reads it again. No
//! timer looks at the files.

use std::path::Path;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use bevy::prelude::*;
use notify_debouncer_full::notify::{self, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, NoCache, new_debouncer_opt};

/// The watch on the assets folder and the script paths it reported
/// (relative to the folder, `/`-separated, as `Script.path` names them).
#[derive(Resource)]
pub(crate) struct ScriptFileWatch {
    _debouncer: Mutex<Debouncer<RecommendedWatcher, NoCache>>,
    changes: Mutex<mpsc::Receiver<String>>,
}

/// The script path `changed` is, under `root`: `None` for anything but a
/// `.rhai` file there.
fn script_path(changed: &Path, root: &Path) -> Option<String> {
    if !changed.extension().is_some_and(|x| x.eq_ignore_ascii_case("rhai")) {
        return None;
    }
    let rel = changed.strip_prefix(root).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

/// Watch `assets_dir` (no file-id cache: it would walk the folder up front).
/// None (with a warning) when the OS refuses: then scripts load once.
pub(crate) fn start(assets_dir: &Path) -> Option<ScriptFileWatch> {
    let root = std::path::absolute(assets_dir).unwrap_or_else(|_| assets_dir.to_path_buf());
    let (tx, rx) = mpsc::channel();
    let filter_root = root.clone();
    let handler = move |result: DebounceEventResult| {
        let Ok(events) = result else { return };
        for path in events.iter().flat_map(|e| &e.paths) {
            if let Some(p) = script_path(path, &filter_root) {
                let _ = tx.send(p);
            }
        }
    };
    let fallback = "scripts load once (no hot reload)";
    let mut debouncer =
        match new_debouncer_opt::<_, RecommendedWatcher, NoCache>(Duration::from_millis(100), None, handler, NoCache::new(), notify::Config::default())
        {
            Ok(d) => d,
            Err(e) => {
                warn!("Could not watch the scripts ({e}): {fallback}");
                return None;
            }
        };
    if let Err(e) = debouncer.watch(&root, RecursiveMode::Recursive) {
        warn!("Could not watch {} ({e}): {fallback}", root.display());
        return None;
    }
    Some(ScriptFileWatch { _debouncer: Mutex::new(debouncer), changes: Mutex::new(rx) })
}

/// Update, before the scripts run: forget what the reported scripts were
/// (an empty channel costs nothing; the OS, not a timer, fills it).
pub(crate) fn apply_script_file_changes(world: &mut World) {
    let Some(watch) = world.get_resource::<ScriptFileWatch>() else { return };
    let mut changed: Vec<String> = watch.changes.lock().map(|rx| rx.try_iter().collect()).unwrap_or_default();
    if changed.is_empty() {
        return;
    }
    changed.sort();
    changed.dedup();
    world.resource_mut::<crate::ScriptHost>().forget(&changed);
    world.resource_mut::<crate::params::ParamCache>().forget(&changed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_scripts_under_the_root() {
        let root = Path::new("C:/p/assets");
        assert_eq!(script_path(Path::new("C:/p/assets/scripts/a.rhai"), root).as_deref(), Some("scripts/a.rhai"));
        assert_eq!(script_path(Path::new("C:/p/assets/scripts/a.RHAI"), root).as_deref(), Some("scripts/a.RHAI"));
        assert_eq!(script_path(Path::new("C:/p/assets/tex.png"), root), None);
        assert_eq!(script_path(Path::new("C:/elsewhere/a.rhai"), root), None);
    }
}
