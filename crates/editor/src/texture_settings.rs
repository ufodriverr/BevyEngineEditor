//! Texture Import Settings in the editor: what an image's `.meta` file
//! holds, Apply (write it and reload the image, so every material, sprite
//! and UI image using it updates), the Inspector's unapplied edits, and the
//! API `editor.texture_settings` / `editor.set_texture_settings`. The
//! settings and the loader that honours them live in
//! `editor_runtime::texture_import`, which the built game uses too.

use std::path::PathBuf;

use bevy::prelude::*;
use editor_runtime::texture_import::{self, MAX_ANISO, MAX_SIZES, TextureImportSettings, TextureType, WrapMode};
use serde_json::{Value, json};

use crate::state::set_status;

/// The settings an image has now.
#[derive(Clone, Debug)]
pub struct Applied {
    /// The meta file's settings, else Bevy's defaults.
    pub settings: TextureImportSettings,
    /// It has a `.meta` file.
    pub has_file: bool,
    /// The meta file can't be read (Bevy can't load the image either).
    pub error: Option<String>,
}

/// The Inspector's page for one image: edits wait for Apply.
#[derive(Resource, Default)]
pub struct TexturePage {
    /// The image (relative to assets/).
    pub rel: String,
    /// Settings edited but not applied (None: nothing pending).
    pub pending: Option<TextureImportSettings>,
    /// Wrap Mode shows the per-axis rows (picked "Per-axis").
    pub per_axis: bool,
    /// Holds the image loaded while it is inspected, for the info line.
    pub handle: Option<Handle<Image>>,
}

fn image_path(world: &World, rel: &str) -> Result<PathBuf, String> {
    let assets = crate::project_ops::assets_dir(world)?;
    let path = assets.join(rel);
    if !path.is_file() {
        return Err(format!("{rel} is not a file in assets/"));
    }
    if !texture_import::supports_import_settings(rel) {
        return Err(format!("{rel}: import settings are for PNG and JPEG images"));
    }
    Ok(path)
}

/// The settings applied to `rel` (relative to assets/).
pub fn applied(world: &World, rel: &str) -> Result<Applied, String> {
    let path = image_path(world, rel)?;
    Ok(match texture_import::read_settings(&path) {
        Ok(Some(settings)) => Applied { settings, has_file: true, error: None },
        Ok(None) => Applied { settings: TextureImportSettings::default(), has_file: false, error: None },
        Err(e) => Applied { settings: TextureImportSettings::default(), has_file: true, error: Some(e) },
    })
}

/// Apply: write `rel`'s `.meta` file and reload the image, so whatever uses
/// it (materials, sprites, UI) shows the new import.
pub fn apply(world: &mut World, rel: &str, settings: &TextureImportSettings) -> Result<(), String> {
    let path = image_path(world, rel)?;
    texture_import::write_settings(&path, settings).map_err(|e| format!("could not write {rel}.meta: {e}"))?;
    world.resource::<AssetServer>().reload(rel.to_string());
    if let Some(mut page) = world.get_resource_mut::<TexturePage>()
        && page.rel == rel
    {
        page.pending = None;
    }
    set_status(world, format!("Applied the import settings of {rel}"));
    Ok(())
}

/// Start the Inspector's page for `rel` (a different image drops the
/// unapplied edits of the last one, with a note in the status bar).
pub fn page_for(world: &mut World, rel: &str) {
    let dropped = {
        let mut page = world.get_resource_or_insert_with(TexturePage::default);
        if page.rel == rel {
            return;
        }
        let old = std::mem::replace(&mut *page, TexturePage { rel: rel.to_string(), ..default() });
        old.pending.is_some().then_some(old.rel)
    };
    let handle = world.resource::<AssetServer>().load::<Image>(rel.to_string());
    world.resource_mut::<TexturePage>().handle = Some(handle);
    if let Some(old) = dropped {
        set_status(world, format!("The unapplied import settings of {old} were dropped"));
    }
}

/// What Bevy loaded for `rel`, if it is loaded.
pub fn loaded_info(world: &World, rel: &str) -> Option<crate::texture_preview::LoadedInfo> {
    let handle = world.resource::<AssetServer>().get_handle::<Image>(rel.to_string())?;
    world.resource::<Assets<Image>>().get(&handle).map(crate::texture_preview::LoadedInfo::of)
}

/// Unity settings this editor shows greyed out, and why.
pub const NOT_SUPPORTED: &[(&str, &str)] = &[
    ("Texture Shape", "2D only: Cube and 2D Array need a layout Bevy's loader reads from KTX2 / DDS files"),
    ("Non Power of 2", "Bevy keeps the image's own size; wgpu needs no power of two"),
    ("Streaming Mip Maps", "Bevy has no texture streaming"),
    ("Mip Map Filtering", "Mip maps are box filtered (area average), in linear light for sRGB"),
    ("Border Mip Maps / Mip Maps Preserve Coverage / Fadeout Mip Maps", "Not implemented"),
    ("Mirror Once", "wgpu has no mirror-once address mode"),
    ("Resize Algorithm", "Max Size downscales by area average"),
    ("Format / Compression / Use Crunch Compression", "Bevy decodes PNG / JPEG to uncompressed RGBA8 and has no compressor at load time; use KTX2 files for GPU-compressed textures"),
];

// ---- API ---------------------------------------------------------------------

fn param<'a>(params: &'a Option<Value>, key: &str) -> Result<&'a str, String> {
    params.as_ref().and_then(|p| p.get(key)).and_then(Value::as_str).ok_or_else(|| format!("missing '{key}'"))
}

/// The JSON both methods return.
fn describe(world: &World, rel: &str) -> Result<Value, String> {
    let a = applied(world, rel)?;
    let s = &a.settings;
    let d = s.sampler_descriptor();
    let loaded = loaded_info(world, rel).map(|i| {
        json!({ "width": i.width, "height": i.height, "format": crate::texture_preview::format_label(i.format), "mip_levels": i.mips, "bytes": i.bytes, "line": i.line() })
    });
    let pending = world.get_resource::<TexturePage>().filter(|p| p.rel == rel).and_then(|p| p.pending.clone());
    Ok(json!({
        "path": rel,
        "settings_file": a.has_file.then(|| format!("{rel}{}", texture_import::META_SUFFIX)),
        "settings_error": a.error,
        "settings": serde_json::to_value(s).map_err(|e| e.to_string())?,
        "effective": {
            "srgb": s.effective_srgb(),
            "address_mode_u": format!("{:?}", d.address_mode_u),
            "address_mode_v": format!("{:?}", d.address_mode_v),
            "mag_filter": format!("{:?}", d.mag_filter),
            "min_filter": format!("{:?}", d.min_filter),
            "mipmap_filter": format!("{:?}", d.mipmap_filter),
            "anisotropy_clamp": d.anisotropy_clamp,
            "keeps_cpu_copy": s.read_write,
        },
        "loaded": loaded,
        "inspector_pending": pending.map(|p| serde_json::to_value(p).unwrap_or(Value::Null)),
        "not_supported": NOT_SUPPORTED.iter().map(|(k, why)| json!({ "setting": k, "why": why })).collect::<Vec<_>>(),
    }))
}

/// `settings` with the API's fields applied. `texture_type` first (it takes
/// that type's defaults, as in the Inspector), then the other fields;
/// `wrap_mode` sets both axes.
pub fn merge_fields(mut settings: TextureImportSettings, fields: &serde_json::Map<String, Value>) -> Result<TextureImportSettings, String> {
    if let Some(t) = fields.get("texture_type") {
        let t: TextureType = serde_json::from_value(t.clone()).map_err(|_| format!("texture_type is Default, NormalMap or Sprite, not {t}"))?;
        if t != settings.texture_type {
            settings.set_texture_type(t);
        }
    }
    let mut value = serde_json::to_value(&settings).map_err(|e| e.to_string())?;
    let obj = value.as_object_mut().ok_or("settings are no object")?;
    let known: Vec<String> = obj.keys().cloned().collect();
    for (key, v) in fields {
        match key.as_str() {
            "path" | "texture_type" => {}
            "wrap_mode" => {
                obj.insert("wrap_u".into(), v.clone());
                obj.insert("wrap_v".into(), v.clone());
            }
            k if obj.contains_key(k) => {
                obj.insert(k.to_string(), v.clone());
            }
            k => return Err(format!("unknown setting '{k}' (known: {}, wrap_mode)", known.join(", "))),
        }
    }
    let settings: TextureImportSettings = serde_json::from_value(value).map_err(|e| format!("invalid setting: {e}"))?;
    if !MAX_SIZES.contains(&settings.max_size) {
        return Err(format!("max_size is one of {MAX_SIZES:?}"));
    }
    if !(1..=MAX_ANISO).contains(&settings.aniso_level) {
        return Err(format!("aniso_level is 1 to {MAX_ANISO}"));
    }
    Ok(settings)
}

pub fn m_texture_settings(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = param(&params, "path")?.trim().replace('\\', "/");
    describe(world, &rel)
}

pub fn m_set_texture_settings(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = param(&params, "path")?.trim().replace('\\', "/");
    let fields = params.as_ref().and_then(Value::as_object).cloned().unwrap_or_default();
    let current = applied(world, &rel)?;
    if let Some(e) = current.error {
        return Err(format!("{rel}.meta can't be read ({e}); fix or delete it first"));
    }
    let settings = merge_fields(current.settings, &fields)?;
    apply(world, &rel, &settings)?;
    describe(world, &rel)
}

/// Wrap Mode as one value when both axes match.
pub fn common_wrap(s: &TextureImportSettings) -> Option<WrapMode> {
    (s.wrap_u == s.wrap_v).then_some(s.wrap_u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_runtime::texture_import::FilterMode;

    fn fields(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn api_fields_merge() {
        let base = TextureImportSettings::default();
        let s = merge_fields(base.clone(), &fields(json!({ "path": "a.png", "filter_mode": "Point", "wrap_mode": "Repeat", "max_size": 256 }))).unwrap();
        assert_eq!((s.filter_mode, s.wrap_u, s.wrap_v, s.max_size), (FilterMode::Point, WrapMode::Repeat, WrapMode::Repeat, 256));
        // The type's defaults first, then explicit fields win.
        let s = merge_fields(base.clone(), &fields(json!({ "texture_type": "Sprite", "generate_mip_maps": true }))).unwrap();
        assert!(s.alpha_is_transparency && s.generate_mip_maps && s.texture_type == TextureType::Sprite);
        let s = merge_fields(base.clone(), &fields(json!({ "texture_type": "NormalMap" }))).unwrap();
        assert!(!s.effective_srgb());
        assert!(merge_fields(base.clone(), &fields(json!({ "max_size": 300 }))).is_err());
        assert!(merge_fields(base.clone(), &fields(json!({ "aniso_level": 0 }))).is_err());
        assert!(merge_fields(base.clone(), &fields(json!({ "compression": "High" }))).is_err());
        assert!(merge_fields(base, &fields(json!({ "texture_type": "Cookie" }))).is_err());
    }
}
