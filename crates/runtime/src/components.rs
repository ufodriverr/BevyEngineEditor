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
        }
    }
}

/// Scene-wide settings (background, ambient light). Put one in each scene.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Environment {
    pub clear_color: Color,
    pub ambient_color: Color,
    /// Ambient brightness in cd/m² (Bevy's default is 80).
    pub ambient_brightness: f32,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            clear_color: Color::srgb(0.16, 0.18, 0.22),
            ambient_color: Color::WHITE,
            ambient_brightness: 300.0,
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

/// Simple keyboard controller: WASD / arrow keys move on the XZ plane,
/// Space / Shift (or E / Q) move up / down.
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
