//! Rename, move and delete files and folders under assets/, like Unity's
//! Project window, keeping what refers to them working.
//!
//! Unity refers to assets by GUID; here a reference is a path relative to
//! assets/, so a move rewrites it everywhere it is stored: scene and prefab
//! files (`.scn.ron`), materials (`.material.ron`), project.ron's startup
//! scene, and the open scene's objects (their marked fields, see
//! `editor_runtime::asset_field`). The open scene's own file is rewritten
//! only when it has no unsaved edits (else saving writes the new paths).
//! Scripts that name the old path in their code are listed, not rewritten.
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

fn is_data_file(name: &str) -> bool {
    name.ends_with(".scn.ron") || name.ends_with(".material.ron")
}

fn is_code_file(name: &str) -> bool {
    [".rhai", ".wgsl", ".rs"].iter().any(|e| name.ends_with(e))
}

/// Every file under `dir` (not hidden ones), relative to `root`.
fn walk(root: &Path) -> Vec<(PathBuf, String)> {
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
    let quoted = needle(&rel, is_dir);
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
            let names_it = |t: String| t.contains(&quoted) || generated.as_ref().is_some_and(|g| t.contains(g.as_str()));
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
            let names: Vec<&'static str> = AssetField::fields_of(r.type_info()).into_iter().map(|(_, n, _)| n).collect();
            if names.is_empty() {
                return None;
            }
            Some((r.data::<ReflectComponent>()?.clone(), names))
        })
        .collect();
    let renamed = |text: &str| -> Option<String> {
        if text == from && !is_dir {
            Some(to.to_string())
        } else if is_dir && text.starts_with(&format!("{from}/")) {
            Some(format!("{to}{}", &text[from.len()..]))
        } else {
            None
        }
    };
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
/// what refers to it.
pub fn move_asset(world: &mut World, from: &str, to: &str) -> Result<Moved, String> {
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
    // The open scene's objects (not an undo step: the files moved too).
    moved.objects = update_open_scene(world, &from, &to, is_dir);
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
    // Data files: the quoted old path becomes the new one.
    let (old_quoted, new_quoted) = (needle(&from, is_dir), needle(&to, is_dir));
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
        if !text.contains(&old_quoted) {
            continue;
        }
        std::fs::write(&path, text.replace(&old_quoted, &new_quoted)).map_err(|e| format!("could not update {file_rel}: {e}"))?;
        if open_now.as_deref() == Some(file_rel.as_str()) {
            crate::scene_watch::note_written(world, &path);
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
}
