//! The IK math, without the ECS: world-space joint positions and rotations
//! in, world-space rotations out. Unit-tested on its own.
//!
//! A chain is a list of joints, root first; bone `i` goes from joint `i` to
//! joint `i + 1`, and joint `i + 1` is a child (directly or through bones
//! the chain does not list) of joint `i`. A joint's rotation is the world
//! rotation of its bone, so turning joint `i` turns every joint after it.
//!
//! Angles here are radians; the components store degrees.

use bevy::math::{Quat, Vec3};

/// Lengths and distances below this count as zero.
pub const EPSILON: f32 = 1e-6;

/// A joint as the solvers see it: where it is and its bone's world rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    pub position: Vec3,
    pub rotation: Quat,
}

impl Joint {
    pub fn new(position: Vec3, rotation: Quat) -> Self {
        Self { position, rotation }
    }
}

/// The interior angle at the corner between sides `b` and `c` of a triangle
/// whose third side is `a` (law of cosines), clamped to a real triangle.
fn triangle_angle(a: f32, b: f32, c: f32) -> f32 {
    let denominator = 2.0 * b * c;
    if denominator <= EPSILON {
        return 0.0;
    }
    ((b * b + c * c - a * a) / denominator).clamp(-1.0, 1.0).acos()
}

/// The signed angle from `from` to `to` about `axis` (all three need not be
/// unit length; `from` and `to` should be perpendicular to `axis`).
fn signed_angle(from: Vec3, to: Vec3, axis: Vec3) -> f32 {
    let axis = axis.normalize_or_zero();
    from.cross(to).dot(axis).atan2(from.dot(to))
}

/// The shortest rotation from direction `from` to direction `to` (both
/// non-zero). Opposite directions turn about any axis perpendicular to `from`.
pub fn rotation_between(from: Vec3, to: Vec3) -> Quat {
    let (Some(a), Some(b)) = (from.try_normalize(), to.try_normalize()) else { return Quat::IDENTITY };
    Quat::from_rotation_arc(a, b)
}

/// `rotation` scaled down so it turns at most `max_angle` radians.
pub fn clamp_rotation(rotation: Quat, max_angle: f32) -> Quat {
    let (axis, angle) = rotation.to_axis_angle();
    // `to_axis_angle` may answer with an angle over pi for the long way round.
    let (axis, angle) = if angle > std::f32::consts::PI { (-axis, 2.0 * std::f32::consts::PI - angle) } else { (axis, angle) };
    if angle <= max_angle.max(0.0) {
        rotation
    } else {
        Quat::from_axis_angle(axis, max_angle.max(0.0))
    }
}

/// The angle of a rotation, in radians (0..=pi).
pub fn rotation_angle(rotation: Quat) -> f32 {
    let w = rotation.w.abs().min(1.0);
    2.0 * w.acos()
}

/// `rotation` applied with `weight` (0 = none, 1 = all of it).
pub fn weighted(rotation: Quat, weight: f32) -> Quat {
    Quat::IDENTITY.slerp(rotation, weight.clamp(0.0, 1.0))
}

// ---------------------------------------------------------------------------
// Two-bone IK
// ---------------------------------------------------------------------------

/// What a two-bone solve needs (Unity's Two Bone IK Constraint).
#[derive(Clone, Copy, Debug)]
pub struct TwoBoneInput {
    pub root: Joint,
    pub mid: Joint,
    pub tip: Joint,
    /// Where the tip should go (world).
    pub target: Vec3,
    /// The tip's wanted world rotation (the target's), if it should take it.
    pub target_rotation: Option<Quat>,
    /// A point the middle joint (knee, elbow) bends towards.
    pub hint: Option<Vec3>,
    /// 0 = the animated pose, 1 = the tip on the target.
    pub weight: f32,
    /// How much of `target_rotation` the tip takes.
    pub rotation_weight: f32,
    /// How much the bend turns towards `hint`.
    pub hint_weight: f32,
}

/// The solved world rotations and where the joints ended up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TwoBoneOutput {
    pub root: Quat,
    pub mid: Quat,
    pub tip: Quat,
    pub mid_position: Vec3,
    pub tip_position: Vec3,
}

/// Solve a root-mid-tip limb: bend the middle joint so the root-tip
/// distance matches the target's (the bone lengths stay), aim the root at
/// the target, then turn the limb about the root-target line so the middle
/// joint points at the hint. A target out of reach gets a straight limb
/// pointing at it.
pub fn solve_two_bone(input: &TwoBoneInput) -> TwoBoneOutput {
    let weight = input.weight.clamp(0.0, 1.0);
    let a = input.root.position;
    let mut b = input.mid.position;
    let mut c = input.tip.position;
    let (mut root_rot, mut mid_rot, mut tip_rot) = (input.root.rotation, input.mid.rotation, input.tip.rotation);
    let target = c.lerp(input.target, weight);

    let ab = b - a;
    let bc = c - b;
    let ab_len = ab.length();
    let bc_len = bc.length();
    let at = target - a;
    let at_len = at.length();
    if ab_len <= EPSILON || bc_len <= EPSILON || at_len <= EPSILON {
        return TwoBoneOutput { root: root_rot, mid: mid_rot, tip: tip_rot, mid_position: b, tip_position: c };
    }

    // 1. Bend the middle joint to the angle the target's distance needs.
    let ac_len = (c - a).length();
    let old_angle = triangle_angle(ac_len, ab_len, bc_len);
    let new_angle = triangle_angle(at_len, ab_len, bc_len);
    let mut axis = ab.cross(bc);
    if axis.length_squared() <= EPSILON * EPSILON {
        // A straight limb has no bend plane: bend towards the hint, else
        // towards the target, else anywhere.
        axis = input.hint.map(|h| (h - a).cross(bc)).unwrap_or(Vec3::ZERO);
        if axis.length_squared() <= EPSILON * EPSILON {
            axis = at.cross(bc);
        }
        if axis.length_squared() <= EPSILON * EPSILON {
            axis = bc.normalize().any_orthonormal_vector();
        }
    }
    let bend = Quat::from_axis_angle(axis.normalize(), old_angle - new_angle);
    mid_rot = bend * mid_rot;
    tip_rot = bend * tip_rot;
    c = b + bend * (c - b);

    // 2. Aim the root so the root-tip line points at the target.
    let aim = rotation_between(c - a, at);
    root_rot = aim * root_rot;
    mid_rot = aim * mid_rot;
    tip_rot = aim * tip_rot;
    b = a + aim * (b - a);
    c = a + aim * (c - a);

    // 3. Turn about the root-tip line so the middle joint faces the hint.
    if let Some(hint) = input.hint
        && input.hint_weight > 0.0
    {
        let line = (c - a).normalize_or_zero();
        let ab_proj = (b - a) - line * (b - a).dot(line);
        let ah = hint - a;
        let ah_proj = ah - line * ah.dot(line);
        let reach = ab_len + bc_len;
        if line != Vec3::ZERO && ab_proj.length_squared() > (reach * 1e-3).powi(2) && ah_proj.length_squared() > EPSILON {
            let angle = signed_angle(ab_proj, ah_proj, line) * input.hint_weight.clamp(0.0, 1.0);
            let twist = Quat::from_axis_angle(line, angle);
            root_rot = twist * root_rot;
            mid_rot = twist * mid_rot;
            tip_rot = twist * tip_rot;
            b = a + twist * (b - a);
            c = a + twist * (c - a);
        }
    }

    // 4. The tip takes the target's rotation.
    if let Some(wanted) = input.target_rotation {
        tip_rot = tip_rot.slerp(wanted, (input.rotation_weight * weight).clamp(0.0, 1.0));
    }
    TwoBoneOutput { root: root_rot, mid: mid_rot, tip: tip_rot, mid_position: b, tip_position: c }
}

// ---------------------------------------------------------------------------
// Chains: FABRIK and CCD, with joint limits
// ---------------------------------------------------------------------------

/// How far a joint of a chain may turn, relative to the pose it had before
/// the solve (the animated or rest pose), carried along by its parent.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Limit {
    #[default]
    Free,
    /// The bone stays within this angle (radians) of its pose direction.
    Cone { max_angle: f32 },
    /// The bone turns only about `axis` (in the joint's own space, as
    /// posed), between `min` and `max` radians from its pose direction:
    /// an elbow, a knee, a robot's revolute joint.
    Hinge { axis: Vec3, min: f32, max: f32 },
}

/// A chain to solve.
#[derive(Clone, Debug)]
pub struct ChainInput<'a> {
    /// The joints, root first (at least two).
    pub joints: &'a [Joint],
    /// World rotation of the root joint's parent (where its limit is measured).
    pub base_rotation: Quat,
    /// Where the last joint should go.
    pub target: Vec3,
    /// One per bone (`joints.len() - 1`); missing ones are free.
    pub limits: &'a [Limit],
    pub iterations: usize,
    /// Close enough: stop when the tip is this near the target.
    pub tolerance: f32,
}

/// A solved chain: each joint's new world rotation and position.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainOutput {
    pub rotations: Vec<Quat>,
    pub positions: Vec<Vec3>,
    /// Iterations used.
    pub iterations: usize,
}

impl ChainOutput {
    pub fn tip(&self) -> Vec3 {
        *self.positions.last().unwrap_or(&Vec3::ZERO)
    }
}

/// Keep `wanted` (a unit direction) within `limit` of the pose direction
/// `pose_dir`, for a joint whose posed axis (world, carried along) is `axis`.
fn constrain(wanted: Vec3, pose_dir: Vec3, limit: Limit, hinge_axis: Vec3) -> Vec3 {
    match limit {
        Limit::Free => wanted,
        Limit::Cone { max_angle } => {
            let angle = pose_dir.angle_between(wanted);
            if angle <= max_angle {
                return wanted;
            }
            let mut axis = pose_dir.cross(wanted);
            if axis.length_squared() <= EPSILON * EPSILON {
                axis = pose_dir.any_orthonormal_vector();
            }
            (Quat::from_axis_angle(axis.normalize(), max_angle.max(0.0)) * pose_dir).normalize()
        }
        Limit::Hinge { min, max, .. } => {
            let Some(axis) = hinge_axis.try_normalize() else { return wanted };
            let flat = wanted - axis * wanted.dot(axis);
            let reference = pose_dir - axis * pose_dir.dot(axis);
            let Some(reference) = reference.try_normalize() else {
                // The bone lies along its own hinge axis: it can't swing.
                return pose_dir;
            };
            let angle = if flat.length_squared() <= EPSILON * EPSILON { 0.0 } else { signed_angle(reference, flat, axis) };
            let (lo, hi) = (min.min(max), min.max(max));
            (Quat::from_axis_angle(axis, angle.clamp(lo, hi)) * reference).normalize()
        }
    }
}

/// Root to tip: point each bone at the next wanted position (within its
/// limit), keeping the bone lengths. Returns the rotations and positions.
/// This is FABRIK's forward pass, and how CCD's result is rebuilt.
fn forward_pass(input: &ChainInput, wanted: &[Vec3], lengths: &[f32]) -> (Vec<Quat>, Vec<Vec3>) {
    let joints = input.joints;
    let n = joints.len();
    let mut rotations: Vec<Quat> = joints.iter().map(|j| j.rotation).collect();
    let mut positions = vec![joints[0].position; n];
    // The rotation the bones above joint `i` added to it (it is their child).
    let mut parent_delta = Quat::IDENTITY;
    for i in 0..n - 1 {
        let posed = parent_delta * joints[i].rotation;
        let pose_dir = (parent_delta * (joints[i + 1].position - joints[i].position)).normalize_or_zero();
        if lengths[i] <= EPSILON || pose_dir == Vec3::ZERO {
            rotations[i] = posed;
            positions[i + 1] = positions[i] + parent_delta * (joints[i + 1].position - joints[i].position);
            parent_delta = rotations[i] * joints[i].rotation.inverse();
            continue;
        }
        let wanted_dir = (wanted[i + 1] - positions[i]).try_normalize().unwrap_or(pose_dir);
        let limit = input.limits.get(i).copied().unwrap_or_default();
        let hinge_axis = match limit {
            Limit::Hinge { axis, .. } => posed * axis,
            _ => Vec3::ZERO,
        };
        let dir = constrain(wanted_dir, pose_dir, limit, hinge_axis);
        rotations[i] = rotation_between(pose_dir, dir) * posed;
        positions[i + 1] = positions[i] + dir * lengths[i];
        parent_delta = rotations[i] * joints[i].rotation.inverse();
    }
    // The last joint keeps its pose relative to its parent.
    rotations[n - 1] = parent_delta * joints[n - 1].rotation;
    (rotations, positions)
}

fn lengths(joints: &[Joint]) -> Vec<f32> {
    joints.windows(2).map(|w| (w[1].position - w[0].position).length()).collect()
}

fn unchanged(input: &ChainInput) -> ChainOutput {
    ChainOutput {
        rotations: input.joints.iter().map(|j| j.rotation).collect(),
        positions: input.joints.iter().map(|j| j.position).collect(),
        iterations: 0,
    }
}

/// FABRIK (Forward And Backward Reaching IK): alternately pull the chain
/// from the target to the root and back, keeping the bone lengths; the
/// forward pass applies the joint limits. A target out of reach gets the
/// chain stretched towards it.
pub fn solve_fabrik(input: &ChainInput) -> ChainOutput {
    let n = input.joints.len();
    if n < 2 {
        return unchanged(input);
    }
    let lengths = lengths(input.joints);
    let total: f32 = lengths.iter().sum();
    let root = input.joints[0].position;
    let mut wanted: Vec<Vec3> = input.joints.iter().map(|j| j.position).collect();
    if (input.target - root).length() >= total {
        // Out of reach: a straight line at the target.
        let dir = (input.target - root).normalize_or_zero();
        let mut along = 0.0;
        for i in 1..n {
            along += lengths[i - 1];
            wanted[i] = root + dir * along;
        }
        let (rotations, positions) = forward_pass(input, &wanted, &lengths);
        return ChainOutput { rotations, positions, iterations: 1 };
    }
    let mut result = (input.joints.iter().map(|j| j.rotation).collect::<Vec<_>>(), wanted.clone());
    let mut used = 0;
    for _ in 0..input.iterations.max(1) {
        if (result.1[n - 1] - input.target).length() <= input.tolerance && used > 0 {
            break;
        }
        used += 1;
        // Backward: from the target to the root.
        wanted.clone_from(&result.1);
        wanted[n - 1] = input.target;
        for i in (0..n - 1).rev() {
            let dir = (wanted[i] - wanted[i + 1]).try_normalize().unwrap_or(Vec3::Y);
            wanted[i] = wanted[i + 1] + dir * lengths[i];
        }
        // Forward: from the root, with the limits.
        wanted[0] = root;
        result = forward_pass(input, &wanted, &lengths);
    }
    // FABRIK applies the limits only in its forward pass, so a strongly
    // limited chain (hinges) can stall short of a target it can reach. CCD
    // turns one joint at a time within its limit and finishes it from there
    // (the limits are still measured from the input pose).
    let limited = input.limits.iter().any(|l| !matches!(l, Limit::Free));
    if limited && (result.1[n - 1] - input.target).length() > input.tolerance {
        let (rotations, positions, more) = ccd_iterations(input, &lengths, result.1, result.0);
        return ChainOutput { rotations, positions, iterations: used + more };
    }
    ChainOutput { rotations: result.0, positions: result.1, iterations: used }
}

/// CCD (Cyclic Coordinate Descent): from the joint nearest the tip to the
/// root, turn each joint so the tip points at the target, within its limit.
pub fn solve_ccd(input: &ChainInput) -> ChainOutput {
    let n = input.joints.len();
    if n < 2 {
        return unchanged(input);
    }
    let lengths = lengths(input.joints);
    let positions: Vec<Vec3> = input.joints.iter().map(|j| j.position).collect();
    let rotations: Vec<Quat> = input.joints.iter().map(|j| j.rotation).collect();
    let (rotations, positions, used) = ccd_iterations(input, &lengths, positions, rotations);
    ChainOutput { rotations, positions, iterations: used }
}

/// CCD's iterations from the chain at `positions` / `rotations` (the input
/// pose, or another solver's result). Returns the rotations, the positions
/// and the iterations used.
fn ccd_iterations(input: &ChainInput, lengths: &[f32], mut positions: Vec<Vec3>, mut rotations: Vec<Quat>) -> (Vec<Quat>, Vec<Vec3>, usize) {
    let n = positions.len();
    let mut used = 0;
    for _ in 0..input.iterations.max(1) {
        if (positions[n - 1] - input.target).length() <= input.tolerance && used > 0 {
            break;
        }
        used += 1;
        for j in (0..n - 1).rev() {
            let to_tip = positions[n - 1] - positions[j];
            let to_target = input.target - positions[j];
            if to_tip.length_squared() <= EPSILON || to_target.length_squared() <= EPSILON {
                continue;
            }
            let turn = rotation_between(to_tip, to_target);
            for k in j + 1..n {
                positions[k] = positions[j] + turn * (positions[k] - positions[j]);
            }
            // Rebuild from the root so every joint stays within its limit.
            let (r, p) = forward_pass(input, &positions, lengths);
            rotations = r;
            positions = p;
        }
    }
    (rotations, positions, used)
}

// ---------------------------------------------------------------------------
// Aim (look-at, Multi-Aim)
// ---------------------------------------------------------------------------

/// The world rotation that turns a bone posed at `rotation` so its local
/// `aim_axis` points along `direction`. With `up` (local `up_axis`, wanted
/// world `world_up`), it also rolls so that axis is as close to the world
/// up as it can be; without, it turns the shortest way.
pub fn aim_rotation(rotation: Quat, aim_axis: Vec3, direction: Vec3, up: Option<(Vec3, Vec3)>) -> Quat {
    let (Some(aim_local), Some(dir)) = (aim_axis.try_normalize(), direction.try_normalize()) else { return rotation };
    let shortest = rotation_between(rotation * aim_local, dir) * rotation;
    let Some((up_axis, world_up)) = up else { return shortest };
    // Frames: local (aim, up', side) -> world (dir, world_up', side).
    let Some(up_local) = (up_axis - aim_local * up_axis.dot(aim_local)).try_normalize() else { return shortest };
    let Some(up_world) = (world_up - dir * world_up.dot(dir)).try_normalize() else { return shortest };
    let local = bevy::math::Mat3::from_cols(aim_local, up_local, aim_local.cross(up_local));
    let world = bevy::math::Mat3::from_cols(dir, up_world, dir.cross(up_world));
    Quat::from_mat3(&(world * local.transpose())).normalize()
}

/// One bone of an aim chain (spine, neck, head).
#[derive(Clone, Copy, Debug)]
pub struct AimBone {
    pub joint: Joint,
    /// The share of the remaining turn this bone takes (the last usually 1).
    pub weight: f32,
    /// The most it may turn from its pose (radians).
    pub max_angle: f32,
}

/// Turn a chain of bones (each a descendant of the one before) so the last
/// one's `aim_axis` points at `target`: each bone takes its share of the
/// turn still needed, within its limit. Returns the world rotations.
pub fn solve_aim(bones: &[AimBone], aim_axis: Vec3, up: Option<(Vec3, Vec3)>, target: Vec3, weight: f32) -> Vec<Quat> {
    let mut joints: Vec<Joint> = bones.iter().map(|b| b.joint).collect();
    let Some(last) = joints.len().checked_sub(1) else { return Vec::new() };
    for i in 0..joints.len() {
        let head = joints[last];
        let Some(dir) = (target - head.position).try_normalize() else { break };
        let wanted = aim_rotation(head.rotation, aim_axis, dir, if i == last { up } else { None });
        let full = wanted * head.rotation.inverse();
        let share = weighted(full, bones[i].weight.clamp(0.0, 1.0) * weight.clamp(0.0, 1.0));
        // Within this bone's limit from its pose (the turns of the bones above included).
        let posed = joints[i].rotation;
        let limited = clamp_rotation(share, bones[i].max_angle);
        let pivot = joints[i].position;
        joints[i].rotation = limited * posed;
        for j in i + 1..joints.len() {
            joints[j].position = pivot + limited * (joints[j].position - pivot);
            joints[j].rotation = limited * joints[j].rotation;
        }
    }
    joints.iter().map(|j| j.rotation).collect()
}

// ---------------------------------------------------------------------------
// Foot placement
// ---------------------------------------------------------------------------

/// How far down the pelvis goes so every foot can reach its ground: the
/// lowest foot's ground height relative to the character's own ground
/// (`ground_offsets`, one per foot that found ground), never up, at most
/// `max_step_down`. Returns a height change (0 or negative).
pub fn pelvis_offset(ground_offsets: &[f32], max_step_down: f32) -> f32 {
    let lowest = ground_offsets.iter().copied().fold(0.0f32, f32::min);
    lowest.max(-max_step_down.max(0.0))
}

/// Move `current` towards `target` at `speed` per second (exponential
/// smoothing, frame-rate independent); a speed of 0 turns smoothing off.
pub fn smooth(current: f32, target: f32, speed: f32, dt: f32) -> f32 {
    if speed <= 0.0 {
        return target;
    }
    current + (target - current) * (1.0 - (-speed * dt.max(0.0)).exp())
}

/// The foot's rotation change that lines it up with the ground: from the
/// world up to the ground normal, at most `max_angle` radians.
pub fn ground_tilt(up: Vec3, normal: Vec3, max_angle: f32) -> Quat {
    if normal.dot(up) <= 0.0 {
        return Quat::IDENTITY;
    }
    clamp_rotation(rotation_between(up, normal), max_angle)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: f32 = 1e-3;

    fn approx(a: Vec3, b: Vec3, tol: f32) -> bool {
        (a - b).length() <= tol
    }

    /// An arm along +X: shoulder at 0, elbow at 1, wrist at 2, bent a little
    /// towards -Z at the elbow so it has a bend plane.
    fn arm() -> (Joint, Joint, Joint) {
        (
            Joint::new(Vec3::ZERO, Quat::IDENTITY),
            Joint::new(Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY),
            Joint::new(Vec3::new(1.9, 0.0, -0.3), Quat::IDENTITY),
        )
    }

    fn two_bone(target: Vec3, hint: Option<Vec3>) -> (TwoBoneInput, TwoBoneOutput) {
        let (root, mid, tip) = arm();
        let input = TwoBoneInput {
            root,
            mid,
            tip,
            target,
            target_rotation: None,
            hint,
            weight: 1.0,
            rotation_weight: 1.0,
            hint_weight: 1.0,
        };
        (input, solve_two_bone(&input))
    }

    /// The joints the output rotations put the bones at (forward kinematics
    /// with the input's local offsets).
    fn fk(input: &TwoBoneInput, out: &TwoBoneOutput) -> (Vec3, Vec3) {
        let local_ab = input.root.rotation.inverse() * (input.mid.position - input.root.position);
        let local_bc = input.mid.rotation.inverse() * (input.tip.position - input.mid.position);
        let b = input.root.position + out.root * local_ab;
        (b, b + out.mid * local_bc)
    }

    #[test]
    fn two_bone_reaches_a_reachable_target_and_keeps_lengths() {
        let target = Vec3::new(0.8, 1.0, 0.4);
        let (input, out) = two_bone(target, None);
        assert!(approx(out.tip_position, target, TOL), "{:?}", out.tip_position);
        let (b, c) = fk(&input, &out);
        assert!(approx(b, out.mid_position, TOL) && approx(c, out.tip_position, TOL), "the rotations put the joints there");
        let ab = (input.mid.position - input.root.position).length();
        let bc = (input.tip.position - input.mid.position).length();
        assert!(((out.mid_position - input.root.position).length() - ab).abs() < TOL);
        assert!(((out.tip_position - out.mid_position).length() - bc).abs() < TOL);
    }

    #[test]
    fn two_bone_straightens_towards_an_unreachable_target() {
        let target = Vec3::new(0.0, 10.0, 0.0);
        let (input, out) = two_bone(target, None);
        let reach = (input.mid.position - input.root.position).length() + (input.tip.position - input.mid.position).length();
        assert!(approx(out.tip_position, Vec3::Y * reach, 1e-2), "straight, pointing at it: {:?}", out.tip_position);
        assert!(out.mid_position.normalize().dot(Vec3::Y) > 0.999);
    }

    #[test]
    fn two_bone_bends_towards_the_hint() {
        let target = Vec3::new(1.2, 0.0, 0.0);
        for hint in [Vec3::new(0.6, 2.0, 0.0), Vec3::new(0.6, -2.0, 0.0), Vec3::new(0.6, 0.0, 2.0)] {
            let (_, out) = two_bone(target, Some(hint));
            assert!(approx(out.tip_position, target, TOL), "still reaches: {:?}", out.tip_position);
            // The elbow's offset from the shoulder-wrist line points at the hint.
            let line = target.normalize();
            let elbow = out.mid_position - line * out.mid_position.dot(line);
            let wanted = hint - line * hint.dot(line);
            assert!(elbow.normalize().dot(wanted.normalize()) > 0.99, "hint {hint}: elbow at {:?}", out.mid_position);
        }
    }

    #[test]
    fn two_bone_weight_zero_is_the_animated_pose() {
        let (root, mid, tip) = arm();
        let input = TwoBoneInput {
            root,
            mid,
            tip,
            target: Vec3::new(0.0, 1.5, 0.0),
            target_rotation: Some(Quat::from_rotation_y(1.0)),
            hint: None,
            weight: 0.0,
            rotation_weight: 1.0,
            hint_weight: 1.0,
        };
        let out = solve_two_bone(&input);
        assert!(approx(out.tip_position, tip.position, TOL));
        assert!(out.root.angle_between(root.rotation) < TOL && out.tip.angle_between(tip.rotation) < TOL);
    }

    #[test]
    fn two_bone_tip_takes_the_target_rotation() {
        let (root, mid, tip) = arm();
        let wanted = Quat::from_rotation_z(0.7);
        let input = TwoBoneInput {
            root,
            mid,
            tip,
            target: Vec3::new(1.0, 1.0, 0.0),
            target_rotation: Some(wanted),
            hint: None,
            weight: 1.0,
            rotation_weight: 1.0,
            hint_weight: 0.0,
        };
        assert!(solve_two_bone(&input).tip.angle_between(wanted) < TOL);
    }

    /// A straight chain of `n` unit bones along +Y.
    fn chain(n: usize) -> Vec<Joint> {
        (0..=n).map(|i| Joint::new(Vec3::Y * i as f32, Quat::IDENTITY)).collect()
    }

    fn input<'a>(joints: &'a [Joint], target: Vec3, limits: &'a [Limit]) -> ChainInput<'a> {
        ChainInput { joints, base_rotation: Quat::IDENTITY, target, limits, iterations: 32, tolerance: 1e-4 }
    }

    fn keeps_lengths(joints: &[Joint], out: &ChainOutput) -> bool {
        joints.windows(2).zip(out.positions.windows(2)).all(|(a, b)| {
            ((a[1].position - a[0].position).length() - (b[1] - b[0]).length()).abs() < TOL
        })
    }

    #[test]
    fn fabrik_reaches_and_keeps_lengths() {
        let joints = chain(4);
        let target = Vec3::new(1.5, 2.0, 1.0);
        let out = solve_fabrik(&input(&joints, target, &[]));
        assert!(approx(out.tip(), target, 1e-3), "{:?}", out.tip());
        assert!(keeps_lengths(&joints, &out));
        assert_eq!(out.positions[0], Vec3::ZERO, "the root stays");
        // The rotations describe the same pose: each bone's posed direction turned.
        for i in 0..4 {
            let dir = out.rotations[i] * Vec3::Y;
            assert!(dir.dot((out.positions[i + 1] - out.positions[i]).normalize()) > 0.999, "bone {i}");
        }
    }

    #[test]
    fn fabrik_stretches_towards_an_unreachable_target() {
        let joints = chain(3);
        let out = solve_fabrik(&input(&joints, Vec3::X * 10.0, &[]));
        assert!(approx(out.tip(), Vec3::X * 3.0, 1e-3), "{:?}", out.tip());
        assert!(keeps_lengths(&joints, &out));
    }

    #[test]
    fn fabrik_respects_cone_limits() {
        let joints = chain(3);
        let max = 20f32.to_radians();
        let limits = [Limit::Cone { max_angle: max }; 3];
        let out = solve_fabrik(&input(&joints, Vec3::new(2.5, 0.5, 0.0), &limits));
        assert!(keeps_lengths(&joints, &out));
        let mut parent_dir = Vec3::Y;
        for i in 0..3 {
            let dir = (out.positions[i + 1] - out.positions[i]).normalize();
            assert!(dir.angle_between(parent_dir) <= max + 1e-3, "bone {i} turned {} degrees", dir.angle_between(parent_dir).to_degrees());
            parent_dir = dir;
        }
    }

    #[test]
    fn fabrik_respects_hinge_limits() {
        // A robot arm whose joints only turn about Z, at most 45 degrees.
        let joints = chain(3);
        let max = 45f32.to_radians();
        let limits = [Limit::Hinge { axis: Vec3::Z, min: -max, max }; 3];
        let out = solve_fabrik(&input(&joints, Vec3::new(1.0, 1.0, 1.0), &limits));
        assert!(keeps_lengths(&joints, &out));
        let mut parent_dir = Vec3::Y;
        for i in 0..3 {
            let dir = (out.positions[i + 1] - out.positions[i]).normalize();
            assert!(dir.z.abs() < 1e-3, "bone {i} left the hinge plane: {dir}");
            assert!(dir.angle_between(parent_dir) <= max + 1e-3, "bone {i}");
            parent_dir = dir;
        }
        // And it still gets as close as the hinges allow (in the plane).
        let reachable = Vec3::new(0.8, 2.6, 0.0);
        let out = solve_fabrik(&input(&joints, reachable, &limits));
        assert!(approx(out.tip(), reachable, 2e-2), "{:?}", out.tip());
    }

    #[test]
    fn ccd_reaches_and_keeps_lengths() {
        let joints = chain(4);
        let target = Vec3::new(-1.0, 2.5, 0.5);
        let out = solve_ccd(&ChainInput { iterations: 64, ..input(&joints, target, &[]) });
        assert!(approx(out.tip(), target, 1e-2), "{:?}", out.tip());
        assert!(keeps_lengths(&joints, &out));
    }

    #[test]
    fn aim_points_the_axis_at_the_target() {
        let head = AimBone { joint: Joint::new(Vec3::new(0.0, 1.7, 0.0), Quat::IDENTITY), weight: 1.0, max_angle: std::f32::consts::PI };
        let target = Vec3::new(3.0, 1.7, 3.0);
        let r = solve_aim(&[head], Vec3::Z, Some((Vec3::Y, Vec3::Y)), target, 1.0);
        let forward = r[0] * Vec3::Z;
        assert!(forward.dot((target - head.joint.position).normalize()) > 0.9999);
        assert!((r[0] * Vec3::Y).dot(Vec3::Y) > 0.9999, "stays upright");
    }

    #[test]
    fn aim_respects_the_angle_limit_and_weights() {
        let limit = 30f32.to_radians();
        let head = AimBone { joint: Joint::new(Vec3::ZERO, Quat::IDENTITY), weight: 1.0, max_angle: limit };
        let r = solve_aim(&[head], Vec3::Z, None, Vec3::new(5.0, 0.0, 0.0), 1.0);
        let turned = (r[0] * Vec3::Z).angle_between(Vec3::Z);
        assert!((turned - limit).abs() < 1e-3, "turned {} degrees", turned.to_degrees());
        // Spine 0.5, head 1: the spine takes half, the head the rest.
        let spine = AimBone { joint: Joint::new(Vec3::ZERO, Quat::IDENTITY), weight: 0.5, max_angle: std::f32::consts::PI };
        let head = AimBone { joint: Joint::new(Vec3::Y, Quat::IDENTITY), weight: 1.0, max_angle: std::f32::consts::PI };
        let target = Vec3::new(5.0, 1.0, 0.0);
        let r = solve_aim(&[spine, head], Vec3::Z, None, target, 1.0);
        let spine_turn = rotation_angle(r[0]);
        assert!((spine_turn - 45f32.to_radians()).abs() < 1e-2, "spine {} degrees", spine_turn.to_degrees());
        let head_pos = Vec3::ZERO + r[0] * Vec3::Y;
        assert!((r[1] * Vec3::Z).dot((target - head_pos).normalize()) > 0.999, "the head finishes the turn");
        // Weight 0: nothing turns.
        let r = solve_aim(&[spine, head], Vec3::Z, None, target, 0.0);
        assert!(r.iter().all(|q| rotation_angle(*q) < 1e-4));
    }

    #[test]
    fn pelvis_goes_down_for_the_lower_foot_only() {
        // One foot on a step 0.2 up, the other 0.3 down: the pelvis drops 0.3.
        assert!((pelvis_offset(&[0.2, -0.3], 0.5) + 0.3).abs() < 1e-6);
        // Never up, and never further than the step-down limit.
        assert_eq!(pelvis_offset(&[0.2, 0.1], 0.5), 0.0);
        assert!((pelvis_offset(&[-0.9, 0.0], 0.5) + 0.5).abs() < 1e-6);
        assert_eq!(pelvis_offset(&[], 0.5), 0.0);
        // Four feet (a quadruped): the lowest decides.
        assert!((pelvis_offset(&[0.0, -0.05, -0.12, 0.03], 1.0) + 0.12).abs() < 1e-6);
    }

    #[test]
    fn smoothing_moves_towards_the_target() {
        assert_eq!(smooth(0.0, 1.0, 0.0, 0.016), 1.0, "speed 0 = no smoothing");
        let a = smooth(0.0, 1.0, 10.0, 0.016);
        assert!(a > 0.0 && a < 1.0);
        // Two half frames make the same as one full frame.
        let half = smooth(smooth(0.0, 1.0, 10.0, 0.008), 1.0, 10.0, 0.008);
        assert!((half - a).abs() < 1e-5);
    }

    #[test]
    fn ground_tilt_is_limited() {
        let normal = Vec3::new(1.0, 1.0, 0.0).normalize();
        let full = ground_tilt(Vec3::Y, normal, std::f32::consts::PI);
        assert!((full * Vec3::Y).dot(normal) > 0.9999);
        let limited = ground_tilt(Vec3::Y, normal, 20f32.to_radians());
        assert!((rotation_angle(limited) - 20f32.to_radians()).abs() < 1e-3);
        assert_eq!(ground_tilt(Vec3::Y, -Vec3::Y, 1.0), Quat::IDENTITY, "a ceiling is not ground");
    }

    #[test]
    fn clamp_rotation_keeps_small_turns() {
        let q = Quat::from_rotation_x(0.1);
        assert!(clamp_rotation(q, 0.5).angle_between(q) < 1e-6);
        assert!((rotation_angle(clamp_rotation(Quat::from_rotation_x(1.0), 0.5)) - 0.5).abs() < 1e-4);
    }
}
