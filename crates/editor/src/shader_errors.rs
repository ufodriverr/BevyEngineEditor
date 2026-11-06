//! Shader compile errors, read from Bevy's log: a `failed to process shader`
//! error carries the place as `┌─ shaders/water.wgsl:25:5`. The Code tab marks
//! that line, the Inspector shows the error on the shader file and on objects
//! using it, and `editor.shader_errors` lists them for the LLM.
//!
//! Bevy logs nothing when a shader compiles again, so an error lasts until its
//! file is saved: the next compile reports again if it is still broken.

use std::collections::BTreeMap;
use std::time::SystemTime;

use bevy::prelude::*;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderError {
    /// 1-based.
    pub line: u32,
    pub column: u32,
    /// The error itself, e.g. ``expected `;`, found "let"``.
    pub message: String,
    /// The whole log message, with the source excerpt.
    pub details: String,
    /// The file's modification time when the error came (a later save clears it).
    mtime: Option<SystemTime>,
}

#[derive(Resource, Default, Debug)]
pub struct ShaderErrors {
    /// By path relative to assets/, e.g. `shaders/water.wgsl`.
    pub by_file: BTreeMap<String, ShaderError>,
    next_seq: u64,
    checked: f64,
}

/// (asset path, line, column, error) when `message` is a shader compile error.
pub fn parse(message: &str) -> Option<(String, u32, u32, String)> {
    let at = message.find("┌─")?;
    let loc = message[at + "┌─".len()..].lines().next()?.trim();
    // `shaders/x.wgsl:25:5` (a Windows path has more colons: split from the right).
    let mut parts = loc.rsplitn(3, ':');
    let column = parts.next()?.trim().parse().ok()?;
    let line = parts.next()?.trim().parse().ok()?;
    let path = parts.next()?.trim().replace('\\', "/");
    if !path.ends_with(".wgsl") {
        return None;
    }
    let error = message
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("error:"))
        .map(|m| m.trim().to_string())
        .unwrap_or_else(|| message.lines().next().unwrap_or_default().trim().to_string());
    Some((path, line, column, error))
}

fn mtime(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Read new log entries for shader errors and drop the errors of saved files (4 times a second).
pub fn collect(mut errs: ResMut<ShaderErrors>, st: Res<crate::state::EditorState>, time: Res<Time<Real>>) {
    let now = time.elapsed_secs_f64();
    if now - errs.checked < 0.25 {
        return;
    }
    errs.checked = now;
    let Some(assets) = st.mode.assets_dir() else { return };
    let new = crate::log_capture::entries_since(errs.next_seq);
    if let Some(last) = new.last() {
        errs.next_seq = last.seq + 1;
    }
    // Saved (or deleted) since the error: it is stale.
    errs.by_file.retain(|path, e| {
        let m = mtime(&assets.join(path));
        m.is_some() && m == e.mtime
    });
    for e in new.iter().filter(|e| e.level <= bevy::log::tracing::Level::WARN) {
        if let Some((path, line, column, message)) = parse(&e.message) {
            let mtime = mtime(&assets.join(&path));
            errs.by_file.insert(path, ShaderError { line, column, message, details: e.message.clone(), mtime });
        }
    }
}

/// `editor.shader_errors`: the shaders that don't compile.
pub fn m_shader_errors(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    let errors: Vec<Value> = world
        .get_resource::<ShaderErrors>()
        .map(|e| {
            e.by_file
                .iter()
                .map(|(path, e)| json!({ "path": path, "line": e.line, "column": e.column, "message": e.message, "details": e.details }))
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({ "count": errors.len(), "errors": errors }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "failed to process shader error:\nerror: expected `;`, found \"let\"\n   ┌─ shaders/_err_test.wgsl:25:5\n   │\n25 │     let along = p.y;\n   │     ^^^ expected `;`\n";

    #[test]
    fn reads_the_place_and_the_error() {
        assert_eq!(parse(LOG), Some(("shaders/_err_test.wgsl".into(), 25, 5, "expected `;`, found \"let\"".into())));
        let win = LOG.replace("shaders/_err_test.wgsl", r"C:\game\assets\shaders\x.wgsl");
        assert_eq!(parse(&win).map(|p| (p.0, p.1)), Some(("C:/game/assets/shaders/x.wgsl".into(), 25)));
        assert_eq!(parse("error: something else\n   ┌─ src/main.rs:3:1"), None, "only shaders");
        assert_eq!(parse("failed to process shader: no location"), None);
    }
}
