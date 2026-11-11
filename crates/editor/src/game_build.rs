//! Build a project's Rust game code from the editor, and reload it.
//!
//! Like Unity's script compilation: a change to the project's code (a file
//! under `src/`, its `Cargo.toml`) starts cargo in the background, the status
//! bar counts the seconds, compile errors go to the Console with file and
//! line. When the build succeeds the editor keeps the scene's unsaved changes
//! and its session, starts the new binary with the same arguments and quits;
//! the new one opens where you were (window, camera, scene, the unsaved
//! changes as one undo step) and serves the remote API on the same port.
//!
//! The reload is a restart because a Bevy plugin can't be taken out of a
//! running app: its systems sit in the schedules and its component types in
//! the world, and their code would be gone. Unity reloads its script domain
//! for the same reason; here the whole (quick to start) editor does.
//!
//! Where the code stands is one [`CodeState`], changed only by this module:
//!
//! ```text
//! NoCode ── Create > Rust Script ──> Changed
//! (the editor opens, with the project's code built in) ──> Checking
//! Checking ── nothing new ──> UpToDate        ── a new binary, a failure: as Compiling
//! Changed ── Recompile (the toolbar's button, Ctrl+R), or editing with Auto Recompile on ──> Compiling
//! Compiling ── nothing new ──> UpToDate      ── new binary ──> Compiled
//! Compiling ── cargo failed ──> Failed       ── a file changed meanwhile ──> Compiling
//! Compiled ── editing, and the editor window has the focus (or runs in the background) ──> (restart)
//! UpToDate / Failed / Compiled ── a code file changed ──> Changed
//! ```
//!
//! Compiling is asked for (the owner, 2026-11-11: "i will add new script,
//! open it, go back to add new script and BOOM failed to compile"): a
//! changed script only makes the state `Changed`, which lights the toolbar's
//! Recompile button. Auto Recompile (Preferences, off by default) compiles
//! on every change instead. Two builds are never waited for: the first one
//! of a project (without it its components are Missing) and the check when
//! the editor opens.
//!
//! The restart waits for the editor's window to have the focus, like Unity
//! reloads scripts when you come back to it: someone typing in VS Code keeps
//! the keyboard while the code compiles, and the new editor is there when
//! they switch over.
//!
//! Two kinds of game code ([`GameCrateKind`]): a project that is its own
//! cargo package (`project_code`; built automatically, also by the stock
//! editor, which then restarts into the project's own editor binary), and a
//! game inside the engine's workspace (`games/*`; Ctrl+R only).
//!
//! On Windows a running program can't be overwritten, but it can be renamed:
//! the running editor steps aside as `<name>.old.exe` while cargo builds
//! (moved back if the build fails, removed by the next start).
//!
//! **Build Game** for a project with Rust code packages the game's own player
//! binary ([`GameCrate::player_bin`]), built the same way but blocking, like
//! Unity's build ([`build_player`]).

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::game_code::{GameCrate, GameCrateKind};
use editor_runtime::project_code::{self, BuiltEditor, EngineDir};
use serde_json::{Value, json};

use crate::state::{EditorState, set_status};

/// Set for the editor that a recompile started (it waits for the old one's port).
pub const RESTARTED_ENV: &str = "BEVY_EDITOR_RESTARTED";
/// The stock editor with this flag opens a project without its code (its
/// components show as Missing) instead of starting the project's own editor.
pub const NO_GAME_CODE_FLAG: &str = "--no-game-code";

/// Where the project's game code stands.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum CodeState {
    /// The project has no Rust code (or the editor is attached to a game).
    #[default]
    NoCode,
    /// This editor runs the code that is on disk.
    UpToDate,
    /// The code on disk is newer than what this editor runs and no build is
    /// running: waiting for Recompile (or, with Auto Recompile, for Play to stop).
    Changed,
    /// cargo is building.
    Compiling,
    /// cargo compares the code with this editor's binary as the editor opens
    /// (a second when nothing changed while it was closed). The same build
    /// as `Compiling`, but Play is not held back for it.
    Checking,
    /// A new binary is built; the editor restarts into it when its window
    /// has the focus (and Play has stopped).
    Compiled,
    /// The last build failed; this editor still runs the code from before.
    /// `errors` counts rustc's errors (0 when cargo itself failed).
    Failed { message: String, errors: usize },
}

impl CodeState {
    pub fn name(&self) -> &'static str {
        match self {
            CodeState::NoCode => "no_code",
            CodeState::UpToDate => "up_to_date",
            CodeState::Changed => "changed",
            CodeState::Compiling => "compiling",
            CodeState::Checking => "checking",
            CodeState::Compiled => "compiled",
            CodeState::Failed { .. } => "failed",
        }
    }
}

/// One message from cargo.
enum Event {
    /// A crate was compiled (not just found up to date).
    Compiled,
    /// A compiler error or warning, as rustc renders it.
    Diagnostic { error: bool, rendered: String },
    /// The binary that was asked for; `fresh` when cargo had nothing to do for it.
    Executable { path: PathBuf, fresh: bool },
    /// A folder with a dynamic library the binary loads.
    LibraryDir(PathBuf),
    Finished { success: bool, stderr: String },
}

/// The running build (exists exactly while the state is `Compiling` or `Checking`).
struct Job {
    target: GameCrate,
    events: Mutex<Receiver<Event>>,
    started: f64,
    compiled: usize,
    errors: usize,
    exe: Option<(PathBuf, bool)>,
    library_dirs: Vec<PathBuf>,
    /// A project's own package: the engine's source stamp when the build
    /// started (`EngineDir::source_stamp`), for the build's record.
    engine_stamp: Option<u64>,
    /// The running editor moved aside: (its path, where it is now).
    moved: MovedAside,
    shown_seconds: u64,
}

/// The binary to restart into (exists exactly while the state is `Compiled`).
struct NewBinary {
    exe: PathBuf,
    /// A project's own editor: where its dynamic libraries are.
    built: Option<BuiltEditor>,
}

/// The project's game code in this editor.
#[derive(Resource)]
pub struct GameCode {
    state: CodeState,
    /// Build by itself when the code changes (a project's own package only).
    /// Off unless the user turns it on: Recompile is pressed when the code is ready.
    pub auto_recompile: bool,
    /// A code file changed while cargo was running: build again when it finishes.
    changed_while_compiling: bool,
    /// When the last build of this process started. That build read every
    /// code file as it was then, so only a file written later is a change
    /// ([`files_changed`]). `None`: nothing was built here yet.
    last_build_started: Option<std::time::SystemTime>,
    /// A build since this editor started made a new binary: this process
    /// runs older code than what is built, until it restarts. (A later
    /// build that finds nothing to do must not call that "up to date".)
    newer_binary_built: bool,
    /// A project's own editor: the source stamp of the engine it was built
    /// against, from its build record ([`check_on_start`]). It has that
    /// engine's libraries loaded, so it can't build against another state
    /// of the engine ([`start_build`]). `None`: the stock editor, or no record.
    runs_on_engine: Option<u64>,
    job: Option<Job>,
    new_binary: Option<NewBinary>,
}

impl Default for GameCode {
    fn default() -> Self {
        Self {
            state: CodeState::NoCode,
            auto_recompile: false,
            changed_while_compiling: false,
            last_build_started: None,
            newer_binary_built: false,
            runs_on_engine: None,
            job: None,
            new_binary: None,
        }
    }
}

impl GameCode {
    pub fn state(&self) -> &CodeState {
        &self.state
    }
}

/// What a recompile builds: the game code this editor was built with, else
/// the open project's own package (the stock editor on a project with code).
pub fn target(world: &World) -> Option<GameCrate> {
    if let Some(game) = world.get_resource::<GameCrate>() {
        return Some(game.clone());
    }
    let project = world.resource::<EditorState>().mode.project_dir()?;
    project_code::has_code(project).then(|| GameCrate::project(project.clone(), project_code::EDITOR_BIN))
}

/// `editor.info` game_code: null without game code.
pub fn info(world: &World) -> Value {
    let Some(game) = target(world) else { return Value::Null };
    let code = world.resource::<GameCode>();
    json!({
        "editor_bin": game.editor_bin,
        "player_bin": game.player_bin,
        "kind": match game.kind {
            GameCrateKind::Project => "project",
            GameCrateKind::EngineWorkspace { .. } => "engine_workspace",
        },
        "crate_dir": game.manifest_dir.display().to_string(),
        // False in the stock editor on a project with code: its components are Missing until the build is done.
        "loaded": world.contains_resource::<GameCrate>(),
        "state": code.state.name(),
        "compiling": code.state == CodeState::Compiling,
        "auto_recompile": code.auto_recompile,
        "last_error": match &code.state {
            CodeState::Failed { message, .. } => Value::String(message.clone()),
            _ => Value::Null,
        },
    })
}

/// True for a file whose change means the project's code changed: a Rust
/// file under `src/`, the manifest, a build script.
fn is_code_file(project_dir: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(project_dir) else { return false };
    let rel = rel.to_string_lossy().replace('\\', "/");
    rel == project_code::MANIFEST || rel == "build.rs" || (rel.starts_with("src/") && rel.ends_with(".rs"))
}

fn engine_dir() -> Result<EngineDir, String> {
    EngineDir::find().ok_or_else(|| {
        format!(
            "the engine's source was not found (an `engine` folder next to the editor, or set {})",
            project_code::ENGINE_DIR_ENV
        )
    })
}

/// Assets > Create > Rust Script, `editor.create_script`: a new script file
/// (`src/<name>.rs`, declared in `src/lib.rs`), from the template. A project
/// without code gets its package first (`Cargo.toml`, `src/lib.rs`, the
/// editor and player binaries). The new code compiles on Recompile (by
/// itself with Auto Recompile).
pub fn create_script(world: &mut World, name: &str) -> Result<Value, String> {
    let project = world.resource::<EditorState>().mode.project_dir().cloned().ok_or("no project open")?;
    if let Some(game) = world.get_resource::<GameCrate>()
        && game.kind != GameCrateKind::Project
    {
        return Err(format!(
            "this game's code is a crate of the engine's workspace ({}): add the file there by hand",
            game.manifest_dir.display()
        ));
    }
    let module = project_code::module_name_for(name).ok_or_else(|| format!("'{name}' is not a name a Rust module can have"))?;
    let mut files = Vec::new();
    let package_created = !project_code::has_code(&project);
    if package_created {
        let project_name = editor_runtime::project::load_project(&project).name;
        files = project_code::create(&project, &project_name, &engine_dir()?)?;
        info!("Game code: this project now has a Rust package ({})", project.join(project_code::MANIFEST).display());
    }
    let file = project_code::create_script(&project, name)?;
    files.push(file.clone());
    info!("Game code: created {}", file.display());
    // The file watcher reports the new files (`files_changed`), which marks
    // the code as changed; without a watcher nobody would, so say it here.
    if !world.contains_resource::<crate::file_watch::FileWatch>() {
        code_changed(world);
    }
    Ok(json!({
        "file": file.display().to_string(),
        "module": module,
        "component": project_code::type_name_for(&module),
        "package_created": package_created,
        "files": files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>(),
        "game_code": info(world),
    }))
}

/// Auto Recompile on or off (`editor.game_code {auto_recompile}`). Turned
/// on with changed code waiting, it compiles now.
pub fn set_auto_recompile(world: &mut World, on: bool) {
    world.resource_mut::<GameCode>().auto_recompile = on;
    start_if_wanted(world);
}

/// The file watcher reported changes (`file_watch::dispatch`, also while playing).
pub fn files_changed(world: &mut World, changed: &[PathBuf]) {
    let Some(game) = target(world) else { return };
    if game.kind != GameCrateKind::Project {
        return;
    }
    // The watcher also reports, a moment late, files as the last build
    // already read them (the ones the editor writes for a new project, a
    // script saved just before Recompile): those are no change.
    let since = world.resource::<GameCode>().last_build_started;
    if !changed.iter().any(|p| is_code_file(&game.manifest_dir, p) && written_after(p, since)) {
        return;
    }
    code_changed(world);
}

/// Was `file` written after `since` (when the last build started)? A file
/// that is gone (deleted, renamed away) counts, and so does every file while
/// nothing was built yet.
fn written_after(file: &Path, since: Option<std::time::SystemTime>) -> bool {
    match (since, std::fs::metadata(file).and_then(|m| m.modified())) {
        (Some(since), Ok(modified)) => modified > since,
        _ => true,
    }
}

/// What happens next to code that was just written, for a status line
/// ("Created src/spin.rs with the component Spin: …").
pub fn next_step_text(world: &World) -> &'static str {
    if world.resource::<GameCode>().auto_recompile {
        "it compiles now and the editor reloads with it"
    } else {
        "press Recompile in the toolbar (Ctrl+R) when its code is ready"
    }
}

/// The project's code is no longer what this editor runs.
pub fn code_changed(world: &mut World) {
    let mut code = world.resource_mut::<GameCode>();
    if code.job.is_some() {
        code.changed_while_compiling = true;
        return;
    }
    // A binary that waited for the focus is older than the code now.
    code.new_binary = None;
    code.state = CodeState::Changed;
    start_if_wanted(world);
}

/// `Changed` to `Compiling` when the editor builds by itself: Auto
/// Recompile on and not playing (a restart would end the game). Without
/// Auto Recompile the state stays `Changed` until Recompile is asked for.
fn start_if_wanted(world: &mut World) {
    let code = world.resource::<GameCode>();
    if code.state != CodeState::Changed || !code.auto_recompile {
        return;
    }
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        set_status(world, "The game code changed: it compiles when Play stops");
        return;
    }
    if let Err(e) = start_recompile(world) {
        warn!("Game code: {e}");
    }
}

/// OnEnter(Editing): Play stopped; code that changed meanwhile compiles
/// now, and a binary built meanwhile is loaded.
pub fn play_stopped(world: &mut World) {
    start_if_wanted(world);
    restart_when_focused(world);
}

/// PostStartup (standalone, after the session): where the code stands when
/// the editor opens. A project's own package is checked against its source
/// (cargo finds out in about a second); for the stock editor that is the
/// first build, which ends with the restart into the project's editor.
pub fn check_on_start(world: &mut World) {
    let Some(game) = target(world) else { return };
    match game.kind {
        // This editor has the project's code built in: usually nothing to do.
        GameCrateKind::Project if world.contains_resource::<GameCrate>() => {
            let me = std::env::current_exe().ok();
            world.resource_mut::<GameCode>().runs_on_engine = BuiltEditor::load(&game.manifest_dir)
                .filter(|built| me.as_ref().is_some_and(|me| *me == built.exe))
                .and_then(|built| built.engine_stamp);
            if let Err(e) = start_build(world, CodeState::Checking) {
                warn!("Game code: {e}");
            }
        }
        // Asked to open without the game's code (its components show as
        // Missing): nothing is built until Recompile (Ctrl+R) is asked for.
        GameCrateKind::Project if std::env::args().any(|a| a == NO_GAME_CODE_FLAG) => {
            info!("Opened without the project's Rust code ({NO_GAME_CODE_FLAG}); Recompile Game Code builds and loads it");
            let mut code = world.resource_mut::<GameCode>();
            code.auto_recompile = false;
            code.state = CodeState::Changed;
        }
        GameCrateKind::Project => {
            info!("This project has Rust code: building it; the editor restarts with the game's code when it compiles");
            // The project's first build here is not one to wait with (Auto
            // Recompile or not): until it is done its components are Missing.
            world.resource_mut::<GameCode>().state = CodeState::Changed;
            if let Err(e) = start_recompile(world) {
                warn!("Game code: {e}");
            }
        }
        // Built by hand (`cargo run --bin <game>-editor`): up to date as far as the editor knows.
        GameCrateKind::EngineWorkspace { .. } => world.resource_mut::<GameCode>().state = CodeState::UpToDate,
    }
}

/// Play is refused while the code doesn't compile or is compiling, as in Unity.
pub fn can_play(world: &World) -> Result<(), String> {
    match world.resource::<GameCode>().state() {
        CodeState::Failed { message, .. } => Err(format!("the game code doesn't compile ({message}): fix it before Play")),
        CodeState::Compiling => Err("the game code is compiling: Play when it is done".into()),
        CodeState::Compiled => Err("new game code is compiled: the editor reloads first (give its window the focus)".into()),
        CodeState::NoCode | CodeState::UpToDate | CodeState::Changed | CodeState::Checking => Ok(()),
    }
}

/// The engine's own source changed under a project's editor (an editor
/// update while it was open).
const ENGINE_CHANGED: &str = "The engine itself changed since this editor was built: close it and open the project \
                              again with bevy-editor, which builds the project against the new engine";

/// Start a build now (Ctrl+R, `editor.recompile`, or by itself after a change).
pub fn start_recompile(world: &mut World) -> Result<(), String> {
    start_build(world, CodeState::Compiling)
}

/// Start cargo; `running` is the state while it runs (`Compiling` or `Checking`).
fn start_build(world: &mut World, running: CodeState) -> Result<(), String> {
    let game = target(world).ok_or(
        "this project has no Rust code yet: Assets > Create > Rust Script makes its package (see docs/RUST_SCRIPTING.md)",
    )?;
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode first".into());
    }
    if world.resource::<GameCode>().job.is_some() {
        return Err("already compiling".into());
    }
    // A project's own package: this computer's cargo settings, and its place in the shared build folder.
    let mut clean_first = false;
    let mut engine_stamp = None;
    if game.kind == GameCrateKind::Project {
        let engine = engine_dir()?;
        let stamp = engine.source_stamp();
        // This process has the engine's libraries loaded: cargo can't
        // replace them while it runs. The stock editor has none loaded.
        if world.resource::<GameCode>().runs_on_engine.is_some_and(|mine| mine != stamp) {
            world.resource_mut::<GameCode>().state = CodeState::Failed { message: ENGINE_CHANGED.into(), errors: 0 };
            set_status(world, ENGINE_CHANGED);
            return Err(ENGINE_CHANGED.into());
        }
        engine_stamp = Some(stamp);
        for file in project_code::sync_machine_files(&game.manifest_dir, &engine)? {
            info!("Game code: wrote {}", file.display());
        }
        if let Some(package) = project_code::package_name(&game.manifest_dir)
            && let Some(other) = project_code::claim_package(&engine, &package, &game.manifest_dir)?
        {
            info!("Game code: the package name `{package}` was last built for {}; its build is cleaned first", other.display());
            clean_first = true;
        }
    }
    let moved = move_running_program_aside(&game.editor_bin);
    let (tx, rx) = channel();
    let thread_game = game.clone();
    let spawned = std::thread::Builder::new().name("recompile".into()).spawn(move || {
        let send = |e| {
            let _ = tx.send(e);
        };
        if clean_first && let Err(e) = clean_package(&thread_game) {
            send(Event::Finished { success: false, stderr: e });
            return;
        }
        if thread_game.kind == GameCrateKind::Project {
            standard_library_dirs(&thread_game.manifest_dir).into_iter().for_each(|d| send(Event::LibraryDir(d)));
        }
        run_cargo(&thread_game, thread_game.editor_build_args(), &thread_game.editor_bin, send);
    });
    if let Err(e) = spawned {
        moved.put_back();
        return Err(format!("could not start the build: {e}"));
    }
    let started = world.resource::<Time<Real>>().elapsed_secs_f64();
    let checking = running == CodeState::Checking;
    if !checking {
        // (The cargo line is for whoever debugs the editor: the Console gets one "Compiling game code…".)
        debug!("Compiling the game code (cargo {})", game.editor_build_args().join(" "));
    }
    let mut code = world.resource_mut::<GameCode>();
    code.state = running;
    code.changed_while_compiling = false;
    code.last_build_started = Some(std::time::SystemTime::now());
    code.job = Some(Job {
        target: game,
        events: Mutex::new(rx),
        started,
        compiled: 0,
        errors: 0,
        exe: None,
        library_dirs: Vec::new(),
        engine_stamp,
        moved,
        shown_seconds: 0,
    });
    if !checking {
        set_status(world, "Compiling game code…");
    }
    Ok(())
}

/// EditorUpdate: follow the build; restart into the new binary when it's built.
pub fn poll_recompile(world: &mut World) {
    let events: Vec<Event> = {
        let Some(job) = &world.resource::<GameCode>().job else { return };
        job.events.lock().map(|r| r.try_iter().collect()).unwrap_or_default()
    };
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let mut finished = None;
    let mut logs: Vec<(bool, String)> = Vec::new();
    {
        let mut code = world.resource_mut::<GameCode>();
        let Some(job) = code.job.as_mut() else { return };
        for e in events {
            match e {
                Event::Compiled => job.compiled += 1,
                Event::Diagnostic { error, rendered } => {
                    job.errors += usize::from(error);
                    logs.push((error, absolute_paths(&job.target.manifest_dir, &rendered)));
                }
                Event::Executable { path, fresh } => job.exe = Some((path, fresh)),
                Event::LibraryDir(dir) => {
                    if !job.library_dirs.contains(&dir) {
                        job.library_dirs.push(dir);
                    }
                }
                Event::Finished { success, stderr } => finished = Some((success, stderr)),
            }
        }
    }
    for (error, text) in logs {
        if error {
            error!(target: "rustc", "{text}");
        } else {
            warn!(target: "rustc", "{text}");
        }
    }
    let Some((success, stderr)) = finished else {
        let mut code = world.resource_mut::<GameCode>();
        // (Through one `&mut`, so the job and the state are borrowed as two fields.)
        let code = &mut *code;
        let Some(job) = code.job.as_mut() else { return };
        let seconds = (now - job.started) as u64;
        // The start-up check stays quiet until it turns out to compile something.
        if job.shown_seconds != seconds && (job.compiled > 0 || code.state == CodeState::Compiling) {
            job.shown_seconds = seconds;
            let text = format!("Compiling game code… {seconds} s ({} crates)", job.compiled);
            let said = std::mem::replace(&mut code.state, CodeState::Compiling) == CodeState::Compiling;
            // On screen (`ui::compile_overlay`) and in the status bar, second by
            // second; in the Console once, when the build turns out to compile.
            if said {
                crate::state::show_status(world, text);
            } else {
                set_status(world, text);
            }
        }
        return;
    };
    let (job, again) = {
        let mut code = world.resource_mut::<GameCode>();
        let Some(job) = code.job.take() else { return };
        (job, std::mem::take(&mut code.changed_while_compiling))
    };
    let seconds = now - job.started;
    let built = job.exe.clone().filter(|(exe, _)| success && exe.is_file());
    let Some((exe, fresh)) = built else {
        job.moved.put_back();
        let message = failure_message(job.errors, &stderr);
        error!("The game code doesn't compile: {message}");
        set_status(world, format!("Compile failed: {message}"));
        world.resource_mut::<GameCode>().state =
            if again { CodeState::Changed } else { CodeState::Failed { message, errors: job.errors } };
        // The file that changed meanwhile may be the fix.
        start_if_wanted(world);
        return;
    };
    // A project's editor is started from this record (also by the stock editor's next start).
    let record = (job.target.kind == GameCrateKind::Project).then(|| BuiltEditor {
        exe: exe.clone(),
        library_dirs: job.library_dirs.clone(),
        libraries: project_code::editor_libraries(&job.library_dirs),
        engine: EngineDir::find().map(|e| e.root).unwrap_or_default(),
        engine_stamp: job.engine_stamp,
    });
    if let Some(record) = &record
        && let Err(e) = record.save(&job.target.manifest_dir)
    {
        warn!("Game code: could not record the build: {e}");
    }
    if !fresh {
        world.resource_mut::<GameCode>().newer_binary_built = true;
    }
    if again {
        // Built from files that changed while cargo ran: what is there now
        // is built next (by itself with Auto Recompile, else on Recompile).
        job.moved.put_back();
        world.resource_mut::<GameCode>().state = CodeState::Changed;
        start_if_wanted(world);
        if world.resource::<GameCode>().state == CodeState::Changed {
            set_status(world, "A script changed while this was compiling: press Recompile again for the newest code");
        }
        return;
    }
    let runs_this_code = world.contains_resource::<GameCrate>() && !world.resource::<GameCode>().newer_binary_built;
    if runs_this_code {
        job.moved.put_back();
        let mut code = world.resource_mut::<GameCode>();
        // A recompile that was asked for says so; the start-up check doesn't.
        let asked = code.state == CodeState::Compiling;
        code.state = CodeState::UpToDate;
        if asked {
            set_status(world, "The game code is up to date");
        }
        return;
    }
    info!("Game code compiled in {seconds:.1} s ({} crates)", job.compiled);
    let mut code = world.resource_mut::<GameCode>();
    code.state = CodeState::Compiled;
    code.new_binary = Some(NewBinary { exe, built: record });
    restart_when_focused(world);
}

/// `Compiled`: restart into the new binary when the editor's window has the
/// focus, or at once in an automated run (`--background` / `--hidden`: that
/// window never gets it).
fn restart_when_focused(world: &mut World) {
    if world.resource::<GameCode>().state != CodeState::Compiled {
        return;
    }
    // A restart would end the game: Stop comes first (`play_stopped`).
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        set_status(world, "Game code compiled: the editor reloads when Play stops");
        return;
    }
    let focused = world
        .query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
        .iter(world)
        .next()
        .is_some_and(|w| w.focused);
    if !focused && !world.contains_resource::<crate::BackgroundWindow>() {
        set_status(world, "Game code compiled: the editor reloads when you come back to it");
        return;
    }
    let Some(new) = world.resource_mut::<GameCode>().new_binary.take() else { return };
    restart(world, &new.exe, new.built.as_ref());
}

/// EditorUpdate: the editor's window got the focus; compiled code waiting for it loads now.
pub fn reload_on_focus(mut focus: MessageReader<bevy::window::WindowFocused>, mut commands: Commands) {
    if focus.read().any(|e| e.focused) {
        commands.queue(restart_when_focused);
    }
}

/// Build the game's own player binary (blocking); returns its path.
pub fn build_player(game: &GameCrate, bin: &str) -> Result<PathBuf, String> {
    let (mut exe, mut errors, mut result) = (None, 0, None);
    run_cargo(game, game.player_build_args(bin), bin, |e| match e {
        Event::Executable { path, .. } => exe = Some(path),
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

/// Before the editor's app is built: the stock editor on a project with code
/// starts the project's own editor (built earlier) with the same arguments.
/// True when it did, and this process should end. Without a usable build it
/// returns false: the stock editor opens the project, builds the code and
/// restarts ([`check_on_start`]).
pub fn hand_over_to_project_editor(project_dir: &Path) -> bool {
    if std::env::args().any(|a| a == NO_GAME_CODE_FLAG) || !project_code::has_code(project_dir) {
        return false;
    }
    let Some(engine) = EngineDir::find() else { return false };
    let Some(built) = BuiltEditor::load(project_dir).filter(|b| b.usable(&engine)) else { return false };
    if std::env::current_exe().is_ok_and(|me| me == built.exe) {
        return false;
    }
    // Only the stock editor hands over: it is the launcher.
    match spawn_editor(&built.exe, Some(&built), false, crate::project_hub::launcher(true).as_deref()) {
        Ok(pid) => {
            println!("This project has Rust code: started its editor {} (pid {pid})", built.exe.display());
            true
        }
        Err(e) => {
            eprintln!("could not start the project's editor {}: {e}", built.exe.display());
            false
        }
    }
}

/// PostStartup (after the session): the restart after a recompile reopens
/// the scene's unsaved changes; every start removes a moved-aside old binary.
pub fn restore_after_recompile(world: &mut World) {
    if let Ok(exe) = std::env::current_exe() {
        // The editor's own previous binary and libraries, renamed by `move_running_program_aside`.
        remove_set_aside(&exe);
        if let Some(dir) = exe.parent() {
            remove_old_libraries(dir);
        }
    }
    if std::env::var_os(RESTARTED_ENV).is_none() {
        return;
    }
    set_status(world, "Compiled: the game code is up to date");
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

/// Start an editor binary with this process's arguments. `built` gives a
/// project's editor the folders of its dynamic libraries; `restarted` tells
/// it that this editor is closing (it waits for the API port); `launcher`
/// is the stock editor that shows the Project Hub (`project_hub::launcher`),
/// passed on so the new editor's File > Open Project… can start it.
fn spawn_editor(exe: &Path, built: Option<&BuiltEditor>, restarted: bool, launcher: Option<&Path>) -> Result<u32, String> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut cmd = Command::new(exe);
    cmd.args(&args);
    if restarted {
        cmd.env(RESTARTED_ENV, "1");
    }
    if let Some(launcher) = launcher {
        cmd.env(crate::project_hub::LAUNCHER_ENV, launcher);
    }
    if let Some(built) = built {
        let (name, value) = built.library_env();
        cmd.env(name, value);
    }
    if let Ok(dir) = std::env::current_dir() {
        cmd.current_dir(dir);
    }
    cmd.spawn().map(|child| child.id()).map_err(|e| e.to_string())
}

fn restart(world: &mut World, exe: &Path, built: Option<&BuiltEditor>) {
    if let Err(e) = keep_unsaved_scene(world) {
        warn!("could not keep the scene's unsaved changes: {e}");
    }
    crate::session::save_now(world);
    let launcher = crate::project_hub::launcher(crate::project_hub::is_stock(world));
    match spawn_editor(exe, built, true, launcher.as_deref()) {
        Ok(pid) => {
            info!("Compiled: restarting as {} (pid {pid})", exe.display());
            set_status(world, "Compiled: restarting…");
            crate::playmode::exit_editor(world, AppExit::Success);
        }
        Err(e) => {
            error!("Compiled, but could not start {}: {e}", exe.display());
            set_status(world, format!("Compiled, but could not start {}: {e}", exe.display()));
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

/// A command without a console window of its own.
fn quiet(mut cmd: Command) -> Command {
    cmd.env("CARGO_TERM_COLOR", "never").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Where Rust's shared standard library is for the toolchain that builds
/// the project: a project's editor links it dynamically (see
/// `crates/engine_dylib`), so its folder goes on the library path.
fn standard_library_dirs(project_dir: &Path) -> Vec<PathBuf> {
    // `<sysroot>/lib/rustlib/<target>/lib` (std-<hash>.dll on Windows): the
    // folder cargo itself puts on the path for `cargo run`.
    let mut cmd = quiet(Command::new("rustc"));
    cmd.current_dir(project_dir).args(["--print", "target-libdir"]).stderr(Stdio::null());
    let Ok(out) = cmd.output() else { return Vec::new() };
    let dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    if dir.is_dir() { vec![dir] } else { Vec::new() }
}

/// A project whose package name was last built for another folder (see
/// `project_code::claim_package`): cargo has to build this package's units
/// again, so their fingerprints go, `<build folder>/release/.fingerprint/
/// <package>-<hash>`, and nothing else.
///
/// Not `cargo clean -p <package>`: that removes files by target name, and a
/// project's two programs are named `editor` and `player` like two of the
/// engine's own crates. Their dep-info in the shared build folder went too,
/// and the next build compiled both crates again (5 minutes instead of
/// seconds for a project that was moved, copied or made again elsewhere).
fn clean_package(game: &GameCrate) -> Result<(), String> {
    let package = project_code::package_name(&game.manifest_dir).ok_or("the project's Cargo.toml has no package name")?;
    let fingerprints = engine_dir()?.build_dir().join("release").join(".fingerprint");
    // (No such folder: nothing was built yet.)
    let Ok(entries) = std::fs::read_dir(&fingerprints) else { return Ok(()) };
    for entry in entries.flatten() {
        if is_fingerprint_of(&entry.file_name().to_string_lossy(), &package) {
            std::fs::remove_dir_all(entry.path()).map_err(|e| format!("{}: {e}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Is `folder` (a name in cargo's `.fingerprint`) one of `package`'s:
/// `<package>-<16 hex digits>`? Not a package whose name only starts the
/// same (`coin` and `coin-game-0123…`).
fn is_fingerprint_of(folder: &str, package: &str) -> bool {
    folder
        .strip_prefix(package)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|hash| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Run cargo with `args` (which build `bin`) and report what it does (blocking).
fn run_cargo(game: &GameCrate, args: Vec<String>, bin: &str, mut on: impl FnMut(Event)) {
    let mut cmd = quiet(Command::new(cargo_program()));
    cmd.current_dir(&game.manifest_dir)
        .args(&args)
        .args(["--message-format", "json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let hint = if e.kind() == std::io::ErrorKind::NotFound { " (Rust is not installed? https://rustup.rs)" } else { "" };
            on(Event::Finished { success: false, stderr: format!("could not run cargo: {e}{hint}") });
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
                    let fresh = v["fresh"] == true;
                    if v["target"]["name"].as_str() == Some(bin)
                        && let Some(exe) = v["executable"].as_str()
                    {
                        on(Event::Executable { path: PathBuf::from(exe), fresh });
                    }
                    // Dynamic libraries the binary loads (the engine's).
                    for file in v["filenames"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        let path = Path::new(file);
                        let dynamic = path.extension().is_some_and(|e| e == std::env::consts::DLL_EXTENSION);
                        if dynamic && let Some(dir) = path.parent() {
                            on(Event::LibraryDir(dir.to_path_buf()));
                        }
                    }
                    if !fresh {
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
fn absolute_paths(crate_dir: &Path, rendered: &str) -> String {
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
    // Cargo wants to replace one of the engine's libraries (the engine's own
    // source changed, or a second program runs this project's build), which
    // Windows refuses while a program has it loaded. Which file: cargo's own line.
    if stderr.contains("engine_") && stderr.contains("(os error 5)") {
        let named = stderr.lines().map(str::trim).rfind(|l| l.contains("engine_") && l.contains('`')).unwrap_or("Access is denied");
        return format!(
            "a running program still has the engine's libraries loaded, so cargo can't replace them: close every editor \
             of this engine and start it again (it rebuilds, then opens). Cargo: {named}"
        );
    }
    // Cargo's own error (a locked file, a missing tool…): its last lines.
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(4)..].join(" / ");
    if tail.is_empty() { "cargo failed".into() } else { tail }
}

/// How many set-aside names a file has: the first is the usual one, the
/// next ones are for the moment an editor that is closing still has the
/// earlier name loaded.
const ASIDE_NAMES: usize = 6;

/// The names a file steps aside under while cargo writes its own:
/// `editor.old.exe`, then `editor.old2.exe`, `editor.old3.exe`…
fn aside_path(file: &Path, n: usize) -> PathBuf {
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("editor");
    let tag = if n <= 1 { "old".to_string() } else { format!("old{n}") };
    match file.extension().and_then(|e| e.to_str()) {
        Some(ext) => file.with_file_name(format!("{stem}.{tag}.{ext}")),
        None => file.with_file_name(format!("{stem}.{tag}")),
    }
}

/// Rename a file that a running program may have loaded, so cargo can write
/// its name (Windows lets a loaded file be renamed, not replaced). It takes
/// the first set-aside name that is free; one left by an earlier build is
/// removed on the way, unless a program still has that one loaded.
/// Returns (the name, the name the file has meanwhile).
fn step_aside(file: &Path) -> Option<(PathBuf, PathBuf)> {
    let old = (1..=ASIDE_NAMES).map(|n| aside_path(file, n)).find(|old| !old.exists() || std::fs::remove_file(old).is_ok())?;
    std::fs::rename(file, &old).ok()?;
    Some((file.to_path_buf(), old))
}

/// Remove what earlier builds set aside for a file and nobody has loaded any more.
fn remove_set_aside(file: &Path) {
    for old in (1..=ASIDE_NAMES).map(|n| aside_path(file, n)) {
        if old.is_file() {
            let _ = std::fs::remove_file(&old);
        }
    }
}

/// What this running program renamed out of cargo's way before a build:
/// (the name cargo writes, the name the file has meanwhile).
#[derive(Default)]
struct MovedAside {
    exe: Option<(PathBuf, PathBuf)>,
    libraries: Vec<(PathBuf, PathBuf)>,
}

impl MovedAside {
    /// The build made no new file under a name (it failed, or nothing
    /// changed): the running one goes back to it.
    fn put_back(&self) {
        for (name, old) in self.exe.iter().chain(&self.libraries) {
            if !name.exists() {
                let _ = std::fs::rename(old, name);
            }
        }
    }
}

/// Windows: when this program is the binary cargo is about to write
/// (`target/<profile>/<bin>.exe`), rename it so cargo can, and with it the
/// engine's libraries in its folder that cargo would overwrite.
fn move_running_program_aside(bin: &str) -> MovedAside {
    if !cfg!(windows) {
        return MovedAside::default();
    }
    let ours = || {
        let exe = std::env::current_exe().ok()?;
        let profile = exe.parent()?.file_name()?.to_str()?;
        (exe.file_stem()?.to_str()? == bin && (profile == "debug" || profile == "release")).then_some(exe)
    };
    let Some(exe) = ours() else { return MovedAside::default() };
    let libraries = exe.parent().map(move_libraries_aside).unwrap_or_default();
    MovedAside { exe: step_aside(&exe), libraries }
}

/// The engine's libraries next to a program, by the names cargo gives them.
fn engine_libraries_in(dir: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let (prefix, suffix) = (std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    project_code::ENGINE_LIBRARIES.iter().map(move |name| dir.join(format!("{prefix}{name}{suffix}")))
}

/// Rename the engine's libraries in the running program's folder that cargo
/// is going to overwrite. Returns (name, name it has meanwhile).
///
/// Cargo puts a program's dynamic libraries next to it as hard links to the
/// files in the build folder, and leaves a link alone that is already that
/// file. A project on another drive than the engine's build folder (or on a
/// disk without hard links) gets copies instead, and cargo replaces a copy
/// on every build: Windows refuses that while this program has it loaded
/// ("Access is denied", which looked like "the engine changed"). A loaded
/// file can be renamed though, so the copies step aside like the program
/// itself ([`step_aside`]); a later start removes them
/// ([`remove_old_libraries`]).
fn move_libraries_aside(dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    engine_libraries_in(dir)
        // One name: a copy of its own. More: the build folder's file, which cargo keeps.
        .filter(|library| hard_links(library) == Some(1))
        .filter_map(|library| step_aside(&library))
        .collect()
}

/// Every start: the libraries an earlier run set aside, no longer loaded by anyone.
fn remove_old_libraries(dir: &Path) {
    engine_libraries_in(dir).for_each(|library| remove_set_aside(&library));
}

/// How many names (hard links) a file has; None when it can't be asked.
#[cfg(windows)]
fn hard_links(path: &Path) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let file = std::fs::File::open(path).ok()?;
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    // SAFETY: the handle is the open file's for the whole call, and `info`
    // is the struct the call fills (all-zero is a valid value of it).
    let filled = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, info.as_mut_ptr()) } != 0;
    // SAFETY: zero-initialised above, and written by the call when `filled`.
    filled.then(|| unsafe { info.assume_init() }.nNumberOfLinks)
}

#[cfg(not(windows))]
fn hard_links(_path: &Path) -> Option<u32> {
    None
}

// ---------------------------------------------------------------------------
// Read-only views for the status bar's compile indicator (`ui::bars`) and the
// on-screen one (`ui::compile_overlay`).
// ---------------------------------------------------------------------------

/// A project's first build, for the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileProgress {
    pub seconds: u64,
    /// Crates compiled so far.
    pub crates: usize,
}

/// The running build when it is a project's first one: the project's code
/// is not in this program yet (the stock editor is building the project's
/// own editor), nothing of the project can be used until it is done, and
/// the editor reopens with it. (A recompile shows in the toolbar's
/// Recompile button and the status bar.)
pub fn first_build_progress(world: &World) -> Option<CompileProgress> {
    let code = world.get_resource::<GameCode>()?;
    if code.state != CodeState::Compiling || world.contains_resource::<GameCrate>() {
        return None;
    }
    let job = code.job.as_ref()?;
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    Some(CompileProgress { seconds: (now - job.started).max(0.0) as u64, crates: job.compiled })
}

/// Whole seconds the running build has taken (while `Compiling` / `Checking`).
pub fn compile_seconds(world: &World) -> Option<u64> {
    let job = world.resource::<GameCode>().job.as_ref()?;
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    Some((now - job.started).max(0.0) as u64)
}

/// Crates the running build has compiled so far (while `Compiling`).
pub fn compiled_crates(world: &World) -> Option<usize> {
    world.resource::<GameCode>().job.as_ref().map(|job| job.compiled)
}

/// rustc errors: so far while `Compiling`, the failed build's while
/// `Failed` (None when cargo itself failed, without rustc errors).
pub fn compile_error_count(world: &World) -> Option<usize> {
    let code = world.resource::<GameCode>();
    match &code.state {
        CodeState::Compiling | CodeState::Checking => code.job.as_ref().map(|job| job.errors),
        CodeState::Failed { errors, .. } => (*errors > 0).then_some(*errors),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project on another drive: its copies of the engine's libraries step
    /// out of cargo's way and come back when cargo wrote nothing; a hard
    /// link (the usual case) is the build folder's file and stays.
    #[cfg(windows)]
    #[test]
    fn copied_engine_libraries_step_aside_for_cargo() {
        let dir = std::env::temp_dir().join(format!("bevy_editor_libraries_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join("engine_bevy.dll");
        let old = dir.join("engine_bevy.old.dll");
        std::fs::write(&copy, "loaded").unwrap();
        // The build folder's file and cargo's hard link to it.
        std::fs::write(dir.join("in_build_folder.dll"), "shared").unwrap();
        std::fs::hard_link(dir.join("in_build_folder.dll"), dir.join("engine_dylib.dll")).unwrap();
        assert_eq!((hard_links(&copy), hard_links(&dir.join("engine_dylib.dll"))), (Some(1), Some(2)));

        let moved = MovedAside { exe: None, libraries: move_libraries_aside(&dir) };
        assert_eq!(moved.libraries, vec![(copy.clone(), old.clone())], "only the copy");
        assert!(!copy.exists() && old.is_file() && dir.join("engine_dylib.dll").is_file());
        // Cargo wrote nothing new: the loaded one has its name again.
        moved.put_back();
        assert!(copy.is_file() && !old.exists());

        // Cargo wrote a new copy: it keeps the name, the old one waits for the next start.
        let moved = MovedAside { exe: None, libraries: move_libraries_aside(&dir) };
        std::fs::write(&copy, "new").unwrap();
        moved.put_back();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "loaded");
        remove_old_libraries(&dir);
        assert!(!old.exists() && copy.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_file_written_after_the_build_started_is_a_change() {
        use std::time::{Duration, SystemTime};
        let dir = std::env::temp_dir().join(format!("bevy_editor_written_after_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("spin.rs");
        std::fs::write(&file, "// a script").unwrap();
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        // The build started after the file was written: it read this text.
        assert!(!written_after(&file, Some(written + Duration::from_secs(5))));
        // Written while (or after) the build ran.
        assert!(written_after(&file, Some(written - Duration::from_secs(5))));
        // Nothing was built yet; a file that is gone.
        assert!(written_after(&file, None));
        assert!(written_after(&dir.join("deleted.rs"), Some(SystemTime::now())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An editor that is closing still has the file it set aside loaded:
    /// the next one takes the next name, and the first is removed once free.
    #[cfg(windows)]
    #[test]
    fn a_set_aside_name_in_use_is_skipped() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("bevy_editor_aside_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("editor.exe");
        std::fs::write(&exe, "first").unwrap();
        assert_eq!(step_aside(&exe), Some((exe.clone(), dir.join("editor.old.exe"))));
        // Held like a loaded program: readable by others, not removable (share mode: read only).
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(dir.join("editor.old.exe")).unwrap();
        std::fs::write(&exe, "second").unwrap();
        assert_eq!(step_aside(&exe), Some((exe.clone(), dir.join("editor.old2.exe"))));
        std::fs::write(&exe, "third").unwrap();
        // The second name is nobody's any more: removed and taken again.
        assert_eq!(step_aside(&exe), Some((exe.clone(), dir.join("editor.old2.exe"))));
        assert_eq!(std::fs::read_to_string(dir.join("editor.old2.exe")).unwrap(), "third");
        drop(held);
        std::fs::write(&exe, "fourth").unwrap();
        remove_set_aside(&exe);
        assert!(!dir.join("editor.old.exe").exists() && !dir.join("editor.old2.exe").exists() && exe.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_aside_names() {
        assert_eq!(aside_path(Path::new("t/debug/x-editor.exe"), 1), PathBuf::from("t/debug/x-editor.old.exe"));
        assert_eq!(aside_path(Path::new("t/debug/x-editor.exe"), 2), PathBuf::from("t/debug/x-editor.old2.exe"));
        assert_eq!(aside_path(Path::new("t/debug/x-editor"), 1), PathBuf::from("t/debug/x-editor.old"));
        assert_eq!(aside_path(Path::new("t/release/engine_bevy.dll"), 1), PathBuf::from("t/release/engine_bevy.old.dll"));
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
    fn a_packages_fingerprint_folders() {
        assert!(is_fingerprint_of("drive_check-09cd0c70ed828c86", "drive_check"));
        assert!(is_fingerprint_of("coin-0123456789abcdef", "coin"));
        // Another package whose name starts the same; the engine's crates with a program's name.
        assert!(!is_fingerprint_of("coin-game-0123456789abcdef", "coin"));
        assert!(!is_fingerprint_of("coin_game-0123456789abcdef", "coin"));
        assert!(!is_fingerprint_of("editor-6f3b1ac6ee130ded", "drive_check"));
        assert!(!is_fingerprint_of("drive_check", "drive_check"));
        assert!(!is_fingerprint_of("drive_check-09cd0c70", "drive_check"));
    }

    #[test]
    fn failure_messages() {
        assert_eq!(failure_message(2, "x"), "2 compile errors (see the Console)");
        assert_eq!(failure_message(0, "a\n\nb\nerror: c\n"), "a / b / error: c");
        assert_eq!(failure_message(0, ""), "cargo failed");
        // An editor has the engine's libraries loaded while the engine is rebuilt.
        let locked = "   Compiling engine_dylib v0.1.0\nerror: failed to remove file `C:/p/target/release/engine_dylib.dll`\n\nCaused by:\n  Access is denied. (os error 5)";
        let message = failure_message(0, locked);
        assert!(message.starts_with("a running program still has the engine's libraries loaded"), "{message}");
        assert!(message.ends_with("Cargo: error: failed to remove file `C:/p/target/release/engine_dylib.dll`"), "{message}");
    }

    #[test]
    fn code_files() {
        let p = Path::new("C:/p");
        assert!(is_code_file(p, Path::new("C:/p/src/spinner.rs")));
        assert!(is_code_file(p, Path::new("C:/p/src/bin/editor.rs")));
        assert!(is_code_file(p, Path::new("C:/p/Cargo.toml")));
        assert!(is_code_file(p, Path::new("C:/p/build.rs")));
        assert!(!is_code_file(p, Path::new("C:/p/Cargo.lock")), "cargo writes it while building");
        assert!(!is_code_file(p, Path::new("C:/p/assets/scripts/spinner.rhai")));
        assert!(!is_code_file(p, Path::new("C:/p/src/notes.txt")));
        assert!(!is_code_file(p, Path::new("C:/other/src/a.rs")));
    }
}
