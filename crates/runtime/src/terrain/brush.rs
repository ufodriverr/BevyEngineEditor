//! Terrain brushes (Unity's Terrain tools) and landscape generation, as pure
//! functions on [`TerrainData`]: the editor's Scene-view brush, the
//! `editor.terrain_brush` / `editor.terrain_generate` API and games use them.
//!
//! A brush is a circle in the terrain's own space (meters, the terrain's
//! origin at its first corner). Its strength falls off from the center: the
//! inner `hardness` part of the radius gets all of it, the rest fades to 0
//! at the edge (a smoothstep), like Unity's soft round brushes.

use bevy::prelude::*;

use super::data::{LAYER_COUNT, TerrainData, TexelRect};

/// A round brush in the terrain's own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    /// Center (x, z) in meters from the terrain's origin.
    pub center: Vec2,
    /// Radius in meters.
    pub radius: f32,
    /// 0 = soft (fades from the center), 1 = hard edge.
    pub hardness: f32,
}

/// What one application ("dab") of a brush does. Amounts are scaled by the
/// brush falloff at each point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BrushOp {
    /// Add this much height at the center (0..1 of the max height; negative lowers).
    Raise(f32),
    /// Move the height towards `target` (0..1 of the max height) by `amount` (0..1) of the way.
    SetHeight { target: f32, amount: f32 },
    /// Move each height towards the average of its neighbours by `amount` (0..1) of the way.
    Smooth(f32),
    /// Move layer `layer`'s weight towards 1 by `amount` (0..1) of the way; the others make room.
    Paint { layer: usize, amount: f32 },
}

impl BrushOp {
    /// Whether it changes heights (else the splat weights).
    pub fn changes_heights(&self) -> bool {
        !matches!(self, BrushOp::Paint { .. })
    }
}

/// The brush strength at `d` = distance / radius (1 at the center, 0 at
/// and beyond the edge).
pub fn falloff(d: f32, hardness: f32) -> f32 {
    if d.is_nan() || d >= 1.0 {
        return 0.0;
    }
    let h = hardness.clamp(0.0, 1.0);
    if d <= h {
        return 1.0;
    }
    let s = 1.0 - (d - h) / (1.0 - h).max(1e-6);
    s * s * (3.0 - 2.0 * s)
}

/// Meters between neighbouring grid points along x and z.
pub fn cell_size(size: Vec2, resolution: u32) -> Vec2 {
    size.max(Vec2::splat(1e-4)) / (resolution.max(2) - 1) as f32
}

/// The grid points a brush can touch (None when it misses the terrain).
pub fn brush_rect(brush: &Brush, size: Vec2, resolution: u32) -> Option<TexelRect> {
    let cell = cell_size(size, resolution);
    let r = brush.radius.max(0.0);
    let last = (resolution - 1) as f32;
    let lo = (brush.center - Vec2::splat(r)) / cell;
    let hi = (brush.center + Vec2::splat(r)) / cell;
    if !lo.is_finite() || !hi.is_finite() || hi.x < 0.0 || hi.y < 0.0 || lo.x > last || lo.y > last {
        return None;
    }
    Some(TexelRect {
        x0: lo.x.ceil().clamp(0.0, last) as u32,
        z0: lo.y.ceil().clamp(0.0, last) as u32,
        x1: hi.x.floor().clamp(0.0, last) as u32,
        z1: hi.y.floor().clamp(0.0, last) as u32,
    })
    .filter(|r| r.x0 <= r.x1 && r.z0 <= r.z1)
}

/// Apply one dab of `op` to `data`; returns the points it may have changed.
pub fn apply_brush(data: &mut TerrainData, brush: &Brush, size: Vec2, op: BrushOp) -> Option<TexelRect> {
    let res = data.resolution();
    let rect = brush_rect(brush, size, res)?;
    let cell = cell_size(size, res);
    let radius = brush.radius.max(1e-4);
    let strength = |x: u32, z: u32| {
        let p = Vec2::new(x as f32, z as f32) * cell;
        falloff(p.distance(brush.center) / radius, brush.hardness)
    };
    match op {
        BrushOp::Raise(amount) => {
            for (x, z) in rect.points() {
                let f = strength(x, z);
                if f > 0.0 {
                    data.set_height(x, z, data.height(x, z) + amount * f);
                }
            }
        }
        BrushOp::SetHeight { target, amount } => {
            for (x, z) in rect.points() {
                let t = (amount * strength(x, z)).clamp(0.0, 1.0);
                if t > 0.0 {
                    let h = data.height(x, z);
                    data.set_height(x, z, h + (target - h) * t);
                }
            }
        }
        BrushOp::Smooth(amount) => {
            // Averages come from the heights before this dab.
            let src = data.region(rect.expanded(1, res));
            let at = |x: u32, z: u32| {
                let r = src.rect;
                let (x, z) = (x.clamp(r.x0, r.x1), z.clamp(r.z0, r.z1));
                src.heights[((z - r.z0) * r.width() + (x - r.x0)) as usize]
            };
            for (x, z) in rect.points() {
                let t = (amount * strength(x, z)).clamp(0.0, 1.0);
                if t <= 0.0 {
                    continue;
                }
                let mut sum = 0.0;
                for dz in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let nx = (x as i32 + dx).clamp(0, res as i32 - 1) as u32;
                        let nz = (z as i32 + dz).clamp(0, res as i32 - 1) as u32;
                        sum += at(nx, nz);
                    }
                }
                let h = at(x, z);
                data.set_height(x, z, h + (sum / 9.0 - h) * t);
            }
        }
        BrushOp::Paint { layer, amount } => {
            if layer >= LAYER_COUNT {
                return None;
            }
            for (x, z) in rect.points() {
                let t = (amount * strength(x, z)).clamp(0.0, 1.0);
                if t > 0.0 {
                    data.set_weights(x, z, painted(data.weights(x, z), layer, t));
                }
            }
        }
    }
    Some(rect)
}

/// Weights after moving `layer` towards 1 by `t` of the way; the other
/// layers shrink in proportion, so the sum stays 1.
pub fn painted(w: [f32; LAYER_COUNT], layer: usize, t: f32) -> [f32; LAYER_COUNT] {
    let old = w[layer];
    let new = old + (1.0 - old) * t.clamp(0.0, 1.0);
    let rest = 1.0 - old;
    let mut out = [0.0; LAYER_COUNT];
    for (k, o) in out.iter_mut().enumerate() {
        *o = if k == layer {
            new
        } else if rest > 1e-6 {
            w[k] * (1.0 - new) / rest
        } else {
            0.0
        };
    }
    out
}

// ---------------------------------------------------------------------------
// Generation
// ---------------------------------------------------------------------------

/// Fractal noise hills (`editor.terrain_generate kind=noise`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoiseSettings {
    pub seed: u32,
    /// Size of the largest hills, in meters.
    pub scale: f32,
    /// Layers of detail (1 = smooth, 6+ = rough).
    pub octaves: u32,
    /// Height of the highest hills above the terrain's origin, in meters.
    pub height: f32,
}

/// Replace all heights with fractal noise hills (0..`height` meters).
pub fn generate_noise(data: &mut TerrainData, size: Vec2, max_height: f32, s: &NoiseSettings) {
    let res = data.resolution();
    let cell = cell_size(size, res);
    let scale = s.scale.max(0.01);
    let top = (s.height / max_height.max(1e-4)).clamp(0.0, 1.0);
    for z in 0..res {
        for x in 0..res {
            let p = Vec2::new(x as f32, z as f32) * cell / scale;
            data.set_height(x, z, fbm(p, s.seed, s.octaves) * top);
        }
    }
}

/// Every height set to `height` meters.
pub fn generate_flat(data: &mut TerrainData, max_height: f32, height: f32) {
    let res = data.resolution();
    let h = height / max_height.max(1e-4);
    for z in 0..res {
        for x in 0..res {
            data.set_height(x, z, h);
        }
    }
}

/// Fractal (fBm) gradient noise in 0..1.
pub fn fbm(p: Vec2, seed: u32, octaves: u32) -> f32 {
    let mut sum = 0.0;
    let mut norm = 0.0;
    let mut amp = 1.0;
    let mut q = p;
    for o in 0..octaves.clamp(1, 12) {
        sum += amp * gradient_noise(q, seed.wrapping_add(o.wrapping_mul(1013)));
        norm += amp;
        amp *= 0.5;
        // Turn each octave a little so the grid of the noise doesn't line up.
        q = Vec2::new(q.x * 1.6 - q.y * 1.2, q.x * 1.2 + q.y * 1.6) + Vec2::new(17.3, 9.1);
    }
    (sum / norm * 0.5 + 0.5).clamp(0.0, 1.0)
}

fn hash(x: i32, z: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (z as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^ (h >> 15)
}

/// 2D gradient (Perlin-style) noise, about -1..1.
pub fn gradient_noise(p: Vec2, seed: u32) -> f32 {
    const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
    const GRADIENTS: [Vec2; 8] = [
        Vec2::new(1.0, 0.0),
        Vec2::new(-1.0, 0.0),
        Vec2::new(0.0, 1.0),
        Vec2::new(0.0, -1.0),
        Vec2::new(D, D),
        Vec2::new(-D, D),
        Vec2::new(D, -D),
        Vec2::new(-D, -D),
    ];
    let cell = p.floor();
    let f = p - cell;
    let (ix, iz) = (cell.x as i32, cell.y as i32);
    let corner = |dx: i32, dz: i32| {
        let g = GRADIENTS[(hash(ix + dx, iz + dz, seed) & 7) as usize];
        g.dot(f - Vec2::new(dx as f32, dz as f32))
    };
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (fade(f.x), fade(f.y));
    let a = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * u;
    let b = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * u;
    ((a + (b - a) * v) * std::f32::consts::SQRT_2).clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(32.0, 32.0);

    #[test]
    fn falloff_is_full_inside_the_hard_part_and_zero_outside() {
        assert_eq!(falloff(0.0, 0.0), 1.0);
        assert_eq!(falloff(0.3, 0.5), 1.0);
        assert_eq!(falloff(1.0, 0.5), 0.0);
        assert_eq!(falloff(2.0, 1.0), 0.0);
        let mid = falloff(0.75, 0.5);
        assert!(mid > 0.0 && mid < 1.0 && (mid - 0.5).abs() < 1e-6, "{mid}");
        assert!(falloff(0.6, 0.0) < falloff(0.4, 0.0));
    }

    #[test]
    fn raise_with_falloff() {
        // 33 points over 32 m: one point per meter.
        let mut d = TerrainData::flat(33, 0.0);
        let brush = Brush { center: Vec2::new(16.0, 16.0), radius: 4.0, hardness: 0.5 };
        let rect = apply_brush(&mut d, &brush, SIZE, BrushOp::Raise(0.1)).unwrap();
        assert_eq!(rect, TexelRect { x0: 12, z0: 12, x1: 20, z1: 20 });
        assert!((d.height(16, 16) - 0.1).abs() < 1e-6, "center gets all of it");
        assert!((d.height(18, 16) - 0.1).abs() < 1e-6, "inside the hard half too");
        // 3 m out = 0.75 of the radius: half (smoothstep midpoint).
        assert!((d.height(19, 16) - 0.05).abs() < 1e-6, "{}", d.height(19, 16));
        assert_eq!(d.height(20, 16), 0.0, "the edge gets nothing");
        assert_eq!(d.height(5, 5), 0.0);
        // Lowering never goes below the origin.
        apply_brush(&mut d, &brush, SIZE, BrushOp::Raise(-1.0));
        assert_eq!(d.height(16, 16), 0.0);
        // A brush off the terrain does nothing.
        let off = Brush { center: Vec2::new(-10.0, 5.0), ..brush };
        assert_eq!(apply_brush(&mut d, &off, SIZE, BrushOp::Raise(0.1)), None);
    }

    #[test]
    fn set_height_moves_towards_the_target() {
        let mut d = TerrainData::flat(33, 0.2);
        let brush = Brush { center: Vec2::new(10.0, 10.0), radius: 3.0, hardness: 1.0 };
        apply_brush(&mut d, &brush, SIZE, BrushOp::SetHeight { target: 0.6, amount: 0.5 });
        assert!((d.height(10, 10) - 0.4).abs() < 1e-6);
        apply_brush(&mut d, &brush, SIZE, BrushOp::SetHeight { target: 0.6, amount: 1.0 });
        assert!((d.height(11, 11) - 0.6).abs() < 1e-6);
        assert!((d.height(14, 10) - 0.2).abs() < 1e-6, "outside the brush");
    }

    #[test]
    fn smooth_flattens_a_spike() {
        let mut d = TerrainData::flat(33, 0.0);
        d.set_height(16, 16, 0.9);
        let brush = Brush { center: Vec2::new(16.0, 16.0), radius: 3.0, hardness: 1.0 };
        apply_brush(&mut d, &brush, SIZE, BrushOp::Smooth(1.0));
        // The spike becomes the average of its 3x3 block; its neighbours rise.
        assert!((d.height(16, 16) - 0.1).abs() < 1e-6, "{}", d.height(16, 16));
        assert!((d.height(15, 16) - 0.1).abs() < 1e-6);
        assert_eq!(d.height(14, 16), 0.0);
    }

    #[test]
    fn paint_keeps_weights_summing_to_one() {
        let w = painted([0.5, 0.5, 0.0, 0.0], 2, 0.5);
        assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!((w[2] - 0.5).abs() < 1e-6 && (w[0] - 0.25).abs() < 1e-6);
        assert_eq!(painted([1.0, 0.0, 0.0, 0.0], 0, 1.0), [1.0, 0.0, 0.0, 0.0]);
        let mut d = TerrainData::flat(33, 0.0);
        let brush = Brush { center: Vec2::new(4.0, 4.0), radius: 2.0, hardness: 1.0 };
        let rect = apply_brush(&mut d, &brush, SIZE, BrushOp::Paint { layer: 1, amount: 1.0 }).unwrap();
        assert_eq!(d.weights(4, 4), [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(d.weights(7, 4), [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(rect, TexelRect { x0: 2, z0: 2, x1: 6, z1: 6 });
        assert_eq!(apply_brush(&mut d, &brush, SIZE, BrushOp::Paint { layer: 7, amount: 1.0 }), None);
    }

    #[test]
    fn noise_hills_stay_within_their_height() {
        let mut d = TerrainData::flat(65, 0.0);
        generate_noise(&mut d, Vec2::splat(100.0), 50.0, &NoiseSettings { seed: 7, scale: 30.0, octaves: 4, height: 20.0 });
        let (lo, hi) = d.height_range();
        assert!(lo >= 0.0 && hi <= 0.4 + 1e-6, "{lo}..{hi}");
        assert!(hi - lo > 0.02, "there are hills: {lo}..{hi}");
        // The same seed gives the same landscape; another seed another one.
        let mut again = TerrainData::flat(65, 0.0);
        generate_noise(&mut again, Vec2::splat(100.0), 50.0, &NoiseSettings { seed: 7, scale: 30.0, octaves: 4, height: 20.0 });
        assert_eq!(d, again);
        let mut other = TerrainData::flat(65, 0.0);
        generate_noise(&mut other, Vec2::splat(100.0), 50.0, &NoiseSettings { seed: 8, scale: 30.0, octaves: 4, height: 20.0 });
        assert_ne!(d, other);
        generate_flat(&mut other, 50.0, 10.0);
        assert_eq!(other.height_range(), (0.2, 0.2));
    }
}
