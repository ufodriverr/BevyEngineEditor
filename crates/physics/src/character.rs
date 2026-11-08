//! A kinematic capsule character controller (Unity's `CharacterController`),
//! built on avian's move-and-slide.

use std::time::Duration;

use avian3d::prelude::*;
use bevy::prelude::*;
use editor_runtime::EditorOnly;

/// Kinematic capsule that walks, slides along walls, climbs gentle slopes, falls
/// and jumps. It brings its own capsule collider (don't add a `Collider3d` or
/// `RigidBody3d` to the same entity). The capsule's bottom is at the entity's origin.
///
/// Input: with `keyboard` on, WASD / arrows move and Space jumps. They move
/// along the world axes, or where the object named in `relative_to` (the
/// camera) looks, like Unity's Starter Assets. Scripts can drive it instead
/// with `this.move(dir)` (a world direction) / `this.jump()`.
///
/// A model (an imported glTF) goes on a child: the controller moves and turns
/// this object, and the child follows.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct CharacterController3d {
    pub radius: f32,
    /// Total height of the capsule (>= 2 × radius).
    pub height: f32,
    /// Walk speed (units/second).
    pub speed: f32,
    /// Upward speed when jumping.
    pub jump_speed: f32,
    /// Gravity acceleration (positive = down).
    pub gravity: f32,
    /// Steepest slope that counts as ground.
    pub max_slope_degrees: f32,
    /// Built-in player input: the project's Move and Jump input actions
    /// (WASD / arrows / left stick, Space / the gamepad's South button;
    /// Project Settings ▸ Input).
    pub keyboard: bool,
    /// Turn to face the movement direction.
    pub face_movement: bool,
    /// How it turns toward where it walks (with `face_movement`).
    pub turning: Turning,
    /// The built-in input moves relative to this object's facing (by its
    /// `Name`; usually the camera): W walks where it looks, flattened onto the
    /// ground. Empty: along the world axes (W = -Z, D = +X).
    #[reflect(@editor_runtime::AssetField::Object)]
    pub relative_to: String,
    /// Its collision layer (Project Settings ▸ Physics ▸ Layers).
    #[reflect(@editor_runtime::AssetField::Layer)]
    pub layer: String,
}

impl Default for CharacterController3d {
    fn default() -> Self {
        Self {
            radius: 0.4,
            height: 1.8,
            speed: 5.0,
            jump_speed: 6.0,
            gravity: 20.0,
            max_slope_degrees: 50.0,
            keyboard: true,
            face_movement: true,
            turning: Turning::Instant,
            relative_to: String::new(),
            layer: "Default".into(),
        }
    }
}

/// Runtime state of a [`CharacterController3d`] (not saved). Scripts and game
/// code can set `move_input` / `jump` and read `grounded` / `velocity`.
#[derive(Component, Default, Clone, Debug)]
pub struct CharacterState {
    pub velocity: Vec3,
    pub grounded: bool,
    /// Desired horizontal direction for this frame (length ≤ 1). Reset after use.
    pub move_input: Vec3,
    /// Jump on this frame if grounded. Reset after use.
    pub jump: bool,
    shape: Option<(f32, f32)>,
    /// The plain capsule used for move-and-slide (shape casts don't support compound shapes).
    cast_shape: Option<Collider>,
}

/// The entity's own collider: a capsule whose bottom is at the entity origin.
fn body_collider(radius: f32, length: f32) -> Collider {
    Collider::compound(vec![(Vec3::Y * (length * 0.5 + radius), Quat::IDENTITY, Collider::capsule(radius, length))])
}

#[allow(clippy::type_complexity)]
pub fn run_character_controllers(
    mut commands: Commands,
    time: Res<Time>,
    actions: Res<editor_runtime::input_actions::InputActions>,
    mut q: Query<
        (
            Entity,
            &CharacterController3d,
            &mut Transform,
            Option<&mut CharacterState>,
            Option<&ChildOf>,
            Option<&CollisionLayers>,
        ),
        Without<EditorOnly>,
    >,
    parents: Query<&GlobalTransform>,
    named: Query<(&Name, &GlobalTransform)>,
    move_and_slide: MoveAndSlide,
) {
    let dt = time.delta_secs();
    for (e, cc, mut transform, state, child_of, layers) in &mut q {
        let radius = cc.radius.max(0.01);
        let length = (cc.height - 2.0 * radius).max(0.0);
        let Some(mut state) = state else {
            commands.entity(e).insert((
                CharacterState {
                    shape: Some((radius, length)),
                    cast_shape: Some(Collider::capsule(radius, length)),
                    ..default()
                },
                RigidBody::Kinematic,
                body_collider(radius, length),
            ));
            continue;
        };
        if state.shape != Some((radius, length)) {
            state.shape = Some((radius, length));
            state.cast_shape = Some(Collider::capsule(radius, length));
            commands.entity(e).insert(body_collider(radius, length));
            continue;
        }
        let Some(cast_shape) = state.cast_shape.clone() else { continue };
        if dt <= 0.0 {
            continue;
        }

        // Input.
        let mut input = state.move_input;
        if cc.keyboard {
            // The Move action's y is forward: -Z, turned to where `relative_to` looks.
            let heading = if cc.relative_to.is_empty() {
                0.0
            } else if let Some((_, reference)) = named.iter().find(|(n, _)| n.as_str() == cc.relative_to) {
                heading_yaw(reference.rotation())
            } else {
                warn_once!(
                    "CharacterController3d on {e}: no object named '{}' to move relative to; moving along the world axes",
                    cc.relative_to
                );
                0.0
            };
            input += relative_move(actions.vector("Move"), heading);
        }
        input.y = 0.0;
        let input = input.clamp_length_max(1.0);
        let jump = state.jump || (cc.keyboard && actions.just_pressed("Jump"));
        state.move_input = Vec3::ZERO;
        state.jump = false;

        let mut velocity = Vec3::new(input.x * cc.speed, state.velocity.y, input.z * cc.speed);
        if state.grounded && jump {
            velocity.y = cc.jump_speed;
        }
        velocity.y -= cc.gravity * dt;

        let min_ground_dot = cc.max_slope_degrees.to_radians().cos();
        let mut grounded = false;
        // Only what its layer collides with (the Layer Collision Matrix);
        // the layers are set by `sync_collision_layers`.
        let filter = SpatialQueryFilter::from_mask(layers.map_or(LayerMask::ALL, |l| l.filters)).with_excluded_entities([e]);
        // The cast runs in world space; a controller under a moved or turned
        // parent (a prefab instance) converts through the parent's transform.
        let parent = child_of.and_then(|c| parents.get(c.parent()).ok()).map(|g| g.compute_transform()).unwrap_or_default();
        let world_rotation = parent.rotation * transform.rotation;
        let world_position = parent.transform_point(transform.translation);
        let center_offset = world_rotation * Vec3::Y * (length * 0.5 + radius);
        let out = move_and_slide.move_and_slide(
            &cast_shape,
            world_position + center_offset,
            world_rotation,
            velocity,
            Duration::from_secs_f32(dt),
            &MoveAndSlideConfig::default(),
            &filter,
            |hit| {
                if hit.normal.y >= min_ground_dot {
                    grounded = true;
                }
                MoveAndSlideHitResponse::Accept
            },
        );
        let world_position = out.position - center_offset;
        let to_local = parent.compute_affine().inverse();
        transform.translation = to_local.transform_point3(world_position);
        state.velocity = out.projected_velocity;
        if grounded && state.velocity.y < 0.0 {
            state.velocity.y = 0.0;
        }
        state.grounded = grounded;
        let flat = Vec3::new(input.x, 0.0, input.z);
        if cc.face_movement && flat.length_squared() > 1e-4 {
            let target = direction_yaw(flat);
            let yaw = match cc.turning {
                Turning::Instant => target,
                Turning::Smooth { degrees_per_second } => {
                    turn_toward(heading_yaw(world_rotation), target, degrees_per_second.max(0.0).to_radians() * dt)
                }
            };
            transform.rotation = (parent.rotation.inverse() * Quat::from_rotation_y(yaw)).normalize();
        }
    }
}

/// How a [`CharacterController3d`] turns toward where it walks.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum Turning {
    /// At once (characters made before smooth turning keep this).
    #[default]
    Instant,
    /// At most this many degrees a second, like Unity's Starter Assets (the
    /// Third Person Player uses 720).
    Smooth { degrees_per_second: f32 },
}

/// The yaw (radians about +Y; 0 looks along -Z) an upright object facing
/// `d` has. `d` is flattened onto the ground.
pub fn direction_yaw(d: Vec3) -> f32 {
    (-d.x).atan2(-d.z)
}

/// Where `rotation` faces on the ground, as a yaw: its forward (-Z)
/// flattened. Looking straight down (or up), its screen-up is where it faces.
pub fn heading_yaw(rotation: Quat) -> f32 {
    let forward = rotation * Vec3::NEG_Z;
    if Vec2::new(forward.x, forward.z).length_squared() > 1e-6 {
        return direction_yaw(forward);
    }
    let up = rotation * Vec3::Y;
    direction_yaw(if forward.y < 0.0 { up } else { -up })
}

/// The Move action (x right, y forward) as a world direction on the ground,
/// for a viewer whose heading is `yaw` (0: forward is -Z).
pub fn relative_move(m: Vec2, yaw: f32) -> Vec3 {
    Quat::from_rotation_y(yaw) * Vec3::new(m.x, 0.0, -m.y)
}

/// `a` wrapped into -π..π.
pub fn wrap_angle(a: f32) -> f32 {
    (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// `current` turned toward `target` by at most `max_step` (radians), the
/// short way round.
pub fn turn_toward(current: f32, target: f32, max_step: f32) -> f32 {
    let diff = wrap_angle(target - current);
    if diff.abs() <= max_step { target } else { wrap_angle(current + max_step.copysign(diff)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-5
    }

    #[test]
    fn move_follows_the_viewers_heading() {
        // World axes: W is -Z, D is +X.
        assert!(close(relative_move(Vec2::Y, 0.0), Vec3::NEG_Z));
        assert!(close(relative_move(Vec2::X, 0.0), Vec3::X));
        // A camera turned a quarter left (looking along -X): W walks -X, D walks -Z.
        assert!(close(relative_move(Vec2::Y, FRAC_PI_2), Vec3::NEG_X));
        assert!(close(relative_move(Vec2::X, FRAC_PI_2), Vec3::NEG_Z));
    }

    #[test]
    fn heading_of_a_tilted_camera_is_flat() {
        // Looking along -X and 30° down.
        let rot = Quat::from_euler(EulerRot::YXZ, FRAC_PI_2, -30f32.to_radians(), 0.0);
        assert!((heading_yaw(rot) - FRAC_PI_2).abs() < 1e-5);
        // Straight down, screen-up toward -Z: heading -Z.
        let down = Quat::from_rotation_x(-FRAC_PI_2);
        assert!(heading_yaw(down).abs() < 1e-4, "{}", heading_yaw(down));
        assert!((direction_yaw(Vec3::X) + FRAC_PI_2).abs() < 1e-5, "+X is a quarter right");
    }

    #[test]
    fn turning_takes_the_short_way_and_stops_on_target() {
        assert_eq!(turn_toward(0.0, 0.5, 1.0), 0.5);
        assert!((turn_toward(0.0, 1.0, 0.25) - 0.25).abs() < 1e-6);
        // From 170° to -170°: 20° apart across ±180°, so it turns up past 180°.
        let next = turn_toward(170f32.to_radians(), -170f32.to_radians(), 5f32.to_radians());
        assert!((wrap_angle(next - 175f32.to_radians())).abs() < 1e-5, "{}", next.to_degrees());
        assert!((wrap_angle(3.0 * PI) - PI).abs() < 1e-5 || (wrap_angle(3.0 * PI) + PI).abs() < 1e-5);
    }
}
