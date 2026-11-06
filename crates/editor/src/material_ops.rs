//! Material assets in the editor: create `.material.ron` files, assign them to
//! objects, and edit them from the Inspector. An edit is applied to the loaded
//! asset at once (every object using the file updates the same frame) and
//! written to the file once the user pauses; the file watcher then reloads
//! the same values.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use editor_runtime::material_asset::{self, MaterialAsset, SharedMaterial};
use editor_runtime::{MaterialSpec, UsesCustomMaterial};

use crate::state::set_status;

fn normalize(rel: &str) -> String {
    rel.trim().replace('\\', "/")
}

/// Write `spec` to `dir/<name>.material.ron` (numbered if taken).
pub fn new_material_file(world: &mut World, dir: &Path, name: &str, spec: &MaterialSpec) -> Option<PathBuf> {
    let stem: String = name
        .trim()
        .trim_end_matches(".ron")
        .trim_end_matches(".material")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let stem = if stem.is_empty() { "new_material".to_string() } else { stem };
    if let Err(e) = std::fs::create_dir_all(dir) {
        set_status(world, format!("Could not create {}: {e}", dir.display()));
        return None;
    }
    let mut path = dir.join(format!("{stem}.{}", material_asset::MATERIAL_EXTENSION));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.{}", material_asset::MATERIAL_EXTENSION));
        n += 1;
    }
    match std::fs::write(&path, material_asset::material_to_ron(spec)) {
        Ok(()) => {
            set_status(world, format!("Created {}", path.display()));
            Some(path)
        }
        Err(e) => {
            set_status(world, format!("Could not create material: {e}"));
            None
        }
    }
}

/// Use the material file `rel` on `targets` (replaces their own MaterialSpec).
/// Objects with a custom shader keep it. Returns how many changed.
pub fn assign_material(world: &mut World, targets: &[Entity], rel: &str) -> usize {
    let rel = normalize(rel);
    let mut n = 0;
    let mut custom = 0;
    for &e in targets {
        let Ok(mut ec) = world.get_entity_mut(e) else { continue };
        if ec.contains::<UsesCustomMaterial>() {
            custom += 1;
            continue;
        }
        ec.insert(SharedMaterial { path: rel.clone() });
        ec.remove::<MaterialSpec>();
        n += 1;
    }
    if n > 0 {
        crate::history::commit(world, "Assign Material");
        set_status(world, format!("Assigned {rel} to {n} object(s)"));
    } else if custom > 0 {
        set_status(world, "Those objects use a custom shader (ShaderMaterial); remove it first");
    }
    n
}

pub fn assign_to_selection(world: &mut World, rel: &str) {
    let sel = world.resource::<crate::state::Selection>().entities.clone();
    if sel.is_empty() {
        set_status(world, "Select an object first");
        return;
    }
    assign_material(world, &sel, rel);
}

/// Objects in the world that use the material file `rel`.
pub fn users(world: &mut World, rel: &str) -> Vec<Entity> {
    let rel = normalize(rel);
    // Scene objects only (not the Inspector's preview sphere).
    let mut q = world.query_filtered::<(Entity, &SharedMaterial), Without<editor_runtime::EditorOnly>>();
    q.iter(world).filter(|(_, m)| normalize(&m.path) == rel).map(|(e, _)| e).collect()
}

/// Save `e`'s own MaterialSpec as `assets/materials/<name>.material.ron` and
/// use that file on `targets` instead. Returns the new file's asset path.
pub fn extract_material(world: &mut World, e: Entity, targets: &[Entity]) -> Option<String> {
    let spec = world.get::<MaterialSpec>(e).cloned()?;
    let name = crate::ops::entity_label(world, e);
    let dir = world.resource::<crate::state::EditorState>().mode.assets_dir()?.join("materials");
    let path = new_material_file(world, &dir, &name, &spec)?;
    let rel = crate::project_ops::assets_relative(world, &path)?;
    assign_material(world, targets, &rel);
    Some(rel)
}

/// Inspector edits waiting to be written, and handles that keep inspected
/// material files loaded.
#[derive(Resource, Default)]
pub struct MaterialEdits {
    handles: HashMap<String, Handle<MaterialAsset>>,
    /// rel path -> (value, time of the last change, the file's text before
    /// this burst of edits: the undo step restores it exactly)
    pending: HashMap<String, (MaterialSpec, f64, Option<String>)>,
}

fn handle(world: &mut World, rel: &str) -> Handle<MaterialAsset> {
    let rel = normalize(rel);
    if let Some(h) = world.get_resource::<MaterialEdits>().and_then(|m| m.handles.get(&rel)) {
        return h.clone();
    }
    let h: Handle<MaterialAsset> = world.resource::<AssetServer>().load(rel.clone());
    world.get_resource_or_insert_with(MaterialEdits::default).handles.insert(rel, h.clone());
    h
}

/// The material file's current values (None while it loads or if it failed).
pub fn current(world: &mut World, rel: &str) -> Option<MaterialSpec> {
    let h = handle(world, rel);
    world.resource::<Assets<MaterialAsset>>().get(&h).map(|a| a.spec.clone())
}

/// Why a material file is not available (load error), if it failed.
pub fn load_error(world: &mut World, rel: &str) -> Option<String> {
    let h = handle(world, rel);
    match world.resource::<AssetServer>().get_load_state(&h) {
        Some(bevy::asset::LoadState::Failed(e)) => Some(e.to_string()),
        _ => None,
    }
}

/// Apply an edit to the loaded material (all users update now) and schedule
/// writing it to the file.
pub fn edit(world: &mut World, rel: &str, spec: MaterialSpec) {
    let h = handle(world, rel);
    if let Some(mut asset) = world.resource_mut::<Assets<MaterialAsset>>().get_mut(&h) {
        asset.spec = spec.clone();
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let rel = normalize(rel);
    let before = match world.get_resource::<MaterialEdits>().and_then(|m| m.pending.get(&rel)) {
        Some((_, _, before)) => before.clone(),
        None => crate::project_ops::assets_dir(world).ok().and_then(|root| std::fs::read_to_string(root.join(&rel)).ok()),
    };
    world.get_resource_or_insert_with(MaterialEdits::default).pending.insert(rel, (spec, now, before));
}

/// Write every pending edit now (before an undo, or for an API call).
pub fn flush_now(world: &mut World) {
    write_pending(world, true);
}

/// Undo / redo of a material file step: the file was written with `text`;
/// show it at once (the file watcher would reload it a moment later).
pub fn file_restored(world: &mut World, rel: &str, text: &str) {
    if !material_asset::is_material_file(rel) {
        return;
    }
    let rel = normalize(rel);
    if let Some(m) = world.get_resource_mut::<MaterialEdits>().as_mut() {
        m.pending.remove(&rel);
    }
    if let Ok(spec) = material_asset::material_from_ron(text) {
        let h = handle(world, &rel);
        if let Some(mut asset) = world.resource_mut::<Assets<MaterialAsset>>().get_mut(&h) {
            asset.spec = spec;
        }
    }
}

/// Update: write edited materials 0.4 s after the last change, once no mouse
/// button is held (so a drag writes once, at the end).
pub fn flush_material_edits(world: &mut World) {
    write_pending(world, false);
}

fn write_pending(world: &mut World, all: bool) {
    let Some(edits) = world.get_resource::<MaterialEdits>() else { return };
    if edits.pending.is_empty() {
        return;
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let holding = world.get_resource::<ButtonInput<MouseButton>>().is_some_and(|b| b.get_pressed().next().is_some());
    let exiting = !world.resource::<Messages<AppExit>>().is_empty();
    let due: Vec<String> = edits
        .pending
        .iter()
        .filter(|(_, (_, t, _))| all || exiting || (!holding && now - *t > 0.4))
        .map(|(rel, _)| rel.clone())
        .collect();
    let Some(assets) = world.resource::<crate::state::EditorState>().mode.assets_dir() else { return };
    for rel in due {
        let Some((spec, _, before)) = world.resource_mut::<MaterialEdits>().pending.remove(&rel) else { continue };
        let path = assets.join(&rel);
        // Patch the file's own text (comments and layout stay).
        let after = match std::fs::read_to_string(&path) {
            Ok(old) => material_asset::update_material_text(&old, &spec),
            Err(_) => material_asset::material_to_ron(&spec),
        };
        match std::fs::write(&path, &after) {
            Ok(()) => {
                if let Some(before) = before.filter(|b| *b != after) {
                    let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
                    crate::history::push_file_step(world, &format!("Edit {name}"), &rel, before, after);
                }
            }
            Err(e) => set_status(world, format!("Could not save {}: {e}", path.display())),
        }
    }
}
