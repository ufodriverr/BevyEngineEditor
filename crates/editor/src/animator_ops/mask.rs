//! Avatar Mask files (`*.mask.ron`, Unity's Avatar Mask) in the editor:
//! create them, read a model's bone tree for the Inspector's tick list,
//! and save each edit as one undo step (the loaded asset takes it at once,
//! so a running Animator rebuilds its layers).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use editor_runtime::animator::mask::{MASK_EXTENSION, normalize_path};
use editor_runtime::animator::{AvatarMask, AvatarMaskAsset, is_mask_file};

use crate::state::set_status;

fn normalize(rel: &str) -> String {
    rel.trim().replace('\\', "/")
}

/// One node of a model's hierarchy, for the mask's tree.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneRow {
    /// Names from the top node down, joined by `/` (what masks store).
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub has_children: bool,
}

/// The nodes of a glTF document's scene (its default scene, else the
/// first), depth first, named as Bevy names them (an unnamed node is
/// `GltfNode<index>`).
pub fn gltf_bone_tree(json: &[u8]) -> Vec<BoneRow> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(json) else { return Vec::new() };
    let nodes = v.get("nodes").and_then(|n| n.as_array()).cloned().unwrap_or_default();
    let scene = v.get("scene").and_then(|s| s.as_u64()).unwrap_or(0) as usize;
    let roots: Vec<usize> = v
        .get("scenes")
        .and_then(|s| s.as_array())
        .and_then(|s| s.get(scene).or_else(|| s.first()))
        .and_then(|s| s.get("nodes"))
        .and_then(|n| n.as_array())
        .map(|a| a.iter().filter_map(|i| i.as_u64().map(|i| i as usize)).collect())
        .unwrap_or_default();
    let name = |i: usize| {
        nodes.get(i).and_then(|n| n.get("name")).and_then(|n| n.as_str()).map(str::to_string).unwrap_or_else(|| format!("GltfNode{i}"))
    };
    let children = |i: usize| -> Vec<usize> {
        nodes
            .get(i)
            .and_then(|n| n.get("children"))
            .and_then(|c| c.as_array())
            .map(|a| a.iter().filter_map(|c| c.as_u64().map(|c| c as usize)).collect())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    // (index, parent path, depth), depth first in file order.
    let mut stack: Vec<(usize, String, usize)> = roots.into_iter().rev().map(|r| (r, String::new(), 0)).collect();
    let mut seen = vec![false; nodes.len()];
    while let Some((i, parent, depth)) = stack.pop() {
        if i >= nodes.len() || seen[i] {
            continue;
        }
        seen[i] = true;
        let n = name(i);
        let path = if parent.is_empty() { n.clone() } else { format!("{parent}/{n}") };
        let kids = children(i);
        out.push(BoneRow { path: path.clone(), name: n, depth, has_children: !kids.is_empty() });
        for c in kids.into_iter().rev() {
            stack.push((c, path.clone(), depth + 1));
        }
    }
    out
}

/// The bone tree of the model file `rel` (an FBX through its imported GLB).
pub fn model_bones(world: &World, rel: &str) -> Result<Vec<BoneRow>, String> {
    let root = world.resource::<crate::state::EditorState>().mode.assets_dir().ok_or("no project is open")?;
    let rel = normalize(rel);
    let file = if crate::model_import::is_fbx(&rel) {
        crate::model_import::generated_for(&root, &rel).ok_or_else(|| format!("{rel} is not imported yet"))?
    } else {
        rel.clone()
    };
    let json = super::gltf_json(&root.join(&file)).ok_or_else(|| format!("can't read the model {rel}"))?;
    Ok(gltf_bone_tree(&json))
}

/// Handles that keep the inspected mask files loaded, and the bone trees
/// of the models they were shown with (read once, again after files changed).
#[derive(Resource, Default)]
pub struct MaskEdits {
    handles: HashMap<String, Handle<AvatarMaskAsset>>,
    bones: HashMap<String, Result<Vec<BoneRow>, String>>,
}

/// [`model_bones`], read once per model until files change.
pub fn cached_bones(world: &mut World, model: &str) -> Result<Vec<BoneRow>, String> {
    let model = normalize(model);
    if let Some(rows) = world.get_resource::<MaskEdits>().and_then(|m| m.bones.get(&model)) {
        return rows.clone();
    }
    let rows = model_bones(world, &model);
    world.get_resource_or_insert_with(MaskEdits::default).bones.insert(model, rows.clone());
    rows
}

/// Files under the project changed: model bone trees are read again.
pub fn files_changed(world: &mut World) {
    if let Some(mut m) = world.get_resource_mut::<MaskEdits>() {
        m.bones.clear();
    }
}

fn handle(world: &mut World, rel: &str) -> Handle<AvatarMaskAsset> {
    let rel = normalize(rel);
    if let Some(h) = world.get_resource::<MaskEdits>().and_then(|m| m.handles.get(&rel)) {
        return h.clone();
    }
    let h: Handle<AvatarMaskAsset> = world.resource::<AssetServer>().load(rel.clone());
    world.get_resource_or_insert_with(MaskEdits::default).handles.insert(rel, h.clone());
    h
}

/// The mask as the Inspector shows it (None while it loads or when it doesn't parse).
pub fn current(world: &mut World, rel: &str) -> Option<AvatarMask> {
    // What the editor wrote last (a reload that read the file before it may still land).
    if let Some(m) = crate::written_files::written::<AvatarMaskAsset>(world, &normalize(rel)) {
        return Some(m);
    }
    let h = handle(world, rel);
    world.resource::<Assets<AvatarMaskAsset>>().get(&h).map(|a| a.0.clone())
}

/// Why the file could not be loaded, if it failed.
pub fn load_error(world: &mut World, rel: &str) -> Option<String> {
    let h = handle(world, rel);
    match world.resource::<AssetServer>().get_load_state(&h) {
        Some(bevy::asset::LoadState::Failed(e)) => Some(e.to_string()),
        _ => None,
    }
}

/// Write `mask` to its file as one undo step (`label`) and show it in the
/// loaded asset at once (running Animators using it set up again).
pub fn save(world: &mut World, rel: &str, mask: AvatarMask, label: &str) -> Result<(), String> {
    let rel = normalize(rel);
    let root = crate::project_ops::assets_dir(world)?;
    let path = root.join(&rel);
    let before = std::fs::read_to_string(&path).ok();
    let after = mask.to_ron();
    std::fs::write(&path, &after).map_err(|e| format!("could not save {rel}: {e}"))?;
    let h = handle(world, &rel);
    crate::written_files::record(world, &rel, h.clone(), mask.clone());
    if let Some(mut asset) = world.resource_mut::<Assets<AvatarMaskAsset>>().get_mut(&h) {
        asset.0 = mask;
    }
    if let Some(before) = before.filter(|b| *b != after) {
        crate::history::push_file_step(world, label, &rel, before, after);
    }
    Ok(())
}

/// Undo / redo wrote a mask file with `text`: show it at once.
pub fn file_restored(world: &mut World, rel: &str, text: &str) {
    if !is_mask_file(rel) {
        return;
    }
    if let Ok(m) = AvatarMask::from_ron(text) {
        let h = handle(world, rel);
        crate::written_files::record(world, &normalize(rel), h.clone(), m.clone());
        if let Some(mut asset) = world.resource_mut::<Assets<AvatarMaskAsset>>().get_mut(&h) {
            asset.0 = m;
        }
    }
}

/// A file or folder moved: a moved mask loads again from its new path when
/// asked, and the bone trees are read again (a moved model's).
pub fn paths_moved(world: &mut World, from: &str, to: &str, is_dir: bool) {
    if let Some(mut m) = world.get_resource_mut::<MaskEdits>() {
        m.handles.retain(|rel, _| crate::asset_ops::renamed_value(rel, from, to, is_dir).is_none());
        m.bones.clear();
    }
}

/// Write a new mask `dir/<name>.mask.ron` (numbered if taken) for the model
/// `model` (may be empty: pick it in the Inspector), with nothing ticked.
pub fn new_mask_file(world: &mut World, dir: &Path, name: &str, model: &str) -> Option<PathBuf> {
    let stem: String = name
        .trim()
        .trim_end_matches(".ron")
        .trim_end_matches(".mask")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let stem = if stem.is_empty() { "new_mask".to_string() } else { stem };
    let mut path = dir.join(format!("{stem}.{MASK_EXTENSION}"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.{MASK_EXTENSION}"));
        n += 1;
    }
    let mask = AvatarMask { model: normalize(model), bones: Vec::new() };
    match std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, mask.to_ron())) {
        Ok(()) => {
            set_status(world, format!("Created {}", path.display()));
            Some(path)
        }
        Err(e) => {
            set_status(world, format!("Could not create the Avatar Mask: {e}"));
            None
        }
    }
}

/// The bone paths of `rows`, for [`AvatarMask::set_subtree`].
pub fn paths(rows: &[BoneRow]) -> Vec<String> {
    rows.iter().map(|r| normalize_path(&r.path)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_trees_come_from_the_gltf_scene() {
        let json = br#"{"scene":0,"scenes":[{"nodes":[0,3]}],"nodes":[
            {"name":"root","children":[1]},
            {"name":"Hips","children":[2,4]},
            {"name":"Spine"},
            {"name":"mesh"},
            {}
        ]}"#;
        let rows = gltf_bone_tree(json);
        let got: Vec<(&str, usize, bool)> = rows.iter().map(|r| (r.path.as_str(), r.depth, r.has_children)).collect();
        assert_eq!(
            got,
            vec![
                ("root", 0, true),
                ("root/Hips", 1, true),
                ("root/Hips/Spine", 2, false),
                ("root/Hips/GltfNode4", 2, false),
                ("mesh", 0, false),
            ]
        );
        assert!(gltf_bone_tree(b"nope").is_empty());
        // Ticking a subtree in the tree's paths.
        let mut m = AvatarMask::default();
        m.set_subtree("root/Hips", true, &paths(&rows));
        assert_eq!(m.bones, vec!["root/Hips", "root/Hips/Spine", "root/Hips/GltfNode4"]);
    }
}
