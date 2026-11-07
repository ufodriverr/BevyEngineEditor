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
    for sub in ["scenes", "models", "textures", "scripts", "audio"] {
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
