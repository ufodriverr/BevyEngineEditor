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
/// Input: with `keyboard` on, WASD / arrows move (relative to world axes) and
/// Space jumps. Scripts can drive it instead with `this.move(dir)` / `this.jump()`.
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
            // The Move action's y is forward: -Z.
            let m = actions.vector("Move");
            input += Vec3::new(m.x, 0.0, -m.y);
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
            let facing = Transform::from_translation(world_position).looking_at(world_position + flat, Vec3::Y).rotation;
            transform.rotation = (parent.rotation.inverse() * facing).normalize();
        }
    }
}
