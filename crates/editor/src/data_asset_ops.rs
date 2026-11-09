//! Data asset files (`*.asset.ron`, see `editor_runtime::data_asset`):
//! creating them, writing a value, and the API (`editor.create_asset`,
//! `editor.data_asset`). Edits are written to the file at once (like physics
//! material files); they are not undo steps.

use std::any::TypeId;
use std::path::Path;

use bevy::prelude::*;
use bevy::reflect::ReflectFromReflect;
use editor_runtime::data_asset::{self, DataAsset, DataAssetHandles, DataAssetTypes};
use serde_json::{Value, json};

use crate::remote::{json_to_reflect_world, p, p_str, reflect_to_json, require_project};
use crate::state::set_status;

/// The registered data asset type `name` names (short name or full path):
/// (its id, its full path), or an error listing the types there are.
fn find_type(world: &World, name: &str) -> Result<(TypeId, String), String> {
    let types = world.get_resource::<DataAssetTypes>();
    if let Some(t) = types.and_then(|t| t.find(name)) {
        return Ok((t.type_id, t.type_path.clone()));
    }
    let names: Vec<String> = types.map(|t| t.entries.iter().map(|e| e.name.clone()).collect()).unwrap_or_default();
    Err(if names.is_empty() {
        format!("no data asset type '{name}': this editor has none (a game registers its types with app.register_data_asset::<T>())")
    } else {
        format!("no data asset type '{name}'; the types are: {}", names.join(", "))
    })
}

/// A value of `type_id`: `base` (reflect JSON; the type's default when None)
/// with `patch` merged in.
fn value_from_json(world: &World, type_id: TypeId, base: Option<Value>, patch: Option<&Value>) -> Result<Box<dyn Reflect>, String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let mut value = match base {
        Some(b) => b,
        None => {
            let r = registry.read();
            let d = r.get(type_id).and_then(|reg| reg.data::<ReflectDefault>()).ok_or("the type has no Default")?.default();
            reflect_to_json(d.as_partial_reflect(), &r)?
        }
    };
    let info = registry.read().get_type_info(type_id);
    if let Some(patch) = patch {
        editor_runtime::reflect_json::merge_typed(&mut value, patch, info);
    }
    let dynamic = json_to_reflect_world(world, type_id, &value).map_err(|e| match info {
        Some(i) => editor_runtime::reflect_json::explain(&e, i),
        None => e,
    })?;
    let r = registry.read();
    r.get(type_id)
        .and_then(|reg| reg.data::<ReflectFromReflect>())
        .and_then(|f| f.from_reflect(dynamic.as_partial_reflect()))
        .ok_or_else(|| "the value could not be made into the type (a field of the wrong kind?)".to_string())
}

/// Write `value` as the data asset file `abs` (folders made as needed).
fn save(world: &World, abs: &Path, value: &dyn PartialReflect) -> Result<(), String> {
    let text = {
        let registry = world.resource::<AppTypeRegistry>().read();
        data_asset::write_data(value, &registry)?
    };
    if let Some(dir) = abs.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(abs, text).map_err(|e| format!("{}: {e}", abs.display()))
}

/// A new data asset file `dir/<name>.asset.ron` holding the type's default
/// (with `value`, reflect JSON, merged in), numbered if the name is taken.
/// Returns its path relative to the assets folder.
pub fn create_file(world: &mut World, dir: &Path, type_name: &str, name: &str, value: Option<&Value>) -> Result<String, String> {
    let (type_id, _) = find_type(world, type_name)?;
    let value = value_from_json(world, type_id, None, value)?;
    let stem: String = name
        .trim()
        .trim_end_matches(".ron")
        .trim_end_matches(".asset")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' || c == ' ' { c } else { '_' })
        .collect();
    let stem = if stem.trim().is_empty() { "new_data".to_string() } else { stem.trim().to_string() };
    let ext = data_asset::DATA_ASSET_EXTENSION;
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.{ext}"));
        n += 1;
    }
    save(world, &path, value.as_partial_reflect())?;
    let rel = crate::project_ops::assets_relative(world, &path).ok_or("the folder is not inside the assets folder")?;
    set_status(world, format!("Created {rel}"));
    Ok(rel)
}

/// Save `value` into the data asset file `rel` (relative to assets/). The
/// loaded copy takes it at once, so the components pointing at the file get
/// it this frame (`DataAssetChanged`); the file's hot reload brings the same.
pub fn write_value(world: &mut World, rel: &str, value: Box<dyn Reflect>) -> Result<(), String> {
    let root = crate::project_ops::assets_dir(world)?;
    save(world, &root.join(rel), value.as_partial_reflect())?;
    let server = world.resource::<AssetServer>().clone();
    let handle = world.resource_mut::<DataAssetHandles>().load(&server, rel);
    if let Some(handle) = handle {
        let mut assets = world.resource_mut::<Assets<DataAsset>>();
        if let Some(mut asset) = assets.get_mut(&handle) {
            asset.value = value;
        }
    }
    Ok(())
}

/// The file `rel`: (its type, its value as reflect JSON, what reading it
/// dropped or defaulted).
fn read_json(world: &World, rel: &str) -> Result<(String, Value, Vec<String>), String> {
    let root = crate::project_ops::assets_dir(world)?;
    let text = std::fs::read_to_string(root.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let mut server = world.resource::<AssetServer>().clone();
    let read = data_asset::read_data(&text, &registry.read(), &mut server).map_err(|e| format!("{rel}: {e}"))?;
    let value = reflect_to_json(read.value.as_partial_reflect(), &registry.read())?;
    Ok((read.type_path, value, read.notes))
}

/// An API path: relative to assets/, forward slashes, ending in `.asset.ron`.
fn api_path(path: &str) -> Result<String, String> {
    let p = path.trim().replace('\\', "/");
    let p = p.strip_prefix("assets/").unwrap_or(&p).trim_matches('/').to_string();
    if p.is_empty() || p.split('/').any(|s| s == "..") {
        return Err("'path' must be a file inside assets/, e.g. 'data/weapons.asset.ron'".into());
    }
    if data_asset::is_data_asset_file(&p) {
        return Ok(p);
    }
    Ok(format!("{}.{}", p.trim_end_matches(".ron"), data_asset::DATA_ASSET_EXTENSION))
}

/// `editor.create_asset`: a new data asset file of a registered type.
pub fn m_create_asset(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let type_name = p_str(&params, "type").ok_or("missing 'type' (a data asset type; editor.data_asset without a path lists them)")?;
    let rel = api_path(&p_str(&params, "path").ok_or("missing 'path' (e.g. 'data/weapons.asset.ron')")?)?;
    let abs = crate::project_ops::assets_dir(world)?.join(&rel);
    if abs.exists() {
        return Err(format!("{rel} already exists; change it with editor.data_asset"));
    }
    let (type_id, type_path) = find_type(world, &type_name)?;
    let value = value_from_json(world, type_id, None, p(&params, "value"))?;
    save(world, &abs, value.as_partial_reflect())?;
    let json = reflect_to_json(value.as_partial_reflect(), &world.resource::<AppTypeRegistry>().read())?;
    set_status(world, format!("Created {rel}"));
    Ok(json!({ "path": rel, "type": type_path, "value": json }))
}

/// `editor.data_asset`: the registered types (no path), a file's value, or a
/// change to it (`value` merged in, like editor.set_component).
pub fn m_data_asset(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let Some(path) = p_str(&params, "path") else {
        let types = world.get_resource::<DataAssetTypes>().map(|t| t.entries.clone()).unwrap_or_default();
        let registry = world.resource::<AppTypeRegistry>().read();
        let list: Vec<Value> = types
            .iter()
            .map(|t| {
                let default = registry
                    .get(t.type_id)
                    .and_then(|r| r.data::<ReflectDefault>())
                    .and_then(|d| reflect_to_json(d.default().as_partial_reflect(), &registry).ok());
                json!({ "name": t.name, "type_path": t.type_path, "default": default })
            })
            .collect();
        return Ok(json!({ "types": list }));
    };
    let rel = api_path(&path)?;
    let (type_path, current, notes) = read_json(world, &rel)?;
    let Some(patch) = p(&params, "value").cloned() else {
        return Ok(json!({ "path": rel, "type": type_path, "value": current, "notes": notes }));
    };
    let type_id = world
        .resource::<AppTypeRegistry>()
        .read()
        .get_with_type_path(&type_path)
        .map(|r| r.type_id())
        .ok_or_else(|| format!("{type_path} is not registered"))?;
    let value = value_from_json(world, type_id, Some(current), Some(&patch))?;
    write_value(world, &rel, value)?;
    let (_, now, _) = read_json(world, &rel)?;
    set_status(world, format!("Saved {rel}"));
    Ok(json!({ "path": rel, "type": type_path, "value": now }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_paths_end_in_asset_ron() {
        assert_eq!(api_path("data/weapons").unwrap(), "data/weapons.asset.ron");
        assert_eq!(api_path("assets\\data\\w.asset.ron").unwrap(), "data/w.asset.ron");
        assert_eq!(api_path("w.ron").unwrap(), "w.asset.ron");
        assert!(api_path("../x").is_err() && api_path("").is_err());
    }
}
