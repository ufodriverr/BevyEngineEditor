//! The identity of a build of the game's code: a hash of everything in its
//! sources that decides what its types *are*, and nothing else.
//!
//! Two builds with the same identity have the same types with the same
//! layout, so the second can be loaded where the first was: the world's
//! component tables fit, and rustc's incremental cache (which is keyed by
//! the identity, see `build.rs`) makes it a build of a few seconds. Two
//! builds whose identity differs share no type at all.
//!
//! Most edits don't change it: the body of a function says how the game
//! behaves, not what its data looks like. So the hash is taken over the
//! sources with these removed:
//!
//! - the bodies of free functions and of methods in inherent `impl` blocks
//!   and in `impl Plugin for …` (systems, observers, helpers, the plugin's
//!   `build`);
//! - the value of a `const` of type `f32` or `f64` (tuning numbers);
//! - comments, doc comments and formatting.
//!
//! Everything else counts, and a change there makes a new identity: type
//! definitions with their attributes (`#[derive]`, `#[reflect]`,
//! `#[require]`, `#[component]`), signatures, other constants and statics,
//! macros, the manifests and the lock file. So do the function bodies the
//! *engine* keeps a pointer to for as long as the type is registered, which
//! an old library would go on answering for:
//!
//! - bodies in other trait impls (`Default`, `Drop`, `Clone`, `Component`,
//!   `FromWorld`, `PartialEq`…: a component's drop and clone functions, its
//!   required components' constructors and the type registry call them);
//! - component hooks (a function with a `HookContext` or `DeferredWorld`
//!   parameter) and any function named in an attribute
//!   (`#[require(Hp = full_hp())]`, `#[component(on_add = on_add_hp)]`);
//! - `const fn`s (they can size an array) and functions that declare items
//!   of their own (a type inside a function is still a type);
//! - functions that call `configure_sets` or `ignore_ambiguity`: what they
//!   say about system sets stays in the engine's schedules for as long as
//!   the identity is loaded (`generation`'s docs).
//!
//! A file that does not parse has no identity ([`identity`] says why);
//! rustc reports the error when the build is tried.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use syn::visit::Visit;

/// One source of the game's code: a label that names it within the project
/// (it is hashed too) and its text.
pub struct Source {
    pub label: String,
    pub text: String,
    /// Rust code (reduced before hashing); manifests and lock files count whole.
    pub rust: bool,
}

/// The game's sources: for every package its manifest, `build.rs` and the
/// `.rs` files under `src/`, and the workspace's lock file.
pub fn collect(packages: &[(String, PathBuf)], workspace_root: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    let mut add = |label: String, path: &Path, rust: bool| {
        if let Ok(text) = std::fs::read_to_string(path) {
            out.push(Source { label, text, rust });
        }
    };
    for (name, manifest) in packages {
        let Some(dir) = manifest.parent() else { continue };
        add(format!("{name}/Cargo.toml"), manifest, false);
        add(format!("{name}/build.rs"), &dir.join("build.rs"), false);
        let mut files = Vec::new();
        rust_files(&dir.join("src"), &mut files);
        files.sort();
        for file in files {
            let rel = file.strip_prefix(dir).unwrap_or(&file).to_string_lossy().replace('\\', "/");
            add(format!("{name}/{rel}"), &file, true);
        }
    }
    add("Cargo.lock".into(), &workspace_root.join("Cargo.lock"), false);
    out
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The identity of the game's code in `sources` (module docs): letters and
/// digits, usable in a file name and as rustc's `-C metadata`. `salt` makes
/// another identity of the same code (Recompile "from scratch").
pub fn identity(sources: &[Source], release: bool, salt: u32) -> Result<String, String> {
    let mut files = Vec::new();
    for source in sources.iter().filter(|s| s.rust) {
        let file = syn::parse_file(&source.text).map_err(|e| {
            let at = e.span().start();
            format!("{}:{}:{}: {e}", source.label, at.line, at.column + 1)
        })?;
        files.push((source.label.as_str(), file));
    }
    // Functions an attribute names, anywhere in the game's code.
    let mut named = AttributeNames::default();
    for (_, file) in &files {
        named.visit_file(file);
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for source in sources.iter().filter(|s| !s.rust) {
        (source.label.as_str(), source.text.as_str()).hash(&mut hasher);
    }
    for (label, mut file) in files {
        reduce_items(&mut file.items, &named.0);
        (label, without_docs(file.into_token_stream()).to_string()).hash(&mut hasher);
    }
    let profile = if release { 'r' } else { 'd' };
    let salt = if salt == 0 { String::new() } else { format!("s{salt}") };
    Ok(format!("{profile}{:016x}{salt}", hasher.finish()))
}

/// What a Rust source file's identity is taken over, as text (for tests and
/// for seeing why two versions differ).
pub fn reduced(text: &str) -> Result<String, String> {
    let mut file = syn::parse_file(text).map_err(|e| e.to_string())?;
    let mut named = AttributeNames::default();
    named.visit_file(&file);
    reduce_items(&mut file.items, &named.0);
    Ok(without_docs(file.into_token_stream()).to_string())
}

/// Every identifier in the file's attributes (but `#[doc]` and `#[derive]`).
#[derive(Default)]
struct AttributeNames(HashSet<String>);

impl<'ast> Visit<'ast> for AttributeNames {
    fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
        if attr.path().is_ident("doc") || attr.path().is_ident("derive") {
            return;
        }
        collect_idents(attr.meta.to_token_stream(), &mut self.0);
    }
}

fn collect_idents(tokens: TokenStream, out: &mut HashSet<String>) {
    for token in tokens {
        match token {
            TokenTree::Ident(i) => {
                out.insert(i.to_string());
            }
            TokenTree::Group(g) => collect_idents(g.stream(), out),
            _ => {}
        }
    }
}

/// Take out of `items` what does not decide the types (module docs).
fn reduce_items(items: &mut [syn::Item], named: &HashSet<String>) {
    for item in items {
        match item {
            syn::Item::Fn(f) => {
                if is_plain(&f.sig, &f.block, named) {
                    f.block.stmts.clear();
                }
            }
            syn::Item::Impl(i) => {
                let behaviour_only = match &i.trait_ {
                    None => true,
                    Some((_, path, _)) => path.segments.last().is_some_and(|s| s.ident == "Plugin"),
                };
                if !behaviour_only {
                    continue;
                }
                for item in &mut i.items {
                    if let syn::ImplItem::Fn(m) = item
                        && is_plain(&m.sig, &m.block, named)
                    {
                        m.block.stmts.clear();
                    }
                }
            }
            syn::Item::Const(c) => {
                if is_float(&c.ty) {
                    *c.expr = syn::Expr::Verbatim(TokenStream::new());
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, items)) = &mut m.content {
                    reduce_items(items, named);
                }
            }
            _ => {}
        }
    }
}

/// A function whose body only says what the game does.
fn is_plain(sig: &syn::Signature, block: &syn::Block, named: &HashSet<String>) -> bool {
    if sig.constness.is_some() || named.contains(&sig.ident.to_string()) {
        return false;
    }
    let text = sig.to_token_stream().to_string();
    if text.contains("HookContext") || text.contains("DeferredWorld") {
        return false;
    }
    let body = block.to_token_stream().to_string();
    if body.contains("configure_sets") || body.contains("ignore_ambiguity") {
        return false;
    }
    let mut items = DeclaresItems(false);
    items.visit_block(block);
    !items.0
}

/// Whether a block declares items of its own (`use` aside).
struct DeclaresItems(bool);

impl<'ast> Visit<'ast> for DeclaresItems {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if !matches!(item, syn::Item::Use(_)) {
            self.0 = true;
        }
    }
}

fn is_float(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(p) if p.qself.is_none() && (p.path.is_ident("f32") || p.path.is_ident("f64")))
}

/// `tokens` without doc attributes (`#[doc = "…"]`, `#![doc = "…"]`: what
/// `///` and `//!` are to the compiler).
fn without_docs(tokens: TokenStream) -> TokenStream {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let is_doc = |t: Option<&TokenTree>| {
        matches!(t, Some(TokenTree::Group(g)) if g.delimiter() == proc_macro2::Delimiter::Bracket
            && matches!(g.stream().into_iter().next(), Some(TokenTree::Ident(i)) if i == "doc"))
    };
    let is_punct = |t: Option<&TokenTree>, c: char| matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c);
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if is_punct(tokens.get(i), '#') {
            if is_doc(tokens.get(i + 1)) {
                i += 2;
                continue;
            }
            if is_punct(tokens.get(i + 1), '!') && is_doc(tokens.get(i + 2)) {
                i += 3;
                continue;
            }
        }
        match &tokens[i] {
            TokenTree::Group(g) => {
                let mut group = proc_macro2::Group::new(g.delimiter(), without_docs(g.stream()));
                group.set_span(g.span());
                out.push(TokenTree::Group(group));
            }
            other => out.push(other.clone()),
        }
        i += 1;
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> String {
        identity(&[Source { label: "g/src/lib.rs".into(), text: text.into(), rust: true }], false, 0).unwrap()
    }

    const GAME: &str = r#"
        //! A game.
        use bevy::prelude::*;

        /// Hit points.
        #[derive(Component, Reflect, Default)]
        #[reflect(Component, Default)]
        pub struct Hp {
            pub now: f32,
        }

        const SPEED: f32 = 4.0;
        const SLOTS: usize = 4;

        pub struct Game;

        impl Plugin for Game {
            fn build(&self, app: &mut App) {
                app.add_systems(Update, walk);
            }
        }

        impl Hp {
            pub fn full() -> Self {
                Self { now: 100.0 }
            }
        }

        fn walk(mut q: Query<&mut Transform>, time: Res<Time>) {
            for mut t in &mut q {
                t.translation.x += SPEED * time.delta_secs();
            }
        }
    "#;

    #[test]
    fn behaviour_keeps_the_identity() {
        let base = id(GAME);
        // A system's body, a method's body, the plugin's build, a tuning number.
        assert_eq!(base, id(&GAME.replace("t.translation.x += SPEED", "t.translation.z -= 2.0 * SPEED")));
        assert_eq!(base, id(&GAME.replace("now: 100.0", "now: 250.0")));
        assert_eq!(base, id(&GAME.replace("app.add_systems(Update, walk);", "app.add_systems(FixedUpdate, walk).init_resource::<Time>();")));
        assert_eq!(base, id(&GAME.replace("SPEED: f32 = 4.0", "SPEED: f32 = 9.5")));
        // Comments, docs and formatting.
        assert_eq!(base, id(&GAME.replace("/// Hit points.", "/// Health.\n        /// In points.")));
        assert_eq!(base, id(&GAME.replace("//! A game.", "// nothing")));
        assert_eq!(base, id(&GAME.replace("pub now: f32,", "pub   now : f32 , // left")));
    }

    #[test]
    fn data_makes_a_new_identity() {
        let base = id(GAME);
        for (what, from, to) in [
            ("a field", "pub now: f32,", "pub now: f32,\n pub max: f32,"),
            ("a field's type", "pub now: f32,", "pub now: f64,"),
            ("a derive", "#[derive(Component, Reflect, Default)]", "#[derive(Component, Reflect, Default, Clone)]"),
            ("a reflect attribute", "#[reflect(Component, Default)]", "#[reflect(Component)]"),
            ("a signature", "fn walk(mut q: Query<&mut Transform>, time: Res<Time>)", "fn walk(mut q: Query<&mut Transform>, time: Res<Time<Real>>)"),
            ("an integer constant", "SLOTS: usize = 4", "SLOTS: usize = 8"),
            ("a new type", "pub struct Game;", "pub struct Game;\n pub struct Other;"),
            ("a new function", "pub struct Game;", "pub struct Game;\n fn other() {}"),
        ] {
            assert!(GAME.contains(from), "{what}");
            assert_ne!(base, id(&GAME.replace(from, to)), "{what}");
        }
    }

    #[test]
    fn bodies_the_engine_keeps_a_pointer_to_count() {
        let with = |extra: &str| format!("{GAME}\n{extra}");
        // A trait impl other than Plugin.
        let default_a = with("impl Default for Game { fn default() -> Self { let _ = 1; Game } }");
        let default_b = with("impl Default for Game { fn default() -> Self { let _ = 2; Game } }");
        assert_ne!(id(&default_a), id(&default_b));
        // A component hook.
        let hook_a = with("fn on_add(mut world: DeferredWorld, ctx: HookContext) { let _ = 1; }");
        let hook_b = with("fn on_add(mut world: DeferredWorld, ctx: HookContext) { let _ = 2; }");
        assert_ne!(id(&hook_a), id(&hook_b));
        // A function an attribute names.
        let required_a = with("#[derive(Component)]\n#[require(Hp = full_hp())]\nstruct Unit;\nfn full_hp() -> Hp { Hp { now: 1.0 } }");
        let required_b = with("#[derive(Component)]\n#[require(Hp = full_hp())]\nstruct Unit;\nfn full_hp() -> Hp { Hp { now: 2.0 } }");
        assert_ne!(id(&required_a), id(&required_b));
        // A const fn, and a function with a type of its own.
        assert_ne!(id(&with("const fn n() -> usize { 1 }")), id(&with("const fn n() -> usize { 2 }")));
        let local_a = with("fn f() { struct Local(u8); let _ = Local(1); }");
        let local_b = with("fn f() { struct Local(u16); let _ = Local(1); }");
        assert_ne!(id(&local_a), id(&local_b));
        // What a function says about system sets.
        let sets_a = with("fn setup(app: &mut App) { app.configure_sets(Update, A.before(B)); }");
        let sets_b = with("fn setup(app: &mut App) { app.configure_sets(Update, B.before(A)); }");
        assert_ne!(id(&sets_a), id(&sets_b));
        // ...but a plain function next to them is still free to change.
        let plain_a = with("impl Default for Game { fn default() -> Self { Game } }\nfn g() -> u8 { 1 }");
        let plain_b = with("impl Default for Game { fn default() -> Self { Game } }\nfn g() -> u8 { 2 }");
        assert_eq!(id(&plain_a), id(&plain_b));
    }

    #[test]
    fn modules_manifests_profile_and_salt() {
        let in_mod = |body: &str| format!("mod m {{ pub struct S(u8); pub fn f() -> u8 {{ {body} }} }}");
        assert_eq!(id(&in_mod("1")), id(&in_mod("2")));
        assert_ne!(id(&in_mod("1")), id(&in_mod("1").replace("S(u8)", "S(u16)")));

        let rust = || Source { label: "g/src/lib.rs".into(), text: GAME.into(), rust: true };
        let manifest = |text: &str| Source { label: "g/Cargo.toml".into(), text: text.into(), rust: false };
        let a = identity(&[manifest("[package]\nname = \"g\""), rust()], false, 0).unwrap();
        let b = identity(&[manifest("[package]\nname = \"g\"\n[dependencies]\nrand = \"0.9\""), rust()], false, 0).unwrap();
        assert_ne!(a, b, "a manifest counts whole");
        assert_ne!(a, identity(&[manifest("[package]\nname = \"g\""), rust()], true, 0).unwrap(), "release is another build");
        let salted = identity(&[manifest("[package]\nname = \"g\""), rust()], false, 3).unwrap();
        assert_ne!(a, salted);
        for id in [&a, &b, &salted] {
            assert!(id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric()), "{id}");
        }
    }

    #[test]
    fn a_file_that_does_not_parse_has_no_identity() {
        let err = identity(&[Source { label: "g/src/lib.rs".into(), text: "fn broken( {".into(), rust: true }], false, 0).unwrap_err();
        assert!(err.starts_with("g/src/lib.rs:1:"), "{err}");
    }

    #[test]
    fn the_reduced_text_has_no_plain_bodies() {
        let text = reduced(GAME).unwrap();
        assert!(!text.contains("translation"), "{text}");
        assert!(!text.contains("100.0") && !text.contains("4.0"), "{text}");
        assert!(text.contains("SLOTS : usize = 4"), "{text}");
        assert!(!text.contains("Hit points"), "{text}");
    }
}
