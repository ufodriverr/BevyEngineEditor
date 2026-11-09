//! Renderer ▸ Render Mode Mesh: a copy of a mesh per particle, placed,
//! sized and turned (its 3D rotation), coloured through its vertex colours
//! and lit by the system's (lit) material. All of a system's copies go into
//! its one mesh (one draw call), rebuilt each simulated frame into reused
//! buffers: about 1000 cubes (24 vertices each) cost ~0.2 ms a frame.
//!
//! The mesh is a primitive (Cube, Sphere, Quad, Capsule) or a model's mesh
//! ([`ParticleMeshKind::Asset`]); its vertices are read once into a
//! [`ParticleMeshSource`] when the Renderer's mesh changes or the file
//! finishes loading.

use bevy::math::{Affine3A, Mat3};
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;

use super::modules::*;
use super::render::{ParticleCamera, draw_order, sheet_uv};
use super::sim::{ParticleSim, appearance};
use crate::effects::RibbonBuffers;

/// Vertices a mesh particle's mesh may have at most (a bigger model is refused).
pub const MAX_SOURCE_VERTICES: usize = 20_000;
/// Vertices a system's mesh particles make at most a frame (the rest of the
/// particles are not drawn).
pub const MAX_MESH_PARTICLE_VERTICES: usize = 2_000_000;

/// A mesh read for mesh particles: its triangles' vertices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParticleMeshSource {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
}

impl ParticleMeshSource {
    /// A built-in mesh (`None` for Asset: that one is loaded).
    pub fn primitive(kind: ParticleMeshKind) -> Option<Self> {
        let mesh = match kind {
            ParticleMeshKind::Cube => Mesh::from(Cuboid::new(1.0, 1.0, 1.0)),
            // Low-poly: there may be a thousand of them.
            ParticleMeshKind::Sphere => Sphere::new(0.5).mesh().uv(16, 10),
            ParticleMeshKind::Quad => Mesh::from(Rectangle::new(1.0, 1.0)),
            ParticleMeshKind::Capsule => Capsule3d::new(0.5, 1.0).mesh().longitudes(12).latitudes(6).build(),
            ParticleMeshKind::Asset => return None,
        };
        Self::from_mesh(&mesh).ok()
    }

    /// Read a mesh's triangles (positions, normals, UVs).
    pub fn from_mesh(mesh: &Mesh) -> Result<Self, String> {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return Err(format!("its topology is {:?}; mesh particles need triangles", mesh.primitive_topology()));
        }
        let positions: Vec<Vec3> = match mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION) {
            Ok(Some(VertexAttributeValues::Float32x3(v))) => v.iter().map(|p| Vec3::from_array(*p)).collect(),
            Ok(_) => return Err("it has no vertex positions".into()),
            Err(_) => return Err("its data is on the GPU only (load it with main-world access)".into()),
        };
        if positions.len() > MAX_SOURCE_VERTICES {
            return Err(format!("it has {} vertices; mesh particles take {MAX_SOURCE_VERTICES} at most", positions.len()));
        }
        let normals: Vec<Vec3> = match mesh.try_attribute_option(Mesh::ATTRIBUTE_NORMAL) {
            Ok(Some(VertexAttributeValues::Float32x3(v))) if v.len() == positions.len() => v.iter().map(|n| Vec3::from_array(*n)).collect(),
            // No normals: pointing out from the centre (fine for round debris).
            _ => positions.iter().map(|p| p.normalize_or(Vec3::Y)).collect(),
        };
        let uvs: Vec<Vec2> = match mesh.try_attribute_option(Mesh::ATTRIBUTE_UV_0) {
            Ok(Some(VertexAttributeValues::Float32x2(v))) if v.len() == positions.len() => v.iter().map(|uv| Vec2::from_array(*uv)).collect(),
            _ => vec![Vec2::ZERO; positions.len()],
        };
        let indices: Vec<u32> = match mesh.try_indices_option() {
            Ok(Some(Indices::U32(v))) => v.clone(),
            Ok(Some(Indices::U16(v))) => v.iter().map(|i| *i as u32).collect(),
            _ => (0..positions.len() as u32).collect(),
        };
        if indices.iter().any(|i| *i as usize >= positions.len()) {
            return Err("its indices point past its vertices".into());
        }
        Ok(Self { positions, normals, uvs, indices })
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }
}

/// The asset path a Mesh Asset loads: a model file's first mesh unless the
/// path names one (`#Mesh0/Primitive0`).
pub fn mesh_asset_path(path: &str) -> String {
    let path = path.trim();
    let lower = path.to_ascii_lowercase();
    if !path.contains('#') && (lower.ends_with(".glb") || lower.ends_with(".gltf")) { format!("{path}#Mesh0/Primitive0") } else { path.to_string() }
}

/// A particle's turn: its rotation (radians X / Y / Z) applied Z, then X,
/// then Y (Unity's order).
#[inline]
pub fn particle_rotation(r: Vec3) -> Quat {
    Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)
}

/// Fill `buffers` with a copy of `source` per particle (world space), in
/// draw order; `order` is scratch. Returns the number of particles drawn.
pub fn build_mesh_particles(
    sim: &ParticleSim,
    ps: &ParticleSystem,
    source: &ParticleMeshSource,
    camera: &ParticleCamera,
    order: &mut Vec<(f32, u32)>,
    buffers: &mut RibbonBuffers,
) -> usize {
    buffers.clear();
    let particles = sim.particles();
    let s2w = sim.sim_to_world();
    let r = &ps.renderer;
    draw_order(sim, ps, camera.position, order);
    let verts = source.positions.len();
    if verts == 0 {
        return 0;
    }
    let k = r.intensity.max(0.0);
    let premultiplied = r.blend == ParticleBlend::Premultiplied;
    let luts = sim.luts();
    let room = (MAX_MESH_PARTICLE_VERTICES / verts).min(particles.len());
    buffers.positions.reserve(room * verts);
    buffers.normals.reserve(room * verts);
    buffers.colors.reserve(room * verts);
    buffers.uvs.reserve(room * verts);
    buffers.indices.reserve(room * source.indices.len());

    let mut drawn = 0usize;
    for &(_, i) in order.iter() {
        if drawn >= room {
            break;
        }
        let p = &particles[i as usize];
        if !p.alive() {
            continue;
        }
        let (color, size) = appearance(p, ps, luts);
        if size.max_element() <= 0.0 {
            continue;
        }
        let local = Affine3A::from_scale_rotation_translation(size.max(Vec3::splat(1e-4)), particle_rotation(p.rotation), p.position);
        let m = s2w * local;
        let linear = Mat3::from(m.matrix3);
        if linear.determinant().abs() < 1e-12 {
            continue;
        }
        let normal_matrix = linear.inverse().transpose();
        let a = color.alpha.clamp(0.0, 1.0);
        let mul = if premultiplied { k * a } else { k };
        let rgba = [color.red * mul, color.green * mul, color.blue * mul, a];
        let [u0, v0, u1, v1] = sheet_uv(ps, p.seed, p.life_t());
        let base = buffers.positions.len() as u32;
        for v in 0..verts {
            buffers.positions.push(m.transform_point3(source.positions[v]).to_array());
            buffers.normals.push((normal_matrix * source.normals[v]).normalize_or(Vec3::Y).to_array());
            let uv = source.uvs[v];
            buffers.uvs.push([u0 + uv.x * (u1 - u0), v0 + uv.y * (v1 - v0)]);
            buffers.colors.push(rgba);
        }
        buffers.indices.extend(source.indices.iter().map(|idx| base + idx));
        drawn += 1;
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::MinMaxCurve;
    use crate::particles::sim::{ParticleAction, StepContext};

    #[test]
    fn primitives_read_as_triangles() {
        for kind in [ParticleMeshKind::Cube, ParticleMeshKind::Sphere, ParticleMeshKind::Quad, ParticleMeshKind::Capsule] {
            let s = ParticleMeshSource::primitive(kind).unwrap_or_else(|| panic!("{kind:?}"));
            assert!(s.vertex_count() > 0 && s.indices.len() % 3 == 0, "{kind:?}");
            assert_eq!(s.normals.len(), s.vertex_count());
            assert!(s.vertex_count() < 400, "{kind:?} stays light: {}", s.vertex_count());
        }
        assert!(ParticleMeshSource::primitive(ParticleMeshKind::Asset).is_none());
        assert_eq!(mesh_asset_path("models/rock.glb"), "models/rock.glb#Mesh0/Primitive0");
        assert_eq!(mesh_asset_path("models/rock.glb#Mesh2/Primitive0"), "models/rock.glb#Mesh2/Primitive0");
    }

    #[test]
    fn one_copy_of_the_mesh_per_particle_sized_and_turned() {
        let mut ps = ParticleSystem::default();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.shape.enabled = false;
        ps.main.start_speed = MinMaxCurve::Constant(0.0);
        ps.main.start_size = MinMaxCurve::Constant(2.0);
        ps.main.start_rotation = MinMaxCurve::Constant(90.0);
        ps.renderer.render_mode = RenderMode::Mesh;
        let cube = ParticleMeshSource::primitive(ParticleMeshKind::Cube).unwrap();
        let mut sim = ParticleSim::new(&ps, 1);
        sim.apply(&ps, ParticleAction::Emit(3));
        sim.step(&ps, &StepContext::at_origin(&ps), 0.016);
        let camera = ParticleCamera { position: Vec3::new(0.0, 0.0, 10.0), rotation: Quat::IDENTITY, height_at_unit_distance: None };
        let (mut order, mut buffers) = (Vec::new(), RibbonBuffers::default());
        assert_eq!(build_mesh_particles(&sim, &ps, &cube, &camera, &mut order, &mut buffers), 3);
        assert_eq!(buffers.positions.len(), 3 * cube.vertex_count());
        assert_eq!(buffers.indices.len(), 3 * cube.indices.len());
        assert!(buffers.indices.iter().all(|i| (*i as usize) < buffers.positions.len()));
        // Size 2: the cube reaches 1 from its centre; turned 90° around Z it is still a box.
        let first = &buffers.positions[..cube.vertex_count()];
        let max = first.iter().fold(Vec3::splat(f32::MIN), |m, p| m.max(Vec3::from_array(*p)));
        assert!((max - Vec3::ONE).abs().max_element() < 1e-4, "{max}");
        assert!(buffers.normals.iter().all(|n| (Vec3::from_array(*n).length() - 1.0).abs() < 1e-4));
        // A turn of 90° around Z takes +X to +Y.
        let q = particle_rotation(Vec3::new(0.0, 0.0, std::f32::consts::FRAC_PI_2));
        assert!((q * Vec3::X - Vec3::Y).length() < 1e-5);
    }
}
