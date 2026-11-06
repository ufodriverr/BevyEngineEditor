//! A small stateful syntax highlighter for the Code tab: Rust, Rhai, WGSL, RON
//! and TOML. It works line by line (the state carries block comments and
//! multi-line strings to the next line), so the read-only viewer can highlight
//! only the visible rows of a big file.
//!
//! (egui_extras' built-in highlighter was considered: without the heavy
//! `syntect` feature it colors every identifier alike and has no block
//! comments, escapes or lifetimes.)

use std::ops::Range;

use bevy_egui::egui::{self, Color32, FontId, TextFormat, text::LayoutJob};

use crate::source_index::Lang;

/// Highlighter state at a line boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HlState {
    #[default]
    Normal,
    Block {
        depth: u8,
        doc: bool,
    },
    Str,
    RawStr(u8),
    Backtick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Text,
    Comment,
    Doc,
    Keyword,
    Control,
    Type,
    Function,
    Macro,
    Number,
    Str,
    Lifetime,
    Attr,
    Punct,
}

pub fn color(tok: Tok) -> Color32 {
    match tok {
        Tok::Text => Color32::from_rgb(212, 212, 212),
        Tok::Comment => Color32::from_rgb(106, 153, 85),
        Tok::Doc => Color32::from_rgb(140, 180, 120),
        Tok::Keyword => Color32::from_rgb(86, 156, 214),
        Tok::Control => Color32::from_rgb(197, 134, 192),
        Tok::Type => Color32::from_rgb(78, 201, 176),
        Tok::Function => Color32::from_rgb(220, 220, 170),
        Tok::Macro => Color32::from_rgb(90, 180, 250),
        Tok::Number => Color32::from_rgb(181, 206, 168),
        Tok::Str => Color32::from_rgb(206, 145, 120),
        Tok::Lifetime => Color32::from_rgb(86, 156, 214),
        Tok::Attr => Color32::from_rgb(170, 160, 130),
        Tok::Punct => Color32::from_rgb(170, 170, 170),
    }
}

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "const", "crate", "dyn", "enum", "extern", "false", "fn", "impl", "in", "let", "mod", "move",
    "mut", "pub", "ref", "self", "Self", "static", "struct", "super", "trait", "true", "type", "union", "unsafe", "use",
    "where",
];
const RUST_CONTROL: &[&str] =
    &["break", "continue", "else", "for", "if", "loop", "match", "return", "while", "yield"];
const RUST_PRIMITIVES: &[&str] = &[
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
    "f32", "f64",
];
const RHAI_KEYWORDS: &[&str] = &[
    "let", "const", "fn", "private", "true", "false", "this", "global", "import", "export", "as", "is_shared", "Fn",
    "call", "curry", "in",
];
const RHAI_CONTROL: &[&str] =
    &["if", "else", "while", "loop", "for", "do", "until", "break", "continue", "return", "throw", "try", "catch", "switch"];
const WGSL_KEYWORDS: &[&str] = &[
    "fn", "let", "var", "const", "override", "struct", "alias", "true", "false", "enable", "requires", "diagnostic",
    "uniform", "storage", "read", "write", "read_write", "function", "private", "workgroup",
];
const WGSL_CONTROL: &[&str] =
    &["return", "if", "else", "for", "while", "loop", "break", "continue", "switch", "case", "default", "discard", "continuing"];
const WGSL_TYPES: &[&str] = &[
    "bool", "f16", "f32", "i32", "u32", "vec2", "vec3", "vec4", "vec2f", "vec3f", "vec4f", "vec2i", "vec3i", "vec4i",
    "vec2u", "vec3u", "vec4u", "mat2x2", "mat2x3", "mat2x4", "mat3x2", "mat3x3", "mat3x4", "mat4x2", "mat4x3", "mat4x4",
    "mat2x2f", "mat3x3f", "mat4x4f", "array", "ptr", "atomic", "sampler", "sampler_comparison", "texture_1d",
    "texture_2d", "texture_2d_array", "texture_3d", "texture_cube", "texture_cube_array", "texture_multisampled_2d",
    "texture_depth_2d", "texture_depth_2d_array", "texture_depth_cube", "texture_storage_2d",
];
const RON_KEYWORDS: &[&str] = &["true", "false", "Some", "None"];

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte length of the identifier at the start of `s`.
fn ident_len(s: &str) -> usize {
    s.char_indices().find(|(_, c)| !is_ident(*c)).map(|(i, _)| i).unwrap_or(s.len())
}

/// Tokenize one line (without its `\n`), appending `(range, token)` with ranges
/// offset by `base`. `state` is updated for the next line.
pub fn tokenize_line(line: &str, base: usize, state: &mut HlState, lang: Lang, out: &mut Vec<(Range<usize>, Tok)>) {
    let b = line.as_bytes();
    let n = line.len();
    let mut i = 0;
    let push = |out: &mut Vec<(Range<usize>, Tok)>, a: usize, z: usize, t: Tok| {
        if z > a {
            out.push((base + a..base + z, t));
        }
    };
    let slash_comments = matches!(lang, Lang::Rust | Lang::Rhai | Lang::Wgsl | Lang::Ron);
    while i < n {
        match *state {
            HlState::Block { depth, doc } => {
                let start = i;
                let mut d = depth;
                while i < n {
                    if b[i] == b'*' && i + 1 < n && b[i + 1] == b'/' {
                        i += 2;
                        d -= 1;
                        if d == 0 {
                            break;
                        }
                    } else if b[i] == b'/' && i + 1 < n && b[i + 1] == b'*' {
                        i += 2;
                        d += 1;
                    } else {
                        i += 1;
                    }
                }
                *state = if d == 0 { HlState::Normal } else { HlState::Block { depth: d, doc } };
                push(out, start, i, if doc { Tok::Doc } else { Tok::Comment });
                continue;
            }
            HlState::Str => {
                let start = i;
                while i < n {
                    if b[i] == b'\\' {
                        i += 2;
                    } else if b[i] == b'"' {
                        i += 1;
                        *state = HlState::Normal;
                        break;
                    } else {
                        i += 1;
                    }
                }
                i = i.min(n);
                push(out, start, i, Tok::Str);
                continue;
            }
            HlState::RawStr(h) => {
                let start = i;
                while i < n {
                    if b[i] == b'"' && b[i + 1..].iter().take(h as usize).filter(|&&x| x == b'#').count() == h as usize {
                        i += 1 + h as usize;
                        *state = HlState::Normal;
                        break;
                    }
                    i += 1;
                }
                push(out, start, i, Tok::Str);
                continue;
            }
            HlState::Backtick => {
                let start = i;
                while i < n {
                    i += 1;
                    if b[i - 1] == b'`' {
                        *state = HlState::Normal;
                        break;
                    }
                }
                push(out, start, i, Tok::Str);
                continue;
            }
            HlState::Normal => {}
        }
        let rest = &line[i..];
        let c = rest.chars().next().unwrap_or(' ');
        let clen = c.len_utf8();
        // Whitespace.
        if c.is_whitespace() {
            let len = rest.char_indices().find(|(_, c)| !c.is_whitespace()).map(|(k, _)| k).unwrap_or(rest.len());
            push(out, i, i + len, Tok::Text);
            i += len;
            continue;
        }
        // Comments.
        if (slash_comments && rest.starts_with("//")) || (lang == Lang::Toml && c == '#') {
            let doc = (rest.starts_with("///") && !rest.starts_with("////")) || rest.starts_with("//!");
            push(out, i, n, if doc { Tok::Doc } else { Tok::Comment });
            return;
        }
        if slash_comments && rest.starts_with("/*") {
            let doc = rest.starts_with("/**") || rest.starts_with("/*!");
            *state = HlState::Block { depth: 1, doc };
            push(out, i, i + 2, if doc { Tok::Doc } else { Tok::Comment });
            i += 2;
            continue;
        }
        // Strings.
        if c == '"' {
            *state = HlState::Str;
            push(out, i, i + 1, Tok::Str);
            i += 1;
            continue;
        }
        if lang == Lang::Rhai && c == '`' {
            *state = HlState::Backtick;
            push(out, i, i + 1, Tok::Str);
            i += 1;
            continue;
        }
        if lang == Lang::Rust && (c == 'r' || c == 'b') {
            let skip_b = usize::from(rest.starts_with("br"));
            let after_r = &rest[(1 + skip_b).min(rest.len())..];
            if c == 'r' || skip_b == 1 {
                let hashes = after_r.bytes().take_while(|&x| x == b'#').count();
                if after_r[hashes..].starts_with('"') {
                    let open = 1 + skip_b + hashes + 1;
                    *state = HlState::RawStr(hashes as u8);
                    push(out, i, i + open, Tok::Str);
                    i += open;
                    continue;
                }
            }
            if c == 'b' && after_r.starts_with('"') && skip_b == 0 {
                // b"bytes"
                *state = HlState::Str;
                push(out, i, i + 2, Tok::Str);
                i += 2;
                continue;
            }
        }
        // Char literal / lifetime.
        if c == '\'' && matches!(lang, Lang::Rust | Lang::Rhai | Lang::Ron) {
            let r = &rest[1..];
            if r.starts_with('\\') {
                let end = r[1..].find('\'').map(|k| k + 3).unwrap_or(rest.len());
                push(out, i, i + end, Tok::Str);
                i += end;
                continue;
            }
            if let Some(ch) = r.chars().next() {
                let l = ch.len_utf8();
                if r[l..].starts_with('\'') {
                    push(out, i, i + 2 + l, Tok::Str);
                    i += 2 + l;
                    continue;
                }
                if lang == Lang::Rust && is_ident_start(ch) {
                    let len = 1 + ident_len(r);
                    push(out, i, i + len, Tok::Lifetime);
                    i += len;
                    continue;
                }
            }
        }
        // Attributes.
        if lang == Lang::Rust && c == '#' && (rest.starts_with("#[") || rest.starts_with("#![")) {
            let mut depth = 0;
            let mut end = rest.len();
            for (k, ch) in rest.char_indices() {
                match ch {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            end = k + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            push(out, i, i + end, Tok::Attr);
            i += end;
            continue;
        }
        if lang == Lang::Wgsl && c == '@' {
            let len = 1 + ident_len(&rest[1..]);
            push(out, i, i + len, Tok::Attr);
            i += len;
            continue;
        }
        if lang == Lang::Toml && c == '[' && line[..i].trim().is_empty() {
            push(out, i, n, Tok::Type);
            return;
        }
        // Numbers.
        if c.is_ascii_digit() {
            let mut k = 0;
            let rb = rest.as_bytes();
            while k < rb.len() {
                let x = rb[k];
                if x.is_ascii_alphanumeric() || x == b'_' || (x == b'.' && k + 1 < rb.len() && rb[k + 1].is_ascii_digit()) {
                    k += 1;
                } else {
                    break;
                }
            }
            push(out, i, i + k, Tok::Number);
            i += k;
            continue;
        }
        // Identifiers.
        if is_ident_start(c) {
            let len = ident_len(rest);
            let word = &rest[..len];
            let after = &rest[len..];
            let next = after.trim_start();
            let tok = classify(word, after, next, lang, &line[..i]);
            let mut end = len;
            if tok == Tok::Macro && after.starts_with('!') {
                end += 1;
            }
            push(out, i, i + end, tok);
            i += end;
            continue;
        }
        push(out, i, i + clen, Tok::Punct);
        i += clen;
    }
}

fn classify(word: &str, after: &str, next: &str, lang: Lang, before: &str) -> Tok {
    let upper = word.starts_with(|c: char| c.is_uppercase());
    let after_fn = before.trim_end().strip_suffix("fn").is_some_and(|b| b.is_empty() || b.ends_with(|c: char| !is_ident(c)));
    if after_fn && matches!(lang, Lang::Rust | Lang::Rhai | Lang::Wgsl) {
        return Tok::Function;
    }
    match lang {
        Lang::Rust => {
            if after.starts_with('!') && !after.starts_with("!=") {
                Tok::Macro
            } else if RUST_CONTROL.contains(&word) {
                Tok::Control
            } else if RUST_KEYWORDS.contains(&word) {
                Tok::Keyword
            } else if RUST_PRIMITIVES.contains(&word) {
                Tok::Type
            } else if next.starts_with('(') || next.starts_with("::<") {
                if upper { Tok::Type } else { Tok::Function }
            } else if upper {
                Tok::Type
            } else {
                Tok::Text
            }
        }
        Lang::Rhai => {
            if RHAI_CONTROL.contains(&word) {
                Tok::Control
            } else if RHAI_KEYWORDS.contains(&word) {
                Tok::Keyword
            } else if next.starts_with('(') {
                Tok::Function
            } else if upper {
                Tok::Type
            } else {
                Tok::Text
            }
        }
        Lang::Wgsl => {
            if WGSL_CONTROL.contains(&word) {
                Tok::Control
            } else if WGSL_KEYWORDS.contains(&word) {
                Tok::Keyword
            } else if WGSL_TYPES.contains(&word) || upper {
                Tok::Type
            } else if next.starts_with('(') {
                Tok::Function
            } else {
                Tok::Text
            }
        }
        Lang::Ron => {
            if RON_KEYWORDS.contains(&word) {
                Tok::Keyword
            } else if upper {
                Tok::Type
            } else if next.starts_with(':') && !next.starts_with("::") {
                Tok::Function
            } else {
                Tok::Text
            }
        }
        Lang::Toml => {
            if word == "true" || word == "false" {
                Tok::Keyword
            } else if before.trim().is_empty() && (next.starts_with('=') || next.starts_with('.')) {
                Tok::Function
            } else {
                Tok::Text
            }
        }
        Lang::Other => Tok::Text,
    }
}

/// Highlighter state at the start of every line of `text`.
pub fn line_states(text: &str, lang: Lang) -> Vec<HlState> {
    let mut states = Vec::new();
    let mut state = HlState::Normal;
    let mut scratch = Vec::new();
    for line in text.split('\n') {
        states.push(state);
        scratch.clear();
        tokenize_line(line, 0, &mut state, lang, &mut scratch);
        if state == HlState::Str && lang != Lang::Rust && lang != Lang::Rhai {
            state = HlState::Normal; // only Rust / Rhai strings span lines
        }
    }
    states
}

/// Tokens for a whole (multi-line) text.
pub fn tokenize_text(text: &str, lang: Lang) -> Vec<(Range<usize>, Tok)> {
    let mut out = Vec::new();
    let mut state = HlState::Normal;
    let mut base = 0;
    for line in text.split('\n') {
        tokenize_line(line, base, &mut state, lang, &mut out);
        if state == HlState::Str && lang != Lang::Rust && lang != Lang::Rhai {
            state = HlState::Normal;
        }
        base += line.len() + 1;
    }
    out
}

/// Build a layout job; bytes not covered by a token use the plain text color.
/// `marks` paint a background behind byte ranges (find results).
pub fn layout_job(text: &str, tokens: &[(Range<usize>, Tok)], font: &FontId, marks: &[(Range<usize>, Color32)]) -> LayoutJob {
    let mut job = LayoutJob { wrap: egui::text::TextWrapping::no_max_width(), ..Default::default() };
    job.text = text.to_string();
    let mut pos = 0;
    let add = |job: &mut LayoutJob, range: Range<usize>, tok: Tok| {
        // Split by marks.
        let mut a = range.start;
        while a < range.end {
            let mut z = range.end;
            let mut bg = Color32::TRANSPARENT;
            for (m, c) in marks {
                if m.start <= a && a < m.end {
                    z = z.min(m.end);
                    bg = *c;
                } else if m.start > a && m.start < z {
                    z = m.start;
                }
            }
            job.sections.push(egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: a..z,
                format: TextFormat { font_id: font.clone(), color: color(tok), background: bg, ..Default::default() },
            });
            a = z;
        }
    };
    for (r, t) in tokens {
        if r.start >= text.len() || r.start < pos {
            continue;
        }
        let r = r.start..r.end.min(text.len());
        if r.start > pos {
            add(&mut job, pos..r.start, Tok::Text);
        }
        add(&mut job, r.clone(), *t);
        pos = r.end;
    }
    if pos < text.len() {
        add(&mut job, pos..text.len(), Tok::Text);
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(line: &str, lang: Lang) -> Vec<(&str, Tok)> {
        let mut out = Vec::new();
        let mut st = HlState::Normal;
        tokenize_line(line, 0, &mut st, lang, &mut out);
        out.into_iter().map(|(r, t)| (&line[r], t)).filter(|(s, _)| !s.trim().is_empty()).collect()
    }

    #[test]
    fn rust_tokens() {
        let t = toks(r#"#[derive(Component)] pub fn move_player<'a>(q: Query<&'a Player>) { let s = "x\"y"; println!("{}", 1.5e3); }"#, Lang::Rust);
        assert_eq!(t[0], ("#[derive(Component)]", Tok::Attr));
        assert!(t.contains(&("pub", Tok::Keyword)));
        assert!(t.contains(&("move_player", Tok::Function)));
        assert!(t.contains(&("'a", Tok::Lifetime)));
        assert!(t.contains(&("Query", Tok::Type)));
        assert!(t.contains(&("println!", Tok::Macro)));
        assert!(t.contains(&("1.5e3", Tok::Number)));
        assert!(t.iter().any(|(s, k)| *k == Tok::Str && s.contains("\\\"")));
    }

    #[test]
    fn block_comments_span_lines() {
        let text = "a /* one\ntwo */ b\nr#\"raw\nstill\"# c";
        let states = line_states(text, Lang::Rust);
        assert_eq!(states[1], HlState::Block { depth: 1, doc: false });
        assert_eq!(states[2], HlState::Normal);
        assert_eq!(states[3], HlState::RawStr(1));
        let all = tokenize_text(text, Lang::Rust);
        let c = all.iter().find(|(r, _)| &text[r.clone()] == "c").unwrap();
        assert_eq!(c.1, Tok::Text);
    }

    #[test]
    fn job_covers_text_and_marks() {
        let text = "let x = 1;";
        let tokens = tokenize_text(text, Lang::Rhai);
        let job = layout_job(text, &tokens, &FontId::monospace(12.0), &[(4..5, Color32::YELLOW)]);
        let covered: usize = job.sections.iter().map(|s| s.byte_range.len()).sum();
        assert_eq!(covered, text.len());
        assert!(job.sections.iter().any(|s| s.byte_range == (4..5) && s.format.background == Color32::YELLOW));
    }
}
