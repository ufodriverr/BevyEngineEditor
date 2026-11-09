//! Root motion (Unity's Apply Root Motion): the movement a clip gives its
//! root bone (a walk that moves forward, a turn on the spot) moves the
//! object instead, so the character goes where its animation goes.
//!
//! Each frame the Animator knows how far every clip of its Base Layer
//! played (from one normalized time to the next, across the loop point as
//! two pieces so the jump back to the start is never motion). The root
//! bone's pose is sampled from the clip at both times ([`RootBone::pose_at`],
//! in the model object's space), and the difference is the clip's motion
//! ([`segment_delta`]): its turn about the object's up axis and its move,
//! measured from the root's facing at the start of the piece (so a curved
//! walk curves). Clips of a blend tree and of a crossfade are weighted
//! ([`blend_deltas`]). Only the Base Layer moves the object, like Unity's.
//!
//! What a state's clips keep in their pose is Unity's **Bake Into Pose**
//! ([`RootMotionBake`], per state): a baked part stays in the bone (and is
//! not motion); every other part is taken out of the bone (it stays at the
//! clip's first frame, [`in_place_clip`]) and becomes motion, so the model
//! never drifts away from its object.
//!
//! The pose math here is plain functions with tests; the gameplay crate's
//! Animator runs it and sends an `AnimatorMove` message per frame.

use bevy::animation::animation_curves::{AnimatableCurve, AnimatableKeyframeCurve, AnimatableProperty};
use bevy::animation::{AnimationClip, AnimationTargetId, animated_field};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::retarget::Skeleton;

/// What an Animator does with its clips' root motion (Unity's Apply Root
/// Motion checkbox, and "Handled by Script" when a script takes it).
#[derive(Serialize, Deserialize, Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub enum RootMotionMode {
    /// The root bone moves as the clip says; the object stays where it is.
    #[default]
    Off,
    /// The root bone's motion moves the object (or the character controller
    /// / rigid body it is on, as a velocity).
    Apply,
    /// The motion goes to the object's script, `fn on_animator_move(delta_pos,
    /// delta_rot)` (Unity's OnAnimatorMove), and to Rust as `AnimatorMove`;
    /// nothing moves the object by itself.
    HandledByScript,
}

impl RootMotionMode {
    pub const ALL: [RootMotionMode; 3] = [RootMotionMode::Off, RootMotionMode::Apply, RootMotionMode::HandledByScript];

    pub fn label(self) -> &'static str {
        match self {
            RootMotionMode::Off => "Off",
            RootMotionMode::Apply => "Apply Root Motion",
            RootMotionMode::HandledByScript => "Handled by Script",
        }
    }

    /// Whether the clips' root motion is taken out of the pose.
    pub fn is_on(self) -> bool {
        self != RootMotionMode::Off
    }
}

/// Unity's Bake Into Pose options of a clip, kept on the Animator state that
/// plays it (its blend tree's clips too), so they ship with the controller.
/// A baked part stays in the root bone's pose and does not move the object.
#[derive(Serialize, Deserialize, Reflect, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct RootMotionBake {
    /// Root Transform Rotation: the turn about the up axis.
    pub rotation: bool,
    /// Root Transform Position (Y): up and down (a jump, a walk's bob).
    pub position_y: bool,
    /// Root Transform Position (XZ): along the ground.
    pub position_xz: bool,
}

impl RootMotionBake {
    /// Nothing baked (Unity's default): the file leaves it out.
    pub fn is_default(&self) -> bool {
        *self == RootMotionBake::default()
    }
}

/// The root bone in the model object's space at one time of a clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RootPose {
    pub position: Vec3,
    pub rotation: Quat,
}

/// One frame's root motion, in the model object's space: `position` along
/// its axes (before the turn), `yaw` about its up axis (radians, + = left,
/// counter-clockwise seen from above).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RootDelta {
    pub position: Vec3,
    pub yaw: f32,
}

impl RootDelta {
    /// This motion, then `next` (measured from where this one ended and faced).
    pub fn then(self, next: RootDelta) -> RootDelta {
        RootDelta { position: self.position + Quat::from_rotation_y(self.yaw) * next.position, yaw: self.yaw + next.yaw }
    }

    /// The turn as a rotation.
    pub fn rotation(self) -> Quat {
        Quat::from_rotation_y(self.yaw)
    }
}

/// An angle in -PI..PI.
pub fn wrap_angle(a: f32) -> f32 {
    (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// The turn of `q` about the up axis (its twist about Y), in -PI..PI.
pub fn yaw_angle(q: Quat) -> f32 {
    let (y, w) = (q.y, q.w);
    if y * y + w * w < 1e-12 {
        // Upside down: no twist to speak of.
        return 0.0;
    }
    wrap_angle(2.0 * y.atan2(w))
}

/// The root motion from pose `a` to pose `b`: the turn (unless baked) and
/// the move in the frame `a` faced (unless the rotation is baked: then in
/// the object's own axes, Unity's "Based Upon: Original"), without the
/// baked parts.
pub fn segment_delta(a: RootPose, b: RootPose, bake: RootMotionBake) -> RootDelta {
    let mut d = b.position - a.position;
    let yaw = if bake.rotation {
        0.0
    } else {
        let ya = yaw_angle(a.rotation);
        d = Quat::from_rotation_y(-ya) * d;
        wrap_angle(yaw_angle(b.rotation) - ya)
    };
    if bake.position_y {
        d.y = 0.0;
    }
    if bake.position_xz {
        d.x = 0.0;
        d.z = 0.0;
    }
    RootDelta { position: d, yaw }
}

/// How a motion that went from normalized time `from` to `to` (0 = start,
/// 1 = end, 2.5 = halfway through the third loop) splits into pieces of one
/// pass through the clip, as (from, to) fractions 0..1. A looping motion
/// wraps (the end and the start are the same pose, so the jump between them
/// is no motion); one that doesn't stops at its ends. Backwards (negative
/// speed) works the same way round. At most a few whole loops are counted.
pub fn loop_pieces(from: f32, to: f32, looped: bool) -> Vec<(f32, f32)> {
    if !from.is_finite() || !to.is_finite() || from == to {
        return Vec::new();
    }
    if !looped {
        let (a, b) = (from.clamp(0.0, 1.0), to.clamp(0.0, 1.0));
        return if a == b { Vec::new() } else { vec![(a, b)] };
    }
    let (fa, fb) = (from.floor(), to.floor());
    let (a, b) = (from - fa, to - fb);
    let wraps = (fb - fa) as i64;
    let mut out = Vec::new();
    match wraps {
        0 => out.push((a, b)),
        w if w > 0 => {
            out.push((a, 1.0));
            for _ in 1..w.min(4) {
                out.push((0.0, 1.0));
            }
            out.push((0.0, b));
        }
        w => {
            out.push((a, 0.0));
            for _ in 1..(-w).min(4) {
                out.push((1.0, 0.0));
            }
            out.push((1.0, b));
        }
    }
    out.retain(|(x, y)| x != y);
    out
}

/// One clip's root motion while its normalized time went from `from` to
/// `to`: `sample(seconds)` is the root's pose at a time of the clip,
/// `duration` its length.
pub fn clip_delta(sample: &dyn Fn(f32) -> RootPose, duration: f32, from: f32, to: f32, looped: bool, bake: RootMotionBake) -> RootDelta {
    if duration <= 0.0 {
        return RootDelta::default();
    }
    loop_pieces(from, to, looped)
        .into_iter()
        .fold(RootDelta::default(), |total, (a, b)| total.then(segment_delta(sample(a * duration), sample(b * duration), bake)))
}

/// Several clips' motions by their weights (a blend tree's, a crossfade's),
/// as Unity blends them: the weighted average (the weights need not add up
/// to 1). Nothing with weight: no motion.
pub fn blend_deltas(parts: &[(f32, RootDelta)]) -> RootDelta {
    let total: f32 = parts.iter().map(|(w, _)| w.max(0.0)).sum();
    if total <= 1e-6 {
        return RootDelta::default();
    }
    let mut out = RootDelta::default();
    for (w, d) in parts {
        let w = w.max(0.0) / total;
        out.position += d.position * w;
        out.yaw += d.yaw * w;
    }
    out
}

/// Where the root bone stays when its motion is taken out (the parts not
/// baked): at the clip's first frame (`first`) for the position, and
/// without the turn since the first frame for the rotation (its lean and
/// roll stay).
pub fn pinned_pose(at: RootPose, first: RootPose, bake: RootMotionBake) -> RootPose {
    let mut position = at.position;
    let mut rotation = at.rotation;
    if !bake.rotation {
        let turned = wrap_angle(yaw_angle(at.rotation) - yaw_angle(first.rotation));
        rotation = (Quat::from_rotation_y(-turned) * rotation).normalize();
    }
    if !bake.position_xz {
        position.x = first.position.x;
        position.z = first.position.z;
    }
    if !bake.position_y {
        position.y = first.position.y;
    }
    RootPose { position, rotation }
}

/// A clip's root motion as Unity's import settings show it: its average
/// velocity and turn rate over one loop, and how well its end matches its
/// start (Unity's "loop match" lights).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClipMotionInfo {
    pub duration: f32,
    /// One loop's move divided by its length, in the clip's starting facing
    /// (units per second; z is forward or back as the model faces).
    pub average_velocity: Vec3,
    /// One loop's turn divided by its length, degrees per second (+ = left).
    pub angular_speed_degrees: f32,
    /// How far the end's turn is from the start's, in degrees.
    pub loop_rotation_degrees: f32,
    /// How far the end's height is from the start's.
    pub loop_position_y: f32,
    /// How far the end is from the start along the ground.
    pub loop_position_xz: f32,
}

impl ClipMotionInfo {
    /// The clip's root motion over one loop, from the root's pose at its
    /// start and end.
    pub fn of(first: RootPose, last: RootPose, duration: f32) -> Self {
        let d = segment_delta(first, last, RootMotionBake::default());
        let per_second = if duration > 0.0 { 1.0 / duration } else { 0.0 };
        let gap = last.position - first.position;
        ClipMotionInfo {
            duration,
            average_velocity: d.position * per_second,
            angular_speed_degrees: d.yaw.to_degrees() * per_second,
            loop_rotation_degrees: d.yaw.to_degrees().abs(),
            loop_position_y: gap.y.abs(),
            loop_position_xz: Vec2::new(gap.x, gap.z).length(),
        }
    }

    /// Unity's green "loop match" lights: the end's turn within half a
    /// degree of the start's, its height within 1 cm, its place on the ground
    /// within 1 cm (a clip that walks away has a red XZ light, as in Unity).
    pub fn loop_matches(&self) -> (bool, bool, bool) {
        (self.loop_rotation_degrees < 0.5, self.loop_position_y < 0.01, self.loop_position_xz < 0.01)
    }

    /// Unity's blend tree Compute Thresholds: the value of one of its choices.
    pub fn threshold(&self, by: ThresholdSource) -> f32 {
        match by {
            ThresholdSource::Speed => self.average_velocity.length(),
            ThresholdSource::VelocityX => self.average_velocity.x,
            ThresholdSource::VelocityY => self.average_velocity.y,
            ThresholdSource::VelocityZ => self.average_velocity.z,
            ThresholdSource::AngularSpeedDegrees => self.angular_speed_degrees,
            ThresholdSource::AngularSpeedRadians => self.angular_speed_degrees.to_radians(),
        }
    }
}

/// What Unity's blend tree "Compute Thresholds" reads from each child's clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThresholdSource {
    Speed,
    VelocityX,
    VelocityY,
    VelocityZ,
    AngularSpeedDegrees,
    AngularSpeedRadians,
}

impl ThresholdSource {
    pub const ALL: [ThresholdSource; 6] = [
        ThresholdSource::Speed,
        ThresholdSource::VelocityX,
        ThresholdSource::VelocityY,
        ThresholdSource::VelocityZ,
        ThresholdSource::AngularSpeedDegrees,
        ThresholdSource::AngularSpeedRadians,
    ];

    /// Unity's menu text.
    pub fn label(self) -> &'static str {
        match self {
            ThresholdSource::Speed => "Speed",
            ThresholdSource::VelocityX => "Velocity X",
            ThresholdSource::VelocityY => "Velocity Y",
            ThresholdSource::VelocityZ => "Velocity Z",
            ThresholdSource::AngularSpeedDegrees => "Angular Speed (Deg)",
            ThresholdSource::AngularSpeedRadians => "Angular Speed (Rad)",
        }
    }

    /// The API's name ("speed", "velocity_x", ... "angular_speed_deg").
    pub fn key(self) -> &'static str {
        match self {
            ThresholdSource::Speed => "speed",
            ThresholdSource::VelocityX => "velocity_x",
            ThresholdSource::VelocityY => "velocity_y",
            ThresholdSource::VelocityZ => "velocity_z",
            ThresholdSource::AngularSpeedDegrees => "angular_speed_deg",
            ThresholdSource::AngularSpeedRadians => "angular_speed_rad",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let k = key.trim().to_ascii_lowercase().replace([' ', '(', ')'], "_");
        Self::ALL.into_iter().find(|s| s.key() == k.trim_end_matches('_') || s.label().eq_ignore_ascii_case(key.trim()))
    }

    /// Whether it is about 2D (children have positions): Unity offers
    /// Compute Positions with these for X and Y.
    pub fn is_velocity(self) -> bool {
        matches!(self, ThresholdSource::VelocityX | ThresholdSource::VelocityY | ThresholdSource::VelocityZ)
    }
}

// ---------------------------------------------------------------------------
// On a model's clips
// ---------------------------------------------------------------------------

/// The bone whose motion is the root motion, with what sampling it needs.
#[derive(Clone, Debug, PartialEq)]
pub struct RootBone {
    /// Its index in the model's [`Skeleton`].
    pub node: usize,
    pub target: AnimationTargetId,
    /// Names from the model's top node down ("Armature/Hips").
    pub path: String,
    /// Its rest pose (where a clip that doesn't animate it leaves it).
    pub rest: Transform,
    /// Its parent in the model's space, at rest (the nodes above the root
    /// bone don't move).
    pub parent: Transform,
}

impl RootBone {
    pub fn new(sk: &Skeleton, node: usize) -> Self {
        let globals = sk.globals(&sk.rest_locals(), &sk.depth_order());
        let parent = sk.nodes[node].parent.map(|p| globals[p]).unwrap_or(Transform::IDENTITY);
        RootBone { node, target: sk.target_id(node), path: sk.path(node).join("/"), rest: sk.nodes[node].rest, parent }
    }

    /// Its local transform in `clip` at `t` seconds.
    pub fn local_at(&self, clip: &AnimationClip, t: f32) -> Transform {
        Transform {
            translation: clip.sample_clamped(animated_field!(Transform::translation), self.target, t).unwrap_or(self.rest.translation),
            rotation: clip.sample_clamped(animated_field!(Transform::rotation), self.target, t).unwrap_or(self.rest.rotation),
            scale: clip.sample_clamped(animated_field!(Transform::scale), self.target, t).unwrap_or(self.rest.scale),
        }
    }

    /// Its pose in the model's space in `clip` at `t` seconds.
    pub fn pose_at(&self, clip: &AnimationClip, t: f32) -> RootPose {
        let g = self.parent.mul_transform(self.local_at(clip, t));
        RootPose { position: g.translation, rotation: g.rotation }
    }

    /// A pose in the model's space as the bone's local translation and rotation.
    pub fn to_local(&self, pose: RootPose) -> (Vec3, Quat) {
        let inverse = self.parent.compute_affine().inverse();
        (inverse.transform_point3(pose.position), (self.parent.rotation.inverse() * pose.rotation).normalize())
    }

    /// The root motion of `clip` over one loop.
    pub fn clip_info(&self, clip: &AnimationClip) -> ClipMotionInfo {
        let d = clip.duration();
        ClipMotionInfo::of(self.pose_at(clip, 0.0), self.pose_at(clip, d), d)
    }
}

/// The root motion bone of a model for these clips: `wanted` when given (a
/// path inside the model, "Armature/Hips", or a bone's name), else the
/// highest node any of the clips moves (its translation changes), else the
/// highest node they give a translation at all.
pub fn pick_root(sk: &Skeleton, clips: &[&AnimationClip], wanted: &str) -> Result<RootBone, String> {
    let wanted = wanted.trim().trim_matches('/');
    if !wanted.is_empty() {
        let found = (0..sk.len()).find(|&i| {
            let path = sk.path(i).join("/");
            path == wanted || path.ends_with(&format!("/{wanted}"))
        });
        let found = found.or_else(|| (0..sk.len()).find(|&i| sk.nodes[i].name == wanted));
        return found.map(|i| RootBone::new(sk, i)).ok_or_else(|| format!("the model has no bone '{wanted}'"));
    }
    // (depth, index) of the highest moving node and of the highest translated one.
    let mut moving: Option<(usize, usize)> = None;
    let mut keyed: Option<(usize, usize)> = None;
    for i in 0..sk.len() {
        let id = sk.target_id(i);
        let depth = sk.nodes[i].depth;
        for clip in clips {
            let Some(first) = clip.sample_clamped(animated_field!(Transform::translation), id, 0.0) else { continue };
            if keyed.is_none_or(|(d, _)| depth < d) {
                keyed = Some((depth, i));
            }
            let d = clip.duration();
            let moves = (1..=12).any(|k| {
                clip.sample_clamped(animated_field!(Transform::translation), id, d * k as f32 / 12.0).is_some_and(|p| p.distance(first) > 1e-4)
            });
            if moves {
                if moving.is_none_or(|(d, _)| depth < d) {
                    moving = Some((depth, i));
                }
                break;
            }
        }
    }
    moving.or(keyed).map(|(_, i)| RootBone::new(sk, i)).ok_or_else(|| "its clips move no bone".to_string())
}

/// Frames per second the rebuilt curves are sampled at.
const SAMPLE_FPS: f32 = 60.0;

/// Sample times over `duration` seconds (at least two, strictly increasing).
fn sample_times(duration: f32) -> Vec<f32> {
    let d = duration.max(1e-3);
    let n = ((d * SAMPLE_FPS).ceil() as usize).max(1);
    (0..=n).map(|f| d * f as f32 / n as f32).collect()
}

/// `clip` with its root motion taken out of the root bone (Unity's root
/// motion pose): the parts `bake` doesn't keep stay at the clip's first
/// frame ([`pinned_pose`]); everything else is the clip as it is.
pub fn in_place_clip(clip: &AnimationClip, root: &RootBone, bake: RootMotionBake) -> AnimationClip {
    let mut out = clip.clone();
    let times = sample_times(clip.duration());
    let first = root.pose_at(clip, 0.0);
    let (mut translations, mut rotations) = (Vec::with_capacity(times.len()), Vec::with_capacity(times.len()));
    for &t in &times {
        let (p, r) = root.to_local(pinned_pose(root.pose_at(clip, t), first, bake));
        translations.push((t, p));
        rotations.push((t, r));
    }
    let (Ok(translation), Ok(rotation)) = (AnimatableKeyframeCurve::new(translations), AnimatableKeyframeCurve::new(rotations)) else {
        return out;
    };
    let (t_field, r_field) = (animated_field!(Transform::translation), animated_field!(Transform::rotation));
    if let Some(curves) = out.curves_mut().get_mut(&root.target) {
        curves.retain(|c| {
            let id = c.0.evaluator_id();
            id != t_field.evaluator_id() && id != r_field.evaluator_id()
        });
    }
    out.add_curve_to_target(root.target, AnimatableCurve::new(animated_field!(Transform::translation), translation));
    out.add_curve_to_target(root.target, AnimatableCurve::new(animated_field!(Transform::rotation), rotation));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        a.distance(b) < 1e-4
    }

    fn pose(x: f32, y: f32, z: f32, yaw_degrees: f32) -> RootPose {
        RootPose { position: Vec3::new(x, y, z), rotation: Quat::from_rotation_y(yaw_degrees.to_radians()) }
    }

    #[test]
    fn yaw_is_the_twist_about_up() {
        assert!((yaw_angle(Quat::from_rotation_y(0.7)) - 0.7).abs() < 1e-5);
        assert!((yaw_angle(Quat::from_rotation_y(-2.5)) + 2.5).abs() < 1e-5);
        // A lean forward doesn't count; a lean on a turn keeps the turn.
        assert!(yaw_angle(Quat::from_rotation_x(0.4)).abs() < 1e-5);
        let leaning_turn = Quat::from_rotation_y(0.5) * Quat::from_rotation_x(0.3);
        assert!((yaw_angle(leaning_turn) - 0.5).abs() < 1e-4);
        // 3.5 turns of PI is 1.5 PI, which is -PI / 2.
        assert!((wrap_angle(3.5 * std::f32::consts::PI) + std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert!((wrap_angle(0.25) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn deltas_are_measured_from_the_start_facing() {
        // Turned 90° left (+Y yaw), Bevy's forward (-Z) points along world
        // -X: walking 1 along -X is straight ahead, -Z in its own frame.
        let a = pose(0.0, 0.0, 0.0, 90.0);
        let b = pose(-1.0, 0.0, 0.0, 90.0);
        let d = segment_delta(a, b, RootMotionBake::default());
        assert!(close(d.position, Vec3::new(0.0, 0.0, -1.0)), "{d:?}");
        assert!(d.yaw.abs() < 1e-5);
        // Rotation baked: the move in the object's own axes, no turn.
        let baked = RootMotionBake { rotation: true, ..default() };
        let d = segment_delta(pose(0.0, 0.0, 0.0, 0.0), pose(0.0, 0.0, 0.0, 30.0), baked);
        assert_eq!(d, RootDelta::default());
        let d = segment_delta(a, b, baked);
        assert!(close(d.position, Vec3::new(-1.0, 0.0, 0.0)));
        // A turn on the spot.
        let d = segment_delta(pose(0.0, 0.0, 0.0, 10.0), pose(0.0, 0.0, 0.0, 40.0), RootMotionBake::default());
        assert!((d.yaw.to_degrees() - 30.0).abs() < 1e-3);
        // Baked heights and ground moves are left out.
        let jump = segment_delta(pose(0.0, 0.0, 0.0, 0.0), pose(0.5, 1.0, 2.0, 0.0), RootMotionBake { position_y: true, ..default() });
        assert!(close(jump.position, Vec3::new(0.5, 0.0, 2.0)));
        let bob = segment_delta(pose(0.0, 0.0, 0.0, 0.0), pose(0.5, 1.0, 2.0, 0.0), RootMotionBake { position_xz: true, ..default() });
        assert!(close(bob.position, Vec3::new(0.0, 1.0, 0.0)));
        // Turning then moving: the second move goes the new way.
        let both = RootDelta { position: Vec3::ZERO, yaw: std::f32::consts::FRAC_PI_2 }.then(RootDelta { position: Vec3::Z, yaw: 0.0 });
        assert!(close(both.position, Vec3::X), "{both:?}");
    }

    #[test]
    fn loops_wrap_without_a_jump() {
        assert_eq!(loop_pieces(0.2, 0.5, true), vec![(0.2, 0.5)]);
        let p = loop_pieces(0.9, 1.1, true);
        assert_eq!(p.len(), 2);
        assert!((p[0].0 - 0.9).abs() < 1e-5 && p[0].1 == 1.0 && p[1].0 == 0.0 && (p[1].1 - 0.1).abs() < 1e-5);
        assert_eq!(loop_pieces(1.5, 3.5, true).len(), 3, "a whole loop in between");
        let back = loop_pieces(1.1, 0.9, true);
        assert_eq!(back.len(), 2);
        assert!(back[0].1 == 0.0 && back[1].0 == 1.0);
        // A clip that doesn't loop stops at its end.
        assert_eq!(loop_pieces(0.9, 1.4, false), vec![(0.9, 1.0)]);
        assert!(loop_pieces(1.2, 1.4, false).is_empty());
        assert!(loop_pieces(0.5, 0.5, true).is_empty());
        // A walk of 2 units per loop: 0.9 -> 1.1 moves 0.4, not -1.6 at the loop point.
        let walk = |t: f32| pose(0.0, 0.0, 2.0 * t, 0.0);
        let d = clip_delta(&walk, 1.0, 0.9, 1.1, true, RootMotionBake::default());
        assert!(close(d.position, Vec3::new(0.0, 0.0, 0.4)), "{d:?}");
        // Three loops at once.
        let d = clip_delta(&walk, 1.0, 0.0, 3.0, true, RootMotionBake::default());
        assert!(close(d.position, Vec3::new(0.0, 0.0, 6.0)), "{d:?}");
        // A clip that ends holds still.
        let d = clip_delta(&walk, 1.0, 0.9, 1.5, false, RootMotionBake::default());
        assert!(close(d.position, Vec3::new(0.0, 0.0, 0.2)));
        // A turning walk (a quarter turn per loop) curves.
        let arc = |t: f32| {
            let yaw = t * std::f32::consts::FRAC_PI_2;
            RootPose { position: Vec3::new(1.0 - yaw.cos(), 0.0, yaw.sin()) * 1.0, rotation: Quat::from_rotation_y(yaw) }
        };
        let d = clip_delta(&arc, 1.0, 0.0, 1.0, true, RootMotionBake::default());
        assert!((d.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
    }

    #[test]
    fn blends_weigh_their_clips() {
        let walk = RootDelta { position: Vec3::new(0.0, 0.0, 1.0), yaw: 0.0 };
        let run = RootDelta { position: Vec3::new(0.0, 0.0, 3.0), yaw: 0.2 };
        let d = blend_deltas(&[(0.75, walk), (0.25, run)]);
        assert!(close(d.position, Vec3::new(0.0, 0.0, 1.5)));
        assert!((d.yaw - 0.05).abs() < 1e-6);
        // Weights that don't add up to 1 are evened out; none: no motion.
        assert_eq!(blend_deltas(&[(0.5, walk)]), walk);
        assert_eq!(blend_deltas(&[(0.0, walk)]), RootDelta::default());
        assert_eq!(blend_deltas(&[]), RootDelta::default());
    }

    #[test]
    fn the_pose_keeps_only_the_baked_parts() {
        let first = pose(0.1, 1.0, 0.0, 0.0);
        let leaning = RootPose {
            position: Vec3::new(0.5, 1.1, 2.0),
            rotation: Quat::from_rotation_y(0.6) * Quat::from_rotation_x(0.2),
        };
        let pinned = pinned_pose(leaning, first, RootMotionBake::default());
        assert!(close(pinned.position, Vec3::new(0.1, 1.0, 0.0)), "back where the clip started");
        assert!(yaw_angle(pinned.rotation).abs() < 1e-4, "no turn");
        assert!((pinned.rotation.angle_between(Quat::from_rotation_x(0.2))).abs() < 1e-4, "the lean stays");
        let all = RootMotionBake { rotation: true, position_y: true, position_xz: true };
        assert_eq!(pinned_pose(leaning, first, all), leaning);
        let y_baked = pinned_pose(leaning, first, RootMotionBake { position_y: true, ..default() });
        assert!(close(y_baked.position, Vec3::new(0.1, 1.1, 0.0)), "the bob stays in the pose");
    }

    #[test]
    fn clip_info_reads_like_unitys() {
        // A walk: 1.6 units forward in 0.8 s, a 10° turn, the hips 2 cm higher at the end.
        let info = ClipMotionInfo::of(pose(0.0, 1.0, 0.0, 0.0), pose(0.0, 1.02, 1.6, 10.0), 0.8);
        assert!(close(info.average_velocity, Vec3::new(0.0, 0.025, 2.0)), "{info:?}");
        assert!((info.angular_speed_degrees - 12.5).abs() < 1e-3);
        assert!((info.loop_position_xz - 1.6).abs() < 1e-5);
        assert_eq!(info.loop_matches(), (false, false, false));
        assert!((info.threshold(ThresholdSource::Speed) - info.average_velocity.length()).abs() < 1e-6);
        assert!((info.threshold(ThresholdSource::AngularSpeedRadians) - 12.5f32.to_radians()).abs() < 1e-5);
        let idle = ClipMotionInfo::of(pose(0.0, 1.0, 0.0, 0.0), pose(0.0, 1.0, 0.0, 0.0), 2.0);
        assert_eq!(idle.loop_matches(), (true, true, true));
        assert_eq!(ThresholdSource::from_key("angular_speed_deg"), Some(ThresholdSource::AngularSpeedDegrees));
        assert_eq!(ThresholdSource::from_key("Velocity X"), Some(ThresholdSource::VelocityX));
        assert_eq!(ThresholdSource::from_key("speed"), Some(ThresholdSource::Speed));
        assert_eq!(ThresholdSource::from_key("nope"), None);
    }

    /// A two-node model (root / Hips) and a clip walking the hips forward and turning them.
    fn walker() -> (Skeleton, AnimationClip) {
        let mut sk = Skeleton::default();
        let root = sk.add("root", None, Transform::from_scale(Vec3::splat(0.5)));
        let hips = sk.add("Hips", Some(root), Transform::from_xyz(0.0, 2.0, 0.0));
        let mut clip = AnimationClip::default();
        let id = sk.target_id(hips);
        let keys = |f: &dyn Fn(f32) -> Vec3| (0..=4).map(|k| (k as f32 * 0.25, f(k as f32 * 0.25))).collect::<Vec<_>>();
        clip.add_curve_to_target(
            id,
            AnimatableCurve::new(animated_field!(Transform::translation), AnimatableKeyframeCurve::new(keys(&|t| Vec3::new(0.0, 2.0, 4.0 * t))).unwrap()),
        );
        let turns: Vec<(f32, Quat)> = (0..=4).map(|k| (k as f32 * 0.25, Quat::from_rotation_y(k as f32 * 0.1))).collect();
        clip.add_curve_to_target(id, AnimatableCurve::new(animated_field!(Transform::rotation), AnimatableKeyframeCurve::new(turns).unwrap()));
        (sk, clip)
    }

    #[test]
    fn the_root_is_found_and_taken_out_of_the_clip() {
        let (sk, clip) = walker();
        let root = pick_root(&sk, &[&clip], "").unwrap();
        assert_eq!(root.path, "root/Hips");
        assert_eq!(pick_root(&sk, &[&clip], "Hips").unwrap().node, 1);
        assert_eq!(pick_root(&sk, &[&clip], "root/Hips").unwrap().node, 1);
        assert!(pick_root(&sk, &[&clip], "Head").unwrap_err().contains("no bone 'Head'"));
        assert!(pick_root(&sk, &[], "").is_err());
        // In the model's space: the root node halves everything.
        let end = root.pose_at(&clip, 1.0);
        assert!(close(end.position, Vec3::new(0.0, 1.0, 2.0)), "{end:?}");
        let info = root.clip_info(&clip);
        assert!((info.average_velocity.length() - 2.0).abs() < 1e-3, "{info:?}");
        assert!((info.angular_speed_degrees - 0.4f32.to_degrees()).abs() < 1e-2);
        // The in-place clip keeps the hips at the start, unturned, in their own (parent) space.
        let still = in_place_clip(&clip, &root, RootMotionBake::default());
        for t in [0.0, 0.3, 0.77, 1.0] {
            let p = root.pose_at(&still, t);
            assert!(close(p.position, Vec3::new(0.0, 1.0, 0.0)), "at {t}: {p:?}");
            assert!(yaw_angle(p.rotation).abs() < 1e-3);
            let local = root.local_at(&still, t);
            assert!(close(local.translation, Vec3::new(0.0, 2.0, 0.0)), "{local:?}");
        }
        assert!((still.duration() - clip.duration()).abs() < 1e-5);
        // Rotation baked: the turn stays in the pose.
        let turning = in_place_clip(&clip, &root, RootMotionBake { rotation: true, ..default() });
        assert!((yaw_angle(root.pose_at(&turning, 1.0).rotation) - 0.4).abs() < 1e-3);
    }
}
