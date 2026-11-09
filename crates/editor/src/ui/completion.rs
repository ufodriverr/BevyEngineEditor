//! Completion for Rhai scripts in the Code tab: the script API (functions,
//! `this.` methods and properties, from the scripting plugin's engine via
//! `editor_runtime::script_api`), component names inside `get("`, `set("` …,
//! a component's fields after `this.get("Name").` (from reflection), keywords,
//! callbacks and the words already in the file. Inside a call's parentheses a
//! hint shows the function's signatures with the current argument in bold.
//!
//! The popup opens while typing a name (2+ letters, or right after `.`);
//! ↑ / ↓ pick, Enter or Tab insert, Esc closes.

use std::any::TypeId;
use std::collections::HashMap;

use bevy::prelude::*;
use bevy::reflect::enums::VariantInfo;
use bevy::reflect::{ReflectSerialize, TypeInfo, TypeRegistry};
use bevy_egui::egui;
use editor_runtime::script_api::{ApiKind, ScriptApi};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Item {
    pub label: String,
    pub insert: String,
    pub detail: String,
    pub icon: &'static str,
    /// What it does (script API entries), shown under the list when selected.
    pub doc: String,
}

/// A field of a reflected struct, as a script sees it in `get("C")`'s map.
#[derive(Clone, Debug)]
struct Field {
    item: Item,
    /// Its type, when that is a struct whose fields scripts also see by name.
    nested: Option<TypeId>,
}

/// Everything that can be completed (built once from the world).
#[derive(Default)]
pub struct Source {
    functions: Vec<Item>,
    members: Vec<Item>,
    components: Vec<Item>,
    /// Component names (short and full type path) → type.
    component_types: HashMap<String, TypeId>,
    /// Structs reachable from components → their fields.
    structs: HashMap<TypeId, Vec<Field>>,
    /// Function / method name → signatures, for the call hint.
    signatures: HashMap<String, Vec<String>>,
    /// Script API name → what it does.
    docs: HashMap<String, String>,
}

/// The struct type whose fields a script sees by name for a value of type
/// `id`: a reflected struct without its own serde format (`Vec3` is an array),
/// or the `T` of an `Option<T>` (serialized as the value itself).
fn by_name_struct(registry: &TypeRegistry, id: TypeId) -> Option<TypeId> {
    let reg = registry.get(id)?;
    match reg.type_info() {
        TypeInfo::Struct(_) if reg.data::<ReflectSerialize>().is_none() => Some(id),
        TypeInfo::Enum(e) if e.type_path_table().module_path() == Some("core::option") => {
            let VariantInfo::Tuple(some) = e.variant("Some")? else { return None };
            by_name_struct(registry, some.field_at(0)?.type_id())
        }
        _ => None,
    }
}

/// Record the fields of struct `id` (and of the structs inside it).
fn add_struct(registry: &TypeRegistry, id: TypeId, out: &mut HashMap<TypeId, Vec<Field>>, depth: u8) {
    if depth > 4 || out.contains_key(&id) {
        return;
    }
    let Some(TypeInfo::Struct(info)) = registry.get(id).map(|r| r.type_info()) else { return };
    out.insert(id, Vec::new()); // (stops recursive types)
    let mut fields = Vec::new();
    for f in info.iter() {
        let nested = by_name_struct(registry, f.type_id());
        if let Some(n) = nested {
            add_struct(registry, n, out, depth + 1);
        }
        let ty = f.type_path_table().short_path();
        let doc = f.docs().and_then(|d| d.lines().map(str::trim).find(|l| !l.is_empty()));
        let detail = match doc {
            Some(d) => format!("{ty} — {d}"),
            None => ty.to_string(),
        };
        let name = f.name().to_string();
        fields.push(Field { item: Item { label: name.clone(), insert: name, detail, icon: "◆", ..Default::default() }, nested });
    }
    out.insert(id, fields);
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
    ("on_collision_exit", "fn on_collision_exit(other) — physics contact ended"),
    ("on_trigger_exit", "fn on_trigger_exit(other) — left a trigger collider"),
    ("on_click", "fn on_click() — this object's UI button was clicked"),
    ("on_value_changed", "fn on_value_changed(value) — this object's UI toggle (true / false), slider (number), input field (text) or dropdown (the option's index) changed"),
    ("on_end_edit", "fn on_end_edit(text) — this object's UI input field lost the focus"),
    ("on_joint_break", "fn on_joint_break(force) — this object's Joint3d broke (its force passed break_force)"),
    ("on_landed", "fn on_landed(fall_speed) — this object's character controller touched down"),
    ("on_left_ground", "fn on_left_ground(jumped) — this object's character controller left the ground (jumped = false: walked off a ledge)"),
    ("on_controller_hit", "fn on_controller_hit(hit) — this object's character controller pushed into a collider: hit.other, hit.point, hit.normal, hit.move_direction"),
    ("on_anim_event", "fn on_anim_event(name, arg) — this object's Animator passed an animation event (its function name; its float / int / string argument, or ())"),
    ("on_animator_move", "fn on_animator_move(delta_pos, delta_rot) — this object's Animator has root motion set to Handled by Script: this frame's move (a world Vec3) and turn (Euler degrees, y = yaw) to apply yourself"),
];

impl Source {
    /// A script API name's signatures and doc (the Code tab's hover card).
    pub fn api_info(&self, name: &str) -> Option<(&[String], &str)> {
        let sigs = self.signatures.get(name)?;
        Some((sigs.as_slice(), self.docs.get(name).map_or("", String::as_str)))
    }

    pub fn build(world: &World) -> Self {
        let mut s = Source::default();
        if let Some(api) = world.get_resource::<ScriptApi>() {
            for e in &api.entries {
                s.signatures.entry(e.name.clone()).or_default().extend(e.signatures.iter().cloned());
                if !e.doc.is_empty() {
                    s.docs.insert(e.name.clone(), e.doc.clone());
                }
                let detail = e.signatures.join("  |  ");
                let item = |insert: String, icon| Item { label: e.name.clone(), insert, detail: detail.clone(), icon, doc: e.doc.clone() };
                match e.kind {
                    ApiKind::Function => s.functions.push(item(format!("{}(", e.name), "ƒ")),
                    ApiKind::Method => s.members.push(item(format!("{}(", e.name), "ƒ")),
                    ApiKind::Property => s.members.push(item(e.name.clone(), "◆")),
                }
            }
        }
        for k in KEYWORDS {
            s.functions.push(Item { label: k.to_string(), insert: k.to_string(), detail: "keyword".into(), icon: "·", ..Default::default() });
        }
        for (name, doc) in CALLBACKS {
            s.functions.push(Item { label: name.to_string(), insert: name.to_string(), detail: doc.to_string(), icon: "↺", ..Default::default() });
        }
        if let Some(reg) = world.get_resource::<editor_runtime::SceneComponentRegistry>() {
            for c in &reg.entries {
                s.components.push(Item { label: c.name.clone(), insert: c.name.clone(), detail: format!("component · {}", c.category), icon: "▣", ..Default::default() });
            }
        }
        // `get("…")` takes any reflected component, by short name or type path.
        if let Some(registry) = world.get_resource::<AppTypeRegistry>() {
            let registry = registry.read();
            for reg in registry.iter().filter(|r| r.data::<ReflectComponent>().is_some()) {
                let paths = reg.type_info().type_path_table();
                s.component_types.insert(paths.short_path().to_string(), reg.type_id());
                s.component_types.insert(paths.path().to_string(), reg.type_id());
                add_struct(&registry, reg.type_id(), &mut s.structs, 0);
            }
        }
        s
    }
}

/// What the expression ending at char `end` is, if it is a component value:
/// `this.get("PointLight")`, a `.field` chain on one, or a variable assigned
/// one (`let l = this.get("PointLight");`). `None`: not a component value;
/// `Some(None)`: one whose fields aren't known by name.
fn value_type(source: &Source, chars: &[char], end: usize, depth: u8) -> Option<Option<TypeId>> {
    let mut path: Vec<String> = Vec::new();
    let mut i = end;
    let base = loop {
        if i == 0 {
            return None;
        }
        let c = chars[i - 1];
        if is_word(c) {
            let mut j = i;
            while j > 0 && is_word(chars[j - 1]) {
                j -= 1;
            }
            let ident: String = chars[j..i].iter().collect();
            if j > 0 && chars[j - 1] == '.' {
                path.push(ident);
                i = j - 1;
                continue;
            }
            if depth >= 2 {
                return None;
            }
            let rhs_end = assigned_from(chars, j, &ident)?;
            break value_type(source, chars, rhs_end, depth + 1)?;
        } else if c == ')' {
            let open = matching_open(chars, i - 1)?;
            let mut k = open;
            while k > 0 && is_word(chars[k - 1]) {
                k -= 1;
            }
            if chars[k..open].iter().collect::<String>() != "get" {
                return None;
            }
            let arg: String = chars[open + 1..i - 1].iter().collect();
            let name = arg.trim().strip_prefix('"')?.strip_suffix('"')?;
            let ty = source.component_types.get(name).copied();
            break ty.filter(|t| source.structs.get(t).is_some_and(|f| !f.is_empty()));
        } else {
            return None;
        }
    };
    let mut ty = base;
    for field in path.iter().rev() {
        ty = ty.and_then(|t| source.structs.get(&t)?.iter().find(|f| f.item.label == *field)?.nested);
    }
    Some(ty)
}

/// The end (char index) of the value last assigned with `let name = …` before `before`.
fn assigned_from(chars: &[char], before: usize, name: &str) -> Option<usize> {
    let text: String = chars[..before].iter().collect();
    let pat = format!("let {name} =");
    let at = text.rmatch_indices(&pat).find(|(b, _)| *b == 0 || !text[..*b].ends_with(is_word))?.0;
    let rhs_byte = at + pat.len();
    let rest = &text[rhs_byte..];
    let stop = rest.find([';', '\n']).unwrap_or(rest.len());
    let mut end = text[..rhs_byte + stop].chars().count();
    while end > 0 && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    Some(end)
}

/// The `(` matching the `)` at char `close`.
fn matching_open(chars: &[char], close: usize) -> Option<usize> {
    let mut depth = 0;
    for i in (0..=close).rev() {
        match chars[i] {
            ')' => depth += 1,
            '(' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            '\n' => return None,
            _ => {}
        }
    }
    None
}

/// The call the cursor (char index) is in, on its line: the function's
/// signatures and which argument (0-based) the cursor is on.
pub fn call_hint(source: &Source, text: &str, cursor: usize) -> Option<(Vec<String>, usize)> {
    let before: Vec<char> = text.chars().take(cursor).collect();
    let line_start = before.iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
    let line = &before[line_start..];
    // (open paren index, argument) for every call still open at the cursor.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut in_string = false;
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        if in_string {
            if c == '\\' {
                i += 1;
            } else if c == '"' {
                in_string = false;
            }
        } else {
            match c {
                '"' => in_string = true,
                '/' if line.get(i + 1) == Some(&'/') => return None,
                '(' => open.push((i, 0)),
                ')' => {
                    open.pop();
                }
                ',' => {
                    if let Some(top) = open.last_mut() {
                        top.1 += 1;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    let &(paren, arg) = open.last()?;
    let mut k = paren;
    while k > 0 && is_word(line[k - 1]) {
        k -= 1;
    }
    let name: String = line[k..paren].iter().collect();
    let sigs = source.signatures.get(&name)?;
    Some((sigs.clone(), arg))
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
        Context::Member => match value_type(source, &chars, start - 1, 0) {
            // `this.get("PointLight").` : the component's fields.
            Some(Some(t)) => source.structs.get(&t).map(|f| f.iter().map(|f| f.item.clone()).collect()).unwrap_or_default(),
            Some(None) => Vec::new(),
            None => source.members.clone(),
        },
        Context::Component => source.components.clone(),
        Context::Plain => {
            let mut v = source.functions.clone();
            // Words of the file's code (variables, fns; not comments or strings),
            // except the one being typed.
            let mut seen = std::collections::HashSet::new();
            let typed_at = start;
            let mut i = 0;
            while i < chars.len() {
                let next = chars.get(i + 1).copied();
                if chars[i] == '/' && next == Some('/') {
                    i = (i..chars.len()).find(|&j| chars[j] == '\n').unwrap_or(chars.len());
                } else if chars[i] == '/' && next == Some('*') {
                    i = (i + 2..chars.len().saturating_sub(1)).find(|&j| chars[j] == '*' && chars[j + 1] == '/').map_or(chars.len(), |j| j + 2);
                } else if chars[i] == '"' || chars[i] == '`' {
                    let quote = chars[i];
                    let mut j = i + 1;
                    while j < chars.len() && chars[j] != quote {
                        j += if chars[j] == '\\' { 2 } else { 1 };
                    }
                    i = j + 1;
                } else if is_word(chars[i]) && (i == 0 || !is_word(chars[i - 1])) {
                    let j = (i..chars.len()).find(|&j| !is_word(chars[j])).unwrap_or(chars.len());
                    let w: String = chars[i..j].iter().collect();
                    if i != typed_at && w.chars().count() >= 3 && !w.starts_with(|c: char| c.is_ascii_digit()) && seen.insert(w.clone()) {
                        v.push(Item { label: w.clone(), insert: w, detail: "in this file".into(), icon: "~", ..Default::default() });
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
    // Same match: known names (API, keywords, components) before the file's own words.
    let from_file = |it: &Item| it.icon == "~";
    ranked.sort_by(|a, b| (a.0, from_file(&a.2), a.1, &a.2.label).cmp(&(b.0, from_file(&b.2), b.1, &b.2.label)));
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
    /// The call hint: signatures and the argument the cursor is on.
    pub hint: Option<(Vec<String>, usize)>,
    /// Where the hint goes (top left of the cursor's line).
    pub hint_at: egui::Pos2,
    /// The cursor the hint was computed for.
    pub hint_cursor: Option<usize>,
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
    let height = st.items.len() as f32 * 23.0 + 12.0 + if st.items.get(st.selected).is_some_and(|it| !it.doc.is_empty()) { 40.0 } else { 0.0 };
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
                // What the selected entry does.
                if let Some(it) = st.items.get(st.selected).filter(|it| !it.doc.is_empty()) {
                    ui.separator();
                    ui.add(egui::Label::new(egui::RichText::new(&it.doc).small()).wrap());
                }
            });
        });
    clicked
}

/// The call hint above the cursor's line (hidden while the list is open).
pub fn hint_popup(ctx: &egui::Context, st: &CompletionState) {
    let Some((sigs, arg)) = &st.hint else { return };
    if st.is_open() {
        return;
    }
    egui::Area::new(egui::Id::new("rhai_call_hint"))
        .order(egui::Order::Foreground)
        .interactable(false)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(egui::pos2(st.hint_at.x, st.hint_at.y - 2.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                for sig in sigs.iter().take(4) {
                    ui.add(egui::Label::new(signature_job(ui, sig, *arg)).extend());
                }
            });
        });
}

/// `vec3(f64, f64, f64) -> Vec3` with argument `arg` in bold; overloads that
/// don't take that many arguments are dimmed.
fn signature_job(ui: &egui::Ui, sig: &str, arg: usize) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let normal = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let strong = ui.visuals().strong_text_color();
    let mut job = egui::text::LayoutJob::default();
    let (Some(open), Some(close)) = (sig.find('('), sig.rfind(')')) else {
        job.append(sig, 0.0, egui::TextFormat::simple(font, normal));
        return job;
    };
    let params: Vec<&str> = if sig[open + 1..close].trim().is_empty() { Vec::new() } else { sig[open + 1..close].split(", ").collect() };
    let base = if arg < params.len() || (params.is_empty() && arg == 0) { normal } else { weak };
    let fmt = |c| egui::TextFormat::simple(font.clone(), c);
    job.append(&sig[..=open], 0.0, fmt(base));
    for (i, p) in params.iter().enumerate() {
        if i > 0 {
            job.append(", ", 0.0, fmt(base));
        }
        let mut f = fmt(if i == arg { strong } else { base });
        if i == arg {
            f.underline = egui::Stroke::new(1.0_f32, strong);
        }
        job.append(p, 0.0, f);
    }
    job.append(&sig[close..], 0.0, fmt(base));
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        let it = |l: &str, ins: &str| Item { label: l.into(), insert: ins.into(), ..Default::default() };
        // A component `Light { intensity, shadow: Shadow { bias }, color }` (fake type ids).
        let (light, shadow) = (TypeId::of::<u8>(), TypeId::of::<u16>());
        let field = |name: &str, nested| Field { item: it(name, name), nested };
        Source {
            functions: vec![it("vec3", "vec3("), it("send", "send("), it("print", "print")],
            members: vec![it("position", "position"), it("rotate_y", "rotate_y(")],
            components: vec![it("Rotator", "Rotator"), it("MaterialSpec", "MaterialSpec")],
            component_types: [("Light".to_string(), light), ("Name".to_string(), TypeId::of::<u32>())].into_iter().collect(),
            structs: [
                (light, vec![field("intensity", None), field("shadow", Some(shadow)), field("color", None)]),
                (shadow, vec![field("bias", None)]),
            ]
            .into_iter()
            .collect(),
            signatures: [("vec3".to_string(), vec!["vec3(f64) -> Vec3".to_string(), "vec3(f64, f64, f64) -> Vec3".to_string()])]
                .into_iter()
                .collect(),
            docs: [("vec3".to_string(), "A 3D vector.".to_string())].into_iter().collect(),
        }
    }

    fn labels(s: &Source, text: &str) -> Option<Vec<String>> {
        suggest(s, text, text.chars().count()).map(|(_, v)| v.into_iter().map(|i| i.label).collect())
    }

    #[test]
    fn component_fields_after_get() {
        let s = source();
        let v = |x: &[&str]| Some(x.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(labels(&s, "this.get(\"Light\").in"), v(&["intensity"]));
        assert_eq!(labels(&s, "let s = this.get(\"Light\").shadow.b"), v(&["bias"]));
        assert_eq!(labels(&s, "let l = this.get(\"Light\");\nl.sh"), v(&["shadow"]), "a variable assigned a component");
        assert_eq!(labels(&s, "let l = this.get(\"Light\");\nl.shadow."), v(&["bias"]));
        assert_eq!(labels(&s, "this.get(\"Name\").po"), None, "a component without named fields offers nothing");
        assert_eq!(labels(&s, "this.get(\"Light\").color."), None, "a field without named fields");
        assert_eq!(labels(&s, "let p = this.position;\np.ro"), v(&["rotate_y"]), "other values still get members");
        assert_eq!(labels(&s, "this.ro"), v(&["rotate_y"]));
    }

    #[test]
    fn call_hint_tracks_the_argument() {
        let s = source();
        let hint = |text: &str| call_hint(&s, text, text.chars().count()).map(|(sigs, arg)| (sigs.len(), arg));
        assert_eq!(hint("let v = vec3("), Some((2, 0)));
        assert_eq!(hint("let v = vec3(1.0, 2.0, "), Some((2, 2)));
        assert_eq!(hint("let v = vec3(f(1, 2), "), Some((2, 1)), "commas inside inner calls don't count");
        assert_eq!(hint("let v = vec3(\"a, b\", "), Some((2, 1)), "nor commas in strings");
        assert_eq!(hint("let v = vec3(1.0)"), None, "closed");
        assert_eq!(hint("// vec3("), None, "comment");
        assert_eq!(hint("unknown("), None);
    }

    #[test]
    fn suggests_by_context() {
        let s = source();
        let labels = |text: &str| labels(&s, text);
        assert_eq!(labels("let v = ve"), Some(vec!["vec3".to_string()]));
        assert_eq!(labels("this.ro"), Some(vec!["rotate_y".to_string()]));
        assert_eq!(labels("this."), Some(vec!["position".to_string(), "rotate_y".to_string()]));
        assert_eq!(labels("this.get(\"Ro"), Some(vec!["Rotator".to_string()]));
        assert_eq!(labels("// ve"), None, "not in comments");
        assert_eq!(labels("print(\"ve"), None, "not in strings");
        assert_eq!(labels("x = 1"), None, "one letter is not enough");
        // Words from the file's code, after the known names that match as well.
        assert_eq!(labels("let speed = 1;\nlet t = spe"), Some(vec!["speed".to_string()]));
        assert_eq!(labels("let speed = 1; // speedometer\nprint(\"speedy\");\n/* speeding */ let t = spe"), Some(vec!["speed".to_string()]));
        assert_eq!(labels("let vec = 1;\nlet v = ve"), Some(vec!["vec3".to_string(), "vec".to_string()]));
    }

    #[test]
    fn insert_range_is_the_typed_word() {
        let s = source();
        let (start, items) = suggest(&s, "this.rot", 8).unwrap();
        assert_eq!(start, 5);
        assert_eq!(items[0].insert, "rotate_y(");
    }
}
