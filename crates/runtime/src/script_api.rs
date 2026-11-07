//! The script API as data (functions, methods, properties with their
//! signatures), filled by the scripting plugin from its Rhai engine, so the
//! editor's Code tab can complete script code without depending on the
//! scripting crate.

use bevy::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ApiKind {
    /// `vec3(1, 2, 3)`, `find("Ball")`
    Function,
    /// `this.rotate_y(90)`: called on a value of type `receiver`.
    Method,
    /// `this.position`, `v.x`
    Property,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApiEntry {
    pub name: String,
    pub kind: ApiKind,
    /// Methods and properties: the type they belong to (e.g. `ScriptEntity`).
    pub receiver: String,
    /// Every overload, e.g. `vec3(f64, f64, f64) -> Vec3`.
    pub signatures: Vec<String>,
    /// What it does (one or two sentences), from the scripting crate's docs table.
    pub doc: String,
}

#[derive(Resource, Default, Clone, Debug)]
pub struct ScriptApi {
    pub entries: Vec<ApiEntry>,
}

/// `core::result::Result<glam::f32::vec3::Vec3, Box<EvalAltResult>>` -> `Vec3`,
/// `types::dynamic::Dynamic` -> `Dynamic`, `()` -> `` (no value).
fn short_type(t: &str) -> String {
    let t = t.trim().trim_start_matches("&mut ").trim_start_matches('&').trim();
    for result in ["core::result::Result<", "std::result::Result<", "Result<"] {
        if let Some(inner) = t.strip_prefix(result).and_then(|r| r.strip_suffix('>')) {
            return short_type(params(inner).first().copied().unwrap_or(""));
        }
    }
    if t == "()" {
        return String::new();
    }
    // Every path keeps its last segment: `Vec<a::B>` -> `Vec<B>`.
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        out.push_str(word.rsplit("::").next().unwrap_or(word));
        word.clear();
    };
    for c in t.chars() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
            if c == ',' {
                out.push(' ');
            }
        }
    }
    flush(&mut word, &mut out);
    out
}

/// The `)` that closes the `(` at `open`.
fn closing_paren(s: &str, open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in s[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Split `a: A, b: Vec<(X, Y)>` at top-level commas.
fn params(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for (i, c) in list.char_indices() {
        match c {
            '(' | '<' | '[' => depth += 1,
            ')' | '>' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(list[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if !list[start..].trim().is_empty() {
        out.push(list[start..].trim());
    }
    out
}

/// The type of a `name: Type` parameter (or the whole text without a name).
fn param_type(p: &str) -> &str {
    match p.split_once(':') {
        Some((_, t)) => t.trim(),
        None => p.trim(),
    }
}

impl ScriptApi {
    /// From Rhai's `Engine::gen_fn_signatures` lines, e.g.
    /// `rotate_y(_: &mut ScriptEntity, _: f64)`, `get$position(_: &mut ScriptEntity) -> Vec3`.
    /// `receivers` are the types whose functions read as methods (`this.x(..)`).
    pub fn from_signatures(lines: &[String], receivers: &[&str]) -> Self {
        let mut entries: Vec<ApiEntry> = Vec::new();
        for line in lines {
            let line = line.trim();
            let Some(open) = line.find('(') else { continue };
            let raw_name = &line[..open];
            let Some(close) = closing_paren(line, open) else { continue };
            let args = params(&line[open + 1..close]);
            let ret = line[close + 1..].trim().strip_prefix("->").map(short_type).filter(|r| !r.is_empty());
            let types: Vec<String> = args.iter().map(|a| short_type(param_type(a))).collect();
            let (name, kind, receiver, shown_args) = if let Some(prop) = raw_name.strip_prefix("get$") {
                (prop.to_string(), ApiKind::Property, types.first().cloned().unwrap_or_default(), Vec::new())
            } else if raw_name.starts_with("set$") || raw_name.starts_with("index$") {
                continue;
            } else if !raw_name.starts_with(|c: char| c.is_alphabetic() || c == '_') || raw_name.contains("::") {
                continue; // operators, sub-modules
            } else if types.first().is_some_and(|t| receivers.contains(&t.as_str())) && args.first().is_some_and(|a| a.contains("&mut")) {
                (raw_name.to_string(), ApiKind::Method, types[0].clone(), types[1..].to_vec())
            } else {
                (raw_name.to_string(), ApiKind::Function, String::new(), types.clone())
            };
            let signature = match (&kind, &ret) {
                (ApiKind::Property, Some(r)) => format!("{receiver}.{name}: {r}"),
                (ApiKind::Property, None) => format!("{receiver}.{name}"),
                (_, Some(r)) => format!("{name}({}) -> {r}", shown_args.join(", ")),
                (_, None) => format!("{name}({})", shown_args.join(", ")),
            };
            match entries.iter_mut().find(|e| e.name == name && e.kind == kind && e.receiver == receiver) {
                Some(e) => {
                    if !e.signatures.contains(&signature) {
                        e.signatures.push(signature);
                    }
                }
                None => entries.push(ApiEntry { name, kind, receiver, signatures: vec![signature], doc: String::new() }),
            }
        }
        entries.sort_by(|a, b| (a.kind, &a.receiver, &a.name).cmp(&(b.kind, &b.receiver, &b.name)));
        Self { entries }
    }

    /// Name the arguments of every function and method signature from
    /// `names`: (function, its arguments' names), matched by name and number
    /// of arguments (a method's receiver doesn't count), so
    /// `rotate_y(f64)` reads `rotate_y(degrees: f64)`. Rhai only knows the
    /// types. Returns the signatures with arguments that `names` didn't cover.
    /// Attach `docs` (name, what it does) to the entries of that name. Returns
    /// the names that got none (each once).
    pub fn document(&mut self, docs: &[(&str, &str)]) -> Vec<String> {
        let mut missing: Vec<String> = Vec::new();
        for e in &mut self.entries {
            match docs.iter().find(|(n, _)| *n == e.name) {
                Some((_, doc)) => e.doc = doc.to_string(),
                None if !missing.contains(&e.name) => missing.push(e.name.clone()),
                None => {}
            }
        }
        missing
    }

    /// Add Rhai's own functions named in `docs` (math, strings, arrays, maps)
    /// from `Engine::gen_fn_signatures(true)` lines. What the engine's own API
    /// already has (same name, kind and receiver) is left alone. Only overloads on the types scripts
    /// meet are kept (Rhai also has i8..u128, f32 and blob ones); functions
    /// on a string, array or map read as its methods (`s.contains("x")`).
    pub fn add_builtins(&mut self, lines: &[String], docs: &[(&str, &str)]) {
        const FRIENDLY: [&str; 9] = ["f64", "i64", "bool", "String", "char", "Array", "Map", "Dynamic", "Fn"];
        let norm = |t: &str| -> String {
            match short_type(t).as_str() {
                "string" | "ImmutableString" => "String".into(),
                "array" => "Array".into(),
                "map" => "Map".into(),
                "FnPtr" => "Fn".into(),
                other => other.to_string(),
            }
        };
        let own: Vec<(String, ApiKind, String)> = self.entries.iter().map(|e| (e.name.clone(), e.kind, e.receiver.clone())).collect();
        for line in lines {
            let line = line.trim();
            let Some(open) = line.find('(') else { continue };
            let name = &line[..open];
            let Some((_, doc)) = docs.iter().find(|(n, _)| *n == name) else { continue };
            let Some(close) = closing_paren(line, open) else { continue };
            let args: Vec<(String, String)> = params(&line[open + 1..close])
                .into_iter()
                .map(|a| (a.split_once(':').map_or("", |(n, _)| n.trim()).to_string(), norm(param_type(a))))
                .collect();
            let ret = line[close + 1..].trim().strip_prefix("->").map(norm).unwrap_or_default();
            // `_` arguments are Rhai's generic fallbacks; odd types are overloads scripts never see.
            if args.iter().any(|(n, t)| n.is_empty() || n == "_" || !FRIENDLY.contains(&t.as_str()))
                || !(ret.is_empty() || FRIENDLY.contains(&ret.as_str()))
            {
                continue;
            }
            let (kind, receiver, shown) = match args.first() {
                Some((_, t)) if matches!(t.as_str(), "String" | "Array" | "Map") => (ApiKind::Method, t.clone(), &args[1..]),
                _ => (ApiKind::Function, String::new(), &args[..]),
            };
            if own.iter().any(|(n, k, r)| n == name && *k == kind && *r == receiver) {
                continue; // the editor's own (e.g. its `find(name)` function)
            }
            let shown: Vec<String> = shown.iter().map(|(n, t)| format!("{n}: {t}")).collect();
            let signature = if ret.is_empty() {
                format!("{name}({})", shown.join(", "))
            } else {
                format!("{name}({}) -> {ret}", shown.join(", "))
            };
            match self.entries.iter_mut().find(|e| e.name == name && e.kind == kind && e.receiver == receiver) {
                Some(e) => {
                    if !e.signatures.contains(&signature) {
                        e.signatures.push(signature);
                    }
                }
                None => self.entries.push(ApiEntry {
                    name: name.to_string(),
                    kind,
                    receiver,
                    signatures: vec![signature],
                    doc: doc.to_string(),
                }),
            }
        }
        for e in &mut self.entries {
            e.signatures.sort();
        }
        self.entries.sort_by(|a, b| (a.kind, &a.receiver, &a.name).cmp(&(b.kind, &b.receiver, &b.name)));
    }

    pub fn name_params(&mut self, names: &[(&str, &[&str])]) -> Vec<String> {
        let mut unnamed = Vec::new();
        for e in self.entries.iter_mut().filter(|e| e.kind != ApiKind::Property) {
            for sig in &mut e.signatures {
                let (Some(open), Some(close)) = (sig.find('('), sig.find('(').and_then(|o| closing_paren(sig, o))) else { continue };
                let types: Vec<String> = params(&sig[open + 1..close]).into_iter().map(String::from).collect();
                if types.is_empty() {
                    continue;
                }
                match names.iter().find(|(n, args)| *n == e.name && args.len() == types.len()) {
                    Some((_, args)) => {
                        let named: Vec<String> = args.iter().zip(&types).map(|(n, t)| format!("{n}: {t}")).collect();
                        *sig = format!("{}({}){}", &sig[..open], named.join(", "), &sig[close + 1..]);
                    }
                    None => unnamed.push(sig.clone()),
                }
            }
        }
        unnamed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_arguments_by_arity() {
        let lines: Vec<String> =
            ["vec3(_: f64, _: f64, _: f64) -> Vec3", "vec3(_: f64) -> Vec3", "rotate_y(_: &mut ScriptEntity, _: f64)", "time() -> f64", "spawn(_: string)"]
                .iter()
                .map(|s| s.to_string())
                .collect();
        let mut api = ScriptApi::from_signatures(&lines, &["ScriptEntity"]);
        let unnamed = api.name_params(&[("vec3", &["x", "y", "z"]), ("vec3", &["value"]), ("rotate_y", &["degrees"])]);
        let sigs = |n: &str| api.entries.iter().find(|e| e.name == n).unwrap().signatures.clone();
        assert_eq!(sigs("vec3"), vec!["vec3(x: f64, y: f64, z: f64) -> Vec3", "vec3(value: f64) -> Vec3"]);
        assert_eq!(sigs("rotate_y"), vec!["rotate_y(degrees: f64)"]);
        assert_eq!(sigs("time"), vec!["time() -> f64"], "no arguments, nothing to name");
        assert_eq!(unnamed, vec!["spawn(string)"]);
    }

    #[test]
    fn parses_rhai_signatures() {
        let lines: Vec<String> = [
            "vec3(_: f64, _: f64, _: f64) -> Vec3",
            "vec3(_: f64) -> Vec3",
            "rotate_y(_: &mut ScriptEntity, _: f64) -> core::result::Result<(),alloc::boxed::Box<rhai::types::error::EvalAltResult>>",
            "get$position(_: &mut ScriptEntity) -> core::result::Result<glam::f32::vec3::Vec3,alloc::boxed::Box<rhai::types::error::EvalAltResult>>",
            "set$position(_: &mut ScriptEntity, _: Vec3)",
            "get$x(_: &mut Vec3) -> f64",
            "+(_: Vec3, _: Vec3) -> Vec3",
            "find(_: string) -> types::dynamic::Dynamic",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let api = ScriptApi::from_signatures(&lines, &["ScriptEntity", "Vec3"]);
        let get = |n: &str| api.entries.iter().find(|e| e.name == n).unwrap();
        assert_eq!(get("vec3").kind, ApiKind::Function);
        assert_eq!(get("vec3").signatures, vec!["vec3(f64, f64, f64) -> Vec3", "vec3(f64) -> Vec3"]);
        assert_eq!((get("rotate_y").kind, get("rotate_y").receiver.as_str()), (ApiKind::Method, "ScriptEntity"));
        assert_eq!(get("rotate_y").signatures, vec!["rotate_y(f64)"]);
        assert_eq!(get("position").signatures, vec!["ScriptEntity.position: Vec3"]);
        assert_eq!(get("x").kind, ApiKind::Property);
        assert!(!api.entries.iter().any(|e| e.name == "+"), "operators are left out");
        assert_eq!(get("find").signatures, vec!["find(string) -> Dynamic"]);
        assert_eq!(api.entries.len(), 5);
    }
}
