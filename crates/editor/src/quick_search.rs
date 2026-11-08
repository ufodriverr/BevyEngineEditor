//! Search everything (Ctrl+K, `editor.search`): scene objects, asset files,
//! code symbols and editor commands in one ranked list.
//!
//! Ranking: exact > prefix > word prefix > substring > fuzzy subsequence,
//! leading icons ignored; ties go to commands, then objects, assets, code.
//! Among code symbols: test files last, then types and plugins before
//! functions before the rest, then the exact case of the query, then shorter.
//! A prefix narrows the search: `>` commands, `o:` objects, `a:` assets,
//! `c:` code. The asset file list is cached and refreshed at most every few
//! seconds; code comes from the source index.

use std::path::{Path, PathBuf};

use bevy::prelude::*;

use crate::source_index::{SourceIndex, SymbolKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Command,
    Object,
    Asset,
    Code,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Command => "command",
            Kind::Object => "object",
            Kind::Asset => "asset",
            Kind::Code => "code",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "command" | "commands" => Some(Kind::Command),
            "object" | "objects" => Some(Kind::Object),
            "asset" | "assets" => Some(Kind::Asset),
            "code" | "symbol" | "symbols" => Some(Kind::Code),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Object(Entity),
    Asset { rel: String, path: PathBuf },
    Code { path: PathBuf, line: u32 },
    /// Index into the commands the caller passed.
    Command(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    pub target: Target,
    /// (match quality, kind, tie-break within the kind, title length)
    rank: (u8, Kind, u8, usize),
}

/// How well `text` matches `q` (lowercase); lower is better.
pub fn score(text: &str, q: &str) -> Option<u8> {
    if q.is_empty() {
        return Some(5);
    }
    let t = text.to_lowercase();
    let bare = t.trim_start_matches(|c: char| !c.is_alphanumeric());
    if bare == q {
        Some(0)
    } else if bare.starts_with(q) {
        Some(1)
    } else if t.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(q)) {
        Some(2)
    } else if t.contains(q) {
        Some(3)
    } else if q.chars().count() >= 2 && is_subsequence(&t, q) {
        Some(4)
    } else {
        None
    }
}

fn is_subsequence(hay: &str, needle: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

/// `>save` -> (commands only, "save"); `o: ball` -> objects; no prefix -> all kinds.
pub fn parse_query(query: &str) -> (Option<Kind>, String) {
    let q = query.trim_start();
    let (kind, rest) = if let Some(r) = q.strip_prefix('>') {
        (Some(Kind::Command), r)
    } else if let Some(r) = q.strip_prefix("o:") {
        (Some(Kind::Object), r)
    } else if let Some(r) = q.strip_prefix("a:") {
        (Some(Kind::Asset), r)
    } else if let Some(r) = q.strip_prefix("c:") {
        (Some(Kind::Code), r)
    } else {
        (None, q)
    };
    (kind, rest.trim().to_lowercase())
}

/// Asset files under the assets folder (relative paths with '/'), walked
/// again when files changed (the project's file watch) or the project did.
#[derive(Resource)]
pub struct AssetFiles {
    root: Option<PathBuf>,
    files: Vec<String>,
    stale: bool,
}

impl Default for AssetFiles {
    fn default() -> Self {
        Self { root: None, files: Vec::new(), stale: true }
    }
}

/// Files under the project changed: walk the assets again on the next search.
pub fn files_changed(world: &mut World) {
    world.get_resource_or_insert_with(AssetFiles::default).stale = true;
}

const MAX_ASSET_FILES: usize = 50_000;

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        if out.len() >= MAX_ASSET_FILES {
            return;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        if path.is_dir() {
            walk(root, &path, out);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// The asset file list (walked again after files changed).
pub fn asset_files(world: &mut World) -> (Option<PathBuf>, Vec<String>) {
    let root = world.resource::<crate::state::EditorState>().mode.assets_dir();
    let mut cache = world.get_resource_or_insert_with(AssetFiles::default);
    if cache.stale || cache.root != root {
        let mut files = Vec::new();
        if let Some(r) = &root {
            walk(r, r, &mut files);
        }
        files.sort();
        cache.root = root.clone();
        cache.files = files;
        cache.stale = false;
    }
    (cache.root.clone(), cache.files.clone())
}

/// A scene object's place in the hierarchy ("Parent/Child"), for the detail line.
fn object_path(world: &World, e: Entity) -> String {
    let mut parts = Vec::new();
    let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
    while let Some(p) = cur {
        parts.push(world.get::<Name>(p).map(|n| n.as_str().to_string()).unwrap_or_else(|| format!("{p}")));
        cur = world.get::<ChildOf>(p).map(|c| c.parent());
        if parts.len() > 8 {
            parts.push("…".into());
            break;
        }
    }
    parts.reverse();
    parts.join("/")
}

const PER_KIND: usize = 40;

/// Everything matching `query`, best first. `commands` are (title, detail)
/// pairs the caller can run (`Target::Command(i)`); `only` limits the kinds
/// (a query prefix wins over it).
pub fn search(
    world: &mut World,
    index: Option<&SourceIndex>,
    query: &str,
    commands: &[(&str, &str)],
    only: Option<&[Kind]>,
    limit: usize,
) -> Vec<Hit> {
    let (prefix_kind, q) = parse_query(query);
    // The query as typed (for the exact-case tie-break of code symbols).
    let typed = {
        let t = query.trim_start();
        let t = ["o:", "a:", "c:", ">"].iter().find_map(|p| t.strip_prefix(p)).unwrap_or(t);
        t.trim().to_string()
    };
    let wants = |k: Kind| match (prefix_kind, only) {
        (Some(p), _) => p == k,
        (None, Some(list)) => list.contains(&k),
        (None, None) => true,
    };
    // Nothing typed: only commands (a list of everything would not help).
    if q.is_empty() && prefix_kind.is_none() {
        return Vec::new();
    }
    let mut hits: Vec<Hit> = Vec::new();
    let push = |hits: &mut Vec<Hit>, kind: Kind, s: u8, tie: u8, title: String, detail: String, target: Target| {
        let len = title.len();
        hits.push(Hit { kind, title, detail, target, rank: (s, kind, tie, len) });
    };
    if wants(Kind::Command) {
        for (i, (title, detail)) in commands.iter().enumerate() {
            if let Some(s) = score(title, &q) {
                push(&mut hits, Kind::Command, s, 0, title.to_string(), detail.to_string(), Target::Command(i));
            }
        }
    }
    if wants(Kind::Object) {
        let mut found: Vec<(u8, Entity, String)> = Vec::new();
        let mut query_state = world.query_filtered::<(Entity, &Name), Without<editor_runtime::EditorOnly>>();
        for (e, name) in query_state.iter(world) {
            if let Some(s) = score(name.as_str(), &q) {
                found.push((s, e, name.as_str().to_string()));
            }
        }
        found.sort_by(|a, b| (a.0, a.2.len()).cmp(&(b.0, b.2.len())));
        for (s, e, name) in found.into_iter().take(PER_KIND) {
            let path = object_path(world, e);
            push(&mut hits, Kind::Object, s, 0, name, path, Target::Object(e));
        }
    }
    if wants(Kind::Asset) {
        let (root, files) = asset_files(world);
        if let Some(root) = root {
            let mut found: Vec<(u8, &String)> = files
                .iter()
                .filter_map(|rel| {
                    let name = rel.rsplit('/').next().unwrap_or(rel);
                    // A query with '/' matches the path, else the file name first.
                    // (Fuzzy only on the name: over a whole path it matches nearly anything.)
                    let s = if q.contains('/') {
                        score(rel, &q).filter(|s| *s < 4)
                    } else {
                        score(name, &q).or_else(|| rel.to_lowercase().contains(&q).then_some(3))
                    };
                    s.map(|s| (s, rel))
                })
                .collect();
            found.sort_by(|a, b| (a.0, a.1.len()).cmp(&(b.0, b.1.len())));
            for (s, rel) in found.into_iter().take(PER_KIND) {
                let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
                push(&mut hits, Kind::Asset, s, 0, name, rel.clone(), Target::Asset { rel: rel.clone(), path: root.join(rel) });
            }
        }
    }
    if wants(Kind::Code)
        && let Some(index) = index
        && !q.is_empty()
    {
        let mut code: Vec<Hit> = Vec::new();
        for i in index.search(&q, None, PER_KIND * 5) {
            let sym = &index.symbols[i as usize];
            if matches!(sym.kind, SymbolKind::SystemReg | SymbolKind::PluginReg | SymbolKind::Impl) {
                continue;
            }
            let Some(s) = score(&sym.name, &q) else { continue };
            let file = &index.files[sym.file as usize];
            let title = if sym.container.is_empty() { sym.name.clone() } else { format!("{}::{}", sym.container, sym.name) };
            let detail = format!("{} · {}:{}", sym.kind.name(), file.rel, sym.line);
            let tie = code_tie(sym.kind, &file.rel, sym.name == typed);
            push(&mut code, Kind::Code, s, tie, title, detail, Target::Code { path: file.path.clone(), line: sym.line });
        }
        code.sort_by(|a, b| a.rank.cmp(&b.rank));
        hits.extend(code.into_iter().take(PER_KIND));
    }
    hits.sort_by(|a, b| a.rank.cmp(&b.rank));
    hits.truncate(limit);
    hits
}

/// Within equally good code matches: test files last, types and plugins
/// before functions before the rest, the query's exact case first.
fn code_tie(kind: SymbolKind, rel: &str, exact_case: bool) -> u8 {
    let rel = rel.replace('\\', "/");
    let test = rel.contains("/tests/") || rel.ends_with("_test.rs") || rel.ends_with("/tests.rs");
    let kind_rank = match kind {
        SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Trait | SymbolKind::Type | SymbolKind::Plugin => 0,
        SymbolKind::Fn => 1,
        _ => 2,
    };
    (test as u8) * 8 + kind_rank * 2 + (!exact_case) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_ties_prefer_types_outside_tests() {
        let s = |k, rel: &str, exact| code_tie(k, rel, exact);
        assert!(s(SymbolKind::Struct, "game/src/inventory.rs", true) < s(SymbolKind::Fn, "game/src/inventory.rs", true));
        assert!(s(SymbolKind::Struct, "a/src/x.rs", false) < s(SymbolKind::Fn, "a/src/x.rs", true), "a type before a fn");
        assert!(s(SymbolKind::Fn, "a/src/x.rs", true) < s(SymbolKind::Fn, "a/src/x.rs", false), "exact case first");
        assert!(s(SymbolKind::Const, "a/src/x.rs", false) < s(SymbolKind::Struct, "a/tests/x.rs", true), "tests last");
    }

    #[test]
    fn ranks_and_prefixes() {
        assert_eq!(score("▶ Play", "play"), Some(0));
        assert_eq!(score("Player", "play"), Some(1));
        assert_eq!(score("Save Scene As", "scene"), Some(2));
        assert_eq!(score("material_pulse.rhai", "pulse"), Some(2));
        assert_eq!(score("Redisplay", "play"), Some(3));
        assert_eq!(score("move_player", "mvpl"), Some(4));
        assert_eq!(score("Ball", "zz"), None);
        assert_eq!(parse_query(">Save"), (Some(Kind::Command), "save".into()));
        assert_eq!(parse_query("o: Ball"), (Some(Kind::Object), "ball".into()));
        assert_eq!(parse_query("gold"), (None, "gold".into()));
    }
}
