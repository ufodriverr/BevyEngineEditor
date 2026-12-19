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
fn identity_args(build: &str) -> [String; 2] {
    ["-C".to_string(), format!("metadata=bevy-editor-game-{build}")]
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
    let inside = std::env::split_paths(&dirs).any(|d| !d.as_os_str().is_empty() && Path::new(&manifest_dir).starts_with(&d));
    inside.then_some(build)
}
