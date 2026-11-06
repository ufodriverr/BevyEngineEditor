//! `param("speed", 3.0)`: script parameters shown in the Inspector.
//!
//! The script source is scanned for `param("name", <literal>)` calls (number,
//! `true`/`false`, `"text"`, `vec3(x, y, z)`), and each `Script` component's
//! [`ScriptParams`] list is kept in sync with them: values set in the
//! Inspector are kept, new parameters get the script's default, removed ones
//! disappear. At run time `param(name, default)` returns the Inspector value.

use std::collections::HashMap;
use std::time::SystemTime;

use bevy::prelude::*;
use editor_runtime::{EditorOnly, ParamValue, ScriptParam, ScriptParams};
use rhai::{Dynamic, ImmutableString};

use crate::{Script, ScriptRoot};

/// Parameters declared in a script's source, in order (first declaration wins).
pub fn scan(source: &str) -> Vec<ScriptParam> {
    let code: String = source.lines().map(strip_line_comment).collect::<Vec<_>>().join("\n");
    let mut out: Vec<ScriptParam> = Vec::new();
    let mut from = 0;
    while let Some(off) = code[from..].find("param(") {
        let start = from + off;
        from = start + "param(".len();
        // Not part of a longer name (`my_param(`) or a method (`x.param(`).
        if code[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        let mut p = Cursor(&code[from..]);
        let Some(name) = p.ws().string() else { continue };
        if !p.ws().eat(",") {
            continue;
        }
        let Some(value) = p.ws().value() else { continue };
        if !p.ws().eat(")") || name.is_empty() || out.iter().any(|q| q.name == name) {
            continue;
        }
        out.push(ScriptParam { name, value });
    }
    out
}

/// Drop a `// comment` (but not `//` inside a string).
fn strip_line_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut prev = '\0';
    for (i, c) in line.char_indices() {
        match c {
            '"' if prev != '\\' => in_str = !in_str,
            '/' if !in_str && prev == '/' => return &line[..i - 1],
            _ => {}
        }
        prev = c;
    }
    line
}

struct Cursor<'a>(&'a str);

impl Cursor<'_> {
    fn ws(&mut self) -> &mut Self {
        self.0 = self.0.trim_start();
        self
    }
    fn eat(&mut self, s: &str) -> bool {
        match self.0.strip_prefix(s) {
            Some(rest) => {
                self.0 = rest;
                true
            }
            None => false,
        }
    }
    fn string(&mut self) -> Option<String> {
        let rest = self.0.strip_prefix('"')?;
        let mut out = String::new();
        let mut chars = rest.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.0 = &rest[i + 1..];
                    return Some(out);
                }
                '\\' => out.push(chars.next()?.1),
                '\n' => return None,
                c => out.push(c),
            }
        }
        None
    }
    fn number(&mut self) -> Option<f64> {
        let len = self
            .0
            .char_indices()
            .take_while(|(i, c)| c.is_ascii_digit() || *c == '.' || *c == '_' || (*i == 0 && (*c == '-' || *c == '+')) || *c == 'e')
            .count();
        let text: String = self.0[..len].chars().filter(|c| *c != '_').collect();
        let n = text.parse::<f64>().ok()?;
        self.0 = &self.0[len..];
        Some(n)
    }
    fn value(&mut self) -> Option<ParamValue> {
        if self.0.starts_with('"') {
            return self.string().map(ParamValue::Text);
        }
        for (word, b) in [("true", true), ("false", false)] {
            if self.0.starts_with(word) && !self.0[word.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                self.0 = &self.0[word.len()..];
                return Some(ParamValue::Bool(b));
            }
        }
        if self.eat("vec3(") {
            let x = self.ws().number()?;
            if self.ws().eat(")") {
                return Some(ParamValue::Vec3(Vec3::splat(x as f32)));
            }
            if !self.eat(",") {
                return None;
            }
            let y = self.ws().number()?;
            if !self.ws().eat(",") {
                return None;
            }
            let z = self.ws().number()?;
            if !self.ws().eat(")") {
                return None;
            }
            return Some(ParamValue::Vec3(Vec3::new(x as f32, y as f32, z as f32)));
        }
        self.number().map(ParamValue::Number)
    }
}

/// The value scripts receive: an Inspector value in the type of the script's default.
pub fn to_dynamic(value: &ParamValue, default: &Dynamic) -> Dynamic {
    match value {
        ParamValue::Number(n) if default.is_int() => Dynamic::from_int(n.round() as rhai::INT),
        ParamValue::Number(n) => Dynamic::from_float(*n),
        ParamValue::Bool(b) => Dynamic::from_bool(*b),
        ParamValue::Text(s) => Dynamic::from(ImmutableString::from(s.as_str())),
        ParamValue::Vec3(v) => Dynamic::from(*v),
    }
}

/// Declared parameters per script path (re-scanned when the file changes).
#[derive(Resource, Default)]
pub struct ParamCache {
    files: HashMap<String, (Option<SystemTime>, Option<Vec<ScriptParam>>)>,
    last_check: f64,
}

/// Update: keep every `Script`'s parameter list in sync with its source file.
pub fn sync_script_params(world: &mut World) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let mut q = world.query_filtered::<(Entity, Ref<Script>), Without<EditorOnly>>();
    // Newly added or edited Script components sync at once; the rest twice a second.
    let any_changed = q.iter(world).any(|(_, s)| s.is_changed());
    {
        let cache = world.get_resource_or_insert_with(ParamCache::default);
        if !any_changed && now - cache.last_check < 0.5 {
            return;
        }
    }
    let root = world.resource::<ScriptRoot>().0.clone();
    let scripts: Vec<(Entity, String)> = q.iter(world).map(|(e, s)| (e, s.path.trim().to_string())).collect();
    let mut updates: Vec<(Entity, ScriptParams)> = Vec::new();
    world.resource_scope::<ParamCache, _>(|world, mut cache| {
        cache.last_check = now;
        for (e, path) in &scripts {
            if path.is_empty() {
                continue;
            }
            let full = root.join(path);
            let mtime = std::fs::metadata(&full).and_then(|m| m.modified()).ok();
            let entry = cache.files.entry(path.clone()).or_insert((None, None));
            if entry.0 != mtime || entry.1.is_none() {
                // Unreadable file (typo, being saved): keep what the component has.
                *entry = (mtime, std::fs::read_to_string(&full).ok().map(|src| scan(&src)));
            }
            let Some(declared) = &entry.1 else { continue };
            let Some(script) = world.get::<Script>(*e) else { continue };
            let merged = script.params.merged_with(declared);
            if merged != script.params {
                updates.push((*e, merged));
            }
        }
    });
    if updates.is_empty() {
        return;
    }
    for (e, params) in updates {
        if let Some(mut s) = world.get_mut::<Script>(e) {
            s.params = params;
        }
    }
    // Derived from the script files, not a user edit (see DerivedDataChanges).
    world.get_resource_or_insert_with(editor_runtime::DerivedDataChanges::default).0 += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_literals_and_skips_the_rest() {
        let src = r#"
            fn start() {
                this.speed = param("speed", 3.5);
                let lives = param("lives", 3);   // an int
                let on = param( "enabled" , true );
                let tag = param("tag", "coin // not a comment");
                let off = param("offset", vec3(0, 1.5, -2));
                let s = param("size", vec3(2));
                // let old = param("commented", 1);
                let x = my_param("other", 1);
                let y = param("computed", 2 * 3);
                let again = param("speed", 9);
            }
        "#;
        let names: Vec<(String, ParamValue)> = scan(src).into_iter().map(|p| (p.name, p.value)).collect();
        assert_eq!(
            names,
            vec![
                ("speed".into(), ParamValue::Number(3.5)),
                ("lives".into(), ParamValue::Number(3.0)),
                ("enabled".into(), ParamValue::Bool(true)),
                ("tag".into(), ParamValue::Text("coin // not a comment".into())),
                ("offset".into(), ParamValue::Vec3(Vec3::new(0.0, 1.5, -2.0))),
                ("size".into(), ParamValue::Vec3(Vec3::splat(2.0))),
            ]
        );
    }

    #[test]
    fn negative_and_exponent_numbers() {
        let p = scan(r#"param("a", -2.5) param("b", 1e3)"#);
        assert_eq!(p[0].value, ParamValue::Number(-2.5));
        assert_eq!(p[1].value, ParamValue::Number(1000.0));
    }

    #[test]
    fn ints_stay_ints() {
        let d = to_dynamic(&ParamValue::Number(4.4), &Dynamic::from_int(3));
        assert_eq!(d.as_int().ok(), Some(4));
        let f = to_dynamic(&ParamValue::Number(4.5), &Dynamic::from_float(1.0));
        assert_eq!(f.as_float().ok(), Some(4.5));
    }
}
