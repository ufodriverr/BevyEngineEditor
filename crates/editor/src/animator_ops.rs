//! Animator Controller files (`*.animator.ron`) in the editor: create them,
//! put them on objects (an `Animator` component), and edit them in the
//! Inspector. An edit is a draft while the user types or drags; when the
//! edit is finished it is written to the file as one undo step, and the
//! loaded asset takes it at once, so a running Animator follows (the gameplay
//! crate reloads on the asset's change event, as for a file edited outside).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::gltf::Gltf;
use bevy::prelude::*;
use editor_runtime::animator::{ANIMATOR_EXTENSION, AnimatorController, AnimatorControllerAsset, is_animator_file};

use crate::ops;
use crate::state::set_status;

fn normalize(rel: &str) -> String {
    rel.trim().replace('\\', "/")
}

/// Write the starter controller (Idle / Run / Jump) to
/// `dir/<name>.animator.ron` (numbered if taken).
pub fn new_controller_file(world: &mut World, dir: &Path, name: &str) -> Option<PathBuf> {
    let stem: String = name
        .trim()
        .trim_end_matches(".ron")
        .trim_end_matches(".animator")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let stem = if stem.is_empty() { "new_animator".to_string() } else { stem };
    let mut path = dir.join(format!("{stem}.{ANIMATOR_EXTENSION}"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.{ANIMATOR_EXTENSION}"));
        n += 1;
    }
    match std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, AnimatorController::starter().to_ron())) {
        Ok(()) => {
            set_status(world, format!("Created {}", path.display()));
            Some(path)
        }
        Err(e) => {
            set_status(world, format!("Could not create the Animator Controller: {e}"));
            None
        }
    }
}

/// Drafts of the controllers being edited in the Inspector, and handles that
/// keep the inspected files (and their users' models, for the clip lists)
/// loaded.
#[derive(Resource, Default)]
pub struct AnimatorEdits {
    handles: HashMap<String, Handle<AnimatorControllerAsset>>,
    /// rel path -> (the edited controller, the file's text before the edit:
    /// the undo step restores it exactly).
    drafts: HashMap<String, (AnimatorController, Option<String>)>,
    models: HashMap<String, Handle<Gltf>>,
}

fn handle(world: &mut World, rel: &str) -> Handle<AnimatorControllerAsset> {
    let rel = normalize(rel);
    if let Some(h) = world.get_resource::<AnimatorEdits>().and_then(|m| m.handles.get(&rel)) {
        return h.clone();
    }
    let h: Handle<AnimatorControllerAsset> = world.resource::<AssetServer>().load(rel.clone());
    world.get_resource_or_insert_with(AnimatorEdits::default).handles.insert(rel, h.clone());
    h
}

/// The controller as the Inspector shows it: the draft being edited, else
/// the loaded file (None while it loads or when it doesn't parse).
pub fn current(world: &mut World, rel: &str) -> Option<AnimatorController> {
    let key = normalize(rel);
    if let Some((draft, _)) = world.get_resource::<AnimatorEdits>().and_then(|m| m.drafts.get(&key)) {
        return Some(draft.clone());
    }
    let h = handle(world, rel);
    world.resource::<Assets<AnimatorControllerAsset>>().get(&h).map(|a| a.0.clone())
}

/// Why the file could not be loaded, if it failed (a RON error).
pub fn load_error(world: &mut World, rel: &str) -> Option<String> {
    let h = handle(world, rel);
    match world.resource::<AssetServer>().get_load_state(&h) {
        Some(bevy::asset::LoadState::Failed(e)) => Some(e.to_string()),
        _ => None,
    }
}

/// Whether `rel` has an edit not written yet.
pub fn has_draft(world: &World, rel: &str) -> bool {
    world.get_resource::<AnimatorEdits>().is_some_and(|m| m.drafts.contains_key(&normalize(rel)))
}

/// An edit from the Inspector: kept as a draft, written when `finished`.
pub fn edit(world: &mut World, rel: &str, c: AnimatorController, finished: bool) {
    let rel = normalize(rel);
    let before = match world.get_resource::<AnimatorEdits>().and_then(|m| m.drafts.get(&rel)) {
        Some((_, before)) => before.clone(),
        None => crate::project_ops::assets_dir(world).ok().and_then(|root| std::fs::read_to_string(root.join(&rel)).ok()),
    };
    world.get_resource_or_insert_with(AnimatorEdits::default).drafts.insert(rel.clone(), (c, before));
    if finished {
        save(world, &rel);
    }
}

/// Write the draft of `rel` to its file (one undo step) and show it in the
/// loaded asset at once.
fn save(world: &mut World, rel: &str) {
    let Some((c, before)) = world.get_resource_mut::<AnimatorEdits>().and_then(|mut m| m.drafts.remove(rel)) else { return };
    let Ok(root) = crate::project_ops::assets_dir(world) else { return };
    let path = root.join(rel);
    let after = c.to_ron();
    if let Err(e) = std::fs::write(&path, &after) {
        set_status(world, format!("Could not save {}: {e}", path.display()));
        return;
    }
    let h = handle(world, rel);
    if let Some(mut asset) = world.resource_mut::<Assets<AnimatorControllerAsset>>().get_mut(&h) {
        asset.0 = c;
    }
    if let Some(before) = before.filter(|b| *b != after) {
        let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
        crate::history::push_file_step(world, &format!("Edit {name}"), rel, before, after);
    }
}

/// Write every draft now (before an undo, so the edit can be undone).
pub fn flush_now(world: &mut World) {
    let rels: Vec<String> = world.get_resource::<AnimatorEdits>().map(|m| m.drafts.keys().cloned().collect()).unwrap_or_default();
    for rel in rels {
        save(world, &rel);
    }
}

/// Undo / redo wrote a controller file with `text`: show it at once (the
/// file watcher reloads it a moment later).
pub fn file_restored(world: &mut World, rel: &str, text: &str) {
    if !is_animator_file(rel) {
        return;
    }
    let rel = normalize(rel);
    if let Some(mut m) = world.get_resource_mut::<AnimatorEdits>() {
        m.drafts.remove(&rel);
    }
    if let Ok(c) = AnimatorController::from_ron(text) {
        let h = handle(world, &rel);
        if let Some(mut asset) = world.resource_mut::<Assets<AnimatorControllerAsset>>().get_mut(&h) {
            asset.0 = c;
        }
    }
}

/// The `controller` field of `e`'s Animator (the component belongs to the
/// gameplay crate: read through reflection).
fn animator_controller_of(world: &World, e: Entity) -> Option<String> {
    let (t, _) = ops::resolve_component_type(world, "Animator").ok()?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let reg = registry.read();
    let rc = reg.get(t)?.data::<ReflectComponent>()?;
    let value = rc.reflect(world.get_entity(e).ok()?)?;
    let path = value.reflect_path("controller").ok()?.try_downcast_ref::<String>()?;
    Some(normalize(path))
}

/// Scene objects whose Animator uses the controller file `rel`.
pub fn users(world: &World, rel: &str) -> Vec<Entity> {
    let rel = normalize(rel);
    let Ok((t, _)) = ops::resolve_component_type(world, "Animator") else { return Vec::new() };
    let Some(cid) = world.components().get_id(t) else { return Vec::new() };
    let entities: Vec<Entity> =
        world.archetypes().iter().filter(|a| a.contains(cid)).flat_map(|a| a.entities().iter().map(|e| e.id())).collect();
    entities
        .into_iter()
        .filter(|e| world.get::<editor_runtime::EditorOnly>(*e).is_none())
        .filter(|e| animator_controller_of(world, *e).is_some_and(|p| p == rel))
        .collect()
}

/// The clip names of the models the controller's users play (their
/// `GltfModel`s), for the Inspector's clip lists; empty when no object uses
/// it yet (or its models are still loading).
pub fn model_clips(world: &mut World, rel: &str) -> Vec<String> {
    let models: Vec<String> = users(world, rel)
        .into_iter()
        .filter_map(|e| world.get::<editor_runtime::GltfModel>(e).map(|m| m.path.trim().to_string()))
        .filter(|p| !p.is_empty())
        .collect();
    let mut out: Vec<String> = Vec::new();
    for path in models {
        let h = match world.get_resource::<AnimatorEdits>().and_then(|m| m.models.get(&path)) {
            Some(h) => h.clone(),
            None => {
                let h: Handle<Gltf> = world.resource::<AssetServer>().load(path.clone());
                world.get_resource_or_insert_with(AnimatorEdits::default).models.insert(path.clone(), h.clone());
                h
            }
        };
        let Some(gltf) = world.resource::<Assets<Gltf>>().get(&h) else { continue };
        for clip in &gltf.animations {
            let name = gltf.named_animations.iter().find(|(_, c)| *c == clip).map(|(n, _)| n.to_string()).unwrap_or_default();
            if !name.is_empty() && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// Give `target` an Animator using the controller `rel` (added when it has
/// none; the component comes from the type registry, so the editor does not
/// depend on the gameplay crate).
pub fn assign_controller(world: &mut World, target: Entity, rel: &str) {
    let label = ops::entity_label(world, target);
    let Ok((t, _)) = ops::resolve_component_type(world, "Animator") else {
        set_status(world, "No Animator component is registered here");
        return;
    };
    if let Err(e) = ops::add_component_default(world, target, t) {
        set_status(world, format!("Could not add an Animator to {label}: {e}"));
        return;
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let set = {
        let reg = registry.read();
        let Some(rc) = reg.get(t).and_then(|r| r.data::<ReflectComponent>()) else { return };
        let mut ec = world.entity_mut(target);
        match rc.reflect_mut(&mut ec) {
            Some(mut value) => match value.reflect_path_mut("controller").ok().and_then(|f| f.try_downcast_mut::<String>()) {
                Some(field) => {
                    *field = normalize(rel);
                    true
                }
                None => false,
            },
            None => false,
        }
    };
    if !set {
        set_status(world, "The Animator component has no controller field");
        return;
    }
    crate::history::commit(world, "Set Animator Controller");
    if world.get::<editor_runtime::GltfModel>(target).is_some() {
        set_status(world, format!("{label} plays {rel}"));
    } else {
        set_status(world, format!("{label} uses {rel}, but has no model (GltfModel): the Animator plays its own object's model"));
    }
}
