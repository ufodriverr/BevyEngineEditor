//! The Code tab's right side: header, find bar, and the read-only and editable
//! code views (line numbers, highlighting, breakpoints, completion).

use super::*;

/// Right side: header, find bar, code view. Returns a status message.
pub(super) fn viewer(ui: &mut egui::Ui, st: &mut CodeState, index: Option<&SourceIndex>) -> Option<String> {
    if let Some(e) = &st.error {
        ui.colored_label(egui::Color32::from_rgb(230, 110, 100), e);
    }
    let Some(o) = &st.open else {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.weak("Pick a file on the left, or search for a symbol (struct, fn, plugin, system…).");
            ui.weak("The 📄 buttons in the Inspector, Systems and Resources panels jump here too.");
        });
        return None;
    };
    let mut acts: Vec<Act> = Vec::new();

    // Header.
    let rel = index
        .and_then(|i| i.files.iter().find(|f| f.path == o.path).map(|f| f.rel.clone()))
        .unwrap_or_else(|| o.path.display().to_string());
    let file_idx = index.and_then(|i| i.file_index(&o.path));
    ui.horizontal(|ui| {
        // Buttons right to left; the path takes the rest (truncated).
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let line = o.highlight.map(|l| l + 1).unwrap_or(1);
            if ui
                .button("Open Externally")
                .on_hover_text("In the External Script Editor (Edit > Preferences), at this line")
                .clicked()
            {
                acts.push(Act::External(line));
            }
            if !st.nav_back.is_empty() && ui.button("◀").on_hover_text("Back to where Go to Definition came from (Alt+Left)").clicked() {
                acts.push(Act::Back);
            }
            if let (Some(index), Some(fi)) = (index, file_idx) {
                let syms = index.file_symbols(fi);
                if !syms.is_empty() {
                    ui.menu_button("☰ Outline", |ui| {
                        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                            for s in syms {
                                let text = egui::RichText::new(format!("{}  {}  :{}", s.kind.badge(), s.display_name(), s.line));
                                if ui.button(text.color(kind_color(s.kind))).clicked() {
                                    acts.push(Act::Goto(s.line as usize));
                                    ui.close();
                                }
                            }
                        });
                    });
                }
            }
            if ui.button("🔍 Find").on_hover_text("Find in file (Ctrl+F)").clicked() {
                st.find_open = !st.find_open;
                st.find_focus = st.find_open;
            }
            if ui.button("⟳").on_hover_text("Reload from disk (drops unsaved edits)").clicked() {
                acts.push(Act::Reload);
            }
            if o.editable && ui.add_enabled(o.dirty, egui::Button::new("💾 Save")).on_hover_text("Save (Ctrl+S)").clicked() {
                acts.push(Act::Save);
            }
            if o.dirty {
                ui.colored_label(egui::Color32::from_rgb(240, 180, 80), "⏺ modified");
            } else if !o.editable {
                ui.weak("read-only");
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(format!("{} {rel}", o.lang.icon())).monospace().strong()).truncate())
                    .on_hover_text(o.path.display().to_string());
            });
        });
    });
    if let Some(err) = &st.compile_error {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(COMPILE_ERROR, format!("⛔ {}, line {}: {}", err.kind.headline(), err.line, err.message))
                .on_hover_text(egui::RichText::new(&err.details).monospace());
            if ui.small_button("Go to line").clicked() {
                acts.push(Act::Goto(err.line as usize));
            }
            ui.weak(match err.kind {
                crate::code_errors::ErrorKind::Shader => "(save to check again)",
                crate::code_errors::ErrorKind::Script => "(from the last Play)",
                crate::code_errors::ErrorKind::Rust => "(from the last Recompile, Ctrl+R)",
            });
        });
    }
    // Mistakes that compile (editor_runtime::script_lint), checked as you type.
    for l in st.lints.iter().flat_map(|(_, _, l)| l.iter()).take(3) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(LINT_WARNING, format!("⚠ line {}: {}", l.line, l.message));
            if ui.small_button("Go to line").clicked() {
                acts.push(Act::Goto(l.line as usize));
            }
        });
    }
    if o.changed_on_disk {
        ui.horizontal(|ui| {
            ui.colored_label(egui::Color32::from_rgb(240, 180, 80), "The file changed on disk while you have unsaved edits.");
            if ui.button("Reload (drop my edits)").clicked() {
                acts.push(Act::Reload);
            }
        });
    }

    // Find bar.
    if st.find_open {
        ui.horizontal(|ui| {
            ui.label("Find");
            let r = ui.add(egui::TextEdit::singleline(&mut st.find_query).id(egui::Id::new(FIND_ID)).desired_width(220.0));
            if st.find_focus {
                r.request_focus();
                st.find_focus = false;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let back = ui.input(|i| i.modifiers.shift);
                acts.push(Act::FindStep(!back));
                r.request_focus();
            }
            if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                st.find_open = false;
            }
            let n = st.find_matches.len();
            ui.weak(if n == 0 {
                if st.find_query.is_empty() { String::new() } else { "no matches".into() }
            } else {
                format!("{}/{}", st.find_current.min(n - 1) + 1, n)
            });
            if ui.small_button("⏶").on_hover_text("Previous (Shift+Enter)").clicked() {
                acts.push(Act::FindStep(false));
            }
            if ui.small_button("⏷").on_hover_text("Next (Enter)").clicked() {
                acts.push(Act::FindStep(true));
            }
            if ui.small_button("✖").clicked() {
                st.find_open = false;
            }
        });
        let before = st.find_key.clone();
        st.update_find();
        if st.find_key != before && !st.find_matches.is_empty() {
            let i = st.find_current;
            st.goto_match(i);
        }
    }
    ui.separator();

    // Body.
    let matches = if st.find_open { std::mem::take(&mut st.find_matches) } else { Vec::new() };
    let current = st.find_current;
    if let Some(o) = &mut st.open {
        let comp = if o.editable && o.lang == Lang::Rhai {
            st.completion_source.as_ref().map(|source| (source, &mut st.completion))
        } else {
            None
        };
        let debug = st.debug_view.as_ref().map(|view| DebugIo {
            view,
            toggle: &mut st.breakpoint_toggle,
            shift: &mut st.line_shift,
            menu: &mut st.breakpoint_menu,
            edit: &mut st.breakpoint_edit,
        });
        let error_line = st.compile_error.as_ref().map(|e| e.line);
        let warn_lines: Vec<u32> = st.lints.iter().flat_map(|(_, _, l)| l.iter().map(|l| l.line)).collect();
        let clicked_line = if o.editable {
            editable_body(ui, o, &matches, current, comp, debug, error_line, &warn_lines, &mut st.nav)
        } else {
            readonly_body(ui, o, &matches, current, &mut st.nav)
        };
        if let Some(l) = clicked_line {
            o.highlight = Some(l);
        }
    }
    if st.find_open {
        st.find_matches = matches;
    }
    let mut status = None;
    if let Some(index) = index {
        if let Some(a) = definition_ui(ui, st, index, file_idx, &mut status) {
            acts.push(a);
        }
    }

    for a in acts {
        if let Some(m) = st.act(a) {
            status = Some(m);
        }
    }
    status
}

pub(super) const COMPILE_ERROR: egui::Color32 = egui::Color32::from_rgb(235, 100, 90);
pub(super) const COMPILE_ERROR_LINE: egui::Color32 = egui::Color32::from_rgba_premultiplied(110, 25, 25, 130);
pub(super) const LINT_WARNING: egui::Color32 = egui::Color32::from_rgb(235, 185, 80);
pub(super) const LINT_WARNING_LINE: egui::Color32 = egui::Color32::from_rgba_premultiplied(90, 70, 20, 110);
pub(super) const MARK: egui::Color32 = egui::Color32::from_rgba_premultiplied(110, 95, 30, 160);
pub(super) const MARK_CURRENT: egui::Color32 = egui::Color32::from_rgba_premultiplied(200, 120, 20, 200);
pub(super) const LINE_HIGHLIGHT: egui::Color32 = egui::Color32::from_rgba_premultiplied(40, 70, 110, 140);

pub(super) fn line_marks(matches: &[(usize, usize, usize)], current: usize, line: usize, base: usize) -> Vec<(std::ops::Range<usize>, egui::Color32)> {
    let start = matches.partition_point(|m| m.0 < line);
    matches[start..]
        .iter()
        .enumerate()
        .take_while(|(_, m)| m.0 == line)
        .map(|(k, m)| (base + m.1..base + m.2, if start + k == current { MARK_CURRENT } else { MARK }))
        .collect()
}

/// Virtualized read-only view (only visible lines are highlighted and laid out).
pub(super) fn readonly_body(ui: &mut egui::Ui, o: &mut OpenFile, matches: &[(usize, usize, usize)], current: usize, nav: &mut NavIo) -> Option<usize> {
    let ctrl = ui.input(|i| i.modifiers.command);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font));
    let digit_w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, '0'));
    let n = o.line_count();
    let gutter = (n.to_string().len() as f32 + 1.5) * digit_w;
    let view_h = ui.available_height();
    let mut clicked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        let mut area = egui::ScrollArea::both().id_salt(("code_view", &o.path)).auto_shrink([false, false]);
        if let Some(line) = o.scroll_to.take() {
            area = area.vertical_scroll_offset((line as f32 * row_h - view_h * 0.3).max(0.0));
        }
        area.show_rows(ui, row_h, n, |ui, range| {
            let clip = ui.clip_rect();
            for i in range {
                let mut tokens = Vec::new();
                let mut state = o.line_states.get(i).copied().unwrap_or_default();
                let text = o.line_text(i);
                highlight::tokenize_line(text, 0, &mut state, o.lang, &mut tokens);
                let marks = line_marks(matches, current, i, 0);
                let job = highlight::layout_job(text, &tokens, &font, &marks);
                let bg = ui.painter().add(egui::Shape::Noop);
                let row = ui.horizontal(|ui| {
                    let (num_rect, num_resp) = ui.allocate_exact_size(egui::vec2(gutter, row_h), egui::Sense::click());
                    let num_color = if o.highlight == Some(i) {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    ui.painter().text(
                        num_rect.right_center() - egui::vec2(digit_w, 0.0),
                        egui::Align2::RIGHT_CENTER,
                        (i + 1).to_string(),
                        font.clone(),
                        num_color,
                    );
                    if num_resp.clicked() {
                        clicked = Some(i);
                    }
                    let resp = ui.add(egui::Label::new(job).extend().selectable(true));
                    // Ctrl+hover a name: underline it and show its definition; Ctrl+click goes
                    // there; right-click opens the name menu.
                    let menu = resp.secondary_clicked();
                    if (ctrl || menu) && let Some(p) = resp.hover_pos() {
                        let chars: Vec<char> = text.chars().collect();
                        let col = ((p.x - resp.rect.left()) / digit_w).floor().max(0.0) as usize;
                        if let Some((a, b, word)) = word_at(&chars, col) {
                            let x = |c: usize| resp.rect.left() + c as f32 * digit_w;
                            let r = egui::Rect::from_min_max(egui::pos2(x(a), resp.rect.top()), egui::pos2(x(b), resp.rect.top() + row_h));
                            let req = GotoReq { name: word.clone(), rect: r, line: i + 1 };
                            if menu {
                                nav.menu = Some(req);
                            } else {
                                if resp.clicked() {
                                    nav.goto = Some(req);
                                }
                                nav.hovered = Some((word, r));
                            }
                        }
                    }
                });
                if o.highlight == Some(i) {
                    let r = row.response.rect;
                    let rect = egui::Rect::from_min_max(egui::pos2(clip.left(), r.top()), egui::pos2(clip.right().max(r.right()), r.top() + row_h));
                    ui.painter().set(bg, egui::Shape::rect_filled(rect, 0.0, LINE_HIGHLIGHT));
                }
            }
        });
    });
    clicked
}

/// The gutter's right-click menu: condition and log message of a breakpoint.
fn breakpoint_menu(
    ui: &mut egui::Ui,
    m: &mut BreakpointMenu,
    toggle_line: &mut Option<u32>,
    edit: Option<&mut Option<(u32, editor_runtime::script_debug::BreakpointOptions)>>,
) {
    ui.set_min_width(300.0);
    ui.strong(format!("Breakpoint on line {}", m.line));
    let field = |ui: &mut egui::Ui, text: &mut String, hint: &str| {
        ui.add(egui::TextEdit::singleline(text).hint_text(hint).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY))
    };
    ui.label("Stop only when (Rhai, sees locals and this):");
    let c = field(ui, &mut m.condition, "this.speed > 2.0");
    ui.label("Log instead of stopping ({expr} is filled in):");
    let l = field(ui, &mut m.log, "speed = {this.speed}");
    let enter = (c.lost_focus() || l.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
    ui.horizontal(|ui| {
        if ui.button(if m.exists { "Apply" } else { "Add" }).clicked() || enter {
            if let Some(e) = edit {
                let opts = editor_runtime::script_debug::BreakpointOptions::new(Some(m.condition.clone()), Some(m.log.clone()));
                *e = Some((m.line, opts));
            }
            ui.close();
        }
        if m.exists && ui.button("Remove").clicked() {
            *toggle_line = Some(m.line);
            ui.close();
        }
    });
}

/// Editable view for scripts / shaders / RON: a code TextEdit with highlighting and a line-number gutter.
pub(super) fn editable_body(
    ui: &mut egui::Ui,
    o: &mut OpenFile,
    matches: &[(usize, usize, usize)],
    current: usize,
    mut comp: Option<(&crate::ui::completion::Source, &mut crate::ui::completion::CompletionState)>,
    debug: Option<DebugIo<'_>>,
    error_line: Option<u32>,
    warn_lines: &[u32],
    nav: &mut NavIo,
) -> Option<usize> {
    let (debug, toggle, shift, mut menu, mut bp_edit) = match debug {
        Some(d) => (Some(d.view), Some(d.toggle), Some(d.shift), Some(d.menu), Some(d.edit)),
        None => (None, None, None, None, None),
    };
    let mut toggle_line: Option<u32> = None;
    let mut shifted: Option<(u32, i32)> = None;
    let lines_before = o.line_count();
    use crate::ui::completion;
    let edit_id = egui::Id::new(EDITOR_ID);
    let mut inserted = false;
    // The completion popup owns ↑ ↓ Enter Tab Esc while it is open (before the TextEdit reads them).
    if let Some((_, st)) = comp.as_mut()
        && let Some(item) = completion::handle_keys(ui, edit_id, st)
    {
        completion::insert(ui.ctx(), edit_id, &mut o.text, st, &item);
        inserted = true;
    }
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font));
    let n = o.line_count();
    let view_h = ui.available_height();
    let lang = o.lang;
    let mut marks = Vec::new();
    for (k, m) in matches.iter().enumerate() {
        if let Some(&base) = o.line_starts.get(m.0) {
            marks.push((base + m.1..base + m.2, if k == current { MARK_CURRENT } else { MARK }));
        }
    }
    let mut changed = false;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
        let mut area = egui::ScrollArea::both().id_salt(("code_edit", &o.path)).auto_shrink([false, false]);
        if let Some(line) = o.scroll_to.take() {
            area = area.vertical_scroll_offset((line as f32 * row_h - view_h * 0.3).max(0.0));
        }
        area.show(ui, |ui| {
            let clip = ui.clip_rect();
            let bg = ui.painter().add(egui::Shape::Noop);
            let exec_bg = ui.painter().add(egui::Shape::Noop);
            let error_bg = ui.painter().add(egui::Shape::Noop);
            let warn_bg = ui.painter().add(egui::Shape::Noop);
            ui.horizontal_top(|ui| {
                let w = n.to_string().len();
                // Scripts get a breakpoint column left of the numbers (click a number to toggle).
                let pad = if debug.is_some() { "  " } else { "" };
                let numbers: Vec<String> = (1..=n).map(|i| format!("{pad}{i:>w$}")).collect();
                let gutter = ui.add(
                    egui::Label::new(egui::RichText::new(numbers.join("\n")).font(font.clone()).color(ui.visuals().weak_text_color()))
                        .selectable(false)
                        .sense(if debug.is_some() { egui::Sense::click() } else { egui::Sense::hover() }),
                );
                if let Some(d) = debug {
                    let top = gutter.rect.top();
                    let x = gutter.rect.left() + row_h * 0.35;
                    let y = |l: u32| top + (l as f32 - 0.5) * row_h;
                    let painter = ui.painter();
                    for &l in d.breakpoints.iter().filter(|l| **l as usize <= n) {
                        let (c, r) = (egui::pos2(x, y(l)), row_h * 0.3);
                        match d.options.get(&l) {
                            // A logpoint: a diamond.
                            Some(o) if o.log.is_some() => {
                                let k = r * 1.2;
                                let pts = vec![c + egui::vec2(0.0, -k), c + egui::vec2(k, 0.0), c + egui::vec2(0.0, k), c + egui::vec2(-k, 0.0)];
                                painter.add(egui::Shape::convex_polygon(pts, BREAKPOINT, egui::Stroke::NONE));
                            }
                            // With a condition: a dot with "=".
                            Some(_) => {
                                painter.circle_filled(c, r, BREAKPOINT);
                                let s = egui::Stroke::new(1.3_f32, egui::Color32::WHITE);
                                for dy in [-r * 0.32, r * 0.32] {
                                    painter.line_segment([c + egui::vec2(-r * 0.55, dy), c + egui::vec2(r * 0.55, dy)], s);
                                }
                            }
                            None => {
                                painter.circle_filled(c, r, BREAKPOINT);
                            }
                        }
                    }
                    if let Some(l) = d.exec_line {
                        painter.text(egui::pos2(x, y(l)), egui::Align2::CENTER_CENTER, "▶", font.clone(), EXEC_ARROW);
                    }
                    let line_at = |p: egui::Pos2| ((p.y - top) / row_h).floor() as u32 + 1;
                    if gutter.clicked()
                        && let Some(p) = gutter.interact_pointer_pos()
                    {
                        let l = line_at(p);
                        if l as usize <= n {
                            toggle_line = Some(l);
                        }
                    }
                    // Right-click: the condition / log message of that line's breakpoint.
                    if gutter.secondary_clicked()
                        && let Some(p) = gutter.interact_pointer_pos()
                        && let Some(m) = menu.as_deref_mut()
                    {
                        let l = line_at(p).min(n as u32).max(1);
                        let o = d.options.get(&l).cloned().unwrap_or_default();
                        *m = Some(BreakpointMenu {
                            line: l,
                            exists: d.breakpoints.contains(&l),
                            condition: o.condition.unwrap_or_default(),
                            log: o.log.unwrap_or_default(),
                        });
                    }
                    let tip = match gutter.hover_pos().map(line_at).and_then(|l| d.options.get(&l)) {
                        Some(o) => {
                            let mut t = Vec::new();
                            if let Some(c) = &o.condition {
                                t.push(format!("Stops when: {c}"));
                            }
                            if let Some(m) = &o.log {
                                t.push(format!("Logs: {m}"));
                            }
                            t.push("Right-click to edit".into());
                            t.join("\n")
                        }
                        None => "Click a line number: breakpoint on / off (F9)\nRight-click: a condition or a log message".into(),
                    };
                    let gutter = gutter.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
                    // (Menus close on any click by default; this one has text fields.)
                    egui::Popup::context_menu(&gutter).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        let Some(m) = menu.as_deref_mut().and_then(|m| m.as_mut()) else { return };
                        breakpoint_menu(ui, m, &mut toggle_line, bp_edit.as_deref_mut());
                    });
                }
                let font_l = font.clone();
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                    let text = buf.as_str();
                    let tokens = highlight::tokenize_text(text, lang);
                    let job = highlight::layout_job(text, &tokens, &font_l, &marks);
                    ui.ctx().fonts_mut(|f| f.layout_job(job))
                };
                let out = egui::TextEdit::multiline(&mut o.text)
                        .id(edit_id)
                        .code_editor()
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .desired_width(f32::INFINITY)
                        .desired_rows(n.max(1))
                        .lock_focus(true)
                        .layouter(&mut layouter)
                        .show(ui);
                let resp = &out.response.response;
                changed = resp.changed();
                // Go to Definition: Ctrl+hover underlines a name, Ctrl+click or F12 goes there.
                let to_screen = |c: egui::text::CCursor| out.galley.pos_from_cursor(c).translate(out.galley_pos.to_vec2());
                let menu = resp.secondary_clicked();
                if (menu || ui.input(|i| i.modifiers.command))
                    && let Some(p) = resp.hover_pos()
                {
                    let at = out.galley.cursor_from_pos(p - out.galley_pos);
                    if let Some((a, b, word)) = word_at_index(&o.text, at.index) {
                        let (ra, rb) = (to_screen(egui::text::CCursor::new(a)), to_screen(egui::text::CCursor::new(b)));
                        let r = egui::Rect::from_min_max(ra.left_top(), egui::pos2(rb.left(), ra.bottom()));
                        let req = GotoReq { name: word.clone(), rect: r, line: line_of(&o.text, at.index) };
                        if menu {
                            nav.menu = Some(req);
                        } else {
                            if ui.input(|i| i.pointer.primary_clicked()) {
                                nav.goto = Some(req);
                            }
                            nav.hovered = Some((word, r));
                        }
                    }
                }
                // Shift+F12 first: a plain F12 shortcut also matches while Shift is held.
                if ui.memory(|m| m.has_focus(edit_id))
                    && let Some(r) = out.cursor_range
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F12))
                    && let Some((_, _, word)) = word_at_index(&o.text, r.primary.index)
                {
                    nav.refs = Some(GotoReq { name: word, rect: to_screen(r.primary), line: line_of(&o.text, r.primary.index) });
                }
                if ui.memory(|m| m.has_focus(edit_id))
                    && let Some(r) = out.cursor_range
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F12))
                    && let Some((_, _, word)) = word_at_index(&o.text, r.primary.index)
                {
                    nav.goto = Some(GotoReq { name: word, rect: to_screen(r.primary), line: line_of(&o.text, r.primary.index) });
                }
                // Breakpoints follow inserted / deleted lines.
                if changed
                    && debug.is_some()
                    && let Some(r) = out.cursor_range
                {
                    let now = o.text.matches('\n').count() + 1;
                    let delta = now as i64 - lines_before as i64;
                    if delta != 0 {
                        let line = o.text.chars().take(r.primary.index).filter(|c| *c == '\n').count() as u32 + 1;
                        shifted = Some((line, delta as i32));
                    }
                }
                if let Some((source, st)) = comp.as_mut() {
                    let cursor = out.cursor_range.filter(|r| r.is_empty()).map(|r| r.primary);
                    // (The outer response of the TextEdit doesn't carry its focus.)
                    let focused = ui.memory(|m| m.has_focus(edit_id));
                    match cursor {
                        Some(c) if focused && changed => match completion::suggest(source, &o.text, c.index) {
                            Some((start, items)) => {
                                if st.items.first().map(|i| &i.label) != items.first().map(|i| &i.label) {
                                    st.selected = 0;
                                }
                                st.selected = st.selected.min(items.len() - 1);
                                st.items = items;
                                st.start = start;
                                st.cursor = c.index;
                                let at = out.galley.pos_from_cursor(c).translate(out.galley_pos.to_vec2());
                                st.anchor = at.left_bottom() + egui::vec2(0.0, 2.0);
                                st.line_top = at.top();
                            }
                            None => st.close(),
                        },
                        // Moving the cursor or leaving the editor closes it.
                        Some(c) if focused && c.index == st.cursor => {}
                        _ => st.close(),
                    }
                    // The call hint follows the cursor (recomputed when it moves or the text changes).
                    match cursor {
                        Some(c) if focused => {
                            if changed || st.hint_cursor != Some(c.index) {
                                st.hint = completion::call_hint(source, &o.text, c.index);
                                st.hint_cursor = Some(c.index);
                                st.hint_at = out.galley.pos_from_cursor(c).translate(out.galley_pos.to_vec2()).left_top();
                            }
                        }
                        _ => {
                            st.hint = None;
                            st.hint_cursor = None;
                        }
                    }
                }
                if let Some(l) = o.highlight {
                    let top = resp.rect.top() + l as f32 * row_h;
                    let rect = egui::Rect::from_min_max(egui::pos2(clip.left(), top), egui::pos2(clip.right(), top + row_h));
                    ui.painter().set(bg, egui::Shape::rect_filled(rect, 0.0, LINE_HIGHLIGHT));
                }
                if let Some(l) = debug.and_then(|d| d.exec_line) {
                    let top = resp.rect.top() + (l as f32 - 1.0) * row_h;
                    let rect = egui::Rect::from_min_max(egui::pos2(clip.left(), top), egui::pos2(clip.right(), top + row_h));
                    ui.painter().set(exec_bg, egui::Shape::rect_filled(rect, 0.0, EXEC_LINE));
                }
                let line_rect = |l: u32| {
                    let top = resp.rect.top() + (l as f32 - 1.0) * row_h;
                    egui::Rect::from_min_max(egui::pos2(clip.left(), top), egui::pos2(clip.right(), top + row_h))
                };
                let warn_rects =
                    warn_lines.iter().filter(|l| **l as usize <= n).map(|l| egui::Shape::rect_filled(line_rect(*l), 0.0, LINT_WARNING_LINE));
                ui.painter().set(warn_bg, egui::Shape::Vec(warn_rects.collect()));
                if let Some(l) = error_line.filter(|l| *l as usize <= n) {
                    let top = resp.rect.top() + (l as f32 - 1.0) * row_h;
                    let rect = egui::Rect::from_min_max(egui::pos2(clip.left(), top), egui::pos2(clip.right(), top + row_h));
                    ui.painter().set(error_bg, egui::Shape::rect_filled(rect, 0.0, COMPILE_ERROR_LINE));
                }
                // F9: breakpoint on the cursor's line.
                if debug.is_some()
                    && ui.memory(|m| m.has_focus(edit_id))
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F9))
                    && let Some(r) = out.cursor_range
                {
                    let line = o.text.chars().take(r.primary.index).filter(|c| *c == '\n').count() as u32 + 1;
                    toggle_line = Some(line);
                }
            });
        });
    });
    if let Some((_, st)) = comp.as_ref() {
        completion::hint_popup(ui.ctx(), st);
    }
    if let Some((_, st)) = comp.as_mut()
        && let Some(item) = completion::popup(ui.ctx(), st)
    {
        completion::insert(ui.ctx(), edit_id, &mut o.text, st, &item);
        ui.ctx().memory_mut(|m| m.request_focus(edit_id));
        inserted = true;
    }
    if changed || inserted {
        o.dirty = true;
        o.rev += 1_000_000; // distinct from load revisions
        o.refresh_lines();
    }
    if let (Some(l), Some(t)) = (toggle_line, toggle) {
        *t = Some(l);
    }
    if let (Some(v), Some(s)) = (shifted, shift) {
        *s = Some(v);
    }
    None
}
