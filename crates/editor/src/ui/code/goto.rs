//! Go to Definition in the Code tab: the name under the pointer or the text
//! cursor, the hover card, the pick list for several declarations, and the
//! jump (Back is `Act::Back` in the parent).

use super::*;

/// What a code view reports for Go to Definition.
#[derive(Default)]
pub(super) struct NavIo {
    /// The name under the pointer while Ctrl is held, and where it is on screen.
    pub(super) hovered: Option<(String, egui::Rect)>,
    /// Ctrl+click or F12 on a name.
    pub(super) goto: Option<GotoReq>,
}

/// Go to Definition of a name in the open file.
#[derive(Clone)]
pub(super) struct GotoReq {
    pub(super) name: String,
    /// The name on screen (the list of several definitions opens next to it).
    pub(super) rect: egui::Rect,
    /// Its 1-based line (where Back returns).
    pub(super) line: usize,
}

impl CodeState {
    /// Definitions of `name` (cached while the name, the file and the index stay the same).
    pub(super) fn definitions(&mut self, index: &SourceIndex, name: &str, from: Option<usize>) -> Vec<u32> {
        let key = (format!("{}#{name}", index.generation), from);
        if let Some((n, f, d)) = &self.def_cache
            && (n, f) == (&key.0, &key.1)
        {
            return d.clone();
        }
        let d = index.definitions(name, from);
        self.def_cache = Some((key.0, key.1, d.clone()));
        d
    }
}

/// The identifier at column `col` of a line (or just before it, so a cursor
/// right after a name counts): (start, end, name). Not a number.
pub(super) fn word_at(line: &[char], col: usize) -> Option<(usize, usize, String)> {
    let is_id = |c: char| c.is_alphanumeric() || c == '_';
    let col = if line.get(col).is_some_and(|c| is_id(*c)) {
        col
    } else if col > 0 && line.get(col - 1).is_some_and(|c| is_id(*c)) {
        col - 1
    } else {
        return None;
    };
    let mut a = col;
    while a > 0 && is_id(line[a - 1]) {
        a -= 1;
    }
    let mut b = col;
    while b < line.len() && is_id(line[b]) {
        b += 1;
    }
    if line[a].is_ascii_digit() {
        return None;
    }
    Some((a, b, line[a..b].iter().collect()))
}

/// The 1-based line of char index `c`.
pub(super) fn line_of(text: &str, c: usize) -> usize {
    text.chars().take(c).filter(|ch| *ch == '\n').count() + 1
}

/// [`word_at`] for char index `c` of a whole text (char indices in the text).
pub(super) fn word_at_index(text: &str, c: usize) -> Option<(usize, usize, String)> {
    let byte = text.char_indices().nth(c).map_or(text.len(), |(b, _)| b);
    let line_start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[byte..].find('\n').map_or(text.len(), |i| byte + i);
    let line: Vec<char> = text[line_start..line_end].chars().collect();
    let col = text[line_start..byte].chars().count();
    let (a, b, w) = word_at(&line, col)?;
    let base = c - col;
    Some((base + a, base + b, w))
}

/// Go to Definition: the card for a Ctrl+hovered name, the jump (or the list
/// to pick from) for a Ctrl+clicked one. Returns the jump to make.
pub(super) fn definition_ui(ui: &mut egui::Ui, st: &mut CodeState, index: &SourceIndex, from: Option<usize>, status: &mut Option<String>) -> Option<Act> {
    let nav = std::mem::take(&mut st.nav);
    let ctx = ui.ctx().clone();
    let jump = |i: u32, from_line: usize| {
        let s = &index.symbols[i as usize];
        Act::Jump { to: index.files[s.file as usize].path.clone(), line: s.line as usize, from_line }
    };
    let mut act = None;
    if let Some((word, rect)) = &nav.hovered {
        let defs = st.definitions(index, word, from);
        if let Some(&best) = defs.first() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("def_underline")));
            painter.line_segment([rect.left_bottom(), rect.right_bottom()], egui::Stroke::new(1.0_f32, ui.visuals().hyperlink_color));
            let s = &index.symbols[best as usize];
            egui::Area::new(egui::Id::new("def_hover"))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .fixed_pos(beside(&ctx, *rect).0)
                .pivot(beside(&ctx, *rect).1)
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(format!("{}  {}", s.kind.badge(), s.display_name())).color(kind_color(s.kind)).strong());
                            ui.weak(format!("{}:{}", index.files[s.file as usize].rel, s.line));
                        });
                        if !s.detail.is_empty() {
                            ui.label(egui::RichText::new(&s.detail).monospace().small());
                        }
                        for l in s.doc.lines().take(6) {
                            ui.label(egui::RichText::new(l).small());
                        }
                        let more = if defs.len() > 1 { format!("  ·  {} definitions", defs.len()) } else { String::new() };
                        ui.weak(format!("Ctrl+click to go there{more}"));
                    });
                });
        }
    }
    let mut opened_now = false;
    if let Some(req) = nav.goto {
        let defs = st.definitions(index, &req.name, from);
        opened_now = defs.len() > 1;
        match defs.len() {
            0 => *status = Some(format!("No definition of `{}` in the indexed code", req.name)),
            1 => act = Some(jump(defs[0], req.line)),
            _ => st.def_choices = Some((req, defs)),
        }
    }
    // Several definitions: a list to pick from (Esc or a click elsewhere closes it).
    if let Some((req, defs)) = st.def_choices.clone() {
        let word = &req.name;
        let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let (pos, pivot) = beside(&ctx, req.rect);
        let shown = egui::Area::new(egui::Id::new("def_choices")).order(egui::Order::Foreground).fixed_pos(pos).pivot(pivot).show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(640.0);
                ui.weak(format!("{} definitions of `{word}`", defs.len()));
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for &i in &defs {
                        let s = &index.symbols[i as usize];
                        let text = format!("{}  {}   {}:{}", s.kind.badge(), s.display_name(), index.files[s.file as usize].rel, s.line);
                        if ui.button(egui::RichText::new(text).color(kind_color(s.kind))).on_hover_text(&s.detail).clicked() {
                            act = Some(jump(i, req.line));
                            close = true;
                        }
                    }
                });
            });
        });
        // Not on the click that opened it.
        let clicked_outside = !opened_now && ui.input(|i| i.pointer.primary_clicked()) && !shown.response.contains_pointer();
        if close || clicked_outside {
            st.def_choices = None;
        }
    }
    act
}

/// Where a popup about a name goes: under it in the top half of the screen,
/// over it in the bottom half, so it never covers the name (a card under the
/// pointer would take the hover from the name and flicker).
fn beside(ctx: &egui::Context, name: egui::Rect) -> (egui::Pos2, egui::Align2) {
    if name.center().y < ctx.content_rect().center().y {
        (name.left_bottom() + egui::vec2(0.0, 4.0), egui::Align2::LEFT_TOP)
    } else {
        (name.left_top() - egui::vec2(0.0, 4.0), egui::Align2::LEFT_BOTTOM)
    }
}

#[cfg(test)]
mod word_tests {
    use super::*;

    #[test]
    fn finds_the_name_under_the_cursor() {
        let line: Vec<char> = "let p = player.speed2 + 10;".chars().collect();
        assert_eq!(word_at(&line, 9).map(|w| w.2), Some("player".into()));
        assert_eq!(word_at(&line, 14).map(|w| w.2), Some("player".into()), "just after a name");
        assert_eq!(word_at(&line, 18).map(|w| (w.0, w.1, w.2)), Some((15, 21, "speed2".into())));
        assert_eq!(word_at(&line, 24), None, "a number");
        assert_eq!(word_at(&line, 7), None, "between names");
        let text = "fn a() {}\nfn update(dt) {\n    move_player();\n}";
        let c = text.find("move_player").unwrap() + 3;
        let (a, b, w) = word_at_index(text, c).unwrap();
        assert_eq!(w, "move_player");
        assert_eq!(text.chars().skip(a).take(b - a).collect::<String>(), "move_player");
    }
}
