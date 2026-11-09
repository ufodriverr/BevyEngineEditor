//! Unity's procedural skybox (`Skybox/Procedural`), evaluated on the CPU
//! into a cube map: a two-sample O'Neil atmospheric scattering for the
//! sky, the ground colour under the horizon, and the sun disk (Simple or
//! High Quality) toward the scene's sun. Same constants and steps as
//! Unity's shader, so the same settings give the same sky; values are
//! linear (Unity's linear colour space).

use bevy::math::Vec3;

/// The sun disk (Unity's Sun setting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SunDiskMode {
    None,
    Simple,
    HighQuality,
}

/// The procedural sky's settings as plain numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProceduralParams {
    pub sun_disk: SunDiskMode,
    pub sun_size: f32,
    pub sun_size_convergence: f32,
    pub atmosphere_thickness: f32,
    /// Sky tint in sRGB gamma space (Unity uses it that way: 0.5 grey is neutral).
    pub sky_tint_gamma: Vec3,
    /// Ground colour, linear.
    pub ground_linear: Vec3,
    pub exposure: f32,
}

/// The sun as the sky sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunInput {
    /// Unit vector toward the sun (the light's backward direction).
    pub to_sun: Vec3,
    /// The light's colour, linear (its intensity doesn't matter: Unity
    /// normalizes it for the disk).
    pub color: Vec3,
}

const OUTER_RADIUS: f32 = 1.025;
const INNER_RADIUS: f32 = 1.0;
const CAMERA_HEIGHT: f32 = 0.0001;
const MIE: f32 = 0.0010;
const SUN_BRIGHTNESS: f32 = 20.0;
const MAX_SCATTER: f32 = 50.0;
const HD_SUNDISK_INTENSITY: f32 = 15.0;
const SIMPLE_SUNDISK_INTENSITY: f32 = 27.0;
const SUN_SCALE: f32 = 400.0 * SUN_BRIGHTNESS;
const KM_ESUN: f32 = MIE * SUN_BRIGHTNESS;
const KM_4PI: f32 = MIE * 4.0 * std::f32::consts::PI;
const SCALE: f32 = 1.0 / (OUTER_RADIUS - 1.0);
const SCALE_DEPTH: f32 = 0.25;
const SCALE_OVER_SCALE_DEPTH: f32 = SCALE / SCALE_DEPTH;
const SAMPLES: usize = 2;
const MIE_G: f32 = -0.990;
const MIE_G2: f32 = 0.9801;
const SKY_GROUND_THRESHOLD: f32 = 0.02;
const DEFAULT_SCATTERING_WAVELENGTH: Vec3 = Vec3::new(0.65, 0.57, 0.475);
const SCATTERING_WAVELENGTH_RANGE: Vec3 = Vec3::new(0.15, 0.15, 0.15);

fn scale(cos: f32) -> f32 {
    let x = 1.0 - cos;
    0.25 * (-0.00287 + x * (0.459 + x * (3.83 + x * (-6.80 + x * 5.25)))).exp()
}

fn rayleigh_phase(eye_cos2: f32) -> f32 {
    0.75 + 0.75 * eye_cos2
}

fn mie_phase(p: &ProceduralParams, eye_cos: f32, eye_cos2: f32) -> f32 {
    let mut temp = 1.0 + MIE_G2 - 2.0 * MIE_G * eye_cos;
    temp = temp.max(0.0).powf(p.sun_size.max(0.0).powf(0.65) * 10.0);
    temp = temp.max(1.0e-4);
    1.5 * ((1.0 - MIE_G2) / (2.0 + MIE_G2)) * (1.0 + eye_cos2) / temp
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sun_attenuation(p: &ProceduralParams, light: Vec3, ray: Vec3) -> f32 {
    match p.sun_disk {
        SunDiskMode::Simple => {
            let dist = (light - ray).length();
            let spot = 1.0 - smoothstep(0.0, p.sun_size, dist);
            spot * spot
        }
        _ => {
            let focused = light.dot(ray).clamp(0.0, 1.0).powf(p.sun_size_convergence);
            mie_phase(p, -focused, focused * focused)
        }
    }
}

/// The sky's linear radiance toward `dir` (a unit vector), in the units of
/// Unity's skybox (1.0 shows as white at Bevy's default exposure once
/// multiplied by `lighting::LUMINANCE_UNIT`).
pub fn procedural_sky(p: &ProceduralParams, sun: Option<&SunInput>, dir: Vec3) -> Vec3 {
    let eye = dir.normalize_or(Vec3::Y);
    // No sun: Unity's _WorldSpaceLightPos0 and _LightColor0 are zero.
    let (light, light_color) = sun.map_or((Vec3::ZERO, Vec3::ZERO), |s| (s.to_sun.normalize_or_zero(), s.color));

    let rayleigh = 0.0025 * p.atmosphere_thickness.max(0.0).powf(2.5);
    let tint = p.sky_tint_gamma.clamp(Vec3::ZERO, Vec3::ONE);
    // lerp(wavelength - range, wavelength + range, 1 - tint), as Unity.
    let wavelength = (DEFAULT_SCATTERING_WAVELENGTH - SCATTERING_WAVELENGTH_RANGE) + 2.0 * SCATTERING_WAVELENGTH_RANGE * (Vec3::ONE - tint);
    let inv_wavelength = Vec3::ONE / wavelength.powf(4.0);
    let kr_esun = rayleigh * SUN_BRIGHTNESS;
    let kr_4pi = rayleigh * 4.0 * std::f32::consts::PI;
    let camera = Vec3::new(0.0, INNER_RADIUS + CAMERA_HEIGHT, 0.0);
    let extinction = inv_wavelength * kr_4pi + Vec3::splat(KM_4PI);

    let (c_in, c_out) = if eye.y >= 0.0 {
        // Sky.
        let far = (OUTER_RADIUS * OUTER_RADIUS + INNER_RADIUS * INNER_RADIUS * eye.y * eye.y - INNER_RADIUS * INNER_RADIUS).sqrt()
            - INNER_RADIUS * eye.y;
        let height = INNER_RADIUS + CAMERA_HEIGHT;
        let depth = (SCALE_OVER_SCALE_DEPTH * -CAMERA_HEIGHT).exp();
        let start_angle = eye.dot(camera) / height;
        let start_offset = depth * scale(start_angle);
        let sample_length = far / SAMPLES as f32;
        let scaled_length = sample_length * SCALE;
        let sample_ray = eye * sample_length;
        let mut sample_point = camera + sample_ray * 0.5;
        let mut front = Vec3::ZERO;
        for _ in 0..SAMPLES {
            let height = sample_point.length();
            let depth = (SCALE_OVER_SCALE_DEPTH * (INNER_RADIUS - height)).exp();
            let light_angle = light.dot(sample_point) / height;
            let camera_angle = eye.dot(sample_point) / height;
            let scatter = start_offset + depth * (scale(light_angle) - scale(camera_angle));
            let attenuate = (-extinction * scatter.clamp(0.0, MAX_SCATTER)).exp();
            front += attenuate * (depth * scaled_length);
            sample_point += sample_ray;
        }
        (front * (inv_wavelength * kr_esun), front * KM_ESUN)
    } else {
        // Ground.
        let far = -CAMERA_HEIGHT / eye.y.min(-0.001);
        let pos = camera + far * eye;
        let depth = (-CAMERA_HEIGHT * (1.0 / SCALE_DEPTH)).exp();
        let camera_angle = (-eye).dot(pos);
        let light_angle = light.dot(pos);
        let camera_scale = scale(camera_angle);
        let light_scale = scale(light_angle);
        let camera_offset = depth * camera_scale;
        let temp = light_scale + camera_scale;
        let scaled_length = far * SCALE;
        let sample_point = camera + eye * far * 0.5;
        let height = sample_point.length();
        let depth = (SCALE_OVER_SCALE_DEPTH * (INNER_RADIUS - height)).exp();
        let scatter = depth * temp - camera_offset;
        let attenuate = (-extinction * scatter.clamp(0.0, MAX_SCATTER)).exp();
        let front = attenuate * (depth * scaled_length);
        (front * (inv_wavelength * kr_esun + Vec3::splat(KM_ESUN)), attenuate.clamp(Vec3::ZERO, Vec3::ONE))
    };

    let ground = p.exposure * (c_in + p.ground_linear * c_out);
    let eye_cos = light.dot(-eye);
    let sky = p.exposure * (c_in * rayleigh_phase(eye_cos * eye_cos));
    // In Unity's fragment shader y > 0 is the ground (it uses -eyeRay).
    let y = -eye.y / SKY_GROUND_THRESHOLD;
    let mut color = sky.lerp(ground, y.clamp(0.0, 1.0));
    if y < 0.0 && p.sun_disk != SunDiskMode::None {
        let light_intensity = light_color.length().clamp(0.25, 1.0);
        let sun_color = match p.sun_disk {
            SunDiskMode::Simple => SIMPLE_SUNDISK_INTENSITY * (c_out * SUN_SCALE).clamp(Vec3::ZERO, Vec3::ONE) * light_color / light_intensity,
            _ => HD_SUNDISK_INTENSITY * c_out.clamp(Vec3::ZERO, Vec3::ONE) * light_color / light_intensity,
        };
        color += sun_color * sun_attenuation(p, light, eye);
    }
    color.max(Vec3::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unity_default() -> ProceduralParams {
        ProceduralParams {
            sun_disk: SunDiskMode::HighQuality,
            sun_size: 0.04,
            sun_size_convergence: 5.0,
            atmosphere_thickness: 1.0,
            sky_tint_gamma: Vec3::splat(0.5),
            ground_linear: Vec3::new(0.369, 0.349, 0.341).powf(2.2),
            exposure: 1.3,
        }
    }

    #[test]
    fn a_noon_sky_is_blue_above_and_ground_coloured_below() {
        let p = unity_default();
        let sun = SunInput { to_sun: Vec3::new(0.3, 0.9, 0.2).normalize(), color: Vec3::ONE };
        let zenith = procedural_sky(&p, Some(&sun), Vec3::Y);
        assert!(zenith.z > zenith.x && zenith.z > 0.05, "blue sky: {zenith}");
        let below = procedural_sky(&p, Some(&sun), Vec3::NEG_Y);
        assert!(below.x > 0.0 && below.is_finite(), "ground: {below}");
        assert!((below.x - below.z).abs() < below.x, "the ground is not blue: {below}");
        // Toward the sun is far brighter than away from it (the disk).
        let at_sun = procedural_sky(&p, Some(&sun), sun.to_sun);
        let away = procedural_sky(&p, Some(&sun), Vec3::new(-0.3, 0.3, -0.2).normalize());
        assert!(at_sun.length() > 10.0 * away.length(), "{at_sun} vs {away}");
    }

    #[test]
    fn no_sun_no_disk_and_no_atmosphere_is_black() {
        let mut p = unity_default();
        for dir in [Vec3::Y, Vec3::X, Vec3::new(0.0, -0.01, 1.0).normalize(), Vec3::NEG_Y] {
            assert!(procedural_sky(&p, None, dir).is_finite());
        }
        p.sun_disk = SunDiskMode::None;
        let sun = SunInput { to_sun: Vec3::Y, color: Vec3::ONE };
        let at_sun = procedural_sky(&p, Some(&sun), Vec3::Y);
        p.sun_disk = SunDiskMode::Simple;
        assert!(procedural_sky(&p, Some(&sun), Vec3::Y).length() > at_sun.length(), "the simple disk adds light");
        p.atmosphere_thickness = 0.0;
        p.sun_disk = SunDiskMode::None;
        assert!(procedural_sky(&p, Some(&sun), Vec3::new(0.0, 0.5, 0.5).normalize()).length() < 1e-4, "no air, no sky");
    }

    #[test]
    fn exposure_scales_the_sky() {
        // (Unity's sun disk is not scaled by the exposure: left out here.)
        let mut p = ProceduralParams { sun_disk: SunDiskMode::None, ..unity_default() };
        let sun = SunInput { to_sun: Vec3::new(0.0, 0.5, 0.8).normalize(), color: Vec3::ONE };
        let d = Vec3::new(0.5, 0.4, -0.3).normalize();
        let a = procedural_sky(&p, Some(&sun), d);
        p.exposure *= 2.0;
        let b = procedural_sky(&p, Some(&sun), d);
        assert!((b - 2.0 * a).length() < 1e-4, "{a} {b}");
    }
}
