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
//!   parameter);
//! - `const fn`s (they can size an array) and functions that declare items
//!   of their own (a type inside a function is still a type);
//! - functions that call `configure_sets` or `ignore_ambiguity`: what they
//!   say about system sets stays in the engine's schedules for as long as
//!   the identity is loaded (`generation`'s docs);
//! - **what that code names**: a function or a float constant used by what
//!   is left after the removal (in an attribute like
//!   `#[require(Hp = full_hp())]`, in a `Default` impl, in a hook, in
//!   another constant, in a type). Constants are followed all the way
//!   (`[u8; CELLS]` with `CELLS = (W * W) as usize` and `W: f32`), because
//!   they can decide a layout. Functions are followed one step: a helper
//!   that a `Default` impl calls counts, a helper of that helper does not
//!   (measured on a 12,000 line game, one step makes 4 in 100 functions
//!   slow to edit, all the way 95 in 100). An edit to such a deeper helper
//!   is safe to load, but the engine's own calls into the old library
//!   (a required component's constructor, a drop) keep the old behaviour
//!   until the next full build.
//!   Names are compared as plain identifiers, so a function that shares
//!   its name with one used there counts too (more full builds, never a
//!   wrong reuse). What is set-up *text* (the `configure_sets` functions)
//!   names nothing: the systems a plugin's `build` adds stay free.
//!
//! A function body also counts as text when it may hold a type made by a
//! macro: it calls one of the game's own `macro_rules!` macros that can
//! declare an item, hands an item to any macro, or uses a macro from
//! elsewhere as a statement that is not one of the well-known ones
//! (`println!`, `assert!`, `info!`…).
//!
//! What it reads: every `.rs` file under each of the game's packages
//! (wherever the manifest points its targets), the files those name in
//! `include!`, `include_str!` and `include_bytes!` (data can size a type),
//! the packages' manifests and `build.rs`, a procedural-macro package
//! whole, the workspace's manifest, `.cargo/config.toml` and lock file.
//! Not covered: files a build script generates or a macro reads by a path
//! that is not written out; a game that does that should be rebuilt with
//! Recompile Game Code From Scratch.
//!
//! Some games can't be loaded twice under one identity at all: a plugin
//! that registers component hooks or required components by hand
//! (`register_component_hooks`, `register_required_components`) panics the
//! second time, because the first registration is still there. For those
//! every build is a new identity ([`reusable`]).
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

/// The game's sources: for every package its manifest and the `.rs` files
/// under its folder (`build.rs` counts whole), and the workspace's lock file.
pub fn collect(packages: &[(String, PathBuf)], workspace_root: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    // Files that count whole, by their bytes (not every one of them is text).
    let mut whole = |label: String, path: &Path, out: &mut Vec<Source>| {
        if seen.insert(path.to_path_buf())
            && let Ok(bytes) = std::fs::read(path)
        {
            let text = String::from_utf8(bytes).unwrap_or_else(|e| format!("{} bytes, hash {:x}", e.as_bytes().len(), hash_of(e.as_bytes())));
            out.push(Source { label, text, rust: false });
        }
    };
    for (name, manifest) in packages {
        let Some(dir) = manifest.parent() else { continue };
        whole(format!("{name}/Cargo.toml"), manifest, &mut out);
        // A procedural macro writes code: all of it counts.
        let proc_macro = std::fs::read_to_string(manifest).is_ok_and(|text| is_proc_macro(&text));
        let mut files = Vec::new();
        rust_files(dir, &mut files);
        files.sort();
        for file in files {
            let rel = file.strip_prefix(dir).unwrap_or(&file).to_string_lossy().replace('\\', "/");
            // A build script decides what is compiled: any change to it counts.
            if proc_macro || rel == "build.rs" {
                whole(format!("{name}/{rel}"), &file, &mut out);
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            // What the file pulls in by name: data that can size a type
            // (`include_bytes!`), code from outside the package's folder.
            for included in included_files(&text) {
                let path = editor_runtime::project::absolute(&file.parent().unwrap_or(dir).join(&included));
                if path.extension().is_none_or(|e| e != "rs") || !path.starts_with(editor_runtime::project::absolute(dir)) {
                    whole(format!("{name}/{rel} includes {included}"), &path, &mut out);
                }
            }
            out.push(Source { label: format!("{name}/{rel}"), text, rust: true });
        }
    }
    // The workspace's own settings: features of shared dependencies,
    // profiles, flags.
    whole("workspace Cargo.toml".into(), &workspace_root.join("Cargo.toml"), &mut out);
    whole("workspace .cargo/config.toml".into(), &workspace_root.join(".cargo").join("config.toml"), &mut out);
    whole("Cargo.lock".into(), &workspace_root.join("Cargo.lock"), &mut out);
    out
}

fn hash_of(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// `proc-macro = true` in a manifest's `[lib]`.
fn is_proc_macro(manifest: &str) -> bool {
    manifest.lines().any(|line| {
        let line: String = line.split('#').next().unwrap_or_default().chars().filter(|c| !c.is_whitespace()).collect();
        line == "proc-macro=true" || line == "proc_macro=true"
    })
}

/// The paths a source names in `include!("…")`, `include_str!("…")` and
/// `include_bytes!("…")` (literal paths, as written).
fn included_files(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for name in ["include_bytes!", "include_str!", "include!"] {
        let mut rest = text;
        while let Some(at) = rest.find(name) {
            rest = &rest[at + name.len()..];
            let Some(args) = rest.trim_start().strip_prefix(['(', '[', '{']) else { continue };
            if let Some(path) = args.trim_start().strip_prefix('"').and_then(|p| p.split('"').next())
                && !path.is_empty()
            {
                out.push(path.to_string());
            }
        }
    }
    out
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            // Not cargo's output, not hidden folders, not another package.
            if name == "target" || name.starts_with('.') || path.join("Cargo.toml").is_file() {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The identity of the game's code in `sources` (module docs): letters and
/// digits, usable in a file name and as rustc's `-C metadata`. `salt` makes
/// another identity of the same code.
pub fn identity(sources: &[Source], release: bool, salt: u32) -> Result<String, String> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts(sources)?.hash(&mut hasher);
    let profile = if release { 'r' } else { 'd' };
    let salt = if salt == 0 { String::new() } else { format!("s{salt}") };
    Ok(format!("{profile}{:016x}{salt}", hasher.finish()))
}

/// What the identity is made of, per source: its label and a hash of what
/// counts in it (to say which file made an identity new).
pub fn parts(sources: &[Source]) -> Result<Vec<(String, u64)>, String> {
    let hash = |text: &str| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    };
    let mut files = Vec::new();
    for source in sources.iter().filter(|s| s.rust) {
        let file = syn::parse_file(&source.text).map_err(|e| {
            let at = e.span().start();
            format!("{}:{}:{}: {e}", source.label, at.line, at.column + 1)
        })?;
        files.push(file);
    }
    let mut out: Vec<(String, u64)> = sources.iter().filter(|s| !s.rust).map(|s| (s.label.clone(), hash(&s.text))).collect();
    let labels = sources.iter().filter(|s| s.rust).map(|s| s.label.clone());
    out.extend(labels.zip(reduce_all(&files)).map(|(label, text)| (label, hash(&text))));
    Ok(out)
}

/// The labels whose part differs between two [`parts`] (changed, new or gone).
pub fn changed_parts(before: &[(String, u64)], now: &[(String, u64)]) -> Vec<String> {
    let differs = |a: &[(String, u64)], b: &[(String, u64)]| -> Vec<String> {
        a.iter().filter(|(label, hash)| b.iter().find(|(l, _)| l == label).is_none_or(|(_, h)| h != hash)).map(|(l, _)| l.clone()).collect()
    };
    let mut out = differs(now, before);
    for label in differs(before, now) {
        if !out.contains(&label) {
            out.push(label);
        }
    }
    out
}

/// Whether a library of this code can be loaded in place of one with the
/// same identity (module docs): not when it registers hooks or required
/// components by hand, which Bevy takes once per component type.
pub fn reusable(sources: &[Source]) -> bool {
    const ONCE: [&str; 3] = ["register_component_hooks", "register_required_components", "register_disabling_component"];
    !sources.iter().filter(|s| s.rust).any(|s| ONCE.iter().any(|name| s.text.contains(name)))
}

/// What a Rust source file's identity is taken over, as text (for tests and
/// for seeing why two versions differ).
pub fn reduced(text: &str) -> Result<String, String> {
    let file = syn::parse_file(text).map_err(|e| e.to_string())?;
    Ok(reduce_all(&[file]).remove(0))
}

/// The files' texts with what does not decide the types taken out (module
/// docs): first everything that may go, then what the rest names is put
/// back until nothing changes.
fn reduce_all(files: &[syn::File]) -> Vec<String> {
    let kept = pinned_names(files, HELPER_DEPTH);
    reduce(files, &kept, View::Identity, &mut Removed::default())
        .into_iter()
        .map(|file| without_docs(file.into_token_stream()).to_string())
        .collect()
}

/// How many calls deep a function counts below the code the engine keeps
/// pointers to (module docs).
const HELPER_DEPTH: usize = 1;

fn reduce(files: &[syn::File], kept: &Kept, view: View, removed: &mut Removed) -> Vec<syn::File> {
    files
        .iter()
        .map(|file| {
            let mut file = file.clone();
            reduce_items(&mut file.items, kept, view, removed);
            file
        })
        .collect()
}

/// Names of what would be removed and is not: `fns` are functions, `consts`
/// float constants.
#[derive(Default)]
struct Kept {
    fns: HashSet<String>,
    consts: HashSet<String>,
    /// The game's own `macro_rules!` macros that can declare an item: a
    /// function that calls one may hold a type ([`CallsItemMacro`]).
    item_macros: HashSet<String>,
    /// The game's other macros.
    plain_macros: HashSet<String>,
}

/// Names of what a reduction took out.
#[derive(Default)]
struct Removed {
    fns: HashSet<String>,
    consts: HashSet<String>,
}

/// The functions and float constants that the code the engine keeps
/// pointers to names: functions down to `depth` calls deep, constants all
/// the way (they can size a type).
fn pinned_names(files: &[syn::File], depth: usize) -> Kept {
    let mut kept = Kept::default();
    for file in files {
        game_macros(&file.items, &mut kept);
    }
    let mut round = 0;
    loop {
        let mut removed = Removed::default();
        let mut uses = Uses::default();
        for file in reduce(files, &kept, View::Pointers, &mut removed) {
            uses.visit_file(&file);
        }
        // A constant can size a type declared anywhere that is hashed: also
        // in the bodies that count as text.
        let mut shown = Uses::default();
        for file in reduce(files, &kept, View::Identity, &mut Removed::default()) {
            shown.visit_file(&file);
        }
        let consts: Vec<String> = removed.consts.into_iter().filter(|name| uses.0.contains(name) || shown.0.contains(name)).collect();
        let fns: Vec<String> =
            if round < depth { removed.fns.into_iter().filter(|name| uses.0.contains(name)).collect() } else { Vec::new() };
        if consts.is_empty() && fns.is_empty() {
            return kept;
        }
        kept.consts.extend(consts);
        kept.fns.extend(fns);
        round += 1;
    }
}

/// Words that start an item which can hold or size a type.
const ITEM_WORDS: [&str; 10] = ["struct", "enum", "union", "type", "impl", "trait", "static", "const", "mod", "macro_rules"];

fn has_item_word(tokens: TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(ident) => ITEM_WORDS.iter().any(|word| ident == word),
        TokenTree::Group(group) => has_item_word(group.stream()),
        _ => false,
    })
}

/// Sort the `macro_rules!` macros defined in `items` into those that can
/// declare an item and the others.
fn game_macros(items: &[syn::Item], kept: &mut Kept) {
    for item in items {
        match item {
            syn::Item::Macro(m) if m.mac.path.is_ident("macro_rules") => {
                if let Some(name) = &m.ident {
                    let set = if has_item_word(m.mac.tokens.clone()) { &mut kept.item_macros } else { &mut kept.plain_macros };
                    set.insert(name.to_string());
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, items)) = &m.content {
                    game_macros(items, kept);
                }
            }
            _ => {}
        }
    }
}

/// Whether a block calls a macro that may declare an item in it (a type in
/// a function is still a type):
///
/// - one of the game's macros that can ([`Kept::item_macros`]);
/// - any macro that is handed an item (`make! { struct Tag(u8); }`);
/// - a macro from elsewhere used as a statement that is not one of the
///   well-known ones (`println!`, `assert!`, `info!`…).
struct CallsItemMacro<'a> {
    kept: &'a Kept,
    found: bool,
}

/// Statement macros that declare nothing.
const STATEMENT_MACROS: [&str; 41] = [
    "println", "eprintln", "print", "eprint", "dbg", "write", "writeln", "format", "panic", "todo", "unimplemented",
    "unreachable", "assert", "assert_eq", "assert_ne", "debug_assert", "debug_assert_eq", "debug_assert_ne", "info",
    "warn", "error", "debug", "trace", "info_once", "warn_once", "error_once", "debug_once", "trace_once", "once",
    "vec", "matches", "log", "children", "related", "bail", "ensure", "anyhow", "json", "compile_error", "info_span",
    "debug_span",
];

impl<'ast> Visit<'ast> for CallsItemMacro<'_> {
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let name = mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if self.kept.item_macros.contains(&name) || has_item_word(mac.tokens.clone()) {
            self.found = true;
        }
    }

    fn visit_stmt_macro(&mut self, stmt: &'ast syn::StmtMacro) {
        let name = stmt.mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if !STATEMENT_MACROS.contains(&name.as_str()) && !self.kept.plain_macros.contains(&name) {
            self.found = true;
        }
        syn::visit::visit_stmt_macro(self, stmt);
    }
}

/// What a reduced text is for.
#[derive(Clone, Copy, PartialEq)]
enum View {
    /// The text the identity is hashed over.
    Identity,
    /// Only the code the engine keeps pointers to, for finding what that
    /// code names: without the bodies that count for what they *say*
    /// (system-set configuration, items of their own, `const fn`s), which
    /// don't make the functions they mention count.
    Pointers,
}

/// What happens to a function's body.
#[derive(PartialEq)]
enum Body {
    /// It only says what the game does.
    Plain,
    /// Its text counts, the functions it names don't.
    Text,
    /// The engine keeps a pointer to it (or to something that calls it).
    Pinned,
}

/// The names a file's code uses: the segments of every path (in
/// expressions, patterns and types), method names, and every identifier of
/// an attribute or of a macro's input (words in their strings too:
/// `#[serde(default = "full_hp")]`). Not the names items and fields are
/// declared with.
#[derive(Default)]
struct Uses(HashSet<String>);

impl Uses {
    fn tokens(&mut self, tokens: TokenStream) {
        for token in tokens {
            match token {
                TokenTree::Ident(ident) => {
                    self.0.insert(ident.to_string());
                }
                TokenTree::Group(group) => self.tokens(group.stream()),
                TokenTree::Literal(literal) => {
                    let text = literal.to_string();
                    if text.starts_with('"') {
                        let words = text.split(|c: char| !(c.is_alphanumeric() || c == '_'));
                        self.0.extend(words.filter(|w| !w.is_empty()).map(str::to_string));
                    }
                }
                TokenTree::Punct(_) => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for Uses {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.0.extend(path.segments.iter().map(|s| s.ident.to_string()));
        syn::visit::visit_path(self, path);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.0.insert(call.method.to_string());
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.tokens(mac.tokens.clone());
    }

    // `use tuning::W as WIDTH;`: what is used under the new name is `W`.
    fn visit_use_rename(&mut self, rename: &'ast syn::UseRename) {
        self.0.insert(rename.ident.to_string());
    }

    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        if !attribute.path().is_ident("doc") {
            self.tokens(attribute.meta.to_token_stream());
        }
    }
}

/// Take out of `items` what `view` does not show. `removed` gets the
/// names of what was taken out.
fn reduce_items(items: &mut [syn::Item], kept: &Kept, view: View, removed: &mut Removed) {
    for item in items {
        match item {
            syn::Item::Fn(f) => reduce_fn(&f.sig, &mut f.block, kept, view, removed),
            syn::Item::Impl(i) => {
                let behaviour_only = match &i.trait_ {
                    None => true,
                    Some((_, path, _)) => path.segments.last().is_some_and(|s| s.ident == "Plugin"),
                };
                if !behaviour_only {
                    continue;
                }
                for item in &mut i.items {
                    if let syn::ImplItem::Fn(m) = item {
                        reduce_fn(&m.sig, &mut m.block, kept, view, removed);
                    }
                }
            }
            syn::Item::Const(c) => {
                if is_float(&c.ty) && !kept.consts.contains(&c.ident.to_string()) {
                    *c.expr = syn::Expr::Verbatim(TokenStream::new());
                    removed.consts.insert(c.ident.to_string());
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, items)) = &mut m.content {
                    reduce_items(items, kept, view, removed);
                }
            }
            _ => {}
        }
    }
}

fn reduce_fn(sig: &syn::Signature, block: &mut syn::Block, kept: &Kept, view: View, removed: &mut Removed) {
    let body = body_kind(sig, block, kept);
    if body == Body::Plain || (body == Body::Text && view == View::Pointers) {
        block.stmts.clear();
        removed.fns.insert(sig.ident.to_string());
    }
}

fn body_kind(sig: &syn::Signature, block: &syn::Block, kept: &Kept) -> Body {
    // A `const fn` can size a type, and so can what it names.
    if sig.constness.is_some() || kept.fns.contains(&sig.ident.to_string()) {
        return Body::Pinned;
    }
    let text = sig.to_token_stream().to_string();
    if text.contains("HookContext") || text.contains("DeferredWorld") {
        return Body::Pinned;
    }
    let body = block.to_token_stream().to_string();
    if body.contains("configure_sets") || body.contains("ignore_ambiguity") {
        return Body::Text;
    }
    let mut items = DeclaresItems(false);
    items.visit_block(block);
    let mut macros = CallsItemMacro { kept, found: false };
    macros.visit_block(block);
    if items.0 || macros.found { Body::Text } else { Body::Plain }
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
        // What a function says about system sets...
        let sets_a = with("fn setup(app: &mut App) { app.configure_sets(Update, A.before(B)).add_systems(Update, walk); }");
        let sets_b = with("fn setup(app: &mut App) { app.configure_sets(Update, B.before(A)).add_systems(Update, walk); }");
        assert_ne!(id(&sets_a), id(&sets_b));
        // ...which does not make the systems it adds count.
        assert_eq!(id(&sets_a), id(&sets_a.replace("t.translation.x += SPEED", "t.translation.z -= SPEED")));
        assert_eq!(id(&sets_a), id(&sets_a.replace("SPEED: f32 = 4.0", "SPEED: f32 = 6.0")));
        // ...but a plain function next to them is still free to change.
        let plain_a = with("impl Default for Game { fn default() -> Self { Game } }\nfn g() -> u8 { 1 }");
        let plain_b = with("impl Default for Game { fn default() -> Self { Game } }\nfn g() -> u8 { 2 }");
        assert_eq!(id(&plain_a), id(&plain_b));
    }

    #[test]
    fn what_the_code_that_counts_names_counts_too() {
        let with = |extra: &str| format!("{GAME}\n{extra}");
        // A float constant that sizes a type.
        let sized_a = with("const W: f32 = 4.0;\nconst CELLS: usize = (W * W) as usize;\nstruct Grid([u8; CELLS]);");
        let sized_b = with("const W: f32 = 8.0;\nconst CELLS: usize = (W * W) as usize;\nstruct Grid([u8; CELLS]);");
        assert_ne!(id(&sized_a), id(&sized_b));
        // The same through a const fn.
        let fn_sized = |w: &str| with(&format!("const W: f32 = {w};\nconst fn cells() -> usize {{ (W * W) as usize }}\nstruct Grid([u8; cells()]);"));
        assert_ne!(id(&fn_sized("4.0")), id(&fn_sized("8.0")));
        // A helper a Default impl calls counts; that helper's own helper is
        // one step too far (module docs).
        let chain = |first: &str, second: &str| {
            with(&format!(
                "impl Default for Game {{ fn default() -> Self {{ let _ = first(); Game }} }}\nfn first() -> f32 {{ {first} + second() }}\nfn second() -> f32 {{ {second} }}"
            ))
        };
        assert_ne!(id(&chain("1.0", "1.0")), id(&chain("2.0", "1.0")));
        assert_eq!(id(&chain("1.0", "1.0")), id(&chain("1.0", "2.0")));
        // A name in a string of an attribute.
        let named = |n: &str| with(&format!("#[derive(Deserialize)]\nstruct Save {{ #[serde(default = \"start_hp\")] hp: f32 }}\nfn start_hp() -> f32 {{ {n} }}"));
        assert_ne!(id(&named("1.0")), id(&named("2.0")));
        // A function that only shares its name with a field (`Hp::now`) or
        // with a word of a doc comment is free.
        let field = |n: &str| with(&format!("/// Says now.\npub struct Clock;\nfn now() -> f32 {{ {n} }}\nfn says() -> f32 {{ {n} }}"));
        assert_eq!(id(&field("1.0")), id(&field("2.0")));
        // A float constant a Default impl reads.
        let read = |n: &str| with(&format!("const START: f32 = {n};\nimpl Default for Game {{ fn default() -> Self {{ let _ = START; Game }} }}"));
        assert_ne!(id(&read("1.0")), id(&read("2.0")));
        // The game's own SPEED is only read by a system: still free.
        assert_eq!(id(&read("1.0")), id(&read("1.0").replace("SPEED: f32 = 4.0", "SPEED: f32 = 5.0")));
    }

    #[test]
    fn layouts_decided_in_roundabout_ways() {
        let with = |extra: &str| format!("{GAME}\n{extra}");
        // A float constant that sizes a type declared inside a function.
        let local = |w: &str| with(&format!("const W: f32 = {w};\nfn spawn(mut c: Commands) {{ struct Grid([u8; W as usize]); c.spawn(Grid([0; W as usize])); }}"));
        assert_ne!(id(&local("4.0")), id(&local("8.0")));
        // The same constant under another name.
        let renamed = |w: &str| with(&format!("mod tuning {{ pub const W: f32 = {w}; }}\nuse tuning::W as WIDTH;\nstruct Grid([u8; WIDTH as usize]);"));
        assert_ne!(id(&renamed("4.0")), id(&renamed("8.0")));
        // A type made by one of the game's macros inside a function.
        let made = |ty: &str| {
            with(&format!(
                "macro_rules! tag {{ ($n:ident, $t:ty) => {{ #[derive(Component)] struct $n($t); }} }}\nfn spawn(mut c: Commands) {{ tag!(Tag, {ty}); c.spawn(Tag(1)); }}"
            ))
        };
        assert_ne!(id(&made("u8")), id(&made("u32")));
        // An item handed to a macro, and an unknown macro as a statement.
        let handed = |ty: &str| with(&format!("fn spawn() {{ let _ = keep!({{ struct Tag({ty}); Tag(1) }}); }}"));
        assert_ne!(id(&handed("u8")), id(&handed("u32")));
        let unknown = |n: &str| with(&format!("fn spawn() {{ other_crate::declare!({n}); }}"));
        assert_ne!(id(&unknown("1")), id(&unknown("2")));
        // The game's macros that declare nothing, and the well-known ones,
        // leave a body free.
        let plain = |n: &str| with(&format!("macro_rules! twice {{ ($e:expr) => {{ $e * 2.0 }} }}\nfn f() -> f32 {{ info!(\"{n}\"); twice!({n}); twice!({n}) }}"));
        assert_eq!(id(&plain("1.0")), id(&plain("2.0")));
    }

    #[test]
    fn what_a_source_pulls_in() {
        assert_eq!(
            included_files("const A: &[u8] = include_bytes!(\"map.bin\");\ninclude!( \"../gen/types.rs\" );\nlet s = include_str!(concat!(env!(\"OUT_DIR\"), \"/x\"));"),
            ["map.bin", "../gen/types.rs"]
        );
        assert!(is_proc_macro("[lib]\nproc-macro = true"));
        assert!(!is_proc_macro("[lib]\n# proc-macro = true\ncrate-type = [\"rlib\"]"));
    }

    #[test]
    fn games_that_cannot_be_loaded_twice_under_one_identity() {
        let rust = |text: &str| [Source { label: "g/src/lib.rs".into(), text: text.into(), rust: true }];
        assert!(reusable(&rust(GAME)));
        assert!(!reusable(&rust("fn build(app: &mut App) { app.register_required_components::<A, B>(); }")));
        assert!(!reusable(&rust("fn build(world: &mut World) { world.register_component_hooks::<A>().on_add(f); }")));
    }

    #[test]
    fn the_sources_of_a_package() {
        let dir = std::env::temp_dir().join(format!("bevy_editor_signature_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, text) in [
            ("Cargo.toml", "[package]"),
            ("build.rs", "fn main() {}"),
            ("src/lib.rs", "mod a;\nconst MAP: &[u8] = include_bytes!(\"../data/map.bin\");"),
            ("data/map.bin", "0123"),
            (".cargo/config.toml", "[build]"),
            ("src/a.rs", ""),
            ("code/other.rs", ""),
            ("target/debug/gen.rs", ""),
            (".hidden/x.rs", ""),
            ("nested/Cargo.toml", "[package]"),
            ("nested/src/lib.rs", ""),
            ("notes.txt", ""),
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::write(dir.join("Cargo.lock"), "lock").unwrap();
        let sources = collect(&[("g".into(), dir.join("Cargo.toml"))], &dir);
        let labels: Vec<(&str, bool)> = sources.iter().map(|s| (s.label.as_str(), s.rust)).collect();
        assert_eq!(
            labels,
            [
                ("g/Cargo.toml", false),
                ("g/build.rs", false),
                ("g/code/other.rs", true),
                ("g/src/a.rs", true),
                ("g/src/lib.rs includes ../data/map.bin", false),
                ("g/src/lib.rs", true),
                ("workspace .cargo/config.toml", false),
                ("Cargo.lock", false),
            ]
        );
        // The included data counts: another size of it is another identity.
        let before = identity(&sources, false, 0).unwrap();
        std::fs::write(dir.join("data/map.bin"), "01234567").unwrap();
        assert_ne!(before, identity(&collect(&[("g".into(), dir.join("Cargo.toml"))], &dir), false, 0).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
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
    fn which_file_made_the_identity_new() {
        let sources = |lib: &str, other: &str| {
            [
                Source { label: "g/Cargo.toml".into(), text: "[package]".into(), rust: false },
                Source { label: "g/src/lib.rs".into(), text: lib.into(), rust: true },
                Source { label: "g/src/other.rs".into(), text: other.into(), rust: true },
            ]
        };
        let before = parts(&sources(GAME, "fn f() -> u8 { 1 }")).unwrap();
        assert!(changed_parts(&before, &parts(&sources(GAME, "fn f() -> u8 { 2 }")).unwrap()).is_empty());
        let field = parts(&sources(&GAME.replace("pub now: f32,", "pub now: f64,"), "fn f() -> u8 { 1 }")).unwrap();
        assert_eq!(changed_parts(&before, &field), ["g/src/lib.rs"]);
        assert_eq!(changed_parts(&before, &before[..2]), ["g/src/other.rs"]);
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

    /// `BEVY_EDITOR_TEST_GAME=<a game's crates folder>`: what of it is pinned.
    #[test]
    #[ignore]
    fn what_is_pinned_in_a_game() {
        let Ok(dir) = std::env::var("BEVY_EDITOR_TEST_GAME") else { return };
        let mut paths = Vec::new();
        for package in std::fs::read_dir(&dir).unwrap().flatten() {
            rust_files(&package.path(), &mut paths);
        }
        paths.sort();
        let files: Vec<syn::File> = paths.iter().map(|p| syn::parse_file(&std::fs::read_to_string(p).unwrap()).unwrap()).collect();
        let mut all = Removed::default();
        reduce(&files, &Kept::default(), View::Identity, &mut all);
        println!("{} files, removable: {} functions, {} constants", files.len(), all.fns.len(), all.consts.len());
        for depth in [0, 1, 2, usize::MAX] {
            let kept = pinned_names(&files, depth);
            println!("depth {depth}: {} functions and {} constants pinned", kept.fns.len(), kept.consts.len());
            if depth == 1 {
                let mut names: Vec<&String> = kept.fns.iter().chain(&kept.consts).collect();
                names.sort();
                println!("{names:?}");
            }
        }
    }
}
