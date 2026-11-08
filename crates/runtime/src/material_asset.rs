//! Shared material assets (`*.material.ron`), like Unity's `.mat` files.
//!
//! A material file holds the fields of [`MaterialSpec`] as RON (missing fields
//! take their defaults). Objects point at a file with a [`SharedMaterial`]
//! component. Every object using the same file shares one `StandardMaterial`,
//! so editing the file (on disk, or the asset in memory as the editor's
//! Inspector does) changes all of them at once.
//!
//! An object has either its own [`MaterialSpec`] or a [`SharedMaterial`]; when
//! both are present the shared one wins.

use std::collections::HashMap;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;

use crate::components::{MaterialSpec, MeshPrimitive, UsesCustomMaterial};
use crate::sync::material_from_spec;

/// File extension of material assets (without the leading dot).
pub const MATERIAL_EXTENSION: &str = "material.ron";

pub fn is_material_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".material.ron")
}

/// A material file, loaded.
#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct MaterialAsset {
    pub spec: MaterialSpec,
}

/// Use a material file (shared with every other object that uses it) instead
/// of a per-object [`MaterialSpec`].
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct SharedMaterial {
    /// Asset path of a material file, e.g. "materials/gold.material.ron".
    #[reflect(@crate::AssetField::Material)]
    pub path: String,
}

/// RON text of a material file.
pub fn material_to_ron(spec: &MaterialSpec) -> String {
    let config = ron::ser::PrettyConfig::default().struct_names(false);
    ron::ser::to_string_pretty(spec, config).unwrap_or_default()
}

pub fn material_from_ron(text: &str) -> Result<MaterialSpec, String> {
    ron::from_str::<MaterialSpec>(text).map_err(|e| e.to_string())
}

/// The text to save for `new` when the file currently holds `old`: only the
/// values that changed are replaced (a field the file did not list is added),
/// so comments, field order and formatting stay as the user wrote them. Falls
/// back to a full rewrite when the old text cannot be patched safely (the
/// result is always checked to read back as `new`).
pub fn update_material_text(old: &str, new: &MaterialSpec) -> String {
    patch_material_text(old, new)
        .filter(|patched| material_from_ron(patched).as_ref() == Ok(new))
        .unwrap_or_else(|| material_to_ron(new))
}

fn patch_material_text(old: &str, new: &MaterialSpec) -> Option<String> {
    let old_spec = material_from_ron(old).ok()?;
    let old_values = ron_fields(&ron::to_string(&old_spec).ok()?)?.0;
    let new_text = ron::to_string(new).ok()?;
    let (new_values, _) = ron_fields(&new_text)?;
    let (in_file, close) = ron_fields(old)?;
    let value_of = |fields: &[(String, std::ops::Range<usize>)], text: &str, name: &str| {
        fields.iter().find(|(n, _)| n == name).map(|(_, r)| text[r.clone()].to_string())
    };
    let old_compact = ron::to_string(&old_spec).ok()?;
    // (range in `old` to replace, replacement), applied back to front.
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut added: Vec<String> = Vec::new();
    for (name, range) in &new_values {
        let value = &new_text[range.clone()];
        if value_of(&old_values, &old_compact, name).as_deref() == Some(value) {
            continue;
        }
        let value = spaced(value);
        match in_file.iter().find(|(n, _)| n == name) {
            Some((_, r)) => edits.push((r.clone(), value)),
            None => added.push(format!("{name}: {value},")),
        }
    }
    if !added.is_empty() {
        let (last_name, last) = in_file.last().cloned().unwrap_or_default();
        // The last field needs a comma before new ones follow it.
        if !last_name.is_empty() && !old[last.end..].trim_start().starts_with(',') {
            edits.push((last.end..last.end, ",".into()));
        }
        // Indented like the fields already there.
        let indent = in_file
            .first()
            .and_then(|(n, r)| {
                let field_start = old[..r.start].rfind(n.as_str())?;
                let line_start = old[..field_start].rfind('\n').map_or(0, |i| i + 1);
                Some(old[line_start..field_start].to_string())
            })
            .filter(|s| s.chars().all(char::is_whitespace))
            .unwrap_or_else(|| "    ".into());
        let line_start = old[..close].rfind('\n').map_or(0, |i| i + 1);
        if old[line_start..close].chars().all(char::is_whitespace) && line_start > 0 {
            // `)` on its own line: a line per new field above it.
            let lines: String = added.iter().map(|l| format!("{indent}{l}\n")).collect();
            edits.push((line_start..line_start, lines));
        } else {
            let inline: String = added.iter().map(|l| format!(" {l}")).collect();
            edits.push((close..close, inline));
        }
    }
    let mut out = old.to_string();
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    for (range, text) in edits {
        out.replace_range(range, &text);
    }
    Some(out)
}

/// `a:1,b:(x:2)` -> `a: 1, b: (x: 2)` (outside strings).
fn spaced(compact: &str) -> String {
    let mut out = String::with_capacity(compact.len() + 16);
    let mut in_str = false;
    let mut escaped = false;
    for c in compact.chars() {
        out.push(c);
        if in_str {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_str = false,
                _ => {}
            }
        } else if c == '"' {
            in_str = true;
        } else if c == ',' || c == ':' {
            out.push(' ');
        }
    }
    out
}

/// The top-level fields of a RON struct `(name: value, ...)`: each field's
/// name and the byte range of its value, plus the index of the closing paren.
/// Skips comments and strings. `None` if the text is not a plain struct.
fn ron_fields(text: &str) -> Option<(Vec<(String, std::ops::Range<usize>)>, usize)> {
    let b = text.as_bytes();
    let mut i = 0;
    let skip = |mut i: usize| -> usize {
        loop {
            while i < b.len() && (b[i] as char).is_whitespace() {
                i += 1;
            }
            if b[i..].starts_with(b"//") {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            } else if b[i..].starts_with(b"/*") {
                i = text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
            } else {
                return i;
            }
        }
    };
    i = skip(i);
    // An optional struct name before the paren.
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
        i += 1;
    }
    i = skip(i);
    if b.get(i) != Some(&b'(') {
        return None;
    }
    i += 1;
    let mut fields = Vec::new();
    loop {
        i = skip(i);
        match b.get(i)? {
            b')' => return Some((fields, i)),
            c if c.is_ascii_alphabetic() || *c == b'_' => {}
            _ => return None,
        }
        let name_start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        let name = text[name_start..i].to_string();
        i = skip(i);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip(i + 1);
        let start = i;
        let mut depth = 0i32;
        // End of the value's last byte that is not a space or a comment.
        let mut last = start;
        while i < b.len() {
            match b[i] {
                b'"' => {
                    i += 1;
                    while i < b.len() && b[i] != b'"' {
                        if b[i] == b'\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                    last = i + 1;
                }
                b'/' if matches!(b.get(i + 1), Some(b'/') | Some(b'*')) => {
                    i = skip(i);
                    continue;
                }
                b'(' | b'[' | b'{' => {
                    depth += 1;
                    last = i + 1;
                }
                b')' | b']' | b'}' if depth > 0 => {
                    depth -= 1;
                    last = i + 1;
                }
                b',' | b')' if depth == 0 => break,
                c if !(c as char).is_whitespace() => last = i + 1,
                _ => {}
            }
            i += 1;
        }
        if i >= b.len() || last == start {
            return None;
        }
        fields.push((name, start..last));
        if b.get(i) == Some(&b',') {
            i += 1;
        }
    }
}

#[derive(Default, TypePath)]
pub struct MaterialAssetLoader;

impl AssetLoader for MaterialAssetLoader {
    type Asset = MaterialAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        load_context: &mut LoadContext<'_>,
    ) -> Result<MaterialAsset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let spec = material_from_ron(text)
            .map_err(|e| std::io::Error::other(format!("{}: {e}", load_context.path())))?;
        Ok(MaterialAsset { spec })
    }

    fn extensions(&self) -> &[&str] {
        &[MATERIAL_EXTENSION]
    }
}

struct SharedEntry {
    asset: Handle<MaterialAsset>,
    material: Handle<StandardMaterial>,
}

/// One `StandardMaterial` per material file.
#[derive(Resource, Default)]
pub struct SharedMaterialCache {
    by_path: HashMap<String, SharedEntry>,
}

impl SharedMaterialCache {
    /// The one `StandardMaterial` of the material file at `path` (made on
    /// first use, kept up to date by [`sync_shared_materials`] when the file
    /// changes). [`SharedMaterial`] objects and models whose material slots
    /// are remapped to files (`model_materials`) use it.
    pub fn material_for(
        &mut self,
        path: &str,
        asset_server: &AssetServer,
        standard: &mut Assets<StandardMaterial>,
        files: &Assets<MaterialAsset>,
    ) -> Handle<StandardMaterial> {
        let path = path.trim().replace('\\', "/");
        let entry = self.by_path.entry(path.clone()).or_insert_with(|| {
            let asset: Handle<MaterialAsset> = asset_server.load(path);
            let initial = files.get(&asset).map(|f| material_from_spec(&f.spec, asset_server)).unwrap_or_default();
            SharedEntry { asset, material: standard.add(initial) }
        });
        entry.material.clone()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn sync_shared_materials(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut cache: ResMut<SharedMaterialCache>,
    mut standard: ResMut<Assets<StandardMaterial>>,
    files: Res<Assets<MaterialAsset>>,
    mut events: MessageReader<AssetEvent<MaterialAsset>>,
    changed: Query<(Entity, &SharedMaterial), (Changed<SharedMaterial>, Without<UsesCustomMaterial>)>,
    mut removed: RemovedComponents<SharedMaterial>,
    still_has: Query<(), With<SharedMaterial>>,
    own: Query<&MaterialSpec>,
    primitives: Query<(), With<MeshPrimitive>>,
) {
    for (entity, shared) in &changed {
        let path = shared.path.trim().replace('\\', "/");
        if path.is_empty() {
            commands.entity(entity).remove::<MeshMaterial3d<StandardMaterial>>();
            continue;
        }
        let material = cache.material_for(&path, &asset_server, &mut standard, &files);
        commands.entity(entity).insert(MeshMaterial3d(material));
    }
    // A file loaded or changed (on disk, or edited in memory): update its material.
    for event in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id }) = event
        else {
            continue;
        };
        let Some(file) = files.get(*id) else { continue };
        for entry in cache.by_path.values().filter(|e| e.asset.id() == *id) {
            if let Some(mut material) = standard.get_mut(&entry.material) {
                *material = material_from_spec(&file.spec, &asset_server);
            }
        }
    }
    // Back to the object's own material (or a default one for primitives).
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        let Ok(mut ec) = commands.get_entity(entity) else { continue };
        ec.remove::<MeshMaterial3d<StandardMaterial>>();
        if let Ok(spec) = own.get(entity) {
            ec.insert(spec.clone());
        } else if primitives.contains(entity) {
            ec.insert(MaterialSpec::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_files_round_trip() {
        let spec = MaterialSpec {
            base_color: Color::srgb(1.0, 0.8, 0.2),
            metallic: 1.0,
            roughness: 0.25,
            emissive_strength: 2.0,
            texture: "textures/gold.png".into(),
            ..default()
        };
        let text = material_to_ron(&spec);
        assert_eq!(material_from_ron(&text).unwrap(), spec);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let spec = material_from_ron("(metallic: 1.0, base_color: Srgba((red: 1.0, green: 0.0, blue: 0.0, alpha: 1.0)))").unwrap();
        assert_eq!(spec.metallic, 1.0);
        assert_eq!(spec.base_color, Color::srgb(1.0, 0.0, 0.0));
        assert_eq!(spec.roughness, MaterialSpec::default().roughness);
        assert!(material_from_ron("(metallic: \"shiny\")").is_err());
    }

    #[test]
    fn saving_keeps_comments_and_unlisted_fields() {
        let old = "// A shared material.\n// Keep this comment.\n(\n    base_color: Srgba((red: 1.0, green: 0.78, blue: 0.34, alpha: 1.0)),\n    metallic: 1.0, // shiny\n    roughness: 0.25\n)\n";
        let mut spec = material_from_ron(old).unwrap();
        spec.metallic = 0.2;
        let text = update_material_text(old, &spec);
        assert!(text.contains("// Keep this comment.") && text.contains("// shiny"), "{text}");
        assert!(text.contains("metallic: 0.2, // shiny"), "only the value changed: {text}");
        assert!(!text.contains("emissive"), "unchanged defaults are not added: {text}");
        assert_eq!(material_from_ron(&text).unwrap(), spec);
        // A field the file did not list is added before the paren.
        spec.unlit = true;
        spec.base_color = Color::srgb(0.0, 0.5, 1.0);
        let text = update_material_text(&text, &spec);
        assert!(text.contains("roughness: 0.25,\n    unlit: true,\n)"), "{text}");
        assert!(text.contains("base_color: Srgba((red: 0.0, green: 0.5, blue: 1.0, alpha: 1.0))"), "{text}");
        assert_eq!(material_from_ron(&text).unwrap(), spec);
        // Unpatchable text: full rewrite, still correct.
        assert_eq!(material_from_ron(&update_material_text("garbage", &spec)).unwrap(), spec);
        // Nothing changed: the text stays byte for byte.
        assert_eq!(update_material_text(old, &material_from_ron(old).unwrap()), old);
    }

    #[test]
    fn material_file_names() {
        assert!(is_material_file("materials/Gold.Material.ron"));
        assert!(!is_material_file("scenes/main.scn.ron"));
    }
}
