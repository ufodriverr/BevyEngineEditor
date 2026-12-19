//! Errors in the project's source files, read from the log, one per file:
//!
//! * **Shaders:** Bevy's `failed to process shader` carries the place as
//!   `┌─ shaders/water.wgsl:25:5`. Bevy compiles a shader when something using
//!   it is drawn, and logs nothing when it compiles again.
//! * **Scripts:** the scripting plugin logs `scripts/door.rhai: update(): …
//!   (line 12, position 5)` once per error and Play (compile errors too).
//! * **Rust:** Recompile Game Code logs rustc's `error[E0308]: …` with
//!   `--> C:/game/crates/x/src/lib.rs:36:31` (made absolute by
//!   `game_build`); these are keyed by that absolute path ([`rust_key`]).
//!
//! The Code tab marks the line, the Inspector shows the error on the file and
//! on objects using it, and `editor.code_errors` lists them for the LLM. An
//! error lasts until its file is saved (the next compile / run reports again
//! if it is still wrong); script errors also go when Play starts, since the
//! new run reports them again.

use std::collections::BTreeMap;
use std::time::SystemTime;

use bevy::prelude::*;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Shader,
    Script,
    Rust,
}

impl ErrorKind {
    pub fn name(self) -> &'static str {
        match self {
            ErrorKind::Shader => "shader",
            ErrorKind::Script => "script",
            ErrorKind::Rust => "rust",
        }
    }

    /// "Doesn't compile" / "Error".
    pub fn headline(self) -> &'static str {
        match self {
            ErrorKind::Shader => "Doesn't compile",
            ErrorKind::Script => "Script error",
            ErrorKind::Rust => "Doesn't compile",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeError {
    pub kind: ErrorKind,
    /// 1-based.
    pub line: u32,
    pub column: u32,
    /// The error itself, e.g. ``expected `;`, found "let"`` or `update(): Variable not found: x`.
    pub message: String,
    /// The whole log message (with the source excerpt for shaders).
    pub details: String,
    /// The file's modification time when the error came (a later save clears it).
    mtime: Option<SystemTime>,
}

#[derive(Resource, Default, Debug)]
pub struct CodeErrors {
    /// By path relative to assets/, e.g. `shaders/water.wgsl`.
    pub by_file: BTreeMap<String, CodeError>,
    next_seq: u64,
    /// The source index's generation the errors were last checked against:
    /// a new one means it saw source files change (its own OS watch covers
    /// the project and every code folder, Rust included).
    index_generation: u64,
}

/// One parsed error: (asset path, kind, line, column, message).
pub type Parsed = (String, ErrorKind, u32, u32, String);

/// A shader compile error: `error: …` and `┌─ path:line:col`.
pub fn parse_shader(message: &str) -> Option<Parsed> {
    let at = message.find("┌─")?;
    let loc = message[at + "┌─".len()..].lines().next()?.trim();
    // `shaders/x.wgsl:25:5` (a Windows path has more colons: split from the right).
    let mut parts = loc.rsplitn(3, ':');
    let column = parts.next()?.trim().parse().ok()?;
    let line = parts.next()?.trim().parse().ok()?;
    let path = parts.next()?.trim().replace('\\', "/");
    // (A Shader Graph's line is one of its generated WGSL.)
    if !path.ends_with(".wgsl") && !path.ends_with(".shadergraph.ron") {
        return None;
    }
    let error = message
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("error:"))
        .map(|m| m.trim().to_string())
        .unwrap_or_else(|| message.lines().next().unwrap_or_default().trim().to_string());
    Some((path, ErrorKind::Shader, line, column, error))
}

/// A script error: `scripts/x.rhai: update(): … (line 12, position 5)`; the
/// first place is where it happened (later ones are the calls leading there).
pub fn parse_script(message: &str) -> Option<Parsed> {
    let first = message.lines().next()?;
    let end = first.find(".rhai: ")? + ".rhai".len();
    let path = first[..end].trim().replace('\\', "/");
    let rest = &first[end + 2..];
    let at = rest.find("(line ")?;
    let nums = &rest[at + "(line ".len()..];
    let line: u32 = nums.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    let column = nums
        .find("position ")
        .and_then(|p| nums[p + "position ".len()..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .unwrap_or(0);
    Some((path, ErrorKind::Script, line, column, rest[..at].trim().to_string()))
}

/// The key of a Rust file's error: its absolute path with `/`.
pub fn rust_key(path: &std::path::Path) -> String {
    editor_runtime::project::absolute(path).to_string_lossy().replace('\\', "/")
}

/// The first place a rendered rustc error or warning names, `--> <file>:36:31`:
/// (file as written, 1-based line, column). The Console opens it in the
/// external editor.
pub fn rust_location(message: &str) -> Option<(std::path::PathBuf, u32, u32)> {
    let loc = message.lines().find_map(|l| l.trim_start().strip_prefix("--> "))?.trim();
    // A Windows path has more colons: split from the right.
    let mut parts = loc.rsplitn(3, ':');
    let column = parts.next()?.trim().parse().ok()?;
    let line = parts.next()?.trim().parse().ok()?;
    Some((std::path::PathBuf::from(parts.next()?.trim()), line, column))
}

/// A Rust compile error: `error[E0308]: mismatched types` and
/// `--> <absolute path>.rs:36:31` (the first place rustc names).
pub fn parse_rust(message: &str) -> Option<Parsed> {
    let first = message.lines().next()?.trim();
    if !first.starts_with("error") {
        return None;
    }
    let (path, line, column) = rust_location(message)?;
    if !path.is_absolute() || path.extension().is_none_or(|e| e != "rs") {
        return None;
    }
    let path = path.as_path();
    let text = first.split_once("]: ").map(|(_, m)| m).or_else(|| first.strip_prefix("error: ")).unwrap_or(first);
    Some((rust_key(path), ErrorKind::Rust, line, column, text.to_string()))
}

fn mtime(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl CodeErrors {
    /// Drop errors whose file was saved (or deleted) since they came; an
    /// error newer than the save carries the file's new time and stays.
    fn drop_stale(&mut self, assets: &std::path::Path) {
        self.by_file.retain(|path, e| {
            let m = mtime(&assets.join(path));
            m.is_some() && m == e.mtime
        });
    }
}

/// The project's file watch reported changes (`file_watch::dispatch`, also
/// while playing): files the source index skips (`_` folders, ignored ones)
/// count too.
pub fn files_changed(world: &mut World) {
    let Some(assets) = world.resource::<crate::state::EditorState>().mode.assets_dir() else { return };
    if let Some(mut errs) = world.get_resource_mut::<CodeErrors>()
        && !errs.by_file.is_empty()
    {
        errs.drop_stale(&assets);
    }
}

/// Play started (`playmode::play`): the run reports its script errors again.
pub fn forget_script_errors(world: &mut World) {
    if let Some(mut errs) = world.get_resource_mut::<CodeErrors>() {
        errs.by_file.retain(|_, e| e.kind != ErrorKind::Script);
    }
}

/// The game's code compiled: rustc's errors are gone, whichever file fixed them.
pub fn forget_rust_errors(world: &mut World) {
    if let Some(mut errs) = world.get_resource_mut::<CodeErrors>() {
        errs.by_file.retain(|_, e| e.kind != ErrorKind::Rust);
    }
}

/// Every frame: read new log entries for errors (an in-memory queue, empty
/// most frames), and when the source index saw files change, drop errors
/// whose file was saved (or deleted) since they came.
pub fn collect(
    mut errs: ResMut<CodeErrors>,
    st: Res<crate::state::EditorState>,
    indexer: Option<Res<crate::source_index::SourceIndexer>>,
) {
    let Some(assets) = st.mode.assets_dir() else { return };
    let new = crate::log_capture::entries_since(errs.next_seq);
    if let Some(last) = new.last() {
        errs.next_seq = last.seq + 1;
    }
    let generation = indexer.and_then(|i| i.index()).map_or(0, |i| i.generation);
    if generation != errs.index_generation {
        errs.index_generation = generation;
        errs.drop_stale(&assets);
    }
    for e in new.iter().filter(|e| e.level <= bevy::log::tracing::Level::WARN) {
        if let Some((path, kind, line, column, message)) =
            parse_shader(&e.message).or_else(|| parse_script(&e.message)).or_else(|| parse_rust(&e.message))
        {
            let mtime = mtime(&assets.join(&path));
            errs.by_file.insert(path, CodeError { kind, line, column, message, details: e.message.clone(), mtime });
        }
    }
}

/// Lint warnings of every script under `assets` (see `editor_runtime::script_lint`).
fn script_warnings(assets: &std::path::Path) -> Vec<Value> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|x| x == "rhai") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(assets, &mut files);
    files.sort();
    let mut out = Vec::new();
    for file in files {
        let Ok(source) = std::fs::read_to_string(&file) else { continue };
        let rel = file.strip_prefix(assets).unwrap_or(&file).to_string_lossy().replace('\\', "/");
        for l in editor_runtime::script_lint::lint(&source) {
            out.push(json!({ "path": rel, "kind": "script", "line": l.line, "column": l.column, "message": l.message }));
        }
    }
    out
}

/// `editor.code_errors`: the shaders and scripts with an error, and scripts'
/// lint warnings.
pub fn m_code_errors(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    let errors: Vec<Value> = world
        .get_resource::<CodeErrors>()
        .map(|e| {
            e.by_file
                .iter()
                .map(|(path, e)| {
                    json!({ "path": path, "kind": e.kind.name(), "line": e.line, "column": e.column, "message": e.message, "details": e.details })
                })
                .collect()
        })
        .unwrap_or_default();
    let warnings = world
        .get_resource::<crate::state::EditorState>()
        .and_then(|st| st.mode.assets_dir())
        .map(|assets| script_warnings(&assets))
        .unwrap_or_default();
    Ok(json!({ "count": errors.len(), "errors": errors, "warnings": warnings }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHADER_LOG: &str = "failed to process shader error:\nerror: expected `;`, found \"let\"\n   ┌─ shaders/_err_test.wgsl:25:5\n   │\n25 │     let along = p.y;\n   │     ^^^ expected `;`\n";

    #[test]
    fn reads_shader_errors() {
        assert_eq!(parse_shader(SHADER_LOG), Some(("shaders/_err_test.wgsl".into(), ErrorKind::Shader, 25, 5, "expected `;`, found \"let\"".into())));
        let win = SHADER_LOG.replace("shaders/_err_test.wgsl", r"C:\game\assets\shaders\x.wgsl");
        assert_eq!(parse_shader(&win).map(|p| (p.0, p.2)), Some(("C:/game/assets/shaders/x.wgsl".into(), 25)));
        assert_eq!(parse_shader("error: something else\n   ┌─ src/main.rs:3:1"), None, "only shaders");
        assert_eq!(parse_shader("failed to process shader: no location"), None);
    }

    #[test]
    fn reads_rust_errors() {
        let file = std::env::temp_dir().join("game").join("src").join("log.rs");
        let msg = format!(
            "error[E0308]: mismatched types\n  --> {}:36:31\n   |\n36 | fn x() -> u32 {{ \"a\" }}",
            file.display()
        );
        let parsed = parse_rust(&msg).expect("parsed");
        assert_eq!((parsed.1, parsed.2, parsed.3, parsed.4.as_str()), (ErrorKind::Rust, 36, 31, "mismatched types"));
        assert_eq!(parsed.0, rust_key(&file));
        assert!(parsed.0.ends_with("game/src/log.rs") && !parsed.0.contains('\\'));
        assert_eq!(parse_rust("error: x\n  --> src/lib.rs:1:1"), None, "relative paths aren't resolved here");
        assert_eq!(parse_rust(&msg.replace("error[E0308]", "warning")), None, "only errors");
    }

    #[test]
    fn reads_rust_locations() {
        let file = std::env::temp_dir().join("game").join("src").join("log.rs");
        let warning = format!("warning: unused variable: `x`\n  --> {}:7:9\n   |", file.display());
        assert_eq!(rust_location(&warning), Some((file, 7, 9)), "warnings too");
        assert_eq!(rust_location("error: x\n  --> src/lib.rs:1:2"), Some(("src/lib.rs".into(), 1, 2)));
        assert_eq!(rust_location("error: could not compile `game`"), None);
    }

    #[test]
    fn reads_script_errors() {
        let runtime = "scripts/door.rhai: update(): Variable not found: spead (line 12, position 20) in call to function 'open' (line 30, position 5)";
        assert_eq!(
            parse_script(runtime),
            Some(("scripts/door.rhai".into(), ErrorKind::Script, 12, 20, "update(): Variable not found: spead".into())),
            "the first place is where it happened"
        );
        let compile = "scripts/a.rhai: Expecting ')' to close the parameters list of function 'update' (line 1, position 13)";
        assert_eq!(parse_script(compile).map(|p| (p.2, p.3)), Some((1, 13)));
        assert_eq!(parse_script("scripts/a.rhai: no place given"), None);
        assert_eq!(parse_script("Reloaded scripts/a.rhai"), None);
    }
}
