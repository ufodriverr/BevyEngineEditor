//! Face UVs (ProBuilder's UV Editor): every face either projects its UVs
//! automatically (its [`AutoUv`] settings: a planar projection onto the
//! face's own plane, in local or world space, tiled, fitted or stretched,
//! then rotated, scaled and offset) or keeps manual per-corner UVs
//! (`ProFace::uvs`, e.g. dragged in the editor's UV window). Making UVs
//! manual bakes the automatic ones first, so nothing jumps; resetting goes
//! back to automatic with the default settings.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::{ProMesh, polygon_normal};

/// How automatic UVs fill the face (ProBuilder's Fill Mode).
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[reflect(Default)]
pub enum UvFill {
    /// 1 unit = 1 UV (before the scale): textures repeat and line up across faces.
    #[default]
    Tile,
    /// The face fits in 0..1, keeping its proportions.
    Fit,
    /// The face fills 0..1 (stretched to the square).
    Stretch,
}

impl UvFill {
    pub const ALL: [UvFill; 3] = [UvFill::Tile, UvFill::Fit, UvFill::Stretch];

    pub fn name(self) -> &'static str {
        match self {
            UvFill::Tile => "tile",
            UvFill::Fit => "fit",
            UvFill::Stretch => "stretch",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        UvFill::ALL.into_iter().find(|f| f.name().eq_ignore_ascii_case(s.trim()))
    }
}

/// A face's automatic UV settings (ProBuilder's Auto UV / AutoUnwrapSettings).
///
/// The face is projected onto its own plane (u to the right, v up as seen
/// from outside, like a box projection for faces that face an axis), in the
/// object's space or, with `world_space`, in the world (textures then line
/// up across faces and objects, and stay put when the object moves). Then:
/// Tile rotates and flips around the UV origin (so neighbouring faces keep
/// lining up), Fit / Stretch rotate and flip around the face's UV center and
/// then normalize it into 0..1; last the UVs are multiplied by `scale` and
/// `offset` is added.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default)]
#[serde(default)]
pub struct AutoUv {
    /// Project world positions (the object's transform included).
    pub world_space: bool,
    pub fill: UvFill,
    /// UVs are multiplied by this: 2 = the texture repeats twice as often.
    pub scale: Vec2,
    /// Added last (in UV units).
    pub offset: Vec2,
    /// Degrees, counter-clockwise.
    pub rotation: f32,
    pub flip_u: bool,
    pub flip_v: bool,
}

impl Default for AutoUv {
    fn default() -> Self {
        AutoUv { world_space: false, fill: UvFill::Tile, scale: Vec2::ONE, offset: Vec2::ZERO, rotation: 0.0, flip_u: false, flip_v: false }
    }
}

/// The projection's u and v axes for a face with unit normal `n`: the box
/// projection's axes for the main axis of `n`, made to lie in the face's plane.
pub fn projection_axes(n: Vec3) -> (Vec3, Vec3) {
    let a = n.abs();
    let (u, v) = if a.x >= a.y && a.x >= a.z {
        (Vec3::new(0.0, 0.0, -n.x.signum()), Vec3::NEG_Y)
    } else if a.y >= a.z {
        (Vec3::X, Vec3::new(0.0, 0.0, n.y.signum()))
    } else {
        (Vec3::new(n.z.signum(), 0.0, 0.0), Vec3::NEG_Y)
    };
    let u2 = (u - n * u.dot(n)).normalize_or(u);
    let v2 = (v - n * v.dot(n) - u2 * v.dot(u2)).normalize_or(n.cross(u2));
    (u2, v2)
}

fn bounds(uvs: &[Vec2]) -> (Vec2, Vec2) {
    uvs.iter().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), p| (lo.min(*p), hi.max(*p)))
}

/// Rotate / flip / fill / scale / offset projected UVs as `s` says.
pub fn apply_settings(uvs: &mut [Vec2], s: &AutoUv) {
    if uvs.is_empty() {
        return;
    }
    let pivot = match s.fill {
        UvFill::Tile => Vec2::ZERO,
        UvFill::Fit | UvFill::Stretch => {
            let (lo, hi) = bounds(uvs);
            (lo + hi) * 0.5
        }
    };
    let turn = Vec2::from_angle(s.rotation.to_radians());
    for uv in uvs.iter_mut() {
        let mut d = turn.rotate(*uv - pivot);
        if s.flip_u {
            d.x = -d.x;
        }
        if s.flip_v {
            d.y = -d.y;
        }
        *uv = pivot + d;
    }
    match s.fill {
        UvFill::Tile => {}
        UvFill::Fit => {
            let (lo, hi) = bounds(uvs);
            let size = (hi - lo).max_element().max(1e-6);
            for uv in uvs.iter_mut() {
                *uv = (*uv - lo) / size;
            }
        }
        UvFill::Stretch => {
            let (lo, hi) = bounds(uvs);
            let size = (hi - lo).max(Vec2::splat(1e-6));
            for uv in uvs.iter_mut() {
                *uv = (*uv - lo) / size;
            }
        }
    }
    for uv in uvs.iter_mut() {
        *uv = *uv * s.scale + s.offset;
    }
}

/// A face's automatic UVs: its corner `points` (object space) projected as
/// `s` says; `to_world` places the object (used with `world_space`).
pub fn auto_face_uvs(points: &[Vec3], s: &AutoUv, to_world: &Mat4) -> Vec<Vec2> {
    let pts: Vec<Vec3> = if s.world_space { points.iter().map(|p| to_world.transform_point3(*p)).collect() } else { points.to_vec() };
    let n = polygon_normal(&pts).normalize_or(Vec3::Y);
    let (u, v) = projection_axes(n);
    let mut uvs: Vec<Vec2> = pts.iter().map(|p| Vec2::new(p.dot(u), p.dot(v))).collect();
    apply_settings(&mut uvs, s);
    uvs
}

/// The UVs a face renders with: its manual UVs, or its automatic ones.
pub fn face_uvs(m: &ProMesh, face: usize, to_world: &Mat4) -> Vec<Vec2> {
    let Some(f) = m.faces.get(face) else { return Vec::new() };
    if f.has_uvs() {
        return f.uvs.clone();
    }
    auto_face_uvs(&m.face_points(face), &f.uv, to_world)
}

/// Is the face's UV mapping manual?
pub fn is_manual(m: &ProMesh, face: usize) -> bool {
    m.faces.get(face).is_some_and(|f| f.has_uvs())
}

/// Bake the faces' automatic UVs into manual ones (manual faces stay).
pub fn make_manual(m: &mut ProMesh, faces: &[usize], to_world: &Mat4) {
    for f in super::ops::valid_faces(m, faces) {
        if !m.faces[f].has_uvs() {
            let uvs = face_uvs(m, f, to_world);
            m.faces[f].uvs = uvs;
        }
    }
}

/// Automatic UVs with these settings (manual UVs are dropped).
pub fn set_auto(m: &mut ProMesh, faces: &[usize], settings: AutoUv) {
    for f in super::ops::valid_faces(m, faces) {
        m.faces[f].uvs.clear();
        m.faces[f].uv = settings;
    }
}

/// ProBuilder's Reset UVs: automatic, default settings.
pub fn reset(m: &mut ProMesh, faces: &[usize]) {
    set_auto(m, faces, AutoUv::default());
}

/// The UV rectangle the faces cover (as they render).
pub fn uv_bounds(m: &ProMesh, faces: &[usize], to_world: &Mat4) -> Option<(Vec2, Vec2)> {
    let all: Vec<Vec2> = super::ops::valid_faces(m, faces).into_iter().flat_map(|f| face_uvs(m, f, to_world)).collect();
    (!all.is_empty()).then(|| bounds(&all))
}

/// Move, scale or rotate the faces' UVs (made manual first): every UV
/// goes through `f`. Returns the faces changed.
pub fn transform(m: &mut ProMesh, faces: &[usize], to_world: &Mat4, f: impl Fn(Vec2) -> Vec2) -> Vec<usize> {
    let sel = super::ops::valid_faces(m, faces);
    make_manual(m, &sel, to_world);
    for &face in &sel {
        for uv in &mut m.faces[face].uvs {
            *uv = f(*uv);
        }
    }
    sel
}

/// Move the faces' UVs by `delta`.
pub fn translate(m: &mut ProMesh, faces: &[usize], to_world: &Mat4, delta: Vec2) -> Vec<usize> {
    transform(m, faces, to_world, |uv| uv + delta)
}

/// Scale the faces' UVs around `pivot` (default: their center).
pub fn scale(m: &mut ProMesh, faces: &[usize], to_world: &Mat4, factor: Vec2, pivot: Option<Vec2>) -> Vec<usize> {
    let c = pivot.or_else(|| uv_bounds(m, faces, to_world).map(|(lo, hi)| (lo + hi) * 0.5)).unwrap_or(Vec2::ZERO);
    transform(m, faces, to_world, |uv| c + (uv - c) * factor)
}

/// Rotate the faces' UVs counter-clockwise by `degrees` around `pivot` (default: their center).
pub fn rotate(m: &mut ProMesh, faces: &[usize], to_world: &Mat4, degrees: f32, pivot: Option<Vec2>) -> Vec<usize> {
    let c = pivot.or_else(|| uv_bounds(m, faces, to_world).map(|(lo, hi)| (lo + hi) * 0.5)).unwrap_or(Vec2::ZERO);
    let turn = Vec2::from_angle(degrees.to_radians());
    transform(m, faces, to_world, |uv| c + turn.rotate(uv - c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pro_mesh::ProShape;

    fn cube() -> ProMesh {
        ProShape::Cube { size: Vec3::ONE }.to_pro_mesh()
    }

    fn face_along(m: &ProMesh, dir: Vec3) -> usize {
        (0..m.faces.len()).find(|&f| m.face_normal(f).dot(dir) > 0.99).unwrap()
    }

    fn near(a: Vec2, b: Vec2) -> bool {
        a.distance(b) < 1e-4
    }

    #[test]
    fn default_projection_matches_the_box_projection_on_axis_faces() {
        let m = cube();
        for f in 0..m.faces.len() {
            let n = m.face_normal(f);
            let uvs = face_uvs(&m, f, &Mat4::IDENTITY);
            for (k, p) in m.face_points(f).iter().enumerate() {
                assert!(near(uvs[k], crate::pro_mesh::auto_uv(*p, n)), "face {f}: {} vs {}", uvs[k], crate::pro_mesh::auto_uv(*p, n));
            }
        }
    }

    #[test]
    fn a_sloped_face_is_not_stretched() {
        // A roof face at 45 degrees, 1 wide and sqrt(2) long: its UVs span sqrt(2) in v.
        let pts = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 1.0, -1.0), Vec3::new(0.0, 1.0, -1.0)];
        let uvs = auto_face_uvs(&pts, &AutoUv::default(), &Mat4::IDENTITY);
        let (lo, hi) = bounds(&uvs);
        assert!(((hi - lo) - Vec2::new(1.0, 2f32.sqrt())).length() < 1e-4, "{}", hi - lo);
    }

    #[test]
    fn fit_and_stretch_stay_in_the_unit_square() {
        let mut m = ProShape::Cube { size: Vec3::new(4.0, 1.0, 2.0) }.to_pro_mesh();
        let all: Vec<usize> = (0..m.faces.len()).collect();
        for fill in [UvFill::Fit, UvFill::Stretch] {
            set_auto(&mut m, &all, AutoUv { fill, rotation: 30.0, ..default() });
            for f in 0..m.faces.len() {
                let uvs = face_uvs(&m, f, &Mat4::IDENTITY);
                let (lo, hi) = bounds(&uvs);
                assert!(lo.min_element() > -1e-4 && hi.max_element() < 1.0 + 1e-4, "{fill:?} face {f}: {lo} {hi}");
                assert!((hi.max_element() - 1.0).abs() < 1e-4, "{fill:?} reaches 1");
            }
        }
        // Stretch fills both directions.
        set_auto(&mut m, &all, AutoUv { fill: UvFill::Stretch, ..default() });
        let top = face_along(&m, Vec3::Y);
        let (lo, hi) = bounds(&face_uvs(&m, top, &Mat4::IDENTITY));
        assert!(near(lo, Vec2::ZERO) && near(hi, Vec2::ONE));
    }

    #[test]
    fn scale_offset_and_rotation() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let base = face_uvs(&m, top, &Mat4::IDENTITY);
        set_auto(&mut m, &[top], AutoUv { scale: Vec2::splat(2.0), offset: Vec2::new(0.25, 0.0), ..default() });
        let scaled = face_uvs(&m, top, &Mat4::IDENTITY);
        for k in 0..4 {
            assert!(near(scaled[k], base[k] * 2.0 + Vec2::new(0.25, 0.0)));
        }
        set_auto(&mut m, &[top], AutoUv { rotation: 90.0, ..default() });
        let turned = face_uvs(&m, top, &Mat4::IDENTITY);
        for k in 0..4 {
            assert!(near(turned[k], Vec2::new(-base[k].y, base[k].x)), "Tile turns around the UV origin");
        }
    }

    #[test]
    fn world_space_uvs_follow_the_transform() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let moved = Mat4::from_translation(Vec3::new(3.0, 0.0, 0.0));
        let local = face_uvs(&m, top, &moved);
        assert!(near(local[0], face_uvs(&m, top, &Mat4::IDENTITY)[0]), "local UVs ignore the transform");
        set_auto(&mut m, &[top], AutoUv { world_space: true, ..default() });
        assert!(m.has_world_space_uvs());
        let world = face_uvs(&m, top, &moved);
        assert!(near(world[0], local[0] + Vec2::new(3.0, 0.0)), "{} vs {}", world[0], local[0]);
    }

    #[test]
    fn manual_uvs_move_scale_rotate_and_reset() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let before = face_uvs(&m, top, &Mat4::IDENTITY);
        translate(&mut m, &[top], &Mat4::IDENTITY, Vec2::new(1.0, 2.0));
        assert!(is_manual(&m, top));
        assert!(near(m.faces[top].uvs[0], before[0] + Vec2::new(1.0, 2.0)));
        let (lo, hi) = uv_bounds(&m, &[top], &Mat4::IDENTITY).unwrap();
        scale(&mut m, &[top], &Mat4::IDENTITY, Vec2::splat(0.5), None);
        let (lo2, hi2) = uv_bounds(&m, &[top], &Mat4::IDENTITY).unwrap();
        assert!(near((lo + hi) * 0.5, (lo2 + hi2) * 0.5) && near((hi - lo) * 0.5, hi2 - lo2));
        rotate(&mut m, &[top], &Mat4::IDENTITY, 90.0, None);
        let (lo3, hi3) = uv_bounds(&m, &[top], &Mat4::IDENTITY).unwrap();
        assert!(near((lo2 + hi2) * 0.5, (lo3 + hi3) * 0.5), "turns around its center");
        m.validate().unwrap();
        reset(&mut m, &[top]);
        assert!(!is_manual(&m, top));
        assert_eq!(m.faces[top].uv, AutoUv::default());
        assert!(near(face_uvs(&m, top, &Mat4::IDENTITY)[0], before[0]));
    }

    #[test]
    fn settings_round_trip_and_old_faces_read() {
        let s = AutoUv { fill: UvFill::Fit, rotation: 45.0, ..default() };
        let text = ron::to_string(&s).unwrap();
        assert_eq!(ron::from_str::<AutoUv>(&text).unwrap(), s);
        // A face saved before UV settings and colours existed.
        let f: crate::pro_mesh::ProFace = ron::from_str("(indices: [0, 1, 2], material: 0, smoothing_group: 0, uvs: [])").unwrap();
        assert_eq!(f.uv, AutoUv::default());
        assert!(f.colors.is_empty());
        assert_eq!(UvFill::from_name("Stretch"), Some(UvFill::Stretch));
    }
}
