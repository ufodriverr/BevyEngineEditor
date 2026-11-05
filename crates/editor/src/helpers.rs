//! Viewport helpers drawn with Bevy gizmos: grid, selection boxes, light and camera icons.
//! They live on render layer 31, which only the editor camera sees.

use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::color::palettes::css;
use bevy::prelude::*;
use editor_runtime::{EditorOnly, GameCamera};

use crate::camera::EditorCamera;
use crate::state::{EditorState, Selection};

pub const EDITOR_LAYER: usize = 31;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct EditorGizmos;

pub fn configure_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<EditorGizmos>();
    config.render_layers = RenderLayers::layer(EDITOR_LAYER);
    config.line.width = 1.5;
}

pub fn draw_grid(mut gizmos: Gizmos<EditorGizmos>, state: Res<EditorState>, cams: Query<&EditorCamera>) {
    if !state.show_grid || state.hidden {
        return;
    }
    let Ok(cam) = cams.single() else { return };
    // Pick a spacing that suits the zoom level.
    let spacing = if cam.distance > 150.0 {
        10.0
    } else if cam.distance > 40.0 {
        2.0
    } else {
        1.0
    };
    let cells = 80u32;
    let center = (cam.pivot / spacing).round() * spacing;
    let center = Vec3::new(center.x, 0.0, center.z);
    gizmos.grid(
        Isometry3d::new(center, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
        UVec2::splat(cells),
        Vec2::splat(spacing),
        Color::srgba(0.6, 0.6, 0.6, 0.18),
    );
    let half = cells as f32 * spacing * 0.5;
    gizmos.line(Vec3::new(center.x - half, 0.0, 0.0), Vec3::new(center.x + half, 0.0, 0.0), Color::srgba(0.9, 0.25, 0.25, 0.7));
    gizmos.line(Vec3::new(0.0, 0.0, center.z - half), Vec3::new(0.0, 0.0, center.z + half), Color::srgba(0.25, 0.45, 0.95, 0.7));
}

pub fn draw_selection(
    mut gizmos: Gizmos<EditorGizmos>,
    state: Res<EditorState>,
    selection: Res<Selection>,
    q: Query<(&GlobalTransform, Option<&Aabb>, Option<&Children>)>,
) {
    if !state.show_helpers || state.hidden {
        return;
    }
    for &e in &selection.entities {
        let mut stack = vec![(e, 0)];
        let mut drawn = 0;
        while let Some((cur, depth)) = stack.pop() {
            let Ok((gt, aabb, children)) = q.get(cur) else { continue };
            if let Some(aabb) = aabb {
                let center = Vec3::from(aabb.center);
                let size = Vec3::from(aabb.half_extents) * 2.0;
                let local = Transform::from_translation(center).with_scale(size.max(Vec3::splat(0.001)));
                let world = gt.mul_transform(local);
                let color = if cur == e { css::ORANGE } else { css::ORANGE.with_alpha(0.5) };
                gizmos.cube(world.compute_transform(), color);
                drawn += 1;
            } else if cur == e {
                gizmos.sphere(Isometry3d::from_translation(gt.translation()), 0.15, css::ORANGE);
            }
            if drawn > 200 || depth > 32 {
                continue;
            }
            if let Some(children) = children {
                stack.extend(children.iter().map(|c| (c, depth + 1)));
            }
        }
    }
}

#[allow(clippy::type_complexity)]
pub fn draw_icons(
    mut gizmos: Gizmos<EditorGizmos>,
    state: Res<EditorState>,
    selection: Res<Selection>,
    point: Query<(Entity, &GlobalTransform, &PointLight), Without<EditorOnly>>,
    spot: Query<(Entity, &GlobalTransform, &SpotLight), Without<EditorOnly>>,
    dir: Query<(Entity, &GlobalTransform), (With<DirectionalLight>, Without<EditorOnly>)>,
    cams: Query<(Entity, &GlobalTransform, Option<&GameCamera>, Option<&Projection>), (With<Camera>, Without<EditorOnly>)>,
) {
    if !state.show_helpers || state.hidden {
        return;
    }
    let tint = |e: Entity, base: Srgba| -> Color {
        if selection.contains(e) { css::ORANGE.into() } else { base.into() }
    };
    for (e, gt, light) in &point {
        let p = gt.translation();
        let c = tint(e, css::YELLOW);
        gizmos.sphere(Isometry3d::from_translation(p), 0.2, c);
        if selection.contains(e) {
            gizmos.sphere(Isometry3d::from_translation(p), light.range, Color::srgba(1.0, 1.0, 0.3, 0.15));
        }
    }
    for (e, gt, light) in &spot {
        let p = gt.translation();
        let fwd = gt.forward().as_vec3();
        let c = tint(e, css::YELLOW);
        let len = light.range.min(4.0);
        let r = len * light.outer_angle.tan();
        let right = gt.right().as_vec3();
        let up = gt.up().as_vec3();
        let end = p + fwd * len;
        for k in 0..4 {
            let a = k as f32 * std::f32::consts::FRAC_PI_2;
            gizmos.line(p, end + (right * a.cos() + up * a.sin()) * r, c);
        }
        gizmos.circle(Isometry3d::new(end, gt.rotation()), r, c);
    }
    for (e, gt) in &dir {
        let p = gt.translation();
        let fwd = gt.forward().as_vec3();
        let c = tint(e, css::YELLOW);
        gizmos.circle(Isometry3d::new(p, gt.rotation()), 0.35, c);
        gizmos.arrow(p, p + fwd * 1.5, c);
    }
    for (e, gt, game, proj) in &cams {
        // Only draw scene cameras (in attached mode: every game camera).
        if game.is_none() && state.mode.is_standalone() {
            continue;
        }
        let c = tint(e, css::LIGHT_GRAY);
        let fov = match proj {
            Some(Projection::Perspective(p)) => p.fov,
            _ => 0.8,
        };
        let d = 0.8;
        let h = (fov * 0.5).tan() * d;
        let w = h * 16.0 / 9.0;
        let p = gt.translation();
        let corners = [Vec3::new(-w, -h, -d), Vec3::new(w, -h, -d), Vec3::new(w, h, -d), Vec3::new(-w, h, -d)]
            .map(|v| gt.transform_point(v));
        for i in 0..4 {
            gizmos.line(p, corners[i], c);
            gizmos.line(corners[i], corners[(i + 1) % 4], c);
        }
        // "Up" marker.
        let top = gt.transform_point(Vec3::new(0.0, h * 1.5, -d));
        gizmos.line(corners[2], top, c);
        gizmos.line(corners[3], top, c);
    }
}
