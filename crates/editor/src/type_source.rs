//! Where a type is defined when the source index doesn't have it: Bevy's
//! and other dependencies' types in Cargo's registry, the editor's own and
//! the workspace games' crates in the editor's source checkout. The
//! Inspector's 📄 and `editor.type_source` fall back to it, so any
//! component's source opens (read-only in the Code tab), Bevy's included,
//! which Unity can't show for its engine.
//!
//! A reflected type path names its defining module
//! (`bevy_post_process::effect_stack::vignette::Vignette`), so the file is
//! `src/effect_stack/vignette.rs` (or `.../vignette/mod.rs`) of the crate's
//! folder; inline modules and macro-made types fall back to a scan of the
//! crate's files. Results are cached per type in [`TypeSources`].

use std::path::{Path, PathBuf};

use bevy::platform::collections::HashMap;
use bevy::prelude::*;

/// The editor's workspace when it runs from a source checkout (where it was
/// built); its crates and games are found there.
const WORKSPACE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Crate folders (name with `_` → folder) and the definitions found so far.
#[derive(Resource, Default)]
pub struct TypeSources {
    crates: Option<HashMap<String, PathBuf>>,
    found: HashMap<String, Option<(PathBuf, usize)>>,
}

impl TypeSources {
    /// The file and 1-based line defining `type_path` (cached).
    pub fn locate(&mut self, type_path: &str) -> Option<(PathBuf, usize)> {
        if let Some(hit) = self.found.get(type_path) {
            return hit.clone();
        }
        let crates = self.crates.get_or_insert_with(crate_dirs);
        let hit = locate_in(crates, type_path);
        self.found.insert(type_path.to_string(), hit.clone());
        hit
    }

    /// Whether `path` is a Rust file inside a crate folder known here (so
    /// `editor.read_source` may read it).
    pub fn is_crate_source(&mut self, path: &Path) -> bool {
        let crates = self.crates.get_or_insert_with(crate_dirs);
        path.extension().is_some_and(|e| e == "rs") && crates.values().any(|dir| path.starts_with(dir))
    }
}

/// Where `type_path` is defined: the type, else its generic arguments
/// (`Handle<Image>` → `Image` when `Handle` can't be found).
fn locate_in(crates: &HashMap<String, PathBuf>, type_path: &str) -> Option<(PathBuf, usize)> {
    let base = type_path.split('<').next().unwrap_or(type_path).trim();
    let mut parts: Vec<&str> = base.split("::").collect();
    let name = parts.pop()?;
    if let Some((krate, modules)) = parts.split_first()
        && let Some(dir) = crates.get(*krate)
        && let Some(hit) = find_in_crate(dir, modules, name)
    {
        return Some(hit);
    }
    let (a, z) = (type_path.find('<')?, type_path.rfind('>')?);
    (z > a).then(|| type_path[a + 1..z].split(',').find_map(|p| locate_in(crates, p.trim())))?
}

fn find_in_crate(dir: &Path, modules: &[&str], name: &str) -> Option<(PathBuf, usize)> {
    let src = dir.join("src");
    let files = match modules.split_last() {
        None => vec![src.join("lib.rs")],
        Some((last, parents)) => {
            let dir = parents.iter().fold(src.clone(), |d, m| d.join(m));
            vec![dir.join(format!("{last}.rs")), dir.join(last).join("mod.rs")]
        }
    };
    for f in files {
        if let Some(line) = definition_line(&f, name) {
            return Some((f, line));
        }
    }
    // Inline modules and types made by macros: the crate's other files.
    let mut stack = vec![src];
    let mut seen = 0;
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "rs") {
                seen += 1;
                if seen > 3000 {
                    return None;
                }
                if let Some(line) = definition_line(&p, name) {
                    return Some((p, line));
                }
            }
        }
    }
    None
}

/// The 1-based line of `struct / enum / type / trait / union <name>` in a file.
pub fn definition_line(file: &Path, name: &str) -> Option<usize> {
    let text = std::fs::read_to_string(file).ok()?;
    definition_line_in(&text, name)
}

fn definition_line_in(text: &str, name: &str) -> Option<usize> {
    for (i, line) in text.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        for kw in ["struct ", "enum ", "type ", "trait ", "union "] {
            let mut from = 0;
            while let Some(at) = code[from..].find(kw) {
                let start = from + at;
                from = start + kw.len();
                let word_start = start == 0 || !code[..start].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                let rest = &code[from..];
                let named = rest.strip_prefix(name).is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric() || c == '_'));
                if word_start && named {
                    return Some(i + 1);
                }
            }
        }
    }
    None
}

/// Crate folders by crate name: the workspace's own crates (when the editor
/// runs from its checkout) and Cargo's registry (the version in the
/// workspace's Cargo.lock, else the newest there).
fn crate_dirs() -> HashMap<String, PathBuf> {
    let mut out = HashMap::default();
    let workspace = editor_runtime::project::absolute(Path::new(WORKSPACE));
    let locked = locked_versions(&workspace.join("Cargo.lock"));
    let mut registry: HashMap<String, Vec<(String, PathBuf)>> = HashMap::default();
    for index in read_dirs(&cargo_home().join("registry").join("src")) {
        for dir in read_dirs(&index) {
            let Some(folder) = dir.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
            // "bevy_post_process-0.19.1": the version starts after the last '-' before a digit.
            let Some(split) = folder.char_indices().filter(|(i, c)| *c == '-' && folder[i + 1..].starts_with(|d: char| d.is_ascii_digit())).map(|(i, _)| i).last() else {
                continue;
            };
            let (package, version) = (&folder[..split], &folder[split + 1..]);
            registry.entry(package.replace('-', "_")).or_default().push((version.to_string(), dir.clone()));
        }
    }
    for (krate, mut versions) in registry {
        let pick = locked
            .get(&krate)
            .and_then(|v| versions.iter().position(|(have, _)| have == v))
            .unwrap_or_else(|| {
                versions.sort_by_key(|(v, _)| version_key(v));
                versions.len() - 1
            });
        out.insert(krate, versions.swap_remove(pick).1);
    }
    // The workspace's crates win over a registry crate of the same name.
    for pattern in [&["crates"][..], &["games", "*", "crates"][..]] {
        let mut dirs = vec![workspace.clone()];
        for part in pattern {
            dirs = if *part == "*" { dirs.iter().flat_map(|d| read_dirs(d)).collect() } else { dirs.iter().map(|d| d.join(part)).collect() };
        }
        for dir in dirs.iter().flat_map(|d| read_dirs(d)) {
            if let Some(name) = package_name(&dir.join("Cargo.toml")) {
                out.insert(name.replace('-', "_"), dir);
            }
        }
    }
    out
}

fn read_dirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
}

fn cargo_home() -> PathBuf {
    std::env::var_os("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
        PathBuf::from(home).join(".cargo")
    })
}

/// `[lib] name`, else `[package] name`, of a Cargo.toml.
fn package_name(manifest: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let mut section = "";
    let (mut package, mut lib) = (None, None);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
        } else if let Some(v) = line.strip_prefix("name").map(str::trim_start).and_then(|r| r.strip_prefix('=')) {
            let v = v.trim().trim_matches('"').to_string();
            match section {
                "[package]" => package = Some(v),
                "[lib]" => lib = Some(v),
                _ => {}
            }
        }
    }
    lib.or(package)
}

/// Crate name → version from a Cargo.lock.
fn locked_versions(lock: &Path) -> HashMap<String, String> {
    let mut out = HashMap::default();
    let Ok(text) = std::fs::read_to_string(lock) else { return out };
    let mut name = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("name = ") {
            name = Some(v.trim_matches('"').replace('-', "_"));
        } else if let (Some(v), Some(n)) = (line.strip_prefix("version = "), name.take()) {
            out.insert(n, v.trim_matches('"').to_string());
        }
    }
    out
}

/// "0.19.1" → [0, 19, 1] (pre-release text sorts as 0).
fn version_key(v: &str) -> Vec<u64> {
    v.split(['.', '-', '+']).map(|p| p.parse().unwrap_or(0)).collect()
}

/// `editor.type_source`: where a type is defined (a type path, or the short
/// name of a registered type), from the index or the crate folders.
pub fn m_type_source(world: &mut World, params: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let ty = crate::remote::p_str(&params, "type").ok_or("missing 'type' (e.g. 'Vignette' or 'bevy_camera::camera::Camera')")?;
    let path = {
        let registry = world.resource::<AppTypeRegistry>().read();
        registry
            .get_with_type_path(&ty)
            .or_else(|| registry.get_with_short_type_path(&ty))
            .map(|r| r.type_info().type_path().to_string())
            .unwrap_or(ty.clone())
    };
    if let Some(index) = crate::ui::code::index(world)
        && let Some(sym) = crate::ui::code::lookup_type(&index, &path)
    {
        let file = index.file(sym);
        return Ok(serde_json::json!({ "type": path, "path": file.path.display().to_string(), "line": sym.line, "origin": "indexed" }));
    }
    let hit = world.get_resource_or_insert_with(TypeSources::default).locate(&path);
    let (file, line) = hit.ok_or_else(|| format!("no source found for {path} (not in the indexed code, Cargo's registry or the editor's workspace)"))?;
    Ok(serde_json::json!({ "type": path, "path": file.display().to_string(), "line": line, "origin": "crate" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_definition_line() {
        let src = "// struct Vignette in a comment\nuse x;\npub struct VignetteUniform {}\n#[derive(Component)]\npub struct Vignette {\n";
        assert_eq!(definition_line_in(src, "Vignette"), Some(5));
        assert_eq!(definition_line_in("pub(crate) enum Mode { A }", "Mode"), Some(1));
        assert_eq!(definition_line_in("let unstructured = 1;", "ured"), None);
    }

    #[test]
    fn bevy_and_workspace_types_are_found() {
        let mut sources = TypeSources::default();
        // The editor's own component (its workspace is where it was built).
        let (file, line) = sources.locate("editor_runtime::components::GameCamera").expect("workspace crate");
        assert!(file.ends_with("components.rs") && line > 1, "{file:?}");
        // Bevy's, in Cargo's registry (generic arguments are tried too).
        let (file, _) = sources.locate("bevy_camera::camera::Camera").expect("bevy in the registry");
        assert!(file.to_string_lossy().contains("bevy_camera-0.19"), "{file:?}");
        assert!(sources.is_crate_source(&file));
        let (file, _) = sources.locate("nowhere::Handle<bevy_camera::camera::Camera>").expect("the argument");
        assert!(file.to_string_lossy().contains("bevy_camera"));
        assert_eq!(sources.locate("no_such_crate::Thing"), None);
    }
}
