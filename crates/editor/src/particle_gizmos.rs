//! Scene-view outlines, like Unity's: the selected particle systems' emitter
//! shapes (cone with its angle, radius and length, sphere, hemisphere, box,
//! circle with its arc, edge, rectangle; the Shape module's own position,
//! rotation and scale, then the object's transform) and the selected
//! Particle System Force Fields' volumes (End Range, and Start Range when
//! set). Drawn with the editor's gizmos while something is selected and the
//! helpers are shown; nothing is kept between frames.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use bevy::math::Affine3A;
use bevy::prelude::*;
use editor_runtime::particles::{ForceFieldShape, ParticleShape, ParticleSystem, ParticleSystemForceField, ShapeModule};

use crate::helpers::EditorGizmos;
use crate::state::{EditorState, Selection};

/// Unity's light blue for emitter shapes.
const SHAPE_COLOR: Color = Color::srgb(0.45, 0.75, 1.0);
/// Force fields' volumes.
const FIELD_COLOR: Color = Color::srgb(0.55, 1.0, 0.65);
const FIELD_INNER_COLOR: Color = Color::srgba(0.55, 1.0, 0.65, 0.45);
/// Points of a full circle.
const SEGMENTS: usize = 48;

/// Points along an arc of `radius` around `center` in the plane of the unit
/// vectors `u` (angle 0) and `v` (angle 90°), from angle `from` to `to` (radians).
fn arc(center: Vec3, u: Vec3, v: Vec3, radius: f32, from: f32, to: f32) -> Vec<Vec3> {
    let steps = (((to - from).abs() / TAU) * SEGMENTS as f32).ceil().max(2.0) as usize;
    (0..=steps)
        .map(|i| {
            let a = from + (to - from) * i as f32 / steps as f32;
            center + (u * a.cos() + v * a.sin()) * radius
        })
        .collect()
}

/// The 12 edges of the box from `-half` to `half`.
fn box_edges(half: Vec3) -> Vec<Vec<Vec3>> {
    let c = |x: f32, y: f32, z: f32| Vec3::new(x * half.x, y * half.y, z * half.z);
    let mut out = Vec::with_capacity(12);
    for (a, b) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
        out.push(vec![c(-1.0, a, b), c(1.0, a, b)]);
        out.push(vec![c(a, -1.0, b), c(a, 1.0, b)]);
        out.push(vec![c(a, b, -1.0), c(a, b, 1.0)]);
    }
    out
}

/// The Shape module's own transform (as the simulation places particles).
pub fn shape_transform(shape: &ShapeModule) -> Affine3A {
    let rot = Quat::from_euler(EulerRot::YXZ, shape.rotation.y.to_radians(), shape.rotation.x.to_radians(), shape.rotation.z.to_radians());
    Affine3A::from_scale_rotation_translation(shape.scale, rot, shape.position)
}

/// An emitter shape's outline as polylines, in the shape's space (before
/// [`shape_transform`]); shapes open along +Y.
pub fn shape_outline(shape: &ShapeModule) -> Vec<Vec<Vec3>> {
    let r = shape.radius.max(0.0);
    let arc_end = shape.arc.clamp(0.0, 360.0).to_radians();
    let partial = arc_end < TAU - 1e-4;
    let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
    let mut out = Vec::new();
    match shape.shape {
        ParticleShape::Sphere => {
            out.push(arc(Vec3::ZERO, x, z, r, 0.0, arc_end));
            out.push(arc(Vec3::ZERO, x, y, r, 0.0, TAU));
            out.push(arc(Vec3::ZERO, z, y, r, 0.0, TAU));
        }
        ParticleShape::Hemisphere => {
            out.push(arc(Vec3::ZERO, x, z, r, 0.0, arc_end));
            out.push(arc(Vec3::ZERO, x, y, r, 0.0, PI));
            out.push(arc(Vec3::ZERO, z, y, r, 0.0, PI));
        }
        ParticleShape::Cone => {
            let length = shape.length.max(0.0);
            let angle = shape.angle.clamp(0.0, 89.0).to_radians();
            let top_r = r + length * angle.tan();
            let top = y * length;
            out.push(arc(Vec3::ZERO, x, z, r, 0.0, arc_end));
            out.push(arc(top, x, z, top_r, 0.0, arc_end));
            // Four sides (those inside the arc) and the arc's ends.
            let mut sides: Vec<f32> = (0..4).map(|k| k as f32 * FRAC_PI_2).filter(|a| *a <= arc_end + 1e-4).collect();
            if partial {
                sides.push(arc_end);
            }
            for a in sides {
                let d = x * a.cos() + z * a.sin();
                out.push(vec![d * r, top + d * top_r]);
            }
        }
        ParticleShape::Box => out.extend(box_edges(Vec3::splat(0.5))),
        ParticleShape::Circle => {
            out.push(arc(Vec3::ZERO, x, z, r, 0.0, arc_end));
            if partial {
                out.push(vec![x * r, Vec3::ZERO, (x * arc_end.cos() + z * arc_end.sin()) * r]);
            }
        }
        ParticleShape::Edge => out.push(vec![-x * r, x * r]),
        ParticleShape::Rectangle => {
            let c = [Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 0.0, -0.5), Vec3::new(0.5, 0.0, 0.5), Vec3::new(-0.5, 0.0, 0.5)];
            out.push(vec![c[0], c[1], c[2], c[3], c[0]]);
        }
    }
    out
}

/// A force field's volume at `range` as polylines in its local space.
pub fn field_outline(shape: ForceFieldShape, range: f32, length: f32) -> Vec<Vec<Vec3>> {
    let r = range.max(0.0);
    let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
    match shape {
        ForceFieldShape::Sphere => vec![arc(Vec3::ZERO, x, z, r, 0.0, TAU), arc(Vec3::ZERO, x, y, r, 0.0, TAU), arc(Vec3::ZERO, z, y, r, 0.0, TAU)],
        ForceFieldShape::Hemisphere => vec![arc(Vec3::ZERO, x, z, r, 0.0, TAU), arc(Vec3::ZERO, x, y, r, 0.0, PI), arc(Vec3::ZERO, z, y, r, 0.0, PI)],
        ForceFieldShape::Cylinder => {
            let h = y * length.max(0.0) * 0.5;
            let mut out = vec![arc(h, x, z, r, 0.0, TAU), arc(-h, x, z, r, 0.0, TAU)];
            for d in [x, z, -x, -z] {
                out.push(vec![d * r - h, d * r + h]);
            }
            out
        }
        ForceFieldShape::Box => box_edges(Vec3::splat(r)),
    }
}

/// The selected particle systems' shapes and force fields' volumes.
pub fn draw_particle_gizmos(
    mut gizmos: Gizmos<EditorGizmos>,
    state: Res<EditorState>,
    selection: Res<Selection>,
    systems: Query<(&ParticleSystem, &GlobalTransform)>,
    fields: Query<(&ParticleSystemForceField, &GlobalTransform)>,
) {
    if !state.show_helpers || state.hidden || selection.entities.is_empty() {
        return;
    }
    for &e in &selection.entities {
        if let Ok((ps, gt)) = systems.get(e)
            && ps.shape.enabled
        {
            let m = gt.affine() * shape_transform(&ps.shape);
            for line in shape_outline(&ps.shape) {
                gizmos.linestrip(line.into_iter().map(|p| m.transform_point3(p)), SHAPE_COLOR);
            }
        }
        if let Ok((field, gt)) = fields.get(e) {
            let m = gt.affine();
            for line in field_outline(field.shape, field.end_range, field.length) {
                gizmos.linestrip(line.into_iter().map(|p| m.transform_point3(p)), FIELD_COLOR);
            }
            if field.start_range > 0.0 {
                for line in field_outline(field.shape, field.start_range, field.length) {
                    gizmos.linestrip(line.into_iter().map(|p| m.transform_point3(p)), FIELD_INNER_COLOR);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn farthest(lines: &[Vec<Vec3>]) -> f32 {
        lines.iter().flatten().map(|p| p.length()).fold(0.0, f32::max)
    }

    #[test]
    fn a_cone_shows_its_base_its_top_and_its_sides() {
        let cone = ShapeModule { radius: 1.0, angle: 45.0, length: 2.0, ..default() };
        let lines = shape_outline(&cone);
        assert_eq!(lines.len(), 2 + 4, "base, top, four sides");
        // The top circle: radius 1 + 2 * tan 45° = 3, at height 2.
        assert!(lines[1].iter().all(|p| (p.y - 2.0).abs() < 1e-5 && (Vec2::new(p.x, p.z).length() - 3.0).abs() < 1e-4));
        // A half arc: two sides in it, plus the arc's end.
        let half = ShapeModule { arc: 180.0, ..cone };
        let lines = shape_outline(&half);
        assert_eq!(lines.len(), 2 + 3 + 1);
        assert!(lines[0].iter().all(|p| p.z >= -1e-5), "the base arc stays on its side");
    }

    #[test]
    fn every_shape_has_an_outline_of_its_size() {
        for shape in [ParticleShape::Sphere, ParticleShape::Hemisphere, ParticleShape::Circle, ParticleShape::Edge] {
            let s = ShapeModule { shape, radius: 2.0, ..default() };
            assert!((farthest(&shape_outline(&s)) - 2.0).abs() < 1e-4, "{shape:?}");
        }
        let b = shape_outline(&ShapeModule { shape: ParticleShape::Box, ..default() });
        assert_eq!(b.len(), 12);
        assert!(b.iter().flatten().all(|p| p.abs().max_element() <= 0.5 + 1e-6));
        let hemi = shape_outline(&ShapeModule { shape: ParticleShape::Hemisphere, ..default() });
        assert!(hemi.iter().flatten().all(|p| p.y >= -1e-5), "only the upper half");
        // The shape's own offset, turn and scale apply.
        let moved = ShapeModule { shape: ParticleShape::Box, position: Vec3::new(5.0, 0.0, 0.0), scale: Vec3::splat(2.0), ..default() };
        let m = shape_transform(&moved);
        assert!((m.transform_point3(Vec3::splat(0.5)) - Vec3::new(6.0, 1.0, 1.0)).length() < 1e-5);
    }

    #[test]
    fn force_fields_show_their_range() {
        assert!((farthest(&field_outline(ForceFieldShape::Sphere, 3.0, 0.0)) - 3.0).abs() < 1e-4);
        let cyl = field_outline(ForceFieldShape::Cylinder, 1.0, 4.0);
        assert!(cyl.iter().flatten().all(|p| p.y.abs() <= 2.0 + 1e-5));
        assert_eq!(field_outline(ForceFieldShape::Box, 1.0, 0.0).len(), 12);
    }
}
