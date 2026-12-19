//! The editor may be linked against shared libraries (Bevy and the Rust
//! standard library, for game-code reload): record where this build keeps
//! them, so `bevy-editor-mcp launch` can start the editor the way `cargo run`
//! would (it matters on Windows, where a program finds its DLLs through PATH).

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut dirs: Vec<PathBuf> = Vec::new();
    // OUT_DIR is <build dir>/<profile>/build/<package>-<hash>/out.
    if let Some(profile) = std::env::var_os("OUT_DIR").map(PathBuf::from).and_then(|o| o.ancestors().nth(3).map(PathBuf::from)) {
        dirs.push(profile.join("deps"));
    }
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut cmd = Command::new(rustc);
    cmd.args(["--print", "target-libdir"]);
    if let Some(target) = std::env::var_os("TARGET") {
        cmd.arg("--target").arg(target);
    }
    if let Ok(out) = cmd.output()
        && out.status.success()
    {
        let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !dir.is_empty() {
            dirs.push(PathBuf::from(dir));
        }
    }
    let joined = std::env::join_paths(&dirs).map(|j| j.to_string_lossy().into_owned()).unwrap_or_default();
    println!("cargo:rustc-env=BEVY_EDITOR_LIBRARY_DIRS={joined}");
}
