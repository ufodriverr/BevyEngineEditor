//! The script debugger in the Code tab: breakpoint gutter state, following the
//! debugger's current step, and the variables / call stack panel.

use super::*;

/// What the gutter of an open script shows.
pub(super) struct DebugView {
    pub(super) rel: String,
    pub(super) breakpoints: std::collections::BTreeSet<u32>,
    /// Conditions / log messages by line.
    pub(super) options: BTreeMap<u32, editor_runtime::script_debug::BreakpointOptions>,
    /// The line the debugger is on (1-based), when this script is the one stopped.
    pub(super) exec_line: Option<u32>,
}

/// The gutter's right-click menu: a breakpoint's condition and log message being edited.
#[derive(Clone, Debug, Default)]
pub(super) struct BreakpointMenu {
    pub(super) line: u32,
    pub(super) exists: bool,
    pub(super) condition: String,
    pub(super) log: String,
}

/// What the editable view reads and reports about breakpoints.
pub(super) struct DebugIo<'a> {
    pub(super) view: &'a DebugView,
    /// A click on a line number: toggle that line.
    pub(super) toggle: &'a mut Option<u32>,
    /// Lines inserted / deleted: (cursor line, delta).
    pub(super) shift: &'a mut Option<(u32, i32)>,
    pub(super) menu: &'a mut Option<BreakpointMenu>,
    /// Set a breakpoint with options (from the menu).
    pub(super) edit: &'a mut Option<(u32, editor_runtime::script_debug::BreakpointOptions)>,
}

pub(super) const BREAKPOINT: egui::Color32 = egui::Color32::from_rgb(220, 64, 64);
pub(super) const EXEC_LINE: egui::Color32 = egui::Color32::from_rgba_premultiplied(90, 70, 10, 120);
pub(super) const EXEC_ARROW: egui::Color32 = egui::Color32::from_rgb(255, 200, 60);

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
pub(super) fn debug_panel(ui: &mut egui::Ui, session: &editor_runtime::script_debug::ScriptDebugSession) -> Option<crate::script_debugger::DebugAction> {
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
