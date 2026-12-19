//! Building a project's game code as a shared library (a worker thread's
//! half of [`super`]).
//!
//! `cargo build --workspace --bin <the game's player>` builds the game's
//! library crate (declared `crate-type = ["rlib", "cdylib"]`) and, through
//! the whole workspace, resolves the same features the editor was built
//! with, so Bevy and the engine's crates are not compiled again: only the
//! game's own crates are. The game's player comes out up to date as well.
//!
//! **The game's crates are compiled under an identity of their own.** cargo
//! runs rustc through a small wrapper ([`WRAPPER_SOURCE`], compiled on first
//! use) that adds `-C metadata=<build id>` for the crates under the
//! project's folder. The id is a hash of what decides the game's types
//! ([`signature`](super::signature)): two builds with the same id have the
//! same types, two builds with different ids share none (no `TypeId`, no
//! symbol), so the world's component tables of one can't be mistaken for
//! the other's and both libraries can be in the process at once.
//!
//! - An edit that keeps the id (a system's body, a tuning number) is an
//!   incremental build of a few seconds, loaded in place of the previous one.
//! - An edit that changes it (a new field, a new component) builds all of
//!   the game's crates anew: cargo alone would keep the ones whose files did
//!   not change, with their old identity, so they are cleaned first.
//!
//! What the target folder holds is written down next to the library copies
//! ([`Record`]): the id and the time of each of the game's library files. A
//! file cargo calls up to date but which is not the one written down was
//! built outside the editor (`cargo build` in a terminal: same file name, no
//! identity); it is cleaned and built again through the wrapper.
//!
//! A crate that is not the game's being compiled means the build no longer
//! fits the running editor, when it is one of the crates the editor itself
//! is made of (the engine was edited or updated): the library is not loaded
//! and the editor asks for a restart. A new dependency of the game alone is
//! compiled into the game's library and loads like the rest.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime};

use serde_json::Value;

/// The wrapper program's source ([`ensure_wrapper`]).
pub const WRAPPER_SOURCE: &str = include_str!("rustc_wrapper.rs");

/// The wrapper's own functions (its file is a program, compiled apart): for
/// the same answers here as there, and for the tests.
#[allow(dead_code, unused_imports)]
mod wrapper {
    include!("rustc_wrapper.rs");
}

/// The folders (as `std::env::join_paths` writes them) whose crates are the game's.
pub const GAME_DIRS_ENV: &str = "BEVY_EDITOR_GAME_DIRS";
/// Read by the wrapper: the optimization level of the game's own crates,
/// when it is not the profile's.
pub const OPT_LEVEL_ENV: &str = "BEVY_EDITOR_GAME_OPT_LEVEL";

/// A project's game code, as cargo describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct GameProject {
    /// The crate with `export_game!` (cargo runs here).
    pub manifest_dir: PathBuf,
    pub package: String,
    /// The library's crate name (`my_game`).
    pub lib_name: String,
    /// The game's own player binary (built with the library, packaged by Build Game).
    pub player_bin: Option<String>,
    pub workspace_root: PathBuf,
    pub target_dir: PathBuf,
    /// The project's folder: the workspace's crates under it are the game's.
    pub project_dir: PathBuf,
    /// The game's packages (name, manifest path).
    pub packages: Vec<(String, PathBuf)>,
}

/// One build request.
pub struct Request {
    /// The project is its own cargo package, built for its own editor
    /// (`super`'s docs): only its library is built (its player is Build
    /// Game's, linked without the engine's dynamic libraries), and its
    /// place in the build folder that every project shares is cleaned by
    /// hand ([`clean_packages`]).
    pub own_package: bool,
    pub manifest: PathBuf,
    pub project_dir: PathBuf,
    pub release: bool,
    /// Build under an identity the editor has not loaded yet, whatever
    /// changed (Recompile from scratch).
    pub fresh: bool,
    /// The library the editor has loaded: its build id and the time cargo
    /// wrote its file. A build that comes out as that very file is not loaded
    /// again ([`Event::UpToDate`]).
    pub loaded: Option<(String, SystemTime)>,
    /// Build ids this editor has unloaded for good: a library with one of
    /// them must not be loaded again (`generation`'s docs), so code that
    /// comes back to an earlier shape is given another id.
    pub retired: HashSet<String>,
    /// The crates that are not the game's which the libraries loaded so far
    /// were built with: one of them compiled again is the same types with
    /// other code, as for the editor's own crates.
    pub linked: HashSet<String>,
    /// Where the copy to load goes (`<project>/.editor/hot`).
    pub hot_dir: PathBuf,
    /// The project's "Fast code builds": the game's own crates are compiled
    /// unoptimized (quicker to build, slower to run).
    pub unoptimized: bool,
}

/// A finished build.
#[derive(Debug, Clone)]
pub struct Built {
    pub project: GameProject,
    pub build_id: String,
    /// The copy of the library to load.
    pub library: PathBuf,
    /// When cargo wrote the library's file.
    pub library_time: SystemTime,
    /// The crates that are not the game's which it was built with.
    pub crates: Vec<String>,
    /// How many of the game's crates were compiled.
    pub compiled: usize,
    /// Until the library was built.
    pub seconds: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// rustc's errors (already reported one by one).
    Compile { errors: usize },
    /// Crates the editor itself (or the game code it has loaded) is made of
    /// had to be rebuilt: the running editor is no longer the build the
    /// library belongs to.
    EngineChanged { crates: Vec<String> },
    /// The game's sources changed while they were being compiled in a way
    /// that decides its types: what was built is neither version.
    Stale,
    /// cargo or the project's setup.
    Other(String),
}

impl Failure {
    pub fn message(&self) -> String {
        match self {
            Failure::Compile { errors } => {
                format!("{errors} compile error{} (see the Console)", if *errors == 1 { "" } else { "s" })
            }
            Failure::EngineChanged { crates } => format!(
                "crates outside the game's own had to be rebuilt ({}), so this editor is no longer the build the \
                 game's code belongs to: close it and start it from the engine's folder with `cargo run --bin \
                 bevy-editor -- --project <folder>` (that builds the editor with the workspace's features first)",
                summarize(crates)
            ),
            Failure::Stale => "the code changed while it was being built".into(),
            Failure::Other(msg) => msg.clone(),
        }
    }
}

fn summarize(names: &[String]) -> String {
    match names {
        [] => "no crate".into(),
        [a] => a.clone(),
        [a, b] => format!("{a}, {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

pub enum Event {
    /// What the build is doing, for the status bar.
    Status(String),
    /// One of the game's crates was compiled.
    Compiled,
    Diagnostic { error: bool, rendered: String },
    /// The game's library is built and copied: it can be loaded now, while
    /// cargo goes on to link the game's player.
    Library(Box<Built>),
    /// The build is the library the editor has loaded: nothing to do.
    UpToDate,
    Finished(Result<(), Failure>),
}

/// The crate in `project_dir` that is the game: the first `Cargo.toml`
/// (the folder's own, then `crates/*/`) whose library is also a `cdylib`.
pub fn find_manifest(project_dir: &Path) -> Option<PathBuf> {
    candidate_manifests(project_dir).into_iter().find(|m| std::fs::read_to_string(m).is_ok_and(|t| declares_cdylib(&t)))
}

/// A crate in the project with a library that is not set up for loading (for the hint).
pub fn find_plain_library(project_dir: &Path) -> Option<PathBuf> {
    candidate_manifests(project_dir)
        .into_iter()
        .find(|m| m.parent().is_some_and(|d| d.join("src").join("lib.rs").is_file()))
}

fn candidate_manifests(project_dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![project_dir.join("Cargo.toml")];
    let mut crates: Vec<PathBuf> = std::fs::read_dir(project_dir.join("crates"))
        .map(|d| d.flatten().map(|e| e.path().join("Cargo.toml")).collect())
        .unwrap_or_default();
    crates.sort();
    out.extend(crates);
    out.retain(|m| m.is_file());
    out
}

/// Whether a manifest's `[lib]` lists `cdylib` among its crate types.
pub fn declares_cdylib(manifest: &str) -> bool {
    // Without comments, so the array can be read across lines.
    let text: String = manifest.lines().map(|l| l.split('#').next().unwrap_or_default()).collect::<Vec<_>>().join("\n");
    ["crate-type", "crate_type"].iter().any(|key| {
        text.match_indices(key).any(|(at, _)| {
            let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
            let rest = &text[at + key.len()..];
            // The key at the start of its line, then `= [ ... ]`.
            text[line_start..at].trim().is_empty()
                && rest.trim_start().starts_with('=')
                && rest.find(']').is_some_and(|end| rest[..end].contains("\"cdylib\""))
        })
    })
}

fn cargo_program() -> PathBuf {
    std::env::var_os("CARGO").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("cargo"))
}

fn rustc_program() -> PathBuf {
    std::env::var_os("RUSTC").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("rustc"))
}

fn quiet(cmd: &mut Command) -> &mut Command {
    cmd.env("CARGO_TERM_COLOR", "never").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Ask cargo about the game's crate (`cargo metadata --no-deps`, about a
/// quarter of a second).
pub fn resolve(manifest: &Path, project_dir: &Path) -> Result<GameProject, String> {
    let manifest_dir = manifest.parent().ok_or("the manifest has no folder")?.to_path_buf();
    let out = quiet(Command::new(cargo_program()).current_dir(&manifest_dir).args(["metadata", "--no-deps", "--format-version", "1"]))
        .output()
        .map_err(|e| format!("could not run cargo ({e}): the game's code needs the Rust toolchain on the PATH"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("cargo metadata failed: {}", last_lines(&err, 3)));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    project_from_metadata(&v, manifest, project_dir)
}

/// [`resolve`]'s reading of cargo's answer.
pub fn project_from_metadata(v: &Value, manifest: &Path, project_dir: &Path) -> Result<GameProject, String> {
    let same = |a: &Path, b: &Path| editor_runtime::project::absolute(a) == editor_runtime::project::absolute(b);
    let packages = v["packages"].as_array().ok_or("cargo metadata: no packages")?;
    let manifest_of = |p: &Value| p["manifest_path"].as_str().map(PathBuf::from);
    let package = packages
        .iter()
        .find(|p| manifest_of(p).is_some_and(|m| same(&m, manifest)))
        .ok_or_else(|| format!("{} is not part of a cargo workspace", manifest.display()))?;
    let targets = package["targets"].as_array().cloned().unwrap_or_default();
    let kinds = |t: &Value| -> Vec<String> {
        t["kind"].as_array().map(|k| k.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    let lib = targets
        .iter()
        .find(|t| kinds(t).iter().any(|k| k == "cdylib"))
        .ok_or_else(|| format!("{}: its [lib] needs crate-type = [\"rlib\", \"cdylib\"]", manifest.display()))?;
    let bins: Vec<(String, String)> = targets
        .iter()
        .filter(|t| kinds(t).iter().any(|k| k == "bin"))
        .filter_map(|t| Some((t["name"].as_str()?.to_string(), t["src_path"].as_str().unwrap_or_default().replace('\\', "/"))))
        .collect();
    let project_dir = editor_runtime::project::absolute(project_dir);
    let game_packages = packages
        .iter()
        .filter_map(|p| Some((p["name"].as_str()?.to_string(), manifest_of(p)?)))
        .filter(|(_, m)| {
            wrapper::is_inside(&editor_runtime::project::absolute(m).to_string_lossy(), &project_dir.to_string_lossy(), cfg!(windows))
        })
        .collect();
    Ok(GameProject {
        manifest_dir: manifest.parent().unwrap_or(Path::new(".")).to_path_buf(),
        package: package["name"].as_str().unwrap_or_default().to_string(),
        lib_name: lib["name"].as_str().unwrap_or_default().replace('-', "_"),
        player_bin: pick_player_bin(&bins),
        workspace_root: PathBuf::from(v["workspace_root"].as_str().unwrap_or_default()),
        target_dir: PathBuf::from(v["target_directory"].as_str().unwrap_or_default()),
        project_dir,
        packages: game_packages,
    })
}

/// The game's own player among a package's binaries (name, source path): the
/// one in `player.rs` or `main.rs`, else the first that isn't an editor.
fn pick_player_bin(bins: &[(String, String)]) -> Option<String> {
    let by_file = |file: &str| bins.iter().find(|(_, src)| src.ends_with(file)).map(|(n, _)| n.clone());
    by_file("/player.rs")
        .or_else(|| by_file("/main.rs"))
        .or_else(|| bins.iter().find(|(n, src)| !n.contains("editor") && !src.ends_with("/editor.rs")).map(|(n, _)| n.clone()))
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join(" / ")
}

fn exe_name(stem: &str) -> String {
    if cfg!(windows) { format!("{stem}.exe") } else { stem.to_string() }
}

/// The wrapper program in the target folder, compiled from
/// [`WRAPPER_SOURCE`] when it isn't there yet (its name carries the source's
/// hash, so an editor with a newer wrapper makes its own).
pub fn ensure_wrapper(target_dir: &Path) -> Result<PathBuf, String> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    WRAPPER_SOURCE.hash(&mut hasher);
    let dir = target_dir.join("bevy-editor");
    let exe = dir.join(exe_name(&format!("game-rustc-{:016x}", hasher.finish())));
    if exe.is_file() {
        return Ok(exe);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let src = dir.join("game_rustc.rs");
    std::fs::write(&src, WRAPPER_SOURCE).map_err(|e| format!("{}: {e}", src.display()))?;
    // Built beside its final name, then moved: two editors may do this at once.
    let tmp = dir.join(exe_name(&format!("game-rustc-{}.tmp", std::process::id())));
    let out = quiet(Command::new(rustc_program()).arg("--edition").arg("2021").args(["-C", "opt-level=1", "-C", "debuginfo=0", "-o"]).arg(&tmp).arg(&src))
        .output()
        .map_err(|e| format!("could not run rustc ({e}): the game's code needs the Rust toolchain on the PATH"))?;
    if !out.status.success() {
        return Err(format!("could not compile the build helper: {}", last_lines(&String::from_utf8_lossy(&out.stderr), 4)));
    }
    if std::fs::rename(&tmp, &exe).is_err() && !exe.is_file() {
        return Err(format!("could not write {}", exe.display()));
    }
    // rustc's by-products next to the temporary name (Windows: a .pdb).
    let _ = std::fs::remove_file(tmp.with_extension("pdb"));
    Ok(exe)
}

/// What one cargo run reported.
#[derive(Default)]
struct CargoRun {
    success: bool,
    stderr: String,
    errors: usize,
    /// The game library's shared-library file.
    library: Option<PathBuf>,
    /// The game's crates: (package, fresh, rlib).
    game: Vec<(String, bool, Option<PathBuf>)>,
    /// Other crates cargo compiled.
    foreign: Vec<String>,
    /// Every library crate in the build that is not the game's.
    others: Vec<String>,
}

fn is_shared_library(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()), Some("so" | "dll" | "dylib"))
}

/// Read one line of cargo's `--message-format json` into `run`.
fn read_message(v: &Value, project: &GameProject, run: &mut CargoRun, on: &mut impl FnMut(Event)) {
    match v["reason"].as_str() {
        Some("compiler-artifact") => {
            let manifest = PathBuf::from(v["manifest_path"].as_str().unwrap_or_default());
            let fresh = v["fresh"].as_bool().unwrap_or(false);
            let files: Vec<PathBuf> =
                v["filenames"].as_array().map(|f| f.iter().filter_map(|x| x.as_str().map(PathBuf::from)).collect()).unwrap_or_default();
            let kinds: Vec<&str> = v["target"]["kind"].as_array().map(|k| k.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            let package = project.packages.iter().find(|(_, m)| *m == manifest).map(|(n, _)| n.clone());
            match package {
                Some(name) => {
                    let is_lib = kinds.iter().any(|k| matches!(*k, "lib" | "rlib" | "cdylib" | "dylib" | "proc-macro"));
                    if !fresh {
                        on(Event::Compiled);
                    }
                    if is_lib {
                        if name == project.package && kinds.contains(&"cdylib") {
                            run.library = files.iter().find(|f| is_shared_library(f)).cloned();
                        }
                        let rlib = files.iter().find(|f| f.extension().is_some_and(|e| e == "rlib")).cloned();
                        run.game.push((name, fresh, rlib));
                    }
                }
                // (A build script is compiled with its crate, which is named then.)
                None if !kinds.contains(&"custom-build") && !kinds.contains(&"bin") => {
                    let name = v["target"]["name"].as_str().unwrap_or("?").to_string();
                    if !fresh {
                        run.foreign.push(name.clone());
                    }
                    run.others.push(name);
                }
                None => {}
            }
        }
        Some("compiler-message") => {
            let level = v["message"]["level"].as_str().unwrap_or_default();
            if level == "error" || level == "warning" {
                // "error: aborting due to..." and the warning count repeat what was said.
                let text = v["message"]["message"].as_str().unwrap_or_default();
                if text.starts_with("aborting due to") || text.contains("warning emitted") || text.contains("warnings emitted") {
                    return;
                }
                if level == "error" {
                    run.errors += 1;
                }
                let rendered = v["message"]["rendered"].as_str().unwrap_or_default().trim_end().to_string();
                on(Event::Diagnostic { error: level == "error", rendered });
            }
        }
        _ => {}
    }
}

/// One cargo run. `on_library` is called once, when the game's library has
/// been built (its message arrives before the player is linked).
fn run_cargo(
    project: &GameProject,
    request: &Request,
    build_id: &str,
    wrapper: &Path,
    on: &mut impl FnMut(Event),
    on_library: &mut dyn FnMut(&CargoRun, &mut dyn FnMut(Event)),
) -> CargoRun {
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(&project.manifest_dir).arg("build");
    match &project.player_bin {
        // Through the whole workspace: the features the editor was built with.
        Some(bin) => cmd.args(["--workspace", "--bin", bin]),
        None => cmd.args(["--workspace", "--lib"]),
    };
    cmd.args(["--message-format", "json"]);
    if request.release {
        cmd.arg("--release");
    }
    let dirs = std::env::join_paths([&project.project_dir]).unwrap_or_else(|_| project.project_dir.clone().into_os_string());
    quiet(&mut cmd)
        .env("RUSTC_WRAPPER", wrapper)
        .env(editor_runtime::game_code::BUILD_ID_ENV, build_id)
        .env(GAME_DIRS_ENV, dirs)
        .env(OPT_LEVEL_ENV, if request.unoptimized { "0" } else { "" })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut run = CargoRun::default();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            run.stderr = format!("could not run cargo ({e}): the game's code needs the Rust toolchain on the PATH");
            return run;
        }
    };
    let stderr = child.stderr.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = s.read_to_string(&mut text);
            text
        })
    });
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                let had_library = run.library.is_some();
                read_message(&v, project, &mut run, on);
                if !had_library && run.library.is_some() {
                    on_library(&run, on);
                }
            }
        }
    }
    run.success = child.wait().is_ok_and(|s| s.success());
    run.stderr = stderr.and_then(|h| h.join().ok()).unwrap_or_default();
    run
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// What decides the types of the code in `sources`, as one value to compare:
/// its identity, or its whole text where this editor can't read it.
fn shape_of(sources: &[super::signature::Source], release: bool) -> String {
    super::signature::identity(sources, release, 0).unwrap_or_else(|_| {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for source in sources {
            (&source.label, &source.text).hash(&mut hasher);
        }
        format!("u{:016x}", hasher.finish())
    })
}

/// The id of a build with the game's crates unoptimized: cargo does not see
/// that flag, so the two kinds are told apart like two versions of the code.
fn variant(id: String, unoptimized: bool) -> String {
    if unoptimized { format!("{id}o0") } else { id }
}

/// The status line of a full build: which files changed what the game's
/// types are (`first`: nothing to compare with).
fn full_build_status(changed: &[String], first: bool) -> String {
    let short = |label: &String| label.rsplit('/').next().unwrap_or(label).to_string();
    let names: Vec<String> = changed.iter().take(3).map(short).collect();
    let more = changed.len().saturating_sub(names.len());
    match (names.is_empty() || first, more) {
        (true, _) => "Compiling game code (a full build)…".into(),
        (false, 0) => format!("Compiling game code (a full build: its types changed in {})…", names.join(", ")),
        (false, more) => format!("Compiling game code (a full build: its types changed in {} and {more} more)…", names.join(", ")),
    }
}

/// [`signature::parts`](super::signature::parts) of the last build that was started.
fn read_parts(path: &Path) -> Vec<(String, u64)> {
    let Some(v) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return Vec::new();
    };
    v.as_object()
        .map(|o| o.iter().filter_map(|(k, h)| Some((k.clone(), u64::from_str_radix(h.as_str()?, 16).ok()?))).collect())
        .unwrap_or_default()
}

fn write_parts(path: &Path, parts: &[(String, u64)]) {
    let map: serde_json::Map<String, Value> = parts.iter().map(|(k, h)| (k.clone(), Value::String(format!("{h:x}")))).collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, Value::Object(map).to_string());
}

/// A file's modification time, as a number to write down.
fn stamp(path: &Path) -> Option<u128> {
    modified(path)?.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_nanos())
}

/// What the last build through the editor left in the target folder: the
/// build id all of the game's crates were compiled under, and the time of
/// each one's library file (package name -> [`stamp`]).
#[derive(Default, Debug, Clone, PartialEq)]
pub struct Record {
    pub id: String,
    pub artifacts: HashMap<String, u128>,
}

impl Record {
    pub fn file(hot_dir: &Path, release: bool) -> PathBuf {
        hot_dir.join(if release { "built-release.json" } else { "built-debug.json" })
    }

    pub fn read(path: &Path) -> Self {
        let Some(v) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            return Self::default();
        };
        let artifacts = v["artifacts"]
            .as_object()
            .map(|o| o.iter().filter_map(|(k, t)| Some((k.clone(), t.as_str()?.parse().ok()?))).collect())
            .unwrap_or_default();
        Self { id: v["id"].as_str().unwrap_or_default().to_string(), artifacts }
    }

    pub fn write(&self, path: &Path) {
        // The times as text: JSON numbers don't hold nanoseconds.
        let artifacts: serde_json::Map<String, Value> = self.artifacts.iter().map(|(k, t)| (k.clone(), Value::String(t.to_string()))).collect();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, serde_json::json!({ "id": self.id, "artifacts": artifacts }).to_string());
    }

    /// What `run` left: the libraries of the game's crates as they are now.
    fn of(id: &str, run: &CargoRun) -> Self {
        let artifacts = run.game.iter().filter_map(|(name, _, rlib)| Some((name.clone(), stamp(rlib.as_deref()?)?))).collect();
        Self { id: id.to_string(), artifacts }
    }
}

/// The game's crates that are up to date for cargo but are not the files
/// the last build through the editor wrote: built outside the editor since.
fn built_outside(run: &CargoRun, record: &Record) -> Vec<String> {
    run.game
        .iter()
        .filter(|(name, fresh, rlib)| *fresh && rlib.as_deref().and_then(stamp) != record.artifacts.get(name).copied())
        .map(|(name, ..)| name.clone())
        .collect()
}

/// The package whose dependencies are what the editor is made of.
const EDITOR_PACKAGE: &str = "editor_app";

/// The library crates the editor is made of, by crate name (`cargo
/// metadata` with the dependency graph: about a second, asked only when a
/// crate that is not the game's was compiled). `None`: cargo did not say.
fn editor_crates(project: &GameProject) -> Option<HashSet<String>> {
    let out = quiet(Command::new(cargo_program()).current_dir(&project.manifest_dir).args(["metadata", "--format-version", "1"])).output().ok()?;
    if !out.status.success() {
        return None;
    }
    crates_of(&serde_json::from_slice(&out.stdout).ok()?, EDITOR_PACKAGE)
}

/// [`editor_crates`]' reading of cargo's answer: `root` and everything it depends on.
fn crates_of(v: &Value, root: &str) -> Option<HashSet<String>> {
    let packages = v["packages"].as_array()?;
    let id_of_root = packages.iter().find(|p| p["name"] == root)?["id"].as_str()?;
    let nodes: HashMap<&str, Vec<&str>> = v["resolve"]["nodes"]
        .as_array()?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n["dependencies"].as_array()?.iter().filter_map(Value::as_str).collect())))
        .collect();
    let mut reached: HashSet<&str> = HashSet::new();
    let mut stack = vec![id_of_root];
    while let Some(id) = stack.pop() {
        if reached.insert(id) {
            stack.extend(nodes.get(id).into_iter().flatten().copied());
        }
    }
    let mut names = HashSet::new();
    for package in packages.iter().filter(|p| p["id"].as_str().is_some_and(|id| reached.contains(id))) {
        for target in package["targets"].as_array().into_iter().flatten() {
            if let Some(name) = target["name"].as_str() {
                names.insert(name.replace('-', "_"));
            }
        }
    }
    Some(names)
}

/// The crates among `compiled` that the editor is made of (all of them when
/// cargo could not say which are).
fn of_the_editor(compiled: &[String], editor: Option<&HashSet<String>>) -> Vec<String> {
    match editor {
        Some(crates) => compiled.iter().filter(|n| crates.contains(&n.replace('-', "_"))).cloned().collect(),
        None => compiled.to_vec(),
    }
}

fn clean_packages(project: &GameProject, release: bool, packages: &[String], own_package: bool) {
    if own_package {
        // Not `cargo clean -p`: it removes files by target name, and a
        // project's programs are named `editor` and `player` like two of
        // the engine's crates in the same build folder (`game_build::clean_package`).
        let libs: Vec<String> = packages.iter().map(|p| if *p == project.package { project.lib_name.clone() } else { p.replace('-', "_") }).collect();
        if let Err(e) = crate::game_build::forget_package_builds(packages, &libs) {
            bevy::log::warn!("Game code: could not clean the last build of {}: {e}", packages.join(", "));
        }
        return;
    }
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(&project.manifest_dir).arg("clean");
    for p in packages {
        cmd.args(["-p", p]);
    }
    if release {
        cmd.arg("--release");
    }
    let _ = quiet(&mut cmd).output();
}

/// Build the game's library and copy it for loading (blocking; reports through `on`).
pub fn run(request: Request, mut on: impl FnMut(Event)) {
    let result = build(&request, &mut on);
    on(Event::Finished(result));
}

fn build(request: &Request, on: &mut impl FnMut(Event)) -> Result<(), Failure> {
    let started = Instant::now();
    let mut project = resolve(&request.manifest, &request.project_dir).map_err(Failure::Other)?;
    if request.own_package {
        project.player_bin = None;
    }
    let project = project;
    let wrapper = ensure_wrapper(&project.target_dir).map_err(Failure::Other)?;
    let record_file = Record::file(&request.hot_dir, request.release);
    let record = Record::read(&record_file);
    let sources = super::signature::collect(&project.packages, &project.workspace_root);
    // An id that was unloaded for good can't be loaded again, and the loaded
    // one can't be when a fresh start was asked for or the game's plugins
    // can't be built twice under one identity.
    let no_reuse = request.fresh || !super::signature::reusable(&sources);
    let taken = |id: &str| request.retired.contains(id) || (no_reuse && request.loaded.as_ref().is_some_and(|(loaded, _)| loaded == id));
    let identity = (0..)
        .map(|salt| super::signature::identity(&sources, request.release, salt).map(|id| variant(id, request.unoptimized)))
        .find(|id| !id.as_ref().is_ok_and(|id| taken(id)))
        .unwrap_or_else(|| Err("no build id".into()));
    // A source file that does not parse: rustc says what is wrong with it
    // (under the id that is there, so nothing is cleaned for a typo).
    let parsed = identity.is_ok();
    let build_id = identity.unwrap_or_else(|_| if record.id.is_empty() { "unparsed".into() } else { record.id.clone() });
    // rustc reads the files after this: a save in between (a new field, say)
    // would be compiled under an identity that stands for the old types. So
    // the sources are read again when the library is there, and a library
    // of code whose shape is not the one hashed here is not handed over.
    let shape = shape_of(&sources, request.release);
    let stale = std::cell::Cell::new(false);
    bevy::log::debug!(
        "build id {build_id} (on disk: {:?}, loaded: {:?}, reuse allowed: {}, parsed: {parsed})",
        record.id,
        request.loaded.as_ref().map(|(id, _)| id),
        !no_reuse
    );

    // Which files made the identity another one than the last build's.
    let parts_file = request.hot_dir.join(if request.release { "parts-release.json" } else { "parts-debug.json" });
    let full_build_of = super::signature::parts(&sources)
        .map(|now| {
            let before = read_parts(&parts_file);
            write_parts(&parts_file, &now);
            full_build_status(&super::signature::changed_parts(&before, &now), before.is_empty())
        })
        .unwrap_or_else(|_| full_build_status(&[], true));

    let editor: OnceCell<Option<HashSet<String>>> = OnceCell::new();
    let engine_compiled = |run: &CargoRun| -> Vec<String> {
        if run.foreign.is_empty() {
            return Vec::new();
        }
        let normal = |name: &str| name.replace('-', "_");
        let (mut rebuilt, new): (Vec<String>, Vec<String>) =
            run.foreign.iter().cloned().partition(|name| request.linked.iter().any(|l| normal(l) == normal(name)));
        if !new.is_empty() {
            rebuilt.extend(of_the_editor(&new, editor.get_or_init(|| editor_crates(&project)).as_ref()));
        }
        rebuilt
    };
    // One attempt under `build_id`. The library is handed over as soon as it
    // is built, while cargo goes on to link the game's player: everything it
    // is made of was reported before it.
    // `loadable`: whether its library may be loaded.
    let attempt = |build_id: &str, record: Record, loadable: bool, on: &mut dyn FnMut(Event)| -> (CargoRun, Option<Result<(), String>>) {
        let mut record = record;
        if record.id != build_id {
            // Another identity: all of the game's crates are built for it
            // (and the previous one's incremental caches go).
            let _ = std::fs::remove_file(&record_file);
            let all: Vec<String> = project.packages.iter().map(|(name, _)| name.clone()).collect();
            clean_packages(&project, request.release, &all, request.own_package);
            record = Record { id: build_id.to_string(), artifacts: HashMap::new() };
            on(Event::Status(full_build_of.clone()));
        } else {
            on(Event::Status("Compiling game code…".into()));
        }
        let delivered: RefCell<Option<Result<(), String>>> = RefCell::new(None);
        let deliver = |run: &CargoRun, on: &mut dyn FnMut(Event), check_outside: bool| {
            if !engine_compiled(run).is_empty() || (check_outside && !built_outside(run, &record).is_empty()) {
                return;
            }
            let Some((built, library_time)) = run.library.as_deref().and_then(|p| Some((p, modified(p)?))) else { return };
            if shape_of(&super::signature::collect(&project.packages, &project.workspace_root), request.release) != shape {
                stale.set(true);
                return;
            }
            Record::of(build_id, run).write(&record_file);
            if request.loaded.as_ref().is_some_and(|(id, time)| id == build_id && *time == library_time) {
                on(Event::UpToDate);
                *delivered.borrow_mut() = Some(Ok(()));
                return;
            }
            *delivered.borrow_mut() = Some(copy_for_loading(built, &request.hot_dir).map(|library| {
                on(Event::Library(Box::new(Built {
                    project: project.clone(),
                    build_id: build_id.to_string(),
                    library,
                    library_time,
                    crates: run.others.clone(),
                    compiled: run.game.iter().filter(|(_, fresh, _)| !fresh).count(),
                    seconds: started.elapsed().as_secs_f32(),
                })));
            }));
        };
        let mut on_event = |e: Event| on(e);
        let mut run = run_cargo(&project, request, build_id, &wrapper, &mut on_event, &mut |run, on| {
            if loadable {
                deliver(run, on, true)
            }
        });
        // (Also after a failed run: the game's player may not link against a
        // library another build left under the same name.)
        if loadable && delivered.borrow().is_none() && !stale.get() && engine_compiled(&run).is_empty() {
            let outside = built_outside(&run, &record);
            if !outside.is_empty() {
                // The same file names, without the identity: build them anew.
                clean_packages(&project, request.release, &outside, request.own_package);
                run = run_cargo(&project, request, build_id, &wrapper, &mut on_event, &mut |run, on| deliver(run, on, false));
            }
        }
        (run, delivered.into_inner())
    };

    let mut on_event = |e: Event| on(e);
    let (mut run, mut delivered) = attempt(&build_id, record, parsed, &mut on_event);
    if !parsed && run.success {
        // rustc reads what this editor's parser does not: without a reading
        // of the code, every version of it is an identity of its own.
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for source in &sources {
            (&source.label, &source.text).hash(&mut hasher);
        }
        let text_hash = hasher.finish();
        let build_id =
            (0..).map(|salt| variant(format!("u{text_hash:016x}s{salt}"), request.unoptimized)).find(|id| !taken(id)).unwrap_or_default();
        (run, delivered) = attempt(&build_id, Record::read(&record_file), true, &mut on_event);
    }
    if stale.get() {
        return Err(Failure::Stale);
    }
    if let Some(Err(e)) = delivered {
        return Err(Failure::Other(e));
    }
    if !run.success {
        return Err(if run.errors > 0 {
            Failure::Compile { errors: run.errors }
        } else {
            let tail = last_lines(&run.stderr, 4);
            Failure::Other(if tail.is_empty() { "cargo failed".into() } else { tail })
        });
    }
    if delivered.is_some() {
        return Ok(());
    }
    let engine = engine_compiled(&run);
    if !engine.is_empty() {
        return Err(Failure::EngineChanged { crates: engine });
    }
    Err(Failure::Other(format!(
        "cargo built no shared library for {}: its [lib] needs crate-type = [\"rlib\", \"cdylib\"]",
        project.package
    )))
}

/// The editor loads a copy with a name of its own: cargo can then write the
/// next build over its file (Windows locks a loaded library, and writing
/// into one that is loaded would change it under the running code), and the
/// OS loads each copy as a separate library.
fn copy_for_loading(built: &Path, hot_dir: &Path) -> Result<PathBuf, String> {
    static COPIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    std::fs::create_dir_all(hot_dir).map_err(|e| format!("{}: {e}", hot_dir.display()))?;
    let stem = built.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
    let ext = built.extension().and_then(|s| s.to_str()).unwrap_or("so");
    let n = COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let dest = hot_dir.join(format!("{stem}-{n}-{}.{ext}", std::process::id()));
    std::fs::copy(built, &dest).map_err(|e| format!("could not copy {} to {}: {e}", built.display(), dest.display()))?;
    Ok(dest)
}

/// Remove the library copies earlier editor runs left in `hot_dir` (the
/// ones another running editor still has loaded stay: Windows refuses, and
/// on other systems a file of a live process id is skipped).
pub fn remove_old_copies(hot_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(hot_dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_shared_library(&path) {
            continue;
        }
        let pid = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit('-').next()).and_then(|p| p.parse::<u32>().ok());
        if pid.is_some_and(|p| p != std::process::id() && process_alive(p)) {
            continue;
        }
        let _ = std::fs::remove_file(&path);
    }
}

/// Remove this editor's earlier library copies in `hot_dir`, all but
/// `current`. They stay loaded (their code may still be called, see
/// `generation`): where the OS keeps a deleted file that is mapped, this
/// only frees the name and, once the editor closes, the disk. Windows
/// refuses to delete a loaded library; there the copies go at the next
/// start ([`remove_old_copies`]).
pub fn remove_superseded_copies(hot_dir: &Path, current: &Path) {
    if !cfg!(unix) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(hot_dir) else { return };
    let own = format!("-{}", std::process::id());
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.ends_with(&own));
        if ours && is_shared_library(&path) && path != current {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    Path::new("/proc").is_dir() && Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(not(unix))]
fn process_alive(_pid: u32) -> bool {
    // Windows: removing a loaded library fails by itself.
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_status_of_a_full_build() {
        let files = |n: usize| -> Vec<String> { (0..n).map(|i| format!("game/src/f{i}.rs")).collect() };
        assert_eq!(full_build_status(&files(1), false), "Compiling game code (a full build: its types changed in f0.rs)…");
        assert_eq!(full_build_status(&files(5), false), "Compiling game code (a full build: its types changed in f0.rs, f1.rs, f2.rs and 2 more)…");
        // The first build, a clean one, an identity that had to be left.
        assert_eq!(full_build_status(&files(2), true), "Compiling game code (a full build)…");
        assert_eq!(full_build_status(&[], false), "Compiling game code (a full build)…");

        let file = std::env::temp_dir().join(format!("bevy_editor_parts_{}.json", std::process::id()));
        let parts = vec![("game/src/lib.rs".to_string(), u64::MAX), ("Cargo.lock".to_string(), 7)];
        write_parts(&file, &parts);
        let mut read = read_parts(&file);
        read.sort();
        let mut expected = parts.clone();
        expected.sort();
        assert_eq!(read, expected);
        let _ = std::fs::remove_file(&file);
        assert!(read_parts(&file).is_empty());
    }

    #[test]
    fn manifests_that_declare_a_cdylib() {
        assert!(declares_cdylib("[lib]\ncrate-type = [\"rlib\", \"cdylib\"]\n"));
        assert!(declares_cdylib("[lib]\npath = \"src/lib.rs\"\ncrate-type=[\"cdylib\",\"rlib\"] # hot reload\n"));
        assert!(!declares_cdylib("[lib]\npath = \"src/lib.rs\"\n"));
        assert!(!declares_cdylib("[lib]\n# crate-type = [\"rlib\", \"cdylib\"]\n"));
        assert!(!declares_cdylib("[lib]\ncrate-type = [\"rlib\", \"dylib\"]\n"));
        assert!(declares_cdylib("[lib]\ncrate-type = [\n    \"rlib\",\n    \"cdylib\", # the editor loads it\n]\n"));
        assert!(!declares_cdylib("[lib]\ncrate-type = [\"rlib\"]\n[package.metadata]\nnote = [\"cdylib\"]\n"));
    }

    fn metadata() -> Value {
        json!({
            "workspace_root": "/w",
            "target_directory": "/w/target",
            "packages": [
                { "name": "editor", "manifest_path": "/w/crates/editor/Cargo.toml", "targets": [{ "kind": ["lib"], "name": "editor", "src_path": "/w/crates/editor/src/lib.rs" }] },
                { "name": "ck_core", "manifest_path": "/w/games/ck/crates/ck_core/Cargo.toml", "targets": [{ "kind": ["lib"], "name": "ck_core", "src_path": "x" }] },
                { "name": "ck-game", "manifest_path": "/w/games/ck/crates/ck_game/Cargo.toml", "targets": [
                    { "kind": ["rlib", "cdylib"], "name": "ck-game", "src_path": "/w/games/ck/crates/ck_game/src/lib.rs" },
                    { "kind": ["bin"], "name": "capture-kit-editor", "src_path": "/w/games/ck/crates/ck_game/src/bin/editor.rs" },
                    { "kind": ["bin"], "name": "capture-kit", "src_path": "/w/games/ck/crates/ck_game/src/bin/player.rs" },
                ] },
            ],
        })
    }

    #[test]
    fn the_game_in_cargos_metadata() {
        let p = project_from_metadata(&metadata(), Path::new("/w/games/ck/crates/ck_game/Cargo.toml"), Path::new("/w/games/ck")).unwrap();
        assert_eq!(p.package, "ck-game");
        assert_eq!(p.lib_name, "ck_game");
        assert_eq!(p.player_bin.as_deref(), Some("capture-kit"));
        assert_eq!(p.workspace_root, PathBuf::from("/w"));
        let names: Vec<&str> = p.packages.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["ck_core", "ck-game"], "the crates under the project folder, not the engine's");
        let err = project_from_metadata(&metadata(), Path::new("/w/games/ck/crates/ck_core/Cargo.toml"), Path::new("/w/games/ck"));
        assert!(err.unwrap_err().contains("cdylib"));
    }

    #[test]
    fn the_player_among_the_binaries() {
        let b = |n: &str, s: &str| (n.to_string(), s.to_string());
        assert_eq!(pick_player_bin(&[b("x-editor", "/c/src/bin/editor.rs"), b("x", "/c/src/bin/player.rs")]).as_deref(), Some("x"));
        assert_eq!(pick_player_bin(&[b("x", "/c/src/main.rs")]).as_deref(), Some("x"));
        assert_eq!(pick_player_bin(&[b("x-editor", "/c/src/bin/ed.rs"), b("game", "/c/src/bin/run.rs")]).as_deref(), Some("game"));
        assert_eq!(pick_player_bin(&[b("x-editor", "/c/src/bin/editor.rs")]), None);
    }

    #[test]
    fn cargo_messages() {
        let project = project_from_metadata(&metadata(), Path::new("/w/games/ck/crates/ck_game/Cargo.toml"), Path::new("/w/games/ck")).unwrap();
        let mut run = CargoRun::default();
        let mut compiled = 0;
        let mut errors = Vec::new();
        let mut on = |e: Event| match e {
            Event::Compiled => compiled += 1,
            Event::Diagnostic { error: true, rendered } => errors.push(rendered),
            _ => {}
        };
        let artifact = |manifest: &str, kinds: Value, fresh: bool, files: Value| {
            json!({ "reason": "compiler-artifact", "manifest_path": manifest, "fresh": fresh, "filenames": files, "target": { "kind": kinds, "name": "t" } })
        };
        for v in [
            artifact("/reg/bevy/Cargo.toml", json!(["lib"]), true, json!(["/t/libbevy.rlib"])),
            artifact("/w/games/ck/crates/ck_core/Cargo.toml", json!(["lib"]), true, json!(["/t/libck_core.rlib"])),
            artifact("/w/games/ck/crates/ck_game/Cargo.toml", json!(["rlib", "cdylib"]), false, json!(["/t/libck_game.rlib", "/t/libck_game.so"])),
            artifact("/w/games/ck/crates/ck_game/Cargo.toml", json!(["bin"]), false, json!([])),
            json!({ "reason": "compiler-message", "message": { "level": "error", "message": "mismatched types", "rendered": "error[E0308]: mismatched types\n" } }),
            json!({ "reason": "compiler-message", "message": { "level": "error", "message": "aborting due to 1 previous error", "rendered": "x" } }),
        ] {
            read_message(&v, &project, &mut run, &mut on);
        }
        assert_eq!(run.library, Some(PathBuf::from("/t/libck_game.so")));
        assert_eq!(run.game.len(), 2, "the libraries of the game's crates");
        assert!(run.foreign.is_empty(), "an up-to-date engine crate is fine");
        read_message(&artifact("/w/crates/editor/Cargo.toml", json!(["custom-build"]), false, json!([])), &project, &mut run, &mut on);
        assert!(run.foreign.is_empty(), "a build script comes with its crate");
        read_message(&artifact("/w/crates/editor/Cargo.toml", json!(["lib"]), false, json!([])), &project, &mut run, &mut on);
        assert_eq!(run.foreign, ["t"], "a crate that is not the game's was compiled");
        assert_eq!(run.others, ["t", "t"], "every library crate that is not the game's (bevy, then editor)");
        assert_eq!((compiled, run.errors), (2, 1));
        assert_eq!(errors, ["error[E0308]: mismatched types"]);
    }

    #[test]
    fn crates_rebuilt_outside_the_editor() {
        let dir = std::env::temp_dir().join(format!("bevy_editor_hot_outside_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rlib = dir.join("libcore.rlib");
        std::fs::write(&rlib, "a").unwrap();
        let run = |fresh| CargoRun { game: vec![("core".into(), fresh, Some(rlib.clone()))], ..Default::default() };
        let written = Record::of("d1", &run(false));
        assert_eq!(written.artifacts.get("core").copied(), stamp(&rlib));
        assert!(built_outside(&run(true), &written).is_empty(), "the file the editor's build wrote");
        let other = Record { id: "d1".into(), artifacts: HashMap::from([("core".to_string(), 1)]) };
        assert_eq!(built_outside(&run(true), &other), ["core"], "another file under the same name");
        assert_eq!(built_outside(&run(true), &Record::default()), ["core"], "a file nobody wrote down");
        assert!(built_outside(&run(false), &other).is_empty(), "compiled by this build");

        let file = Record::file(&dir, false);
        assert_ne!(file, Record::file(&dir, true));
        written.write(&file);
        assert_eq!(Record::read(&file), written);
        assert_eq!(Record::read(&dir.join("missing.json")), Record::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_crates_the_editor_is_made_of() {
        let package = |name: &str, target: &str| json!({ "name": name, "id": format!("id-{name}"), "targets": [{ "name": target, "kind": ["lib"] }] });
        let node = |name: &str, deps: &[&str]| json!({ "id": format!("id-{name}"), "dependencies": deps.iter().map(|d| format!("id-{d}")).collect::<Vec<_>>() });
        let v = json!({
            "packages": [package("editor_app", "editor_app"), package("bevy", "bevy"), package("smol-str", "smol_str"), package("my_game", "my_game"), package("rand", "rand")],
            "resolve": { "nodes": [node("editor_app", &["bevy"]), node("bevy", &["smol-str"]), node("smol-str", &[]), node("my_game", &["bevy", "rand"]), node("rand", &[])] },
        });
        let editor = crates_of(&v, "editor_app").unwrap();
        assert!(editor.contains("bevy") && editor.contains("smol_str") && editor.contains("editor_app"));
        assert!(!editor.contains("rand") && !editor.contains("my_game"));
        let compiled = vec!["rand".to_string(), "smol-str".to_string()];
        assert_eq!(of_the_editor(&compiled, Some(&editor)), ["smol-str"], "the game's new dependency is the game's business");
        assert_eq!(of_the_editor(&compiled, None), compiled, "not knowing is not a yes");
        assert!(crates_of(&v, "no_such_package").is_none());
    }

    #[test]
    fn failure_messages() {
        assert_eq!(Failure::Compile { errors: 1 }.message(), "1 compile error (see the Console)");
        let msg = Failure::EngineChanged { crates: vec!["a".into(), "b".into(), "c".into()] }.message();
        assert!(msg.contains("a, b and 1 more") && msg.contains("cargo run --bin bevy-editor"), "{msg}");
    }

    mod wrapper {
        use super::super::wrapper::*;

        #[test]
        fn a_crate_folder_inside_the_project() {
            assert!(is_inside("/home/me/games/g/crates/g", "/home/me/games/g", false));
            assert!(!is_inside("/home/me/games/g2", "/home/me/games/g", false));
            // Windows: one folder, several spellings.
            let cargo = r"C:\Users\me\engine\games\g\crates\g";
            for dir in [r"C:\Users\me\engine\games\g", r"c:\users\me\engine\games\g\", "C:/Users/me/engine/games/g", r"\\?\C:\Users\me\engine\games\g"] {
                assert!(is_inside(cargo, dir, true), "{dir}");
            }
            assert!(!is_inside(cargo, r"c:\users\me\engine\games\g2", true));
            assert!(!is_inside(r"C:\Users\me\engine\games\g2\crates\g", r"c:\users\me\engine\games\g", true));
            assert!(!is_inside(cargo, r"c:\users\me\engine\games\g", false));
        }

        #[test]
        fn the_identity_rustc_is_given() {
            assert_eq!(identity_args("d12ab"), ["-C".to_string(), "metadata=bevy-editor-game-d12ab".to_string()]);
            let lean = ["-C", "lto=off", "-C", "debuginfo=0", "-C", "strip=debuginfo"];
            assert_eq!(speed_args(None, false), lean);
            assert_eq!(speed_args(Some("0"), false), [&lean[..], &["-C", "opt-level=0"]].concat());
            assert_eq!(speed_args(Some("fast; rm"), false), lean);
            assert_eq!(speed_args(Some(""), true), ["-C", "lto=off"]);
        }
    }

    /// The wrapper compiles and passes a call that is not the game's through unchanged.
    #[test]
    fn wrapper_compiles_and_runs() {
        let dir = std::env::temp_dir().join(format!("bevy_editor_hot_wrapper_{}", std::process::id()));
        let exe = ensure_wrapper(&dir).expect("the wrapper compiles");
        assert_eq!(ensure_wrapper(&dir).unwrap(), exe, "kept for the next build");
        let out = Command::new(&exe).arg(rustc_program()).arg("--version").output().unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("rustc "));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
