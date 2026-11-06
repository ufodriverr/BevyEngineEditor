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
    let Some(game) = world.get_resource::<GameCrate>() else { return Value::Null };
    let job = world.resource::<Recompile>();
    json!({
        "editor_bin": game.editor_bin,
        "player_bin": game.player_bin,
        "release": game.release,
        "crate_dir": game.manifest_dir.display().to_string(),
        "compiling": job.building,
        "last_error": job.last_error,
    })
}

/// Start Recompile Game Code.
pub fn start_recompile(world: &mut World) -> Result<(), String> {
    let game = world.get_resource::<GameCrate>().cloned().ok_or(
        "this editor has no game code: open the project with its own editor binary (see docs/GAME_CODE.md)",
    )?;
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
