//! Core editor state shared by the UI, viewport tools and the remote API.

use std::path::PathBuf;

use bevy::prelude::*;
use editor_runtime::project::ProjectConfig;

/// Game view size, like the aspect menu of Unity's Game view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GameAspect {
    /// Fill the view.
    #[default]
    Free,
    /// Width : height; the largest rect of this shape that fits.
    Ratio(u32, u32),
    /// Exact pixel size: shown 1:1 when it fits, scaled down otherwise.
    Fixed(u32, u32),
}

/// The entries of the Game view's aspect menu.
pub const GAME_ASPECTS: &[GameAspect] = &[
    GameAspect::Free,
    GameAspect::Ratio(16, 9),
    GameAspect::Ratio(16, 10),
    GameAspect::Ratio(4, 3),
    GameAspect::Ratio(21, 9),
    GameAspect::Ratio(9, 16),
    GameAspect::Fixed(1920, 1080),
    GameAspect::Fixed(1280, 720),
    GameAspect::Fixed(1080, 1920),
];

impl GameAspect {
    pub fn label(self) -> String {
        match self {
            GameAspect::Free => "Free Aspect".into(),
            GameAspect::Ratio(w, h) => format!("{w}:{h}"),
            GameAspect::Fixed(w, h) => format!("{w}x{h}"),
        }
    }

    /// `free`, `16:9`, `1920x1080` (also `1920×1080`).
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim().to_ascii_lowercase();
        if t == "free" || t == "free aspect" {
            return Some(GameAspect::Free);
        }
        let pair = |a: &str, b: &str| -> Option<(u32, u32)> {
            let (w, h) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
            (w > 0 && h > 0).then_some((w, h))
        };
        if let Some((a, b)) = t.split_once(':') {
            return pair(a, b).map(|(w, h)| GameAspect::Ratio(w, h));
        }
        let (a, b) = t.split_once('x').or_else(|| t.split_once('×'))?;
        pair(a, b).map(|(w, h)| GameAspect::Fixed(w, h))
    }

    /// The game image inside `area` (logical points), centred, and for fixed
    /// sizes the scale it is shown at (1 = pixel-exact).
    pub fn fit(self, area: Rect, pixels_per_point: f32) -> (Rect, Option<f32>) {
        let (w, h, max_scale) = match self {
            GameAspect::Free => return (area, None),
            GameAspect::Ratio(w, h) => (w as f32, h as f32, f32::INFINITY),
            GameAspect::Fixed(w, h) => (w as f32 / pixels_per_point, h as f32 / pixels_per_point, 1.0),
        };
        let scale = (area.width() / w).min(area.height() / h).min(max_scale).max(0.0);
        let rect = Rect::from_center_size(area.center(), Vec2::new(w, h) * scale);
        (rect, matches!(self, GameAspect::Fixed(..)).then_some(scale))
    }
}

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
    /// Unity's Center (the handle at the selection's middle, several objects
    /// turn around it together) instead of Pivot (each object's own origin).
    pub pivot_center: bool,
    pub snapping: bool,
    pub snap_translate: f32,
    pub snap_rotate_degrees: f32,
    pub snap_scale: f32,
    pub view: ViewMode,
    /// Viewport area in logical window pixels (set by the Scene tab each frame).
    pub viewport_rect: Option<Rect>,
    /// Game view: where the game camera renders inside the viewport (below the
    /// Game view toolbar, letterboxed to `game_aspect`). None in Scene view.
    pub game_rect: Option<Rect>,
    pub game_aspect: GameAspect,
    /// Show the game's UI over the Scene view while editing (the Scene
    /// bar's UI toggle), in the Game view's frame.
    pub scene_ui: bool,
    /// Where it shows: the Game view's frame inside the Scene view (logical
    /// pixels), set by the Scene view each frame; None when it doesn't show.
    pub scene_ui_frame: Option<Rect>,
    /// Game view Stats overlay (FPS, visible meshes, triangles, lights).
    pub game_stats: bool,
    /// Maximize the view (hide the other panels) while playing.
    pub maximize_on_play: bool,
    /// egui points → physical pixels.
    pub pixels_per_point: f32,
    /// Pointer is over the viewport and not over another egui widget.
    pub viewport_hovered: bool,
    /// Pointer is over the game image of the Game view.
    pub game_hovered: bool,
    /// The game has the keyboard and mouse (Unity's Game view focus): from
    /// Play, or a click on the game, until Esc or a click elsewhere. Without
    /// it the game gets no input and can't grab the cursor.
    pub game_focus: bool,
    /// The transform gizmo is hovered or being dragged.
    pub gizmo_active: bool,
    /// The Scene view is 2D (Unity's 2D mode): an orthographic `Camera2d`
    /// looking down -Z, the grid on the XY plane, X/Y move handles, picking
    /// by bounds (sprites).
    pub scene_2d: bool,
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
            pivot_center: false,
            snapping: false,
            snap_translate: 0.5,
            snap_rotate_degrees: 15.0,
            snap_scale: 0.1,
            view: ViewMode::Scene,
            viewport_rect: None,
            game_rect: None,
            game_aspect: GameAspect::Free,
            scene_ui: true,
            scene_ui_frame: None,
            game_stats: false,
            maximize_on_play: false,
            pixels_per_point: 1.0,
            viewport_hovered: false,
            game_hovered: false,
            game_focus: false,
            gizmo_active: false,
            scene_2d: false,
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
    let msg = msg.into();
    info!("{msg}");
    show_status(world, msg);
}

/// The status bar's line without a Console entry: for something that
/// repeats (a build's seconds), where the Console would fill with it.
pub fn show_status(world: &mut World, msg: impl Into<String>) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    world.resource_mut::<EditorState>().status = Some((msg.into(), now));
}

#[cfg(test)]
mod game_aspect_tests {
    use super::*;

    #[test]
    fn fit_letterboxes_and_keeps_fixed_sizes_exact() {
        let area = Rect::new(0.0, 0.0, 1000.0, 1000.0);
        assert_eq!(GameAspect::Free.fit(area, 1.0), (area, None));
        let (r, _) = GameAspect::Ratio(16, 9).fit(area, 1.0);
        assert_eq!((r.width(), r.height()), (1000.0, 562.5));
        assert_eq!(r.center(), area.center());
        let (r, _) = GameAspect::Ratio(9, 16).fit(area, 1.0);
        assert_eq!((r.width(), r.height()), (562.5, 1000.0));
        // Fits: 1:1 in physical pixels (ppp 2 -> 640x360 points).
        let (r, s) = GameAspect::Fixed(1280, 720).fit(area, 2.0);
        assert_eq!(((r.width(), r.height()), s), ((640.0, 360.0), Some(1.0)));
        // Too big: scaled down to fit.
        let (r, s) = GameAspect::Fixed(1920, 1080).fit(Rect::new(0.0, 0.0, 960.0, 960.0), 1.0);
        assert_eq!(((r.width(), r.height()), s), ((960.0, 540.0), Some(0.5)));
    }

    #[test]
    fn parse_and_label_round_trip() {
        for a in GAME_ASPECTS {
            assert_eq!(GameAspect::parse(&a.label()), Some(*a));
        }
        assert_eq!(GameAspect::parse("free"), Some(GameAspect::Free));
        assert_eq!(GameAspect::parse("1920×1080"), Some(GameAspect::Fixed(1920, 1080)));
        assert_eq!(GameAspect::parse("0:9"), None);
        assert_eq!(GameAspect::parse("banana"), None);
    }
}
