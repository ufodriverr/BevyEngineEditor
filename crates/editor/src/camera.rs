//! The editor's scene camera (Unity-style controls).
//!
//! * Right mouse + move: look around; while held, WASD/QE fly (Shift = faster, scroll = speed)
//! * Middle mouse drag (or Shift + right... no: Ctrl+Alt+LMB): pan
//! * Alt + left mouse: orbit around the pivot
//! * Scroll: zoom toward the pivot
//! * F: frame the selection

use bevy::camera::{RenderTarget, Viewport};
use bevy::camera::visibility::RenderLayers;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowRef};
use editor_runtime::EditorOnly;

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
        EditorOnly,
        cam,
        Camera3d::default(),
        Camera { order: 50, ..default() },
        transform,
        // See every render layer the game might use.
        // Every layer but the Inspector's asset preview stage (its light would
        // light the scene too).
        RenderLayers::from_layers(&(0..32).filter(|l| *l != crate::asset_preview::PREVIEW_LAYER).collect::<Vec<_>>()),
    ));
    if let Some(w) = window {
        ec.insert(RenderTarget::Window(WindowRef::Entity(w)));
    }
    ec.id()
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
/// game may lock or hide the cursor only while it has the Game view focus.
pub fn free_cursor_without_game_focus(state: Res<EditorState>, mut cursors: Query<&mut bevy::window::CursorOptions>) {
    if !state.mode.is_standalone() || state.game_focus {
        return;
    }
    for mut c in &mut cursors {
        if c.grab_mode != bevy::window::CursorGrabMode::None || !c.visible {
            c.grab_mode = bevy::window::CursorGrabMode::None;
            c.visible = true;
        }
    }
}

pub fn editor_camera_controls(
    mut cams: Query<(&mut EditorCamera, &mut Transform, &Projection)>,
    state: Res<EditorState>,
    input: Res<EditorInput>,
    time: Res<Time<Real>>,
) {
    let (mouse, keys, motion, scroll) = (&input.mouse, &input.keys, &input.motion, &input.scroll);
    let Ok((mut cam, mut transform, projection)) = cams.single_mut() else { return };
    if state.view != ViewMode::Scene || state.hidden {
        cam.drag = None;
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
            cam.pitch = (cam.pitch - delta.y * sensitivity).clamp(-1.55, 1.55);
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
            cam.pitch = (cam.pitch - delta.y * sensitivity).clamp(-1.55, 1.55);
        }
        Some(CameraDrag::Pan) => {
            let scale = pan_scale(&cam, projection, state.viewport_rect);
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
    let new_t = cam.transform();
    if *transform != new_t {
        *transform = new_t;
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
    // Standalone: the game camera also renders while editing when the Game
    // view is shown (like Unity), not only in Play mode.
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
    let scale = state.pixels_per_point;
    let to_viewport = |r: Rect| {
        let min = (r.min * scale).max(Vec2::ZERO);
        let max = (r.max * scale).min(Vec2::new(window.physical_width() as f32, window.physical_height() as f32));
        let size = (max - min).max(Vec2::ZERO);
        if size.x < 2.0 || size.y < 2.0 {
            return None;
        }
        Some(Viewport {
            physical_position: UVec2::new(min.x as u32, min.y as u32),
            physical_size: UVec2::new(size.x as u32, size.y as u32),
            ..default()
        })
    };
    let viewport = state.viewport_rect.filter(|_| !state.hidden).and_then(to_viewport);
    // Game view: the letterboxed rect under the Game view toolbar.
    let game_viewport = state.game_rect.filter(|_| !state.hidden).and_then(to_viewport).or_else(|| viewport.clone());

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
