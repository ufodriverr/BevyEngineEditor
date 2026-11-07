//! The game's screen is the Game view, as Unity's `Screen` and
//! `Input.mousePosition` are, and the view shows the game's window scaled to
//! fit, like Unity's Game view at a fixed resolution: the project's window
//! height (`project.ron`, which a 2D camera's size is measured against too)
//! or the aspect menu's fixed resolution, at the view's aspect.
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
//! (bevy_winit compares the window with its cache in `Last`). What the game
//! changed itself carries over: a cursor warp lands on the same spot of the
//! Game view; a resize is dropped with a warning (the editor window is not
//! the game's to resize).
//!
//! Not covered: game systems in `Startup`, `PostUpdate` and `Last` see the
//! editor window.

use bevy::app::MainScheduleOrder;
use bevy::camera::Viewport;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowResolution};

use crate::state::{EditorState, GameAspect};

/// Runs right after `PreUpdate`: [`enter_game_screen`].
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EnterGameScreen;

/// Runs right after `Update`: [`leave_game_screen`].
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LeaveGameScreen;

/// What [`enter_game_screen`] and [`scale_game_view`] replaced, while in.
#[derive(Resource, Default)]
pub struct GameScreen {
    /// The window and the game cameras' (viewport corner, target scale).
    swap: Option<(Entity, WindowSwap, Vec<(Entity, UVec2, f32)>)>,
    /// The game cameras' target scales during the UI passes.
    scaled: Vec<(Entity, f32)>,
    resize_warned: bool,
}

impl GameScreen {
    /// The editor window's own cursor (logical pixels) while the game's
    /// screen is in; `None` when it is not (read the `Window`).
    pub fn editor_cursor(&self, window: Entity) -> Option<Option<Vec2>> {
        let (_, swap, _) = self.swap.as_ref().filter(|(w, ..)| *w == window)?;
        Some(swap.cursor.map(|p| p / swap.resolution.scale_factor()))
    }
}

/// The editor window's values the game's screen replaced.
#[derive(Clone, Debug)]
pub struct WindowSwap {
    resolution: WindowResolution,
    /// Physical pixels.
    cursor: Option<Vec2>,
    /// The Game view's corner, physical pixels.
    origin: Vec2,
    written_resolution: WindowResolution,
    written_cursor: Option<Vec2>,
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
/// and the cursor relative to its corner (`None` outside it).
pub fn swap_in(window: &mut Window, view: &Viewport, scale: f32) -> WindowSwap {
    let origin = view.physical_position.as_vec2();
    let size = view.physical_size.as_vec2();
    let cursor = window.physical_cursor_position();
    let inside = cursor.map(|c| c - origin).filter(|c| c.x >= 0.0 && c.y >= 0.0 && c.x < size.x && c.y < size.y);
    let resolution = window.resolution.clone();
    window.resolution.set_physical_resolution(view.physical_size.x, view.physical_size.y);
    window.resolution.set_scale_factor_override(Some(scale));
    window.set_physical_cursor_position(inside.map(|c| c.as_dvec2()));
    WindowSwap { resolution, cursor, origin, written_resolution: window.resolution.clone(), written_cursor: inside }
}

/// Put the editor window's values back. A cursor the game moved is kept, on
/// the same spot of the Game view. Returns whether the game resized the
/// window (dropped).
pub fn swap_out(window: &mut Window, swap: &WindowSwap) -> bool {
    let resized = window.resolution != swap.written_resolution;
    let now = window.physical_cursor_position();
    let cursor = if now != swap.written_cursor { now.map(|c| c + swap.origin) } else { swap.cursor };
    window.resolution = swap.resolution.clone();
    window.set_physical_cursor_position(cursor.map(|c| c.as_dvec2()));
    resized
}

/// Add the two schedules around the game's per-frame code and the scale of
/// the game's UI. Call from `Plugin::finish` after `profiler::install`, so
/// their cost counts in the PreUpdate and Update phases instead of adding
/// rows.
pub fn install(app: &mut App) {
    app.init_resource::<GameScreen>()
        .init_schedule(EnterGameScreen)
        .init_schedule(LeaveGameScreen)
        .add_systems(EnterGameScreen, enter_game_screen.run_if(editor_runtime::game_code::game_is_running))
        .add_systems(LeaveGameScreen, leave_game_screen)
        .add_systems(
            PostUpdate,
            scale_game_view.in_set(bevy::camera::CameraUpdateSystems).after(bevy::render::camera::camera_system),
        )
        .add_systems(Last, unscale_game_view);
    let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
    order.insert_after(PreUpdate, EnterGameScreen);
    order.insert_after(Update, LeaveGameScreen);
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
) {
    let found = game_view(&state, &editor_window, &primary, resolution.as_deref(), |e| {
        windows.get(e).ok().and_then(|w| crate::camera::game_viewport(&state, w))
    });
    let Some((entity, view, scale)) = found else { return };
    let Ok(mut window) = windows.get_mut(entity) else { return };
    let swap = swap_in(window.bypass_change_detection(), &view, scale);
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

/// The editor's window and cameras back (see the module docs).
pub fn leave_game_screen(mut screen: ResMut<GameScreen>, mut windows: Query<&mut Window>, mut cameras: Query<&mut Camera>) {
    let Some((entity, swap, moved)) = screen.swap.take() else { return };
    if let Ok(mut window) = windows.get_mut(entity)
        && swap_out(window.bypass_change_detection(), &swap)
        && !screen.resize_warned
    {
        screen.resize_warned = true;
        warn!("Game code resized the window: ignored in the editor (the Game view is the game's screen)");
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
/// scale for the UI passes (see the module docs).
pub fn scale_game_view(
    state: Res<EditorState>,
    editor_window: Res<crate::EditorWindow>,
    primary: Query<Entity, With<PrimaryWindow>>,
    resolution: Option<Res<editor_runtime::project::GameResolution>>,
    windows: Query<&Window>,
    mut cameras: Query<(Entity, &mut Camera), With<editor_runtime::GameCamera>>,
    mut screen: ResMut<GameScreen>,
) {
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

    fn editor_window(cursor: Option<Vec2>) -> Window {
        let mut w = Window { resolution: WindowResolution::new(1600, 900), ..default() };
        w.set_physical_cursor_position(cursor.map(|c| c.as_dvec2()));
        w
    }

    fn game_view() -> Viewport {
        Viewport { physical_position: UVec2::new(300, 97), physical_size: UVec2::new(928, 527), ..default() }
    }

    #[test]
    fn the_game_sees_the_game_view() {
        let mut w = editor_window(Some(Vec2::new(400.0, 200.0)));
        let swap = swap_in(&mut w, &game_view(), 1.0);
        assert_eq!(w.size(), Vec2::new(928.0, 527.0));
        assert_eq!(w.cursor_position(), Some(Vec2::new(100.0, 103.0)));
        assert!(!swap_out(&mut w, &swap));
        assert_eq!(w.size(), Vec2::new(1600.0, 900.0));
        assert_eq!(w.cursor_position(), Some(Vec2::new(400.0, 200.0)));
    }

    #[test]
    fn a_cursor_outside_the_view_is_none_for_the_game() {
        let mut w = editor_window(Some(Vec2::new(50.0, 50.0)));
        let swap = swap_in(&mut w, &game_view(), 1.0);
        assert_eq!(w.cursor_position(), None);
        swap_out(&mut w, &swap);
        assert_eq!(w.cursor_position(), Some(Vec2::new(50.0, 50.0)));
    }

    #[test]
    fn a_warp_lands_in_the_view_and_a_resize_is_dropped() {
        let mut w = editor_window(Some(Vec2::new(400.0, 200.0)));
        let swap = swap_in(&mut w, &game_view(), 1.0);
        // The game centres the cursor in its screen and asks for 1920x1080.
        w.set_cursor_position(Some(Vec2::new(464.0, 263.0)));
        w.resolution.set_physical_resolution(1920, 1080);
        assert!(swap_out(&mut w, &swap));
        assert_eq!(w.cursor_position(), Some(Vec2::new(764.0, 360.0)));
        assert_eq!(w.size(), Vec2::new(1600.0, 900.0));
    }

    #[test]
    fn the_game_sees_its_window_scaled_into_the_view() {
        // A 1280x720 project in a 527 px high view: 720 high at 527/720.
        let scale = game_scale(GameAspect::Free, UVec2::new(1280, 720), &game_view());
        let mut w = editor_window(Some(Vec2::new(400.0, 200.0)));
        let swap = swap_in(&mut w, &game_view(), scale);
        assert!((w.height() - 720.0).abs() < 1e-3);
        assert!((w.width() - 928.0 * 720.0 / 527.0).abs() < 1e-2);
        let c = w.cursor_position().unwrap();
        assert!((c - Vec2::new(100.0, 103.0) / scale).length() < 1e-3);
        assert!(!swap_out(&mut w, &swap));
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
        let swap = swap_in(&mut w, &game_view(), 527.0 / 720.0);
        assert_eq!(w.physical_size(), UVec2::new(928, 527));
        swap_out(&mut w, &swap);
        assert_eq!(w.scale_factor(), 2.0);
        assert_eq!(w.physical_cursor_position(), Some(Vec2::new(800.0, 400.0)));
    }
}
