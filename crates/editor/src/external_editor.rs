//! The external code editor and the user's own editor preferences, like
//! Unity's Preferences > External Tools > External Script Editor.
//!
//! The preferences belong to the user, not to a project: one small file,
//! `%APPDATA%/BevyEditor/preferences.ron` on Windows
//! (`~/.config/BevyEditor/preferences.ron` elsewhere), read at start-up into
//! [`Preferences`] and written whenever a preference changes (Edit >
//! Preferences…, `editor.preferences`). Auto Recompile goes to the game code
//! at start-up and on every change ([`crate::game_build::set_auto_recompile`]).
//!
//! [`open_file`] opens a file at a line and column: Visual Studio Code and
//! Cursor with `-g file:line:column`, the system's default app for the file
//! type, or a custom command line with `{file}`, `{line}`, `{column}` and
//! `{project}` in it. [`open_project`] opens the project's folder (Unity's
//! Assets > Open C# Project). Programs start without a console window.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::state::EditorState;

/// Which program opens the project's code.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExternalEditor {
    /// Visual Studio Code (`code`).
    #[default]
    VsCode,
    /// Cursor (`cursor`).
    Cursor,
    /// Whatever the system opens the file type with.
    SystemDefault,
    /// A command line: `{file}`, `{line}`, `{column}` and `{project}` are
    /// replaced, double quotes group words; without `{file}` the file is
    /// added at the end.
    Custom { command: String },
}

impl ExternalEditor {
    /// The names `editor.preferences` uses, in [`Self::name`]'s order.
    pub const NAMES: [&'static str; 4] = ["vscode", "cursor", "system_default", "custom"];

    pub fn name(&self) -> &'static str {
        match self {
            ExternalEditor::VsCode => "vscode",
            ExternalEditor::Cursor => "cursor",
            ExternalEditor::SystemDefault => "system_default",
            ExternalEditor::Custom { .. } => "custom",
        }
    }

    /// What the Preferences window shows.
    pub fn label(&self) -> &'static str {
        match self {
            ExternalEditor::VsCode => "Visual Studio Code",
            ExternalEditor::Cursor => "Cursor",
            ExternalEditor::SystemDefault => "System default app",
            ExternalEditor::Custom { .. } => "Custom command",
        }
    }

    /// From an `editor.preferences` name; `custom` needs its command line.
    pub fn from_name(name: &str, custom_command: Option<String>) -> Result<Self, String> {
        match name {
            "vscode" => Ok(ExternalEditor::VsCode),
            "cursor" => Ok(ExternalEditor::Cursor),
            "system_default" => Ok(ExternalEditor::SystemDefault),
            "custom" => {
                let command = custom_command
                    .filter(|c| !c.trim().is_empty())
                    .ok_or("external_editor 'custom' needs custom_command, e.g. 'nvim-qt +{line} {file}'")?;
                Ok(ExternalEditor::Custom { command })
            }
            other => Err(format!("unknown external_editor '{other}' (one of {})", Self::NAMES.join(", "))),
        }
    }
}

// ---------------------------------------------------------------------------
// The preferences file
// ---------------------------------------------------------------------------

/// The user's editor preferences (every project).
#[derive(Resource, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// External Tools > External Script Editor.
    pub external_editor: ExternalEditor,
    /// Scripts > Auto Recompile: the game code compiles by itself when a code
    /// file changes (`game_build::GameCode::auto_recompile`). Off by default:
    /// the toolbar's Recompile is pressed when the code is ready.
    pub auto_recompile: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { external_editor: ExternalEditor::VsCode, auto_recompile: false }
    }
}

/// The user's own editor folder: `%APPDATA%/BevyEditor` on Windows,
/// `~/.config/BevyEditor` elsewhere. It holds the preferences, the recent
/// projects (`project_hub.rs`) and the attached editor's sessions
/// (`session.rs`). None when neither APPDATA nor HOME is set.
pub fn user_config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("BevyEditor"))
}

/// `%APPDATA%/BevyEditor/preferences.ron` on Windows,
/// `~/.config/BevyEditor/preferences.ron` elsewhere ([`user_config_dir`]).
pub fn preferences_file() -> Option<PathBuf> {
    Some(user_config_dir()?.join("preferences.ron"))
}

impl Preferences {
    /// The saved preferences; the defaults without a file (or with an
    /// unreadable one, with a warning).
    pub fn load() -> Self {
        preferences_file().map(|file| Self::load_from(&file)).unwrap_or_default()
    }

    fn load_from(file: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(file) else { return Self::default() };
        ron::from_str(&text).unwrap_or_else(|e| {
            warn!("ignoring unreadable preferences {}: {e}", file.display());
            Self::default()
        })
    }

    /// Write the preferences file.
    pub fn save(&self) -> Result<(), String> {
        let file = preferences_file().ok_or("no folder for the preferences (neither APPDATA nor HOME is set)")?;
        self.save_to(&file)
    }

    fn save_to(&self, file: &Path) -> Result<(), String> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(file, text).map_err(|e| format!("{}: {e}", file.display()))
    }
}

/// Startup: the saved Auto Recompile goes to the game code (before
/// `game_build::check_on_start`, which may start the first build).
pub fn apply_at_startup(world: &mut World) {
    let on = world.resource::<Preferences>().auto_recompile;
    crate::game_build::set_auto_recompile(world, on);
}

/// Choose the External Script Editor (saved at once).
pub fn set_external_editor(world: &mut World, editor: ExternalEditor) -> Result<(), String> {
    let mut prefs = world.resource_mut::<Preferences>();
    prefs.external_editor = editor;
    prefs.save()
}

/// Auto Recompile on or off: saved, and applied to the game code now (on
/// with changed code waiting, it compiles).
pub fn set_auto_recompile(world: &mut World, on: bool) -> Result<(), String> {
    world.resource_mut::<Preferences>().auto_recompile = on;
    crate::game_build::set_auto_recompile(world, on);
    world.resource::<Preferences>().save()
}

// ---------------------------------------------------------------------------
// Opening files and the project
// ---------------------------------------------------------------------------

fn chosen(world: &World) -> ExternalEditor {
    world.get_resource::<Preferences>().map(|p| p.external_editor.clone()).unwrap_or_default()
}

/// Open `path` at a 1-based line and column (0: the first) in the External
/// Script Editor; returns the status text.
pub fn open_file(world: &World, path: &Path, line: u32, column: u32) -> String {
    let project = world.get_resource::<EditorState>().and_then(|s| s.mode.project_dir().cloned());
    open_file_with(&chosen(world), project.as_deref(), path, line, column)
}

/// [`open_file`] with a given editor (and the project folder for `{project}`).
pub fn open_file_with(editor: &ExternalEditor, project: Option<&Path>, path: &Path, line: u32, column: u32) -> String {
    let (line, column) = (line.max(1), column.max(1));
    match editor {
        ExternalEditor::VsCode | ExternalEditor::Cursor => {
            let target = format!("{}:{line}:{column}", path.display());
            let Some(program) = find_editor(editor) else {
                crate::project_ops::open_in_file_manager(path);
                return format!(
                    "{} was not found ({}): opened {} with the default app",
                    editor.label(),
                    not_found_hint(editor),
                    path.display()
                );
            };
            match spawn_quiet(&program, [OsString::from("-g"), OsString::from(&target)]) {
                Ok(()) => format!("Opened {target} in {}", editor.label()),
                Err(e) => format!("Could not start {}: {e}", program.display()),
            }
        }
        ExternalEditor::SystemDefault => {
            crate::project_ops::open_in_file_manager(path);
            format!("Opened {} with the default app", path.display())
        }
        ExternalEditor::Custom { command } => run_custom(command, path, line, column, project),
    }
}

/// Assets > Open Rust Project: the project's folder in the External Script
/// Editor (`code <project>`); returns the status text.
pub fn open_project(world: &World) -> String {
    let Some(project) = world.get_resource::<EditorState>().and_then(|s| s.mode.project_dir().cloned()) else {
        return "No project is open".into();
    };
    open_project_with(&chosen(world), &project)
}

/// [`open_project`] with a given editor.
pub fn open_project_with(editor: &ExternalEditor, project: &Path) -> String {
    match editor {
        ExternalEditor::VsCode | ExternalEditor::Cursor => {
            let Some(program) = find_editor(editor) else {
                crate::project_ops::open_in_file_manager(project);
                return format!(
                    "{} was not found ({}): opened the project folder {}",
                    editor.label(),
                    not_found_hint(editor),
                    project.display()
                );
            };
            match spawn_quiet(&program, [project.as_os_str().to_os_string()]) {
                Ok(()) => format!("Opened the project {} in {}", project.display(), editor.label()),
                Err(e) => format!("Could not start {}: {e}", program.display()),
            }
        }
        ExternalEditor::SystemDefault => {
            crate::project_ops::open_in_file_manager(project);
            format!("Opened the project folder {}", project.display())
        }
        // `{file}` is the folder too.
        ExternalEditor::Custom { command } => run_custom(command, project, 1, 1, Some(project)),
    }
}

fn not_found_hint(editor: &ExternalEditor) -> &'static str {
    match editor {
        ExternalEditor::Cursor => "no `cursor` command on PATH",
        _ => "no `code` command on PATH",
    }
}

fn run_custom(command: &str, file: &Path, line: u32, column: u32, project: Option<&Path>) -> String {
    let words = match custom_command_args(command, file, line, column, project) {
        Ok(words) => words,
        Err(e) => return format!("External Script Editor: {e} (Edit > Preferences)"),
    };
    let Some((program, args)) = words.split_first() else { return "External Script Editor: the command is empty".into() };
    let program = resolve_program(program);
    match spawn_quiet(&program, args.iter().map(OsString::from)) {
        Ok(()) => format!("Opened {} with {}", file.display(), program.display()),
        Err(e) => format!("Could not start the External Script Editor {}: {e}", program.display()),
    }
}

/// A custom command line as program and arguments: split into words first
/// (double quotes group words and are dropped), then the placeholders are
/// replaced in each word, so a path with spaces stays one argument. Without
/// `{file}` the file is added at the end. `{project}` without a project is
/// the file's folder.
pub fn custom_command_args(
    command: &str,
    file: &Path,
    line: u32,
    column: u32,
    project: Option<&Path>,
) -> Result<Vec<String>, String> {
    let words = split_command_line(command)?;
    if words.is_empty() {
        return Err("the custom command is empty".into());
    }
    let file_text = file.display().to_string();
    let project_text = project.or_else(|| file.parent()).map(|p| p.display().to_string()).unwrap_or_default();
    let (line_text, column_text) = (line.to_string(), column.to_string());
    let values: [(&str, &str); 4] = [
        ("{file}", file_text.as_str()),
        ("{line}", line_text.as_str()),
        ("{column}", column_text.as_str()),
        ("{project}", project_text.as_str()),
    ];
    let names_file = words.iter().any(|w| w.contains("{file}"));
    let mut out: Vec<String> = words.iter().map(|w| expand(w, &values)).collect();
    if !names_file {
        out.push(file_text);
    }
    Ok(out)
}

/// Replace the placeholders in one pass (a replaced value is not looked at again).
fn expand(word: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(word.len());
    let mut rest = word;
    while !rest.is_empty() {
        match values.iter().find(|(key, _)| rest.starts_with(key)) {
            Some((key, value)) => {
                out.push_str(value);
                rest = &rest[key.len()..];
            }
            None => {
                let c = rest.chars().next().unwrap_or_default();
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// Where the splitter is in a command line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Split {
    Between,
    InWord,
    InQuotes,
}

/// Words separated by spaces; `"…"` is part of a word, spaces included.
fn split_command_line(command: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut at = Split::Between;
    for c in command.chars() {
        at = match (at, c) {
            (Split::InQuotes, '"') => Split::InWord,
            (Split::InQuotes, c) => {
                word.push(c);
                Split::InQuotes
            }
            (_, '"') => Split::InQuotes,
            (Split::Between, c) if c.is_whitespace() => Split::Between,
            (Split::InWord, c) if c.is_whitespace() => {
                words.push(std::mem::take(&mut word));
                Split::Between
            }
            (_, c) => {
                word.push(c);
                Split::InWord
            }
        };
    }
    match at {
        Split::InQuotes => Err("the custom command has an unclosed \"".into()),
        Split::InWord => {
            words.push(word);
            Ok(words)
        }
        Split::Between => Ok(words),
    }
}

/// A custom command's program: a bare name like `code` on Windows is looked
/// up on PATH with `.exe`, `.cmd` and `.bat` (Windows itself only tries
/// `.exe`); anything else is used as written.
fn resolve_program(program: &str) -> PathBuf {
    let as_written = PathBuf::from(program);
    let bare = as_written.components().count() == 1 && as_written.extension().is_none();
    if !(cfg!(windows) && bare) {
        return as_written;
    }
    let names: Vec<String> = ["exe", "cmd", "bat"].iter().map(|ext| format!("{program}.{ext}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    find_in(std::env::var_os("PATH").as_deref(), &names, &[]).unwrap_or(as_written)
}

// ---------------------------------------------------------------------------
// Finding VS Code and Cursor
// ---------------------------------------------------------------------------

#[cfg(windows)]
const VSCODE_NAMES: &[&str] = &["code.cmd", "code.exe"];
#[cfg(not(windows))]
const VSCODE_NAMES: &[&str] = &["code"];
#[cfg(windows)]
const CURSOR_NAMES: &[&str] = &["cursor.cmd", "cursor.exe"];
#[cfg(not(windows))]
const CURSOR_NAMES: &[&str] = &["cursor"];

/// Where the installers put the command when it is not on PATH (Windows,
/// per-user installs under `%LOCALAPPDATA%/Programs`).
fn install_dirs(editor: &ExternalEditor) -> Vec<PathBuf> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let Some(programs) = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Programs")) else {
        return Vec::new();
    };
    match editor {
        ExternalEditor::VsCode => vec![programs.join("Microsoft VS Code").join("bin")],
        ExternalEditor::Cursor => vec![programs.join("cursor").join("resources").join("app").join("bin")],
        _ => Vec::new(),
    }
}

/// The command that starts VS Code or Cursor (None for the other choices,
/// or when it is not installed).
pub fn find_editor(editor: &ExternalEditor) -> Option<PathBuf> {
    let names = match editor {
        ExternalEditor::VsCode => VSCODE_NAMES,
        ExternalEditor::Cursor => CURSOR_NAMES,
        ExternalEditor::SystemDefault | ExternalEditor::Custom { .. } => return None,
    };
    find_in(std::env::var_os("PATH").as_deref(), names, &install_dirs(editor))
}

/// VS Code's `code` command.
pub fn find_vscode() -> Option<PathBuf> {
    find_editor(&ExternalEditor::VsCode)
}

/// Cursor's `cursor` command.
pub fn find_cursor() -> Option<PathBuf> {
    find_editor(&ExternalEditor::Cursor)
}

/// The first of `names` in a folder of `path_var` (a PATH value), then in `extra_dirs`.
fn find_in(path_var: Option<&OsStr>, names: &[&str], extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = path_var.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    dirs.iter().chain(extra_dirs).flat_map(|dir| names.iter().map(move |n| dir.join(n))).find(|p| p.is_file())
}

/// Start a program without waiting for it, and without a console window of
/// its own on Windows (`code.cmd` would otherwise flash one).
fn spawn_quiet(program: &Path, args: impl IntoIterator<Item = OsString>) -> std::io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW.
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn().map(|_child| ())
}

// ---------------------------------------------------------------------------
// Remote API
// ---------------------------------------------------------------------------

fn preferences_json(world: &World) -> Value {
    let prefs = world.resource::<Preferences>();
    json!({
        "external_editor": prefs.external_editor.name(),
        "custom_command": match &prefs.external_editor {
            ExternalEditor::Custom { command } => Value::String(command.clone()),
            _ => Value::Null,
        },
        "auto_recompile": prefs.auto_recompile,
        // VS Code's / Cursor's command on this computer (looked up, not started).
        "program": find_editor(&prefs.external_editor).map(|p| p.display().to_string()),
        "file": preferences_file().map(|f| f.display().to_string()),
    })
}

/// `editor.preferences {external_editor?, custom_command?, auto_recompile?}`:
/// change the given preferences (saved at once), then return them all.
/// Never starts a program.
pub fn m_preferences(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let name = crate::remote::p_str(&params, "external_editor");
    let command = crate::remote::p_str(&params, "custom_command");
    let editor = match (name, command) {
        (None, None) => None,
        (Some(name), command) => {
            // Switching to 'custom' without a command keeps the one it had.
            let kept = match &world.resource::<Preferences>().external_editor {
                ExternalEditor::Custom { command: had } => Some(had.clone()),
                _ => None,
            };
            Some(ExternalEditor::from_name(&name, command.or(kept))?)
        }
        // A command alone means the custom editor.
        (None, Some(command)) => Some(ExternalEditor::from_name("custom", Some(command))?),
    };
    if let Some(editor) = editor {
        set_external_editor(world, editor)?;
    }
    if let Some(on) = crate::remote::p_bool(&params, "auto_recompile") {
        set_auto_recompile(world, on)?;
    }
    Ok(preferences_json(world))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_command_placeholders() {
        let file = Path::new("C:/My Game/src/door.rs");
        let project = Path::new("C:/My Game");
        let args = custom_command_args(r#"nvim-qt "+call cursor({line}, {column})" {file}"#, file, 12, 5, Some(project)).unwrap();
        assert_eq!(args, ["nvim-qt", "+call cursor(12, 5)", "C:/My Game/src/door.rs"]);
        let args = custom_command_args(r#""C:/Program Files/Zed/zed.exe" {project} {file}:{line}"#, file, 3, 1, Some(project)).unwrap();
        assert_eq!(args, ["C:/Program Files/Zed/zed.exe", "C:/My Game", "C:/My Game/src/door.rs:3"]);
        // Without {file}, the file goes last; {project} without a project is the file's folder.
        let args = custom_command_args("subl --project {project}", file, 1, 1, None).unwrap();
        assert_eq!(args, ["subl", "--project", "C:/My Game/src", "C:/My Game/src/door.rs"]);
        assert!(custom_command_args("  ", file, 1, 1, None).is_err(), "empty");
        assert!(custom_command_args(r#"code "{file}"#, file, 1, 1, None).is_err(), "unclosed quote");
    }

    #[test]
    fn replaced_values_are_not_expanded_again() {
        let values = [("{file}", "a{line}.rs"), ("{line}", "7")];
        assert_eq!(expand("{file}:{line}", &values), "a{line}.rs:7");
        assert_eq!(expand("ünï{line}", &values), "ünï7");
    }

    #[test]
    fn command_line_words() {
        assert_eq!(split_command_line(r#"a  "b c"d e"#).unwrap(), ["a", "b cd", "e"]);
        assert_eq!(split_command_line(r#"x """#).unwrap(), ["x", ""]);
        assert_eq!(split_command_line("").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn editor_names_round_trip() {
        for name in ExternalEditor::NAMES {
            let editor = ExternalEditor::from_name(name, Some("ed {file}".into())).unwrap();
            assert_eq!(editor.name(), name);
        }
        assert!(ExternalEditor::from_name("custom", None).is_err());
        assert!(ExternalEditor::from_name("custom", Some(" ".into())).is_err());
        assert!(ExternalEditor::from_name("notepad", None).is_err());
    }

    #[test]
    fn preferences_round_trip() {
        let dir = std::env::temp_dir().join(format!("bevy_editor_prefs_{}", std::process::id()));
        let file = dir.join("BevyEditor").join("preferences.ron");
        let prefs = Preferences {
            external_editor: ExternalEditor::Custom { command: r#""C:/Tools/ed.exe" -l {line} {file}"#.into() },
            auto_recompile: true,
        };
        prefs.save_to(&file).unwrap();
        assert_eq!(Preferences::load_from(&file), prefs);
        // A missing or unreadable file gives the defaults; missing fields their defaults.
        assert_eq!(Preferences::load_from(&dir.join("none.ron")), Preferences::default());
        std::fs::write(&file, "not ron at all {").unwrap();
        assert_eq!(Preferences::load_from(&file), Preferences::default());
        assert!(!Preferences::default().auto_recompile, "scripts compile on Recompile unless the user asks for more");
        std::fs::write(&file, "(auto_recompile: true)").unwrap();
        assert_eq!(Preferences::load_from(&file), Preferences { auto_recompile: true, ..Preferences::default() });
    }

    #[test]
    fn finds_an_editor_on_a_fake_path() {
        let root = std::env::temp_dir().join(format!("bevy_editor_find_{}", std::process::id()));
        let (a, b, extra) = (root.join("a"), root.join("b"), root.join("extra"));
        for dir in [&a, &b, &extra] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(b.join("cursor.cmd"), "").unwrap();
        std::fs::write(extra.join("code.cmd"), "").unwrap();
        let joined = std::env::join_paths([&a, &b]).unwrap();
        let path = Some(joined.as_os_str());
        assert_eq!(find_in(path, &["cursor.cmd", "cursor.exe"], &[]), Some(b.join("cursor.cmd")));
        assert_eq!(find_in(path, &["code.cmd"], &[]), None);
        assert_eq!(find_in(path, &["code.cmd"], std::slice::from_ref(&extra)), Some(extra.join("code.cmd")));
        assert_eq!(find_in(None, &["code.cmd"], &[]), None);
        // Folders with the name don't count.
        std::fs::create_dir_all(a.join("cursor.exe")).unwrap();
        assert_eq!(find_in(path, &["cursor.exe"], &[]), None);
    }
}
