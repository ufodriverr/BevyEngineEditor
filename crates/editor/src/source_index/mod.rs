//! Source index: a background-built list of the project's / game's source files
//! and the symbols declared in them (structs, enums, fns, plugins, system
//! registrations …), used by the Code tab, the jump-to-source buttons in the
//! Inspector / Systems / Resources panels and the `editor.find_symbol` /
//! `editor.read_source` API methods.
//!
//! Rust is scanned line by line (no real parser): a small lexer tracks strings,
//! comments and brace depth so `impl` blocks and inline `mod`s give methods a
//! container and a module path. Rhai and WGSL get `fn` / `struct` / `const`
//! symbols; RON and TOML files are listed but have no symbols.
//!
//! [`SourceIndexer`] (a resource) owns a background thread that builds the
//! index, then sleeps until the OS reports a change under a root (notify) and
//! re-parses only the files whose modification time changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use bevy::prelude::Resource;

mod index;
mod parse;
mod indexer;
mod references;
pub use index::*;
pub use parse::*;
pub use indexer::*;
pub use references::*;

/// Files larger than this are listed but not parsed.
pub const MAX_PARSE_BYTES: u64 = 2 * 1024 * 1024;
/// Stop walking after this many directory entries (protects against huge trees).
pub const MAX_WALK_ENTRIES: usize = 200_000;

/// Directory names that are never walked (plus every name starting with `.` or `_`).
const SKIP_DIRS: &[&str] = &["target", "node_modules", "dist", "build", "screenshots"];

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    Rhai,
    Wgsl,
    Ron,
    Toml,
    Other,
}

impl Lang {
    pub fn from_path(path: &Path) -> Lang {
        match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
            Some("rs") => Lang::Rust,
            Some("rhai") => Lang::Rhai,
            Some("wgsl") => Lang::Wgsl,
            Some("ron") => Lang::Ron,
            Some("toml") => Lang::Toml,
            _ => Lang::Other,
        }
    }

    /// File types the indexer lists.
    pub fn is_indexed(self) -> bool {
        self != Lang::Other
    }

    /// File types the Code tab lets you edit and save (they hot-reload from disk).
    pub fn is_editable(self) -> bool {
        matches!(self, Lang::Rhai | Lang::Wgsl | Lang::Ron)
    }

    pub fn icon(self) -> &'static str {
        match self {
            Lang::Rhai => "📜",
            Lang::Wgsl => "🖼",
            Lang::Rust | Lang::Ron | Lang::Other => "📄",
            Lang::Toml => "⚙",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Struct,
    Enum,
    Trait,
    Type,
    Fn,
    Impl,
    Const,
    Static,
    Mod,
    Macro,
    /// `impl Plugin for X` (name = X).
    Plugin,
    /// A system fn named inside `add_systems(..)` / `add_observer(..)` (name = the fn's last path segment).
    SystemReg,
    /// A plugin named inside `add_plugins(..)`.
    PluginReg,
}

impl SymbolKind {
    pub fn name(self) -> &'static str {
        match self {
            SymbolKind::Struct => "struct",
            SymbolKind::Enum => "enum",
            SymbolKind::Trait => "trait",
            SymbolKind::Type => "type",
            SymbolKind::Fn => "fn",
            SymbolKind::Impl => "impl",
            SymbolKind::Const => "const",
            SymbolKind::Static => "static",
            SymbolKind::Mod => "mod",
            SymbolKind::Macro => "macro",
            SymbolKind::Plugin => "plugin",
            SymbolKind::SystemReg => "system_registration",
            SymbolKind::PluginReg => "plugin_registration",
        }
    }

    /// One-letter badge for lists.
    pub fn badge(self) -> &'static str {
        match self {
            SymbolKind::Struct => "S",
            SymbolKind::Enum => "E",
            SymbolKind::Trait | SymbolKind::Type => "T",
            SymbolKind::Fn => "f",
            SymbolKind::Impl => "I",
            SymbolKind::Const => "C",
            SymbolKind::Static => "V",
            SymbolKind::Mod => "M",
            SymbolKind::Macro => "!",
            SymbolKind::Plugin => "P",
            SymbolKind::SystemReg => "⚙",
            SymbolKind::PluginReg => "+",
        }
    }

    /// Tie-break order in search results (types first, registrations and impls last).
    fn rank(self) -> u8 {
        match self {
            SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Trait | SymbolKind::Type => 0,
            SymbolKind::Plugin => 1,
            SymbolKind::Fn => 2,
            SymbolKind::Const | SymbolKind::Static | SymbolKind::Mod | SymbolKind::Macro => 3,
            SymbolKind::SystemReg | SymbolKind::PluginReg => 4,
            SymbolKind::Impl => 5,
        }
    }

    fn is_type_def(self) -> bool {
        matches!(self, SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Type | SymbolKind::Trait)
    }
}

/// Kind filter for searches: a symbol kind, or a derive-based category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindFilter {
    Kind(SymbolKind),
    /// struct / enum with `#[derive(Component)]`.
    Component,
    /// struct / enum with `#[derive(Resource)]`.
    Resource,
    /// struct / enum / trait / type alias.
    AnyType,
}

impl KindFilter {
    pub fn parse(s: &str) -> Option<KindFilter> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "struct" => KindFilter::Kind(SymbolKind::Struct),
            "enum" => KindFilter::Kind(SymbolKind::Enum),
            "trait" => KindFilter::Kind(SymbolKind::Trait),
            "type" | "type_alias" => KindFilter::Kind(SymbolKind::Type),
            "fn" | "function" => KindFilter::Kind(SymbolKind::Fn),
            "impl" => KindFilter::Kind(SymbolKind::Impl),
            "const" => KindFilter::Kind(SymbolKind::Const),
            "static" => KindFilter::Kind(SymbolKind::Static),
            "mod" | "module" => KindFilter::Kind(SymbolKind::Mod),
            "macro" => KindFilter::Kind(SymbolKind::Macro),
            "plugin" => KindFilter::Kind(SymbolKind::Plugin),
            "system" | "system_registration" => KindFilter::Kind(SymbolKind::SystemReg),
            "plugin_registration" => KindFilter::Kind(SymbolKind::PluginReg),
            "component" => KindFilter::Component,
            "resource" => KindFilter::Resource,
            "any_type" | "types" => KindFilter::AnyType,
            _ => return None,
        })
    }

    pub fn matches(self, s: &Symbol) -> bool {
        match self {
            KindFilter::Kind(k) => s.kind == k,
            KindFilter::Component => s.kind.is_type_def() && s.derives.iter().any(|d| d == "Component"),
            KindFilter::Resource => s.kind.is_type_def() && s.derives.iter().any(|d| d == "Resource"),
            KindFilter::AnyType => s.kind.is_type_def(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    name_lower: String,
    pub kind: SymbolKind,
    /// Index into [`SourceIndex::files`].
    pub file: u32,
    /// 1-based line number.
    pub line: u32,
    /// `///` doc comment lines above the declaration.
    pub doc: String,
    /// Derive macros (last path segment), plus WGSL `@attributes`.
    pub derives: Vec<String>,
    /// Enclosing `impl` type / trait name for methods; the schedule for system registrations.
    pub container: String,
    /// Module path, starting with the crate name (`ck_game::player`).
    pub module: String,
    /// The declaration line (trimmed, shortened), or the registered path for registrations.
    pub detail: String,
}

impl Symbol {
    /// `Container::name` for methods, `name` otherwise.
    pub fn display_name(&self) -> String {
        if !self.container.is_empty() && matches!(self.kind, SymbolKind::Fn | SymbolKind::Const | SymbolKind::Type) {
            format!("{}::{}", self.container, self.name)
        } else {
            self.name.clone()
        }
    }

    /// Path segments after the crate: module segments, container (methods) and name.
    fn path_segments(&self) -> Vec<&str> {
        let mut segs: Vec<&str> = self.module.split("::").skip(1).filter(|s| !s.is_empty()).collect();
        if !self.container.is_empty() && matches!(self.kind, SymbolKind::Fn | SymbolKind::Const) {
            segs.push(&self.container);
        }
        segs.push(&self.name);
        segs
    }

    fn crate_name(&self) -> &str {
        self.module.split("::").next().unwrap_or("")
    }
}

#[derive(Clone, Debug)]
pub struct SourceFile {
    pub path: PathBuf,
    /// `<root folder name>/<path inside the root>` with forward slashes.
    pub rel: String,
    pub root: usize,
    pub lang: Lang,
    pub bytes: u64,
    pub mtime: Option<SystemTime>,
    pub lines: u32,
    /// Crate (package / lib / bin name with `-` → `_`) the file belongs to, if any.
    pub crate_name: String,
    /// Module path (`crate::a::b`) for Rust files under `src/`.
    pub module: String,
    /// False when the file was too large to parse.
    pub parsed: bool,
    /// Range of this file's symbols in [`SourceIndex::symbols`].
    pub symbols: std::ops::Range<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct IndexStats {
    pub files: usize,
    pub lines: u64,
    pub symbols: usize,
    pub reparsed_files: usize,
    pub build_ms: f64,
    pub walked_entries: usize,
    pub truncated: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SourceIndex {
    pub roots: Vec<PathBuf>,
    pub files: Vec<SourceFile>,
    pub symbols: Vec<Symbol>,
    by_name: HashMap<String, Vec<u32>>,
    /// Crate aliases (lib / bin names) → canonical crate name.
    crate_aliases: HashMap<String, String>,
    pub stats: IndexStats,
    /// Increases with every rebuild.
    pub generation: u64,
}

// ---------------------------------------------------------------------------
// Roots
// ---------------------------------------------------------------------------

/// The outermost directory above `start` (inclusive) whose Cargo.toml has a
/// `[workspace]`, else the nearest one with any Cargo.toml.
pub fn find_workspace_root(start: &Path) -> Option<PathBuf> {
    let mut nearest = None;
    let mut workspace = None;
    for dir in start.ancestors() {
        let toml = dir.join("Cargo.toml");
        if toml.is_file() {
            if nearest.is_none() {
                nearest = Some(dir.to_path_buf());
            }
            if std::fs::read_to_string(&toml).is_ok_and(|t| t.lines().any(|l| l.trim() == "[workspace]")) {
                workspace = Some(dir.to_path_buf());
            }
        }
    }
    workspace.or(nearest)
}

/// Roots for attached mode: the given dirs, else the workspace of `CARGO_MANIFEST_DIR`
/// (set by `cargo run`), else the workspace around the current directory, else the
/// current directory.
pub fn attached_roots(source_dirs: &[PathBuf]) -> Vec<PathBuf> {
    if !source_dirs.is_empty() {
        return source_dirs.iter().map(|d| editor_runtime::project::absolute(d)).collect();
    }
    if let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR")
        && let Some(ws) = find_workspace_root(Path::new(&dir))
    {
        return vec![ws];
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    vec![find_workspace_root(&cwd).unwrap_or(cwd)]
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str, lang: Lang) -> Vec<Symbol> {
        let mut out = Vec::new();
        parse_file(src, lang, 0, "my_game::player", &mut out);
        out
    }

    const RUST: &str = r##"
//! Player module.
use bevy::prelude::*;

/// The player.
/// Moves with WASD.
#[derive(Component, Reflect, Default)]
#[reflect(Component)]
pub(crate) struct Player<T: Clone> {
    speed: f32,
}

#[derive(
    Resource,
    Debug,
)]
pub struct Score(u32);

pub enum Mode { A, B }

const NOT_A_FN: &str = "fn fake(";
static mut COUNTER: u32 = 0;
pub type Alias = u32;

/// Plugin docs.
pub struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (move_player, aim.after(move_player)).chain())
            .add_systems(
                FixedUpdate,
                (
                    physics::step::<Player>,
                    // comment, not_a_system
                    shoot.run_if(|q: Res<Score>| q.0 > 3),
                ),
            )
            .add_observer(on_hit)
            .add_plugins((AudioPlugin::default(), crate::hud::plugin, DefaultPlugins.set(WindowPlugin { ..default() })));
    }
}

impl<T: Clone> Player<T> {
    pub const fn new() -> Self { todo!() }
    pub async fn load(&self) {}
}

pub fn move_player(q: Query<&Player>) { let s = r#"fn raw_fake("#; }
fn aim() {}
mod inner {
    pub fn helper() {}
}
macro_rules! my_macro { () => {} }
trait Shape {
    fn area(&self) -> f32;
}
"##;

    #[test]
    fn rust_symbols() {
        let syms = parse(RUST, Lang::Rust);
        let find = |name: &str, kind: SymbolKind| syms.iter().find(|s| s.name == name && s.kind == kind);
        let player = find("Player", SymbolKind::Struct).expect("Player struct");
        assert_eq!(player.doc, "The player.\nMoves with WASD.");
        assert!(player.derives.contains(&"Component".to_string()));
        assert!(find("Score", SymbolKind::Struct).unwrap().derives.contains(&"Resource".to_string()));
        assert!(find("Mode", SymbolKind::Enum).is_some());
        assert!(find("NOT_A_FN", SymbolKind::Const).is_some());
        assert!(syms.iter().all(|s| s.name != "fake" && s.name != "raw_fake"), "strings are not code");
        assert!(find("COUNTER", SymbolKind::Static).is_some());
        assert!(find("Alias", SymbolKind::Type).is_some());
        assert!(find("PlayerPlugin", SymbolKind::Plugin).is_some());
        let build = find("build", SymbolKind::Fn).unwrap();
        assert_eq!(build.container, "PlayerPlugin");
        assert_eq!(find("new", SymbolKind::Fn).unwrap().container, "Player");
        assert_eq!(find("load", SymbolKind::Fn).unwrap().container, "Player");
        let mp = find("move_player", SymbolKind::Fn).unwrap();
        assert_eq!(mp.container, "");
        assert_eq!(mp.module, "my_game::player");
        assert_eq!(find("helper", SymbolKind::Fn).unwrap().module, "my_game::player::inner");
        assert!(find("my_macro", SymbolKind::Macro).is_some());
        assert_eq!(find("area", SymbolKind::Fn).unwrap().container, "Shape");

        let regs: Vec<(&str, &str)> = syms
            .iter()
            .filter(|s| s.kind == SymbolKind::SystemReg)
            .map(|s| (s.name.as_str(), s.container.as_str()))
            .collect();
        assert_eq!(
            regs,
            vec![
                ("move_player", "Update"),
                ("aim", "Update"),
                ("step", "FixedUpdate"),
                ("shoot", "FixedUpdate"),
                ("on_hit", "observer")
            ]
        );
        let plugins: Vec<&str> = syms.iter().filter(|s| s.kind == SymbolKind::PluginReg).map(|s| s.detail.as_str()).collect();
        assert_eq!(plugins, vec!["AudioPlugin", "crate::hud::plugin", "DefaultPlugins"]);
    }

    #[test]
    fn rhai_and_wgsl() {
        let rhai = parse("/// Called every frame.\nfn update(dt) {\n  let s = `fn not_this(`;\n}\nprivate fn helper() {}\nconst SPEED = 2.0;\n", Lang::Rhai);
        let names: Vec<_> = rhai.iter().map(|s| (s.name.as_str(), s.kind)).collect();
        assert_eq!(names, vec![("update", SymbolKind::Fn), ("helper", SymbolKind::Fn), ("SPEED", SymbolKind::Const)]);
        assert_eq!(rhai[0].doc, "Called every frame.");
        let wgsl = parse(
            "struct VertexOut {\n  @builtin(position) pos: vec4<f32>,\n};\n@group(0) @binding(0) var<uniform> globals: Globals;\n@fragment\nfn fragment(in: VertexOut) -> @location(0) vec4<f32> {}\n",
            Lang::Wgsl,
        );
        let names: Vec<_> = wgsl.iter().map(|s| (s.name.as_str(), s.kind)).collect();
        assert_eq!(names, vec![("VertexOut", SymbolKind::Struct), ("globals", SymbolKind::Static), ("fragment", SymbolKind::Fn)]);
        assert!(wgsl[2].derives.contains(&"fragment".to_string()));
    }

    fn index_of(src: &str) -> SourceIndex {
        let mut symbols = Vec::new();
        parse_file(src, Lang::Rust, 0, "my_game::player", &mut symbols);
        let mut by_name: HashMap<String, Vec<u32>> = HashMap::new();
        for (i, s) in symbols.iter().enumerate() {
            by_name.entry(s.name.clone()).or_default().push(i as u32);
        }
        let mut crate_aliases = HashMap::new();
        crate_aliases.insert("my_game".to_string(), "my_game".to_string());
        crate_aliases.insert("my_game_bin".to_string(), "my_game".to_string());
        SourceIndex { symbols, by_name, crate_aliases, ..Default::default() }
    }

    #[test]
    fn lookups() {
        let idx = index_of(RUST);
        assert_eq!(idx.find_type("my_game::player::Player<f32>").map(|s| s.line), Some(9));
        assert_eq!(idx.find_type("my_game_bin::player::Score").map(|s| s.name.as_str()), Some("Score"));
        assert!(idx.find_type("bevy_transform::components::transform::Player").is_none(), "other crates don't match");
        assert_eq!(idx.find_fn("my_game::player::move_player").map(|s| s.kind), Some(SymbolKind::Fn));
        assert_eq!(idx.find_fn("my_game::player::Player::new").map(|s| s.container.as_str()), Some("Player"));
        assert_eq!(idx.find_fn("my_game::player::inner::helper").map(|s| s.name.as_str()), Some("helper"));
        let regs = idx.find_system_registrations("my_game::player::move_player");
        assert_eq!(regs.len(), 1);
        assert_eq!(regs[0].container, "Update");
        assert_eq!(idx.find_system_registrations("my_game::physics::step<my_game::player::Player>").len(), 1);

        let s = |q: &str| idx.search(q, None, 5).iter().map(|&i| idx.symbols[i as usize].name.clone()).collect::<Vec<_>>();
        assert_eq!(s("Player")[0], "Player");
        assert_eq!(s("play")[0], "Player"); // prefix, types first
        assert!(s("mvpl").contains(&"move_player".to_string())); // fuzzy
        assert_eq!(s("Player::new"), vec!["new"]);
        assert!(idx.search("", None, 10).is_empty(), "empty query without a filter gives nothing");
        assert_eq!(idx.search("", Some(KindFilter::Resource), 10).len(), 1, "empty query + filter lists the kind");
        let comps = idx.search("P", Some(KindFilter::Component), 10);
        assert_eq!(comps.len(), 1);
    }

    #[test]
    fn walk_honours_gitignore() {
        let dir = std::env::temp_dir().join(format!("walk_ignore_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["src/gen", "vendor/dep/src", "releases/v1/src", "target/debug", "_data", "assets/scripts"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join(".gitignore"), "/vendor/\nreleases/\n*.gen.rs\n").unwrap();
        std::fs::write(dir.join("src/.gitignore"), "gen/\n").unwrap();
        for f in [
            "src/lib.rs",
            "src/x.gen.rs",
            "src/gen/out.rs",
            "vendor/dep/src/lib.rs",
            "releases/v1/src/main.rs",
            "target/debug/build.rs",
            "_data/dump.rs",
            "assets/scripts/player.rhai",
        ] {
            std::fs::write(dir.join(f), "fn a() {}\n").unwrap();
        }
        let walked = walk(std::slice::from_ref(&dir));
        let mut got: Vec<String> = walked
            .files
            .iter()
            .map(|f| f.path.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        got.sort();
        assert_eq!(got, vec!["assets/scripts/player.rhai", "src/lib.rs"], "ignored: vendor, releases, *.gen.rs, nested gen/, target, _data");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Index Bevy games on this machine (read-only) and print counts + timing.
    /// `BEVY_EDITOR_TEST_REPOS` is the folder that holds them:
    /// `cargo test --workspace --lib source_index::tests::index_user_repos -- --ignored --nocapture`
    #[test]
    #[ignore = "reads repositories on the developer's machine"]
    fn index_user_repos() {
        let Some(base) = std::env::var_os("BEVY_EDITOR_TEST_REPOS").map(PathBuf::from) else {
            println!("set BEVY_EDITOR_TEST_REPOS to the folder with the games to index");
            return;
        };
        for name in ["capture-kit-bevy", "palworld-bevy", "dungeonborne-bevy", "dmon-1-bevy", "s4league-bevy", "jade-cocoon-bevy", "dmon-1-bevy-public-v1", "jade-cocoon-bevy-public-v1"] {
            let root = base.join(name);
            if !root.is_dir() {
                continue;
            }
            let t = Instant::now();
            let walked = walk(std::slice::from_ref(&root));
            let walk_ms = t.elapsed().as_secs_f64() * 1000.0;
            let idx = SourceIndex::build_from(std::slice::from_ref(&root), walked.clone(), None, 1);
            let t2 = Instant::now();
            let again = SourceIndex::build_from(std::slice::from_ref(&root), walk(std::slice::from_ref(&root)), Some(&idx), 2);
            let incr_ms = t2.elapsed().as_secs_f64() * 1000.0;
            let count = |k: SymbolKind| idx.symbols.iter().filter(|s| s.kind == k).count();
            let comps = idx.symbols.iter().filter(|s| KindFilter::Component.matches(s)).count();
            let res = idx.symbols.iter().filter(|s| KindFilter::Resource.matches(s)).count();
            println!(
                "{name}: {} files, {} lines, {} symbols (structs {}, enums {}, fns {}, plugins {}, system regs {}, plugin regs {}, components {comps}, resources {res}); walk {walk_ms:.0} ms ({} entries), full build {:.0} ms, incremental rebuild {incr_ms:.0} ms ({} reparsed)",
                idx.stats.files,
                idx.stats.lines,
                idx.stats.symbols,
                count(SymbolKind::Struct),
                count(SymbolKind::Enum),
                count(SymbolKind::Fn),
                count(SymbolKind::Plugin),
                count(SymbolKind::SystemReg),
                count(SymbolKind::PluginReg),
                walked.walked,
                idx.stats.build_ms,
                again.stats.reparsed_files,
            );
            let t = Instant::now();
            let hits = idx.search("player", None, 50);
            println!("  search 'player': {} hits in {:.2} ms", hits.len(), t.elapsed().as_secs_f64() * 1000.0);
            for &i in hits.iter().take(3) {
                let s = &idx.symbols[i as usize];
                println!("    {} {} {}:{}", s.kind.name(), s.display_name(), idx.file(s).rel, s.line);
            }
        }
    }
}
