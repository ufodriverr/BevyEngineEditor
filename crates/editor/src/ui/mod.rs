//! The editor UI (egui + egui_dock): menu bar, toolbar, dockable panels, dialogs.

mod assets;
mod commands;
mod completion;
pub mod code;
pub mod code_map;
pub mod source_links;
mod console;
mod highlight;
mod hierarchy;
pub mod inspector;
mod profiler;
mod quick_search;
pub mod widgets;
mod viewport;
pub mod world_panels;

use std::path::PathBuf;

use bevy::prelude::*;
use bevy_egui::egui;
use bevy_egui::{EguiContext, PrimaryEguiContext};
use egui_dock::{DockArea, DockState, NodeIndex, Style, TabViewer};
use editor_runtime::SimulationState;

use crate::history::History;
use crate::ops::{self, SpawnKind};
use crate::playmode;
use crate::state::{EditorState, GizmoTool, Selection, ViewMode};

pub use assets::AssetBrowserState;
pub use console::ConsoleState;
pub use hierarchy::HierarchyState;

/// Deferred work queued by the UI and run after the UI pass with full world access.
pub type UiAction = Box<dyn FnOnce(&mut World) + Send + Sync>;

/// Whether egui is using the pointer / keyboard this frame (read by camera controls).
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct EguiFocus {
    pub pointer_over_ui: bool,
    pub wants_keyboard: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorTab {
    Scene,
    Hierarchy,
    Inspector,
    Assets,
    Console,
    Systems,
    Resources,
    Profiler,
    Code,
    CodeMap,
}

impl EditorTab {
    pub fn title(&self) -> &'static str {
        match self {
            EditorTab::Scene => "🎬 Scene",
            EditorTab::Hierarchy => "☰ Hierarchy",
            EditorTab::Inspector => "🔍 Inspector",
            EditorTab::Assets => "📁 Assets",
            EditorTab::Console => "🖹 Console",
            EditorTab::Systems => "⚙ Systems",
            EditorTab::Resources => "🗄 Resources",
            EditorTab::Profiler => "📈 Profiler",
            EditorTab::Code => "📄 Code",
            EditorTab::CodeMap => "🗺 Code Map",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub enum Dialog {
    #[default]
    None,
    OpenScene,
    SaveSceneAs { name: String },
    ConfirmDiscard { then: PendingAfterConfirm },
    /// The open scene file changed outside the editor while it had unsaved edits.
    SceneChangedOnDisk { path: PathBuf },
    Build { status: String },
    Help,
    About,
}

#[derive(Clone, Debug)]
pub enum PendingAfterConfirm {
    NewScene,
    OpenScene(PathBuf),
    Exit,
}

#[derive(Resource)]
pub struct EditorUiState {
    pub dock: DockState<EditorTab>,
    pub gizmo: transform_gizmo_egui::Gizmo,
    /// Where a drag-to-select rectangle started in the Scene view.
    pub marquee_start: Option<egui::Pos2>,
    pub dialog: Dialog,
    pub hierarchy: HierarchyState,
    pub assets: AssetBrowserState,
    pub console: ConsoleState,
    pub world_panels: world_panels::WorldPanelsState,
    pub inspector: inspector::InspectorState,
    pub profiler_stats: profiler::WorldStats,
    pub profiler_passes: Vec<crate::profiler::RenderPassTiming>,
    pub profiler_passes_time: f64,
    pub code: code::CodeState,
    pub code_map: code_map::CodeMapState,
    pub themed: bool,
    pub pixels_per_point: f32,
    pub actions: Vec<UiAction>,
    /// The layout to restore while the Scene / Game view is maximized.
    pub maximized: Option<DockState<EditorTab>>,
    /// Maximize was switched on by Maximize On Play (undone on Stop).
    maximized_by_play: bool,
    was_playing: bool,
    /// Toggle maximize after the dock pass (tabs see a placeholder dock).
    pub pending_maximize: bool,
    /// Game view Stats text and when it was computed.
    pub game_stats_text: Option<(f64, String)>,
    /// The Ctrl+K search popup.
    pub search: quick_search::QuickSearchState,
}

impl EditorUiState {
    pub fn new(standalone: bool) -> Self {
        Self {
            dock: default_layout(standalone),
            gizmo: transform_gizmo_egui::Gizmo::default(),
            marquee_start: None,
            dialog: Dialog::None,
            hierarchy: HierarchyState::default(),
            assets: AssetBrowserState::default(),
            console: ConsoleState::default(),
            world_panels: Default::default(),
            inspector: Default::default(),
            profiler_stats: Default::default(),
            profiler_passes: Vec::new(),
            profiler_passes_time: -1.0,
            code: Default::default(),
            code_map: Default::default(),
            themed: false,
            pixels_per_point: 1.0,
            actions: Vec::new(),
            maximized: None,
            maximized_by_play: false,
            was_playing: false,
            pending_maximize: false,
            game_stats_text: None,
            search: Default::default(),
        }
    }

    /// Maximize the Scene / Game view (only it in the dock), or restore the layout.
    pub fn toggle_maximize(&mut self) {
        match self.maximized.take() {
            Some(saved) => self.dock = saved,
            None => self.maximized = Some(std::mem::replace(&mut self.dock, DockState::new(vec![EditorTab::Scene]))),
        }
        self.maximized_by_play = false;
    }

    pub fn queue(&mut self, f: impl FnOnce(&mut World) + Send + Sync + 'static) {
        self.actions.push(Box::new(f));
    }

    pub fn open_tab(&mut self, tab: EditorTab) {
        // Opening another panel ends a maximized view.
        if tab != EditorTab::Scene && self.maximized.is_some() {
            self.toggle_maximize();
        }
        match self.dock.find_tab(&tab) {
            Some(path) => {
                let _ = self.dock.set_active_tab(path);
                self.dock.set_focused_node_and_surface(path.node_path());
            }
            None => self.dock.push_to_focused_leaf(tab),
        }
    }
}

pub fn default_layout(standalone: bool) -> DockState<EditorTab> {
    let mut state = DockState::new(vec![EditorTab::Scene]);
    let tree = state.main_surface_mut();
    let [scene, _inspector] = tree.split_right(NodeIndex::root(), 0.77, vec![EditorTab::Inspector]);
    let [scene, _hierarchy] = tree.split_left(
        scene,
        0.24,
        if standalone {
            vec![EditorTab::Hierarchy]
        } else {
            vec![EditorTab::Hierarchy, EditorTab::Systems, EditorTab::Resources]
        },
    );
    let bottom = if standalone {
        vec![
            EditorTab::Assets,
            EditorTab::Console,
            EditorTab::Code,
            EditorTab::CodeMap,
            EditorTab::Systems,
            EditorTab::Resources,
            EditorTab::Profiler,
        ]
    } else {
        vec![EditorTab::Console, EditorTab::Assets, EditorTab::Code, EditorTab::CodeMap, EditorTab::Profiler]
    };
    let [_scene, _bottom] = tree.split_below(scene, 0.70, bottom);
    state
}

fn apply_theme(ctx: &egui::Context) {
    use egui::Color32;
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::from_gray(40);
    v.window_fill = Color32::from_gray(44);
    v.extreme_bg_color = Color32::from_gray(26);
    v.faint_bg_color = Color32::from_gray(48);
    v.selection.bg_fill = Color32::from_rgb(44, 93, 135);
    v.widgets.noninteractive.bg_fill = Color32::from_gray(40);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = egui::vec2(6.0, 2.0);
    });
}

/// The main UI system (exclusive). Runs in `EguiPrimaryContextPass`.
pub fn editor_ui_system(world: &mut World) {
    let Ok(mut egui_context) =
        world.query_filtered::<&mut EguiContext, With<PrimaryEguiContext>>().single_mut(world)
    else {
        return;
    };
    let ctx = egui_context.get_mut().clone();
    let started = std::time::Instant::now();

    world.resource_scope::<EditorUiState, _>(|world, mut ui_state| {
        if !ui_state.themed {
            apply_theme(&ctx);
            ui_state.themed = true;
        }
        ui_state.pixels_per_point = ctx.pixels_per_point();
        world.resource_mut::<EditorState>().pixels_per_point = ctx.pixels_per_point();

        let hidden = world.resource::<EditorState>().hidden;
        if hidden {
            world.resource_mut::<EditorState>().viewport_rect = None;
            egui::Area::new("show_editor".into()).fixed_pos(egui::pos2(8.0, 8.0)).show(&ctx, |ui| {
                let label = format!("Show Editor ({})", commands::key_text(&ctx, commands::Cmd::ToggleEditor).unwrap_or_default());
                if ui.button(label).clicked() {
                    ui_state.queue(|w| w.resource_mut::<EditorState>().hidden = false);
                }
            });
        } else {
            let mut root = egui::Ui::new(
                ctx.clone(),
                "editor_root".into(),
                egui::UiBuilder::new().layer_id(egui::LayerId::background()).max_rect(ctx.viewport_rect()),
            );
            egui::Panel::top("editor_menu").show_inside(&mut root, |ui| {
                menu_bar(ui, world, &mut ui_state);
                toolbar(ui, world, &mut ui_state);
            });
            egui::Panel::bottom("editor_status").exact_size(22.0).show_inside(&mut root, |ui| {
                status_bar(ui, world, &ui_state);
            });
            if let Some((path, line)) = world.resource_mut::<code::CodeNavRequest>().0.take() {
                ui_state.code.open_at(path, line);
                ui_state.open_tab(EditorTab::Code);
            }
            code::follow_debugger(world, &mut ui_state);
            // Maximize On Play: maximize when Play starts, restore on Stop.
            let playing = world.get_resource::<State<SimulationState>>().is_some_and(|s| *s.get() != SimulationState::Editing);
            if playing != ui_state.was_playing {
                ui_state.was_playing = playing;
                if playing && world.resource::<EditorState>().maximize_on_play && ui_state.maximized.is_none() {
                    ui_state.toggle_maximize();
                    ui_state.maximized_by_play = true;
                } else if !playing && ui_state.maximized_by_play {
                    ui_state.toggle_maximize();
                }
            }
            let mut dock = std::mem::replace(&mut ui_state.dock, DockState::new(vec![]));
            {
                let mut viewer = EditorTabViewer { world, ui: &mut ui_state };
                let mut style = Style::from_egui(root.style());
                style.tab.tab_body.inner_margin = egui::Margin::same(4);
                DockArea::new(&mut dock)
                    .style(style)
                    .show_leaf_collapse_buttons(false)
                    .show_leaf_close_all_buttons(false)
                    .show_inside(&mut root, &mut viewer);
            }
            ui_state.dock = dock;
            if std::mem::take(&mut ui_state.pending_maximize) {
                ui_state.toggle_maximize();
            }
            // If the Scene tab isn't visible, the 3D view has nowhere to render.
            let scene_visible = ui_state
                .dock
                .find_tab(&EditorTab::Scene)
                .and_then(|p| ui_state.dock.leaf(p.node_path()).ok().map(|l| l.active == p.tab))
                .unwrap_or(false);
            if !scene_visible {
                world.resource_mut::<EditorState>().viewport_rect = None;
            }
        }

        dialogs(&ctx, world, &mut ui_state);
        quick_search::show(&ctx, world, &mut ui_state);
        commands::handle_keys(&ctx, world, &mut ui_state);

        let mut focus = world.resource_mut::<EguiFocus>();
        focus.pointer_over_ui = ctx.is_pointer_over_egui() || ctx.egui_is_using_pointer();
        focus.wants_keyboard = ctx.egui_wants_keyboard_input();

        let actions = std::mem::take(&mut ui_state.actions);
        for action in actions {
            action(world);
        }
    });
    if let Some(mut p) = world.get_resource_mut::<crate::profiler::FrameProfiler>() {
        p.record_editor_ui(started.elapsed().as_secs_f32() * 1000.0);
    }
}

struct EditorTabViewer<'a> {
    world: &'a mut World,
    ui: &'a mut EditorUiState,
}

impl TabViewer for EditorTabViewer<'_> {
    type Tab = EditorTab;

    /// Name the tab button for the UI tree (egui_dock draws it without one),
    /// so editor.ui_find / ui_click target="Console" find it.
    fn on_tab_button(&mut self, tab: &mut Self::Tab, response: &egui::Response) {
        let title = self.title(tab).text().to_string();
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &title));
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        // The 3D tab shows either view; name it after the one it shows.
        if *tab == EditorTab::Scene && self.world.resource::<EditorState>().view == ViewMode::Game {
            return "🎮 Game".into();
        }
        tab.title().into()
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab) {
        match tab {
            EditorTab::Scene => viewport::scene_tab(ui, self.world, self.ui),
            EditorTab::Hierarchy => hierarchy::hierarchy_tab(ui, self.world, self.ui),
            EditorTab::Inspector => inspector::inspector_tab(ui, self.world, self.ui),
            EditorTab::Assets => assets::assets_tab(ui, self.world, self.ui),
            EditorTab::Console => console::console_tab(ui, self.world, self.ui),
            EditorTab::Systems => world_panels::systems_tab(ui, self.world, self.ui),
            EditorTab::Resources => world_panels::resources_tab(ui, self.world, self.ui),
            EditorTab::Profiler => profiler::profiler_tab(ui, self.world, self.ui),
            EditorTab::Code => code::code_tab(ui, self.world, self.ui),
            EditorTab::CodeMap => code_map::code_map_tab(ui, self.world, self.ui),
        }
    }

    fn is_closeable(&self, tab: &Self::Tab) -> bool {
        *tab != EditorTab::Scene
    }

    fn clear_background(&self, tab: &Self::Tab) -> bool {
        *tab != EditorTab::Scene
    }

    fn scroll_bars(&self, tab: &Self::Tab) -> [bool; 2] {
        match tab {
            EditorTab::Scene => [false, false],
            _ => [false, false],
        }
    }

    fn allowed_in_windows(&self, tab: &mut Self::Tab) -> bool {
        *tab != EditorTab::Scene
    }
}

// ---------------------------------------------------------------------------
// Menu bar / toolbar / status bar
// ---------------------------------------------------------------------------

fn menu_bar(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    use commands::{Cmd, menu_item};
    let standalone = world.resource::<EditorState>().mode.is_standalone();

    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button("File", |ui| {
            if standalone {
                for cmd in [Cmd::NewScene, Cmd::OpenScene, Cmd::Save, Cmd::SaveAs] {
                    menu_item(ui, world, s, cmd);
                }
                ui.separator();
                for cmd in [Cmd::SetStartupScene, Cmd::BuildGame, Cmd::OpenProjectFolder] {
                    menu_item(ui, world, s, cmd);
                }
                ui.separator();
            }
            menu_item(ui, world, s, Cmd::Exit);
        });
        ui.menu_button("Edit", |ui| {
            menu_item(ui, world, s, Cmd::Undo);
            menu_item(ui, world, s, Cmd::Redo);
            ui.separator();
            for cmd in [Cmd::Duplicate, Cmd::Delete, Cmd::Rename, Cmd::Frame, Cmd::SelectAll] {
                menu_item(ui, world, s, cmd);
            }
            ui.separator();
            menu_item(ui, world, s, Cmd::Search);
        });
        if standalone {
            ui.menu_button("GameObject", |ui| {
                create_menu(ui, s, None);
            });
        }
        ui.menu_button("Window", |ui| {
            for tab in [
                EditorTab::Scene,
                EditorTab::Hierarchy,
                EditorTab::Inspector,
                EditorTab::Assets,
                EditorTab::Console,
                EditorTab::Systems,
                EditorTab::Resources,
                EditorTab::Profiler,
                EditorTab::Code,
                EditorTab::CodeMap,
            ] {
                // (The panel's own title and icon, not the command's.)
                if ui.button(tab.title()).clicked() {
                    commands::run(world, s, Cmd::Panel(tab));
                }
            }
            ui.separator();
            menu_item(ui, world, s, Cmd::ResetLayout);
            if !standalone {
                menu_item(ui, world, s, Cmd::ToggleEditor);
            }
            let mut st = world.resource_mut::<EditorState>();
            ui.checkbox(&mut st.show_grid, "Show Grid");
            ui.checkbox(&mut st.show_helpers, "Show Helpers (lights, cameras, selection)");
            physics_colliders_checkbox(ui, world);
        });
        ui.menu_button("Help", |ui| {
            if ui.button("Controls & Shortcuts").clicked() {
                s.dialog = Dialog::Help;
            }
            if ui.button("About / LLM Control").clicked() {
                s.dialog = Dialog::About;
            }
        });
    });
}

/// "Show Physics Colliders": toggles `editor_physics::PhysicsDebugSettings::show_colliders`
/// through reflection, so the editor doesn't depend on the physics crate (hidden when absent).
fn physics_colliders_checkbox(ui: &mut egui::Ui, world: &mut World) {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let Some(type_id) = registry.read().get_with_type_path("editor_physics::PhysicsDebugSettings").map(|r| r.type_id())
    else {
        return;
    };
    let Some(entity) = world.components().get_id(type_id).and_then(|id| world.resource_entities().get(id)) else {
        return;
    };
    let Ok(mut value) = world.get_reflect_mut(entity, type_id) else { return };
    if let Ok(show) = value.reflect_path_mut("show_colliders")
        && let Some(show) = show.try_downcast_mut::<bool>()
    {
        ui.checkbox(show, "Show Physics Colliders");
    }
}

/// "Create" menu entries (used by GameObject menu and hierarchy context menus).
pub fn create_menu(ui: &mut egui::Ui, s: &mut EditorUiState, parent: Option<Entity>) {
    let item = |ui: &mut egui::Ui, s: &mut EditorUiState, label: &str, kind: SpawnKind| {
        if ui.button(label).clicked() {
            s.queue(move |w| {
                let e = ops::spawn_object(w, kind, None, None, parent);
                w.resource_mut::<Selection>().set(e);
                crate::history::commit(w, "Create");
            });
        }
    };
    item(ui, s, "Create Empty", SpawnKind::Empty);
    ui.menu_button("3D Object", |ui| {
        for name in ["Cube", "Sphere", "Plane", "Cylinder", "Capsule", "Cone", "Torus"] {
            let kind = SpawnKind::from_name(name).unwrap();
            item(ui, s, name, kind);
        }
    });
    ui.menu_button("Light", |ui| {
        item(ui, s, "Directional Light", SpawnKind::DirectionalLight);
        item(ui, s, "Point Light", SpawnKind::PointLight);
        item(ui, s, "Spot Light", SpawnKind::SpotLight);
    });
    item(ui, s, "Camera", SpawnKind::Camera);
    item(ui, s, "Environment", SpawnKind::Environment);
}

fn toolbar(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    ui.horizontal(|ui| {
        {
            let mut st = world.resource_mut::<EditorState>();
            use commands::Cmd;
            let ctx = ui.ctx().clone();
            for (tool, label, tip) in [
                (GizmoTool::Select, "🖱", commands::tip(&ctx, Cmd::ToolSelect)),
                (GizmoTool::Translate, "↔", commands::tip(&ctx, Cmd::ToolMove)),
                (GizmoTool::Rotate, "⟲", commands::tip(&ctx, Cmd::ToolRotate)),
                (GizmoTool::Scale, "⛶", commands::tip(&ctx, Cmd::ToolScale)),
            ] {
                if ui.selectable_label(st.tool == tool, label).on_hover_text(tip).clicked() {
                    st.tool = tool;
                }
            }
            ui.separator();
            let space = if st.local_space { "Local" } else { "Global" };
            if ui.button(space).on_hover_text("Gizmo orientation (X)").clicked() {
                st.local_space = !st.local_space;
            }
            ui.toggle_value(&mut st.snapping, "⊞ Snap").on_hover_text("Snap (hold Ctrl to toggle temporarily)");
        }

        // Play controls in the middle.
        let running = playmode::is_running(world);
        let sim = playmode::sim_state(world);
        ui.add_space((ui.available_width() / 2.0 - 160.0).max(8.0));
        let playing_color = egui::Color32::from_rgb(70, 130, 200);
        if standalone {
            let play_active = sim != SimulationState::Editing;
            let play = egui::Button::new(if play_active { "⏹ Stop" } else { "▶ Play" })
                .fill(if play_active { playing_color } else { ui.visuals().widgets.inactive.bg_fill });
            let ctx = ui.ctx().clone();
            if ui.add(play).on_hover_text(commands::tip(&ctx, commands::Cmd::PlayStop)).clicked() {
                commands::run(world, s, commands::Cmd::PlayStop);
            }
            let paused = sim == SimulationState::Paused;
            let pause = egui::Button::new("⏸ Pause").selected(paused);
            if ui.add_enabled(commands::enabled(world, commands::Cmd::Pause), pause).on_hover_text(commands::tip(&ctx, commands::Cmd::Pause)).clicked() {
                commands::run(world, s, commands::Cmd::Pause);
            }
            if ui.add_enabled(commands::enabled(world, commands::Cmd::Step), egui::Button::new("⏭ Step")).on_hover_text("Advance one frame").clicked() {
                commands::run(world, s, commands::Cmd::Step);
            }
        } else {
            let label = if running { "⏸ Pause Game" } else { "▶ Resume Game" };
            if ui.add(egui::Button::new(label).selected(!running)).on_hover_text("Pause / resume virtual time").clicked() {
                commands::run(world, s, commands::Cmd::Pause);
            }
            if ui.add_enabled(commands::enabled(world, commands::Cmd::Step), egui::Button::new("⏭ Step")).clicked() {
                commands::run(world, s, commands::Cmd::Step);
            }
        }

        ui.separator();
        let mut st = world.resource_mut::<EditorState>();
        let mut view = st.view;
        ui.selectable_value(&mut view, ViewMode::Scene, "Scene view").on_hover_text("Free editor camera");
        ui.selectable_value(&mut view, ViewMode::Game, "Game view").on_hover_text("The game's own camera");
        st.view = view;
    });
}

fn status_bar(ui: &mut egui::Ui, world: &mut World, _s: &EditorUiState) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let fps = world
        .get_resource::<bevy::diagnostic::DiagnosticsStore>()
        .and_then(|d| d.get(&bevy::diagnostic::FrameTimeDiagnosticsPlugin::FPS))
        .and_then(|d| d.smoothed())
        .unwrap_or(0.0);
    let entity_count = world.entities().count_spawned();
    let port = world.get_resource::<crate::remote::RemoteInfo>().map(|r| r.port);
    let st = world.resource::<EditorState>();
    let msg = st.status.as_ref().filter(|(_, t)| now - t < 8.0).map(|(m, _)| m.clone());
    let scene = st.scene_name();
    let dirty = world.resource::<History>().is_dirty();
    ui.horizontal(|ui| {
        if let Some(m) = msg {
            ui.label(m);
        } else {
            ui.weak("Ready");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.weak(format!("{fps:.0} FPS"));
            ui.separator();
            ui.weak(format!("{entity_count} entities"));
            ui.separator();
            if let Some(port) = port {
                ui.label(egui::RichText::new(format!("● LLM API :{port}")).color(egui::Color32::from_rgb(120, 200, 140)))
                    .on_hover_text(format!("Bevy Remote Protocol at http://127.0.0.1:{port} — see Help ▸ About / LLM Control"));
                ui.separator();
            }
            if world.resource::<EditorState>().mode.is_standalone() {
                ui.weak(format!("{scene}{}", if dirty { " *" } else { "" }));
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Dialogs
// ---------------------------------------------------------------------------

fn dialogs(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    let dialog = s.dialog.clone();
    let mut close = false;
    match dialog {
        Dialog::None => {}
        Dialog::OpenScene => {
            let scenes = crate::project_ops::list_scenes(world);
            let m = egui::Modal::new(egui::Id::new("open_scene")).show(ctx, |ui| {
                ui.heading("Open Scene");
                ui.add_space(4.0);
                if scenes.is_empty() {
                    ui.label("No .scn.ron files in the assets folder yet.");
                }
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    for (rel, abs) in &scenes {
                        if ui.button(rel).clicked() {
                            let abs = abs.clone();
                            s.queue(move |w| request_open_scene(w, abs));
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
            });
            close |= m.should_close();
        }
        Dialog::SaveSceneAs { mut name } => {
            let mut confirmed = false;
            let m = egui::Modal::new(egui::Id::new("save_as")).show(ctx, |ui| {
                ui.heading("Save Scene As");
                ui.label("Path inside the assets folder:");
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(320.0));
                r.request_focus();
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    confirmed = true;
                }
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                });
            });
            if confirmed {
                let mut rel = name.trim().replace('\\', "/");
                if !rel.ends_with(".scn.ron") {
                    rel = format!("{}.scn.ron", rel.trim_end_matches(".ron").trim_end_matches(".scn"));
                }
                s.queue(move |w| {
                    if let Some(assets) = w.resource::<EditorState>().mode.assets_dir() {
                        let path = assets.join(&rel);
                        if let Err(e) = crate::project_ops::save_scene_as(w, path) {
                            crate::state::set_status(w, format!("Save failed: {e}"));
                        }
                    }
                });
                close = true;
            } else if m.should_close() {
                close = true;
            } else {
                s.dialog = Dialog::SaveSceneAs { name };
            }
        }
        Dialog::ConfirmDiscard { then } => {
            let mut choice: Option<bool> = None; // Some(true) = save first, Some(false) = discard
            let m = egui::Modal::new(egui::Id::new("confirm_discard")).show(ctx, |ui| {
                ui.heading("Unsaved changes");
                ui.label("The current scene has unsaved changes.");
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        choice = Some(true);
                    }
                    if ui.button("Don't Save").clicked() {
                        choice = Some(false);
                    }
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                });
            });
            if let Some(save) = choice {
                s.queue(move |w| {
                    if save {
                        save_scene_or_ask(w);
                    }
                    match then {
                        PendingAfterConfirm::NewScene => crate::project_ops::new_scene(w),
                        PendingAfterConfirm::OpenScene(p) => {
                            if let Err(e) = crate::project_ops::open_scene(w, &p) {
                                crate::state::set_status(w, format!("Open failed: {e}"));
                            }
                        }
                        PendingAfterConfirm::Exit => {
                            w.write_message(AppExit::Success);
                        }
                    }
                });
                close = true;
            } else if m.should_close() {
                close = true;
            }
        }
        Dialog::SceneChangedOnDisk { path } => {
            let mut reload = false;
            let m = egui::Modal::new(egui::Id::new("scene_changed")).show(ctx, |ui| {
                ui.heading("Scene changed on disk");
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                ui.label(format!("{name} was changed outside the editor, and you have unsaved edits."));
                ui.label("Reload applies the file (Ctrl+Z brings your version back).");
                ui.horizontal(|ui| {
                    if ui.button("Reload").clicked() {
                        reload = true;
                    }
                    if ui.button("Keep mine").clicked() {
                        ui.close();
                    }
                });
            });
            if reload {
                s.queue(move |w| {
                    if let Err(e) = crate::scene_watch::reload_from_disk(w, &path) {
                        crate::state::set_status(w, format!("Reload failed: {e}"));
                    }
                });
                close = true;
            } else if m.should_close() {
                close = true;
            }
        }
        Dialog::Build { status } => {
            let mut status = status;
            let m = egui::Modal::new(egui::Id::new("build")).show(ctx, |ui| {
                ui.heading("Build Game");
                let dir = crate::project_ops::default_build_dir(world);
                ui.label(format!("Output folder: {}", dir.display()));
                ui.label("Copies the player executable, project.ron and the assets folder.");
                ui.horizontal(|ui| {
                    if ui.button("Build").clicked() {
                        status = match crate::project_ops::build_game(world, &dir) {
                            Ok(exe) => format!("✔ Built: {}", exe.display()),
                            Err(e) => format!("✖ {e}"),
                        };
                    }
                    if ui.button("Build and Run").clicked() {
                        status = match crate::project_ops::build_game(world, &dir) {
                            Ok(exe) => match std::process::Command::new(&exe).current_dir(&dir).spawn() {
                                Ok(_) => format!("✔ Running {}", exe.display()),
                                Err(e) => format!("✖ built, but could not start: {e}"),
                            },
                            Err(e) => format!("✖ {e}"),
                        };
                    }
                    if ui.button("Open Folder").clicked() {
                        crate::project_ops::open_in_file_manager(&dir);
                    }
                    if ui.button("Close").clicked() {
                        ui.close();
                    }
                });
                if !status.is_empty() {
                    ui.separator();
                    ui.label(&status);
                }
            });
            if m.should_close() {
                close = true;
            } else {
                s.dialog = Dialog::Build { status };
            }
        }
        Dialog::Help => {
            let m = egui::Modal::new(egui::Id::new("help")).show(ctx, |ui| {
                ui.heading("Controls");
                egui::Grid::new("help_grid").num_columns(2).striped(true).show(ui, |ui| {
                    for (k, v) in HELP_LINES {
                        ui.strong(*k);
                        ui.label(*v);
                        ui.end_row();
                    }
                    for (k, v) in commands::help_lines(ui.ctx()) {
                        ui.strong(k);
                        ui.label(v);
                        ui.end_row();
                    }
                });
                if ui.button("Close").clicked() {
                    ui.close();
                }
            });
            close |= m.should_close();
        }
        Dialog::About => {
            let port = world.get_resource::<crate::remote::RemoteInfo>().map(|r| r.port).unwrap_or(0);
            let m = egui::Modal::new(egui::Id::new("about")).show(ctx, |ui| {
                ui.heading("Bevy Engine Editor");
                ui.label("A Unity-like editor for Bevy 0.19 that LLMs (like Claude) can drive.");
                ui.add_space(6.0);
                ui.strong("LLM control");
                ui.label(format!(
                    "The editor serves the Bevy Remote Protocol (JSON-RPC over HTTP) at http://127.0.0.1:{port}.\n\
                     Besides Bevy's built-in world.* methods it adds editor.* methods: scene tree, spawn, \n\
                     set components, play/stop, undo, save, screenshots, logs, systems…\n\
                     Use the MCP server (bevy-editor-mcp) to give Claude these as tools.\n\
                     See docs/LLM_CONTROL.md in the editor repository."
                ));
                if ui.button("Close").clicked() {
                    ui.close();
                }
            });
            close |= m.should_close();
        }
    }
    if close {
        s.dialog = Dialog::None;
    }
}

/// Mouse controls and panel-local keys (the editor's commands come from `commands::COMMANDS`).
const HELP_LINES: &[(&str, &str)] = &[
    ("Right mouse + drag", "Look around (hold and use WASD/QE to fly, Shift = fast, wheel = speed)"),
    ("Alt + left drag", "Orbit around the pivot"),
    ("Middle drag", "Pan"),
    ("Mouse wheel", "Zoom"),
    ("Ctrl (while dragging)", "Snap"),
    ("Click / Ctrl+click", "Select / add to selection"),
    ("Ctrl+K: > o: a: c:", "Search only commands / objects / assets / code"),
    ("Code tab: click a line number / F9", "Script breakpoint on / off (stops while playing)"),
    ("Code tab: Ctrl+F / Ctrl+S", "Find in file / save the script, shader or RON file"),
];

// ---------------------------------------------------------------------------
// Shortcuts
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Common actions
// ---------------------------------------------------------------------------

pub fn run_and_report(world: &mut World, f: fn(&mut World) -> Result<String, String>) {
    match f(world) {
        Ok(label) => crate::state::set_status(world, label),
        Err(e) => crate::state::set_status(world, e),
    }
}

pub fn duplicate_selection(world: &mut World) {
    let sel = world.resource::<Selection>().entities.clone();
    if sel.is_empty() {
        return;
    }
    match ops::duplicate(world, &sel) {
        Ok(copies) => {
            world.resource_mut::<Selection>().entities = copies;
            crate::history::commit(world, "Duplicate");
        }
        Err(e) => crate::state::set_status(world, e),
    }
}

pub fn delete_selection(world: &mut World) {
    let sel = world.resource::<Selection>().entities.clone();
    if sel.is_empty() {
        return;
    }
    let n = ops::delete_entities(world, &sel);
    crate::history::commit(world, "Delete");
    crate::state::set_status(world, format!("Deleted {n} object(s)"));
}

pub fn frame_selection(world: &mut World) {
    let sel = world.resource::<Selection>().entities.clone();
    ops::frame_entities(world, &sel);
}

pub fn select_all(world: &mut World) {
    let all = if world.resource::<EditorState>().mode.is_standalone() {
        editor_runtime::scene::collect_scene_entities(world)
    } else {
        Vec::new()
    };
    world.resource_mut::<Selection>().entities = all;
}

fn suggested_scene_name(world: &World) -> String {
    world.resource::<EditorState>().scene_asset_path().unwrap_or_else(|| "scenes/new_scene.scn.ron".into())
}

fn save_scene_or_ask(world: &mut World) {
    if world.resource::<EditorState>().scene_path.is_some() {
        if let Err(e) = crate::project_ops::save_scene(world) {
            crate::state::set_status(world, format!("Save failed: {e}"));
        }
    } else {
        let name = suggested_scene_name(world);
        world.resource_mut::<EditorUiState>().dialog = Dialog::SaveSceneAs { name };
    }
}

fn request_new_scene(world: &mut World) {
    if world.resource::<History>().is_dirty() {
        world.resource_mut::<EditorUiState>().dialog =
            Dialog::ConfirmDiscard { then: PendingAfterConfirm::NewScene };
    } else {
        crate::project_ops::new_scene(world);
    }
}

pub fn request_open_scene(world: &mut World, path: PathBuf) {
    if world.resource::<History>().is_dirty() {
        world.resource_mut::<EditorUiState>().dialog =
            Dialog::ConfirmDiscard { then: PendingAfterConfirm::OpenScene(path) };
    } else if let Err(e) = crate::project_ops::open_scene(world, &path) {
        crate::state::set_status(world, format!("Open failed: {e}"));
    }
}

pub fn request_exit(world: &mut World) {
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    if standalone && world.resource::<History>().is_dirty() {
        world.resource_mut::<EditorUiState>().dialog = Dialog::ConfirmDiscard { then: PendingAfterConfirm::Exit };
    } else {
        world.write_message(AppExit::Success);
    }
}

/// Convert a Bevy color to egui.
pub fn to_egui_color(c: Color) -> egui::Color32 {
    let s = c.to_srgba();
    egui::Color32::from_rgba_unmultiplied(
        (s.red * 255.0) as u8,
        (s.green * 255.0) as u8,
        (s.blue * 255.0) as u8,
        (s.alpha * 255.0) as u8,
    )
}
