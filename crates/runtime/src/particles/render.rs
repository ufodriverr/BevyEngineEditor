//! Building a system's mesh: one quad per particle (Billboard, Stretched,
//! Horizontal or Vertical), coloured, sized, turned and given its texture
//! sheet frame, into reused buffers (`RibbonBuffers`, swapped into the mesh).
//! Render Mode Mesh copies a mesh per particle instead (`mesh_particles.rs`).
//! Only Sort Mode ▸ By Distance sorts (and not with Additive blending, where
//! order doesn't matter); the particle list is already in birth order.

use bevy::prelude::*;

use super::modules::*;
use super::sim::{ParticleSim, SALT_SHEET, SALT_SHEET_ROW, SALT_SHEET_START, appearance, hash01};
use crate::effects::RibbonBuffers;

/// The camera particles are drawn for.
#[derive(Clone, Copy, Debug)]
pub struct ParticleCamera {
    pub position: Vec3,
    pub rotation: Quat,
    /// Twice the tangent of half the vertical field of view (a perspective
    /// camera): the view's height at distance 1, for the screen size limits.
    pub height_at_unit_distance: Option<f32>,
}

/// One quad's texture rectangle (u0, v0, u1, v1).
#[inline]
pub(crate) fn sheet_uv(ps: &ParticleSystem, seed: u32, t: f32) -> [f32; 4] {
    let tsa = &ps.texture_sheet_animation;
    if !tsa.enabled {
        return [0.0, 0.0, 1.0, 1.0];
    }
    let tx = tsa.tiles_x.max(1);
    let ty = tsa.tiles_y.max(1);
    let (frames, row) = match tsa.animation {
        SheetAnimation::WholeSheet => (tx * ty, 0),
        SheetAnimation::SingleRow => {
            let row = if tsa.random_row { ((hash01(seed, SALT_SHEET_ROW) * ty as f32) as u32).min(ty - 1) } else { tsa.row_index.min(ty - 1) };
            (tx, row)
        }
    };
    let f = tsa.frame_over_time.evaluate(t, hash01(seed, SALT_SHEET)) * tsa.cycles.max(0.0);
    let start = tsa.start_frame.evaluate(0.0, hash01(seed, SALT_SHEET_START));
    let index = ((f * frames as f32).floor() + start.floor()) as i64;
    let index = index.rem_euclid(frames as i64) as u32;
    let (col, row) = match tsa.animation {
        SheetAnimation::WholeSheet => (index % tx, index / tx),
        SheetAnimation::SingleRow => (index, row),
    };
    let (w, h) = (1.0 / tx as f32, 1.0 / ty as f32);
    [col as f32 * w, row as f32 * h, (col + 1) as f32 * w, (row + 1) as f32 * h]
}

/// Fill `buffers` with the particles' quads (world space) for `camera`;
/// `order` is scratch for sorting. Returns the number of quads.
pub fn build_particle_mesh(
    sim: &ParticleSim,
    ps: &ParticleSystem,
    camera: &ParticleCamera,
    order: &mut Vec<(f32, u32)>,
    buffers: &mut RibbonBuffers,
) -> usize {
    buffers.clear();
    let particles = sim.particles();
    let s2w = sim.sim_to_world();
    let r = &ps.renderer;
    let n = particles.len();
    draw_order(sim, ps, camera.position, order);

    let cam_right = camera.rotation * Vec3::X;
    let cam_up = camera.rotation * Vec3::Y;
    let normal = (camera.rotation * Vec3::Z).to_array();
    let flat_right = Vec3::new(cam_right.x, 0.0, cam_right.z).normalize_or(Vec3::X);
    let k = r.intensity.max(0.0);
    let premultiplied = r.blend == ParticleBlend::Premultiplied;
    let clamp_size = camera.height_at_unit_distance.filter(|_| r.min_particle_size > 0.0 || r.max_particle_size < 10.0);
    let luts = sim.luts();
    buffers.positions.reserve(n * 4);
    buffers.colors.reserve(n * 4);
    buffers.uvs.reserve(n * 4);
    buffers.normals.reserve(n * 4);
    buffers.indices.reserve(n * 6);

    let mut quads = 0u32;
    for &(_, i) in order.iter() {
        let p = &particles[i as usize];
        if !p.alive() {
            continue;
        }
        let (color, size) = appearance(p, ps, luts);
        let world = s2w.transform_point3(p.position);
        let (mut hx, mut hy) = (size.x * 0.5, size.y * 0.5);
        if let Some(per_unit) = clamp_size {
            let view_height = (world - camera.position).length().max(1e-4) * per_unit;
            let frac = (hx.max(hy) * 2.0) / view_height;
            if frac > 0.0 {
                let clamped = frac.clamp(r.min_particle_size.max(0.0), r.max_particle_size.max(r.min_particle_size));
                let s = clamped / frac;
                hx *= s;
                hy *= s;
            }
        }
        if hx <= 0.0 && hy <= 0.0 {
            continue;
        }
        let (right, up) = match r.render_mode {
            RenderMode::Billboard => (cam_right, cam_up),
            RenderMode::HorizontalBillboard => (Vec3::X, Vec3::NEG_Z),
            RenderMode::VerticalBillboard => (flat_right, Vec3::Y),
            // (Mesh particles are built by `build_mesh_particles`; a mesh not
            // loaded yet shows as billboards.)
            RenderMode::Mesh => (cam_right, cam_up),
            RenderMode::StretchedBillboard => {
                let v = s2w.transform_vector3(p.total_velocity);
                let speed = v.length();
                if speed > 1e-5 {
                    let axis = v / speed;
                    let to_cam = (camera.position - world).normalize_or(camera.rotation * Vec3::Z);
                    let side = axis.cross(to_cam).normalize_or(cam_right);
                    hy = 0.5 * (size.y * r.length_scale + speed * r.speed_scale);
                    (side, axis)
                } else {
                    (cam_right, cam_up)
                }
            }
        };
        // Spin (not for stretched quads, which point along their motion).
        let (right, up) = if p.rotation.z != 0.0 && r.render_mode != RenderMode::StretchedBillboard {
            let (s, c) = p.rotation.z.sin_cos();
            (right * c + up * s, up * c - right * s)
        } else {
            (right, up)
        };
        let (rv, uv) = (right * hx, up * hy);
        buffers.positions.push((world - rv - uv).to_array());
        buffers.positions.push((world + rv - uv).to_array());
        buffers.positions.push((world + rv + uv).to_array());
        buffers.positions.push((world - rv + uv).to_array());
        let a = color.alpha.clamp(0.0, 1.0);
        let m = if premultiplied { k * a } else { k };
        let rgba = [color.red * m, color.green * m, color.blue * m, a];
        buffers.colors.extend_from_slice(&[rgba; 4]);
        let [u0, v0, u1, v1] = sheet_uv(ps, p.seed, p.life_t());
        buffers.uvs.extend_from_slice(&[[u0, v1], [u1, v1], [u1, v0], [u0, v0]]);
        buffers.normals.extend_from_slice(&[normal; 4]);
        let b = quads * 4;
        buffers.indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
        quads += 1;
    }
    quads as usize
}

/// The order particles are drawn in (`order`: (key, index)): By Distance
/// back to front (not with Additive blending, where order doesn't matter),
/// Oldest in Front, or birth order (the youngest on top).
pub(crate) fn draw_order(sim: &ParticleSim, ps: &ParticleSystem, camera: Vec3, order: &mut Vec<(f32, u32)>) {
    let particles = sim.particles();
    let s2w = sim.sim_to_world();
    let r = &ps.renderer;
    order.clear();
    let n = particles.len();
    let by_distance = r.sort_mode == SortMode::ByDistance && r.blend != ParticleBlend::Additive;
    if by_distance {
        order.extend(particles.iter().enumerate().map(|(i, p)| ((s2w.transform_point3(p.position) - camera).length_squared(), i as u32)));
        order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    } else if r.sort_mode == SortMode::OldestInFront {
        // The oldest (first born) drawn last.
        order.extend((0..n as u32).rev().map(|i| (0.0, i)));
    } else {
        order.extend((0..n as u32).map(|i| (0.0, i)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::MinMaxCurve;
    use crate::particles::sim::{ParticleAction, StepContext};

    fn camera() -> ParticleCamera {
        ParticleCamera { position: Vec3::new(0.0, 0.0, 10.0), rotation: Quat::IDENTITY, height_at_unit_distance: Some(1.0) }
    }

    #[test]
    fn one_quad_per_particle_reusing_the_buffers() {
        let mut ps = ParticleSystem::default();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        let mut sim = ParticleSim::new(&ps, 1);
        sim.apply(&ps, ParticleAction::Emit(10));
        let cx = StepContext::at_origin(&ps);
        sim.step(&ps, &cx, 0.016);
        let (mut order, mut buffers) = (Vec::new(), RibbonBuffers::default());
        assert_eq!(build_particle_mesh(&sim, &ps, &camera(), &mut order, &mut buffers), 10);
        assert_eq!((buffers.positions.len(), buffers.indices.len(), buffers.uvs.len(), buffers.colors.len()), (40, 60, 40, 40));
        let cap = buffers.positions.capacity();
        build_particle_mesh(&sim, &ps, &camera(), &mut order, &mut buffers);
        assert_eq!(buffers.positions.capacity(), cap, "no new memory for the same count");
        // A quad is the particle's size (1) facing the camera.
        let q = &buffers.positions[0..4];
        let w = Vec3::from(q[1]) - Vec3::from(q[0]);
        assert!((w.length() - 1.0).abs() < 1e-4 && w.z.abs() < 1e-6, "{w}");
    }

    #[test]
    fn screen_size_limits_and_sorting() {
        let mut ps = ParticleSystem::default();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.shape.enabled = false;
        ps.main.start_speed = MinMaxCurve::Constant(0.0);
        ps.main.start_size = MinMaxCurve::Constant(100.0);
        ps.renderer.max_particle_size = 0.1;
        let mut sim = ParticleSim::new(&ps, 2);
        sim.apply(&ps, ParticleAction::Emit(1));
        sim.step(&ps, &StepContext::at_origin(&ps), 0.016);
        let (mut order, mut buffers) = (Vec::new(), RibbonBuffers::default());
        build_particle_mesh(&sim, &ps, &camera(), &mut order, &mut buffers);
        let width = (Vec3::from(buffers.positions[1]) - Vec3::from(buffers.positions[0])).length();
        // 10 units away, the view is 10 high: at most a tenth of it.
        assert!((width - 1.0).abs() < 1e-3, "{width}");
        // By Distance sorts back to front.
        ps.renderer.sort_mode = SortMode::ByDistance;
        ps.renderer.max_particle_size = 0.5;
        ps.main.simulation_space = SimulationSpace::World;
        let mut sim = ParticleSim::new(&ps, 3);
        let near = bevy::math::Affine3A::from_translation(Vec3::new(0.0, 0.0, 5.0));
        sim.apply(&ps, ParticleAction::Emit(1));
        sim.step(&ps, &StepContext::new(&ps, near, Vec3::ONE, Vec3::ZERO, &[]), 0.016);
        sim.apply(&ps, ParticleAction::Emit(1));
        sim.step(&ps, &StepContext::at_origin(&ps), 0.016);
        build_particle_mesh(&sim, &ps, &camera(), &mut order, &mut buffers);
        assert_eq!(order.iter().map(|o| o.1).collect::<Vec<_>>(), vec![1, 0], "the far one first");
    }

    #[test]
    fn texture_sheet_frames_walk_the_grid() {
        let mut ps = ParticleSystem::default();
        ps.texture_sheet_animation.enabled = true;
        ps.texture_sheet_animation.tiles_x = 2;
        ps.texture_sheet_animation.tiles_y = 2;
        assert_eq!(sheet_uv(&ps, 1, 0.0), [0.0, 0.0, 0.5, 0.5], "frame 0: top left");
        assert_eq!(sheet_uv(&ps, 1, 0.3), [0.5, 0.0, 1.0, 0.5], "frame 1");
        assert_eq!(sheet_uv(&ps, 1, 0.6), [0.0, 0.5, 0.5, 1.0], "frame 2: next row");
        ps.texture_sheet_animation.animation = SheetAnimation::SingleRow;
        ps.texture_sheet_animation.random_row = false;
        ps.texture_sheet_animation.row_index = 1;
        assert_eq!(sheet_uv(&ps, 1, 0.6), [0.5, 0.5, 1.0, 1.0], "row 1, frame 1 of 2");
    }
}
