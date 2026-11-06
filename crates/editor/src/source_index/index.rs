//! Walking the roots (crates, modules) and building / querying the index:
//! symbol search, files, lookups by type path.

use super::*;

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

pub(super) fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || name.starts_with('_') || SKIP_DIRS.contains(&name)
}

/// List indexable files under the roots (sorted per root). Folders the
/// project ignores are left out like git does (`.gitignore`, `.ignore`,
/// `.git/info/exclude`; also outside a git checkout), plus [`skip_dir`]'s
/// hidden / `_`-prefixed / build folders.
pub fn walk(roots: &[PathBuf]) -> WalkResult {
    let mut out = WalkResult::default();
    for (ri, root) in roots.iter().enumerate() {
        let mut files = Vec::new();
        let walker = ignore::WalkBuilder::new(root)
            .hidden(true)
            .git_global(false)
            .require_git(false)
            .filter_entry(|e| !(e.depth() > 0 && e.file_type().is_some_and(|t| t.is_dir()) && skip_dir(&e.file_name().to_string_lossy())))
            .build();
        for entry in walker.flatten() {
            out.walked += 1;
            if out.walked > MAX_WALK_ENTRIES {
                out.truncated = true;
                break;
            }
            if !entry.file_type().is_some_and(|t| t.is_file()) || !Lang::from_path(entry.path()).is_indexed() {
                continue;
            }
            let meta = entry.metadata().ok();
            files.push(WalkEntry {
                root: ri,
                bytes: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                mtime: meta.and_then(|m| m.modified().ok()),
                path: entry.into_path(),
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        out.files.extend(files);
        if out.truncated {
            break;
        }
    }
    out
}

#[derive(Clone, Debug, Default)]
pub(super) struct CrateInfo {
    name: String,
    aliases: Vec<String>,
}

/// Minimal Cargo.toml reader: `[package] name`, `[lib] name`, `[[bin]] name`.
pub(super) fn read_cargo_toml(path: &Path) -> Option<CrateInfo> {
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
pub(super) fn module_of(crate_dir: &Path, file: &Path) -> String {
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

    /// Declarations named `name` (symbol indices), best first: in file `from`,
    /// then in its crate, then elsewhere; types before fns before the rest.
    /// Registrations are left out, and `impl` blocks unless nothing else has
    /// the name (Go to Definition in the Code tab).
    pub fn definitions(&self, name: &str, from: Option<usize>) -> Vec<u32> {
        let krate = from.and_then(|f| self.files.get(f)).map(|f| f.crate_name.as_str()).filter(|c| !c.is_empty());
        let rank = |k: SymbolKind| match k {
            SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Trait | SymbolKind::Type => 0u8,
            SymbolKind::Fn => 1,
            SymbolKind::Const | SymbolKind::Static => 2,
            SymbolKind::Mod | SymbolKind::Macro => 3,
            SymbolKind::Impl | SymbolKind::Plugin => 4,
            SymbolKind::SystemReg | SymbolKind::PluginReg => 9,
        };
        let mut hits: Vec<(bool, bool, u8, u32)> = self
            .symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| s.name == name && rank(s.kind) < 9)
            .map(|(i, s)| {
                let file = &self.files[s.file as usize];
                (Some(s.file as usize) != from, krate.is_none_or(|c| file.crate_name != c), rank(s.kind), i as u32)
            })
            .collect();
        if hits.iter().any(|h| h.2 < 4) {
            hits.retain(|h| h.2 < 4);
        }
        hits.sort();
        hits.into_iter().map(|h| h.3).collect()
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

pub(super) fn strip_generics(s: &str) -> &str {
    s.split('<').next().unwrap_or(s).trim()
}

pub(super) fn is_subsequence(hay: &str, needle: &str) -> bool {
    let mut it = hay.bytes();
    needle.bytes().all(|c| it.any(|h| h == c))
}
