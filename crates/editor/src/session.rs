//! Editor session: the editor camera, the last open scene, script breakpoints
//! and the editor window's position / size / maximized state are restored on the next start
//! (like Unity reopening where you left off), and so are the panel layout
//! (`ui::layout`) and the Scene view's tool settings. The first start opens
//! the window maximized, so it never ends up under the taskbar.
//!
//! Standalone: `<project>/.editor/session.ron`. Attached: a file per game
//! working directory under the user config folder
//! (`%APPDATA%/BevyEditor/sessions/` on Windows, `~/.config/BevyEditor/` elsewhere),
//! so nothing is written into the game's folder.

use std::path::PathBuf;

use bevy::ecs::system::NonSendMarker;
use bevy::prelude::*;
use bevy::window::{Monitor, PrimaryWindow, WindowPosition};
use serde::{Deserialize, Serialize};

use crate::camera::EditorCamera;
use crate::state::{EditorMode, EditorState};

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Session {
    version: u32,
    camera: Option<CameraPose>,
    /// Scene file relative to the assets folder (standalone).
    scene: Option<String>,
    #[serde(default)]
    window: Option<WindowPose>,
    /// Console Clear on Play / Error Pause.
    #[serde(default)]
    console: Option<ConsoleOptions>,
    /// Game view aspect / Maximize On Play / Stats.
    #[serde(default)]
    game_view: Option<GameViewOptions>,
    /// Script breakpoints: (script relative to assets, 1-based line).
    #[serde(default)]
    breakpoints: Vec<(String, u32)>,
    /// Conditions and log messages: (script, line, condition, log).
    #[serde(default)]
    breakpoint_options: Vec<(String, u32, Option<String>, Option<String>)>,
    /// Where the panels are (see `ui::layout`).
    #[serde(default)]
    layout: Option<crate::ui::layout::LayoutNode>,
    /// The Scene view's Pivot / Center, Global / Local and snapping.
    #[serde(default)]
    scene_tools: Option<SceneTools>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
struct SceneTools {
    local: bool,
    center: bool,
    snapping: bool,
    snap_move: f32,
    snap_rotate: f32,
    snap_scale: f32,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
struct GameViewOptions {
    aspect: String,
    maximize_on_play: bool,
    stats: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
struct ConsoleOptions {
    clear_on_play: bool,
    error_pause: bool,
}

/// The editor window: outer position and inner size in physical pixels (the
/// last un-maximized rect), plus whether it was maximized.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
struct WindowPose {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

/// The editor window's pose, read from winit twice a second ([`track_window`]).
#[derive(Resource, Default)]
pub struct TrackedWindow(Option<WindowPose>);

/// The window the editor draws in, if it owns one (not the game's window in overlay mode).
fn editor_window_entity(world: &mut World) -> Option<Entity> {
    if world.get_resource::<crate::EditorOverlay>().is_some_and(|o| o.0) {
        return None;
    }
    if let Some(e) = world.get_resource::<crate::EditorWindow>().and_then(|w| w.0) {
        return Some(e);
    }
    world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next()
}

/// Update (main thread, for winit): remember the window's position, size and
/// maximized state. Minimized windows are not recorded.
pub fn track_window(
    _main_thread: NonSendMarker,
    time: Res<Time<Real>>,
    mut last: Local<f64>,
    mut tracked: ResMut<TrackedWindow>,
    overlay: Option<Res<crate::EditorOverlay>>,
    editor_window: Option<Res<crate::EditorWindow>>,
    primary: Query<Entity, With<PrimaryWindow>>,
    background: Option<Res<crate::BackgroundWindow>>,
) {
    let now = time.elapsed_secs_f64();
    if now - *last < 0.5 || overlay.is_some_and(|o| o.0) || background.is_some() {
        return;
    }
    *last = now;
    let Some(entity) = editor_window.and_then(|w| w.0).or_else(|| primary.iter().next()) else { return };
    bevy::winit::WINIT_WINDOWS.with_borrow(|windows| {
        let Some(w) = windows.get_window(entity) else { return };
        if w.is_minimized() == Some(true) {
            return;
        }
        let maximized = w.is_maximized();
        let pose = match (maximized, tracked.0) {
            // Keep the normal rect while maximized, so un-maximizing after a restart works.
            (true, Some(prev)) => WindowPose { maximized: true, ..prev },
            _ => {
                let Ok(pos) = w.outer_position() else { return };
                let size = w.inner_size();
                WindowPose { x: pos.x, y: pos.y, width: size.width, height: size.height, maximized }
            }
        };
        if tracked.0 != Some(pose) {
            tracked.0 = Some(pose);
        }
    });
}

/// Startup: put the window where it was, or maximize it (first start, or the
/// saved rect is no longer on any monitor).
fn restore_window(world: &mut World, pose: Option<WindowPose>) {
    if world.contains_resource::<crate::BackgroundWindow>() {
        // Maximizing would activate the window; keep the saved pose as it is.
        world.insert_resource(TrackedWindow(pose));
        return;
    }
    let Some(entity) = editor_window_entity(world) else { return };
    let attached_window = world.get_resource::<crate::EditorWindow>().is_some_and(|w| w.0.is_some());
    let monitors: Vec<(IVec2, UVec2)> =
        world.query::<&Monitor>().iter(world).map(|m| (m.physical_position, m.physical_size())).collect();
    let on_screen = |p: &WindowPose| {
        let center = IVec2::new(p.x + p.width as i32 / 2, p.y + p.height as i32 / 2);
        monitors.is_empty()
            || monitors.iter().any(|(pos, size)| {
                center.x >= pos.x && center.y >= pos.y && center.x < pos.x + size.x as i32 && center.y < pos.y + size.y as i32
            })
    };
    let Some(mut window) = world.get_mut::<Window>(entity) else { return };
    match pose {
        Some(p) if on_screen(&p) => {
            window.position = WindowPosition::At(IVec2::new(p.x, p.y));
            window.resolution.set_physical_resolution(p.width.max(640), p.height.max(400));
            if p.maximized {
                window.set_maximized(true);
            }
        }
        // A second editor window next to a game: centred, the game stays visible.
        _ if attached_window => window.position = WindowPosition::Centered(bevy::window::MonitorSelection::Primary),
        _ => window.set_maximized(true),
    }
    if let Some(p) = pose {
        world.insert_resource(TrackedWindow(Some(p)));
    }
}

#[derive(Serialize, Deserialize, Clone, Copy)]
struct CameraPose {
    pivot: [f32; 3],
    distance: f32,
    yaw: f32,
    pitch: f32,
    fly_speed: f32,
    /// The 2D Scene view: on, its centre and height (0 in older sessions).
    #[serde(default)]
    two_d: bool,
    #[serde(default)]
    center_2d: [f32; 2],
    #[serde(default)]
    height_2d: f32,
    /// Iso (orthographic) 3D view.
    #[serde(default)]
    ortho: bool,
}

/// What was restored at startup (used to skip the automatic "frame scene").
#[derive(Resource, Default)]
pub struct SessionState {
    pub restored_camera: bool,
    last_saved: String,
    last_check: f64,
    /// The last layout seen (a save from inside the UI pass can't read it).
    layout: Option<crate::ui::layout::LayoutNode>,
}

pub fn session_path(state: &EditorState) -> Option<PathBuf> {
    match &state.mode {
        EditorMode::Standalone { project_dir, .. } => Some(project_dir.join(".editor").join("session.ron")),
        EditorMode::Attached => {
            let base = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
            let cwd = std::env::current_dir().ok()?;
            let key: String = cwd
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '_' })
                .collect();
            Some(base.join("BevyEditor").join("sessions").join(format!("{key}.ron")))
        }
    }
}

fn load(state: &EditorState) -> Option<Session> {
    let text = std::fs::read_to_string(session_path(state)?).ok()?;
    match ron::from_str::<Session>(&text) {
        Ok(s) if s.version == VERSION => Some(s),
        Ok(_) => None,
        Err(e) => {
            warn!("ignoring unreadable editor session: {e}");
            None
        }
    }
}

/// The scene to open at startup instead of the project's startup scene.
pub fn last_scene(world: &World) -> Option<PathBuf> {
    let state = world.resource::<EditorState>();
    let rel = load(state)?.scene?;
    let EditorMode::Standalone { project_dir, .. } = &state.mode else { return None };
    let path = editor_runtime::project::assets_dir(project_dir).join(rel);
    path.exists().then_some(path)
}

/// PostStartup (after the editor camera exists): restore the window and the camera.
pub fn restore_session(world: &mut World) {
    let session = load(world.resource::<EditorState>());
    restore_window(world, session.as_ref().and_then(|s| s.window));
    let Some(session) = session else { return };
    if let Some(g) = &session.game_view {
        let mut st = world.resource_mut::<EditorState>();
        st.game_aspect = crate::state::GameAspect::parse(&g.aspect).unwrap_or_default();
        st.maximize_on_play = g.maximize_on_play;
        st.game_stats = g.stats;
    }
    if !session.breakpoints.is_empty()
        && let Some(assets) = world.resource::<EditorState>().mode.assets_dir()
    {
        let mut b = world.get_resource_or_insert_with(editor_runtime::script_debug::ScriptBreakpoints::default);
        for (script, line) in &session.breakpoints {
            if assets.join(script).is_file() {
                b.set(script, *line, true);
            }
        }
        for (script, line, condition, log) in &session.breakpoint_options {
            if b.has(script, *line) {
                b.set_options(script, *line, editor_runtime::script_debug::BreakpointOptions::new(condition.clone(), log.clone()));
            }
        }
    }
    if let Some(c) = session.console {
        let mut prefs = world.get_resource_or_insert_with(crate::log_capture::ConsolePrefs::default);
        prefs.clear_on_play = c.clear_on_play;
        prefs.error_pause = c.error_pause;
    }
    if let Some(layout) = &session.layout
        && let Some(dock) = crate::ui::layout::build(layout)
        && let Some(mut ui) = world.get_resource_mut::<crate::ui::EditorUiState>()
    {
        ui.dock = dock;
    }
    if let Some(t) = session.scene_tools {
        let mut st = world.resource_mut::<EditorState>();
        st.local_space = t.local;
        st.pivot_center = t.center;
        st.snapping = t.snapping;
        st.snap_translate = t.snap_move.max(0.001);
        st.snap_rotate_degrees = t.snap_rotate.max(0.1);
        st.snap_scale = t.snap_scale.max(0.001);
    }
    if let Some(pose) = session.camera {
        let mut q = world.query::<&mut EditorCamera>();
        for mut cam in q.iter_mut(world) {
            cam.pivot = Vec3::from_array(pose.pivot);
            cam.distance = pose.distance.max(0.05);
            cam.yaw = pose.yaw;
            cam.pitch = pose.pitch;
            cam.fly_speed = pose.fly_speed;
            cam.ortho = pose.ortho;
            if pose.height_2d > 0.0 {
                cam.view_2d = crate::camera::View2d { center: Vec2::from_array(pose.center_2d), height: pose.height_2d };
            }
        }
        world.resource_mut::<EditorState>().scene_2d = pose.two_d;
        world.get_resource_or_insert_with(SessionState::default).restored_camera = true;
        crate::project_ops::cancel_pending_frame(world);
    }
}

fn snapshot(world: &mut World) -> Option<String> {
    // (While a prefab is open in Prefab Mode: the scene it was opened from.)
    let scene_path = crate::prefab_mode::scene_path(world);
    let state = world.resource::<EditorState>();
    let scene = match (&state.mode, &scene_path) {
        (EditorMode::Standalone { project_dir, .. }, Some(p)) => p
            .strip_prefix(editor_runtime::project::assets_dir(project_dir))
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/")),
        _ => None,
    };
    let two_d = world.resource::<EditorState>().scene_2d;
    let camera = world.query::<&EditorCamera>().iter(world).next().map(|c| CameraPose {
        pivot: c.pivot.to_array(),
        distance: c.distance,
        yaw: c.yaw,
        pitch: c.pitch,
        fly_speed: c.fly_speed,
        two_d,
        center_2d: c.view_2d.center.to_array(),
        height_2d: c.view_2d.height,
        ortho: c.ortho,
    });
    let window = world.get_resource::<TrackedWindow>().and_then(|t| t.0);
    let console = world
        .get_resource::<crate::log_capture::ConsolePrefs>()
        .map(|p| ConsoleOptions { clear_on_play: p.clear_on_play, error_pause: p.error_pause });
    let game_view = {
        let st = world.resource::<EditorState>();
        Some(GameViewOptions { aspect: st.game_aspect.label(), maximize_on_play: st.maximize_on_play, stats: st.game_stats })
    };
    let bps = world.get_resource::<editor_runtime::script_debug::ScriptBreakpoints>().map(|b| b.all_with_options()).unwrap_or_default();
    let breakpoints = bps.iter().map(|(s, l, _)| (s.clone(), *l)).collect();
    let breakpoint_options =
        bps.into_iter().filter(|(_, _, o)| !o.is_plain()).map(|(s, l, o)| (s, l, o.condition, o.log)).collect();
    let captured = world
        .get_resource::<crate::ui::EditorUiState>()
        .and_then(|u| crate::ui::layout::capture(u.maximized.as_ref().unwrap_or(&u.dock)));
    let layout = {
        let mut st = world.get_resource_or_insert_with(SessionState::default);
        if captured.is_some() {
            st.layout = captured;
        }
        st.layout.clone()
    };
    let scene_tools = {
        let st = world.resource::<EditorState>();
        Some(SceneTools {
            local: st.local_space,
            center: st.pivot_center,
            snapping: st.snapping,
            snap_move: st.snap_translate,
            snap_rotate: st.snap_rotate_degrees,
            snap_scale: st.snap_scale,
        })
    };
    let session =
        Session { version: VERSION, camera, scene, window, console, game_view, breakpoints, breakpoint_options, layout, scene_tools };
    ron::ser::to_string_pretty(&session, ron::ser::PrettyConfig::default()).ok()
}

/// Write the session now (before a restart).
pub fn save_now(world: &mut World) {
    write(world, true);
}

fn write(world: &mut World, force: bool) {
    let Some(text) = snapshot(world) else { return };
    let Some(path) = session_path(world.resource::<EditorState>()) else { return };
    let mut st = world.get_resource_or_insert_with(SessionState::default);
    if !force && st.last_saved == text {
        return;
    }
    st.last_saved = text.clone();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, text) {
        warn!("could not save editor session to {}: {e}", path.display());
    }
}

/// Last: save every few seconds when something changed, and on exit.
pub fn save_session(world: &mut World) {
    let exiting = !world.resource::<Messages<AppExit>>().is_empty();
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let due = {
        let st = world.get_resource_or_insert_with(SessionState::default);
        now - st.last_check > 5.0
    };
    if !(exiting || due) {
        return;
    }
    world.resource_mut::<SessionState>().last_check = now;
    write(world, exiting);
}
