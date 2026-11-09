//! The Ctrl+K search popup: type, ↑/↓ to pick, Enter to go (see
//! [`crate::quick_search`] for what is searched and how it ranks).

use std::path::PathBuf;

use bevy::prelude::*;
use bevy_egui::egui;

use super::{EditorTab, EditorUiState};
use crate::quick_search::{self, Hit, Kind, Target};
use crate::state::Selection;

#[derive(Default)]
pub struct QuickSearchState {
    pub open: bool,
    query: String,
    shown_for: Option<String>,
    hits: Vec<Hit>,
    /// The commands offered with `hits` (`Target::Command` indexes into it).
    commands: Vec<super::commands::Cmd>,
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
        let offered = super::commands::palette(ctx, world);
        let commands: Vec<(&str, &str)> = offered.iter().map(|(_, t, k)| (t.as_str(), k.as_str())).collect();
        s.search.hits = quick_search::search(world, index.as_deref(), &s.search.query, &commands, None, 60);
        s.search.commands = offered.iter().map(|(c, _, _)| *c).collect();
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
            if let Some(&cmd) = s.search.commands.get(i) {
                super::commands::run(world, s, cmd);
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
    } else if editor_shaders::graph::is_graph_file(&name) {
        s.queue(move |w| super::shader_graph_window::open(w, &rel));
    } else if super::assets::is_script(&name) || editor_shaders::is_shader_file(&name) {
        s.queue(move |w| super::code::request_open(w, path, 1));
    } else {
        world.resource_mut::<Selection>().clear();
        world.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel.clone());
        s.assets.show_folder(PathBuf::from(rel.rsplit_once('/').map_or("", |(dir, _)| dir)));
        s.open_tab(EditorTab::Assets);
        s.open_tab(EditorTab::Inspector);
    }
}
