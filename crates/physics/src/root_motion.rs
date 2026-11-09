//! Root motion for bodies (Unity's Animator moving a Rigidbody, and a
//! CharacterController through its move): an Animator with Apply Root
//! Motion on, on or under a [`CharacterController3d`] or a [`RigidBody3d`],
//! hands each frame's move to that object (`AnimatorMove` with
//! `RootMotionReceiver::Body`), and this turns it into the body's motion:
//!
//! - a character controller walks at the move's velocity along the ground
//!   (`CharacterState::motion`; height stays the controller's: gravity, jumps,
//!   steps; bake Y into the pose for clips that jump) and turns by the turn;
//! - a dynamic body gets the move as its velocity along the ground (its
//!   vertical speed stays the physics') and the turn as its spin;
//! - a kinematic body moves at the velocity, all of it;
//! - a static body is moved where it goes.
//!
//! Both [`CharacterController3d`] and [`RigidBody3d`] require
//! `RootMotionBody`, which is how the Animator knows a body takes it.

use avian3d::prelude::*;
use bevy::prelude::*;
use editor_runtime::animator::{AnimatorMove, RootMotionBody, RootMotionReceiver};

use crate::{BodyKind, CharacterController3d, CharacterState, PhysicsSetupSystems, RigidBody3d};

pub(crate) fn build(app: &mut App) {
    app.add_message::<AnimatorMove>();
    // (Fails only when the app spawned one of them before the plugin: then root motion moves its Transform.)
    for result in [
        app.try_register_required_components::<CharacterController3d, RootMotionBody>(),
        app.try_register_required_components::<RigidBody3d, RootMotionBody>(),
    ] {
        if let Err(e) = result {
            warn!("root motion for bodies: {e}");
        }
    }
    // Before the controllers move this frame (a move sent after them waits for the next).
    app.add_systems(Update, apply_root_motion.in_set(PhysicsSetupSystems::Characters).before(crate::character::run_character_controllers));
}

/// A turn in world space as a turn of an object whose parent has `parent`'s rotation.
fn local_turn(turn: Quat, parent: Option<&GlobalTransform>) -> Quat {
    match parent {
        Some(p) => {
            let r = p.to_scale_rotation_translation().1;
            r.inverse() * turn * r
        }
        None => turn,
    }
}

/// The velocity and spin of one frame's root motion.
pub fn motion_velocity(delta_position: Vec3, delta_rotation: Quat, dt: f32) -> (Vec3, Vec3) {
    if dt <= 0.0 {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    let (axis, angle) = delta_rotation.to_axis_angle();
    let spin = if angle.abs() < 1e-6 || !axis.is_finite() { Vec3::ZERO } else { axis * (angle / dt) };
    (delta_position / dt, spin)
}

#[allow(clippy::type_complexity)]
fn apply_root_motion(
    mut moves: MessageReader<AnimatorMove>,
    mut q: Query<(
        &mut Transform,
        Option<&ChildOf>,
        Option<&mut CharacterState>,
        Option<&RigidBody3d>,
        Option<&mut LinearVelocity>,
        Option<&mut AngularVelocity>,
    )>,
    globals: Query<&GlobalTransform>,
) {
    for m in moves.read() {
        let RootMotionReceiver::Body(e) = m.receiver else { continue };
        let Ok((mut transform, child_of, state, body, linear, angular)) = q.get_mut(e) else { continue };
        let parent = child_of.and_then(|c| globals.get(c.parent()).ok());
        let (velocity, spin) = motion_velocity(m.delta_position, m.delta_rotation, m.dt);
        if let Some(mut state) = state {
            // A character controller: walk at the move's speed, turn by the turn.
            state.motion = Some(Vec3::new(velocity.x, 0.0, velocity.z));
            transform.rotation = (local_turn(m.delta_rotation, parent) * transform.rotation).normalize();
            continue;
        }
        let kind = body.map(|b| b.kind);
        match (kind, linear, angular) {
            (Some(BodyKind::Dynamic), Some(mut linear), Some(mut angular)) => {
                linear.0 = Vec3::new(velocity.x, linear.0.y, velocity.z);
                angular.0 = spin;
            }
            (Some(BodyKind::Kinematic), Some(mut linear), Some(mut angular)) => {
                linear.0 = velocity;
                angular.0 = spin;
            }
            // A static body, or one physics hasn't set up yet: moved where it goes.
            _ => {
                let local_move = match parent {
                    Some(p) => p.affine().inverse().transform_vector3(m.delta_position),
                    None => m.delta_position,
                };
                transform.translation += local_move;
                transform.rotation = (local_turn(m.delta_rotation, parent) * transform.rotation).normalize();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frames_move_becomes_a_velocity() {
        let (v, spin) = motion_velocity(Vec3::new(0.0, 0.0, -0.05), Quat::from_rotation_y(0.02), 0.01);
        assert!(v.distance(Vec3::new(0.0, 0.0, -5.0)) < 1e-4);
        assert!(spin.distance(Vec3::new(0.0, 2.0, 0.0)) < 1e-3, "{spin}");
        assert_eq!(motion_velocity(Vec3::ONE, Quat::IDENTITY, 0.0), (Vec3::ZERO, Vec3::ZERO));
        assert_eq!(motion_velocity(Vec3::ZERO, Quat::IDENTITY, 0.016).1, Vec3::ZERO);
        // A turn under a parent turned a quarter round about up stays about up.
        let parent = GlobalTransform::from(Transform::from_rotation(Quat::from_rotation_y(1.0)));
        let t = local_turn(Quat::from_rotation_y(0.3), Some(&parent));
        assert!(t.angle_between(Quat::from_rotation_y(0.3)) < 1e-5);
    }
}
