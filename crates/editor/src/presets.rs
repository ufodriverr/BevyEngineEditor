//! Presets (Unity's Presets): a component's values saved as an asset
//! (`*.preset.ron`) and applied to other objects, e.g. a button's look, a
//! light's setup, a rigid body's tuning. Applying copies the values into the
//! component (the scene saves them; nothing links back to the file), on every
//! selected object at once, as one undo step.
//!
//! The file is Bevy's untyped reflect RON, `{ "type::path": (values) }`, so it
//! names its component. [`PresetIndex`] knows which presets fit which
//! component; it is rebuilt when files change (the project's file watch) or a
//! preset is saved, not on a timer.

use std::any::TypeId;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::asset::{EphemeralHandleBehavior, HandleDeserializeProcessor, HandleSerializeProcessor};
use bevy::prelude::*;
use bevy::reflect::serde::{ReflectDeserializer, ReflectSerializer};
use serde::de::DeserializeSeed;

pub const PRESET_EXTENSION: &str = "preset.ron";

pub fn is_preset_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".preset.ron")
}

/// Which preset files fit which component type.
#[derive(Resource, Default)]
pub struct PresetIndex {
    /// Rebuild before the next read (files changed, or one was saved).
    stale: bool,
    built: bool,
    by_type: HashMap<TypeId, Vec<String>>,
}

/// The project's files changed: presets may have come, gone or changed type.
pub fn files_changed(world: &mut World, changed: &[PathBuf]) {
    if changed.iter().any(|p| is_preset_file(&p.to_string_lossy())) {
        world.get_resource_or_init::<PresetIndex>().stale = true;
    }
}

/// The type path a preset file names (its map's one key), without loading
/// the values (they may hold asset handles).
fn preset_type_path(text: &str) -> Option<String> {
    let body: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
    let body = body.join("\n");
    let rest = body.trim_start().strip_prefix('{')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            walk(&path, out);
        } else if is_preset_file(&name) {
            out.push(path);
        }
    }
}

/// The presets (relative to assets/) for component `t`, sorted.
pub fn presets_for(world: &mut World, t: TypeId) -> Vec<String> {
    let rebuild = world.get_resource::<PresetIndex>().is_none_or(|i| i.stale || !i.built);
    if rebuild {
        let mut by_type: HashMap<TypeId, Vec<String>> = HashMap::new();
        if let Some(assets) = world.resource::<crate::state::EditorState>().mode.assets_dir() {
            let mut files = Vec::new();
            walk(&assets, &mut files);
            let registry = world.resource::<AppTypeRegistry>().clone();
            let registry = registry.read();
            for f in files {
                let Some(path) = std::fs::read_to_string(&f).ok().and_then(|t| preset_type_path(&t)) else { continue };
                let Some(reg) = registry.get_with_type_path(&path) else { continue };
                let rel = f.strip_prefix(&assets).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                by_type.entry(reg.type_id()).or_default().push(rel);
            }
        }
        for list in by_type.values_mut() {
            list.sort();
        }
        *world.get_resource_or_init::<PresetIndex>() = PresetIndex { stale: false, built: true, by_type };
    }
    world.resource::<PresetIndex>().by_type.get(&t).cloned().unwrap_or_default()
}

/// A preset's text: component `t` of `e` as untyped reflect RON.
pub fn preset_text(world: &World, e: Entity, t: TypeId) -> Result<String, String> {
    let value = crate::multi_edit::clone_component(world, e, t).ok_or("this component can't be read through reflection")?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let short = registry.get(t).map_or("component", |r| r.type_info().type_path_table().short_path());
    let processor = HandleSerializeProcessor { ephemeral_handle_behavior: EphemeralHandleBehavior::Silent };
    let ser = ReflectSerializer::with_processor(value.as_partial_reflect(), &registry, &processor);
    let body = ron::ser::to_string_pretty(&ser, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())?;
    Ok(format!("// A preset of {short} (Unity's Preset): apply it from the component's menu ▸ Presets, by\n// dropping the file on an object, or with editor.apply_preset.\n{body}\n"))
}

/// A preset file's component type and values (asset paths in it are loaded).
pub fn read_preset(world: &World, text: &str) -> Result<(TypeId, Box<dyn PartialReflect>), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut server = world.resource::<AssetServer>().clone();
    let mut processor = HandleDeserializeProcessor { load_from_path: &mut server };
    let mut de = ron::Deserializer::from_str(text).map_err(|e| e.to_string())?;
    let value = ReflectDeserializer::with_processor(&registry, &mut processor).deserialize(&mut de).map_err(|e| e.to_string())?;
    let t = value.get_represented_type_info().map(|i| i.type_id()).ok_or("the preset names no known component")?;
    Ok((t, value))
}

/// Save component `t` of `e` as a preset at `rel` (default
/// `presets/<Component>.preset.ron`, numbered when taken). Returns the path.
pub fn save_preset(world: &mut World, e: Entity, t: TypeId, rel: Option<&str>) -> Result<String, String> {
    let assets = crate::remote::require_project(world).map(|p| editor_runtime::project::assets_dir(&p))?;
    let text = preset_text(world, e, t)?;
    let file = match rel.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => {
            let r = r.replace('\\', "/");
            if r.split('/').any(|s| s == "..") || Path::new(&r).is_absolute() || r.contains(':') {
                return Err(format!("'{r}' must be a path inside the assets folder, e.g. presets/Button.preset.ron"));
            }
            let r = if is_preset_file(&r) { r } else { format!("{}.{PRESET_EXTENSION}", r.trim_end_matches(".ron")) };
            assets.join(r)
        }
        None => {
            let short = {
                let registry = world.resource::<AppTypeRegistry>().read();
                registry.get(t).map_or("Component".to_string(), |r| r.type_info().type_path_table().short_path().to_string())
            };
            let stem: String = short.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
            let dir = assets.join("presets");
            let mut file = dir.join(format!("{stem}.{PRESET_EXTENSION}"));
            let mut n = 1;
            while file.exists() {
                file = dir.join(format!("{stem} {n}.{PRESET_EXTENSION}"));
                n += 1;
            }
            file
        }
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    world.get_resource_or_init::<PresetIndex>().stale = true;
    Ok(file.strip_prefix(&assets).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default())
}

/// Apply the preset `rel` to every target that has its component (one undo
/// step). Returns how many changed and the component's short name.
pub fn apply_preset(world: &mut World, targets: &[Entity], rel: &str) -> Result<(usize, String), String> {
    let assets = crate::remote::require_project(world).map(|p| editor_runtime::project::assets_dir(&p))?;
    let text = std::fs::read_to_string(assets.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
    let (t, value) = read_preset(world, &text).map_err(|e| format!("{rel}: {e}"))?;
    let short = {
        let registry = world.resource::<AppTypeRegistry>().read();
        registry.get(t).map_or("component".to_string(), |r| r.type_info().type_path_table().short_path().to_string())
    };
    let fits: Vec<Entity> = targets.iter().copied().filter(|e| world.get_entity(*e).is_ok_and(|er| er.contains_type_id(t))).collect();
    if fits.is_empty() {
        return Err(format!("{rel} is a {short} preset: the object has no {short}"));
    }
    let n = crate::multi_edit::paste_values(world, &fits, t, value.as_partial_reflect());
    if n > 0 {
        crate::history::commit(world, &format!("Apply Preset {short}"));
    }
    Ok((n, short))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_type_is_the_maps_key() {
        let text = "// comment\n{\n    \"editor_game_ui::UiButton\": (interactable: true),\n}\n";
        assert_eq!(preset_type_path(text).as_deref(), Some("editor_game_ui::UiButton"));
        assert!(is_preset_file("presets/Big Button.PRESET.ron"));
        assert!(!is_preset_file("materials/a.material.ron"));
    }
}
