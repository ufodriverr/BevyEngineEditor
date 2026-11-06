//! Completion for Rhai scripts in the Code tab: the script API (functions,
//! `this.` methods and properties, from the scripting plugin's engine via
//! `editor_runtime::script_api`), component names inside `get("`, `set("` …,
//! keywords, callbacks and the words already in the file.
//!
//! The popup opens while typing a name (2+ letters, or right after `.`);
//! ↑ / ↓ pick, Enter or Tab insert, Esc closes.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::script_api::{ApiKind, ScriptApi};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    pub insert: String,
    pub detail: String,
    pub icon: &'static str,
}

/// Everything that can be completed (built once from the world).
#[derive(Default)]
pub struct Source {
    functions: Vec<Item>,
    members: Vec<Item>,
    components: Vec<Item>,
}

const KEYWORDS: &[&str] = &[
    "let", "const", "fn", "if", "else", "while", "loop", "for", "in", "return", "break", "continue", "switch", "true", "false",
    "this", "print", "debug", "throw", "try", "catch",
];
const CALLBACKS: &[(&str, &str)] = &[
    ("start", "fn start() — once when Play starts"),
    ("update", "fn update(dt) — every frame, dt in seconds"),
    ("on_message", "fn on_message(name, data, sender) — send / broadcast from other scripts"),
    ("on_collision", "fn on_collision(other) — physics contact began"),
    ("on_trigger", "fn on_trigger(other) — entered a trigger collider"),
];

impl Source {
    pub fn build(world: &World) -> Self {
        let mut s = Source::default();
        if let Some(api) = world.get_resource::<ScriptApi>() {
            for e in &api.entries {
                let detail = e.signatures.join("  |  ");
                let item = |insert: String, icon| Item { label: e.name.clone(), insert, detail: detail.clone(), icon };
                match e.kind {
                    ApiKind::Function => s.functions.push(item(format!("{}(", e.name), "ƒ")),
                    ApiKind::Method => s.members.push(item(format!("{}(", e.name), "ƒ")),
                    ApiKind::Property => s.members.push(item(e.name.clone(), "◆")),
                }
            }
        }
        for k in KEYWORDS {
            s.functions.push(Item { label: k.to_string(), insert: k.to_string(), detail: "keyword".into(), icon: "·" });
        }
        for (name, doc) in CALLBACKS {
            s.functions.push(Item { label: name.to_string(), insert: name.to_string(), detail: doc.to_string(), icon: "↺" });
        }
        if let Some(reg) = world.get_resource::<editor_runtime::SceneComponentRegistry>() {
            for c in &reg.entries {
                s.components.push(Item { label: c.name.clone(), insert: c.name.clone(), detail: format!("component · {}", c.category), icon: "▣" });
            }
        }
        s
    }
}

/// What the cursor is in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Context {
    /// After `x.` : methods and properties.
    Member,
    /// Inside the string of `get("`, `set("`, `add("`, `remove("`, `has_component("`, `has("`.
    Component,
    Plain,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// (context, char index where the word being typed starts, the word).
fn context(chars: &[char], cursor: usize) -> Option<(Context, usize, String)> {
    let mut start = cursor;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let word: String = chars[start..cursor].iter().collect();
    let before = if start > 0 { chars[start - 1] } else { ' ' };
    if before == '.' {
        return Some((Context::Member, start, word));
    }
    if before == '"' {
        let line_start = chars[..start - 1].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
        let head: String = chars[line_start..start - 1].iter().collect();
        let head = head.trim_end();
        if ["get(", "set(", "add(", "remove(", "has_component(", "has("].iter().any(|f| head.ends_with(f)) {
            return Some((Context::Component, start, word));
        }
        return None;
    }
    // Not in a comment or a number.
    let line_start = chars[..start].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
    let line: String = chars[line_start..start].iter().collect();
    let in_string = line.chars().filter(|c| *c == '"').count() % 2 == 1;
    if in_string || line.contains("//") || word.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    (word.chars().count() >= 2).then_some((Context::Plain, start, word))
}

/// The best items for what is being typed at `cursor` (char index).
pub fn suggest(source: &Source, text: &str, cursor: usize) -> Option<(usize, Vec<Item>)> {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let (ctx, start, word) = context(&chars, cursor)?;
    let lower = word.to_lowercase();
    let pool: Vec<Item> = match ctx {
        Context::Member => source.members.clone(),
        Context::Component => source.components.clone(),
        Context::Plain => {
            let mut v = source.functions.clone();
            // Words already in the file (variables, fns), except the one being typed.
            let mut seen = std::collections::HashSet::new();
            let typed_at = start;
            let mut i = 0;
            while i < chars.len() {
                if is_word(chars[i]) && (i == 0 || !is_word(chars[i - 1])) {
                    let j = (i..chars.len()).find(|&j| !is_word(chars[j])).unwrap_or(chars.len());
                    let w: String = chars[i..j].iter().collect();
                    if i != typed_at && w.chars().count() >= 3 && !w.starts_with(|c: char| c.is_ascii_digit()) && seen.insert(w.clone()) {
                        v.push(Item { label: w.clone(), insert: w, detail: "in this file".into(), icon: "~" });
                    }
                    i = j;
                } else {
                    i += 1;
                }
            }
            v
        }
    };
    let mut ranked: Vec<(u8, usize, Item)> = pool
        .into_iter()
        .filter_map(|it| {
            let l = it.label.to_lowercase();
            let r = if l == lower && !lower.is_empty() {
                // Already complete: nothing to offer for it.
                return None;
            } else if l.starts_with(&lower) {
                0
            } else if !lower.is_empty() && l.contains(&lower) {
                1
            } else {
                return None;
            };
            Some((r, l.len(), it))
        })
        .collect();
    ranked.sort_by(|a, b| (a.0, a.1, &a.2.label).cmp(&(b.0, b.1, &b.2.label)));
    let mut items: Vec<Item> = Vec::new();
    for (_, _, it) in ranked {
        if !items.iter().any(|x| x.label == it.label) {
            items.push(it);
        }
        if items.len() >= 12 {
            break;
        }
    }
    (!items.is_empty()).then_some((start, items))
}

#[derive(Default)]
pub struct CompletionState {
    pub items: Vec<Item>,
    pub selected: usize,
    /// Char range being replaced.
    pub start: usize,
    pub cursor: usize,
    /// Below the cursor, screen position.
    pub anchor: egui::Pos2,
    /// The top of the cursor's line (the popup goes above it when there is no room below).
    pub line_top: f32,
}

impl CompletionState {
    pub fn is_open(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn close(&mut self) {
        self.items.clear();
    }
}

/// Before the TextEdit: while the popup is open, the arrow / Enter / Tab /
/// Esc keys belong to it. Returns the item to insert, if one was accepted.
pub fn handle_keys(ui: &egui::Ui, edit_id: egui::Id, st: &mut CompletionState) -> Option<Item> {
    if !st.is_open() {
        return None;
    }
    let n = st.items.len();
    let (down, up, accept, esc) = ui.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) || i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
        )
    });
    if down {
        st.selected = (st.selected + 1) % n;
    }
    if up {
        st.selected = (st.selected + n - 1) % n;
    }
    if esc {
        // egui already dropped the editor's focus for this Escape (at the start of the frame).
        ui.memory_mut(|m| m.request_focus(edit_id));
        st.close();
        return None;
    }
    accept.then(|| st.items.get(st.selected).cloned()).flatten()
}

/// Replace the typed word with `item` and put the cursor after it.
pub fn insert(ctx: &egui::Context, edit_id: egui::Id, text: &mut String, st: &mut CompletionState, item: &Item) {
    let to_byte = |c: usize| text.char_indices().nth(c).map_or(text.len(), |(b, _)| b);
    let (a, b) = (to_byte(st.start), to_byte(st.cursor));
    text.replace_range(a..b, &item.insert);
    let new_cursor = st.start + item.insert.chars().count();
    if let Some(mut state) = egui::TextEdit::load_state(ctx, edit_id) {
        let c = egui::text::CCursor::new(new_cursor);
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
        state.store(ctx, edit_id);
    }
    st.close();
}

/// The popup list; returns an item that was clicked.
pub fn popup(ctx: &egui::Context, st: &mut CompletionState) -> Option<Item> {
    if !st.is_open() {
        return None;
    }
    let mut clicked = None;
    let height = st.items.len() as f32 * 23.0 + 12.0;
    let area = egui::Area::new(egui::Id::new("rhai_completion")).order(egui::Order::Foreground);
    let area = if st.anchor.y + height > ctx.content_rect().bottom() {
        area.pivot(egui::Align2::LEFT_BOTTOM).fixed_pos(egui::pos2(st.anchor.x, st.line_top - 2.0))
    } else {
        area.fixed_pos(st.anchor)
    };
    area
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(520.0);
                for (i, it) in st.items.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let text = egui::RichText::new(format!("{} {}", it.icon, it.label)).monospace();
                        if ui.add(egui::Button::selectable(i == st.selected, text)).clicked() {
                            clicked = Some(it.clone());
                        }
                        ui.add(egui::Label::new(egui::RichText::new(&it.detail).weak().small()).truncate());
                    });
                }
            });
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        let it = |l: &str, ins: &str| Item { label: l.into(), insert: ins.into(), detail: String::new(), icon: "" };
        Source {
            functions: vec![it("vec3", "vec3("), it("send", "send("), it("print", "print")],
            members: vec![it("position", "position"), it("rotate_y", "rotate_y(")],
            components: vec![it("Rotator", "Rotator"), it("MaterialSpec", "MaterialSpec")],
        }
    }

    #[test]
    fn suggests_by_context() {
        let s = source();
        let labels = |text: &str| suggest(&s, text, text.chars().count()).map(|(_, v)| v.into_iter().map(|i| i.label).collect::<Vec<_>>());
        assert_eq!(labels("let v = ve"), Some(vec!["vec3".to_string()]));
        assert_eq!(labels("this.ro"), Some(vec!["rotate_y".to_string()]));
        assert_eq!(labels("this."), Some(vec!["position".to_string(), "rotate_y".to_string()]));
        assert_eq!(labels("this.get(\"Ro"), Some(vec!["Rotator".to_string()]));
        assert_eq!(labels("// ve"), None, "not in comments");
        assert_eq!(labels("print(\"ve"), None, "not in strings");
        assert_eq!(labels("x = 1"), None, "one letter is not enough");
        // Words from the file.
        assert_eq!(labels("let speed = 1;\nlet t = spe"), Some(vec!["speed".to_string()]));
    }

    #[test]
    fn insert_range_is_the_typed_word() {
        let s = source();
        let (start, items) = suggest(&s, "this.rot", 8).unwrap();
        assert_eq!(start, 5);
        assert_eq!(items[0].insert, "rotate_y(");
    }
}
