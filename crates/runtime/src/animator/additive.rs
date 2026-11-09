//! Additive layers like Unity's: an Additive layer adds each clip's
//! *change* from its reference pose (the clip's first frame, Unity's
//! default) on top of the layers below, instead of the clip's raw values. A
//! "lean" clip that tilts the spine 10° tilts whatever the Base Layer plays
//! by 10°; its unchanged bones change nothing.
//!
//! Bevy's `Add` node adds what the clips hold: base translation + weight x
//! value, `slerp(identity, value, weight) x` base rotation (the turn applied
//! in the parent's space), base scale + weight x value. So the Animator
//! plays, on an Additive layer, a copy of each clip whose keys are the
//! differences ([`additive_clip`], [`additive_delta`]): translation
//! `value - reference`, rotation `value x reference^-1` (the turn from the
//! reference, in the parent's space as Bevy applies it; the same as Unity's
//! `reference^-1 x value` on top when the pose below is near the
//! reference), scale `value - reference` (Bevy adds scales; Unity
//! multiplies the ratio: the same when the pose below has the reference's
//! scale). [`apply_additive`] is Bevy's add written out, for the tests.

use bevy::animation::animation_curves::{AnimatableCurve, AnimatableKeyframeCurve};
use bevy::animation::{AnimationClip, animated_field};
use bevy::prelude::*;

/// A pose's change from the reference pose, as an additive clip stores it.
pub fn additive_delta(value: Transform, reference: Transform) -> Transform {
    Transform {
        translation: value.translation - reference.translation,
        rotation: (value.rotation * reference.rotation.inverse()).normalize(),
        scale: value.scale - reference.scale,
    }
}

/// What Bevy's `Add` node makes of `base` and a `delta` at `weight`.
pub fn apply_additive(base: Transform, delta: Transform, weight: f32) -> Transform {
    Transform {
        translation: base.translation + delta.translation * weight,
        rotation: (Quat::IDENTITY.slerp(delta.rotation, weight) * base.rotation).normalize(),
        scale: base.scale + delta.scale * weight,
    }
}

/// Frames per second the additive curves are sampled at.
const SAMPLE_FPS: f32 = 60.0;

/// `clip` as an additive clip: every bone it animates keyed with its change
/// from the clip's first frame (the parts it animates: translation, rotation,
/// scale; morph weights are left out). Same length as the clip.
pub fn additive_clip(clip: &AnimationClip) -> AnimationClip {
    let mut out = AnimationClip::default();
    let d = clip.duration().max(1e-3);
    let n = ((d * SAMPLE_FPS).ceil() as usize).max(1);
    let times: Vec<f32> = (0..=n).map(|f| d * f as f32 / n as f32).collect();
    let targets: Vec<_> = clip.curves().keys().copied().collect();
    for id in targets {
        if let Some(reference) = clip.sample_clamped(animated_field!(Transform::translation), id, 0.0) {
            let keys = times.iter().map(|&t| (t, clip.sample_clamped(animated_field!(Transform::translation), id, t).unwrap_or(reference) - reference));
            if let Ok(curve) = AnimatableKeyframeCurve::new(keys) {
                out.add_curve_to_target(id, AnimatableCurve::new(animated_field!(Transform::translation), curve));
            }
        }
        if let Some(reference) = clip.sample_clamped(animated_field!(Transform::rotation), id, 0.0) {
            let inverse = reference.inverse();
            let keys = times.iter().map(|&t| {
                let value = clip.sample_clamped(animated_field!(Transform::rotation), id, t).unwrap_or(reference);
                (t, (value * inverse).normalize())
            });
            if let Ok(curve) = AnimatableKeyframeCurve::new(keys) {
                out.add_curve_to_target(id, AnimatableCurve::new(animated_field!(Transform::rotation), curve));
            }
        }
        if let Some(reference) = clip.sample_clamped(animated_field!(Transform::scale), id, 0.0) {
            let keys = times.iter().map(|&t| (t, clip.sample_clamped(animated_field!(Transform::scale), id, t).unwrap_or(reference) - reference));
            if let Ok(curve) = AnimatableKeyframeCurve::new(keys) {
                out.add_curve_to_target(id, AnimatableCurve::new(animated_field!(Transform::scale), curve));
            }
        }
    }
    out.set_duration(clip.duration());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::animation::AnimationTargetId;

    fn close(a: Transform, b: Transform) -> bool {
        a.translation.distance(b.translation) < 1e-4 && a.rotation.angle_between(b.rotation) < 1e-4 && a.scale.distance(b.scale) < 1e-4
    }

    #[test]
    fn a_pose_on_its_reference_comes_back_whole() {
        let reference = Transform { translation: Vec3::new(0.0, 1.0, 0.2), rotation: Quat::from_rotation_x(0.3), scale: Vec3::ONE };
        let value = Transform { translation: Vec3::new(0.1, 1.2, 0.2), rotation: Quat::from_rotation_x(0.3) * Quat::from_rotation_z(0.4), scale: Vec3::splat(1.5) };
        let delta = additive_delta(value, reference);
        // On top of the reference at full weight: the clip's own value.
        assert!(close(apply_additive(reference, delta, 1.0), value));
        // Weight 0: the pose below, untouched.
        assert!(close(apply_additive(reference, delta, 0.0), reference));
        // The first frame is the reference: no change at all.
        assert!(close(additive_delta(reference, reference), Transform { scale: Vec3::ZERO, ..default() }));
        // On another pose, the clip's change is added (not its raw values).
        let base = Transform::from_xyz(5.0, 0.0, 0.0);
        let on_base = apply_additive(base, delta, 1.0);
        assert!(on_base.translation.distance(Vec3::new(5.1, 0.2, 0.0)) < 1e-4, "{on_base:?}");
        assert!(on_base.scale.distance(Vec3::splat(1.5)) < 1e-4);
        // Half weight: half the move.
        assert!(apply_additive(base, delta, 0.5).translation.distance(Vec3::new(5.05, 0.1, 0.0)) < 1e-4);
        // The turn: the change from the reference, not the reference's own tilt.
        let turn = apply_additive(Transform::IDENTITY, delta, 1.0).rotation;
        assert!(turn.angle_between(value.rotation * reference.rotation.inverse()) < 1e-4);
        assert!((turn.angle_between(Quat::IDENTITY) - 0.4).abs() < 1e-3, "only the 0.4 rad the clip adds");
    }

    #[test]
    fn additive_clips_key_the_change_from_the_first_frame() {
        let id = AnimationTargetId::from_name(&Name::new("Spine"));
        let mut clip = AnimationClip::default();
        let moves = AnimatableKeyframeCurve::new([(0.0, Vec3::new(0.0, 1.0, 0.0)), (1.0, Vec3::new(0.0, 1.5, 0.0))]).unwrap();
        clip.add_curve_to_target(id, AnimatableCurve::new(animated_field!(Transform::translation), moves));
        let turns = AnimatableKeyframeCurve::new([(0.0, Quat::from_rotation_x(0.2)), (1.0, Quat::from_rotation_x(0.7))]).unwrap();
        clip.add_curve_to_target(id, AnimatableCurve::new(animated_field!(Transform::rotation), turns));
        let add = additive_clip(&clip);
        assert!((add.duration() - 1.0).abs() < 1e-5);
        let t0 = add.sample_clamped(animated_field!(Transform::translation), id, 0.0).unwrap();
        let t1 = add.sample_clamped(animated_field!(Transform::translation), id, 1.0).unwrap();
        assert!(t0.length() < 1e-5 && t1.distance(Vec3::new(0.0, 0.5, 0.0)) < 1e-4);
        let r0 = add.sample_clamped(animated_field!(Transform::rotation), id, 0.0).unwrap();
        let r1 = add.sample_clamped(animated_field!(Transform::rotation), id, 1.0).unwrap();
        assert!(r0.angle_between(Quat::IDENTITY) < 1e-4);
        assert!((r1.angle_between(Quat::IDENTITY) - 0.5).abs() < 1e-3);
        assert!(add.sample_clamped(animated_field!(Transform::scale), id, 0.5).is_none(), "the clip has no scale keys");
    }
}
