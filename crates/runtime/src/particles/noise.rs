//! Cheap smooth 3D noise for the Noise module: value noise on an integer
//! lattice, smoothstep-blended. One 32-bit hash per lattice corner gives all
//! three channels (10 bits each), so a sample of a 3D vector costs eight
//! hashes and a trilinear blend (~25 ns).

use bevy::prelude::*;

#[inline]
fn hash(x: i32, y: i32, z: i32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    h
}

/// The three channels of a corner hash, each in -1..1.
#[inline]
fn corner(h: u32) -> Vec3 {
    const S: f32 = 2.0 / 1023.0;
    Vec3::new((h & 0x3ff) as f32 * S - 1.0, ((h >> 10) & 0x3ff) as f32 * S - 1.0, ((h >> 20) & 0x3ff) as f32 * S - 1.0)
}

#[inline]
fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Smooth noise at `p`: three channels, each in -1..1 (continuous, one
/// bump per unit).
#[inline]
pub fn noise3(p: Vec3) -> Vec3 {
    let f = p.floor();
    let (x, y, z) = (f.x as i32, f.y as i32, f.z as i32);
    let (u, v, w) = (smooth(p.x - f.x), smooth(p.y - f.y), smooth(p.z - f.z));
    let c000 = corner(hash(x, y, z));
    let c100 = corner(hash(x + 1, y, z));
    let c010 = corner(hash(x, y + 1, z));
    let c110 = corner(hash(x + 1, y + 1, z));
    let c001 = corner(hash(x, y, z + 1));
    let c101 = corner(hash(x + 1, y, z + 1));
    let c011 = corner(hash(x, y + 1, z + 1));
    let c111 = corner(hash(x + 1, y + 1, z + 1));
    let x00 = c000.lerp(c100, u);
    let x10 = c010.lerp(c110, u);
    let x01 = c001.lerp(c101, u);
    let x11 = c011.lerp(c111, u);
    x00.lerp(x10, v).lerp(x01.lerp(x11, v), w)
}

/// Layered noise: `octaves` layers (1..4), each `scale` times finer and
/// `multiplier` times weaker than the one before.
#[inline]
pub fn fbm(p: Vec3, octaves: u32, multiplier: f32, scale: f32) -> Vec3 {
    let mut sum = noise3(p);
    let (mut amp, mut freq) = (1.0, 1.0);
    for _ in 1..octaves.clamp(1, 4) {
        amp *= multiplier;
        freq *= scale;
        // Offset each layer so the layers don't line up at the origin.
        sum += noise3(p * freq + Vec3::splat(17.31 * freq)) * amp;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_bounded_smooth_and_varied() {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for i in 0..2000 {
            let p = Vec3::new(i as f32 * 0.137, i as f32 * 0.071, i as f32 * 0.029);
            let n = noise3(p);
            lo = lo.min(n);
            hi = hi.max(n);
            // A tiny step changes it a little (continuous).
            let d = (noise3(p + Vec3::splat(1e-3)) - n).length();
            assert!(d < 0.02, "{p}: {d}");
        }
        assert!(lo.max_element() >= -1.0 - 1e-5 && hi.min_element() <= 1.0 + 1e-5, "{lo} {hi}");
        assert!(hi.x - lo.x > 0.8 && hi.y - lo.y > 0.8 && hi.z - lo.z > 0.8, "the channels vary: {lo} {hi}");
        assert_eq!(noise3(Vec3::new(3.3, 1.2, -4.0)), noise3(Vec3::new(3.3, 1.2, -4.0)), "the same point gives the same value");
        assert!(fbm(Vec3::ONE * 0.4, 3, 0.5, 2.0).length() < 1.75 * 3.0_f32.sqrt());
    }
}
