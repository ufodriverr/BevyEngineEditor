//! The editor UI (egui + egui_dock): menu bar, toolbar, dockable panels, dialogs.

mod actions;
pub mod animation_window;
pub mod animator_window;
pub(crate) mod assets;
pub mod audio_mixer_window;
mod bars;
mod clip_field;
mod commands;
mod compile_overlay;
mod completion;
pub mod curve_field;
pub mod gradient_field;
mod particle_inspector;
pub mod code;
pub mod code_map;
pub mod source_links;
mod console;
mod dialogs;
mod highlight;
mod hierarchy;
pub(crate) mod ik_fields;
pub mod inspector;
pub mod layout;
pub mod mesh_boolean;
#[cfg(test)]
mod glyph_check;
pub mod object_field;
pub mod prefab_stage;
pub mod prefab_overrides_ui;
mod preferences_window;
pub mod scene_tools;
pub mod shape_handles;
pub mod uv_editor;
pub mod shader_graph_window;
pub mod input_settings;
pub mod lighting_window;
pub mod project_settings_tab;
mod input_debugger;
mod physics_debugger;
mod profiler;
mod quick_search;
mod rename;
pub mod widgets;
pub(crate) mod ui_edit;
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
use crate::state::{EditorState, Selection, ViewMode};

pub use assets::AssetBrowserState;
pub use console::ConsoleState;
pub use hierarchy::{HierarchyShape, HierarchyState};
pub(crate) use hierarchy::build as build_hierarchy;
pub use actions::*;
pub use bars::*;
use dialogs::*;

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
    Profiler,
    PhysicsDebugger,
    InputDebugger,
    Code,
    CodeMap,
    ProjectSettings,
    Animator,
    Animation,
    ScatterBrush,
    ShaderGraph,
    AudioMixer,
    Lighting,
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
            EditorTab::Profiler => "📈 Profiler",
            EditorTab::PhysicsDebugger => "◎ Physics Debugger",
            EditorTab::InputDebugger => "⌨ Input Debugger",
            EditorTab::Code => "📄 Code",
            EditorTab::CodeMap => "🗺 Code Map",
            EditorTab::ProjectSettings => "⚙ Project Settings",
            EditorTab::Animator => "🔗 Animator",
            EditorTab::Animation => "⏵ Animation",
            EditorTab::ScatterBrush => "🎨 Scatter Brush",
            EditorTab::ShaderGraph => "✨ Shader Graph",
            EditorTab::AudioMixer => "🔊 Audio Mixer",
            EditorTab::Lighting => "💡 Lighting",
        }
    }

    /// The title without its icon ("Code Map").
    pub fn name(&self) -> &'static str {
        let title = self.title();
        title.split_once(' ').map_or(title, |(_, name)| name)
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
    /// Delete files and folders in assets/ (they go to .editor/deleted/),
    /// listing what uses them: one confirmation for a multi-selection.
    DeleteAsset { rels: Vec<String>, used_by: Vec<String>, named_in: Vec<String> },
    /// Delete a Rust script (Assets > Scripts): its `mod` line goes, the file
    /// moves to .editor/deleted/; `components` are the types it defines.
    DeleteScript { file: PathBuf, components: Vec<String> },
    Build { status: String },
    /// Edit > Preferences…: the user's own settings (`preferences_window.rs`).
    Preferences,
    Help,
    About,
}

#[derive(Clone, Debug)]
pub enum PendingAfterConfirm {
    NewScene,
    OpenScene(PathBuf),
    /// Close this editor and start it on another project.
    OpenProject(PathBuf),
    Exit,
    /// File > New Project… / Open Project…: the Project Hub replaces this editor.
    SwitchProject(crate::project_hub::HubPage),
}

#[derive(Resource)]
pub struct EditorUiState {
    pub dock: DockState<EditorTab>,
    /// This frame's time per drawn panel (ms), for the profiler.
    tab_ms: Vec<(&'static str, f32)>,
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
    /// An object field's picker ("Select Script"), when open.
    pub picker: Option<object_field::Picker>,
    /// The shape whose Scene view dots are on (an Inspector card's Edit
    /// Collider button), and the dot being dragged.
    pub shape_edit: Option<shape_handles::ShapeEdit>,
    pub shape_drag: Option<shape_handles::HandleDrag>,
    /// The Scene-view tool that owns the mouse (terrain / scatter brush,
    /// spline or mesh editing), see [`scene_tools`].
    pub scene_tool: scene_tools::SceneTool,
    /// What the game's plugins add to the Create menu (GameObject ▸ UI…),
    /// copied once at start-up by [`adopt_create_items`].
    pub create_items: Vec<editor_runtime::create_menu::CreateMenuItem>,
    /// A UI object being moved or resized in the Game view.
    pub(crate) ui_drag: Option<ui_edit::UiDrag>,
    /// The Project Settings tab's state (category, an edit with a problem).
    pub project_settings: project_settings_tab::ProjectSettingsTab,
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

    /// Toggle maximize after the dock pass (tabs see a placeholder dock).
    pub pending_maximize: bool,
    /// Tabs to bring to front ([`EditorUiState::open_tab`]), applied just
    /// before and just after the dock pass.
    tab_requests: Vec<EditorTab>,
    /// Game view Stats text and when it was computed.
    pub game_stats_text: Option<(f64, String)>,
    /// The Ctrl+K search popup.
    pub search: quick_search::QuickSearchState,
    /// The panel last clicked in (Unity's focused window): F2 renames what
    /// is selected there (the Assets panel's file or folder, else the object).
    pub key_focus: EditorTab,
}

impl EditorUiState {
    pub fn new(standalone: bool) -> Self {
        Self {
            dock: default_layout(standalone),
            tab_ms: Vec::new(),
            gizmo: transform_gizmo_egui::Gizmo::default(),
            marquee_start: None,
            dialog: Dialog::None,
            hierarchy: HierarchyState::default(),
            assets: AssetBrowserState::default(),
            console: ConsoleState::default(),
            world_panels: Default::default(),
            inspector: Default::default(),
            profiler_stats: Default::default(),
            picker: None,
            shape_edit: None,
            shape_drag: None,
            scene_tool: scene_tools::SceneTool::None,
            create_items: Vec::new(),
            ui_drag: None,
            project_settings: Default::default(),
            profiler_passes: Vec::new(),
            profiler_passes_time: -1.0,
            code: Default::default(),
            code_map: Default::default(),
            themed: false,
            pixels_per_point: 1.0,
            actions: Vec::new(),
            maximized: None,
            maximized_by_play: false,

            pending_maximize: false,
            tab_requests: Vec::new(),
            game_stats_text: None,
            search: Default::default(),
            key_focus: EditorTab::Hierarchy,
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

    /// Bring `tab` to front; a closed one opens where it belongs. Queued and
    /// done just before and just after the dock pass: tab code runs while the
    /// dock is checked out (a placeholder is in its place), so a change made
    /// then would be lost.
    pub fn open_tab(&mut self, tab: EditorTab) {
        self.tab_requests.push(tab);
    }

    /// Do the queued [`Self::open_tab`]s (outside the dock pass).
    fn apply_tab_requests(&mut self) {
        for tab in std::mem::take(&mut self.tab_requests) {
            self.show_tab_now(tab);
        }
    }

    fn show_tab_now(&mut self, tab: EditorTab) {
        // Opening another panel ends a maximized view.
        if tab != EditorTab::Scene && self.maximized.is_some() {
            self.toggle_maximize();
        }
        if self.dock.find_tab(&tab).is_none() {
            // Where a closed one opens: Project Settings and the debuggers
            // next to the Inspector (Unity; the Physics Debugger draws in the
            // Scene view and the Input Debugger watches the Game view, which
            // have to stay visible), the rest in the focused group.
            let near = match tab {
                EditorTab::ProjectSettings
                | EditorTab::PhysicsDebugger
                | EditorTab::InputDebugger
                | EditorTab::ScatterBrush
                | EditorTab::Lighting => {
                    self.dock.find_tab(&EditorTab::Inspector)
                }
                // Next to the Scene view, like Unity: the graph needs the
                // room (under it, beside the Console, it was a strip). Drag
                // the tab under the Scene view to watch it while playing.
                EditorTab::Animator | EditorTab::ShaderGraph => self.dock.find_tab(&EditorTab::Scene),
                // Unity docks it with the Console, under the views.
                EditorTab::AudioMixer => self.dock.find_tab(&EditorTab::Console),
                // Under the Scene view, beside the Console (Unity's usual place: the timeline needs width).
                EditorTab::Animation => self.dock.find_tab(&EditorTab::Console),
                _ => None,
            };
            // Right after the tab it opens beside, not at the end of the row:
            // egui_dock doesn't scroll a tab bar to its active tab, so a
            // panel appended past the edge of a narrow group showed without
            // its title.
            match near.and_then(|p| Some((p.tab.0 + 1, self.dock.leaf_mut(p.node_path()).ok()?))) {
                Some((index, leaf)) => leaf.insert_tab(index, tab),
                None => self.dock.push_to_focused_leaf(tab),
            }
        }
        if let Some(path) = self.dock.find_tab(&tab) {
            let _ = self.dock.set_active_tab(path);
            self.dock.set_focused_node_and_surface(path.node_path());
        }
    }
}

/// What code outside the UI asks the UI to do. The UI state is checked out
/// of the world while the UI runs (a toolbar button's Play runs then), so
/// requests wait here and the UI pass does them first thing.
#[derive(Resource, Default)]
pub struct UiRequests(pub Vec<UiRequest>);

pub enum UiRequest {
    /// Bring a panel to front.
    ShowTab(EditorTab),
    /// Play started (`playmode::play`): show the Game view, Maximize On Play.
    PlayStarted,
    /// Play stopped (`playmode::stop`): undo Maximize On Play, show the Scene view.
    PlayStopped,
    /// Files changed on disk (`file_watch.rs`): the Code tab's open file and
    /// the Assets panel's listing are read again when they are among them.
    FilesChanged(Vec<PathBuf>),
    /// Read the Code tab's file and the Assets listing again (Stop,
    /// `editor.refresh`).
    Recheck,
    /// The open scene's file changed while it has unsaved edits: ask.
    SceneChangedOnDisk(PathBuf),
    /// The game asked for fullscreen (true) or a window (false) while
    /// playing (`game_screen`): the Game view is its screen, so it is
    /// maximized / restored; Stop restores it like Maximize On Play.
    GameFullscreen(bool),
    /// Files were imported (`asset_import`): show this one (relative to
    /// assets/) in the Assets panel, selected, like Unity after an import.
    ShowAsset(String),
}

/// Ask the UI for something (does nothing without the UI, e.g. in tests).
pub fn request(world: &mut World, request: UiRequest) {
    if let Some(mut requests) = world.get_resource_mut::<UiRequests>() {
        requests.0.push(request);
    }
}

/// Switch between the Scene and the Game view (toolbar, command, API) and
/// show it: both live in the Scene tab, which may be behind another tab.
pub fn set_view(world: &mut World, view: ViewMode) {
    world.resource_mut::<EditorState>().view = view;
    request(world, UiRequest::ShowTab(EditorTab::Scene));
}

/// Unity's arrangement (and the owner's own, from their first test session):
/// the Hierarchy on the left; the Scene view with the Profiler and the code
/// panels in the middle, Assets | Console under it; the Inspector with
/// Systems and Resources on the right. (In egui_dock a split's fraction is
/// the left / top part's share.)
pub fn default_layout(standalone: bool) -> DockState<EditorTab> {
    let mut state = DockState::new(vec![EditorTab::Scene, EditorTab::Profiler, EditorTab::Code, EditorTab::CodeMap]);
    let tree = state.main_surface_mut();
    let [middle, _inspector] =
        tree.split_right(NodeIndex::root(), 0.77, vec![EditorTab::Inspector, EditorTab::Systems]);
    // (A split returns [old, new]; on the left, the new part's share is the fraction.)
    let [middle, _hierarchy] = tree.split_left(middle, 0.15, vec![EditorTab::Hierarchy]);
    // Attached to a running game the Console matters more than the files.
    let (first, second) = if standalone { (EditorTab::Assets, EditorTab::Console) } else { (EditorTab::Console, EditorTab::Assets) };
    let [_scene, bottom] = tree.split_below(middle, 0.70, vec![first]);
    tree.split_right(bottom, 0.48, vec![second]);
    state
}

/// The editor's look (colors, spacing); also the Project Hub's (`project_hub.rs`).
pub fn apply_theme(ctx: &egui::Context) {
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
    let mut parts: Vec<(&'static str, f32)> = Vec::new();
    let mut actions = Vec::new();

    world.resource_scope::<EditorUiState, _>(|world, mut ui_state| {
        if !ui_state.themed {
            apply_theme(&ctx);
            ui_state.themed = true;
        }
        ui_state.pixels_per_point = ctx.pixels_per_point();
        // The Assets panel records its folders' rectangles again (none while it is hidden).
        ui_state.assets.begin_ui_pass();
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
            let t = std::time::Instant::now();
            egui::Panel::top("editor_menu").show_inside(&mut root, |ui| {
                menu_bar(ui, world, &mut ui_state);
                toolbar(ui, world, &mut ui_state);
            });
            ui_state.tab_ms.push(("Menu bar, toolbar", ms_since(t)));
            let t = std::time::Instant::now();
            egui::Panel::bottom("editor_status").exact_size(22.0).show_inside(&mut root, |ui| {
                status_bar(ui, world, &mut ui_state);
            });
            ui_state.tab_ms.push(("Status bar", ms_since(t)));
            // What Play / Stop / a view switch asked for. Before the Code tab's
            // requests: a breakpoint hit on Play's first frame shows its line.
            let requests = std::mem::take(&mut world.resource_mut::<UiRequests>().0);
            for request in requests {
                match request {
                    UiRequest::ShowTab(tab) => ui_state.open_tab(tab),
                    UiRequest::PlayStarted => {
                        // Like Unity: the Game view comes to front, Maximize On Play.
                        ui_state.open_tab(EditorTab::Scene);
                        if world.resource::<EditorState>().maximize_on_play && ui_state.maximized.is_none() {
                            ui_state.toggle_maximize();
                            ui_state.maximized_by_play = true;
                        }
                    }
                    UiRequest::PlayStopped => {
                        if ui_state.maximized_by_play {
                            ui_state.toggle_maximize();
                        }
                        ui_state.open_tab(EditorTab::Scene);
                    }
                    UiRequest::FilesChanged(paths) => {
                        ui_state.code.files_changed(&paths);
                        ui_state.assets.invalidate();
                    }
                    UiRequest::Recheck => {
                        ui_state.code.check_disk();
                        ui_state.assets.invalidate();
                    }
                    UiRequest::SceneChangedOnDisk(path) => ui_state.dialog = Dialog::SceneChangedOnDisk { path },
                    UiRequest::GameFullscreen(on) => {
                        if on != ui_state.maximized.is_some() {
                            ui_state.toggle_maximize();
                            ui_state.maximized_by_play = on;
                        }
                    }
                    UiRequest::ShowAsset(rel) => assets::reveal(world, &mut ui_state, &rel),
                }
            }
            if let Some(nav) = world.resource_mut::<code::CodeNavRequest>().0.take() {
                ui_state.code.sync_project(world);
                ui_state.code.navigate(nav);
                ui_state.open_tab(EditorTab::Code);
            }
            code::follow_debugger(world, &mut ui_state);
            ui_state.apply_tab_requests();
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
            // What the tabs asked for while they drew.
            ui_state.apply_tab_requests();
            // A press outside a rename field (or Escape) ends the rename, in every panel.
            rename::end_renames(&ctx, world, &mut ui_state);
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

        let t = std::time::Instant::now();
        dialogs(&ctx, world, &mut ui_state);
        prefab_stage::dialogs(&ctx, world, &mut ui_state);
        ui_state.tab_ms.push(("Dialogs", ms_since(t)));
        let t = std::time::Instant::now();
        quick_search::show(&ctx, world, &mut ui_state);
        object_field::picker_window(&ctx, world, &mut ui_state);
        mesh_boolean::window(&ctx, world, &mut ui_state);
        uv_editor::window(&ctx, world, &mut ui_state);
        clip_field::picker_window(&ctx, world);
        ui_state.tab_ms.push(("Quick search", ms_since(t)));
        let t = std::time::Instant::now();
        commands::handle_keys(&ctx, world, &mut ui_state);
        ui_state.tab_ms.push(("Shortcuts", ms_since(t)));
        // A project's first build covers the editor (a loading screen).
        compile_overlay::show(&ctx, world);
        // Over everything else: the cursor of synthetic input, in recordings.
        crate::synthetic_input::draw_cursor(&ctx, world);

        let mut focus = world.resource_mut::<EguiFocus>();
        focus.pointer_over_ui = ctx.is_pointer_over_egui() || ctx.egui_is_using_pointer();
        focus.wants_keyboard = ctx.egui_wants_keyboard_input();

        actions = std::mem::take(&mut ui_state.actions);
        parts = std::mem::take(&mut ui_state.tab_ms);
    });
    // The clicks' actions run with the UI state back in the world: an action
    // that opens a dialog (Open Scene with unsaved changes, New Scene, Save
    // As, Exit) sets it there (owner's test 3: opening a scene from the
    // Assets panel with unsaved edits crashed the editor).
    let t = std::time::Instant::now();
    for action in actions {
        action(world);
    }
    parts.push(("Actions", ms_since(t)));
    if let Some(mut p) = world.get_resource_mut::<crate::profiler::FrameProfiler>() {
        let total = started.elapsed().as_secs_f32() * 1000.0;
        let panels: f32 = parts.iter().map(|(_, ms)| ms).sum();
        parts.push(("Other (dock, theme, focus)", (total - panels).max(0.0)));
        p.record_editor_ui(total, &parts);
    }
}

fn ms_since(t: std::time::Instant) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0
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
        let started = std::time::Instant::now();
        match tab {
            EditorTab::Scene => viewport::scene_tab(ui, self.world, self.ui),
            EditorTab::Hierarchy => hierarchy::hierarchy_tab(ui, self.world, self.ui),
            EditorTab::Inspector => inspector::inspector_tab(ui, self.world, self.ui),
            EditorTab::Assets => assets::assets_tab(ui, self.world, self.ui),
            EditorTab::Console => console::console_tab(ui, self.world, self.ui),
            EditorTab::Systems => world_panels::systems_tab(ui, self.world, self.ui),
            EditorTab::Profiler => profiler::profiler_tab(ui, self.world, self.ui),
            EditorTab::PhysicsDebugger => physics_debugger::physics_debugger_tab(ui, self.world, self.ui),
            EditorTab::InputDebugger => input_debugger::input_debugger_tab(ui, self.world, self.ui),
            EditorTab::Code => code::code_tab(ui, self.world, self.ui),
            EditorTab::CodeMap => code_map::code_map_tab(ui, self.world, self.ui),
            EditorTab::ProjectSettings => project_settings_tab::project_settings_tab(ui, self.world, self.ui),
            EditorTab::Animator => animator_window::animator_tab(ui, self.world, self.ui),
            EditorTab::Animation => animation_window::animation_tab(ui, self.world, self.ui),
            EditorTab::ScatterBrush => scene_tools::scatter::window::scatter_tab(ui, self.world, self.ui),
            EditorTab::ShaderGraph => shader_graph_window::shader_graph_tab(ui, self.world, self.ui),
            EditorTab::AudioMixer => audio_mixer_window::audio_mixer_tab(ui, self.world, self.ui),
            EditorTab::Lighting => lighting_window::lighting_tab(ui, self.world, self.ui),
        }
        // A press in this panel gives it the keys F2 acts on (Unity's focused window).
        if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(ui.clip_rect()) {
            self.ui.key_focus = *tab;
        }
        self.ui.tab_ms.push((tab.name(), ms_since(started)));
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

/// Startup: take the Create menu entries the game's plugins registered (they
/// are all added while the app is built).
pub fn adopt_create_items(world: &mut World) {
    let items = world.get_resource::<editor_runtime::create_menu::CreateMenuItems>().map(|m| m.0.clone()).unwrap_or_default();
    world.resource_mut::<EditorUiState>().create_items = items;
}
