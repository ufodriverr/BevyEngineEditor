//! Go to Definition and Find References in the Code tab: the name under the
//! pointer or the text cursor, the hover card, the right-click menu, the pick
//! list for several declarations, the jump (Back is `Act::Back` in the parent)
//! and the side panel's list of references.

use super::*;
use crate::source_index::References;

/// The most references one search lists.
const REFS_LIMIT: usize = 2000;

/// What a code view reports for Go to Definition.
#[derive(Default)]
pub(super) struct NavIo {
    /// The name under the pointer while Ctrl is held, and where it is on screen.
    pub(super) hovered: Option<(String, egui::Rect)>,
    /// Ctrl+click or F12 on a name.
    pub(super) goto: Option<GotoReq>,
    /// Right-click on a name (opens the name menu).
    pub(super) menu: Option<GotoReq>,
    /// Shift+F12 on a name.
    pub(super) refs: Option<GotoReq>,
}

/// Find References results in the side panel.
pub(super) struct RefsPanel {
    pub(super) name: String,
    /// The scan running on a background thread (in a Mutex: UI state must be Sync).
    job: Option<std::sync::Mutex<std::sync::mpsc::Receiver<References>>>,
    result: Option<References>,
    /// File headers and references in list order (built once per result).
    rows: Vec<RefRow>,
}

#[derive(Clone, Copy)]
enum RefRow {
    /// (file index, references in it)
    File(u32, u32),
    /// Index into the result's references.
    Ref(u32),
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

    /// Start Find References for `name` on a background thread; the side panel
    /// shows the list (replacing the file tree until it is closed).
    pub(super) fn find_references(&mut self, index: std::sync::Arc<SourceIndex>, name: String) {
        let (tx, rx) = std::sync::mpsc::channel();
        let n = name.clone();
        let started = std::thread::Builder::new()
            .name("find-references".into())
            .spawn(move || {
                let _ = tx.send(crate::source_index::references(&index, &n, REFS_LIMIT));
            })
            .is_ok();
        self.refs = Some(RefsPanel { name, job: started.then(|| std::sync::Mutex::new(rx)), result: None, rows: Vec::new() });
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
        // A script API function / method / property: its signatures and what it does.
        if defs.is_empty()
            && st.open.as_ref().is_some_and(|o| o.lang == Lang::Rhai)
            && let Some((sigs, doc)) = st.completion_source.as_ref().and_then(|s| s.api_info(word))
        {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("def_underline")));
            painter.line_segment([rect.left_bottom(), rect.right_bottom()], egui::Stroke::new(1.0_f32, ui.visuals().weak_text_color()));
            egui::Area::new(egui::Id::new("def_hover"))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .fixed_pos(beside(&ctx, *rect).0)
                .pivot(beside(&ctx, *rect).1)
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(format!("ƒ  {word}")).strong());
                            ui.weak("script API");
                        });
                        for sig in sigs {
                            ui.label(egui::RichText::new(sig).monospace().small());
                        }
                        if !doc.is_empty() {
                            ui.label(doc);
                        }
                        ui.weak("Built into the editor (docs/SCRIPTING.md)");
                    });
                });
        }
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
                        ui.weak(format!("Ctrl+click to go there · right-click for references{more}"));
                    });
                });
        }
    }
    // Right-click on a name: Go to Definition / Find References.
    let mut goto = nav.goto;
    if let Some(req) = nav.refs {
        st.refs_request = Some(req.name);
    }
    let menu_opened_now = nav.menu.is_some();
    if let Some(req) = nav.menu {
        st.name_menu = Some(req);
    }
    if let Some(req) = st.name_menu.clone() {
        let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let has_def = !st.definitions(index, &req.name, from).is_empty();
        let (pos, pivot) = beside(&ctx, req.rect);
        let shown = egui::Area::new(egui::Id::new("name_menu")).order(egui::Order::Foreground).fixed_pos(pos).pivot(pivot).show(&ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_min_width(230.0);
                ui.weak(&req.name);
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                if ui.add_enabled(has_def, egui::Button::new("Go to Definition").shortcut_text("F12")).clicked() {
                    goto = Some(req.clone());
                    close = true;
                }
                if ui.add(egui::Button::new("Find References").shortcut_text("Shift+F12")).clicked() {
                    st.refs_request = Some(req.name.clone());
                    close = true;
                }
                });
            });
        });
        let clicked_outside = !menu_opened_now && ui.input(|i| i.pointer.any_click()) && !shown.response.contains_pointer();
        if close || clicked_outside {
            st.name_menu = None;
        }
    }
    let mut opened_now = false;
    if let Some(req) = goto {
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

/// The side panel's Find References list, grouped by file; a click opens the line.
pub(super) fn references_panel(ui: &mut egui::Ui, st: &mut CodeState, index: &SourceIndex) {
    let mut close = false;
    let mut target: Option<(PathBuf, usize)> = None;
    if let Some(panel) = st.refs.as_mut() {
        if let Some(job) = &panel.job {
            let got = job.lock().map_or(Err(std::sync::mpsc::TryRecvError::Disconnected), |rx| rx.try_recv());
            match got {
                Ok(r) => {
                    panel.rows = ref_rows(&r);
                    panel.result = Some(r);
                    panel.job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(std::time::Duration::from_millis(50)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => panel.job = None,
            }
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("References to {}", panel.name)).strong());
            if panel.job.is_some() {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.small_button("✖").on_hover_text("Close (back to the file tree)").clicked();
            });
        });
        match &panel.result {
            Some(r) => {
                let more = if r.truncated { " (stopped at the limit)" } else { "" };
                ui.weak(format!("{} in {} file(s){more}", r.refs.len(), r.files)).on_hover_text(
                    "Whole-word matches outside comments and strings, in the indexed folders. By name only (no type \
                     checking), so other items with the same name are listed too. ◆ marks a declaration.",
                );
            }
            None if panel.job.is_some() => {
                ui.weak("Searching…");
            }
            None => {
                ui.weak("The search could not run.");
            }
        }
        ui.separator();
        if let Some(r) = &panel.result {
            if r.refs.is_empty() {
                ui.weak("No uses outside comments and strings.");
            } else {
                target = refs_list(ui, index, &panel.name, r, &panel.rows);
            }
        }
    }
    if close {
        st.refs = None;
    }
    if let Some((to, line)) = target {
        let from_line = st.open.as_ref().and_then(|o| o.highlight).map_or(1, |l| l + 1);
        st.act(Act::Jump { to, line, from_line });
    }
}

/// File headers followed by their references.
fn ref_rows(r: &References) -> Vec<RefRow> {
    let mut rows = Vec::with_capacity(r.refs.len() + r.files);
    let mut i = 0;
    while i < r.refs.len() {
        let file = r.refs[i].file;
        let n = r.refs[i..].iter().take_while(|x| x.file == file).count();
        rows.push(RefRow::File(file, n as u32));
        rows.extend((i..i + n).map(|k| RefRow::Ref(k as u32)));
        i += n;
    }
    rows
}

/// The rows (only the visible ones are laid out). Returns the clicked file and line.
fn refs_list(ui: &mut egui::Ui, index: &SourceIndex, name: &str, r: &References, rows: &[RefRow]) -> Option<(PathBuf, usize)> {
    let body = egui::TextStyle::Body.resolve(ui.style());
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let mono = egui::FontId::monospace(mono.size * 0.92);
    let row_h = ui.spacing().interact_size.y;
    let (normal, weak, strong, link) = (ui.visuals().text_color(), ui.visuals().weak_text_color(), ui.visuals().strong_text_color(), ui.visuals().hyperlink_color);
    let name_len = name.chars().count();
    let mut clicked = None;
    egui::ScrollArea::vertical().id_salt("code_refs").auto_shrink([false, false]).show_rows(ui, row_h, rows.len(), |ui, range| {
        for row in &rows[range] {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
            let painter = ui.painter_at(rect);
            let y = rect.center().y;
            match *row {
                RefRow::File(f, n) => {
                    let file = &index.files[f as usize];
                    let shown = painter.text(egui::pos2(rect.left() + 2.0, y), egui::Align2::LEFT_CENTER, format!("📄 {}", file_name(&file.rel)), body.clone(), strong);
                    let dir = file.rel.rsplit_once('/').map_or("", |(d, _)| d);
                    painter.text(egui::pos2(shown.right() + 6.0, y), egui::Align2::LEFT_CENTER, format!("{n}  ·  {dir}"), egui::FontId::proportional(body.size * 0.85), weak);
                    resp.on_hover_text(&file.rel);
                }
                RefRow::Ref(k) => {
                    let rf = &r.refs[k as usize];
                    if resp.hovered() {
                        painter.rect_filled(rect, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
                    }
                    if rf.declaration {
                        painter.text(egui::pos2(rect.left() + 6.0, y), egui::Align2::LEFT_CENTER, "◆", mono.clone(), kind_color(SymbolKind::Struct));
                    }
                    painter.text(egui::pos2(rect.left() + 52.0, y), egui::Align2::RIGHT_CENTER, rf.line.to_string(), mono.clone(), weak);
                    let job = snippet_job(&rf.text, rf.text_col as usize, name_len, &mono, normal, link);
                    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                    painter.galley(egui::pos2(rect.left() + 60.0, y - galley.size().y / 2.0), galley, normal);
                    let file = &index.files[rf.file as usize];
                    if resp.on_hover_text(format!("{}:{}{}", file.rel, rf.line, if rf.declaration { " (declaration)" } else { "" })).clicked() {
                        clicked = Some((file.path.clone(), rf.line as usize));
                    }
                }
            }
        }
    });
    clicked
}

/// A reference's line with the name underlined; a long lead-in is cut so the
/// name stays in view in the narrow panel.
fn snippet_job(text: &str, at: usize, len: usize, font: &egui::FontId, normal: egui::Color32, hl: egui::Color32) -> egui::text::LayoutJob {
    const LEAD: usize = 14;
    let mut chars: Vec<char> = text.chars().collect();
    let mut at = at.min(chars.len());
    if at > LEAD + 2 {
        let cut = at - LEAD;
        chars = std::iter::once('…').chain(chars[cut..].iter().copied()).collect();
        at = at - cut + 1;
    }
    let end = (at + len).min(chars.len());
    let part = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let mut job = egui::text::LayoutJob::default();
    job.append(&part(0, at), 0.0, egui::TextFormat::simple(font.clone(), normal));
    let mut name = egui::TextFormat::simple(font.clone(), hl);
    name.underline = egui::Stroke::new(1.0_f32, hl);
    job.append(&part(at, end), 0.0, name);
    job.append(&part(end, chars.len()), 0.0, egui::TextFormat::simple(font.clone(), normal));
    job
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
