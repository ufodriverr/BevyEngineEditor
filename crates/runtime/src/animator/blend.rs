//! Blend trees (Unity's Blend Tree, a state's Motion): several clips played
//! at once, weighted by one or two Float parameters. The weights are pure
//! functions of the parameter values ([`BlendTree::leaf_weights`]), with
//! Unity's algorithms:
//!
//! - **1D**: the children sorted by threshold; the value between two
//!   neighbours blends those two linearly (outside: the end one).
//! - **2D Simple Directional**: children are directions (one may sit at the
//!   center); the point blends the two directions around it and the center.
//! - **2D Freeform Cartesian / Directional**: gradient band interpolation
//!   (Johansen's, which Unity uses): each child's influence falls off along
//!   the line to every other child, in plain or polar (direction + length) space.
//!
//! The children of a tree play in sync like Unity's: they share one
//! normalized time ([`BlendTree::leaves`] gives each clip with its time scale).
//!
//! ```ron
//! blend_tree: Some((
//!     kind: Simple1D,
//!     parameter: "Speed",
//!     children: [
//!         (motion: Clip("models/Fox.glb#Walk"), threshold: 0.0),
//!         (motion: Clip("models/Fox.glb#Run"), threshold: 4.0, time_scale: 1.2),
//!     ],
//! )),
//! ```

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// How a blend tree turns its parameters into weights (Unity's Blend Type).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BlendTreeKind {
    /// One parameter, children on a line at their thresholds.
    #[default]
    Simple1D,
    /// Two parameters; children are directions (walk forward / left /
    /// right / back), at most one per direction, one may be at the center.
    SimpleDirectional2D,
    /// Two parameters; children anywhere, several per direction allowed
    /// (walk and run forward); blends in direction + length space.
    FreeformDirectional2D,
    /// Two parameters that are not a direction (speed and turn rate).
    FreeformCartesian2D,
}

impl BlendTreeKind {
    pub const ALL: [BlendTreeKind; 4] =
        [BlendTreeKind::Simple1D, BlendTreeKind::SimpleDirectional2D, BlendTreeKind::FreeformDirectional2D, BlendTreeKind::FreeformCartesian2D];

    /// Unity's name for it.
    pub fn label(self) -> &'static str {
        match self {
            BlendTreeKind::Simple1D => "1D",
            BlendTreeKind::SimpleDirectional2D => "2D Simple Directional",
            BlendTreeKind::FreeformDirectional2D => "2D Freeform Directional",
            BlendTreeKind::FreeformCartesian2D => "2D Freeform Cartesian",
        }
    }

    /// Whether it uses two parameters (children have positions).
    pub fn is_2d(self) -> bool {
        !matches!(self, BlendTreeKind::Simple1D)
    }
}

/// What a blend tree child plays: a clip (a reference `"<model>#<clip>"`
/// like a state's) or another blend tree.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum BlendMotion {
    Clip(String),
    Tree(BlendTree),
}

impl Default for BlendMotion {
    fn default() -> Self {
        BlendMotion::Clip(String::new())
    }
}

fn is_zero(x: &f32) -> bool {
    *x == 0.0
}

fn is_zero_vec(v: &Vec2) -> bool {
    *v == Vec2::ZERO
}

fn is_one(x: &f32) -> bool {
    *x == 1.0
}

fn one() -> f32 {
    1.0
}

/// One child of a blend tree.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct BlendChild {
    pub motion: BlendMotion,
    /// 1D: where on the parameter's line it plays alone.
    #[serde(skip_serializing_if = "is_zero")]
    pub threshold: f32,
    /// 2D: where on the parameters' plane it plays alone.
    #[serde(skip_serializing_if = "is_zero_vec")]
    pub position: Vec2,
    /// Unity's Time Scale: how fast it plays (its clip's length is divided by it).
    #[serde(skip_serializing_if = "is_one", default = "one")]
    pub time_scale: f32,
}

impl Default for BlendChild {
    fn default() -> Self {
        Self { motion: BlendMotion::default(), threshold: 0.0, position: Vec2::ZERO, time_scale: 1.0 }
    }
}

/// A blend tree: its kind, its parameters and its children.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct BlendTree {
    pub kind: BlendTreeKind,
    /// The Float (or Int) parameter: the 1D value, the 2D X.
    pub parameter: String,
    /// 2D: the Y parameter.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub parameter_y: String,
    pub children: Vec<BlendChild>,
}

/// One clip a blend tree plays: its reference and its time scale (the
/// product of the time scales on the way down).
#[derive(Clone, Debug, PartialEq)]
pub struct BlendLeaf<'a> {
    pub clip: &'a str,
    pub time_scale: f32,
}

impl BlendTree {
    /// A 1D tree on `parameter` with these clips, thresholds spread 0..1.
    pub fn simple_1d(parameter: &str, clips: &[&str]) -> Self {
        let mut t = Self {
            kind: BlendTreeKind::Simple1D,
            parameter: parameter.to_string(),
            children: clips.iter().map(|c| BlendChild { motion: BlendMotion::Clip(c.to_string()), ..default() }).collect(),
            ..default()
        };
        t.automate_thresholds(0.0, 1.0);
        t
    }

    /// Every clip it plays, depth first (the order of [`Self::leaf_weights`]).
    pub fn leaves(&self) -> Vec<BlendLeaf<'_>> {
        let mut out = Vec::new();
        self.collect_leaves(1.0, &mut out);
        out
    }

    fn collect_leaves<'a>(&'a self, scale: f32, out: &mut Vec<BlendLeaf<'a>>) {
        for c in &self.children {
            match &c.motion {
                BlendMotion::Clip(clip) => out.push(BlendLeaf { clip: clip.as_str(), time_scale: scale * c.time_scale }),
                BlendMotion::Tree(t) => t.collect_leaves(scale * c.time_scale, out),
            }
        }
    }

    /// The weight of each direct child for these parameter values (they add
    /// up to 1; empty when it has no children).
    pub fn child_weights(&self, x: f32, y: f32) -> Vec<f32> {
        match self.kind {
            BlendTreeKind::Simple1D => weights_1d(&self.children.iter().map(|c| c.threshold).collect::<Vec<_>>(), x),
            kind => {
                let points: Vec<Vec2> = self.children.iter().map(|c| c.position).collect();
                let p = Vec2::new(x, y);
                match kind {
                    BlendTreeKind::SimpleDirectional2D => weights_simple_directional(&points, p),
                    BlendTreeKind::FreeformDirectional2D => weights_freeform_directional(&points, p),
                    _ => weights_freeform_cartesian(&points, p),
                }
            }
        }
    }

    /// The weight of every clip it plays, in [`Self::leaves`] order, for the
    /// parameter values `value` gives (by name; an unknown one is 0).
    pub fn leaf_weights(&self, value: &dyn Fn(&str) -> f32) -> Vec<f32> {
        let mut out = Vec::new();
        self.collect_weights(1.0, value, &mut out);
        out
    }

    fn collect_weights(&self, scale: f32, value: &dyn Fn(&str) -> f32, out: &mut Vec<f32>) {
        let x = value(&self.parameter);
        let y = if self.kind.is_2d() { value(&self.parameter_y) } else { 0.0 };
        let weights = self.child_weights(x, y);
        for (c, w) in self.children.iter().zip(weights) {
            match &c.motion {
                BlendMotion::Clip(_) => out.push(scale * w),
                BlendMotion::Tree(t) => t.collect_weights(scale * w, value, out),
            }
        }
    }

    /// Unity's Automate Thresholds: the children's thresholds spread evenly
    /// from `min` to `max`, in list order.
    pub fn automate_thresholds(&mut self, min: f32, max: f32) {
        let n = self.children.len();
        for (i, c) in self.children.iter_mut().enumerate() {
            c.threshold = if n <= 1 { min } else { min + (max - min) * i as f32 / (n - 1) as f32 };
        }
    }

    /// Compute Positions (2D): the first child at the center when
    /// `center_first`, the others evenly around a circle of `radius`,
    /// starting forward (+Y) and going clockwise (right next), like Unity's
    /// usual forward / right / back / left layout.
    pub fn compute_positions(&mut self, radius: f32, center_first: bool) {
        let skip = usize::from(center_first && !self.children.is_empty());
        let ring = self.children.len() - skip;
        for (i, c) in self.children.iter_mut().enumerate() {
            if i < skip {
                c.position = Vec2::ZERO;
                continue;
            }
            let a = std::f32::consts::TAU * (i - skip) as f32 / ring.max(1) as f32;
            let p = Vec2::new(a.sin(), a.cos()) * radius;
            // (Exact zeros, so the file reads 0.0 rather than -8.7e-8.)
            c.position = Vec2::new(round_small(p.x), round_small(p.y));
        }
    }

    /// The parameters it (and its nested trees) reads.
    pub fn parameters(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        fn walk<'a>(t: &'a BlendTree, out: &mut Vec<&'a str>) {
            for p in [t.parameter.as_str(), if t.kind.is_2d() { t.parameter_y.as_str() } else { "" }] {
                if !p.is_empty() && !out.contains(&p) {
                    out.push(p);
                }
            }
            for c in &t.children {
                if let BlendMotion::Tree(n) = &c.motion {
                    walk(n, out);
                }
            }
        }
        walk(self, &mut out);
        out
    }

    /// Rename a parameter it (or a nested tree) reads.
    pub fn rename_parameter(&mut self, old: &str, new: &str) {
        if self.parameter == old {
            self.parameter = new.to_string();
        }
        if self.parameter_y == old {
            self.parameter_y = new.to_string();
        }
        for c in &mut self.children {
            if let BlendMotion::Tree(t) = &mut c.motion {
                t.rename_parameter(old, new);
            }
        }
    }

    /// The tree at `path` (child indices of nested trees; empty: this one).
    pub fn at(&self, path: &[usize]) -> Option<&BlendTree> {
        match path.split_first() {
            None => Some(self),
            Some((i, rest)) => match &self.children.get(*i)?.motion {
                BlendMotion::Tree(t) => t.at(rest),
                BlendMotion::Clip(_) => None,
            },
        }
    }

    pub fn at_mut(&mut self, path: &[usize]) -> Option<&mut BlendTree> {
        match path.split_first() {
            None => Some(self),
            Some((i, rest)) => match &mut self.children.get_mut(*i)?.motion {
                BlendMotion::Tree(t) => t.at_mut(rest),
                BlendMotion::Clip(_) => None,
            },
        }
    }

    /// What is wrong with it, for the Inspector (`what`: "State 'Move'").
    /// `kind_of` tells a parameter's type name ("Float"...), None when there
    /// is no such parameter.
    pub fn problems(&self, what: &str, kind_of: &dyn Fn(&str) -> Option<&'static str>, out: &mut Vec<String>) {
        if self.children.is_empty() {
            out.push(format!("{what}: its blend tree has no motions."));
        }
        let mut check = |p: &str, axis: &str| {
            match kind_of(p) {
                _ if p.trim().is_empty() => out.push(format!("{what}: its blend tree has no {axis}parameter.")),
                None => out.push(format!("{what}: its blend tree reads '{p}', which is not a parameter.")),
                Some("Float") | Some("Int") => {}
                Some(k) => out.push(format!("{what}: its blend tree reads '{p}', a {k}; it needs a Float.")),
            }
        };
        check(&self.parameter, if self.kind.is_2d() { "X " } else { "" });
        if self.kind.is_2d() {
            check(&self.parameter_y, "Y ");
        }
        for (i, c) in self.children.iter().enumerate() {
            match &c.motion {
                BlendMotion::Clip(clip) if clip.trim().is_empty() => out.push(format!("{what}: blend tree motion {} has no clip.", i + 1)),
                BlendMotion::Clip(_) => {}
                BlendMotion::Tree(t) => t.problems(&format!("{what} > motion {}", i + 1), kind_of, out),
            }
        }
    }
}

fn round_small(x: f32) -> f32 {
    let r = (x * 10000.0).round() / 10000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// 1D weights: the value between two neighbouring thresholds (in sorted
/// order) blends those two linearly; at or beyond an end, that end plays
/// alone. Children with the same threshold: the first in the list wins.
pub fn weights_1d(thresholds: &[f32], x: f32) -> Vec<f32> {
    let n = thresholds.len();
    let mut w = vec![0.0; n];
    if n == 0 {
        return w;
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|a, b| thresholds[*a].total_cmp(&thresholds[*b]));
    let first = order[0];
    let last = order[n - 1];
    if !x.is_finite() || x <= thresholds[first] {
        w[first] = 1.0;
        return w;
    }
    if x >= thresholds[last] {
        // The first child at the top threshold.
        let top = order.iter().copied().find(|i| thresholds[*i] == thresholds[last]).unwrap_or(last);
        w[top] = 1.0;
        return w;
    }
    for pair in order.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (ta, tb) = (thresholds[a], thresholds[b]);
        if x >= ta && x <= tb && tb > ta {
            let t = (x - ta) / (tb - ta);
            w[a] = 1.0 - t;
            w[b] = t;
            return w;
        }
    }
    w[first] = 1.0;
    w
}

const EPS: f32 = 1e-5;

/// The angle from `a` to `b`, counter-clockwise positive, in -PI..PI.
fn signed_angle(a: Vec2, b: Vec2) -> f32 {
    a.perp_dot(b).atan2(a.dot(b))
}

/// Unity's 2D Simple Directional: the two directions on either side of the
/// point (by angle) and the center child share the weight, so that the
/// weighted sum of their positions is the point (clamped to the line
/// between the two directions beyond it). Without a center child the two
/// directions take it all. A point in a gap wider than half a circle goes
/// to the nearer direction.
pub fn weights_simple_directional(points: &[Vec2], p: Vec2) -> Vec<f32> {
    let n = points.len();
    let mut w = vec![0.0; n];
    if n == 0 {
        return w;
    }
    let center = points.iter().position(|q| q.length() < EPS);
    let mut dirs: Vec<(usize, f32)> =
        points.iter().enumerate().filter(|(i, q)| Some(*i) != center && q.length() >= EPS).map(|(i, q)| (i, q.y.atan2(q.x))).collect();
    if dirs.is_empty() || p.length() < EPS || !p.is_finite() {
        match center {
            Some(c) => w[c] = 1.0,
            None if dirs.is_empty() => w[0] = 1.0,
            None => {
                for (i, _) in &dirs {
                    w[*i] = 1.0 / dirs.len() as f32;
                }
            }
        }
        return w;
    }
    dirs.sort_by(|a, b| a.1.total_cmp(&b.1));
    let angle = p.y.atan2(p.x);
    // The direction just clockwise of the point (a) and just counter-clockwise (b).
    let k = dirs.iter().rposition(|(_, a)| *a <= angle).unwrap_or(dirs.len() - 1);
    let (a, b) = (dirs[k].0, dirs[(k + 1) % dirs.len()].0);
    let (pa, pb) = (points[a], points[b]);
    let gap = (signed_angle(pa, pb) + std::f32::consts::TAU) % std::f32::consts::TAU;
    let single = |c: usize, w: &mut Vec<f32>| {
        let pc = points[c];
        let along = (p.dot(pc) / pc.length_squared()).clamp(0.0, 1.0);
        match center {
            Some(m) => {
                w[c] = along;
                w[m] = 1.0 - along;
            }
            None => w[c] = 1.0,
        }
    };
    if a == b || gap >= std::f32::consts::PI - 1e-4 || gap < 1e-4 {
        let nearer = if signed_angle(pa, p).abs() <= signed_angle(pb, p).abs() { a } else { b };
        single(nearer, &mut w);
        return w;
    }
    // p = s * pa + t * pb
    let det = pa.perp_dot(pb);
    let s = p.perp_dot(pb) / det;
    let t = pa.perp_dot(p) / det;
    let (s, t) = (s.max(0.0), t.max(0.0));
    let sum = s + t;
    if sum >= 1.0 || center.is_none() {
        if sum > 0.0 {
            w[a] = s / sum;
            w[b] = t / sum;
        } else {
            w[a] = 1.0;
        }
    } else {
        w[a] = s;
        w[b] = t;
        if let Some(m) = center {
            w[m] = 1.0 - sum;
        }
    }
    w
}

/// Gradient band interpolation weights from each child's influence `h`.
fn normalize_influences(mut h: Vec<f32>, points: &[Vec2], p: Vec2) -> Vec<f32> {
    let sum: f32 = h.iter().sum();
    if sum > EPS && sum.is_finite() {
        for x in &mut h {
            *x /= sum;
        }
        return h;
    }
    // (Can't happen with distinct points; the nearest one then.)
    let mut w = vec![0.0; points.len()];
    if let Some((i, _)) = points.iter().enumerate().min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p))) {
        w[i] = 1.0;
    }
    w
}

/// Unity's 2D Freeform Cartesian (gradient band interpolation): child i's
/// influence is the smallest, over every other child j, of
/// `1 - ((p - pi) . (pj - pi)) / |pj - pi|^2` (clamped at 0); the weights
/// are the influences divided by their sum. At a child's position it plays alone.
pub fn weights_freeform_cartesian(points: &[Vec2], p: Vec2) -> Vec<f32> {
    let n = points.len();
    if n <= 1 {
        return vec![1.0; n];
    }
    let h: Vec<f32> = (0..n)
        .map(|i| {
            let pi = points[i];
            (0..n)
                .filter(|j| *j != i)
                .map(|j| {
                    let pij = points[j] - pi;
                    let len2 = pij.length_squared();
                    if len2 < EPS { 1.0 } else { 1.0 - (p - pi).dot(pij) / len2 }
                })
                .fold(f32::INFINITY, f32::min)
                .max(0.0)
        })
        .collect();
    normalize_influences(h, points, p)
}

/// How much an angle counts against a length difference in the polar
/// gradient bands (Johansen's constant, as Unity's Freeform Directional).
const DIRECTIONAL_ANGLE_SCALE: f32 = 2.0;

/// Unity's 2D Freeform Directional: gradient bands in polar space (a length
/// difference relative to the two children's mean length, and the angle
/// between them), so two children in the same direction at different
/// speeds blend by speed and children around the center blend by angle. A
/// child at the center takes its angle from the point.
pub fn weights_freeform_directional(points: &[Vec2], p: Vec2) -> Vec<f32> {
    let n = points.len();
    if n <= 1 {
        return vec![1.0; n];
    }
    let lp = p.length();
    let h: Vec<f32> = (0..n)
        .map(|i| {
            let pi = points[i];
            let li = pi.length();
            (0..n)
                .filter(|j| *j != i)
                .map(|j| {
                    let pj = points[j];
                    let lj = pj.length();
                    let mean = (li + lj) / 2.0;
                    if mean < EPS {
                        return 1.0;
                    }
                    // The angles i -> j and i -> p; a child at the center has none:
                    // it takes the point's (or the other child's) direction.
                    let (angle_ij, angle_ip) = match (li < EPS, lj < EPS) {
                        (true, true) => (0.0, 0.0),
                        (true, false) => (if lp < EPS { 0.0 } else { signed_angle(p, pj) }, 0.0),
                        (false, true) => {
                            let a = if lp < EPS { 0.0 } else { signed_angle(pi, p) };
                            (a, a)
                        }
                        (false, false) => (signed_angle(pi, pj), if lp < EPS { 0.0 } else { signed_angle(pi, p) }),
                    };
                    let vij = Vec2::new((lj - li) / mean, angle_ij * DIRECTIONAL_ANGLE_SCALE);
                    let vip = Vec2::new((lp - li) / mean, angle_ip * DIRECTIONAL_ANGLE_SCALE);
                    let len2 = vij.length_squared();
                    if len2 < EPS { 1.0 } else { 1.0 - vip.dot(vij) / len2 }
                })
                .fold(f32::INFINITY, f32::min)
                .max(0.0)
        })
        .collect();
    normalize_influences(h, points, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3)
    }

    fn sums_to_one(w: &[f32]) -> bool {
        (w.iter().sum::<f32>() - 1.0).abs() < 1e-4 && w.iter().all(|x| *x >= -1e-6)
    }

    #[test]
    fn one_d_blends_neighbours_linearly() {
        let t = [0.0, 1.0, 3.0];
        assert!(close(&weights_1d(&t, 0.0), &[1.0, 0.0, 0.0]));
        assert!(close(&weights_1d(&t, 1.0), &[0.0, 1.0, 0.0]));
        assert!(close(&weights_1d(&t, 3.0), &[0.0, 0.0, 1.0]));
        assert!(close(&weights_1d(&t, 0.25), &[0.75, 0.25, 0.0]));
        assert!(close(&weights_1d(&t, 2.0), &[0.0, 0.5, 0.5]));
        // Outside the range: the end plays alone.
        assert!(close(&weights_1d(&t, -5.0), &[1.0, 0.0, 0.0]));
        assert!(close(&weights_1d(&t, 9.0), &[0.0, 0.0, 1.0]));
        // Unsorted children are sorted by threshold.
        assert!(close(&weights_1d(&[3.0, 0.0, 1.0], 2.0), &[0.5, 0.0, 0.5]));
        assert!(close(&weights_1d(&[], 1.0), &[]));
        assert!(close(&weights_1d(&[2.0], 0.0), &[1.0]));
        assert!(close(&weights_1d(&t, f32::NAN), &[1.0, 0.0, 0.0]));
    }

    /// Unity's usual layout: idle at the center, forward / right / back / left.
    fn compass() -> Vec<Vec2> {
        vec![Vec2::ZERO, Vec2::Y, Vec2::X, -Vec2::Y, -Vec2::X]
    }

    #[test]
    fn simple_directional_at_the_points_and_between() {
        let pts = compass();
        for (i, p) in pts.iter().enumerate() {
            let w = weights_simple_directional(&pts, *p);
            let mut want = vec![0.0; 5];
            want[i] = 1.0;
            assert!(close(&w, &want), "at child {i}: {w:?}");
        }
        // Halfway between forward and right, on the line between them: those two.
        let w = weights_simple_directional(&pts, Vec2::new(0.5, 0.5));
        assert!(close(&w, &[0.0, 0.5, 0.5, 0.0, 0.0]), "{w:?}");
        // Inside the triangle: the center takes the rest.
        let w = weights_simple_directional(&pts, Vec2::new(0.25, 0.25));
        assert!(close(&w, &[0.5, 0.25, 0.25, 0.0, 0.0]), "{w:?}");
        // Halfway to forward: half idle, half forward.
        let w = weights_simple_directional(&pts, Vec2::new(0.0, 0.5));
        assert!(close(&w, &[0.5, 0.5, 0.0, 0.0, 0.0]), "{w:?}");
        // Beyond the outer line: clamped to it.
        let w = weights_simple_directional(&pts, Vec2::new(2.0, 0.0));
        assert!(close(&w, &[0.0, 0.0, 1.0, 0.0, 0.0]), "{w:?}");
        // Back-left quadrant.
        let w = weights_simple_directional(&pts, Vec2::new(-0.3, -0.3));
        assert!(close(&w, &[0.4, 0.0, 0.0, 0.3, 0.3]), "{w:?}");
        // Without a center child the two directions share it all.
        let ring = vec![Vec2::Y, Vec2::X, -Vec2::Y, -Vec2::X];
        let w = weights_simple_directional(&ring, Vec2::new(0.1, 0.1));
        assert!(close(&w, &[0.5, 0.5, 0.0, 0.0]), "{w:?}");
        // Only forward and right: a point behind goes to the nearer one.
        let two = vec![Vec2::ZERO, Vec2::Y, Vec2::X];
        let w = weights_simple_directional(&two, Vec2::new(-0.1, -1.0));
        assert!(sums_to_one(&w), "{w:?}");
        assert_eq!(w[1], 0.0, "back is nearer to right than to forward: {w:?}");
    }

    #[test]
    fn freeform_cartesian_at_the_points_and_between() {
        let pts = vec![Vec2::ZERO, Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(1.0, 1.0)];
        for (i, p) in pts.iter().enumerate() {
            let mut want = vec![0.0; 4];
            want[i] = 1.0;
            assert!(close(&weights_freeform_cartesian(&pts, *p), &want), "at child {i}");
        }
        // The middle of the square: all four alike.
        let w = weights_freeform_cartesian(&pts, Vec2::new(0.5, 0.5));
        assert!(close(&w, &[0.25, 0.25, 0.25, 0.25]), "{w:?}");
        // Halfway along an edge: its two ends.
        let w = weights_freeform_cartesian(&pts, Vec2::new(0.5, 0.0));
        assert!(close(&w, &[0.5, 0.5, 0.0, 0.0]), "{w:?}");
        // Two children: a line, blended linearly like 1D.
        let w = weights_freeform_cartesian(&[Vec2::ZERO, Vec2::new(2.0, 0.0)], Vec2::new(0.5, 3.0));
        assert!(close(&w, &[0.75, 0.25]), "{w:?}");
        for p in [Vec2::new(0.2, 0.7), Vec2::new(-3.0, 4.0), Vec2::new(0.9, 0.1)] {
            assert!(sums_to_one(&weights_freeform_cartesian(&pts, p)));
        }
        assert_eq!(weights_freeform_cartesian(&[Vec2::X], Vec2::ZERO), vec![1.0]);
    }

    #[test]
    fn freeform_directional_at_the_points_and_between() {
        // Idle at the center, walk and run forward, walk right.
        let pts = vec![Vec2::ZERO, Vec2::new(0.0, 1.0), Vec2::new(0.0, 3.0), Vec2::new(1.0, 0.0)];
        for (i, p) in pts.iter().enumerate() {
            let mut want = vec![0.0; 4];
            want[i] = 1.0;
            assert!(close(&weights_freeform_directional(&pts, *p), &want), "at child {i}: {:?}", weights_freeform_directional(&pts, *p));
        }
        // Straight ahead between walk and run: only those two, more walk.
        let w = weights_freeform_directional(&pts, Vec2::new(0.0, 1.5));
        assert!(sums_to_one(&w), "{w:?}");
        assert!(w[0] < 1e-3 && w[3] < 1e-3, "{w:?}");
        assert!(w[1] > w[2] && w[2] > 0.0, "{w:?}");
        // Halfway to walk forward: idle and walk.
        let w = weights_freeform_directional(&pts, Vec2::new(0.0, 0.5));
        assert!(close(&w, &[0.5, 0.5, 0.0, 0.0]), "{w:?}");
        // Between forward and right at walking length: both walks share it.
        let w = weights_freeform_directional(&pts, Vec2::new(0.7071, 0.7071));
        assert!(sums_to_one(&w), "{w:?}");
        assert!((w[1] - w[3]).abs() < 0.05 && w[1] > 0.3, "{w:?}");
        for p in [Vec2::new(-0.4, 0.2), Vec2::new(5.0, -5.0), Vec2::new(0.01, 0.0)] {
            assert!(sums_to_one(&weights_freeform_directional(&pts, p)), "{p}");
        }
    }

    #[test]
    fn nested_trees_multiply_weights_and_time_scales() {
        let walk_run = BlendTree::simple_1d("Speed", &["m.glb#Walk", "m.glb#Run"]);
        let mut tree = BlendTree {
            kind: BlendTreeKind::Simple1D,
            parameter: "Lean".into(),
            children: vec![
                BlendChild { motion: BlendMotion::Clip("m.glb#Idle".into()), threshold: 0.0, ..default() },
                BlendChild { motion: BlendMotion::Tree(walk_run), threshold: 1.0, time_scale: 2.0, ..default() },
            ],
            ..default()
        };
        let leaves = tree.leaves();
        assert_eq!(leaves.iter().map(|l| l.clip).collect::<Vec<_>>(), ["m.glb#Idle", "m.glb#Walk", "m.glb#Run"]);
        assert_eq!(leaves.iter().map(|l| l.time_scale).collect::<Vec<_>>(), [1.0, 2.0, 2.0]);
        let value = |p: &str| match p {
            "Lean" => 0.5,
            "Speed" => 0.25,
            _ => 0.0,
        };
        let w = tree.leaf_weights(&value);
        assert!(close(&w, &[0.5, 0.375, 0.125]), "{w:?}");
        assert_eq!(tree.parameters(), ["Lean", "Speed"]);
        tree.rename_parameter("Speed", "MoveSpeed");
        assert_eq!(tree.at(&[1]).unwrap().parameter, "MoveSpeed");
        assert!(tree.at(&[0]).is_none(), "a clip has no tree");
        let kind = |p: &str| match p {
            "Lean" => Some("Float"),
            "Jump" => Some("Trigger"),
            _ => None,
        };
        let mut problems = Vec::new();
        tree.problems("State 'Move'", &kind, &mut problems);
        assert!(problems.iter().any(|p| p.contains("'MoveSpeed', which is not a parameter")), "{problems:?}");
    }

    #[test]
    fn thresholds_and_positions_are_computed() {
        let mut t = BlendTree::simple_1d("Speed", &["a", "b", "c"]);
        assert_eq!(t.children.iter().map(|c| c.threshold).collect::<Vec<_>>(), [0.0, 0.5, 1.0]);
        t.automate_thresholds(0.0, 4.0);
        assert_eq!(t.children.iter().map(|c| c.threshold).collect::<Vec<_>>(), [0.0, 2.0, 4.0]);
        let mut t = BlendTree::simple_1d("X", &["idle", "f", "r", "b", "l"]);
        t.kind = BlendTreeKind::SimpleDirectional2D;
        t.compute_positions(1.0, true);
        let pos: Vec<Vec2> = t.children.iter().map(|c| c.position).collect();
        assert_eq!(pos, compass());
    }

    #[test]
    fn ron_round_trip_with_defaults() {
        let text = r#"(kind: SimpleDirectional2D, parameter: "X", parameter_y: "Y", children: [
            (motion: Clip("m.glb#Idle")),
            (motion: Clip("m.glb#Walk"), position: (0.0, 1.0), time_scale: 1.5),
            (motion: Tree((parameter: "Speed", children: [(motion: Clip("a")), (motion: Clip("b"), threshold: 2.0)]))),
        ])"#;
        let t: BlendTree = ron::from_str(text).unwrap();
        assert_eq!(t.children[0].time_scale, 1.0);
        assert_eq!(t.children[1].position, Vec2::Y);
        assert_eq!(t.children[1].time_scale, 1.5);
        let BlendMotion::Tree(inner) = &t.children[2].motion else { panic!("a nested tree") };
        assert_eq!(inner.kind, BlendTreeKind::Simple1D);
        assert_eq!(inner.children[1].threshold, 2.0);
        let back: BlendTree = ron::from_str(&ron::ser::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
    }
}
