//! Animator Controller files (`*.animator.ron`) in the editor: create them,
//! put them on objects (an `Animator` component), and edit them in the
//! Inspector. An edit is a draft while the user types or drags; when the
//! edit is finished it is written to the file as one undo step, and the
//! loaded asset takes it at once, so a running Animator follows (the gameplay
//! crate reloads on the asset's change event, as for a file edited outside).
//! The Animator window (`ui/animator_window.rs`) edits through the same
//! [`edit`] / [`edit_as`].
//!
//! Clips are picked like Unity's object fields (`ui/clip_field.rs`): every
//! model's clips in the project ([`ModelClips`], read from the files), the
//! ones of the models the clip plays on first ([`order_clip_groups`]). A
//! picked clip is stored as a reference `"<model path>#<clip name>"`, also
//! one of the object's own model, so a controller works on any model; a
//! plain name of an older file still means the object's own clip
//! ([`check_clip`] warns when the model has no such clip and suggests the
//! reference to the one model that has it).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::prelude::*;
use editor_runtime::animator::{
    ANIMATOR_EXTENSION, AnimatorCommand, AnimatorController, AnimatorControllerAsset, AnimatorRequest, AnimatorValue, is_animator_file,
};
use editor_runtime::retarget::{self, ClipRef};
use serde_json::{Value, json};

use crate::ops;
use crate::state::set_status;

pub mod api;
pub mod mask;
pub mod root_motion;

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
/// keep the inspected files loaded.
#[derive(Resource, Default)]
pub struct AnimatorEdits {
    handles: HashMap<String, Handle<AnimatorControllerAsset>>,
    /// rel path -> the edited controller and the file's text before the edit
    /// (the undo step restores it exactly).
    drafts: HashMap<String, Draft>,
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
    // What the editor wrote last (a reload that read the file before it may still land).
    if let Some(c) = crate::written_files::written::<AnimatorControllerAsset>(world, &key) {
        return Some(c);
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

/// An edit of one layer, as `AnimatorController::layer_controller` gives it
/// (0 = the Base Layer): put back into the controller (the draft, else the
/// loaded file) and kept / written like [`edit_as`] (`label` None: the
/// draft's, else "Edit <file>").
pub fn edit_layer(world: &mut World, rel: &str, layer: usize, view: AnimatorController, finished: bool, label: Option<&str>) {
    let Some(mut c) = current(world, rel) else { return };
    c.set_layer_from(layer, view);
    edit_with_label(world, rel, c, finished, label.map(str::to_string));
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
    crate::written_files::record(world, rel, h.clone(), c.clone());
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
    // Avatar Masks too (their Inspector and the Animators using them).
    mask::file_restored(world, rel, text);
    if !is_animator_file(rel) {
        return;
    }
    let rel = normalize(rel);
    if let Some(mut m) = world.get_resource_mut::<AnimatorEdits>() {
        m.drafts.remove(&rel);
    }
    if let Ok(c) = AnimatorController::from_ron(text) {
        let h = handle(world, &rel);
        crate::written_files::record(world, &rel, h.clone(), c.clone());
        if let Some(mut asset) = world.resource_mut::<Assets<AnimatorControllerAsset>>().get_mut(&h) {
            asset.0 = c;
        }
    }
}

/// A file or folder under assets/ moved (`asset_ops::move_asset`, before it
/// rewrites the files): the drafts being edited name the new paths (their
/// clips, masks and the text their undo step restores), a moved
/// controller's draft and handle follow it, and so does the Animator window.
pub fn paths_moved(world: &mut World, from: &str, to: &str, is_dir: bool) {
    let moved = |rel: &str| crate::asset_ops::renamed_value(rel, from, to, is_dir);
    if let Some(mut edits) = world.get_resource_mut::<AnimatorEdits>() {
        let drafts: Vec<(String, Draft)> = edits.drafts.drain().collect();
        for (rel, mut d) in drafts {
            if let Some(text) = crate::asset_ops::rewrite_refs(&d.controller.to_ron(), from, to, is_dir)
                && let Ok(c) = AnimatorController::from_ron(&text)
            {
                d.controller = c;
            }
            d.before = d.before.map(|b| crate::asset_ops::rewrite_refs(&b, from, to, is_dir).unwrap_or(b));
            edits.drafts.insert(moved(rel.as_str()).unwrap_or(rel), d);
        }
        // A moved file loads again from its new path when asked.
        edits.handles.retain(|rel, _| moved(rel.as_str()).is_none());
    }
    mask::paths_moved(world, from, to, is_dir);
    crate::ui::animator_window::paths_moved(world, &moved);
}

/// `asset_ops` rewrote the file `rel` (paths in it moved): a controller or
/// mask the editor has loaded takes the new text at once, recorded as the
/// editor's own write (a reload that read the old file can't bring it back).
pub fn file_rewritten(world: &mut World, rel: &str, text: &str) {
    mask::file_restored(world, rel, text);
    if !is_animator_file(rel) {
        return;
    }
    let rel = normalize(rel);
    let Ok(c) = AnimatorController::from_ron(text) else { return };
    let h = handle(world, &rel);
    crate::written_files::record(world, &rel, h.clone(), c.clone());
    if let Some(mut asset) = world.resource_mut::<Assets<AnimatorControllerAsset>>().get_mut(&h) {
        asset.0 = c;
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

/// One model file and its clips (a model, or a clips-only file such as
/// `run.anim.glb`), for the clip fields and their picker.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelClips {
    /// The model file as the user sees it, relative to assets/ (an `.fbx` as itself).
    pub path: String,
    /// An FBX's imported GLB (what objects using it load).
    pub glb: Option<String>,
    /// Its clip names in file order; None when it can't be read (an FBX not imported yet).
    pub clips: Option<Vec<String>>,
}

impl ModelClips {
    /// Whether it is the model `file` names: its path, or the GLB an object
    /// showing it loads (an FBX's generated one).
    pub fn is_file(&self, file: &str) -> bool {
        let file = normalize(file);
        let file = file.trim_start_matches("./");
        self.path == file || self.glb.as_deref() == Some(file)
    }

    /// "creature_wolf.fbx".
    pub fn file_name(&self) -> &str {
        file_name(&self.path)
    }

    /// The clip a field's `name` means, found as the runtime finds it
    /// (exact, any case, the part after an FBX take's `|`, its number): its
    /// full name.
    pub fn find(&self, name: &str) -> Option<&str> {
        let clips = self.clips.as_ref()?;
        let names: Vec<&str> = clips.iter().map(String::as_str).collect();
        retarget::find_clip(&names, name).map(|i| clips[i].as_str())
    }
}

/// A model's clips in the clip picker: `own` when the clip plays on that
/// model (the inspected object's model, the models of the objects using the
/// controller), which are listed first.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipGroup {
    pub model: ModelClips,
    pub own: bool,
}

/// What a clip field knows about where it is: the models the clip plays on
/// and every model's clips in the project.
#[derive(Clone, Debug, Default)]
pub struct ClipContext {
    pub own: Vec<ModelClips>,
    pub all: Arc<Vec<ModelClips>>,
    /// What `own` is, for the picker's headers ("this object's model").
    pub own_note: &'static str,
    /// A controller's clips' root motion, by the clip as its states store
    /// it (the ones measured so far; for Compute Thresholds).
    pub motion: Arc<HashMap<String, editor_runtime::animator::root_motion::ClipMotionInfo>>,
}

/// A clip field's warning, and the reference that fixes it when there is one.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipCheck {
    pub warning: String,
    pub fix: Option<String>,
}

/// Every model file under assets/ with its clips, read when first asked
/// and again after files changed (the project's file watch says so).
#[derive(Resource, Default)]
pub struct ModelClipCache {
    /// (assets folder, its models).
    models: Option<(PathBuf, Arc<Vec<ModelClips>>)>,
}

/// Files under the project changed (`file_watch.rs`): model clips are read
/// again when asked.
pub fn files_changed(world: &mut World) {
    if let Some(mut cache) = world.get_resource_mut::<ModelClipCache>() {
        cache.models = None;
    }
    mask::files_changed(world);
    root_motion::files_changed(world);
    crate::anim_clip_ops::files_changed(world);
}

/// The glTF JSON of a `.glb` (its first chunk) or a `.gltf` file.
pub(crate) fn gltf_json(path: &Path) -> Option<Vec<u8>> {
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
pub fn all_models(world: &mut World) -> Arc<Vec<ModelClips>> {
    let root = world.resource::<crate::state::EditorState>().mode.assets_dir();
    if let Some((cached_root, models)) = world.get_resource::<ModelClipCache>().and_then(|c| c.models.as_ref())
        && Some(cached_root) == root.as_ref()
    {
        return models.clone();
    }
    let (root, files) = crate::quick_search::asset_files(world);
    let Some(root) = root else { return Arc::default() };
    let generated = format!("{}/", crate::model_import::GENERATED_DIR);
    let models: Arc<Vec<ModelClips>> = Arc::new(
        files
            .iter()
            .filter(|f| crate::model_import::is_model_file(f) && !f.starts_with(&generated))
            .map(|file| ModelClips {
                path: file.clone(),
                glb: if crate::model_import::is_fbx(file) { crate::model_import::generated_for(&root, file) } else { None },
                clips: read_model_clips(&root, file),
            })
            .collect(),
    );
    world.get_resource_or_insert_with(ModelClipCache::default).models = Some((root, models.clone()));
    models
}

/// The models `files` name (objects' `GltfModel` paths: a GLB, or an FBX's
/// generated GLB), found in `all`; one that isn't there is `read`.
pub fn resolve_own(files: &[String], all: &[ModelClips], read: impl Fn(&str) -> ModelClips) -> Vec<ModelClips> {
    let mut out: Vec<ModelClips> = Vec::new();
    for f in files {
        let m = all.iter().find(|m| m.is_file(f)).cloned().unwrap_or_else(|| read(f));
        if !out.iter().any(|o| o.path == m.path) {
            out.push(m);
        }
    }
    out
}

/// The clip picker's list: the models the clip plays on first (in their
/// order), then every other model by path.
pub fn order_clip_groups(own: &[ModelClips], all: &[ModelClips]) -> Vec<ClipGroup> {
    let mut out: Vec<ClipGroup> = Vec::new();
    for m in own {
        if !out.iter().any(|g| g.model.path == m.path) {
            out.push(ClipGroup { model: m.clone(), own: true });
        }
    }
    let mut rest: Vec<&ModelClips> = all.iter().filter(|m| !out.iter().any(|g| g.model.path == m.path)).collect();
    rest.sort_by_key(|m| m.path.to_lowercase());
    out.extend(rest.into_iter().map(|m| ClipGroup { model: m.clone(), own: false }));
    out
}

/// The clip field context for clips that play on the model files `own_files`.
pub fn clip_context(world: &mut World, own_files: &[String], own_note: &'static str) -> ClipContext {
    let all = all_models(world);
    let root = world.resource::<crate::state::EditorState>().mode.assets_dir();
    let own = resolve_own(own_files, &all, |file| {
        let path = retarget::model_source(root.as_deref(), file);
        ModelClips {
            glb: (path != normalize(file)).then(|| normalize(file)),
            clips: root.as_deref().and_then(|r| read_model_clips(r, file)),
            path,
        }
    });
    ClipContext { own, all, own_note, motion: Arc::default() }
}

/// The clip field context of the controller `rel`: its users' models first
/// (and its clips' root motion, for Compute Thresholds).
pub fn controller_clip_context(world: &mut World, rel: &str) -> ClipContext {
    let own = user_models(world, rel);
    let mut cx = clip_context(world, &own, "used with this controller");
    cx.motion = root_motion::controller_motions(world, rel, &cx.own);
    cx
}

/// The clip field context of an object: its own model (`GltfModel`) first.
pub fn entity_clip_context(world: &mut World, e: Entity) -> ClipContext {
    let own: Vec<String> =
        world.get::<editor_runtime::GltfModel>(e).map(|m| normalize(&m.path)).filter(|p| !p.is_empty()).into_iter().collect();
    clip_context(world, &own, "this object's model")
}

/// A state's clip written as `"<model path>#<clip>"`, split into (model
/// path, clip); None for a plain clip name of the object's own model.
pub fn split_clip_ref(clip: &str) -> Option<(&str, &str)> {
    clip.match_indices('#').map(|(i, _)| (&clip[..i], &clip[i + 1..])).find(|(model, _)| crate::model_import::is_model_file(model))
}

/// "door_open" for "animations/door_open.anim.ron".
pub fn property_clip_name(path: &str) -> &str {
    let file = file_name(path.trim());
    file.get(..file.len().saturating_sub(".anim.ron".len())).filter(|s| !s.is_empty() && file.to_ascii_lowercase().ends_with(".anim.ron")).unwrap_or(file)
}

/// `"<model path>#<clip>"`: how a picked clip is stored (also one of the
/// object's own model).
pub fn clip_ref(model: &str, clip: &str) -> String {
    retarget::clip_ref(model, clip)
}

/// "creature_wolf.fbx" for "models/creature_wolf.fbx".
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// A clip's name without the `Armature|` part FBX takes have ("idle" for
/// "WolfCorrupted_Rig|idle").
pub fn short_clip_name(name: &str) -> &str {
    name.rsplit('|').next().filter(|s| !s.is_empty()).unwrap_or(name)
}

/// How a state's clip reads in the graph: its name, and for a reference
/// `"run (creature_wolf_corrupted.fbx)"`.
pub fn clip_label(clip: &str) -> String {
    if editor_runtime::property_clip::is_property_clip(clip) {
        return property_clip_name(clip).to_string();
    }
    match split_clip_ref(clip) {
        Some((model, name)) => format!("{} ({})", short_clip_name(name), file_name(model)),
        None => clip.to_string(),
    }
}

/// A clip field's text, like Unity's object fields: the clip's name and
/// its model, "idle  (creature_wolf_corrupted.fbx)". A plain name is a clip
/// of the first of `own`.
pub fn clip_text(value: &str, own: &[ModelClips]) -> String {
    let value = value.trim();
    if value.is_empty() {
        return "None (Animation Clip)".to_string();
    }
    if editor_runtime::property_clip::is_property_clip(value) {
        return format!("{}  (property clip)", property_clip_name(value));
    }
    match retarget::parse_clip_ref(value) {
        ClipRef::Other { model, clip } => format!("{}  ({})", short_clip_name(clip), file_name(model)),
        ClipRef::Own(name) => match own.first() {
            Some(m) => format!("{}  ({})", short_clip_name(m.find(name).unwrap_or(name)), m.file_name()),
            None => format!("{}  (the object's model)", short_clip_name(name)),
        },
    }
}

/// The model a clip field's value comes from: a reference's model, else the
/// first of `own` (for "show in Assets").
pub fn clip_model<'a>(value: &'a str, own: &'a [ModelClips]) -> Option<&'a str> {
    // A property clip is a file of its own: "show in Assets" shows it.
    if editor_runtime::property_clip::is_property_clip(value) {
        return Some(value.trim());
    }
    match retarget::parse_clip_ref(value) {
        ClipRef::Other { model, .. } => Some(model),
        ClipRef::Own(_) => own.first().map(|m| m.path.as_str()),
    }
}

/// The reference a plain clip name should be: the one model in `all` that
/// has a clip of that name (an exact name first, else as the runtime finds
/// it); None when no model or several have it, and for a number.
pub fn suggest_reference(name: &str, all: &[ModelClips]) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name.parse::<usize>().is_ok() {
        return None;
    }
    let found = |exact: bool| {
        all.iter()
            .filter_map(|m| {
                let hit = if exact { m.clips.as_ref()?.iter().find(|c| c.eq_ignore_ascii_case(name)).map(String::as_str) } else { m.find(name) };
                hit.map(|c| (m, c))
            })
            .collect::<Vec<(&ModelClips, &str)>>()
    };
    let exact = found(true);
    let hits = if exact.is_empty() { found(false) } else { exact };
    match hits.as_slice() {
        [(m, clip)] => Some(clip_ref(&m.path, clip)),
        _ => None,
    }
}

/// What is wrong with a clip field's value, if anything: a reference to a
/// model or clip that isn't there, or a plain name one of the models it
/// plays on (`own`) doesn't have (with the reference that fixes it, see
/// [`suggest_reference`]).
pub fn check_clip(value: &str, own: &[ModelClips], all: &[ModelClips]) -> Option<ClipCheck> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    // A property clip (`*.anim.ron`) plays on any object; the field shows it as it is.
    if editor_runtime::property_clip::is_property_clip(value) {
        return None;
    }
    match retarget::parse_clip_ref(value) {
        ClipRef::Other { model, clip } => {
            let Some(m) = all.iter().chain(own).find(|m| m.is_file(model)) else {
                return Some(ClipCheck { warning: format!("Missing model {model}"), fix: None });
            };
            match &m.clips {
                None => Some(ClipCheck { warning: format!("{} is not imported yet", m.file_name()), fix: None }),
                Some(_) if m.find(clip).is_none() => Some(ClipCheck { warning: format!("{} has no clip '{clip}'", m.file_name()), fix: None }),
                Some(_) => None,
            }
        }
        ClipRef::Own(name) => {
            let missing: Vec<&str> = own.iter().filter(|m| m.clips.is_some() && m.find(name).is_none()).map(|m| m.file_name()).collect();
            if missing.is_empty() {
                return None;
            }
            Some(ClipCheck { warning: format!("not a clip of {}", missing.join(", ")), fix: suggest_reference(name, all) })
        }
    }
}

/// The reference to a model file's first clip (a model dropped on a clip
/// field); None when it has none (or isn't a model).
pub fn first_clip_ref(model: &str, all: &[ModelClips]) -> Option<String> {
    let m = all.iter().find(|m| m.is_file(model))?;
    let first = m.clips.as_ref()?.first()?;
    Some(clip_ref(&m.path, first))
}

/// A state's name for a clip: its short name ("idle" for
/// "models/wolf.fbx#Wolf_Rig|idle").
pub fn state_name_for_clip(clip: &str) -> String {
    if editor_runtime::property_clip::is_property_clip(clip) {
        return property_clip_name(clip).to_string();
    }
    let name = match retarget::parse_clip_ref(clip) {
        ClipRef::Other { clip, .. } => clip,
        ClipRef::Own(name) => name,
    };
    let short = short_clip_name(name).trim();
    if short.is_empty() { "New State".to_string() } else { short.to_string() }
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

// --- API -----------------------------------------------------------------------

/// A `String` field of `e`'s component `component` (a gameplay type: read
/// through reflection). None: no such component or field.
fn component_string(world: &World, e: Entity, component: &str, field: &str) -> Option<String> {
    let (t, _) = ops::resolve_component_type(world, component).ok()?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let reg = registry.read();
    let rc = reg.get(t)?.data::<ReflectComponent>()?;
    let value = rc.reflect(world.get_entity(e).ok()?)?;
    value.reflect_path(field).ok()?.try_downcast_ref::<String>().cloned()
}

/// A clip field's value as the field shows it.
fn clip_json(value: &str, cx: &ClipContext) -> Value {
    let check = check_clip(value, &cx.own, &cx.all);
    json!({
        "clip": value,
        "text": clip_text(value, &cx.own),
        "warning": check.as_ref().map(|c| c.warning.clone()),
        "fix": check.and_then(|c| c.fix),
    })
}

/// `editor.clip_choices`: the clip picker's list for an object or a
/// controller, in order, and how its clip fields read.
pub fn m_clip_choices(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use crate::remote::{p, p_str, resolve_entity};
    let entity = match p(&params, "entity").cloned() {
        Some(v) => Some(resolve_entity(world, &v)?),
        None => None,
    };
    let (cx, controller) = match (p_str(&params, "controller").or_else(|| p_str(&params, "path")), entity) {
        (Some(path), Some(e)) => (entity_clip_context(world, e), Some(normalize(&path))),
        (Some(path), None) => {
            let rel = normalize(&path);
            (controller_clip_context(world, &rel), Some(rel))
        }
        (None, Some(e)) => (entity_clip_context(world, e), animator_controller_of(world, e).filter(|r| !r.is_empty())),
        (None, None) => {
            return Err("give 'entity' (an object: its model's clips first) or 'controller' (an .animator.ron: its objects' models first)".into());
        }
    };
    let groups = order_clip_groups(&cx.own, &cx.all);
    let references: Vec<String> =
        groups.iter().flat_map(|g| g.model.clips.iter().flatten().map(move |c| clip_ref(&g.model.path, c))).collect();
    let groups_json: Vec<Value> = groups
        .iter()
        .map(|g| {
            json!({
                "model": g.model.path,
                "file": g.model.file_name(),
                "own": g.own,
                "imported": g.model.clips.is_some(),
                "clips": g.model.clips.iter().flatten().map(|c| json!({
                    "name": c,
                    "label": short_clip_name(c),
                    "reference": clip_ref(&g.model.path, c),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let states = match &controller {
        Some(rel) => match current(world, rel) {
            Some(c) => json!(c.states.iter().map(|s| json!({ "state": s.name, "motion": clip_json(&s.clip, &cx) })).collect::<Vec<_>>()),
            None => json!(format!("{rel} has not loaded yet (or does not parse): call again")),
        },
        None => Value::Null,
    };
    let model_animation = entity.and_then(|e| component_string(world, e, "ModelAnimation", "clip")).map(|v| clip_json(&v, &cx));
    Ok(json!({
        "own_models": cx.own.iter().map(|m| m.path.clone()).collect::<Vec<_>>(),
        "groups": groups_json,
        "references": references,
        "controller": controller,
        "states": states,
        "model_animation": model_animation,
    }))
}

/// `editor.set_state_motion`: set a state's Motion (one undo step), as the
/// clip field does when a clip is picked, dropped or fixed.
pub fn m_set_state_motion(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use crate::remote::{p, p_bool, p_str};
    let rel = api::controller_rel(world, &params)?;
    let c = current(world, &rel).ok_or_else(|| format!("{rel} has not loaded yet (or does not parse): call again"))?;
    let k = api::layer_param(&c, &params)?;
    let mut view = c.layer_controller(k).ok_or("no such layer")?;
    let state = p_str(&params, "state").ok_or("give 'state' (the state's name)")?;
    let Some(i) = view.state_index(&state) else {
        let names: Vec<&str> = view.states.iter().map(|s| s.name.as_str()).collect();
        return Err(format!("{rel} has no state '{state}' in {} (it has: {})", c.layer_name(k).unwrap_or("?"), names.join(", ")));
    };
    let cx = controller_clip_context(world, &rel);
    // A blend tree as the Motion (Unity's Create > New Blend Tree in State).
    if let Some(tree) = p(&params, "blend_tree").filter(|v| !v.is_null()) {
        let tree = api::blend_tree_from_json(tree)?;
        view.states[i].blend_tree = Some(tree.clone());
        edit_layer(world, &rel, k, view, true, Some("Set Blend Tree"));
        return Ok(json!({ "controller": rel, "layer": k, "state": state, "motion": { "blend_tree": api::blend_tree_json(&tree) } }));
    }
    let clip = if p_bool(&params, "fix") == Some(true) {
        check_clip(&view.states[i].clip, &cx.own, &cx.all).and_then(|k| k.fix).ok_or_else(|| {
            format!("state '{state}': nothing to fix ('{}' is fine, or no single model has a clip of that name)", view.states[i].clip)
        })?
    } else {
        let clip = p_str(&params, "clip")
            .ok_or("give 'clip' (a reference 'models/x.fbx#Run', or the clip's name with 'model'), blend_tree, or fix: true")?;
        match p_str(&params, "model") {
            Some(model) => clip_ref(&model, &clip),
            None => clip.trim().to_string(),
        }
    };
    // A clip replaces a blend tree.
    view.states[i].clip = clip.clone();
    view.states[i].blend_tree = None;
    edit_layer(world, &rel, k, view, true, Some("Set Motion"));
    Ok(json!({ "controller": rel, "layer": k, "state": state, "motion": clip_json(&clip, &cx) }))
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
        // The own model's clip is stored as a reference too, and splits back.
        let own = clip_ref("models/Wolf/creature_wolf.fbx", "Wolf_Rig|idle");
        assert_eq!(own, "models/Wolf/creature_wolf.fbx#Wolf_Rig|idle");
        assert_eq!(split_clip_ref(&own), Some(("models/Wolf/creature_wolf.fbx", "Wolf_Rig|idle")));
        assert_eq!(short_clip_name("WolfCorrupted_Rig|idle"), "idle");
        assert_eq!(state_name_for_clip("models/x.fbx#Rig|idle"), "idle");
        assert_eq!(state_name_for_clip("Run"), "Run");
        assert_eq!(state_name_for_clip(""), "New State");
    }

    /// The owner's project: two wolves, a clips-only file, the Fox, an FBX not imported yet.
    fn models() -> Vec<ModelClips> {
        let m = |path: &str, glb: Option<&str>, clips: Option<&[&str]>| ModelClips {
            path: path.into(),
            glb: glb.map(str::to_string),
            clips: clips.map(|c| c.iter().map(|s| s.to_string()).collect()),
        };
        vec![
            m("anims/jump.anim.glb", None, Some(&["Jump"])),
            m("models/Fox.glb", None, Some(&["Survey", "Walk", "Run"])),
            m("models/new.fbx", None, None),
            m("models/Wolf/creature_wolf.fbx", Some("_imported/fbx/dff6/model.glb"), Some(&["Wolf_Rig|idle", "Wolf_Rig|run"])),
            m(
                "models/WolfCorrupted/creature_wolf_corrupted.fbx",
                Some("_imported/fbx/e4e3/model.glb"),
                Some(&["WolfCorrupted_Rig|idle", "WolfCorrupted_Rig|run", "WolfCorrupted_Rig|howl"]),
            ),
        ]
    }

    #[test]
    fn the_own_model_is_listed_first() {
        let all = models();
        let own = resolve_own(&["_imported/fbx/e4e3/model.glb".to_string()], &all, |_| unreachable!("it is in the list"));
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].path, "models/WolfCorrupted/creature_wolf_corrupted.fbx");
        let order: Vec<(String, bool)> = order_clip_groups(&own, &all).into_iter().map(|g| (g.model.path, g.own)).collect();
        assert_eq!(
            order,
            [
                ("models/WolfCorrupted/creature_wolf_corrupted.fbx".to_string(), true),
                ("anims/jump.anim.glb".to_string(), false),
                ("models/Fox.glb".to_string(), false),
                ("models/new.fbx".to_string(), false),
                ("models/Wolf/creature_wolf.fbx".to_string(), false),
            ]
        );
        // A model file that isn't in the listing is read; each model once.
        let read = |f: &str| ModelClips { path: f.to_string(), glb: None, clips: Some(vec!["Spin".into()]) };
        let own = resolve_own(&["other/box.glb".to_string(), "models/Fox.glb".to_string(), "other/box.glb".to_string()], &all, read);
        let paths: Vec<&str> = own.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(paths, ["other/box.glb", "models/Fox.glb"]);
        let order = order_clip_groups(&own, &all);
        assert_eq!(order.len(), 6);
        assert!(order[0].own && order[1].own && !order[2].own);
        assert_eq!(order[1].model.path, "models/Fox.glb");
    }

    #[test]
    fn clip_fields_read_like_object_fields() {
        let all = models();
        let wolf = [all[3].clone()];
        assert_eq!(clip_text("models/WolfCorrupted/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|idle", &wolf), "idle  (creature_wolf_corrupted.fbx)");
        assert_eq!(clip_text("Wolf_Rig|run", &wolf), "run  (creature_wolf.fbx)");
        assert_eq!(clip_text("run", &wolf), "run  (creature_wolf.fbx)");
        assert_eq!(clip_text("run", &[]), "run  (the object's model)");
        assert_eq!(clip_text(" ", &wolf), "None (Animation Clip)");
        assert_eq!(clip_model("run", &wolf), Some("models/Wolf/creature_wolf.fbx"));
        assert_eq!(clip_model("models/Fox.glb#Run", &wolf), Some("models/Fox.glb"));
        // A model dropped on the field: its first clip.
        assert_eq!(first_clip_ref("models/Fox.glb", &all).as_deref(), Some("models/Fox.glb#Survey"));
        assert_eq!(first_clip_ref("_imported/fbx/dff6/model.glb", &all).as_deref(), Some("models/Wolf/creature_wolf.fbx#Wolf_Rig|idle"));
        assert_eq!(first_clip_ref("models/new.fbx", &all), None, "not imported: no clips known");
    }

    #[test]
    fn plain_names_the_model_lacks_get_a_fix() {
        let all = models();
        let wolf = [all[3].clone()];
        let corrupted_idle = "models/WolfCorrupted/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|idle";
        // The owner's controller on creature_wolf: the corrupted wolf's take names.
        let check = check_clip("WolfCorrupted_Rig|idle", &wolf, &all).expect("a warning");
        assert_eq!(check.warning, "not a clip of creature_wolf.fbx");
        assert_eq!(check.fix.as_deref(), Some(corrupted_idle));
        assert_eq!(suggest_reference("WolfCorrupted_Rig|howl", &all).as_deref(), Some("models/WolfCorrupted/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|howl"));
        // Found by its short name, but only one model has it.
        assert_eq!(suggest_reference("howl", &all).as_deref(), Some("models/WolfCorrupted/creature_wolf_corrupted.fbx#WolfCorrupted_Rig|howl"));
        assert_eq!(suggest_reference("Survey", &all).as_deref(), Some("models/Fox.glb#Survey"));
        // Several models have it, a number, nothing: no fix.
        assert_eq!(suggest_reference("idle", &all), None);
        assert_eq!(suggest_reference("Run", &all).as_deref(), Some("models/Fox.glb#Run"), "the exact name wins over the wolves' |run");
        assert_eq!(suggest_reference("Walk", &all).as_deref(), Some("models/Fox.glb#Walk"));
        assert_eq!(suggest_reference("0", &all), None);
        assert_eq!(suggest_reference("Nope", &all), None);
        assert_eq!(check_clip("Nope", &wolf, &all), Some(ClipCheck { warning: "not a clip of creature_wolf.fbx".into(), fix: None }));
        // Fine as they are.
        assert_eq!(check_clip("Wolf_Rig|idle", &wolf, &all), None);
        assert_eq!(check_clip("idle", &wolf, &all), None, "the part after | finds it");
        assert_eq!(check_clip("1", &wolf, &all), None, "its number");
        assert_eq!(check_clip(corrupted_idle, &wolf, &all), None, "a reference plays on any model");
        assert_eq!(check_clip("WolfCorrupted_Rig|idle", &[], &all), None, "no object uses it: nothing to compare with");
        assert_eq!(check_clip("", &wolf, &all), None);
        // Broken references.
        assert_eq!(check_clip("models/Fox.glb#Nope", &wolf, &all).unwrap().warning, "Fox.glb has no clip 'Nope'");
        assert_eq!(check_clip("models/gone.glb#Run", &wolf, &all).unwrap().warning, "Missing model models/gone.glb");
        assert_eq!(check_clip("models/new.fbx#Run", &wolf, &all).unwrap().warning, "new.fbx is not imported yet");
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
