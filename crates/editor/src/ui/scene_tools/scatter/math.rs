//! The Scatter brush's pure parts: a seeded random number generator, points
//! in a disc with a minimum spacing, the weighted palette choice, the random
//! transform an object gets, the slope rule and the spatial grid that finds
//! the brush's objects near a point. No world access: unit-tested below.

use std::collections::HashMap;
use std::hash::Hash;

use bevy::prelude::*;

/// A small seeded random number generator (SplitMix64): the same seed gives
/// the same strokes, so an API call with a seed is reproducible.
#[derive(Clone, Debug)]
pub struct ScatterRng {
    state: u64,
}

impl ScatterRng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed ^ 0x5DEE_CE66_D1CE_4E5B }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// In [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// In [a, b) (or [b, a) when b < a; a when they are equal).
    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }

    /// An index below `n` (n > 0).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    /// A uniformly distributed point in the disc of `radius` around the origin.
    pub fn in_disc(&mut self, radius: f32) -> Vec2 {
        let r = radius * self.unit().sqrt();
        let a = self.unit() * std::f32::consts::TAU;
        Vec2::new(a.cos(), a.sin()) * r
    }

    /// `x` rounded down or up at random so that the average is `x` (0.3
    /// objects per dab places one object in about every third dab).
    pub fn round_random(&mut self, x: f32) -> usize {
        if x <= 0.0 {
            return 0;
        }
        let floor = x.floor();
        floor as usize + usize::from(self.unit() < x - floor)
    }
}

/// Most points one dab or one API stroke point asks for (a huge radius with
/// a high density would otherwise stall the editor).
pub const MAX_POINTS_PER_DAB: usize = 5000;

/// The spacing of the hexagonal layout [`sample_disc`] starts from: a bit
/// denser than `count` points in the disc need, so the layout rarely runs
/// short at the disc's edge (the extra points are dropped at random).
pub fn lattice_spacing(radius: f32, count: usize) -> f32 {
    let area = std::f32::consts::PI * radius * radius;
    // A hexagonal lattice has (sqrt(3) / 2) a^2 of area per point.
    (2.0 * area / (3f32.sqrt() * count.max(1) as f32 * 1.15)).sqrt().max(1e-4)
}

/// Up to `count` points in the disc of `radius` around the origin, no two
/// closer than `min_spacing`. `jitter` (0..1) blends a regular hexagonal
/// layout (0: an orchard) into a random one (1): the layout's points move up
/// to `jitter` times their spacing in a random direction. Where the layout
/// runs short (min spacing, the disc's edge), random points fill in.
pub fn sample_disc(rng: &mut ScatterRng, radius: f32, count: usize, min_spacing: f32, jitter: f32) -> Vec<Vec2> {
    let count = count.min(MAX_POINTS_PER_DAB);
    if count == 0 || radius <= 0.0 {
        return Vec::new();
    }
    let jitter = jitter.clamp(0.0, 1.0);
    let spacing = min_spacing.max(0.0);
    let a = lattice_spacing(radius, count);
    let angle = rng.unit() * std::f32::consts::TAU;
    let (sin, cos) = angle.sin_cos();
    let rotate = |p: Vec2| Vec2::new(p.x * cos - p.y * sin, p.x * sin + p.y * cos);
    let shift = Vec2::new(rng.unit(), rng.unit()) * a;
    let reach = (radius / a).ceil() as i32 + 2;
    let mut lattice = Vec::new();
    for j in -reach..=reach {
        for i in -reach..=reach {
            // Every other row shifted by half a spacing: a hexagonal layout.
            let x = (i as f32 + 0.5 * j.rem_euclid(2) as f32) * a;
            let base = Vec2::new(x, j as f32 * a * 3f32.sqrt() * 0.5) + shift;
            let p = rotate(base) + rng.in_disc(jitter * a);
            if p.length() <= radius {
                lattice.push(p);
            }
        }
    }
    // Shuffle (Fisher-Yates) so the points kept are spread over the disc.
    for i in (1..lattice.len()).rev() {
        let k = rng.below(i + 1);
        lattice.swap(i, k);
    }
    let mut taken: SpatialGrid<usize> = SpatialGrid::new(spacing.max(a * 0.5));
    let mut out = Vec::with_capacity(count);
    let mut accept = |p: Vec2, out: &mut Vec<Vec2>| {
        let at = Vec3::new(p.x, 0.0, p.y);
        if spacing > 0.0 && taken.any_within(at, spacing, |_| true) {
            return;
        }
        taken.insert(out.len(), at);
        out.push(p);
    };
    for p in lattice {
        if out.len() >= count {
            break;
        }
        accept(p, &mut out);
    }
    let mut attempts = count * 30;
    while out.len() < count && attempts > 0 {
        attempts -= 1;
        let p = rng.in_disc(radius);
        accept(p, &mut out);
    }
    out
}

/// The index of a weighted random choice; entries with a weight of 0 or less
/// are never chosen. None when no weight is above 0.
pub fn pick_weighted(rng: &mut ScatterRng, weights: &[f32]) -> Option<usize> {
    let total: f32 = weights.iter().filter(|w| **w > 0.0).sum();
    if total <= 0.0 {
        return None;
    }
    let mut x = rng.unit() * total;
    let mut last = None;
    for (i, w) in weights.iter().enumerate() {
        if *w <= 0.0 {
            continue;
        }
        last = Some(i);
        if x < *w {
            return Some(i);
        }
        x -= *w;
    }
    last
}

/// How each painted object is turned, scaled and placed (Unity's Prefab
/// Brush / Polybrush scatter settings).
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectRules {
    /// Uniform scale, picked between the two.
    pub scale: [f32; 2],
    /// Turn each object about its up axis by a random angle.
    pub rotate_y: bool,
    /// The width of that angle's range in degrees, centered on 0 (360: any direction).
    pub rotate_y_range: f32,
    /// Tip each object over by up to this many degrees, in a random direction.
    pub tilt: f32,
    /// 0: objects stand upright (world up); 1: they stand on the surface (its
    /// normal); in between, part way.
    pub align_to_normal: f32,
    /// Move each object this far along the surface normal (negative sinks it in).
    pub offset: f32,
    /// No objects on surfaces steeper than this (degrees from level ground).
    pub slope_limit: f32,
}

impl Default for ObjectRules {
    fn default() -> Self {
        Self { scale: [0.8, 1.2], rotate_y: true, rotate_y_range: 360.0, tilt: 0.0, align_to_normal: 0.0, offset: 0.0, slope_limit: 60.0 }
    }
}

/// The surface at `normal` is not steeper than `limit_degrees`.
pub fn slope_ok(normal: Vec3, limit_degrees: f32) -> bool {
    let Some(n) = normal.try_normalize() else { return false };
    n.y.clamp(-1.0, 1.0).acos().to_degrees() <= limit_degrees + 1e-3
}

/// The world transform of one object on the surface at `point` with `normal`.
/// `lift` is how far the object's pivot sits above its base at scale 1 (half
/// a primitive's height: primitives are centered on their pivot, models and
/// prefabs stand on theirs, lift 0).
pub fn random_transform(rng: &mut ScatterRng, rules: &ObjectRules, point: Vec3, normal: Vec3, lift: f32) -> Transform {
    let normal = normal.try_normalize().unwrap_or(Vec3::Y);
    let align = rules.align_to_normal.clamp(0.0, 1.0);
    let up = Vec3::Y.lerp(normal, align).try_normalize().unwrap_or(normal);
    let base = Quat::from_rotation_arc(Vec3::Y, up);
    let yaw = if rules.rotate_y {
        let half = rules.rotate_y_range.clamp(0.0, 360.0).to_radians() * 0.5;
        rng.range(-half, half)
    } else {
        0.0
    };
    let tilt = if rules.tilt > 0.0 {
        let angle = rng.range(0.0, rules.tilt.min(180.0)).to_radians();
        let dir = rng.unit() * std::f32::consts::TAU;
        Quat::from_axis_angle(Vec3::new(dir.cos(), 0.0, dir.sin()), angle)
    } else {
        Quat::IDENTITY
    };
    let (lo, hi) = (rules.scale[0].min(rules.scale[1]), rules.scale[0].max(rules.scale[1]));
    let scale = if hi > lo { rng.range(lo, hi) } else { lo }.max(1e-4);
    let rotation = (base * tilt * Quat::from_rotation_y(yaw)).normalize();
    let translation = point + normal * rules.offset + rotation * Vec3::Y * (lift * scale);
    Transform { translation, rotation, scale: Vec3::splat(scale) }
}

/// Two directions across the plane whose normal is `n` (for laying a disc on it).
pub fn plane_axes(n: Vec3) -> (Vec3, Vec3) {
    n.try_normalize().unwrap_or(Vec3::Y).any_orthonormal_pair()
}

/// A uniform grid of points in 3D: which objects are near a point, without
/// looking at every object. The brush keeps one for its objects and updates
/// it as it places and erases them.
#[derive(Clone, Debug)]
pub struct SpatialGrid<K> {
    cell: f32,
    cells: HashMap<IVec3, Vec<(K, Vec3)>>,
    at: HashMap<K, IVec3>,
}

impl<K: Copy + Eq + Hash> SpatialGrid<K> {
    /// A grid of cubes `cell` wide (queries look at the cells their sphere
    /// touches, so a cell about the usual query radius is best).
    pub fn new(cell: f32) -> Self {
        Self { cell: cell.max(0.05), cells: HashMap::new(), at: HashMap::new() }
    }

    fn cell_of(&self, p: Vec3) -> IVec3 {
        (p / self.cell).floor().as_ivec3()
    }

    pub fn len(&self) -> usize {
        self.at.len()
    }

    pub fn is_empty(&self) -> bool {
        self.at.is_empty()
    }

    /// Add `key` at `p` (moves it if it is in already).
    pub fn insert(&mut self, key: K, p: Vec3) {
        self.remove(key);
        let c = self.cell_of(p);
        self.cells.entry(c).or_default().push((key, p));
        self.at.insert(key, c);
    }

    /// Take `key` out; false if it was not in.
    pub fn remove(&mut self, key: K) -> bool {
        let Some(c) = self.at.remove(&key) else { return false };
        if let Some(list) = self.cells.get_mut(&c) {
            list.retain(|(k, _)| *k != key);
            if list.is_empty() {
                self.cells.remove(&c);
            }
        }
        true
    }

    /// The keys within `radius` of `center`, with their points.
    pub fn within(&self, center: Vec3, radius: f32) -> Vec<(K, Vec3)> {
        let mut out = Vec::new();
        self.visit(center, radius, |k, p| {
            out.push((k, p));
            false
        });
        out
    }

    /// Whether a key that `keep` accepts lies within `radius` of `center`.
    pub fn any_within(&self, center: Vec3, radius: f32, mut keep: impl FnMut(K) -> bool) -> bool {
        self.visit(center, radius, |k, _| keep(k))
    }

    /// Call `f` for each key within `radius` of `center` until it returns true.
    fn visit(&self, center: Vec3, radius: f32, mut f: impl FnMut(K, Vec3) -> bool) -> bool {
        if radius < 0.0 {
            return false;
        }
        let lo = self.cell_of(center - Vec3::splat(radius));
        let hi = self.cell_of(center + Vec3::splat(radius));
        // A query far bigger than the grid's cells: look at every point instead.
        let span = |a: i32, b: i32| (b as i64 - a as i64 + 1).max(1);
        if span(lo.x, hi.x) * span(lo.y, hi.y) * span(lo.z, hi.z) > (self.cells.len() as i64).max(64) {
            for list in self.cells.values() {
                for (k, p) in list {
                    if p.distance_squared(center) <= radius * radius && f(*k, *p) {
                        return true;
                    }
                }
            }
            return false;
        }
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let Some(list) = self.cells.get(&IVec3::new(x, y, z)) else { continue };
                    for (k, p) in list {
                        if p.distance_squared(center) <= radius * radius && f(*k, *p) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_numbers() {
        let mut a = ScatterRng::new(42);
        let mut b = ScatterRng::new(42);
        let mut c = ScatterRng::new(43);
        let xs: Vec<f32> = (0..8).map(|_| a.unit()).collect();
        let ys: Vec<f32> = (0..8).map(|_| b.unit()).collect();
        let zs: Vec<f32> = (0..8).map(|_| c.unit()).collect();
        assert_eq!(xs, ys);
        assert_ne!(xs, zs);
        assert!(xs.iter().all(|x| (0.0..1.0).contains(x)));
    }

    #[test]
    fn disc_points_keep_their_spacing_and_stay_inside() {
        for jitter in [0.0, 0.5, 1.0] {
            let mut rng = ScatterRng::new(7);
            let pts = sample_disc(&mut rng, 5.0, 30, 1.0, jitter);
            assert_eq!(pts.len(), 30, "jitter {jitter}: 30 fit easily in a 5 m disc at 1 m");
            for (i, p) in pts.iter().enumerate() {
                assert!(p.length() <= 5.0 + 1e-4, "inside the disc");
                for q in &pts[i + 1..] {
                    assert!(p.distance(*q) >= 1.0 - 1e-4, "jitter {jitter}: {p} and {q} too close");
                }
            }
        }
        // More than fit: as many as the spacing allows, none closer.
        let mut rng = ScatterRng::new(1);
        let pts = sample_disc(&mut rng, 1.0, 500, 0.5, 1.0);
        assert!(pts.len() < 500 && pts.len() >= 4, "{} points", pts.len());
        for (i, p) in pts.iter().enumerate() {
            for q in &pts[i + 1..] {
                assert!(p.distance(*q) >= 0.5 - 1e-4);
            }
        }
        assert!(sample_disc(&mut rng, 3.0, 0, 0.0, 1.0).is_empty());
    }

    #[test]
    fn disc_sampling_is_reproducible() {
        let a = sample_disc(&mut ScatterRng::new(99), 4.0, 25, 0.3, 0.8);
        let b = sample_disc(&mut ScatterRng::new(99), 4.0, 25, 0.3, 0.8);
        let c = sample_disc(&mut ScatterRng::new(100), 4.0, 25, 0.3, 0.8);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    fn closest_pair(pts: &[Vec2]) -> f32 {
        let mut best = f32::MAX;
        for (i, p) in pts.iter().enumerate() {
            for q in &pts[i + 1..] {
                best = best.min(p.distance(*q));
            }
        }
        best
    }

    #[test]
    fn regular_layout_without_jitter() {
        // Jitter 0: points of the hexagonal layout, never closer than its spacing.
        let a = lattice_spacing(10.0, 100);
        let regular = sample_disc(&mut ScatterRng::new(3), 10.0, 100, 0.0, 0.0);
        assert_eq!(regular.len(), 100);
        assert!(closest_pair(&regular) >= a * 0.999, "{} vs spacing {a}", closest_pair(&regular));
        // Jitter 1 without a min spacing: random, so some points come closer.
        let random = sample_disc(&mut ScatterRng::new(3), 10.0, 100, 0.0, 1.0);
        assert_eq!(random.len(), 100);
        assert!(closest_pair(&random) < a * 0.9, "{} vs spacing {a}", closest_pair(&random));
    }

    #[test]
    fn weighted_choice_follows_the_weights() {
        let mut rng = ScatterRng::new(5);
        let weights = [1.0, 0.0, 3.0, -2.0];
        let mut counts = [0usize; 4];
        for _ in 0..4000 {
            counts[pick_weighted(&mut rng, &weights).unwrap()] += 1;
        }
        assert_eq!(counts[1], 0, "weight 0 is never picked");
        assert_eq!(counts[3], 0, "a negative weight is never picked");
        let ratio = counts[2] as f32 / counts[0] as f32;
        assert!((2.5..3.5).contains(&ratio), "about 3:1, got {counts:?}");
        assert_eq!(pick_weighted(&mut rng, &[0.0, 0.0]), None);
        assert_eq!(pick_weighted(&mut rng, &[]), None);
        // Reproducible with a seed.
        let a: Vec<_> = { let mut r = ScatterRng::new(11); (0..20).map(|_| pick_weighted(&mut r, &[1.0, 2.0, 1.0])).collect() };
        let b: Vec<_> = { let mut r = ScatterRng::new(11); (0..20).map(|_| pick_weighted(&mut r, &[1.0, 2.0, 1.0])).collect() };
        assert_eq!(a, b);
    }

    #[test]
    fn slopes_steeper_than_the_limit_are_refused() {
        assert!(slope_ok(Vec3::Y, 0.0));
        let at = |deg: f32| Vec3::new(deg.to_radians().sin(), deg.to_radians().cos(), 0.0);
        assert!(slope_ok(at(29.0), 30.0));
        assert!(!slope_ok(at(31.0), 30.0));
        assert!(slope_ok(at(90.0), 90.0), "a wall with a 90 degree limit");
        assert!(!slope_ok(-Vec3::Y, 90.0), "a ceiling");
        assert!(slope_ok(-Vec3::Y, 180.0));
        assert!(!slope_ok(Vec3::ZERO, 180.0), "no normal");
    }

    #[test]
    fn random_transform_follows_the_rules() {
        let rules = ObjectRules { scale: [0.5, 2.0], rotate_y: true, rotate_y_range: 360.0, tilt: 0.0, align_to_normal: 0.0, offset: 0.0, slope_limit: 90.0 };
        let mut rng = ScatterRng::new(8);
        let mut yaws = Vec::new();
        for _ in 0..200 {
            let t = random_transform(&mut rng, &rules, Vec3::new(1.0, 2.0, 3.0), Vec3::Y, 0.0);
            assert!((0.5..=2.0).contains(&t.scale.x) && t.scale.x == t.scale.y && t.scale.y == t.scale.z, "uniform scale in range");
            assert!(t.translation.distance(Vec3::new(1.0, 2.0, 3.0)) < 1e-5, "on the point");
            assert!((t.rotation * Vec3::Y).distance(Vec3::Y) < 1e-4, "upright");
            yaws.push(t.rotation.to_euler(EulerRot::YXZ).0);
        }
        let spread = yaws.iter().fold(f32::MIN, |a, b| a.max(*b)) - yaws.iter().fold(f32::MAX, |a, b| a.min(*b));
        assert!(spread > 5.0, "turned in all directions: spread {spread}");

        // Aligned to a slope, lifted (a primitive) and offset along the normal.
        let n = Vec3::new(1.0, 1.0, 0.0).normalize();
        let rules = ObjectRules { scale: [2.0, 2.0], rotate_y: false, align_to_normal: 1.0, offset: 0.25, ..rules };
        let t = random_transform(&mut rng, &rules, Vec3::ZERO, n, 0.5);
        assert!((t.rotation * Vec3::Y).distance(n) < 1e-4, "stands on the surface");
        assert!(t.translation.distance(n * 0.25 + n * 1.0) < 1e-4, "offset + half its height (0.5 x scale 2)");
        // Half aligned: between world up and the normal.
        let half = ObjectRules { align_to_normal: 0.5, offset: 0.0, ..rules.clone() };
        let up = random_transform(&mut rng, &half, Vec3::ZERO, n, 0.0).rotation * Vec3::Y;
        assert!(up.angle_between(Vec3::Y) > 0.1 && up.angle_between(n) > 0.1);

        // Tilt stays within its limit; no Y rotation keeps the facing.
        let tilted = ObjectRules { tilt: 20.0, rotate_y: false, align_to_normal: 0.0, scale: [1.0, 1.0], ..ObjectRules::default() };
        for _ in 0..100 {
            let t = random_transform(&mut rng, &tilted, Vec3::ZERO, Vec3::Y, 0.0);
            assert!((t.rotation * Vec3::Y).angle_between(Vec3::Y).to_degrees() <= 20.0 + 1e-3);
            assert_eq!(t.scale, Vec3::ONE);
        }
        // Reproducible.
        let a = random_transform(&mut ScatterRng::new(4), &ObjectRules::default(), Vec3::ZERO, Vec3::Y, 0.0);
        let b = random_transform(&mut ScatterRng::new(4), &ObjectRules::default(), Vec3::ZERO, Vec3::Y, 0.0);
        assert_eq!(a, b);
    }

    #[test]
    fn grid_finds_what_is_near() {
        let mut g: SpatialGrid<u32> = SpatialGrid::new(1.0);
        g.insert(1, Vec3::new(0.0, 0.0, 0.0));
        g.insert(2, Vec3::new(0.9, 0.0, 0.0));
        g.insert(3, Vec3::new(5.0, 0.0, 0.0));
        g.insert(4, Vec3::new(-0.5, 0.5, -0.5));
        assert_eq!(g.len(), 4);
        let mut near: Vec<u32> = g.within(Vec3::ZERO, 1.0).into_iter().map(|(k, _)| k).collect();
        near.sort();
        assert_eq!(near, vec![1, 2, 4]);
        assert!(g.any_within(Vec3::new(4.5, 0.0, 0.0), 0.6, |_| true));
        assert!(!g.any_within(Vec3::new(4.5, 0.0, 0.0), 0.6, |k| k != 3), "the filter skips 3");
        // Remove and move.
        assert!(g.remove(2));
        assert!(!g.remove(2));
        g.insert(1, Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(g.len(), 3);
        let near: Vec<u32> = g.within(Vec3::ZERO, 1.0).into_iter().map(|(k, _)| k).collect();
        assert_eq!(near, vec![4]);
        // A query much bigger than the cells still finds everything.
        let mut all: Vec<u32> = g.within(Vec3::ZERO, 1000.0).into_iter().map(|(k, _)| k).collect();
        all.sort();
        assert_eq!(all, vec![1, 3, 4]);
        // Negative cells (points left of / below the origin).
        g.insert(9, Vec3::new(-7.3, -2.2, -0.1));
        assert_eq!(g.within(Vec3::new(-7.0, -2.0, 0.0), 0.5).len(), 1);
    }

    #[test]
    fn random_rounding_averages_out() {
        let mut rng = ScatterRng::new(2);
        let total: usize = (0..1000).map(|_| rng.round_random(0.3)).sum();
        assert!((250..350).contains(&total), "{total}");
        assert_eq!(rng.round_random(0.0), 0);
        assert_eq!(rng.round_random(-1.0), 0);
        assert_eq!(rng.round_random(2.0), 2);
    }
}
