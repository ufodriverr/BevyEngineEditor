//! Splines (Unity's Splines package): a curve through knots, and the
//! components that use one.
//!
//! - [`Spline`]: the knots (position, in / out tangents, rotation) in the
//!   object's local space, and whether the curve is closed. Each knot has a
//!   [`TangentMode`]: Bezier (mirrored, continuous or broken tangents), Auto
//!   (smooth, Catmull-Rom-like, computed from the neighbours) or Linear.
//! - [`SplineAnimate`]: moves its object along a spline (Unity's Spline
//!   Animate): duration or speed, once / loop / ping-pong, aligned to the path.
//! - [`SplineInstantiate`]: copies of primitives, models or prefabs placed
//!   along the spline (Unity's Spline Instantiate). The copies are generated
//!   children marked [`EditorOnly`] (like particle meshes): never saved, made
//!   again whenever the spline or the settings change and when a scene loads.
//! - [`SplineExtrude`]: a tube or a road mesh along the spline (Unity's Spline
//!   Extrude), rebuilt when the spline or the settings change; the physics
//!   crate gives it a collider while playing when `collider` is on.
//!
//! The curve math is pure functions ([`Spline::position`], [`SplineLut`],
//! [`Spline::nearest`], [`placements`], [`extrude`]) with unit tests. A
//! [`SplineCache`] (the uniform-length lookup table) sits next to every
//! [`Spline`] and is rebuilt only when the spline changes.
//!
//! **t**: the `Spline` methods take the curve parameter `t` (0..1, every
//! segment the same share). [`SplineLut::t_at_distance`] turns a distance
//! along the curve into that `t`. Scripts, the API and [`SplineAnimate`]
//! use the fraction of the length (Unity's normalized t).

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::world_serialization::{WorldInstanceReady, WorldInstanceSpawner};

use crate::components::{EditorOnly, GltfModel, MaterialSpec, MeshAsset, MeshPrimitive, Prefab, ReflectLiveState, UsesCustomMaterial};
use crate::scene::SceneAppExt;

// ---------------------------------------------------------------------------
// The curve
// ---------------------------------------------------------------------------

/// How a knot's tangents are made (Unity's TangentMode).
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum TangentMode {
    /// Smooth, computed from the neighbouring knots (Unity's Auto Smooth).
    #[default]
    Auto,
    /// Straight lines to the neighbours (a corner); its tangents point a
    /// third of the way to them, so the speed along a line is even.
    Linear,
    /// Bezier: the in tangent is the out tangent reversed (same length).
    Mirrored,
    /// Bezier: the tangents point in opposite directions, each with its own length.
    Continuous,
    /// Bezier: free tangents (a sharp corner is possible).
    Broken,
}

impl TangentMode {
    /// Bezier modes use the stored tangents.
    pub fn is_bezier(self) -> bool {
        matches!(self, TangentMode::Mirrored | TangentMode::Continuous | TangentMode::Broken)
    }

    /// From a name (API): auto, linear, mirrored, continuous, broken / free / bezier.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "auto" | "smooth" | "auto_smooth" => TangentMode::Auto,
            "linear" => TangentMode::Linear,
            "mirrored" => TangentMode::Mirrored,
            "continuous" => TangentMode::Continuous,
            "broken" | "free" | "bezier" => TangentMode::Broken,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            TangentMode::Auto => "Auto",
            TangentMode::Linear => "Linear",
            TangentMode::Mirrored => "Mirrored",
            TangentMode::Continuous => "Continuous",
            TangentMode::Broken => "Broken",
        }
    }

    pub const ALL: [TangentMode; 5] =
        [TangentMode::Auto, TangentMode::Linear, TangentMode::Mirrored, TangentMode::Continuous, TangentMode::Broken];
}

/// Which tangent of a knot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TangentSide {
    In,
    Out,
}

/// One knot of a [`Spline`], in the spline object's local space.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct SplineKnot {
    pub position: Vec3,
    /// Toward the previous knot, relative to `position` (Bezier modes).
    pub tangent_in: Vec3,
    /// Toward the next knot, relative to `position` (Bezier modes).
    pub tangent_out: Vec3,
    /// The knot's rotation: its up (rotation * Y) tilts the path (roll).
    pub rotation: Quat,
    pub mode: TangentMode,
}

impl Default for SplineKnot {
    fn default() -> Self {
        Self { position: Vec3::ZERO, tangent_in: Vec3::ZERO, tangent_out: Vec3::ZERO, rotation: Quat::IDENTITY, mode: TangentMode::Auto }
    }
}

impl SplineKnot {
    /// An Auto knot at `position`.
    pub fn new(position: Vec3) -> Self {
        Self { position, ..default() }
    }

    pub fn with_mode(mut self, mode: TangentMode) -> Self {
        self.mode = mode;
        self
    }

    /// A Bezier knot with mirrored tangents (`out` toward the next knot).
    pub fn bezier(position: Vec3, out: Vec3) -> Self {
        Self { position, tangent_in: -out, tangent_out: out, rotation: Quat::IDENTITY, mode: TangentMode::Mirrored }
    }
}

/// A curve through knots (Unity's Spline in a Spline Container), in the
/// object's local space. Edit it in the Scene view (Inspector > Edit
/// Spline), over the API (`editor.spline_set`, `editor.spline_add_knot`)
/// or as plain data.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct Spline {
    pub knots: Vec<SplineKnot>,
    /// The last knot joins the first.
    pub closed: bool,
}

/// Unity's Catmull-Rom tension for Auto knots.
const AUTO_TENSION: f32 = 0.5;

/// The out tangent of an Auto knot at `cur` between `prev` and `next`
/// (Unity's GetAutoSmoothTangent: centripetal Catmull-Rom, 1/3 of the
/// segment for evenly spaced knots). The in tangent is its negation.
pub fn auto_tangent(prev: Vec3, cur: Vec3, next: Vec3) -> Vec3 {
    let d1 = cur.distance(prev);
    let d2 = next.distance(cur);
    let eps = 1e-6;
    if d1 < eps && d2 < eps {
        return Vec3::ZERO;
    }
    if d1 < eps {
        return (next - cur) / 3.0;
    }
    if d2 < eps {
        return (cur - prev) / 3.0;
    }
    let d1a = d1.powf(AUTO_TENSION);
    let d2a = d2.powf(AUTO_TENSION);
    let (d1_2a, d2_2a) = (d1a * d1a, d2a * d2a);
    (next * d1_2a - prev * d2_2a + cur * (d2_2a - d1_2a)) / (3.0 * d1a * (d1a + d2a))
}

/// A cubic Bezier's point at `u`.
pub fn bezier(p: &[Vec3; 4], u: f32) -> Vec3 {
    let v = 1.0 - u;
    p[0] * (v * v * v) + p[1] * (3.0 * v * v * u) + p[2] * (3.0 * v * u * u) + p[3] * (u * u * u)
}

/// A cubic Bezier's derivative at `u`.
pub fn bezier_derivative(p: &[Vec3; 4], u: f32) -> Vec3 {
    let v = 1.0 - u;
    (p[1] - p[0]) * (3.0 * v * v) + (p[2] - p[1]) * (6.0 * v * u) + (p[3] - p[2]) * (3.0 * u * u)
}

/// Split a cubic Bezier at `u` (de Casteljau): the part before and after.
pub fn bezier_split(p: &[Vec3; 4], u: f32) -> ([Vec3; 4], [Vec3; 4]) {
    let a = p[0].lerp(p[1], u);
    let b = p[1].lerp(p[2], u);
    let c = p[2].lerp(p[3], u);
    let d = a.lerp(b, u);
    let e = b.lerp(c, u);
    let f = d.lerp(e, u);
    ([p[0], a, d, f], [f, e, c, p[3]])
}

/// A direction at right angles to `dir`, as close to `up` as possible.
fn orthogonal_up(dir: Vec3, up: Vec3) -> Vec3 {
    let u = up - dir * up.dot(dir);
    if let Some(u) = u.try_normalize() {
        return u;
    }
    let alt = if dir.y.abs() < 0.99 { Vec3::Y } else { Vec3::Z };
    (alt - dir * alt.dot(dir)).try_normalize().unwrap_or(Vec3::Y)
}

impl Spline {
    pub fn new(knots: Vec<SplineKnot>, closed: bool) -> Self {
        Self { knots, closed }
    }

    /// Curve pieces between knots (a closed spline has one more).
    pub fn segment_count(&self) -> usize {
        let n = self.knots.len();
        if n < 2 {
            0
        } else if self.closed {
            n
        } else {
            n - 1
        }
    }

    fn prev_index(&self, i: usize) -> Option<usize> {
        let n = self.knots.len();
        if i > 0 {
            Some(i - 1)
        } else if self.closed && n > 1 {
            Some(n - 1)
        } else {
            None
        }
    }

    fn next_index(&self, i: usize) -> Option<usize> {
        let n = self.knots.len();
        if i + 1 < n {
            Some(i + 1)
        } else if self.closed && n > 1 {
            Some(0)
        } else {
            None
        }
    }

    /// The tangents the curve uses at knot `i` (in, out), after its mode:
    /// Auto ones come from the neighbours, Linear ones are zero.
    pub fn effective_tangents(&self, i: usize) -> (Vec3, Vec3) {
        let k = &self.knots[i];
        let cur = k.position;
        let prev = self.prev_index(i).map(|p| self.knots[p].position);
        let next = self.next_index(i).map(|n| self.knots[n].position);
        match k.mode {
            TangentMode::Linear => (prev.map_or(Vec3::ZERO, |p| (p - cur) / 3.0), next.map_or(Vec3::ZERO, |n| (n - cur) / 3.0)),
            TangentMode::Auto => {
                let out = match (prev, next) {
                    (Some(p), Some(n)) => auto_tangent(p, cur, n),
                    // An open end: mirror the one neighbour.
                    (None, Some(n)) => auto_tangent(cur * 2.0 - n, cur, n),
                    (Some(p), None) => auto_tangent(p, cur, cur * 2.0 - p),
                    (None, None) => Vec3::ZERO,
                };
                (-out, out)
            }
            TangentMode::Mirrored | TangentMode::Continuous | TangentMode::Broken => (k.tangent_in, k.tangent_out),
        }
    }

    /// The four Bezier points of segment `seg` (from knot `seg` to the next).
    pub fn segment_points(&self, seg: usize) -> [Vec3; 4] {
        let n = self.knots.len();
        let a = seg % n;
        let b = (seg + 1) % n;
        let (_, out) = self.effective_tangents(a);
        let (inn, _) = self.effective_tangents(b);
        let p0 = self.knots[a].position;
        let p3 = self.knots[b].position;
        [p0, p0 + out, p3 + inn, p3]
    }

    /// Segment and position in it (0..1) for the curve parameter `t` (0..1).
    pub fn locate(&self, t: f32) -> Option<(usize, f32)> {
        let n = self.segment_count();
        if n == 0 {
            return None;
        }
        let x = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 } * n as f32;
        let seg = (x.floor() as usize).min(n - 1);
        Some((seg, x - seg as f32))
    }

    /// The point at curve parameter `t` (0..1), local space.
    pub fn position(&self, t: f32) -> Vec3 {
        match self.locate(t) {
            Some((seg, u)) => bezier(&self.segment_points(seg), u),
            None => self.knots.first().map(|k| k.position).unwrap_or(Vec3::ZERO),
        }
    }

    /// The curve's derivative at `t` (per unit of the segment's own
    /// parameter; not normalized, Unity's EvaluateTangent).
    pub fn tangent(&self, t: f32) -> Vec3 {
        match self.locate(t) {
            Some((seg, u)) => bezier_derivative(&self.segment_points(seg), u),
            None => Vec3::ZERO,
        }
    }

    /// The unit direction of travel at `t` (where the derivative vanishes,
    /// e.g. at a Linear knot, from the points around it).
    pub fn direction(&self, t: f32) -> Vec3 {
        let Some((seg, u)) = self.locate(t) else { return Vec3::NEG_Z };
        let p = self.segment_points(seg);
        if let Some(d) = bezier_derivative(&p, u).try_normalize() {
            return d;
        }
        let (a, b) = ((u - 1e-3).max(0.0), (u + 1e-3).min(1.0));
        (bezier(&p, b) - bezier(&p, a)).try_normalize().or_else(|| (p[3] - p[0]).try_normalize()).unwrap_or(Vec3::NEG_Z)
    }

    /// The up direction at `t`: the knots' rotations blended, at right
    /// angles to the direction of travel.
    pub fn up(&self, t: f32) -> Vec3 {
        let dir = self.direction(t);
        let raw = match self.locate(t) {
            Some((seg, u)) => {
                let n = self.knots.len();
                let a = self.knots[seg % n].rotation;
                let b = self.knots[(seg + 1) % n].rotation;
                a.slerp(b, u) * Vec3::Y
            }
            None => self.knots.first().map(|k| k.rotation * Vec3::Y).unwrap_or(Vec3::Y),
        };
        orthogonal_up(dir, raw)
    }

    /// Point, unit direction and unit up at `t` (local space).
    pub fn frame(&self, t: f32) -> (Vec3, Vec3, Vec3) {
        let dir = self.direction(t);
        (self.position(t), dir, self.up(t))
    }

    /// The point nearest to `p` (local space), refined from the lookup table.
    pub fn nearest(&self, lut: &SplineLut, p: Vec3) -> Option<NearestPoint> {
        if self.knots.is_empty() || lut.points.is_empty() {
            return None;
        }
        if self.segment_count() == 0 {
            let q = self.knots[0].position;
            return Some(NearestPoint { t: 0.0, position: q, distance: q.distance(p) });
        }
        let (i, _) = lut
            .points
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.distance_squared(p).total_cmp(&b.1.distance_squared(p)))?;
        let last = lut.t.len() - 1;
        let (mut lo, mut hi) = (lut.t[i.saturating_sub(1)], lut.t[(i + 1).min(last)]);
        let f = |t: f32| self.position(t).distance_squared(p);
        // Golden-section search between the neighbouring samples.
        let g = 0.618_034_f32;
        let mut c = hi - (hi - lo) * g;
        let mut d = lo + (hi - lo) * g;
        for _ in 0..40 {
            if f(c) < f(d) {
                hi = d;
            } else {
                lo = c;
            }
            c = hi - (hi - lo) * g;
            d = lo + (hi - lo) * g;
        }
        let t = (lo + hi) * 0.5;
        let best = [t, lut.t[i]].into_iter().min_by(|a, b| f(*a).total_cmp(&f(*b))).unwrap_or(t);
        let q = self.position(best);
        Some(NearestPoint { t: best, position: q, distance: q.distance(p) })
    }

    // --- Editing (the Scene view tool, the Inspector and the API) ---------

    /// Write the tangents the curve uses at knot `i` into its fields (before
    /// it becomes a Bezier knot, so its shape stays).
    fn bake_tangents(&mut self, i: usize) {
        let (inn, out) = self.effective_tangents(i);
        let k = &mut self.knots[i];
        k.tangent_in = inn;
        k.tangent_out = out;
    }

    /// Change knot `i`'s mode, keeping the tangents sensible (Unity): from
    /// Auto or Linear to a Bezier mode the knot takes its Auto tangents;
    /// Mirrored / Continuous straighten the in tangent against the out one.
    pub fn set_mode(&mut self, i: usize, mode: TangentMode) {
        let Some(old) = self.knots.get(i).map(|k| k.mode) else { return };
        if old == mode {
            return;
        }
        if mode.is_bezier() && !old.is_bezier() {
            self.knots[i].mode = TangentMode::Auto;
            self.bake_tangents(i);
        }
        let k = &mut self.knots[i];
        k.mode = mode;
        match mode {
            TangentMode::Mirrored => k.tangent_in = -k.tangent_out,
            TangentMode::Continuous => {
                let len = k.tangent_in.length();
                k.tangent_in = match k.tangent_out.try_normalize() {
                    Some(d) => -d * len,
                    None => k.tangent_in,
                };
            }
            _ => {}
        }
    }

    /// Set one tangent of knot `i` (local, relative to the knot), keeping
    /// its mode's rule: Mirrored mirrors the other one, Continuous turns it
    /// to the opposite direction. An Auto or Linear knot becomes Continuous
    /// (Unity does the same when a tangent is dragged).
    pub fn set_tangent(&mut self, i: usize, side: TangentSide, value: Vec3) {
        let Some(mode) = self.knots.get(i).map(|k| k.mode) else { return };
        if !mode.is_bezier() {
            self.knots[i].mode = TangentMode::Auto;
            self.bake_tangents(i);
            self.knots[i].mode = TangentMode::Continuous;
        }
        let k = &mut self.knots[i];
        let (this, other) = match side {
            TangentSide::In => (&mut k.tangent_in, &mut k.tangent_out),
            TangentSide::Out => (&mut k.tangent_out, &mut k.tangent_in),
        };
        *this = value;
        match k.mode {
            TangentMode::Mirrored => *other = -value,
            TangentMode::Continuous => {
                let len = other.length();
                if let Some(d) = value.try_normalize() {
                    *other = -d * if len > 1e-6 { len } else { value.length() };
                }
            }
            _ => {}
        }
    }

    /// Add a knot at the end (Auto, the last knot's rotation).
    pub fn push_knot(&mut self, position: Vec3) -> usize {
        let rotation = self.knots.last().map(|k| k.rotation).unwrap_or(Quat::IDENTITY);
        self.knots.push(SplineKnot { position, rotation, ..default() });
        self.knots.len() - 1
    }

    /// Insert a knot on the curve at `t` without changing its shape where
    /// it can (Unity's insert on curve): between Bezier or Linear knots the
    /// segment is split exactly; next to an Auto knot the new knot is Auto.
    /// Returns the new knot's index.
    pub fn insert_on_curve(&mut self, t: f32) -> Option<usize> {
        let (seg, u) = self.locate(t)?;
        let n = self.knots.len();
        let (a, b) = (seg % n, (seg + 1) % n);
        let p = self.segment_points(seg);
        let rotation = self.knots[a].rotation.slerp(self.knots[b].rotation, u);
        let index = seg + 1;
        let (ma, mb) = (self.knots[a].mode, self.knots[b].mode);
        let knot = if ma == TangentMode::Linear && mb == TangentMode::Linear {
            SplineKnot { position: bezier(&p, u), rotation, mode: TangentMode::Linear, ..default() }
        } else if ma == TangentMode::Auto || mb == TangentMode::Auto {
            SplineKnot { position: bezier(&p, u), rotation, mode: TangentMode::Auto, ..default() }
        } else {
            let (left, right) = bezier_split(&p, u);
            for (k, side, value) in [(a, TangentSide::Out, left[1] - left[0]), (b, TangentSide::In, right[2] - right[3])] {
                match self.knots[k].mode {
                    TangentMode::Linear => {}
                    // Its two tangents get different lengths now.
                    TangentMode::Mirrored => {
                        self.knots[k].mode = TangentMode::Continuous;
                        self.set_tangent(k, side, value);
                    }
                    _ => self.set_tangent(k, side, value),
                }
            }
            let at = left[3];
            SplineKnot { position: at, tangent_in: left[2] - at, tangent_out: right[1] - at, rotation, mode: TangentMode::Continuous }
        };
        self.knots.insert(index, knot);
        Some(index)
    }

    /// Remove knot `i`.
    pub fn remove_knot(&mut self, i: usize) -> bool {
        if i < self.knots.len() {
            self.knots.remove(i);
            true
        } else {
            false
        }
    }

    /// The default curve of GameObject > Spline: three Auto knots, 4 m wide.
    pub fn default_curve() -> Self {
        Spline::new(
            vec![
                SplineKnot::new(Vec3::new(-2.0, 0.0, 0.0)),
                SplineKnot::new(Vec3::new(0.0, 0.0, -1.5)),
                SplineKnot::new(Vec3::new(2.0, 0.0, 0.0)),
            ],
            false,
        )
    }
}

/// [`Spline::nearest`]'s answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearestPoint {
    /// Curve parameter (0..1).
    pub t: f32,
    pub position: Vec3,
    pub distance: f32,
}

// ---------------------------------------------------------------------------
// Uniform length
// ---------------------------------------------------------------------------

/// Samples per curve segment in a [`SplineLut`].
pub const LUT_SAMPLES_PER_SEGMENT: usize = 32;

/// The curve sampled at even `t` steps with the length up to each sample:
/// turns a distance along the curve into `t` (uniform speed, even spacing).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SplineLut {
    /// Curve parameter of each sample (evenly spaced, 0..1).
    pub t: Vec<f32>,
    /// Length along the curve up to each sample.
    pub distance: Vec<f32>,
    /// Each sample's point (local space).
    pub points: Vec<Vec3>,
}

impl SplineLut {
    pub fn new(spline: &Spline) -> Self {
        let segs = spline.segment_count();
        if segs == 0 {
            let p = spline.position(0.0);
            return Self { t: vec![0.0], distance: vec![0.0], points: if spline.knots.is_empty() { Vec::new() } else { vec![p] } };
        }
        let count = segs * LUT_SAMPLES_PER_SEGMENT;
        let mut lut = Self { t: Vec::with_capacity(count + 1), distance: Vec::with_capacity(count + 1), points: Vec::with_capacity(count + 1) };
        let mut total = 0.0;
        for k in 0..=count {
            let t = k as f32 / count as f32;
            let p = spline.position(t);
            if let Some(prev) = lut.points.last() {
                total += p.distance(*prev);
            }
            lut.t.push(t);
            lut.distance.push(total);
            lut.points.push(p);
        }
        lut
    }

    /// The curve's length (local units).
    pub fn length(&self) -> f32 {
        self.distance.last().copied().unwrap_or(0.0)
    }

    /// The curve parameter `d` along the curve (clamped to 0..length).
    pub fn t_at_distance(&self, d: f32) -> f32 {
        let len = self.length();
        if len <= 0.0 || self.t.len() < 2 {
            return 0.0;
        }
        let d = if d.is_finite() { d.clamp(0.0, len) } else { 0.0 };
        let i = self.distance.partition_point(|x| *x < d);
        if i == 0 {
            return self.t[0];
        }
        if i >= self.t.len() {
            return 1.0;
        }
        let (d0, d1) = (self.distance[i - 1], self.distance[i]);
        let f = if d1 > d0 { (d - d0) / (d1 - d0) } else { 0.0 };
        self.t[i - 1] + (self.t[i] - self.t[i - 1]) * f
    }

    /// The length along the curve up to curve parameter `t`.
    pub fn distance_at_t(&self, t: f32) -> f32 {
        let n = self.t.len();
        if n < 2 {
            return 0.0;
        }
        let x = t.clamp(0.0, 1.0) * (n - 1) as f32;
        let i = (x.floor() as usize).min(n - 2);
        let f = x - i as f32;
        self.distance[i] + (self.distance[i + 1] - self.distance[i]) * f
    }

    /// The curve parameter at a fraction of the length (0 = start, 1 = end).
    pub fn t_at_fraction(&self, fraction: f32) -> f32 {
        self.t_at_distance(fraction * self.length())
    }
}

/// Runtime: the [`SplineLut`] of the [`Spline`] next to it, rebuilt when the
/// spline changes (not saved).
#[derive(Component, Clone, Debug, Default)]
pub struct SplineCache {
    pub lut: SplineLut,
}

/// The point at a fraction of the length (0..1) in world space, its unit
/// direction and up (`world` = the spline object's GlobalTransform).
pub fn world_frame(spline: &Spline, lut: &SplineLut, world: &GlobalTransform, fraction: f32) -> (Vec3, Vec3, Vec3) {
    let (p, dir, up) = spline.frame(lut.t_at_fraction(fraction));
    let a = world.affine();
    (
        a.transform_point3(p),
        a.transform_vector3(dir).try_normalize().unwrap_or(dir),
        a.transform_vector3(up).try_normalize().unwrap_or(up),
    )
}

/// The curve's length in world space (the samples moved into the world).
pub fn world_length(lut: &SplineLut, world: &GlobalTransform) -> f32 {
    let a = world.affine();
    lut.points.windows(2).map(|w| a.transform_point3(w[0]).distance(a.transform_point3(w[1]))).sum()
}

/// The point of the curve nearest to a world point, in world space; `t` is
/// the fraction of the length there.
pub fn world_nearest(spline: &Spline, lut: &SplineLut, world: &GlobalTransform, p: Vec3) -> Option<NearestPoint> {
    let a = world.affine();
    let local = a.inverse().transform_point3(p);
    let n = spline.nearest(lut, local)?;
    let at = a.transform_point3(n.position);
    let len = lut.length();
    let fraction = if len > 0.0 { lut.distance_at_t(n.t) / len } else { 0.0 };
    Some(NearestPoint { t: fraction, position: at, distance: at.distance(p) })
}

// ---------------------------------------------------------------------------
// Following the path
// ---------------------------------------------------------------------------

/// Which of the object's axes points along the path when it is aligned.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum ForwardAxis {
    /// -Z, Bevy's forward (cameras, lights, `look_at`).
    #[default]
    NegZ,
    /// +Z, the forward of glTF models and Unity.
    PosZ,
    PosX,
    NegX,
}

/// The rotation that points `axis` along `forward` with the object's Y toward `up`.
pub fn align_rotation(forward: Vec3, up: Vec3, axis: ForwardAxis) -> Quat {
    let look = Transform::IDENTITY.looking_to(forward, up).rotation;
    match axis {
        ForwardAxis::NegZ => look,
        ForwardAxis::PosZ => look * Quat::from_rotation_y(PI),
        ForwardAxis::PosX => look * Quat::from_rotation_y(FRAC_PI_2),
        ForwardAxis::NegX => look * Quat::from_rotation_y(-FRAC_PI_2),
    }
}

/// How [`SplineAnimate`] sets its pace.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum AnimateMethod {
    /// The whole path takes `duration` seconds.
    #[default]
    Duration,
    /// `speed` metres a second.
    Speed,
}

/// What [`SplineAnimate`] does at the end of the path.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum SplineLoop {
    /// Stop at the end.
    Once,
    /// Start again from the beginning (a closed spline goes round and round).
    #[default]
    Loop,
    /// Turn back at each end.
    PingPong,
}

/// How [`SplineAnimate`] turns its object.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum SplineAlign {
    /// Keep its rotation.
    None,
    /// Face along the path, upright (world up).
    Forward,
    /// Face along the path, tilted with the spline's up (banking).
    #[default]
    ForwardAndUp,
}

/// Moves its object along a spline while playing (Unity's Spline Animate).
/// Scripts control it: `spline_play()`, `spline_pause()`, `spline_seek(t)`,
/// `spline_progress()`. The Inspector previews it while editing.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct SplineAnimate {
    /// The object with the [`Spline`] (by name); empty = the nearest parent
    /// with one.
    #[reflect(@crate::AssetField::Object)]
    pub spline: String,
    pub method: AnimateMethod,
    /// Seconds for the whole path (method Duration).
    pub duration: f32,
    /// Metres a second (method Speed).
    pub speed: f32,
    pub loop_mode: SplineLoop,
    pub align: SplineAlign,
    /// The object's axis that points along the path.
    pub forward_axis: ForwardAxis,
    /// Where it starts: 0 = the start of the path, 0.5 = halfway.
    pub start_offset: f32,
    /// Start moving when Play starts (else a script calls `spline_play()`).
    pub play_on_start: bool,
}

impl Default for SplineAnimate {
    fn default() -> Self {
        Self {
            spline: String::new(),
            method: AnimateMethod::Duration,
            duration: 5.0,
            speed: 2.0,
            loop_mode: SplineLoop::Loop,
            align: SplineAlign::ForwardAndUp,
            forward_axis: ForwardAxis::NegZ,
            start_offset: 0.0,
            play_on_start: true,
        }
    }
}

impl SplineAnimate {
    /// Seconds for the whole path, for a path this long (world units).
    pub fn duration_for(&self, length: f32) -> f32 {
        match self.method {
            AnimateMethod::Duration => self.duration.max(0.0),
            AnimateMethod::Speed if self.speed > 0.0 => length / self.speed,
            AnimateMethod::Speed => 0.0,
        }
    }

    /// Where along the path (0..1) it is after `elapsed` seconds of a path
    /// that takes `duration`, and whether it has finished (Once).
    pub fn progress(&self, elapsed: f32, duration: f32) -> (f32, bool) {
        if duration <= 0.0 {
            return (self.start_offset.clamp(0.0, 1.0), self.loop_mode == SplineLoop::Once);
        }
        let x = elapsed / duration + self.start_offset;
        match self.loop_mode {
            SplineLoop::Once => (x.clamp(0.0, 1.0), x >= 1.0),
            SplineLoop::Loop => (x.rem_euclid(1.0), false),
            SplineLoop::PingPong => {
                let m = x.rem_euclid(2.0);
                (if m <= 1.0 { m } else { 2.0 - m }, false)
            }
        }
    }

    /// Seconds played that put it at `progress` (0..1) (a seek).
    pub fn elapsed_for(&self, progress: f32, duration: f32) -> f32 {
        (progress.clamp(0.0, 1.0) - self.start_offset) * duration
    }

    /// Its world position at `progress` along the spline, and its world
    /// rotation (None when it keeps its own).
    pub fn pose(&self, spline: &Spline, lut: &SplineLut, spline_world: &GlobalTransform, progress: f32) -> (Vec3, Option<Quat>) {
        let (p, dir, up) = world_frame(spline, lut, spline_world, progress);
        let rot = match self.align {
            SplineAlign::None => None,
            SplineAlign::Forward => Some(align_rotation(dir, Vec3::Y, self.forward_axis)),
            SplineAlign::ForwardAndUp => Some(align_rotation(dir, up, self.forward_axis)),
        };
        (p, rot)
    }
}

/// Runtime: a [`SplineAnimate`]'s play state (made when Play starts; not
/// saved). Shown in the Inspector while playing.
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, LiveState)]
pub struct SplineAnimateState {
    pub playing: bool,
    /// Seconds played since the start (or the last seek).
    pub elapsed: f32,
    /// Where along the path it is: 0 = start, 1 = end.
    pub progress: f32,
    /// The spline object it follows (found from `SplineAnimate::spline`).
    pub spline_entity: Option<Entity>,
}

/// What a script (or game code) asks a [`SplineAnimate`] to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SplineAnimateCommand {
    Play,
    Pause,
    /// Back to the start offset, playing.
    Restart,
    /// Jump to a point along the path (0..1); playing or paused stays.
    Seek(f32),
}

/// Sent by the scripting crate after the scripts ran (`spline_play()`...).
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct SplineAnimateRequest {
    pub entity: Entity,
    pub command: SplineAnimateCommand,
}

/// The spline object a [`SplineAnimate`] on `e` follows: the named object
/// with a [`Spline`], or (no name) the nearest parent with one.
fn resolve_spline(
    e: Entity,
    anim: &SplineAnimate,
    named: &Query<(Entity, &Name), (With<Spline>, Without<EditorOnly>)>,
    parents: &Query<&ChildOf>,
    has_spline: &Query<(), With<Spline>>,
) -> Option<Entity> {
    let wanted = anim.spline.trim();
    if wanted.is_empty() {
        return parents.iter_ancestors(e).find(|a| has_spline.contains(*a));
    }
    named.iter().find(|(o, n)| *o != e && n.as_str() == wanted).map(|(o, _)| o)
}

/// Play start (or a SplineAnimate added while playing): its play state.
fn init_spline_animates(mut commands: Commands, q: Query<(Entity, &SplineAnimate), Without<SplineAnimateState>>) {
    for (e, anim) in &q {
        commands.entity(e).insert(SplineAnimateState {
            playing: anim.play_on_start,
            elapsed: 0.0,
            progress: anim.start_offset.clamp(0.0, 1.0),
            spline_entity: None,
        });
    }
}

/// Scripts' requests (play, pause, restart, seek).
fn apply_spline_animate_requests(
    mut requests: MessageReader<SplineAnimateRequest>,
    mut q: Query<(&SplineAnimate, &mut SplineAnimateState)>,
    splines: Query<(&SplineCache, &GlobalTransform)>,
) {
    for r in requests.read() {
        let Ok((anim, mut state)) = q.get_mut(r.entity) else { continue };
        match r.command {
            SplineAnimateCommand::Play => state.playing = true,
            SplineAnimateCommand::Pause => state.playing = false,
            SplineAnimateCommand::Restart => {
                state.elapsed = 0.0;
                state.progress = anim.start_offset.clamp(0.0, 1.0);
                state.playing = true;
            }
            SplineAnimateCommand::Seek(p) => {
                let length = state.spline_entity.and_then(|s| splines.get(s).ok()).map(|(c, gt)| world_length(&c.lut, gt)).unwrap_or(0.0);
                let duration = anim.duration_for(length);
                state.elapsed = anim.elapsed_for(p, duration);
                state.progress = p.clamp(0.0, 1.0);
            }
        }
    }
}

/// Move every SplineAnimate (Play mode). A paused one stays where it is
/// put (by a seek too).
#[allow(clippy::type_complexity)]
fn run_spline_animates(
    time: Res<Time>,
    mut q: Query<(Entity, Ref<SplineAnimate>, &mut SplineAnimateState, &mut Transform, Option<&ChildOf>)>,
    splines: Query<(&Spline, &SplineCache, &GlobalTransform)>,
    named: Query<(Entity, &Name), (With<Spline>, Without<EditorOnly>)>,
    parents: Query<&ChildOf>,
    has_spline: Query<(), With<Spline>>,
    globals: Query<&GlobalTransform>,
) {
    let dt = time.delta_secs();
    for (e, anim, mut state, mut transform, child_of) in &mut q {
        // Found once, and again when the setting changes or the object went away.
        let stale = state.spline_entity.is_none_or(|s| !splines.contains(s));
        if stale || anim.is_changed() {
            let found = resolve_spline(e, &anim, &named, &parents, &has_spline);
            if state.spline_entity != found {
                state.spline_entity = found;
            }
        }
        let Some((spline, cache, spline_gt)) = state.spline_entity.and_then(|s| splines.get(s).ok()) else { continue };
        let duration = anim.duration_for(world_length(&cache.lut, spline_gt));
        if state.playing {
            state.elapsed += dt;
        }
        let (progress, finished) = anim.progress(state.elapsed, duration);
        state.progress = progress;
        if finished && state.playing {
            state.playing = false;
        }
        let (pos, rot) = anim.pose(spline, &cache.lut, spline_gt, progress);
        let own = globals.get(e).map(|g| g.compute_transform()).unwrap_or(*transform);
        let world_t = Transform { translation: pos, rotation: rot.unwrap_or(own.rotation), scale: own.scale };
        let local = match child_of.and_then(|c| globals.get(c.parent()).ok()) {
            Some(parent) => GlobalTransform::from(world_t).reparented_to(parent),
            None => world_t,
        };
        if *transform != local {
            *transform = local;
        }
    }
}

// ---------------------------------------------------------------------------
// Copies along the path
// ---------------------------------------------------------------------------

/// One thing [`SplineInstantiate`] places, and how often it is picked.
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct InstantiateItem {
    /// A primitive ("cube", "sphere", "cylinder"...), a model
    /// ("models/tree.glb") or a prefab ("prefabs/post.scn.ron").
    #[reflect(@crate::AssetField::ModelOrPrefab)]
    pub source: String,
    /// Relative chance of being picked (0 = never).
    pub weight: f32,
}

impl Default for InstantiateItem {
    fn default() -> Self {
        Self { source: "cube".into(), weight: 1.0 }
    }
}

/// How [`SplineInstantiate`] spaces its copies.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum InstantiateSpacing {
    /// One every `distance` metres along the path.
    #[default]
    Distance,
    /// `count` copies spread evenly.
    Count,
}

/// Copies placed along the [`Spline`] on the same object (Unity's Spline
/// Instantiate). The copies are generated children: not saved, not in the
/// Hierarchy, made again when the spline or these settings change and when
/// the scene loads (so a built game has them).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Spline)]
pub struct SplineInstantiate {
    /// What to place; picked at random by weight.
    pub items: Vec<InstantiateItem>,
    pub spacing: InstantiateSpacing,
    /// Metres between copies (spacing Distance).
    pub distance: f32,
    /// How many copies (spacing Count).
    pub count: u32,
    /// Random offset range: x to the right of the path, y up, z along it
    /// (the object's own axes when `align` is off).
    pub offset_min: Vec3,
    pub offset_max: Vec3,
    /// Random rotation range, degrees (after the alignment).
    pub rotation_min: Vec3,
    pub rotation_max: Vec3,
    /// Random scale range.
    pub scale_min: Vec3,
    pub scale_max: Vec3,
    /// One random number for all three axes of the scale.
    pub uniform_scale: bool,
    /// Turn the copies along the path.
    pub align: bool,
    /// The copies' axis that points along the path.
    pub forward_axis: ForwardAxis,
    /// The random numbers' seed: the same seed places the same way.
    pub seed: u32,
}

impl Default for SplineInstantiate {
    fn default() -> Self {
        Self {
            items: vec![InstantiateItem::default()],
            spacing: InstantiateSpacing::Distance,
            distance: 1.0,
            count: 10,
            offset_min: Vec3::ZERO,
            offset_max: Vec3::ZERO,
            rotation_min: Vec3::ZERO,
            rotation_max: Vec3::ZERO,
            scale_min: Vec3::ONE,
            scale_max: Vec3::ONE,
            uniform_scale: true,
            align: true,
            forward_axis: ForwardAxis::NegZ,
            seed: 1,
        }
    }
}

/// At most this many copies on one spline.
pub const MAX_COPIES: usize = 10_000;

/// One copy: which item, and where (the spline object's local space).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub item: usize,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

/// A small seeded random generator (SplitMix64): the same seed gives the
/// same numbers on every machine.
#[derive(Clone, Copy, Debug)]
pub struct SplineRng(u64);

impl SplineRng {
    pub fn new(seed: u32) -> Self {
        Self(seed as u64 ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 0..1.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next_f32()
    }

    fn range3(&mut self, a: Vec3, b: Vec3) -> Vec3 {
        Vec3::new(self.range(a.x, b.x), self.range(a.y, b.y), self.range(a.z, b.z))
    }
}

/// The distances along the path where copies go.
pub fn copy_distances(length: f32, closed: bool, s: &SplineInstantiate) -> Vec<f32> {
    if length.is_nan() || length <= 0.0 {
        return Vec::new();
    }
    match s.spacing {
        InstantiateSpacing::Distance => {
            let step = s.distance.max(0.01);
            let mut n = (length / step + 1e-4).floor() as usize;
            if !closed {
                n += 1; // both ends
            }
            (0..n.clamp(1, MAX_COPIES)).map(|i| (i as f32 * step).min(length)).collect()
        }
        InstantiateSpacing::Count => {
            let n = (s.count as usize).min(MAX_COPIES);
            match n {
                0 => Vec::new(),
                1 => vec![0.0],
                _ if closed => (0..n).map(|i| length * i as f32 / n as f32).collect(),
                _ => (0..n).map(|i| length * i as f32 / (n - 1) as f32).collect(),
            }
        }
    }
}

/// Where [`SplineInstantiate`] puts its copies (spline-local space). The
/// random values come from `seed`, so the same settings place the same way.
pub fn placements(spline: &Spline, lut: &SplineLut, s: &SplineInstantiate) -> Vec<Placement> {
    let total: f32 = s.items.iter().map(|i| i.weight.max(0.0)).sum();
    if spline.segment_count() == 0 || total.is_nan() || total <= 0.0 {
        return Vec::new();
    }
    let mut rng = SplineRng::new(s.seed);
    copy_distances(lut.length(), spline.closed, s)
        .into_iter()
        .map(|d| {
            // Always the same draws per copy, so changing one range doesn't reshuffle the rest.
            let pick = rng.next_f32() * total;
            let offset = rng.range3(s.offset_min, s.offset_max);
            let euler = rng.range3(s.rotation_min, s.rotation_max);
            let scale = if s.uniform_scale {
                let r = rng.next_f32();
                rng.next_f32();
                rng.next_f32();
                s.scale_min + (s.scale_max - s.scale_min) * r
            } else {
                rng.range3(s.scale_min, s.scale_max)
            };
            let mut acc = 0.0;
            let mut item = s.items.len() - 1;
            for (i, it) in s.items.iter().enumerate() {
                acc += it.weight.max(0.0);
                if pick < acc && it.weight > 0.0 {
                    item = i;
                    break;
                }
            }
            let (p, dir, up) = spline.frame(lut.t_at_distance(d));
            let base = if s.align { align_rotation(dir, up, s.forward_axis) } else { Quat::IDENTITY };
            // Offsets: x right, y up, z along the path (in the path's frame).
            let along = if s.align { dir.cross(up).normalize_or_zero() * offset.x + up * offset.y + dir * offset.z } else { offset };
            let random = Quat::from_euler(EulerRot::YXZ, euler.y.to_radians(), euler.x.to_radians(), euler.z.to_radians());
            Placement { item, translation: p + along, rotation: base * random, scale }
        })
        .collect()
}

/// Marks a copy made by [`SplineInstantiate`] (an [`EditorOnly`] child of the spline object).
#[derive(Component, Clone, Copy, Debug)]
pub struct SplineCopy {
    pub owner: Entity,
}

/// Runtime: the copies a [`SplineInstantiate`] made, so a change that keeps
/// the same items in the same order only moves them.
#[derive(Component, Clone, Debug, Default)]
pub struct SplineCopies {
    sources: Vec<String>,
    copies: Vec<(Entity, usize)>,
}

impl SplineCopies {
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.copies.iter().map(|(e, _)| *e)
    }
}

/// Make or move the copies whose spline or settings changed.
#[allow(clippy::type_complexity)]
fn rebuild_spline_instances(
    mut commands: Commands,
    changed: Query<
        (Entity, &Spline, &SplineInstantiate, Option<&SplineCopies>),
        Or<(Changed<Spline>, Changed<SplineInstantiate>)>,
    >,
    mut transforms: Query<&mut Transform, With<SplineCopy>>,
    mut removed: RemovedComponents<SplineInstantiate>,
    still_has: Query<(), With<SplineInstantiate>>,
    made: Query<&SplineCopies>,
) {
    for (owner, spline, settings, existing) in &changed {
        let lut = SplineLut::new(spline);
        let placed = placements(spline, &lut, settings);
        let sources: Vec<String> = settings.items.iter().map(|i| i.source.trim().to_string()).collect();
        let same_items = existing.is_some_and(|c| {
            c.sources == sources && c.copies.len() == placed.len() && c.copies.iter().zip(&placed).all(|((_, i), p)| *i == p.item)
        });
        if same_items && let Some(c) = existing {
            for ((e, _), p) in c.copies.iter().zip(&placed) {
                if let Ok(mut t) = transforms.get_mut(*e) {
                    *t = Transform { translation: p.translation, rotation: p.rotation, scale: p.scale };
                }
            }
            continue;
        }
        if let Some(c) = existing {
            for (e, _) in &c.copies {
                commands.entity(*e).try_despawn();
            }
        }
        let mut copies = Vec::with_capacity(placed.len());
        for p in &placed {
            let source = &sources[p.item];
            let mut ec = commands.spawn((
                Name::new(format!("{source} (spline copy)")),
                EditorOnly,
                SplineCopy { owner },
                Transform { translation: p.translation, rotation: p.rotation, scale: p.scale },
                Visibility::default(),
                ChildOf(owner),
            ));
            let lower = source.to_ascii_lowercase();
            if lower.ends_with(".scn.ron") || lower.ends_with(".scn") {
                ec.insert(Prefab { path: source.clone() });
            } else if crate::asset_field::file_kind(source) == crate::asset_field::FileKind::Model {
                ec.insert(GltfModel { path: source.clone(), scene: 0 });
            } else if let Some(prim) = MeshPrimitive::from_name(source) {
                ec.insert((prim, MaterialSpec::default()));
            } else if !source.is_empty() {
                warn!("SplineInstantiate on {owner}: '{source}' is no primitive, model or prefab");
            }
            copies.push((ec.id(), p.item));
        }
        commands.entity(owner).insert(SplineCopies { sources, copies });
    }
    for owner in removed.read() {
        if still_has.contains(owner) {
            continue;
        }
        if let Ok(c) = made.get(owner) {
            for e in c.entities() {
                commands.entity(e).try_despawn();
            }
            commands.entity(owner).remove::<SplineCopies>();
        }
    }
}

/// A copy that is a model or a prefab spawned its parts: they are generated
/// too (else they would be saved as objects of their own).
fn hide_copy_parts(
    ev: On<WorldInstanceReady>,
    copies: Query<(), With<SplineCopy>>,
    spawner: Res<WorldInstanceSpawner>,
    mut commands: Commands,
) {
    if !copies.contains(ev.entity) {
        return;
    }
    for e in spawner.iter_instance_entities(ev.instance_id) {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_insert(EditorOnly);
        }
    }
}

// ---------------------------------------------------------------------------
// A mesh along the path
// ---------------------------------------------------------------------------

/// The cross-section [`SplineExtrude`] sweeps along the path.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum ExtrudeShape {
    /// A round tube (pipes, cables, rails).
    Tube { radius: f32, sides: u32 },
    /// A flat road or ribbon: its top on the path, `thickness` below it
    /// (0 = a single flat strip).
    Road { width: f32, thickness: f32 },
}

impl Default for ExtrudeShape {
    fn default() -> Self {
        ExtrudeShape::Tube { radius: 0.25, sides: 12 }
    }
}

/// A mesh along the [`Spline`] on the same object (Unity's Spline Extrude),
/// drawn with the object's material. Rebuilt only when the spline or these
/// settings change.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Spline)]
pub struct SplineExtrude {
    pub shape: ExtrudeShape,
    /// Rings per metre along the path (more = smoother curves).
    pub segments_per_meter: f32,
    /// Texture repeats per metre along the path (UV v).
    pub uv_tiling: f32,
    /// Close the two ends of an open spline.
    pub caps: bool,
    /// A static collider from the mesh while playing (Unity's Mesh Collider).
    pub collider: bool,
}

impl Default for SplineExtrude {
    fn default() -> Self {
        Self { shape: ExtrudeShape::default(), segments_per_meter: 4.0, uv_tiling: 1.0, caps: true, collider: false }
    }
}

/// Mesh data from [`extrude`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtrudedMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl ExtrudedMesh {
    pub fn to_mesh(self) -> Mesh {
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs)
            .with_inserted_indices(Indices::U32(self.indices))
    }
}

/// A cross-section: its vertices (position, normal, u) in the path's
/// right / up plane, the pairs swept into strips, and the outline of the
/// end caps (clockwise seen from behind, so (o0, ok, ok+1) faces forward).
struct Profile {
    verts: Vec<(Vec2, Vec2, f32)>,
    strips: Vec<(u32, u32)>,
    outline: Vec<Vec2>,
}

/// The most sides a tube gets.
pub const MAX_TUBE_SIDES: u32 = 256;

fn profile(shape: ExtrudeShape) -> Profile {
    match shape {
        ExtrudeShape::Tube { radius, sides } => {
            let sides = sides.clamp(3, MAX_TUBE_SIDES);
            let r = radius.abs();
            // Angles go clockwise (seen from behind) so the faces point out.
            let dir = |j: u32| {
                let a = -TAU * j as f32 / sides as f32;
                Vec2::new(a.cos(), a.sin())
            };
            Profile {
                verts: (0..=sides).map(|j| (dir(j) * r, dir(j), j as f32 / sides as f32)).collect(),
                strips: (0..sides).map(|j| (j, j + 1)).collect(),
                outline: (0..sides).map(|j| dir(j) * r).collect(),
            }
        }
        ExtrudeShape::Road { width, thickness } => {
            let w = width.abs() / 2.0;
            let h = thickness.max(0.0);
            if h <= 0.0 {
                return Profile {
                    verts: vec![(Vec2::new(-w, 0.0), Vec2::Y, 0.0), (Vec2::new(w, 0.0), Vec2::Y, 1.0)],
                    strips: vec![(0, 1)],
                    outline: Vec::new(),
                };
            }
            let (tl, tr, br, bl) = (Vec2::new(-w, 0.0), Vec2::new(w, 0.0), Vec2::new(w, -h), Vec2::new(-w, -h));
            let faces = [(tl, tr, Vec2::Y), (tr, br, Vec2::X), (br, bl, Vec2::NEG_Y), (bl, tl, Vec2::NEG_X)];
            let mut verts = Vec::new();
            let mut strips = Vec::new();
            for (a, b, n) in faces {
                let i = verts.len() as u32;
                verts.push((a, n, 0.0));
                verts.push((b, n, 1.0));
                strips.push((i, i + 1));
            }
            Profile { verts, strips, outline: vec![tl, tr, br, bl] }
        }
    }
}

/// The most rings an extruded mesh gets.
pub const MAX_EXTRUDE_RINGS: usize = 20_000;

/// Sweep the settings' cross-section along the curve (spline-local space).
/// Rings are spaced evenly along the length; UV u goes around the
/// cross-section (0..1), v along the path (metres x `uv_tiling`).
pub fn extrude(spline: &Spline, lut: &SplineLut, s: &SplineExtrude) -> ExtrudedMesh {
    let mut m = ExtrudedMesh::default();
    let length = lut.length();
    if spline.segment_count() == 0 || length.is_nan() || length <= 1e-5 {
        return m;
    }
    let prof = profile(s.shape);
    // (A hair under: a 10 m line measures 10.000001.)
    let segs = ((length * s.segments_per_meter.max(0.01) - 1e-3).ceil().max(1.0) as usize).min(MAX_EXTRUDE_RINGS - 1);
    let ring_len = prof.verts.len() as u32;
    let mut first_frame = None;
    let mut last_frame = None;
    for i in 0..=segs {
        let d = length * i as f32 / segs as f32;
        let (p, fwd, up) = spline.frame(lut.t_at_distance(d));
        let right = fwd.cross(up).normalize_or_zero();
        let up = right.cross(fwd).normalize_or_zero();
        for (pos, n, u) in &prof.verts {
            m.positions.push((p + right * pos.x + up * pos.y).to_array());
            m.normals.push((right * n.x + up * n.y).normalize_or_zero().to_array());
            m.uvs.push([*u, d * s.uv_tiling]);
        }
        if i > 0 {
            let (a, b) = ((i as u32 - 1) * ring_len, i as u32 * ring_len);
            for (j0, j1) in &prof.strips {
                let (a0, a1, b0, b1) = (a + j0, a + j1, b + j0, b + j1);
                m.indices.extend_from_slice(&[a0, a1, b1, a0, b1, b0]);
            }
        }
        if i == 0 {
            first_frame = Some((p, fwd, right, up));
        }
        last_frame = Some((p, fwd, right, up));
    }
    let n = prof.outline.len();
    if s.caps && !spline.closed && n >= 3 {
        for (frame, forward) in [(first_frame, false), (last_frame, true)] {
            let Some((p, fwd, right, up)) = frame else { continue };
            let base = m.positions.len() as u32;
            let normal = if forward { fwd } else { -fwd };
            for o in &prof.outline {
                m.positions.push((p + right * o.x + up * o.y).to_array());
                m.normals.push(normal.to_array());
                // Planar UVs: the cross-section's own coordinates.
                m.uvs.push([o.x, o.y]);
            }
            for k in 1..(n as u32 - 1) {
                if forward {
                    m.indices.extend_from_slice(&[base, base + k, base + k + 1]);
                } else {
                    m.indices.extend_from_slice(&[base, base + k + 1, base + k]);
                }
            }
        }
    }
    m
}

/// Runtime: the mesh on this object is the [`SplineExtrude`]'s.
#[derive(Component, Clone, Copy, Debug)]
pub struct SplineExtrudeMesh;

/// Rebuild the meshes whose spline or settings changed.
#[allow(clippy::type_complexity)]
fn rebuild_spline_extrudes(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    changed: Query<
        (Entity, &Spline, &SplineExtrude, Has<MaterialSpec>, Has<UsesCustomMaterial>, Has<crate::SharedMaterial>),
        Or<(Changed<Spline>, Changed<SplineExtrude>)>,
    >,
    mut removed: RemovedComponents<SplineExtrude>,
    still_has: Query<(), With<SplineExtrude>>,
    own_mesh: Query<(), (With<SplineExtrudeMesh>, Without<MeshPrimitive>, Without<MeshAsset>)>,
) {
    for (e, spline, settings, has_material, custom, shared) in &changed {
        let lut = SplineLut::new(spline);
        let data = extrude(spline, &lut, settings);
        let mut ec = commands.entity(e);
        if data.indices.is_empty() {
            ec.remove::<(Mesh3d, SplineExtrudeMesh)>();
            continue;
        }
        ec.insert((Mesh3d(meshes.add(data.to_mesh())), SplineExtrudeMesh));
        if !(has_material || custom || shared) {
            ec.insert(MaterialSpec::default());
        }
    }
    for e in removed.read() {
        if still_has.contains(e) {
            continue;
        }
        if own_mesh.contains(e)
            && let Ok(mut ec) = commands.get_entity(e)
        {
            ec.remove::<(Mesh3d, SplineExtrudeMesh)>();
        }
    }
}

// ---------------------------------------------------------------------------
// Cache and plugin
// ---------------------------------------------------------------------------

/// A spline changed: its lookup table again.
fn update_spline_caches(
    mut commands: Commands,
    changed: Query<(Entity, &Spline), Changed<Spline>>,
    mut removed: RemovedComponents<Spline>,
    still_has: Query<(), With<Spline>>,
) {
    for (e, spline) in &changed {
        commands.entity(e).insert(SplineCache { lut: SplineLut::new(spline) });
    }
    for e in removed.read() {
        if !still_has.contains(e)
            && let Ok(mut ec) = commands.get_entity(e)
        {
            ec.remove::<SplineCache>();
        }
    }
}

/// Register the spline components and systems (from [`crate::RuntimePlugin`]).
pub fn build(app: &mut App) {
    app.register_type::<SplineKnot>()
        .register_type::<TangentMode>()
        .register_type::<ForwardAxis>()
        .register_type::<AnimateMethod>()
        .register_type::<SplineLoop>()
        .register_type::<SplineAlign>()
        .register_type::<InstantiateItem>()
        .register_type::<InstantiateSpacing>()
        .register_type::<ExtrudeShape>()
        .register_type::<SplineAnimateState>()
        .register_scene_component::<Spline>("Spline")
        .register_scene_component::<SplineAnimate>("Spline")
        .register_scene_component::<SplineInstantiate>("Spline")
        .register_scene_component::<SplineExtrude>("Spline")
        .add_message::<SplineAnimateRequest>()
        .add_observer(hide_copy_parts)
        .add_systems(
            PostUpdate,
            (update_spline_caches, rebuild_spline_extrudes, rebuild_spline_instances)
                .chain()
                .before(crate::RuntimeSystems::Sync),
        )
        .add_systems(
            Update,
            (init_spline_animates, apply_spline_animate_requests, run_spline_animates)
                .chain()
                .in_set(crate::RuntimeSystems::Behaviours),
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3, eps: f32) -> bool {
        a.distance(b) <= eps
    }

    fn line(closed: bool) -> Spline {
        Spline::new(
            vec![
                SplineKnot::new(Vec3::ZERO).with_mode(TangentMode::Linear),
                SplineKnot::new(Vec3::new(10.0, 0.0, 0.0)).with_mode(TangentMode::Linear),
            ],
            closed,
        )
    }

    #[test]
    fn a_bezier_segment_goes_through_its_ends_and_follows_its_tangents() {
        let s = Spline::new(
            vec![SplineKnot::bezier(Vec3::ZERO, Vec3::new(0.0, 0.0, -2.0)), SplineKnot::bezier(Vec3::new(6.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 2.0))],
            false,
        );
        assert!(close(s.position(0.0), Vec3::ZERO, 1e-5));
        assert!(close(s.position(1.0), Vec3::new(6.0, 0.0, 0.0), 1e-5));
        // Control points (0,0,0) (0,0,-2) (6,0,-2) (6,0,0): halfway is (3, 0, -1.5).
        assert!(close(s.position(0.5), Vec3::new(3.0, 0.0, -1.5), 1e-5));
        assert!(close(s.direction(0.0), Vec3::NEG_Z, 1e-5));
        assert!(close(s.direction(1.0), Vec3::Z, 1e-5));
        assert!(close(s.tangent(0.0), Vec3::new(0.0, 0.0, -6.0), 1e-4), "derivative = 3 x the tangent");
    }

    #[test]
    fn linear_knots_make_straight_lines() {
        let s = line(false);
        assert!(close(s.position(0.25), Vec3::new(2.5, 0.0, 0.0), 1e-4));
        assert!(close(s.direction(0.0), Vec3::X, 1e-5), "no derivative at a linear end: from the points");
        let lut = SplineLut::new(&s);
        assert!((lut.length() - 10.0).abs() < 1e-3);
    }

    #[test]
    fn auto_knots_are_smooth_and_pass_through_every_knot() {
        let s = Spline::default_curve();
        for (i, k) in s.knots.iter().enumerate() {
            assert!(close(s.position(i as f32 / 2.0), k.position, 1e-5));
        }
        // Smooth at the middle knot: the tangents on both sides line up.
        let (inn, out) = s.effective_tangents(1);
        assert!(close(inn, -out, 1e-6));
        // Evenly spaced collinear knots: a third of the segment.
        assert!(close(auto_tangent(Vec3::ZERO, Vec3::X, Vec3::X * 2.0), Vec3::X / 3.0, 1e-6));
        // The middle of a symmetric curve: tangent along X.
        assert!(close(s.direction(0.5), Vec3::X, 1e-4));
        // An open end mirrors its neighbour.
        let (_, out0) = s.effective_tangents(0);
        assert!(close(out0, (s.knots[1].position - s.knots[0].position) / 3.0, 1e-5));
    }

    #[test]
    fn a_closed_spline_joins_its_last_knot_to_the_first() {
        let square = Spline::new(
            [Vec3::ZERO, Vec3::X, Vec3::new(1.0, 0.0, 1.0), Vec3::Z]
                .into_iter()
                .map(|p| SplineKnot::new(p).with_mode(TangentMode::Linear))
                .collect(),
            true,
        );
        assert_eq!(square.segment_count(), 4);
        assert!(close(square.position(1.0), Vec3::ZERO, 1e-5), "the end is the start");
        assert!(close(square.position(0.875), Vec3::new(0.0, 0.0, 0.5), 1e-5));
        let lut = SplineLut::new(&square);
        assert!((lut.length() - 4.0).abs() < 1e-3);
        // Auto knots on a closed loop are smooth at the seam too.
        let mut round = square.clone();
        round.knots.iter_mut().for_each(|k| k.mode = TangentMode::Auto);
        let (inn, out) = round.effective_tangents(0);
        assert!(close(inn, -out, 1e-6) && out.length() > 0.1);
        assert!(close(round.direction(0.0), round.direction(1.0), 1e-4));
        assert_eq!(line(true).segment_count(), 2);
    }

    #[test]
    fn uniform_t_spaces_points_evenly_along_the_length() {
        // A curve whose knots crowd at one end: the raw parameter runs unevenly.
        let s = Spline::new(
            vec![SplineKnot::new(Vec3::ZERO), SplineKnot::new(Vec3::new(1.0, 0.0, 0.0)), SplineKnot::new(Vec3::new(10.0, 0.0, 0.0))]
                .into_iter()
                .map(|k| k.with_mode(TangentMode::Linear))
                .collect(),
            false,
        );
        let lut = SplineLut::new(&s);
        assert!((lut.length() - 10.0).abs() < 1e-3);
        for d in [0.0, 0.5, 1.0, 2.5, 5.0, 9.9, 10.0] {
            let p = s.position(lut.t_at_distance(d));
            assert!((p.x - d).abs() < 1e-3, "{d}: {p}");
            assert!((lut.distance_at_t(lut.t_at_distance(d)) - d).abs() < 1e-3);
        }
        assert_eq!(lut.t_at_distance(-5.0), 0.0);
        assert_eq!(lut.t_at_distance(50.0), 1.0);
        assert!((s.position(lut.t_at_fraction(0.5)).x - 5.0).abs() < 1e-3);
    }

    #[test]
    fn the_nearest_point_on_the_curve() {
        let s = line(false);
        let lut = SplineLut::new(&s);
        let n = s.nearest(&lut, Vec3::new(3.3, 2.0, 0.0)).unwrap();
        assert!(close(n.position, Vec3::new(3.3, 0.0, 0.0), 1e-3), "{n:?}");
        assert!((n.distance - 2.0).abs() < 1e-3);
        let end = s.nearest(&lut, Vec3::new(20.0, 0.0, 0.0)).unwrap();
        assert!(close(end.position, Vec3::new(10.0, 0.0, 0.0), 1e-4) && (end.t - 1.0).abs() < 1e-4);
        // A curve: the answer lies on it and beats every sample.
        let c = Spline::default_curve();
        let lut = SplineLut::new(&c);
        let p = Vec3::new(0.7, 1.0, -2.0);
        let n = c.nearest(&lut, p).unwrap();
        assert!(close(c.position(n.t), n.position, 1e-5));
        assert!(lut.points.iter().all(|q| q.distance(p) >= n.distance - 1e-4));
        // In world space the answer's t is the fraction of the length.
        let world = GlobalTransform::from(Transform::from_xyz(0.0, 5.0, 0.0));
        let w = world_nearest(&s, &SplineLut::new(&s), &world, Vec3::new(7.5, 6.0, 0.0)).unwrap();
        assert!(close(w.position, Vec3::new(7.5, 5.0, 0.0), 1e-3) && (w.t - 0.75).abs() < 1e-3, "{w:?}");
    }

    #[test]
    fn editing_keeps_each_modes_rule() {
        let mut s = Spline::default_curve();
        s.set_tangent(1, TangentSide::Out, Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(s.knots[1].mode, TangentMode::Continuous, "dragging an Auto tangent makes it Continuous");
        assert!(close(s.knots[1].tangent_in.normalize(), Vec3::NEG_X, 1e-5));
        s.set_mode(1, TangentMode::Mirrored);
        assert!(close(s.knots[1].tangent_in, Vec3::new(-2.0, 0.0, 0.0), 1e-5));
        s.set_mode(1, TangentMode::Broken);
        s.set_tangent(1, TangentSide::In, Vec3::Y);
        assert!(close(s.knots[1].tangent_out, Vec3::new(2.0, 0.0, 0.0), 1e-6), "broken tangents are free");
        // Linear to Bezier: the knot takes its Auto tangents.
        let mut l = line(false);
        l.set_mode(0, TangentMode::Mirrored);
        assert!(close(l.knots[0].tangent_out, Vec3::new(10.0 / 3.0, 0.0, 0.0), 1e-4));
        let i = l.push_knot(Vec3::new(10.0, 0.0, 5.0));
        assert_eq!((i, l.knots.len()), (2, 3));
        assert!(l.remove_knot(2) && !l.remove_knot(7));
    }

    #[test]
    fn inserting_on_a_bezier_curve_keeps_its_shape() {
        let mut s = Spline::new(
            vec![SplineKnot::bezier(Vec3::ZERO, Vec3::new(0.0, 0.0, -2.0)), SplineKnot::bezier(Vec3::new(6.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 2.0))],
            false,
        );
        let before: Vec<Vec3> = (0..=20).map(|i| s.position(i as f32 / 20.0)).collect();
        let at = s.position(0.3);
        let i = s.insert_on_curve(0.3).unwrap();
        assert_eq!((i, s.knots.len()), (1, 3));
        assert!(close(s.knots[1].position, at, 1e-5));
        let lut = SplineLut::new(&s);
        for p in before {
            assert!(s.nearest(&lut, p).unwrap().distance < 1e-3, "{p} is still on the curve");
        }
        // Between Auto knots the new one is Auto.
        let mut a = Spline::default_curve();
        let i = a.insert_on_curve(0.25).unwrap();
        assert_eq!((i, a.knots[i].mode), (1, TangentMode::Auto));
    }

    #[test]
    fn the_up_vector_follows_the_knot_rotation() {
        let mut s = line(false);
        assert!(close(s.up(0.5), Vec3::Y, 1e-5));
        s.knots[0].rotation = Quat::from_rotation_x(FRAC_PI_2);
        s.knots[1].rotation = Quat::from_rotation_x(FRAC_PI_2);
        assert!(close(s.up(0.5), Vec3::Z, 1e-5));
        // Always at right angles to the path.
        let c = Spline::default_curve();
        for i in 0..=10 {
            let (_, d, u) = c.frame(i as f32 / 10.0);
            assert!(d.dot(u).abs() < 1e-4);
        }
    }

    #[test]
    fn align_points_the_chosen_axis_along_the_path() {
        for axis in [ForwardAxis::NegZ, ForwardAxis::PosZ, ForwardAxis::PosX, ForwardAxis::NegX] {
            let q = align_rotation(Vec3::X, Vec3::Y, axis);
            let local = match axis {
                ForwardAxis::NegZ => Vec3::NEG_Z,
                ForwardAxis::PosZ => Vec3::Z,
                ForwardAxis::PosX => Vec3::X,
                ForwardAxis::NegX => Vec3::NEG_X,
            };
            assert!(close(q * local, Vec3::X, 1e-5), "{axis:?}");
            assert!(close(q * Vec3::Y, Vec3::Y, 1e-5));
        }
    }

    #[test]
    fn spline_animate_progress_loops_and_ping_pongs() {
        let mut a = SplineAnimate { loop_mode: SplineLoop::Once, ..default() };
        assert_eq!(a.progress(2.5, 5.0), (0.5, false));
        assert_eq!(a.progress(6.0, 5.0), (1.0, true));
        a.loop_mode = SplineLoop::Loop;
        assert!((a.progress(6.0, 5.0).0 - 0.2).abs() < 1e-5);
        a.loop_mode = SplineLoop::PingPong;
        assert!((a.progress(6.0, 5.0).0 - 0.8).abs() < 1e-5);
        a.start_offset = 0.5;
        a.loop_mode = SplineLoop::Loop;
        assert!((a.progress(0.0, 5.0).0 - 0.5).abs() < 1e-6);
        assert!((a.progress(a.elapsed_for(0.9, 5.0), 5.0).0 - 0.9).abs() < 1e-5, "a seek lands where asked");
        a.method = AnimateMethod::Speed;
        a.speed = 2.0;
        assert_eq!(a.duration_for(10.0), 5.0);
        // The pose: on the path, facing along it.
        let s = line(false);
        let lut = SplineLut::new(&s);
        let (p, r) = a.pose(&s, &lut, &GlobalTransform::IDENTITY, 0.3);
        assert!(close(p, Vec3::new(3.0, 0.0, 0.0), 1e-3));
        assert!(close(r.unwrap() * Vec3::NEG_Z, Vec3::X, 1e-4));
    }

    #[test]
    fn instantiate_spacing_by_distance_and_count() {
        let s = line(false);
        let lut = SplineLut::new(&s);
        let mut settings = SplineInstantiate { distance: 2.5, ..default() };
        let p = placements(&s, &lut, &settings);
        assert_eq!(p.len(), 5, "0, 2.5, 5, 7.5, 10");
        for (i, pl) in p.iter().enumerate() {
            assert!(close(pl.translation, Vec3::new(2.5 * i as f32, 0.0, 0.0), 1e-3), "{pl:?}");
            assert!(close(pl.rotation * Vec3::NEG_Z, Vec3::X, 1e-4), "aligned");
        }
        settings.spacing = InstantiateSpacing::Count;
        settings.count = 3;
        let p = placements(&s, &lut, &settings);
        assert_eq!(p.iter().map(|p| p.translation.x.round() as i32).collect::<Vec<_>>(), vec![0, 5, 10]);
        // Closed: no copy on top of the first one at the end.
        assert_eq!(copy_distances(10.0, true, &settings), vec![0.0, 10.0 / 3.0, 20.0 / 3.0]);
        settings.spacing = InstantiateSpacing::Distance;
        assert_eq!(copy_distances(10.0, true, &settings).len(), 4);
        assert!(copy_distances(0.0, false, &settings).is_empty());
        settings.items.clear();
        assert!(placements(&s, &lut, &settings).is_empty());
    }

    #[test]
    fn instantiate_random_values_follow_the_seed() {
        let s = Spline::default_curve();
        let lut = SplineLut::new(&s);
        let settings = SplineInstantiate {
            items: vec![InstantiateItem { source: "cube".into(), weight: 1.0 }, InstantiateItem { source: "sphere".into(), weight: 3.0 }],
            distance: 0.1,
            offset_min: Vec3::new(-1.0, 0.0, 0.0),
            offset_max: Vec3::new(1.0, 0.5, 0.0),
            rotation_min: Vec3::new(0.0, -180.0, 0.0),
            rotation_max: Vec3::new(0.0, 180.0, 0.0),
            scale_min: Vec3::splat(0.5),
            scale_max: Vec3::splat(2.0),
            seed: 42,
            ..default()
        };
        let a = placements(&s, &lut, &settings);
        assert_eq!(a, placements(&s, &lut, &settings), "the same seed places the same way");
        assert_ne!(a, placements(&s, &lut, &SplineInstantiate { seed: 43, ..settings.clone() }), "another seed differs");
        assert!(a.len() > 10);
        assert!(a.iter().all(|p| p.scale.x >= 0.5 && p.scale.x <= 2.0 && p.scale.x == p.scale.y && p.scale.y == p.scale.z));
        // Both items are used, the heavier one more often.
        let spheres = a.iter().filter(|p| p.item == 1).count();
        assert!(spheres > a.len() / 2 && spheres < a.len(), "{spheres} of {}", a.len());
        // Offsets stay in range (here: the path is flat, so y is the offset's y).
        assert!(a.iter().all(|p| p.translation.y >= -1e-4 && p.translation.y <= 0.5 + 1e-4));
    }

    #[test]
    fn a_tube_mesh_has_rings_strips_and_caps() {
        let s = line(false);
        let lut = SplineLut::new(&s);
        let settings = SplineExtrude { shape: ExtrudeShape::Tube { radius: 0.5, sides: 8 }, segments_per_meter: 1.0, ..default() };
        let m = extrude(&s, &lut, &settings);
        // 11 rings of 9 (a seam vertex for the UVs), plus two caps of 8.
        assert_eq!(m.positions.len(), 11 * 9 + 2 * 8);
        assert_eq!(m.indices.len(), 10 * 8 * 6 + 2 * 6 * 3);
        assert_eq!((m.normals.len(), m.uvs.len()), (m.positions.len(), m.positions.len()));
        assert!(m.indices.iter().all(|i| (*i as usize) < m.positions.len()));
        let ring: Vec<&[f32; 2]> = m.uvs[..11 * 9].iter().collect();
        assert!(ring.iter().all(|uv| (0.0..=1.0).contains(&uv[0]) && (0.0..=10.0 + 1e-3).contains(&uv[1])));
        assert!((ring.iter().map(|uv| uv[1]).fold(0.0, f32::max) - 10.0).abs() < 1e-3, "v runs along the length");
        // Every point of the tube is `radius` from the line.
        assert!(m.positions[..11 * 9].iter().all(|p| (Vec2::new(p[1], p[2]).length() - 0.5).abs() < 1e-4));
        // Faces point outwards: the first triangle's normal agrees with its vertices' normals.
        let v = |i: u32| Vec3::from(m.positions[i as usize]);
        let (a, b, c) = (m.indices[0], m.indices[1], m.indices[2]);
        let face = (v(b) - v(a)).cross(v(c) - v(a));
        assert!(face.dot(Vec3::from(m.normals[a as usize])) > 0.0);
        // The end cap faces forward (+X here), the start cap backward.
        let cap_end = m.indices.len() - 3;
        let (a, b, c) = (m.indices[cap_end], m.indices[cap_end + 1], m.indices[cap_end + 2]);
        assert!((v(b) - v(a)).cross(v(c) - v(a)).x > 0.0);
        // No caps without the setting.
        let no_caps = extrude(&s, &lut, &SplineExtrude { caps: false, ..settings.clone() });
        assert_eq!(no_caps.positions.len(), 11 * 9);
    }

    #[test]
    fn a_road_mesh_is_a_box_section_or_a_flat_strip() {
        let s = line(false);
        let lut = SplineLut::new(&s);
        let road = SplineExtrude { shape: ExtrudeShape::Road { width: 4.0, thickness: 0.2 }, segments_per_meter: 0.5, uv_tiling: 0.5, ..default() };
        let m = extrude(&s, &lut, &road);
        // 6 rings of 8 vertices (2 per face), caps of 4 corners.
        assert_eq!(m.positions.len(), 6 * 8 + 2 * 4);
        assert_eq!(m.indices.len(), 5 * 4 * 6 + 2 * 2 * 3);
        // The top is on the path, 4 wide, facing up.
        // (Along +X with Y up, the right is +Z: the left edge is at z = -2.)
        assert_eq!(m.positions[0], [0.0, 0.0, -2.0]);
        assert_eq!(m.normals[0], [0.0, 1.0, 0.0]);
        assert!(m.uvs.iter().take(6 * 8).all(|uv| uv[1] <= 5.0 + 1e-4), "v = metres x tiling");
        let flat = extrude(&s, &lut, &SplineExtrude { shape: ExtrudeShape::Road { width: 2.0, thickness: 0.0 }, segments_per_meter: 1.0, ..default() });
        assert_eq!((flat.positions.len(), flat.indices.len()), (11 * 2, 10 * 6));
        // Too short a spline: nothing.
        assert!(extrude(&Spline::default(), &SplineLut::default(), &road).indices.is_empty());
    }
}
