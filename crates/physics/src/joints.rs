//! [`Joint3d`]: Unity's joints on avian's. Put one on a body
//! ([`RigidBody3d`]): it ties that body to the `connected_body` named, or to
//! a fixed point in the world when none is named (Unity's empty Connected
//! Body). The avian joint is built when Play starts (and again when the
//! component changes while playing) and taken apart on Stop.

use avian3d::prelude::*;
use bevy::prelude::*;
use bevy::camera::visibility::RenderLayers;
use editor_runtime::EditorOnly;

use crate::{PhysicsDebugSettings, RigidBody3d};

/// What a [`Joint3d`] allows.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum JointKind {
    /// Holds the two bodies together (Unity's Fixed Joint).
    #[default]
    Fixed,
    /// Turns around `axis` (Unity's Hinge Joint): doors, wheels, levers.
    Hinge,
    /// Slides along `axis` (a Configurable Joint with one free axis):
    /// drawers, pistons, lifts.
    Slider,
    /// Turns any way around the anchor (Unity's Character Joint): chains,
    /// ragdoll shoulders.
    Ball,
    /// Pulls back to the distance the bodies start at (Unity's Spring Joint).
    Spring,
}

/// A joint between this body and another, or the world (Unity's Fixed /
/// Hinge / Spring / Character / Configurable Joint). Needs a
/// [`RigidBody3d`] on the same object.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct Joint3d {
    pub kind: JointKind,
    /// The body it is tied to, by name; empty = a fixed point in the world.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub connected_body: String,
    /// Where the joint is, in this object's space (Unity's Anchor).
    pub anchor: Vec3,
    /// Hinge: the axis it turns around; Slider: the axis it slides along;
    /// Ball: the twist axis. In this object's space.
    pub axis: Vec3,
    /// Limit the motion to `min`..`max`: degrees for a Hinge (Ball: the
    /// swing cone uses `max`), metres for a Slider or Spring.
    pub use_limits: bool,
    pub min: f32,
    pub max: f32,
    /// Spring: how hard it pulls back (N/m). Other kinds: 0 = rigid, more =
    /// softer is lower (stiffness).
    pub spring: f32,
    /// Hinge / Slider: drive it at `motor_speed` (degrees or metres a
    /// second) with up to `motor_force` (Unity's Use Motor).
    pub use_motor: bool,
    pub motor_speed: f32,
    pub motor_force: f32,
    /// The joint breaks (goes away) when it pulls harder than this, in
    /// newtons; 0 = never (Unity's Break Force). Scripts on the object get
    /// `on_joint_break(force)`.
    pub break_force: f32,
    /// The two bodies collide with each other (Unity's Enable Collision).
    pub enable_collision: bool,
}

impl Default for Joint3d {
    fn default() -> Self {
        Self {
            kind: JointKind::Fixed,
            connected_body: String::new(),
            anchor: Vec3::ZERO,
            axis: Vec3::X,
            use_limits: false,
            min: -45.0,
            max: 45.0,
            spring: 0.0,
            use_motor: false,
            motor_speed: 90.0,
            motor_force: 100.0,
            break_force: 0.0,
            enable_collision: false,
        }
    }
}

/// Runtime: the avian joint built from a [`Joint3d`] (None when it could
/// not be built) and the world point it holds on to.
#[derive(Component, Clone, Copy, Debug)]
pub struct JointApplied {
    pub joint: Option<Entity>,
    pub world_anchor: Option<Entity>,
}

/// Runtime marker on an avian joint entity built from a [`Joint3d`].
#[derive(Component, Clone, Copy, Debug)]
pub struct JointOf {
    pub body: Entity,
    pub break_force: f32,
}

/// A [`Joint3d`] broke (its force passed `break_force`).
#[derive(Message, Clone, Copy, Debug)]
pub struct JointBroke {
    pub entity: Entity,
    pub force: f32,
}

fn despawn_built(commands: &mut Commands, applied: &JointApplied) {
    for e in [applied.joint, applied.world_anchor].into_iter().flatten() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_despawn();
        }
    }
}

/// [`Joint3d`] → an avian joint, when Play starts and whenever it changes.
#[allow(clippy::type_complexity)]
pub(crate) fn apply_joints(
    mut commands: Commands,
    q: Query<(Entity, Ref<Joint3d>, &GlobalTransform, Option<&JointApplied>), (With<RigidBody3d>, Without<EditorOnly>)>,
    bodies: Query<(Entity, &Name, &GlobalTransform), (With<RigidBody3d>, Without<EditorOnly>)>,
) {
    for (e, joint, gt, applied) in &q {
        if applied.is_some() && !joint.is_changed() {
            continue;
        }
        if let Some(a) = applied {
            despawn_built(&mut commands, a);
        }
        let anchor = gt.transform_point(joint.anchor);
        let wanted = joint.connected_body.trim();
        let (other, other_point, world_anchor) = if wanted.is_empty() {
            let a = commands
                .spawn((
                    Name::new("Joint anchor (play)"),
                    EditorOnly,
                    JointAnchorMarker,
                    RigidBody::Static,
                    Transform::from_translation(anchor),
                ))
                .id();
            (a, anchor, Some(a))
        } else {
            match bodies.iter().find(|(b, n, _)| *b != e && n.as_str() == wanted) {
                Some((b, _, bgt)) => (b, bgt.translation(), None),
                None => {
                    warn!("Joint3d on {e}: no other rigid body named '{wanted}' (the joint is left out)");
                    commands.entity(e).insert(JointApplied { joint: None, world_anchor: None });
                    continue;
                }
            }
        };
        let basis = gt.compute_transform().rotation;
        let axis = joint.axis.try_normalize().unwrap_or(Vec3::X);
        let compliance = if joint.spring > 0.0 { 1.0 / joint.spring } else { 0.0 };
        let (lo, hi) = (joint.min.min(joint.max), joint.min.max(joint.max));
        // Unity's motor: reach the target speed with at most the force given.
        let velocity_motor = MotorModel::AccelerationBased { stiffness: 0.0, damping: 10.0 };
        let mut ec = commands.spawn((Name::new("Joint (play)"), EditorOnly, JointOf { body: e, break_force: joint.break_force }));
        match joint.kind {
            JointKind::Fixed => {
                ec.insert(
                    FixedJoint::new(other, e)
                        .with_anchor(anchor)
                        .with_basis(basis)
                        .with_point_compliance(compliance)
                        .with_angle_compliance(compliance),
                );
            }
            JointKind::Hinge => {
                let mut j =
                    RevoluteJoint::new(other, e).with_anchor(anchor).with_basis(basis).with_hinge_axis(axis).with_point_compliance(compliance);
                if joint.use_limits {
                    j = j.with_angle_limits(lo.to_radians(), hi.to_radians());
                }
                if joint.use_motor {
                    j = j.with_motor(
                        AngularMotor::new(velocity_motor)
                            .with_target_velocity(joint.motor_speed.to_radians())
                            .with_max_torque(joint.motor_force.max(0.0)),
                    );
                }
                ec.insert(j);
            }
            JointKind::Slider => {
                let mut j = PrismaticJoint::new(other, e)
                    .with_anchor(anchor)
                    .with_basis(basis)
                    .with_slider_axis(axis)
                    .with_align_compliance(compliance)
                    .with_angle_compliance(compliance);
                if joint.use_limits {
                    j = j.with_limits(lo, hi);
                }
                if joint.use_motor {
                    j = j.with_motor(
                        LinearMotor::new(velocity_motor)
                            .with_target_velocity(joint.motor_speed)
                            .with_max_force(joint.motor_force.max(0.0)),
                    );
                }
                ec.insert(j);
            }
            JointKind::Ball => {
                let mut j = SphericalJoint::new(other, e).with_anchor(anchor).with_basis(basis).with_twist_axis(axis).with_point_compliance(compliance);
                if joint.use_limits {
                    j = j.with_swing_limits(0.0, hi.abs().to_radians());
                }
                ec.insert(j);
            }
            JointKind::Spring => {
                // The distance the bodies start at, between this object's
                // anchor and the other body's origin (or the world point).
                let rest = anchor.distance(other_point);
                let (near, far) = if joint.use_limits { (lo.max(0.0), hi.max(0.0)) } else { (rest, rest) };
                ec.insert(
                    DistanceJoint::new(other, e)
                        .with_local_anchor1(Vec3::ZERO)
                        .with_local_anchor2(joint.anchor)
                        .with_limits(near, far)
                        .with_compliance(compliance),
                );
            }
        }
        if !joint.enable_collision {
            ec.insert(JointCollisionDisabled);
        }
        if joint.break_force > 0.0 {
            ec.insert(JointForces::new());
        }
        let built = ec.id();
        commands.entity(e).insert(JointApplied { joint: Some(built), world_anchor });
    }
}

/// A joint pulling harder than its `break_force` breaks, as in Unity: it is
/// taken out and [`JointBroke`] tells the object (scripts get
/// `on_joint_break(force)`). Read after each physics step's forces.
pub(crate) fn break_joints(
    mut commands: Commands,
    joints: Query<(Entity, &JointOf, &JointForces)>,
    mut applied: Query<&mut JointApplied>,
    mut broke: MessageWriter<JointBroke>,
) {
    for (e, of, forces) in &joints {
        let force = forces.force().length();
        if of.break_force > 0.0 && force > of.break_force {
            commands.entity(e).try_despawn();
            if let Ok(mut a) = applied.get_mut(of.body) {
                a.joint = None;
            }
            broke.write(JointBroke { entity: of.body, force });
        }
    }
}

/// A [`Joint3d`] removed while playing: its avian joint goes too.
pub(crate) fn remove_unauthored_joints(
    mut commands: Commands,
    q: Query<(Entity, &JointApplied), Without<Joint3d>>,
) {
    for (e, applied) in &q {
        despawn_built(&mut commands, applied);
        commands.entity(e).remove::<JointApplied>();
    }
}

/// Stop: the joints and world points Play built go (they are not scene
/// objects, so restoring the scene doesn't take them).
pub(crate) fn remove_play_joints(world: &mut World) {
    let built: Vec<Entity> =
        world.query_filtered::<Entity, Or<(With<JointOf>, With<JointAnchorMarker>)>>().iter(world).collect();
    for e in built {
        world.despawn(e);
    }
}

/// Runtime marker on a world point a [`Joint3d`] holds on to.
#[derive(Component, Clone, Copy, Debug)]
pub struct JointAnchorMarker;

/// Joint gizmos: on the editor's layer and drawn in front of meshes (an
/// anchor usually sits inside or between bodies).
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct JointGizmos;

pub(crate) fn configure_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<JointGizmos>();
    config.render_layers = RenderLayers::layer(crate::EDITOR_GIZMO_LAYER);
    config.line.width = 2.0;
    config.depth_bias = -1.0;
}

/// The joints in the Scene view with the collider wireframes: the anchor,
/// the axis (a ring around a hinge's), a line to the connected body.
pub(crate) fn draw_joints(
    mut gizmos: Gizmos<JointGizmos>,
    settings: Res<PhysicsDebugSettings>,
    cameras: Query<(&Camera, &RenderLayers)>,
    q: Query<(&Joint3d, &GlobalTransform), Without<EditorOnly>>,
    bodies: Query<(&Name, &GlobalTransform), (With<RigidBody3d>, Without<EditorOnly>)>,
) {
    if !settings.show_colliders || !crate::gizmos::editor_camera_present(&cameras) {
        return;
    }
    let color = Color::srgb(1.0, 0.72, 0.2);
    for (j, gt) in &q {
        let a = gt.transform_point(j.anchor);
        gizmos.sphere(Isometry3d::from_translation(a), 0.05, color);
        let axis = gt.compute_transform().rotation * j.axis.normalize_or_zero();
        if matches!(j.kind, JointKind::Hinge | JointKind::Slider | JointKind::Ball) && axis != Vec3::ZERO {
            gizmos.line(a - axis * 0.4, a + axis * 0.4, color);
            if j.kind == JointKind::Hinge {
                gizmos.circle(Isometry3d::new(a, Quat::from_rotation_arc(Vec3::Z, axis)), 0.18, color);
            }
        }
        let wanted = j.connected_body.trim();
        if let Some((_, other)) = bodies.iter().find(|(n, _)| !wanted.is_empty() && n.as_str() == wanted) {
            gizmos.line(a, other.translation(), color.with_alpha(0.6));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_unity() {
        let j = Joint3d::default();
        assert_eq!((j.kind, j.axis, j.break_force, j.enable_collision), (JointKind::Fixed, Vec3::X, 0.0, false));
    }
}
