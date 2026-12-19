//! With game-code reload (feature `hot_reload`) the editor links Bevy and the
//! Rust standard library as shared libraries. `cargo run` puts their folders
//! on the library path; this makes the built editor find them when it is
//! started directly, too (Linux and macOS; on Windows the launcher of
//! `bevy-editor-mcp` and `cargo run` set PATH instead).

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let hot = std::env::var_os("CARGO_FEATURE_HOT_RELOAD").is_some();
    let unix = std::env::var_os("CARGO_CFG_UNIX").is_some();
    if !hot || !unix {
        return;
    }
    for dir in library_dirs() {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,{}", dir.display());
    }
}

/// Where this build's shared libraries are: cargo's `deps` folder and the
/// toolchain's library folder for the target.
fn library_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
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
    dirs
}
