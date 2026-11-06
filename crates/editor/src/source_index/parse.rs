//! The line-by-line source scanner: a small lexer for strings, comments and
//! brace depth, Rust items with their containers and module paths, plugin and
//! system registrations, and the Rhai / WGSL symbols.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lex {
    Code,
    Block(u32),
    Str,
    RawStr(u8),
    Backtick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContainerKind {
    Impl,
    Trait,
    Mod,
}

#[derive(Clone, Debug)]
pub(super) struct Container {
    depth: i32,
    name: String,
    kind: ContainerKind,
}

pub(super) struct Parser<'a> {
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

pub(super) fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Leading identifier of `s` (after optional `r#`), and the rest.
pub(super) fn ident(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    let s = s.strip_prefix("r#").unwrap_or(s);
    let end = s.bytes().position(|b| !is_ident_byte(b)).unwrap_or(s.len());
    (&s[..end], &s[end..])
}

/// Index just past the bracket that closes the one at `s[0]` (`(`, `[`, `{` or `<`).
pub(super) fn matching_close(s: &str) -> Option<usize> {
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
pub(super) fn split_top(s: &str) -> Vec<&str> {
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
pub(super) fn leading_path(e: &str) -> (String, &str) {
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
pub(super) fn collect_systems(elem: &str, out: &mut Vec<String>) {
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
pub(super) fn collect_plugins(elem: &str, out: &mut Vec<String>) {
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

pub(super) fn shorten(s: &str, max: usize) -> String {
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
pub(super) fn bracket_balance(t: &str) -> i32 {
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
pub(super) fn capture_call(line: &str, open: usize, idx: usize, lines: &[&str]) -> Option<String> {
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
