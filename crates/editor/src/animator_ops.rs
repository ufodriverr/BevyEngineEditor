//! Animator Controller files (`*.animator.ron`) in the editor: create them,
//! put them on objects (an `Animator` component), and edit them in the
//! Inspector. An edit is a draft while the user types or drags; when the
//! edit is finished it is written to the file as one undo step, and the
//! loaded asset takes it at once, so a running Animator follows (the gameplay
//! crate reloads on the asset's change event, as for a file edited outside).
//! The Animator window (`ui/animator_window.rs`) edits through the same
//! [`edit`] / [`edit_as`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::gltf::Gltf;
use bevy::prelude::*;
use editor_runtime::animator::{
    ANIMATOR_EXTENSION, AnimatorCommand, AnimatorController, AnimatorControllerAsset, AnimatorRequest, AnimatorValue, is_animator_file,
};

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
    /// rel path -> the edited controller and the file's text before the edit
    /// (the undo step restores it exactly).
    drafts: HashMap<String, Draft>,
    models: HashMap<String, Handle<Gltf>>,
}

struct Draft {
    controller: AnimatorController,
    before: Option<String>,
    /// The undo step's name ("Move State"); None: "Edit <file>".
    label: Option<String>,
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
    if let Some(draft) = world.get_resource::<AnimatorEdits>().and_then(|m| m.drafts.get(&key)) {
        return Some(draft.controller.clone());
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
    edit_with_label(world, rel, c, finished, None);
}

/// An edit named for the undo history ("Move State", "Delete State"):
/// kept as a draft, written when `finished` (a node drag is one step).
pub fn edit_as(world: &mut World, rel: &str, c: AnimatorController, finished: bool, label: &str) {
    edit_with_label(world, rel, c, finished, Some(label.to_string()));
}

fn edit_with_label(world: &mut World, rel: &str, c: AnimatorController, finished: bool, label: Option<String>) {
    let rel = normalize(rel);
    let (before, label) = match world.get_resource::<AnimatorEdits>().and_then(|m| m.drafts.get(&rel)) {
        Some(d) => (d.before.clone(), label.or_else(|| d.label.clone())),
        None => (crate::project_ops::assets_dir(world).ok().and_then(|root| std::fs::read_to_string(root.join(&rel)).ok()), label),
    };
    world.get_resource_or_insert_with(AnimatorEdits::default).drafts.insert(rel.clone(), Draft { controller: c, before, label });
    if finished {
        save(world, &rel);
    }
}

/// Write the draft of `rel` to its file (one undo step) and show it in the
/// loaded asset at once.
fn save(world: &mut World, rel: &str) {
    let Some(Draft { controller: c, before, label }) = world.get_resource_mut::<AnimatorEdits>().and_then(|mut m| m.drafts.remove(rel)) else {
        return;
    };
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
        let label = label.unwrap_or_else(|| format!("Edit {name}"));
        crate::history::push_file_step(world, &label, rel, before, after);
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
/// gameplay crate: read through reflection). None: no Animator.
pub fn animator_controller_of(world: &World, e: Entity) -> Option<String> {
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

/// The model files (`GltfModel` paths) the controller's users play.
pub fn user_models(world: &World, rel: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in users(world, rel) {
        if let Some(path) = world.get::<editor_runtime::GltfModel>(e).map(|m| normalize(&m.path)).filter(|p| !p.is_empty())
            && !out.contains(&path)
        {
            out.push(path);
        }
    }
    out
}

/// The clip names of the models the controller's users play (their
/// `GltfModel`s), for the Inspector's clip lists; empty when no object uses
/// it yet (or its models are still loading).
pub fn model_clips(world: &mut World, rel: &str) -> Vec<String> {
    let models = user_models(world, rel);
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

/// What a state's Motion (clip) picker offers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipChoices {
    /// The clips of the models that use the controller (stored by name).
    pub own: Vec<String>,
    /// Every other model file under assets/ with its clips (stored as
    /// `"<model path>#<clip>"`, played on the user's model by retargeting).
    pub others: Vec<OtherModel>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OtherModel {
    /// The model file, relative to assets/ (an `.fbx` as itself).
    pub path: String,
    /// An FBX's imported GLB (what objects using it load).
    pub glb: Option<String>,
    /// Its clip names; None when it can't be read (an FBX not imported yet).
    pub clips: Option<Vec<String>>,
}

/// Every model file under assets/ with its clips, read when first asked
/// and again after files changed (the project's file watch says so).
#[derive(Resource, Default)]
pub struct ModelClipCache {
    /// (assets folder, its models).
    models: Option<(PathBuf, Vec<OtherModel>)>,
}

/// Files under the project changed (`file_watch.rs`): model clips are read
/// again when asked.
pub fn files_changed(world: &mut World) {
    if let Some(mut cache) = world.get_resource_mut::<ModelClipCache>() {
        cache.models = None;
    }
}

/// The glTF JSON of a `.glb` (its first chunk) or a `.gltf` file.
fn gltf_json(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() || &magic != b"glTF" {
        return std::fs::read(path).ok();
    }
    // Header: magic, version, length; then the JSON chunk: length, type, data.
    let mut rest = [0u8; 16];
    f.read_exact(&mut rest).ok()?;
    let len = u32::from_le_bytes([rest[8], rest[9], rest[10], rest[11]]) as usize;
    if &rest[12..16] != b"JSON" || len > 256 * 1024 * 1024 {
        return None;
    }
    let mut json = vec![0u8; len];
    f.read_exact(&mut json).ok()?;
    Some(json)
}

/// The names of the animations in a glTF JSON document, in file order
/// (unnamed ones are left out: Bevy names only named clips).
pub fn gltf_animation_names(json: &[u8]) -> Vec<String> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(json) else { return Vec::new() };
    v.get("animations")
        .and_then(|a| a.as_array())
        .map(|list| list.iter().filter_map(|a| a.get("name")?.as_str()).filter(|n| !n.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// The clips of the model file `rel` (an FBX through its imported GLB).
fn read_model_clips(assets: &Path, rel: &str) -> Option<Vec<String>> {
    let file = if crate::model_import::is_fbx(rel) { crate::model_import::generated_for(assets, rel)? } else { rel.to_string() };
    gltf_json(&assets.join(file)).map(|json| gltf_animation_names(&json))
}

/// Every model file under assets/ (not the generated ones) with its clips.
fn all_models(world: &mut World) -> Vec<OtherModel> {
    let root = world.resource::<crate::state::EditorState>().mode.assets_dir();
    if let Some((cached_root, models)) = world.get_resource::<ModelClipCache>().and_then(|c| c.models.as_ref())
        && Some(cached_root) == root.as_ref()
    {
        return models.clone();
    }
    let (root, files) = crate::quick_search::asset_files(world);
    let Some(root) = root else { return Vec::new() };
    let generated = format!("{}/", crate::model_import::GENERATED_DIR);
    let models: Vec<OtherModel> = files
        .iter()
        .filter(|f| crate::model_import::is_model_file(f) && !f.starts_with(&generated))
        .map(|file| OtherModel {
            path: file.clone(),
            glb: if crate::model_import::is_fbx(file) { crate::model_import::generated_for(&root, file) } else { None },
            clips: read_model_clips(&root, file),
        })
        .collect();
    world.get_resource_or_insert_with(ModelClipCache::default).models = Some((root, models.clone()));
    models
}

/// The Motion picker's lists for the controller `rel`: its users' clips and
/// every other model file's.
pub fn clip_choices(world: &mut World, rel: &str) -> ClipChoices {
    let own = model_clips(world, rel);
    let used = user_models(world, rel);
    // The users' own models are listed above (an FBX is used through its GLB).
    let others = all_models(world)
        .into_iter()
        .filter(|m| !used.contains(&m.path) && !m.glb.as_ref().is_some_and(|g| used.contains(g)))
        .collect();
    ClipChoices { own, others }
}

/// A state's clip written as `"<model path>#<clip>"` (another model's
/// clip, retargeted), split into (model path, clip); None for a plain clip
/// name of the object's own model.
pub fn split_clip_ref(clip: &str) -> Option<(&str, &str)> {
    clip.match_indices('#').map(|(i, _)| (&clip[..i], &clip[i + 1..])).find(|(model, _)| crate::model_import::is_model_file(model))
}

/// `"<model path>#<clip>"` for a clip of another model.
pub fn clip_ref(model: &str, clip: &str) -> String {
    format!("{}#{clip}", normalize(model))
}

/// How a state's clip reads in the UI: its name, and for another model's
/// clip `"run (creature_wolf_corrupted.fbx)"` (without the `Armature|` part
/// FBX takes have).
pub fn clip_label(clip: &str) -> String {
    match split_clip_ref(clip) {
        Some((model, name)) => {
            let file = model.rsplit('/').next().unwrap_or(model);
            let short = name.rsplit('|').next().filter(|s| !s.is_empty()).unwrap_or(name);
            format!("{short} ({file})")
        }
        None => clip.to_string(),
    }
}

/// Set a parameter of `entity`'s running Animator the way scripts do (an
/// `AnimatorRequest`, applied by the gameplay crate's Animator next update).
pub fn set_live_parameter(world: &mut World, entity: Entity, parameter: &str, value: AnimatorValue) {
    if !world.contains_resource::<bevy::ecs::message::Messages<AnimatorRequest>>() {
        set_status(world, "No Animator runs here (the gameplay plugin is not part of this app)");
        return;
    }
    world.write_message(AnimatorRequest { entity, command: AnimatorCommand::Set { parameter: parameter.to_string(), value } });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_references_read_and_print() {
        assert_eq!(
            split_clip_ref("models/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|run"),
            Some(("models/creature_wolf_corrupted.fbx", "WolfCorrupted_Rig|run"))
        );
        assert_eq!(clip_label("models/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|run"), "run (creature_wolf_corrupted.fbx)");
        assert_eq!(clip_label("Run"), "Run");
        assert_eq!(split_clip_ref("Run#2"), None, "a # in a plain clip name is no reference");
        assert_eq!(split_clip_ref("a/b.glb#Walk"), Some(("a/b.glb", "Walk")));
        assert_eq!(clip_ref("models\\fox.glb", "Survey"), "models/fox.glb#Survey");
    }

    #[test]
    fn animation_names_from_gltf_json() {
        let json = br#"{"asset":{"version":"2.0"},"animations":[{"name":"Idle"},{"channels":[]},{"name":"Rig|run"}]}"#;
        assert_eq!(gltf_animation_names(json), vec!["Idle".to_string(), "Rig|run".to_string()]);
        assert!(gltf_animation_names(b"{}").is_empty());
        assert!(gltf_animation_names(b"not json").is_empty());
        // A GLB's JSON chunk is found from its header.
        let dir = std::env::temp_dir().join(format!("animator_ops_glb_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut chunk = json.to_vec();
        while chunk.len() % 4 != 0 {
            chunk.push(b' ');
        }
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&((12 + 8 + chunk.len()) as u32).to_le_bytes());
        glb.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&chunk);
        let path = dir.join("m.glb");
        std::fs::write(&path, &glb).unwrap();
        assert_eq!(gltf_animation_names(&gltf_json(&path).unwrap()), vec!["Idle".to_string(), "Rig|run".to_string()]);
        let gltf = dir.join("m.gltf");
        std::fs::write(&gltf, json).unwrap();
        assert_eq!(gltf_animation_names(&gltf_json(&gltf).unwrap()).len(), 2);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&gltf);
        let _ = std::fs::remove_dir(&dir);
    }
}
