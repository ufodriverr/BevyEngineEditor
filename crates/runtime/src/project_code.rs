//! A project's own Rust code: the project folder is a normal cargo package.
//!
//! ```text
//! my_project/
//!   project.ron
//!   assets/
//!   Cargo.toml            the package (its own workspace), `bevy` + `engine`
//!   src/lib.rs            `pub fn plugin(app: &mut App)`, `mod` per script
//!   src/spinner.rs        a script: components and `#[system]` functions
//!   src/bin/editor.rs     `engine::run_editor!(my_project::plugin)`
//!   src/bin/player.rs     `engine::run_player!(my_project::plugin)`
//!   .cargo/config.toml    this computer's settings (written by the editor)
//! ```
//!
//! The editor builds `--bin editor` with `--release`, so Bevy and the engine
//! are the optimized build; the manifest makes the project's own crate the
//! exception (opt-level 1, incremental, debug info). The engine is linked as
//! dynamic libraries (the package's default `dynamic` feature), so a script
//! change compiles and links only the project's crate. Compiled engine
//! crates live in the engine's build folder and are shared by every project
//! ([`EngineDir`]).
//!
//! The exception is a per-package override (`[profile.release.package.<name>]`)
//! on purpose. Changing the release profile itself, or overriding
//! `package."*"`, also changes how build scripts and proc macros are built,
//! and with them the identity of every crate that uses one: cargo would
//! compile all of Bevy again instead of reusing the shared build.
//!
//! This module only reads and writes files (no cargo, no Bevy app): the
//! editor's `game_build` runs cargo.

use std::path::{Path, PathBuf};

use crate::project::absolute;

/// The package manifest next to `project.ron`: a project with it has code.
pub const MANIFEST: &str = "Cargo.toml";
/// The editor with the project's code built in (`src/bin/editor.rs`).
pub const EDITOR_BIN: &str = "editor";
/// The game on its own (`src/bin/player.rs`).
pub const PLAYER_BIN: &str = "player";
/// Where the editor records a successful build (see [`BuiltEditor`]).
pub const BUILT_FILE: &str = ".editor/game_code.json";
/// Build Game's profile for the project's own crate, as
/// `profile.release.package.<name>.<setting>` overrides on cargo's command
/// line ([`shipping_profile_args`]): the shipped game is fully optimized.
pub const SHIPPING_PROFILE: [&str; 5] =
    ["opt-level=3", "debug=false", "incremental=false", "debug-assertions=false", "overflow-checks=false"];

/// cargo arguments that give `package` the [`SHIPPING_PROFILE`].
pub fn shipping_profile_args(package: &str) -> Vec<String> {
    SHIPPING_PROFILE
        .iter()
        .flat_map(|setting| ["--config".to_string(), format!("profile.release.package.{package}.{setting}")])
        .collect()
}
/// Set to use an engine folder other than the one found by [`EngineDir::find`].
pub const ENGINE_DIR_ENV: &str = "BEVY_EDITOR_ENGINE_DIR";

/// The engine a project's code builds against: a folder with the engine's
/// crates (`crates/engine`), its `Cargo.lock` and its `.cargo/config.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineDir {
    pub root: PathBuf,
}

impl EngineDir {
    /// The engine for this editor: [`ENGINE_DIR_ENV`], else `engine/` next to
    /// the running program (a packaged editor ships its engine's source),
    /// else the source tree this program was compiled from.
    pub fn find() -> Option<Self> {
        let next_to_exe = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("engine")));
        let compiled_from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::env::var_os(ENGINE_DIR_ENV)
            .map(PathBuf::from)
            .into_iter()
            .chain(next_to_exe)
            .chain([compiled_from])
            .map(|p| absolute(&p))
            .find(|p| Self::is_engine(p))
            .map(|root| Self { root })
    }

    pub fn is_engine(root: &Path) -> bool {
        root.join("crates/engine/Cargo.toml").is_file()
    }

    /// The `engine` crate a project depends on.
    pub fn engine_crate(&self) -> PathBuf {
        self.root.join("crates").join("engine")
    }

    fn cargo_config(&self) -> String {
        std::fs::read_to_string(self.root.join(".cargo/config.toml")).unwrap_or_default()
    }

    /// Where the compiled engine crates are kept, shared by every project:
    /// the `build-dir` of the engine's own cargo config, else `target-build`.
    pub fn build_dir(&self) -> PathBuf {
        let named = toml_string(&self.cargo_config(), "build", "build-dir");
        absolute(&self.root.join(named.unwrap_or_else(|| "target-build".into())))
    }

    /// A number that changes when the engine's source does: every file under
    /// [`ENGINE_SOURCE_FOLDERS`] and each of [`ENGINE_SOURCE_FILES`], by
    /// path, size and modification time (what cargo goes by when it decides
    /// to compile a crate again). A project's editor is built against one
    /// such state of the engine ([`BuiltEditor::engine_stamp`]).
    pub fn source_stamp(&self) -> u64 {
        let mut files: Vec<PathBuf> = ENGINE_SOURCE_FILES.iter().map(|f| self.root.join(f)).collect();
        for folder in ENGINE_SOURCE_FOLDERS {
            source_files(&self.root.join(folder), &mut files);
        }
        let mut lines: Vec<String> = files
            .iter()
            .filter_map(|file| {
                let meta = std::fs::metadata(file).ok()?;
                let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
                let rel = file.strip_prefix(&self.root).unwrap_or(file);
                Some(format!("{}|{}|{modified}\n", slashes(rel), meta.len()))
            })
            .collect();
        lines.sort();
        fnv1a(lines.concat().as_bytes())
    }

    /// The Bevy version the engine is built with (`=0.19.1`).
    pub fn bevy_version(&self) -> Option<String> {
        let manifest = std::fs::read_to_string(self.root.join(MANIFEST)).ok()?;
        let line = manifest.lines().find(|l| l.trim_start().starts_with("bevy = "))?;
        let at = line.find("version")?;
        let rest = &line[at..];
        let open = rest.find('"')?;
        let close = rest[open + 1..].find('"')?;
        Some(rest[open + 1..open + 1 + close].to_string())
    }
}

/// The engine's source, relative to its folder: what [`EngineDir::source_stamp`]
/// covers (and what `tools/engine_snapshot.py` copies into a packaged editor).
pub const ENGINE_SOURCE_FOLDERS: [&str; 2] = ["crates", "vendor"];
pub const ENGINE_SOURCE_FILES: [&str; 3] = [MANIFEST, "Cargo.lock", ".cargo/config.toml"];

/// Every file below `dir`, added to `out`. Build output (`target`,
/// `target-*`) and hidden folders are not source.
fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if name != "target" && !name.starts_with("target-") && !name.starts_with('.') {
                source_files(&entry.path(), out);
            }
        } else {
            out.push(entry.path());
        }
    }
}

/// `key = "value"` inside `[section]` of a TOML text (enough for cargo's
/// config and a manifest's package name; no TOML crate in the runtime).
fn toml_string(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line.trim_matches(['[', ']']).trim() == section;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim() != key {
            continue;
        }
        let v = v.trim();
        let v = v.split('#').next().unwrap_or(v).trim();
        return Some(v.trim_matches('"').to_string());
    }
    None
}

/// A path for a TOML or JSON string: forward slashes.
fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// `to` as seen from the folder `from`, when both are on the same drive
/// (`../engine/crates/engine`); else `to` itself.
pub fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let (from, to) = (absolute(from), absolute(to));
    let a: Vec<_> = from.components().collect();
    let b: Vec<_> = to.components().collect();
    if a.first() != b.first() {
        return to;
    }
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in same..a.len() {
        out.push("..");
    }
    for part in &b[same..] {
        out.push(part.as_os_str());
    }
    if out.as_os_str().is_empty() { PathBuf::from(".") } else { out }
}

/// True when the project has Rust code (a `Cargo.toml` next to `project.ron`).
pub fn has_code(project_dir: &Path) -> bool {
    project_dir.join(MANIFEST).is_file()
}

/// The package's name in the project's manifest.
pub fn package_name(project_dir: &Path) -> Option<String> {
    let manifest = std::fs::read_to_string(project_dir.join(MANIFEST)).ok()?;
    toml_string(&manifest, "package", "name")
}

/// A crate name for a project called `project_name`: lower case, `_` for
/// everything that isn't a letter or digit, never starting with a digit
/// ("My Game 2" → `my_game_2`).
pub fn package_name_for(project_name: &str) -> String {
    let mut name = String::new();
    for c in project_name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.ends_with('_') && !name.is_empty() {
            name.push('_');
        }
    }
    let name = name.trim_end_matches('_').to_string();
    match name.chars().next() {
        None => "game".into(),
        Some(c) if c.is_ascii_digit() => format!("game_{name}"),
        // A crate can't be named like the ones it depends on or like its own
        // binaries, and the editor tells the game's types from the engine's
        // by their crate's name ("Editor Test" must not become `editor_test`).
        _ if ["test", EDITOR_BIN, PLAYER_BIN].contains(&name.as_str()) || crate::game_code::is_engine_or_editor_type(&name) => {
            format!("game_{name}")
        }
        _ => name,
    }
}

/// A module (and file) name for a script called `name`: `DoorOpener`,
/// "door opener" and `door-opener` all give `door_opener`. `None` when
/// nothing usable is left or the result is a Rust keyword.
pub fn module_name_for(name: &str) -> Option<String> {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in name.trim().trim_end_matches(".rs").chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && prev_lower {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        } else {
            if !out.ends_with('_') && !out.is_empty() {
                out.push('_');
            }
            prev_lower = false;
        }
    }
    let out = out.trim_end_matches('_').to_string();
    const KEYWORDS: [&str; 22] = [
        "as", "box", "break", "const", "crate", "do", "dyn", "else", "enum", "fn", "for", "if", "impl", "in", "let", "loop", "mod",
        "move", "self", "super", "type", "use",
    ];
    let reserved = KEYWORDS.contains(&out.as_str()) || ["lib", "main", "bin"].contains(&out.as_str());
    (!out.is_empty() && !out.starts_with(|c: char| c.is_ascii_digit()) && !reserved).then_some(out)
}

/// The type name for a module: `door_opener` → `DoorOpener`.
pub fn type_name_for(module: &str) -> String {
    module
        .split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

/// The type path of the component Create > Rust Script makes in `module`
/// of the package `package`, as scene files name it:
/// (`goblin-valley`, `door_opener`) → `goblin_valley::door_opener::DoorOpener`
/// (a crate's name in code has `_` for the package's `-`).
pub fn script_type_path(package: &str, module: &str) -> String {
    format!("{}::{}::{}", package.replace('-', "_"), module, type_name_for(module))
}

/// The project's manifest.
pub fn manifest_text(package: &str, bevy_version: &str, engine_path: &str) -> String {
    let lib_section = LIB_SECTION;
    format!(
        r#"[package]
name = "{package}"
version = "0.1.0"
edition = "2024"
publish = false

# The project is its own cargo workspace (also when its folder sits inside another one).
[workspace]

{lib_section}
[features]
# The engine as dynamic libraries: a change to your code links only this crate.
# Build Game turns it off: one executable with the engine inside.
default = ["dynamic"]
dynamic = ["engine/dynamic"]

[dependencies]
# Bevy itself (`use bevy::...` and its derives). Its features come from the engine.
bevy = {{ version = "{bevy_version}", default-features = false }}
# The engine: its components, physics, UI, `#[system]`, the editor and the player.
engine = {{ path = "{engine_path}" }}

# The editor builds this package with --release: Bevy and the engine are the
# optimized build that every project shares. Your own code is the exception:
# quick to compile, with debug info and overflow checks. (Leave the release
# profile itself alone: changing it rebuilds all of Bevy.)
[profile.release.package.{package}]
opt-level = 1
debug = true
incremental = true
debug-assertions = true
overflow-checks = true
"#
    )
}

/// The manifest's `[lib]` section: what lets the project's editor load the
/// code as a library and load it again when it changes (`editor::hot_reload`).
pub const LIB_SECTION: &str = "# rlib: the game's own player links your code in. cdylib: the editor loads it\n\
                               # as a library and loads it again when you press Recompile (no restart).\n\
                               [lib]\n\
                               crate-type = [\"rlib\", \"cdylib\"]\n";

/// The last lines of `src/lib.rs`: the library's entry points for the editor
/// (`engine::export_game!`), naming the function the project starts with.
pub fn export_text(plugin: &str) -> String {
    format!(
        "// The editor loads this crate as a library and loads it again when the code\n\
         // changes (Recompile): this names what the game starts with.\n\
         engine::export_game!({plugin});\n"
    )
}

/// `src/lib.rs` of a new project.
pub fn lib_text(project_name: &str) -> String {
    format!(
        r#"//! {project_name}: the game's code.
//!
//! Every file in this folder is a script: a module with components
//! (`#[derive(Component, Reflect)]`) and systems (`#[system(Update)]`). The
//! editor compiles this crate when you press Recompile (Ctrl+R); Create >
//! Rust Script adds the file and its `mod` line below.

use engine::prelude::*;

/// Runs once when the editor or the built game starts, before the scripts'
/// `#[system]` functions are added. Resources, states, system sets and plugins
/// of other crates go here.
pub fn plugin(_app: &mut App) {{}}

{export}"#,
        export = export_text("plugin")
    )
}

/// `src/bin/editor.rs`.
pub fn editor_bin_text(package: &str) -> String {
    format!(
        r#"//! The editor with this project's code built in. The Bevy Editor starts it by
//! itself; by hand: `cargo run --release --bin editor`.

fn main() {{
    engine::run_editor!({package}::plugin);
}}
"#
    )
}

/// `src/bin/player.rs`.
pub fn player_bin_text(package: &str) -> String {
    format!(
        r#"//! The game on its own. Build Game packages it; by hand:
//! `cargo run --release --bin player`.

fn main() {{
    engine::run_player!({package}::plugin);
}}
"#
    )
}

/// A new script: one component and the system that drives it.
pub fn script_text(module: &str) -> String {
    let ty = type_name_for(module);
    format!(
        r#"use engine::prelude::*;

/// Add it to an object in the Inspector (Add Component > Game). Public fields
/// show there and are saved with the scene; this comment is its tooltip.
#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct {ty} {{
    /// Turns per second.
    pub speed: f32,
}}

impl Default for {ty} {{
    fn default() -> Self {{
        Self {{ speed: 0.25 }}
    }}
}}

/// Runs every frame while playing, over every object that has a {ty}.
#[system(Update)]
fn update_{module}(time: Res<Time>, mut objects: Query<(&{ty}, &mut Transform)>) {{
    for ({module}, mut transform) in &mut objects {{
        transform.rotate_y({module}.speed * std::f32::consts::TAU * time.delta_secs());
    }}
}}
"#
    )
}

/// This computer's cargo settings for a project: the engine's own
/// (`jobs`, the linker) with the shared build folder as an absolute path.
/// Aliases are the engine workspace's own and are left out.
pub fn cargo_config_text(engine: &EngineDir) -> String {
    let mut out = String::from(
        "# Written by the Bevy Editor for this computer (keep it out of version control).\n\
         # Compiled engine crates are shared by every project through build-dir.\n",
    );
    let build_dir = format!("build-dir = \"{}\"", slashes(&engine.build_dir()));
    let (mut section, mut wrote_build_dir, mut has_build) = (String::new(), false, false);
    for line in engine.cargo_config().lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            // Leaving [build] without having seen a build-dir: add it.
            if section == "build" && !wrote_build_dir {
                out.push_str(&build_dir);
                out.push('\n');
                wrote_build_dir = true;
            }
            section = trimmed.trim_matches(['[', ']']).trim().to_string();
            has_build |= section == "build";
        }
        if section == "alias" || trimmed.starts_with('#') {
            continue;
        }
        if section == "build" && trimmed.split('=').next().is_some_and(|k| k.trim() == "build-dir") {
            out.push_str(&build_dir);
            wrote_build_dir = true;
        } else {
            out.push_str(line.trim_end());
        }
        out.push('\n');
    }
    if !wrote_build_dir {
        if !has_build {
            out.push_str("\n[build]\n");
        }
        out.push_str(&build_dir);
        out.push('\n');
    }
    // No runs of blank lines (sections that were dropped leave them).
    let mut clean = String::new();
    for line in out.lines() {
        if line.trim().is_empty() && clean.ends_with("\n\n") {
            continue;
        }
        clean.push_str(line);
        clean.push('\n');
    }
    clean
}

const VSCODE_SETTINGS: &str = r#"{
    "files.watcherExclude": {
        "**/target/**": true,
        "**/.editor/**": true,
        "**/build/**": true
    },
    "search.exclude": {
        "**/target": true,
        "**/.editor": true,
        "**/build": true
    }
}
"#;

/// VS Code offers to install rust-analyzer (autocomplete, errors as you type)
/// when the project folder is opened without it.
const VSCODE_EXTENSIONS: &str = r#"{
    "recommendations": ["rust-lang.rust-analyzer"]
}
"#;

/// Lines a project with code keeps out of version control.
const GITIGNORE: [&str; 4] = ["/target/", "/.editor/", "/build/", "/.cargo/config.toml"];

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Give a project its Rust package (Create > Rust Script on a project
/// without code does this first). Returns the files written; files that
/// exist are left alone, so calling it again repairs a half-made package.
pub fn create(project_dir: &Path, project_name: &str, engine: &EngineDir) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    let manifest = project_dir.join(MANIFEST);
    let package = match package_name(project_dir) {
        Some(existing) => existing,
        None => {
            let package = package_name_for(project_name);
            let bevy = engine.bevy_version().ok_or_else(|| {
                format!("no Bevy version in {}", engine.root.join(MANIFEST).display())
            })?;
            let engine_path = slashes(&relative_path(project_dir, &engine.engine_crate()));
            write(&manifest, &manifest_text(&package, &bevy, &engine_path))?;
            written.push(manifest);
            package
        }
    };
    let files = [
        ("src/lib.rs", lib_text(project_name)),
        ("src/bin/editor.rs", editor_bin_text(&package)),
        ("src/bin/player.rs", player_bin_text(&package)),
        (".vscode/settings.json", VSCODE_SETTINGS.to_string()),
        (".vscode/extensions.json", VSCODE_EXTENSIONS.to_string()),
    ];
    for (rel, text) in files {
        let path = project_dir.join(rel);
        if !path.exists() {
            write(&path, &text)?;
            written.push(path);
        }
    }
    written.extend(sync_machine_files(project_dir, engine)?);
    Ok(written)
}

/// What depends on this computer and on the engine, checked before every
/// build of a project's code: `.cargo/config.toml` (the shared build folder);
/// in the manifest, the engine's path (the project or the editor may have
/// moved) and Bevy's version (the engine's); the engine's `Cargo.lock`; the
/// `.gitignore` lines. Returns the files it changed.
///
/// The project's `Cargo.lock` follows the engine's: it is the engine's lock
/// when the project has none, and again whenever the engine's lock changed
/// since (an engine upgrade; [`ENGINE_LOCK_STAMP`] remembers which one was
/// taken). With other versions than the engine's, cargo would compile Bevy
/// again instead of reusing the shared build, or fail to resolve. cargo adds
/// the project's own dependencies back on the next build, at the newest
/// versions their requirements allow.
pub fn sync_machine_files(project_dir: &Path, engine: &EngineDir) -> Result<Vec<PathBuf>, String> {
    let mut changed = Vec::new();
    let config = project_dir.join(".cargo/config.toml");
    let want = cargo_config_text(engine);
    if std::fs::read_to_string(&config).ok().as_deref() != Some(want.as_str()) {
        write(&config, &want)?;
        changed.push(config);
    }

    let manifest = project_dir.join(MANIFEST);
    let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let with_path = with_engine_path(&text, project_dir, engine);
    let with_bevy = engine.bevy_version().and_then(|v| with_bevy_version(with_path.as_deref().unwrap_or(&text), &v));
    let fixed = with_bevy.or(with_path);
    // A project made before the editor loaded code as a library.
    let with_lib = with_library_section(fixed.as_deref().unwrap_or(&text));
    if let Some(fixed) = with_lib.or(fixed) {
        write(&manifest, &fixed)?;
        changed.push(manifest);
    }
    let lib = project_dir.join("src/lib.rs");
    if let Ok(lib_text) = std::fs::read_to_string(&lib)
        && let Some(fixed) = with_export(&lib_text, &started_with(project_dir))
    {
        write(&lib, &fixed)?;
        changed.push(lib);
    }

    let lock = project_dir.join("Cargo.lock");
    if let Ok(engine_lock) = std::fs::read_to_string(engine.root.join("Cargo.lock")) {
        let stamp_file = project_dir.join(ENGINE_LOCK_STAMP);
        let stamp = format!("{:016x}", fnv1a(engine_lock.as_bytes()));
        let taken = std::fs::read_to_string(&stamp_file).ok();
        if !lock.exists() || taken.as_deref().map(str::trim) != Some(stamp.as_str()) {
            write(&lock, &engine_lock)?;
            write(&stamp_file, &stamp)?;
            changed.push(lock);
        }
    }

    let ignore = project_dir.join(".gitignore");
    let current = std::fs::read_to_string(&ignore).unwrap_or_default();
    let missing: Vec<&str> = GITIGNORE.iter().copied().filter(|l| !current.lines().any(|c| c.trim() == *l)).collect();
    if !missing.is_empty() {
        let mut text = current;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        for line in missing {
            text.push_str(line);
            text.push('\n');
        }
        write(&ignore, &text)?;
        changed.push(ignore);
    }
    Ok(changed)
}

/// The manifest with [`LIB_SECTION`], or `None` when it has a `[lib]`
/// section already (its own choice of crate types is left alone: the editor
/// says what is missing when it can't load the library).
pub fn with_library_section(manifest: &str) -> Option<String> {
    if manifest.lines().any(|l| l.trim() == "[lib]") {
        return None;
    }
    // Before the first section after [package] / [workspace] (and the
    // comment lines right above it, which are that section's), else at the end.
    let (mut offset, mut comments_from, mut at) = (0, None, manifest.len());
    for line in manifest.split_inclusive('\n') {
        let t = line.trim();
        if t.starts_with('[') && t != "[package]" && t != "[workspace]" {
            at = comments_from.unwrap_or(offset);
            break;
        }
        comments_from = if t.starts_with('#') { comments_from.or(Some(offset)) } else { None };
        offset += line.len();
    }
    let mut out = String::with_capacity(manifest.len() + LIB_SECTION.len() + 2);
    out.push_str(&manifest[..at]);
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
    }
    out.push_str(LIB_SECTION);
    if at < manifest.len() {
        out.push('\n');
    }
    out.push_str(&manifest[at..]);
    Some(out)
}

/// The function a project starts with, as its `src/bin/editor.rs` names it
/// (`engine::run_editor!(my_game::plugin)` gives `plugin`); `plugin` when
/// that file does not say.
pub fn started_with(project_dir: &Path) -> String {
    let named = std::fs::read_to_string(project_dir.join("src/bin/editor.rs")).ok().and_then(|text| {
        let rest = &text[text.find("run_editor!(")? + "run_editor!(".len()..];
        let path = rest[..rest.find(')')?].trim();
        // Without the crate's own name in front.
        let inner = path.split_once("::").map(|(_, inner)| inner).unwrap_or(path).trim();
        let is_path = !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':');
        is_path.then(|| inner.to_string())
    });
    named.unwrap_or_else(|| "plugin".into())
}

/// `lib.rs` with [`export_text`] at its end, or `None` when it exports the
/// game already, or has no top-level function named `plugin` to export.
pub fn with_export(lib: &str, plugin: &str) -> Option<String> {
    if lib.contains("export_game!") {
        return None;
    }
    let name = plugin.rsplit("::").next().unwrap_or(plugin);
    let declared = plugin.contains("::") || lib.lines().any(|l| l.trim_start().starts_with(&format!("pub fn {name}(")));
    if !declared {
        return None;
    }
    let mut out = lib.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&export_text(plugin));
    Some(out)
}

/// Where a project notes which engine `Cargo.lock` its own was taken from
/// (a hash of that file's text), see [`sync_machine_files`].
pub const ENGINE_LOCK_STAMP: &str = ".editor/engine_lock";

/// FNV-1a: a hash that is the same on every computer and Rust version.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// The manifest with `bevy = { version = "…" }` at `version` (the engine's),
/// or `None` when it is, or when the manifest names Bevy another way.
fn with_bevy_version(manifest: &str, version: &str) -> Option<String> {
    let mut out = String::with_capacity(manifest.len());
    let mut changed = false;
    for line in manifest.split_inclusive('\n') {
        let place = line.trim_start().starts_with("bevy = ").then(|| {
            let at = line.find("version")?;
            let open = at + line[at..].find('"')?;
            let close = open + 1 + line[open + 1..].find('"')?;
            Some((open, close))
        });
        match place.flatten() {
            Some((open, close)) if &line[open + 1..close] != version => {
                out.push_str(&line[..=open]);
                out.push_str(version);
                out.push_str(&line[close..]);
                changed = true;
            }
            _ => out.push_str(line),
        }
    }
    changed.then_some(out)
}

/// The manifest with its `engine = { path = "…" }` pointing at `engine`, or
/// `None` when it already does (or has no such line: a hand-written manifest
/// is left alone).
fn with_engine_path(manifest: &str, project_dir: &Path, engine: &EngineDir) -> Option<String> {
    let want = engine.engine_crate();
    let mut out = String::with_capacity(manifest.len());
    let mut changed = false;
    for line in manifest.split_inclusive('\n') {
        let is_engine = line.trim_start().starts_with("engine") && line.contains("path");
        let current = is_engine.then(|| {
            let at = line.find("path")?;
            let open = at + line[at..].find('"')?;
            let close = open + 1 + line[open + 1..].find('"')?;
            Some((open, close))
        });
        match current.flatten() {
            Some((open, close)) if absolute(&project_dir.join(&line[open + 1..close])) != absolute(&want) => {
                out.push_str(&line[..=open]);
                out.push_str(&slashes(&relative_path(project_dir, &want)));
                out.push_str(&line[close..]);
                changed = true;
            }
            _ => out.push_str(line),
        }
    }
    changed.then_some(out)
}

/// `lib.rs` with `mod <module>;` added after its last `mod` line (or after
/// the leading comments and `use` lines), or `None` when it is declared.
pub fn with_module(lib: &str, module: &str) -> Option<String> {
    let declares = |line: &str| {
        let l = line.trim().trim_start_matches("pub ").trim_start_matches("pub(crate) ");
        l.strip_prefix("mod ").is_some_and(|rest| rest.trim_end_matches(';').trim() == module)
    };
    if lib.lines().any(declares) {
        return None;
    }
    let newline = if lib.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = lib.split_inclusive('\n').collect();
    let is_mod = |l: &str| {
        let l = l.trim().trim_start_matches("pub ").trim_start_matches("pub(crate) ");
        l.starts_with("mod ") && l.trim_end().ends_with(';')
    };
    let last_mod = lines.iter().rposition(|l| is_mod(l));
    let declaration = format!("mod {module};{newline}");
    let mut out = String::with_capacity(lib.len() + declaration.len() + 2);
    match last_mod {
        Some(i) => {
            lines[..=i].iter().for_each(|l| out.push_str(l));
            if !out.ends_with('\n') {
                out.push_str(newline);
            }
            out.push_str(&declaration);
            lines[i + 1..].iter().for_each(|l| out.push_str(l));
        }
        None => {
            // After the header: inner docs / attributes, comments, blank lines
            // and `use` lines. Not `///`: those are the docs of the first item
            // and must stay on it.
            let header = lines
                .iter()
                .position(|l| {
                    let t = l.trim();
                    let comment = t.starts_with("//") && !t.starts_with("///");
                    !(t.is_empty() || comment || t.starts_with("#![") || t.starts_with("use "))
                })
                .unwrap_or(lines.len());
            lines[..header].iter().for_each(|l| out.push_str(l));
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(newline);
            }
            out.push_str(&declaration);
            out.push_str(newline);
            lines[header..].iter().for_each(|l| out.push_str(l));
        }
    }
    Some(out)
}

/// Create `src/<module>.rs` from the script template and declare it in
/// `src/lib.rs`. `name` is what the user typed ("Door Opener").
pub fn create_script(project_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let module = module_name_for(name).ok_or_else(|| format!("'{name}' is not a name a Rust module can have"))?;
    let file = project_dir.join("src").join(format!("{module}.rs"));
    if file.exists() {
        return Err(format!("{} already exists", file.display()));
    }
    let lib = project_dir.join("src/lib.rs");
    let lib_text = std::fs::read_to_string(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    write(&file, &script_text(&module))?;
    if let Some(with) = with_module(&lib_text, &module) {
        write(&lib, &with)?;
    }
    Ok(file)
}

/// `.rs` files directly in `src/` that no `mod` line of `lib.rs` declares:
/// cargo doesn't compile them (a file made outside the editor needs its
/// `mod` line).
pub fn undeclared_scripts(project_dir: &Path) -> Vec<PathBuf> {
    let src = project_dir.join("src");
    let Ok(lib) = std::fs::read_to_string(src.join("lib.rs")) else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(&src) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .filter(|p| {
            let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            !["lib", "main"].contains(&stem.as_str()) && with_module(&lib, &stem).is_some()
        })
        .collect();
    out.sort();
    out
}

/// The editor binary cargo builds for a project (`target/release/editor[.exe]`).
pub fn editor_exe(project_dir: &Path) -> PathBuf {
    project_dir.join("target").join("release").join(format!("{EDITOR_BIN}{}", std::env::consts::EXE_SUFFIX))
}

/// What the last successful build of a project's editor produced: enough to
/// start it without asking cargo ([`BUILT_FILE`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BuiltEditor {
    /// The editor binary.
    pub exe: PathBuf,
    /// Folders with the dynamic libraries it loads (the engine's, Rust's
    /// standard library): they go in front of `PATH` when it starts.
    pub library_dirs: Vec<PathBuf>,
    /// Those libraries as found when it was built ([`editor_libraries`]):
    /// it can't start without one of them (a Rust update replaces the
    /// standard library's file).
    #[serde(default)]
    pub libraries: Vec<PathBuf>,
    /// The engine it was built against.
    pub engine: PathBuf,
    /// That engine's [`EngineDir::source_stamp`] when the build started.
    /// `None`: a record written before stamps were kept.
    #[serde(default)]
    pub engine_stamp: Option<u64>,
}

/// The engine's dynamic libraries a project's editor links
/// (`crates/engine_bevy`, `crates/engine_dylib`), by crate name.
pub const ENGINE_LIBRARIES: [&str; 2] = ["engine_bevy", "engine_dylib"];

/// The dynamic libraries a project's editor loads, as they are in
/// `library_dirs` now: the engine's ([`ENGINE_LIBRARIES`]) and Rust's
/// standard library (`std-<hash>`).
pub fn editor_libraries(library_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let (prefix, suffix) = (std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    let std_start = format!("{prefix}std-");
    let mut found = Vec::new();
    for dir in library_dirs {
        for name in ENGINE_LIBRARIES {
            let file = dir.join(format!("{prefix}{name}{suffix}"));
            if file.is_file() {
                found.push(file);
            }
        }
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&std_start) && name.ends_with(suffix) {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

impl BuiltEditor {
    pub fn load(project_dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(project_dir.join(BUILT_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, project_dir: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write(&project_dir.join(BUILT_FILE), &text)
    }

    /// True when it can be started: the binary and its libraries exist, and
    /// it was built against `engine` as that engine's source is now. After
    /// an engine update the libraries in the shared build folder are (or
    /// will be) the new engine's, and an editor linked to the old ones must
    /// not load them: the stock editor builds the project again instead.
    pub fn usable(&self, engine: &EngineDir) -> bool {
        self.exe.is_file()
            && absolute(&self.engine) == absolute(&engine.root)
            && self.engine_stamp == Some(engine.source_stamp())
            && self.libraries.iter().all(|library| library.is_file())
    }

    /// The environment variable the system finds dynamic libraries by, and
    /// its value for the editor process: the library folders first.
    pub fn library_env(&self) -> (&'static str, std::ffi::OsString) {
        let name = if cfg!(windows) {
            "PATH"
        } else if cfg!(target_os = "macos") {
            "DYLD_LIBRARY_PATH"
        } else {
            "LD_LIBRARY_PATH"
        };
        let current = std::env::var_os(name).unwrap_or_default();
        let dirs = self.library_dirs.iter().cloned().chain(std::env::split_paths(&current));
        (name, std::env::join_paths(dirs).unwrap_or(current))
    }
}

/// The shared build folder keeps one project per package name: two projects
/// whose packages have the same name would be taken for each other there
/// (cargo tells packages of different workspaces apart by name and version
/// only). Returns the folder that built `package` last when it is another
/// one: the caller cleans the package before building. Records `project_dir`.
pub fn claim_package(engine: &EngineDir, package: &str, project_dir: &Path) -> Result<Option<PathBuf>, String> {
    let file = engine.build_dir().join("projects.json");
    let mut owners: std::collections::BTreeMap<String, PathBuf> =
        std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let me = absolute(project_dir);
    let previous = owners.get(package).cloned().filter(|p| absolute(p) != me);
    if owners.get(package) != Some(&me) {
        owners.insert(package.to_string(), me);
        let text = serde_json::to_string_pretty(&owners).map_err(|e| e.to_string())?;
        write(&file, &text)?;
    }
    Ok(previous)
}

// ---- Scripts in the Assets panel: files, modules, deleting -------------------

/// Where the editor keeps what it deletes from a project, so it can be put
/// back by hand: `<project>/.editor/deleted/<seconds>/<rel>`. A deleted
/// asset (`editor::asset_ops::delete_asset`, `rel` relative to `assets/`) and
/// a deleted script ([`delete_script`], `rel` like `src/spinner.rs`) both go
/// there. Returns where `src` went.
pub fn move_to_deleted(project_dir: &Path, src: &Path, rel: &Path) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let dst = project_dir.join(".editor").join("deleted").join(stamp.to_string()).join(rel);
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    std::fs::rename(src, &dst).map_err(|e| format!("could not delete {}: {e}", slashes(rel)))?;
    Ok(dst)
}

/// True for a line that declares `mod <module>;` (also `pub mod`,
/// `pub(crate) mod`, with a comment after it).
fn declares_module(line: &str, module: &str) -> bool {
    let code = line.split("//").next().unwrap_or(line);
    let l = code.trim().trim_start_matches("pub ").trim_start_matches("pub(crate) ");
    l.strip_prefix("mod ").is_some_and(|rest| rest.trim().ends_with(';') && rest.trim().trim_end_matches(';').trim() == module)
}

/// `lib.rs` without its `mod <module>;` line (the inverse of [`with_module`],
/// line endings kept), or `None` when it doesn't declare it. Its attributes
/// go with it, and so does a blank line that would be left doubled. A `///`
/// comment above it stays while an item follows (it may be that item's: a
/// `mod` line added under a doc comment), and goes at the end of the file
/// (where it would document nothing).
pub fn without_module(lib: &str, module: &str) -> Option<String> {
    let lines: Vec<&str> = lib.split_inclusive('\n').collect();
    let at = lines.iter().position(|l| declares_module(l, module))?;
    let nothing_after = lines[at + 1..].iter().all(|l| l.trim().is_empty());
    let mut first = at;
    while first > 0 {
        let above = lines[first - 1].trim_start();
        if above.starts_with("#[") || (above.starts_with("///") && nothing_after) {
            first -= 1;
        } else {
            break;
        }
    }
    let blank = |i: usize| lines.get(i).is_some_and(|l| l.trim().is_empty());
    let blank_after = (first == 0 || blank(first - 1)) && blank(at + 1);
    let mut out = String::with_capacity(lib.len());
    for (i, line) in lines.iter().enumerate() {
        if (first..=at).contains(&i) || (blank_after && i == at + 1) {
            continue;
        }
        out.push_str(line);
    }
    Some(out)
}

/// The module path of a file of the project's library crate, as type paths
/// name it after the crate: `src/lib.rs` → `""`, `src/door.rs` and
/// `src/door/mod.rs` → `door`, `src/a/b.rs` → `a::b`. `None` outside `src/`,
/// for a binary (`src/bin/…`, `src/main.rs`) and for a file that isn't Rust.
pub fn module_path_of(project_dir: &Path, file: &Path) -> Option<String> {
    let src = absolute(&project_dir.join("src"));
    let rel = absolute(file).strip_prefix(&src).ok()?.to_path_buf();
    if rel.extension().is_none_or(|e| e != "rs") {
        return None;
    }
    let mut parts: Vec<String> = rel.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    if parts.first().is_some_and(|p| p == "bin") || parts == ["main"] {
        return None;
    }
    if parts.last().is_some_and(|p| p == "mod") || parts == ["lib"] {
        parts.pop();
    }
    Some(parts.join("::"))
}

/// The file of the project's module `module` (`a::b`, `""` for the crate
/// root) that exists: `src/a/b.rs`, else `src/a/b/mod.rs`.
pub fn file_of_module(project_dir: &Path, module: &str) -> Option<PathBuf> {
    let src = project_dir.join("src");
    if module.is_empty() {
        return Some(src.join("lib.rs")).filter(|f| f.is_file());
    }
    let dir = module.split("::").fold(src, |d, part| d.join(part));
    let file = dir.with_extension("rs");
    if file.is_file() {
        return Some(file);
    }
    Some(dir.join("mod.rs")).filter(|f| f.is_file())
}

/// Where a type of the project's package `package` is defined, from its type
/// path (`my_game::door::Door` → `src/door.rs`); `None` for another crate's
/// type or when the file isn't there.
pub fn file_of_type(project_dir: &Path, package: &str, type_path: &str) -> Option<PathBuf> {
    let base = type_path.split('<').next().unwrap_or(type_path).trim();
    let mut parts: Vec<&str> = base.split("::").collect();
    parts.pop()?;
    let (krate, modules) = parts.split_first()?;
    if *krate != package.replace('-', "_") {
        return None;
    }
    file_of_module(project_dir, &modules.join("::"))
}

/// Every `.rs` file under the project's `src/` (with `src/bin/`), sorted.
pub fn script_files(project_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![project_dir.join("src")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Files a project's package can't do without: `src/lib.rs`, `src/main.rs`
/// and the editor's and player's binaries.
pub fn is_package_file(project_dir: &Path, file: &Path) -> bool {
    let src = project_dir.join("src");
    let bin = src.join("bin");
    [src.join("lib.rs"), src.join("main.rs"), bin.join(format!("{EDITOR_BIN}.rs")), bin.join(format!("{PLAYER_BIN}.rs"))]
        .iter()
        .any(|f| absolute(f) == absolute(file))
}

/// Is `dir` the project's `src/bin` with nothing but the two start files
/// (`editor.rs`, `player.rs`) in it? The Assets panel's Scripts folder leaves
/// that folder out: they are the two programs' entry points, with nothing
/// to edit, and they looked like scripts (the owner: "What are those 2
/// scripts in bin folder?"). A file of the user's own in it shows the folder.
/// `src` is the project's `src` folder.
pub fn is_start_files_folder(src: &Path, dir: &Path) -> bool {
    let Some(project_dir) = src.parent() else { return false };
    if absolute(dir) != absolute(&src.join("bin")) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().all(|entry| is_package_file(project_dir, &entry.path()))
}

/// Delete a script (Assets > Scripts > Delete): a file directly in `src/`
/// loses its `mod` line in `src/lib.rs`, then the file moves to
/// `.editor/deleted/` like a deleted asset ([`move_to_deleted`]). `file` is
/// absolute or relative to the project. The package's own files (`lib.rs`,
/// `main.rs`, the editor and player binaries) are refused. Returns where the
/// file went.
pub fn delete_script(project_dir: &Path, file: &Path) -> Result<PathBuf, String> {
    let path = absolute(&project_dir.join(file));
    let src = absolute(&project_dir.join("src"));
    let rel = path
        .strip_prefix(absolute(project_dir))
        .map_err(|_| format!("{} is not in the project", path.display()))?
        .to_path_buf();
    if !path.starts_with(&src) || path.extension().is_none_or(|e| e != "rs") {
        return Err(format!("{} is not a Rust file under src/", slashes(&rel)));
    }
    if !path.is_file() {
        return Err(format!("{} does not exist", slashes(&rel)));
    }
    if is_package_file(project_dir, &path) {
        return Err(format!("{} is part of the project's package (the editor and the game need it)", slashes(&rel)));
    }
    let lib = src.join("lib.rs");
    let module = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let lib_before = std::fs::read_to_string(&lib).ok();
    let without = lib_before.as_deref().filter(|_| path.parent() == Some(src.as_path())).and_then(|text| without_module(text, &module));
    if let Some(text) = &without {
        write(&lib, text)?;
    }
    match move_to_deleted(project_dir, &path, &rel) {
        Ok(dst) => Ok(dst),
        Err(e) => {
            // The file stays: so does its `mod` line.
            if let (Some(_), Some(before)) = (&without, &lib_before) {
                let _ = write(&lib, before);
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scripts_type_path_is_crate_module_type() {
        assert_eq!(script_type_path("goblin-valley", "door_opener"), "goblin_valley::door_opener::DoorOpener");
        assert_eq!(script_type_path("my_game", "spin"), "my_game::spin::Spin");
    }

    /// A fresh folder under the system's temp folder (left there: tests never delete).
    fn scratch(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join("bevy_editor_project_code").join(format!("{name}_{stamp}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An engine folder with what `create` reads.
    fn fake_engine(root: &Path, config: &str) -> EngineDir {
        write(&root.join("crates/engine/Cargo.toml"), "[package]\nname = \"engine\"\n").unwrap();
        write(&root.join("Cargo.toml"), "[workspace.dependencies]\nbevy = { version = \"=0.19.1\", default-features = false }\n").unwrap();
        write(&root.join("Cargo.lock"), "# lock\n").unwrap();
        write(&root.join(".cargo/config.toml"), config).unwrap();
        EngineDir { root: root.to_path_buf() }
    }

    #[test]
    fn names() {
        assert_eq!(package_name_for("My Game 2"), "my_game_2");
        assert_eq!(package_name_for("  Sample-Project! "), "sample_project");
        assert_eq!(package_name_for("3D Maze"), "game_3d_maze");
        assert_eq!(package_name_for("Engine"), "game_engine");
        assert_eq!(package_name_for("Editor Test"), "game_editor_test", "not taken for one of the editor's crates");
        assert_eq!(package_name_for("Bevy Jam"), "game_bevy_jam");
        assert_eq!(package_name_for("Player"), "game_player");
        assert_eq!(package_name_for("***"), "game");
        assert_eq!(module_name_for("DoorOpener").as_deref(), Some("door_opener"));
        assert_eq!(module_name_for("door opener.rs").as_deref(), Some("door_opener"));
        assert_eq!(module_name_for("Player2D").as_deref(), Some("player2_d"));
        assert_eq!(module_name_for("HUD").as_deref(), Some("hud"));
        assert_eq!(module_name_for("mod"), None);
        assert_eq!(module_name_for("lib"), None);
        assert_eq!(module_name_for("9lives"), None);
        assert_eq!(module_name_for("  "), None);
        assert_eq!(type_name_for("door_opener"), "DoorOpener");
    }

    #[test]
    fn relative_paths() {
        let base = scratch("relative");
        assert_eq!(relative_path(&base.join("a/b"), &base.join("a/c/d")), PathBuf::from("..").join("c").join("d"));
        assert_eq!(relative_path(&base.join("a"), &base.join("a")), PathBuf::from("."));
        assert_eq!(relative_path(&base.join("a"), &base.join("a/b")), PathBuf::from("b"));
    }

    #[test]
    fn engine_settings_are_read() {
        let root = scratch("engine");
        let engine = fake_engine(&root, "[build]\njobs = 2\n# note\nbuild-dir = \"target-physics\"\n\n[alias]\nb = \"build --workspace\"\n");
        assert!(EngineDir::is_engine(&root));
        assert_eq!(engine.bevy_version().as_deref(), Some("=0.19.1"));
        assert_eq!(engine.build_dir(), absolute(&root.join("target-physics")));
        let config = cargo_config_text(&engine);
        assert!(config.contains("jobs = 2"), "{config}");
        assert!(config.contains(&format!("build-dir = \"{}\"", slashes(&root.join("target-physics")))), "{config}");
        assert!(!config.contains("alias") && !config.contains("--workspace"), "{config}");

        let bare = fake_engine(&scratch("engine_bare"), "[target.x86_64-pc-windows-msvc]\nlinker = \"rust-lld.exe\"\n");
        let config = cargo_config_text(&bare);
        assert!(config.contains("linker = \"rust-lld.exe\""), "{config}");
        assert!(config.contains("[build]\nbuild-dir = "), "a build-dir is always named: {config}");
        assert!(config.contains("target-build"), "{config}");
    }

    #[test]
    fn a_project_gets_its_package() {
        let base = scratch("create");
        let engine = fake_engine(&base.join("engine"), "[build]\nbuild-dir = \"cache\"\n");
        let project = base.join("projects").join("My Game");
        std::fs::create_dir_all(&project).unwrap();
        assert!(!has_code(&project));
        let written = create(&project, "My Game", &engine).unwrap();
        assert!(has_code(&project));
        assert_eq!(package_name(&project).as_deref(), Some("my_game"));
        let manifest = std::fs::read_to_string(project.join(MANIFEST)).unwrap();
        assert!(manifest.contains("engine = { path = \"../../engine/crates/engine\" }"), "{manifest}");
        assert!(manifest.contains("bevy = { version = \"=0.19.1\", default-features = false }"), "{manifest}");
        for file in ["src/lib.rs", "src/bin/editor.rs", "src/bin/player.rs", ".cargo/config.toml", "Cargo.lock", ".gitignore"] {
            assert!(project.join(file).is_file(), "{file}");
            assert!(written.contains(&project.join(file)), "{file} is reported");
        }
        assert!(std::fs::read_to_string(project.join("src/bin/editor.rs")).unwrap().contains("engine::run_editor!(my_game::plugin);"));
        // Again: nothing to do, the user's files are not touched.
        write(&project.join("src/lib.rs"), "// mine\n").unwrap();
        assert_eq!(create(&project, "My Game", &engine).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(std::fs::read_to_string(project.join("src/lib.rs")).unwrap(), "// mine\n");

        // The editor moved: the manifest and the cargo config follow it.
        let moved = fake_engine(&base.join("elsewhere/engine"), "[build]\nbuild-dir = \"cache\"\n");
        let changed = sync_machine_files(&project, &moved).unwrap();
        assert!(changed.contains(&project.join(MANIFEST)) && changed.contains(&project.join(".cargo/config.toml")), "{changed:?}");
        let manifest = std::fs::read_to_string(project.join(MANIFEST)).unwrap();
        assert!(manifest.contains("engine = { path = \"../../elsewhere/engine/crates/engine\" }"), "{manifest}");
        assert_eq!(sync_machine_files(&project, &moved).unwrap(), Vec::<PathBuf>::new());

        // An engine upgrade: its Bevy version and its lock are taken; the same engine again changes nothing.
        write(&moved.root.join("Cargo.toml"), "[workspace.dependencies]\nbevy = { version = \"=0.19.2\", default-features = false }\n").unwrap();
        write(&moved.root.join("Cargo.lock"), "# lock of the newer engine\n").unwrap();
        write(&project.join("Cargo.lock"), "# the project's own, from the old engine\n").unwrap();
        let changed = sync_machine_files(&project, &moved).unwrap();
        assert!(changed.contains(&project.join(MANIFEST)) && changed.contains(&project.join("Cargo.lock")), "{changed:?}");
        let manifest = std::fs::read_to_string(project.join(MANIFEST)).unwrap();
        assert!(manifest.contains("bevy = { version = \"=0.19.2\", default-features = false }"), "{manifest}");
        assert_eq!(std::fs::read_to_string(project.join("Cargo.lock")).unwrap(), "# lock of the newer engine\n");
        // What cargo adds to the project's lock afterwards stays.
        write(&project.join("Cargo.lock"), "# lock of the newer engine\n# + the project's own packages\n").unwrap();
        assert_eq!(sync_machine_files(&project, &moved).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn modules_are_declared_once() {
        let lib = "//! Game.\n\nuse engine::prelude::*;\n\npub fn plugin(_app: &mut App) {}\n";
        let one = with_module(lib, "spinner").unwrap();
        assert_eq!(one, "//! Game.\n\nuse engine::prelude::*;\n\nmod spinner;\n\npub fn plugin(_app: &mut App) {}\n");
        let two = with_module(&one, "door").unwrap();
        assert!(two.contains("mod spinner;\nmod door;\n\npub fn plugin"), "{two}");
        assert_eq!(with_module(&two, "door"), None);
        assert_eq!(with_module("pub mod door;\n", "door"), None);
        assert_eq!(with_module("mod a;\r\nfn x() {}\r\n", "b").unwrap(), "mod a;\r\nmod b;\r\nfn x() {}\r\n");
        assert_eq!(with_module("", "a").unwrap(), "mod a;\n\n");
        // The template: the docs of `plugin` stay on `plugin`.
        let template = with_module(&lib_text("Game"), "spinner").unwrap();
        assert!(template.contains("use engine::prelude::*;\n\nmod spinner;\n\n/// Runs once"), "{template}");
        assert!(template.contains("of other crates go here.\npub fn plugin(_app: &mut App) {}"), "{template}");
    }

    #[test]
    fn a_new_project_is_a_library_the_editor_can_load() {
        let manifest = manifest_text("my_game", "=0.19.1", "../engine/crates/engine");
        assert!(manifest.contains("[workspace]\n\n# rlib:"), "{manifest}");
        assert!(manifest.contains("[lib]\ncrate-type = [\"rlib\", \"cdylib\"]\n\n[features]"), "{manifest}");
        assert_eq!(with_library_section(&manifest), None, "it has the section");
        let lib = lib_text("My Game");
        assert!(lib.ends_with("pub fn plugin(_app: &mut App) {}\n\n// The editor loads this crate as a library and loads it again when the code\n// changes (Recompile): this names what the game starts with.\nengine::export_game!(plugin);\n"), "{lib}");
        assert_eq!(with_export(&lib, "plugin"), None, "it exports the game");
    }

    #[test]
    fn an_older_project_gets_what_loading_needs() {
        // The manifest of a project made before: the section goes above [features] and its comment.
        let old = "[package]\nname = \"g\"\n\n# Its own workspace.\n[workspace]\n\n# Features.\n[features]\ndefault = []\n";
        let new = with_library_section(old).unwrap();
        assert_eq!(
            new,
            format!("[package]\nname = \"g\"\n\n# Its own workspace.\n[workspace]\n\n{LIB_SECTION}\n# Features.\n[features]\ndefault = []\n")
        );
        assert_eq!(with_library_section(&new), None);
        // Nothing after [package]: at the end.
        assert_eq!(with_library_section("[package]\nname = \"g\"\n").unwrap(), format!("[package]\nname = \"g\"\n\n{LIB_SECTION}"));
        // Its own [lib] is left alone.
        assert_eq!(with_library_section("[package]\nname = \"g\"\n\n[lib]\npath = \"src/lib.rs\"\n"), None);

        let lib = "use engine::prelude::*;\n\nmod door;\n\npub fn plugin(_app: &mut App) {}";
        let exported = with_export(lib, "plugin").unwrap();
        assert!(exported.starts_with(lib) && exported.ends_with("\n\n// The editor loads this crate as a library and loads it again when the code\n// changes (Recompile): this names what the game starts with.\nengine::export_game!(plugin);\n"), "{exported}");
        assert_eq!(with_export(&exported, "plugin"), None);
        // No such function in lib.rs: nothing to name.
        assert_eq!(with_export("mod door;\n", "plugin"), None);
        // A function in a module is named as it is.
        assert!(with_export("mod start;\n", "start::plugin").unwrap().ends_with("engine::export_game!(start::plugin);\n"));
    }

    #[test]
    fn what_a_project_starts_with() {
        let dir = scratch("started_with");
        assert_eq!(started_with(&dir), "plugin", "no editor.rs");
        write(&dir.join("src/bin/editor.rs"), &editor_bin_text("my_game")).unwrap();
        assert_eq!(started_with(&dir), "plugin");
        write(&dir.join("src/bin/editor.rs"), "fn main() {\n    engine::run_editor!( my_game::start::game_plugin );\n}\n").unwrap();
        assert_eq!(started_with(&dir), "start::game_plugin");
        write(&dir.join("src/bin/editor.rs"), "fn main() {\n    engine::run_editor!((my_game::A, my_game::B));\n}\n").unwrap();
        assert_eq!(started_with(&dir), "plugin", "not one path: the project's own business");
    }

    #[test]
    fn scripts_are_created_and_found() {
        let base = scratch("script");
        let engine = fake_engine(&base.join("engine"), "");
        let project = base.join("game");
        std::fs::create_dir_all(&project).unwrap();
        create(&project, "Game", &engine).unwrap();
        let file = create_script(&project, "Door Opener").unwrap();
        assert_eq!(file, project.join("src").join("door_opener.rs"));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("pub struct DoorOpener {") && text.contains("fn update_door_opener("), "{text}");
        assert!(std::fs::read_to_string(project.join("src/lib.rs")).unwrap().contains("mod door_opener;"));
        assert!(create_script(&project, "DoorOpener").is_err(), "it exists");
        assert!(create_script(&project, "fn").is_err(), "a keyword");
        assert_eq!(undeclared_scripts(&project), Vec::<PathBuf>::new());
        write(&project.join("src/by_hand.rs"), "").unwrap();
        assert_eq!(undeclared_scripts(&project), vec![project.join("src").join("by_hand.rs")]);
    }

    #[test]
    fn one_project_per_package_name() {
        let base = scratch("claim");
        let engine = fake_engine(&base.join("engine"), "[build]\nbuild-dir = \"cache\"\n");
        let (a, b) = (base.join("a"), base.join("b"));
        assert_eq!(claim_package(&engine, "game", &a).unwrap(), None);
        assert_eq!(claim_package(&engine, "game", &a).unwrap(), None, "the same project again");
        assert_eq!(claim_package(&engine, "game", &b).unwrap(), Some(absolute(&a)), "another project with that name");
        assert_eq!(claim_package(&engine, "game", &b).unwrap(), None);
        assert_eq!(claim_package(&engine, "other", &a).unwrap(), None);
    }

    #[test]
    fn built_editor_round_trip() {
        let base = scratch("built");
        let engine = fake_engine(&base.join("engine"), "");
        let exe = base.join("editor.exe");
        write(&exe, "").unwrap();
        // The libraries the build found: the engine's two and Rust's standard library.
        let deps = base.join("deps");
        let (prefix, suffix) = (std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
        let library = |name: &str| deps.join(format!("{prefix}{name}{suffix}"));
        for name in ["engine_bevy", "engine_dylib", "std-0123abcd", "other"] {
            write(&library(name), "").unwrap();
        }
        let libraries = editor_libraries(std::slice::from_ref(&deps));
        assert_eq!(libraries, vec![library("engine_bevy"), library("engine_dylib"), library("std-0123abcd")]);

        let built = BuiltEditor {
            exe: exe.clone(),
            library_dirs: vec![deps.clone()],
            libraries,
            engine: engine.root.clone(),
            engine_stamp: Some(engine.source_stamp()),
        };
        built.save(&base).unwrap();
        assert_eq!(BuiltEditor::load(&base), Some(built.clone()));
        assert!(built.usable(&engine));
        assert!(!built.usable(&EngineDir { root: base.join("other") }), "built against another engine");
        let (_, path) = built.library_env();
        assert_eq!(std::env::split_paths(&path).next(), Some(deps.clone()), "library folders come first");

        // A record from before stamps were kept: built against an unknown state of the engine.
        let old: BuiltEditor = serde_json::from_str(r#"{ "exe": "editor.exe", "library_dirs": [], "engine": "engine" }"#).unwrap();
        assert_eq!((old.engine_stamp, old.libraries.len()), (None, 0));
        assert!(!BuiltEditor { exe: exe.clone(), engine: engine.root.clone(), ..old }.usable(&engine));

        // A Rust update replaced the standard library: the editor can't start.
        std::fs::rename(library("std-0123abcd"), library("std-4567cdef")).unwrap();
        assert!(!built.usable(&engine), "its standard library is gone");
        std::fs::rename(library("std-4567cdef"), library("std-0123abcd")).unwrap();
        assert!(built.usable(&engine));

        // The engine's source changed (an editor update): its libraries will be built again.
        write(&engine.root.join("crates/engine/src/lib.rs"), "// changed").unwrap();
        assert!(!built.usable(&engine), "built against the engine as it was");
    }

    #[test]
    fn the_source_stamp_follows_the_engines_source_only() {
        let base = scratch("stamp");
        let engine = fake_engine(&base.join("engine"), "[build]\nbuild-dir = \"cache\"\n");
        write(&engine.root.join("crates/runtime/src/lib.rs"), "pub fn a() {}").unwrap();
        let first = engine.source_stamp();
        assert_eq!(engine.source_stamp(), first, "the same files, the same stamp");
        // Build output and hidden folders are not source.
        write(&engine.root.join("cache/release/deps/x.rlib"), "x").unwrap();
        write(&engine.root.join("crates/runtime/target/debug/y"), "y").unwrap();
        write(&engine.root.join("crates/.git/HEAD"), "z").unwrap();
        assert_eq!(engine.source_stamp(), first);
        // A changed file (another size here), a new file, a vendored crate: other stamps.
        write(&engine.root.join("crates/runtime/src/lib.rs"), "pub fn a() {} pub fn b() {}").unwrap();
        let changed = engine.source_stamp();
        assert_ne!(changed, first);
        write(&engine.root.join("crates/runtime/src/new.rs"), "").unwrap();
        let added = engine.source_stamp();
        assert_ne!(added, changed);
        write(&engine.root.join("vendor/some_crate/src/lib.rs"), "").unwrap();
        assert_ne!(engine.source_stamp(), added);
    }

    #[test]
    fn modules_are_taken_out_again() {
        let lib = "//! Game.\n\nuse engine::prelude::*;\n\npub fn plugin(_app: &mut App) {}\n";
        let one = with_module(lib, "spinner").unwrap();
        assert_eq!(without_module(&one, "spinner").unwrap(), lib, "the inverse of with_module");
        let two = with_module(&one, "door").unwrap();
        assert_eq!(without_module(&two, "door").unwrap(), one);
        assert_eq!(without_module(&two, "spinner").unwrap(), with_module(lib, "door").unwrap());
        assert_eq!(without_module(&two, "spin"), None, "only that module");
        assert_eq!(without_module(lib, "spinner"), None);
        assert_eq!(without_module("mod a;\r\nmod b;\r\nfn x() {}\r\n", "b").unwrap(), "mod a;\r\nfn x() {}\r\n", "CRLF kept");
        assert_eq!(without_module("pub mod a; // the A\nfn x() {}\n", "a").unwrap(), "fn x() {}\n");
        assert_eq!(without_module("mod b;\n#[cfg(test)]\nmod a;\nfn x() {}\n", "a").unwrap(), "mod b;\nfn x() {}\n", "its attribute");
        assert_eq!(without_module("/// Docs.\nmod a;\n\npub fn plugin() {}\n", "a").unwrap(), "/// Docs.\n\npub fn plugin() {}\n", "maybe plugin's");
        assert_eq!(without_module("mod b;\n/// The A.\nmod a;\n", "a").unwrap(), "mod b;\n", "documents nothing at the end");
        assert_eq!(without_module("mod a {\n}\n", "a"), None, "an inline module is no file");
        assert_eq!(without_module(&with_module("", "a").unwrap(), "a").unwrap(), "");
    }

    #[test]
    fn files_and_modules() {
        let base = scratch("modules");
        let project = base.join("game");
        for file in ["src/lib.rs", "src/door.rs", "src/ai/mod.rs", "src/ai/path.rs", "src/bin/editor.rs", "src/notes.txt"] {
            write(&project.join(file), "").unwrap();
        }
        let module = |rel: &str| module_path_of(&project, &project.join(rel));
        assert_eq!(module("src/lib.rs").as_deref(), Some(""));
        assert_eq!(module("src/door.rs").as_deref(), Some("door"));
        assert_eq!(module("src/ai/mod.rs").as_deref(), Some("ai"));
        assert_eq!(module("src/ai/path.rs").as_deref(), Some("ai::path"));
        assert_eq!(module("src/bin/editor.rs"), None, "a binary");
        assert_eq!(module("src/notes.txt"), None);
        assert_eq!(module("Cargo.toml"), None);
        assert_eq!(file_of_module(&project, "door"), Some(project.join("src").join("door.rs")));
        assert_eq!(file_of_module(&project, "ai"), Some(project.join("src").join("ai").join("mod.rs")));
        assert_eq!(file_of_module(&project, "ai::path"), Some(project.join("src").join("ai").join("path.rs")));
        assert_eq!(file_of_module(&project, ""), Some(project.join("src").join("lib.rs")));
        assert_eq!(file_of_module(&project, "gone"), None);
        assert_eq!(file_of_type(&project, "my-game", "my_game::door::Door"), Some(project.join("src").join("door.rs")));
        assert_eq!(file_of_type(&project, "my_game", "my_game::Root"), Some(project.join("src").join("lib.rs")));
        assert_eq!(file_of_type(&project, "my_game", "my_game::ai::path::Path<f32>"), Some(project.join("src").join("ai").join("path.rs")));
        assert_eq!(file_of_type(&project, "my_game", "other::door::Door"), None, "another crate's type");
        assert_eq!(file_of_type(&project, "my_game", "Door"), None);
        let files = script_files(&project);
        assert_eq!(files.len(), 5, "{files:?}");
        assert!(files.contains(&project.join("src").join("bin").join("editor.rs")));
        // The Scripts folder leaves `src/bin` out while only the start files are in it.
        let src = project.join("src");
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("bin").join("player.rs"), "fn main() {}").unwrap();
        assert!(is_start_files_folder(&src, &src.join("bin")));
        assert!(!is_start_files_folder(&src, &src.join("ai")), "a folder of scripts");
        std::fs::write(src.join("bin").join("tool.rs"), "fn main() {}").unwrap();
        assert!(!is_start_files_folder(&src, &src.join("bin")), "a program of the user's own shows the folder");
    }

    #[test]
    fn scripts_are_deleted_with_their_mod_line() {
        let base = scratch("delete");
        let engine = fake_engine(&base.join("engine"), "");
        let project = base.join("game");
        std::fs::create_dir_all(&project).unwrap();
        create(&project, "Game", &engine).unwrap();
        let door = create_script(&project, "Door").unwrap();
        let lib_with_door = std::fs::read_to_string(project.join("src/lib.rs")).unwrap();
        assert!(lib_with_door.contains("mod door;"));
        let moved = delete_script(&project, Path::new("src/door.rs")).unwrap();
        assert!(!door.exists() && moved.is_file(), "{moved:?}");
        assert!(moved.starts_with(project.join(".editor").join("deleted")) && moved.ends_with(Path::new("src").join("door.rs")), "{moved:?}");
        assert!(!std::fs::read_to_string(project.join("src/lib.rs")).unwrap().contains("mod door;"));
        assert_eq!(undeclared_scripts(&project), Vec::<PathBuf>::new());
        // A file lib.rs doesn't declare, by its absolute path: just moved.
        write(&project.join("src/by_hand.rs"), "").unwrap();
        delete_script(&project, &project.join("src").join("by_hand.rs")).unwrap();
        assert!(!project.join("src/by_hand.rs").exists());
        // The package's own files, files outside src/, files that aren't there.
        assert!(delete_script(&project, Path::new("src/lib.rs")).is_err());
        assert!(delete_script(&project, Path::new("src/bin/editor.rs")).is_err());
        assert!(delete_script(&project, Path::new("Cargo.toml")).is_err());
        assert!(delete_script(&project, Path::new("src/nothing.rs")).is_err());
        assert!(project.join("src/lib.rs").is_file() && project.join("src/bin/editor.rs").is_file());
    }
}
