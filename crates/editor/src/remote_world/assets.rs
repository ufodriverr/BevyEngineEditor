//! `editor.list_assets`.

use super::*;

pub fn asset_kind(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".scn.ron") {
        return "scene";
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "glb" | "gltf" | "obj" | "fbx" => "model",
        "png" | "jpg" | "jpeg" | "ktx2" | "hdr" | "exr" | "tga" | "bmp" | "webp" | "dds" | "basis" => "texture",
        "ogg" | "wav" | "mp3" | "flac" => "audio",
        "rhai" | "lua" | "js" => "script",
        "wgsl" | "glsl" | "vert" | "frag" => "shader",
        "ttf" | "otf" => "font",
        "ron" | "json" | "toml" | "yaml" | "yml" | "txt" | "csv" => "data",
        "bin" => "model_data",
        _ => "other",
    }
}

pub fn m_list_assets(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let root = require_project(world).and_then(|_| crate::project_ops::assets_dir(world))?;
    let sub = p_str(&params, "dir").map(|s| s.replace('\\', "/").trim_matches('/').to_string()).unwrap_or_default();
    if sub.split('/').any(|s| s == "..") {
        return Err("'dir' must stay inside assets/ (no '..')".into());
    }
    let start = if sub.is_empty() { root.clone() } else { root.join(&sub) };
    if !start.is_dir() {
        let top: Vec<String> = std::fs::read_dir(&root)
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        return Err(format!("no folder '{sub}' in assets/. Top-level folders: {}", top.join(", ")));
    }
    const MAX: usize = 5000;
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut stack = vec![start];
    let mut truncated = false;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            if out.len() >= MAX {
                truncated = true;
                break;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(rel) = path.strip_prefix(&root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                out.push((rel.clone(), json!({ "path": rel, "kind": "folder" })));
                stack.push(path);
            } else {
                let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push((rel.clone(), json!({ "path": rel, "kind": asset_kind(&rel), "bytes": bytes })));
            }
        }
    }
    if truncated {
        warn!("editor.list_assets: more than {MAX} entries; output truncated");
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Value::Array(out.into_iter().map(|(_, v)| v).collect()))
}
