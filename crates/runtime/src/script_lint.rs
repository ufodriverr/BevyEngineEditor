//! Checks for Rhai scripts that compile but do something other than what is
//! written. The scripting plugin logs them as warnings when a script
//! compiles, and `editor.code_errors` lists them (`warnings`) without
//! playing, so an LLM sees them right after writing a script.
//!
//! * A `\n` (or `\t`, `\r`) inside a backtick string: Rhai backtick strings
//!   are raw, so it shows as two characters.
//! * Code outside a `fn`: the editor calls a script's functions (`start`,
//!   `update`, ...) and never runs the file top to bottom, so a top-level
//!   `let` / `const` / call is dead.
//!
//! A small scanner, not the Rhai parser: it skips comments and strings and
//! follows `${ .. }` inside backtick strings, which is all these checks need.

/// One finding. `line` and `column` are 1-based (columns count characters).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lint {
    pub line: u32,
    pub column: u32,
    pub message: String,
}

/// Lint a script's source.
pub fn lint(source: &str) -> Vec<Lint> {
    let mut scan = Scan { s: source.chars().collect(), i: 0, line: 1, column: 1, out: Vec::new() };
    scan.code(true);
    scan.out
}

struct Scan {
    s: Vec<char>,
    i: usize,
    line: u32,
    column: u32,
    out: Vec<Lint>,
}

impl Scan {
    fn peek(&self, k: usize) -> Option<char> {
        self.s.get(self.i + k).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek(0)?;
        self.i += 1;
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(c)
    }

    fn report(&mut self, message: String) {
        self.out.push(Lint { line: self.line, column: self.column, message });
    }

    /// Code up to the end of the file (`top`) or to the `}` that closes a
    /// `${ .. }` interpolation.
    fn code(&mut self, top: bool) {
        let mut depth = 0u32;
        // Top level: between `fn` and its body's `{`.
        let mut fn_header = false;
        let mut reported_top_level = false;
        while let Some(c) = self.peek(0) {
            if c == '/' && self.peek(1) == Some('/') {
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.bump();
                }
                continue;
            }
            if c == '/' && self.peek(1) == Some('*') {
                self.block_comment();
                continue;
            }
            if c.is_whitespace() {
                self.bump();
                continue;
            }
            if top && depth == 0 && !fn_header && !reported_top_level {
                let word = self.word();
                if word == "fn" || word == "private" {
                    fn_header = true;
                    for _ in 0..word.chars().count() {
                        self.bump();
                    }
                    continue;
                }
                self.report(
                    "code outside a fn never runs: the editor calls the script's functions (start, update, ...), \
                     it does not run the file; move it into start() or a fn"
                        .into(),
                );
                reported_top_level = true;
            }
            match c {
                '"' | '\'' => self.quoted(c),
                '`' => self.backtick(),
                '{' => {
                    depth += 1;
                    fn_header = false;
                    self.bump();
                }
                '}' if depth == 0 => {
                    self.bump();
                    if !top {
                        return;
                    }
                }
                '}' => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// The identifier starting here ("" if none).
    fn word(&self) -> String {
        self.s[self.i..].iter().take_while(|c| c.is_alphanumeric() || **c == '_').collect()
    }

    /// `/* .. */`, which nests in Rhai.
    fn block_comment(&mut self) {
        self.bump();
        self.bump();
        let mut depth = 1;
        while depth > 0 {
            match (self.peek(0), self.peek(1)) {
                (Some('/'), Some('*')) => {
                    self.bump();
                    self.bump();
                    depth += 1;
                }
                (Some('*'), Some('/')) => {
                    self.bump();
                    self.bump();
                    depth -= 1;
                }
                (Some(_), _) => {
                    self.bump();
                }
                (None, _) => return,
            }
        }
    }

    /// A "string" or 'c' literal, with backslash escapes.
    fn quoted(&mut self, quote: char) {
        self.bump();
        while let Some(c) = self.bump() {
            if c == '\\' {
                self.bump();
            } else if c == quote {
                return;
            }
        }
    }

    /// A raw backtick string; `${ .. }` inside it is code again.
    fn backtick(&mut self) {
        self.bump();
        let mut reported = false;
        while let Some(c) = self.peek(0) {
            match c {
                '`' => {
                    self.bump();
                    return;
                }
                '$' if self.peek(1) == Some('{') => {
                    self.bump();
                    self.bump();
                    self.code(false);
                }
                '\\' if !reported && matches!(self.peek(1), Some('n' | 't' | 'r')) => {
                    let escape = format!("\\{}", self.peek(1).unwrap_or('n'));
                    self.report(format!(
                        "`{escape}` in a backtick string stays two characters (Rhai backtick strings are raw): \
                         write ${{\"{escape}\"}}, a real line break, or a \"...\" string"
                    ));
                    reported = true;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(source: &str) -> Vec<(u32, u32)> {
        lint(source).iter().map(|l| (l.line, l.column)).collect()
    }

    #[test]
    fn escapes_in_backtick_strings() {
        let src = "fn update(dt) {\n    set_text(\"A\", `HP ${hp}\\nMP ${mp}`);\n}\n";
        let found = lint(src);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].column), (2, 28));
        assert!(found[0].message.starts_with("`\\n` in a backtick string"), "{}", found[0].message);
        // One report per string, `\t` named as such.
        let found = lint("fn f() { let s = `a\\tb\\nc`; }");
        assert_eq!(found.len(), 1);
        assert!(found[0].message.starts_with("`\\t`"));
    }

    #[test]
    fn real_line_breaks_and_quoted_escapes_are_fine() {
        // The fix, a "..." string, an escape inside ${ "..." }, a real break, comments.
        let ok = "// `a\\nb` in a comment\n/* `x\\ny` /* nested */ */\nfn f() {\n    let a = `HP${\"\\n\"}MP`;\n    let b = \"HP\\nMP\";\n    let c = `HP\nMP`;\n    let d = '\\n';\n    let e = `${ if x { `in\\ner` } else { \"}\" } }`;\n}\n";
        let found = lint(ok);
        // Only the nested backtick string inside the interpolation has one.
        assert_eq!(found.iter().map(|l| l.line).collect::<Vec<_>>(), vec![9]);
    }

    #[test]
    fn top_level_code_is_reported_once() {
        let src = "const SPEED = 5.0;\nlet x = 1;\nfn update(dt) {\n    this.position.x += SPEED * dt;\n}\n";
        assert_eq!(lines(src), vec![(1, 1)]);
        assert!(lint(src)[0].message.starts_with("code outside a fn never runs"));
        let fns_only = "// speed\nfn speed() { 5.0 }\n\nprivate fn helper(a, b) {\n    #{ a: a, b: b }\n}\nfn update(dt) { let m = #{ x: 1 }; }\n";
        assert!(lint(fns_only).is_empty(), "{:?}", lint(fns_only));
        assert_eq!(lines("fn a() {}\nprint(\"hi\");\n"), vec![(2, 1)]);
        assert_eq!(lines("fn a() {}\n\"text\";\n"), vec![(2, 1)]);
    }
}
