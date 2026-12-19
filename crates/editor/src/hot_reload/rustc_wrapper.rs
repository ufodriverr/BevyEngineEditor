// The rustc wrapper for building a project's game code as a library the
// running editor can load (`hot_reload/build.rs` compiles this file into the
// target folder and passes it to cargo as RUSTC_WRAPPER).
//
// cargo runs `<wrapper> <rustc> <args...>` for every crate. For the crates of
// the game (their folder is under one of `BEVY_EDITOR_GAME_DIRS`) it adds
// `-C metadata=bevy-editor-game-<build id>`: rustc mixes that into the
// crate's identity, so builds with different ids share no type id and no
// symbol name, and the editor can load a new build next to an old one (which
// it never unloads). rustc's incremental cache is kept per identity as well.
//
// Every other crate (the engine, dependencies) is compiled exactly as cargo
// asked, so builds with and without the wrapper share their artifacts.

use std::path::Path;
use std::process::{Command, exit};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: <wrapper> <rustc> <args...> (cargo calls this as RUSTC_WRAPPER)");
        exit(2);
    }
    let rustc = args.remove(0);
    if let Some(build) = game_build(&args) {
        args.extend(identity_args(&build));
        let debuginfo = std::env::var_os("BEVY_EDITOR_GAME_DEBUGINFO").is_some_and(|v| !v.is_empty() && v != "0");
        args.extend(speed_args(std::env::var("BEVY_EDITOR_GAME_OPT_LEVEL").ok().as_deref(), debuginfo));
    }
    match Command::new(&rustc).args(&args).status() {
        Ok(status) => exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("could not run {rustc}: {e}");
            exit(1);
        }
    }
}

/// What makes rustc compile a crate as part of build `build`.
pub fn identity_args(build: &str) -> [String; 2] {
    ["-C".to_string(), format!("metadata=bevy-editor-game-{build}")]
}

/// Flags that make the game's crates quicker to build again and again,
/// after cargo's own (the last one of a kind wins).
///
/// - `lto=off`: without it rustc runs ThinLTO over a crate's codegen units
///   when it optimizes, which on a 12,000 line game was 16 of the 29
///   seconds of a build after a one-line edit.
/// - No debug info, unless `debuginfo` (`BEVY_EDITOR_GAME_DEBUGINFO=1`): the
///   library the editor loads also holds the workspace crates it links
///   (the runtime, physics…), and nine tenths of its file were their debug
///   info (490 MB of a small game's library, written and copied for every
///   reload). A panic still says its file and line, a backtrace its
///   functions; line numbers inside a backtrace are what goes.
/// - `opt_level` (the project's "Fast code builds"): the game's own code
///   unoptimized, which halves the build time again.
pub fn speed_args(opt_level: Option<&str>, debuginfo: bool) -> Vec<String> {
    let mut args = vec!["-C".to_string(), "lto=off".to_string()];
    if !debuginfo {
        args.extend(["-C", "debuginfo=0", "-C", "strip=debuginfo"].map(String::from));
    }
    if let Some(level) = opt_level.filter(|l| matches!(*l, "0" | "1" | "2" | "3" | "s" | "z")) {
        args.extend(["-C".to_string(), format!("opt-level={level}")]);
    }
    args
}

/// The build id, when this call compiles one of the game's crates.
fn game_build(args: &[String]) -> Option<String> {
    let build = std::env::var("BEVY_EDITOR_GAME_BUILD").ok().filter(|b| !b.is_empty())?;
    // `rustc -vV` and other queries compile nothing.
    if !args.iter().any(|a| a == "--crate-name") {
        return None;
    }
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").ok()?;
    let dirs = std::env::var_os("BEVY_EDITOR_GAME_DIRS")?;
    let inside = std::env::split_paths(&dirs).any(|d| !d.as_os_str().is_empty() && is_inside(&manifest_dir, &d.to_string_lossy(), cfg!(windows)));
    inside.then_some(build)
}

/// Whether `path` is `dir` or inside it. Windows spells one folder in
/// several ways (the drive letter's case, `/` or `\`, a `\\?\` prefix) and
/// cargo's spelling need not be the editor's: there (`windows`) the two are
/// compared without those differences.
pub fn is_inside(path: &str, dir: &str, windows: bool) -> bool {
    if Path::new(path).starts_with(dir) {
        return true;
    }
    if !windows {
        return false;
    }
    let plain = |p: &str| p.replace('/', "\\").to_lowercase().trim_start_matches(r"\\?\").trim_end_matches('\\').to_string();
    let (path, dir) = (plain(path), plain(dir));
    !dir.is_empty() && (path == dir || path.strip_prefix(&dir).is_some_and(|rest| rest.starts_with('\\')))
}
