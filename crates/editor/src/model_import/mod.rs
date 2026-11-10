//! FBX models, like Unity's model importer. An `.fbx` under assets/ is
//! converted (ufbx: `fbx.rs`, then `glb_writer.rs`) into a GLB that Bevy
//! loads through the usual `GltfModel` and `ModelAnimation` paths, so a
//! placed FBX is a glTF model to the rest of the editor, the player and builds.
//!
//! Files (design: `FBX_Import_Details/README.md`, "Asset identity"; the
//! folder was removed when the importer worked, `git show c0bdc67` has it):
//! - `assets/<path>.fbx`: the source; what the Assets panel shows and you drag;
//! - `assets/<path>.fbx.import.ron`: its settings and stable ID (Unity's
//!   `.meta`); moves and deletes in the editor take it along;
//! - `assets/_imported/fbx/<id>/model.glb`: the generated model; scenes
//!   store this path, so renaming the FBX keeps them working. Hidden in the
//!   Assets panel, its search, object pickers and `editor.list_assets`;
//! - `<project>/.cache/fbx/<id>/`: `fingerprint.ron` (what the GLB was made
//!   from), `report.ron` and `import.log` (the last import's findings).
//!
//! An import runs because something happened, never on a timer:
//! - the project opens: every FBX whose GLB is missing or stale ([`prepare_all`]);
//! - the file watcher reports a changed `.fbx`, sidecar, or a texture an FBX
//!   read or looked for ([`files_changed`]);
//! - Reimport or a changed setting in the Inspector ([`reimport`], [`apply_settings`]);
//! - a drop or `editor.spawn` of an FBX ([`resolve_model`]);
//! - Build Game imports first and ships the GLBs without the FBX files.
//!
//! A failed import keeps the last good GLB. Bevy's own asset watcher
//! reloads a rewritten GLB everywhere it is used.

pub mod fbx;
pub mod glb_writer;
pub mod info;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::state::{EditorState, set_status};

/// The assets/ folder that holds generated models (hidden in the editor).
pub const GENERATED_DIR: &str = "_imported";
const SIDECAR_SUFFIX: &str = ".import.ron";
const SETTINGS_VERSION: u32 = 1;

pub fn is_fbx(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".fbx")
}

/// A file the Scene view and Hierarchy place as a model.
pub fn is_model_file(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    l.ends_with(".glb") || l.ends_with(".gltf") || l.ends_with(".fbx")
}

/// A model's import settings file: `x.fbx.import.ron`, and for a GLB / glTF
/// (per-clip settings only) `x.glb.import.ron` / `x.gltf.import.ron`.
pub fn is_sidecar(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.strip_suffix(SIDECAR_SUFFIX).is_some_and(is_model_file)
}

/// Not shown in the Assets panel, its search and pickers: the generated
/// folder, the sidecars, the models' rig settings and material remaps, and
/// Bevy's `.meta` files (texture import settings) (like Unity's Library folder
/// and .meta files; rig settings are edited in the model's Rig tab, remaps in
/// its Materials tab, texture settings in the image's Inspector).
pub fn is_hidden_entry(name: &str, is_dir: bool) -> bool {
    (is_dir && name == GENERATED_DIR)
        || (!is_dir
            && (is_sidecar(name)
                || editor_runtime::retarget::is_rig_file(name)
                || editor_runtime::model_materials::is_remap_file(name)
                || editor_runtime::texture_import::is_meta_file(name)))
}

/// Left out of a built game: the player loads the generated GLBs.
pub fn is_authoring_only(name: &str) -> bool {
    is_fbx(name) || is_sidecar(name)
}

/// `robot.fbx` → `robot.fbx.import.ron` beside it.
pub fn sidecar_of(source: &Path) -> PathBuf {
    let mut s = source.as_os_str().to_owned();
    s.push(SIDECAR_SUFFIX);
    PathBuf::from(s)
}

/// The generated GLB for an import ID, relative to assets/.
pub fn generated_path(id: &str) -> String {
    format!("{GENERATED_DIR}/fbx/{id}/model.glb")
}

/// The GLB the FBX at `rel` imports to, from its sidecar (None: never
/// imported, or not an FBX: a GLB / glTF is loaded as it is).
pub fn generated_for(assets: &Path, rel: &str) -> Option<String> {
    if !is_fbx(rel) {
        return None;
    }
    read_settings(&sidecar_of(&assets.join(rel))).ok().map(|s| generated_path(&s.id))
}

/// Per-model import settings, stored in the sidecar.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ImportSettings {
    pub version: u32,
    /// Names the generated folder; stays when the FBX is renamed or moved.
    pub id: String,
    /// Takes become animation clips.
    pub import_animation: bool,
    /// Blend shapes become morph targets.
    pub import_blend_shapes: bool,
    /// Unity's Scale Factor: the FBX's model scaled by this in the
    /// conversion (the generated model's root node). FBX only: a GLB / glTF
    /// is loaded as it is, so the Inspector does not offer it there.
    #[serde(default = "default_scale_factor")]
    pub scale_factor: f32,
    /// Per-clip settings by clip name (the Inspector's Animation tab); a clip
    /// not listed uses [`ClipSettings::default`]. Not part of the conversion:
    /// changing them never reimports.
    #[serde(default)]
    pub clips: BTreeMap<String, ClipSettings>,
}

fn default_scale_factor() -> f32 {
    1.0
}

/// One clip's settings (Unity's clip list in the model importer).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct ClipSettings {
    /// Unity's Loop Time: the clip repeats. Off by default, as in Unity.
    #[serde(default)]
    pub loop_time: bool,
}

impl ImportSettings {
    fn new(id: String) -> Self {
        Self {
            version: SETTINGS_VERSION,
            id,
            import_animation: true,
            import_blend_shapes: true,
            scale_factor: default_scale_factor(),
            clips: BTreeMap::new(),
        }
    }

    /// The settings a model without a sidecar has. An FBX gets a fresh
    /// import ID; a GLB / glTF has no generated files, so its ID (unused) is
    /// derived from the path and stays the same each time it is asked for.
    pub fn defaults_for(rel: &str) -> Self {
        if is_fbx(rel) { Self::new(new_id(rel)) } else { Self::new(format!("{:016x}", fnv1a(rel.as_bytes()))) }
    }

    /// The clip's Loop Time.
    pub fn clip_loops(&self, clip: &str) -> bool {
        self.clips.get(clip).is_some_and(|c| c.loop_time)
    }

    /// Set a clip's Loop Time; a clip back at the defaults leaves the list.
    pub fn set_clip_loops(&mut self, clip: &str, loop_time: bool) {
        let entry = self.clips.entry(clip.to_string()).or_default();
        entry.loop_time = loop_time;
        if *entry == ClipSettings::default() {
            self.clips.remove(clip);
        }
    }
}

/// The settings that change the generated model (what the fingerprint
/// hashes): everything but the per-clip settings.
fn conversion_hash(settings: &ImportSettings) -> Result<u64, String> {
    let mut s = settings.clone();
    s.clips.clear();
    Ok(fnv1a(ron::ser::to_string(&s).map_err(|e| e.to_string())?.as_bytes()))
}

/// The model's saved settings: its sidecar, or None when it has none yet.
pub fn saved_settings(assets: &Path, rel: &str) -> Result<Option<ImportSettings>, String> {
    let sidecar = sidecar_of(&assets.join(rel));
    if sidecar.is_file() { read_settings(&sidecar).map(Some) } else { Ok(None) }
}

/// A clip's Loop Time from the model's sidecar (None: no sidecar or it can't
/// be read). For whatever picks a clip of a model and wants Unity's default.
pub fn clip_loops(assets: &Path, model_rel: &str, clip: &str) -> Option<bool> {
    saved_settings(assets, model_rel).ok().flatten().map(|s| s.clip_loops(clip))
}

fn read_settings(sidecar: &Path) -> Result<ImportSettings, String> {
    let text = std::fs::read_to_string(sidecar).map_err(|e| format!("can't read {}: {e}", sidecar.display()))?;
    ron::from_str(&text).map_err(|e| format!("{} is not valid import settings: {e}", sidecar.display()))
}

fn write_settings(sidecar: &Path, settings: &ImportSettings) -> Result<(), String> {
    let text = ron::ser::to_string_pretty(settings, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())?;
    std::fs::write(sidecar, text).map_err(|e| format!("can't write {}: {e}", sidecar.display()))
}

/// 64-bit FNV-1a: a content hash that stays the same across Rust versions.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn hash_file(path: &Path) -> Option<u64> {
    std::fs::read(path).ok().map(|b| fnv1a(&b))
}

/// A new import ID (16 hex digits), unique by time and path.
fn new_id(seed: &str) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:016x}", fnv1a(format!("{seed}|{nanos}|{}", std::process::id()).as_bytes()))
}

/// What a GLB was made from. Equal to a fresh one: the GLB is up to date.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Fingerprint {
    converter: u32,
    source: u64,
    settings: u64,
    /// Files read besides the FBX (relative to assets/) and their content
    /// hash; None for a texture looked for but missing.
    dependencies: Vec<(String, Option<u64>)>,
}

/// The project folders an import works in.
#[derive(Clone, Debug)]
pub struct ProjectPaths {
    pub project: PathBuf,
    pub assets: PathBuf,
}

impl ProjectPaths {
    pub fn of(world: &World) -> Option<Self> {
        let project = world.resource::<EditorState>().mode.project_dir()?.clone();
        Some(Self { assets: editor_runtime::project::assets_dir(&project), project })
    }

    fn cache(&self, id: &str) -> PathBuf {
        self.project.join(".cache").join("fbx").join(id)
    }
}

/// One import's outcome.
#[derive(Clone, Debug)]
pub struct Imported {
    pub settings: ImportSettings,
    /// The generated GLB, relative to assets/.
    pub glb: String,
    /// Converted now (false: the GLB was already up to date).
    pub converted: bool,
    pub report: fbx::ImportReport,
    /// Files read or looked for besides the FBX (absolute).
    pub dependencies: Vec<PathBuf>,
}

/// `rel` with `..` and `.` resolved against `base`; None when it leaves
/// `root` or is absolute (a drive, UNC path or leading slash).
fn inside(root: &Path, base: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    if rel.trim().is_empty() || rel.starts_with('/') || rel.contains(':') {
        return None;
    }
    let mut out = base.to_path_buf();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if !out.pop() || !out.starts_with(root) {
                    return None;
                }
            }
            p => out.push(p),
        }
    }
    out.starts_with(root).then_some(out)
}

/// Where a texture the FBX names may be, in order: its relative path,
/// then its file name next to the FBX and in a `textures` folder there.
/// Only places inside assets/ (also after following links).
fn texture_candidates(assets: &Path, fbx_dir: &Path, r: &fbx::TextureFileRef<'_>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    out.extend(inside(assets, fbx_dir, r.relative));
    let file_name = [r.relative, r.absolute]
        .iter()
        .map(|p| p.replace('\\', "/").rsplit('/').next().unwrap_or_default().to_string())
        .find(|n| !n.is_empty() && n != "." && n != "..");
    if let Some(name) = file_name {
        out.extend(inside(assets, fbx_dir, &name));
        out.extend(inside(assets, fbx_dir, &format!("textures/{name}")));
    }
    out.dedup();
    out
}

fn really_inside(root: &Path, path: &Path) -> bool {
    match (std::fs::canonicalize(root), std::fs::canonicalize(path)) {
        (Ok(r), Ok(p)) => p.starts_with(r),
        _ => false,
    }
}

/// Import the FBX at `rel` (relative to assets/) unless its GLB is up to
/// date (`force`: always). Writes the sidecar when the FBX has none.
pub fn import(paths: &ProjectPaths, rel: &str, force: bool) -> Result<Imported, String> {
    let source = paths.assets.join(rel);
    let bytes = std::fs::read(&source).map_err(|e| format!("can't read {rel}: {e}"))?;
    let sidecar = sidecar_of(&source);
    let settings = if sidecar.is_file() {
        read_settings(&sidecar)?
    } else {
        let s = ImportSettings::new(new_id(rel));
        write_settings(&sidecar, &s)?;
        s
    };
    let glb = generated_path(&settings.id);
    let glb_abs = paths.assets.join(&glb);
    let cache = paths.cache(&settings.id);
    let settings_hash = conversion_hash(&settings)?;
    let source_hash = fnv1a(&bytes);

    if !force
        && glb_abs.is_file()
        && let Some(old) = std::fs::read_to_string(cache.join("fingerprint.ron")).ok().and_then(|t| ron::from_str::<Fingerprint>(&t).ok())
    {
        let now = Fingerprint {
            converter: fbx::CONVERTER_VERSION,
            source: source_hash,
            settings: settings_hash,
            dependencies: old.dependencies.iter().map(|(d, _)| (d.clone(), hash_file(&paths.assets.join(d)))).collect(),
        };
        let report = std::fs::read_to_string(cache.join("report.ron")).ok().and_then(|t| ron::from_str::<fbx::ImportReport>(&t).ok());
        if now == old
            && let Some(report) = report
        {
            let dependencies = old.dependencies.iter().map(|(d, _)| paths.assets.join(d)).collect();
            return Ok(Imported { settings, glb, converted: false, report, dependencies });
        }
    }

    // Convert. Textures come only from inside assets/; each place looked
    // at is remembered, so adding or editing that file reimports.
    let fbx_dir = source.parent().unwrap_or(&paths.assets).to_path_buf();
    let root_name = source.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Model".into());
    let looked_at: RefCell<BTreeSet<PathBuf>> = RefCell::default();
    let converted = {
        let external_texture: &dyn Fn(&fbx::TextureFileRef<'_>) -> Option<Vec<u8>> = &|r| {
            let candidates = texture_candidates(&paths.assets, &fbx_dir, r);
            let found = candidates.iter().find(|p| p.is_file() && really_inside(&paths.assets, p)).cloned();
            let mut seen = looked_at.borrow_mut();
            match found {
                Some(path) => {
                    seen.insert(path.clone());
                    std::fs::read(&path).ok()
                }
                None => {
                    // The first place, so that a texture added there later is noticed.
                    seen.extend(candidates.into_iter().next());
                    None
                }
            }
        };
        let options = fbx::ConvertOptions {
            root_name: &root_name,
            import_animation: settings.import_animation,
            import_blend_shapes: settings.import_blend_shapes,
            scale_factor: settings.scale_factor,
            external_texture,
        };
        fbx::fbx_to_glb(&bytes, &options)
    };
    let (glb_bytes, report) = converted?;
    let looked_at = looked_at.into_inner();

    publish(&cache, &glb_abs, &glb_bytes)?;
    let dependencies: Vec<(String, Option<u64>)> = looked_at
        .iter()
        .filter_map(|p| p.strip_prefix(&paths.assets).ok().map(|r| (r.to_string_lossy().replace('\\', "/"), hash_file(p))))
        .collect();
    let fingerprint = Fingerprint { converter: fbx::CONVERTER_VERSION, source: source_hash, settings: settings_hash, dependencies };
    let pretty = ron::ser::PrettyConfig::default();
    // The cache only saves work: failing to write it costs a reimport, nothing more.
    if let Ok(text) = ron::ser::to_string_pretty(&report, pretty.clone()) {
        let _ = std::fs::write(cache.join("report.ron"), text);
    }
    if let Ok(text) = ron::ser::to_string_pretty(&fingerprint, pretty) {
        let _ = std::fs::write(cache.join("fingerprint.ron"), text);
    }
    let mut log = format!("{rel} -> {glb}\n{}\n", report.source);
    for w in &report.warnings {
        log.push_str(&format!("warning: {w}\n"));
    }
    let _ = std::fs::write(cache.join("import.log"), log);
    Ok(Imported { settings, glb, converted: true, report, dependencies: looked_at.into_iter().collect() })
}

/// Write the GLB beside the cache, then swap it into place in one step, so
/// a reader never sees half a file. Bevy may be reading the old one: a
/// refused swap is tried again a few times.
fn publish(cache: &Path, glb_abs: &Path, bytes: &[u8]) -> Result<(), String> {
    glb_writer::read_glb_json(bytes).map_err(|e| format!("the generated GLB is broken: {e}"))?;
    std::fs::create_dir_all(cache).map_err(|e| format!("can't create {}: {e}", cache.display()))?;
    if let Some(dir) = glb_abs.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    }
    let staging = cache.join("model.glb.tmp");
    std::fs::write(&staging, bytes).map_err(|e| format!("can't write {}: {e}", staging.display()))?;
    let mut last_error = String::new();
    for attempt in 1..=5u64 {
        match std::fs::rename(&staging, glb_abs) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_error = e.to_string();
                std::thread::sleep(std::time::Duration::from_millis(40 * attempt));
            }
        }
    }
    Err(format!("can't replace {}: {last_error}", glb_abs.display()))
}

/// What the editor knows about its FBX imports.
#[derive(Resource, Default)]
pub struct FbxImports {
    /// The last import of each source (relative to assets/).
    pub status: HashMap<String, ImportStatus>,
    /// A file an FBX read or looked for (absolute) → the FBX files to reimport when it changes.
    dependents: HashMap<PathBuf, BTreeSet<String>>,
    /// Import ID → the source using it (a copied FBX with its sidecar gets its own).
    owners: HashMap<String, String>,
}

impl FbxImports {
    /// Generated GLB path → the FBX it was imported from (both relative to
    /// assets/), for showing the FBX's name where scenes store the GLB.
    pub fn sources(&self) -> HashMap<String, String> {
        self.owners.iter().map(|(id, source)| (generated_path(id), source.clone())).collect()
    }

    /// The FBX a generated GLB (relative to assets/) was imported from.
    pub fn source_of(&self, glb: &str) -> Option<&str> {
        self.owners.iter().find(|(id, _)| generated_path(id) == glb).map(|(_, source)| source.as_str())
    }
}

/// The model file a user knows for `path` (a `GltfModel` path): the FBX it
/// was imported from, else `path` itself.
pub fn shown_model_path(world: &World, path: &str) -> String {
    world
        .get_resource::<FbxImports>()
        .and_then(|i| i.source_of(path))
        .map_or_else(|| path.to_string(), str::to_string)
}

#[derive(Clone, Debug)]
pub enum ImportStatus {
    Ready { glb: String, settings: ImportSettings, report: fbx::ImportReport },
    /// `last_good`: the GLB still in use from an earlier import.
    Failed { error: String, last_good: Option<String> },
}

/// Another FBX already uses this one's ID (it was copied with its sidecar):
/// give this one its own ID before importing.
fn claim_id(world: &mut World, paths: &ProjectPaths, rel: &str) {
    let sidecar = sidecar_of(&paths.assets.join(rel));
    let Ok(mut settings) = read_settings(&sidecar) else { return };
    let Some(owner) = world.resource::<FbxImports>().owners.get(&settings.id).cloned() else { return };
    let owner_still_has_it =
        owner != rel && read_settings(&sidecar_of(&paths.assets.join(&owner))).is_ok_and(|s| s.id == settings.id);
    if !owner_still_has_it {
        return;
    }
    settings.id = new_id(rel);
    match write_settings(&sidecar, &settings) {
        Ok(()) => warn!("{rel} had the same import ID as {owner} (a copy?): it got its own"),
        Err(e) => warn!("{rel} shares its import ID with {owner} and could not get its own: {e}"),
    }
}

/// Import `rel` when needed and remember the outcome. Returns the GLB path.
fn run_import(world: &mut World, paths: &ProjectPaths, rel: &str, force: bool) -> Result<String, String> {
    claim_id(world, paths, rel);
    let result = import(paths, rel, force);
    let last_good = generated_for(&paths.assets, rel).filter(|g| paths.assets.join(g).is_file());
    {
        let mut imports = world.resource_mut::<FbxImports>();
        for sources in imports.dependents.values_mut() {
            sources.remove(rel);
        }
        let status = match &result {
            Ok(imported) => {
                for dep in &imported.dependencies {
                    imports.dependents.entry(dep.clone()).or_default().insert(rel.to_string());
                }
                imports.owners.insert(imported.settings.id.clone(), rel.to_string());
                ImportStatus::Ready { glb: imported.glb.clone(), settings: imported.settings.clone(), report: imported.report.clone() }
            }
            Err(error) => ImportStatus::Failed { error: error.clone(), last_good: last_good.clone() },
        };
        imports.status.insert(rel.to_string(), status);
    }
    match result {
        Ok(imported) => {
            // The runtime finds FBX models through this index (clip references,
            // rig settings); builds ship it.
            if let Err(e) = editor_runtime::retarget::record_fbx_import(&paths.assets, rel, &imported.settings.id) {
                warn!("{e}");
            }
            if imported.converted {
                let report = &imported.report;
                for w in &report.warnings {
                    warn!("{rel}: {w}");
                }
                let clips = report.clips.len();
                let warnings = if report.warnings.is_empty() { String::new() } else { format!(", {} warnings", report.warnings.len()) };
                set_status(world, format!("Imported {rel} ({clips} clip{}{warnings})", if clips == 1 { "" } else { "s" }));
            }
            Ok(imported.glb)
        }
        Err(error) => {
            error!("Could not import {rel}: {error}");
            let keep = if last_good.is_some() { " (the last good import stays in use)" } else { "" };
            set_status(world, format!("Could not import {rel}: {error}{keep}"));
            Err(format!("Could not import {rel}: {error}"))
        }
    }
}

/// A model file to place: a GLB/glTF as it is, an FBX as its GLB (imported now if needed).
#[derive(Clone, Debug)]
pub struct ResolvedModel {
    /// What `GltfModel::path` stores.
    pub path: String,
    /// The object's name: the FBX's own (None: named after `path` as usual).
    pub name: Option<String>,
}

/// The one way a dropped or spawned model file becomes a `GltfModel` path
/// (Scene view, Hierarchy, Assets panel, `editor.spawn`).
pub fn resolve_model(world: &mut World, rel: &str) -> Result<ResolvedModel, String> {
    if !is_fbx(rel) {
        return Ok(ResolvedModel { path: rel.to_string(), name: None });
    }
    let name = Path::new(rel).file_stem().map(|s| s.to_string_lossy().to_string());
    let paths = ProjectPaths::of(world).ok_or("FBX models need a project (bevy-editor --project)")?;
    match run_import(world, &paths, rel, false) {
        Ok(glb) => Ok(ResolvedModel { path: glb, name }),
        Err(error) => match generated_for(&paths.assets, rel).filter(|g| paths.assets.join(g).is_file()) {
            // The last good import is still a model to place.
            Some(glb) => Ok(ResolvedModel { path: glb, name }),
            None => Err(error),
        },
    }
}

/// Inspector ▸ Reimport.
pub fn reimport(world: &mut World, rel: &str) {
    let Some(paths) = ProjectPaths::of(world) else { return };
    let _ = run_import(world, &paths, rel, true);
    info::forget(world);
}

/// Inspector ▸ Apply: saves the sidecar; an FBX then imports with the new
/// settings (converting again only when more than per-clip settings
/// changed), a GLB / glTF only keeps them (it has nothing to convert).
pub fn apply_settings(world: &mut World, rel: &str, settings: ImportSettings) {
    let Some(assets) = world.resource::<EditorState>().mode.assets_dir() else { return };
    if let Err(e) = write_settings(&sidecar_of(&assets.join(rel)), &settings) {
        set_status(world, e);
        return;
    }
    info::forget(world);
    if !is_fbx(rel) {
        set_status(world, format!("Saved the import settings of {rel}"));
        return;
    }
    let Some(paths) = ProjectPaths::of(world) else { return };
    let _ = run_import(world, &paths, rel, false);
}

/// Every `.fbx` under assets/ (relative, sorted), not in hidden or generated folders.
fn find_sources(assets: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![assets.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let is_dir = path.is_dir();
            if name.starts_with('.') || is_hidden_entry(&name, is_dir) {
                continue;
            }
            if is_dir {
                stack.push(path);
            } else if is_fbx(&name)
                && let Ok(rel) = path.strip_prefix(assets)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

/// Import what is missing or stale; returns the sources that failed with
/// no earlier GLB to fall back on.
fn prepare(world: &mut World) -> Vec<String> {
    let Some(paths) = ProjectPaths::of(world) else { return Vec::new() };
    let mut failed = Vec::new();
    for rel in find_sources(&paths.assets) {
        if run_import(world, &paths, &rel, false).is_err() && generated_for(&paths.assets, &rel).is_none_or(|g| !paths.assets.join(g).is_file()) {
            failed.push(rel);
        }
    }
    failed
}

/// PostStartup, before the startup scene loads: every FBX has its GLB (a
/// clean checkout has none; scenes point at them).
pub fn prepare_all(world: &mut World) {
    let failed = prepare(world);
    if !failed.is_empty() {
        error!("These FBX models could not be imported: {}", failed.join(", "));
    }
}

/// Build Game: every FBX imported, or an error naming the ones that can't be.
pub fn prepare_for_build(world: &mut World) -> Result<(), String> {
    let failed = prepare(world);
    if failed.is_empty() { Ok(()) } else { Err(format!("these FBX models could not be imported: {}", failed.join(", "))) }
}

/// The file watcher's report (`file_watch::dispatch`): reimport FBX files
/// that changed, whose sidecar changed, or that read a changed file.
pub fn files_changed(world: &mut World, changed: &[PathBuf]) {
    // The Inspector's model facts (stats, clips, saved settings) read these files.
    info::files_changed(world, changed);
    // A material remap changed on disk: spawned models apply it again.
    crate::model_extract::files_changed(world, changed);
    let Some(paths) = ProjectPaths::of(world) else { return };
    let mut todo = BTreeSet::new();
    {
        let imports = world.resource::<FbxImports>();
        for path in changed {
            if let Some(sources) = imports.dependents.get(path) {
                todo.extend(sources.iter().cloned());
            }
            let Ok(rel) = path.strip_prefix(&paths.assets) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel.starts_with(&format!("{GENERATED_DIR}/")) {
                continue;
            }
            if is_fbx(&rel) && path.is_file() {
                todo.insert(rel);
            } else if is_sidecar(&rel) {
                let source = rel[..rel.len() - SIDECAR_SUFFIX.len()].to_string();
                // A GLB / glTF sidecar holds only clip settings: nothing to import.
                if is_fbx(&source) && paths.assets.join(&source).is_file() {
                    todo.insert(source);
                }
            }
        }
    }
    for rel in todo {
        let _ = run_import(world, &paths, &rel, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh project folder under the system temp folder (removed by the test).
    struct TempProject(PathBuf);

    impl TempProject {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("bevy_editor_fbx_{tag}_{}", new_id(tag)));
            std::fs::create_dir_all(dir.join("assets/models")).unwrap();
            Self(dir)
        }
        fn paths(&self) -> ProjectPaths {
            ProjectPaths { project: self.0.clone(), assets: self.0.join("assets") }
        }
    }

    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fbx").join(name)).unwrap()
    }

    #[test]
    fn names_and_paths() {
        assert!(is_fbx("models/Robot.FBX") && !is_fbx("models/robot.glb"));
        assert!(is_model_file("a.Fbx") && is_model_file("a.gltf") && !is_model_file("a.png"));
        assert!(is_sidecar("Robot.FBX.import.ron") && !is_sidecar("robot.material.ron"));
        assert!(is_sidecar("fox.glb.import.ron") && is_sidecar("fox.gltf.import.ron") && !is_sidecar("x.png.import.ron"));
        assert!(is_hidden_entry("_imported", true) && !is_hidden_entry("_imported", false));
        assert!(is_hidden_entry("fox.glb.import.ron", false));
        assert!(is_hidden_entry("fox.glb.materials.ron", false) && !is_hidden_entry("fox.material.ron", false));
        assert!(is_hidden_entry("grass.png.meta", false));
        assert!(is_authoring_only("x.fbx") && is_authoring_only("x.fbx.import.ron") && !is_authoring_only("x.glb"));
        assert_eq!(sidecar_of(Path::new("a/robot.fbx")), PathBuf::from("a/robot.fbx.import.ron"));
        assert_eq!(generated_path("abc"), "_imported/fbx/abc/model.glb");
        // A GLB is loaded as it is, even with a sidecar.
        assert_eq!(generated_for(Path::new("C:/p/assets"), "models/fox.glb"), None);
    }

    #[test]
    fn settings_from_before_the_new_fields_still_load() {
        let old = "(version: 1, id: \"0123456789abcdef\", import_animation: true, import_blend_shapes: false)";
        let s: ImportSettings = ron::from_str(old).unwrap();
        assert_eq!(s.scale_factor, 1.0);
        assert!(s.clips.is_empty() && !s.import_blend_shapes);
        assert!(!s.clip_loops("Run"), "Loop Time is off unless set, as in Unity");
    }

    #[test]
    fn clip_settings_round_trip_and_never_reconvert() {
        let mut s = ImportSettings::defaults_for("models/wolf.fbx");
        let before = conversion_hash(&s).unwrap();
        s.set_clip_loops("WolfCorrupted_Rig|idle", true);
        assert!(s.clip_loops("WolfCorrupted_Rig|idle") && !s.clip_loops("WolfCorrupted_Rig|bite"));
        assert_eq!(conversion_hash(&s).unwrap(), before, "Loop Time is not part of the conversion");
        let text = ron::ser::to_string_pretty(&s, ron::ser::PrettyConfig::default()).unwrap();
        let back: ImportSettings = ron::from_str(&text).unwrap();
        assert_eq!(back, s);
        // Back at the default: the clip leaves the list (Revert compares equal).
        s.set_clip_loops("WolfCorrupted_Rig|idle", false);
        assert!(s.clips.is_empty());
        // The scale is part of it.
        s.scale_factor = 0.01;
        assert_ne!(conversion_hash(&s).unwrap(), before);
        // A GLB's default settings are the same each time (nothing to tell apart).
        assert_eq!(ImportSettings::defaults_for("models/fox.glb"), ImportSettings::defaults_for("models/fox.glb"));
    }

    #[test]
    fn texture_lookup_stays_inside_assets() {
        let root = Path::new("C:/p/assets");
        let dir = root.join("models");
        assert_eq!(inside(root, &dir, "tex/a.png"), Some(root.join("models/tex/a.png")));
        assert_eq!(inside(root, &dir, "../textures/a.png"), Some(root.join("textures/a.png")));
        assert_eq!(inside(root, &dir, "../../secret.png"), None);
        assert_eq!(inside(root, &dir, "C:/Windows/a.png"), None);
        assert_eq!(inside(root, &dir, "\\\\server\\share\\a.png"), None);
        let r = fbx::TextureFileRef { relative: "", absolute: "D:\\work\\maps\\wood.png" };
        assert_eq!(texture_candidates(root, &dir, &r), vec![root.join("models/wood.png"), root.join("models/textures/wood.png")]);
    }

    #[test]
    fn import_writes_sidecar_glb_and_reuses_it() {
        let project = TempProject::new("import");
        let paths = project.paths();
        std::fs::write(paths.assets.join("models/Hinge.fbx"), fixture("Hinge.fbx")).unwrap();
        let first = import(&paths, "models/Hinge.fbx", false).unwrap();
        assert!(first.converted);
        assert_eq!(first.glb, generated_path(&first.settings.id));
        assert!(paths.assets.join(&first.glb).is_file());
        assert!(paths.assets.join("models/Hinge.fbx.import.ron").is_file());
        assert_eq!(first.report.clips.len(), 1);
        // Unchanged: the GLB is reused, with the same ID and report.
        let second = import(&paths, "models/Hinge.fbx", false).unwrap();
        assert!(!second.converted);
        assert_eq!(second.settings.id, first.settings.id);
        assert_eq!(second.report.clips, first.report.clips);
        // A changed setting converts again, into the same place.
        let mut settings = second.settings.clone();
        settings.import_animation = false;
        write_settings(&sidecar_of(&paths.assets.join("models/Hinge.fbx")), &settings).unwrap();
        let third = import(&paths, "models/Hinge.fbx", false).unwrap();
        assert!(third.converted && third.report.clips.is_empty());
        assert_eq!(third.glb, first.glb);
        // A broken FBX fails and leaves the last good GLB.
        std::fs::write(paths.assets.join("models/Hinge.fbx"), b"broken").unwrap();
        assert!(import(&paths, "models/Hinge.fbx", false).is_err());
        assert!(paths.assets.join(&first.glb).is_file());
        assert_eq!(find_sources(&paths.assets), vec!["models/Hinge.fbx".to_string()]);
    }

    #[test]
    fn a_missing_texture_is_remembered_so_adding_it_reimports() {
        let project = TempProject::new("texture");
        let paths = project.paths();
        // TexturedQuad embeds its PNG; a plain FBX naming a file would be
        // looked up the same way, so check the resolver directly.
        let r = fbx::TextureFileRef { relative: "Checker.png", absolute: "" };
        let dir = paths.assets.join("models");
        let candidates = texture_candidates(&paths.assets, &dir, &r);
        assert_eq!(candidates.first(), Some(&dir.join("Checker.png")));
        assert!(!really_inside(&paths.assets, &dir.join("Checker.png")), "missing files are never read");
        std::fs::write(dir.join("Checker.png"), [0x89, b'P', b'N', b'G']).unwrap();
        assert!(really_inside(&paths.assets, &dir.join("Checker.png")));
    }
}
