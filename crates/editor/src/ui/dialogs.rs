//! Modal dialogs: open / save scene, unsaved changes, build, project
//! settings, help, about.

use super::*;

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
        Dialog::NewGame { mut name, mut error } => {
            let mut confirmed = false;
            let m = egui::Modal::new(egui::Id::new("new_game")).show(ctx, |ui| {
                ui.heading("New Game Project");
                ui.label("A game with Rust code, made in the engine's games folder and opened here.");
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Name");
                    let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text("My Game").desired_width(280.0));
                    r.request_focus();
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        confirmed = true;
                    }
                });
                match crate::new_game::crate_name(&name) {
                    Ok(krate) if !name.trim().is_empty() => {
                        ui.weak(format!("games/{krate}/ (crate {krate}, a sample component and system, a player binary)"));
                    }
                    _ => {
                        ui.weak("Letters, digits, spaces, '-' and '_'.");
                    }
                }
                if !error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &error);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Create and Open").clicked() {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                });
            });
            if confirmed {
                match crate::project_ops::new_game(&name) {
                    Ok(dir) => {
                        s.queue(move |w| {
                            crate::state::set_status(w, format!("Created {}", dir.display()));
                            if let Err(e) = request_open_project(w, dir) {
                                crate::state::set_status(w, format!("Open Project failed: {e}"));
                            }
                        });
                        close = true;
                    }
                    Err(e) => s.dialog = Dialog::NewGame { name, error: e },
                }
            } else if m.should_close() {
                close = true;
            } else {
                error.truncate(400);
                s.dialog = Dialog::NewGame { name, error };
            }
        }
        Dialog::OpenProject { mut path, mut error } => {
            let open = world.resource::<EditorState>().mode.project_dir().map(|d| editor_runtime::project::absolute(d));
            let projects = crate::project_ops::known_projects();
            let mut chosen: Option<PathBuf> = None;
            let m = egui::Modal::new(egui::Id::new("open_project")).show(ctx, |ui| {
                ui.heading("Open Project");
                ui.label("This editor closes and starts again on the project.");
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (name, dir) in &projects {
                        let is_open = Some(dir) == open.as_ref();
                        let folder = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        let label = if is_open { format!("{name}   ({folder}, open)") } else { format!("{name}   ({folder})") };
                        if ui.add_enabled(!is_open, egui::Button::new(label)).on_hover_text(dir.display().to_string()).clicked() {
                            chosen = Some(dir.clone());
                        }
                    }
                });
                ui.separator();
                ui.label("Another folder (it holds project.ron):");
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut path).desired_width(360.0));
                    let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.button("Open").clicked() || entered) && !path.trim().is_empty() {
                        chosen = Some(PathBuf::from(path.trim()));
                    }
                });
                if !error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &error);
                }
                ui.add_space(4.0);
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
            });
            if let Some(dir) = chosen {
                let dir = editor_runtime::project::absolute(&dir);
                if !dir.join(editor_runtime::project::PROJECT_FILE).is_file() {
                    error = format!("{} has no {}: not a project folder.", dir.display(), editor_runtime::project::PROJECT_FILE);
                    s.dialog = Dialog::OpenProject { path, error };
                } else {
                    s.queue(move |w| {
                        if let Err(e) = request_open_project(w, dir) {
                            crate::state::set_status(w, format!("Open Project: {e}"));
                        }
                    });
                    close = true;
                }
            } else if m.should_close() {
                close = true;
            } else {
                s.dialog = Dialog::OpenProject { path, error };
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
                        PendingAfterConfirm::OpenProject(dir) => {
                            if let Err(e) = crate::project_ops::switch_project(w, &dir) {
                                crate::state::set_status(w, format!("Open Project failed: {e}"));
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
                ui.heading("Build Settings");
                if let Err(e) = scenes_in_build_ui(ui, world) {
                    status = format!("✖ {e}");
                }
                ui.separator();
                let dir = crate::project_ops::default_build_dir(world);
                if let Err(e) = build_options_ui(ui, world) {
                    status = format!("✖ {e}");
                }
                ui.separator();
                ui.label(format!("Output folder: {}", crate::project_ops::shown_in_project(world, &dir)));
                ui.horizontal(|ui| {
                    if ui.button("Build").clicked() {
                        status = match crate::project_ops::build_game(world, &dir) {
                            Ok(b) => format!(
                                "✔ Built: {} ({}; the list is in build_report.txt)",
                                crate::project_ops::shown_in_project(world, &b.exe),
                                b.plan.summary()
                            ),
                            Err(e) => format!("✖ {e}"),
                        };
                    }
                    if ui.button("Build and Run").clicked() {
                        status = match crate::project_ops::build_game(world, &dir) {
                            Ok(b) => match std::process::Command::new(&b.exe).current_dir(&dir).spawn() {
                                Ok(_) => format!(
                                    "✔ Running {} ({})",
                                    crate::project_ops::shown_in_project(world, &b.exe),
                                    b.plan.summary()
                                ),
                                Err(e) => format!("✖ built, but could not start: {e}"),
                            },
                            Err(e) => {
                                // Waiting for the player's own build: the game runs when it is done.
                                crate::game_build::run_when_built(world);
                                format!("✖ {e}")
                            }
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
        Dialog::DeleteAsset { rels, used_by, named_in } => {
            let mut confirmed = false;
            let m = egui::Modal::new(egui::Id::new("delete_asset")).show(ctx, |ui| {
                let list = |ui: &mut egui::Ui, items: &[String]| {
                    for item in items.iter().take(12) {
                        ui.label(format!("  • {item}"));
                    }
                    if items.len() > 12 {
                        ui.weak(format!("  … and {} more", items.len() - 12));
                    }
                };
                match rels.as_slice() {
                    [rel] => {
                        ui.heading(format!("Delete {rel}?"));
                    }
                    _ => {
                        ui.heading(format!("Delete {} items?", rels.len()));
                        list(ui, &rels);
                    }
                }
                if used_by.is_empty() {
                    ui.label("No scene, prefab or material in the project uses it.");
                } else {
                    ui.label("Used by (they will show it as Missing):");
                    list(ui, &used_by);
                }
                if !named_in.is_empty() {
                    ui.label("Named in code:");
                    list(ui, &named_in);
                }
                ui.weak("It is moved to .editor/deleted/ in the project folder, from where it can be put back.");
                ui.horizontal(|ui| {
                    if ui.button("Delete").clicked() {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if confirmed {
                let rels = rels.clone();
                s.queue(move |w| {
                    let mut deleted = Vec::new();
                    let mut errors = Vec::new();
                    for rel in &rels {
                        match crate::asset_ops::delete_asset(w, rel) {
                            Ok(dst) => deleted.push(format!("Deleted {rel} (kept in {})", dst.display())),
                            Err(e) => errors.push(e),
                        }
                    }
                    let msg = if rels.len() == 1 {
                        deleted.into_iter().chain(errors).next().unwrap_or_default()
                    } else {
                        let failed = errors.first().map(|e| format!("; {} failed: {e}", errors.len())).unwrap_or_default();
                        format!("Deleted {} of {} items (kept in .editor/deleted/){failed}", deleted.len(), rels.len())
                    };
                    crate::state::set_status(w, msg);
                });
                s.assets.invalidate();
                close = true;
            }
            close |= m.should_close();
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
                    // The Edit Mesh (ProBuilder) and Poly Shape tools' own keys.
                    for (k, v) in super::scene_tools::mesh_edit::KEY_HELP {
                        ui.strong(*k);
                        ui.label(*v);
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
pub(super) const HELP_LINES: &[(&str, &str)] = &[
    ("Right mouse + drag", "Look around (hold and use WASD/QE to fly, Shift = fast, wheel = speed)"),
    ("Alt + left drag", "Orbit around the pivot"),
    ("Middle drag", "Pan"),
    ("Mouse wheel", "Zoom"),
    ("2D (toolbar)", "2D Scene view: right / middle / Alt+left drag pans, wheel zooms toward the cursor"),
    ("Ctrl (while dragging)", "Snap"),
    ("Click / Ctrl+click", "Select / add to selection"),
    ("Assets: Ctrl+click / Shift+click", "Add a file or take it out / pick a range; a click on empty space deselects"),
    ("Ctrl+K: > o: a: c:", "Search only commands / objects / assets / code"),
    ("Code tab: click a line number / F9", "Script breakpoint on / off (stops while playing)"),
    ("Code tab: Ctrl+F / Ctrl+S", "Find in file / save the script, shader or RON file"),
];

/// Unity's Scenes In Build: index 0 is the startup scene (Player settings),
/// then the project's `build_scenes`; reordering and adding go through
/// `project_settings::apply` like any settings edit.
/// Strip Unused Assets and the always-included folders (project.ron's `build`).
fn build_options_ui(ui: &mut egui::Ui, world: &mut World) -> Result<(), String> {
    let (_, saved) = crate::project_settings::current(world)?;
    let mut c = saved.clone();
    ui.checkbox(&mut c.build.strip_unused_assets, "Strip unused assets").on_hover_text(
        "Ship only what the Scenes In Build use (followed through prefabs, materials, controllers, scripts ...) plus the always-included folders, like Unity. The build writes build_report.txt: every file, its size and what uses it.",
    );
    ui.add_enabled_ui(c.build.strip_unused_assets, |ui| {
        ui.horizontal(|ui| {
            ui.label("Always include folders:");
            // Typed text is kept until the field is left, then saved.
            let id = egui::Id::new("build_always_include");
            let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| c.build.always_include.join(", "));
            let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(200.0).hint_text("resources"));
            if r.changed() {
                ui.data_mut(|d| d.insert_temp(id, text.clone()));
            }
            if r.lost_focus() {
                c.build.always_include = text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                ui.data_mut(|d| d.remove::<String>(id));
            }
        })
        .response
        .on_hover_text("Folders under assets/ that always ship whole (Unity's Resources): files scripts load by names they compute. Comma separated.");
    });
    if !c.build.strip_unused_assets {
        ui.weak("The whole assets folder ships.");
    }
    if c != saved {
        crate::project_settings::apply(world, c)?;
    }
    Ok(())
}

fn scenes_in_build_ui(ui: &mut egui::Ui, world: &mut World) -> Result<(), String> {
    let (_, saved) = crate::project_settings::current(world)?;
    let open = world.resource::<crate::state::EditorState>().scene_asset_path();
    let mut c = saved.clone();
    ui.label(egui::RichText::new("Scenes In Build").strong())
        .on_hover_text("What scripts load by index: load_scene(1). Index 0 is the scene the game starts with.");
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_min_width(420.0);
        ui.horizontal(|ui| {
            ui.weak("0");
            ui.label(&c.startup_scene);
            ui.weak("(first: Player > Startup scene)");
        });
        let mut action: Option<(usize, &str)> = None;
        let n = c.build_scenes.len();
        for i in 0..n {
            ui.horizontal(|ui| {
                ui.weak(format!("{}", i + 1));
                ui.label(&c.build_scenes[i]);
                if ui.add_enabled(i > 0, egui::Button::new("Up").small()).clicked() {
                    action = Some((i, "up"));
                }
                if ui.add_enabled(i + 1 < n, egui::Button::new("Down").small()).clicked() {
                    action = Some((i, "down"));
                }
                if ui.small_button("Make First").on_hover_text("Start the game with this scene (index 0)").clicked() {
                    action = Some((i, "first"));
                }
                if ui.small_button("✖").on_hover_text("Leave it out of the build list").clicked() {
                    action = Some((i, "remove"));
                }
            });
        }
        match action {
            Some((i, "up")) => c.build_scenes.swap(i, i - 1),
            Some((i, "down")) => c.build_scenes.swap(i, i + 1),
            Some((i, "first")) => {
                let scene = c.build_scenes[i].clone();
                c.make_first(&scene);
            }
            Some((i, "remove")) => {
                c.build_scenes.remove(i);
            }
            _ => {}
        }
    });
    let can_add = open.as_ref().filter(|s| !c.scenes_in_build().contains(s));
    let add = ui
        .add_enabled(can_add.is_some(), egui::Button::new("Add Open Scene"))
        .on_disabled_hover_text("The open scene is in the list already, or not saved in assets/")
        .clicked();
    if add && let Some(s) = can_add {
        c.build_scenes.push(s.clone());
    }
    if c != saved {
        crate::project_settings::apply(world, c)?;
    }
    Ok(())
}
