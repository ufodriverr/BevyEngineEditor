//! Finding scene objects from game code by name, path and tag, on the rules
//! Rhai scripts use (`find`, `find_all`, `child`, `find_with_tag` in
//! `crates/scripting/src/api.rs`), so a ported script finds the same object.
//!
//! ```ignore
//! fn aim(objects: SceneObjects, mut transforms: Query<&mut Transform>) {
//!     let Some(player) = objects.find("Player") else { return };
//!     let Some(hand) = objects.child(player, "Arm/Hand") else { return };
//!     for enemy in objects.find_all("Enemy") { /* ... */ }
//! }
//! ```
//!
//! A scene object is what Rhai scripts see: an object with a `Transform`
//! (or a UI node; Rhai's snapshot has only objects with a `Transform`) that
//! isn't the editor's own ([`EditorOnly`]). The hierarchy is the one the
//! Hierarchy panel shows: a model's glTF scene root ([`ModelSceneRoot`]) is
//! skipped, so a model's top nodes are its children.

use std::cell::OnceCell;
use std::collections::{BTreeMap, VecDeque};
use std::ops::Bound;

use bevy::ecs::change_detection::Tick;
use bevy::ecs::query::FilteredAccessSet;
use bevy::ecs::system::{ReadOnlySystemParam, SystemMeta, SystemParam, SystemParamValidationError};
use bevy::ecs::world::unsafe_world_cell::UnsafeWorldCell;
use bevy::prelude::*;

use crate::components::{EditorOnly, Prefab, Tag, UNTAGGED};
use crate::prefab_overrides::ModelSceneRoot;

type ObjectData = (Entity, Option<&'static Name>, Option<&'static Tag>, Has<Prefab>);
type ObjectFilter = (Or<(With<Transform>, With<Node>)>, Without<EditorOnly>);
type LinkData = (Option<&'static ChildOf>, Option<&'static Children>, Has<ModelSceneRoot>);

/// Scene objects by name, path and tag (see the module docs). Each method
/// reads the world as it is now; the name index behind [`find`](Self::find)
/// and [`find_all`](Self::find_all) is built at the first such call in a
/// system's run and shared by the later calls in that run (never kept to the
/// next run).
#[derive(SystemParam)]
pub struct SceneObjects<'w, 's> {
    objects: Query<'w, 's, ObjectData, ObjectFilter>,
    links: Query<'w, 's, LinkData>,
    names: Query<'w, 's, &'static Name>,
    index: PerRun<NameIndex>,
}

/// Scene objects by name, in name order.
#[derive(Default)]
struct NameIndex(BTreeMap<String, Vec<Entity>>);

impl SceneObjects<'_, '_> {
    /// The scene object named `name` nearest the top of the hierarchy (the
    /// fewest parents; the lowest entity id among equals), as Rhai's `find`.
    /// A prefab instance's wrapper (a `Prefab` object holding a child of
    /// its own name: the file's root) loses to that child, where the
    /// prefab's components are.
    pub fn find(&self, name: &str) -> Option<Entity> {
        self.index()
            .get(name)?
            .iter()
            .copied()
            .min_by_key(|e| (self.is_instance_wrapper(*e), self.depth(*e), e.to_bits()))
    }

    /// Every scene object whose name starts with `prefix`, by entity id, as
    /// Rhai's `find_all`: a prefab instance counts once (its wrapper is
    /// skipped, see [`find`](Self::find)).
    pub fn find_all(&self, prefix: &str) -> Vec<Entity> {
        let mut found: Vec<Entity> = self
            .index()
            .range::<str, _>((Bound::Included(prefix), Bound::Unbounded))
            .take_while(|(name, _)| name.starts_with(prefix))
            .flat_map(|(_, entities)| entities.iter().copied())
            .filter(|e| !self.is_instance_wrapper(*e))
            .collect();
        found.sort_by_key(|e| e.to_bits());
        found
    }

    /// Every scene object named exactly `name`, by entity id (prefab
    /// wrappers skipped, see [`find`](Self::find)): what Rhai's
    /// `send(name, ..)` reaches.
    pub fn named(&self, name: &str) -> Vec<Entity> {
        let mut found: Vec<Entity> = self
            .index()
            .get(name)
            .into_iter()
            .flatten()
            .copied()
            .filter(|e| !self.is_instance_wrapper(*e))
            .collect();
        found.sort_by_key(|e| e.to_bits());
        found
    }

    /// Every scene object with this tag (Unity's `FindGameObjectsWithTag`;
    /// an object without a [`Tag`] is "Untagged"), by entity id, prefab
    /// wrappers skipped, as Rhai's `find_with_tag`.
    pub fn with_tag(&self, tag: &str) -> Vec<Entity> {
        let mut found: Vec<Entity> = self
            .objects
            .iter()
            .filter(|(_, _, t, _)| t.map_or(UNTAGGED, |t| t.0.as_str()) == tag)
            .map(|(e, ..)| e)
            .filter(|e| !self.is_instance_wrapper(*e))
            .collect();
        found.sort_by_key(|e| e.to_bits());
        found
    }

    /// The scene object below `root` that `path` names (Unity's
    /// `transform.Find`, Rhai's `child`): a name is the first descendant
    /// with it, breadth first (nearest first); `"Arm/Hand"` follows child
    /// names step by step. Only scene objects are searched and gone through.
    pub fn child(&self, root: Entity, path: &str) -> Option<Entity> {
        let named = |e: Entity, name: &str| self.objects.get(e).is_ok_and(|(_, n, ..)| n.is_some_and(|n| n.as_str() == name));
        let below = |e: Entity| if self.objects.contains(e) { self.children(e) } else { Vec::new() };
        if path.contains('/') {
            let mut current = root;
            for part in path.split('/').filter(|p| !p.is_empty()) {
                current = below(current).into_iter().find(|c| named(*c, part))?;
            }
            return Some(current);
        }
        let mut queue: VecDeque<Entity> = below(root).into();
        while let Some(e) = queue.pop_front() {
            if named(e, path) {
                return Some(e);
            }
            queue.extend(below(e));
        }
        None
    }

    /// The object's `Name`.
    pub fn name(&self, entity: Entity) -> Option<&str> {
        self.names.get(entity).ok().map(Name::as_str)
    }

    /// The parent as the Hierarchy shows it (a model's top node's parent is
    /// the model object).
    pub fn parent(&self, entity: Entity) -> Option<Entity> {
        let parent = self.links.get(entity).ok()?.0?.parent();
        match self.links.get(parent) {
            Ok((up, _, true)) => up.map(ChildOf::parent),
            _ => Some(parent),
        }
    }

    /// The children as the Hierarchy shows them, in order (a model's scene
    /// root is replaced by its own children).
    pub fn children(&self, entity: Entity) -> Vec<Entity> {
        let Ok((_, Some(children), _)) = self.links.get(entity) else { return Vec::new() };
        let mut out = Vec::with_capacity(children.len());
        for c in children.iter() {
            match self.links.get(c) {
                Ok((_, grandchildren, true)) => out.extend(grandchildren.map(|g| g.to_vec()).unwrap_or_default()),
                _ => out.push(c),
            }
        }
        out
    }

    /// The name index of this system run, built at the first use.
    fn index(&self) -> &BTreeMap<String, Vec<Entity>> {
        &self
            .index
            .0
            .get_or_init(|| {
                let mut map: BTreeMap<String, Vec<Entity>> = BTreeMap::new();
                for (e, name, ..) in self.objects.iter() {
                    if let Some(name) = name {
                        map.entry(name.as_str().to_string()).or_default().push(e);
                    }
                }
                NameIndex(map)
            })
            .0
    }

    /// How many parents (as the Hierarchy shows them) are above `entity`.
    fn depth(&self, mut entity: Entity) -> u32 {
        let mut depth = 0;
        while let Some(parent) = self.parent(entity) {
            entity = parent;
            depth += 1;
        }
        depth
    }

    /// A prefab instance's wrapper: a `Prefab` object with a child of its
    /// own name (the prefab file's root), as Rhai's `instance_wrapper`.
    fn is_instance_wrapper(&self, entity: Entity) -> bool {
        let Ok((_, Some(name), _, true)) = self.objects.get(entity) else { return false };
        let Ok((_, Some(children), _)) = self.links.get(entity) else { return false };
        children.iter().any(|c| self.names.get(c).is_ok_and(|n| n == name))
    }
}

/// A system parameter that is new (empty) at each run of the system: storage
/// for what one run computes once and uses several times. It reads nothing
/// from the world.
struct PerRun<T>(OnceCell<T>);

// SAFETY: no world access at all (nothing is registered, nothing is read).
unsafe impl<T: 'static> SystemParam for PerRun<T> {
    type State = ();
    type Item<'w, 's> = PerRun<T>;

    fn init_state(_world: &mut World) -> Self::State {}

    fn init_access(
        _state: &Self::State,
        _system_meta: &mut SystemMeta,
        _component_access_set: &mut FilteredAccessSet,
        _world: &mut World,
    ) {
    }

    unsafe fn get_param<'w, 's>(
        _state: &'s mut Self::State,
        _system_meta: &SystemMeta,
        _world: UnsafeWorldCell<'w>,
        _change_tick: Tick,
    ) -> Result<Self::Item<'w, 's>, SystemParamValidationError> {
        Ok(PerRun(OnceCell::new()))
    }
}

// SAFETY: it reads nothing from the world.
unsafe impl<T: 'static> ReadOnlySystemParam for PerRun<T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    /// The scene of the tests below, by role.
    struct Scene {
        fox: Entity,
        deep_fox: Entity,
        holder: Entity,
        wrapper: Entity,
        door: Entity,
        model: Entity,
        armature: Entity,
        hips: Entity,
        enemy_a: Entity,
        enemy_b: Entity,
        score: Entity,
    }

    fn scene(world: &mut World) -> Scene {
        let named = |n: &str| (Name::new(n.to_string()), Transform::default());
        // The editor's own object of the same name is never found.
        world.spawn((Name::new("Fox"), Transform::default(), EditorOnly));
        let holder = world.spawn(named("Holder")).id();
        let deep_fox = world.spawn((named("Fox"), ChildOf(holder))).id();
        let fox = world.spawn(named("Fox")).id();
        // A prefab instance: the wrapper and the file's root share the name.
        let wrapper = world.spawn((named("Door"), Prefab::default())).id();
        let door = world.spawn((named("Door"), ChildOf(wrapper))).id();
        // A model: its glTF scene root is skipped.
        let model = world.spawn(named("Robot")).id();
        let scene_root = world.spawn((Transform::default(), ModelSceneRoot, ChildOf(model))).id();
        let armature = world.spawn((named("Armature"), ChildOf(scene_root))).id();
        let hips = world.spawn((named("Hips"), ChildOf(armature))).id();
        let enemy_a = world.spawn((named("Enemy 1"), Tag("Enemy".into()))).id();
        let enemy_b = world.spawn((named("Enemy 2"), Tag("Enemy".into()), ChildOf(holder))).id();
        world.spawn(named("Enemies Spawner"));
        // A UI node (no Transform) counts too.
        let score = world.spawn((Name::new("Score"), Node::default())).id();
        Scene { fox, deep_fox, holder, wrapper, door, model, armature, hips, enemy_a, enemy_b, score }
    }

    #[test]
    fn find_takes_the_object_nearest_the_top() {
        let mut world = World::new();
        let s = scene(&mut world);
        let found = world
            .run_system_once(|objects: SceneObjects| {
                (objects.find("Fox"), objects.find("Door"), objects.find("Hips"), objects.find("Score"), objects.find("Nobody"))
            })
            .unwrap();
        assert_eq!(found.0, Some(s.fox), "the top-level Fox, not the one under Holder nor the editor's");
        assert_eq!(found.1, Some(s.door), "the prefab's root, not its instance wrapper");
        assert_eq!(found.2, Some(s.hips));
        assert_eq!(found.3, Some(s.score), "a UI node");
        assert_eq!(found.4, None);
        assert_ne!(s.deep_fox, s.fox);
    }

    #[test]
    fn find_all_and_with_tag_skip_instance_wrappers() {
        let mut world = World::new();
        let s = scene(&mut world);
        let (enemies, doors, foxes, tagged, untagged_has_enemy, named) = world
            .run_system_once(|objects: SceneObjects| {
                (
                    objects.find_all("Enemy "),
                    objects.find_all("Do"),
                    objects.find_all("Fox"),
                    objects.with_tag("Enemy"),
                    !objects.with_tag("Untagged").is_empty(),
                    (objects.named("Fox"), objects.named("Door"), objects.named("Enemy"), objects.named("Enemy 1")),
                )
            })
            .unwrap();
        let mut both_foxes = vec![s.fox, s.deep_fox];
        both_foxes.sort_by_key(|e| e.to_bits());
        assert_eq!(named.0, both_foxes, "every object of exactly that name, not the editor's");
        assert_eq!(named.1, vec![s.door], "the prefab instance counts once");
        assert_eq!(named.2, Vec::<Entity>::new(), "a prefix is not a name");
        assert_eq!(named.3, vec![s.enemy_a]);
        let mut by_id = vec![s.enemy_a, s.enemy_b];
        by_id.sort_by_key(|e| e.to_bits());
        assert_eq!(enemies, by_id, "\"Enemy \" leaves out \"Enemies Spawner\"");
        assert_eq!(doors, vec![s.door], "the prefab instance counts once");
        let mut both = vec![s.fox, s.deep_fox];
        both.sort_by_key(|e| e.to_bits());
        assert_eq!(foxes, both);
        assert_eq!(tagged, by_id);
        assert!(untagged_has_enemy);
        assert_ne!(s.wrapper, s.door);
    }

    #[test]
    fn child_follows_names_and_paths() {
        let mut world = World::new();
        let s = scene(&mut world);
        let (model, holder, armature) = (s.model, s.holder, s.armature);
        let found = world
            .run_system_once(move |objects: SceneObjects| {
                (
                    objects.child(model, "Armature/Hips"),
                    objects.child(model, "Hips"),
                    objects.child(holder, "Fox"),
                    objects.child(holder, "Hips"),
                    objects.child(model, "Armature/Nope"),
                    objects.parent(armature),
                    objects.children(model),
                    objects.name(armature).map(str::to_string),
                )
            })
            .unwrap();
        assert_eq!(found.0, Some(s.hips), "a path skips the model's scene root, as the Hierarchy shows it");
        assert_eq!(found.1, Some(s.hips), "a name searches all descendants");
        assert_eq!(found.2, Some(s.deep_fox));
        assert_eq!(found.3, None, "only below the root");
        assert_eq!(found.4, None);
        assert_eq!(found.5, Some(s.model), "the model is the parent of its top node");
        assert_eq!(found.6, vec![s.armature]);
        assert_eq!(found.7.as_deref(), Some("Armature"));
    }

    #[derive(Resource, Default)]
    struct Found(Vec<Option<Entity>>);

    /// The index belongs to one run: an object spawned before the next run
    /// is found by it.
    #[test]
    fn each_run_sees_the_world_as_it_is() {
        let mut world = World::new();
        scene(&mut world);
        world.init_resource::<Found>();
        let mut frame = Schedule::default();
        frame.add_systems(|objects: SceneObjects, mut found: ResMut<Found>| {
            found.0.push(objects.find("Late"));
            found.0.push(objects.find("Fox"));
        });
        frame.run(&mut world);
        let late = world.spawn((Name::new("Late"), Transform::default())).id();
        frame.run(&mut world);
        let found = &world.resource::<Found>().0;
        assert_eq!(found[0], None);
        assert!(found[1].is_some());
        assert_eq!(found[2], Some(late));
    }
}
