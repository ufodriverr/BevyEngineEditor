//! Line and trail renderers (Unity's `LineRenderer` and `TrailRenderer`).
//!
//! Both draw a ribbon: a flat strip through a list of points, with a width
//! and a colour that change along it, turned to face the camera (`View`) or
//! a fixed direction (`TransformZ`), with a material file or the built-in
//! unlit one. Each renderer owns one mesh asset, drawn by a helper entity
//! ([`EditorOnly`], never saved, like the particle meshes); its buffers are
//! rewritten in place, never re-allocated per frame.
//!
//! When a mesh is rebuilt (the owner's rule: on explicit changes only):
//! - a [`LineRenderer`]: when the component changes, when its object moves
//!   (local-space points, or `TransformZ`), and for `View` lines when the
//!   camera moves (Bevy's change detection on those components);
//! - a [`TrailRenderer`]: every frame while it has a trail to draw (its
//!   points age, so widths and colours move along it), never while it has
//!   none.
//!
//! The helper entity shows when its object is visible in the hierarchy
//! (hiding the object, or releasing it to an [`ObjectPool`](crate::instantiate::ObjectPool),
//! hides the line).

pub mod line;
pub mod ribbon;
pub mod trail;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::VisibilitySystems;
use bevy::ecs::system::SystemParam;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;

use crate::material_asset::{MaterialAsset, SharedMaterialCache};
use crate::play::SimulationState;
use crate::scene::SceneAppExt;

pub use line::{LineRenderMesh, LineRenderer, LineRendererState, line_ribbon_points, set_line_points};
pub use ribbon::{RibbonBuffers, RibbonFacing, RibbonPoint, append_ribbon, build_ribbon};
pub use trail::{TrailPoint, TrailRenderMesh, TrailRenderer, TrailRendererState, clear_trail, step_trail, trail_ribbon_points};

/// One key of a width curve: `value` at `time` (0 = the start, 1 = the end).
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct CurveKey {
    pub time: f32,
    pub value: f32,
}

impl Default for CurveKey {
    fn default() -> Self {
        Self { time: 0.0, value: 1.0 }
    }
}

/// One key of a colour gradient: `color` at `time` (0 = the start, 1 = the end).
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct ColorKey {
    pub time: f32,
    pub color: Color,
}

impl Default for ColorKey {
    fn default() -> Self {
        Self { time: 0.0, color: Color::WHITE }
    }
}

/// The width along a line or trail (world units).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum LineWidth {
    /// From `start` at the first point to `end` at the last (Unity's Start / End Width).
    StartEnd { start: f32, end: f32 },
    /// A curve over the line (`keys` in time order, linear between them) times
    /// `multiplier` (Unity's Width curve and Width Multiplier).
    Curve { multiplier: f32, keys: Vec<CurveKey> },
}

impl Default for LineWidth {
    fn default() -> Self {
        LineWidth::StartEnd { start: 0.1, end: 0.1 }
    }
}

impl LineWidth {
    /// The same width everywhere.
    pub fn constant(width: f32) -> Self {
        LineWidth::StartEnd { start: width, end: width }
    }

    /// The width at `t` (0 = start, 1 = end).
    pub fn at(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            LineWidth::StartEnd { start, end } => start + (end - start) * t,
            LineWidth::Curve { multiplier, keys } => evaluate_curve(keys, t) * multiplier,
        }
        .max(0.0)
    }
}

/// The colour along a line or trail. Colours multiply the material's colour;
/// alpha fades (with the default, alpha-blended material).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum LineColor {
    /// From `start` at the first point to `end` at the last (Unity's Start / End Color).
    StartEnd { start: Color, end: Color },
    /// Keys in time order, blended linearly between them (Unity's Color gradient).
    Gradient { keys: Vec<ColorKey> },
}

impl Default for LineColor {
    fn default() -> Self {
        LineColor::StartEnd { start: Color::WHITE, end: Color::WHITE }
    }
}

impl LineColor {
    /// The same colour everywhere.
    pub fn constant(color: Color) -> Self {
        LineColor::StartEnd { start: color, end: color }
    }

    /// The linear colour at `t` (0 = start, 1 = end).
    pub fn at(&self, t: f32) -> LinearRgba {
        let t = t.clamp(0.0, 1.0);
        match self {
            LineColor::StartEnd { start, end } => start.to_linear().mix(&end.to_linear(), t),
            LineColor::Gradient { keys } => evaluate_gradient(keys, t),
        }
    }
}

/// A curve at `t`: the first key's value before it, the last key's after it,
/// linear in between. No keys: 0 (as Unity's empty AnimationCurve).
pub fn evaluate_curve(keys: &[CurveKey], t: f32) -> f32 {
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return 0.0 };
    if t <= first.time {
        return first.value;
    }
    for pair in keys.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.time {
            let span = b.time - a.time;
            let f = if span > 1e-6 { (t - a.time) / span } else { 1.0 };
            return a.value + (b.value - a.value) * f.clamp(0.0, 1.0);
        }
    }
    last.value
}

/// A gradient at `t`, like [`evaluate_curve`]. No keys: white.
pub fn evaluate_gradient(keys: &[ColorKey], t: f32) -> LinearRgba {
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return LinearRgba::WHITE };
    if t <= first.time {
        return first.color.to_linear();
    }
    for pair in keys.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.time {
            let span = b.time - a.time;
            let f = if span > 1e-6 { (t - a.time) / span } else { 1.0 };
            return a.color.to_linear().mix(&b.color.to_linear(), f.clamp(0.0, 1.0));
        }
    }
    last.color.to_linear()
}

/// Which way a ribbon's flat side faces.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum LineAlignment {
    /// Towards the camera (a billboarded ribbon).
    #[default]
    View,
    /// Along the object's local Z axis (a flat strip, e.g. on the ground).
    TransformZ,
}

/// How a texture runs along a ribbon (U).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum LineTextureMode {
    /// Once over the whole length.
    #[default]
    Stretch,
    /// Once per world unit.
    Tile,
}

/// The material lines and trails use when they name no material file:
/// unlit, white, alpha-blended, both sides (Unity's Default-Line).
#[derive(Resource, Clone, Debug)]
pub struct DefaultLineMaterial(pub Handle<StandardMaterial>);

pub(crate) fn build(app: &mut App) {
    app.register_scene_component::<LineRenderer>("Effects")
        .register_scene_component::<TrailRenderer>("Effects")
        .add_systems(Startup, create_default_material)
        .add_observer(line::remove_line_state)
        .add_observer(line::despawn_line_mesh)
        .add_observer(trail::remove_trail_state)
        .add_observer(trail::despawn_trail_mesh)
        .add_observer(trail::clear_trail_taken_from_pool)
        .add_systems(
            PostUpdate,
            (line::start_lines, line::update_lines, trail::start_trails, trail::update_trails)
                .chain()
                .after(TransformSystems::Propagate)
                .after(VisibilitySystems::VisibilityPropagate)
                .before(VisibilitySystems::CheckVisibility),
        )
        // Unity starts trails afresh when Play starts and when it stops.
        .add_systems(OnTransition { exited: SimulationState::Editing, entered: SimulationState::Playing }, trail::clear_all_trails)
        .add_systems(OnEnter(SimulationState::Editing), trail::clear_all_trails);
    crate::scene_pick::VolumePickerAppExt::add_volume_picker(app, "line renderers", line::pick_lines);
}

fn create_default_material(mut commands: Commands, materials: Option<ResMut<Assets<StandardMaterial>>>) {
    // (Apps without the PBR renderer draw no lines.)
    let Some(mut materials) = materials else { return };
    let material = StandardMaterial {
        base_color: Color::WHITE,
        unlit: true,
        double_sided: true,
        cull_mode: None,
        alpha_mode: AlphaMode::Blend,
        ..default()
    };
    commands.insert_resource(DefaultLineMaterial(materials.add(material)));
}

/// What a renderer's `material` field resolves to: a material file's shared
/// material, or [`DefaultLineMaterial`] for an empty field.
#[derive(SystemParam)]
pub(crate) struct RibbonMaterials<'w> {
    asset_server: Res<'w, AssetServer>,
    cache: ResMut<'w, SharedMaterialCache>,
    standard: ResMut<'w, Assets<StandardMaterial>>,
    files: Res<'w, Assets<MaterialAsset>>,
    default: Option<Res<'w, DefaultLineMaterial>>,
}

impl RibbonMaterials<'_> {
    /// None until the default material exists (the first frame's Startup).
    pub fn get(&mut self, path: &str) -> Option<Handle<StandardMaterial>> {
        let path = path.trim();
        if path.is_empty() {
            return self.default.as_ref().map(|d| d.0.clone());
        }
        Some(self.cache.material_for(path, &self.asset_server, &mut self.standard, &self.files))
    }

    pub fn ready(&self) -> bool {
        self.default.is_some()
    }
}

/// The camera ribbons face: the highest-order active 3D camera (as the
/// particles), and whether it moved, or any camera changed, this frame.
pub(crate) fn facing_camera(cameras: &Query<(Ref<Camera>, Ref<GlobalTransform>), With<Camera3d>>) -> (Option<Vec3>, bool) {
    let any_camera_changed = cameras.iter().any(|(c, _)| c.is_changed());
    match cameras.iter().filter(|(c, _)| c.is_active).max_by_key(|(c, _)| c.order) {
        Some((_, at)) => (Some(at.translation()), any_camera_changed || at.is_changed()),
        None => (None, any_camera_changed),
    }
}

/// How a ribbon faces, for an object at `xf`.
pub(crate) fn facing(alignment: LineAlignment, eye: Option<Vec3>, xf: &GlobalTransform) -> RibbonFacing {
    match (alignment, eye) {
        (LineAlignment::View, Some(eye)) => RibbonFacing::Camera(eye),
        // No camera draws it: any fixed side will do until one does.
        (LineAlignment::View, None) => RibbonFacing::Normal(Vec3::Y),
        (LineAlignment::TransformZ, _) => RibbonFacing::Normal(xf.rotation() * Vec3::Z),
    }
}

/// A placeholder ribbon mesh (one collapsed quad: GPU buffers are never
/// empty), kept in the main world so it can be rewritten in place. A ribbon
/// with nothing to draw hides its helper entity instead of emptying the mesh.
pub(crate) fn empty_ribbon_mesh() -> Mesh {
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 4])
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; 4])
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32; 2]; 4])
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0f32; 4]; 4])
        .with_inserted_indices(Indices::U32(vec![0, 1, 2, 1, 3, 2]))
}

/// Move `buffers` into `mesh` by swapping vectors: the mesh gets the new
/// data, `buffers` gets the old vectors back to refill next time, so neither
/// allocates once they are big enough.
pub(crate) fn write_ribbon_mesh(mesh: &mut Mesh, buffers: &mut RibbonBuffers) {
    if let Some(VertexAttributeValues::Float32x3(v)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
        std::mem::swap(v, &mut buffers.positions);
    }
    if let Some(VertexAttributeValues::Float32x3(v)) = mesh.attribute_mut(Mesh::ATTRIBUTE_NORMAL) {
        std::mem::swap(v, &mut buffers.normals);
    }
    if let Some(VertexAttributeValues::Float32x2(v)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_0) {
        std::mem::swap(v, &mut buffers.uvs);
    }
    if let Some(VertexAttributeValues::Float32x4(v)) = mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR) {
        std::mem::swap(v, &mut buffers.colors);
    }
    if let Some(Indices::U32(v)) = mesh.indices_mut() {
        std::mem::swap(v, &mut buffers.indices);
    }
}

/// Show or hide a ribbon's helper entity. Its `InheritedVisibility` is set
/// too: these systems run after Bevy propagated visibility this frame, so
/// the change shows this frame rather than the next.
pub(crate) fn show_ribbon(visibility: &mut Mut<Visibility>, inherited: &mut Mut<InheritedVisibility>, on: bool) {
    let (want, want_inherited) =
        if on { (Visibility::Visible, InheritedVisibility::VISIBLE) } else { (Visibility::Hidden, InheritedVisibility::HIDDEN) };
    if **visibility != want {
        **visibility = want;
    }
    if **inherited != want_inherited {
        **inherited = want_inherited;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_go_from_start_to_end_or_follow_the_curve() {
        let w = LineWidth::StartEnd { start: 1.0, end: 0.0 };
        assert_eq!(w.at(0.0), 1.0);
        assert_eq!(w.at(0.25), 0.75);
        assert_eq!(w.at(2.0), 0.0, "clamped to the end");
        let c = LineWidth::Curve {
            multiplier: 2.0,
            keys: vec![CurveKey { time: 0.0, value: 0.0 }, CurveKey { time: 0.5, value: 1.0 }, CurveKey { time: 1.0, value: 0.5 }],
        };
        assert_eq!(c.at(0.0), 0.0);
        assert_eq!(c.at(0.25), 1.0);
        assert_eq!(c.at(0.5), 2.0);
        assert_eq!(c.at(0.75), 1.5);
        assert_eq!(c.at(1.0), 1.0);
        assert_eq!(LineWidth::Curve { multiplier: 1.0, keys: vec![] }.at(0.5), 0.0, "no keys: Unity's empty curve");
        assert_eq!(evaluate_curve(&[CurveKey { time: 0.3, value: 4.0 }], 0.9), 4.0, "one key: constant");
        assert_eq!(LineWidth::StartEnd { start: -1.0, end: -1.0 }.at(0.5), 0.0, "never negative");
    }

    #[test]
    fn colours_blend_between_keys() {
        let c = LineColor::StartEnd { start: Color::linear_rgba(1.0, 0.0, 0.0, 1.0), end: Color::linear_rgba(0.0, 0.0, 1.0, 0.0) };
        let mid = c.at(0.5);
        assert!((mid.red - 0.5).abs() < 1e-6 && (mid.blue - 0.5).abs() < 1e-6 && (mid.alpha - 0.5).abs() < 1e-6, "{mid:?}");
        let g = LineColor::Gradient {
            keys: vec![
                ColorKey { time: 0.0, color: Color::linear_rgb(0.0, 0.0, 0.0) },
                ColorKey { time: 0.5, color: Color::linear_rgb(1.0, 1.0, 1.0) },
                ColorKey { time: 1.0, color: Color::linear_rgb(1.0, 0.0, 0.0) },
            ],
        };
        assert!((g.at(0.25).green - 0.5).abs() < 1e-6);
        assert!((g.at(0.75).green - 0.5).abs() < 1e-6 && (g.at(0.75).red - 1.0).abs() < 1e-6);
        assert_eq!(LineColor::Gradient { keys: vec![] }.at(0.3), LinearRgba::WHITE);
    }

    #[test]
    fn swapping_buffers_into_the_mesh_moves_the_data_and_keeps_the_memory() {
        let mut mesh = empty_ribbon_mesh();
        let points = [
            RibbonPoint { position: Vec3::ZERO, width: 1.0, color: LinearRgba::WHITE },
            RibbonPoint { position: Vec3::X, width: 1.0, color: LinearRgba::WHITE },
        ];
        let mut buffers = RibbonBuffers::default();
        let line = [
            RibbonPoint { position: Vec3::ZERO, width: 1.0, color: LinearRgba::WHITE },
            RibbonPoint { position: Vec3::X, width: 1.0, color: LinearRgba::WHITE },
            RibbonPoint { position: Vec3::new(2.0, 0.0, 0.0), width: 1.0, color: LinearRgba::WHITE },
        ];
        build_ribbon(&line, false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut buffers);
        write_ribbon_mesh(&mut mesh, &mut buffers);
        assert_eq!(mesh.count_vertices(), 6);
        assert_eq!(mesh.indices().map(|i| i.len()), Some(12));
        assert_eq!(buffers.positions.len(), 4, "the mesh's old vectors came back");
        // Next rebuild: the old vectors are refilled and swapped again.
        build_ribbon(&points, false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut buffers);
        write_ribbon_mesh(&mut mesh, &mut buffers);
        assert_eq!(mesh.count_vertices(), 4);
        assert!(buffers.positions.capacity() >= 6, "the previous frame's memory is reused");
    }
}
