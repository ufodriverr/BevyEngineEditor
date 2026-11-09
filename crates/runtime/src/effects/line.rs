//! [`LineRenderer`]: a ribbon through a list of points (Unity's LineRenderer).

use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;

use super::ribbon::{RibbonBuffers, RibbonPoint, build_ribbon};
use super::{LineAlignment, LineColor, LineTextureMode, LineWidth, RibbonMaterials, empty_ribbon_mesh, facing, facing_camera, show_ribbon, write_ribbon_mesh};
use crate::components::EditorOnly;

/// Draws a line through `points` (laser beams, tracers, ropes, outlines).
/// Shown while editing and playing. Edit the points in the Inspector, with
/// Edit Points in the Scene view, from scripts (`set_line_points`) or from
/// Rust (change `points`; the mesh is rebuilt when the component changes).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct LineRenderer {
    /// The points the line passes through, in order.
    pub points: Vec<Vec3>,
    /// The points are world positions (on), or relative to this object (off:
    /// they move, turn and scale with it).
    pub use_world_space: bool,
    /// Join the last point back to the first (three points or more).
    pub looped: bool,
    /// Width along the line (world units; 0 = the first point, 1 = the last).
    pub width: LineWidth,
    /// Colour along the line; it multiplies the material's colour (above 1
    /// glows with bloom).
    pub color: LineColor,
    pub alignment: LineAlignment,
    pub texture_mode: LineTextureMode,
    /// A material file ("materials/laser.material.ron"). Empty: the built-in
    /// unlit, alpha-blended white (Unity's Default-Line).
    #[reflect(@crate::AssetField::Material)]
    pub material: String,
}

impl Default for LineRenderer {
    fn default() -> Self {
        Self {
            points: vec![Vec3::ZERO, Vec3::Z],
            use_world_space: true,
            looped: false,
            width: LineWidth::default(),
            color: LineColor::default(),
            alignment: LineAlignment::View,
            texture_mode: LineTextureMode::Stretch,
            material: String::new(),
        }
    }
}

/// Runtime state of a [`LineRenderer`] (not saved): its mesh and the entity
/// that draws it. Removing it despawns that entity.
#[derive(Component)]
pub struct LineRendererState {
    /// The helper entity drawing the line.
    pub render: Entity,
    mesh: Handle<Mesh>,
    material_path: String,
    points: Vec<RibbonPoint>,
    buffers: RibbonBuffers,
    /// The mesh holds a line to draw (two points or more).
    drawable: bool,
}

/// Runtime marker on the helper entity that draws a line.
#[derive(Component, Clone, Copy, Debug)]
pub struct LineRenderMesh {
    pub line: Entity,
}

/// Replace a line's points (scripts' `set_line_points`; Rust code can change
/// the component directly).
pub fn set_line_points(world: &mut World, entity: Entity, points: Vec<Vec3>) -> Result<(), String> {
    let mut line = world.get_mut::<LineRenderer>(entity).ok_or_else(|| format!("{entity} has no LineRenderer"))?;
    line.points = points;
    Ok(())
}

/// The ribbon points of `line` on an object at `xf`: world positions, with
/// width and colour by the distance along the line (0 at the first point, 1
/// at the last).
pub fn line_ribbon_points(line: &LineRenderer, xf: &GlobalTransform, out: &mut Vec<RibbonPoint>) {
    out.clear();
    let world = |p: Vec3| if line.use_world_space { p } else { xf.transform_point(p) };
    let n = line.points.len();
    let total: f32 = line.points.windows(2).map(|w| world(w[0]).distance(world(w[1]))).sum();
    let mut distance = 0.0f32;
    let mut previous: Option<Vec3> = None;
    for (i, p) in line.points.iter().enumerate() {
        let at = world(*p);
        if let Some(prev) = previous {
            distance += prev.distance(at);
        }
        previous = Some(at);
        let t = if total > 1e-6 {
            distance / total
        } else if n > 1 {
            i as f32 / (n - 1) as f32
        } else {
            0.0
        };
        out.push(RibbonPoint { position: at, width: line.width.at(t), color: line.color.at(t) });
    }
}

pub(crate) fn start_lines(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: RibbonMaterials,
    new: Query<(Entity, &LineRenderer, Option<&Name>), Without<LineRendererState>>,
) {
    if !materials.ready() {
        return;
    }
    for (entity, line, name) in &new {
        let Some(material) = materials.get(&line.material) else { continue };
        let mesh = meshes.add(empty_ribbon_mesh());
        let label = name.map(|n| n.as_str()).unwrap_or("Line");
        let render = commands
            .spawn((
                Name::new(format!("{label} (line)")),
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material),
                Transform::IDENTITY,
                Visibility::Hidden,
                NoFrustumCulling,
                NotShadowCaster,
                NotShadowReceiver,
                EditorOnly,
                LineRenderMesh { line: entity },
            ))
            .id();
        commands.entity(entity).insert(LineRendererState {
            render,
            mesh,
            material_path: line.material.trim().to_string(),
            points: Vec::new(),
            buffers: RibbonBuffers::default(),
            drawable: false,
        });
    }
}

#[allow(clippy::type_complexity)]
pub(crate) fn update_lines(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: RibbonMaterials,
    cameras: Query<(Ref<Camera>, Ref<GlobalTransform>), With<Camera3d>>,
    mut lines: Query<(Entity, Ref<LineRenderer>, Ref<GlobalTransform>, &InheritedVisibility, &mut LineRendererState)>,
    mut renders: Query<
        (&mut Visibility, &mut InheritedVisibility, &mut MeshMaterial3d<StandardMaterial>),
        (With<LineRenderMesh>, Without<LineRenderer>),
    >,
) {
    let (eye, camera_moved) = facing_camera(&cameras);
    for (entity, line, xf, inherited, mut state) in &mut lines {
        // A new state (a new line, or one made again) has an empty mesh.
        let started = state.is_added();
        let state = &mut *state;
        let Ok((mut visibility, mut render_inherited, mut material)) = renders.get_mut(state.render) else {
            // The helper entity went away (a scene cleared around it): make a new one.
            commands.entity(entity).remove::<LineRendererState>();
            continue;
        };
        let changed = line.is_changed();
        if changed && line.material.trim() != state.material_path {
            state.material_path = line.material.trim().to_string();
            if let Some(m) = materials.get(&state.material_path) {
                material.0 = m;
            }
        }
        let rebuild = started
            || changed
            || (xf.is_changed() && (!line.use_world_space || line.alignment == LineAlignment::TransformZ))
            || (camera_moved && line.alignment == LineAlignment::View);
        if rebuild {
            line_ribbon_points(&line, &xf, &mut state.points);
            build_ribbon(&state.points, line.looped, facing(line.alignment, eye, &xf), line.texture_mode, &mut state.buffers);
            state.drawable = !state.buffers.is_empty();
            if state.drawable
                && let Some(mut mesh) = meshes.get_mut(&state.mesh)
            {
                write_ribbon_mesh(&mut mesh, &mut state.buffers);
            }
        }
        show_ribbon(&mut visibility, &mut render_inherited, state.drawable && inherited.get());
    }
}

/// The component was removed (or its object despawned): drop the state.
pub(crate) fn remove_line_state(ev: On<Remove, LineRenderer>, mut commands: Commands) {
    if let Ok(mut ec) = commands.get_entity(ev.entity) {
        ec.try_remove::<LineRendererState>();
    }
}

pub(crate) fn despawn_line_mesh(ev: On<Remove, LineRendererState>, q: Query<&LineRendererState>, mut commands: Commands) {
    if let Ok(state) = q.get(ev.entity) {
        commands.entity(state.render).try_despawn();
    }
}

/// How close (world units) a ray must pass a line to pick it, at least.
const PICK_RADIUS: f32 = 0.1;

/// Where a ray passes closest to the segment a-b: the distance along the ray
/// and how far apart they are there.
pub fn ray_segment_closest(ray: Ray3d, a: Vec3, b: Vec3) -> (f32, f32) {
    let d = *ray.direction;
    let seg = b - a;
    let len2 = seg.length_squared();
    let r = ray.origin - a;
    // The segment's parameter (0..1) nearest the ray's line, then the ray's (>= 0) nearest that point.
    let t = if len2 < 1e-12 {
        0.0
    } else {
        let bd = d.dot(seg);
        let denom = len2 - bd * bd;
        let t = if denom.abs() > 1e-9 { (seg.dot(r) - bd * d.dot(r)) / denom } else { 0.0 };
        t.clamp(0.0, 1.0)
    };
    let on_segment = a + seg * t;
    let s = (on_segment - ray.origin).dot(d).max(0.0);
    let on_ray = ray.origin + d * s;
    // Clamping the ray can move the nearest segment point: one more step.
    let t2 = if len2 < 1e-12 { 0.0 } else { ((on_ray - a).dot(seg) / len2).clamp(0.0, 1.0) };
    let on_segment = a + seg * t2;
    let s = (on_segment - ray.origin).dot(d).max(0.0);
    (s, (ray.origin + d * s).distance(on_segment))
}

/// The Scene view's Ctrl+click: the nearest line the ray passes within its
/// half width (at least [`PICK_RADIUS`]).
pub(crate) fn pick_lines(world: &mut World, ray: Ray3d) -> Option<(Entity, f32)> {
    let mut q = world.query_filtered::<(Entity, &LineRenderer, &GlobalTransform, &InheritedVisibility), Without<EditorOnly>>();
    let mut points = Vec::new();
    let mut best: Option<(Entity, f32)> = None;
    for (e, line, xf, visible) in q.iter(world) {
        if !visible.get() {
            continue;
        }
        line_ribbon_points(line, xf, &mut points);
        let n = points.len();
        let segments = if line.looped && n >= 3 { n } else { n.saturating_sub(1) };
        for k in 0..segments {
            let (a, b) = (points[k], points[(k + 1) % n]);
            let (s, apart) = ray_segment_closest(ray, a.position, b.position);
            let radius = (a.width.max(b.width) * 0.5).max(PICK_RADIUS);
            if apart <= radius && best.is_none_or(|(_, d)| s < d) {
                best = Some((e, s));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_points_follow_the_object_and_world_points_stay() {
        let mut line = LineRenderer {
            points: vec![Vec3::ZERO, Vec3::X, Vec3::new(3.0, 0.0, 0.0)],
            use_world_space: false,
            width: LineWidth::StartEnd { start: 1.0, end: 0.0 },
            ..default()
        };
        let xf = GlobalTransform::from(Transform::from_xyz(0.0, 5.0, 0.0));
        let mut out = Vec::new();
        line_ribbon_points(&line, &xf, &mut out);
        assert_eq!(out[1].position, Vec3::new(1.0, 5.0, 0.0));
        // Width by distance: a third of the way at the second point.
        assert!((out[1].width - 2.0 / 3.0).abs() < 1e-5, "{}", out[1].width);
        assert_eq!(out[2].width, 0.0);
        line.use_world_space = true;
        line_ribbon_points(&line, &xf, &mut out);
        assert_eq!(out[1].position, Vec3::X);
        // All points in one place: spread by index.
        line.points = vec![Vec3::ZERO; 3];
        line_ribbon_points(&line, &xf, &mut out);
        assert_eq!(out[1].width, 0.5);
    }

    #[test]
    fn a_ray_finds_how_close_it_passes_a_segment() {
        let ray = Ray3d::new(Vec3::new(0.5, 1.0, -5.0), Dir3::Z);
        let (s, apart) = ray_segment_closest(ray, Vec3::ZERO, Vec3::X);
        assert!((s - 5.0).abs() < 1e-5 && (apart - 1.0).abs() < 1e-5, "{s} {apart}");
        // Past the segment's end: measured to the end point.
        let ray = Ray3d::new(Vec3::new(3.0, 0.0, -5.0), Dir3::Z);
        let (_, apart) = ray_segment_closest(ray, Vec3::ZERO, Vec3::X);
        assert!((apart - 2.0).abs() < 1e-5);
        // Behind the ray: measured from its origin.
        let ray = Ray3d::new(Vec3::new(0.5, 0.0, 5.0), Dir3::Z);
        let (s, apart) = ray_segment_closest(ray, Vec3::ZERO, Vec3::X);
        assert_eq!(s, 0.0);
        assert!((apart - 5.0).abs() < 1e-5);
        // A segment along the ray.
        let ray = Ray3d::new(Vec3::new(0.0, 0.0, -5.0), Dir3::Z);
        let (_, apart) = ray_segment_closest(ray, Vec3::ZERO, Vec3::Z);
        assert!(apart < 1e-5);
    }

    #[test]
    fn lines_get_a_mesh_that_follows_their_points() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<crate::material_asset::MaterialAsset>()
            .init_resource::<crate::material_asset::SharedMaterialCache>();
        let default_material = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        app.insert_resource(super::super::DefaultLineMaterial(default_material))
            .add_observer(remove_line_state)
            .add_observer(despawn_line_mesh)
            .add_systems(PostUpdate, (start_lines, update_lines).chain().after(TransformSystems::Propagate));
        let line = app
            .world_mut()
            .spawn((LineRenderer { points: vec![Vec3::ZERO, Vec3::X], ..default() }, InheritedVisibility::VISIBLE))
            .id();
        app.update();
        let state = app.world().get::<LineRendererState>(line).expect("a state with a mesh");
        let (render, mesh) = (state.render, state.mesh.clone());
        assert_eq!(app.world().resource::<Assets<Mesh>>().get(&mesh).unwrap().count_vertices(), 4);
        app.world_mut().get_mut::<LineRenderer>(line).unwrap().points.push(Vec3::new(2.0, 0.0, 0.0));
        app.update();
        assert_eq!(app.world().resource::<Assets<Mesh>>().get(&mesh).unwrap().count_vertices(), 6);
        assert_eq!(app.world().resource::<Assets<Mesh>>().len(), 1, "the same mesh asset, rewritten");
        // Gone with its object.
        app.world_mut().despawn(line);
        app.update();
        assert!(app.world().get_entity(render).is_err());
    }
}
