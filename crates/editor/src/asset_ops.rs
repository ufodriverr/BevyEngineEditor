//! Rename, move and delete files and folders under assets/, like Unity's
//! Project window, keeping what refers to them working.
//!
//! Unity refers to assets by GUID; here a reference is a path relative to
//! assets/, so a move rewrites it everywhere it is stored: scene and prefab
//! files (`.scn.ron`), materials (`.material.ron`), Animator Controllers
//! (`.animator.ron`: clips `"model#clip"` in states and blend trees of every
//! layer, Avatar Masks), Avatar Masks (`.mask.ron`), material remaps
//! (`.materials.ron`), rig settings (`.rig.ron`), data assets (`.asset.ron`),
//! project.ron's startup scene, and the open scene's objects (their marked
//! fields, see `editor_runtime::asset_field`; a clip field's model too). One
//! rewrite does it all: [`rewrite_refs`]. Controllers and masks the editor has
//! loaded or is editing follow in memory (`animator_ops::paths_moved` /
//! `file_rewritten`). The open scene's own file is rewritten only when it has
//! no unsaved edits (else saving writes the new paths). Scripts that name the
//! old path in their code are listed, not rewritten. A move, with every
//! rewrite it made, is one undo step (a drag of several selected assets
//! too): undo moves it back, which rewrites the references back the same
//! way ([`AssetMoves`]); redo moves it again.
//!
//! Delete moves the file (or folder) into `<project>/.editor/deleted/<time>/`
//! so it can be put back; the UI first lists what still uses it.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy::reflect::{ReflectMut, ReflectRef};
use editor_runtime::{AssetField, EditorOnly};
use serde_json::{Value, json};

use crate::state::{EditorMode, EditorState};

/// What a move did.
#[derive(Debug, Default)]
pub struct Moved {
    /// Data files whose references were rewritten (relative to assets/).
    pub rewritten: Vec<String>,
    /// Open-scene objects whose fields were updated.
    pub objects: usize,
    /// Scripts and shaders whose code names the old path (not rewritten).
    pub mentioned_in: Vec<String>,
    /// project.ron's startup scene was updated.
    pub startup_scene: bool,
}

/// Where a file or folder is used: data files that store its path, and code
/// that names it.
#[derive(Debug, Default)]
pub struct Uses {
    pub data: Vec<String>,
    pub code: Vec<String>,
}

fn root(world: &World) -> Result<PathBuf, String> {
    world.resource::<EditorState>().mode.assets_dir().ok_or_else(|| "assets are only managed for a project (bevy-editor --project)".into())
}

/// `rel` tidied: forward slashes, no leading or trailing slash; refused when
/// it leaves assets/ (`..`, an absolute path).
fn clean(rel: &str) -> Result<String, String> {
    let r = rel.trim().replace('\\', "/").trim_matches('/').to_string();
    if r.is_empty() || r.split('/').any(|c| c == ".." || c == "." || c.is_empty()) || r.contains(':') {
        return Err(format!("'{rel}' is not a path inside assets/"));
    }
    Ok(r)
}

/// How a stored path refers to `rel`: the whole quoted path for a file, the
/// quoted folder prefix for a folder.
fn needle(rel: &str, is_dir: bool) -> String {
    if is_dir { format!("\"{rel}/") } else { format!("\"{rel}\"") }
}

/// What may follow a file's path inside a stored string: the closing quote,
/// an escaped one (a RON value inside a string, such as a prefab override's),
/// or `#` (a clip reference `"models/wolf.fbx#run"`).
const PATH_ENDS: [&str; 3] = ["\"", "\\\"", "#"];

/// `text` with every stored reference to `from` (a file or a folder under
/// assets/) naming `to` instead: a file's quoted path (also escaped, and as
/// the model of a `"model#clip"` reference), a folder's quoted prefix
/// (everything under it). None when nothing in it refers to `from`. This is
/// the one rewrite a move does in every data file (scenes, prefabs,
/// materials, Animator Controllers, Avatar Masks, material remaps, rig
/// settings, data assets) and in what the editor holds in memory.
pub fn rewrite_refs(text: &str, from: &str, to: &str, is_dir: bool) -> Option<String> {
    let patterns: Vec<(String, String)> = if is_dir {
        vec![(format!("\"{from}/"), format!("\"{to}/"))]
    } else {
        PATH_ENDS.iter().map(|end| (format!("\"{from}{end}"), format!("\"{to}{end}"))).collect()
    };
    if !patterns.iter().any(|(old, _)| text.contains(old.as_str())) {
        return None;
    }
    let mut out = text.to_string();
    for (old, new) in &patterns {
        out = out.replace(old.as_str(), new);
    }
    Some(out)
}

/// The strings in `text` that may name asset paths: the reading side of
/// [`rewrite_refs`], with the same idea of where a stored path ends
/// ([`PATH_ENDS`]: a quote, an escaped quote, or `#` before a clip name).
/// Every piece between quotes (escaped ones too: RON inside a string; Rhai's
/// backtick strings), cut at `#`, trimmed. Pieces of code between the quotes
/// come along; callers keep the pieces that are files (`build_deps`).
pub fn stored_paths(text: &str) -> Vec<String> {
    let unescaped = text.replace("\\\"", "\"");
    let mut out: Vec<String> = unescaped
        .split(['"', '`'])
        .filter_map(|piece| piece.split('#').next())
        .map(str::trim)
        .filter(|p| !p.is_empty() && p.len() < 400 && !p.contains('\n'))
        .map(|p| p.replace('\\', "/"))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A field's value (no quotes around it) naming `from` or something in it
/// (a clip of the model `from`, a file in the folder `from`), with `to` in
/// its place; None when it doesn't.
pub fn renamed_value(text: &str, from: &str, to: &str, is_dir: bool) -> Option<String> {
    if is_dir {
        return text.strip_prefix(&format!("{from}/")).map(|rest| format!("{to}/{rest}"));
    }
    if text == from {
        return Some(to.to_string());
    }
    text.strip_prefix(&format!("{from}#")).map(|clip| format!("{to}#{clip}"))
}

/// Files whose text stores asset paths (rewritten when a file they name moves).
fn is_data_file(name: &str) -> bool {
    [
        ".scn.ron",
        ".material.ron",
        ".animator.ron",
        ".mask.ron",
        editor_runtime::model_materials::REMAP_SUFFIX,
        editor_runtime::retarget::RIG_SUFFIX,
        editor_runtime::data_asset::DATA_ASSET_EXTENSION,
    ]
    .iter()
    .any(|ext| name.ends_with(ext))
}

fn is_code_file(name: &str) -> bool {
    [".rhai", ".wgsl", ".rs"].iter().any(|e| name.ends_with(e))
}

/// Every file under `dir` (not hidden ones), relative to `root`.
pub(crate) fn walk(root: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push((path.clone(), rel.to_string_lossy().replace('\\', "/")));
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// Where `rel` (a file or folder under assets/) is used.
pub fn uses(world: &World, rel: &str) -> Result<Uses, String> {
    let root = root(world)?;
    let rel = clean(rel)?;
    let is_dir = root.join(&rel).is_dir();
    // Scenes store an FBX as its generated GLB.
    let generated = if is_dir { None } else { crate::model_import::generated_for(&root, &rel).map(|g| needle(&g, false)) };
    let mut out = Uses::default();
    for (path, file_rel) in walk(&root) {
        // A folder's own files don't count as using it.
        if is_dir && file_rel.starts_with(&format!("{rel}/")) || file_rel == rel {
            continue;
        }
        let name = file_rel.rsplit('/').next().unwrap_or(&file_rel);
        if is_data_file(name) {
            // (Clip references "model#clip" count: rewrite_refs finds them.)
            let names_it =
                |t: String| rewrite_refs(&t, &rel, &rel, is_dir).is_some() || generated.as_ref().is_some_and(|g| t.contains(g.as_str()));
            if std::fs::read_to_string(&path).is_ok_and(names_it) {
                out.data.push(file_rel);
            }
        } else if is_code_file(name) && std::fs::read_to_string(&path).is_ok_and(|t| t.contains(&rel)) {
            out.code.push(file_rel);
        }
    }
    Ok(out)
}

/// The open scene's objects: marked fields naming `from` (or a path under
/// it) now name `to`. Returns how many objects changed.
fn update_open_scene(world: &mut World, from: &str, to: &str, is_dir: bool) -> usize {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let marked: Vec<(ReflectComponent, Vec<&'static str>)> = registry
        .iter()
        .filter_map(|r| {
            // Fields that hold file paths (not object, bone, layer or area names, which a folder's name could prefix).
            let names: Vec<&'static str> = AssetField::fields_of(r.type_info())
                .into_iter()
                .filter(|(_, _, k)| {
                    !matches!(k, AssetField::Object | AssetField::Layer | AssetField::ScriptFunction | AssetField::Bone | AssetField::NavArea)
                })
                .map(|(_, n, _)| n)
                .collect();
            if names.is_empty() {
                return None;
            }
            Some((r.data::<ReflectComponent>()?.clone(), names))
        })
        .collect();
    // A file's path, a clip of a moved model ("models/wolf.fbx#run"), a path in a moved folder.
    let renamed = |text: &str| -> Option<String> { renamed_value(text, from, to, is_dir) };
    // Find first (reading does not mark components changed), then change.
    let mut changes: Vec<(Entity, usize, &'static str, String)> = Vec::new();
    let mut q = world.query_filtered::<EntityRef, Without<EditorOnly>>();
    for er in q.iter(world) {
        let e = er.id();
        for (i, (reflect, names)) in marked.iter().enumerate() {
            let Some(value) = reflect.reflect(er) else { continue };
            let ReflectRef::Struct(s) = value.reflect_ref() else { continue };
            for name in names {
                if let Some(new) = s.field(name).and_then(|f| f.try_downcast_ref::<String>()).and_then(|t| renamed(t)) {
                    changes.push((e, i, name, new));
                }
            }
        }
    }
    let mut objects: Vec<Entity> = Vec::new();
    for (e, i, name, new) in changes {
        let Some(mut value) = marked[i].0.reflect_mut(world.entity_mut(e)) else { continue };
        if let ReflectMut::Struct(s) = value.reflect_mut()
            && let Some(field) = s.field_mut(name).and_then(|f| f.try_downcast_mut::<String>())
        {
            *field = new;
            if !objects.contains(&e) {
                objects.push(e);
            }
        }
    }
    objects.len()
}

/// Move (or rename) `from` to `to`, both relative to assets/, and rewrite
/// what refers to it: one undo step.
pub fn move_asset(world: &mut World, from: &str, to: &str) -> Result<Moved, String> {
    move_assets(world, &[(from.to_string(), to.to_string())]).pop().unwrap_or_else(|| Err("nothing to move".into()))
}

/// Move several files or folders (one drag in the Assets panel): one undo
/// step for the moves that worked. A result per move, in order.
pub fn move_assets(world: &mut World, moves: &[(String, String)]) -> Vec<Result<Moved, String>> {
    let mut done: Vec<(String, String)> = Vec::new();
    let results: Vec<Result<Moved, String>> = moves
        .iter()
        .map(|(from, to)| {
            let moved = move_asset_unrecorded(world, from, to)?;
            done.push((clean(from)?, clean(to)?));
            Ok(moved)
        })
        .collect();
    if !done.is_empty() {
        let label = match done.as_slice() {
            [(from, to)] => format!("Move {from} to {to}"),
            many => format!("Move {} assets", many.len()),
        };
        crate::history::push_action(world, &label, Box::new(AssetMoves(done)));
    }
    results
}

/// Moves made as one undo step (see the module docs). Moving back rewrites
/// exactly what the move rewrote: nothing named the new paths before (they
/// didn't exist), so every reference to them is one the move made.
struct AssetMoves(Vec<(String, String)>);

impl crate::history::UndoAction for AssetMoves {
    fn undo(&self, world: &mut World) -> Result<(), String> {
        for (from, to) in self.0.iter().rev() {
            move_asset_unrecorded(world, to, from)?;
        }
        Ok(())
    }

    fn redo(&self, world: &mut World) -> Result<(), String> {
        for (from, to) in &self.0 {
            move_asset_unrecorded(world, from, to)?;
        }
        Ok(())
    }
}

/// [`move_asset`] without its undo step (the step's own undo and redo).
fn move_asset_unrecorded(world: &mut World, from: &str, to: &str) -> Result<Moved, String> {
    let root = root(world)?;
    let (from, to) = (clean(from)?, clean(to)?);
    let (src, dst) = (root.join(&from), root.join(&to));
    if !src.exists() {
        return Err(format!("{from} does not exist in assets/"));
    }
    if dst.exists() {
        return Err(format!("{to} already exists"));
    }
    let is_dir = src.is_dir();
    if is_dir && to.starts_with(&format!("{from}/")) {
        return Err(format!("{from} can't move into itself"));
    }
    let open_scene = world.resource::<EditorState>().scene_path.clone();
    let open_rel = open_scene.as_deref().and_then(|p| crate::project_ops::assets_relative(world, p));
    let dirty = world.resource::<crate::history::History>().is_dirty();
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    std::fs::rename(&src, &dst).map_err(|e| format!("could not move {from} to {to}: {e}"))?;
    // An FBX takes its import settings along: scenes keep pointing at the same generated model.
    let sidecar = crate::model_import::sidecar_of(&src);
    if !is_dir
        && sidecar.is_file()
        && let Err(e) = std::fs::rename(&sidecar, crate::model_import::sidecar_of(&dst))
    {
        warn!("{from}'s import settings did not move along ({e}): it will import as a new model");
    }
    // A model's rig settings (`<model>.rig.ron`) go along too.
    let rig = rig_file_of(&src);
    if !is_dir
        && rig.is_file()
        && let Err(e) = std::fs::rename(&rig, rig_file_of(&dst))
    {
        warn!("{from}'s rig settings did not move along ({e})");
    }
    // And its material remap (`<model>.materials.ron`).
    let remap = remap_file_of(&src);
    if !is_dir
        && remap.is_file()
        && let Err(e) = std::fs::rename(&remap, remap_file_of(&dst))
    {
        warn!("{from}'s material remap did not move along ({e})");
    }
    // Bevy's `.meta` file (an image's Texture Import Settings) goes along too.
    let meta = editor_runtime::texture_import::meta_path(&src);
    if !is_dir
        && meta.is_file()
        && let Err(e) = std::fs::rename(&meta, editor_runtime::texture_import::meta_path(&dst))
    {
        warn!("{from}'s import settings (.meta) did not move along ({e})");
    }

    let mut moved = Moved::default();
    // The open scene's objects (in the move's undo step, not a scene edit of their own).
    moved.objects = update_open_scene(world, &from, &to, is_dir);
    // What the editor holds of Animator Controllers and Avatar Masks: drafts
    // being edited (their references, a moved file's own draft), the
    // Animator window's controller.
    crate::animator_ops::paths_moved(world, &from, &to, is_dir);
    // An Audio Mixer being edited, and the Audio Mixer window's file.
    crate::mixer_ops::paths_moved(world, &from, &to, is_dir);
    crate::history::rebase(world);
    // Where the open scene's file is now, if it moved.
    let moved_path = |rel: &str| -> Option<String> {
        if rel == from {
            Some(to.clone())
        } else if is_dir && rel.starts_with(&format!("{from}/")) {
            Some(format!("{to}{}", &rel[from.len()..]))
        } else {
            None
        }
    };
    let open_now = open_rel.as_deref().map(|r| moved_path(r).unwrap_or_else(|| r.to_string()));
    if let (Some(old), Some(new)) = (&open_rel, &open_now)
        && old != new
    {
        world.resource_mut::<EditorState>().scene_path = Some(root.join(new));
    }
    // Data files: the quoted old path becomes the new one (see `rewrite_refs`).
    for (path, file_rel) in walk(&root) {
        let name = file_rel.rsplit('/').next().unwrap_or(&file_rel).to_string();
        if !is_data_file(&name) {
            if is_code_file(&name) && std::fs::read_to_string(&path).is_ok_and(|t| t.contains(&from)) {
                moved.mentioned_in.push(file_rel);
            }
            continue;
        }
        // The open scene with unsaved edits: its objects are updated, saving writes them.
        if dirty && open_now.as_deref() == Some(file_rel.as_str()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Some(new_text) = rewrite_refs(&text, &from, &to, is_dir) else { continue };
        std::fs::write(&path, &new_text).map_err(|e| format!("could not update {file_rel}: {e}"))?;
        if open_now.as_deref() == Some(file_rel.as_str()) {
            crate::scene_watch::note_written(world, &path);
        }
        // A controller or mask: the loaded asset takes the new text at once
        // (recorded, so a stale reload can't bring the old paths back).
        crate::animator_ops::file_rewritten(world, &file_rel, &new_text);
        // A material remap: the model's instances take the moved material.
        if let Some(model) = file_rel.strip_suffix(editor_runtime::model_materials::REMAP_SUFFIX) {
            editor_runtime::model_materials::remap_changed(world, model);
        }
        moved.rewritten.push(file_rel);
    }
    // project.ron's startup scene.
    if let Ok((_, mut config)) = crate::project_settings::current(world)
        && let Some(new) = moved_path(&config.startup_scene)
    {
        config.startup_scene = new;
        crate::project_settings::apply(world, config)?;
        moved.startup_scene = true;
    }
    // An asset shown in the Inspector follows it.
    let inspected = world.resource::<crate::ui::inspector::InspectedAsset>().0.clone();
    if let Some(new) = inspected.as_deref().and_then(moved_path) {
        world.resource_mut::<crate::ui::inspector::InspectedAsset>().0 = Some(new);
    }
    Ok(moved)
}

/// Move `rel` into `<project>/.editor/deleted/<seconds>/` (recoverable).
/// Returns where it went.
pub fn delete_asset(world: &mut World, rel: &str) -> Result<PathBuf, String> {
    let root = root(world)?;
    let rel = clean(rel)?;
    let src = root.join(&rel);
    if !src.exists() {
        return Err(format!("{rel} does not exist in assets/"));
    }
    let open = world.resource::<EditorState>().scene_path.clone();
    if open.as_deref().and_then(|p| crate::project_ops::assets_relative(world, p)).is_some_and(|o| o == rel || o.starts_with(&format!("{rel}/"))) {
        return Err(format!("{rel} is (or holds) the open scene: open another scene first"));
    }
    let EditorMode::Standalone { project_dir, .. } = &world.resource::<EditorState>().mode else {
        return Err("assets are only managed for a project".into());
    };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let dst = project_dir.join(".editor").join("deleted").join(stamp.to_string()).join(&rel);
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    std::fs::rename(&src, &dst).map_err(|e| format!("could not delete {rel}: {e}"))?;
    // An FBX's import settings go with it (put back together); its generated
    // GLB stays, so scenes still using it keep their model.
    let sidecar = crate::model_import::sidecar_of(&src);
    if sidecar.is_file()
        && let Err(e) = std::fs::rename(&sidecar, crate::model_import::sidecar_of(&dst))
    {
        warn!("{rel}'s import settings were not deleted with it: {e}");
    }
    let rig = rig_file_of(&src);
    if rig.is_file()
        && let Err(e) = std::fs::rename(&rig, rig_file_of(&dst))
    {
        warn!("{rel}'s rig settings were not deleted with it: {e}");
    }
    let remap = remap_file_of(&src);
    if remap.is_file()
        && let Err(e) = std::fs::rename(&remap, remap_file_of(&dst))
    {
        warn!("{rel}'s material remap was not deleted with it: {e}");
    }
    let meta = editor_runtime::texture_import::meta_path(&src);
    if meta.is_file()
        && let Err(e) = std::fs::rename(&meta, editor_runtime::texture_import::meta_path(&dst))
    {
        warn!("{rel}'s import settings (.meta) were not deleted with it: {e}");
    }
    let inspected = world.resource::<crate::ui::inspector::InspectedAsset>().0.clone();
    if inspected.is_some_and(|i| i == rel || i.starts_with(&format!("{rel}/"))) {
        world.resource_mut::<crate::ui::inspector::InspectedAsset>().0 = None;
    }
    Ok(dst)
}

/// A move's summary for the status bar and the API.
pub fn summary(from: &str, to: &str, m: &Moved) -> String {
    let mut s = format!("Moved {from} to {to}");
    if !m.rewritten.is_empty() {
        s.push_str(&format!("; updated {}", m.rewritten.join(", ")));
    }
    if m.objects > 0 {
        s.push_str(&format!("; {} object(s) in the open scene", m.objects));
    }
    if m.startup_scene {
        s.push_str("; the startup scene");
    }
    if !m.mentioned_in.is_empty() {
        s.push_str(&format!(". Code naming the old path (not changed): {}", m.mentioned_in.join(", ")));
    }
    s
}

// ---- API ---------------------------------------------------------------------

/// `models/wolf.fbx` -> `models/wolf.fbx.rig.ron` beside it (see `editor_runtime::retarget`).
fn rig_file_of(model: &Path) -> PathBuf {
    let mut s = model.as_os_str().to_owned();
    s.push(editor_runtime::retarget::RIG_SUFFIX);
    PathBuf::from(s)
}

/// `models/wolf.fbx` -> `models/wolf.fbx.materials.ron` beside it (see `editor_runtime::model_materials`).
fn remap_file_of(model: &Path) -> PathBuf {
    let mut s = model.as_os_str().to_owned();
    s.push(editor_runtime::model_materials::REMAP_SUFFIX);
    PathBuf::from(s)
}

fn param<'a>(params: &'a Option<Value>, key: &str) -> Result<&'a str, String> {
    params.as_ref().and_then(|p| p.get(key)).and_then(Value::as_str).ok_or_else(|| format!("missing '{key}'"))
}

pub fn m_move_asset(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let (from, to) = (param(&params, "from")?, param(&params, "to")?);
    let m = move_asset(world, from, to)?;
    crate::state::set_status(world, summary(from, to, &m));
    Ok(json!({
        "from": clean(from)?, "to": clean(to)?,
        "rewritten": m.rewritten, "objects": m.objects,
        "startup_scene": m.startup_scene, "mentioned_in_code": m.mentioned_in,
    }))
}

pub fn m_delete_asset(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = param(&params, "path")?;
    let used = uses(world, rel)?;
    let dst = delete_asset(world, rel)?;
    crate::state::set_status(world, format!("Deleted {rel} (kept in {})", dst.display()));
    Ok(json!({ "moved_to": dst.display().to_string(), "was_used_by": used.data, "named_in_code": used.code }))
}

pub fn m_asset_uses(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let used = uses(world, param(&params, "path")?)?;
    Ok(json!({ "used_by": used.data, "named_in_code": used.code }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_assets() {
        assert_eq!(clean(" scripts\\a.rhai ").unwrap(), "scripts/a.rhai");
        assert_eq!(clean("/scripts/").unwrap(), "scripts");
        for bad in ["../x", "a/../b", "C:/x", "", "a//b"] {
            assert!(clean(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn folders_match_by_prefix_files_by_whole_path() {
        let text = r#"path: "scripts/a.rhai", other: "scripts/ab.rhai", tex: "textures/x/y.png""#;
        assert!(text.contains(&needle("scripts/a.rhai", false)));
        assert_eq!(text.matches(&needle("scripts/a.rhai", false)).count(), 1);
        assert!(text.contains(&needle("textures/x", true)));
        assert!(!text.contains(&needle("textures/xy", true)));
    }

    /// A controller with clips of the wolf in a state, a nested blend tree and a layer, and a mask.
    const CONTROLLER: &str = r#"(
    parameters: [(name: "Speed", default: Float(0.0))],
    states: [
        (name: "Idle", clip: "models/wolf.fbx#Rig|idle"),
        (name: "Move", blend_tree: Some((parameter: "Speed", children: [
            (motion: Clip("models/wolf.fbx#Rig|walk")),
            (motion: Tree((parameter: "Speed", children: [(motion: Clip("models/wolf.fbx#Rig|run")), (motion: Clip("models/wolf.fbx2#Rig|run"))]))),
        ]))),
    ],
    default_state: "Idle",
    layers: [(name: "Head", mask: "masks/head.mask.ron", states: [(name: "Howl", clip: "models/wolf.fbx#Rig|howl")], default_state: "Howl")],
)"#;

    #[test]
    fn a_moved_model_rewrites_clip_references_everywhere() {
        let out = rewrite_refs(CONTROLLER, "models/wolf.fbx", "animals/wolf.fbx", false).expect("it names the wolf");
        assert_eq!(out.matches("\"animals/wolf.fbx#").count(), 4, "{out}");
        assert!(!out.contains("\"models/wolf.fbx#"), "{out}");
        assert!(out.contains("\"models/wolf.fbx2#Rig|run\""), "another model with a longer name stays: {out}");
        // It still parses, and the nested tree's leaf moved.
        let c = editor_runtime::animator::AnimatorController::from_ron(&out).unwrap();
        assert_eq!(c.all_clips()[2], "animals/wolf.fbx#Rig|run");
        assert_eq!(c.layers[0].states[0].clip, "animals/wolf.fbx#Rig|howl");
        // Nothing to do: None.
        assert_eq!(rewrite_refs(CONTROLLER, "models/fox.glb", "x/fox.glb", false), None);
        // A moved mask: the layer follows.
        let out = rewrite_refs(CONTROLLER, "masks/head.mask.ron", "masks/upper.mask.ron", false).unwrap();
        assert!(out.contains("mask: \"masks/upper.mask.ron\""), "{out}");
        // A moved folder takes everything in it, clips and masks.
        let out = rewrite_refs(CONTROLLER, "models", "art/models", true).unwrap();
        assert_eq!(out.matches("\"art/models/").count(), 5, "{out}");
        assert!(out.contains("\"masks/head.mask.ron\""));
    }

    #[test]
    fn scene_components_and_escaped_values_follow() {
        // A scene: a ModelAnimation's clip, an Animator's controller, a model,
        // and a prefab override whose value is RON inside a string.
        let scene = r#"(
    "gameplay::animation::ModelAnimation": (clip: "models/wolf.fbx#Rig|run", speed: 1.0),
    "gameplay::animator::Animator": (controller: "animators/wolf.animator.ron"),
    "editor_runtime::GltfModel": (path: "models/wolf.fbx"),
    entries: [(object: "Wolf", component: "ModelAnimation", value: "(clip: \"models/wolf.fbx#Rig|idle\")"), (value: "(path: \"models/wolf.fbx\")")],
)"#;
        let out = rewrite_refs(scene, "models/wolf.fbx", "models/Wolf/wolf.fbx", false).unwrap();
        assert!(out.contains("(clip: \"models/Wolf/wolf.fbx#Rig|run\""), "{out}");
        assert!(out.contains("(path: \"models/Wolf/wolf.fbx\")"), "{out}");
        assert!(out.contains("\\\"models/Wolf/wolf.fbx#Rig|idle\\\""), "escaped clip: {out}");
        assert!(out.contains("(path: \\\"models/Wolf/wolf.fbx\\\")"), "escaped path: {out}");
        let out = rewrite_refs(scene, "animators/wolf.animator.ron", "animators/Wolf.animator.ron", false).unwrap();
        assert!(out.contains("(controller: \"animators/Wolf.animator.ron\")"));
        // Field values in the open scene.
        assert_eq!(renamed_value("models/wolf.fbx#Rig|run", "models/wolf.fbx", "w.fbx", false).as_deref(), Some("w.fbx#Rig|run"));
        assert_eq!(renamed_value("models/wolf.fbx", "models/wolf.fbx", "w.fbx", false).as_deref(), Some("w.fbx"));
        assert_eq!(renamed_value("models/wolf.fbx2#run", "models/wolf.fbx", "w.fbx", false), None);
        assert_eq!(renamed_value("models/a/b.glb#Walk", "models", "art", true).as_deref(), Some("art/a/b.glb#Walk"));
        assert_eq!(renamed_value("modelsx/b.glb", "models", "art", true), None);
        // Every file kind that stores paths is searched.
        for name in ["a.scn.ron", "m.material.ron", "c.animator.ron", "h.mask.ron", "wolf.fbx.materials.ron", "wolf.fbx.rig.ron", "w.asset.ron"] {
            assert!(is_data_file(name), "{name}");
        }
        assert!(!is_data_file("a.rhai") && !is_data_file("project.ron"));
    }

    /// Moving a folder on disk: every data file under assets/ naming a file
    /// in it is rewritten (the same loop `move_asset` runs, without a world).
    #[test]
    fn a_folder_move_rewrites_the_files_that_name_it() {
        let root = std::env::temp_dir().join(format!("asset_ops_move_{}", std::process::id()));
        let _ = std::fs::create_dir_all(root.join("models"));
        let _ = std::fs::create_dir_all(root.join("animators"));
        std::fs::write(root.join("models/wolf.glb"), b"glTF").unwrap();
        std::fs::write(root.join("animators/wolf.animator.ron"), CONTROLLER.replace("wolf.fbx", "wolf.glb")).unwrap();
        std::fs::write(root.join("animators/notes.rhai"), "// models/wolf.glb").unwrap();
        std::fs::rename(root.join("models"), root.join("art")).unwrap();
        let mut rewritten = Vec::new();
        for (path, rel) in walk(&root) {
            if !is_data_file(&rel) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            if let Some(new) = rewrite_refs(&text, "models", "art", true) {
                std::fs::write(&path, new).unwrap();
                rewritten.push(rel);
            }
        }
        assert_eq!(rewritten, vec!["animators/wolf.animator.ron".to_string()]);
        let c = editor_runtime::animator::AnimatorController::from_ron(&std::fs::read_to_string(root.join("animators/wolf.animator.ron")).unwrap()).unwrap();
        assert!(c.all_clips().iter().all(|clip| clip.starts_with("art/")), "{:?}", c.all_clips());
        assert_eq!(std::fs::read_to_string(root.join("animators/notes.rhai")).unwrap(), "// models/wolf.glb", "code is not rewritten");
        let _ = std::fs::remove_file(root.join("art/wolf.glb"));
        let _ = std::fs::remove_file(root.join("animators/wolf.animator.ron"));
        let _ = std::fs::remove_file(root.join("animators/notes.rhai"));
        let _ = std::fs::remove_dir(root.join("art"));
        let _ = std::fs::remove_dir(root.join("animators"));
        let _ = std::fs::remove_dir(&root);
    }
}
