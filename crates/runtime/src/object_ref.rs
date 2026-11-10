//! A component field that points at another scene object and may be empty
//! (Unity's `public GameObject door;`).
//!
//! ```ignore
//! #[derive(Component, Reflect, Default)]
//! #[reflect(Component, Default)]
//! pub struct Lever {
//!     /// The door this lever opens: pick it in the Inspector.
//!     #[entities]
//!     pub door: ObjectRef,
//! }
//!
//! fn pull(levers: Query<&Lever>, mut doors: Query<&mut Transform>) {
//!     for lever in &levers {
//!         let Some(door) = lever.door.get() else { continue };
//!         if let Ok(mut t) = doors.get_mut(door) { t.translation.y += 0.01; }
//!     }
//! }
//! ```
//!
//! What it does that `Entity` / `Option<Entity>` fields don't:
//! - `Default` (empty), so the component can derive `Default`, which Add
//!   Component and `#[reflect(Default)]` need (`Entity` has no default);
//! - the Inspector shows it as an object field ("None (Entity)" when empty,
//!   ☉ picks an object, a Hierarchy row can be dropped on it). An
//!   `Option<Entity>` field shows a None / Some menu whose Some can't be
//!   chosen, because the Inspector builds a variant from its fields' defaults
//!   and `Entity` has none.
//!
//! Inside it is an `Entity`, [`Entity::PLACEHOLDER`] when empty (what the
//! Inspector's entity field shows as "None"), so scene files store it as one
//! entity id. The `#[entities]` attribute on the field (Bevy's own, as for an
//! `Entity` field) lets a scene that is opened, switched to, put back by Stop
//! or undo, or instantiated as a prefab point it at the new copy of its
//! object; an empty one stays empty. A reference to an object outside the
//! scene being written (one the game's code spawns at start-up) does not
//! survive those: keep such references in code.

use bevy::ecs::entity::{EntityMapper, MapEntities};
use bevy::prelude::*;

/// A reference to another object that may be empty (see the module docs).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Reflect)]
#[reflect(Default, Clone, PartialEq, Hash, Debug)]
pub struct ObjectRef(Entity);

impl ObjectRef {
    /// No object.
    pub const NONE: Self = Self(Entity::PLACEHOLDER);

    /// A reference to `entity`.
    pub fn new(entity: Entity) -> Self {
        Self(entity)
    }

    /// The object, or `None` when the reference is empty. The entity may
    /// have been despawned since: look it up with a query.
    pub fn get(&self) -> Option<Entity> {
        (self.0 != Entity::PLACEHOLDER).then_some(self.0)
    }

    /// Point at `entity`, or nothing.
    pub fn set(&mut self, entity: Option<Entity>) {
        *self = entity.map_or(Self::NONE, Self);
    }

    /// Whether the reference is empty.
    pub fn is_none(&self) -> bool {
        self.get().is_none()
    }
}

impl Default for ObjectRef {
    fn default() -> Self {
        Self::NONE
    }
}

impl From<Entity> for ObjectRef {
    fn from(entity: Entity) -> Self {
        Self(entity)
    }
}

impl From<Option<Entity>> for ObjectRef {
    fn from(entity: Option<Entity>) -> Self {
        entity.map_or(Self::NONE, Self)
    }
}

impl From<ObjectRef> for Option<Entity> {
    fn from(r: ObjectRef) -> Self {
        r.get()
    }
}

/// An empty reference stays empty (a mapper would turn an unknown id into a
/// dead entity).
impl MapEntities for ObjectRef {
    fn map_entities<E: EntityMapper>(&mut self, entity_mapper: &mut E) {
        if let Some(e) = self.get() {
            self.0 = entity_mapper.get_mapped(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::entity::EntityHashMap;
    use bevy::world_serialization::DynamicWorldBuilder;

    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    struct Lever {
        #[entities]
        door: ObjectRef,
        #[entities]
        spare: ObjectRef,
    }

    #[test]
    fn empty_by_default_and_option_like() {
        let r = ObjectRef::default();
        assert!(r.is_none());
        assert_eq!(r.get(), None);
        let e = Entity::from_bits(0x1_0000_0007);
        let mut r = ObjectRef::new(e);
        assert_eq!(r.get(), Some(e));
        assert_eq!(Option::<Entity>::from(r), Some(e));
        r.set(None);
        assert_eq!(r, ObjectRef::NONE);
        assert_eq!(ObjectRef::from(Some(e)).get(), Some(e));
    }

    /// What Stop's restore does with the objects it re-created (a plain map):
    /// a known object follows, an unknown one is kept, an empty one too.
    #[test]
    fn maps_known_objects_only() {
        let (old, new, other) = (Entity::from_bits(0x1_0000_0001), Entity::from_bits(0x2_0000_0001), Entity::from_bits(0x1_0000_0003));
        let mut map: EntityHashMap<Entity> = [(old, new)].into_iter().collect();
        let mut a = ObjectRef::new(old);
        a.map_entities(&mut map);
        assert_eq!(a.get(), Some(new));
        let mut b = ObjectRef::new(other);
        b.map_entities(&mut map);
        assert_eq!(b.get(), Some(other));
        let mut empty = ObjectRef::NONE;
        empty.map_entities(&mut map);
        assert!(empty.is_none());
    }

    /// A scene written into another world (opening a scene file, a scene
    /// switch, a prefab instance): the reference points at the new copy of
    /// its object, an empty one stays empty.
    #[test]
    fn follows_its_object_into_a_new_world() {
        let registry = AppTypeRegistry::default();
        registry.write().register::<Lever>();
        registry.write().register::<Name>();
        let mut src = World::new();
        src.insert_resource(registry.clone());
        let door = src.spawn(Name::new("Door")).id();
        let lever = src.spawn(Lever { door: door.into(), spare: ObjectRef::NONE }).id();
        let scene = DynamicWorldBuilder::from_world(&src, &registry.read()).extract_entities([door, lever].into_iter()).build();

        let mut dst = World::new();
        dst.insert_resource(registry.clone());
        // Other objects first, so the new ids differ from the file's.
        for _ in 0..5 {
            dst.spawn_empty();
        }
        let mut map = EntityHashMap::default();
        scene.write_to_world_with(&mut dst, &mut map, &registry.read()).unwrap();
        let (new_door, new_lever) = (map[&door], map[&lever]);
        assert_ne!(new_door, door);
        let copy = dst.get::<Lever>(new_lever).unwrap();
        assert_eq!(copy.door.get(), Some(new_door));
        assert_eq!(dst.get::<Name>(copy.door.get().unwrap()).unwrap().as_str(), "Door");
        assert!(copy.spare.is_none(), "an empty reference stays empty");
    }
}
