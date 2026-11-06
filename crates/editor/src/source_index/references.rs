//! Find References: every place a name appears as a whole word in the indexed
//! files, outside comments and string literals. A text match by name (no type
//! checking), so two different `new`s are both listed; declarations of the
//! name (from the index) are marked.

use super::*;

/// One use of a name.
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    /// Index into [`SourceIndex::files`].
    pub file: u32,
    /// 1-based line.
    pub line: u32,
    /// 0-based char column of the name in the line.
    pub col: u32,
    /// The line, trimmed and shortened around the name.
    pub text: String,
    /// Char offset of the name in `text`.
    pub text_col: u32,
    /// The index has a declaration of the name on this line.
    pub declaration: bool,
}

/// The result of [`references`].
#[derive(Clone, Debug, Default)]
pub struct References {
    pub name: String,
    pub refs: Vec<Reference>,
    /// Stopped at the limit.
    pub truncated: bool,
    /// Files that contain at least one reference.
    pub files: usize,
}

/// Whether `name` is an identifier worth searching for.
pub fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_') && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// Every whole-word use of `name` in the indexed files (reads them from disk),
/// in index file order, then line order; at most `limit`.
pub fn references(index: &SourceIndex, name: &str, limit: usize) -> References {
    let mut out = References { name: name.to_string(), ..Default::default() };
    if !is_identifier(name) {
        return out;
    }
    let decls: std::collections::HashSet<(u32, u32)> =
        index.definitions(name, None).iter().map(|&i| (index.symbols[i as usize].file, index.symbols[i as usize].line)).collect();
    for (fi, file) in index.files.iter().enumerate() {
        if !file.lang.is_indexed() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file.path) else { continue };
        if !text.contains(name) {
            continue;
        }
        let before = out.refs.len();
        let room = limit.saturating_sub(before);
        for (line, col) in find_in_text(&text, name, file.lang).into_iter().take(room + 1) {
            if out.refs.len() >= limit {
                out.truncated = true;
                break;
            }
            let src = text.lines().nth(line as usize - 1).unwrap_or("");
            let (snippet, text_col) = snippet(src, col as usize);
            out.refs.push(Reference {
                file: fi as u32,
                line,
                col,
                text: snippet,
                text_col: text_col as u32,
                declaration: decls.contains(&(fi as u32, line)),
            });
        }
        if out.refs.len() > before {
            out.files += 1;
        }
        if out.truncated {
            break;
        }
    }
    out
}

/// (1-based line, 0-based char column) of each whole-word `name` in code:
/// not inside `//` or `/* */` comments, "strings", Rust raw strings
/// (`r#"…"#`) or lifetimes (`'a`). Rhai's `template ${strings}` count as code.
pub fn find_in_text(text: &str, name: &str, lang: Lang) -> Vec<(u32, u32)> {
    let is_id = |c: char| c.is_alphanumeric() || c == '_';
    let needle: Vec<char> = name.chars().collect();
    let mut out = Vec::new();
    let mut block = 0usize; // nesting depth of /* */ (Rust nests them)
    let mut in_str = false; // "…" can span lines
    let mut raw: Option<usize> = None; // inside r#"…"# with this many #s
    for (li, line) in text.lines().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let next = chars.get(i + 1).copied();
            if let Some(hashes) = raw {
                if c == '"' && (1..=hashes).all(|k| chars.get(i + k) == Some(&'#')) {
                    raw = None;
                    i += 1 + hashes;
                } else {
                    i += 1;
                }
                continue;
            }
            if block > 0 {
                if c == '*' && next == Some('/') {
                    block -= 1;
                    i += 2;
                } else if c == '/' && next == Some('*') && lang == Lang::Rust {
                    block += 1;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if in_str {
                if c == '\\' {
                    i += 2;
                } else {
                    if c == '"' {
                        in_str = false;
                    }
                    i += 1;
                }
                continue;
            }
            match c {
                '/' if next == Some('/') => break,
                '/' if next == Some('*') => {
                    block = 1;
                    i += 2;
                }
                '"' => {
                    in_str = true;
                    i += 1;
                }
                // A char literal ('x', '\n') or a lifetime ('a): skip the quote and the name after it.
                '\'' if lang == Lang::Rust => {
                    if chars.get(i + 2) == Some(&'\'') {
                        i += 3;
                    } else if next == Some('\\') {
                        i = chars[i + 1..].iter().position(|&ch| ch == '\'').map_or(chars.len(), |p| i + 2 + p);
                    } else {
                        i += 1;
                        while i < chars.len() && is_id(chars[i]) {
                            i += 1;
                        }
                    }
                }
                _ if is_id(c) => {
                    let start = i;
                    while i < chars.len() && is_id(chars[i]) {
                        i += 1;
                    }
                    // A raw string starts with r / br / cr, any number of #, then a quote.
                    let word: String = chars[start..i].iter().collect();
                    if lang == Lang::Rust && matches!(word.as_str(), "r" | "br" | "cr") {
                        let hashes = chars[i..].iter().take_while(|&&ch| ch == '#').count();
                        if chars.get(i + hashes) == Some(&'"') {
                            raw = Some(hashes);
                            i += hashes + 1;
                            continue;
                        }
                    }
                    if chars[start..i] == needle[..] {
                        out.push((li as u32 + 1, start as u32));
                    }
                }
                _ => i += 1,
            }
        }
    }
    out
}

/// The line trimmed, and cut to about 120 chars around `col` (with "…").
/// Returns the text and the name's char offset in it.
fn snippet(line: &str, col: usize) -> (String, usize) {
    const MAX: usize = 120;
    let chars: Vec<char> = line.chars().collect();
    let lead = chars.iter().take_while(|c| c.is_whitespace()).count().min(col);
    let body = &chars[lead..];
    let col = col - lead;
    let end_trim = body.iter().rev().take_while(|c| c.is_whitespace()).count();
    let body = &body[..body.len() - end_trim];
    if body.len() <= MAX {
        return (body.iter().collect(), col);
    }
    let start = col.saturating_sub(40);
    let end = (start + MAX).min(body.len());
    let mut s = String::new();
    let mut off = col - start;
    if start > 0 {
        s.push('…');
        off += 1;
    }
    s.extend(&body[start..end]);
    if end < body.len() {
        s.push('…');
    }
    (s, off)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_comments_strings_and_lifetimes() {
        let src = "// speed in a comment\n\
                   fn speed<'speed>(x: &'speed f32) -> f32 { let s = \"speed\"; speed2 + speed }\n\
                   /* speed\n speed */ let a = speed; /* x */ speed;\n\
                   let c = 'a'; let n = '\\n'; speed";
        let hits = find_in_text(src, "speed", Lang::Rust);
        assert_eq!(hits, vec![(2, 3), (2, 68), (4, 18), (4, 33), (5, 27)], "{hits:?}");
        // Raw strings, also over several lines and with quotes inside.
        let raw = "let a = r#\"speed \"x\" speed\"#; speed\nlet b = r\"speed\"; let c = br##\"a\n\"# speed\n\"## + speed;";
        assert_eq!(find_in_text(raw, "speed", Lang::Rust), vec![(1, 30), (4, 6)]);
        // Rhai: template strings are code, no lifetimes.
        let rhai = "let t = `${speed} m/s`; print(\"speed\"); fn f(speed) { speed }";
        assert_eq!(find_in_text(rhai, "speed", Lang::Rhai).len(), 3);
    }

    #[test]
    fn snippets_keep_the_name_in_view() {
        assert_eq!(snippet("    let a = speed;  ", 12), ("let a = speed;".into(), 8));
        let long = format!("{}speed{}", "x".repeat(200), "y".repeat(200));
        let (s, off) = snippet(&long, 200);
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert_eq!(s.chars().skip(off).take(5).collect::<String>(), "speed");
        assert!(!is_identifier("2x") && !is_identifier("a-b") && is_identifier("_a1"));
    }
}
