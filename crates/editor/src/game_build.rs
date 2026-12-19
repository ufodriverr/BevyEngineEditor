//! Rebuild a project's Rust game code from the editor.
//!
//! **Recompile Game Code** (Ctrl+R, `editor.recompile`), like Unity's script
//! reload: `cargo build --workspace --bin <the game's editor binary>` runs in
//! the background (building through the whole workspace keeps Bevy's feature
//! set, so only the changed crates compile). The status bar shows the
//! progress, the Console the compiler's errors. When it succeeds the editor
//! keeps the scene's unsaved changes and its session, starts the new binary
//! with the same arguments and quits; the new one opens where you were
//! (window, camera, scene, the unsaved changes as one undo step) and serves
//! the remote API on the same port. A Rust game can't be swapped inside a
//! running process, so the reload is a restart, which takes a few seconds.
//!
//! On Windows a running program can't be overwritten, but it can be renamed:
//! the running editor steps aside as `<name>.old.exe` while cargo builds
//! (moved back if the build fails, removed by the next start).
//!
//! **Build Game** for a project with Rust code packages the game's own player
//! binary ([`GameCrate::player_bin`]), built the same way but blocking, like
//! Unity's build ([`build_player`]).
//!
//! An editor with hot reload (`hot_reload`) is linked against Bevy as a
//! shared library, and so is every player its workspace build makes. The
//! game that ships must not need those libraries: Build Game there builds
//! the player on its own ([`standalone_player`], `cargo build -p <package>
//! --bin <player>`, which resolves the player's features alone: a statically
//! linked Bevy without the editor's extras), in a target folder of its own
//! (`<target>/standalone`): the two builds write a game's library under the
//! same file names, and a long player build must not hold cargo's lock
//! while the editor wants to reload code. That is a build of Bevy of its own
//! the first time (minutes), so it runs in the background when it takes
//! long and Build Game finishes when it is done.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::game_code::GameCrate;
use serde_json::{Value, json};

use crate::state::{EditorState, set_status};

/// Set for the editor that a recompile started (it waits for the old one's port).
pub const RESTARTED_ENV: &str = "BEVY_EDITOR_RESTARTED";
/// Set for the editor that File > Open Project starts in place of this one.
pub const SWITCHED_ENV: &str = "BEVY_EDITOR_SWITCHED_PROJECT";

/// One message from cargo.
enum Event {
    /// A crate was compiled (not just found up to date).
    Compiled,
    /// A compiler error or warning, as rustc renders it.
    Diagnostic { error: bool, rendered: String },
    /// The binary that was built.
    Executable(PathBuf),
    Finished { success: bool, stderr: String },
}

/// The background recompile.
#[derive(Resource, Default)]
pub struct Recompile {
    pub building: bool,
    /// Why the last recompile failed.
    pub last_error: Option<String>,
    events: Option<Mutex<Receiver<Event>>>,
    started: f64,
    compiled: usize,
    errors: usize,
    exe: Option<PathBuf>,
    /// The running editor moved aside: (its path, where it is now).
    moved: Option<(PathBuf, PathBuf)>,
    shown_seconds: u64,
}

/// `editor.info` game_code: null without game code.
pub fn info(world: &World) -> Value {
    if world.contains_resource::<crate::hot_reload::GameCode>() {
        return crate::hot_reload::info(world);
    }
    let Some(game) = world.get_resource::<GameCrate>() else { return Value::Null };
    let job = world.resource::<Recompile>();
    json!({
        // The game is linked into this editor: Recompile restarts it.
        "mode": "restart",
        "editor_bin": game.editor_bin,
        "player_bin": game.player_bin,
        "release": game.release,
        "crate_dir": game.manifest_dir.display().to_string(),
        "compiling": job.building,
        "last_error": job.last_error,
    })
}

/// Recompile Game Code (Ctrl+R, `editor.recompile`): the project's code is
/// built and loaded again in the running editor (`hot_reload`), or, in an
/// editor that links the game in, built into a new editor that takes over.
pub fn recompile(world: &mut World, clean: bool) -> Result<(), String> {
    if world.contains_resource::<crate::hot_reload::GameCode>() {
        return crate::hot_reload::request(world, clean);
    }
    start_recompile(world)
}

/// Start Recompile Game Code for a game linked into this editor.
pub fn start_recompile(world: &mut World) -> Result<(), String> {
    let game = world.get_resource::<GameCrate>().cloned().ok_or(if crate::hot_reload::ENABLED {
        "this project has no game code to compile (File > New Game Project makes a project with Rust code; docs/GAME_CODE.md)"
    } else {
        "this editor has no game code: open the project with its own editor binary (see docs/GAME_CODE.md)"
    })?;
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode first".into());
    }
    if world.resource::<Recompile>().building {
        return Err("already compiling".into());
    }
    let moved = move_running_exe_aside(&game.editor_bin);
    let (tx, rx) = channel();
    let bin = game.editor_bin.clone();
    let spawned = std::thread::Builder::new().name("recompile".into()).spawn(move || {
        run_cargo(&game, &bin, |e| {
            let _ = tx.send(e);
        })
    });
    if let Err(e) = spawned {
        put_back(&moved);
        return Err(format!("could not start the build: {e}"));
    }
    let started = world.resource::<Time<Real>>().elapsed_secs_f64();
    *world.resource_mut::<Recompile>() =
        Recompile { building: true, events: Some(Mutex::new(rx)), started, moved, ..default() };
    info!("Recompiling the game code (cargo build --workspace --bin {})", world.resource::<GameCrate>().editor_bin);
    set_status(world, "Compiling game code…");
    Ok(())
}

/// Update: follow the recompile; restart into the new binary when it's built.
pub fn poll_recompile(world: &mut World) {
    let events: Vec<Event> = {
        let job = world.resource::<Recompile>();
        match &job.events {
            Some(rx) => rx.lock().map(|r| r.try_iter().collect()).unwrap_or_default(),
            None => return,
        }
    };
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let crate_dir = world.get_resource::<GameCrate>().map(|g| g.manifest_dir.clone()).unwrap_or_default();
    let mut finished = None;
    {
        let mut job = world.resource_mut::<Recompile>();
        for e in events {
            match e {
                Event::Compiled => job.compiled += 1,
                Event::Diagnostic { error: true, rendered } => {
                    job.errors += 1;
                    error!(target: "rustc", "{}", absolute_paths(&crate_dir, &rendered));
                }
                Event::Diagnostic { error: false, rendered } => warn!(target: "rustc", "{}", absolute_paths(&crate_dir, &rendered)),
                Event::Executable(p) => job.exe = Some(p),
                Event::Finished { success, stderr } => finished = Some((success, stderr)),
            }
        }
    }
    let Some((success, stderr)) = finished else {
        let (seconds, compiled) = {
            let job = world.resource::<Recompile>();
            ((now - job.started) as u64, job.compiled)
        };
        if world.resource::<Recompile>().shown_seconds != seconds {
            world.resource_mut::<Recompile>().shown_seconds = seconds;
            set_status(world, format!("Compiling game code… {seconds} s ({compiled} crates)"));
        }
        return;
    };
    let (exe, moved, errors) = {
        let mut job = world.resource_mut::<Recompile>();
        job.events = None;
        job.building = false;
        (job.exe.take(), job.moved.take(), job.errors)
    };
    match exe.filter(|e| success && e.is_file()) {
        Some(exe) => {
            world.resource_mut::<Recompile>().last_error = None;
            restart(world, &exe);
        }
        None => {
            put_back(&moved);
            let msg = failure_message(errors, &stderr);
            error!("Recompile failed: {msg}");
            set_status(world, format!("Recompile failed: {msg}"));
            world.resource_mut::<Recompile>().last_error = Some(msg);
        }
    }
}

/// Build the game's own player binary (blocking); returns its path.
pub fn build_player(game: &GameCrate, bin: &str) -> Result<PathBuf, String> {
    let (mut exe, mut errors, mut result) = (None, 0, None);
    run_cargo(game, bin, |e| match e {
        Event::Executable(p) => exe = Some(p),
        Event::Diagnostic { error: true, rendered } => {
            errors += 1;
            error!(target: "rustc", "{}", absolute_paths(&game.manifest_dir, &rendered));
        }
        Event::Finished { success, stderr } => result = Some((success, stderr)),
        _ => {}
    });
    match (result, exe) {
        (Some((true, _)), Some(p)) if p.is_file() => Ok(p),
        (Some((_, stderr)), _) => Err(format!("building {bin} failed: {}", failure_message(errors, &stderr))),
        _ => Err(format!("building {bin}: cargo stopped without an answer")),
    }
}

/// The player a project ships, for an editor with hot reload: the package
/// and binary to build on their own.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerSpec {
    /// Where cargo runs.
    pub manifest_dir: PathBuf,
    pub package: String,
    pub bin: String,
    pub release: bool,
}

/// The standalone player's build, and what waits for it.
#[derive(Resource, Default)]
pub struct PlayerBuild {
    job: Option<(PlayerSpec, Mutex<Receiver<Result<PathBuf, String>>>)>,
    /// Finished, not yet packaged.
    done: Option<(PlayerSpec, Result<PathBuf, String>)>,
    /// Build Game goes on with this (output folder, run the game after) when the player is built.
    then: Option<(PathBuf, bool)>,
    /// How the last Build Game that had to wait ended.
    pub last: Option<Result<String, String>>,
}

impl PlayerBuild {
    pub fn building(&self) -> bool {
        self.job.is_some()
    }
}

pub enum PlayerState {
    Ready(PathBuf),
    /// Still compiling after the wait.
    Building,
    Failed(String),
}

/// What this editor's Build Game must build on its own (`None`: an editor
/// without hot reload, whose players are self-contained already).
pub fn standalone_spec(world: &World) -> Result<Option<PlayerSpec>, String> {
    if !crate::hot_reload::ENABLED {
        return Ok(None);
    }
    let release = !cfg!(debug_assertions);
    if let Some(code) = world.get_resource::<crate::hot_reload::GameCode>() {
        let project = code.project.as_ref().ok_or_else(|| match &code.last_error {
            Some(e) => format!("the game's code does not build ({e}): fix that first"),
            None => "the game's code is still compiling: build the game when it is loaded".to_string(),
        })?;
        let bin = project.player_bin.clone().ok_or_else(|| {
            format!("{} has no player binary (a [[bin]] that calls player::run, see docs/GAME_CODE.md)", project.package)
        })?;
        return Ok(Some(PlayerSpec { manifest_dir: project.manifest_dir.clone(), package: project.package.clone(), bin, release }));
    }
    // A project without Rust code ships the stock player, from the engine's own workspace.
    let engine = Path::new(env!("CARGO_MANIFEST_DIR"));
    if !engine.join("Cargo.toml").is_file() {
        return Err("this editor's players need its shared libraries, and the engine's source folder it was built from is gone: \
                    build the game with an editor built without hot reload (docs/GAME_CODE.md)"
            .into());
    }
    Ok(Some(PlayerSpec { manifest_dir: engine.to_path_buf(), package: "player".into(), bin: "bevy-player".into(), release }))
}

/// The self-contained player for `spec`: built now if need be, waiting up
/// to `wait` for cargo (an up-to-date player takes it a second or two).
pub fn standalone_player(world: &mut World, spec: &PlayerSpec, wait: std::time::Duration) -> PlayerState {
    world.init_resource::<PlayerBuild>();
    if let Some((done_spec, result)) = world.resource_mut::<PlayerBuild>().done.take()
        && done_spec == *spec
    {
        return match result {
            Ok(exe) if exe.is_file() => PlayerState::Ready(exe),
            Ok(exe) => PlayerState::Failed(format!("{} is gone", exe.display())),
            Err(e) => PlayerState::Failed(e),
        };
    }
    if world.resource::<PlayerBuild>().job.as_ref().is_some_and(|(running, _)| running != spec) {
        return PlayerState::Failed("another player is being built: try again when it is done".into());
    }
    if world.resource::<PlayerBuild>().job.is_none() {
        let (tx, rx) = channel();
        let job_spec = spec.clone();
        let spawned = std::thread::Builder::new().name("player-build".into()).spawn(move || {
            let _ = tx.send(build_standalone(&job_spec));
        });
        if let Err(e) = spawned {
            return PlayerState::Failed(format!("could not start the build: {e}"));
        }
        world.resource_mut::<PlayerBuild>().job = Some((spec.clone(), Mutex::new(rx)));
    }
    let deadline = std::time::Instant::now() + wait;
    loop {
        if let Some(result) = take_finished(world) {
            return match result {
                Ok(exe) => PlayerState::Ready(exe),
                Err(e) => PlayerState::Failed(e),
            };
        }
        if std::time::Instant::now() >= deadline {
            return PlayerState::Building;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The running build's result, once it has one.
fn take_finished(world: &mut World) -> Option<Result<PathBuf, String>> {
    let mut build = world.resource_mut::<PlayerBuild>();
    let (_, rx) = build.job.as_ref()?;
    let received = rx.lock().ok().map(|rx| rx.try_recv());
    match received {
        Some(Ok(result)) => {
            build.job = None;
            Some(result)
        }
        Some(Err(std::sync::mpsc::TryRecvError::Empty)) => None,
        _ => {
            build.job = None;
            Some(Err("the player's build stopped without an answer".into()))
        }
    }
}

/// Where the standalone players are built: `standalone` in the workspace's
/// target folder (asked from cargo, which knows the workspace's settings).
fn standalone_target(spec: &PlayerSpec) -> Result<PathBuf, String> {
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(&spec.manifest_dir).args(["metadata", "--no-deps", "--format-version", "1"]).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("could not run cargo: {e}"))?;
    let target = serde_json::from_slice::<Value>(&out.stdout).ok().and_then(|v| v["target_directory"].as_str().map(PathBuf::from));
    target.map(|t| t.join("standalone")).ok_or_else(|| format!("cargo metadata failed: {}", failure_message(0, &String::from_utf8_lossy(&out.stderr))))
}

/// `cargo build -p <package> --bin <bin>` (blocking, on a worker thread):
/// the player with only its own features, in its own target folder.
fn build_standalone(spec: &PlayerSpec) -> Result<PathBuf, String> {
    let target = standalone_target(spec)?;
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(&spec.manifest_dir)
        .args(["build", "-p", &spec.package, "--bin", &spec.bin, "--message-format", "json"])
        // Both: a workspace may send intermediate files elsewhere (`build-dir`).
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_BUILD_BUILD_DIR", &target)
        .env("CARGO_TERM_COLOR", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if spec.release {
        cmd.arg("--release");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window for cargo.
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| format!("could not run cargo: {e}"))?;
    let stderr = child.stderr.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = s.read_to_string(&mut text);
            text
        })
    });
    let (mut exe, mut errors) = (None, 0);
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            match v["reason"].as_str() {
                Some("compiler-artifact") if v["target"]["name"].as_str() == Some(spec.bin.as_str()) => {
                    if let Some(path) = v["executable"].as_str() {
                        exe = Some(PathBuf::from(path));
                    }
                }
                Some("compiler-message") if v["message"]["level"].as_str() == Some("error") => {
                    let text = v["message"]["message"].as_str().unwrap_or_default();
                    if !text.starts_with("aborting due to") {
                        errors += 1;
                        let rendered = v["message"]["rendered"].as_str().unwrap_or_default().trim_end();
                        error!(target: "rustc", "{}", absolute_paths(&spec.manifest_dir, rendered));
                    }
                }
                _ => {}
            }
        }
    }
    let success = child.wait().is_ok_and(|s| s.success());
    let stderr = stderr.and_then(|h| h.join().ok()).unwrap_or_default();
    match exe {
        Some(exe) if success && exe.is_file() => Ok(exe),
        _ => Err(format!("building {} failed: {}", spec.bin, failure_message(errors, &stderr))),
    }
}

/// Build Game could not wait for the player: go on with it when it is built.
pub fn continue_when_built(world: &mut World, out_dir: &Path) {
    world.init_resource::<PlayerBuild>();
    let mut build = world.resource_mut::<PlayerBuild>();
    let run = build.then.as_ref().is_some_and(|(_, run)| *run);
    build.then = Some((out_dir.to_path_buf(), run));
    build.last = None;
}

/// Run the game when the Build Game that is waiting for its player is done.
pub fn run_when_built(world: &mut World) {
    if let Some(mut build) = world.get_resource_mut::<PlayerBuild>()
        && let Some((_, run)) = &mut build.then
    {
        *run = true;
    }
}

/// `editor.info` build: the standalone player's build and how the Build Game waiting for it ended.
pub fn player_build_info(world: &World) -> Value {
    let Some(build) = world.get_resource::<PlayerBuild>() else { return Value::Null };
    json!({
        "player_building": build.building(),
        "waiting": build.then.as_ref().map(|(dir, run)| json!({ "dir": dir.display().to_string(), "run": run })),
        "last_result": build.last.as_ref().and_then(|r| r.as_ref().ok()),
        "last_error": build.last.as_ref().and_then(|r| r.as_ref().err()),
    })
}

/// EditorUpdate: when the standalone player is built, the Build Game that
/// was waiting for it goes on.
pub fn poll_player_build(world: &mut World) {
    if world.get_resource::<PlayerBuild>().is_none_or(|b| b.job.is_none() || b.then.is_none()) {
        return;
    }
    let Some(result) = take_finished(world) else {
        let seconds = world.resource::<Time<Real>>().elapsed_secs_f64();
        if seconds.fract() < 0.02 {
            // Not through `set_status`: no Console line per second.
            let now = seconds;
            world.resource_mut::<EditorState>().status = Some(("Building the game's player (the first time takes several minutes)…".into(), now));
        }
        return;
    };
    let mut build = world.resource_mut::<PlayerBuild>();
    let Some((out_dir, run)) = build.then.take() else { return };
    let outcome = match result {
        Err(e) => Err(e),
        Ok(exe) => {
            // The spec is the one Build Game will ask for again.
            let spec = standalone_spec(world).ok().flatten();
            match spec {
                Some(spec) => {
                    world.resource_mut::<PlayerBuild>().done = Some((spec, Ok(exe)));
                    crate::project_ops::build_game(world, &out_dir).and_then(|built| {
                        let summary = format!("Built {} ({})", crate::project_ops::shown_in_project(world, &built.exe), built.plan.summary());
                        if run {
                            std::process::Command::new(&built.exe)
                                .current_dir(&out_dir)
                                .spawn()
                                .map_err(|e| format!("built {}, but could not start it: {e}", built.exe.display()))?;
                        }
                        Ok(summary)
                    })
                }
                None => Err("the project changed while its player was being built".into()),
            }
        }
    };
    match &outcome {
        Ok(summary) => set_status(world, summary.clone()),
        Err(e) => {
            error!("Build Game: {e}");
            set_status(world, format!("Build Game failed: {e}"));
        }
    }
    world.resource_mut::<PlayerBuild>().last = Some(outcome);
}

/// PostStartup (after the session): the restart after a recompile reopens
/// the scene's unsaved changes; every start removes a moved-aside old binary.
pub fn restore_after_recompile(world: &mut World) {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_exe_path(&exe);
        if old.is_file() {
            let _ = std::fs::remove_file(&old);
        }
    }
    if std::env::var_os(RESTARTED_ENV).is_none() {
        return;
    }
    set_status(world, "Recompiled: the game code is up to date");
    let Some(file) = recovery_file(world) else { return };
    let Ok(body) = std::fs::read_to_string(&file) else { return };
    let _ = std::fs::remove_file(&file);
    let Ok(v) = serde_json::from_str::<Value>(&body) else { return };
    let scene = v["scene"].as_str().map(str::to_string);
    if scene != world.resource::<EditorState>().scene_asset_path() {
        warn!("the unsaved changes from before recompiling belong to another scene ({scene:?}); not applied");
        return;
    }
    let Some(text) = v["text"].as_str() else { return };
    match editor_runtime::scene::load_scene_from_str(world, text) {
        Ok(_) => crate::history::commit(world, "Unsaved changes from before recompiling"),
        Err(e) => warn!("could not reopen the unsaved changes from before recompiling: {e}"),
    }
}

fn restart(world: &mut World, exe: &Path) {
    if let Err(e) = keep_unsaved_scene(world) {
        warn!("could not keep the scene's unsaved changes: {e}");
    }
    crate::session::save_now(world);
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut cmd = Command::new(exe);
    cmd.args(&args).env(RESTARTED_ENV, "1");
    if let Ok(dir) = std::env::current_dir() {
        cmd.current_dir(dir);
    }
    match cmd.spawn() {
        Ok(child) => {
            info!("Recompiled: restarting as {} (pid {})", exe.display(), child.id());
            set_status(world, "Recompiled: restarting…");
            crate::playmode::exit_editor(world, AppExit::Success);
        }
        Err(e) => {
            error!("Recompiled, but could not start {}: {e}", exe.display());
            set_status(world, format!("Recompiled, but could not start {}: {e}", exe.display()));
        }
    }
}

/// The scene's unsaved changes (without what the game's code builds), for
/// the restarted editor.
fn keep_unsaved_scene(world: &mut World) -> Result<(), String> {
    let Some(file) = recovery_file(world) else { return Ok(()) };
    if !world.resource::<crate::history::History>().is_dirty() {
        let _ = std::fs::remove_file(&file);
        return Ok(());
    }
    let snap = crate::history::snapshot(world)?;
    let text = editor_runtime::scene::file_text(world, &snap)?;
    let body = json!({ "scene": world.resource::<EditorState>().scene_asset_path(), "text": text });
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, body.to_string()).map_err(|e| format!("{}: {e}", file.display()))
}

fn recovery_file(world: &World) -> Option<PathBuf> {
    world.resource::<EditorState>().mode.project_dir().map(|d| d.join(".editor").join("recompile_scene.json"))
}

fn cargo_program() -> PathBuf {
    std::env::var_os("CARGO").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("cargo"))
}

/// Run cargo for `bin` and report what it does (blocking).
fn run_cargo(game: &GameCrate, bin: &str, mut on: impl FnMut(Event)) {
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(&game.manifest_dir)
        .args(["build", "--workspace", "--bin", bin, "--message-format", "json"])
        .env("CARGO_TERM_COLOR", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if game.release {
        cmd.arg("--release");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window for cargo.
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            on(Event::Finished { success: false, stderr: format!("could not run cargo: {e}") });
            return;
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
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            match v["reason"].as_str() {
                Some("compiler-artifact") => {
                    if v["target"]["name"].as_str() == Some(bin)
                        && let Some(exe) = v["executable"].as_str()
                    {
                        on(Event::Executable(PathBuf::from(exe)));
                    }
                    if v["fresh"] == false {
                        on(Event::Compiled);
                    }
                }
                Some("compiler-message") => {
                    let level = v["message"]["level"].as_str().unwrap_or_default();
                    if level == "error" || level == "warning" {
                        let rendered = v["message"]["rendered"].as_str().unwrap_or_default().trim_end().to_string();
                        on(Event::Diagnostic { error: level == "error", rendered });
                    }
                }
                _ => {}
            }
        }
    }
    let success = child.wait().is_ok_and(|s| s.success());
    let stderr = stderr.and_then(|h| h.join().ok()).unwrap_or_default();
    on(Event::Finished { success, stderr });
}

/// rustc names files relative to the workspace root; the Console and the
/// Code tab (`code_errors::parse_rust`) get them absolute.
pub(crate) fn absolute_paths(crate_dir: &Path, rendered: &str) -> String {
    let fix = |line: &str| -> Option<String> {
        let at = line.find("--> ")?;
        let mut parts = line[at + 4..].rsplitn(3, ':');
        let (column, row, file) = (parts.next()?, parts.next()?, parts.next()?);
        let rel = Path::new(file.trim());
        if rel.is_absolute() {
            return None;
        }
        let abs = crate_dir.ancestors().map(|a| a.join(rel)).find(|p| p.is_file())?;
        Some(format!("{}--> {}:{row}:{column}", &line[..at], editor_runtime::project::absolute(&abs).display()))
    };
    rendered.lines().map(|l| fix(l).unwrap_or_else(|| l.to_string())).collect::<Vec<_>>().join("\n")
}

fn failure_message(errors: usize, stderr: &str) -> String {
    if errors > 0 {
        return format!("{errors} compile error{} (see the Console)", if errors == 1 { "" } else { "s" });
    }
    // Cargo's own error (a locked file, a missing tool…): its last lines.
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(4)..].join(" / ");
    if tail.is_empty() { "cargo failed".into() } else { tail }
}

fn old_exe_path(exe: &Path) -> PathBuf {
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("editor");
    match exe.extension().and_then(|e| e.to_str()) {
        Some(ext) => exe.with_file_name(format!("{stem}.old.{ext}")),
        None => exe.with_file_name(format!("{stem}.old")),
    }
}

/// Windows: when this program is the binary cargo is about to write
/// (`target/<profile>/<bin>.exe`), rename it so cargo can.
fn move_running_exe_aside(bin: &str) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(windows) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let profile = exe.parent()?.file_name()?.to_str()?;
    if exe.file_stem()?.to_str()? != bin || !(profile == "debug" || profile == "release") {
        return None;
    }
    let old = old_exe_path(&exe);
    if old.is_file() {
        let _ = std::fs::remove_file(&old);
    }
    std::fs::rename(&exe, &old).ok()?;
    Some((exe, old))
}

/// A failed build: the running binary goes back to its name.
fn put_back(moved: &Option<(PathBuf, PathBuf)>) {
    if let Some((exe, old)) = moved
        && !exe.exists()
    {
        let _ = std::fs::rename(old, exe);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_binary_name() {
        assert_eq!(old_exe_path(Path::new("t/debug/x-editor.exe")), PathBuf::from("t/debug/x-editor.old.exe"));
        assert_eq!(old_exe_path(Path::new("t/debug/x-editor")), PathBuf::from("t/debug/x-editor.old"));
    }

    #[test]
    fn rustc_paths_become_absolute() {
        let root = std::env::temp_dir().join("bevy_editor_rustc_paths");
        let src = root.join("crates").join("g").join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("lib.rs"), "").unwrap();
        let rendered = format!("error: x\n  --> crates{0}g{0}src{0}lib.rs:3:5\n   |", std::path::MAIN_SEPARATOR);
        let out = absolute_paths(&root.join("crates").join("g"), &rendered);
        let want = format!("  --> {}:3:5", editor_runtime::project::absolute(&src.join("lib.rs")).display());
        assert_eq!(out.lines().nth(1), Some(want.as_str()), "{out}");
        assert_eq!(absolute_paths(&root, "error: y\n  --> nowhere.rs:1:1"), "error: y\n  --> nowhere.rs:1:1");
    }

    #[test]
    fn failure_messages() {
        assert_eq!(failure_message(2, "x"), "2 compile errors (see the Console)");
        assert_eq!(failure_message(0, "a\n\nb\nerror: c\n"), "a / b / error: c");
        assert_eq!(failure_message(0, ""), "cargo failed");
    }
}
