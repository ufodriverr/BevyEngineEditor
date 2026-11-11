//! Scene-view tools that take the mouse instead of the transform gizmo,
//! click-select and the selection rectangle while they are on: the terrain
//! brush, the scatter (prefab) brush, spline knot editing and mesh element
//! editing (Unity's Terrain tools, Prefab Brush, Spline tool and ProBuilder).
//!
//! One explicit [`SceneTool`] says which tool is on. The button that turns a
//! tool on sets it (an Inspector card's Edit button, a menu, an API method);
//! Escape (when no text field has the keyboard) or the tool's own Done button
//! sets it back to [`SceneTool::None`]. Each tool lives in its own module and
//! gets the frame's Scene view through [`SceneView`]; the camera keeps its
//! controls (right mouse fly, Alt orbit, middle pan, wheel).

use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;

pub mod line_points;
pub mod mesh_edit;
pub mod physics_query;
pub mod poly_shape;
pub mod scatter;
pub mod spline;
pub mod terrain;

/// The Scene-view tool that owns the mouse (one at a time).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SceneTool {
    /// The transform gizmo and click-select.
    #[default]
    None,
    /// Sculpt and paint this Terrain.
    Terrain(Entity),
    /// Paint objects onto surfaces (the Scatter window's palette).
    Scatter,
    /// Edit this Spline's knots and tangents.
    Spline(Entity),
    /// Edit this mesh's vertices, edges and faces.
    MeshEdit(Entity),
    /// Drag, add and delete this LineRenderer's points.
    LinePoints(Entity),
    /// Draw a ProBuilder Poly Shape, or move an existing one's points (the
    /// object, when editing, is in `poly_shape::PolyShapeTool`).
    PolyShape,
    /// The Physics Debugger's Queries: click (and drag) to cast a ray or shape.
    PhysicsQuery,
}

impl SceneTool {
    /// The object the tool edits, if it edits one.
    pub fn target(self) -> Option<Entity> {
        match self {
            SceneTool::Terrain(e) | SceneTool::Spline(e) | SceneTool::MeshEdit(e) | SceneTool::LinePoints(e) => Some(e),
            SceneTool::None | SceneTool::Scatter | SceneTool::PolyShape | SceneTool::PhysicsQuery => None,
        }
    }
}

/// The Scene view this frame, for a tool.
pub struct SceneView<'a> {
    /// The view's rectangle (egui points).
    pub rect: egui::Rect,
    pub camera: &'a Camera,
    pub camera_transform: &'a GlobalTransform,
    /// The pointer is over the view (and no popup is on top of it).
    pub pointer_in: bool,
    /// The world ray under the pointer (real or synthetic input), if any.
    pub pointer_ray: Option<Ray3d>,
}

/// A tool's text in the Scene view (a hint line, a label at the cursor), on
/// a dark backdrop so it reads over bright ground as well as the sky.
pub fn label(painter: &egui::Painter, pos: egui::Pos2, align: egui::Align2, text: impl ToString, size: f32, color: egui::Color32) {
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(size), color);
    let rect = align.anchor_size(pos, galley.size());
    painter.rect_filled(rect.expand2(egui::vec2(6.0, 3.0)), 4.0, egui::Color32::from_black_alpha(160));
    painter.galley(rect.min, galley, color);
}

/// The first surface under `ray` for a tool that places points (a spline's
/// knots, a line's points): the meshes in view, a terrain among them, but
/// not the editor's own helpers and not `skip` (the object being edited).
///
/// The filter is click-picking's ([`crate::picking::Unpickable`]): a
/// terrain's chunks are generated objects too, and a filter on `EditorOnly`
/// alone let the ray pass through the ground, so a knot clicked on a terrain
/// landed on the plane y = 0 under it.
pub fn surface_under(world: &mut World, ray: Ray3d, skip: Option<Entity>) -> Option<Vec3> {
    use bevy::ecs::system::RunSystemOnce;
    use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
    world
        .run_system_once(move |mut cast: MeshRayCast, passed_through: Query<(), crate::picking::Unpickable>| {
            let filter = |e: Entity| Some(e) != skip && !passed_through.contains(e);
            let settings = MeshRayCastSettings::default().with_visibility(RayCastVisibility::VisibleInView).with_filter(&filter);
            cast.cast_ray(ray, &settings).first().map(|(_, hit)| hit.point)
        })
        .ok()
        .flatten()
}

/// The world ray from the Scene camera through the cursor, as click-picking
/// casts it (window cursor in logical pixels; synthetic input included).
fn pointer_ray(world: &mut World, camera: &Camera, cam_t: &GlobalTransform) -> Option<Ray3d> {
    let window_entity = world.resource::<crate::EditorWindow>().0;
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let window = match window_entity {
        Some(w) => world.get::<Window>(w),
        None => world.query_filtered::<&Window, With<bevy::window::PrimaryWindow>>().iter(world).next(),
    }?;
    let cursor = crate::synthetic_input::cursor(world.get_resource::<crate::synthetic_input::SyntheticInput>(), now, window)?;
    camera.viewport_to_world(cam_t, cursor).ok()
}

/// Run the tool that is on (from the Scene view, after Edit Collider's dots).
/// True when the tool used the pointer this frame: no click-select, no
/// selection rectangle, no transform gizmo.
pub fn scene_input(
    ui: &mut egui::Ui,
    world: &mut World,
    s: &mut EditorUiState,
    rect: egui::Rect,
    camera: &Camera,
    cam_t: &GlobalTransform,
    pointer_in: bool,
) -> bool {
    let tool = s.scene_tool;
    if tool == SceneTool::None {
        return false;
    }
    // The edited object is gone (deleted, another scene opened): the tool
    // holds an entity reference and checks it before use.
    if let Some(e) = tool.target()
        && world.get_entity(e).is_err()
    {
        s.scene_tool = SceneTool::None;
        return false;
    }
    if !ui.ctx().egui_wants_keyboard_input() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        s.scene_tool = SceneTool::None;
        return false;
    }
    let view = SceneView { rect, camera, camera_transform: cam_t, pointer_in, pointer_ray: pointer_ray(world, camera, cam_t) };
    match tool {
        SceneTool::None => false,
        SceneTool::Terrain(e) => terrain::scene_input(ui, world, s, &view, e),
        SceneTool::Scatter => scatter::scene_input(ui, world, s, &view),
        SceneTool::Spline(e) => spline::scene_input(ui, world, s, &view, e),
        SceneTool::MeshEdit(e) => mesh_edit::scene_input(ui, world, s, &view, e),
        SceneTool::LinePoints(e) => line_points::scene_input(ui, world, s, &view, e),
        SceneTool::PolyShape => poly_shape::scene_input(ui, world, s, &view),
        SceneTool::PhysicsQuery => physics_query::scene_input(ui, world, s, &view),
    }
}

#[cfg(test)]
mod tests {
    use bevy::prelude::*;
    use editor_runtime::EditorOnly;
    use editor_runtime::terrain::TerrainChunk;

    /// What a point tool's ray passes through: the editor's helpers, not a
    /// terrain's chunks (they are generated objects, and the ground).
    #[test]
    fn a_terrain_is_a_surface_for_point_tools() {
        let mut world = World::new();
        let helper = world.spawn(EditorOnly).id();
        let terrain = world.spawn_empty().id();
        world.spawn((EditorOnly, TerrainChunk { terrain, x: 0, z: 0 }));
        let mut passed_through = world.query_filtered::<Entity, crate::picking::Unpickable>();
        assert_eq!(passed_through.iter(&world).collect::<Vec<_>>(), vec![helper]);
    }
}
