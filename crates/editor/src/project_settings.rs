//! Project Settings (Unity's Edit ▸ Project Settings / Player Settings):
//! `project.ron` edited from the editor, the API, or by hand.
//!
//! [`apply`] is the one way settings change: it checks them, saves the file
//! and [`adopt`]s them, which updates what the running editor derived from
//! them (the Game view's resolution, the window title, the code index), so a
//! change shows at once. [`reload_from_disk`] adopts a `project.ron` saved
//! in the Code tab or another program the same way (see `refresh.rs` for
//! when another program's edit is read).

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use editor_runtime::project::{GameResolution, GameSettings, PROJECT_FILE, ProjectConfig};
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
    if !config.physics.gravity.iter().all(|g| g.is_finite() && g.abs() <= 1000.0) {
        problems.push(format!("physics.gravity {:?} must be three numbers within ±1000", config.physics.gravity));
    }
    if !(0.001..=0.5).contains(&config.time.fixed_timestep) {
        problems.push(format!("time.fixed_timestep {} is outside 0.001..0.5 seconds", config.time.fixed_timestep));
    }
    if !(0.0..=100.0).contains(&config.time.time_scale) {
        problems.push(format!("time.time_scale {} is outside 0..100", config.time.time_scale));
    }
    if config.time.target_frame_rate > 1000 {
        problems.push(format!("time.target_frame_rate {} is above 1000 (0 = no limit)", config.time.target_frame_rate));
    }
    if !(0.01..=10.0).contains(&config.time.maximum_delta) {
        problems.push(format!("time.maximum_delta {} is outside 0.01..10 seconds", config.time.maximum_delta));
    }
    let mut seen_scripts = std::collections::HashSet::new();
    for s in &config.script_order {
        if !editor_runtime::project::SCRIPT_ORDER_RANGE.contains(&s.order) {
            problems.push(format!("script_order: {} has order {}, outside -32000..32000", s.script, s.order));
        }
        if !seen_scripts.insert(s.script.as_str()) {
            problems.push(format!("script_order lists {} twice", s.script));
        }
    }
    let q = &config.quality;
    let (lo, hi) = (editor_runtime::project::QualitySettings::MIN_SHADOW_DISTANCE, editor_runtime::project::QualitySettings::MAX_SHADOW_DISTANCE);
    if !(lo..=hi).contains(&q.shadow_distance) {
        problems.push(format!("quality.shadow_distance {} is outside {lo}..{hi} m", q.shadow_distance));
    }
    if !(1..=editor_runtime::project::QualitySettings::MAX_CASCADES).contains(&q.shadow_cascades) {
        problems.push(format!("quality.shadow_cascades {} is outside 1..4", q.shadow_cascades));
    }
    if !(0.0..=1.0).contains(&config.audio.volume) {
        problems.push(format!("audio.volume {} is outside 0..1", config.audio.volume));
    }
    if config.tags.first().map(String::as_str) != Some(editor_runtime::UNTAGGED) {
        problems.push(format!("tags must start with \"{}\"", editor_runtime::UNTAGGED));
    }
    let mut seen_tags = std::collections::HashSet::new();
    for t in &config.tags {
        if t.trim().is_empty() {
            problems.push("a tag has no name".into());
        } else if !seen_tags.insert(t.as_str()) {
            problems.push(format!("two tags are named '{t}'"));
        }
    }
    let assets = editor_runtime::project::assets_dir(project_dir);
    let mut listed = std::collections::HashSet::new();
    for s in &config.build_scenes {
        if *s == config.startup_scene {
            problems.push(format!("build_scenes lists the startup scene '{s}': it is build index 0 already"));
        } else if !listed.insert(s.as_str()) {
            problems.push(format!("build_scenes lists '{s}' twice"));
        } else if !assets.join(s).is_file() {
            problems.push(format!("build_scenes: '{s}' is not a file in assets/"));
        }
    }
    let layers = &config.physics.layers;
    if layers.is_empty() || layers.len() > editor_runtime::project::PhysicsSettings::MAX_LAYERS {
        problems.push(format!("physics.layers has {} names; 1 to 32", layers.len()));
    }
    let mut seen = std::collections::HashSet::new();
    for l in layers {
        if l.trim().is_empty() {
            problems.push("a physics layer has no name".into());
        } else if !seen.insert(l.as_str()) {
            problems.push(format!("two physics layers are named '{l}'"));
        }
    }
    for [a, b] in &config.physics.ignored_pairs {
        for n in [a, b] {
            if !layers.contains(n) {
                problems.push(format!("physics.ignored_pairs names '{n}', which is not a layer"));
            }
        }
    }
    if !(0.0..0.95).contains(&config.input.dead_zone) {
        problems.push(format!("input.dead_zone {} is outside 0..0.95", config.input.dead_zone));
    }
    let mut names = std::collections::HashSet::new();
    for a in &config.input.actions {
        if a.name.trim().is_empty() {
            problems.push("an input action has no name".into());
        } else if !names.insert(a.name.as_str()) {
            problems.push(format!("two input actions are named '{}'", a.name));
        }
        if let Err(e) = a.check() {
            problems.push(format!("input action {e}"));
        }
    }
    // Navigation areas (the built-in three first, costs at least 1).
    problems.extend(config.navigation.problems());
    for f in &config.build.always_include {
        if f.trim().is_empty() || f.split(['/', '\\']).any(|c| c == "..") || f.contains(':') || f.starts_with('/') {
            problems.push(format!("build.always_include: '{f}' is not a folder inside assets/"));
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
    diff("build_scenes", a.build_scenes != b.build_scenes);
    diff("window_width", a.window_width != b.window_width);
    diff("window_height", a.window_height != b.window_height);
    diff("transparent_window", a.transparent_window != b.transparent_window);
    diff("source_dirs", a.source_dirs != b.source_dirs);
    diff("fast_code_builds", a.fast_code_builds != b.fast_code_builds);
    diff("vsync", a.vsync != b.vsync);
    diff("physics.gravity", a.physics.gravity != b.physics.gravity);
    diff("physics.layers", a.physics.layers != b.physics.layers);
    diff("physics.ignored_pairs", a.physics.ignored_pairs != b.physics.ignored_pairs);
    diff("physics.queries_hit_triggers", a.physics.queries_hit_triggers != b.physics.queries_hit_triggers);
    diff("time.fixed_timestep", a.time.fixed_timestep != b.time.fixed_timestep);
    diff("time.time_scale", a.time.time_scale != b.time.time_scale);
    diff("time.target_frame_rate", a.time.target_frame_rate != b.time.target_frame_rate);
    diff("time.maximum_delta", a.time.maximum_delta != b.time.maximum_delta);
    diff("script_order", a.script_order != b.script_order);
    diff("audio.volume", a.audio.volume != b.audio.volume);
    diff("quality", a.quality != b.quality);
    diff("input", a.input != b.input);
    diff("tags", a.tags != b.tags);
    diff("navigation", a.navigation != b.navigation);
    diff("build", a.build != b.build);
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
    if changed.contains(&"fast_code_builds") {
        out.push(if config.fast_code_builds {
            "The game's code is being built again, unoptimized (one full build; then edits reload in about half the time).".into()
        } else {
            "The game's code is being built again, optimized as the workspace's profile says (one full build).".into()
        });
    }
    if changed.contains(&"startup_scene") {
        out.push(format!("The built game and the editor open {} on start.", config.startup_scene));
    }
    if changed.contains(&"source_dirs") {
        out.push("The code index is rebuilding with the new source folders.".into());
    }
    if changed.contains(&"vsync") {
        out.push("VSync applies to the built game (bevy-player).".into());
    }
    if changed.contains(&"physics.gravity") {
        let [x, y, z] = config.physics.gravity;
        out.push(format!("Gravity is ({x}, {y}, {z}) m/s² now, in Play and in the built game."));
    }
    if changed.iter().any(|c| *c == "physics.layers" || *c == "physics.ignored_pairs") {
        out.push(format!(
            "{} layers, {} pairs that don't collide; colliders take them at once (also while playing). A renamed layer: \
             colliders that named the old name are on '{}' until set again.",
            config.physics.layers.len(),
            config.physics.ignored_pairs.len(),
            config.physics.layers.first().map(String::as_str).unwrap_or("Default")
        ));
    }
    if changed.contains(&"time.fixed_timestep") {
        let step = config.time.fixed_timestep;
        out.push(format!("Physics and FixedUpdate step every {step} s ({:.0} times a second).", 1.0 / step));
    }
    if changed.contains(&"time.time_scale") {
        out.push(format!("The game runs at {}x speed while playing.", config.time.time_scale));
    }
    if changed.contains(&"time.target_frame_rate") {
        out.push(match config.time.target_frame_rate {
            0 => "Frames run as fast as they can while playing (or at the display's rate with VSync).".to_string(),
            n => format!("The game aims for {n} frames a second while playing."),
        });
    }
    if changed.contains(&"time.maximum_delta") {
        out.push(format!("A frame counts as at most {} s.", config.time.maximum_delta));
    }
    if changed.contains(&"script_order") {
        let mut list: Vec<String> = config.script_order.iter().map(|s| format!("{} {}", s.script, s.order)).collect();
        if list.is_empty() {
            list.push("all at 0".into());
        }
        out.push(format!("Script Execution Order: {} (other scripts run at 0).", list.join(", ")));
    }
    if changed.contains(&"build_scenes") || changed.contains(&"startup_scene") {
        let list: Vec<String> = config.scenes_in_build().iter().enumerate().map(|(i, s)| format!("{i} {s}")).collect();
        out.push(format!("Scenes in build: {} (scripts: load_scene(index)).", list.join(", ")));
    }
    if changed.contains(&"quality") {
        let q = &config.quality;
        out.push(format!(
            "Shadows: {} maps, {} m, {} cascade(s), {} edges; the Scene and Game views take them at once (also while playing).",
            q.shadow_resolution.label(),
            q.shadow_distance,
            q.shadow_cascades,
            if q.soft_shadows { "soft" } else { "hard" }
        ));
    }
    if changed.contains(&"audio.volume") {
        out.push(format!("Sounds that start from now on play at {:.0}% volume.", config.audio.volume * 100.0));
    }
    if changed.contains(&"input") {
        out.push(format!(
            "Scripts and game code read the {} input actions right away (also while playing).",
            config.input.actions.len()
        ));
    }
    if changed.contains(&"build") {
        let b = &config.build;
        out.push(if b.strip_unused_assets {
            let always: Vec<String> = b.always_include.iter().map(|f| format!("{f}/")).collect();
            format!(
                "Builds ship only the assets the Scenes In Build use{} (editor.build_dependencies lists them).",
                if always.is_empty() { String::new() } else { format!(", plus everything in {}", always.join(", ")) }
            )
        } else {
            "Builds ship the whole assets folder.".to_string()
        });
    }
    if changed.contains(&"navigation") {
        let list: Vec<String> = config.navigation.areas.iter().enumerate().map(|(i, a)| format!("{i} {} (cost {})", a.name, a.cost)).collect();
        out.push(format!("Navigation areas: {}. Paths use the new costs at once; agents plan again.", list.join(", ")));
    }
    out
}

/// Tidy what a person or an LLM typed (trimmed, forward slashes, no empty
/// or repeated source folders).
fn normalized(mut config: ProjectConfig) -> ProjectConfig {
    config.name = config.name.trim().to_string();
    config.startup_scene = config.startup_scene.trim().replace('\\', "/");
    config.build_scenes = config.build_scenes.iter().map(|s| s.trim().replace('\\', "/")).collect();
    config.build.always_include = config.build.always_include.iter().map(|f| f.trim().replace('\\', "/").trim_matches('/').to_string()).collect();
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
    let settings = GameSettings::from(&config);
    if world.get_resource::<GameSettings>() != Some(&settings) {
        world.insert_resource(settings);
    }
    if old.source_dirs != config.source_dirs
        && let Some(indexer) = world.get_resource::<crate::source_index::SourceIndexer>()
    {
        let extra = world.get_resource::<ExtraSourceRoots>().map(|e| e.0.clone()).unwrap_or_default();
        indexer.set_roots(index_roots(&dir, &extra, &config));
    }
    let rebuild_code = old.fast_code_builds != config.fast_code_builds;
    if let EditorMode::Standalone { config: c, .. } = &mut world.resource_mut::<EditorState>().mode {
        *c = config;
    }
    if rebuild_code && world.contains_resource::<crate::hot_reload::GameCode>() {
        let _ = crate::hot_reload::request(world, false);
    }
}

/// The file watcher saw `paths` change (`file_watch.rs`, never while
/// playing): adopt project.ron if it is among them.
pub fn files_changed(world: &mut World, paths: &[PathBuf]) {
    if paths.iter().any(|p| p.file_name().is_some_and(|n| n == PROJECT_FILE)) {
        reload_from_disk(world);
    }
}

/// Read `project.ron` again (saved in the Code tab, or by another program:
/// `refresh.rs` says when) and adopt what changed; what is wrong with it is
/// logged (it is still adopted: the file is the truth). Returns the
/// settings that changed.
pub fn reload_from_disk(world: &mut World) -> Vec<&'static str> {
    let Ok((dir, config)) = current(world) else { return Vec::new() };
    let loaded = editor_runtime::project::load_project(&dir);
    let changed = changed_fields(&config, &loaded);
    if changed.is_empty() {
        return changed;
    }
    for p in check(&dir, &loaded) {
        warn!("{PROJECT_FILE}: {p}");
    }
    info!("{PROJECT_FILE} changed on disk ({}): using it", changed.join(", "));
    adopt(world, loaded);
    changed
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

/// `editor.input_actions`: the project's input actions with their bindings
/// and what each reads now (live while playing with the Game view focus).
pub fn m_input_actions(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    use editor_runtime::input_actions::InputActions;
    let playing = world
        .get_resource::<State<editor_runtime::SimulationState>>()
        .is_some_and(|s| *s.get() != editor_runtime::SimulationState::Editing);
    let focus = world.resource::<EditorState>().game_focus;
    let devices = crate::input_debug::to_json(&crate::input_debug::snapshot(world));
    let actions = world.get_resource::<InputActions>().ok_or("the runtime's input actions are missing")?;
    let list: Vec<Value> = actions
        .settings()
        .actions
        .iter()
        .zip(actions.states())
        .map(|(a, s)| {
            json!({
                "name": a.name,
                "kind": a.kind,
                "bindings": a.bindings,
                "interactions": a.interactions,
                "binding_interactions": a.binding_interactions,
                "pressed": s.pressed,
                "value": [s.value.x, s.value.y],
                "phase": s.phase,
                "performed_by": s.performed_by,
                "history": s.history,
                "directions": editor_runtime::input_actions::InputDirection::ALL
                    .iter()
                    .filter(|d| s.directions.pressed[d.index()])
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let rebinding = match actions.rebinding() {
        editor_runtime::input_actions::Rebinding::Listening(p) => json!(p),
        editor_runtime::input_actions::Rebinding::Idle => Value::Null,
    };
    let mut out = json!({
        "actions": list,
        "dead_zone": actions.settings().dead_zone,
        "overrides": actions.overrides(),
        "rebinding": rebinding,
        "devices": devices,
        "playing": playing,
        "game_focus": focus,
    });
    if !(playing && focus) {
        out["note"] = json!("Values move only while playing with the Game view focus (editor.ui_key presses reach the game then).");
    }
    Ok(out)
}

/// `editor.player_prefs`: the editor's player prefs (what `prefs_set` keeps,
/// and the player's rebound controls); `clear` empties them like Edit ▸
/// Clear All PlayerPrefs.
pub fn m_player_prefs(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use editor_runtime::player_prefs::{PlayerPrefs, PrefValue};
    let mut prefs = world.get_resource_mut::<PlayerPrefs>().ok_or("this editor has no player prefs")?;
    if params.as_ref().and_then(|p| p.get("clear")).and_then(Value::as_bool) == Some(true) {
        prefs.delete_all();
        prefs.save()?;
    }
    let values: serde_json::Map<String, Value> = prefs
        .iter()
        .map(|(k, v)| {
            let v = match v {
                PrefValue::Int(i) => json!(i),
                PrefValue::Float(f) => json!(f),
                PrefValue::Text(s) => json!(s),
                PrefValue::Bool(b) => json!(b),
            };
            (k.to_string(), v)
        })
        .collect();
    Ok(json!({
        "file": prefs.path().map(|p| p.display().to_string()),
        "values": values,
        "unsaved": prefs.unsaved(),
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
        let Some(slot) = fields.get_mut(&key) else {
            let known: Vec<&String> = fields.keys().collect();
            return Err(format!("unknown setting '{key}'; the settings are {known:?}"));
        };
        // A section ({"time": {"time_scale": 0.5}}) changes only what it names.
        match (slot, value) {
            (Value::Object(section), Value::Object(part)) => {
                for (k, v) in part {
                    if !section.contains_key(&k) {
                        let known: Vec<&String> = section.keys().collect();
                        return Err(format!("unknown setting '{key}.{k}'; {key} has {known:?}"));
                    }
                    section.insert(k, v);
                }
            }
            (slot, value) => *slot = value,
        }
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
    fn sections_patch_only_what_they_name() {
        let (dir, config) = project("sections");
        let mut world = World::new();
        world.insert_resource(EditorState::new(EditorMode::Standalone { project_dir: dir.clone(), config }));
        let out = m_set_project_settings(&mut world, Some(json!({"time": {"time_scale": 0.5}, "physics": {"gravity": [0.0, -3.0, 0.0]}})))
            .unwrap();
        assert_eq!(out["changed"], json!(["physics.gravity", "time.time_scale"]));
        let (_, now) = current(&world).unwrap();
        assert_eq!(now.time.time_scale, 0.5);
        assert_eq!(now.time.fixed_timestep, 1.0 / 64.0, "the section's other setting is kept");
        assert_eq!(world.resource::<GameSettings>().physics.gravity, [0.0, -3.0, 0.0]);
        assert_eq!(editor_runtime::project::load_project(&dir).time.time_scale, 0.5, "saved");
        let err = m_set_project_settings(&mut world, Some(json!({"time": {"speed": 2}}))).unwrap_err();
        assert!(err.contains("time.speed"), "{err}");
        let err = m_set_project_settings(&mut world, Some(json!({"audio": {"volume": 3.0}}))).unwrap_err();
        assert!(err.contains("audio.volume"), "{err}");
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
