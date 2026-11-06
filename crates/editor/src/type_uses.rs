//! "Used by": the functions in the indexed source that read, write or filter by
//! a component / resource type, found from their signatures (`Query<&T>`,
//! `Query<&mut T>`, `With<T>`, `Res<T>`, `ResMut<T>`, `MessageReader<T>`, ...),
//! plus constructions / removals in their bodies and Rhai scripts that name the
//! type (`this.get("T")`, `this.set("T", ..)`).
//!
//! Bevy keeps a system's runtime access private, so this is static analysis:
//! it also covers code that is not running, and it can miss uses hidden behind
//! type aliases or custom `SystemParam`s.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;

use crate::source_index::{Lang, SourceIndex, SymbolKind};

/// How a function uses the type, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Access {
    Write,
    Read,
    Filter,
    /// Constructs, inserts or removes it in the function body.
    Creates,
}

impl Access {
    pub fn label(self) -> &'static str {
        match self {
            Access::Write => "writes",
            Access::Read => "reads",
            Access::Filter => "filters by",
            Access::Creates => "creates / removes",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TypeUse {
    /// `Type::method` / `fn_name`, or `script.rhai: fn` for scripts.
    pub function: String,
    /// Index into [`SourceIndex::files`].
    pub file: u32,
    /// 1-based line of the function (scripts: of the mention).
    pub line: u32,
    pub access: Access,
    /// The parameter or line that mentions the type.
    pub snippet: String,
}

/// The last path segment without generics: `bevy_pbr::MeshMaterial3d<X>` -> `MeshMaterial3d`.
pub fn base_name(type_path: &str) -> String {
    let no_generics = type_path.split('<').next().unwrap_or(type_path);
    no_generics.rsplit("::").next().unwrap_or(no_generics).trim().to_string()
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte offsets of `word` in `text` as a whole identifier.
fn word_positions(text: &str, word: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(i) = text[start..].find(word) {
        let at = start + i;
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        if !before.is_some_and(is_ident_char) && !after.is_some_and(is_ident_char) {
            out.push(at);
        }
        start = at + word.len();
    }
    out
}

/// `text` without a trailing path (`crate::scene::`) and surrounding spaces.
fn strip_path(text: &str) -> &str {
    let mut t = text.trim_end();
    while let Some(rest) = t.strip_suffix("::") {
        let ident_start = rest.trim_end_matches(is_ident_char).len();
        t = rest[..ident_start].trim_end();
    }
    t
}

/// `text` without a trailing lifetime (`'a`).
fn strip_lifetime(text: &str) -> &str {
    let t = text.trim_end();
    let ident = t.trim_end_matches(is_ident_char);
    match ident.strip_suffix('\'') {
        Some(rest) if ident.len() < t.len() => rest.trim_end(),
        _ => t,
    }
}

/// `&T`, `&'a T`, `&mut T`, `&'a mut T` (also with a path before T).
fn reference_kind(before: &str) -> Option<Access> {
    let b = strip_path(before);
    if let Some(rest) = b.strip_suffix("mut")
        && !rest.ends_with(is_ident_char)
        && strip_lifetime(rest).ends_with('&')
    {
        return Some(Access::Write);
    }
    strip_lifetime(b).ends_with('&').then_some(Access::Read)
}

/// How the type mentioned at `at` in a parameter is accessed.
fn classify_param(param: &str, at: usize) -> Option<Access> {
    if let Some(access) = reference_kind(&param[..at]) {
        return Some(access);
    }
    // The innermost generic wrapper around the mention (tuples are transparent).
    let bytes: Vec<char> = param[..at].chars().collect();
    let mut depth = 0i32;
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        match bytes[i] {
            '>' if i > 0 && bytes[i - 1] == '-' => {}
            '>' | ')' | ']' => depth += 1,
            '(' | '[' if depth > 0 => depth -= 1,
            '(' | '[' => {}
            '<' if depth > 0 => depth -= 1,
            '<' => {
                let name: String = bytes[..i].iter().rev().take_while(|c| is_ident_char(**c)).collect::<Vec<_>>().into_iter().rev().collect();
                match name.as_str() {
                    // Transparent wrappers: look further out.
                    "Assets" | "Option" | "Handle" => continue,
                    "Mut" | "ResMut" | "NonSendMut" | "MessageWriter" | "EventWriter" | "NextState" => {
                        return Some(Access::Write);
                    }
                    "Ref" | "Res" | "NonSend" | "MessageReader" | "EventReader" | "On" | "Trigger" | "RemovedComponents"
                    | "Query" | "Single" | "Populated" | "State" => return Some(Access::Read),
                    "With" | "Without" | "Changed" | "Added" | "Has" | "Or" | "AnyOf" => return Some(Access::Filter),
                    _ => return None,
                }
            }
            _ => {}
        }
    }
    None
}

/// Split a parameter list at top-level commas.
fn split_params(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let mut prev = ' ';
    for (i, c) in list.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' if prev != '-' => depth -= 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        prev = c;
    }
    out.push(&list[start..]);
    out.into_iter().map(str::trim).filter(|p| !p.is_empty()).collect()
}

/// The parameter list and body of the fn declared at `lines[first]`.
fn fn_parts(lines: &[&str], first: usize) -> Option<(String, String)> {
    let text: String = lines[first..lines.len().min(first + 400)].join("\n");
    let fn_at = text.find("fn ")?;
    let mut chars = text[fn_at..].char_indices();
    // Skip generics before '(' and find the matching ')'.
    let mut angle = 0i32;
    let open = loop {
        let (i, c) = chars.next()?;
        match c {
            '<' => angle += 1,
            '>' => angle -= 1,
            '(' if angle == 0 => break fn_at + i,
            '{' | ';' => return None,
            _ => {}
        }
    };
    let mut depth = 0i32;
    let mut close = None;
    for (i, c) in text[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let params = text[open + 1..close].to_string();
    // Body: from the first '{' after the signature to its matching '}'.
    let rest = &text[close..];
    let body = match rest.find(['{', ';']) {
        Some(b) if rest.as_bytes()[b] == b'{' => {
            let mut depth = 0i32;
            let mut end = rest.len();
            for (i, c) in rest[b..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = b + i;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            rest[b..end].to_string()
        }
        _ => String::new(),
    };
    Some((params, body))
}

/// The strongest use of `name` in one Rust fn (signature, then body).
fn rust_fn_use(params: &str, body: &str, name: &str) -> Option<(Access, String)> {
    let mut best: Option<(Access, String)> = None;
    for param in split_params(params) {
        for at in word_positions(param, name) {
            if let Some(a) = classify_param(param, at)
                && best.as_ref().is_none_or(|(b, _)| a < *b)
            {
                best = Some((a, param.split_whitespace().collect::<Vec<_>>().join(" ")));
            }
        }
    }
    if best.is_none() {
        for at in word_positions(body, name) {
            let after = body[at + name.len()..].trim_start();
            let before = body[..at].trim_end();
            let constructs = after.starts_with('{') || after.starts_with("::") || after.starts_with('(');
            let removes = before.ends_with("remove::<") || before.ends_with("insert::<");
            if constructs || removes {
                let line = body[..at].rfind('\n').map_or(0, |n| n + 1);
                let end = body[at..].find('\n').map_or(body.len(), |n| at + n);
                best = Some((Access::Creates, body[line..end].trim().to_string()));
                break;
            }
        }
    }
    best
}

/// A Rhai line's use of the component `name` (`get/has_component` read, `set/add/remove` write).
fn rhai_line_use(line: &str, name: &str) -> Option<Access> {
    let quoted = format!("\"{name}\"");
    let at = line.find(&quoted)?;
    let before = line[..at].trim_end().trim_end_matches('(');
    if ["set", "add", "remove"].iter().any(|f| before.ends_with(f)) {
        Some(Access::Write)
    } else if ["get", "has_component"].iter().any(|f| before.ends_with(f)) {
        Some(Access::Read)
    } else {
        None
    }
}

fn shorten(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { s.chars().take(n - 1).collect::<String>() + "…" }
}

/// Every function / script in the index that uses the type, strongest use first.
pub fn find_uses(index: &SourceIndex, type_path: &str) -> Vec<TypeUse> {
    let name = base_name(type_path);
    if name.is_empty() {
        return Vec::new();
    }
    let mut fns_by_file: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, s) in index.symbols.iter().enumerate() {
        if s.kind == SymbolKind::Fn {
            fns_by_file.entry(s.file).or_default().push(i);
        }
    }
    let mut out = Vec::new();
    for (file_id, file) in index.files.iter().enumerate() {
        if !matches!(file.lang, Lang::Rust | Lang::Rhai) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file.path) else { continue };
        if !text.contains(name.as_str()) {
            continue;
        }
        let lines: Vec<&str> = text.lines().collect();
        let mut fns: Vec<usize> = fns_by_file.get(&(file_id as u32)).cloned().unwrap_or_default();
        fns.sort_by_key(|i| index.symbols[*i].line);
        match file.lang {
            Lang::Rust => {
                // Lines that mention the name in code (not in comments or
                // strings, e.g. test fixtures that hold Rust source as text).
                let real: Vec<u32> = crate::source_index::find_in_text(&text, &name, Lang::Rust).into_iter().map(|(l, _)| l).collect();
                for (k, &si) in fns.iter().enumerate() {
                    let s = &index.symbols[si];
                    let end = fns.get(k + 1).map_or(u32::MAX, |&n| index.symbols[n].line);
                    if !real.iter().any(|&l| l >= s.line && l < end) {
                        continue;
                    }
                    let Some((params, body)) = fn_parts(&lines, (s.line as usize).saturating_sub(1)) else { continue };
                    if let Some((access, snippet)) = rust_fn_use(&params, &body, &name) {
                        out.push(TypeUse { function: s.display_name(), file: file_id as u32, line: s.line, access, snippet: shorten(&snippet, 120) });
                    }
                }
            }
            _ => {
                let script = file.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                for (li, line) in lines.iter().enumerate() {
                    let Some(access) = rhai_line_use(line, &name) else { continue };
                    let line_no = li as u32 + 1;
                    let enclosing = fns.iter().rev().map(|i| &index.symbols[*i]).find(|s| s.line <= line_no);
                    let function = match enclosing {
                        Some(f) => format!("{script}: {}", f.name),
                        None => script.clone(),
                    };
                    out.push(TypeUse { function, file: file_id as u32, line: line_no, access, snippet: shorten(line.trim(), 120) });
                }
            }
        }
    }
    // One row per function: keep its strongest use.
    out.sort_by(|a, b| (a.file, &a.function, a.access).cmp(&(b.file, &b.function, b.access)));
    out.dedup_by(|b, a| a.file == b.file && a.function == b.function);
    out.sort_by(|a, b| a.access.cmp(&b.access).then_with(|| a.function.cmp(&b.function)));
    out
}

/// What one fn's parameters use: each data type with its strongest access,
/// in signature order, plus whether it takes `Commands` or the `World`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignatureUses {
    pub types: Vec<(String, Access)>,
    pub commands: bool,
    pub world: bool,
}

/// Wrappers and engine plumbing, not the game's data.
const NOT_DATA: &[&str] = &[
    "Query", "Res", "ResMut", "With", "Without", "Changed", "Added", "Has", "Or", "AnyOf", "Option", "Mut", "Ref",
    "Single", "Populated", "Commands", "Entity", "Local", "MessageReader", "MessageWriter", "EventReader",
    "EventWriter", "Assets", "Handle", "On", "Trigger", "NonSend", "NonSendMut", "RemovedComponents", "Self", "State",
    "NextState", "Vec", "Box", "String", "World", "DeferredWorld", "ParamSet", "Result", "In", "InRef", "InMut",
    "Gizmos", "PhantomData", "HashMap", "HashSet", "Arc", "Rc", "Fn", "FnMut", "FnOnce", "Send", "Sync", "Sized",
];

/// Identifier runs in `text` with their byte offsets.
fn idents(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if is_ident_char(c) {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            out.push((s, &text[s..i]));
        }
    }
    if let Some(s) = start {
        out.push((s, &text[s..]));
    }
    out
}

/// The data types a fn declared at `lines[first]` takes, and how.
pub fn signature_uses(lines: &[&str], first: usize) -> Option<SignatureUses> {
    let (params, _) = fn_parts(lines, first)?;
    let mut out = SignatureUses::default();
    for param in split_params(&params) {
        let ty_at = param.find(':').map_or(0, |i| i + 1);
        let ty = &param[ty_at..];
        for (start, word) in idents(ty) {
            match word {
                "Commands" => out.commands = true,
                "World" | "DeferredWorld" => out.world = true,
                _ => {}
            }
            let upper = word.chars().next().is_some_and(|c| c.is_ascii_uppercase());
            if !upper || word.len() < 2 || NOT_DATA.contains(&word) || ty[start + word.len()..].starts_with("::") {
                continue;
            }
            let Some(access) = classify_param(param, ty_at + start) else { continue };
            match out.types.iter_mut().find(|(n, _)| n == word) {
                Some((_, a)) if access < *a => *a = access,
                Some(_) => {}
                None => out.types.push((word.to_string(), access)),
            }
        }
    }
    Some(out)
}

/// Results per type, valid for one index generation.
#[derive(Resource, Default)]
pub struct TypeUsesCache {
    generation: u64,
    map: HashMap<String, Arc<Vec<TypeUse>>>,
}

/// Cached [`find_uses`].
pub fn uses(world: &mut World, index: &SourceIndex, type_path: &str) -> Arc<Vec<TypeUse>> {
    let mut cache = world.get_resource_or_insert_with(TypeUsesCache::default);
    if cache.generation != index.generation {
        cache.generation = index.generation;
        cache.map.clear();
    }
    if let Some(hit) = cache.map.get(type_path) {
        return hit.clone();
    }
    let found = Arc::new(find_uses(index, type_path));
    world.resource_mut::<TypeUsesCache>().map.insert(type_path.to_string(), found.clone());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn use_in(sig: &str, name: &str) -> Option<Access> {
        let lines: Vec<&str> = sig.lines().collect();
        let (params, body) = fn_parts(&lines, 0)?;
        rust_fn_use(&params, &body, name).map(|(a, _)| a)
    }

    #[test]
    fn classifies_system_params() {
        let sig = "pub fn move_player(\n    time: Res<Time>,\n    mut q: Query<(&mut Transform, &Player), With<Grounded>>,\n    mut hits: MessageReader<Hit>,\n) {\n    let _ = Speed(1.0);\n}";
        assert_eq!(use_in(sig, "Transform"), Some(Access::Write));
        assert_eq!(use_in(sig, "Player"), Some(Access::Read));
        assert_eq!(use_in(sig, "Grounded"), Some(Access::Filter));
        assert_eq!(use_in(sig, "Time"), Some(Access::Read));
        assert_eq!(use_in(sig, "Hit"), Some(Access::Read));
        assert_eq!(use_in(sig, "Speed"), Some(Access::Creates));
        assert_eq!(use_in(sig, "Enemy"), None);
    }

    #[test]
    fn nested_wrappers_and_generics() {
        let sig = "fn spawn<T: Component>(mut materials: ResMut<Assets<StandardMaterial>>, q: Query<Entity, (Without<Camera>, Changed<Health>)>, f: impl Fn() -> u32) -> u32 { 0 }";
        assert_eq!(use_in(sig, "StandardMaterial"), Some(Access::Write));
        assert_eq!(use_in(sig, "Camera"), Some(Access::Filter));
        assert_eq!(use_in(sig, "Health"), Some(Access::Filter));
        // Lifetimes and paths in references.
        assert_eq!(use_in("fn new(p: &'a mut Query<'w, 's, (&'p mut puppet::Puppet, &'c Collider)>) {}", "Puppet"), Some(Access::Write));
        assert_eq!(use_in("fn new(p: &'a mut Query<'w, 's, (&'p mut puppet::Puppet, &'c Collider)>) {}", "Collider"), Some(Access::Read));
        assert_eq!(use_in("fn f(o: Option<Res<crate::scene_view::Overworld>>) {}", "Overworld"), Some(Access::Read));
        assert_eq!(use_in("fn f(q: Query<&mut crate::a::Thing>) {}", "Thing"), Some(Access::Write));
        // Word boundaries: `Health` must not match `HealthBar`.
        assert_eq!(use_in("fn f(q: Query<&HealthBar>) {}", "Health"), None);
        assert_eq!(use_in("fn f(mut c: Commands) { c.entity(e).remove::<Health>(); }", "Health"), Some(Access::Creates));
    }

    #[test]
    fn signature_lists_data_types() {
        let src = "pub fn tick(\n    mut commands: Commands,\n    time: Res<Time>,\n    mut q: Query<(&mut Transform, &crate::a::Player), (With<Grounded>, Without<Enemy>)>,\n    mut meshes: ResMut<Assets<Mesh>>,\n    mut hits: MessageWriter<Hit>,\n    p: Single<&Player>,\n) {}";
        let lines: Vec<&str> = src.lines().collect();
        let s = signature_uses(&lines, 0).unwrap();
        assert!(s.commands && !s.world);
        assert_eq!(
            s.types,
            vec![
                ("Time".to_string(), Access::Read),
                ("Transform".to_string(), Access::Write),
                ("Player".to_string(), Access::Read),
                ("Grounded".to_string(), Access::Filter),
                ("Enemy".to_string(), Access::Filter),
                ("Mesh".to_string(), Access::Write),
                ("Hit".to_string(), Access::Write),
            ]
        );
        let lines = ["fn setup(world: &mut World) {}"];
        assert!(signature_uses(&lines, 0).unwrap().world);
    }

    #[test]
    fn rhai_mentions() {
        assert_eq!(rhai_line_use(r#"    let m = this.get("MaterialSpec");"#, "MaterialSpec"), Some(Access::Read));
        assert_eq!(rhai_line_use(r#"    this.set("Rotator", #{ degrees_per_second: 45.0 });"#, "Rotator"), Some(Access::Write));
        assert_eq!(rhai_line_use(r#"    print("Rotator")"#, "Rotator"), None);
        assert_eq!(base_name("bevy_pbr::mesh_material::MeshMaterial3d<bevy_pbr::StandardMaterial>"), "MeshMaterial3d");
    }
}
