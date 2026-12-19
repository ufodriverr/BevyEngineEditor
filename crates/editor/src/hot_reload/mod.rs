//! A project's Rust game code, compiled and reloaded while the editor runs,
//! like Unity's script reload: the window, the scene, the selection, the
//! undo history and every open panel stay as they are.
//!
//! The game's crate is built as a shared library ([`build`]) and loaded into
//! the editor's world ([`generation`]). When its source files change (saved
//! in the Code tab, by an IDE or by an LLM working on the project), or on
//! Recompile Game Code (Ctrl+R, `editor.recompile`), cargo builds in the
//! background while the editor stays usable; then, between two frames:
//!
//! 1. the scene's objects are written down as scene text;
//! 2. the old code is unloaded (its systems, resources, types and the world
//!    it built at start-up);
//! 3. the new library is loaded and its start-up systems run;
//! 4. the scene's objects get their components back from the text, by type
//!    name: a new field takes its default, a removed one is dropped, a
//!    component whose type is gone becomes a "Missing" card (nothing is
//!    lost; it returns when the type does).
//!
//! An edit that leaves the game's types alone (a system's body, a tuning
//! number: most edits) is compiled incrementally, in a few seconds; one that
//! changes them (a new field, a new component) is a full build of the
//! game's crates ([`signature`]).
//!
//! While the game plays, a finished build waits for Stop. A build that
//! fails changes nothing: the Console and the Code tab show rustc's errors
//! and the game's code that was loaded keeps running.
//!
//! Needs an editor that shares the engine with the game's library, built with
//! the `hot_reload` feature of this crate. There are two such editors:
//!
//! - the engine workspace's `bevy-editor` (`editor_app`'s `hot_reload`, on by
//!   default), which links Bevy as a shared library and loads the games of the
//!   workspace (`games/*`, `crate-type = ["rlib", "cdylib"]`);
//! - a project's own editor (`engine::run_editor!` in a project that is its
//!   own cargo package, see `editor_runtime::project_code`), where the whole
//!   engine is two dynamic libraries (`crates/engine_dylib`) and the project's
//!   package is the library ([`GameCode::own_package`]). The stock editor
//!   builds that editor and hands the project over to it (`game_build`).
//!
//! Without either, a game's own editor binary links the game in and Recompile
//! restarts (`game_build`).
//!
//! When a build starts is the user's choice (Preferences > Auto Recompile,
//! off by default): a changed source file only marks the code as changed,
//! and Recompile builds it. What the toolbar and the status bar show is
//! `game_build::CodeState`, which this module sets ([`code_state`]).

pub mod build;
pub mod generation;
pub mod signature;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Instant, SystemTime};

use bevy::prelude::*;
use editor_runtime::SimulationState;
use serde_json::{Value, json};

use crate::state::{EditorState, set_status};
use build::{Built, Event, Failure, GameProject};

/// Whether this editor can load game code at all: the loading code is
/// compiled in, and the program says that it shares the engine with the
/// libraries it loads (`editor_runtime::game_code::SharesEngine`).
pub fn enabled(world: &World) -> bool {
    cfg!(feature = "hot_reload") && world.contains_resource::<editor_runtime::game_code::SharesEngine>()
}

/// How long the source files must be quiet before an automatic build
/// starts (an IDE's "save all" and an LLM's edits come in bursts).
const QUIET_SECONDS: f64 = 0.3;

/// How long the editor waits for the first build when it opens, so that a
/// project whose code is already built opens with it (cargo then only
/// checks that nothing changed). A longer build goes on in the background.
const STARTUP_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

/// The project's game code and its builds.
#[derive(Resource)]
pub struct GameCode {
    /// The game crate's `Cargo.toml`.
    pub manifest: PathBuf,
    pub project_dir: PathBuf,
    /// What cargo said about it (after the first build).
    pub project: Option<GameProject>,
    /// Build when the source files change.
    pub auto: bool,
    job: Option<Job>,
    /// Built, waiting to be loaded (while the game plays).
    ready: Option<Built>,
    /// When the sources last changed since the last build started.
    changed_at: Option<f64>,
    /// When the last build started (see [`written_after`]).
    built_from: Option<SystemTime>,
    /// Why the last build or load failed.
    pub last_error: Option<String>,
    /// The engine itself changed: only a restart loads game code again.
    pub needs_restart: bool,
    pub last_reload: Option<Reload>,
    /// The next build is one under a new identity (Recompile from scratch,
    /// or the library could not take the loaded one's place).
    fresh: bool,
    /// The crates that are not the game's which the loaded libraries were
    /// built with (`build::Request::linked`).
    linked: std::collections::HashSet<String>,
    waiting_noted: bool,
    /// The project is its own cargo package and this is its own editor
    /// (module docs): built `--release` in the folder every project shares.
    pub own_package: bool,
    /// The sources changed since the last build started and nothing builds
    /// them yet: waiting for Recompile (Auto Recompile is off).
    changed: bool,
    /// rustc's errors in the build that failed last (0: cargo itself failed).
    last_errors: usize,
}

/// The last reload, for the status bar and `editor.info`.
#[derive(Clone, Debug, PartialEq)]
pub struct Reload {
    pub generation: u32,
    /// cargo's time.
    pub build_seconds: f32,
    /// Unload, load and the scene's restore.
    pub swap_seconds: f32,
    pub counts: generation::Counts,
}

struct Job {
    /// The library is built (and `ready`); cargo is linking the game's player.
    delivered: bool,
    events: Mutex<Receiver<Event>>,
    started: f64,
    compiled: usize,
    errors: usize,
    shown_seconds: u64,
}

impl GameCode {
    fn new(manifest: PathBuf, project_dir: PathBuf, own_package: bool, auto: bool) -> Self {
        Self {
            manifest,
            project_dir,
            project: None,
            auto,
            job: None,
            ready: None,
            changed_at: None,
            built_from: None,
            last_error: None,
            needs_restart: false,
            last_reload: None,
            fresh: false,
            linked: Default::default(),
            waiting_noted: false,
            own_package,
            changed: false,
            last_errors: 0,
        }
    }

    pub fn compiling(&self) -> bool {
        self.job.is_some()
    }

    /// The running build, for the screen: (when it started, the game's
    /// crates compiled so far, rustc's errors so far).
    pub fn progress(&self) -> Option<(f64, usize, usize)> {
        self.job.as_ref().filter(|job| !job.delivered).map(|job| (job.started, job.compiled, job.errors))
    }

    /// rustc's errors in the build that failed last.
    pub fn failed_errors(&self) -> usize {
        self.last_errors
    }

    /// Whether a change of `path` means the code must be built again.
    fn is_source(&self, path: &Path) -> bool {
        if self.own_package { crate::game_build::is_code_file(&self.project_dir, path) } else { is_source(path) }
    }

    fn hot_dir(&self) -> PathBuf {
        self.project_dir.join(".editor").join("hot")
    }
}

/// `editor.info` game_code (null when the project has no loadable code).
pub fn info(world: &World) -> Value {
    let Some(code) = world.get_resource::<GameCode>() else { return Value::Null };
    let loaded = world.get_resource::<generation::Loaded>();
    let current = loaded.and_then(|l| l.current.as_ref());
    json!({
        "mode": "hot_reload",
        // The same words as an editor that restarts uses (`game_build::CodeState`).
        "state": code_state(world).name(),
        "kind": if code.own_package { "project" } else { "engine_workspace" },
        "crate_dir": code.manifest.parent().map(|d| d.display().to_string()),
        "package": code.project.as_ref().map(|p| p.package.clone()),
        "player_bin": code.project.as_ref().and_then(|p| p.player_bin.clone()),
        "release": !cfg!(debug_assertions),
        "auto_recompile": code.auto,
        // Until the library is built (cargo may still be linking the game's player).
        // Also a build that is about to start: files changed a moment ago,
        // or a request came while the last build was finishing.
        "compiling": code.job.as_ref().is_some_and(|j| !j.delivered) || (code.changed_at.is_some() && !code.needs_restart),
        // Built and waiting for Stop.
        "pending": code.ready.is_some(),
        "loaded": current.is_some(),
        "generation": current.map(|g| g.number),
        "last_error": code.last_error,
        "needs_restart": code.needs_restart,
        "last_reload": code.last_reload.as_ref().map(|r| json!({
            "generation": r.generation,
            "build_seconds": r.build_seconds,
            "swap_seconds": r.swap_seconds,
            "systems": r.counts.systems,
            "resources": r.counts.resources,
            "types": r.counts.types,
            "objects": r.counts.objects,
        })),
    })
}

/// PostStartup, before the scene opens (standalone): find the project's
/// game code and build it; a build that is already there is loaded at once.
pub fn startup(world: &mut World) {
    let Some(project_dir) = world.resource::<EditorState>().mode.project_dir().cloned() else { return };
    // An editor with a game linked in (its own binary) keeps that game.
    if world.contains_resource::<editor_runtime::game_code::GameCrate>() {
        return;
    }
    // A project that is its own cargo package is loaded by its own editor,
    // which shares the engine's dynamic libraries with it. Every other
    // editor builds that one and hands over (`game_build::check_on_start`).
    let own_package = editor_runtime::project_code::has_code(&project_dir);
    let manifest = if own_package {
        if !enabled(world) || !world.contains_resource::<editor_runtime::game_code::LoadsProjectCode>() {
            return;
        }
        project_dir.join(editor_runtime::project_code::MANIFEST)
    } else {
        let Some(manifest) = build::find_manifest(&project_dir) else {
            if let Some(plain) = build::find_plain_library(&project_dir) {
                info!(
                    "{} has Rust code the editor could load and reload: add `crate-type = [\"rlib\", \"cdylib\"]` to its [lib] \
                     and `editor_runtime::export_game!(YourPlugin);` to its lib.rs (docs/GAME_CODE.md).",
                    plain.display()
                );
            }
            return;
        };
        if !enabled(world) {
            warn!(
                "This project has Rust game code ({}), but this editor was built without hot reload, so it is not loaded. \
                 Run the editor from the engine's workspace (`cargo run --bin bevy-editor -- --project <folder>`).",
                manifest.display()
            );
            return;
        }
        manifest
    };
    let auto = world.resource::<crate::game_build::GameCode>().auto_recompile;
    let code = GameCode::new(manifest, project_dir, own_package, auto);
    build::remove_old_copies(&code.hot_dir());
    world.insert_resource(code);
    world.init_resource::<generation::Loaded>();
    world.init_resource::<generation::LiveGeneration>();
    start_build(world);
    // An up-to-date build takes cargo a second: open with the game's code.
    let waiting_since = Instant::now();
    // (Until the library is there: cargo goes on to link the game's player.)
    while world.resource::<GameCode>().job.is_some()
        && world.resource::<GameCode>().ready.is_none()
        && waiting_since.elapsed() < STARTUP_WAIT
    {
        std::thread::sleep(std::time::Duration::from_millis(15));
        poll_job(world);
    }
    if world.resource::<GameCode>().ready.is_some() {
        swap(world);
    } else if world.resource::<GameCode>().job.is_some() {
        set_status(world, "Compiling game code… (the scene shows the game's components as Missing until it is loaded)");
    }
}

/// Recompile Game Code (Ctrl+R, `editor.recompile`): build now. `clean`:
/// from scratch, under a new identity (every type of the game is made anew;
/// for when the loaded code misbehaves in a way a fresh start would cure).
pub fn request(world: &mut World, clean: bool) -> Result<(), String> {
    let code = world.get_resource::<GameCode>().ok_or("this project has no game code to compile")?;
    if code.needs_restart {
        return Err("the engine was rebuilt while the editor ran: restart the editor".into());
    }
    if clean {
        world.resource_mut::<GameCode>().fresh = true;
    }
    if world.resource::<GameCode>().compiling() {
        // The sources may have changed since that build started.
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        world.resource_mut::<GameCode>().changed_at = Some(now - QUIET_SECONDS);
        return Ok(());
    }
    start_build(world);
    Ok(())
}

/// The project's files changed (`file_watch`): Rust sources and manifests
/// start a build once they are quiet.
pub fn files_changed(world: &mut World, paths: &[PathBuf]) {
    let Some(code) = world.get_resource::<GameCode>() else { return };
    if !paths.iter().any(|p| code.is_source(p) && written_after(p, code.built_from)) {
        return;
    }
    mark_changed(world);
}

/// The code on disk is no longer what was built last: with Auto Recompile a
/// build starts once the files are quiet, else it waits for Recompile.
pub fn mark_changed(world: &mut World) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let Some(mut code) = world.get_resource_mut::<GameCode>() else { return };
    code.changed = true;
    if code.auto {
        code.changed_at = Some(now);
    }
}

/// Auto Recompile on or off (Preferences). Turned on with changed code
/// waiting, that code is built now.
pub fn set_auto(world: &mut World, on: bool) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let Some(mut code) = world.get_resource_mut::<GameCode>() else { return };
    code.auto = on;
    if on && code.changed && code.changed_at.is_none() {
        code.changed_at = Some(now);
    }
}

/// Where the code stands, in the words of the toolbar's Recompile button and
/// the status bar (`game_build::CodeState`, also `editor.game_code` state).
pub fn code_state(world: &World) -> crate::game_build::CodeState {
    use crate::game_build::CodeState;
    let Some(code) = world.get_resource::<GameCode>() else { return CodeState::NoCode };
    if code.needs_restart {
        let message = code.last_error.clone().unwrap_or_else(|| "the engine was rebuilt: restart the editor".into());
        return CodeState::Failed { message, errors: 0 };
    }
    // A build runs, or starts as soon as the files are quiet.
    if code.job.as_ref().is_some_and(|job| !job.delivered) || code.changed_at.is_some() {
        return CodeState::Compiling;
    }
    if code.ready.is_some() {
        return CodeState::Compiled;
    }
    if code.changed {
        return CodeState::Changed;
    }
    if let Some(message) = &code.last_error {
        return CodeState::Failed { message: message.clone(), errors: code.last_errors };
    }
    CodeState::UpToDate
}

/// Whether the build that started at `build` can have missed what is in
/// `path` now. The OS reports a save a moment after it happened, which can
/// be after Recompile was asked for it: a file last written before the build
/// started is in that build (cargo, too, goes by these times).
fn written_after(path: &Path, build: Option<SystemTime>) -> bool {
    let Some(build) = build else { return true };
    // Gone, or unreadable: something changed.
    let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else { return true };
    // A file system that keeps whole seconds can't tell the order.
    let whole_seconds = modified.duration_since(SystemTime::UNIX_EPOCH).is_ok_and(|d| d.subsec_nanos() == 0);
    whole_seconds || modified > build
}

/// A file whose change means the game's code must be built again.
pub fn is_source(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    path.extension().is_some_and(|e| e == "rs") || name == "Cargo.toml" || name == "Cargo.lock"
}

fn start_build(world: &mut World) {
    let loaded = world
        .get_resource::<generation::Loaded>()
        .and_then(|l| l.current.as_ref())
        .map(|g| (g.build_id.clone(), g.library_time));
    let retired = world.get_resource::<generation::Loaded>().map(|l| l.retired.clone()).unwrap_or_default();
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let unoptimized = match &world.resource::<crate::EditorState>().mode {
        crate::EditorMode::Standalone { config, .. } => config.fast_code_builds,
        _ => false,
    };
    // A project's own package: this computer's cargo settings, its place in
    // the build folder every project shares, and the engine it is built
    // against, which must be the one this editor has loaded.
    if world.resource::<GameCode>().own_package {
        let project_dir = world.resource::<GameCode>().project_dir.clone();
        if let Err(e) = crate::game_build::prepare_project_build(world, &project_dir) {
            let engine_changed = e == crate::game_build::ENGINE_CHANGED;
            let mut code = world.resource_mut::<GameCode>();
            code.changed_at = None;
            code.last_error = Some(e.clone());
            code.last_errors = 0;
            if engine_changed {
                code.needs_restart = true;
            }
            error!("Game code: {e}");
            set_status(world, format!("Game code: {e}"));
            return;
        }
    }
    let mut code = world.resource_mut::<GameCode>();
    code.changed = false;
    let request = build::Request {
        own_package: code.own_package,
        manifest: code.manifest.clone(),
        project_dir: code.project_dir.clone(),
        release: !cfg!(debug_assertions),
        fresh: std::mem::take(&mut code.fresh),
        loaded,
        retired,
        linked: code.linked.clone(),
        hot_dir: code.hot_dir(),
        unoptimized,
    };
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("game-code-build".into()).spawn(move || {
        build::run(request, |e| {
            let _ = tx.send(e);
        })
    });
    code.changed_at = None;
    code.built_from = Some(SystemTime::now());
    match spawned {
        Ok(_) => {
            code.job = Some(Job { delivered: false, events: Mutex::new(rx), started: now, compiled: 0, errors: 0, shown_seconds: 0 });
        }
        Err(e) => {
            let msg = format!("could not start the build: {e}");
            code.last_error = Some(msg.clone());
            error!("Game code: {msg}");
        }
    }
}

/// Follow the running build; a finished one becomes `ready` or the last error.
fn poll_job(world: &mut World) {
    let events: Vec<Event> = {
        let Some(job) = &world.resource::<GameCode>().job else { return };
        let Ok(receiver) = job.events.lock() else { return };
        let mut events = Vec::new();
        loop {
            match receiver.try_recv() {
                Ok(event) => events.push(event),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                // The build's thread ended without its last word.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if !events.iter().any(|e| matches!(e, Event::Finished(_))) {
                        events.push(Event::Finished(Err(Failure::Other("the build stopped without an answer".into()))));
                    }
                    break;
                }
            }
        }
        events
    };
    let crate_dir = world.resource::<GameCode>().manifest.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut finished = None;
    for event in events {
        match event {
            Event::Status(text) => set_status(world, text),
            Event::Compiled => {
                if let Some(job) = &mut world.resource_mut::<GameCode>().job {
                    job.compiled += 1;
                }
            }
            Event::Diagnostic { error: true, rendered } => {
                if let Some(job) = &mut world.resource_mut::<GameCode>().job {
                    job.errors += 1;
                }
                error!(target: "rustc", "{}", crate::game_build::absolute_paths(&crate_dir, &rendered));
            }
            Event::Diagnostic { error: false, rendered } => {
                warn!(target: "rustc", "{}", crate::game_build::absolute_paths(&crate_dir, &rendered));
            }
            Event::Library(built) => library_built(world, *built),
            Event::UpToDate => {
                crate::code_errors::forget_rust_errors(world);
                let mut code = world.resource_mut::<GameCode>();
                if let Some(job) = &mut code.job {
                    job.delivered = true;
                }
                code.last_error = None;
                set_status(world, "Game code is up to date");
            }
            Event::Finished(result) => finished = Some(result),
        }
    }
    let Some(result) = finished else {
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        let mut code = world.resource_mut::<GameCode>();
        let Some(job) = &mut code.job else { return };
        let seconds = (now - job.started) as u64;
        if seconds != job.shown_seconds && seconds > 0 && !job.delivered {
            job.shown_seconds = seconds;
            // Not through `set_status`: no Console line per second.
            world.resource_mut::<EditorState>().status = Some((format!("Compiling game code… {seconds} s"), now));
        }
        return;
    };
    let delivered = world.resource_mut::<GameCode>().job.take().is_some_and(|j| j.delivered);
    let Err(failure) = result else { return };
    if matches!(failure, Failure::Stale) {
        // Whatever Auto Recompile says: the build that was asked for is of code that is gone.
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        let mut code = world.resource_mut::<GameCode>();
        code.changed_at = Some(now - QUIET_SECONDS);
        set_status(world, "Game code changed while it was being built: building again…");
        return;
    }
    let own_package = world.resource::<GameCode>().own_package;
    let msg = match &failure {
        // A project's own editor is not started through cargo by hand.
        Failure::EngineChanged { .. } if own_package => crate::game_build::ENGINE_CHANGED.to_string(),
        other => other.message(),
    };
    if delivered {
        // The library is in use already; what failed is the game's player.
        error!("The game's player binary did not build: {msg}");
        return;
    }
    let mut code = world.resource_mut::<GameCode>();
    code.last_error = Some(msg.clone());
    code.last_errors = match failure {
        Failure::Compile { errors } => errors,
        _ => 0,
    };
    if matches!(failure, Failure::EngineChanged { .. }) {
        code.needs_restart = true;
        code.auto = false;
    }
    let keeps = if world.get_resource::<generation::Loaded>().is_some_and(|l| l.current.is_some()) {
        " (the code that is loaded keeps running)"
    } else {
        ""
    };
    error!("Game code did not compile: {msg}{keeps}");
    set_status(world, format!("Game code: {msg}"));
}

/// The build's library is there: it is `ready` to be loaded.
fn library_built(world: &mut World, built: Built) {
    crate::code_errors::forget_rust_errors(world);
    let mut code = world.resource_mut::<GameCode>();
    if let Some(job) = &mut code.job {
        job.delivered = true;
    }
    code.project = Some(built.project.clone());
    code.last_error = None;
    code.waiting_noted = false;
    code.ready = Some(built);
}

/// EditorUpdate: follow the build, load a finished one while editing, and
/// start one when the sources changed.
pub fn update(world: &mut World) {
    if !world.contains_resource::<GameCode>() {
        return;
    }
    poll_job(world);
    if world.resource::<GameCode>().ready.is_some() {
        match can_swap(world) {
            Ok(()) => swap(world),
            Err(why) => {
                if !world.resource::<GameCode>().waiting_noted {
                    world.resource_mut::<GameCode>().waiting_noted = true;
                    set_status(world, format!("Game code compiled: it loads {why}"));
                }
            }
        }
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let code = world.resource::<GameCode>();
    let quiet = code.changed_at.is_some_and(|t| now - t >= QUIET_SECONDS);
    // (`changed_at` is only set with Auto Recompile on, or by a request made during a build.)
    if quiet && !code.compiling() && !code.needs_restart {
        start_build(world);
    }
    // What the toolbar's Recompile button and the status bar show.
    let state = code_state(world);
    crate::game_build::show_state(world, state);
}

/// Whether the scene can be taken apart and put together now (`Err`: when it can).
fn can_swap(world: &mut World) -> Result<(), &'static str> {
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("when Play stops");
    }
    // A drag in progress (a gizmo, a slider) finishes first.
    if world.get_resource::<ButtonInput<MouseButton>>().is_some_and(|m| m.get_pressed().next().is_some()) {
        return Err("when the mouse is released");
    }
    // Sources changed again meanwhile: the build of those is the one to load
    // (it was started knowing what is loaded now).
    let code = world.resource::<GameCode>();
    if code.changed_at.is_some() || code.job.as_ref().is_some_and(|j| !j.delivered) {
        return Err("after the build of the latest changes");
    }
    if crate::prefab_mode::leave_before(world, "loading the game's code").is_err() {
        return Err("when Prefab Mode is closed (it has unsaved changes)");
    }
    Ok(())
}

/// Replace the loaded game code with the build that is ready (module docs).
fn swap(world: &mut World) {
    let Some(built) = world.resource_mut::<GameCode>().ready.take() else { return };
    let started = Instant::now();
    let loaded = world.get_resource::<generation::Loaded>();
    let first = loaded.is_none_or(|l| l.count == 0);
    let previous = loaded.and_then(|l| l.current.as_ref()).map(|g| g.build_id.clone());
    // (A build is started knowing which ids are retired, and nothing is
    // swapped while one runs; this is the second lock on that door.)
    if loaded.is_some_and(|l| l.retired.contains(&built.build_id)) {
        warn!("Game code: the build's identity was unloaded meanwhile; building again");
        start_build(world);
        return;
    }
    // Into the process first: a library that can't be loaded leaves the
    // code that is loaded where it is.
    let entry = match generation::open(&built.library, &built.build_id) {
        Ok(entry) => entry,
        Err(e) => {
            let keeps = if previous.is_some() { " (the code that is loaded keeps running)" } else { "" };
            error!("Game code could not be loaded: {e}{keeps}");
            set_status(world, format!("Game code could not be loaded: {e}"));
            world.resource_mut::<GameCode>().last_error = Some(e);
            return;
        }
    };
    crate::anim_preview::stop(world);
    crate::history::commit(world, "edit");
    // The scene's own objects (what the game's code builds at start-up is made anew).
    let scene = crate::history::snapshot(world).and_then(|snap| editor_runtime::scene::file_text(world, &snap));
    let snapshot_done = started.elapsed();
    generation::unload(world, Some(&built.build_id));
    let unload_done = started.elapsed();
    let crates: Vec<String> = built
        .project
        .packages
        .iter()
        .map(|(name, _)| if *name == built.project.package { built.project.lib_name.clone() } else { name.replace('-', "_") })
        .collect();
    let result = generation::load(world, entry, &built.build_id, crates, built.library_time);
    let load_done = started.elapsed();
    match scene {
        Ok(text) => {
            if let Err(e) = editor_runtime::scene::restore_file_snapshot(world, &text) {
                error!("Game code: the scene's objects could not be given their components back: {e}");
            }
        }
        Err(e) => error!("Game code: the scene could not be written down before the reload: {e}"),
    }
    // The same scene: no undo step, and a saved scene stays saved.
    crate::history::forget_cache(world);
    crate::history::rebase(world);
    crate::ui::adopt_create_items(world);
    let swap_seconds = started.elapsed().as_secs_f32();
    debug!(
        "swap: scene text {:.0} ms, unload {:.0} ms, load {:.0} ms, scene back {:.0} ms",
        snapshot_done.as_secs_f64() * 1e3,
        (unload_done - snapshot_done).as_secs_f64() * 1e3,
        (load_done - unload_done).as_secs_f64() * 1e3,
        (started.elapsed() - load_done).as_secs_f64() * 1e3
    );
    match result {
        Ok(counts) => {
            let generation = world.resource::<generation::Loaded>().count;
            let what = if first { "loaded" } else { "reloaded" };
            let build = if built.compiled > 0 { format!("built in {:.1} s, ", built.seconds) } else { String::new() };
            set_status(
                world,
                format!(
                    "Game code {what} ({build}swapped in {:.0} ms): {} systems, {} resources, {} objects built at start-up",
                    swap_seconds * 1000.0,
                    counts.systems,
                    counts.resources,
                    counts.objects
                ),
            );
            let mut code = world.resource_mut::<GameCode>();
            code.last_error = None;
            code.last_reload = Some(Reload { generation, build_seconds: built.seconds, swap_seconds, counts });
            code.linked.extend(built.crates.iter().cloned());
            let hot_dir = code.hot_dir();
            build::remove_superseded_copies(&hot_dir, &built.library);
        }
        Err(e) => {
            error!("Game code could not be loaded: {e}");
            set_status(world, format!("Game code could not be loaded: {e}"));
            world.resource_mut::<GameCode>().last_error = Some(e);
            // In place of a library with the same identity: its plugins may
            // do something Bevy takes only once per type. Under new types
            // they are built for the first time again.
            if previous.as_deref() == Some(built.build_id.as_str()) {
                warn!("Game code: building again under new types (a full build)");
                world.resource_mut::<GameCode>().fresh = true;
                start_build(world);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_a_running_build_already_has() {
        let file = std::env::temp_dir().join(format!("bevy_editor_written_after_{}.rs", std::process::id()));
        std::fs::write(&file, "fn a() {}").unwrap();
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        let second = std::time::Duration::from_secs(1);
        // No build yet, and a build that started before the save.
        assert!(written_after(&file, None));
        assert!(written_after(&file, Some(written - second)));
        // A build that started after the save has it (where the file system keeps fractions of a second).
        let keeps_fractions = written.duration_since(SystemTime::UNIX_EPOCH).unwrap().subsec_nanos() != 0;
        assert_eq!(written_after(&file, Some(written + second)), !keeps_fractions);
        // A file that is gone is a change.
        std::fs::remove_file(&file).unwrap();
        assert!(written_after(&file, Some(written + second)));
    }

    #[test]
    fn source_files() {
        assert!(is_source(Path::new("/g/crates/x/src/lib.rs")));
        assert!(is_source(Path::new("/g/crates/x/Cargo.toml")));
        assert!(is_source(Path::new("/g/Cargo.lock")));
        assert!(!is_source(Path::new("/g/assets/scripts/a.rhai")));
        assert!(!is_source(Path::new("/g/project.ron")));
        assert!(!is_source(Path::new("/g/assets/data.toml")));
    }
}
