//! A third-person orbit camera (Cinemachine's FreeLook, lite; the camera of
//! Unity's Starter Assets Third Person Controller) and the Create menu's
//! GameObject ▸ Character ▸ Third Person Player.

use avian3d::prelude::*;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use editor_runtime::create_menu::{CreateMenuAppExt, CreateMenuItem};
use editor_runtime::input_actions::InputActions;
use editor_runtime::project::GameSettings;
use editor_runtime::{EditorOnly, FollowTarget, GameCamera, MaterialSpec, MeshPrimitive};

use crate::CharacterController3d;
use crate::character::{heading_yaw, wrap_angle};

/// Orbits a target (the player) at a distance and looks at it: the mouse or
/// the right stick (the `look_action`) turns it around the target and up and
/// down within the pitch limits, the mouse wheel (the `zoom_action`) moves it
/// in and out, and it pulls in in front of walls so they never come between
/// it and the player. Put it on the `GameCamera`; it drives the camera only
/// while playing, starting behind the target.
///
/// Pair it with a `CharacterController3d` whose `relative_to` names this
/// camera, so W walks where the camera looks.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct ThirdPersonCamera {
    /// `Name` of the object to orbit.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub target: String,
    /// The point it orbits and looks at, from the target's origin (world
    /// axes): about shoulder height for a character.
    pub pivot_offset: Vec3,
    /// Distance from the pivot when Play starts (the mouse wheel zooms from there).
    pub distance: f32,
    /// How close and how far the zoom goes.
    pub min_distance: f32,
    pub max_distance: f32,
    /// Units one mouse-wheel line zooms.
    pub zoom_per_wheel_line: f32,
    /// Units per second a held control (the D-pad) zooms.
    pub zoom_speed: f32,
    /// Degrees it looks down at the pivot when Play starts.
    pub start_pitch_degrees: f32,
    /// How far it looks up (negative) and down (positive), in degrees.
    pub min_pitch_degrees: f32,
    pub max_pitch_degrees: f32,
    /// Degrees it turns per pixel of mouse movement.
    pub mouse_sensitivity: f32,
    /// Degrees per second with the stick pushed all the way.
    pub stick_speed_degrees: f32,
    /// Moving the mouse up looks down.
    pub invert_y: bool,
    /// The input action that turns it (a Vector2; Project Settings ▸ Input).
    pub look_action: String,
    /// The input action whose y zooms in (a Vector2; Project Settings ▸ Input).
    pub zoom_action: String,
    /// Seconds the camera takes to make up most (63 %) of the gap to a
    /// moving target or a new zoom; 0 sticks to them.
    pub follow_damping: f32,
    /// Pull in in front of colliders between the pivot and the camera (a
    /// sphere cast; every layer but Ignore Raycast, sensors and the target
    /// left out).
    pub avoid_walls: bool,
    /// Radius of the cast sphere: how far the camera keeps from walls.
    pub collision_radius: f32,
    /// Lock and hide the cursor while playing: when the camera starts and on
    /// each click in the game (Esc frees it in the editor).
    pub lock_cursor: bool,
}

impl Default for ThirdPersonCamera {
    fn default() -> Self {
        Self {
            target: String::new(),
            pivot_offset: Vec3::new(0.0, 1.4, 0.0),
            distance: 4.0,
            min_distance: 1.5,
            max_distance: 8.0,
            zoom_per_wheel_line: 0.5,
            zoom_speed: 4.0,
            start_pitch_degrees: 15.0,
            min_pitch_degrees: -40.0,
            max_pitch_degrees: 70.0,
            mouse_sensitivity: 0.15,
            stick_speed_degrees: 180.0,
            invert_y: false,
            look_action: "Look".into(),
            zoom_action: "Zoom".into(),
            follow_damping: 0.05,
            avoid_walls: true,
            collision_radius: 0.2,
            lock_cursor: true,
        }
    }
}

/// Runtime state of a [`ThirdPersonCamera`] while playing (not saved; Stop
/// removes it, so the next Play starts behind the target again).
#[derive(Component, Clone, Debug, PartialEq)]
pub struct ThirdPersonCameraState {
    /// Radians about +Y (0 looks along -Z).
    pub yaw: f32,
    /// Radians it looks down (negative: up).
    pub pitch: f32,
    /// The distance the player zoomed to.
    pub zoom: f32,
    /// The distance it is at: eases toward `zoom`, snaps in front of walls.
    pub distance: f32,
    /// The point it orbits (follows the target with `follow_damping`).
    pub pivot: Vec3,
}

// ---- Pure math (unit-tested) ------------------------------------------------

/// How much an input moves something this frame: the mouse's movement or
/// wheel is an amount per frame (`per_pointer_unit` each), a key or stick a
/// level held for `dt` seconds (`per_second` at full tilt).
pub fn input_amount(value: f32, from_pointer: bool, per_pointer_unit: f32, per_second: f32, dt: f32) -> f32 {
    if from_pointer { value * per_pointer_unit } else { value * per_second * dt }
}

/// Yaw and pitch after turning by `turn` (radians; x right, y up): right
/// turns right, up looks up (down with `invert_y`); pitch stays within the
/// limits, yaw within -π..π.
pub fn orbit(yaw: f32, pitch: f32, turn: Vec2, invert_y: bool, min_pitch: f32, max_pitch: f32) -> (f32, f32) {
    let (lo, hi) = (min_pitch.min(max_pitch), min_pitch.max(max_pitch));
    let up = if invert_y { turn.y } else { -turn.y };
    (wrap_angle(yaw - turn.x), (pitch + up).clamp(lo, hi))
}

/// The camera's rotation at these angles: it looks along `rotation * -Z`
/// at the pivot, from `pivot + rotation * Z * distance`.
pub fn orbit_rotation(yaw: f32, pitch: f32) -> Quat {
    Quat::from_euler(EulerRot::YXZ, yaw, -pitch, 0.0)
}

/// The fraction of the remaining gap to close this frame for a damping of
/// `seconds` (exponential; 0 closes it at once).
pub fn damp_factor(seconds: f32, dt: f32) -> f32 {
    if seconds <= 0.0 { 1.0 } else { 1.0 - (-dt / seconds).exp() }
}

/// The camera's distance this frame: eased (by `k`, see [`damp_factor`])
/// from `current` toward `zoom`, but never past a wall the cast hit at
/// `wall` (it snaps in at once, then eases back out once the wall is gone).
pub fn next_distance(current: f32, zoom: f32, wall: Option<f32>, k: f32) -> f32 {
    let eased = current + (zoom - current) * k.clamp(0.0, 1.0);
    match wall {
        Some(w) => eased.min(w),
        None => eased,
    }
    .max(0.0)
}

// ---- Systems ----------------------------------------------------------------

/// Update, after the character controllers (Play mode only): orbit, zoom,
/// follow and keep out of walls.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn run_third_person_cameras(
    mut commands: Commands,
    time: Res<Time>,
    actions: Res<InputActions>,
    settings: Option<Res<GameSettings>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    mut cameras: Query<
        (Entity, &ThirdPersonCamera, Option<&mut ThirdPersonCameraState>, &mut Transform, Option<&ChildOf>),
        Without<EditorOnly>,
    >,
    targets: Query<(Entity, &Name, &Transform, Option<&ChildOf>), Without<ThirdPersonCamera>>,
    parents: Query<&GlobalTransform>,
    children: Query<&Children>,
    sensors: Query<(), With<Sensor>>,
    spatial: SpatialQuery,
    mut cursors: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    let dt = time.delta_secs();
    let clicked = mouse.is_some_and(|m| m.just_pressed(MouseButton::Left));
    let mask = settings.as_ref().map_or(LayerMask::ALL, |s| LayerMask(s.physics.raycast_mask()));
    for (e, cam, state, mut transform, child_of) in &mut cameras {
        if cam.target.is_empty() {
            warn_once!("ThirdPersonCamera on {e} has no target: name the object it should orbit");
            continue;
        }
        let Some((target, _, target_transform, target_parent)) = targets.iter().find(|(_, n, _, _)| n.as_str() == cam.target) else {
            warn_once!("ThirdPersonCamera on {e}: no object named '{}' to orbit", cam.target);
            continue;
        };
        // The target's world placement (it may have moved this frame, so its
        // GlobalTransform is not up to date yet: its parent's is).
        let (target_pos, target_rot) = match target_parent.and_then(|p| parents.get(p.parent()).ok()) {
            Some(g) => (g.transform_point(target_transform.translation), g.rotation() * target_transform.rotation),
            None => (target_transform.translation, target_transform.rotation),
        };
        let (min_d, max_d) = (cam.min_distance.min(cam.max_distance).max(0.0), cam.min_distance.max(cam.max_distance).max(0.0));
        let (min_pitch, max_pitch) = (cam.min_pitch_degrees.to_radians(), cam.max_pitch_degrees.to_radians());
        let pivot_target = target_pos + cam.pivot_offset;

        let starting = state.is_none();
        let mut st = match state.as_deref() {
            Some(s) => s.clone(),
            // Play started (or the camera was added): behind the target.
            None => {
                let zoom = cam.distance.clamp(min_d, max_d);
                ThirdPersonCameraState {
                    yaw: heading_yaw(target_rot),
                    pitch: cam.start_pitch_degrees.to_radians().clamp(min_pitch.min(max_pitch), min_pitch.max(max_pitch)),
                    zoom,
                    distance: zoom,
                    pivot: pivot_target,
                }
            }
        };
        let (look, look_pointer) = actions.get(&cam.look_action).map_or((Vec2::ZERO, false), |s| (s.value, s.from_pointer));
        let degrees = Vec2::new(
            input_amount(look.x, look_pointer, cam.mouse_sensitivity, cam.stick_speed_degrees, dt),
            input_amount(look.y, look_pointer, cam.mouse_sensitivity, cam.stick_speed_degrees, dt),
        );
        let turn = degrees * (std::f32::consts::PI / 180.0);
        (st.yaw, st.pitch) = orbit(st.yaw, st.pitch, turn, cam.invert_y, min_pitch, max_pitch);

        let (zoom, zoom_pointer) = actions.get(&cam.zoom_action).map_or((0.0, false), |s| (s.value.y, s.from_pointer));
        st.zoom = (st.zoom - input_amount(zoom, zoom_pointer, cam.zoom_per_wheel_line, cam.zoom_speed, dt)).clamp(min_d, max_d);

        let k = damp_factor(cam.follow_damping, dt);
        st.pivot = st.pivot.lerp(pivot_target, k);
        let rotation = orbit_rotation(st.yaw, st.pitch);
        let back = rotation * Vec3::Z;
        let wall = if cam.avoid_walls {
            let mut excluded: Vec<Entity> = vec![e, target];
            excluded.extend(children.iter_descendants(target));
            let filter = SpatialQueryFilter::from_mask(mask).with_excluded_entities(excluded);
            let sphere = Collider::sphere(cam.collision_radius.max(0.01));
            spatial
                .cast_shape_predicate(
                    &sphere,
                    st.pivot,
                    Quat::IDENTITY,
                    Dir3::new(back).unwrap_or(Dir3::Z),
                    &ShapeCastConfig::from_max_distance(st.zoom),
                    &filter,
                    &|hit| !sensors.contains(hit),
                )
                .map(|hit| hit.distance)
        } else {
            None
        };
        st.distance = next_distance(st.distance, st.zoom, wall, k);

        // World → the camera's own space (when it is a child).
        let world_pos = st.pivot + back * st.distance;
        match child_of.and_then(|p| parents.get(p.parent()).ok()) {
            Some(g) => {
                transform.translation = g.affine().inverse().transform_point3(world_pos);
                transform.rotation = (g.rotation().inverse() * rotation).normalize();
            }
            None => {
                transform.translation = world_pos;
                transform.rotation = rotation;
            }
        }

        if cam.lock_cursor && (starting || clicked) {
            for mut c in &mut cursors {
                if c.grab_mode != CursorGrabMode::Locked || c.visible {
                    c.grab_mode = CursorGrabMode::Locked;
                    c.visible = false;
                }
            }
        }
        match state {
            Some(mut s) => *s = st,
            None => {
                commands.entity(e).insert(st);
            }
        }
    }
}

// ---- GameObject ▸ Character ▸ Third Person Player ----------------------------

pub(crate) fn build(app: &mut App) {
    app.add_create_menu_item(CreateMenuItem {
        menu: "Character",
        label: "Third Person Player",
        kind: "third_person_player",
        spawn: spawn_third_person_player,
    });
}

/// `base`, or `base (1)`, `base (2)`… whichever no scene object has.
fn unused_name(world: &mut World, base: &str) -> String {
    let mut q = world.query_filtered::<&Name, Without<EditorOnly>>();
    let names: std::collections::HashSet<String> = q.iter(world).map(|n| n.as_str().to_string()).collect();
    if !names.contains(base) {
        return base.to_string();
    }
    (1..).map(|i| format!("{base} ({i})")).find(|n| !names.contains(n)).unwrap_or_else(|| base.to_string())
}

/// Unity's Starter Assets Third Person Controller, in one click: a Player
/// (a `CharacterController3d` that walks relative to the camera, with a
/// capsule "Body" child as a stand-in model) and the scene's primary 3D
/// `GameCamera` (a new "Main Camera" when there is none) orbiting it with a
/// [`ThirdPersonCamera`]. Replace the Body with an imported model: drop the
/// model under the Player and delete the Body.
pub(crate) fn spawn_third_person_player(world: &mut World, _context: Option<Entity>) -> Entity {
    let player_name = unused_name(world, "Player");
    let controller = CharacterController3d::default();
    let pivot = Vec3::Y * 1.4;

    // The camera: the primary 3D game camera, else a new one.
    let mut game_cameras = world.query_filtered::<(Entity, &GameCamera), Without<EditorOnly>>();
    let existing = game_cameras.iter(world).filter(|(_, c)| c.primary && !c.two_d).map(|(e, _)| e).min_by_key(|e| e.index());
    let camera = match existing {
        Some(c) => c,
        None => {
            let name = unused_name(world, "Main Camera");
            world.spawn((Name::new(name), Transform::default(), Visibility::default(), GameCamera::default())).id()
        }
    };
    let camera_name = match world.get::<Name>(camera) {
        Some(n) => n.as_str().to_string(),
        None => {
            let name = unused_name(world, "Main Camera");
            world.entity_mut(camera).insert(Name::new(name.clone()));
            name
        }
    };
    let rig = ThirdPersonCamera { target: player_name.clone(), pivot_offset: pivot, ..default() };
    // Behind the player, as Play will start.
    let start = orbit_rotation(0.0, rig.start_pitch_degrees.to_radians());
    let camera_transform = Transform::from_translation(pivot + start * Vec3::Z * rig.distance).with_rotation(start);
    let mut camera_entity = world.entity_mut(camera);
    if camera_entity.take::<FollowTarget>().is_some() {
        info!("Third Person Player: the ThirdPersonCamera replaces the FollowTarget on '{camera_name}'");
    }
    camera_entity.insert((rig, camera_transform));
    // (A camera under another object keeps its parent; the camera works in world space.)

    let player = world
        .spawn((
            Name::new(player_name),
            Transform::default(),
            Visibility::default(),
            CharacterController3d {
                relative_to: camera_name,
                turning: crate::character::Turning::Smooth { degrees_per_second: 720.0 },
                ..controller.clone()
            },
        ))
        .id();
    // The stand-in model: a capsule the size of the controller's (its bottom
    // at the Player's origin), with a visor to show where it faces.
    let length = (controller.height - 2.0 * controller.radius).max(0.0);
    let body = world
        .spawn((
            Name::new("Body"),
            Transform::from_xyz(0.0, controller.height * 0.5, 0.0),
            Visibility::default(),
            MeshPrimitive::Capsule { radius: controller.radius, length },
            MaterialSpec { base_color: Color::srgb(0.25, 0.55, 0.85), ..default() },
            ChildOf(player),
        ))
        .id();
    world.spawn((
        Name::new("Visor"),
        Transform::from_xyz(0.0, controller.height * 0.5 - 0.35, -controller.radius * 0.85),
        Visibility::default(),
        MeshPrimitive::Cube { size: Vec3::new(controller.radius * 1.2, 0.15, 0.2) },
        MaterialSpec { base_color: Color::srgb(0.1, 0.1, 0.12), ..default() },
        ChildOf(body),
    ));
    player
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};

    #[test]
    fn mouse_is_per_frame_and_sticks_per_second() {
        // 10 pixels at 0.15°/px: 1.5°, whatever the frame time.
        assert!((input_amount(10.0, true, 0.15, 180.0, 0.5) - 1.5).abs() < 1e-5);
        // A full stick for a 60th of a second at 180°/s: 3°.
        assert!((input_amount(1.0, false, 0.15, 180.0, 1.0 / 60.0) - 3.0).abs() < 1e-4);
    }

    #[test]
    fn orbit_turns_and_clamps_pitch() {
        let (lo, hi) = (-40f32.to_radians(), 70f32.to_radians());
        // Mouse right turns right (yaw goes down), mouse up looks up (pitch goes down).
        let (yaw, pitch) = orbit(0.0, 0.0, Vec2::new(0.1, 0.2), false, lo, hi);
        assert!((yaw + 0.1).abs() < 1e-6 && (pitch + 0.2).abs() < 1e-6);
        let (_, inverted) = orbit(0.0, 0.0, Vec2::new(0.0, 0.2), true, lo, hi);
        assert!((inverted - 0.2).abs() < 1e-6);
        // Pitch stops at the limits, also when they are given the wrong way round.
        assert!((orbit(0.0, 0.0, Vec2::new(0.0, -10.0), false, lo, hi).1 - hi).abs() < 1e-6);
        assert!((orbit(0.0, 0.0, Vec2::new(0.0, 10.0), false, hi, lo).1 - lo).abs() < 1e-6);
        // Yaw wraps.
        let (yaw, _) = orbit(PI - 0.05, 0.0, Vec2::new(-0.1, 0.0), false, lo, hi);
        assert!((yaw - (-PI + 0.05)).abs() < 1e-5, "{yaw}");
    }

    #[test]
    fn orbit_rotation_sits_behind_and_above_looking_at_the_pivot() {
        let rot = orbit_rotation(0.0, 30f32.to_radians());
        let offset = rot * Vec3::Z * 4.0;
        assert!(offset.y > 1.9 && offset.z > 3.4, "behind (+Z) and above: {offset}");
        let forward = rot * Vec3::NEG_Z;
        assert!((forward + offset / 4.0).length() < 1e-5, "looks back at the pivot");
        // Turned a quarter left, it looks along -X from +X.
        let side = orbit_rotation(FRAC_PI_2, 0.0) * Vec3::Z;
        assert!((side - Vec3::X).length() < 1e-5, "{side}");
        assert!((heading_yaw(orbit_rotation(1.0, 0.5)) - 1.0).abs() < 1e-5, "the controller reads the same heading");
    }

    #[test]
    fn walls_pull_in_at_once_and_release_slowly() {
        let k = damp_factor(0.1, 1.0 / 60.0);
        assert!(k > 0.0 && k < 1.0);
        assert_eq!(damp_factor(0.0, 1.0 / 60.0), 1.0, "no damping: there at once");
        // A wall at 1.2 in front of a 4 unit zoom: snap to 1.2.
        assert_eq!(next_distance(4.0, 4.0, Some(1.2), k), 1.2);
        // Wall gone: back out a bit at a time.
        let out = next_distance(1.2, 4.0, None, k);
        assert!(out > 1.2 && out < 4.0, "{out}");
        // A wall farther than the zoom changes nothing; never negative.
        assert_eq!(next_distance(4.0, 4.0, Some(6.0), k), 4.0);
        assert_eq!(next_distance(4.0, 4.0, Some(-1.0), k), 0.0);
    }
}
