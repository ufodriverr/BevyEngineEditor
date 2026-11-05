//! Core editor state shared by the UI, viewport tools and the remote API.

use std::path::PathBuf;

use bevy::prelude::*;
use editor_runtime::project::ProjectConfig;

/// How the editor is running.
#[derive(Clone, Debug)]
pub enum EditorMode {
    /// The standalone editor working on a project folder.
    Standalone { project_dir: PathBuf, config: ProjectConfig },
    /// Plugged into an existing game (live inspection of the game's world).
    Attached,
}

impl EditorMode {
    pub fn is_standalone(&self) -> bool {
        matches!(self, EditorMode::Standalone { .. })
    }

    pub fn project_dir(&self) -> Option<&PathBuf> {
        match self {
            EditorMode::Standalone { project_dir, .. } => Some(project_dir),
            EditorMode::Attached => None,
        }
    }

    pub fn assets_dir(&self) -> Option<PathBuf> {
        self.project_dir().map(|p| editor_runtime::project::assets_dir(p))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Reflect)]
pub enum GizmoTool {
    /// Q: select only.
    Select,
    /// W
    #[default]
    Translate,
    /// E
    Rotate,
    /// R
    Scale,
}

impl GizmoTool {
    pub fn name(self) -> &'static str {
        match self {
            GizmoTool::Select => "select",
            GizmoTool::Translate => "translate",
            GizmoTool::Rotate => "rotate",
            GizmoTool::Scale => "scale",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewMode {
    /// Free editor camera.
    #[default]
    Scene,
    /// The game's own camera(s).
    Game,
}

/// The selected entities. The last one is the "primary" (shown in the inspector).
#[derive(Resource, Default, Clone, Debug)]
pub struct Selection {
    pub entities: Vec<Entity>,
}

impl Selection {
    pub fn primary(&self) -> Option<Entity> {
        self.entities.last().copied()
    }

    pub fn contains(&self, e: Entity) -> bool {
        self.entities.contains(&e)
    }

    pub fn set(&mut self, e: Entity) {
        self.entities.clear();
        self.entities.push(e);
    }

    pub fn toggle(&mut self, e: Entity) {
        if let Some(i) = self.entities.iter().position(|x| *x == e) {
            self.entities.remove(i);
        } else {
            self.entities.push(e);
        }
    }

    pub fn clear(&mut self) {
        self.entities.clear();
    }

    pub fn retain_alive(&mut self, world: &World) {
        self.entities.retain(|e| world.get_entity(*e).is_ok());
    }
}

#[derive(Resource, Clone, Debug)]
pub struct EditorState {
    pub mode: EditorMode,
    pub tool: GizmoTool,
    pub local_space: bool,
    pub snapping: bool,
    pub snap_translate: f32,
    pub snap_rotate_degrees: f32,
    pub snap_scale: f32,
    pub view: ViewMode,
    /// Viewport area in logical window pixels (set by the Scene tab each frame).
    pub viewport_rect: Option<Rect>,
    /// egui points → physical pixels.
    pub pixels_per_point: f32,
    /// Pointer is over the viewport and not over another egui widget.
    pub viewport_hovered: bool,
    /// The transform gizmo is hovered or being dragged.
    pub gizmo_active: bool,
    pub show_grid: bool,
    pub show_helpers: bool,
    /// Hide all editor panels (attached mode: play the game full-window).
    pub hidden: bool,
    /// Path of the open scene file (absolute).
    pub scene_path: Option<PathBuf>,
    /// Transient message for the status bar.
    pub status: Option<(String, f64)>,
    /// Hierarchy shows every entity (not only scene objects). Default in attached mode.
    pub show_all_entities: bool,
}

impl EditorState {
    pub fn new(mode: EditorMode) -> Self {
        let attached = !mode.is_standalone();
        Self {
            mode,
            tool: GizmoTool::Translate,
            local_space: false,
            snapping: false,
            snap_translate: 0.5,
            snap_rotate_degrees: 15.0,
            snap_scale: 0.1,
            view: if attached { ViewMode::Game } else { ViewMode::Scene },
            viewport_rect: None,
            pixels_per_point: 1.0,
            viewport_hovered: false,
            gizmo_active: false,
            show_grid: true,
            show_helpers: true,
            hidden: false,
            scene_path: None,
            status: None,
            show_all_entities: attached,
        }
    }

    pub fn scene_name(&self) -> String {
        self.scene_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled".into())
    }

    /// Scene path relative to the assets folder (with forward slashes), if possible.
    pub fn scene_asset_path(&self) -> Option<String> {
        let path = self.scene_path.as_ref()?;
        let assets = self.mode.assets_dir()?;
        path.strip_prefix(&assets).ok().map(|p| p.to_string_lossy().replace('\\', "/"))
    }
}

/// Set a status-bar message.
pub fn set_status(world: &mut World, msg: impl Into<String>) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let msg = msg.into();
    info!("{msg}");
    world.resource_mut::<EditorState>().status = Some((msg, now));
}
