//! The Ctrl+K search popup: type, ↑/↓ to pick, Enter to go (see
//! [`crate::quick_search`] for what is searched and how it ranks).

use std::path::PathBuf;

use bevy::prelude::*;
use bevy_egui::egui;

use super::{Dialog, EditorTab, EditorUiState};
use crate::quick_search::{self, Hit, Kind, Target};
use crate::state::{EditorState, Selection, ViewMode};

#[derive(Default)]
pub struct QuickSearchState {
    pub open: bool,
    query: String,
    shown_for: Option<String>,
    hits: Vec<Hit>,
    selected: usize,
    focus: bool,
}

impl QuickSearchState {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.query.clear();
            self.shown_for = None;
            self.selected = 0;
            self.focus = true;
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Cmd {
    PlayStop,
    Pause,
    Step,
    Save,
    SaveAs,
    NewScene,
    OpenScene,
    Undo,
    Redo,
    Duplicate,
    Delete,
    Frame,
    SelectAll,
    Build,
    ResetLayout,
    SceneView,
    GameView,
    Tab(fn() -> EditorTab),
}

const COMMANDS: &[(&str, &str, Cmd)] = &[
    ("Play / Stop", "Ctrl+P", Cmd::PlayStop),
    ("Pause", "Ctrl+Shift+P", Cmd::Pause),
    ("Step one frame", "", Cmd::Step),
    ("Save Scene", "Ctrl+S", Cmd::Save),
    ("Save Scene As…", "Ctrl+Shift+S", Cmd::SaveAs),
    ("New Scene", "Ctrl+N", Cmd::NewScene),
    ("Open Scene…", "Ctrl+O", Cmd::OpenScene),
    ("Undo", "Ctrl+Z", Cmd::Undo),
    ("Redo", "Ctrl+Y", Cmd::Redo),
    ("Duplicate selection", "Ctrl+D", Cmd::Duplicate),
    ("Delete selection", "Delete", Cmd::Delete),
    ("Frame selection", "F", Cmd::Frame),
    ("Select all", "Ctrl+A", Cmd::SelectAll),
    ("Build Game…", "", Cmd::Build),
    ("Reset Layout", "", Cmd::ResetLayout),
    ("Scene view", "", Cmd::SceneView),
    ("Game view", "", Cmd::GameView),
    ("Show Hierarchy", "panel", Cmd::Tab(|| EditorTab::Hierarchy)),
    ("Show Inspector", "panel", Cmd::Tab(|| EditorTab::Inspector)),
    ("Show Assets", "panel", Cmd::Tab(|| EditorTab::Assets)),
    ("Show Console", "panel", Cmd::Tab(|| EditorTab::Console)),
    ("Show Systems", "panel", Cmd::Tab(|| EditorTab::Systems)),
    ("Show Resources", "panel", Cmd::Tab(|| EditorTab::Resources)),
    ("Show Profiler", "panel", Cmd::Tab(|| EditorTab::Profiler)),
    ("Show Code", "panel", Cmd::Tab(|| EditorTab::Code)),
    ("Show Code Map", "panel", Cmd::Tab(|| EditorTab::CodeMap)),
];

fn kind_icon(k: Kind) -> &'static str {
    match k {
        Kind::Command => "⚡",
        Kind::Object => "◼",
        Kind::Asset => "📁",
        Kind::Code => "📜",
    }
}

pub fn show(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    if !s.search.open {
        return;
    }
    // Results follow the query (not rebuilt every frame).
    if s.search.shown_for.as_deref() != Some(s.search.query.as_str()) {
        let index = super::code::index(world);
        let commands: Vec<(&str, &str)> = COMMANDS.iter().map(|(t, d, _)| (*t, *d)).collect();
        s.search.hits = quick_search::search(world, index.as_deref(), &s.search.query, &commands, None, 60);
        s.search.shown_for = Some(s.search.query.clone());
        s.search.selected = 0;
    }
    let (up, down, enter, escape) = ctx.input(|i| {
        (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape))
    });
    let n = s.search.hits.len();
    if down && n > 0 {
        s.search.selected = (s.search.selected + 1) % n;
    }
    if up && n > 0 {
        s.search.selected = (s.search.selected + n - 1) % n;
    }
    let mut chosen: Option<Hit> = None;
    let mut close = escape;
    let width = (ctx.content_rect().width() - 40.0).clamp(320.0, 620.0);
    let area = egui::Window::new("quick_search")
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .min_width(width)
        .max_width(width)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 56.0])
        .show(ctx, |ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut s.search.query)
                    .hint_text("🔍 Search objects, assets, code, commands   (> commands · o: objects · a: assets · c: code)")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut s.search.focus) || !r.has_focus() {
                r.request_focus();
            }
            if s.search.query.trim().is_empty() {
                ui.weak("Type to search. Enter opens the highlighted result, Esc closes.");
                return;
            }
            if s.search.hits.is_empty() {
                ui.weak("Nothing matches.");
                return;
            }
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for (i, hit) in s.search.hits.iter().enumerate() {
                    let selected = i == s.search.selected;
                    let text = egui::RichText::new(format!("{} {}", kind_icon(hit.kind), hit.title));
                    let resp = ui
                        .horizontal(|ui| {
                            let resp = ui.add(egui::Button::selectable(selected, text));
                            ui.weak(&hit.detail);
                            resp
                        })
                        .inner;
                    if selected && (up || down) {
                        resp.scroll_to_me(None);
                    }
                    if resp.clicked() {
                        chosen = Some(hit.clone());
                    }
                }
            });
        });
    if enter && chosen.is_none() {
        chosen = s.search.hits.get(s.search.selected).cloned();
    }
    // A click outside the popup closes it.
    if let Some(a) = area
        && ctx.input(|i| i.pointer.any_pressed())
        && !a.response.contains_pointer()
    {
        close = true;
    }
    if let Some(hit) = chosen {
        go(world, s, hit);
        close = true;
    }
    if close {
        s.search.open = false;
    }
}

fn go(world: &mut World, s: &mut EditorUiState, hit: Hit) {
    match hit.target {
        Target::Object(e) => {
            world.resource_mut::<Selection>().set(e);
            s.queue(super::frame_selection);
        }
        Target::Asset { rel, path } => open_asset(world, s, rel, path),
        Target::Code { path, line } => {
            s.queue(move |w| super::code::request_open(w, path, line as usize));
        }
        Target::Command(i) => {
            if let Some((_, _, cmd)) = COMMANDS.get(i) {
                run(world, s, *cmd);
            }
        }
    }
}

/// Scenes open, scripts and shaders open in the Code tab, anything else is
/// shown in the Inspector and the Assets panel (its folder, highlighted).
fn open_asset(world: &mut World, s: &mut EditorUiState, rel: String, path: PathBuf) {
    let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
    if super::assets::is_scene(&name) && !rel.starts_with("prefabs/") {
        s.queue(move |w| super::request_open_scene(w, path));
    } else if super::assets::is_script(&name) || editor_shaders::is_shader_file(&name) {
        s.queue(move |w| super::code::request_open(w, path, 1));
    } else {
        world.resource_mut::<Selection>().clear();
        world.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel.clone());
        s.assets.current = PathBuf::from(rel.rsplit_once('/').map_or("", |(dir, _)| dir));
        s.open_tab(EditorTab::Assets);
        s.open_tab(EditorTab::Inspector);
    }
}

fn run(world: &mut World, s: &mut EditorUiState, cmd: Cmd) {
    use crate::playmode;
    use editor_runtime::SimulationState;
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    match cmd {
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
        Cmd::Save => s.queue(super::save_scene_or_ask),
        Cmd::SaveAs => s.dialog = Dialog::SaveSceneAs { name: super::suggested_scene_name(world) },
        Cmd::NewScene => s.queue(super::request_new_scene),
        Cmd::OpenScene => s.dialog = Dialog::OpenScene,
        Cmd::Undo => s.queue(|w| super::run_and_report(w, crate::history::undo)),
        Cmd::Redo => s.queue(|w| super::run_and_report(w, crate::history::redo)),
        Cmd::Duplicate => s.queue(super::duplicate_selection),
        Cmd::Delete => s.queue(super::delete_selection),
        Cmd::Frame => s.queue(super::frame_selection),
        Cmd::SelectAll => s.queue(super::select_all),
        Cmd::Build => s.dialog = Dialog::Build { status: String::new() },
        Cmd::ResetLayout => {
            s.dock = super::default_layout(standalone);
            s.maximized = None;
        }
        Cmd::SceneView => world.resource_mut::<EditorState>().view = ViewMode::Scene,
        Cmd::GameView => world.resource_mut::<EditorState>().view = ViewMode::Game,
        Cmd::Tab(tab) => s.open_tab(tab()),
    }
}
