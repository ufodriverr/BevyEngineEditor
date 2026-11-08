//! The game's screen is the Game view, as Unity's `Screen` and
//! `Input.mousePosition` are, and the view shows the game's window scaled to
//! fit, like Unity's Game view at a fixed resolution: the project's window
//! height (`project.ron`) or the aspect menu's fixed resolution, at the
//! view's aspect. That size is published as `GameScreenSize`, which a game's
//! window-sized 2D camera is measured against.
//!
//! - **Game code** (the schedules from `StateTransition` to `Update`,
//!   playing, standalone mode): the editor window's `Window` reports that
//!   window (the Game view's pixels with a scale factor of view height / game
//!   height) and a cursor relative to the view's corner (`None` outside it);
//!   the game cameras' viewports start at the window's corner and their
//!   targets have the same scale. Game code that sizes its UI from the
//!   window (`UiScale = height / 1080`), places UI at the cursor or at
//!   `Camera::world_to_viewport`, or bounds its world by the window size then
//!   works as in its own window; `Camera::viewport_to_world(cursor)` keeps
//!   working, since the cursor and the viewport move together.
//!   [`leave_game_screen`] puts the editor's values back before `PostUpdate`.
//! - **The game's UI** (`PostUpdate`, after Bevy computed the cameras, until
//!   `Last`): the game cameras' targets have the game's scale, so bevy_ui
//!   lays the UI out for the game's window and it shows scaled, as the
//!   player would see it. Bevy's `camera_system`, UI picking and rendering
//!   see the real values.
//!
//! Every write bypasses change detection, so nothing reaches the OS window
//! (bevy_winit compares the window with its cache in `Last`). Of what the
//! game changes on its `Window`, IME carries over and a cursor warp lands on
//! the same spot of the Game view; the rest (resolution, fullscreen, title,
//! decorations, minimize…) is dropped with a warning naming the fields: the
//! editor window is not
//! the game's. (The cursor's lock and visibility are `CursorOptions`, which
//! the Game view focus gates.)
//!
//! - **The editor's own entities** ([`EditorView`]: its cameras, grid and
//!   axes, asset preview) carry [`HiddenFromGame`], a disabling component,
//!   while game code runs, so a game's `Single<&Camera>`, its loop over
//!   `With<Camera3d>` or its despawn of `With<Camera>` sees only its own (also
//!   when the editor is attached to a game). The editor's per-frame systems
//!   run in [`EditorUpdate`], after [`LeaveGameScreen`], where its window and
//!   entities are back.
//!
//! Not covered: game systems in `Startup`, `PostUpdate` and `Last` see the
//! editor window and entities.

use bevy::app::MainScheduleOrder;
use bevy::camera::Viewport;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use bevy::reflect::structs::Struct;
use bevy::window::{MonitorSelection, PrimaryWindow, WindowMode};

use crate::state::{EditorState, GameAspect};
use editor_runtime::{EditorView, HiddenFromGame};

/// Runs right after `PreUpdate`: [`enter_game_screen`].
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EnterGameScreen;

/// Runs right after `Update`: [`leave_game_screen`].
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LeaveGameScreen;

/// The editor's per-frame systems (camera controls, picking, Scene view
/// helpers…): right after [`LeaveGameScreen`], so they see the editor's
/// window and [`EditorView`] entities, and the game's `Update` is done.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EditorUpdate;

/// What [`enter_game_screen`] and [`scale_game_view`] replaced, while in.
#[derive(Resource, Default)]
pub struct GameScreen {
    /// The window and the game cameras' (viewport corner, target scale).
    swap: Option<(Entity, WindowSwap, Vec<(Entity, UVec2, f32)>)>,
    /// The game cameras' target scales during the UI passes.
    scaled: Vec<(Entity, f32)>,
    /// Window fields already warned about.
    warned: bevy::platform::collections::HashSet<String>,
}

/// The editor's window the game's screen replaced.
#[derive(Clone, Debug)]
pub struct WindowSwap {
    /// The editor's window before the swap.
    editor: Window,
    /// The game's window as [`swap_in`] wrote it (what the game changed
    /// is the difference).
    written: Window,
    /// The Game view's corner, physical pixels.
    origin: Vec2,
}

/// What game code may change on the editor's window too: IME. (`internal`
/// holds the cursor position, carried as a warp, and minimize / maximize /
/// drag requests, dropped.) `mode` is a request: fullscreen maximizes the
/// Game view, windowed restores it ([`fullscreen_request`]).
const GAME_OWNED: &[&str] = &["ime_enabled", "ime_position", "internal", "mode"];

/// The game switched fullscreen (`Some(true)`) or back to a window
/// (`Some(false)`) during its frame: in the editor the Game view is its
/// screen, so the view is maximized / restored. Read before [`swap_out`].
pub fn fullscreen_request(window: &Window, swap: &WindowSwap) -> Option<bool> {
    (window.mode != swap.written.mode).then(|| window.mode != WindowMode::Windowed)
}

/// Physical pixels per pixel of the game's window in the Game view `view`:
/// the aspect menu's fixed resolution, else the project's window height
/// `resolution`, scaled to the view's height.
pub fn game_scale(aspect: GameAspect, resolution: UVec2, view: &Viewport) -> f32 {
    let height = match aspect {
        GameAspect::Fixed(_, h) => h,
        _ => resolution.y,
    };
    view.physical_size.y as f32 / height.max(1) as f32
}

/// Make `window` the game's window in the Game view `view` (physical
/// pixels): the view's pixels at `scale` physical pixels per window pixel,
/// the cursor relative to its corner (`None` outside it), fullscreen while
/// the Game view is maximized (`fullscreen`).
pub fn swap_in(window: &mut Window, view: &Viewport, scale: f32, fullscreen: bool) -> WindowSwap {
    let origin = view.physical_position.as_vec2();
    let size = view.physical_size.as_vec2();
    let cursor = window.physical_cursor_position();
    let inside = cursor.map(|c| c - origin).filter(|c| c.x >= 0.0 && c.y >= 0.0 && c.x < size.x && c.y < size.y);
    let editor = window.clone();
    window.resolution.set_physical_resolution(view.physical_size.x, view.physical_size.y);
    window.resolution.set_scale_factor_override(Some(scale));
    window.set_physical_cursor_position(inside.map(|c| c.as_dvec2()));
    window.mode = if fullscreen { WindowMode::BorderlessFullscreen(MonitorSelection::Current) } else { WindowMode::Windowed };
    WindowSwap { editor, written: window.clone(), origin }
}

/// Put the editor's window back (see the module docs): what game code
/// changed is dropped except [`GAME_OWNED`] and a cursor warp, which lands
/// on the same spot of the Game view. Returns the dropped fields the game
/// changed.
pub fn swap_out(window: &mut Window, swap: &WindowSwap) -> Vec<String> {
    let dropped: Vec<String> = (0..swap.written.field_len())
        .filter_map(|i| {
            let name = swap.written.name_at(i)?;
            let changed = swap.written.field_at(i)?.reflect_partial_eq(window.field_at(i)?) == Some(false);
            (changed && !GAME_OWNED.contains(&name)).then(|| name.to_string())
        })
        .collect();
    let now = window.physical_cursor_position();
    let cursor = if now != swap.written.physical_cursor_position() {
        now.map(|c| c + swap.origin)
    } else {
        swap.editor.physical_cursor_position()
    };
    // An IME box the game placed, from its window's pixels to the editor's.
    let ime_position = if window.ime_position != swap.written.ime_position {
        (window.ime_position * window.scale_factor() + swap.origin) / swap.editor.scale_factor()
    } else {
        swap.editor.ime_position
    };
    let game = std::mem::replace(window, swap.editor.clone());
    // `mode` is a request (fullscreen_request), not the editor window's.
    window.ime_enabled = game.ime_enabled;
    window.ime_position = ime_position;
    window.set_physical_cursor_position(cursor.map(|c| c.as_dvec2()));
    dropped
}

/// Add the two schedules around the game's per-frame code and the scale of
/// the game's UI. Call from `Plugin::finish` after `profiler::install`, so
/// their cost counts in the PreUpdate and Update phases instead of adding
/// rows.
pub fn install(app: &mut App) {
    app.init_resource::<GameScreen>()
        .init_schedule(EnterGameScreen)
        .init_schedule(LeaveGameScreen)
        .add_systems(EnterGameScreen, (enter_game_screen, hide_editor_view).run_if(game_runs_this_frame))
        .add_systems(LeaveGameScreen, (leave_game_screen, show_editor_view))
        .add_systems(
            PostUpdate,
            scale_game_view.in_set(bevy::camera::CameraUpdateSystems).after(bevy::render::camera::camera_system),
        )
        .add_systems(Last, unscale_game_view)
        .add_systems(EditorUpdate, publish_game_screen_size);
    let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
    order.insert_after(PreUpdate, EnterGameScreen);
    order.insert_after(Update, LeaveGameScreen);
    order.insert_after(LeaveGameScreen, EditorUpdate);
}

/// Whether the game's per-frame code runs this frame: playing, or about to
/// (Play, Resume and Step set the next state, which `StateTransition` applies
/// after [`EnterGameScreen`]; without this, the first frame of Play ran the
/// game against the editor's window and cameras).
pub fn game_runs_this_frame(
    state: Option<Res<State<editor_runtime::SimulationState>>>,
    next: Option<Res<NextState<editor_runtime::SimulationState>>>,
) -> bool {
    match next.as_deref() {
        Some(NextState::Pending(s) | NextState::PendingIfNeq(s)) => *s == editor_runtime::SimulationState::Playing,
        _ => editor_runtime::game_code::game_is_running(state),
    }
}

/// The editor's own entities out of game code's queries (see the module docs).
pub fn hide_editor_view(mut commands: Commands, view: Query<Entity, With<EditorView>>) {
    for e in &view {
        commands.entity(e).insert(HiddenFromGame);
    }
}

/// ... and back for the editor and Bevy's own passes.
pub fn show_editor_view(mut commands: Commands, hidden: Query<Entity, With<HiddenFromGame>>) {
    for e in &hidden {
        commands.entity(e).remove::<HiddenFromGame>();
    }
}

/// The window the game cameras render into and the Game view's rect in it
/// with the game's scale (standalone mode, editor shown).
fn game_view(
    state: &EditorState,
    editor_window: &crate::EditorWindow,
    primary: &Query<Entity, With<PrimaryWindow>>,
    resolution: Option<&editor_runtime::project::GameResolution>,
    window: impl Fn(Entity) -> Option<Viewport>,
) -> Option<(Entity, Viewport, f32)> {
    if !state.mode.is_standalone() {
        return None;
    }
    let entity = editor_window.0.or_else(|| primary.iter().next())?;
    let view = window(entity)?;
    let scale = game_scale(state.game_aspect, resolution.copied().unwrap_or_default().0, &view);
    Some((entity, view, scale))
}

/// Give a camera's target `scale` physical pixels per logical pixel; the
/// real one is returned. `None` before Bevy computed the target.
fn set_target_scale(cam: &mut Camera, scale: f32) -> Option<f32> {
    let info = cam.computed.target_info.as_mut()?;
    Some(std::mem::replace(&mut info.scale_factor, scale))
}

/// The game's screen in (see the module docs).
#[allow(clippy::too_many_arguments)]
pub fn enter_game_screen(
    state: Res<EditorState>,
    editor_window: Res<crate::EditorWindow>,
    primary: Query<Entity, With<PrimaryWindow>>,
    resolution: Option<Res<editor_runtime::project::GameResolution>>,
    mut windows: Query<&mut Window>,
    mut cameras: Query<(Entity, &mut Camera), With<editor_runtime::GameCamera>>,
    mut screen: ResMut<GameScreen>,
    ui: Option<Res<crate::ui::EditorUiState>>,
) {
    let found = game_view(&state, &editor_window, &primary, resolution.as_deref(), |e| {
        windows.get(e).ok().and_then(|w| crate::camera::game_viewport(&state, w))
    });
    let Some((entity, view, scale)) = found else { return };
    let Ok(mut window) = windows.get_mut(entity) else { return };
    let fullscreen = ui.is_some_and(|u| u.maximized.is_some());
    let swap = swap_in(window.bypass_change_detection(), &view, scale, fullscreen);
    let mut moved = Vec::new();
    for (e, mut cam) in &mut cameras {
        let cam = cam.bypass_change_detection();
        let Some(v) = cam.viewport.as_mut().filter(|v| v.physical_position == view.physical_position) else { continue };
        let position = std::mem::replace(&mut v.physical_position, UVec2::ZERO);
        let real = set_target_scale(cam, scale).unwrap_or(scale);
        moved.push((e, position, real));
    }
    screen.swap = Some((entity, swap, moved));
}

/// The Game view's size at the game's scale, for window-sized game cameras
/// ([`editor_runtime::project::GameScreenSize`]); kept while the view is hidden.
pub fn publish_game_screen_size(
    state: Res<EditorState>,
    editor_window: Res<crate::EditorWindow>,
    primary: Query<Entity, With<PrimaryWindow>>,
    resolution: Option<Res<editor_runtime::project::GameResolution>>,
    windows: Query<&Window>,
    current: Option<Res<editor_runtime::project::GameScreenSize>>,
    mut commands: Commands,
) {
    let found = game_view(&state, &editor_window, &primary, resolution.as_deref(), |e| {
        windows.get(e).ok().and_then(|w| crate::camera::game_viewport(&state, w))
    });
    let Some((_, view, scale)) = found else { return };
    let size = (view.physical_size.as_vec2() / scale).round();
    if size.min_element() >= 1.0 && current.is_none_or(|c| c.0 != size) {
        commands.insert_resource(editor_runtime::project::GameScreenSize(size));
    }
}

/// The editor's window and cameras back (see the module docs).
pub fn leave_game_screen(
    mut screen: ResMut<GameScreen>,
    mut windows: Query<&mut Window>,
    mut cameras: Query<&mut Camera>,
    requests: Option<ResMut<crate::ui::UiRequests>>,
) {
    let Some((entity, swap, moved)) = screen.swap.take() else { return };
    if let Ok(mut window) = windows.get_mut(entity) {
        if let Some(on) = fullscreen_request(&window, &swap)
            && let Some(mut requests) = requests
        {
            requests.0.push(crate::ui::UiRequest::GameFullscreen(on));
        }
        let dropped = swap_out(window.bypass_change_detection(), &swap);
        let new: Vec<String> = dropped.into_iter().filter(|f| screen.warned.insert(f.clone())).collect();
        if !new.is_empty() {
            warn!(
                "Game code changed the window's {}: ignored in the editor (the Game view is the game's window; the player applies it)",
                new.join(", ")
            );
        }
    }
    for (e, position, real) in moved {
        let Ok(mut cam) = cameras.get_mut(e) else { continue };
        let cam = cam.bypass_change_detection();
        set_target_scale(cam, real);
        if let Some(v) = cam.viewport.as_mut()
            && v.physical_position == UVec2::ZERO
        {
            v.physical_position = position;
        }
    }
}

/// PostUpdate, right after Bevy's `camera_system` (in its set, so bevy_ui
/// and the HUD read the result): the game cameras' targets get the game's
/// scale for the UI passes (see the module docs), and so does the Scene
/// view's UI camera (its frame is the game's window too).
#[allow(clippy::too_many_arguments)]
pub fn scale_game_view(
    state: Res<EditorState>,
    editor_window: Res<crate::EditorWindow>,
    primary: Query<Entity, With<PrimaryWindow>>,
    resolution: Option<Res<editor_runtime::project::GameResolution>>,
    windows: Query<&Window>,
    mut cameras: Query<(Entity, &mut Camera), With<editor_runtime::GameCamera>>,
    mut scene_ui: Query<(Entity, &mut Camera), (With<crate::camera::SceneUiCamera>, Without<editor_runtime::GameCamera>)>,
    mut screen: ResMut<GameScreen>,
) {
    let game_resolution = resolution.as_deref().copied().unwrap_or_default().0;
    for (e, mut cam) in &mut scene_ui {
        let cam = cam.bypass_change_detection();
        if cam.is_active
            && let Some(frame) = cam.viewport.clone()
            && let Some(real) = set_target_scale(cam, game_scale(state.game_aspect, game_resolution, &frame))
        {
            screen.scaled.push((e, real));
        }
    }
    let found = game_view(&state, &editor_window, &primary, resolution.as_deref(), |e| {
        windows.get(e).ok().and_then(|w| crate::camera::game_viewport(&state, w))
    });
    let Some((_, view, scale)) = found else { return };
    for (e, mut cam) in &mut cameras {
        let cam = cam.bypass_change_detection();
        if cam.viewport.as_ref().is_some_and(|v| v.physical_size == view.physical_size)
            && let Some(real) = set_target_scale(cam, scale)
        {
            screen.scaled.push((e, real));
        }
    }
}

/// Last: the game cameras' real target scales back, before rendering and
/// the next frame's `camera_system` read them.
pub fn unscale_game_view(mut screen: ResMut<GameScreen>, mut cameras: Query<&mut Camera>) {
    for (e, real) in std::mem::take(&mut screen.scaled) {
        if let Ok(mut cam) = cameras.get_mut(e) {
            set_target_scale(cam.bypass_change_detection(), real);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::window::WindowResolution;

    #[test]
    fn game_queries_skip_the_editors_view_while_it_is_hidden() {
        let mut world = World::new();
        editor_runtime::register_hidden_from_game(&mut world);
        let editor_cam = world.spawn((EditorView, Camera::default())).id();
        let game_cam = world.spawn(Camera::default()).id();
        let particles = world.spawn((editor_runtime::EditorOnly, Transform::default())).id();
        world.entity_mut(editor_cam).insert(HiddenFromGame);
        // A game's `Single<&Camera>` / `With<Camera>` despawn sees one camera.
        let cams: Vec<Entity> = world.query_filtered::<Entity, With<Camera>>().iter(&world).collect();
        assert_eq!(cams, vec![game_cam]);
        // Other editor-only entities (particle meshes) stay visible.
        let editor_only: Vec<Entity> = world.query_filtered::<Entity, With<editor_runtime::EditorOnly>>().iter(&world).collect();
        assert_eq!(editor_only, vec![particles]);
        // Editor code that runs meanwhile asks for them.
        let all = world.query_filtered::<Entity, (With<Camera>, bevy::ecs::query::Allow<HiddenFromGame>)>().iter(&world).count();
        assert_eq!(all, 2);
        world.entity_mut(editor_cam).remove::<HiddenFromGame>();
        assert_eq!(world.query_filtered::<Entity, With<Camera>>().iter(&world).count(), 2);
    }

    fn editor_window(cursor: Option<Vec2>) -> Window {
        let mut w = Window { resolution: WindowResolution::new(1600, 900), ..default() };
        w.set_physical_cursor_position(cursor.map(|c| c.as_dvec2()));
        w
    }

    fn game_view() -> Viewport {
        Viewport { physical_position: UVec2::new(300, 97), physical_size: UVec2::new(928, 527), ..default() }
    }

    #[test]
    fn a_maximized_game_view_is_a_fullscreen_window() {
        let mut w = editor_window(None);
        let swap = swap_in(&mut w, &game_view(), 1.0, true);
        assert_ne!(w.mode, WindowMode::Windowed);
        w.mode = WindowMode::Windowed;
        assert_eq!(fullscreen_request(&w, &swap), Some(false), "back to a window restores the layout");
        assert!(swap_out(&mut w, &swap).is_empty());
    }

    #[test]
    fn the_game_sees_the_game_view() {
        let mut w = editor_window(Some(Vec2::new(400.0, 200.0)));
        let swap = swap_in(&mut w, &game_view(), 1.0, false);
        assert_eq!(w.size(), Vec2::new(928.0, 527.0));
        assert_eq!(w.cursor_position(), Some(Vec2::new(100.0, 103.0)));
        assert!(swap_out(&mut w, &swap).is_empty());
        assert_eq!(w.size(), Vec2::new(1600.0, 900.0));
        assert_eq!(w.cursor_position(), Some(Vec2::new(400.0, 200.0)));
    }

    #[test]
    fn a_cursor_outside_the_view_is_none_for_the_game() {
        let mut w = editor_window(Some(Vec2::new(50.0, 50.0)));
        let swap = swap_in(&mut w, &game_view(), 1.0, false);
        assert_eq!(w.cursor_position(), None);
        swap_out(&mut w, &swap);
        assert_eq!(w.cursor_position(), Some(Vec2::new(50.0, 50.0)));
    }

    #[test]
    fn a_warp_lands_in_the_view_and_a_resize_is_dropped() {
        let mut w = editor_window(Some(Vec2::new(400.0, 200.0)));
        let swap = swap_in(&mut w, &game_view(), 1.0, false);
        // The game centres the cursor in its screen and asks for 1920x1080.
        w.set_cursor_position(Some(Vec2::new(464.0, 263.0)));
        w.resolution.set_physical_resolution(1920, 1080);
        assert_eq!(swap_out(&mut w, &swap), vec!["resolution".to_string()]);
        assert_eq!(w.cursor_position(), Some(Vec2::new(764.0, 360.0)));
        assert_eq!(w.size(), Vec2::new(1600.0, 900.0));
    }

    #[test]
    fn fullscreen_is_a_request_decorations_are_dropped_and_ime_kept() {
        let mut w = editor_window(Some(Vec2::new(400.0, 200.0)));
        let swap = swap_in(&mut w, &game_view(), 1.0, false);
        // Dungeonborne's settings: borderless fullscreen; a chat box with IME.
        w.mode = WindowMode::BorderlessFullscreen(bevy::window::MonitorSelection::Current);
        w.decorations = false;
        w.title = "My Game".into();
        w.ime_enabled = true;
        w.ime_position = Vec2::new(10.0, 20.0);
        assert_eq!(fullscreen_request(&w, &swap), Some(true), "fullscreen maximizes the Game view");
        let mut dropped = swap_out(&mut w, &swap);
        dropped.sort();
        assert_eq!(dropped, vec!["decorations".to_string(), "title".into()]);
        assert_eq!(w.mode, WindowMode::Windowed);
        assert!(w.decorations);
        assert_eq!(w.title, Window::default().title);
        assert!(w.ime_enabled);
        assert_eq!(w.ime_position, Vec2::new(310.0, 117.0));
    }

    #[test]
    fn the_game_sees_its_window_scaled_into_the_view() {
        // A 1280x720 project in a 527 px high view: 720 high at 527/720.
        let scale = game_scale(GameAspect::Free, UVec2::new(1280, 720), &game_view());
        let mut w = editor_window(Some(Vec2::new(400.0, 200.0)));
        let swap = swap_in(&mut w, &game_view(), scale, false);
        assert!((w.height() - 720.0).abs() < 1e-3);
        assert!((w.width() - 928.0 * 720.0 / 527.0).abs() < 1e-2);
        let c = w.cursor_position().unwrap();
        assert!((c - Vec2::new(100.0, 103.0) / scale).length() < 1e-3);
        assert!(swap_out(&mut w, &swap).is_empty());
        assert_eq!(w.scale_factor(), 1.0);
        assert_eq!(w.size(), Vec2::new(1600.0, 900.0));
    }

    #[test]
    fn a_fixed_resolution_sets_the_game_height() {
        let view = game_view();
        assert_eq!(game_scale(GameAspect::Fixed(1920, 1080), UVec2::new(1280, 720), &view), 527.0 / 1080.0);
        assert_eq!(game_scale(GameAspect::Ratio(16, 9), UVec2::new(1280, 720), &view), 527.0 / 720.0);
    }

    #[test]
    fn hidpi_keeps_the_view_pixels() {
        let mut w = Window { resolution: WindowResolution::new(1600, 900).with_scale_factor_override(2.0), ..default() };
        w.set_physical_cursor_position(Some(bevy::math::DVec2::new(800.0, 400.0)));
        let swap = swap_in(&mut w, &game_view(), 527.0 / 720.0, false);
        assert_eq!(w.physical_size(), UVec2::new(928, 527));
        swap_out(&mut w, &swap);
        assert_eq!(w.scale_factor(), 2.0);
        assert_eq!(w.physical_cursor_position(), Some(Vec2::new(800.0, 400.0)));
    }
}
