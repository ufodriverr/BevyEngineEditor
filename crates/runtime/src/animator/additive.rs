//! Additive layers like Unity's: an Additive layer adds each clip's
//! *change* from its reference pose (the clip's first frame, Unity's
//! default) on top of the layers below, instead of the clip's raw values. A
//! "lean" clip that tilts the spine 10° tilts whatever the Base Layer plays
//! by 10°; its unchanged bones change nothing.
//!
//! Unity adds each bone's change in the bone's own (local) space:
//! translation `base + (value - reference)`, rotation
//! `base x reference^-1 x value` (the clip's turn from its first frame,
//! applied after the pose below, so it turns about the bone's own axes
//! wherever the pose below has put them), at the layer's weight.
//!
//! Bevy's `Add` node adds what the clips hold: base translation + weight x
//! value, `slerp(identity, value, weight) x` base rotation (a turn in the
//! *parent's* space: right only near the reference pose), base scale +
//! weight x value. So the Animator plays, on an Additive layer, a copy of
//! each clip keyed with its translation and scale differences
//! ([`additive_clip`]: `value - reference`; Bevy adds scales, Unity
//! multiplies the ratio, the same when the pose below has the reference's
//! scale), and turns the bones itself after Bevy posed them
//! ([`layered_rotation`], from the original clips: [`local_rotation_delta`],
//! [`apply_local_additive`]). [`additive_delta`] / [`apply_additive`] are
//! the whole-transform math, for the tests.

use bevy::animation::animation_curves::{AnimatableCurve, AnimatableKeyframeCurve};
use bevy::animation::{AnimationClip, AnimationTargetId, animated_field};
use bevy::prelude::*;

/// A pose's change from the reference pose (Unity's additive delta: the
/// rotation in the bone's own space).
pub fn additive_delta(value: Transform, reference: Transform) -> Transform {
    Transform {
        translation: value.translation - reference.translation,
        rotation: (reference.rotation.inverse() * value.rotation).normalize(),
        scale: value.scale - reference.scale,
    }
}

/// Unity's additive layer on `base` with a `delta` at `weight`.
pub fn apply_additive(base: Transform, delta: Transform, weight: f32) -> Transform {
    Transform {
        translation: base.translation + delta.translation * weight,
        rotation: apply_local_additive(base.rotation, delta.rotation, weight),
        scale: base.scale + delta.scale * weight,
    }
}

/// A bone's local rotation `base` turned by an additive `delta` (from
/// [`local_rotation_delta`]) at `weight`: `base x slerp(identity, delta, weight)`.
pub fn apply_local_additive(base: Quat, delta: Quat, weight: f32) -> Quat {
    (base * Quat::IDENTITY.slerp(delta, weight)).normalize()
}

/// The rotation change of the bone `id` an Additive layer's clips add now:
/// each clip's `reference^-1 x value` (its first frame is the reference),
/// at its time (seconds) and blended by the clips' weights as Bevy blends
/// a layer's clips. `None` when no clip turns the bone.
pub fn local_rotation_delta(clips: &[(&AnimationClip, f32, f32)], id: AnimationTargetId) -> Option<Quat> {
    let mut blended: Option<(Quat, f32)> = None;
    for &(clip, time, weight) in clips {
        if weight <= 0.0 {
            continue;
        }
        let Some(reference) = clip.sample_clamped(animated_field!(Transform::rotation), id, 0.0) else { continue };
        let value = clip.sample_clamped(animated_field!(Transform::rotation), id, time).unwrap_or(reference);
        let delta = (reference.inverse() * value).normalize();
        blended = Some(match blended {
            None => (delta, weight),
            Some((q, w)) => (q.slerp(delta, weight / (w + weight)), w + weight),
        });
    }
    blended.map(|(q, _)| q)
}

/// One layer over the Base Layer this frame, for [`layered_rotation`].
pub struct LayerTurn<'a> {
    /// An Additive layer (its clips turn the bones); an Override layer
    /// above an Additive one covers its turn by its weight.
    pub additive: bool,
    pub weight: f32,
    /// The layer's mask group (0: no Avatar Mask).
    pub mask_bit: u64,
    /// Additive layers: the clips playing, (original clip, time in seconds, weight).
    pub clips: Vec<(&'a AnimationClip, f32, f32)>,
}

/// The local rotation of the bone `id` once the Additive layers in `layers`
/// (bottom up) turned it from `base` (the layers below's pose, Bevy's):
/// each Additive layer's turn at its weight, less what Override layers
/// above it cover (their weight, where their mask lets them). `masked`: the
/// bone's mask groups (the layers whose Avatar Mask leaves it out). `None`
/// when no Additive layer turns it.
pub fn layered_rotation(base: Quat, layers: &[LayerTurn], masked: u64, id: AnimationTargetId) -> Option<Quat> {
    let drives = |l: &LayerTurn| l.mask_bit & masked == 0;
    let mut rotation = None;
    for (i, layer) in layers.iter().enumerate() {
        if !layer.additive || layer.weight <= 0.0 || !drives(layer) {
            continue;
        }
        let Some(delta) = local_rotation_delta(&layer.clips, id) else { continue };
        let covered: f32 = layers[i + 1..].iter().filter(|l| !l.additive && drives(*l)).map(|l| 1.0 - l.weight.clamp(0.0, 1.0)).product();
        let weight = layer.weight.clamp(0.0, 1.0) * covered;
        rotation = Some(apply_local_additive(rotation.unwrap_or(base), delta, weight));
    }
    rotation
}

/// Frames per second the additive curves are sampled at.
const SAMPLE_FPS: f32 = 60.0;

/// `clip` as an additive clip for Bevy's `Add` node: every bone it moves or
/// scales keyed with its change from the clip's first frame (translation,
/// scale; rotations are turned by [`layered_rotation`] in the bone's own
/// space, which Bevy's node can't; morph weights are left out). Same length
/// as the clip.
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

/// Whether `clip` keys the rotation of the bone `id`.
pub fn turns_bone(clip: &AnimationClip, id: AnimationTargetId) -> bool {
    clip.sample_clamped(animated_field!(Transform::rotation), id, 0.0).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // The turn: only the 0.4 rad the clip adds, not the reference's own tilt.
        let turn = apply_additive(Transform::IDENTITY, delta, 1.0).rotation;
        assert!((turn.angle_between(Quat::IDENTITY) - 0.4).abs() < 1e-3);
    }

    fn chain_clip(upper: AnimationTargetId, lower: AnimationTargetId) -> AnimationClip {
        // The reference (first frame): both bones bent 0.3 rad about X;
        // one second later each has turned 0.5 rad more about its own Z.
        let mut clip = AnimationClip::default();
        for id in [upper, lower] {
            let keys = [(0.0, Quat::from_rotation_x(0.3)), (1.0, Quat::from_rotation_x(0.3) * Quat::from_rotation_z(0.5))];
            clip.add_curve_to_target(id, AnimatableCurve::new(animated_field!(Transform::rotation), AnimatableKeyframeCurve::new(keys).unwrap()));
        }
        clip
    }

    /// A two-bone chain posed far from the clip's reference (the arm raised
    /// 90° by the Base Layer): Unity's additive turns each bone about its own
    /// axes, `base x reference^-1 x value`; the parent-space turn Bevy's Add
    /// node makes would swing the arm the wrong way.
    #[test]
    fn additive_turns_are_in_each_bones_own_space() {
        let upper = AnimationTargetId::from_name(&Name::new("UpperArm"));
        let lower = AnimationTargetId::from_name(&Name::new("LowerArm"));
        let clip = chain_clip(upper, lower);
        let base_upper = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Quat::from_rotation_x(1.0);
        let base_lower = Quat::from_rotation_y(-0.8);
        let layer = LayerTurn { additive: true, weight: 1.0, mask_bit: 0, clips: vec![(&clip, 1.0, 1.0)] };
        let layers = [layer];
        let up = layered_rotation(base_upper, &layers, 0, upper).unwrap();
        let low = layered_rotation(base_lower, &layers, 0, lower).unwrap();
        let unity = |base: Quat| base * Quat::from_rotation_x(0.3).inverse() * (Quat::from_rotation_x(0.3) * Quat::from_rotation_z(0.5));
        assert!(up.angle_between(unity(base_upper)) < 1e-4);
        assert!(low.angle_between(unity(base_lower)) < 1e-4);
        // Each bone turned 0.5 rad about its own Z axis, wherever the base put it.
        assert!((base_upper.inverse() * up).angle_between(Quat::from_rotation_z(0.5)) < 1e-4);
        // The hand's direction: the chain's world turn, bone after bone.
        let tip = (up * low) * Vec3::Y;
        let expected = (unity(base_upper) * unity(base_lower)) * Vec3::Y;
        assert!(tip.distance(expected) < 1e-4, "{tip} vs {expected}");
        let parent_space = (Quat::from_rotation_x(0.3) * Quat::from_rotation_z(0.5)) * Quat::from_rotation_x(0.3).inverse();
        let bevy_add = (parent_space * base_upper) * (parent_space * base_lower) * Vec3::Y;
        assert!(bevy_add.distance(expected) > 0.1, "the parent-space turn differs this far from the reference");
    }

    #[test]
    fn weights_masks_and_override_layers_above() {
        let upper = AnimationTargetId::from_name(&Name::new("UpperArm"));
        let lower = AnimationTargetId::from_name(&Name::new("LowerArm"));
        let clip = chain_clip(upper, lower);
        let base = Quat::from_rotation_y(1.2);
        let half = [LayerTurn { additive: true, weight: 0.5, mask_bit: 0, clips: vec![(&clip, 1.0, 1.0)] }];
        let r = layered_rotation(base, &half, 0, upper).unwrap();
        assert!((base.inverse() * r).angle_between(Quat::from_rotation_z(0.25)) < 1e-4, "half the turn");
        // Masked out of the layer: untouched.
        let masked = [LayerTurn { additive: true, weight: 1.0, mask_bit: 1 << 1, clips: vec![(&clip, 1.0, 1.0)] }];
        assert_eq!(layered_rotation(base, &masked, 1 << 1, upper), None);
        // An Override layer at 0.75 above it covers three quarters of the turn.
        let covered = [
            LayerTurn { additive: true, weight: 1.0, mask_bit: 0, clips: vec![(&clip, 1.0, 1.0)] },
            LayerTurn { additive: false, weight: 0.75, mask_bit: 0, clips: Vec::new() },
        ];
        let r = layered_rotation(base, &covered, 0, upper).unwrap();
        assert!((base.inverse() * r).angle_between(Quat::from_rotation_z(0.125)) < 1e-4);
        // A bone no clip turns: nothing to do.
        let other = AnimationTargetId::from_name(&Name::new("Head"));
        assert_eq!(layered_rotation(base, &half, 0, other), None);
        // At the first frame the clip hasn't changed: the base pose.
        let start = [LayerTurn { additive: true, weight: 1.0, mask_bit: 0, clips: vec![(&clip, 0.0, 1.0)] }];
        assert!(layered_rotation(base, &start, 0, upper).unwrap().angle_between(base) < 1e-5);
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
        assert!(!turns_bone(&add, id), "rotations are turned in the bone's space, not by Bevy's Add");
        assert!(turns_bone(&clip, id));
        let d = local_rotation_delta(&[(&clip, 1.0, 1.0)], id).unwrap();
        assert!((d.angle_between(Quat::IDENTITY) - 0.5).abs() < 1e-3);
        assert!(add.sample_clamped(animated_field!(Transform::scale), id, 0.5).is_none(), "the clip has no scale keys");
    }
}
