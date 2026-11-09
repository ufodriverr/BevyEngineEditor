//! The editor's scene camera (Unity-style controls).
//!
//! * Right mouse + move: look around; while held, WASD/QE fly (Shift = faster, scroll = speed)
//! * Middle mouse drag (or Shift + right... no: Ctrl+Alt+LMB): pan
//! * Alt + left mouse: orbit around the pivot
//! * Scroll: zoom toward the pivot
//! * F: frame the selection
//!
//! In the 2D Scene view (the toolbar's 2D button, Unity's 2D mode) the same
//! camera entity becomes a `Camera2d` looking down -Z: right / middle mouse
//! (or Alt + left) drag pans, scroll zooms toward the cursor.

use bevy::camera::{ClearColorConfig, RenderTarget, ScalingMode, Viewport};
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::core_pipeline::{Core2d, Core3d};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use bevy::render::camera::CameraRenderGraph;
use bevy::window::{PrimaryWindow, WindowRef};

use crate::state::{EditorState, ViewMode};

#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
pub struct EditorCamera {
    /// Point the camera orbits around / zooms toward.
    pub pivot: Vec3,
    pub distance: f32,
    /// Radians.
    pub yaw: f32,
    /// Radians.
    pub pitch: f32,
    pub fly_speed: f32,
    #[reflect(ignore)]
    pub drag: Option<CameraDrag>,
    /// The 2D Scene view (used while `EditorState::scene_2d` is on).
    pub view_2d: View2d,
    /// Unity's Iso: an orthographic 3D view, as tall as the perspective view
    /// is at the pivot (so zooming and framing work the same).
    pub ortho: bool,
    /// Turning toward (yaw, pitch) over a few frames (the orientation gizmo).
    #[reflect(ignore)]
    pub turn_to: Option<(f32, f32)>,
}

/// Bevy's default perspective field of view (the editor camera's).
pub const PERSPECTIVE_FOV: f32 = std::f32::consts::FRAC_PI_4;
/// How far the 3D camera looks up or down (straight, for Top / Bottom).
const PITCH_LIMIT: f32 = std::f32::consts::FRAC_PI_2;

/// Yaw and pitch that look at the pivot from the side `dir` points to
/// (`Vec3::Y`: from above, the Top view).
pub fn side_angles(dir: Vec3) -> (f32, f32) {
    let d = dir.normalize_or(Vec3::Z);
    (d.x.atan2(d.z), (-d.y).clamp(-1.0, 1.0).asin())
}

/// `a` wrapped into -π..π (the short way round).
fn shortest_angle(a: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let a = a.rem_euclid(tau);
    if a > tau / 2.0 { a - tau } else { a }
}

/// The 2D Scene view: looking down -Z at `center`, `height` world units tall.
#[derive(Clone, Copy, Debug, Reflect, PartialEq)]
pub struct View2d {
    pub center: Vec2,
    pub height: f32,
}

impl Default for View2d {
    fn default() -> Self {
        Self { center: Vec2::ZERO, height: 10.0 }
    }
}

/// How far in front of and behind the 2D Scene view things are drawn.
const DEPTH_2D: f32 = 10_000.0;

#[cfg(test)]
mod scene_sky_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn the_scene_view_keeps_the_scenes_sky() {
        let mut world = World::new();
        // A game made the global clear color transparent black (desk toy).
        world.insert_resource(ClearColor(Color::NONE));
        let editor = world.spawn((EditorCamera::default(), Camera::default())).id();
        let game = world.spawn(Camera::default()).id();
        let default_sky = editor_runtime::Environment::default().clear_color;
        world.run_system_once(scene_view_background).unwrap();
        let clear = |w: &World, e: Entity| w.get::<Camera>(e).unwrap().clear_color;
        assert!(matches!(clear(&world, editor), ClearColorConfig::Custom(c) if c == default_sky));
        assert!(matches!(clear(&world, game), ClearColorConfig::Default), "the game's camera keeps the global color");
        // The scene's Environment, made opaque.
        let red = Color::srgba(0.8, 0.1, 0.1, 0.0);
        world.spawn(editor_runtime::Environment { clear_color: red, ..default() });
        world.run_system_once(scene_view_background).unwrap();
        assert!(matches!(clear(&world, editor), ClearColorConfig::Custom(c) if c == red.with_alpha(1.0)));
    }
}

#[cfg(test)]
mod view_2d_tests {
    use super::View2d;
    use bevy::math::Vec2;

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let mut v = View2d { center: Vec2::new(10.0, 0.0), height: 100.0 };
        // 50 points right of and 25 above the centre of a 200-point-tall view.
        let offset = Vec2::new(50.0, -25.0);
        let under = |v: &View2d| v.center + Vec2::new(offset.x, -offset.y) * v.height / 200.0;
        let before = under(&v);
        v.zoom_at(0.5, offset, 200.0);
        assert_eq!(v.height, 50.0);
        assert!((under(&v) - before).length() < 1e-4);
    }

    #[test]
    fn frame_fits_width_or_height() {
        let mut v = View2d::default();
        v.frame(Vec2::new(-450.0, -300.0), Vec2::new(450.0, 300.0), 16.0 / 9.0);
        assert_eq!(v.center, Vec2::ZERO);
        assert!((v.height - 600.0 * 1.15).abs() < 1e-3, "tall enough for the height");
        v.frame(Vec2::new(0.0, 0.0), Vec2::new(1000.0, 10.0), 2.0);
        assert!((v.height - 500.0 * 1.15).abs() < 1e-3, "wide content: the width decides");
    }
}

impl View2d {
    pub fn transform(&self) -> Transform {
        Transform::from_xyz(self.center.x, self.center.y, 0.0)
    }

    pub fn projection(&self) -> Projection {
        Projection::Orthographic(OrthographicProjection {
            near: -DEPTH_2D,
            far: DEPTH_2D,
            scaling_mode: ScalingMode::FixedVertical { viewport_height: self.height },
            ..OrthographicProjection::default_2d()
        })
    }

    /// Show the XY extent of the box `min..max` in a view `aspect` (width /
    /// height) wide.
    pub fn frame(&mut self, min: Vec2, max: Vec2, aspect: f32) {
        let size = (max - min).max(Vec2::splat(0.01));
        self.center = (min + max) * 0.5;
        self.height = (size.y.max(size.x / aspect.max(0.01)) * 1.15).clamp(0.01, 1.0e6);
    }

    /// Zoom by `factor`, keeping the world point under `offset` (in points from
    /// the centre of a view `view_height` points tall, y down) where it is.
    pub fn zoom_at(&mut self, factor: f32, offset: Vec2, view_height: f32) {
        let after = (self.height * factor).clamp(0.01, 1.0e6);
        let to_world = |h: f32| Vec2::new(offset.x, -offset.y) * h / view_height.max(1.0);
        self.center += to_world(self.height) - to_world(after);
        self.height = after;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraDrag {
    Look,
    Orbit,
    Pan,
}

impl Default for EditorCamera {
    fn default() -> Self {
        let mut cam = Self {
            pivot: Vec3::ZERO,
            distance: 12.0,
            yaw: 0.0,
            pitch: 0.0,
            fly_speed: 6.0,
            drag: None,
            view_2d: View2d::default(),
            ortho: false,
            turn_to: None,
        };
        cam.look_from(Vec3::new(8.0, 6.0, 10.0), Vec3::ZERO);
        cam
    }
}

impl EditorCamera {
    pub fn rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }

    pub fn position(&self) -> Vec3 {
        self.pivot - self.rotation() * Vec3::NEG_Z * self.distance
    }

    pub fn transform(&self) -> Transform {
        Transform { translation: self.position(), rotation: self.rotation(), scale: Vec3::ONE }
    }

    /// The camera's transform in the 3D or the 2D Scene view.
    pub fn scene_transform(&self, two_d: bool) -> Transform {
        if two_d { self.view_2d.transform() } else { self.transform() }
    }

    /// Place the camera at `eye` looking at `target`.
    pub fn look_from(&mut self, eye: Vec3, target: Vec3) {
        let dir = target - eye;
        let dist = dir.length().max(0.01);
        let d = dir / dist;
        self.yaw = (-d.x).atan2(-d.z);
        self.pitch = d.y.clamp(-1.0, 1.0).asin();
        self.pivot = target;
        self.distance = dist;
    }

    /// The orthographic (Iso) view's height: what the perspective view shows
    /// at the pivot.
    pub fn ortho_height(&self) -> f32 {
        2.0 * self.distance * (PERSPECTIVE_FOV * 0.5).tan()
    }

    /// Frame a bounding sphere.
    pub fn frame(&mut self, center: Vec3, radius: f32, fov_y: f32) {
        let r = radius.max(0.25);
        self.pivot = center;
        self.distance = (r / (fov_y * 0.5).sin()).clamp(0.5, 5000.0) * 1.1;
    }
}

/// Spawn the editor camera. `window` is where it renders (the editor window).
pub fn spawn_editor_camera(commands: &mut Commands, window: Option<Entity>) -> Entity {
    let cam = EditorCamera::default();
    let transform = cam.transform();
    let mut ec = commands.spawn((
        Name::new("Editor Camera"),
        editor_runtime::EditorView,
        cam,
        Camera3d::default(),
        Camera { order: 50, ..default() },
        // Shows the scene's sky and is lit by it (the Scene view's Skybox toggle).
        editor_runtime::lighting::EnvironmentView::default(),
        transform,
        // See every render layer the game might use.
        // Every layer but the Inspector's asset and model preview stages
        // (their lights would light the scene too).
        RenderLayers::from_layers(
            &(0..32)
                .filter(|l| *l != crate::asset_preview::PREVIEW_LAYER && *l != crate::model_preview::MODEL_PREVIEW_LAYER)
                .collect::<Vec<_>>(),
        ),
    ));
    if let Some(w) = window {
        ec.insert(RenderTarget::Window(WindowRef::Entity(w)));
    }
    ec.id()
}

/// Draws the game's UI over the Scene view (`EditorState::scene_ui`), in
/// the Game view's frame: only UI (no render layer), blended over the
/// Scene view like the editor's own panels; between the Scene view (50)
/// and the camera preview (60).
#[derive(Component)]
pub struct SceneUiCamera;

pub fn spawn_scene_ui_camera(commands: &mut Commands, window: Option<Entity>) {
    use bevy::camera::CameraOutputMode;
    use bevy::render::render_resource::BlendState;
    let mut ec = commands.spawn((
        Name::new("Scene UI Camera"),
        editor_runtime::EditorView,
        editor_runtime::game_code::UiPreviewView,
        SceneUiCamera,
        Camera2d,
        RenderLayers::none(),
        Camera {
            order: 55,
            is_active: false,
            output_mode: CameraOutputMode::Write { blend_state: Some(BlendState::ALPHA_BLENDING), clear_color: ClearColorConfig::None },
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
    ));
    if let Some(w) = window {
        ec.insert(RenderTarget::Window(WindowRef::Entity(w)));
    }
}

/// Input as seen by the editor. In attached mode, input that arrives while the
/// editor window is focused is moved here and hidden from the game.
#[derive(Resource, Default)]
pub struct EditorInput {
    pub keys: ButtonInput<KeyCode>,
    pub mouse: ButtonInput<MouseButton>,
    pub motion: AccumulatedMouseMotion,
    pub scroll: AccumulatedMouseScroll,
}

/// PreUpdate, after Bevy's input systems.
pub fn capture_editor_input(
    mut input: ResMut<EditorInput>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    mut motion: ResMut<AccumulatedMouseMotion>,
    mut scroll: ResMut<AccumulatedMouseScroll>,
    mut state: ResMut<EditorState>,
    sim: Option<Res<State<editor_runtime::SimulationState>>>,
    editor_window: Res<crate::EditorWindow>,
    overlay: Res<crate::EditorOverlay>,
    focus: Res<crate::ui::EguiFocus>,
    windows: Query<&Window>,
    mut moved: MessageReader<bevy::window::CursorMoved>,
    mut pointer: Local<Option<Vec2>>,
) {
    if let Some(m) = moved.read().last() {
        *pointer = Some(m.position);
    }
    let editor_focused = match editor_window.0 {
        None => true,
        Some(w) => windows.get(w).is_ok_and(|w| w.focused),
    };
    if !editor_focused {
        input.keys.reset_all();
        input.mouse.reset_all();
        input.motion = AccumulatedMouseMotion::default();
        input.scroll = AccumulatedMouseScroll::default();
        return;
    }
    // Game view focus (standalone Play): a click on the game gives it the
    // input, a click elsewhere or Esc takes it back.
    let playing = state.mode.is_standalone() && sim.is_some_and(|s| *s.get() == editor_runtime::SimulationState::Playing);
    // (Play / Pause / Stop set it too: the state changes after PreUpdate.)
    let mut game_focus = state.game_focus;
    if playing && mouse.get_just_pressed().next().is_some() {
        // Where the press is now (the pointer may have moved this frame), in egui points.
        let window = editor_window.0.and_then(|w| windows.get(w).ok()).or_else(|| windows.iter().next());
        let factor = window.map_or(1.0, |w| w.scale_factor());
        let at = pointer.map(|p| p * factor / state.pixels_per_point.max(0.01));
        let on_game = match (state.game_rect, at) {
            (Some(r), Some(p)) => r.contains(p),
            _ => state.game_hovered,
        };
        game_focus = state.view == crate::state::ViewMode::Game && on_game;
    }
    let released = game_focus && keys.just_pressed(KeyCode::Escape);
    if released {
        game_focus = false;
    }
    if state.game_focus != game_focus {
        state.game_focus = game_focus;
    }
    input.keys = keys.clone();
    input.mouse = mouse.clone();
    input.motion = AccumulatedMouseMotion { delta: motion.delta };
    input.scroll = AccumulatedMouseScroll { unit: scroll.unit, delta: scroll.delta };
    // Overlay: the game gets input while the Game view is under the pointer
    // (and no editor text field has the keyboard).
    let game_has_input =
        overlay.0 && state.view == crate::state::ViewMode::Game && state.viewport_hovered && !focus.wants_keyboard;
    let attached_without_input = !state.mode.is_standalone() && !state.hidden && !game_has_input;
    // (The Esc that took the focus back still reaches the game: its pause menu.)
    if attached_without_input || (playing && !game_focus && !released) {
        // Keep the game from reacting to what the user does in the editor window.
        keys.reset_all();
        mouse.reset_all();
        motion.delta = Vec2::ZERO;
        scroll.delta = Vec2::ZERO;
    }
}

/// PostUpdate (after the game's systems, before winit applies the cursor): a
/// game may lock or hide the cursor only while it has the Game view focus,
/// and never makes the editor window click-through (`hit_test`, a desk toy's
/// transparent window passing clicks to the desktop).
pub fn free_cursor_without_game_focus(state: Res<EditorState>, mut cursors: Query<&mut bevy::window::CursorOptions>) {
    if !state.mode.is_standalone() {
        return;
    }
    for mut c in &mut cursors {
        if !c.hit_test {
            c.hit_test = true;
        }
        if state.game_focus {
            continue;
        }
        if c.grab_mode != bevy::window::CursorGrabMode::None || !c.visible {
            c.grab_mode = bevy::window::CursorGrabMode::None;
            c.visible = true;
        }
    }
}

/// The color the Scene view clears with: the scene's sky (its `Environment`,
/// else the default one), opaque since the editor's window is.
pub fn scene_sky(environments: impl IntoIterator<Item = Color>) -> Color {
    environments
        .into_iter()
        .next()
        .unwrap_or(editor_runtime::Environment::default().clear_color)
        .with_alpha(1.0)
}

/// EditorUpdate: the Scene view clears with the scene's own sky, like
/// Unity's Scene view. A game's code writing `ClearColor` (a menu's black, a
/// desk toy's transparency) shows only in the Game view, whose cameras clear
/// with the global color.
pub fn scene_view_background(
    environments: Query<&editor_runtime::Environment>,
    mut cams: Query<&mut Camera, With<EditorCamera>>,
) {
    let sky = scene_sky(environments.iter().map(|e| e.clear_color));
    for mut cam in &mut cams {
        if !matches!(cam.clear_color, ClearColorConfig::Custom(c) if c == sky) {
            cam.clear_color = ClearColorConfig::Custom(sky);
        }
    }
}

/// Update, before the controls: the editor camera is a `Camera2d` in the 2D
/// Scene view and a `Camera3d` in the 3D one (sprites and 2D meshes only
/// draw through Bevy's 2D render path). The same entity stays "the editor
/// camera" for picking, gizmos and the API.
pub fn apply_scene_mode(mut commands: Commands, state: Res<EditorState>, cams: Query<(Entity, &EditorCamera, Has<Camera2d>)>) {
    for (entity, cam, is_2d) in &cams {
        if is_2d == state.scene_2d {
            continue;
        }
        let mut ec = commands.entity(entity);
        // `CameraRenderGraph` is only added by Bevy when missing: set it here.
        if state.scene_2d {
            ec.remove::<Camera3d>().insert((
                Camera2d,
                CameraRenderGraph::new(Core2d),
                Tonemapping::None,
                cam.view_2d.projection(),
                cam.view_2d.transform(),
            ));
        } else {
            ec.remove::<Camera2d>().insert((
                Camera3d::default(),
                CameraRenderGraph::new(Core3d),
                Tonemapping::default(),
                Projection::Perspective(default()),
                cam.transform(),
            ));
        }
    }
}

pub fn editor_camera_controls(
    mut cams: Query<(&mut EditorCamera, &mut Transform, &mut Projection)>,
    state: Res<EditorState>,
    input: Res<EditorInput>,
    time: Res<Time<Real>>,
    cursor: crate::synthetic_input::EditorCursor,
) {
    let (mouse, keys, motion, scroll) = (&input.mouse, &input.keys, &input.motion, &input.scroll);
    let Ok((mut cam, mut transform, mut projection)) = cams.single_mut() else { return };
    if state.view != ViewMode::Scene || state.hidden {
        cam.drag = None;
        return;
    }
    if state.scene_2d {
        controls_2d(&mut cam, &state, &input, cursor.position());
        let t = cam.view_2d.transform();
        if *transform != t {
            *transform = t;
        }
        // (Still perspective for the frame the mode switches in.)
        let height = cam.view_2d.height;
        if let Projection::Orthographic(o) = projection.as_ref()
            && !matches!(o.scaling_mode, ScalingMode::FixedVertical { viewport_height } if viewport_height == height)
            && let Projection::Orthographic(o) = projection.as_mut()
        {
            o.scaling_mode = ScalingMode::FixedVertical { viewport_height: height };
        }
        return;
    }
    let alt = keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);

    // Start a drag only when the pointer is over the viewport.
    if cam.drag.is_none() && state.viewport_hovered && !state.gizmo_active {
        if mouse.just_pressed(MouseButton::Right) {
            cam.drag = Some(CameraDrag::Look);
        } else if mouse.just_pressed(MouseButton::Middle) {
            cam.drag = Some(CameraDrag::Pan);
        } else if mouse.just_pressed(MouseButton::Left) && alt {
            cam.drag = Some(CameraDrag::Orbit);
        }
    }
    // End drags when their button is released.
    match cam.drag {
        Some(CameraDrag::Look) if !mouse.pressed(MouseButton::Right) => cam.drag = None,
        Some(CameraDrag::Pan) if !mouse.pressed(MouseButton::Middle) => cam.drag = None,
        Some(CameraDrag::Orbit) if !mouse.pressed(MouseButton::Left) => cam.drag = None,
        _ => {}
    }

    let delta = motion.delta;
    let dt = time.delta_secs().min(0.1);
    let sensitivity = 0.004;
    match cam.drag {
        Some(CameraDrag::Look) => {
            // Rotate in place: keep the camera position, move the pivot.
            let pos = cam.position();
            cam.yaw -= delta.x * sensitivity;
            cam.pitch = (cam.pitch - delta.y * sensitivity).clamp(-PITCH_LIMIT, PITCH_LIMIT);
            let fwd = cam.rotation() * Vec3::NEG_Z;
            cam.pivot = pos + fwd * cam.distance;

            // Fly.
            let mut dir = Vec3::ZERO;
            if keys.pressed(KeyCode::KeyW) {
                dir += Vec3::NEG_Z;
            }
            if keys.pressed(KeyCode::KeyS) {
                dir += Vec3::Z;
            }
            if keys.pressed(KeyCode::KeyA) {
                dir += Vec3::NEG_X;
            }
            if keys.pressed(KeyCode::KeyD) {
                dir += Vec3::X;
            }
            if keys.pressed(KeyCode::KeyE) {
                dir += Vec3::Y;
            }
            if keys.pressed(KeyCode::KeyQ) {
                dir += Vec3::NEG_Y;
            }
            if dir != Vec3::ZERO {
                let speed = cam.fly_speed * if shift { 4.0 } else { 1.0 };
                let world_dir = cam.rotation() * dir.normalize();
                cam.pivot += world_dir * speed * dt;
            }
            // Scroll changes fly speed while looking.
            let s = scroll_lines(scroll);
            if s != 0.0 {
                cam.fly_speed = (cam.fly_speed * 1.2f32.powf(s)).clamp(0.1, 500.0);
            }
        }
        Some(CameraDrag::Orbit) => {
            cam.yaw -= delta.x * sensitivity;
            cam.pitch = (cam.pitch - delta.y * sensitivity).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        }
        Some(CameraDrag::Pan) => {
            let scale = pan_scale(&cam, &projection, state.viewport_rect);
            let rot = cam.rotation();
            cam.pivot += rot * Vec3::new(-delta.x * scale, delta.y * scale, 0.0);
        }
        None => {
            if state.viewport_hovered {
                let s = scroll_lines(scroll);
                if s != 0.0 {
                    cam.distance = (cam.distance * 0.85f32.powf(s)).clamp(0.05, 10000.0);
                }
            }
        }
    }
    // The orientation gizmo's turn (a drag takes over).
    if cam.drag.is_some() {
        cam.turn_to = None;
    } else if let Some((yaw, pitch)) = cam.turn_to {
        let k = 1.0 - (-dt * 14.0).exp();
        let dyaw = shortest_angle(yaw - cam.yaw);
        let dpitch = pitch - cam.pitch;
        if dyaw.abs() < 1e-3 && dpitch.abs() < 1e-3 {
            cam.yaw = yaw;
            cam.pitch = pitch;
            cam.turn_to = None;
        } else {
            cam.yaw += dyaw * k;
            cam.pitch += dpitch * k;
        }
    }
    let new_t = cam.transform();
    if *transform != new_t {
        *transform = new_t;
    }
    sync_projection_3d(&cam, &mut projection);
}

/// Perspective, or Unity's Iso (orthographic, [`EditorCamera::ortho_height`]
/// tall). Writes only when something changed (no change detection otherwise).
fn sync_projection_3d(cam: &EditorCamera, projection: &mut Mut<Projection>) {
    let height = cam.ortho_height();
    let current = match projection.as_ref() {
        Projection::Orthographic(o) => Some(match o.scaling_mode {
            ScalingMode::FixedVertical { viewport_height } => viewport_height,
            _ => -1.0,
        }),
        _ => None,
    };
    match (cam.ortho, current) {
        (true, Some(h)) if (h - height).abs() <= height * 1e-5 => {}
        (true, Some(_)) => {
            if let Projection::Orthographic(o) = projection.as_mut() {
                o.scaling_mode = ScalingMode::FixedVertical { viewport_height: height };
            }
        }
        (true, None) => {
            // Everything along the view, also behind the camera's position.
            *projection.as_mut() = Projection::Orthographic(OrthographicProjection {
                near: -DEPTH_2D,
                far: DEPTH_2D,
                scaling_mode: ScalingMode::FixedVertical { viewport_height: height },
                ..OrthographicProjection::default_3d()
            });
        }
        (false, Some(_)) => *projection.as_mut() = Projection::Perspective(default()),
        (false, None) => {}
    }
}

/// The 2D Scene view: right / middle mouse or Alt + left drag pans, scroll
/// zooms toward the cursor.
fn controls_2d(cam: &mut EditorCamera, state: &EditorState, input: &EditorInput, cursor: Option<Vec2>) {
    let mouse = &input.mouse;
    let alt = input.keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    if cam.drag.is_none()
        && state.viewport_hovered
        && !state.gizmo_active
        && (mouse.just_pressed(MouseButton::Right)
            || mouse.just_pressed(MouseButton::Middle)
            || (mouse.just_pressed(MouseButton::Left) && alt))
    {
        cam.drag = Some(CameraDrag::Pan);
    }
    if cam.drag.is_some() && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle, MouseButton::Left]) {
        cam.drag = None;
    }
    let Some(rect) = state.viewport_rect else { return };
    if cam.drag.is_some() {
        let per_point = cam.view_2d.height / rect.height().max(1.0);
        let d = input.motion.delta;
        cam.view_2d.center += Vec2::new(-d.x, d.y) * per_point;
    } else if state.viewport_hovered {
        let lines = scroll_lines(&input.scroll);
        if lines != 0.0 {
            let offset = cursor.filter(|c| rect.contains(*c)).map_or(Vec2::ZERO, |c| c - rect.center());
            cam.view_2d.zoom_at(0.85f32.powf(lines), offset, rect.height());
        }
    }
}

fn scroll_lines(scroll: &AccumulatedMouseScroll) -> f32 {
    match scroll.unit {
        MouseScrollUnit::Line => scroll.delta.y,
        MouseScrollUnit::Pixel => scroll.delta.y / 60.0,
    }
}

/// World units per pixel at the pivot distance.
fn pan_scale(cam: &EditorCamera, projection: &Projection, viewport: Option<Rect>) -> f32 {
    let height = viewport.map(|r| r.height()).unwrap_or(800.0).max(1.0);
    match projection {
        Projection::Perspective(p) => 2.0 * cam.distance * (p.fov * 0.5).tan() / height,
        Projection::Orthographic(o) => o.area.height() / height,
        _ => cam.distance * 0.001,
    }
}

/// Update: turn the editor camera on in Scene view, off in Game view.
/// (Camera activity must not change in PostUpdate, after Bevy built the
/// directional-light shadow cascades for this frame.)
pub fn editor_camera_activity(
    state: Res<EditorState>,
    mut cams: Query<&mut Camera, With<EditorCamera>>,
    mut game_cameras: ResMut<editor_runtime::GameCamerasActive>,
) {
    let active = state.view == ViewMode::Scene && state.viewport_rect.is_some() && !state.hidden;
    for mut cam in &mut cams {
        if cam.is_active != active {
            cam.is_active = active;
        }
    }
    // Standalone: the game cameras render while the Game view shows, editing
    // or playing (like Unity), and not under the Scene view.
    if state.mode.is_standalone() {
        let game = state.view == ViewMode::Game && state.viewport_rect.is_some() && !state.hidden;
        if game_cameras.0 != game {
            game_cameras.0 = game;
        }
    }
}

fn same_viewport(a: &Option<Viewport>, b: &Option<Viewport>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.physical_position == b.physical_position && a.physical_size == b.physical_size,
        (None, None) => true,
        _ => false,
    }
}

/// An egui rect (points) as a camera viewport in `window` (physical pixels,
/// clamped to the window); `None` when it is under 2 pixels.
fn to_viewport(r: Rect, pixels_per_point: f32, window: &Window) -> Option<Viewport> {
    let min = (r.min * pixels_per_point).max(Vec2::ZERO);
    let max = (r.max * pixels_per_point).min(Vec2::new(window.physical_width() as f32, window.physical_height() as f32));
    let size = (max - min).max(Vec2::ZERO);
    if size.x < 2.0 || size.y < 2.0 {
        return None;
    }
    Some(Viewport {
        physical_position: UVec2::new(min.x as u32, min.y as u32),
        physical_size: UVec2::new(size.x as u32, size.y as u32),
        ..default()
    })
}

/// Where the game cameras render in standalone mode: the letterboxed rect
/// under the Game view toolbar (the Scene view's rect before the Game view
/// was shown); `None` while the editor is hidden. Also the game's screen
/// (see [`crate::game_screen`]).
pub fn game_viewport(state: &EditorState, window: &Window) -> Option<Viewport> {
    let rect = state.game_rect.or(state.viewport_rect).filter(|_| !state.hidden)?;
    to_viewport(rect, state.pixels_per_point, window)
}

/// The Scene view's UI camera: on while the Scene view shows its UI frame
/// (`EditorState::scene_ui_frame`, set by the Scene view each frame while
/// editing with the UI toggle on), rendering into that frame; the game's UI
/// goes to it while it is on ([`editor_runtime::game_code::UiPreviewCamera`]).
pub fn update_scene_ui_camera(
    state: Res<EditorState>,
    windows: Query<&Window>,
    primary: Query<Entity, With<PrimaryWindow>>,
    ui_window: Res<crate::EditorWindow>,
    mut cams: Query<(Entity, &mut Camera), With<SceneUiCamera>>,
    mut preview: ResMut<editor_runtime::game_code::UiPreviewCamera>,
) {
    let window_entity = ui_window.0.or_else(|| primary.single().ok());
    let Some(window) = window_entity.and_then(|w| windows.get(w).ok()) else { return };
    let frame = state.scene_ui_frame.filter(|_| !state.hidden).and_then(|r| to_viewport(r, state.pixels_per_point, window));
    for (e, mut cam) in &mut cams {
        let on = frame.is_some();
        if cam.is_active != on {
            cam.is_active = on;
        }
        if frame.is_some() && !same_viewport(&cam.viewport, &frame) {
            cam.viewport = frame.clone();
        }
        let target = on.then_some(e);
        if preview.0 != target {
            preview.0 = target;
        }
    }
}

/// Keep the active cameras' viewports in sync with the Scene tab rect.
pub fn update_viewports(
    state: Res<EditorState>,
    windows: Query<&Window>,
    primary: Query<Entity, With<PrimaryWindow>>,
    mut editor_cams: Query<(&mut Camera, Option<&RenderTarget>), With<EditorCamera>>,
    mut game_cams: Query<&mut Camera, (With<editor_runtime::GameCamera>, Without<EditorCamera>)>,
    ui_window: Res<crate::EditorWindow>,
) {
    let window_entity = ui_window.0.or_else(|| primary.single().ok());
    let Some(window) = window_entity.and_then(|w| windows.get(w).ok()) else { return };
    let viewport = state.viewport_rect.filter(|_| !state.hidden).and_then(|r| to_viewport(r, state.pixels_per_point, window));
    let game_viewport = game_viewport(&state, window);

    for (mut cam, _) in &mut editor_cams {
        if viewport.is_some() && !same_viewport(&cam.viewport, &viewport) {
            cam.viewport = viewport.clone();
        }
    }
    // Standalone mode: game cameras render into the same rect in Game view.
    if state.mode.is_standalone() {
        for mut cam in &mut game_cams {
            if game_viewport.is_some() && !same_viewport(&cam.viewport, &game_viewport) {
                cam.viewport = game_viewport.clone();
            }
        }
    }
}
