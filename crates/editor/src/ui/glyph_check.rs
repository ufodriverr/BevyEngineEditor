//! Every character in the editor's strings can be drawn. egui's default
//! fonts lack many symbols (⊙, ⋮, 🧊, ▭ …), and each missing one shows as
//! the same empty box, so different signs looked alike. Text drawn in the
//! monospace font (Hack has more symbols), or that is no UI, is in
//! [`ALLOWED`].

use bevy_egui::egui;
use egui::epaint::text::{Fonts, TextOptions};

/// (file under `src/`, character): drawn monospace, or not shown in the UI.
const ALLOWED: &[(&str, char)] = &[
    // The compiler's error boxes it parses.
    ("code_errors.rs", '┌'),
    ("code_errors.rs", '─'),
    ("code_errors.rs", '│'),
    ("ui/source_links.rs", '┌'),
    ("ui/source_links.rs", '─'),
    // A comment it writes into preset files.
    ("presets.rs", '▸'),
    // Monospace icons (code completion, Go to Symbol).
    ("ui/completion.rs", '◆'),
    ("ui/code/goto.rs", '◆'),
];

/// The contents of the string literals on a line of Rust (not a comment line).
fn literals(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match current.as_mut() {
            Some(s) if c == '\\' => {
                if let Some(n) = chars.get(i + 1) {
                    s.push(*n);
                }
                i += 1;
            }
            Some(_) if c == '"' => out.push(current.take().unwrap_or_default()),
            Some(s) => s.push(c),
            // A char literal: '"' is no string.
            None if c == '\'' && chars.get(i + 2) == Some(&'\'') => i += 2,
            None if c == '"' => current = Some(String::new()),
            None => {}
        }
        i += 1;
    }
    out
}

fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).expect("src").flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn every_ui_character_has_a_glyph() {
    let mut fonts = Fonts::new(TextOptions::default(), egui::FontDefinitions::default());
    let ui_font = egui::FontId::proportional(14.0);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let mut missing = Vec::new();
    for path in files {
        let rel = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&path).expect("readable");
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for c in literals(line).concat().chars().filter(|c| !c.is_ascii()) {
                if !fonts.has_glyph(&ui_font, c) && !ALLOWED.contains(&(rel.as_str(), c)) {
                    missing.push(format!("{rel}:{}: '{c}' (U+{:04X})", n + 1, c as u32));
                }
            }
        }
    }
    assert!(missing.is_empty(), "characters egui's UI font can't draw (they show as a box):\n{}", missing.join("\n"));
}

#[test]
fn literals_are_found() {
    assert_eq!(literals(r#"ui.button("☰ Menu"); let q = '"'; f("a\"b")"#), vec!["☰ Menu".to_string(), "a\"b".into()]);
}
