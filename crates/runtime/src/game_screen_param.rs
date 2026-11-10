//! [`GameScreen`]: the game's window and main camera for game code, Unity's
//! `Screen`, `Input.mousePosition`, `Camera.main.ScreenPointToRay` and
//! `WorldToScreenPoint` in one system parameter.
//!
//! In the editor the game's window is the Game view, scaled (docs/GAME_CODE.md,
//! "The Game view is the game's window, scaled"): while the game's systems
//! run (`StateTransition` to `Update`, and the game's own `PostUpdate` /
//! `Last` systems), the primary `Window` reports the game's size and a cursor
//! in its pixels (`None` outside the view), and the game cameras' viewports
//! start at its corner. So reading them as they are is right there and in the
//! player alike; Rhai's `mouse_ray()` reads the same (`editor_scripting`'s
//! `screen_snapshot`) and picks its camera with [`main_camera_rank`].
//!
//! Positions are Bevy's: logical pixels from the window's top left (Unity
//! counts `mousePosition` from the bottom).

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::{EditorOnly, GameCamera};

/// The game's screen for a system:
///
/// ```ignore
/// fn click(mouse: Res<ButtonInput<MouseButton>>, screen: GameScreen, physics: PhysicsQueries) {
///     if mouse.just_pressed(MouseButton::Left)
///         && let Some(ray) = screen.mouse_ray()
///         && let Some(hit) = physics.raycast(ray.origin, *ray.direction, 100.0, &QueryFilter::new())
///     {
///         info!("clicked {}", hit.entity);
///     }
/// }
/// ```
#[derive(SystemParam)]
pub struct GameScreen<'w, 's> {
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    cameras: Query<'w, 's, (Entity, &'static Camera, &'static GlobalTransform, Option<&'static GameCamera>), Without<EditorOnly>>,
}

/// How the main camera is picked (the camera `mouse_ray` uses, Unity's
/// `Camera.main`): the primary `GameCamera` first, then an active camera,
/// then the highest `order` (the one drawn last, on top). The largest wins.
pub fn main_camera_rank(camera: &Camera, game: Option<&GameCamera>) -> (bool, bool, isize) {
    (game.is_some_and(|g| g.primary), camera.is_active, camera.order)
}

impl GameScreen<'_, '_> {
    fn window(&self) -> Option<&Window> {
        self.windows.iter().next()
    }

    /// The main camera and where it is.
    fn main(&self) -> Option<(Entity, &Camera, &GlobalTransform)> {
        self.cameras
            .iter()
            .max_by_key(|(_, camera, _, game)| main_camera_rank(camera, *game))
            .map(|(e, camera, at, _)| (e, camera, at))
    }

    /// The game's main camera (Unity's `Camera.main`), see [`main_camera_rank`];
    /// `None` without a camera.
    pub fn camera(&self) -> Option<Entity> {
        self.main().map(|(e, ..)| e)
    }

    /// The cursor in the game's window (Unity's `Input.mousePosition`, but
    /// from the top left), `None` when it is outside (in the editor: outside
    /// the Game view).
    pub fn cursor(&self) -> Option<Vec2> {
        self.window()?.cursor_position()
    }

    /// The game's window size in logical pixels (Unity's `Screen.width` /
    /// `Screen.height`); zero without a window. In the editor: the project's
    /// window height at the Game view's aspect, however big the view is.
    pub fn size(&self) -> Vec2 {
        self.window().map(Window::size).unwrap_or_default()
    }

    /// The ray from the main camera through the cursor (Unity's
    /// `ScreenPointToRay(Input.mousePosition)`); `None` when the cursor is
    /// outside or there is no camera.
    pub fn mouse_ray(&self) -> Option<Ray3d> {
        self.screen_ray(self.cursor()?)
    }

    /// The ray from the main camera through a point of the screen (pixels
    /// from the top left; Unity's `ScreenPointToRay`).
    pub fn screen_ray(&self, point: Vec2) -> Option<Ray3d> {
        let (_, camera, at) = self.main()?;
        camera.viewport_to_world(at, point).ok()
    }

    /// Where a world point is on the screen, pixels from the top left
    /// (Unity's `WorldToScreenPoint`); `None` behind the camera or without one.
    pub fn world_to_screen(&self, point: Vec3) -> Option<Vec2> {
        let (_, camera, at) = self.main()?;
        camera.world_to_viewport(at, point).ok()
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;
    use bevy::window::WindowResolution;

    use super::*;

    fn main_camera(world: &mut World) -> Option<Entity> {
        world.run_system_once(|screen: GameScreen| screen.camera()).unwrap()
    }

    #[test]
    fn the_primary_game_camera_wins_then_an_active_one_then_the_order() {
        let mut world = World::new();
        assert_eq!(main_camera(&mut world), None);
        world.spawn((Camera { is_active: false, order: 9, ..default() }, GlobalTransform::default()));
        let low = world.spawn((Camera { order: 0, ..default() }, GlobalTransform::default())).id();
        assert_eq!(main_camera(&mut world), Some(low), "an active camera before an inactive one");
        let high = world.spawn((Camera { order: 3, ..default() }, GlobalTransform::default())).id();
        assert_eq!(main_camera(&mut world), Some(high), "the one drawn last");
        let primary = world
            .spawn((Camera { order: -1, ..default() }, GlobalTransform::default(), GameCamera { primary: true, ..default() }))
            .id();
        assert_eq!(main_camera(&mut world), Some(primary));
        // The editor's own cameras never count.
        world.spawn((Camera { order: 99, ..default() }, GlobalTransform::default(), GameCamera { primary: true, ..default() }, EditorOnly));
        assert_eq!(main_camera(&mut world), Some(primary));
    }

    #[test]
    fn cursor_and_size_come_from_the_primary_window() {
        let mut world = World::new();
        let read = |world: &mut World| world.run_system_once(|screen: GameScreen| (screen.cursor(), screen.size(), screen.mouse_ray())).unwrap();
        assert_eq!(read(&mut world), (None, Vec2::ZERO, None), "no window");
        let mut window = Window { resolution: WindowResolution::new(1280, 720), ..default() };
        window.set_cursor_position(Some(Vec2::new(100.0, 50.0)));
        world.spawn((window, PrimaryWindow));
        // Another window (a tool window) is not the game's.
        world.spawn(Window { resolution: WindowResolution::new(300, 200), ..default() });
        assert_eq!(read(&mut world), (Some(Vec2::new(100.0, 50.0)), Vec2::new(1280.0, 720.0), None), "no camera: no ray");
    }
}
