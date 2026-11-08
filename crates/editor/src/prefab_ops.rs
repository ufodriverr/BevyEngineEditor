//! Prefabs: save a subtree as a reusable scene file, instantiate it, unpack it.
//!
//! A prefab is an ordinary scene file (`.scn.ron`), usually under
//! `assets/prefabs/`. An instance is an entity with
//! [`Prefab`](editor_runtime::Prefab); its children are spawned from the file
//! and never saved with the containing scene, so editing the prefab file
//! (open it like any scene) updates every instance.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::world_serialization::{DynamicWorldRoot, WorldInstance};
use editor_runtime::Prefab;

use crate::history;
use crate::ops;
use crate::project_ops::assets_dir;
use crate::state::{Selection, set_status};

/// File-name-safe version of an entity name.
fn file_stem(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() { "Prefab".into() } else { s }
}

/// Save `root` (and its children) to `assets/prefabs/<name>.scn.ron` and
/// replace it in the scene with an instance of that prefab (like dragging an
/// object into Unity's Project window). Returns the instance and the path
/// relative to the assets folder.
/// `path` (relative to assets, e.g. "prefabs/Hero_Warden.scn.ron") names the
/// file; without it the file is `prefabs/<object name>.scn.ron`, numbered when
/// taken.
pub fn create_prefab(world: &mut World, root: Entity, path: Option<&str>) -> Result<(Entity, String), String> {
    if world.get_entity(root).is_err() {
        return Err(format!("entity {root} does not exist"));
    }
    if world.get::<Prefab>(root).is_some() {
        return Err("this is already a prefab instance (unpack it first to make a new prefab)".into());
    }
    let assets = assets_dir(world)?;
    let file = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let p = p.replace('\\', "/");
            let p = p.trim_start_matches('/');
            if p.split('/').any(|s| s == "..") || std::path::Path::new(p).is_absolute() || p.contains(':') {
                return Err(format!("'{p}' must be a path inside the assets folder, e.g. prefabs/Hero.scn.ron"));
            }
            let p = if p.ends_with(".scn.ron") { p.to_string() } else { format!("{}.scn.ron", p.trim_end_matches(".ron")) };
            let file = assets.join(&p);
            if file.exists() {
                return Err(format!("{p} already exists"));
            }
            file
        }
        None => {
            let stem = file_stem(&ops::entity_label(world, root));
            let dir = assets.join("prefabs");
            let mut file = dir.join(format!("{stem}.scn.ron"));
            let mut n = 1;
            while file.exists() {
                file = dir.join(format!("{stem} {n}.scn.ron"));
                n += 1;
            }
            file
        }
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = editor_runtime::scene::serialize_prefab(world, root)?;
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    let rel = relative_path(&assets, &file);

    // Replace the original with an instance in the same place.
    let name = world.get::<Name>(root).cloned();
    let transform = world.get::<Transform>(root).copied().unwrap_or_default();
    let parent = world.get::<ChildOf>(root).map(|c| c.parent());
    let index = parent.and_then(|p| world.get::<Children>(p).and_then(|c| c.iter().position(|x| x == root)));
    let instance = world.spawn((Prefab { path: rel.clone() }, transform)).id();
    if let Some(name) = name {
        world.entity_mut(instance).insert(name);
    }
    if let Some(p) = parent {
        world.entity_mut(instance).insert(ChildOf(p));
        if let Some(i) = index {
            ops::place_child(world, p, instance, i);
        }
    }
    ops::delete_entities(world, &[root]);
    world.resource_mut::<Selection>().set(instance);
    history::commit(world, "Create Prefab");
    set_status(world, format!("Saved prefab {rel}"));
    Ok((instance, rel))
}

/// Add an instance of a prefab (any scene file) to the scene.
pub fn instantiate(world: &mut World, rel: &str, transform: Option<Transform>, parent: Option<Entity>) -> Entity {
    let name = std::path::Path::new(rel)
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches(".scn.ron").to_string())
        .unwrap_or_else(|| "Prefab".into());
    let e = world.spawn((Name::new(name), Prefab { path: rel.to_string() }, transform.unwrap_or_default())).id();
    if let Some(p) = parent {
        world.entity_mut(e).insert(ChildOf(p));
    }
    e
}

/// Turn a prefab instance into ordinary scene objects that are saved with this
/// scene; the link to the file is cut. A prefab with one root object (the
/// usual case) gives back that object in the instance's place, with the
/// instance's name and transform, like Unity's Unpack. Returns the entity
/// that now stands where the instance was.
pub fn unpack(world: &mut World, e: Entity) -> Result<Entity, String> {
    if world.get::<Prefab>(e).is_none() {
        return Err("not a prefab instance".into());
    }
    {
        // Detach from the scene spawner first (its entities stay).
        let mut ec = world.entity_mut(e);
        ec.remove::<Prefab>();
        ec.remove::<DynamicWorldRoot>();
        ec.remove::<WorldInstance>();
        ec.remove::<editor_runtime::prefab_overrides::PrefabOverrides>();
        ec.remove::<editor_runtime::prefab_overrides::PrefabBaseline>();
    }
    let children: Vec<Entity> = world.get::<Children>(e).map(|c| c.to_vec()).unwrap_or_default();
    let result = match children[..] {
        [root] => {
            let transform = world.get::<Transform>(e).copied().unwrap_or_default();
            let name = world.get::<Name>(e).cloned();
            let parent = world.get::<ChildOf>(e).map(|c| c.parent());
            let index = parent.and_then(|p| world.get::<Children>(p).and_then(|c| c.iter().position(|x| x == e)));
            {
                let mut rc = world.entity_mut(root);
                rc.remove::<ChildOf>();
                rc.insert(transform);
                if let Some(name) = name {
                    rc.insert(name);
                }
            }
            if let Some(p) = parent {
                world.entity_mut(root).insert(ChildOf(p));
                if let Some(i) = index {
                    ops::place_child(world, p, root, i);
                }
            }
            world.despawn(e);
            let mut sel = world.resource_mut::<Selection>();
            for s in sel.entities.iter_mut() {
                if *s == e {
                    *s = root;
                }
            }
            root
        }
        _ => e,
    };
    history::commit(world, "Unpack Prefab");
    set_status(world, "Unpacked prefab");
    Ok(result)
}

/// Throw away an instance's overrides (one undo step). Prefab instances and
/// models (Unity's "Revert All" on a model instance).
pub fn revert_overrides(world: &mut World, instance: Entity) -> Result<usize, String> {
    let n = override_count(world, instance).ok_or("not a prefab instance or model")?;
    editor_runtime::prefab_overrides::revert(world, instance);
    let what = if world.get::<Prefab>(instance).is_some() { "Revert Prefab Overrides" } else { "Revert Model Overrides" };
    history::commit(world, what);
    set_status(world, format!("Reverted {n} override(s)"));
    Ok(n)
}

/// Throw away one override of a part of an instance: `component` (type
/// path) on `object` goes back to the file's value (one undo step).
pub fn revert_component_override(world: &mut World, object: Entity, component: &str) -> Result<(), String> {
    let (instance, path) = editor_runtime::prefab_overrides::part_of(world, object)
        .ok_or_else(|| format!("{} is not part of a prefab instance or model", ops::entity_label(world, object)))?;
    // Up to date with edits made since the last undo step.
    editor_runtime::prefab_overrides::refresh(world);
    if !editor_runtime::prefab_overrides::revert_component(world, instance, &path, component) {
        return Err(format!("{path} has no override of {component}"));
    }
    let short = component.rsplit("::").next().unwrap_or(component).to_string();
    history::commit(world, "Revert Override");
    set_status(world, format!("Reverted {short} of {path}"));
    Ok(())
}

/// Write an instance (with its overrides) into its prefab file, so every
/// instance gets the changes; the file edit is an undo step.
pub fn apply_overrides(world: &mut World, instance: Entity) -> Result<String, String> {
    let file = prefab_file(world, instance).ok_or("not a prefab instance")?;
    let root = merged_root(world, instance).ok_or("only prefabs with one root object can be applied from an instance")?;
    let rel = world.get::<Prefab>(instance).map(|p| p.path.clone()).unwrap_or_default();
    let before = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let after = editor_runtime::scene::serialize_prefab(world, root)?;
    std::fs::write(&file, &after).map_err(|e| format!("{}: {e}", file.display()))?;
    history::push_file_step(world, "Apply Prefab Overrides", &rel, before, after);
    editor_runtime::prefab_overrides::rebase(world, instance);
    history::commit(world, "Apply Prefab Overrides");
    set_status(world, format!("Applied the instance to {rel}"));
    Ok(rel)
}

/// How many overrides an instance has (None = not a prefab instance or model).
pub fn override_count(world: &World, instance: Entity) -> Option<usize> {
    if !editor_runtime::prefab_overrides::is_override_root(world, instance) {
        return None;
    }
    let added = world
        .try_query::<&editor_runtime::prefab_overrides::PrefabAttach>()
        .map_or(0, |mut q| q.iter(world).filter(|a| a.instance == instance).count());
    Some(world.get::<editor_runtime::prefab_overrides::PrefabOverrides>(instance).map_or(0, |o| o.entries.len() + o.removed.len()) + added)
}

/// Absolute path of a prefab instance's file.
/// The prefab file's own root object when an instance spawned exactly one
/// (the usual case: a prefab saved from one object). The Hierarchy shows its
/// children directly under the instance and the Inspector shows its
/// components with the instance's, like Unity's single prefab root.
pub fn merged_root(world: &World, instance: Entity) -> Option<Entity> {
    world.get::<Prefab>(instance)?;
    let mut roots = world
        .get::<Children>(instance)?
        .iter()
        .filter(|c| {
            world.get::<Transform>(*c).is_some()
                && world.get::<editor_runtime::EditorOnly>(*c).is_none()
                // (An added object waiting here while the instance respawns.)
                && world.get::<editor_runtime::prefab_overrides::PrefabAttach>(*c).is_none()
        });
    let first = roots.next()?;
    roots.next().is_none().then_some(first)
}

/// The prefab instance or imported model `e` is part of (not `e` itself):
/// its parts are spawned from the asset and never saved with the scene.
pub fn owning_instance(world: &World, e: Entity) -> Option<(Entity, String, bool)> {
    let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
    while let Some(a) = cur {
        if let Some(p) = world.get::<Prefab>(a) {
            return Some((a, p.path.clone(), true));
        }
        if let Some(m) = world.get::<editor_runtime::GltfModel>(a) {
            return Some((a, m.path.clone(), false));
        }
        cur = world.get::<ChildOf>(a).map(|c| c.parent());
    }
    None
}

pub fn prefab_file(world: &World, e: Entity) -> Option<PathBuf> {
    let p = world.get::<Prefab>(e)?;
    Some(assets_dir(world).ok()?.join(&p.path))
}

fn relative_path(root: &std::path::Path, file: &std::path::Path) -> String {
    file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\', "/")
}
