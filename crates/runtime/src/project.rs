//! Project folder layout and settings (`project.ron`).
//!
//! ```text
//! my_project/
//!   project.ron          name, startup scene, window size
//!   assets/              everything the game loads (scenes/, models/, textures/ …)
//!     scenes/main.scn.ron
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use crate::input_actions::InputSettings;
pub use crate::quality::QualitySettings;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ProjectConfig {
    pub name: String,
    /// Scene opened by the player (and by the editor on start), relative to `assets/`.
    pub startup_scene: String,
    pub window_width: u32,
    pub window_height: u32,
    /// The player's window is transparent where the game clears to a
    /// transparent color (Bevy's `Window::transparent`, which only applies
    /// when the window is created). The editor's window never is.
    pub transparent_window: bool,
    /// More source folders the editor indexes with the project (absolute or
    /// relative to the project folder): an imported game's own code.
    pub source_dirs: Vec<String>,
    /// In the editor, the game's own Rust code is compiled unoptimized:
    /// builds after an edit take about half the time, the code runs slower
    /// while playing in the editor. The built game is not affected.
    pub fast_code_builds: bool,
    /// The built game's window waits for the display (no tearing).
    pub vsync: bool,
    pub physics: PhysicsSettings,
    pub time: TimeSettings,
    pub audio: AudioSettings,
    /// Named input actions (Unity's Input System): see `input_actions`.
    pub input: InputSettings,
    /// The tags objects can have (Unity's Tags & Layers ▸ Tags); the first,
    /// "Untagged", is what an object without a tag has.
    pub tags: Vec<String>,
    /// Shadow detail (Unity's Quality page): see `quality`.
    pub quality: QualitySettings,
    /// File ▸ Build Settings (Unity's Scenes In Build): the scenes after the
    /// startup scene, in order. The startup scene is build index 0, these are
    /// 1, 2, …; scripts load them by index (`load_scene(2)`).
    pub build_scenes: Vec<String>,
    /// Unity's Script Execution Order: scripts whose start() / update() run
    /// before (negative) or after (positive) the others (0, Unity's Default
    /// Time). See [`script_run_order`].
    pub script_order: Vec<ScriptOrder>,
    /// Navigation areas and their costs (Unity's Navigation ▸ Areas): see
    /// `navmesh::NavigationSettings`.
    pub navigation: crate::navmesh::NavigationSettings,
    /// File ▸ Build Settings: which assets a build ships.
    pub build: BuildOptions,
}

/// File ▸ Build Settings: which assets a build ships (Unity ships what the
/// build's scenes use, plus `Resources/` folders).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct BuildOptions {
    /// Ship only the files the Scenes In Build use (followed through
    /// prefabs, materials, controllers, scripts ...) and the always-included
    /// folders; off: the whole assets folder.
    pub strip_unused_assets: bool,
    /// Folders under assets/ that always ship whole (Unity's Resources):
    /// files loaded by names computed while the game runs.
    pub always_include: Vec<String>,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self { strip_unused_assets: true, always_include: vec!["resources".to_string()] }
    }
}

/// One script's place in Project Settings ▸ Script Execution Order.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ScriptOrder {
    /// The script, relative to `assets/` ("scripts/player.rhai").
    pub script: String,
    /// Lower runs first; scripts not listed are at 0.
    pub order: i32,
}

/// Unity's Script Execution Order range.
pub const SCRIPT_ORDER_RANGE: std::ops::RangeInclusive<i32> = -32000..=32000;

/// A script's order (0 when it isn't listed).
pub fn script_order_of(list: &[ScriptOrder], script: &str) -> i32 {
    list.iter().find(|s| s.script == script).map_or(0, |s| s.order)
}

/// The run order of scripted objects: by the script's order, then by the
/// script's path, then by when the object was made (its entity index), so
/// every frame and every Play runs them the same way.
pub fn script_run_order<T>(objects: &mut [(bevy::prelude::Entity, String, T)], list: &[ScriptOrder]) {
    objects.sort_by(|a, b| {
        (script_order_of(list, &a.1), &a.1, a.0.index().index()).cmp(&(script_order_of(list, &b.1), &b.1, b.0.index().index()))
    });
}

/// Unity's built-in tags (EditorOnly aside: here that is a component).
pub fn default_tags() -> Vec<String> {
    ["Untagged", "Respawn", "Finish", "MainCamera", "Player", "GameController"].map(String::from).to_vec()
}

/// Unity's Project Settings ▸ Physics.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct PhysicsSettings {
    /// World gravity in m/s² (Unity's default too). Settings are f64 so the
    /// file and the API show 9.81, not 9.8100004196167.
    pub gravity: [f64; 3],
    /// Collision layers (Unity's Tags & Layers ▸ Layers), at most
    /// [`PhysicsSettings::MAX_LAYERS`]. A collider names its layer; the first
    /// is the default, and a name not listed counts as it.
    pub layers: Vec<String>,
    /// Layer pairs that don't collide (Unity's Layer Collision Matrix: the
    /// unticked boxes), by name.
    pub ignored_pairs: Vec<[String; 2]>,
    /// Queries (raycasts, shape casts, overlaps) hit trigger colliders unless
    /// they say otherwise (Unity's Queries Hit Triggers,
    /// `Physics.queriesHitTriggers`; a query's `QueryTriggers::UseGlobal`).
    pub queries_hit_triggers: bool,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        Self {
            gravity: [0.0, -9.81, 0.0],
            // Unity's built-in layers (TransparentFX, a rendering one, aside).
            layers: ["Default", "Ignore Raycast", "Water", "UI"].map(String::from).to_vec(),
            ignored_pairs: Vec::new(),
            queries_hit_triggers: true,
        }
    }
}

impl PhysicsSettings {
    pub const MAX_LAYERS: usize = 32;
    /// The layer raycasts skip unless asked for (Unity's default raycast layers).
    pub const IGNORE_RAYCAST: &'static str = "Ignore Raycast";

    /// A layer's index (its bit); a name not listed is the first layer.
    pub fn layer_index(&self, name: &str) -> usize {
        self.layers.iter().position(|l| l == name.trim()).filter(|i| *i < Self::MAX_LAYERS).unwrap_or(0)
    }

    pub fn is_layer(&self, name: &str) -> bool {
        self.layers.iter().any(|l| l == name.trim())
    }

    /// Whether colliders on layers `a` and `b` collide.
    pub fn collides(&self, a: &str, b: &str) -> bool {
        !self.ignored_pairs.iter().any(|[x, y]| (x == a && y == b) || (x == b && y == a))
    }

    /// Set whether two layers collide (a box of the matrix).
    pub fn set_collides(&mut self, a: &str, b: &str, collide: bool) {
        self.ignored_pairs.retain(|[x, y]| !((x == a && y == b) || (x == b && y == a)));
        if !collide {
            self.ignored_pairs.push([a.to_string(), b.to_string()]);
        }
    }

    /// A collider on `layer`: (the layer's bit, the bits of the layers it collides with).
    pub fn layer_masks(&self, layer: &str) -> (u32, u32) {
        let i = self.layer_index(layer);
        let own = &self.layers.get(i).cloned().unwrap_or_default();
        let filters = self
            .layers
            .iter()
            .take(Self::MAX_LAYERS)
            .enumerate()
            .filter(|(_, other)| self.collides(own, other))
            .fold(0u32, |m, (j, _)| m | (1 << j));
        (1 << i, filters)
    }

    /// The bits of these layers (unknown names are left out).
    pub fn mask_of<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> u32 {
        names
            .into_iter()
            .filter_map(|n| self.layers.iter().position(|l| l == n.trim()))
            .filter(|i| *i < Self::MAX_LAYERS)
            .fold(0u32, |m, i| m | (1 << i))
    }

    /// What a raycast hits unless told otherwise: every layer but Ignore Raycast.
    pub fn raycast_mask(&self) -> u32 {
        !self.mask_of([Self::IGNORE_RAYCAST])
    }
}

/// Unity's Project Settings ▸ Time.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TimeSettings {
    /// Seconds per fixed step, for physics and `FixedUpdate` (Unity's Fixed
    /// Timestep; Bevy's default is 1/64).
    pub fixed_timestep: f64,
    /// The game's speed while playing (Unity's Time Scale): 0.5 = slow motion.
    pub time_scale: f64,
    /// The regular frame (Update): frames a second the game aims for while
    /// playing (Unity's Application.targetFrameRate). 0 = as fast as the
    /// machine allows, or the display's rate with VSync on.
    pub target_frame_rate: u32,
    /// The longest one frame counts as, in seconds (Unity's Maximum Allowed
    /// Timestep): after a hitch the game moves on at most this much, instead
    /// of running physics many steps to catch up. Bevy's default is 0.25 s.
    pub maximum_delta: f64,
}

impl Default for TimeSettings {
    fn default() -> Self {
        Self { fixed_timestep: 1.0 / 64.0, time_scale: 1.0, target_frame_rate: 0, maximum_delta: 0.25 }
    }
}

/// Unity's Project Settings ▸ Audio.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AudioSettings {
    /// The volume of every sound, 0 to 1 (Unity's Global Volume).
    pub volume: f64,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { volume: 1.0 }
    }
}

/// The game-wide settings of `project.ron` that systems apply (inserted by the
/// editor and the player): gravity (physics crate), fixed timestep and time
/// scale ([`crate::play::apply_time_settings`]), volume (gameplay crate),
/// input actions ([`crate::input_actions`]), shadow quality
/// ([`crate::quality::apply_quality_settings`]).
#[derive(bevy::prelude::Resource, Clone, Debug, PartialEq, Default)]
pub struct GameSettings {
    pub physics: PhysicsSettings,
    pub time: TimeSettings,
    pub audio: AudioSettings,
    pub input: InputSettings,
    pub quality: QualitySettings,
    /// Build index → scene path (see [`ProjectConfig::scenes_in_build`]).
    pub scenes_in_build: Vec<String>,
    /// Script Execution Order (see [`script_run_order`]).
    pub script_order: Vec<ScriptOrder>,
    /// Navigation areas and their costs (NavMesh paths).
    pub navigation: crate::navmesh::NavigationSettings,
}

impl ProjectConfig {
    /// The scenes in the build by index: the startup scene, then
    /// `build_scenes`.
    pub fn scenes_in_build(&self) -> Vec<String> {
        let mut out = vec![self.startup_scene.clone()];
        out.extend(self.build_scenes.iter().filter(|s| **s != self.startup_scene).cloned());
        out
    }

    /// Make `scene` build index 0 (the startup scene); the old startup scene
    /// stays in the build, at index 1.
    pub fn make_first(&mut self, scene: &str) {
        if self.startup_scene == scene {
            return;
        }
        let old = std::mem::replace(&mut self.startup_scene, scene.to_string());
        self.build_scenes.retain(|s| s != scene && *s != old);
        self.build_scenes.insert(0, old);
    }
}

impl From<&ProjectConfig> for GameSettings {
    fn from(config: &ProjectConfig) -> Self {
        Self {
            physics: config.physics.clone(),
            time: config.time.clone(),
            audio: config.audio.clone(),
            input: config.input.clone(),
            quality: config.quality.clone(),
            scenes_in_build: config.scenes_in_build(),
            script_order: config.script_order.clone(),
            navigation: config.navigation.clone(),
        }
    }
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            name: "New Project".into(),
            startup_scene: "scenes/main.scn.ron".into(),
            window_width: 1280,
            window_height: 720,
            transparent_window: false,
            source_dirs: Vec::new(),
            fast_code_builds: false,
            vsync: true,
            physics: PhysicsSettings::default(),
            time: TimeSettings::default(),
            audio: AudioSettings::default(),
            input: InputSettings::default(),
            tags: default_tags(),
            quality: QualitySettings::default(),
            build_scenes: Vec::new(),
            script_order: Vec::new(),
            navigation: crate::navmesh::NavigationSettings::default(),
            build: BuildOptions::default(),
        }
    }
}

pub const PROJECT_FILE: &str = "project.ron";

/// The game's window size from `project.ron` (inserted by the editor and the
/// player): what window-dependent camera sizes, such as a 2D camera's one
/// unit per pixel, are measured against.
#[derive(bevy::prelude::Resource, Clone, Copy, Debug, PartialEq)]
pub struct GameResolution(pub bevy::math::UVec2);

/// The game's window as game code sees it right now (logical pixels): the
/// editor's Game view at the game's scale (the aspect menu's fixed
/// resolution, else the project's height at the view's aspect), the player's
/// window. Window-sized game cameras follow it; without it, [`GameResolution`].
#[derive(bevy::prelude::Resource, Clone, Copy, Debug, PartialEq)]
pub struct GameScreenSize(pub bevy::math::Vec2);

/// The game's window size right now: [`GameScreenSize`], else the project's.
pub fn game_screen_size(screen: Option<&GameScreenSize>, resolution: Option<&GameResolution>) -> bevy::math::Vec2 {
    screen.map(|s| s.0).unwrap_or_else(|| resolution.copied().unwrap_or_default().0.as_vec2())
}

impl Default for GameResolution {
    fn default() -> Self {
        Self(bevy::math::UVec2::new(1280, 720))
    }
}

impl From<&ProjectConfig> for GameResolution {
    fn from(config: &ProjectConfig) -> Self {
        Self(bevy::math::UVec2::new(config.window_width.max(1), config.window_height.max(1)))
    }
}

pub fn assets_dir(project_dir: &Path) -> PathBuf {
    project_dir.join("assets")
}

/// The project's `source_dirs` that exist, as absolute paths (relative ones
/// are inside the project folder).
pub fn source_roots(project_dir: &Path, config: &ProjectConfig) -> Vec<PathBuf> {
    config.source_dirs.iter().map(|d| absolute(&project_dir.join(d))).filter(|p| p.is_dir()).collect()
}

pub fn load_project(project_dir: &Path) -> ProjectConfig {
    let path = project_dir.join(PROJECT_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => ron::from_str(&text).unwrap_or_else(|e| {
            eprintln!("warning: {}: {e}; using defaults", path.display());
            ProjectConfig::default()
        }),
        Err(_) => ProjectConfig {
            name: project_dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Project".into()),
            ..Default::default()
        },
    }
}

pub fn save_project(project_dir: &Path, config: &ProjectConfig) -> Result<(), String> {
    let text = ron::ser::to_string_pretty(config, ron::ser::PrettyConfig::default())
        .map_err(|e| e.to_string())?;
    std::fs::write(project_dir.join(PROJECT_FILE), text).map_err(|e| e.to_string())
}

/// Create the folder structure of a new project (does not overwrite anything).
pub fn create_project(project_dir: &Path, name: &str) -> Result<ProjectConfig, String> {
    let assets = assets_dir(project_dir);
    // (No `scripts`: a project's scripts are Rust, in `src/`, shown as the
    // Assets panel's Scripts folder. A Rhai script makes `assets/scripts`
    // when it is created.)
    for sub in ["scenes", "models", "textures", "audio"] {
        std::fs::create_dir_all(assets.join(sub)).map_err(|e| e.to_string())?;
    }
    let cfg_path = project_dir.join(PROJECT_FILE);
    if cfg_path.exists() {
        return Ok(load_project(project_dir));
    }
    let cfg = ProjectConfig { name: name.to_string(), ..Default::default() };
    save_project(project_dir, &cfg)?;
    Ok(cfg)
}

/// Make an absolute, normalized path (without the `\?\` prefix on Windows).
pub fn absolute(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf())
    };
    let s = abs.to_string_lossy().to_string();
    let s = s.strip_prefix(r"\?\").unwrap_or(&s).to_string();
    let mut out = PathBuf::new();
    for comp in Path::new(&s).components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_matrix_masks() {
        let mut p = PhysicsSettings::default();
        p.layers.push("Player".into());
        p.set_collides("Player", "Water", false);
        let (own, filters) = p.layer_masks("Player");
        assert_eq!(own, 1 << 4);
        assert_eq!(filters & (1 << 2), 0, "Player skips Water");
        assert_ne!(filters & 1, 0, "Player hits Default");
        assert_eq!(p.layer_masks("Nope").0, 1, "an unknown layer is Default");
        assert_eq!(p.raycast_mask() & (1 << 1), 0, "raycasts skip Ignore Raycast");
        p.set_collides("Water", "Player", true);
        assert!(p.ignored_pairs.is_empty());
    }

    #[test]
    fn build_indices_start_with_the_startup_scene() {
        let mut c = ProjectConfig { startup_scene: "scenes/menu.scn.ron".into(), ..Default::default() };
        c.build_scenes = vec!["scenes/a.scn.ron".into(), "scenes/menu.scn.ron".into(), "scenes/b.scn.ron".into()];
        assert_eq!(c.scenes_in_build(), ["scenes/menu.scn.ron", "scenes/a.scn.ron", "scenes/b.scn.ron"]);
        c.make_first("scenes/b.scn.ron");
        assert_eq!(c.scenes_in_build(), ["scenes/b.scn.ron", "scenes/menu.scn.ron", "scenes/a.scn.ron"]);
    }

    #[test]
    fn scripts_run_by_order_then_path_then_creation() {
        use bevy::prelude::Entity;
        let e = |i: u32| Entity::from_raw_u32(i).expect("index");
        let list = vec![
            ScriptOrder { script: "late.rhai".into(), order: 100 },
            ScriptOrder { script: "early.rhai".into(), order: -5 },
        ];
        let mut objects = vec![
            (e(9), "b.rhai".to_string(), ()),
            (e(1), "late.rhai".to_string(), ()),
            (e(4), "a.rhai".to_string(), ()),
            (e(2), "b.rhai".to_string(), ()),
            (e(7), "early.rhai".to_string(), ()),
        ];
        script_run_order(&mut objects, &list);
        let got: Vec<(u32, &str)> = objects.iter().map(|(e, p, _)| (e.index().index(), p.as_str())).collect();
        assert_eq!(got, [(7, "early.rhai"), (4, "a.rhai"), (2, "b.rhai"), (9, "b.rhai"), (1, "late.rhai")]);
        assert_eq!(script_order_of(&list, "a.rhai"), 0);
    }
}
