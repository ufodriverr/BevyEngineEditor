//! The Code tab: browse the indexed source files, search symbols, read code with
//! syntax highlighting and line numbers, and edit scripts / shaders / RON files
//! in place (they hot-reload from disk). Also the small jump-to-source links
//! used by the Inspector, Systems and Resources panels.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bevy::prelude::*;
use bevy_egui::egui;

use super::{EditorTab, EditorUiState};
use super::highlight::{self, HlState};
use crate::source_index::{KindFilter, Lang, SourceIndex, SourceIndexer, Symbol, SymbolKind};

/// Files bigger than this are not opened.
const MAX_OPEN_BYTES: u64 = 32 * 1024 * 1024;
/// Editable file types bigger than this open read-only.
const MAX_EDIT_BYTES: usize = 512 * 1024;

const SEARCH_ID: &str = "code_symbol_search";
const FIND_ID: &str = "code_find_field";
const EDITOR_ID: &str = "code_editor_text";

/// Ask the editor UI to open a file in the Code tab at a 1-based line (0 = no line).
/// Used by the panels' source links and the `editor.read_source` API.
#[derive(Resource, Default)]
pub struct CodeNavRequest(pub Option<(PathBuf, usize)>);

pub fn request_open(world: &mut World, path: PathBuf, line: usize) {
    if let Some(mut r) = world.get_resource_mut::<CodeNavRequest>() {
        r.0 = Some((path, line));
    }
}

#[derive(Default)]
struct TreeNode {
    dirs: BTreeMap<String, TreeNode>,
    files: Vec<(String, usize)>,
}

struct OpenFile {
    path: PathBuf,
    lang: Lang,
    /// Text with `\n` line endings (tabs expanded when read-only).
    text: String,
    crlf: bool,
    line_starts: Vec<usize>,
    /// Highlighter state at the start of each line (read-only view).
    line_states: Vec<HlState>,
    editable: bool,
    dirty: bool,
    mtime: Option<SystemTime>,
    changed_on_disk: bool,
    rev: u64,
    /// 0-based line to highlight.
    highlight: Option<usize>,
    /// 0-based line to scroll into view next frame.
    scroll_to: Option<usize>,
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect()
}

impl OpenFile {
    fn load(path: &Path, rev: u64) -> Result<Self, String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.len() > MAX_OPEN_BYTES {
            return Err(format!("{} is too large to open ({} MB)", path.display(), meta.len() / (1024 * 1024)));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let raw = String::from_utf8_lossy(&bytes).into_owned();
        let crlf = raw.contains("\r\n");
        let mut text = if crlf { raw.replace("\r\n", "\n") } else { raw };
        let lang = Lang::from_path(path);
        let editable = lang.is_editable() && text.len() <= MAX_EDIT_BYTES;
        if !editable && text.contains('\t') {
            text = text.replace('\t', "    ");
        }
        let mut f = OpenFile {
            path: path.to_path_buf(),
            lang,
            text,
            crlf,
            line_starts: Vec::new(),
            line_states: Vec::new(),
            editable,
            dirty: false,
            mtime: meta.modified().ok(),
            changed_on_disk: false,
            rev,
            highlight: None,
            scroll_to: None,
        };
        f.refresh_lines();
        Ok(f)
    }

    fn refresh_lines(&mut self) {
        self.line_starts = compute_line_starts(&self.text);
        if !self.editable {
            self.line_states = highlight::line_states(&self.text, self.lang);
        }
    }

    fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    fn line_text(&self, i: usize) -> &str {
        let a = self.line_starts[i];
        let z = self.line_starts.get(i + 1).map(|e| e - 1).unwrap_or(self.text.len());
        &self.text[a..z]
    }
}

#[derive(Default)]
pub struct CodeState {
    query: String,
    filter: Option<KindFilter>,
    results: Vec<u32>,
    results_key: (String, Option<KindFilter>, u64),
    tree: Option<(u64, TreeNode)>,
    open: Option<OpenFile>,
    /// Unsaved buffers of files the user switched away from.
    stash: HashMap<PathBuf, String>,
    error: Option<String>,
    rev_counter: u64,
    find_open: bool,
    find_query: String,
    find_focus: bool,
    /// (line, byte start in line, byte end in line)
    find_matches: Vec<(usize, usize, usize)>,
    find_current: usize,
    find_key: (String, u64),
    last_disk_check: f64,
    /// Rhai completion: what can be completed (built on first use) and the popup.
    completion_source: Option<super::completion::Source>,
    completion: super::completion::CompletionState,
    /// Breakpoints and the debugger's line for the open script (set each frame).
    debug_view: Option<DebugView>,
    /// A gutter click / F9 on this 1-based line, and lines inserted / deleted
    /// this frame (cursor line after the edit, change in line count).
    breakpoint_toggle: Option<u32>,
    line_shift: Option<(u32, i32)>,
    /// The debugger session revision last shown.
    debug_revision: u64,
    had_trace: bool,
}

/// What the gutter of an open script shows.
struct DebugView {
    rel: String,
    breakpoints: std::collections::BTreeSet<u32>,
    /// The line the debugger is on (1-based), when this script is the one stopped.
    exec_line: Option<u32>,
}

const BREAKPOINT: egui::Color32 = egui::Color32::from_rgb(220, 64, 64);
const EXEC_LINE: egui::Color32 = egui::Color32::from_rgba_premultiplied(90, 70, 10, 120);
const EXEC_ARROW: egui::Color32 = egui::Color32::from_rgb(255, 200, 60);

/// Show the debugger's current step: open the script at its line, bring the
/// Code tab up (out of a maximized Game view) and select the object.
pub fn follow_debugger(world: &mut World, s: &mut EditorUiState) {
    use editor_runtime::script_debug::ScriptDebugSession;
    let Some(session) = world.get_resource::<ScriptDebugSession>() else { return };
    if session.revision == s.code.debug_revision {
        return;
    }
    s.code.debug_revision = session.revision;
    let (Some(trace), Some(step)) = (session.trace.clone(), session.step_now().cloned()) else {
        s.code.had_trace = false;
        return;
    };
    let Some(dir) = world.resource::<crate::state::EditorState>().mode.assets_dir() else { return };
    let path = s
        .code
        .open
        .as_ref()
        .filter(|o| crate::script_debugger::rel_under(&dir, &o.path).as_deref() == Some(trace.script.as_str()))
        .map(|o| o.path.clone())
        .unwrap_or_else(|| dir.join(&trace.script));
    s.code.open_at(path, step.line as usize);
    if s.maximized.is_some() {
        s.toggle_maximize();
        s.maximized_by_play = false;
    }
    s.open_tab(EditorTab::Code);
    if !std::mem::replace(&mut s.code.had_trace, true) {
        world.resource_mut::<crate::state::Selection>().set(trace.entity);
        crate::state::set_status(
            world,
            format!(
                "Breakpoint: {}:{} in {}() on {}  —  F10 step over · F11 step into · Shift+F11 out · F5 continue",
                trace.script, step.line, trace.call, trace.entity_name
            ),
        );
    }
}

/// The debugger section at the top of the Code tab's side panel.
fn debug_panel(ui: &mut egui::Ui, session: &editor_runtime::script_debug::ScriptDebugSession) -> Option<crate::script_debugger::DebugAction> {
    use crate::script_debugger::DebugAction;
    use editor_runtime::script_debug::StepAction;
    let trace = session.trace.as_ref()?;
    let step = session.step_now()?;
    let mut action = None;
    egui::Frame::group(ui.style()).fill(egui::Color32::from_rgb(52, 44, 22)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let file = trace.script.rsplit('/').next().unwrap_or(&trace.script);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(EXEC_ARROW, "⏸ Breakpoint");
            ui.strong(format!("{file}:{}", step.line));
        });
        ui.weak(format!(
            "{}() on {} · step {} / {}{}",
            step.function,
            trace.entity_name,
            session.current + 1,
            trace.steps.len(),
            if trace.truncated { " (recording cut)" } else { "" }
        ));
        ui.horizontal_wrapped(|ui| {
            let b = |ui: &mut egui::Ui, text: &str, tip: &str| ui.button(text).on_hover_text(tip).clicked();
            if b(ui, "➡ Over", "F10: the next statement in this function (calls run through)") {
                action = Some(DebugAction::Step(StepAction::Over));
            }
            if b(ui, "⬇ Into", "F11: the next statement, into called functions") {
                action = Some(DebugAction::Step(StepAction::Into));
            }
            if b(ui, "⬆ Out", "Shift+F11: the statement after this function returns") {
                action = Some(DebugAction::Step(StepAction::Out));
            }
            if b(ui, "⬅ Back", "One recorded step back") {
                action = Some(DebugAction::Step(StepAction::Back));
            }
            if b(ui, "▶ Continue", "F5: play on until a breakpoint is hit again") {
                action = Some(DebugAction::Continue);
            }
        });
        if let Some(r) = &step.returned {
            ui.label(egui::RichText::new(format!("↩ returned {r}")).monospace());
        }
        let grid = |ui: &mut egui::Ui, id: &str, list: &[(String, String)]| {
            if list.is_empty() {
                ui.weak("(none)");
                return;
            }
            egui::Grid::new(id).num_columns(2).striped(true).show(ui, |ui| {
                for (k, v) in list {
                    ui.monospace(k);
                    ui.add(egui::Label::new(egui::RichText::new(v).monospace()).truncate()).on_hover_text(v);
                    ui.end_row();
                }
            });
        };
        egui::ScrollArea::vertical().id_salt("debug_vars").max_height(260.0).show(ui, |ui| {
            egui::CollapsingHeader::new("Locals").default_open(true).show(ui, |ui| grid(ui, "dbg_locals", &step.locals));
            egui::CollapsingHeader::new(format!("this ({})", trace.entity_name))
                .id_salt("dbg_this")
                .default_open(true)
                .show(ui, |ui| grid(ui, "dbg_this_grid", &step.this_vars));
            egui::CollapsingHeader::new("Call stack").default_open(true).show(ui, |ui| {
                for f in &step.stack {
                    ui.monospace(f);
                }
            });
        });
    });
    action
}

#[derive(Clone, Debug)]
enum Act {
    Save,
    Reload,
    External(usize),
    Goto(usize),
    FindStep(bool),
}

impl CodeState {
    fn next_rev(&mut self) -> u64 {
        self.rev_counter += 1;
        self.rev_counter
    }

    /// Open `path` (1-based `line`, 0 = top / keep position) in the viewer.
    pub fn open_at(&mut self, path: PathBuf, line: usize) {
        let target = line.checked_sub(1);
        let same = self.open.as_ref().is_some_and(|o| o.path == path);
        if !same {
            if let Some(o) = self.open.take()
                && o.dirty
            {
                self.stash.insert(o.path, o.text);
            }
            let rev = self.next_rev();
            match OpenFile::load(&path, rev) {
                Ok(mut f) => {
                    if let Some(buf) = self.stash.remove(&path) {
                        f.text = buf;
                        f.dirty = true;
                        f.refresh_lines();
                    }
                    f.scroll_to = Some(0);
                    self.open = Some(f);
                    self.error = None;
                }
                Err(e) => {
                    self.error = Some(e);
                    return;
                }
            }
        }
        if let (Some(o), Some(t)) = (self.open.as_mut(), target) {
            let t = t.min(o.line_count().saturating_sub(1));
            o.highlight = Some(t);
            o.scroll_to = Some(t);
        }
    }

    fn reload(&mut self) {
        let Some(old) = self.open.take() else { return };
        let rev = self.next_rev();
        match OpenFile::load(&old.path, rev) {
            Ok(mut f) => {
                f.highlight = old.highlight.filter(|l| *l < f.line_count());
                self.open = Some(f);
            }
            Err(e) => {
                self.error = Some(e);
                self.open = Some(old);
            }
        }
    }

    fn save(&mut self) -> Result<String, String> {
        let o = self.open.as_mut().ok_or("no file open")?;
        let text = if o.crlf { o.text.replace('\n', "\r\n") } else { o.text.clone() };
        std::fs::write(&o.path, text).map_err(|e| format!("Save failed: {e}"))?;
        o.dirty = false;
        o.changed_on_disk = false;
        o.mtime = mtime(&o.path);
        Ok(format!(
            "Saved {} ({})",
            o.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            if matches!(o.lang, Lang::Rhai | Lang::Wgsl) { "hot-reloads in the running scene" } else { "written to disk" }
        ))
    }

    /// Once a second: reload the open file if it changed on disk (or flag it when it has edits).
    fn check_disk(&mut self, now: f64) {
        if now - self.last_disk_check < 1.0 {
            return;
        }
        self.last_disk_check = now;
        let Some(o) = &mut self.open else { return };
        let m = mtime(&o.path);
        if m.is_some() && m != o.mtime {
            if o.dirty {
                o.changed_on_disk = true;
                o.mtime = m;
            } else {
                self.reload();
            }
        }
    }

    fn update_find(&mut self) {
        let Some(o) = &self.open else {
            self.find_matches.clear();
            return;
        };
        let key = (self.find_query.clone(), o.rev);
        if key == self.find_key {
            return;
        }
        self.find_key = key;
        self.find_matches.clear();
        let q = self.find_query.to_ascii_lowercase();
        if q.is_empty() {
            return;
        }
        for i in 0..o.line_count() {
            let line = o.line_text(i).to_ascii_lowercase();
            let mut from = 0;
            while let Some(p) = line[from..].find(&q) {
                let a = from + p;
                self.find_matches.push((i, a, a + q.len()));
                from = a + q.len();
                if self.find_matches.len() >= 10_000 {
                    return;
                }
            }
        }
        // Start at the first match at or after the highlighted line.
        let cur = o.highlight.unwrap_or(0);
        self.find_current = self.find_matches.iter().position(|m| m.0 >= cur).unwrap_or(0);
    }

    fn goto_match(&mut self, idx: usize) {
        let Some(&(line, _, _)) = self.find_matches.get(idx) else { return };
        self.find_current = idx;
        if let Some(o) = &mut self.open {
            o.highlight = Some(line);
            o.scroll_to = Some(line);
        }
    }

    fn act(&mut self, act: Act) -> Option<String> {
        match act {
            Act::Save => return Some(self.save().unwrap_or_else(|e| e)),
            Act::Reload => {
                if let Some(o) = &self.open {
                    self.stash.remove(&o.path);
                }
                self.reload();
            }
            Act::External(line) => {
                if let Some(o) = &self.open {
                    return Some(open_in_external_editor(&o.path, line));
                }
            }
            Act::Goto(line) => {
                if let Some(o) = &self.open {
                    let p = o.path.clone();
                    self.open_at(p, line);
                }
            }
            Act::FindStep(forward) => {
                let n = self.find_matches.len();
                if n > 0 {
                    let i = if forward { (self.find_current + 1) % n } else { (self.find_current + n - 1) % n };
                    self.goto_match(i);
                }
            }
        }
        None
    }
}

/// Open a file in VS Code at a line (`code -g file:line`), else with the OS default app.
pub fn open_in_external_editor(path: &Path, line: usize) -> String {
    let target = format!("{}:{}", path.display(), line.max(1));
    if let Some(code) = find_vscode()
        && std::process::Command::new(&code).arg("-g").arg(&target).spawn().is_ok()
    {
        return format!("Opened {target} in VS Code");
    }
    crate::project_ops::open_in_file_manager(path);
    format!("Opened {} with the default app (VS Code's `code` command was not found)", path.display())
}

fn find_vscode() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["code.cmd", "code.exe"] } else { &["code"] };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for n in names {
                let p = dir.join(n);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    if cfg!(windows)
        && let Some(local) = std::env::var_os("LOCALAPPDATA")
    {
        let p = PathBuf::from(local).join("Programs/Microsoft VS Code/bin/code.cmd");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn kind_color(kind: SymbolKind) -> egui::Color32 {
    use egui::Color32;
    match kind {
        SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Type => Color32::from_rgb(78, 201, 176),
        SymbolKind::Trait => Color32::from_rgb(184, 215, 163),
        SymbolKind::Fn => Color32::from_rgb(220, 220, 170),
        SymbolKind::Impl => Color32::from_rgb(150, 150, 150),
        SymbolKind::Const | SymbolKind::Static => Color32::from_rgb(79, 193, 255),
        SymbolKind::Mod | SymbolKind::Macro => Color32::from_rgb(197, 134, 192),
        SymbolKind::Plugin | SymbolKind::PluginReg => Color32::from_rgb(255, 170, 80),
        SymbolKind::SystemReg => Color32::from_rgb(120, 180, 255),
    }
}

const FILTERS: &[(Option<KindFilter>, &str)] = &[
    (None, "All"),
    (Some(KindFilter::AnyType), "Types"),
    (Some(KindFilter::Component), "Components"),
    (Some(KindFilter::Resource), "Resources"),
    (Some(KindFilter::Kind(SymbolKind::Fn)), "Functions"),
    (Some(KindFilter::Kind(SymbolKind::Plugin)), "Plugins"),
    (Some(KindFilter::Kind(SymbolKind::SystemReg)), "System registrations"),
];

pub fn code_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let indexer = world.get_resource::<SourceIndexer>().cloned();
    let index = indexer.as_ref().and_then(|i| i.index());
    let st = &mut s.code;
    let now = ui.input(|i| i.time);
    st.check_disk(now);
    let mut status: Option<String> = None;
    let mut debug_action = None;
    // Breakpoints and the debugger's line for the open script.
    st.debug_view = st.open.as_ref().filter(|o| o.lang == Lang::Rhai).and_then(|o| crate::script_debugger::script_rel(world, &o.path)).map(|rel| {
        use editor_runtime::script_debug::{ScriptBreakpoints, ScriptDebugSession};
        let breakpoints = world.get_resource::<ScriptBreakpoints>().and_then(|b| b.lines.get(&rel).cloned()).unwrap_or_default();
        let exec_line = world
            .get_resource::<ScriptDebugSession>()
            .and_then(|s| s.trace.as_ref().filter(|t| t.script == rel).and(s.step_now()).map(|s| s.line));
        DebugView { rel, breakpoints, exec_line }
    });

    // Shortcuts while the pointer is over this tab or one of its text fields has focus.
    let ids = [SEARCH_ID, FIND_ID, EDITOR_ID].map(egui::Id::new);
    let focused = ui.memory(|m| m.focused());
    let ours_focused = focused.is_some_and(|f| ids.contains(&f));
    if ours_focused || ui.rect_contains_pointer(ui.max_rect()) {
        if st.open.is_some() && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
            st.find_open = true;
            st.find_focus = true;
        }
        if st.open.as_ref().is_some_and(|o| o.editable && o.dirty)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::S))
        {
            status = st.act(Act::Save);
        }
    }

    // Fixed proportional width: a resizable panel grows to its maximum with full-width content.
    let side = (ui.available_width() * 0.3).clamp(180.0, 380.0);
    egui::Panel::left("code_tab_side")
        .resizable(false)
        .exact_size(side)
        .show_inside(ui, |ui| {
            if let Some(session) = world.get_resource::<editor_runtime::script_debug::ScriptDebugSession>()
                && session.trace.is_some()
            {
                debug_action = debug_panel(ui, session);
                ui.add_space(4.0);
            }
            side_panel(ui, st, indexer.as_ref(), index.as_deref())
        });
    egui::CentralPanel::no_frame().show_inside(ui, |ui| {
        if st.completion_source.is_none() && st.open.as_ref().is_some_and(|o| o.editable && o.lang == Lang::Rhai) {
            st.completion_source = Some(super::completion::Source::build(world));
        }
        if let Some(msg) = viewer(ui, st, index.as_deref()) {
            status = Some(msg);
        }
    });
    if let (Some((cursor, delta)), Some(view)) = (st.line_shift.take(), st.debug_view.as_ref())
        && let Some(mut b) = world.get_resource_mut::<editor_runtime::script_debug::ScriptBreakpoints>()
    {
        b.shift(&view.rel, cursor, delta);
    }
    if let (Some(line), Some(view)) = (st.breakpoint_toggle.take(), st.debug_view.as_ref()) {
        let on = crate::script_debugger::toggle_breakpoint(world, &view.rel, line);
        status = Some(format!("Breakpoint {} at {}:{line}", if on { "set" } else { "cleared" }, view.rel));
    }
    if let Some(a) = debug_action {
        status = Some(crate::script_debugger::act(world, a).unwrap_or_else(|e| e));
    }
    if let Some(msg) = status {
        crate::state::set_status(world, msg);
    }
}

fn side_panel(ui: &mut egui::Ui, st: &mut CodeState, indexer: Option<&SourceIndexer>, index: Option<&SourceIndex>) {
    let Some(indexer) = indexer else {
        ui.weak("Source index is not available.");
        return;
    };
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut st.query)
                .id(egui::Id::new(SEARCH_ID))
                .hint_text("🔍 Find symbol (Player, move_, Type::fn)")
                .desired_width((ui.available_width() - 28.0).max(60.0)),
        );
        if r.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && let (Some(index), Some(&first)) = (index, st.results.first())
        {
            let s = &index.symbols[first as usize];
            st.open_at(index.file(s).path.clone(), s.line as usize);
        }
        let label = FILTERS.iter().find(|f| f.0 == st.filter).map(|f| f.1).unwrap_or("All");
        ui.menu_button("⏷", |ui| {
            for (f, name) in FILTERS {
                if ui.selectable_label(st.filter == *f, *name).clicked() {
                    st.filter = *f;
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(format!("Kind filter: {label}"));
    });
    ui.horizontal(|ui| {
        match index {
            Some(i) => {
                let roots: Vec<String> = i.roots.iter().map(|r| r.display().to_string()).collect();
                ui.weak(format!("{} files · {} symbols", i.stats.files, i.stats.symbols)).on_hover_text(format!(
                    "Indexed folders:\n{}\n\n{} lines, built in {:.0} ms ({} files parsed){}\nRe-checks file changes every few seconds.",
                    roots.join("\n"),
                    i.stats.lines,
                    i.stats.build_ms,
                    i.stats.reparsed_files,
                    if i.stats.truncated { "\nStopped early: the folder is very large." } else { "" }
                ));
            }
            None => {
                ui.weak("Indexing…");
            }
        }
        if indexer.is_building() {
            ui.spinner();
        }
        if st.filter.is_some() {
            ui.weak(format!("· {}", FILTERS.iter().find(|f| f.0 == st.filter).map(|f| f.1).unwrap_or("")));
        }
        if ui.small_button("⟳").on_hover_text("Re-index all files now").clicked() {
            indexer.request_refresh();
        }
    });
    ui.separator();
    let Some(index) = index else { return };
    if st.query.trim().is_empty() && st.filter.is_none() {
        file_tree(ui, st, index);
    } else {
        search_results(ui, st, index);
    }
}

fn search_results(ui: &mut egui::Ui, st: &mut CodeState, index: &SourceIndex) {
    let key = (st.query.clone(), st.filter, index.generation);
    if key != st.results_key {
        st.results = if st.query.trim().is_empty() {
            // Filter only: list everything of that kind.
            let f = st.filter;
            index.symbols.iter().enumerate().filter(|(_, s)| f.is_none_or(|f| f.matches(s))).map(|(i, _)| i as u32).take(2000).collect()
        } else {
            index.search(&st.query, st.filter, 500)
        };
        st.results_key = key;
    }
    if st.results.is_empty() {
        ui.weak("No matching symbols.");
        return;
    }
    let row_h = ui.spacing().interact_size.y;
    let mut clicked: Option<u32> = None;
    let results = std::mem::take(&mut st.results);
    egui::ScrollArea::vertical().id_salt("code_results").auto_shrink([false, false]).show_rows(
        ui,
        row_h,
        results.len(),
        |ui, range| {
            for &id in &results[range] {
                let sym = &index.symbols[id as usize];
                let file = index.file(sym);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
                let painter = ui.painter_at(rect);
                if resp.hovered() {
                    painter.rect_filled(rect, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let font = egui::TextStyle::Body.resolve(ui.style());
                let mono = egui::TextStyle::Monospace.resolve(ui.style());
                let y = rect.center().y;
                painter.text(egui::pos2(rect.left() + 4.0, y), egui::Align2::LEFT_CENTER, sym.kind.badge(), mono, kind_color(sym.kind));
                let name_rect = painter.text(
                    egui::pos2(rect.left() + 20.0, y),
                    egui::Align2::LEFT_CENTER,
                    sym.display_name(),
                    font.clone(),
                    ui.visuals().strong_text_color(),
                );
                let where_ = if sym.kind == SymbolKind::SystemReg {
                    format!("{} · {}:{}", sym.container, file_name(&file.rel), sym.line)
                } else {
                    format!("{}:{}", file_name(&file.rel), sym.line)
                };
                painter.text(
                    egui::pos2(name_rect.right() + 8.0, y),
                    egui::Align2::LEFT_CENTER,
                    where_,
                    egui::FontId::proportional(font.size * 0.9),
                    ui.visuals().weak_text_color(),
                );
                let resp = resp.on_hover_ui(|ui| symbol_tooltip(ui, index, sym));
                if resp.clicked() {
                    clicked = Some(id);
                }
            }
        },
    );
    st.results = results;
    if let Some(id) = clicked {
        let s = &index.symbols[id as usize];
        st.open_at(index.file(s).path.clone(), s.line as usize);
    }
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn symbol_tooltip(ui: &mut egui::Ui, index: &SourceIndex, sym: &Symbol) {
    ui.set_max_width(520.0);
    ui.horizontal(|ui| {
        ui.colored_label(kind_color(sym.kind), sym.kind.name());
        ui.strong(sym.display_name());
    });
    if !sym.detail.is_empty() {
        ui.monospace(&sym.detail);
    }
    if !sym.derives.is_empty() {
        ui.weak(format!("derives: {}", sym.derives.join(", ")));
    }
    if !sym.doc.is_empty() {
        ui.separator();
        let doc: String = sym.doc.lines().take(14).collect::<Vec<_>>().join("\n");
        ui.label(doc);
    }
    ui.separator();
    ui.weak(format!("{}:{}", index.file(sym).rel, sym.line));
    if !sym.module.is_empty() {
        ui.weak(format!("module {}", sym.module));
    }
}

fn file_tree(ui: &mut egui::Ui, st: &mut CodeState, index: &SourceIndex) {
    if st.tree.as_ref().is_none_or(|(g, _)| *g != index.generation) {
        let mut root = TreeNode::default();
        for (i, f) in index.files.iter().enumerate() {
            let parts: Vec<&str> = f.rel.split('/').collect();
            let Some((name, dirs)) = parts.split_last() else { continue };
            let mut node = &mut root;
            for d in dirs {
                node = node.dirs.entry((*d).to_string()).or_default();
            }
            node.files.push(((*name).to_string(), i));
        }
        st.tree = Some((index.generation, root));
    }
    let open_path = st.open.as_ref().map(|o| o.path.clone());
    let open_rel = open_path.as_ref().and_then(|p| index.files.iter().find(|f| &f.path == p)).map(|f| format!("/{}", f.rel));
    let mut clicked = None;
    if let Some((_, root)) = &st.tree {
        egui::ScrollArea::vertical().id_salt("code_tree").auto_shrink([false, false]).show(ui, |ui| {
            tree_node_ui(ui, root, "", 0, index, open_path.as_deref(), open_rel.as_deref(), &mut clicked);
        });
    }
    if let Some(fi) = clicked {
        st.open_at(index.files[fi].path.clone(), 0);
    }
}

fn tree_node_ui(
    ui: &mut egui::Ui,
    node: &TreeNode,
    prefix: &str,
    depth: usize,
    index: &SourceIndex,
    open_path: Option<&Path>,
    open_rel: Option<&str>,
    clicked: &mut Option<usize>,
) {
    for (name, child) in &node.dirs {
        let full = format!("{prefix}/{name}");
        let contains_open = open_rel.is_some_and(|r| r.len() > full.len() && r.starts_with(&full) && r[full.len()..].starts_with('/'));
        egui::CollapsingHeader::new(format!("🗀 {name}"))
            .id_salt(("code_dir", &full))
            .default_open(depth == 0 || contains_open)
            .show(ui, |ui| tree_node_ui(ui, child, &full, depth + 1, index, open_path, open_rel, clicked));
    }
    for (name, fi) in &node.files {
        let f = &index.files[*fi];
        let selected = open_path == Some(f.path.as_path());
        let r = ui.selectable_label(selected, format!("{} {name}", f.lang.icon()));
        let r = r.on_hover_text(format!(
            "{} lines · {} symbols{}",
            f.lines,
            f.symbols.len(),
            if f.parsed { "" } else { " (too large to parse)" }
        ));
        if r.clicked() {
            *clicked = Some(*fi);
        }
    }
}

/// Right side: header, find bar, code view. Returns a status message.
fn viewer(ui: &mut egui::Ui, st: &mut CodeState, index: Option<&SourceIndex>) -> Option<String> {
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
            if ui.button("Open in VS Code").on_hover_text("code -g file:line (falls back to the default app)").clicked() {
                acts.push(Act::External(line));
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
                ui.colored_label(egui::Color32::from_rgb(240, 180, 80), "● modified");
            } else if !o.editable {
                ui.weak("read-only");
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(format!("{} {rel}", o.lang.icon())).monospace().strong()).truncate())
                    .on_hover_text(o.path.display().to_string());
            });
        });
    });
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
        let debug = st.debug_view.as_ref().map(|v| (v, &mut st.breakpoint_toggle, &mut st.line_shift));
        let clicked_line =
            if o.editable { editable_body(ui, o, &matches, current, comp, debug) } else { readonly_body(ui, o, &matches, current) };
        if let Some(l) = clicked_line {
            o.highlight = Some(l);
        }
    }
    if st.find_open {
        st.find_matches = matches;
    }

    let mut status = None;
    for a in acts {
        if let Some(m) = st.act(a) {
            status = Some(m);
        }
    }
    status
}

const MARK: egui::Color32 = egui::Color32::from_rgba_premultiplied(110, 95, 30, 160);
const MARK_CURRENT: egui::Color32 = egui::Color32::from_rgba_premultiplied(200, 120, 20, 200);
const LINE_HIGHLIGHT: egui::Color32 = egui::Color32::from_rgba_premultiplied(40, 70, 110, 140);

fn line_marks(matches: &[(usize, usize, usize)], current: usize, line: usize, base: usize) -> Vec<(std::ops::Range<usize>, egui::Color32)> {
    let start = matches.partition_point(|m| m.0 < line);
    matches[start..]
        .iter()
        .enumerate()
        .take_while(|(_, m)| m.0 == line)
        .map(|(k, m)| (base + m.1..base + m.2, if start + k == current { MARK_CURRENT } else { MARK }))
        .collect()
}

/// Virtualized read-only view (only visible lines are highlighted and laid out).
fn readonly_body(ui: &mut egui::Ui, o: &mut OpenFile, matches: &[(usize, usize, usize)], current: usize) -> Option<usize> {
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
                    ui.add(egui::Label::new(job).extend().selectable(true));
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

/// Editable view for scripts / shaders / RON: a code TextEdit with highlighting and a line-number gutter.
fn editable_body(
    ui: &mut egui::Ui,
    o: &mut OpenFile,
    matches: &[(usize, usize, usize)],
    current: usize,
    mut comp: Option<(&super::completion::Source, &mut super::completion::CompletionState)>,
    debug: Option<(&DebugView, &mut Option<u32>, &mut Option<(u32, i32)>)>,
) -> Option<usize> {
    let (debug, toggle, shift) = match debug {
        Some((v, t, s)) => (Some(v), Some(t), Some(s)),
        None => (None, None, None),
    };
    let mut toggle_line: Option<u32> = None;
    let mut shifted: Option<(u32, i32)> = None;
    let lines_before = o.line_count();
    use super::completion;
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
                        painter.circle_filled(egui::pos2(x, y(l)), row_h * 0.3, BREAKPOINT);
                    }
                    if let Some(l) = d.exec_line {
                        painter.text(egui::pos2(x, y(l)), egui::Align2::CENTER_CENTER, "▶", font.clone(), EXEC_ARROW);
                    }
                    if gutter.clicked()
                        && let Some(p) = gutter.interact_pointer_pos()
                    {
                        let l = ((p.y - top) / row_h).floor() as u32 + 1;
                        if l as usize <= n {
                            toggle_line = Some(l);
                        }
                    }
                    gutter.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Click a line number: breakpoint on / off (F9)");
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

// ---------------------------------------------------------------------------
// Jump-to-source links for other panels
// ---------------------------------------------------------------------------

fn current_index(world: &World) -> Option<std::sync::Arc<SourceIndex>> {
    world.get_resource::<SourceIndexer>()?.index()
}

/// The current source index (None while the first build is running).
pub fn index(world: &World) -> Option<std::sync::Arc<SourceIndex>> {
    current_index(world)
}

/// The type definition for a type path; for `Outer<Inner>` types defined outside
/// the indexed code (e.g. `State<Screen>`), the generic arguments are tried.
pub fn lookup_type<'a>(index: &'a SourceIndex, type_path: &str) -> Option<&'a Symbol> {
    if let Some(s) = index.find_type(type_path) {
        return Some(s);
    }
    let (a, z) = (type_path.find('<')?, type_path.rfind('>')?);
    if z <= a {
        return None;
    }
    type_path[a + 1..z].split(',').find_map(|part| lookup_type(index, part.trim()))
}

fn link_button(ui: &mut egui::Ui, icon: &str, index: &SourceIndex, sym: &Symbol, what: &str) -> bool {
    ui.small_button(icon)
        .on_hover_ui(|ui| {
            ui.weak(what);
            symbol_tooltip(ui, index, sym);
        })
        .clicked()
}

/// "📄" button opening the definition of a component / resource / state type (nothing if not indexed).
pub fn type_link(ui: &mut egui::Ui, world: &mut World, type_path: &str) {
    let Some(index) = current_index(world) else { return };
    let Some(sym) = lookup_type(&index, type_path) else { return };
    if link_button(ui, "📄", &index, sym, "Definition — click to open in the Code tab") {
        request_open(world, index.file(sym).path.clone(), sym.line as usize);
    }
}

/// "📄" (fn definition) and "⚙" (the `add_systems` line registering it) buttons for a system name.
pub fn system_links(ui: &mut egui::Ui, world: &mut World, system_name: &str) {
    let Some(index) = current_index(world) else { return };
    let mut target = None;
    if let Some(f) = index.find_fn(system_name)
        && link_button(ui, "📄", &index, f, "System fn — click to open in the Code tab")
    {
        target = Some((index.file(f).path.clone(), f.line as usize));
    }
    for r in index.find_system_registrations(system_name).into_iter().take(3) {
        let what = format!("Registered in {} — click to open the add_systems line", r.container);
        if link_button(ui, "⚙", &index, r, &what) {
            target = Some((index.file(r).path.clone(), r.line as usize));
        }
    }
    if let Some((p, l)) = target {
        request_open(world, p, l);
    }
}
