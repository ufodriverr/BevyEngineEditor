//! Source locations inside log messages and errors, so the Console (and other
//! panels) can jump to the line in the Code tab.
//!
//! Recognised forms:
//! * `path.ext:line` / `path.ext:line:col` (Rust panics, naga shader errors, …)
//! * `path.rhai: … (line N, position M)` (Rhai script errors)

use std::path::{Path, PathBuf};

use bevy::prelude::*;

const EXTENSIONS: [&str; 5] = [".rhai", ".wgsl", ".rs", ".ron", ".toml"];

fn is_path_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\' | ':')
}

/// The first source location in `msg`: (path as written, 1-based line or 0).
pub fn find_location(msg: &str) -> Option<(String, usize)> {
    let mut best: Option<(usize, String, usize)> = None;
    for ext in EXTENSIONS {
        let mut from = 0;
        while let Some(off) = msg[from..].find(ext) {
            let ext_start = from + off;
            let end = ext_start + ext.len();
            from = end;
            // `.rs` must not be the start of a longer word (`.rsx`, `.rust`).
            if msg[end..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let start = msg[..ext_start].rfind(|c: char| !is_path_char(c)).map_or(0, |i| i + 1);
            let mut path = msg[start..end].trim_start_matches(':').to_string();
            if let Some(p) = path.strip_prefix("./") {
                path = p.to_string();
            }
            if path.len() <= ext.len() || path.starts_with('.') {
                continue;
            }
            let rest = &msg[end..];
            let line = if let Some(digits) = rest.strip_prefix(':').filter(|d| d.starts_with(|c: char| c.is_ascii_digit())) {
                leading_number(digits)
            } else if ext == ".rhai" {
                rest.find("(line ").and_then(|i| leading_number(&rest[i + "(line ".len()..]))
            } else {
                None
            }
            .unwrap_or(0);
            if best.as_ref().is_none_or(|(s, _, _)| start < *s) {
                best = Some((start, path, line));
            }
            break;
        }
    }
    best.map(|(_, p, l)| (p, l))
}

fn leading_number(s: &str) -> Option<usize> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Find the file a location refers to: absolute, relative to the project's
/// assets folder, a file of the source index ending with that path, or
/// relative to the working directory.
pub fn resolve(world: &World, written: &str) -> Option<PathBuf> {
    let p = Path::new(written);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    if let Ok(assets) = crate::project_ops::assets_dir(world) {
        let c = assets.join(p);
        if c.exists() {
            return Some(c);
        }
    }
    let want = written.replace('\\', "/");
    if let Some(index) = super::code::index(world) {
        let suffix = format!("/{want}");
        let hit = index.files.iter().find(|f| {
            let full = f.path.to_string_lossy().replace('\\', "/");
            full.ends_with(&suffix) || f.rel.ends_with(&want)
        });
        if let Some(f) = hit {
            return Some(f.path.clone());
        }
    }
    let cwd = std::env::current_dir().ok()?.join(p);
    cwd.exists().then_some(cwd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rhai_errors() {
        let m = "scripts/zz.rhai: update(): Function not found: f (i64) (line 5, position 27)";
        assert_eq!(find_location(m), Some(("scripts/zz.rhai".into(), 5)));
    }

    #[test]
    fn path_line_col() {
        assert_eq!(
            find_location("thread 'main' panicked at crates/game/src/main.rs:42:9:\nboom"),
            Some(("crates/game/src/main.rs".into(), 42))
        );
        assert_eq!(find_location("   ┌─ shaders/water.wgsl:12:5"), Some(("shaders/water.wgsl".into(), 12)));
        assert_eq!(find_location(r"C:\proj\src\lib.rs:7"), Some((r"C:\proj\src\lib.rs".into(), 7)));
    }

    #[test]
    fn no_line_and_no_match() {
        assert_eq!(find_location("Shader 'shaders/x.wgsl' on 'Cube' failed"), Some(("shaders/x.wgsl".into(), 0)));
        assert_eq!(find_location("loaded 3 models"), None);
        assert_eq!(find_location("the .rs extension"), None);
        assert_eq!(find_location("see docs.rust-lang.org"), None);
    }

    #[test]
    fn earliest_location_wins() {
        let m = "scenes/main.scn.ron failed while running scripts/a.rhai";
        assert_eq!(find_location(m).map(|l| l.0), Some("scenes/main.scn.ron".into()));
    }
}
