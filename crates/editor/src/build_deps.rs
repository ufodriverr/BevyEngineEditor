//! Lean builds: which files under assets/ a build ships (Unity ships what
//! the build's scenes use, plus `Resources/` folders).
//!
//! [`plan`] starts from the Scenes In Build and follows every reference,
//! file by file: a quoted path in a scene, prefab, variant, material,
//! Animator Controller, Avatar Mask, Shader Graph, data asset, mixer,
//! terrain or NavMesh file, a string in a script, an `#import` in a shader,
//! a texture of a glTF model (the same reading `asset_ops::stored_paths`
//! does for moves: a quoted path, also escaped, and `"model#clip"` names the
//! model). A file stored next to an included one goes with it (a texture's
//! `.meta`, a model's rig settings and material remap); a reference to an
//! FBX ships its imported GLB and the FBX index. It is conservative: any
//! piece of text that is a file's path counts, also relative to the file's
//! own folder. Files under the always-included folders (`resources/` by
//! default) ship whole: what scripts load by names they compute. The
//! project's Rust code (a game with its own code) is read like a script.
//! FBX sources and their import settings never ship (the player loads the
//! GLBs), as before.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};

use editor_runtime::asset_field::{FileKind, file_kind};

/// Why a file ships.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A scene of File > Build Settings' Scenes In Build.
    SceneInBuild,
    /// In an always-included folder (this one, relative to assets/).
    AlwaysIncluded(String),
    /// Named in this file (relative to assets/).
    ReferencedBy(String),
    /// Named in the project's code (this file, relative to the project folder).
    GameCode(String),
    /// Stored next to this file (its `.meta`, rig settings, material remap,
    /// the FBX index of an FBX it names).
    SideFileOf(String),
    /// Strip Unused Assets is off: the whole assets folder ships.
    AllAssets,
}

impl Reason {
    pub fn text(&self) -> String {
        match self {
            Reason::SceneInBuild => "Scenes In Build".to_string(),
            Reason::AlwaysIncluded(f) => format!("always included ({f}/)"),
            Reason::ReferencedBy(f) => format!("used by {f}"),
            Reason::GameCode(f) => format!("named in code {f}"),
            Reason::SideFileOf(f) => format!("goes with {f}"),
            Reason::AllAssets => "Strip Unused Assets is off".to_string(),
        }
    }

    /// The file that pulled it in, if any.
    pub fn referrer(&self) -> Option<&str> {
        match self {
            Reason::ReferencedBy(f) | Reason::GameCode(f) | Reason::SideFileOf(f) => Some(f),
            Reason::SceneInBuild | Reason::AlwaysIncluded(_) | Reason::AllAssets => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Included {
    pub reason: Reason,
    pub bytes: u64,
}

/// What a build ships.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildPlan {
    /// assets-relative path -> why it ships and its size.
    pub included: BTreeMap<String, Included>,
    /// Files left out (assets-relative path, size).
    pub excluded: Vec<(String, u64)>,
    /// Scenes In Build that are no file in assets/.
    pub missing_scenes: Vec<String>,
    pub strip: bool,
}

impl BuildPlan {
    pub fn included_bytes(&self) -> u64 {
        self.included.values().map(|i| i.bytes).sum()
    }

    pub fn excluded_bytes(&self) -> u64 {
        self.excluded.iter().map(|(_, b)| b).sum()
    }

    /// "42 files (12.3 MB) shipped, 7 unused left out (5.1 MB)".
    pub fn summary(&self) -> String {
        let mut s = format!("{} files ({}) shipped", self.included.len(), size_text(self.included_bytes()));
        if self.strip {
            s.push_str(&format!(", {} unused left out ({})", self.excluded.len(), size_text(self.excluded_bytes())));
        }
        s
    }

    pub fn summary_json(&self) -> serde_json::Value {
        serde_json::json!({
            "strip_unused_assets": self.strip,
            "included": self.included.len(),
            "included_bytes": self.included_bytes(),
            "excluded": self.excluded.len(),
            "excluded_bytes": self.excluded_bytes(),
            "missing_scenes": self.missing_scenes,
        })
    }

    /// `build_report.txt`: every shipped file with its size and why, then the
    /// files left out.
    pub fn report_text(&self, project: &str, scenes: &[String]) -> String {
        let mut out = format!("Build report: {project}\n\n");
        out.push_str(&format!(
            "Strip unused assets: {}\n",
            if self.strip { "on (what the Scenes In Build use, plus the always-included folders)" } else { "off (the whole assets folder)" }
        ));
        let list: Vec<String> = scenes.iter().enumerate().map(|(i, s)| format!("{i} {s}")).collect();
        out.push_str(&format!("Scenes In Build: {}\n", list.join(", ")));
        for s in &self.missing_scenes {
            out.push_str(&format!("MISSING scene: {s} is not a file in assets/\n"));
        }
        out.push_str(&format!("Included: {} files, {}\n", self.included.len(), size_text(self.included_bytes())));
        if self.strip {
            out.push_str(&format!("Excluded (not used): {} files, {}\n", self.excluded.len(), size_text(self.excluded_bytes())));
        }
        out.push_str("\nIncluded files (size, file, why):\n");
        for (rel, i) in &self.included {
            out.push_str(&format!("  {:>10}  {rel}  ({})\n", size_text(i.bytes), i.reason.text()));
        }
        if self.strip && !self.excluded.is_empty() {
            out.push_str("\nExcluded files (no Scene In Build uses them; put files loaded by computed names in an always-included folder):\n");
            for (rel, bytes) in &self.excluded {
                out.push_str(&format!("  {:>10}  {rel}\n", size_text(*bytes)));
            }
        }
        out
    }
}

pub fn size_text(bytes: u64) -> String {
    match bytes {
        b if b >= 1024 * 1024 => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
        b if b >= 1024 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

/// What a plan starts from.
pub struct PlanInput<'a> {
    /// The project's assets folder.
    pub assets: &'a Path,
    /// The Scenes In Build (relative to assets/).
    pub scenes: &'a [String],
    /// Folders that always ship (relative to assets/).
    pub always_include: &'a [String],
    pub strip: bool,
    /// The project's own code: (file, its text), read like scripts.
    pub code: &'a [(String, String)],
}

/// Side files stored next to a file (`<file><suffix>`).
fn side_suffixes() -> [&'static str; 3] {
    [editor_runtime::texture_import::META_SUFFIX, editor_runtime::model_materials::REMAP_SUFFIX, editor_runtime::retarget::RIG_SUFFIX]
}

/// The text a file's references are read from (None: media without any).
fn reference_text(path: &Path, rel: &str) -> Option<String> {
    let lower = rel.to_ascii_lowercase();
    match file_kind(rel) {
        FileKind::Image | FileKind::Audio | FileKind::Font | FileKind::ModelData => None,
        // A model's textures and buffers are named in its glTF JSON.
        FileKind::Model if lower.ends_with(".glb") || lower.ends_with(".gltf") => {
            crate::animator_ops::gltf_json(path).map(|j| String::from_utf8_lossy(&j).into_owned())
        }
        FileKind::Model => None,
        // Text files, and anything else read as text (a binary file's pieces rarely name a file).
        _ => {
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            (size <= 64 * 1024 * 1024).then(|| std::fs::read(path).ok()).flatten().map(|b| String::from_utf8_lossy(&b).into_owned())
        }
    }
}

/// WGSL `#import a::b::{c, d}` lines: the module paths they may name (every
/// `::` prefix, so `#import bevy_pbr::forward_io::VertexOutput` tries
/// `bevy_pbr::forward_io` too).
fn wgsl_imports(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("#import") else { continue };
        let path: String = rest.trim().chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':').collect();
        let parts: Vec<&str> = path.split("::").filter(|p| !p.is_empty()).collect();
        for n in 1..=parts.len() {
            out.push(parts[..n].join("::"));
        }
    }
    out
}

/// The files a text names: its stored paths that are files (as written, or
/// relative to the file's own folder), and the shaders its `#import`s name.
fn named_files(text: &str, rel: &str, files: &HashMap<String, String>, import_paths: &HashMap<String, String>) -> Vec<String> {
    let dir = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut out: Vec<String> = Vec::new();
    let mut push = |f: &String| {
        if !out.contains(f) {
            out.push(f.clone());
        }
    };
    for piece in crate::asset_ops::stored_paths(text) {
        let piece = piece.trim_start_matches("./");
        let mut candidates = vec![piece.to_string()];
        if let Some(inside) = piece.strip_prefix("assets/") {
            candidates.push(inside.to_string());
        }
        if !dir.is_empty() && !piece.contains("..") && !piece.contains(':') && !piece.starts_with('/') {
            candidates.push(format!("{dir}/{piece}"));
        }
        for c in candidates {
            // Windows finds a file whatever the case of its name; so does the scan.
            if let Some(f) = files.get(&c.to_lowercase()) {
                push(f);
            }
        }
    }
    if rel.to_ascii_lowercase().ends_with(".wgsl") {
        for m in wgsl_imports(text) {
            if let Some(f) = import_paths.get(&m) {
                push(f);
            }
        }
    }
    out
}

fn is_fbx(rel: &str) -> bool {
    rel.to_ascii_lowercase().ends_with(".fbx")
}

/// What a build of these scenes ships (see the module docs).
pub fn plan(input: &PlanInput) -> BuildPlan {
    let all = crate::asset_ops::walk(input.assets);
    let name_of = |rel: &str| rel.rsplit('/').next().unwrap_or(rel).to_string();
    // Every file by its lowercase path (FBX sources too: references to them are resolved).
    let files: HashMap<String, String> = all.iter().map(|(_, r)| (r.to_lowercase(), r.clone())).collect();
    let shippable: BTreeMap<String, (PathBuf, u64)> = all
        .iter()
        .filter(|(_, r)| !crate::model_import::is_authoring_only(&name_of(r)))
        .map(|(p, r)| (r.clone(), (p.clone(), std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))))
        .collect();
    let mut plan = BuildPlan { strip: input.strip, ..Default::default() };
    plan.missing_scenes = input.scenes.iter().filter(|s| !shippable.contains_key(s.as_str())).cloned().collect();
    if !input.strip {
        plan.included = shippable.iter().map(|(r, (_, bytes))| (r.clone(), Included { reason: Reason::AllAssets, bytes: *bytes })).collect();
        return plan;
    }
    // `#define_import_path` of every shader, for `#import`s.
    let import_paths: HashMap<String, String> = all
        .iter()
        .filter(|(_, r)| r.to_ascii_lowercase().ends_with(".wgsl"))
        .filter_map(|(p, r)| Some((std::fs::read_to_string(p).ok()?, r)))
        .flat_map(|(text, r)| {
            text.lines()
                .filter_map(|l| l.trim().strip_prefix("#define_import_path").map(|m| m.trim().to_string()))
                .map(|m| (m, r.clone()))
                .collect::<Vec<_>>()
        })
        .collect();
    let fbx_index = editor_runtime::retarget::FbxIndex::read(input.assets);

    let mut queue: VecDeque<String> = VecDeque::new();
    let add = |plan: &mut BuildPlan, queue: &mut VecDeque<String>, rel: &str, reason: Reason| {
        if plan.included.contains_key(rel) {
            return;
        }
        if let Some((_, bytes)) = shippable.get(rel) {
            plan.included.insert(rel.to_string(), Included { reason, bytes: *bytes });
            queue.push_back(rel.to_string());
        }
    };
    for s in input.scenes {
        add(&mut plan, &mut queue, s, Reason::SceneInBuild);
    }
    for folder in input.always_include {
        let prefix = format!("{}/", folder.trim_matches('/'));
        for rel in shippable.keys().filter(|r| r.to_lowercase().starts_with(&prefix.to_lowercase())).cloned().collect::<Vec<_>>() {
            add(&mut plan, &mut queue, &rel, Reason::AlwaysIncluded(folder.trim_matches('/').to_string()));
        }
    }
    for (file, text) in input.code {
        for f in named_files(text, "", &files, &import_paths) {
            add(&mut plan, &mut queue, &f, Reason::GameCode(file.clone()));
        }
    }
    // A named FBX: its imported GLB, its side files and the FBX index ship.
    let fbx_parts = |fbx: &str| -> Vec<(String, Reason)> {
        let mut out = Vec::new();
        let glb = fbx_index.glb_for(fbx).or_else(|| crate::model_import::generated_for(input.assets, fbx));
        if let Some(glb) = glb {
            out.push((glb, Reason::SideFileOf(fbx.to_string())));
        }
        out.push((editor_runtime::retarget::FBX_INDEX_FILE.to_string(), Reason::SideFileOf(fbx.to_string())));
        for suffix in side_suffixes() {
            out.push((format!("{fbx}{suffix}"), Reason::SideFileOf(fbx.to_string())));
        }
        out
    };
    while let Some(rel) = queue.pop_front() {
        for suffix in side_suffixes() {
            add(&mut plan, &mut queue, &format!("{rel}{suffix}"), Reason::SideFileOf(rel.clone()));
        }
        let Some((path, _)) = shippable.get(&rel) else { continue };
        let Some(text) = reference_text(path, &rel) else { continue };
        for f in named_files(&text, &rel, &files, &import_paths) {
            if f == rel {
                continue;
            }
            if is_fbx(&f) {
                for (part, reason) in fbx_parts(&f) {
                    add(&mut plan, &mut queue, &part, reason);
                }
            } else {
                add(&mut plan, &mut queue, &f, Reason::ReferencedBy(rel.clone()));
            }
        }
    }
    plan.excluded = shippable.iter().filter(|(r, _)| !plan.included.contains_key(*r)).map(|(r, (_, b))| (r.clone(), *b)).collect();
    plan
}

/// The project's Rust code (a game with its own code), read for paths it
/// names: `.rs` files under the project folder, outside build output and
/// the assets.
pub fn project_code(project_dir: &Path) -> Vec<(String, String)> {
    const SKIP: [&str; 6] = ["assets", "build", "dist", "node_modules", "screenshots", "vendor"];
    let mut out = Vec::new();
    let mut stack = vec![project_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let path = e.path();
            if path.is_dir() {
                if !(name.starts_with('.') || name.starts_with("target") || SKIP.contains(&name.as_str())) {
                    stack.push(path);
                }
            } else if name.ends_with(".rs")
                && out.len() < 5000
                && let Ok(text) = std::fs::read_to_string(&path)
            {
                let rel = path.strip_prefix(project_dir).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or(name);
                out.push((rel, text));
            }
        }
    }
    out
}

/// Copy what `plan` ships from `src` (the assets folder) into `dst`.
pub fn copy_planned(src: &Path, dst: &Path, plan: &BuildPlan) -> std::io::Result<()> {
    for rel in plan.included.keys() {
        let to = dst.join(rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(src.join(rel), &to)?;
    }
    Ok(())
}

/// Files in an earlier build's assets folder (`dst`) that this build doesn't
/// ship: removed, files only, so the folder holds what the report lists.
/// Returns them (relative to `dst`).
pub fn remove_stale(dst: &Path, plan: &BuildPlan) -> Vec<String> {
    let mut removed = Vec::new();
    for (path, rel) in crate::asset_ops::walk(dst) {
        if !plan.included.contains_key(&rel) && path.starts_with(dst) && path.is_file() && std::fs::remove_file(&path).is_ok() {
            removed.push(rel);
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh temp project tree per test (rewritten each run).
    fn tree(test: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("bevy_editor_build_deps_{test}_{}", std::process::id()));
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        root
    }

    fn input<'a>(assets: &'a Path, scenes: &'a [String], always: &'a [String], code: &'a [(String, String)]) -> PlanInput<'a> {
        PlanInput { assets, scenes, always_include: always, strip: true, code }
    }

    #[test]
    fn a_scene_prefab_material_texture_chain_is_kept_and_the_rest_left_out() {
        let root = tree(
            "chain",
            &[
                ("scenes/main.scn.ron", r#"( entities: { 1: ( components: { "editor_runtime::components::Prefab": ( path: "prefabs/Lamp.scn.ron" ), "editor_gameplay::audio::AudioSource3d": ( path: "audio/hum.ogg", output: "audio/main.mixer.ron#SFX" ) } ) } )"#),
                ("prefabs/Lamp.scn.ron", r#"( entities: { 1: ( components: { "editor_runtime::material_asset::SharedMaterial": ( path: "materials/glow.material.ron" ), "editor_runtime::prefab_overrides::PrefabOverrides": ( entries: [ ( value: "(path: \"models/bulb.glb\")" ) ] ) } ) } )"#),
                ("materials/glow.material.ron", r#"( color: (1.0, 1.0, 1.0, 1.0), texture: Some("textures/glow.png") )"#),
                ("textures/glow.png", "png"),
                ("textures/glow.png.meta", "( loader: \"texture_import\" )"),
                ("textures/unused.png", "png png"),
                ("models/bulb.glb", "not really a glb"),
                ("audio/hum.ogg", "ogg"),
                ("audio/main.mixer.ron", "(master: (name: \"Master\"))"),
                ("scenes/other.scn.ron", "( entities: {} )"),
            ],
        );
        let scenes = vec!["scenes/main.scn.ron".to_string()];
        let p = plan(&input(&root, &scenes, &[], &[]));
        let kept: Vec<&str> = p.included.keys().map(String::as_str).collect();
        for f in [
            "scenes/main.scn.ron",
            "prefabs/Lamp.scn.ron",
            "materials/glow.material.ron",
            "textures/glow.png",
            "textures/glow.png.meta",
            "models/bulb.glb",
            "audio/hum.ogg",
            "audio/main.mixer.ron",
        ] {
            assert!(kept.contains(&f), "{f} should ship: {kept:?}");
        }
        assert_eq!(p.included["textures/glow.png"].reason, Reason::ReferencedBy("materials/glow.material.ron".into()));
        assert_eq!(p.included["textures/glow.png.meta"].reason, Reason::SideFileOf("textures/glow.png".into()));
        assert_eq!(p.included["models/bulb.glb"].reason, Reason::ReferencedBy("prefabs/Lamp.scn.ron".into()), "escaped path in an override");
        let left: Vec<&str> = p.excluded.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(left, ["scenes/other.scn.ron", "textures/unused.png"]);
        assert_eq!(p.excluded_bytes(), "( entities: {} )".len() as u64 + 7);
        assert!(p.report_text("Test", &scenes).contains("textures/unused.png"));
        assert!(p.summary().contains("8 files") && p.summary().contains("2 unused"), "{}", p.summary());
        // Strip off: everything ships.
        let all = plan(&PlanInput { strip: false, ..input(&root, &scenes, &[], &[]) });
        assert_eq!(all.included.len(), 10);
        assert!(all.excluded.is_empty());
    }

    #[test]
    fn scripts_shaders_resources_and_code_keep_what_they_name() {
        let root = tree(
            "scripts",
            &[
                ("scenes/main.scn.ron", r#"( "editor_scripting::Script": ( path: "scripts/game.rhai" ), "editor_shaders::ShaderMaterial": ( shader: "shaders/water.wgsl" ) )"#),
                ("scripts/game.rhai", "fn start() { play_sound(\"audio/coin.ogg\"); let lvl = `levels/${n}.scn.ron`; }"),
                ("audio/coin.ogg", "ogg"),
                ("audio/Boom.ogg", "ogg"),
                ("shaders/water.wgsl", "#import my::noise::{fbm}\n@fragment fn fragment() {}"),
                ("shaders/lib/noise.wgsl", "#define_import_path my::noise\nfn fbm() {}"),
                ("shaders/unused.wgsl", "@fragment fn fragment() {}"),
                ("resources/levels/1.scn.ron", "()"),
                ("models/wolf.gltf", r#"{"images": [{"uri": "wolf_albedo.png"}], "buffers": [{"uri": "wolf.bin"}]}"#),
                ("models/wolf_albedo.png", "png"),
                ("models/wolf.bin", "bin"),
                ("models/wolf.gltf.rig.ron", "()"),
            ],
        );
        let scenes = vec!["scenes/main.scn.ron".to_string()];
        let always = vec!["resources".to_string()];
        let code = vec![("src/main.rs".to_string(), "assets.load(\"models/wolf.gltf\"); assets.load(\"audio/boom.ogg\");".to_string())];
        let p = plan(&input(&root, &scenes, &always, &code));
        assert_eq!(p.included["audio/coin.ogg"].reason, Reason::ReferencedBy("scripts/game.rhai".into()), "a script's string path");
        assert_eq!(p.included["shaders/lib/noise.wgsl"].reason, Reason::ReferencedBy("shaders/water.wgsl".into()), "an #import");
        assert_eq!(p.included["resources/levels/1.scn.ron"].reason, Reason::AlwaysIncluded("resources".into()));
        assert_eq!(p.included["models/wolf.gltf"].reason, Reason::GameCode("src/main.rs".into()));
        assert_eq!(p.included["audio/Boom.ogg"].reason, Reason::GameCode("src/main.rs".into()), "any case");
        assert_eq!(p.included["models/wolf_albedo.png"].reason, Reason::ReferencedBy("models/wolf.gltf".into()), "relative to the model");
        assert!(p.included.contains_key("models/wolf.bin"));
        assert_eq!(p.included["models/wolf.gltf.rig.ron"].reason, Reason::SideFileOf("models/wolf.gltf".into()));
        let left: Vec<&str> = p.excluded.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(left, ["shaders/unused.wgsl"]);
    }

    #[test]
    fn a_named_fbx_ships_its_imported_model_not_the_source() {
        let root = tree(
            "fbx",
            &[
                ("scenes/main.scn.ron", r#"( "x::Animator": ( controller: "animators/wolf.animator.ron" ) )"#),
                ("animators/wolf.animator.ron", r#"( states: [ ( name: "Run", clip: "models/wolf.fbx#run" ) ] )"#),
                ("models/wolf.fbx", "fbx"),
                ("models/wolf.fbx.import.ron", "()"),
                ("models/wolf.fbx.rig.ron", "()"),
                ("_imported/fbx/index.ron", r#"( models: { "models/wolf.fbx": "abc" } )"#),
                ("_imported/fbx/abc/model.glb", "glb"),
            ],
        );
        let scenes = vec!["scenes/main.scn.ron".to_string()];
        let p = plan(&input(&root, &scenes, &[], &[]));
        assert!(p.included.contains_key("_imported/fbx/abc/model.glb"), "{:?}", p.included.keys().collect::<Vec<_>>());
        assert!(p.included.contains_key("_imported/fbx/index.ron"));
        assert!(p.included.contains_key("models/wolf.fbx.rig.ron"));
        assert!(!p.included.contains_key("models/wolf.fbx") && !p.included.contains_key("models/wolf.fbx.import.ron"));
        assert!(p.excluded.iter().all(|(r, _)| !r.ends_with(".fbx") && !r.ends_with(".import.ron")), "authoring files are no build's");
    }

    #[test]
    fn a_build_folder_holds_what_the_plan_ships() {
        let root = tree("copy", &[("assets/scenes/a.scn.ron", "( p: \"textures/t.png\" )"), ("assets/textures/t.png", "png"), ("assets/textures/u.png", "u")]);
        let out = tree("copy_out", &[("assets/textures/old.png", "from an earlier build")]);
        let scenes = vec!["scenes/a.scn.ron".to_string()];
        let p = plan(&input(&root.join("assets"), &scenes, &[], &[]));
        copy_planned(&root.join("assets"), &out.join("assets"), &p).unwrap();
        assert_eq!(remove_stale(&out.join("assets"), &p), ["textures/old.png"]);
        assert!(out.join("assets/textures/t.png").is_file() && out.join("assets/scenes/a.scn.ron").is_file());
        assert!(!out.join("assets/textures/u.png").exists() && !out.join("assets/textures/old.png").exists());
    }

    #[test]
    fn missing_scenes_and_imports_are_reported() {
        let root = tree("missing", &[("scenes/a.scn.ron", "()")]);
        let scenes = vec!["scenes/a.scn.ron".to_string(), "scenes/gone.scn.ron".to_string()];
        let p = plan(&input(&root, &scenes, &[], &[]));
        assert_eq!(p.missing_scenes, ["scenes/gone.scn.ron"]);
        assert!(p.report_text("T", &scenes).contains("MISSING scene: scenes/gone.scn.ron"));
        assert_eq!(wgsl_imports("#import bevy_pbr::forward_io::VertexOutput"), ["bevy_pbr", "bevy_pbr::forward_io", "bevy_pbr::forward_io::VertexOutput"]);
        assert_eq!(size_text(1536), "1.5 KB");
    }
}
