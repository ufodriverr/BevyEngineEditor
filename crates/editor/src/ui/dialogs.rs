//! Modal dialogs: open / save scene, unsaved changes, build, project
//! settings, help, about.

use super::*;
use editor_runtime::project::ProjectConfig;

pub(super) fn dialogs(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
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
                            crate::playmode::exit_editor(w, AppExit::Success);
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
        Dialog::ProjectSettings(mut d) => {
            let m = egui::Modal::new(egui::Id::new("project_settings")).show(ctx, |ui| d.ui(ui, world));
            if m.should_close() || d.closed {
                close = true;
            } else {
                s.dialog = Dialog::ProjectSettings(d);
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

/// Window sizes offered under Project Settings ▸ Window size ▸ Presets.
const WINDOW_PRESETS: &[(u32, u32, &str)] = &[
    (1280, 720, "HD 16:9"),
    (1920, 1080, "Full HD 16:9"),
    (2560, 1440, "QHD 16:9"),
    (1024, 768, "4:3"),
    (800, 600, "4:3"),
    (720, 1280, "Portrait 9:16"),
    (1080, 1920, "Portrait Full HD"),
];

/// The Project Settings window: the settings being edited (applied with
/// Save through `project_settings::apply`), the scenes to pick from (listed
/// when it opens) and what is wrong with the draft (checked when it changes).
#[derive(Clone, Debug)]
pub struct SettingsDraft {
    config: ProjectConfig,
    scenes: Vec<String>,
    new_dir: String,
    status: String,
    checked: Option<(ProjectConfig, Vec<String>)>,
    pub closed: bool,
    pub category: SettingsCategory,
}

/// Unity's Project Settings categories (the ones this editor has).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsCategory {
    Player,
    Physics,
    Time,
    Audio,
    Editor,
}

impl SettingsCategory {
    pub const ALL: [SettingsCategory; 5] =
        [SettingsCategory::Player, SettingsCategory::Physics, SettingsCategory::Time, SettingsCategory::Audio, SettingsCategory::Editor];

    pub fn label(self) -> &'static str {
        match self {
            SettingsCategory::Player => "Player",
            SettingsCategory::Physics => "Physics",
            SettingsCategory::Time => "Time",
            SettingsCategory::Audio => "Audio",
            SettingsCategory::Editor => "Editor",
        }
    }

    fn about(self) -> &'static str {
        match self {
            SettingsCategory::Player => "The built game: its name, first scene and window.",
            SettingsCategory::Physics => "The physics world (avian3d) in Play and in the built game.",
            SettingsCategory::Time => "How time runs while the game plays.",
            SettingsCategory::Audio => "Sound for the whole game.",
            SettingsCategory::Editor => "How the editor works with this project's code.",
        }
    }
}

impl SettingsDraft {
    pub fn open(world: &World) -> Option<Self> {
        Self::open_at(world, SettingsCategory::Player)
    }

    /// Open on one category (e.g. Physics, from the Resources panel's Gravity).
    pub fn open_at(world: &World, category: SettingsCategory) -> Option<Self> {
        let (_, config) = crate::project_settings::current(world).ok()?;
        let scenes = crate::project_ops::list_scenes(world).into_iter().map(|(rel, _)| rel).collect();
        Some(Self { config, scenes, new_dir: String::new(), status: String::new(), checked: None, closed: false, category })
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui, world: &mut World) {
        let Ok((dir, saved)) = crate::project_settings::current(world) else {
            self.closed = true;
            return;
        };
        ui.heading("Project Settings");
        let file = dir.join(editor_runtime::project::PROJECT_FILE);
        ui.label(egui::RichText::new(file.display().to_string()).weak().small());
        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            // Unity's list of categories on the left.
            let list = ui
                .vertical(|ui| {
                    ui.set_width(110.0);
                    for category in SettingsCategory::ALL {
                        if ui.selectable_label(self.category == category, category.label()).clicked() {
                            self.category = category;
                        }
                    }
                })
                .response;
            ui.add_space(14.0);
            let page = ui
                .vertical(|ui| {
                    // One size for every category (the window doesn't jump).
                    ui.set_min_size(egui::vec2(470.0, 200.0));
                    ui.strong(self.category.label());
                    ui.weak(self.category.about());
                    ui.add_space(4.0);
                    self.category_ui(ui);
                })
                .response;
            // The line between them (a Separator here would take all the
            // height it can: in a modal that is unbounded).
            let x = list.rect.right() + 7.0;
            let bottom = list.rect.bottom().max(page.rect.bottom());
            ui.painter().vline(x, list.rect.top()..=bottom, ui.visuals().widgets.noninteractive.bg_stroke);
        });
        self.footer(ui, world, &dir, &saved, &file);
    }

    fn category_ui(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.config;
        egui::Grid::new(("project_settings_grid", self.category as u8)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| match self.category {
            SettingsCategory::Player => {
            ui.label("Name").on_hover_text("Shown in window titles");
            ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(280.0));
            ui.end_row();

            ui.label("Startup scene").on_hover_text("Opened by the built game, and by the editor on start");
            egui::ComboBox::from_id_salt("project_startup_scene").selected_text(c.startup_scene.as_str()).width(280.0).show_ui(ui, |ui| {
                for scene in &self.scenes {
                    ui.selectable_value(&mut c.startup_scene, scene.clone(), scene);
                }
            });
            ui.end_row();

            ui.label("Window size")
                .on_hover_text("The game's window: the Game view shows the game at this size and the built game opens at it");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut c.window_width).range(16..=16384).suffix(" px"));
                ui.label("×");
                ui.add(egui::DragValue::new(&mut c.window_height).range(16..=16384).suffix(" px"));
                ui.menu_button("Presets", |ui| {
                    for &(w, h, name) in WINDOW_PRESETS {
                        if ui.button(format!("{w} × {h}   {name}")).clicked() {
                            (c.window_width, c.window_height) = (w, h);
                            ui.close();
                        }
                    }
                });
            });
            ui.end_row();

            ui.label("Transparent window");
            ui.checkbox(&mut c.transparent_window, "").on_hover_text(
                "The built game's window is see-through where the game clears to a transparent color (the editor's window never is)",
            );
            ui.end_row();

            ui.label("VSync");
            ui.checkbox(&mut c.vsync, "").on_hover_text("The built game waits for the display between frames (no tearing; at most the display's rate)");
            ui.end_row();
            }
            SettingsCategory::Physics => {
                ui.label("Gravity").on_hover_text("m/s² on every rigid body (a body's gravity_scale multiplies it); Unity's default is (0, -9.81, 0)");
                ui.horizontal(|ui| {
                    for (axis, v) in ["X", "Y", "Z"].into_iter().zip(c.physics.gravity.iter_mut()) {
                        ui.label(axis);
                        ui.add(egui::DragValue::new(v).speed(0.05).max_decimals(3));
                    }
                    if ui.small_button("Reset").on_hover_text("(0, -9.81, 0)").clicked() {
                        c.physics.gravity = [0.0, -9.81, 0.0];
                    }
                });
                ui.end_row();
            }
            SettingsCategory::Time => {
                ui.label("Fixed Timestep").on_hover_text(
                    "Seconds per physics step and FixedUpdate run; smaller is smoother and costs more (Bevy's default 1/64 s)",
                );
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut c.time.fixed_timestep).speed(0.0005).range(0.001..=0.5).max_decimals(5).suffix(" s"));
                    ui.weak(format!("{:.0} steps a second", 1.0 / c.time.fixed_timestep.max(0.001)));
                });
                ui.end_row();
                ui.label("Time Scale").on_hover_text("The game's speed while playing: 1 = normal, 0.5 = slow motion, 0 = frozen");
                ui.add(egui::Slider::new(&mut c.time.time_scale, 0.0..=4.0).max_decimals(2));
                ui.end_row();
            }
            SettingsCategory::Audio => {
                ui.label("Global Volume").on_hover_text("Every sound's volume (sounds take it when they start)");
                ui.add(egui::Slider::new(&mut c.audio.volume, 0.0..=1.0).max_decimals(2));
                ui.end_row();
            }
            SettingsCategory::Editor => {
            ui.label("Source folders").on_hover_text(
                "More code folders indexed with the project (Code tab, Code Map, Ctrl+K): absolute, or relative to the project folder",
            );
            ui.vertical(|ui| {
                let mut remove = None;
                for (i, d) in c.source_dirs.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(d);
                        if ui.small_button("✖").on_hover_text("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    c.source_dirs.remove(i);
                }
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.new_dir).hint_text("folder").desired_width(200.0));
                    if ui.add_enabled(!self.new_dir.trim().is_empty(), egui::Button::new("Add")).clicked() {
                        c.source_dirs.push(std::mem::take(&mut self.new_dir).trim().to_string());
                    }
                });
            });
            ui.end_row();
            }
        });
    }

    fn footer(&mut self, ui: &mut egui::Ui, world: &mut World, dir: &std::path::Path, saved: &ProjectConfig, file: &std::path::Path) {

        // The file system is asked only when the draft changes.
        if self.checked.as_ref().is_none_or(|(for_config, _)| *for_config != self.config) {
            self.checked = Some((self.config.clone(), crate::project_settings::check(dir, &self.config)));
        }
        let problems = self.checked.as_ref().map(|(_, p)| p.clone()).unwrap_or_default();
        let changed = crate::project_settings::changed_fields(saved, &self.config);
        ui.separator();
        for p in &problems {
            ui.colored_label(ui.visuals().error_fg_color, format!("✖ {p}"));
        }
        ui.horizontal(|ui| {
            let can_save = problems.is_empty() && !changed.is_empty();
            if ui.add_enabled(can_save, egui::Button::new("Save")).on_hover_text("Write project.ron and use it now").clicked() {
                self.status = match crate::project_settings::apply(world, self.config.clone()) {
                    Ok(changed) => {
                        let mut msg = format!("✔ Saved: {}", changed.join(", "));
                        for note in crate::project_settings::notes(&changed, &self.config) {
                            msg.push_str("\n");
                            msg.push_str(&note);
                        }
                        msg
                    }
                    Err(e) => format!("✖ {e}"),
                };
            }
            if ui.add_enabled(!changed.is_empty(), egui::Button::new("Revert")).clicked() {
                self.config = saved.clone();
                self.status.clear();
            }
            if ui.button("Edit project.ron").on_hover_text("Open the file in the Code tab (saving it there applies it too)").clicked() {
                crate::ui::code::request_open(world, file.to_path_buf(), 0);
                self.closed = true;
            }
            let close = ui.button("Close");
            let close = if changed.is_empty() { close } else { close.on_hover_text("Unsaved changes are dropped") };
            if close.clicked() {
                self.closed = true;
            }
        });
        if !changed.is_empty() {
            ui.label(egui::RichText::new(format!("Unsaved: {}", changed.join(", "))).weak());
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
    }
}

/// Mouse controls and panel-local keys (the editor's commands come from `commands::COMMANDS`).
pub(super) const HELP_LINES: &[(&str, &str)] = &[
    ("Right mouse + drag", "Look around (hold and use WASD/QE to fly, Shift = fast, wheel = speed)"),
    ("Alt + left drag", "Orbit around the pivot"),
    ("Middle drag", "Pan"),
    ("Mouse wheel", "Zoom"),
    ("2D (toolbar)", "2D Scene view: right / middle / Alt+left drag pans, wheel zooms toward the cursor"),
    ("Ctrl (while dragging)", "Snap"),
    ("Click / Ctrl+click", "Select / add to selection"),
    ("Ctrl+K: > o: a: c:", "Search only commands / objects / assets / code"),
    ("Code tab: click a line number / F9", "Script breakpoint on / off (stops while playing)"),
    ("Code tab: Ctrl+F / Ctrl+S", "Find in file / save the script, shader or RON file"),
];
