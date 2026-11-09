//! Physics queries' plain types (Unity's `Physics.Raycast`, `SphereCast`,
//! `CapsuleCast`, `BoxCast`, `OverlapSphere`, `OverlapBox`, `OverlapCapsule`,
//! `CheckSphere`): what a query sees ([`QueryFilter`]: layers, triggers,
//! excluded objects), the shapes it uses ([`QueryShape`]) and what it returns
//! ([`QueryHit`]).
//!
//! The queries themselves are in `editor_physics::queries` (avian does the
//! geometry): `PhysicsQueries` for Rust games, the script functions, and the
//! [`PhysicsQueryHooks`] the editor's `editor.raycast` / `editor.overlap` /
//! `editor.bounds` / `editor.drop_to_ground` call (the editor crate doesn't
//! depend on the physics crate). All of them take these types, so the layer,
//! trigger and exclusion rules are written once.

use bevy::prelude::*;

use crate::project::PhysicsSettings;

/// Which collision layers a query sees (Unity's `layerMask`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QueryLayers {
    /// Every layer but Ignore Raycast (Unity's `Physics.DefaultRaycastLayers`).
    #[default]
    Default,
    /// Every layer, Ignore Raycast included (Unity's `Physics.AllLayers`).
    All,
    /// These layer bits (bit i = the project's layer i).
    Mask(u32),
}

impl QueryLayers {
    /// The layers named (Project Settings > Physics > Layers). An unknown
    /// name is an error that lists the project's layers.
    pub fn named<S: AsRef<str>>(settings: &PhysicsSettings, names: &[S]) -> Result<Self, String> {
        for n in names {
            if !settings.is_layer(n.as_ref()) {
                return Err(format!("no layer named '{}'; the project's layers: {}", n.as_ref().trim(), settings.layers.join(", ")));
            }
        }
        Ok(Self::Mask(settings.mask_of(names.iter().map(|n| n.as_ref()))))
    }

    /// The bits a collider's layer must share with the query.
    /// `default_mask` is what [`QueryLayers::Default`] means in this project
    /// ([`PhysicsSettings::raycast_mask`]).
    pub fn bits(self, default_mask: u32) -> u32 {
        match self {
            Self::Default => default_mask,
            Self::All => u32::MAX,
            Self::Mask(m) => m,
        }
    }
}

/// Whether a query sees triggers (Unity's `QueryTriggerInteraction`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QueryTriggers {
    /// Triggers are hit like any collider (Unity's default:
    /// `Physics.queriesHitTriggers` is on).
    #[default]
    Hit,
    /// Triggers are passed through.
    Ignore,
}

/// What a query sees: its layers, whether triggers count, and objects it
/// passes through (yourself, a whole hierarchy).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueryFilter {
    pub layers: QueryLayers,
    pub triggers: QueryTriggers,
    /// Colliders on these entities are passed through, and so are colliders
    /// whose rigid body is one of them (a body's child colliders).
    pub exclude: Vec<Entity>,
}

impl QueryFilter {
    /// Every layer but Ignore Raycast, triggers included, nothing excluded
    /// (Unity's defaults).
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_layers(mut self, layers: QueryLayers) -> Self {
        self.layers = layers;
        self
    }

    /// Pass through triggers (`QueryTriggerInteraction.Ignore`).
    pub fn ignore_triggers(mut self) -> Self {
        self.triggers = QueryTriggers::Ignore;
        self
    }

    /// Pass through these entities' colliders (and their bodies' colliders).
    pub fn excluding(mut self, entities: impl IntoIterator<Item = Entity>) -> Self {
        self.exclude.extend(entities);
        self
    }

    /// Everything but the layer test: is a collider on `entity` (of `body`,
    /// a trigger or not) seen?
    pub fn passes(&self, entity: Entity, body: Option<Entity>, sensor: bool) -> bool {
        if sensor && self.triggers == QueryTriggers::Ignore {
            return false;
        }
        !self.exclude.contains(&entity) && body.is_none_or(|b| !self.exclude.contains(&b))
    }

    /// The full test for a collider whose layer bits are `layer_bits`.
    pub fn accepts(&self, entity: Entity, body: Option<Entity>, sensor: bool, layer_bits: u32, default_mask: u32) -> bool {
        layer_bits & self.layers.bits(default_mask) != 0 && self.passes(entity, body, sensor)
    }
}

/// A shape a query casts or tests, placed in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum QueryShape {
    Sphere { center: Vec3, radius: f32 },
    /// A box given by its center, half size and rotation.
    Box { center: Vec3, half_extents: Vec3, rotation: Quat },
    /// A capsule between the centers of its two end spheres (Unity's
    /// `point1`, `point2`, `radius`).
    Capsule { a: Vec3, b: Vec3, radius: f32 },
}

impl QueryShape {
    /// The shape's center and rotation; a capsule's axis is its local Y
    /// (from `a` to `b`), as avian's and Bevy's capsules are.
    pub fn pose(&self) -> (Vec3, Quat) {
        match *self {
            Self::Sphere { center, .. } => (center, Quat::IDENTITY),
            Self::Box { center, rotation, .. } => (center, rotation),
            Self::Capsule { a, b, .. } => {
                let axis = b - a;
                let rotation = match axis.try_normalize() {
                    Some(dir) => Quat::from_rotation_arc(Vec3::Y, dir),
                    None => Quat::IDENTITY,
                };
                ((a + b) * 0.5, rotation)
            }
        }
    }

    /// The same shape moved by `offset`.
    pub fn moved(&self, offset: Vec3) -> Self {
        match *self {
            Self::Sphere { center, radius } => Self::Sphere { center: center + offset, radius },
            Self::Box { center, half_extents, rotation } => Self::Box { center: center + offset, half_extents, rotation },
            Self::Capsule { a, b, radius } => Self::Capsule { a: a + offset, b: b + offset, radius },
        }
    }
}

/// One thing a query hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QueryHit {
    /// The collider's entity (Unity's `hit.collider`).
    pub entity: Entity,
    /// Its rigid body, when it belongs to one (Unity's `hit.rigidbody`);
    /// for a character controller its own entity.
    pub body: Option<Entity>,
    /// Where it was hit (world space). For a shape cast: the point on the
    /// collider the shape touched first.
    pub point: Vec3,
    /// The hit surface's outward normal (world space).
    pub normal: Vec3,
    /// How far the ray or shape travelled (along the unit direction).
    pub distance: f32,
}

/// What the physics crate does for the editor's queries (registered by
/// `editor_physics`; without it the editor's queries see render meshes only).
/// Each call looks at the scene as it is now: in Edit mode the colliders are
/// built from the `Collider3d` / `CharacterController3d` components (with
/// transforms worked out from the hierarchy, so objects placed this frame
/// count), in Play mode they are avian's live colliders.
#[derive(Clone, Copy)]
pub struct PhysicsQueryFns {
    /// The nearest collider along a ray (`dir` need not be unit length).
    pub raycast: fn(&mut World, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit>,
    /// The nearest collider a shape meets moving along `dir`.
    pub shape_cast: fn(&mut World, shape: &QueryShape, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit>,
    /// The colliders a shape overlaps (their entities).
    pub overlap: fn(&mut World, shape: &QueryShape, filter: &QueryFilter) -> Vec<Entity>,
    /// The world box (min, max) of the colliders on these entities, and how many there are.
    pub bounds: fn(&mut World, entities: &[Entity]) -> Option<(Vec3, Vec3, usize)>,
    /// The entity has a collider of its own (`Collider3d` or a character controller).
    pub has_collider: fn(&World, Entity) -> bool,
    /// Its collider's layer, when it has one.
    pub layer: fn(&World, Entity) -> Option<String>,
}

#[derive(Resource, Default, Clone, Copy)]
pub struct PhysicsQueryHooks {
    pub physics: Option<PhysicsQueryFns>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> PhysicsSettings {
        let mut s = PhysicsSettings::default();
        s.layers.push("Enemy".into());
        s
    }

    #[test]
    fn layers_by_name_and_the_default_mask() {
        let s = settings();
        let enemy = QueryLayers::named(&s, &["Enemy"]).unwrap();
        assert_eq!(enemy, QueryLayers::Mask(1 << 4));
        assert!(QueryLayers::named(&s, &["Nope"]).unwrap_err().contains("Default, Ignore Raycast"));
        let default = s.raycast_mask();
        assert_eq!(QueryLayers::Default.bits(default) & (1 << 1), 0, "Ignore Raycast is skipped by default");
        assert_ne!(QueryLayers::All.bits(default) & (1 << 1), 0);
    }

    #[test]
    fn a_filter_passes_excluded_bodies_and_ignored_triggers() {
        let me = Entity::from_raw_u32(1).unwrap();
        let my_part = Entity::from_raw_u32(2).unwrap();
        let wall = Entity::from_raw_u32(3).unwrap();
        let f = QueryFilter::new().excluding([me]);
        assert!(!f.passes(me, None, false));
        assert!(!f.passes(my_part, Some(me), false), "a child collider of an excluded body");
        assert!(f.passes(wall, None, true), "triggers are hit by default");
        assert!(!f.clone().ignore_triggers().passes(wall, None, true));
        let default = settings().raycast_mask();
        assert!(f.accepts(wall, None, false, 1, default));
        assert!(!f.accepts(wall, None, false, 1 << 1, default), "a collider on Ignore Raycast");
        assert!(f.clone().with_layers(QueryLayers::All).accepts(wall, None, false, 1 << 1, default));
    }

    #[test]
    fn a_capsule_between_two_points_stands_on_its_axis() {
        let shape = QueryShape::Capsule { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(2.0, 0.0, 0.0), radius: 0.5 };
        let (center, rot) = shape.pose();
        assert_eq!(center, Vec3::new(1.0, 0.0, 0.0));
        assert!((rot * Vec3::Y).distance(Vec3::X) < 1e-5);
        let (_, upright) = QueryShape::Capsule { a: Vec3::ZERO, b: Vec3::ZERO, radius: 1.0 }.pose();
        assert_eq!(upright, Quat::IDENTITY);
        assert_eq!(shape.moved(Vec3::Y).pose().0, Vec3::new(1.0, 1.0, 0.0));
    }
}
