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

mod debugger_view;
mod browser;
mod goto;
mod text_view;
mod links;
pub use debugger_view::*;
use browser::*;
use goto::*;
use text_view::*;
pub use links::*;

/// Files bigger than this are not opened.
const MAX_OPEN_BYTES: u64 = 32 * 1024 * 1024;
/// Editable file types bigger than this open read-only.
const MAX_EDIT_BYTES: usize = 512 * 1024;

const SEARCH_ID: &str = "code_symbol_search";
const FIND_ID: &str = "code_find_field";
const EDITOR_ID: &str = "code_editor_text";

/// What another panel or the API asks the Code tab to show.
pub enum CodeNav {
    /// A file at a 1-based line (0 = no line).
    Open(PathBuf, usize),
    /// The references to a name, in the side panel.
    References(String),
}

/// A pending [`CodeNav`] for the Code tab (the panels' source links, the
/// Inspector's "Used by" list, `editor.read_source` / `editor.find_references`
/// with `show`).
#[derive(Resource, Default)]
pub struct CodeNavRequest(pub Option<CodeNav>);

/// Open a file in the Code tab at a 1-based line (0 = no line).
pub fn request_open(world: &mut World, path: PathBuf, line: usize) {
    if let Some(mut r) = world.get_resource_mut::<CodeNavRequest>() {
        r.0 = Some(CodeNav::Open(path, line));
    }
}

/// List the references to `name` in the Code tab.
pub fn request_references(world: &mut World, name: &str) {
    if let Some(mut r) = world.get_resource_mut::<CodeNavRequest>() {
        r.0 = Some(CodeNav::References(name.to_string()));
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
    fn load(path: &Path, rev: u64, own_code: Option<&Path>) -> Result<Self, String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.len() > MAX_OPEN_BYTES {
            return Err(format!("{} is too large to open ({} MB)", path.display(), meta.len() / (1024 * 1024)));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let raw = String::from_utf8_lossy(&bytes).into_owned();
        let crlf = raw.contains("\r\n");
        let mut text = if crlf { raw.replace("\r\n", "\n") } else { raw };
        let lang = Lang::from_path(path);
        let own = matches!(lang, Lang::Rust | Lang::Toml)
            && own_code.is_some_and(|dir| editor_runtime::project::absolute(path).starts_with(dir));
        let editable = (lang.is_editable() || own) && text.len() <= MAX_EDIT_BYTES;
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
    /// The file list's width, set by dragging the divider (None: 30% of the
    /// tab; a double-click on the divider goes back to it).
    side_width: Option<f32>,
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
    /// Files this tab saved, handed on after it drew (a saved project.ron is
    /// adopted at once).
    saved: Vec<std::path::PathBuf>,
    /// Rhai completion: what can be completed (built on first use) and the popup.
    completion_source: Option<super::completion::Source>,
    completion: super::completion::CompletionState,
    /// Breakpoints and the debugger's line for the open script (set each frame).
    debug_view: Option<DebugView>,
    /// The open shader's or script's error.
    compile_error: Option<crate::code_errors::CodeError>,
    /// The open script's lint warnings: (path, rev they were made for, warnings).
    lints: Option<(PathBuf, u64, Vec<editor_runtime::script_lint::Lint>)>,
    /// The open project's folder: its Rust and TOML files (a game's own code)
    /// are editable, other indexed sources (Bevy, other repos) read-only.
    own_code: Option<PathBuf>,
    /// Where Go to Definition came from (Alt+Left / ◀ goes back).
    nav_back: Vec<(PathBuf, usize)>,
    /// The name the view reports this frame (Ctrl+hover / Ctrl+click / F12).
    nav: NavIo,
    /// Definitions of the last looked-up name: (name, file it was in, symbol ids).
    def_cache: Option<(String, Option<usize>, Vec<u32>)>,
    /// Several definitions to pick from (the request, symbol ids).
    def_choices: Option<(GotoReq, Vec<u32>)>,
    /// The right-click menu on a name.
    name_menu: Option<GotoReq>,
    /// Find References for this name (started below, where the index `Arc` is at hand).
    refs_request: Option<String>,
    /// The Find References list in the side panel.
    refs: Option<RefsPanel>,
    /// A gutter click / F9 on this 1-based line, and lines inserted / deleted
    /// this frame (cursor line after the edit, change in line count).
    breakpoint_toggle: Option<u32>,
    line_shift: Option<(u32, i32)>,
    breakpoint_menu: Option<BreakpointMenu>,
    breakpoint_edit: Option<(u32, editor_runtime::script_debug::BreakpointOptions)>,
    /// The debugger session revision last shown.
    debug_revision: u64,
    had_trace: bool,
}


#[derive(Clone, Debug)]
enum Act {
    Save,
    Reload,
    External(usize),
    Goto(usize),
    FindStep(bool),
    /// Go to `line` of `to`; Back returns to `from_line` of the open file.
    Jump { to: PathBuf, line: usize, from_line: usize },
    Back,
}

impl CodeState {
    fn next_rev(&mut self) -> u64 {
        self.rev_counter += 1;
        self.rev_counter
    }

    /// Remember the open project's folder (its Rust files are editable).
    pub fn sync_project(&mut self, world: &World) {
        if self.own_code.is_none() {
            self.own_code =
                world.resource::<crate::state::EditorState>().mode.project_dir().map(|d| editor_runtime::project::absolute(d));
        }
    }

    /// Carry out a request from another panel or the API.
    pub fn navigate(&mut self, nav: CodeNav) {
        match nav {
            CodeNav::Open(path, line) => self.open_at(path, line),
            // Started when the tab draws (it has the index at hand).
            CodeNav::References(name) => self.refs_request = Some(name),
        }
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
            match OpenFile::load(&path, rev, self.own_code.as_deref()) {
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
        match OpenFile::load(&old.path, rev, self.own_code.as_deref()) {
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
        self.saved.push(o.path.clone());
        o.dirty = false;
        o.changed_on_disk = false;
        o.mtime = mtime(&o.path);
        Ok(format!(
            "Saved {} ({})",
            o.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            match o.lang {
                Lang::Rhai | Lang::Wgsl => "hot-reloads in the running scene",
                Lang::Rust => "Ctrl+R recompiles the game code",
                _ => "written to disk",
            }
        ))
    }

    /// Recompile Game Code: save the open Rust / TOML file first if it has edits.
    pub fn save_code_before_recompile(&mut self) -> Result<(), String> {
        if self.open.as_ref().is_some_and(|o| o.dirty && matches!(o.lang, Lang::Rust | Lang::Toml)) {
            self.save()?;
        }
        Ok(())
    }

    /// The file watcher saw `paths` change: check the open file if it is
    /// among them (by name: paths reach the tab in more than one form).
    pub fn files_changed(&mut self, paths: &[std::path::PathBuf]) {
        if self.open.as_ref().is_some_and(|o| paths.iter().any(|p| p.file_name() == o.path.file_name())) {
            self.check_disk();
        }
    }

    /// Reload the open file if it changed on disk (or flag it when it has
    /// edits): the file watcher, Stop and `editor.refresh` ask for it.
    pub fn check_disk(&mut self) {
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
            Act::Jump { to, line, from_line } => {
                if let Some(o) = &self.open {
                    let here = (o.path.clone(), from_line);
                    if self.nav_back.last() != Some(&here) {
                        self.nav_back.push(here);
                    }
                    if self.nav_back.len() > 50 {
                        self.nav_back.remove(0);
                    }
                }
                self.open_at(to, line);
            }
            Act::Back => {
                if let Some((path, line)) = self.nav_back.pop() {
                    self.open_at(path, line);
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


pub fn code_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let indexer = world.get_resource::<SourceIndexer>().cloned();
    let index = indexer.as_ref().and_then(|i| i.index());
    let st = &mut s.code;
    st.sync_project(world);
    let mut status: Option<String> = None;
    let mut debug_action = None;
    // Breakpoints and the debugger's line for the open script.
    st.compile_error = st.open.as_ref().and_then(|o| {
        let errors = world.get_resource::<crate::code_errors::CodeErrors>().filter(|e| !e.by_file.is_empty())?;
        let key = match o.lang {
            Lang::Wgsl | Lang::Rhai => crate::script_debugger::script_rel(world, &o.path)?,
            Lang::Rust => crate::code_errors::rust_key(&o.path),
            _ => return None,
        };
        errors.by_file.get(&key).cloned()
    });
    // Lint the open script again after each edit.
    match st.open.as_ref().filter(|o| o.lang == Lang::Rhai) {
        Some(o) if st.lints.as_ref().is_none_or(|(p, rev, _)| *p != o.path || *rev != o.rev) => {
            st.lints = Some((o.path.clone(), o.rev, editor_runtime::script_lint::lint(&o.text)));
        }
        Some(_) => {}
        None => st.lints = None,
    }
    st.debug_view = st.open.as_ref().filter(|o| o.lang == Lang::Rhai).and_then(|o| crate::script_debugger::script_rel(world, &o.path)).map(|rel| {
        use editor_runtime::script_debug::{ScriptBreakpoints, ScriptDebugSession};
        let b = world.get_resource::<ScriptBreakpoints>();
        let breakpoints = b.and_then(|b| b.lines.get(&rel).cloned()).unwrap_or_default();
        let options = b
            .map(|b| b.options.range((rel.clone(), 0)..=(rel.clone(), u32::MAX)).map(|((_, l), o)| (*l, o.clone())).collect())
            .unwrap_or_default();
        let exec_line = world
            .get_resource::<ScriptDebugSession>()
            .and_then(|s| s.trace.as_ref().filter(|t| t.script == rel).and(s.step_now()).map(|s| s.line));
        DebugView { rel, breakpoints, options, exec_line }
    });

    // Shortcuts while the pointer is over this tab or one of its text fields has focus.
    let ids = [SEARCH_ID, FIND_ID, EDITOR_ID].map(egui::Id::new);
    let focused = ui.memory(|m| m.focused());
    let ours_focused = focused.is_some_and(|f| ids.contains(&f));
    if ours_focused || ui.rect_contains_pointer(ui.max_rect()) {
        // (Exactly Ctrl+F: Ctrl+Shift+F / Ctrl+Alt+F are Align With View / Move To View.)
        let plain_ctrl = ui.input(|i| !i.modifiers.shift && !i.modifiers.alt);
        if st.open.is_some() && plain_ctrl && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
            st.find_open = true;
            st.find_focus = true;
        }
        if !st.nav_back.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft)) {
            st.act(Act::Back);
        }
        if st.open.as_ref().is_some_and(|o| o.editable && o.dirty)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::S))
        {
            status = st.act(Act::Save);
        }
    }

    // The width is ours, not the panel's: an egui resizable panel grows to
    // its maximum with full-width content, so the divider is our own handle.
    let full = ui.available_width();
    let side = st.side_width.unwrap_or((full * 0.3).clamp(180.0, 380.0)).clamp(140.0, (full - 240.0).max(140.0));
    let panel = egui::Panel::left("code_tab_side")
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
    let divider = panel.response.rect;
    egui::CentralPanel::no_frame().show_inside(ui, |ui| {
        if st.completion_source.is_none() && st.open.as_ref().is_some_and(|o| o.editable && o.lang == Lang::Rhai) {
            st.completion_source = Some(super::completion::Source::build(world));
        }
        if let Some(msg) = viewer(ui, st, index.as_deref()) {
            status = Some(msg);
        }
        if let (Some(name), Some(index)) = (st.refs_request.take(), index.clone()) {
            st.find_references(index, name);
        }
    });
    // The divider between the file list and the code: drag to resize,
    // double-click for the default width. After the code view, so it is on top.
    let grip = egui::Rect::from_x_y_ranges(divider.right() - 3.0..=divider.right() + 3.0, divider.y_range());
    let grip = ui.interact(grip, ui.id().with("code_tab_divider"), egui::Sense::click_and_drag());
    if grip.hovered() || grip.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        let x = divider.right();
        ui.painter().vline(x, divider.y_range(), ui.visuals().widgets.hovered.fg_stroke);
    }
    if grip.dragged() {
        st.side_width = Some(side + grip.drag_delta().x);
    }
    if grip.double_clicked() {
        st.side_width = None;
    }
    if let (Some((cursor, delta)), Some(view)) = (st.line_shift.take(), st.debug_view.as_ref())
        && let Some(mut b) = world.get_resource_mut::<editor_runtime::script_debug::ScriptBreakpoints>()
    {
        b.shift(&view.rel, cursor, delta);
    }
    if let (Some((line, opts)), Some(view)) = (st.breakpoint_edit.take(), st.debug_view.as_ref()) {
        let what = if opts.log.is_some() {
            "Logpoint"
        } else if opts.condition.is_some() {
            "Conditional breakpoint"
        } else {
            "Breakpoint"
        };
        world.get_resource_or_insert_with(editor_runtime::script_debug::ScriptBreakpoints::default).set_options(&view.rel, line, opts);
        status = Some(format!("{what} at {}:{line}", view.rel));
    }
    if let (Some(line), Some(view)) = (st.breakpoint_toggle.take(), st.debug_view.as_ref()) {
        let on = crate::script_debugger::toggle_breakpoint(world, &view.rel, line);
        status = Some(format!("Breakpoint {} at {}:{line}", if on { "set" } else { "cleared" }, view.rel));
    }
    if let Some(a) = debug_action {
        status = Some(crate::script_debugger::act(world, a).unwrap_or_else(|e| e));
    }
    for path in std::mem::take(&mut st.saved) {
        if path.file_name().is_some_and(|n| n == editor_runtime::project::PROJECT_FILE) {
            crate::project_settings::reload_from_disk(world);
        }
    }
    if let Some(msg) = status {
        crate::state::set_status(world, msg);
    }
}


// ---------------------------------------------------------------------------
// Jump-to-source links for other panels
// ---------------------------------------------------------------------------

