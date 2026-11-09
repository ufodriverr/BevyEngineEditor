//! Unity's Particle System Force Field: a volume (sphere, hemisphere,
//! cylinder or box) that pushes, pulls, swirls and slows the particles of
//! the systems whose External Forces module is on (and lets it in: its
//! Influence Filter). GameObject ▸ Effects ▸ Particle System Force Field;
//! the Scene view draws its shape while it is selected.
//!
//! The simulation gets the fields as [`ForceFieldSample`]s (made once a frame
//! in `mod.rs`, only while some running system has External Forces on) and
//! asks [`field_velocity_change`] per particle.

use bevy::math::Affine3A;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::modules::{ExternalForcesModule, InfluenceFilter, MinMaxCurve3};
use super::sim::hash01;
use crate::create_menu::{CreateMenuAppExt, CreateMenuItem};
use crate::curves::MinMaxCurve;
use crate::scene::SceneAppExt;

/// The volume a force field acts in (around the object, in its local axes).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum ForceFieldShape {
    /// A ball of radius End Range.
    #[default]
    Sphere,
    /// The upper half (+Y) of that ball.
    Hemisphere,
    /// Around the local Y axis: radius End Range, `length` tall.
    Cylinder,
    /// A box reaching End Range from the centre along each axis.
    Box,
}

/// Particle System Force Field (Unity's ParticleSystemForceField): forces on
/// the particles inside it. Curves run over each particle's life; forces are
/// accelerations (units per second²) unless said otherwise.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Component, Default, Debug, Clone, PartialEq)]
#[require(Transform, Visibility)]
#[serde(default)]
pub struct ParticleSystemForceField {
    pub shape: ForceFieldShape,
    /// Inside this distance from the centre (or axis) nothing happens.
    pub start_range: f32,
    /// The field's outer edge (units, times the object's scale).
    pub end_range: f32,
    /// Cylinder: its height (centred on the object).
    pub length: f32,
    /// A push along the field's X / Y / Z axes (wind).
    pub direction: MinMaxCurve3,
    /// A pull towards the centre (negative: pushes out).
    pub gravity: MinMaxCurve,
    /// 0..1: where gravity pulls to: 0 = the centre (or axis), 1 = End Range (a shell).
    pub gravity_focus: f32,
    /// Swirl around the field's Y axis (units per second along the swirl).
    pub rotation_speed: MinMaxCurve,
    /// 0..1: how hard particles are dragged into the swirl (1 = at once).
    pub rotation_attraction: MinMaxCurve,
    /// 0..1 per axis (X, Z): how much each particle's swirl axis is tilted at random.
    pub rotation_randomness: Vec2,
    /// Slows the particles: the fraction of velocity lost per second.
    pub drag: MinMaxCurve,
    /// Bigger particles slow down more.
    pub multiply_drag_by_size: bool,
    /// Faster particles slow down more.
    pub multiply_drag_by_velocity: bool,
    /// For External Forces ▸ Influence Filter ▸ Layer Mask (Unity uses the
    /// object's layer; here the field carries its own). Project Settings ▸
    /// Physics ▸ Layers.
    #[reflect(@crate::AssetField::Layer)]
    pub layer: String,
}

impl Default for ParticleSystemForceField {
    fn default() -> Self {
        Self {
            shape: ForceFieldShape::Sphere,
            start_range: 0.0,
            end_range: 5.0,
            length: 5.0,
            direction: MinMaxCurve3::default(),
            gravity: MinMaxCurve::Constant(0.0),
            gravity_focus: 0.0,
            rotation_speed: MinMaxCurve::Constant(0.0),
            rotation_attraction: MinMaxCurve::Constant(0.0),
            rotation_randomness: Vec2::ZERO,
            drag: MinMaxCurve::Constant(0.0),
            multiply_drag_by_size: true,
            multiply_drag_by_velocity: true,
            layer: "Default".to_string(),
        }
    }
}

/// A force field as it is this frame: its settings and where it is.
#[derive(Clone, Copy, Debug)]
pub struct ForceFieldSample<'a> {
    pub entity: Entity,
    /// Its object's name (External Forces ▸ List).
    pub name: Option<&'a str>,
    pub field: &'a ParticleSystemForceField,
    /// World → the field's local space (its scale included: ranges scale with it).
    pub world_to_local: Affine3A,
    /// The field's world rotation (its forces' axes).
    pub rotation: Quat,
}

/// The fields a system with External Forces takes at most (the first ones found).
pub const MAX_FORCE_FIELDS: usize = 64;

/// Whether External Forces lets a field (on `layer`, named `name`) act on its system.
pub fn lets_in(ext: &ExternalForcesModule, layer: &str, name: Option<&str>) -> bool {
    let by_layer = || ext.influence_mask.is_empty() || ext.influence_mask.iter().any(|l| l.trim().eq_ignore_ascii_case(layer.trim()));
    let by_list = || name.is_some_and(|n| ext.influence_list.iter().any(|t| t.object.trim() == n));
    match ext.influence_filter {
        InfluenceFilter::LayerMask => by_layer(),
        InfluenceFilter::List => by_list(),
        InfluenceFilter::LayerMaskAndList => by_layer() || by_list(),
    }
}

// Salts of the particles' random numbers for the fields' curves.
const SALT_DIRECTION: u32 = 40; // 40..42
const SALT_GRAVITY: u32 = 43;
const SALT_SPIN: u32 = 44;
const SALT_ATTRACT: u32 = 45;
const SALT_DRAG: u32 = 46;
const SALT_TILT: u32 = 47; // 47, 48

/// How much one field changes a particle's velocity this step (world space):
/// nothing outside its shape or inside Start Range. `position` and
/// `velocity` are the particle's (world), `size` its size, `t` its life
/// 0..1, `seed` its random seed.
#[allow(clippy::too_many_arguments)]
pub fn field_velocity_change(s: &ForceFieldSample, position: Vec3, velocity: Vec3, size: f32, t: f32, seed: u32, dt: f32) -> Vec3 {
    let f = s.field;
    let local = s.world_to_local.transform_point3(position);
    let end = f.end_range.max(0.0);
    let (distance, inside) = match f.shape {
        ForceFieldShape::Sphere => (local.length(), local.length() <= end),
        ForceFieldShape::Hemisphere => (local.length(), local.length() <= end && local.y >= 0.0),
        ForceFieldShape::Cylinder => {
            let d = Vec2::new(local.x, local.z).length();
            (d, d <= end && local.y.abs() <= f.length.max(0.0) * 0.5)
        }
        ForceFieldShape::Box => {
            let d = local.abs().max_element();
            (d, d <= end)
        }
    };
    if !inside || distance < f.start_range.max(0.0) {
        return Vec3::ZERO;
    }
    let r = |salt: u32| hash01(seed, salt);
    // Accelerations in the field's local axes.
    let mut accel = f.direction.evaluate(t, Vec3::new(r(SALT_DIRECTION), r(SALT_DIRECTION + 1), r(SALT_DIRECTION + 2)));
    let gravity = f.gravity.evaluate(t, r(SALT_GRAVITY));
    if gravity != 0.0 {
        let focus = f.gravity_focus.clamp(0.0, 1.0) * end;
        let target = match f.shape {
            ForceFieldShape::Cylinder => {
                let out = Vec2::new(local.x, local.z).normalize_or_zero() * focus;
                Vec3::new(out.x, local.y, out.y)
            }
            _ => local.normalize_or_zero() * focus,
        };
        accel += (target - local).normalize_or_zero() * gravity;
    }
    let mut change = s.rotation * accel * dt;
    let spin = f.rotation_speed.evaluate(t, r(SALT_SPIN));
    if spin != 0.0 {
        let tilt = f.rotation_randomness.clamp(Vec2::ZERO, Vec2::ONE) * Vec2::new(r(SALT_TILT) * 2.0 - 1.0, r(SALT_TILT + 1) * 2.0 - 1.0);
        let axis = Vec3::new(tilt.x, 1.0, tilt.y).normalize();
        let radial = local - axis * local.dot(axis);
        let tangent = s.rotation * axis.cross(radial).normalize_or_zero();
        if tangent != Vec3::ZERO {
            let attraction = f.rotation_attraction.evaluate(t, r(SALT_ATTRACT)).clamp(0.0, 1.0);
            // Attraction 1 sets the swirl's speed at once; 0 eases into it over a second.
            let k = (attraction + (1.0 - attraction) * dt).min(1.0);
            change += tangent * (spin - velocity.dot(tangent)) * k;
        }
    }
    let mut drag = f.drag.evaluate(t, r(SALT_DRAG));
    if drag > 0.0 {
        if f.multiply_drag_by_size {
            drag *= size;
        }
        if f.multiply_drag_by_velocity {
            drag *= velocity.length();
        }
        change -= velocity * (drag * dt).min(1.0);
    }
    change
}

pub(crate) fn build(app: &mut App) {
    app.register_scene_component::<ParticleSystemForceField>("Effects").add_create_menu_item(CreateMenuItem {
        menu: "Effects",
        label: "Particle System Force Field",
        kind: "particle_force_field",
        spawn: spawn_force_field,
    });
    crate::scene_pick::VolumePickerAppExt::add_volume_picker(app, "particle force fields", pick_force_fields);
}

/// How far around a force field the Scene view's Ctrl+click finds it
/// (metres, times its scale): it has no mesh to click.
const PICK_RADIUS: f32 = 0.5;

/// The Scene view's Ctrl+click: the nearest force field the ray passes.
fn pick_force_fields(world: &mut World, ray: Ray3d) -> Option<(Entity, f32)> {
    let mut q = world.query_filtered::<(Entity, &GlobalTransform), (With<ParticleSystemForceField>, Without<crate::components::EditorOnly>)>();
    q.iter(world)
        .filter_map(|(e, gt)| crate::scene_pick::ray_sphere(ray, gt.translation(), PICK_RADIUS * gt.scale().abs().max_element()).map(|t| (e, t)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// GameObject ▸ Effects ▸ Particle System Force Field: a field at the
/// selected object, as its child (like the particle systems).
fn spawn_force_field(world: &mut World, context: Option<Entity>) -> Entity {
    let e = world
        .spawn((Name::new("Particle System Force Field"), Transform::default(), Visibility::default(), ParticleSystemForceField::default()))
        .id();
    if let Some(parent) = context.filter(|c| world.get_entity(*c).is_ok()) {
        world.entity_mut(e).insert(ChildOf(parent));
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::particles::modules::ForceFieldTarget;

    fn sample(field: &ParticleSystemForceField) -> ForceFieldSample<'_> {
        ForceFieldSample { entity: Entity::PLACEHOLDER, name: Some("Field"), field, world_to_local: Affine3A::IDENTITY, rotation: Quat::IDENTITY }
    }

    #[test]
    fn a_field_acts_between_its_start_and_end_range_only() {
        let field = ParticleSystemForceField {
            start_range: 1.0,
            end_range: 4.0,
            direction: MinMaxCurve3::constant(Vec3::new(0.0, 10.0, 0.0)),
            ..default()
        };
        let s = sample(&field);
        let at = |p: Vec3| field_velocity_change(&s, p, Vec3::ZERO, 1.0, 0.5, 1, 0.1);
        assert_eq!(at(Vec3::new(0.5, 0.0, 0.0)), Vec3::ZERO, "inside Start Range");
        assert!((at(Vec3::new(2.0, 0.0, 0.0)) - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5, "10 units/s² for 0.1 s");
        assert_eq!(at(Vec3::new(4.5, 0.0, 0.0)), Vec3::ZERO, "past End Range");
        // The object's scale scales the range.
        let scaled = ForceFieldSample { world_to_local: Affine3A::from_scale(Vec3::splat(2.0)).inverse(), ..s };
        assert_ne!(field_velocity_change(&scaled, Vec3::new(6.0, 0.0, 0.0), Vec3::ZERO, 1.0, 0.5, 1, 0.1), Vec3::ZERO);
        // A hemisphere only above its centre; a cylinder only within its length.
        let hemi = ParticleSystemForceField { shape: ForceFieldShape::Hemisphere, ..field.clone() };
        assert_eq!(field_velocity_change(&sample(&hemi), Vec3::new(0.0, -2.0, 0.0), Vec3::ZERO, 1.0, 0.5, 1, 0.1), Vec3::ZERO);
        let cyl = ParticleSystemForceField { shape: ForceFieldShape::Cylinder, length: 2.0, ..field.clone() };
        assert_ne!(field_velocity_change(&sample(&cyl), Vec3::new(2.0, 0.9, 0.0), Vec3::ZERO, 1.0, 0.5, 1, 0.1), Vec3::ZERO);
        assert_eq!(field_velocity_change(&sample(&cyl), Vec3::new(2.0, 1.1, 0.0), Vec3::ZERO, 1.0, 0.5, 1, 0.1), Vec3::ZERO);
    }

    #[test]
    fn gravity_pulls_to_the_centre_or_the_focus_shell_and_drag_slows() {
        let field = ParticleSystemForceField { gravity: MinMaxCurve::Constant(5.0), ..default() };
        let v = field_velocity_change(&sample(&field), Vec3::new(3.0, 0.0, 0.0), Vec3::ZERO, 1.0, 0.0, 1, 1.0);
        assert!((v - Vec3::new(-5.0, 0.0, 0.0)).length() < 1e-5, "{v}");
        // Focus 1: pulled out to End Range (5) from 3.
        let shell = ParticleSystemForceField { gravity_focus: 1.0, ..field };
        let v = field_velocity_change(&sample(&shell), Vec3::new(3.0, 0.0, 0.0), Vec3::ZERO, 1.0, 0.0, 1, 1.0);
        assert!(v.x > 4.9, "{v}");
        let drag = ParticleSystemForceField { drag: MinMaxCurve::Constant(0.5), multiply_drag_by_size: false, multiply_drag_by_velocity: false, ..default() };
        let v = field_velocity_change(&sample(&drag), Vec3::X, Vec3::new(4.0, 0.0, 0.0), 1.0, 0.0, 1, 0.5);
        assert!((v - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-5, "a quarter of the speed in half a second: {v}");
    }

    #[test]
    fn rotation_swirls_around_the_y_axis() {
        let field = ParticleSystemForceField { rotation_speed: MinMaxCurve::Constant(2.0), rotation_attraction: MinMaxCurve::Constant(1.0), ..default() };
        let v = field_velocity_change(&sample(&field), Vec3::new(1.0, 0.0, 0.0), Vec3::ZERO, 1.0, 0.0, 1, 0.1);
        // Y × X = -Z: the swirl's direction at +X.
        assert!((v - Vec3::new(0.0, 0.0, -2.0)).length() < 1e-5, "{v}");
    }

    #[test]
    fn the_influence_filter_picks_fields_by_layer_or_name() {
        let mut ext = ExternalForcesModule::default();
        assert!(lets_in(&ext, "Default", None), "an empty mask: every field");
        ext.influence_mask = vec!["Water".into()];
        assert!(!lets_in(&ext, "Default", Some("Wind")));
        assert!(lets_in(&ext, "water", Some("Wind")));
        ext.influence_filter = InfluenceFilter::List;
        ext.influence_list = vec![ForceFieldTarget { object: "Wind".into() }];
        assert!(lets_in(&ext, "Default", Some("Wind")) && !lets_in(&ext, "Water", Some("Vortex")));
        ext.influence_filter = InfluenceFilter::LayerMaskAndList;
        assert!(lets_in(&ext, "Water", Some("Vortex")) && lets_in(&ext, "Default", Some("Wind")) && !lets_in(&ext, "Default", None));
    }
}
