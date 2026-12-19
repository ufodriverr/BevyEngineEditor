//! Every editor command in one table ([`COMMANDS`]): the menus, the toolbar,
//! the keyboard shortcuts, the Ctrl+K command list and the Help window all
//! read it, so a command is named, bound and implemented once.

use bevy::prelude::*;
use bevy_egui::egui::{self, Key, KeyboardShortcut, Modifiers};
use editor_runtime::SimulationState;

use super::{Dialog, EditorTab, EditorUiState};
use crate::history::History;
use crate::playmode;
use crate::state::{EditorState, GizmoTool, Selection, ViewMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    NewScene,
    OpenScene,
    Save,
    SaveAs,
    SetStartupScene,
    /// File > New Project… / Open Project…: the Project Hub (`project_hub.rs`)
    /// replaces this editor, on its New Project form or its project list.
    NewProject,
    OpenProject,
    BuildGame,
    ProjectSettings,
    /// Edit > Preferences…: the user's own settings (External Script Editor, Auto Recompile).
    Preferences,
    RecompileGame,
    /// File > Recompile Game Code From Scratch: under a new identity (hot reload).
    RecompileGameClean,
    /// Assets > Open Rust Project (Unity's Open C# Project).
    OpenRustProject,
    OpenProjectFolder,
    ClearPlayerPrefs,
    Exit,
    Undo,
    Redo,
    Duplicate,
    Delete,
    Frame,
    AlignWithView,
    MoveToView,
    MoveToGround,
    SelectAll,
    ClearSelection,
    Rename,
    Search,
    PlayStop,
    Pause,
    Step,
    ToolSelect,
    ToolMove,
    ToolRotate,
    ToolScale,
    ToggleSpace,
    TogglePivot,
    SceneView,
    GameView,
    ResetLayout,
    ToggleEditor,
    Panel(EditorTab),
    DebugContinue,
    DebugOver,
    DebugInto,
    DebugOut,
}

/// When a command's keys act.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum When {
    /// Also while typing in a text field (Ctrl+K, the debugger's F-keys).
    Always,
    /// Not while a text field has the keyboard.
    Editing,
    /// Single keys: also not while flying the camera or while the game runs in
    /// the Game view (there they belong to the game).
    Plain,
}

pub struct Command {
    pub cmd: Cmd,
    pub title: &'static str,
    /// The first one is shown in menus and tooltips.
    pub keys: &'static [KeyboardShortcut],
    pub when: When,
    /// Listed in the Ctrl+K search.
    pub palette: bool,
}

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::CTRL;
const SHIFT: Modifiers = Modifiers::SHIFT;
const CTRL_SHIFT: Modifiers = Modifiers::CTRL.plus(Modifiers::SHIFT);
const CTRL_ALT: Modifiers = Modifiers::CTRL.plus(Modifiers::ALT);

const fn k(m: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(m, key)
}

const fn c(cmd: Cmd, title: &'static str, keys: &'static [KeyboardShortcut], when: When) -> Command {
    Command { cmd, title, keys, when, palette: true }
}

const fn hidden(cmd: Cmd, title: &'static str, keys: &'static [KeyboardShortcut], when: When) -> Command {
    Command { cmd, title, keys, when, palette: false }
}

use When::{Always, Editing, Plain};

pub const COMMANDS: &[Command] = &[
    c(Cmd::NewScene, "New Scene", &[k(CTRL, Key::N)], Editing),
    c(Cmd::OpenScene, "Open Scene…", &[k(CTRL, Key::O)], Editing),
    c(Cmd::Save, "Save Scene", &[k(CTRL, Key::S)], Editing),
    c(Cmd::SaveAs, "Save Scene As…", &[k(CTRL_SHIFT, Key::S)], Editing),
    c(Cmd::SetStartupScene, "Set as Startup Scene", &[], Editing),
    c(Cmd::NewProject, "New Project…", &[], Editing),
    c(Cmd::OpenProject, "Open Project…", &[], Editing),
    // Also while typing in the Code tab (it saves the open Rust file first).
    c(Cmd::RecompileGame, "Recompile Game Code", &[k(CTRL, Key::R)], Always),
    // Under a new identity: every type of the game is made anew (hot reload).
    c(Cmd::RecompileGameClean, "Recompile Game Code From Scratch", &[], Always),
    c(Cmd::BuildGame, "Build Settings…", &[k(CTRL_SHIFT, Key::B)], Editing),
    c(Cmd::ProjectSettings, "Project Settings…", &[], Editing),
    c(Cmd::Preferences, "Preferences…", &[], Editing),
    c(Cmd::OpenRustProject, "Open Rust Project", &[], Editing),
    c(Cmd::ClearPlayerPrefs, "Clear All PlayerPrefs", &[], Editing),
    c(Cmd::OpenProjectFolder, "Open Project Folder", &[], Editing),
    c(Cmd::Exit, "Exit", &[], Editing),
    c(Cmd::Undo, "Undo", &[k(CTRL, Key::Z)], Editing),
    c(Cmd::Redo, "Redo", &[k(CTRL, Key::Y), k(CTRL_SHIFT, Key::Z)], Editing),
    c(Cmd::Duplicate, "Duplicate", &[k(CTRL, Key::D)], Editing),
    c(Cmd::Delete, "Delete", &[k(NONE, Key::Delete)], Plain),
    c(Cmd::Frame, "Frame Selected", &[k(NONE, Key::F)], Plain),
    // Unity's GameObject > Align With View / Move To View.
    c(Cmd::AlignWithView, "Align With View", &[k(CTRL_SHIFT, Key::F)], Editing),
    c(Cmd::MoveToView, "Move To View", &[k(CTRL_ALT, Key::F)], Editing),
    // The End key of Unreal / Unity's Scene view snapping: drop onto the surface below.
    c(Cmd::MoveToGround, "Move To Ground", &[k(NONE, Key::End)], Plain),
    c(Cmd::SelectAll, "Select All", &[k(CTRL, Key::A)], Editing),
    hidden(Cmd::ClearSelection, "Clear selection", &[k(NONE, Key::Escape)], Plain),
    c(Cmd::Rename, "Rename", &[k(NONE, Key::F2)], Plain),
    c(Cmd::Search, "Search…", &[k(CTRL, Key::K)], Always),
    c(Cmd::PlayStop, "Play / Stop", &[k(CTRL, Key::P)], Editing),
    c(Cmd::Pause, "Pause", &[k(CTRL_SHIFT, Key::P)], Editing),
    c(Cmd::Step, "Step one frame", &[], Editing),
    c(Cmd::ToolSelect, "Select tool", &[k(NONE, Key::Q)], Plain),
    c(Cmd::ToolMove, "Move tool", &[k(NONE, Key::W)], Plain),
    c(Cmd::ToolRotate, "Rotate tool", &[k(NONE, Key::E)], Plain),
    c(Cmd::ToolScale, "Scale tool", &[k(NONE, Key::R)], Plain),
    c(Cmd::ToggleSpace, "Local / global gizmo", &[k(NONE, Key::X)], Plain),
    c(Cmd::TogglePivot, "Pivot / center gizmo", &[k(NONE, Key::Z)], Plain),
    c(Cmd::SceneView, "Scene view", &[], Editing),
    c(Cmd::GameView, "Game view", &[], Editing),
    c(Cmd::ResetLayout, "Reset Layout", &[], Editing),
    c(Cmd::ToggleEditor, "Hide / Show Editor", &[k(CTRL_SHIFT, Key::E)], Always),
    c(Cmd::Panel(EditorTab::Scene), "Show Scene", &[], Editing),
    c(Cmd::Panel(EditorTab::Hierarchy), "Show Hierarchy", &[], Editing),
    c(Cmd::Panel(EditorTab::Inspector), "Show Inspector", &[], Editing),
    c(Cmd::Panel(EditorTab::Assets), "Show Assets", &[], Editing),
    c(Cmd::Panel(EditorTab::Console), "Show Console", &[], Editing),
    c(Cmd::Panel(EditorTab::Systems), "Show Systems", &[], Editing),
    c(Cmd::Panel(EditorTab::Profiler), "Show Profiler", &[], Editing),
    c(Cmd::Panel(EditorTab::PhysicsDebugger), "Show Physics Debugger", &[], Editing),
    c(Cmd::Panel(EditorTab::InputDebugger), "Show Input Debugger", &[], Editing),
    c(Cmd::Panel(EditorTab::Code), "Show Code", &[], Editing),
    c(Cmd::Panel(EditorTab::CodeMap), "Show Code Map", &[], Editing),
    c(Cmd::Panel(EditorTab::Animator), "Show Animator", &[], Editing),
    // Unity: Window > Animation > Animation is Ctrl+6.
    c(Cmd::Panel(EditorTab::Animation), "Show Animation", &[k(CTRL, Key::Num6)], Editing),
    c(Cmd::Panel(EditorTab::ScatterBrush), "Show Scatter Brush", &[], Editing),
    c(Cmd::Panel(EditorTab::ShaderGraph), "Show Shader Graph", &[], Editing),
    c(Cmd::Panel(EditorTab::AudioMixer), "Show Audio Mixer", &[], Editing),
    c(Cmd::Panel(EditorTab::Lighting), "Show Lighting", &[], Editing),
    c(Cmd::DebugContinue, "Debugger: Continue", &[k(NONE, Key::F5)], Always),
    c(Cmd::DebugOver, "Debugger: Step Over", &[k(NONE, Key::F10)], Always),
    c(Cmd::DebugInto, "Debugger: Step Into", &[k(NONE, Key::F11)], Always),
    c(Cmd::DebugOut, "Debugger: Step Out", &[k(SHIFT, Key::F11)], Always),
];

pub fn get(cmd: Cmd) -> &'static Command {
    COMMANDS.iter().find(|c| c.cmd == cmd).expect("every Cmd is in COMMANDS")
}

/// "Ctrl+Shift+S" for the command's first key.
pub fn key_text(ctx: &egui::Context, cmd: Cmd) -> Option<String> {
    get(cmd).keys.first().map(|k| ctx.format_shortcut(k))
}

fn standalone(world: &World) -> bool {
    world.resource::<EditorState>().mode.is_standalone()
}

fn debugging(cmd: Cmd) -> bool {
    matches!(cmd, Cmd::DebugContinue | Cmd::DebugOver | Cmd::DebugInto | Cmd::DebugOut)
}

/// Whether the command exists right now (scene and play commands need a
/// project of our own, debugger commands a breakpoint stop).
pub fn available(world: &World, cmd: Cmd) -> bool {
    match cmd {
        Cmd::NewScene
        | Cmd::OpenScene
        | Cmd::Save
        | Cmd::SaveAs
        | Cmd::SetStartupScene
        | Cmd::NewProject
        | Cmd::OpenProject
        | Cmd::BuildGame
        | Cmd::ProjectSettings
        | Cmd::OpenProjectFolder

        | Cmd::OpenRustProject
        | Cmd::PlayStop => standalone(world),
        // Also the stock editor on a project with code (it builds the project's own editor).
        Cmd::RecompileGame => standalone(world) && crate::game_build::target(world).is_some(),
        Cmd::RecompileGameClean => standalone(world) && world.contains_resource::<crate::hot_reload::GameCode>(),
        c if debugging(c) => crate::script_debugger::is_debugging(world),
        _ => true,
    }
}

/// Whether it would do something now (menus grey it out otherwise).
pub fn enabled(world: &World, cmd: Cmd) -> bool {
    if !available(world, cmd) {
        return false;
    }
    let editing = !standalone(world) || playmode::sim_state(world) == SimulationState::Editing;
    let selection = !world.resource::<Selection>().entities.is_empty();
    match cmd {
        Cmd::Undo => editing && world.resource::<History>().can_undo(),
        Cmd::Redo => editing && world.resource::<History>().can_redo(),
        Cmd::Duplicate | Cmd::Delete | Cmd::Frame | Cmd::AlignWithView | Cmd::MoveToView | Cmd::MoveToGround => selection,
        Cmd::Rename => selection || world.resource::<super::inspector::InspectedAsset>().0.is_some(),
        Cmd::Pause => !standalone(world) || playmode::sim_state(world) != SimulationState::Editing,
        // Switching projects ends this editor: not in the middle of Play.
        Cmd::NewProject | Cmd::OpenProject => editing,
        // Only a project with Rust code (a Cargo.toml) has a Rust project to open.
        Cmd::OpenRustProject => {
            world.resource::<EditorState>().mode.project_dir().is_some_and(|d| editor_runtime::project_code::has_code(d))
        }
        Cmd::Step => {
            if standalone(world) {
                playmode::sim_state(world) == SimulationState::Paused
            } else {
                !playmode::is_running(world)
            }
        }
        _ => true,
    }
}

/// The title, with what Undo / Redo would undo.
pub fn label(world: &World, cmd: Cmd) -> String {
    let h = world.resource::<History>();
    match cmd {
        Cmd::Undo => h.undo_label().map(|l| format!("Undo {l}")).unwrap_or_else(|| "Undo".into()),
        Cmd::Redo => h.redo_label().map(|l| format!("Redo {l}")).unwrap_or_else(|| "Redo".into()),
        _ => get(cmd).title.to_string(),
    }
}

pub fn run(world: &mut World, s: &mut EditorUiState, cmd: Cmd) {
    use crate::script_debugger::{DebugAction, act};
    use editor_runtime::script_debug::StepAction;
    let debug = |s: &mut EditorUiState, a: DebugAction| {
        s.queue(move |w| {
            let msg = act(w, a).unwrap_or_else(|e| e);
            crate::state::set_status(w, msg);
        })
    };
    let tool = |world: &mut World, t: GizmoTool| world.resource_mut::<EditorState>().tool = t;
    match cmd {
        Cmd::NewScene => s.queue(super::request_new_scene),
        Cmd::OpenScene => s.dialog = Dialog::OpenScene,
        Cmd::Save => s.queue(super::save_scene_or_ask),
        Cmd::SaveAs => s.dialog = Dialog::SaveSceneAs { name: super::suggested_scene_name(world) },
        Cmd::SetStartupScene => s.queue(crate::project_ops::set_startup_scene),
        Cmd::NewProject => s.queue(|w| super::request_switch_project(w, crate::project_hub::HubPage::NewProject)),
        Cmd::OpenProject => s.queue(|w| super::request_switch_project(w, crate::project_hub::HubPage::Projects)),
        Cmd::BuildGame => s.dialog = Dialog::Build { status: String::new() },
        Cmd::ProjectSettings => super::project_settings_tab::open(s, world, None),
        Cmd::Preferences => s.dialog = Dialog::Preferences,
        Cmd::OpenRustProject => {
            let status = crate::external_editor::open_project(world);
            crate::state::set_status(world, status);
        }
        Cmd::RecompileGame | Cmd::RecompileGameClean => {
            if let Err(e) = s.code.save_code_before_recompile() {
                crate::state::set_status(world, format!("Recompile: {e}"));
                return;
            }
            let clean = cmd == Cmd::RecompileGameClean;
            s.queue(move |w| {
                if let Err(e) = crate::game_build::recompile(w, clean) {
                    crate::state::set_status(w, format!("Recompile: {e}"));
                }
            });
        }
        Cmd::ClearPlayerPrefs => {
            let status = match world.get_resource_mut::<editor_runtime::player_prefs::PlayerPrefs>() {
                Some(mut prefs) => {
                    prefs.delete_all();
                    match prefs.save() {
                        Ok(()) => "Cleared the player prefs (and saved controls)".to_string(),
                        Err(e) => format!("Could not clear the player prefs: {e}"),
                    }
                }
                None => "No player prefs in this editor".to_string(),
            };
            crate::state::set_status(world, status);
        }
        Cmd::OpenProjectFolder => {
            if let Some(dir) = world.resource::<EditorState>().mode.project_dir().cloned() {
                crate::project_ops::open_in_file_manager(&dir);
            }
        }
        Cmd::Exit => s.queue(super::request_exit),
        Cmd::Undo => s.queue(|w| super::run_and_report(w, crate::history::undo)),
        Cmd::Redo => s.queue(|w| super::run_and_report(w, crate::history::redo)),
        // Like Unity, in the panel last clicked: the Assets panel's selected
        // model part (Ctrl+D) or files (Delete), else the selected objects.
        Cmd::Duplicate => {
            if !(s.key_focus == EditorTab::Assets && super::assets::duplicate_selected(world, s)) {
                s.queue(super::duplicate_selection);
            }
        }
        Cmd::Delete => {
            if !(s.key_focus == EditorTab::Assets && super::assets::delete_selected(world, s)) {
                s.queue(super::delete_selection);
            }
        }
        Cmd::Frame => s.queue(super::frame_selection),
        Cmd::AlignWithView => s.queue(|w| align_selection(w, crate::ops::ViewAlign::AlignWithView)),
        Cmd::MoveToView => s.queue(|w| align_selection(w, crate::ops::ViewAlign::MoveToView)),
        Cmd::MoveToGround => s.queue(crate::scene_queries::move_selection_to_ground),
        Cmd::SelectAll => s.queue(super::select_all),
        Cmd::ClearSelection => world.resource_mut::<Selection>().clear(),
        // Like Unity, in the panel last clicked: the Assets panel's selected
        // file or folder, else the selected object (inline in the Hierarchy).
        Cmd::Rename => {
            if s.key_focus == EditorTab::Assets {
                super::assets::start_rename_selected(world, s);
            } else if let Some(e) = world.resource::<Selection>().primary() {
                s.hierarchy.start_rename(world, e);
                s.open_tab(EditorTab::Hierarchy);
            }
        }
        Cmd::Search => s.search.toggle(),
        Cmd::PlayStop => s.queue(|w| {
            let r = if playmode::sim_state(w) == SimulationState::Editing { playmode::play(w) } else { playmode::stop(w) };
            if let Err(e) = r {
                crate::state::set_status(w, e);
            }
        }),
        Cmd::Pause => s.queue(|w| {
            let _ = playmode::pause(w);
        }),
        Cmd::Step => s.queue(|w| {
            let _ = playmode::step(w);
        }),
        Cmd::ToolSelect => tool(world, GizmoTool::Select),
        Cmd::ToolMove => tool(world, GizmoTool::Translate),
        Cmd::ToolRotate => tool(world, GizmoTool::Rotate),
        Cmd::ToolScale => tool(world, GizmoTool::Scale),
        Cmd::ToggleSpace => {
            let mut st = world.resource_mut::<EditorState>();
            st.local_space = !st.local_space;
        }
        Cmd::TogglePivot => {
            let mut st = world.resource_mut::<EditorState>();
            st.pivot_center = !st.pivot_center;
        }
        Cmd::SceneView => super::set_view(world, ViewMode::Scene),
        Cmd::GameView => super::set_view(world, ViewMode::Game),
        Cmd::ResetLayout => {
            s.dock = super::default_layout(standalone(world));
            s.maximized = None;
        }
        Cmd::ToggleEditor => s.queue(|w| {
            let mut st = w.resource_mut::<EditorState>();
            st.hidden = !st.hidden;
        }),
        Cmd::Panel(tab) => s.open_tab(tab),
        Cmd::DebugContinue => debug(s, DebugAction::Continue),
        Cmd::DebugOver => debug(s, DebugAction::Step(StepAction::Over)),
        Cmd::DebugInto => debug(s, DebugAction::Step(StepAction::Into)),
        Cmd::DebugOut => debug(s, DebugAction::Step(StepAction::Out)),
    }
}

/// Align With View / Move To View on the selected objects (one undo step).
fn align_selection(world: &mut World, how: crate::ops::ViewAlign) {
    let sel = world.resource::<Selection>().entities.clone();
    let n = crate::ops::align_to_view(world, &sel, how);
    if n == 0 {
        crate::state::set_status(world, "Select objects to place at the Scene view first");
        return;
    }
    let label = get(match how {
        crate::ops::ViewAlign::AlignWithView => Cmd::AlignWithView,
        crate::ops::ViewAlign::MoveToView => Cmd::MoveToView,
    })
    .title;
    crate::history::commit(world, label);
    crate::state::set_status(world, format!("{label}: {n} object(s)"));
}

/// A menu entry for `cmd` (label, shortcut, greyed out when it can't run).
pub fn menu_item(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, cmd: Cmd) {
    if !available(world, cmd) {
        return;
    }
    let mut button = egui::Button::new(label(world, cmd));
    if let Some(t) = key_text(ui.ctx(), cmd) {
        button = button.shortcut_text(t);
    }
    if ui.add_enabled(enabled(world, cmd), button).clicked() {
        run(world, s, cmd);
    }
}

/// Tooltip text: "Save Scene (Ctrl+S)".
pub fn tip(ctx: &egui::Context, cmd: Cmd) -> String {
    match key_text(ctx, cmd) {
        Some(k) => format!("{} ({k})", get(cmd).title),
        None => get(cmd).title.to_string(),
    }
}

fn modifier_count(m: Modifiers) -> u8 {
    m.ctrl as u8 + m.shift as u8 + m.alt as u8 + m.command as u8 + m.mac_cmd as u8
}

/// Run the commands whose keys were pressed this frame.
pub fn handle_keys(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    let pressed = |k: &KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(k));
    // Works while the editor is hidden (it brings it back).
    if get(Cmd::ToggleEditor).keys.iter().any(pressed) {
        run(world, s, Cmd::ToggleEditor);
    }
    if world.resource::<EditorState>().hidden {
        return;
    }
    let typing = ctx.egui_wants_keyboard_input();
    let flying = world.query::<&crate::camera::EditorCamera>().iter(world).any(|c| c.drag.is_some());
    let game_has_keys = world.resource::<EditorState>().game_focus;
    // egui matches Ctrl+S while Shift is held too: try the keys with more modifiers first.
    let mut keys: Vec<(When, std::cmp::Reverse<u8>, KeyboardShortcut, Cmd)> = COMMANDS
        .iter()
        .filter(|c| c.cmd != Cmd::ToggleEditor)
        .flat_map(|c| c.keys.iter().map(move |k| (c.when, std::cmp::Reverse(modifier_count(k.modifiers)), *k, c.cmd)))
        .collect();
    keys.sort_by_key(|(w, m, _, _)| (*w, *m));
    for (when, _, key, cmd) in keys {
        let blocked = match when {
            When::Always => false,
            When::Editing => typing,
            When::Plain => typing || flying || game_has_keys,
        };
        if !blocked && available(world, cmd) && pressed(&key) {
            run(world, s, cmd);
        }
    }
}

/// Help window lines for every command with keys.
pub fn help_lines(ctx: &egui::Context) -> Vec<(String, &'static str)> {
    COMMANDS
        .iter()
        .filter(|c| !c.keys.is_empty())
        .map(|c| (c.keys.iter().map(|k| ctx.format_shortcut(k)).collect::<Vec<_>>().join(" / "), c.title))
        .collect()
}

/// The commands the Ctrl+K search can offer now: (command, title, keys).
pub fn palette(ctx: &egui::Context, world: &World) -> Vec<(Cmd, String, String)> {
    COMMANDS
        .iter()
        .filter(|c| c.palette && available(world, c.cmd) && enabled(world, c.cmd))
        .map(|c| (c.cmd, label(world, c.cmd), key_text(ctx, c.cmd).unwrap_or_default()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_belongs_to_one_command() {
        let mut seen: Vec<(When, KeyboardShortcut)> = Vec::new();
        for c in COMMANDS {
            for k in c.keys {
                assert!(!seen.iter().any(|(_, s)| s == k), "{:?} is bound twice", k);
                seen.push((c.when, *k));
            }
        }
    }

    #[test]
    fn every_command_is_in_the_table_once() {
        for (i, a) in COMMANDS.iter().enumerate() {
            assert!(COMMANDS[i + 1..].iter().all(|b| b.cmd != a.cmd), "{:?} is listed twice", a.cmd);
        }
    }
}
