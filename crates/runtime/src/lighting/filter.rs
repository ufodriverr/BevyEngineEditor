//! Filtering an environment cube map for Bevy's image-based lighting
//! (what Unity does when it bakes a skybox or a reflection probe):
//!
//! - **Diffuse**: the cosine-weighted average of the surroundings for each
//!   normal (irradiance / π), from the order-2 spherical harmonics of the
//!   map, into a small cube ([`DIFFUSE_SIZE`]²: Bevy's own filter's size).
//!   A uniform environment of radiance L gives L, so a white surface under
//!   it shows L.
//! - **Specular**: a mip chain where level `m` is the map convolved with
//!   GGX at perceptual roughness `m / (levels - 1)`, which is how Bevy picks
//!   the level (`perceptual_roughness * (levels - 1)` in
//!   `environment_map.wgsl`). Importance-sampled with a Hammersley set and
//!   the source's own box-filtered mips (filtered importance sampling), so
//!   few samples give a smooth result.
//!
//! Pure and CPU only: the editor runs it on a worker thread for a bake, the
//! runtime for a sky change; nothing here runs per frame.

use bevy::math::Vec3;

use super::cubemap::{CubeMap, FACE_COUNT, texel_dir, texel_solid_angle};

/// Size of the diffuse (irradiance) cube.
pub const DIFFUSE_SIZE: u32 = 32;

/// GGX samples per texel of each specular level.
pub const SPECULAR_SAMPLES: u32 = 64;

/// Order-2 spherical harmonics (9 RGB coefficients) of a cube map.
pub fn sh9_project(cube: &CubeMap) -> [Vec3; 9] {
    let mut sh = [Vec3::ZERO; 9];
    let mut total = 0.0;
    for face in 0..FACE_COUNT {
        for y in 0..cube.size {
            for x in 0..cube.size {
                let w = texel_solid_angle(x, y, cube.size);
                let d = texel_dir(face, x, y, cube.size);
                let c = cube.get(face, x, y);
                for (i, b) in sh_basis(d).into_iter().enumerate() {
                    sh[i] += c * (b * w);
                }
                total += w;
            }
        }
    }
    // The texels' solid angles sum to 4π up to rounding.
    let fix = 4.0 * std::f32::consts::PI / total;
    for c in &mut sh {
        *c *= fix;
    }
    sh
}

/// The real SH basis Y_lm(d) for l ≤ 2.
fn sh_basis(d: Vec3) -> [f32; 9] {
    [
        0.282_095,
        0.488_603 * d.y,
        0.488_603 * d.z,
        0.488_603 * d.x,
        1.092_548 * d.x * d.y,
        1.092_548 * d.y * d.z,
        0.315_392 * (3.0 * d.z * d.z - 1.0),
        1.092_548 * d.x * d.z,
        0.546_274 * (d.x * d.x - d.y * d.y),
    ]
}

/// Irradiance / π toward normal `n` from SH coefficients (the cosine lobe's
/// band factors π, 2π/3, π/4), clamped at zero.
pub fn sh9_diffuse(sh: &[Vec3; 9], n: Vec3) -> Vec3 {
    use std::f32::consts::PI;
    let band = [PI, 2.0 * PI / 3.0, 2.0 * PI / 3.0, 2.0 * PI / 3.0, PI / 4.0, PI / 4.0, PI / 4.0, PI / 4.0, PI / 4.0];
    let b = sh_basis(n.normalize_or(Vec3::Y));
    let mut e = Vec3::ZERO;
    for i in 0..9 {
        e += sh[i] * (band[i] * b[i]);
    }
    (e / PI).max(Vec3::ZERO)
}

/// The diffuse cube of an environment.
pub fn diffuse_cube(env: &CubeMap) -> CubeMap {
    // 32² texels are plenty for 9 coefficients.
    let source = if env.size > DIFFUSE_SIZE { env.resized(DIFFUSE_SIZE) } else { env.clone() };
    let sh = sh9_project(&source);
    CubeMap::from_fn(DIFFUSE_SIZE, |n| sh9_diffuse(&sh, n))
}

/// Unity's Gradient ambient as an environment: sky colour above, equator
/// colour at the horizon, ground colour below, blended by height.
pub fn gradient_radiance(sky: Vec3, equator: Vec3, ground: Vec3, dir: Vec3) -> Vec3 {
    let y = dir.normalize_or(Vec3::Y).y;
    if y >= 0.0 { equator.lerp(sky, y) } else { equator.lerp(ground, -y) }
}

/// The diffuse cube of Unity's Gradient ambient.
pub fn gradient_diffuse(sky: Vec3, equator: Vec3, ground: Vec3) -> CubeMap {
    let env = CubeMap::from_fn(DIFFUSE_SIZE, |d| gradient_radiance(sky, equator, ground, d));
    diffuse_cube(&env)
}

/// Van der Corput radical inverse (base 2).
fn radical_inverse(mut bits: u32) -> f32 {
    bits = bits.rotate_right(16);
    bits = ((bits & 0x5555_5555) << 1) | ((bits & 0xAAAA_AAAA) >> 1);
    bits = ((bits & 0x3333_3333) << 2) | ((bits & 0xCCCC_CCCC) >> 2);
    bits = ((bits & 0x0F0F_0F0F) << 4) | ((bits & 0xF0F0_F0F0) >> 4);
    bits = ((bits & 0x00FF_00FF) << 8) | ((bits & 0xFF00_FF00) >> 8);
    bits as f32 * 2.328_306_4e-10
}

/// GGX's normal distribution D(h) at `alpha` (roughness²).
fn ggx_d(n_dot_h: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    a2 / (std::f32::consts::PI * d * d).max(1e-12)
}

/// One importance sample in the texel's tangent space: the light direction
/// (z = normal), its weight n·l and the source mip level to read.
#[derive(Clone, Copy)]
struct LobeSample {
    l: Vec3,
    n_dot_l: f32,
    lod: f32,
}

/// The GGX lobe at perceptual roughness `roughness` as samples, with the
/// source level each one reads (its solid angle against a texel's).
fn lobe_samples(roughness: f32, count: u32, base_size: u32, max_lod: f32) -> Vec<LobeSample> {
    let alpha = (roughness * roughness).max(1e-4);
    let texel_angle = 4.0 * std::f32::consts::PI / (6.0 * (base_size * base_size) as f32);
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let (u, v) = (i as f32 / count as f32, radical_inverse(i));
        let phi = std::f32::consts::TAU * u;
        let cos_theta = ((1.0 - v) / (1.0 + (alpha * alpha - 1.0) * v)).max(0.0).sqrt();
        let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
        let h = Vec3::new(sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta);
        // V = N: L = reflect(-N, H).
        let l = 2.0 * h.z * h - Vec3::Z;
        if l.z <= 0.0 {
            continue;
        }
        // pdf(L) = D · (n·h) / (4 v·h), and n·h = v·h when V = N.
        let pdf = ggx_d(h.z, alpha) / 4.0;
        let sample_angle = 1.0 / (count as f32 * pdf).max(1e-12);
        let lod = (0.5 * (sample_angle / texel_angle).log2() + 1.0).clamp(0.0, max_lod);
        out.push(LobeSample { l, n_dot_l: l.z, lod });
    }
    out
}

/// Sample a mip chain at a fractional level (linear between two levels).
fn sample_chain(chain: &[CubeMap], dir: Vec3, lod: f32) -> Vec3 {
    let max = (chain.len() - 1) as f32;
    let lod = lod.clamp(0.0, max);
    let lo = lod.floor() as usize;
    let hi = (lo + 1).min(chain.len() - 1);
    let t = lod - lo as f32;
    if t <= 0.0 || lo == hi {
        return chain[lo].sample(dir);
    }
    chain[lo].sample(dir).lerp(chain[hi].sample(dir), t)
}

/// The specular mip chain of `env` (level 0 is `env` itself): `env.size`
/// down to 1 × 1, level `m` filtered at perceptual roughness m / (levels - 1).
pub fn specular_levels(env: &CubeMap, samples: u32) -> Vec<CubeMap> {
    let chain = env.mip_chain();
    let levels = chain.len();
    let mut out = vec![env.clone()];
    for m in 1..levels {
        let roughness = m as f32 / (levels - 1) as f32;
        let lobe = lobe_samples(roughness, samples, env.size, (levels - 1) as f32);
        let size = chain[m].size;
        let chain = &chain;
        let lobe = &lobe;
        out.push(CubeMap::from_fn(size, move |n| {
            // A frame around the normal.
            let up = if n.z.abs() < 0.999 { Vec3::Z } else { Vec3::X };
            let tx = up.cross(n).normalize();
            let ty = n.cross(tx);
            let (mut sum, mut weight) = (Vec3::ZERO, 0.0);
            for s in lobe {
                let l = tx * s.l.x + ty * s.l.y + n * s.l.z;
                sum += sample_chain(chain, l, s.lod) * s.n_dot_l;
                weight += s.n_dot_l;
            }
            if weight > 0.0 { sum / weight } else { sample_chain(chain, n, 0.0) }
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uniform_environment_lights_with_its_own_radiance() {
        let c = Vec3::new(0.2, 0.5, 1.5);
        let env = CubeMap::from_fn(16, |_| c);
        let diffuse = diffuse_cube(&env);
        assert_eq!(diffuse.size, DIFFUSE_SIZE);
        for d in [Vec3::Y, Vec3::NEG_Y, Vec3::X, Vec3::new(0.3, -0.4, 0.8).normalize()] {
            let v = diffuse.sample(d);
            assert!((v - c).abs().max_element() < 0.02 * c.max_element(), "{d}: {v}");
        }
        // Rough levels of a uniform map stay uniform.
        let spec = specular_levels(&env, 32);
        assert_eq!(spec.len(), 5);
        for level in &spec {
            assert!((level.sample(Vec3::new(0.2, 0.9, -0.1)) - c).abs().max_element() < 1e-3);
        }
    }

    #[test]
    fn a_sky_above_lights_up_facing_normals() {
        // Radiance 1 above the horizon, 0 below: up sees all of it, down
        // none, sideways half (by symmetry).
        let env = CubeMap::from_fn(32, |d| if d.y > 0.0 { Vec3::ONE } else { Vec3::ZERO });
        let sh = sh9_project(&env);
        let up = sh9_diffuse(&sh, Vec3::Y).x;
        let down = sh9_diffuse(&sh, Vec3::NEG_Y).x;
        let side = sh9_diffuse(&sh, Vec3::X).x;
        assert!((0.9..=1.1).contains(&up), "up {up}");
        assert!(down < 0.1, "down {down}");
        assert!((side - 0.5).abs() < 0.05, "side {side}");
    }

    #[test]
    fn gradient_ambient_values() {
        let (sky, equator, ground) = (Vec3::new(0.2, 0.4, 1.0), Vec3::splat(0.5), Vec3::new(0.3, 0.2, 0.1));
        assert_eq!(gradient_radiance(sky, equator, ground, Vec3::Y), sky);
        assert_eq!(gradient_radiance(sky, equator, ground, Vec3::NEG_Y), ground);
        assert_eq!(gradient_radiance(sky, equator, ground, Vec3::X), equator);
        let d = gradient_diffuse(sky, equator, ground);
        let up = d.sample(Vec3::Y);
        let down = d.sample(Vec3::NEG_Y);
        let side = d.sample(Vec3::Z);
        // Up leans to the sky's blue, down to the ground's brown, the side sits between.
        assert!(up.z > side.z && side.z > down.z, "{up} {side} {down}");
        assert!(down.x > down.z && up.z > up.x);
        // Turning round the up axis changes nothing.
        assert!((d.sample(Vec3::X) - d.sample(Vec3::NEG_Z)).abs().max_element() < 1e-3);
        // One colour everywhere is that colour.
        let flat = gradient_diffuse(equator, equator, equator);
        assert!((flat.sample(Vec3::new(0.6, 0.3, -0.2)) - equator).abs().max_element() < 0.01);
    }

    #[test]
    fn rougher_levels_spread_a_bright_spot() {
        // A small bright patch toward +X: the sharp level shows it only
        // there, the rough ones spread it toward the side.
        let env = CubeMap::from_fn(32, |d| if d.x > 0.95 { Vec3::splat(50.0) } else { Vec3::splat(0.1) });
        let spec = specular_levels(&env, 64);
        assert_eq!(spec.iter().map(|l| l.size).collect::<Vec<_>>(), vec![32, 16, 8, 4, 2, 1]);
        let aside = Vec3::new(0.8, 0.6, 0.0).normalize();
        let sharp = spec[0].sample(aside).x;
        let rough = spec[3].sample(aside).x;
        assert!(rough > sharp, "{sharp} -> {rough}");
        assert!(spec[1].sample(Vec3::X).x > spec[4].sample(Vec3::X).x, "the peak fades with roughness");
        for level in &spec {
            assert!(level.texels.iter().all(|t| t.is_finite()));
        }
    }
}
