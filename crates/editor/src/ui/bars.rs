//! The menu bar, toolbar (tools, Play / Pause / Step, Scene / Game view) and
//! status bar.

use super::*;

pub(super) fn menu_bar(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    use commands::{Cmd, menu_item};
    let standalone = world.resource::<EditorState>().mode.is_standalone();

    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button("File", |ui| {
            if standalone {
                for cmd in [Cmd::NewScene, Cmd::OpenScene, Cmd::Save, Cmd::SaveAs] {
                    menu_item(ui, world, s, cmd);
                }
                ui.separator();
                // Unity's File > New Project… / Open Project…: both go to the Project Hub.
                for cmd in [Cmd::NewProject, Cmd::OpenProject] {
                    menu_item(ui, world, s, cmd);
                }
                ui.separator();
                for cmd in [Cmd::SetStartupScene, Cmd::RecompileGame, Cmd::RecompileGameClean, Cmd::BuildGame, Cmd::OpenProjectFolder] {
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
            ui.separator();
            if standalone {
                menu_item(ui, world, s, Cmd::ProjectSettings);
            }
            // The user's own settings (also attached to a game: the external editor).
            menu_item(ui, world, s, Cmd::Preferences);
            if standalone {
                menu_item(ui, world, s, Cmd::ClearPlayerPrefs);
            }
        });
        if standalone {
            ui.menu_button("Assets", |ui| {
                menu_item(ui, world, s, Cmd::OpenRustProject);
            });
        }
        if standalone {
            ui.menu_button("GameObject", |ui| {
                create_menu(ui, s, None);
                // One ProBuilder menu: shapes and editing, then the Boolean tool.
                ui.menu_button("ProBuilder", |ui| {
                    scene_tools::mesh_edit::probuilder_menu(ui, world, s);
                    ui.separator();
                    super::mesh_boolean::boolean_menu(ui, world, s);
                });
                ui.separator();
                for cmd in [Cmd::AlignWithView, Cmd::MoveToView] {
                    menu_item(ui, world, s, cmd);
                }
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
                EditorTab::Profiler,
                EditorTab::PhysicsDebugger,
                EditorTab::InputDebugger,
                EditorTab::Code,
                EditorTab::CodeMap,
                EditorTab::Animator,
                EditorTab::Animation,
                EditorTab::ScatterBrush,
                EditorTab::ShaderGraph,
            ] {
                // (The panel's own title and icon, not the command's.)
                if ui.button(tab.title()).clicked() {
                    commands::run(world, s, Cmd::Panel(tab));
                }
            }
            // Unity's Window > Audio > Audio Mixer.
            ui.menu_button("Audio", |ui| {
                if ui.button(EditorTab::AudioMixer.title()).clicked() {
                    commands::run(world, s, Cmd::Panel(EditorTab::AudioMixer));
                    ui.close();
                }
            });
            // Unity's Window > Rendering > Lighting.
            ui.menu_button("Rendering", |ui| {
                if ui.button(EditorTab::Lighting.title()).clicked() {
                    commands::run(world, s, Cmd::Panel(EditorTab::Lighting));
                    ui.close();
                }
            });
            // Unity's Window > General > Recorder: the editor window to a video.
            ui.menu_button("General", |ui| {
                let recording = crate::recorder::is_recording(world);
                let label = if recording { "Stop Recording" } else { "Start Recording" };
                if ui.button(label).on_hover_text("Record the editor window to an .mp4 in <project>/recordings (needs ffmpeg)").clicked() {
                    let result = if recording {
                        crate::recorder::stop(world)
                    } else {
                        let settings = crate::recorder::default_settings(world);
                        crate::recorder::start(world, settings)
                    };
                    if let Err(e) = result {
                        error!("Recorder: {e}");
                    }
                    ui.close();
                }
            });
            // ProBuilder's UV window (a floating window, like Mesh Boolean).
            if ui.button("UV Editor").on_hover_text("UVs of the faces selected with Edit Mesh, over their texture").clicked() {
                super::uv_editor::open(world);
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
            crate::navmesh_ops::ai_menu(ui, world);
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

/// "Show Physics Colliders" (the Physics Debugger's main switch; hidden
/// when the physics plugin, which adds the settings, isn't there).
pub(super) fn physics_colliders_checkbox(ui: &mut egui::Ui, world: &mut World) {
    use editor_runtime::physics_debug::PhysicsDebugSettings;
    let Some(mut show) = world.get_resource::<PhysicsDebugSettings>().map(|s| s.show_colliders) else { return };
    if ui.checkbox(&mut show, "Show Physics Colliders").changed() {
        world.resource_mut::<PhysicsDebugSettings>().show_colliders = show;
    }
}

/// The Create menu's Light submenu (registered entries with this menu join it).
const LIGHT_MENU: &str = "Light";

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
        // A terrain and its new data file in assets/terrains/ (terrain_ops.rs).
        if ui.button("Terrain").clicked() {
            s.queue(move |w| crate::terrain_ops::create_from_menu(w, parent));
        }
    });
    ui.menu_button("2D Object", |ui| {
        item(ui, s, "Sprite", SpawnKind::Sprite(String::new()));
        item(ui, s, "Camera 2D", SpawnKind::Camera2d);
    });
    ui.menu_button("Spline", |ui| super::scene_tools::spline::create_menu(ui, s, parent));
    // Submenus the game's plugins add (UI…).
    let registered = s.create_items.clone();
    let mut menus: Vec<&'static str> = Vec::new();
    for i in &registered {
        // ("Light" entries join the Light submenu below.)
        if !menus.contains(&i.menu) && i.menu != LIGHT_MENU {
            menus.push(i.menu);
        }
    }
    let entry = |ui: &mut egui::Ui, s: &mut EditorUiState, i: editor_runtime::create_menu::CreateMenuItem, label: &str| {
        if ui.button(label).clicked() {
            s.queue(move |w| {
                // Like Unity: a new UI object goes under the selected one.
                let context = parent.or_else(|| w.resource::<Selection>().primary());
                let e = ops::spawn_menu_item(w, i, context);
                w.resource_mut::<Selection>().set(e);
                crate::history::commit(w, "Create");
            });
        }
    };
    for menu in menus {
        ui.menu_button(menu, |ui| {
            // A label "Group/Entry" goes into the submenu Group (Effects ▸ Particle Presets ▸ Fire).
            let mut groups: Vec<&'static str> = Vec::new();
            for i in registered.iter().filter(|i| i.menu == menu).copied() {
                match i.label.split_once('/') {
                    Some((group, _)) => {
                        if !groups.contains(&group) {
                            groups.push(group);
                            ui.menu_button(group, |ui| {
                                for g in registered.iter().filter(|g| g.menu == menu).copied() {
                                    if let Some((gg, label)) = g.label.split_once('/')
                                        && gg == group
                                    {
                                        entry(ui, s, g, label);
                                    }
                                }
                            });
                        }
                    }
                    None => entry(ui, s, i, i.label),
                }
            }
        });
    }
    ui.menu_button(LIGHT_MENU, |ui| {
        item(ui, s, "Directional Light", SpawnKind::DirectionalLight);
        item(ui, s, "Point Light", SpawnKind::PointLight);
        item(ui, s, "Spot Light", SpawnKind::SpotLight);
        // Reflection Probe (editor_runtime::lighting) and other plugins' lights.
        for i in registered.iter().filter(|i| i.menu == LIGHT_MENU).copied() {
            entry(ui, s, i, i.label);
        }
    });
    item(ui, s, "Camera", SpawnKind::Camera);
    item(ui, s, "Environment", SpawnKind::Environment);
}

pub(super) fn toolbar(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    // (The move / rotate / scale tools, Pivot / Center, Global / Local, snapping
    // and 2D are in the Scene view's own bar, as in Unity.)
    ui.horizontal(|ui| {
        // Play controls in the middle.
        let running = playmode::is_running(world);
        let sim = playmode::sim_state(world);
        ui.add_space((ui.available_width() / 2.0 - 160.0).max(8.0));
        let playing_color = egui::Color32::from_rgb(70, 130, 200);
        if standalone {
            let play_active = sim != SimulationState::Editing;
            // Like Unity: no Play while the game code doesn't compile. The
            // button looks disabled and says why; a click (or Ctrl+P) still
            // goes to Play / Stop, which refuses with the same text in the
            // status bar.
            let refused = if play_active { None } else { crate::game_build::can_play(world).err() };
            let mut text = egui::RichText::new(if play_active { "⏹ Stop" } else { "▶ Play" });
            if refused.is_some() {
                text = text.color(ui.visuals().weak_text_color());
            }
            let play = egui::Button::new(text)
                .fill(if play_active { playing_color } else { ui.visuals().widgets.inactive.bg_fill });
            let ctx = ui.ctx().clone();
            let tip = refused.unwrap_or_else(|| commands::tip(&ctx, commands::Cmd::PlayStop));
            if ui.add(play).on_hover_text(tip).clicked() {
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
        let view = world.resource::<EditorState>().view;
        if ui.selectable_label(view == ViewMode::Scene, "Scene view").on_hover_text("Free editor camera").clicked() {
            super::set_view(world, ViewMode::Scene);
        }
        if ui.selectable_label(view == ViewMode::Game, "Game view").on_hover_text("The game's own camera").clicked() {
            super::set_view(world, ViewMode::Game);
        }
        recompile_button(ui, world, s);
    });
}

const CODE_ERROR: egui::Color32 = egui::Color32::from_rgb(235, 100, 100);
const CODE_CHANGED: egui::Color32 = egui::Color32::from_rgb(230, 190, 80);

/// The toolbar's Recompile button (Unreal's Compile): the project's scripts
/// compile when it is pressed (or Ctrl+R), not while they are being written.
/// It also says where the code stands: lit when a script changed since the
/// editor loaded its code, the time while cargo runs, red after a build
/// that failed. Not there for a project without code.
fn recompile_button(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    use crate::game_build::{self, CodeState, GameCode};
    if !commands::enabled(world, commands::Cmd::RecompileGame) {
        return;
    }
    let state = world.resource::<GameCode>().state().clone();
    ui.separator();
    match &state {
        CodeState::Compiling => {
            let seconds = game_build::compile_seconds(world).unwrap_or(0);
            ui.add(egui::Spinner::new().size(14.0));
            ui.label(format!("Compiling {}:{:02}", seconds / 60, seconds % 60))
                .on_hover_text("Your scripts are compiling. The editor reloads with the new code when it is done.");
            return;
        }
        CodeState::Compiled => {
            ui.label("⟳ Reloading…")
                .on_hover_text("The new code is compiled: the editor restarts with it, where you were (unsaved changes included).");
            return;
        }
        _ => {}
    }
    let key = commands::key_text(ui.ctx(), commands::Cmd::RecompileGame).unwrap_or_default();
    let label = "⟳ Recompile";
    let (button, hover) = match &state {
        CodeState::Changed => (
            egui::Button::new(egui::RichText::new(label).strong().color(egui::Color32::BLACK)).fill(CODE_CHANGED),
            format!("Your scripts changed since the editor loaded them. Click to compile them ({key}): the editor reloads with the new code."),
        ),
        CodeState::Failed { message, .. } => (
            egui::Button::new(egui::RichText::new(label).strong().color(egui::Color32::WHITE)).fill(egui::Color32::from_rgb(150, 55, 55)),
            format!("The last compile failed: {message}\nFix the errors (they are in the Console), then click to compile again ({key})."),
        ),
        _ => (
            egui::Button::new(label),
            format!("The editor runs your scripts as they are on disk. After you change a script, click here ({key}) to compile it and reload."),
        ),
    };
    // A restart would end the game.
    let playing = playmode::sim_state(world) != SimulationState::Editing;
    let pressed = ui
        .add_enabled(!playing, button)
        .on_hover_text(hover)
        .on_disabled_hover_text("Stop Play first: the editor restarts with the new code.")
        .clicked();
    match &state {
        CodeState::Changed => {
            ui.label(egui::RichText::new("scripts changed").color(CODE_CHANGED));
        }
        CodeState::Failed { .. } => {
            let text = match game_build::compile_error_count(world) {
                Some(n) => format!("⛔ {n} error{}", if n == 1 { "" } else { "s" }),
                None => "⛔ failed".to_string(),
            };
            let errors = egui::Label::new(egui::RichText::new(text).color(CODE_ERROR)).sense(egui::Sense::click());
            if ui.add(errors).on_hover_text("Click to show the Console.").clicked() {
                s.open_tab(EditorTab::Console);
            }
        }
        _ => {}
    }
    if pressed {
        commands::run(world, s, commands::Cmd::RecompileGame);
    }
}

/// The game code's state at the right end of the status bar, read from
/// `game_build` as it is drawn (Unity's spinner while scripts compile, the
/// red error count that opens the Console).
fn compile_indicator(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    use crate::game_build::{self, CodeState, GameCode};
    const ERROR: egui::Color32 = CODE_ERROR;
    const CHANGED: egui::Color32 = CODE_CHANGED;
    let state = world.resource::<GameCode>().state().clone();
    // (Right to left: the first widget is the rightmost.)
    match state {
        CodeState::NoCode => return,
        // The start-up check: this editor's code is what runs; nothing to show unless it finds a change.
        CodeState::UpToDate | CodeState::Checking => {
            ui.weak("✔").on_hover_text("The game code is compiled and loaded");
        }
        CodeState::Compiling => {
            let seconds = game_build::compile_seconds(world).unwrap_or(0);
            let crates = game_build::compiled_crates(world).unwrap_or(0);
            let errors = game_build::compile_error_count(world).unwrap_or(0);
            let text = if errors > 0 {
                egui::RichText::new(format!("Compiling… {seconds} s ({errors} error{})", if errors == 1 { "" } else { "s" }))
                    .color(ERROR)
            } else {
                egui::RichText::new(format!("Compiling… {seconds} s"))
            };
            let hover = format!(
                "cargo is building the game code ({crates} crates so far). The editor reloads with it when it is done; Play waits until then."
            );
            // The spinner in the corner, like Unity's.
            ui.add(egui::Spinner::new().size(12.0)).on_hover_text(hover.clone());
            ui.label(text).on_hover_text(hover);
        }
        CodeState::Changed => {
            let playing = playmode::sim_state(world) != SimulationState::Editing;
            let auto = world.resource::<GameCode>().auto_recompile;
            let hover = match (playing, auto) {
                (true, true) => "The game code changed: it compiles when Play stops".to_string(),
                (true, false) => "The game code changed: stop Play, then press Recompile".to_string(),
                (false, _) => format!(
                    "The game code changed. Click (or Recompile in the toolbar, {}) to compile it; the editor reloads with it.",
                    commands::key_text(ui.ctx(), commands::Cmd::RecompileGame).unwrap_or_default()
                ),
            };
            let label = egui::Label::new(egui::RichText::new("Code changed").color(CHANGED)).sense(egui::Sense::click());
            if ui.add(label).on_hover_text(hover).clicked() && !playing {
                commands::run(world, s, commands::Cmd::RecompileGame);
            }
        }
        CodeState::Compiled => {
            ui.label("⟳ Reloading when you return").on_hover_text(
                "New game code is compiled: the editor restarts with it when its window has the focus (where you were, unsaved changes included)",
            );
        }
        CodeState::Failed { message, .. } => {
            let text = match game_build::compile_error_count(world) {
                Some(n) => format!("⛔ {n} compile error{}", if n == 1 { "" } else { "s" }),
                None => "⛔ Compile failed".to_string(),
            };
            let label = egui::Label::new(egui::RichText::new(text).color(ERROR)).sense(egui::Sense::click());
            let hover = format!("{message}\nAll compile errors have to be fixed before Play. Click to show the Console.");
            if ui.add(label).on_hover_text(hover).clicked() {
                s.open_tab(EditorTab::Console);
            }
        }
    }
    ui.separator();
}

pub(super) fn status_bar(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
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
            compile_indicator(ui, world, s);
            ui.weak(format!("{fps:.0} FPS"));
            ui.separator();
            ui.weak(format!("{entity_count} entities"));
            ui.separator();
            if let Some(port) = port {
                ui.label(egui::RichText::new(format!("⏺ LLM API :{port}")).color(egui::Color32::from_rgb(120, 200, 140)))
                    .on_hover_text(format!("Bevy Remote Protocol at http://127.0.0.1:{port} — see Help › About / LLM Control"));
                ui.separator();
            }
            if world.resource::<EditorState>().mode.is_standalone() {
                ui.weak(format!("{scene}{}", if dirty { " *" } else { "" }));
            }
        });
    });
}
