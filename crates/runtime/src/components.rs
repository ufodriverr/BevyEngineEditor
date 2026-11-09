//! Authoring components: plain, serializable data that describes a scene.
//!
//! The editor saves only these (plus a few Bevy built-ins such as `Name`,
//! `Transform` and the light components). Runtime-only components such as
//! `Mesh3d`, `MeshMaterial3d` or `Camera3d` are derived from them by the
//! systems in [`crate::sync`], so scene files stay small, readable and
//! easy for both humans and LLMs to edit.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Marks entities that belong to the editor itself (editor camera, helpers…).
/// They never show up in the hierarchy and are never saved.
#[derive(Component, Reflect, Default, Clone, Copy, Debug)]
#[reflect(Component, Default)]
pub struct EditorOnly;

/// The editor's own view of the world: its cameras, Scene view grid and axes,
/// asset preview and (attached) window. While game code runs they carry
/// [`HiddenFromGame`], so a game's `Single<&Camera>`, its loop over
/// `With<Camera3d>` or its despawn of `With<Camera>` finds only its own, as
/// a Unity game never sees the Scene view camera. (Plain [`EditorOnly`]
/// entities, such as particle meshes, are part of what the game shows.)
#[derive(Component, Reflect, Default, Clone, Copy, Debug)]
#[reflect(Component, Default)]
#[require(EditorOnly)]
pub struct EditorView;

/// A disabling component (Bevy's default query filters, registered by the
/// runtime plugin): queries skip entities that carry it unless they ask with
/// `Allow<HiddenFromGame>`. The editor puts it on [`EditorView`] entities
/// while game code runs (from after `PreUpdate` to the end of `Update`).
#[derive(Component, Default, Clone, Copy, Debug)]
pub struct HiddenFromGame;

/// Register [`HiddenFromGame`] as a disabling component once. Queries take
/// the default filters when they are first used, so this runs while the app
/// is built, before any system.
pub fn register_hidden_from_game(world: &mut World) {
    let id = world.register_component::<HiddenFromGame>();
    let registered = world
        .get_resource::<bevy::ecs::entity_disabling::DefaultQueryFilters>()
        .is_some_and(|f| f.disabling_ids().any(|d| d == id));
    if !registered {
        world.register_disabling_component::<HiddenFromGame>();
    }
}

/// Marker: the entity's material comes from another plugin (e.g. a custom
/// shader), so the runtime must not add or manage a `StandardMaterial` for it.
#[derive(Component, Reflect, Default, Clone, Copy, Debug)]
#[reflect(Component, Default)]
pub struct UsesCustomMaterial;

/// A procedural mesh. Turned into a `Mesh3d` automatically.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub enum MeshPrimitive {
    Cube { size: Vec3 },
    Sphere { radius: f32 },
    Plane { size: Vec2 },
    Cylinder { radius: f32, height: f32 },
    Capsule { radius: f32, length: f32 },
    Cone { radius: f32, height: f32 },
    Torus { minor_radius: f32, major_radius: f32 },
}

impl Default for MeshPrimitive {
    fn default() -> Self {
        MeshPrimitive::Cube { size: Vec3::ONE }
    }
}

impl MeshPrimitive {
    pub fn to_mesh(&self) -> Mesh {
        match *self {
            MeshPrimitive::Cube { size } => Cuboid::new(size.x, size.y, size.z).into(),
            MeshPrimitive::Sphere { radius } => Sphere::new(radius).mesh().uv(48, 24),
            // About 4 quads per unit (at most 128 per side), so vertex shaders have vertices to move.
            MeshPrimitive::Plane { size } => {
                let subdivisions = (size.x.max(size.y) * 4.0).round().clamp(1.0, 128.0) as u32 - 1;
                Plane3d::default().mesh().size(size.x, size.y).subdivisions(subdivisions).into()
            }
            MeshPrimitive::Cylinder { radius, height } => Cylinder::new(radius, height).into(),
            MeshPrimitive::Capsule { radius, length } => Capsule3d::new(radius, length).into(),
            MeshPrimitive::Cone { radius, height } => Cone { radius, height }.into(),
            MeshPrimitive::Torus { minor_radius, major_radius } => {
                Torus::new(major_radius - minor_radius, major_radius + minor_radius).into()
            }
        }
    }

    /// Parse a friendly shape name ("cube", "sphere", …) into a default-sized primitive.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "cube" | "box" | "cuboid" => MeshPrimitive::Cube { size: Vec3::ONE },
            "sphere" | "ball" => MeshPrimitive::Sphere { radius: 0.5 },
            "plane" | "ground" | "floor" => MeshPrimitive::Plane { size: Vec2::splat(10.0) },
            "cylinder" => MeshPrimitive::Cylinder { radius: 0.5, height: 1.0 },
            "capsule" => MeshPrimitive::Capsule { radius: 0.5, length: 1.0 },
            "cone" => MeshPrimitive::Cone { radius: 0.5, height: 1.0 },
            "torus" | "donut" | "ring" => MeshPrimitive::Torus { minor_radius: 0.15, major_radius: 0.5 },
            _ => return None,
        })
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            MeshPrimitive::Cube { .. } => "Cube",
            MeshPrimitive::Sphere { .. } => "Sphere",
            MeshPrimitive::Plane { .. } => "Plane",
            MeshPrimitive::Cylinder { .. } => "Cylinder",
            MeshPrimitive::Capsule { .. } => "Capsule",
            MeshPrimitive::Cone { .. } => "Cone",
            MeshPrimitive::Torus { .. } => "Torus",
        }
    }
}

/// Surface material for a [`MeshPrimitive`]. Turned into a `StandardMaterial`.
/// The same fields make up a material file (see [`crate::material_asset`]).
#[derive(Component, Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Component, Default, Debug, Clone)]
#[serde(default)]
pub struct MaterialSpec {
    pub base_color: Color,
    /// 0 = dielectric, 1 = metal.
    pub metallic: f32,
    /// 0 = mirror, 1 = fully rough.
    pub roughness: f32,
    pub emissive: Color,
    /// Multiplier applied to `emissive` (use > 1 for bloom-y glow).
    pub emissive_strength: f32,
    /// Asset path of a base color texture, e.g. "textures/brick.png". Empty = none.
    #[reflect(@crate::AssetField::Image)]
    pub texture: String,
    pub unlit: bool,
    pub double_sided: bool,
    /// Use alpha blending (needed for `base_color` alpha < 1).
    pub transparent: bool,
}

impl Default for MaterialSpec {
    fn default() -> Self {
        Self {
            base_color: Color::srgb(0.8, 0.8, 0.8),
            metallic: 0.0,
            roughness: 0.5,
            emissive: Color::BLACK,
            emissive_strength: 1.0,
            texture: String::new(),
            unlit: false,
            double_sided: false,
            transparent: false,
        }
    }
}

impl MaterialSpec {
    pub fn with_color(color: Color) -> Self {
        Self { base_color: color, ..default() }
    }
}

/// A glTF / GLB model loaded from the project's assets folder.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct GltfModel {
    /// Path relative to the assets folder, e.g. "models/robot.glb".
    #[reflect(@crate::AssetField::Model)]
    pub path: String,
    /// Which glTF scene to spawn (almost always 0).
    pub scene: usize,
}

/// A mesh loaded from a file, like Unity's MeshFilter with a mesh asset: a
/// glTF mesh primitive such as `models/rock.glb#Mesh0/Primitive0` (games
/// imported into the editor use this for meshes their code built). Drawn
/// with the entity's `MaterialSpec`.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct MeshAsset {
    /// Path relative to the assets folder, with the glTF label.
    pub path: String,
}

/// Components of an imported game that the editor doesn't know (the game's
/// own types), kept as data: shown in the Inspector, saved with the scene,
/// readable by scripts through `this.get("ImportedData")`.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct ImportedData {
    pub components: Vec<ImportedComponent>,
}

#[derive(Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone)]
pub struct ImportedComponent {
    /// The game's type, e.g. `my_game::Enemy`.
    pub type_path: String,
    /// Its value as RON (empty when the type isn't reflected).
    pub value: String,
}

/// An instance of another scene file (a prefab), spawned as this entity's
/// children. Edit the file (open it as a scene) and every instance updates.
/// The children are not saved with the scene that contains the instance.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct Prefab {
    /// Scene file relative to the assets folder, e.g. "prefabs/lamp.scn.ron".
    #[reflect(@crate::AssetField::Prefab)]
    pub path: String,
}

/// True for entities whose children are spawned from an asset (glTF models,
/// prefab instances): those children are runtime-only and never saved.
/// Type data for components that hold live state: not saved with the scene,
/// but shown next to the saved components in the Inspector (e.g. a running
/// script's variables). Use `#[reflect(Component, LiveState)]`.
#[derive(Clone)]
pub struct ReflectLiveState;

impl<T> bevy::reflect::FromType<T> for ReflectLiveState {
    fn from_type() -> Self {
        Self
    }
}

pub fn is_instance_root(world: &World, e: Entity) -> bool {
    world.get::<GltfModel>(e).is_some()
        || world.get::<Prefab>(e).is_some()
        // A game's `WorldAssetRoot` (a glTF scene it spawns): Bevy builds the
        // children from the asset, so they are not scene data of their own.
        || world.get::<bevy::world_serialization::WorldAssetRoot>(e).is_some()
}

/// A camera that belongs to the scene (the "game" camera). In the editor it
/// is inactive while editing; in Play mode the primary one renders the game.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct GameCamera {
    pub primary: bool,
    pub fov_degrees: f32,
    pub near: f32,
    pub far: f32,
    pub orthographic: bool,
    /// Vertical size of the view in world units when `orthographic` is on.
    pub ortho_height: f32,
    pub order: isize,
    /// A 2D camera (Bevy's `Camera2d`: sprites and 2D meshes, always
    /// orthographic, looking down -Z). Scenes saved without it load as 3D.
    #[reflect(default)]
    pub two_d: bool,
}

impl Default for GameCamera {
    fn default() -> Self {
        Self {
            primary: true,
            fov_degrees: 60.0,
            near: 0.1,
            far: 1000.0,
            orthographic: false,
            ortho_height: 10.0,
            order: 0,
            two_d: false,
        }
    }
}

impl GameCamera {
    /// A 2D camera showing `height` world units vertically (z from -1000 to
    /// 1000 in front of it, like Bevy's `Camera2d`).
    pub fn new_2d(height: f32) -> Self {
        Self { two_d: true, orthographic: true, ortho_height: height, near: -1000.0, far: 1000.0, ..default() }
    }

    /// The settings of a Bevy camera: a game's own (adopted) or one being
    /// imported. Orthographic sizes that depend on the window (`WindowSize`,
    /// Bevy's 2D default of one unit per pixel, and the `Auto*` / horizontal
    /// modes) are measured against the game's window size `resolution`, so the
    /// Game view shows what the game's window would.
    pub fn from_camera(cam: &Camera, projection: Option<&Projection>, two_d: bool, resolution: Vec2) -> Self {
        let mut gc = if two_d { Self::new_2d(resolution.y) } else { Self::default() };
        gc.primary = cam.is_active;
        gc.order = cam.order;
        match projection {
            Some(Projection::Perspective(p)) if !two_d => {
                gc.fov_degrees = p.fov.to_degrees();
                gc.near = p.near;
                gc.far = p.far;
            }
            Some(Projection::Orthographic(o)) => {
                gc.orthographic = true;
                gc.near = o.near;
                gc.far = o.far;
                gc.ortho_height = visible_height(&o.scaling_mode, resolution) * o.scale;
            }
            _ => {}
        }
        gc
    }
}

#[cfg(test)]
mod camera_tests {
    use super::*;
    use bevy::camera::ScalingMode;

    fn ortho(mode: ScalingMode, scale: f32) -> Projection {
        Projection::Orthographic(OrthographicProjection { scaling_mode: mode, scale, ..OrthographicProjection::default_2d() })
    }

    #[test]
    fn adopted_2d_cameras_show_the_game_window() {
        let res = Vec2::new(1280.0, 720.0);
        let cam = Camera::default();
        // Bevy's 2D default: one unit per pixel of the game's window.
        let gc = GameCamera::from_camera(&cam, Some(&ortho(ScalingMode::WindowSize, 1.0)), true, res);
        assert!(gc.two_d && gc.orthographic && gc.ortho_height == 720.0);
        assert_eq!((gc.near, gc.far), (-1000.0, 1000.0));
        let h = |mode, scale| GameCamera::from_camera(&cam, Some(&ortho(mode, scale)), true, res).ortho_height;
        assert_eq!(h(ScalingMode::WindowSize, 0.5), 360.0, "zoomed in");
        assert_eq!(h(ScalingMode::FixedVertical { viewport_height: 20.0 }, 1.0), 20.0);
        assert_eq!(h(ScalingMode::FixedHorizontal { viewport_width: 1280.0 }, 1.0), 720.0);
        assert_eq!(h(ScalingMode::AutoMin { min_width: 1600.0, min_height: 100.0 }, 1.0), 900.0);
        assert_eq!(h(ScalingMode::AutoMax { max_width: 1600.0, max_height: 100.0 }, 1.0), 100.0);
        // A 3D perspective camera keeps its lens.
        let p = Projection::Perspective(PerspectiveProjection { fov: 1.0, near: 0.5, far: 50.0, ..default() });
        let gc = GameCamera::from_camera(&cam, Some(&p), false, res);
        assert!(!gc.two_d && !gc.orthographic && (gc.fov_degrees - 1f32.to_degrees()).abs() < 1e-4 && gc.far == 50.0);
    }
}

/// World units an orthographic projection shows vertically in a window of
/// `resolution` pixels.
pub(crate) fn visible_height(mode: &bevy::camera::ScalingMode, resolution: Vec2) -> f32 {
    use bevy::camera::ScalingMode;
    // Height per unit of width.
    let tall = resolution.y / resolution.x.max(1.0);
    match *mode {
        ScalingMode::WindowSize => resolution.y,
        ScalingMode::FixedVertical { viewport_height } => viewport_height,
        ScalingMode::FixedHorizontal { viewport_width } => viewport_width * tall,
        ScalingMode::AutoMin { min_width, min_height } => min_height.max(min_width * tall),
        ScalingMode::AutoMax { max_width, max_height } => max_height.min(max_width * tall),
        ScalingMode::Fixed { height, .. } => height,
    }
}

/// A 2D sprite (Unity's Sprite Renderer): becomes Bevy's `Sprite`, which 2D
/// cameras draw (the 2D Scene view and a 2D game camera).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct SpriteRenderer {
    /// Asset path of the image, e.g. "sprites/player.png". Empty = a plain
    /// rectangle of `color`.
    #[reflect(@crate::AssetField::Image)]
    pub image: String,
    /// Tint of the image (the rectangle's colour without one).
    pub color: Color,
    /// Size in world units; [0, 0] = the image's own size in pixels (one
    /// frame's size for a sheet; 1 x 1 without an image).
    pub size: Vec2,
    pub flip_x: bool,
    pub flip_y: bool,
    /// A sprite sheet: the image is a grid of equal frames, columns x rows.
    /// [1, 1] (or [0, 0]) = the whole image is one sprite.
    #[reflect(default)]
    pub sheet: UVec2,
    /// The frame of the sheet to show, row by row from the top left.
    #[reflect(default)]
    pub frame: u32,
}

impl SpriteRenderer {
    /// Columns x rows of the sheet (at least 1 x 1).
    pub fn cells(&self) -> UVec2 {
        self.sheet.max(UVec2::ONE)
    }
}

impl Default for SpriteRenderer {
    fn default() -> Self {
        Self {
            image: String::new(),
            color: Color::WHITE,
            size: Vec2::ZERO,
            flip_x: false,
            flip_y: false,
            sheet: UVec2::ONE,
            frame: 0,
        }
    }
}

/// Scene-wide lighting settings (Unity's Lighting window ▸ Environment):
/// background, sky, sun, ambient light and reflections. Put one in each
/// scene; Window ▸ Rendering ▸ Lighting edits it (see docs/LIGHTING.md).
///
/// Fields added after the first version default to what scenes had then
/// (no sky, the flat ambient colour), so older scenes look the same; a new
/// Environment gets Unity's defaults (procedural sky lighting the scene).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Environment {
    /// The background when there is no sky (Unity's camera Solid Color).
    pub clear_color: Color,
    /// Ambient Source Color: the ambient light's colour.
    pub ambient_color: Color,
    /// Ambient brightness in cd/m² for the Color and Gradient sources
    /// (Bevy's default is 80).
    pub ambient_brightness: f32,
    /// The sky drawn behind everything (Unity's Skybox Material).
    #[reflect(default)]
    pub sky: crate::lighting::Sky,
    /// The directional light that is the sun (its name; Unity's Sun Source):
    /// the procedural sky draws its disk and scatters its light. Empty: the
    /// brightest directional light.
    #[reflect(default)]
    #[reflect(@crate::AssetField::Object)]
    pub sun: String,
    /// Where ambient light comes from (Unity's Environment Lighting Source).
    #[reflect(default)]
    pub ambient_source: crate::lighting::AmbientSource,
    /// Ambient Source Gradient: sky, equator and ground colours.
    #[reflect(default)]
    pub ambient_gradient: crate::lighting::AmbientGradient,
    /// Ambient Source Skybox: Unity's Intensity Multiplier.
    #[reflect(default = "crate::lighting::one")]
    pub ambient_intensity: f32,
    /// Environment Reflections: source, resolution, intensity.
    #[reflect(default)]
    pub reflections: crate::lighting::Reflections,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            clear_color: Color::srgb(0.16, 0.18, 0.22),
            ambient_color: Color::WHITE,
            ambient_brightness: 300.0,
            sky: crate::lighting::Sky::procedural(),
            sun: String::new(),
            ambient_source: crate::lighting::AmbientSource::Skybox,
            ambient_gradient: default(),
            ambient_intensity: 1.0,
            reflections: default(),
        }
    }
}

impl Environment {
    /// A background colour and flat ambient light, no sky: what every
    /// scene had before the Lighting window (imported scenes use it).
    pub fn solid(clear_color: Color, ambient_color: Color, ambient_brightness: f32) -> Self {
        Self {
            clear_color,
            ambient_color,
            ambient_brightness,
            sky: default(),
            ambient_source: crate::lighting::AmbientSource::Color,
            ..default()
        }
    }
}

// ---------------------------------------------------------------------------
// Built-in behaviours (run only in Play mode)
// ---------------------------------------------------------------------------

/// Spins the entity around an axis.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Rotator {
    pub axis: Vec3,
    pub degrees_per_second: f32,
}

impl Default for Rotator {
    fn default() -> Self {
        Self { axis: Vec3::Y, degrees_per_second: 90.0 }
    }
}

/// Moves the entity back and forth along an axis (sine wave around its start position).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Oscillator {
    pub axis: Vec3,
    pub amplitude: f32,
    pub frequency_hz: f32,
}

impl Default for Oscillator {
    fn default() -> Self {
        Self { axis: Vec3::Y, amplitude: 0.5, frequency_hz: 0.5 }
    }
}

/// Moves the entity with a constant velocity (world space, units/second).
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Mover {
    pub velocity: Vec3,
}

/// The object's tag (Unity's GameObject.tag): a label from the project's
/// list (Edit ▸ Project Settings ▸ Tags) that scripts find objects by
/// (`find_with_tag("Enemy")`, `this.tag`). An object without one is
/// "Untagged". The Inspector shows it in its header, not as a card.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Tag(pub String);

/// The tag an object without a [`Tag`] has (Unity's).
pub const UNTAGGED: &str = "Untagged";

/// Simple player controller: the project's Move input action (WASD, arrow
/// keys, the left stick; Project Settings ▸ Input) moves on the XZ plane,
/// Jump / Crouch (Space / C) up and down.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct KeyboardController {
    pub speed: f32,
    /// Turn to face the movement direction.
    pub face_movement: bool,
    pub allow_vertical: bool,
}

impl Default for KeyboardController {
    fn default() -> Self {
        Self { speed: 5.0, face_movement: true, allow_vertical: false }
    }
}

/// Keeps the entity at an offset from a target entity (found by name) and looks at it.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct FollowTarget {
    /// `Name` of the entity to follow.
    #[reflect(@crate::AssetField::Object)]
    pub target: String,
    pub offset: Vec3,
    /// 0 = never catches up, higher = snappier. 0 disables smoothing.
    pub smoothing: f32,
    pub look_at: bool,
}

impl Default for FollowTarget {
    fn default() -> Self {
        Self { target: String::new(), offset: Vec3::new(0.0, 5.0, 10.0), smoothing: 5.0, look_at: true }
    }
}

/// Runtime-only: the start position recorded by an [`Oscillator`] when play begins.
#[derive(Component, Clone, Copy, Debug)]
pub struct OscillatorOrigin(pub Vec3);
