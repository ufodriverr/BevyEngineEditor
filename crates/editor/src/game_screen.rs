//! The game's screen is the Game view, as Unity's `Screen` and
//! `Input.mousePosition` are. While the game's per-frame code runs (the
//! schedules from `StateTransition` to `Update`, playing, standalone mode),
//! the editor window's `Window` reports the Game view's size and a cursor
//! relative to the view's corner (`None` outside it), and the game cameras'
//! viewports start at the window's corner. Game code that sizes its UI from
//! the window (`UiScale = height / 1080`), places UI at the cursor or at
//! `Camera::world_to_viewport`, or bounds its world by the window size then
//! works as in its own window; `Camera::viewport_to_world(cursor)` keeps
//! working, since the cursor and the viewport move together.
//!
//! [`leave_game_screen`] puts the editor's values back before `PostUpdate`
//! (Bevy's layout, transforms and cameras, the editor UI) and before
//! bevy_winit compares the window with its cache in `Last`. Every write
//! bypasses change detection, so nothing reaches the OS window. What the
//! game changed itself carries over: a cursor warp lands on the same spot of
//! the Game view; a resize is dropped with a warning (the editor window is
//! not the game's to resize).
//!
//! Not covered: game systems in `Startup`, `PostUpdate` and `Last` see the
//! editor window.

use bevy::app::MainScheduleOrder;
use bevy::camera::Viewport;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowResolution};

use crate::state::EditorState;

/// Runs right after `PreUpdate`: [`enter_game_screen`].
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EnterGameScreen;

/// Runs right after `Update`: [`leave_game_screen`].
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LeaveGameScreen;

/// What [`enter_game_screen`] replaced, while the game's screen is in.
#[derive(Resource, Default)]
pub struct GameScreen {
    swap: Option<(Entity, WindowSwap, Vec<(Entity, UVec2)>)>,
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

/// Make `window` the Game view `view` (physical pixels): its size, and the
/// cursor relative to its corner (`None` outside it).
pub fn swap_in(window: &mut Window, view: &Viewport) -> WindowSwap {
    let origin = view.physical_position.as_vec2();
    let size = view.physical_size.as_vec2();
    let cursor = window.physical_cursor_position();
    let inside = cursor.map(|c| c - origin).filter(|c| c.x >= 0.0 && c.y >= 0.0 && c.x < size.x && c.y < size.y);
    let resolution = window.resolution.clone();
    window.resolution.set_physical_resolution(view.physical_size.x, view.physical_size.y);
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

/// Add the two schedules around the game's per-frame code. Call from
/// `Plugin::finish` after `profiler::install`, so their cost counts in the
/// PreUpdate and Update phases instead of adding rows.
pub fn install(app: &mut App) {
    app.init_resource::<GameScreen>()
        .init_schedule(EnterGameScreen)
        .init_schedule(LeaveGameScreen)
        .add_systems(EnterGameScreen, enter_game_screen.run_if(editor_runtime::game_code::game_is_running))
        .add_systems(LeaveGameScreen, leave_game_screen);
    let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
    order.insert_after(PreUpdate, EnterGameScreen);
    order.insert_after(Update, LeaveGameScreen);
}

/// The game's screen in (see the module docs).
pub fn enter_game_screen(
    state: Res<EditorState>,
    editor_window: Res<crate::EditorWindow>,
    primary: Query<Entity, With<PrimaryWindow>>,
    mut windows: Query<&mut Window>,
    mut cameras: Query<(Entity, &mut Camera), With<editor_runtime::GameCamera>>,
    mut screen: ResMut<GameScreen>,
) {
    if !state.mode.is_standalone() {
        return;
    }
    let Some(entity) = editor_window.0.or_else(|| primary.iter().next()) else { return };
    let Ok(mut window) = windows.get_mut(entity) else { return };
    let Some(view) = crate::camera::game_viewport(&state, &window) else { return };
    let swap = swap_in(window.bypass_change_detection(), &view);
    let mut moved = Vec::new();
    for (e, mut cam) in &mut cameras {
        if let Some(v) = cam.bypass_change_detection().viewport.as_mut().filter(|v| v.physical_position == view.physical_position) {
            moved.push((e, v.physical_position));
            v.physical_position = UVec2::ZERO;
        }
    }
    screen.swap = Some((entity, swap, moved));
}

/// The editor's window and viewports back (see the module docs).
pub fn leave_game_screen(mut screen: ResMut<GameScreen>, mut windows: Query<&mut Window>, mut cameras: Query<&mut Camera>) {
    let Some((entity, swap, moved)) = screen.swap.take() else { return };
    if let Ok(mut window) = windows.get_mut(entity)
        && swap_out(window.bypass_change_detection(), &swap)
        && !screen.resize_warned
    {
        screen.resize_warned = true;
        warn!("Game code resized the window: ignored in the editor (the Game view is the game's screen)");
    }
    for (e, position) in moved {
        if let Ok(mut cam) = cameras.get_mut(e)
            && let Some(v) = cam.bypass_change_detection().viewport.as_mut()
            && v.physical_position == UVec2::ZERO
        {
            v.physical_position = position;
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
        let swap = swap_in(&mut w, &game_view());
        assert_eq!(w.size(), Vec2::new(928.0, 527.0));
        assert_eq!(w.cursor_position(), Some(Vec2::new(100.0, 103.0)));
        assert!(!swap_out(&mut w, &swap));
        assert_eq!(w.size(), Vec2::new(1600.0, 900.0));
        assert_eq!(w.cursor_position(), Some(Vec2::new(400.0, 200.0)));
    }

    #[test]
    fn a_cursor_outside_the_view_is_none_for_the_game() {
        let mut w = editor_window(Some(Vec2::new(50.0, 50.0)));
        let swap = swap_in(&mut w, &game_view());
        assert_eq!(w.cursor_position(), None);
        swap_out(&mut w, &swap);
        assert_eq!(w.cursor_position(), Some(Vec2::new(50.0, 50.0)));
    }

    #[test]
    fn a_warp_lands_in_the_view_and_a_resize_is_dropped() {
        let mut w = editor_window(Some(Vec2::new(400.0, 200.0)));
        let swap = swap_in(&mut w, &game_view());
        // The game centres the cursor in its screen and asks for 1920x1080.
        w.set_cursor_position(Some(Vec2::new(464.0, 263.0)));
        w.resolution.set_physical_resolution(1920, 1080);
        assert!(swap_out(&mut w, &swap));
        assert_eq!(w.cursor_position(), Some(Vec2::new(764.0, 360.0)));
        assert_eq!(w.size(), Vec2::new(1600.0, 900.0));
    }

    #[test]
    fn hidpi_keeps_the_scale_factor() {
        let mut w = Window { resolution: WindowResolution::new(1600, 900).with_scale_factor_override(2.0), ..default() };
        w.set_physical_cursor_position(Some(bevy::math::DVec2::new(800.0, 400.0)));
        let swap = swap_in(&mut w, &game_view());
        assert_eq!(w.scale_factor(), 2.0);
        assert_eq!(w.size(), Vec2::new(464.0, 263.5));
        assert_eq!(w.cursor_position(), Some(Vec2::new(250.0, 151.5)));
        swap_out(&mut w, &swap);
        assert_eq!(w.physical_cursor_position(), Some(Vec2::new(800.0, 400.0)));
    }
}
