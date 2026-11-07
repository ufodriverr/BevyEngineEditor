//! Project Settings (Unity's Edit ▸ Project Settings / Player Settings):
//! `project.ron` edited from the editor, the API, or by hand.
//!
//! [`apply`] is the one way settings change: it checks them, saves the file
//! and [`adopt`]s them, which updates what the running editor derived from
//! them (the Game view's resolution, the window title, the code index), so a
//! change shows at once. [`watch_project_file`] adopts a `project.ron` saved
//! in the Code tab or another program the same way.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bevy::prelude::*;
use editor_runtime::project::{GameResolution, PROJECT_FILE, ProjectConfig};
use serde_json::{Value, json};

use crate::state::{EditorMode, EditorState};

/// The `--source` folders given on the command line: indexed with the
/// project's own folder and `source_dirs` (kept to rebuild the list).
#[derive(Resource, Clone, Default)]
pub struct ExtraSourceRoots(pub Vec<PathBuf>);

/// What the code index covers in a project: its folder, the `--source`
/// folders and `project.ron`'s `source_dirs`.
pub fn index_roots(project_dir: &Path, extra: &[PathBuf], config: &ProjectConfig) -> Vec<PathBuf> {
    let mut roots = vec![project_dir.to_path_buf()];
    let extra = extra.iter().map(|d| editor_runtime::project::absolute(d));
    for p in extra.chain(editor_runtime::project::source_roots(project_dir, config)) {
        if !roots.contains(&p) {
            roots.push(p);
        }
    }
    roots
}

/// The open project's folder and settings.
pub fn current(world: &World) -> Result<(PathBuf, ProjectConfig), String> {
    match &world.resource::<EditorState>().mode {
        EditorMode::Standalone { project_dir, config } => Ok((project_dir.clone(), config.clone())),
        EditorMode::Attached => Err(crate::remote::require_project(world).unwrap_err()),
    }
}

/// Why `config` can't be saved (empty = it can).
pub fn check(project_dir: &Path, config: &ProjectConfig) -> Vec<String> {
    let mut problems = Vec::new();
    if config.name.trim().is_empty() {
        problems.push("the name is empty".to_string());
    }
    for (what, v) in [("window_width", config.window_width), ("window_height", config.window_height)] {
        if !(16..=16384).contains(&v) {
            problems.push(format!("{what} {v} is outside 16..16384"));
        }
    }
    let scene = editor_runtime::project::assets_dir(project_dir).join(&config.startup_scene);
    if config.startup_scene.trim().is_empty() || !scene.is_file() {
        problems.push(format!("startup_scene '{}' is not a file in assets/", config.startup_scene));
    }
    for d in &config.source_dirs {
        if !project_dir.join(d).is_dir() {
            problems.push(format!("source folder '{d}' does not exist"));
        }
    }
    problems
}

/// The settings that differ between `a` and `b` (by their project.ron names).
pub fn changed_fields(a: &ProjectConfig, b: &ProjectConfig) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut diff = |name, differs: bool| {
        if differs {
            out.push(name);
        }
    };
    diff("name", a.name != b.name);
    diff("startup_scene", a.startup_scene != b.startup_scene);
    diff("window_width", a.window_width != b.window_width);
    diff("window_height", a.window_height != b.window_height);
    diff("transparent_window", a.transparent_window != b.transparent_window);
    diff("source_dirs", a.source_dirs != b.source_dirs);
    out
}

/// What a change does beyond the file (for the API's answer and the dialog).
pub fn notes(changed: &[&str], config: &ProjectConfig) -> Vec<String> {
    let mut out = Vec::new();
    if changed.iter().any(|c| c.starts_with("window_")) {
        out.push(format!(
            "The Game view shows the game's window at {}x{} now; the built game opens at that size.",
            config.window_width, config.window_height
        ));
    }
    if changed.contains(&"transparent_window") {
        out.push("transparent_window applies to the built game (bevy-player) only: the editor's window never is.".into());
    }
    if changed.contains(&"startup_scene") {
        out.push(format!("The built game and the editor open {} on start.", config.startup_scene));
    }
    if changed.contains(&"source_dirs") {
        out.push("The code index is rebuilding with the new source folders.".into());
    }
    out
}

/// Tidy what a person or an LLM typed (trimmed, forward slashes, no empty
/// or repeated source folders).
fn normalized(mut config: ProjectConfig) -> ProjectConfig {
    config.name = config.name.trim().to_string();
    config.startup_scene = config.startup_scene.trim().replace('\\', "/");
    let mut dirs: Vec<String> = Vec::new();
    for d in config.source_dirs.iter().map(|d| d.trim().replace('\\', "/")) {
        if !d.is_empty() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    config.source_dirs = dirs;
    config
}

/// Save `config` as the project's settings and adopt it. Returns the
/// settings that changed (nothing is written when none did).
pub fn apply(world: &mut World, config: ProjectConfig) -> Result<Vec<&'static str>, String> {
    let (dir, old) = current(world)?;
    let config = normalized(config);
    let problems = check(&dir, &config);
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let changed = changed_fields(&old, &config);
    if !changed.is_empty() {
        editor_runtime::project::save_project(&dir, &config).map_err(|e| format!("could not save {PROJECT_FILE}: {e}"))?;
        adopt(world, config);
    }
    Ok(changed)
}

/// Make `config` the open project's settings in the running editor (the file
/// is already written): the Game view's resolution, the code index and the
/// window title (which follows `EditorState`) take it.
pub fn adopt(world: &mut World, config: ProjectConfig) {
    let Ok((dir, old)) = current(world) else { return };
    if (old.window_width, old.window_height) != (config.window_width, config.window_height) {
        world.insert_resource(GameResolution::from(&config));
    }
    if old.source_dirs != config.source_dirs
        && let Some(indexer) = world.get_resource::<crate::source_index::SourceIndexer>()
    {
        let extra = world.get_resource::<ExtraSourceRoots>().map(|e| e.0.clone()).unwrap_or_default();
        indexer.set_roots(index_roots(&dir, &extra, &config));
    }
    if let EditorMode::Standalone { config: c, .. } = &mut world.resource_mut::<EditorState>().mode {
        *c = config;
    }
}

/// EditorUpdate, about once a second: a `project.ron` changed on disk (saved
/// in the Code tab or another program) is adopted; what is wrong with it is
/// logged (it is still adopted: the file is the truth).
pub fn watch_project_file(world: &mut World, mut last: Local<(f64, Option<SystemTime>)>) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    if now - last.0 < 1.0 {
        return;
    }
    last.0 = now;
    let Ok((dir, config)) = current(world) else { return };
    let path = dir.join(PROJECT_FILE);
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let seen = last.1.replace(mtime.unwrap_or(SystemTime::UNIX_EPOCH));
    if seen.is_none() || seen == mtime || mtime.is_none() {
        return;
    }
    let loaded = editor_runtime::project::load_project(&dir);
    let changed = changed_fields(&config, &loaded);
    if changed.is_empty() {
        return;
    }
    for p in check(&dir, &loaded) {
        warn!("{PROJECT_FILE}: {p}");
    }
    info!("{PROJECT_FILE} changed on disk ({}): using it", changed.join(", "));
    adopt(world, loaded);
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

fn settings_json(config: &ProjectConfig) -> Value {
    serde_json::to_value(config).unwrap_or(Value::Null)
}

pub fn m_project_settings(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    let (dir, config) = current(world)?;
    let scenes: Vec<String> = crate::project_ops::list_scenes(world).into_iter().map(|(rel, _)| rel).collect();
    Ok(json!({
        "file": dir.join(PROJECT_FILE).display().to_string(),
        "settings": settings_json(&config),
        "scenes": scenes,
    }))
}

pub fn m_set_project_settings(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let (_, config) = current(world)?;
    let Some(Value::Object(patch)) = params else {
        return Err("pass the settings to change, e.g. {\"window_width\": 1920, \"window_height\": 1080}".into());
    };
    let mut merged = settings_json(&config);
    let fields = merged.as_object_mut().ok_or("settings are not an object")?;
    for (key, value) in patch {
        if !fields.contains_key(&key) {
            let known: Vec<&String> = fields.keys().collect();
            return Err(format!("unknown setting '{key}'; the settings are {known:?}"));
        }
        fields.insert(key, value);
    }
    let new: ProjectConfig = serde_json::from_value(merged).map_err(|e| format!("bad value: {e}"))?;
    let changed = apply(world, new)?;
    let (_, now) = current(world)?;
    Ok(json!({ "changed": changed, "settings": settings_json(&now), "notes": notes(&changed, &now) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh project folder per test (rewritten each run, never deleted).
    fn project(test: &str) -> (PathBuf, ProjectConfig) {
        let dir = std::env::temp_dir().join(format!("bevy_editor_project_settings_{test}"));
        std::fs::create_dir_all(dir.join("assets/scenes")).unwrap();
        std::fs::write(dir.join("assets/scenes/main.scn.ron"), "()").unwrap();
        let config = ProjectConfig { name: "Test".into(), ..default() };
        editor_runtime::project::save_project(&dir, &config).unwrap();
        (dir, config)
    }

    #[test]
    fn check_names_each_problem() {
        let (dir, config) = project("check");
        assert!(check(&dir, &config).is_empty(), "{:?}", check(&dir, &config));
        let bad = ProjectConfig {
            name: " ".into(),
            startup_scene: "scenes/none.scn.ron".into(),
            window_width: 0,
            source_dirs: vec!["../nowhere_at_all".into()],
            ..config
        };
        let problems = check(&dir, &bad);
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems[1].starts_with("window_width 0"));
    }

    #[test]
    fn index_roots_add_source_dirs_once() {
        let (dir, mut config) = project("roots");
        std::fs::create_dir_all(dir.join("game_src")).unwrap();
        config.source_dirs = vec!["game_src".into(), "missing".into()];
        let roots = index_roots(&dir, &[dir.join("game_src")], &config);
        assert_eq!(roots, vec![dir.clone(), dir.join("game_src")]);
    }

    #[test]
    fn apply_saves_and_adopts() {
        let (dir, config) = project("apply");
        let mut world = World::new();
        world.insert_resource(EditorState::new(EditorMode::Standalone { project_dir: dir.clone(), config: config.clone() }));
        let new = ProjectConfig { window_width: 640, window_height: 480, name: " Renamed ".into(), ..config.clone() };
        assert_eq!(apply(&mut world, new).unwrap(), vec!["name", "window_width", "window_height"]);
        assert_eq!(world.resource::<GameResolution>().0, UVec2::new(640, 480));
        let saved = editor_runtime::project::load_project(&dir);
        assert_eq!((saved.name.as_str(), saved.window_width), ("Renamed", 640));
        assert_eq!(current(&world).unwrap().1, saved);
        // A bad value is refused and nothing changes.
        let err = apply(&mut world, ProjectConfig { startup_scene: "nope.scn.ron".into(), ..saved.clone() }).unwrap_err();
        assert!(err.contains("startup_scene"), "{err}");
        assert_eq!(editor_runtime::project::load_project(&dir), saved);
    }
}
