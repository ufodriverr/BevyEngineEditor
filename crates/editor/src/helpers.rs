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

/// Editor lines drawn over the scene's geometry (depth bias -1): what is
/// selected or being edited stays visible behind walls and terrain, drawn
/// faint next to its depth-tested line, like Unity's occluded handles.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct EditorOverlayGizmos;

pub fn configure_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<EditorGizmos>();
    config.render_layers = RenderLayers::layer(EDITOR_LAYER);
    config.line.width = 1.5;
    let (config, _) = store.config_mut::<EditorOverlayGizmos>();
    config.render_layers = RenderLayers::layer(EDITOR_LAYER);
    config.line.width = 1.5;
    config.depth_bias = -1.0;
    // A game's Scene-view gizmos (add_scene_gizmos): on, on the editor's camera only.
    let (config, _) = store.config_mut::<editor_runtime::game_code::SceneGizmos>();
    config.enabled = true;
    config.render_layers = RenderLayers::layer(EDITOR_LAYER);
}

/// The ground grid and the X/Z axis lines, as retained gizmos: the lines are
/// built once per spacing and uploaded once, instead of every frame (the
/// immediate-mode grid cost ~0.65 ms of CPU per frame in a release build).
#[derive(Resource)]
pub struct GridGizmos {
    /// (spacing, grid) for the zoom levels.
    grids: Vec<(f32, Handle<GizmoAsset>)>,
    axes: Handle<GizmoAsset>,
    /// Retained gizmos ignore `Visibility`; hidden = this empty asset.
    empty: Handle<GizmoAsset>,
    grid_entity: Entity,
    axes_entity: Entity,
    /// The 2D view's grid and axes. A 2D camera draws gizmos after
    /// everything else, so gizmo lines would cover the sprites; these are
    /// line meshes at the far end of the view, sorted behind them.
    grid_2d: Entity,
    axes_2d: Entity,
}

/// Depth of the 2D grid: just inside the far end of the 2D view (see
/// `camera::View2d::projection`), behind every sprite.
const GRID_2D_Z: f32 = -9_990.0;

/// A line-list mesh with a colour per line.
fn line_mesh(lines: &[(Vec2, Vec2, Color)]) -> Mesh {
    use bevy::asset::RenderAssetUsages;
    use bevy::mesh::PrimitiveTopology;
    let positions: Vec<[f32; 3]> = lines.iter().flat_map(|(a, b, _)| [[a.x, a.y, 0.0], [b.x, b.y, 0.0]]).collect();
    let colors: Vec<[f32; 4]> = lines
        .iter()
        .flat_map(|(_, _, c)| {
            let c = c.to_linear().to_f32_array();
            [c, c]
        })
        .collect();
    Mesh::new(PrimitiveTopology::LineList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
}

const GRID_CELLS: u32 = 80;
/// Half length of the axis lines: the extent of the widest grid.
const AXIS_LENGTH: f32 = 400.0;

pub fn setup_grid(
    mut commands: Commands,
    mut assets: ResMut<Assets<GizmoAsset>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    let grids = [1.0f32, 2.0, 10.0]
        .into_iter()
        .map(|spacing| {
            let mut g = GizmoAsset::new();
            g.grid(
                Isometry3d::new(Vec3::ZERO, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                UVec2::splat(GRID_CELLS),
                Vec2::splat(spacing),
                Color::srgba(0.6, 0.6, 0.6, 0.18),
            );
            (spacing, assets.add(g))
        })
        .collect();
    // Short segments: one huge line with an end behind the camera clips badly.
    let mut axes = GizmoAsset::new();
    let step = 10.0;
    let mut a = -AXIS_LENGTH;
    while a < AXIS_LENGTH {
        axes.line(Vec3::new(a, 0.0, 0.0), Vec3::new(a + step, 0.0, 0.0), Color::srgba(0.9, 0.25, 0.25, 0.7));
        axes.line(Vec3::new(0.0, 0.0, a), Vec3::new(0.0, 0.0, a + step), Color::srgba(0.25, 0.45, 0.95, 0.7));
        a += step;
    }
    let axes = assets.add(axes);
    let empty = assets.add(GizmoAsset::new());
    let line_config = GizmoLineConfig { width: 1.5, ..default() };
    // The axes lie on grid lines: a tiny depth bias keeps them on top.
    let mut spawn = |name: &str, depth_bias: f32| {
        commands
            .spawn((
                Name::new(name.to_string()),
                editor_runtime::EditorView,
                Gizmo { handle: empty.clone(), line_config: line_config.clone(), depth_bias },
                Transform::default(),
                RenderLayers::layer(EDITOR_LAYER),
            ))
            .id()
    };
    let grid_entity = spawn("Editor Grid", 0.0);
    let axes_entity = spawn("Editor Axes", -0.0005);

    // 2D: unit cells (scaled to the zoom) and the X (red) / Y (green) axes.
    let half = GRID_CELLS as f32 / 2.0;
    let grey = Color::srgba(0.6, 0.6, 0.6, 0.18);
    let mut cells = Vec::new();
    for i in 0..=GRID_CELLS {
        let a = i as f32 - half;
        cells.push((Vec2::new(a, -half), Vec2::new(a, half), grey));
        cells.push((Vec2::new(-half, a), Vec2::new(half, a), grey));
    }
    let axis_lines = [
        (Vec2::new(-AXIS_LENGTH, 0.0), Vec2::new(AXIS_LENGTH, 0.0), Color::srgba(0.9, 0.25, 0.25, 0.7)),
        (Vec2::new(0.0, -AXIS_LENGTH), Vec2::new(0.0, AXIS_LENGTH), Color::srgba(0.35, 0.8, 0.3, 0.7)),
    ];
    // White × the vertex colours, alpha-blended.
    let material = materials.add(ColorMaterial::default());
    let mut spawn_2d = |name: &str, mesh: Mesh| {
        commands
            .spawn((
                Name::new(name.to_string()),
                editor_runtime::EditorView,
                Mesh2d(meshes.add(mesh)),
                MeshMaterial2d(material.clone()),
                Transform::default(),
                Visibility::Hidden,
                RenderLayers::layer(EDITOR_LAYER),
            ))
            .id()
    };
    let grid_2d = spawn_2d("Editor Grid 2D", line_mesh(&cells));
    let axes_2d = spawn_2d("Editor Axes 2D", line_mesh(&axis_lines));
    commands.insert_resource(GridGizmos { grids, axes, empty, grid_entity, axes_entity, grid_2d, axes_2d });
}

/// Pick the grid for the zoom level and keep it under the camera's pivot
/// (only touches the entities when something changes).
pub fn update_grid(
    state: Res<EditorState>,
    cams: Query<&EditorCamera>,
    grid: Option<Res<GridGizmos>>,
    mut q: Query<(&mut Gizmo, &mut Transform)>,
    mut meshes_2d: Query<(&mut Transform, &mut Visibility), Without<Gizmo>>,
) {
    let Some(grid) = grid else { return };
    let cam = cams.single().ok();
    let visible = state.show_grid && !state.hidden && cam.is_some();
    // 2D: line meshes behind the sprites, the cells scaled to the zoom.
    let show_2d = visible && state.scene_2d;
    let step = cam.map_or(1.0, |c| grid_step_2d(c.view_2d.height));
    let center = cam.map_or(Vec2::ZERO, |c| (c.view_2d.center / step).round() * step);
    for (e, translation) in [(grid.grid_2d, center.extend(GRID_2D_Z)), (grid.axes_2d, Vec2::ZERO.extend(GRID_2D_Z + 1.0))] {
        let Ok((mut transform, mut vis)) = meshes_2d.get_mut(e) else { continue };
        let want = Transform { translation, rotation: Quat::IDENTITY, scale: Vec3::new(step, step, 1.0) };
        if show_2d && *transform != want {
            *transform = want;
        }
        let want_vis = if show_2d { Visibility::Inherited } else { Visibility::Hidden };
        if *vis != want_vis {
            *vis = want_vis;
        }
    }
    let visible = visible && !state.scene_2d;
    let (grid_handle, center, rotation, scale) = if state.scene_2d {
        (&grid.empty, Vec3::ZERO, Quat::IDENTITY, 1.0)
    } else {
        let distance = cam.map_or(10.0, |c| c.distance);
        let index = if distance > 150.0 {
            2
        } else if distance > 40.0 {
            1
        } else {
            0
        };
        let (spacing, handle) = &grid.grids[index.min(grid.grids.len() - 1)];
        let center = cam.map_or(Vec3::ZERO, |c| {
            let snapped = (c.pivot / *spacing).round() * *spacing;
            Vec3::new(snapped.x, 0.0, snapped.z)
        });
        (handle, center, Quat::IDENTITY, 1.0)
    };
    let targets = [
        (grid.grid_entity, if visible { grid_handle } else { &grid.empty }, center),
        (grid.axes_entity, if visible { &grid.axes } else { &grid.empty }, Vec3::ZERO),
    ];
    for (e, handle, translation) in targets {
        let Ok((mut gizmo, mut transform)) = q.get_mut(e) else { continue };
        if gizmo.handle != *handle {
            gizmo.handle = handle.clone();
        }
        let want = Transform { translation, rotation, scale: Vec3::splat(scale) };
        if *transform != want {
            *transform = want;
        }
    }
}

#[cfg(test)]
#[test]
fn grid_steps_follow_the_zoom() {
    assert_eq!(grid_step_2d(20.0), 1.0);
    assert_eq!(grid_step_2d(30.0), 2.0);
    assert_eq!(grid_step_2d(700.0), 50.0);
    assert!((grid_step_2d(1.0) - 0.05).abs() < 1e-6);
}

/// Grid spacing for a 2D view `height` world units tall: 1, 2 or 5 × 10ⁿ,
/// about 20 cells from top to bottom.
fn grid_step_2d(height: f32) -> f32 {
    let target = (height / 20.0).max(1e-4);
    let pow = 10f32.powf(target.log10().floor());
    // (A little slack: 5 × 0.01 is a hair under 0.05 in floats.)
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * pow).find(|s| *s >= target * 0.999).unwrap_or(10.0 * pow)
}

pub fn draw_selection(
    mut gizmos: Gizmos<EditorGizmos>,
    state: Res<EditorState>,
    selection: Res<Selection>,
    q: Query<(&GlobalTransform, Option<&Aabb>, Option<&Children>, Has<bevy::ui::Node>, Has<editor_runtime::ui_rect::WorldSpaceCanvas>)>,
) {
    if !state.show_helpers || state.hidden {
        return;
    }
    for &e in &selection.entities {
        let mut stack = vec![(e, 0)];
        let mut drawn = 0;
        while let Some((cur, depth)) = stack.pop() {
            // UI objects live on the screen (the Game view outlines them); a
            // world-space canvas is in 3D (its rectangle is a child mesh).
            let Ok((gt, aabb, children, ui_node, world_canvas)) = q.get(cur) else { continue };
            if ui_node && !world_canvas {
                continue;
            }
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
