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
//! index, polls file modification times every few seconds and re-parses only
//! the files that changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use bevy::prelude::Resource;

/// Files larger than this are listed but not parsed.
pub const MAX_PARSE_BYTES: u64 = 2 * 1024 * 1024;
/// Stop walking after this many directory entries (protects against huge trees).
pub const MAX_WALK_ENTRIES: usize = 200_000;
/// How often the background thread checks for changed files.
pub const POLL_INTERVAL: Duration = Duration::from_secs(3);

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
// Building
// ---------------------------------------------------------------------------

/// One file found by [`walk`].
#[derive(Clone, Debug, PartialEq)]
pub struct WalkEntry {
    pub root: usize,
    pub path: PathBuf,
    pub bytes: u64,
    pub mtime: Option<SystemTime>,
}

#[derive(Clone, Debug, Default)]
pub struct WalkResult {
    pub files: Vec<WalkEntry>,
    pub walked: usize,
    pub truncated: bool,
}

fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || name.starts_with('_') || SKIP_DIRS.contains(&name)
}

/// List indexable files under the roots (sorted per root).
pub fn walk(roots: &[PathBuf]) -> WalkResult {
    let mut out = WalkResult::default();
    for (ri, root) in roots.iter().enumerate() {
        let mut stack = vec![root.clone()];
        let mut files = Vec::new();
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                out.walked += 1;
                if out.walked > MAX_WALK_ENTRIES {
                    out.truncated = true;
                    break;
                }
                let Ok(ft) = entry.file_type() else { continue };
                let path = entry.path();
                if ft.is_dir() {
                    if !skip_dir(&entry.file_name().to_string_lossy()) {
                        stack.push(path);
                    }
                } else if ft.is_file() && Lang::from_path(&path).is_indexed() {
                    let meta = entry.metadata().ok();
                    files.push(WalkEntry {
                        root: ri,
                        bytes: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                        mtime: meta.and_then(|m| m.modified().ok()),
                        path,
                    });
                }
            }
            if out.truncated {
                break;
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        out.files.extend(files);
    }
    out
}

#[derive(Clone, Debug, Default)]
struct CrateInfo {
    name: String,
    aliases: Vec<String>,
}

/// Minimal Cargo.toml reader: `[package] name`, `[lib] name`, `[[bin]] name`.
fn read_cargo_toml(path: &Path) -> Option<CrateInfo> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut section = String::new();
    let mut info = CrateInfo::default();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            section = t.trim_matches(|c| c == '[' || c == ']').trim().to_string();
            continue;
        }
        let Some(rest) = t.strip_prefix("name") else { continue };
        let Some(value) = rest.trim_start().strip_prefix('=') else { continue };
        let value = value.trim().trim_matches('"').replace('-', "_");
        match section.as_str() {
            "package" => info.name = value,
            "lib" | "bin" => info.aliases.push(value),
            _ => {}
        }
    }
    (!info.name.is_empty()).then_some(info)
}

/// Module path of a Rust file inside its crate directory (`src/a/b.rs` → `a::b`).
fn module_of(crate_dir: &Path, file: &Path) -> String {
    let Ok(rel) = file.strip_prefix(crate_dir.join("src")) else { return String::new() };
    let mut parts: Vec<String> = rel.iter().map(|p| p.to_string_lossy().to_string()).collect();
    if let Some(last) = parts.last_mut() {
        *last = last.trim_end_matches(".rs").to_string();
    }
    if parts.first().is_some_and(|p| p == "bin") {
        return String::new();
    }
    if matches!(parts.last().map(String::as_str), Some("mod" | "lib" | "main")) {
        parts.pop();
    }
    parts.join("::")
}

impl SourceIndex {
    /// Build the index synchronously (walk + parse everything).
    pub fn build(roots: &[PathBuf]) -> SourceIndex {
        let walked = walk(roots);
        Self::build_from(roots, walked, None, 1)
    }

    /// Build from a walk result, reusing parsed symbols of unchanged files from `prev`.
    pub fn build_from(roots: &[PathBuf], walked: WalkResult, prev: Option<&SourceIndex>, generation: u64) -> SourceIndex {
        let start = Instant::now();
        // Crates: every Cargo.toml with a [package].
        let mut crates: HashMap<PathBuf, CrateInfo> = HashMap::new();
        let mut crate_aliases = HashMap::new();
        for f in &walked.files {
            if f.path.file_name().is_some_and(|n| n == "Cargo.toml")
                && let Some(info) = read_cargo_toml(&f.path)
                && let Some(dir) = f.path.parent()
            {
                crate_aliases.insert(info.name.clone(), info.name.clone());
                for a in &info.aliases {
                    crate_aliases.insert(a.clone(), info.name.clone());
                }
                crates.insert(dir.to_path_buf(), info);
            }
        }
        let prev_files: HashMap<&Path, &SourceFile> =
            prev.map(|p| p.files.iter().map(|f| (f.path.as_path(), f)).collect()).unwrap_or_default();

        // Pass 1: crate, module and display path of every file.
        struct Meta {
            lang: Lang,
            crate_name: String,
            module: String,
            rel: String,
        }
        let mut metas = Vec::with_capacity(walked.files.len());
        for entry in &walked.files {
            let root = &roots[entry.root];
            let lang = Lang::from_path(&entry.path);
            let crate_dir = entry
                .path
                .ancestors()
                .skip(1)
                .take_while(|d| d.starts_with(root))
                .find(|d| crates.contains_key(*d));
            let crate_name = crate_dir.map(|d| crates[d].name.clone()).unwrap_or_default();
            let module = match (lang, crate_dir) {
                (Lang::Rust, Some(dir)) => {
                    let m = module_of(dir, &entry.path);
                    if m.is_empty() { crate_name.clone() } else { format!("{crate_name}::{m}") }
                }
                _ => crate_name.clone(),
            };
            let root_name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| root.display().to_string());
            let inner = entry.path.strip_prefix(root).unwrap_or(&entry.path).to_string_lossy().replace('\\', "/");
            let rel = format!("{root_name}/{inner}");
            metas.push(Meta { lang, crate_name, module, rel });
        }

        // Pass 2: parse new / changed files on a few threads.
        let reusable = |i: usize| {
            let entry = &walked.files[i];
            prev_files
                .get(entry.path.as_path())
                .copied()
                .filter(|p| p.mtime == entry.mtime && p.bytes == entry.bytes && p.module == metas[i].module)
        };
        let jobs: Vec<usize> =
            (0..walked.files.len()).filter(|&i| reusable(i).is_none() && walked.files[i].bytes <= MAX_PARSE_BYTES).collect();
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
        let chunk = jobs.len().div_ceil(threads).max(1);
        let mut parsed_files: HashMap<usize, (u32, bool, Vec<Symbol>)> = HashMap::new();
        std::thread::scope(|scope| {
            let handles: Vec<_> = jobs
                .chunks(chunk)
                .map(|part| {
                    let (files, metas) = (&walked.files, &metas);
                    scope.spawn(move || {
                        part.iter()
                            .map(|&i| {
                                let mut syms = Vec::new();
                                let result = match std::fs::read(&files[i].path) {
                                    Ok(bytes) => {
                                        let text = String::from_utf8_lossy(&bytes);
                                        parse_file(&text, metas[i].lang, 0, &metas[i].module, &mut syms);
                                        (text.lines().count() as u32, true)
                                    }
                                    Err(_) => (0, false),
                                };
                                (i, (result.0, result.1, syms))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            for h in handles {
                if let Ok(results) = h.join() {
                    parsed_files.extend(results);
                }
            }
        });
        let reparsed = jobs.len();

        // Pass 3: assemble.
        let mut files = Vec::with_capacity(walked.files.len());
        let mut symbols: Vec<Symbol> = Vec::new();
        let mut lines_total = 0u64;
        let reuse_list: Vec<Option<&SourceFile>> = (0..walked.files.len()).map(reusable).collect();
        for (i, (entry, meta)) in walked.files.into_iter().zip(metas).enumerate() {
            let file_idx = files.len() as u32;
            let sym_start = symbols.len() as u32;
            let (lines, parsed) = if let (Some(p), Some(prev)) = (reuse_list[i], prev) {
                symbols.extend(prev.symbols[p.symbols.start as usize..p.symbols.end as usize].iter().cloned());
                (p.lines, p.parsed)
            } else if let Some((lines, ok, syms)) = parsed_files.remove(&i) {
                symbols.extend(syms);
                (lines, ok)
            } else {
                (0, false)
            };
            for s in &mut symbols[sym_start as usize..] {
                s.file = file_idx;
            }
            lines_total += lines as u64;
            files.push(SourceFile {
                path: entry.path,
                rel: meta.rel,
                root: entry.root,
                lang: meta.lang,
                bytes: entry.bytes,
                mtime: entry.mtime,
                lines,
                crate_name: meta.crate_name,
                module: meta.module,
                parsed,
                symbols: sym_start..symbols.len() as u32,
            });
        }

        let mut by_name: HashMap<String, Vec<u32>> = HashMap::new();
        for (i, s) in symbols.iter().enumerate() {
            by_name.entry(s.name.clone()).or_default().push(i as u32);
        }
        let stats = IndexStats {
            files: files.len(),
            lines: lines_total,
            symbols: symbols.len(),
            reparsed_files: reparsed,
            build_ms: start.elapsed().as_secs_f64() * 1000.0,
            walked_entries: walked.walked,
            truncated: walked.truncated,
        };
        SourceIndex { roots: roots.to_vec(), files, symbols, by_name, crate_aliases, stats, generation }
    }

    /// Same file list (paths, sizes, modification times) as a fresh walk?
    pub fn same_files(&self, walked: &WalkResult) -> bool {
        self.files.len() == walked.files.len()
            && self
                .files
                .iter()
                .zip(&walked.files)
                .all(|(a, b)| a.path == b.path && a.bytes == b.bytes && a.mtime == b.mtime)
    }

    pub fn file(&self, s: &Symbol) -> &SourceFile {
        &self.files[s.file as usize]
    }

    pub fn file_symbols(&self, file: usize) -> &[Symbol] {
        let r = &self.files[file].symbols;
        &self.symbols[r.start as usize..r.end as usize]
    }

    pub fn file_index(&self, path: &Path) -> Option<usize> {
        self.files.iter().position(|f| f.path == path)
    }

    /// Resolve a user-supplied path: absolute, relative to a root, `<root name>/…`
    /// as shown in the index, or a unique path suffix (`player.rs`, `src/player.rs`).
    pub fn resolve_path(&self, path: &str) -> Option<PathBuf> {
        let norm = path.trim().replace('\\', "/");
        let p = PathBuf::from(&norm);
        if p.is_absolute() {
            return Some(p);
        }
        for root in &self.roots {
            let candidate = root.join(norm.replace('/', std::path::MAIN_SEPARATOR_STR));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if let Some(f) = self.files.iter().find(|f| f.rel == norm) {
            return Some(f.path.clone());
        }
        let suffix = format!("/{}", norm.trim_start_matches("./"));
        let matches: Vec<&SourceFile> = self.files.iter().filter(|f| f.rel.ends_with(&suffix)).collect();
        if matches.len() == 1 { Some(matches[0].path.clone()) } else { None }
    }

    /// Is the path inside one of the indexed roots?
    pub fn contains_path(&self, path: &Path) -> bool {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let path = canon(path);
        self.roots.iter().any(|r| path.starts_with(canon(r)))
    }

    /// Symbol search: exact name > case-insensitive exact > prefix > substring > fuzzy
    /// subsequence; ties broken by kind (types first). `Type::name` queries match
    /// the container / module too. An empty query with a filter lists every symbol of that kind.
    pub fn search(&self, query: &str, filter: Option<KindFilter>, limit: usize) -> Vec<u32> {
        let query = query.trim();
        if query.is_empty() && filter.is_none() {
            return Vec::new();
        }
        let (qualifier, name_q) = match query.rsplit_once("::") {
            Some((q, n)) => (Some(q.to_ascii_lowercase()), n),
            None => (None, query),
        };
        let lower = name_q.to_ascii_lowercase();
        let mut hits: Vec<(u8, u8, usize, u32)> = Vec::new();
        for (i, s) in self.symbols.iter().enumerate() {
            if let Some(f) = filter
                && !f.matches(s)
            {
                continue;
            }
            if let Some(q) = &qualifier {
                let c = s.container.to_ascii_lowercase();
                let m = s.module.to_ascii_lowercase();
                if !(c.ends_with(q.as_str()) || m.ends_with(q.as_str()) || format!("{m}::{c}").ends_with(q.as_str())) {
                    continue;
                }
            }
            let score = if lower.is_empty() {
                3
            } else if s.name == name_q {
                0
            } else if s.name_lower == lower {
                1
            } else if s.name_lower.starts_with(&lower) {
                2
            } else if s.name_lower.contains(&lower) {
                3
            } else if lower.len() >= 2 && is_subsequence(&s.name_lower, &lower) {
                4
            } else {
                continue;
            };
            hits.push((score, s.kind.rank(), s.name.len(), i as u32));
        }
        hits.sort_unstable();
        hits.truncate(limit);
        hits.into_iter().map(|h| h.3).collect()
    }

    /// The canonical crate name for a crate (or lib / bin alias) in the index.
    fn known_crate(&self, name: &str) -> Option<&str> {
        self.crate_aliases.get(name).map(String::as_str)
    }

    /// Best symbol for a Rust type / fn path (`my_game::player::Player`, generics allowed),
    /// among symbols whose kind passes `accept`. Types from crates outside the index
    /// (bevy, std …) give `None`.
    fn find_path(&self, path: &str, accept: impl Fn(SymbolKind) -> bool) -> Option<&Symbol> {
        let base = strip_generics(path.trim().trim_start_matches('&'));
        let segs: Vec<&str> = base.split("::").filter(|s| !s.is_empty()).collect();
        let (&name, _) = segs.split_last()?;
        let candidates = self.by_name.get(name)?;
        let krate = (segs.len() > 1).then(|| segs[0]);
        let known = krate.and_then(|k| self.known_crate(k));
        let tail: &[&str] = if segs.len() > 1 { &segs[1..] } else { &segs[..] };
        let mut best: Option<(usize, &Symbol)> = None;
        for &i in candidates {
            let s = &self.symbols[i as usize];
            if !accept(s.kind) {
                continue;
            }
            let same_crate = known.is_some_and(|k| s.crate_name() == k);
            if known.is_some() && !same_crate {
                continue;
            }
            let sp = s.path_segments();
            let common = sp.iter().rev().zip(tail.iter().rev()).take_while(|(a, b)| a == b).count();
            if krate.is_some() && known.is_none() && common < tail.len() {
                // Unknown crate (e.g. a renamed binary): only accept an exact module match.
                continue;
            }
            let score = common * 2 + usize::from(same_crate);
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, s));
            }
        }
        best.map(|(_, s)| s)
    }

    /// The struct / enum / type alias / trait for a type path (component, resource, state …).
    pub fn find_type(&self, type_path: &str) -> Option<&Symbol> {
        self.find_path(type_path, SymbolKind::is_type_def)
    }

    /// The fn definition for a system name (`my_game::player::move_player`).
    pub fn find_fn(&self, system_path: &str) -> Option<&Symbol> {
        self.find_path(system_path, |k| k == SymbolKind::Fn)
    }

    /// `add_systems` / `add_observer` lines that register the system with this path.
    pub fn find_system_registrations(&self, system_path: &str) -> Vec<&Symbol> {
        let base = strip_generics(system_path.trim());
        let segs: Vec<&str> = base.split("::").collect();
        let Some(&name) = segs.last() else { return Vec::new() };
        let krate = (segs.len() > 1).then(|| segs[0]).and_then(|k| self.known_crate(k));
        let mut out: Vec<&Symbol> = self
            .by_name
            .get(name)
            .into_iter()
            .flatten()
            .map(|&i| &self.symbols[i as usize])
            .filter(|s| s.kind == SymbolKind::SystemReg)
            .filter(|s| krate.is_none_or(|k| s.crate_name() == k))
            .filter(|s| {
                // `a::b::name` as written must agree with the system's module path.
                let written: Vec<&str> =
                    s.detail.split("::").filter(|p| !matches!(*p, "crate" | "self" | "super" | "Self")).collect();
                written.len() <= 1 || segs.ends_with(&written)
            })
            .collect();
        out.sort_by_key(|s| (s.file, s.line));
        out
    }
}

fn strip_generics(s: &str) -> &str {
    s.split('<').next().unwrap_or(s).trim()
}

fn is_subsequence(hay: &str, needle: &str) -> bool {
    let mut it = hay.bytes();
    needle.bytes().all(|c| it.any(|h| h == c))
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lex {
    Code,
    Block(u32),
    Str,
    RawStr(u8),
    Backtick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContainerKind {
    Impl,
    Trait,
    Mod,
}

#[derive(Clone, Debug)]
struct Container {
    depth: i32,
    name: String,
    kind: ContainerKind,
}

struct Parser<'a> {
    lang: Lang,
    file: u32,
    file_module: &'a str,
    out: &'a mut Vec<Symbol>,
    docs: Vec<String>,
    tags: Vec<String>,
    attr: String,
    attr_depth: i32,
    lex: Lex,
    depth: i32,
    stack: Vec<Container>,
    pending: Option<Container>,
}

/// Parse one file's text and append its symbols.
pub fn parse_file(text: &str, lang: Lang, file: u32, module: &str, out: &mut Vec<Symbol>) {
    if !matches!(lang, Lang::Rust | Lang::Rhai | Lang::Wgsl) {
        return;
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut p = Parser {
        lang,
        file,
        file_module: module,
        out,
        docs: Vec::new(),
        tags: Vec::new(),
        attr: String::new(),
        attr_depth: 0,
        lex: Lex::Code,
        depth: 0,
        stack: Vec::new(),
        pending: None,
    };
    for (i, line) in lines.iter().enumerate() {
        if p.lex == Lex::Code {
            p.analyze(line, i, &lines);
        }
        p.scan(line);
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Leading identifier of `s` (after optional `r#`), and the rest.
fn ident(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    let s = s.strip_prefix("r#").unwrap_or(s);
    let end = s.bytes().position(|b| !is_ident_byte(b)).unwrap_or(s.len());
    (&s[..end], &s[end..])
}

/// Index just past the bracket that closes the one at `s[0]` (`(`, `[`, `{` or `<`).
fn matching_close(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let (open, close) = match bytes.first()? {
        b'(' => (b'(', b')'),
        b'[' => (b'[', b']'),
        b'{' => (b'{', b'}'),
        b'<' => (b'<', b'>'),
        _ => return None,
    };
    let mut depth = 0i32;
    let mut in_str = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 1;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == open {
            depth += 1;
        } else if b == close && !(close == b'>' && i > 0 && bytes[i - 1] == b'-') {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// Split at top-level commas (respecting (), [], {}, turbofish `::<>`, strings and closures' bodies).
fn split_top(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut angle = 0i32;
    let mut in_str = false;
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 1;
            } else if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                b'<' if i >= 2 && &bytes[i - 2..i] == b"::" => angle += 1,
                b'<' if angle > 0 => angle += 1,
                b'>' if angle > 0 => angle -= 1,
                b',' if depth == 0 && angle == 0 => {
                    parts.push(&s[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if start < s.len() {
        parts.push(&s[start..]);
    }
    parts.into_iter().filter(|p| !p.trim().is_empty()).collect()
}

/// The leading `a::b::c` path of an expression (turbofish generics skipped).
fn leading_path(e: &str) -> (String, &str) {
    let mut out = String::new();
    let mut rest = e.trim_start();
    loop {
        let (id, after) = ident(rest);
        if id.is_empty() {
            break;
        }
        out.push_str(id);
        rest = after;
        if let Some(after_colons) = rest.strip_prefix("::") {
            if after_colons.starts_with('<') {
                let Some(end) = matching_close(after_colons) else { break };
                rest = &after_colons[end..];
                if !rest.starts_with("::") {
                    break;
                }
                rest = &rest[2..];
            } else {
                rest = after_colons;
            }
            out.push_str("::");
        } else {
            break;
        }
    }
    (out.trim_end_matches("::").to_string(), rest)
}

/// System fn paths named by one `add_systems` element (tuples are flattened).
fn collect_systems(elem: &str, out: &mut Vec<String>) {
    let e = elem.trim();
    if e.starts_with('(') {
        if let Some(end) = matching_close(e) {
            for sub in split_top(&e[1..end - 1]) {
                collect_systems(sub, out);
            }
        }
        return;
    }
    if e.starts_with('|') || e.starts_with("move ") || e.starts_with("move|") {
        return; // closure
    }
    let (path, _) = leading_path(e);
    if !path.is_empty() && path.bytes().next().is_some_and(|b| !b.is_ascii_digit()) {
        out.push(path);
    }
}

/// Plugin paths named by one `add_plugins` element (`Foo`, `Foo::default()`, `a::plugin`, `DefaultPlugins.set(..)`).
fn collect_plugins(elem: &str, out: &mut Vec<String>) {
    let e = elem.trim();
    if e.starts_with('(') {
        if let Some(end) = matching_close(e) {
            for sub in split_top(&e[1..end - 1]) {
                collect_plugins(sub, out);
            }
        }
        return;
    }
    let (mut path, rest) = leading_path(e);
    if rest.trim_start().starts_with('(')
        && let Some((head, last)) = path.rsplit_once("::")
        && last.starts_with(|c: char| c.is_ascii_lowercase())
        && head.rsplit("::").next().is_some_and(|t| t.starts_with(|c: char| c.is_ascii_uppercase()))
    {
        path = head.to_string(); // `Foo::default()`, `Foo::new(..)`
    }
    if !path.is_empty() {
        out.push(path);
    }
}

fn shorten(s: &str, max: usize) -> String {
    let s = s.trim().trim_end_matches('{').trim_end();
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

impl Parser<'_> {
    fn module(&self) -> String {
        let mut m = self.file_module.to_string();
        for c in &self.stack {
            if c.kind == ContainerKind::Mod {
                if !m.is_empty() {
                    m.push_str("::");
                }
                m.push_str(&c.name);
            }
        }
        m
    }

    fn container(&self) -> String {
        self.stack
            .iter()
            .rev()
            .find(|c| c.kind != ContainerKind::Mod)
            .map(|c| c.name.clone())
            .unwrap_or_default()
    }

    fn push(&mut self, name: &str, kind: SymbolKind, line: usize, container: String, detail: String, with_docs: bool) {
        if name.is_empty() || name == "_" {
            return;
        }
        let doc = if with_docs {
            let mut d = self.docs.join("\n");
            if d.len() > 2000 {
                d = shorten(&d, 2000);
            }
            d
        } else {
            String::new()
        };
        let derives = if with_docs { self.tags.clone() } else { Vec::new() };
        let module = self.module();
        self.out.push(Symbol {
            name: name.to_string(),
            name_lower: name.to_ascii_lowercase(),
            kind,
            file: self.file,
            line: line as u32 + 1,
            doc,
            derives,
            container,
            module,
            detail,
        });
    }

    fn clear_pending_meta(&mut self) {
        self.docs.clear();
        self.tags.clear();
    }

    /// Analyze one line that starts in code (not inside a string / block comment).
    fn analyze(&mut self, line: &str, idx: usize, lines: &[&str]) {
        let t = line.trim();
        if self.attr_depth > 0 {
            self.attr.push(' ');
            self.attr.push_str(t);
            self.attr_depth += bracket_balance(t);
            if self.attr_depth <= 0 {
                self.attr_depth = 0;
                let a = std::mem::take(&mut self.attr);
                self.finish_attr(&a);
            }
            return;
        }
        self.analyze_text(t, idx, lines, line);
    }

    fn analyze_text(&mut self, t: &str, idx: usize, lines: &[&str], full_line: &str) {
        if t.is_empty() {
            return;
        }
        if let Some(doc) = t.strip_prefix("///")
            && !doc.starts_with('/')
        {
            self.docs.push(doc.strip_prefix(' ').unwrap_or(doc).to_string());
            return;
        }
        if t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
            return;
        }
        if self.lang == Lang::Rust && (t.starts_with("#[") || t.starts_with("#![")) {
            let body = t.trim_start_matches('#').trim_start_matches('!');
            match matching_close(body) {
                Some(end) => {
                    let attr_len = t.len() - body.len() + end;
                    self.finish_attr(&t[..attr_len]);
                    let rest = t[attr_len..].trim();
                    if !rest.is_empty() {
                        self.analyze_text(rest, idx, lines, full_line);
                    }
                }
                None => {
                    self.attr = t.to_string();
                    self.attr_depth = bracket_balance(t).max(1);
                }
            }
            return;
        }
        let mut t = t;
        if self.lang == Lang::Wgsl {
            while let Some(rest) = t.strip_prefix('@') {
                let (id, after) = ident(rest);
                self.tags.push(id.to_string());
                t = after.trim_start();
                if t.starts_with('(')
                    && let Some(end) = matching_close(t)
                {
                    t = t[end..].trim_start();
                }
            }
            if t.is_empty() {
                return;
            }
        }
        let declared = match self.lang {
            Lang::Rust => self.rust_decl(t, idx),
            Lang::Rhai => self.rhai_decl(t, idx),
            Lang::Wgsl => self.wgsl_decl(t, idx),
            _ => false,
        };
        if !declared {
            self.clear_pending_meta();
        }
        if self.lang == Lang::Rust {
            self.registrations(full_line, idx, lines);
        }
    }

    fn finish_attr(&mut self, attr: &str) {
        let mut rest = attr;
        while let Some(pos) = rest.find("derive(") {
            let open = &rest[pos + "derive".len()..];
            let Some(end) = matching_close(open) else { break };
            for item in split_top(&open[1..end - 1]) {
                let name = item.trim().rsplit("::").next().unwrap_or("").trim();
                if !name.is_empty() {
                    self.tags.push(name.to_string());
                }
            }
            rest = &open[end..];
        }
    }

    fn rust_decl(&mut self, t: &str, idx: usize) -> bool {
        let detail = shorten(t, 160);
        let mut rest = t;
        if let Some(after) = rest.strip_prefix("pub")
            && !after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
        {
            rest = after.trim_start();
            if rest.starts_with('(')
                && let Some(end) = matching_close(rest)
            {
                rest = rest[end..].trim_start();
            }
        }
        loop {
            let (word, after) = ident(rest);
            match word {
                "async" | "unsafe" | "default" | "auto" => rest = after,
                "extern" => {
                    let a = after.trim_start();
                    if let Some(s) = a.strip_prefix('"') {
                        rest = s.find('"').map(|e| &s[e + 1..]).unwrap_or("");
                    } else if a.starts_with("crate") || a.starts_with('{') {
                        return false;
                    } else {
                        rest = a;
                    }
                }
                "const" => {
                    let (next, _) = ident(after);
                    if matches!(next, "fn" | "unsafe" | "async" | "extern") {
                        rest = after;
                    } else {
                        let (name, _) = ident(after);
                        let container = self.container();
                        self.push(name, SymbolKind::Const, idx, container, detail, true);
                        return true;
                    }
                }
                "fn" => {
                    let (name, _) = ident(after);
                    let container = self.container();
                    self.push(name, SymbolKind::Fn, idx, container, detail, true);
                    self.clear_pending_meta();
                    return true;
                }
                "struct" | "union" | "enum" | "trait" | "type" | "mod" | "static" => {
                    let mut a = after;
                    if word == "static" {
                        let (m, rest_m) = ident(a);
                        if m == "mut" {
                            a = rest_m;
                        }
                    }
                    let (name, _) = ident(a);
                    if name.is_empty() {
                        return false;
                    }
                    let kind = match word {
                        "struct" | "union" => SymbolKind::Struct,
                        "enum" => SymbolKind::Enum,
                        "trait" => SymbolKind::Trait,
                        "type" => SymbolKind::Type,
                        "mod" => SymbolKind::Mod,
                        _ => SymbolKind::Static,
                    };
                    let container = if matches!(kind, SymbolKind::Type) { self.container() } else { String::new() };
                    self.push(name, kind, idx, container, detail, true);
                    match kind {
                        SymbolKind::Trait => {
                            self.pending = Some(Container { depth: 0, name: name.to_string(), kind: ContainerKind::Trait })
                        }
                        SymbolKind::Mod => {
                            self.pending = Some(Container { depth: 0, name: name.to_string(), kind: ContainerKind::Mod })
                        }
                        _ => {}
                    }
                    self.clear_pending_meta();
                    return true;
                }
                "macro_rules" => {
                    let (name, _) = ident(after.trim_start().trim_start_matches('!'));
                    self.push(name, SymbolKind::Macro, idx, String::new(), detail, true);
                    self.clear_pending_meta();
                    return true;
                }
                "impl" => {
                    self.rust_impl(after, idx, detail);
                    self.clear_pending_meta();
                    return true;
                }
                _ => return false,
            }
        }
    }

    fn rust_impl(&mut self, after: &str, idx: usize, detail: String) {
        let mut s = after.trim_start();
        if s.starts_with('<')
            && let Some(end) = matching_close(s)
        {
            s = s[end..].trim_start();
        }
        let head = s.split('{').next().unwrap_or(s);
        let head = head.split(" where").next().unwrap_or(head).trim();
        // Top-level " for " (outside generics).
        let mut depth = 0i32;
        let bytes = head.as_bytes();
        let mut split = None;
        for i in 0..bytes.len() {
            match bytes[i] {
                b'<' => depth += 1,
                b'>' => depth -= 1,
                b' ' if depth == 0 && head[i..].starts_with(" for ") => {
                    split = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let base = |ty: &str| -> String {
            let ty = ty.trim().trim_start_matches('&').trim_start_matches('!');
            let ty = ty.strip_prefix("mut ").unwrap_or(ty);
            let ty = ty.strip_prefix("dyn ").unwrap_or(ty);
            strip_generics(ty).rsplit("::").next().unwrap_or("").trim().to_string()
        };
        let (trait_name, ty) = match split {
            Some(i) => (base(&head[..i]), base(&head[i + 5..])),
            None => (String::new(), base(head)),
        };
        if ty.is_empty() {
            return;
        }
        if trait_name == "Plugin" {
            self.push(&ty, SymbolKind::Plugin, idx, String::new(), detail, true);
        } else {
            self.push(&ty, SymbolKind::Impl, idx, trait_name, detail, false);
        }
        self.pending = Some(Container { depth: 0, name: ty, kind: ContainerKind::Impl });
    }

    fn rhai_decl(&mut self, t: &str, idx: usize) -> bool {
        let detail = shorten(t, 160);
        let rest = t.strip_prefix("private ").unwrap_or(t);
        let (word, after) = ident(rest);
        match word {
            "fn" => {
                let (name, _) = ident(after);
                self.push(name, SymbolKind::Fn, idx, String::new(), detail, true);
            }
            "const" if self.depth == 0 => {
                let (name, _) = ident(after);
                self.push(name, SymbolKind::Const, idx, String::new(), detail, true);
            }
            _ => return false,
        }
        self.clear_pending_meta();
        true
    }

    fn wgsl_decl(&mut self, t: &str, idx: usize) -> bool {
        let detail = shorten(t, 160);
        let (word, mut after) = ident(t);
        let kind = match word {
            "fn" => SymbolKind::Fn,
            "struct" => SymbolKind::Struct,
            "alias" => SymbolKind::Type,
            "const" | "override" if self.depth == 0 => SymbolKind::Const,
            "var" if self.depth == 0 => {
                let a = after.trim_start();
                if a.starts_with('<')
                    && let Some(end) = matching_close(a)
                {
                    after = &a[end..];
                }
                SymbolKind::Static
            }
            _ => return false,
        };
        let (name, _) = ident(after);
        self.push(name, kind, idx, String::new(), detail, true);
        self.clear_pending_meta();
        true
    }

    /// `.add_systems(..)`, `.add_observer(..)` and `.add_plugins(..)` calls starting on this line.
    fn registrations(&mut self, line: &str, idx: usize, lines: &[&str]) {
        for (needle, kind) in [
            ("add_systems(", SymbolKind::SystemReg),
            ("add_observer(", SymbolKind::SystemReg),
            ("add_plugins(", SymbolKind::PluginReg),
        ] {
            let mut from = 0;
            while let Some(pos) = line[from..].find(needle) {
                let at = from + pos;
                from = at + needle.len();
                let before = line[..at].trim_end();
                if !before.ends_with('.') {
                    continue; // a definition (`fn add_systems(`) or something else
                }
                if line[..at].contains("//") {
                    continue;
                }
                let Some(args) = capture_call(line, at + needle.len() - 1, idx, lines) else { continue };
                let parts = split_top(&args);
                let mut names = Vec::new();
                let container;
                match (needle, kind) {
                    ("add_systems(", _) => {
                        let Some((sched, rest)) = parts.split_first() else { continue };
                        container = sched.split_whitespace().collect::<Vec<_>>().join(" ");
                        for p in rest {
                            collect_systems(p, &mut names);
                        }
                    }
                    ("add_observer(", _) => {
                        container = "observer".to_string();
                        for p in &parts {
                            collect_systems(p, &mut names);
                        }
                    }
                    _ => {
                        container = String::new();
                        for p in &parts {
                            collect_plugins(p, &mut names);
                        }
                    }
                }
                for path in names {
                    let name = path.rsplit("::").next().unwrap_or(&path).to_string();
                    let module = self.module();
                    self.out.push(Symbol {
                        name_lower: name.to_ascii_lowercase(),
                        name,
                        kind,
                        file: self.file,
                        line: idx as u32 + 1,
                        doc: String::new(),
                        derives: Vec::new(),
                        container: container.clone(),
                        module,
                        detail: path,
                    });
                }
            }
        }
    }

    /// Track strings, comments and braces through one line.
    fn scan(&mut self, line: &str) {
        let b = line.as_bytes();
        let n = b.len();
        let mut i = 0;
        while i < n {
            let c = b[i];
            match self.lex {
                Lex::Code => match c {
                    b'/' if i + 1 < n && b[i + 1] == b'/' => return,
                    b'/' if i + 1 < n && b[i + 1] == b'*' => {
                        self.lex = Lex::Block(1);
                        i += 1;
                    }
                    b'"' => self.lex = Lex::Str,
                    b'`' if self.lang == Lang::Rhai => self.lex = Lex::Backtick,
                    b'r' if self.lang == Lang::Rust
                        && (i == 0 || !is_ident_byte(b[i - 1]) || (b[i - 1] == b'b' && (i < 2 || !is_ident_byte(b[i - 2])))) =>
                    {
                        let mut j = i + 1;
                        while j < n && b[j] == b'#' {
                            j += 1;
                        }
                        if j < n && b[j] == b'"' {
                            self.lex = Lex::RawStr((j - i - 1) as u8);
                            i = j;
                        }
                    }
                    b'\'' if self.lang == Lang::Rust || self.lang == Lang::Rhai => {
                        // Char literal ('x', '\n', '\u{1F600}') or lifetime ('a).
                        if i + 1 < n && b[i + 1] == b'\\' {
                            if let Some(end) = b[i + 2..].iter().position(|&x| x == b'\'') {
                                i += 2 + end;
                            }
                        } else if let Some(len) = line[i + 1..].chars().next().map(|ch| ch.len_utf8())
                            && i + 1 + len < n
                            && b[i + 1 + len] == b'\''
                        {
                            i += 1 + len;
                        }
                    }
                    b'{' => {
                        self.depth += 1;
                        if let Some(mut c) = self.pending.take() {
                            c.depth = self.depth;
                            self.stack.push(c);
                        }
                    }
                    b'}' => {
                        if self.stack.last().is_some_and(|c| c.depth == self.depth) {
                            self.stack.pop();
                        }
                        self.depth -= 1;
                    }
                    b';' => self.pending = None,
                    _ => {}
                },
                Lex::Block(d) => {
                    if c == b'*' && i + 1 < n && b[i + 1] == b'/' {
                        self.lex = if d <= 1 { Lex::Code } else { Lex::Block(d - 1) };
                        i += 1;
                    } else if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
                        self.lex = Lex::Block(d + 1);
                        i += 1;
                    }
                }
                Lex::Str => {
                    if c == b'\\' {
                        i += 1;
                    } else if c == b'"' {
                        self.lex = Lex::Code;
                    }
                }
                Lex::RawStr(h) => {
                    if c == b'"' && b[i + 1..].iter().take(h as usize).filter(|&&x| x == b'#').count() == h as usize {
                        self.lex = Lex::Code;
                        i += h as usize;
                    }
                }
                Lex::Backtick => {
                    if c == b'`' {
                        self.lex = Lex::Code;
                    }
                }
            }
            i += 1;
        }
    }
}

/// `[`/`]` balance of an attribute line (strings ignored).
fn bracket_balance(t: &str) -> i32 {
    let mut d = 0;
    let mut in_str = false;
    let mut esc = false;
    for b in t.bytes() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'[' => d += 1,
            b']' => d -= 1,
            _ => {}
        }
    }
    d
}

/// The text between the `(` at `line[open]` and its matching `)`, possibly spanning
/// following lines (at most 300). Line comments are dropped.
fn capture_call(line: &str, open: usize, idx: usize, lines: &[&str]) -> Option<String> {
    let mut out = String::new();
    let mut depth = 0i32;
    let mut in_str = false;
    for (k, l) in lines.iter().enumerate().skip(idx).take(300) {
        let text = if k == idx { &line[open..] } else { l };
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if in_str {
                if c == b'\\' {
                    i += 1;
                } else if c == b'"' {
                    in_str = false;
                }
            } else {
                match c {
                    b'"' => in_str = true,
                    b'/' if i + 1 < b.len() && b[i + 1] == b'/' => break,
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            // Drop the leading '('.
                            return Some(out[1..].to_string());
                        }
                    }
                    _ => {}
                }
            }
            let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            out.push_str(&text[i..i + ch_len]);
            i += ch_len;
        }
        out.push('\n');
    }
    None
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
// Background indexer
// ---------------------------------------------------------------------------

struct Shared {
    roots: Mutex<Vec<PathBuf>>,
    index: Mutex<Option<Arc<SourceIndex>>>,
    refresh: AtomicBool,
    building: AtomicBool,
    generation: AtomicU64,
}

/// Owns the background indexing thread. Cheap to clone; the thread stops when
/// the last clone is dropped.
#[derive(Resource, Clone)]
pub struct SourceIndexer {
    shared: Arc<Shared>,
}

impl SourceIndexer {
    /// Start indexing `roots` on a background thread.
    pub fn start(roots: Vec<PathBuf>) -> Self {
        let shared = Arc::new(Shared {
            roots: Mutex::new(roots),
            index: Mutex::new(None),
            refresh: AtomicBool::new(true),
            building: AtomicBool::new(true),
            generation: AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&shared);
        let _ = std::thread::Builder::new().name("source-indexer".into()).spawn(move || indexer_thread(weak));
        Self { shared }
    }

    /// The latest index (None until the first build finished).
    pub fn index(&self) -> Option<Arc<SourceIndex>> {
        self.shared.index.lock().ok()?.clone()
    }

    /// Wait up to `timeout` for the first index.
    pub fn wait_for_index(&self, timeout: Duration) -> Option<Arc<SourceIndex>> {
        let start = Instant::now();
        loop {
            if let Some(i) = self.index() {
                return Some(i);
            }
            if start.elapsed() >= timeout {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Re-walk and re-parse everything now.
    pub fn request_refresh(&self) {
        self.shared.refresh.store(true, Ordering::Relaxed);
    }

    pub fn is_building(&self) -> bool {
        self.shared.building.load(Ordering::Relaxed)
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        self.shared.roots.lock().map(|r| r.clone()).unwrap_or_default()
    }

    /// Replace the indexed roots (triggers a full rebuild).
    pub fn set_roots(&self, roots: Vec<PathBuf>) {
        if let Ok(mut r) = self.shared.roots.lock() {
            *r = roots;
        }
        self.request_refresh();
    }
}

fn indexer_thread(weak: std::sync::Weak<Shared>) {
    let mut last_walk: Option<Instant> = None;
    loop {
        let Some(shared) = weak.upgrade() else { return };
        let force = shared.refresh.swap(false, Ordering::Relaxed);
        if force || last_walk.is_none_or(|t| t.elapsed() >= POLL_INTERVAL) {
            last_walk = Some(Instant::now());
            let roots = shared.roots.lock().map(|r| r.clone()).unwrap_or_default();
            let walked = walk(&roots);
            let prev = shared.index.lock().ok().and_then(|i| i.clone());
            let changed = force || prev.as_ref().is_none_or(|p| p.roots != roots || !p.same_files(&walked));
            if changed {
                shared.building.store(true, Ordering::Relaxed);
                let generation = shared.generation.fetch_add(1, Ordering::Relaxed) + 1;
                let reuse = if force { None } else { prev.as_deref().filter(|p| p.roots == roots) };
                let index = SourceIndex::build_from(&roots, walked, reuse, generation);
                bevy::log::debug!(
                    "source index: {} files, {} lines, {} symbols in {:.0} ms ({} parsed)",
                    index.stats.files,
                    index.stats.lines,
                    index.stats.symbols,
                    index.stats.build_ms,
                    index.stats.reparsed_files
                );
                if let Ok(mut slot) = shared.index.lock() {
                    *slot = Some(Arc::new(index));
                }
            }
            shared.building.store(false, Ordering::Relaxed);
        }
        drop(shared);
        std::thread::sleep(Duration::from_millis(200));
    }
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

    /// Index the user's Bevy games (read-only) and print counts + timing:
    /// `cargo test -p editor --lib source_index::tests::index_user_repos -- --ignored --nocapture`
    #[test]
    #[ignore = "reads repositories on the developer's machine"]
    fn index_user_repos() {
        let base = PathBuf::from("C:/Users/ufodr/Desktop/Projects/Rust_Bevy");
        for name in ["capture-kit-bevy", "palworld-bevy", "dungeonborne-bevy", "dmon-1-bevy", "s4league-bevy", "jade-cocoon-bevy"] {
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
