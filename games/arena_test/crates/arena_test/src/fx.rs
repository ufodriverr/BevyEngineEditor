//! Tracers and hit sparks, made of the engine's own pieces (a `MeshPrimitive` with an unlit
//! `MaterialSpec` and a `Lifetime`), since the project has no effect assets. The source played the
//! original game's effect sequences here; none of them are used.

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use editor_gameplay::Lifetime;
use editor_runtime::{MaterialSpec, MeshPrimitive};

use crate::combat::Fx;

/// A tracer's placement: a unit cube stretched from `from` to `to`, `width` thick.
pub fn tracer_transform(from: Vec3, to: Vec3, width: f32) -> Option<Transform> {
    let d = to - from;
    let len = d.length();
    if len < 0.05 {
        return None;
    }
    let dir = d / len;
    let up = if dir.y.abs() > 0.99 { Vec3::X } else { Vec3::Y };
    Some(Transform { translation: from + d * 0.5, rotation: Transform::IDENTITY.looking_to(dir, up).rotation, scale: Vec3::new(width, width, len) })
}

fn glow(color: Color) -> MaterialSpec {
    MaterialSpec { base_color: color, emissive: color, emissive_strength: 2.0, unlit: true, ..default() }
}

pub fn spawn_fx(mut commands: Commands, mut fx: MessageReader<Fx>) {
    for f in fx.read() {
        match *f {
            Fx::Tracer { from, to, color } => {
                let Some(tf) = tracer_transform(from, to, 0.025) else { continue };
                commands.spawn((
                    Name::new("Tracer"),
                    tf,
                    Visibility::default(),
                    MeshPrimitive::Cube { size: Vec3::ONE },
                    glow(color),
                    NotShadowCaster,
                    Lifetime { seconds: 0.05 },
                ));
            }
            Fx::Spark { at, crit, body } => {
                let color = match (body, crit) {
                    (true, true) => Color::srgb(1.0, 0.15, 0.1),
                    (true, false) => Color::srgb(1.0, 0.75, 0.2),
                    (false, _) => Color::srgb(0.8, 0.8, 0.8),
                };
                commands.spawn((
                    Name::new("Spark"),
                    Transform::from_translation(at),
                    Visibility::default(),
                    MeshPrimitive::Sphere { radius: if crit { 0.12 } else { 0.07 } },
                    glow(color),
                    NotShadowCaster,
                    Lifetime { seconds: 0.12 },
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracer_spans_its_two_ends() {
        let tf = tracer_transform(Vec3::ZERO, Vec3::new(0.0, 0.0, -10.0), 0.02).unwrap();
        assert!((tf.translation - Vec3::new(0.0, 0.0, -5.0)).length() < 1e-5);
        assert!((tf.scale.z - 10.0).abs() < 1e-5);
        // its local Z runs along the shot
        let a = tf.transform_point(Vec3::new(0.0, 0.0, 0.5));
        let b = tf.transform_point(Vec3::new(0.0, 0.0, -0.5));
        assert!(a.distance(Vec3::ZERO).min(b.distance(Vec3::ZERO)) < 1e-4);
        assert!(tracer_transform(Vec3::ZERO, Vec3::Y * 5.0, 0.02).is_some(), "straight up works too");
        assert!(tracer_transform(Vec3::ZERO, Vec3::ZERO, 0.02).is_none());
    }
}
