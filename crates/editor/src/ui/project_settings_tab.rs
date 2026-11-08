//! Project Settings as a dock tab, like Unity's (Edit ▸ Project Settings; the
//! owner keeps it next to the Inspector): the categories on the left, the
//! chosen category's settings on the right.
//!
//! As in Unity there is no Save button: an edit applies when it is finished
//! (a drag let go, a text field left or Enter, a click) through
//! `project_settings::apply`, which checks it, writes project.ron and makes
//! the editor use it. An edit with a problem stays shown, with the problem,
//! and is written once it is fixed (or dropped with Revert). Between edits
//! the tab shows the saved settings themselves, so a change from the API or
//! another program shows at once.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::project::ProjectConfig;

use super::{EditorTab, EditorUiState};

/// Window sizes offered under Player ▸ Window size ▸ Presets.
const WINDOW_PRESETS: &[(u32, u32, &str)] = &[
    (1280, 720, "HD 16:9"),
    (1920, 1080, "Full HD 16:9"),
    (2560, 1440, "QHD 16:9"),
    (1024, 768, "4:3"),
    (800, 600, "4:3"),
    (720, 1280, "Portrait 9:16"),
    (1080, 1920, "Portrait Full HD"),
];

/// Unity's Project Settings categories (the ones this editor has).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsCategory {
    #[default]
    Player,
    Quality,
    Input,
    Physics,
    Tags,
    Time,
    Audio,
    Editor,
}

impl SettingsCategory {
    pub const ALL: [SettingsCategory; 8] = [
        SettingsCategory::Player,
        SettingsCategory::Quality,
        SettingsCategory::Input,
        SettingsCategory::Physics,
        SettingsCategory::Tags,
        SettingsCategory::Time,
        SettingsCategory::Audio,
        SettingsCategory::Editor,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsCategory::Player => "Player",
            SettingsCategory::Quality => "Quality",
            SettingsCategory::Input => "Input",
            SettingsCategory::Tags => "Tags",
            SettingsCategory::Physics => "Physics",
            SettingsCategory::Time => "Time",
            SettingsCategory::Audio => "Audio",
            SettingsCategory::Editor => "Editor",
        }
    }

    fn about(self) -> &'static str {
        match self {
            SettingsCategory::Player => "The built game: its name, first scene and window.",
            SettingsCategory::Quality => "How detailed shadows are, in the editor's views and the built game. (Anti-aliasing is per camera: CameraEffects > MSAA, or the Fxaa / Smaa components.)",
            SettingsCategory::Input => "Named actions (Move, Jump…) and the keys, mouse and gamepad controls that drive them.",
            SettingsCategory::Tags => "Labels objects carry (the Inspector's Tag) that scripts find them by.",
            SettingsCategory::Physics => "The physics world (avian3d) in Play and in the built game.",
            SettingsCategory::Time => "How time runs while the game plays.",
            SettingsCategory::Audio => "Sound for the whole game.",
            SettingsCategory::Editor => "How the editor works with this project's code.",
        }
    }
}

#[derive(Default)]
pub struct ProjectSettingsTab {
    pub category: SettingsCategory,
    /// An edit with a problem, kept until it is fixed or reverted (no copy
    /// otherwise: the tab shows the saved settings).
    pending: Option<ProjectConfig>,
    problems: Vec<String>,
    /// What the last applied edit did.
    status: String,
    /// The scenes to pick the startup scene from (listed when the tab opens).
    scenes: Option<Vec<String>>,
    new_dir: String,
    input: super::input_settings::InputPage,
}

/// Show the tab (next to the Inspector, like Unity's), on `category` (None:
/// where it was).
pub fn open(s: &mut EditorUiState, world: &World, category: Option<SettingsCategory>) {
    if let Some(c) = category {
        s.project_settings.category = c;
    }
    s.project_settings.scenes = Some(list_scenes(world));
    s.open_tab(EditorTab::ProjectSettings);
}

fn list_scenes(world: &World) -> Vec<String> {
    crate::project_ops::list_scenes(world).into_iter().map(|(rel, _)| rel).collect()
}

/// A finished edit: a drag let go, a text field left (or Enter), a click.
pub(super) fn finished(r: &egui::Response) -> bool {
    r.drag_stopped() || r.lost_focus() || (r.changed() && !r.dragged() && !r.has_focus())
}

pub fn project_settings_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let Ok((dir, saved)) = crate::project_settings::current(world) else {
        ui.weak("Project Settings belong to a project: start the editor with --project <folder>.");
        return;
    };
    let st = &mut s.project_settings;
    if st.scenes.is_none() {
        // Restored with the layout: list them once.
        st.scenes = Some(list_scenes(world));
    }
    let file = dir.join(editor_runtime::project::PROJECT_FILE);
    let mut shown = st.pending.clone().unwrap_or_else(|| saved.clone());
    let mut commit = false;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            // Unity's list of categories on the left.
            let list = ui
                .vertical(|ui| {
                    ui.set_width(96.0);
                    for category in SettingsCategory::ALL {
                        if ui.selectable_label(st.category == category, category.label()).clicked() {
                            st.category = category;
                        }
                    }
                })
                .response;
            ui.add_space(12.0);
            let page = ui
                .vertical(|ui| {
                    ui.strong(st.category.label());
                    ui.weak(st.category.about());
                    ui.add_space(4.0);
                    commit |= match st.category {
                        SettingsCategory::Input => super::input_settings::input_ui(ui, world, &mut st.input, &mut shown.input),
                        _ => category_ui(ui, st, &mut shown),
                    };
                })
                .response;
            // The line between them (a Separator would take all the height it
            // can, and a scroll area's is unbounded).
            let x = list.rect.right() + 6.0;
            let bottom = list.rect.bottom().max(page.rect.bottom());
            ui.painter().vline(x, list.rect.top()..=bottom, ui.visuals().widgets.noninteractive.bg_stroke);
        });
        ui.separator();
        if commit {
            match crate::project_settings::apply(world, shown.clone()) {
                Ok(changed) => {
                    st.pending = None;
                    st.problems.clear();
                    let notes = crate::project_settings::notes(&changed, &shown);
                    st.status = if changed.is_empty() {
                        String::new()
                    } else {
                        format!("✔ Saved {}. {}", changed.join(", "), notes.join(" "))
                    };
                }
                Err(e) => {
                    st.problems = e.split("; ").map(str::to_string).collect();
                    st.pending = Some(shown);
                    st.status.clear();
                }
            }
        }
        for p in &st.problems {
            ui.colored_label(ui.visuals().error_fg_color, format!("✖ {p} (not saved)"));
        }
        if !st.status.is_empty() {
            ui.weak(&st.status);
        }
        ui.horizontal(|ui| {
            if st.pending.is_some() && ui.button("Revert").on_hover_text("Drop the edit that has a problem").clicked() {
                st.pending = None;
                st.problems.clear();
            }
            if ui.button("Edit project.ron").on_hover_text("Open the file in the Code tab (saving it there applies it too)").clicked() {
                crate::ui::code::request_open(world, file.clone(), 0);
            }
        });
        ui.label(egui::RichText::new(file.display().to_string()).weak().small());
    });
}

/// Unity's Layer Collision Matrix: a triangle of boxes, one per layer pair
/// (a column's number is its layer's; hover for the name).
fn collision_matrix(ui: &mut egui::Ui, p: &mut editor_runtime::project::PhysicsSettings) -> bool {
    let mut done = false;
    let names = p.layers.clone();
    let n = names.len();
    egui::Grid::new("layer_collision_matrix").spacing([2.0, 2.0]).show(ui, |ui| {
        ui.label("");
        for j in (0..n).rev() {
            ui.weak(format!("{j}")).on_hover_text(&names[j]);
        }
        ui.end_row();
        for i in 0..n {
            ui.label(&names[i]);
            for j in (0..n).rev() {
                if j < i {
                    ui.label("");
                    continue;
                }
                let mut on = p.collides(&names[i], &names[j]);
                if ui.checkbox(&mut on, "").on_hover_text(format!("{} × {}", names[i], names[j])).changed() {
                    p.set_collides(&names[i], &names[j], on);
                    done = true;
                }
            }
            ui.end_row();
        }
    });
    done
}

/// The chosen category's settings, edited in `c`. Returns whether an edit
/// finished this frame (then it is applied).
fn category_ui(ui: &mut egui::Ui, st: &mut ProjectSettingsTab, c: &mut ProjectConfig) -> bool {
    let mut done = false;
    let wide = ui.available_width().clamp(120.0, 280.0);
    egui::Grid::new(("project_settings_grid", st.category as u8)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| match st.category {
        SettingsCategory::Player => {
            ui.label("Name").on_hover_text("Shown in window titles");
            done |= finished(&ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(wide)));
            ui.end_row();

            ui.label("Startup scene").on_hover_text("Opened by the built game, and by the editor on start");
            egui::ComboBox::from_id_salt("project_startup_scene").selected_text(c.startup_scene.as_str()).width(wide).show_ui(ui, |ui| {
                for scene in st.scenes.iter().flatten() {
                    done |= finished(&ui.selectable_value(&mut c.startup_scene, scene.clone(), scene));
                }
            });
            ui.end_row();

            ui.label("Window size")
                .on_hover_text("The game's window: the Game view shows the game at this size and the built game opens at it");
            ui.horizontal_wrapped(|ui| {
                done |= finished(&ui.add(egui::DragValue::new(&mut c.window_width).range(16..=16384).suffix(" px")));
                ui.label("×");
                done |= finished(&ui.add(egui::DragValue::new(&mut c.window_height).range(16..=16384).suffix(" px")));
                ui.menu_button("Presets", |ui| {
                    for &(w, h, name) in WINDOW_PRESETS {
                        if ui.button(format!("{w} × {h}   {name}")).clicked() {
                            (c.window_width, c.window_height) = (w, h);
                            done = true;
                            ui.close();
                        }
                    }
                });
            });
            ui.end_row();

            ui.label("Transparent window");
            done |= finished(&ui.checkbox(&mut c.transparent_window, "").on_hover_text(
                "The built game's window is see-through where the game clears to a transparent color (the editor's window never is)",
            ));
            ui.end_row();

            ui.label("VSync");
            done |= finished(
                &ui.checkbox(&mut c.vsync, "")
                    .on_hover_text("The built game waits for the display between frames (no tearing; at most the display's rate)"),
            );
            ui.end_row();
        }
        SettingsCategory::Physics => {
            // Right-click the label to reset (the row stays one line in a narrow dock).
            ui.label("Gravity")
                .on_hover_text("m/s² on every rigid body (a body's gravity_scale multiplies it); Unity's default is (0, -9.81, 0). Right-click to reset.")
                .context_menu(|ui| {
                    if ui.button("Reset to (0, -9.81, 0)").clicked() {
                        c.physics.gravity = [0.0, -9.81, 0.0];
                        done = true;
                        ui.close();
                    }
                });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (axis, v) in ["X", "Y", "Z"].into_iter().zip(c.physics.gravity.iter_mut()) {
                    ui.label(axis);
                    done |= finished(&ui.add(egui::DragValue::new(v).speed(0.05).max_decimals(3)));
                }
            });
            ui.end_row();
        }
        SettingsCategory::Time => {
            ui.label("Fixed Timestep").on_hover_text(
                "Seconds per physics step and FixedUpdate run; smaller is smoother and costs more (Bevy's default 1/64 s)",
            );
            ui.horizontal_wrapped(|ui| {
                done |= finished(
                    &ui.add(egui::DragValue::new(&mut c.time.fixed_timestep).speed(0.0005).range(0.001..=0.5).max_decimals(5).suffix(" s")),
                );
                ui.weak(format!("{:.0} steps a second", 1.0 / c.time.fixed_timestep.max(0.001)));
            });
            ui.end_row();
            ui.label("Time Scale").on_hover_text("The game's speed while playing: 1 = normal, 0.5 = slow motion, 0 = frozen");
            done |= finished(&ui.add(egui::Slider::new(&mut c.time.time_scale, 0.0..=4.0).max_decimals(2)));
            ui.end_row();
        }
        SettingsCategory::Quality => {
            use editor_runtime::quality::{QualitySettings, ShadowResolution};
            let q = &mut c.quality;
            ui.label("Shadow Resolution").on_hover_text("Shadow map size: sharper shadow edges, more GPU memory (point and spot lights use half)");
            egui::ComboBox::from_id_salt("quality_shadow_resolution").selected_text(q.shadow_resolution.label()).show_ui(ui, |ui| {
                for r in ShadowResolution::ALL {
                    done |= ui.selectable_value(&mut q.shadow_resolution, r, r.label()).clicked();
                }
            });
            ui.end_row();
            ui.label("Shadow Distance").on_hover_text("How far from the camera directional lights cast shadows (Unity's default 150 m); shorter = sharper near shadows");
            done |= finished(&ui.add(
                egui::DragValue::new(&mut q.shadow_distance)
                    .speed(1.0)
                    .range(QualitySettings::MIN_SHADOW_DISTANCE..=QualitySettings::MAX_SHADOW_DISTANCE)
                    .max_decimals(1)
                    .suffix(" m"),
            ));
            ui.end_row();
            ui.label("Shadow Cascades").on_hover_text("Directional shadows split into this many maps by distance: more keep near shadows sharp far out, each costs a shadow pass");
            ui.horizontal(|ui| {
                for n in [1, 2, 4] {
                    done |= ui.selectable_value(&mut q.shadow_cascades, n, format!("{n}")).clicked();
                }
            });
            ui.end_row();
            ui.label("Soft Shadows").on_hover_text("Filtered shadow edges; off = hard edges, a little cheaper");
            done |= ui.checkbox(&mut q.soft_shadows, "").changed();
            ui.end_row();
        }
        SettingsCategory::Audio => {
            ui.label("Global Volume").on_hover_text("Every sound's volume (sounds take it when they start)");
            done |= finished(&ui.add(egui::Slider::new(&mut c.audio.volume, 0.0..=1.0).max_decimals(2)));
            ui.end_row();
        }
        // Its own page (input_settings.rs).
        SettingsCategory::Input => {}
        SettingsCategory::Tags => {
            ui.label("Tags").on_hover_text(
                "Unity's Tags: pick one in the Inspector under an object's name; scripts use find_with_tag(\"Enemy\") and this.tag",
            );
            ui.vertical(|ui| {
                let mut remove = None;
                for i in 0..c.tags.len() {
                    ui.horizontal(|ui| {
                        let r = ui.add_enabled(i > 0, egui::TextEdit::singleline(&mut c.tags[i]).desired_width(wide - 40.0));
                        done |= finished(&r);
                        if i > 0 && ui.small_button("✖").on_hover_text("Remove this tag (objects keep theirs)").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    c.tags.remove(i);
                    done = true;
                }
                if ui.button("+ Tag").clicked() {
                    let mut n = c.tags.len();
                    while c.tags.iter().any(|t| *t == format!("Tag {n}")) {
                        n += 1;
                    }
                    c.tags.push(format!("Tag {n}"));
                    done = true;
                }
            });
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
                    done = true;
                }
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut st.new_dir).hint_text("folder").desired_width(wide - 50.0));
                    if ui.add_enabled(!st.new_dir.trim().is_empty(), egui::Button::new("Add")).clicked() {
                        c.source_dirs.push(std::mem::take(&mut st.new_dir).trim().to_string());
                        done = true;
                    }
                });
            });
            ui.end_row();
        }
    });
    if st.category == SettingsCategory::Physics {
        done |= physics_layers_ui(ui, &mut c.physics, wide);
    }
    done
}

/// Project Settings ▸ Physics under the grid: the collision layers (Unity's
/// Tags & Layers) and the Layer Collision Matrix, full width.
fn physics_layers_ui(ui: &mut egui::Ui, physics: &mut editor_runtime::project::PhysicsSettings, wide: f32) -> bool {
    let mut done = false;
    let c = &mut *physics;
    ui.add_space(8.0);
    ui.strong("Layers").on_hover_text(
        "Collision layers (Unity's Tags & Layers): a Collider3d or CharacterController3d picks one by name; the first is the default",
    );
    ui.vertical(|ui| {
        let mut remove = None;
        let count = c.layers.len();
        for i in 0..count {
            ui.horizontal(|ui| {
                ui.weak(format!("{i:>2}"));
                let old = c.layers[i].clone();
                let r = ui.add_enabled(i > 0, egui::TextEdit::singleline(&mut c.layers[i]).desired_width(wide - 70.0));
                if r.changed() {
                    // The matrix follows a rename.
                    let new = c.layers[i].clone();
                    for pair in c.ignored_pairs.iter_mut() {
                        for n in pair.iter_mut() {
                            if *n == old {
                                *n = new.clone();
                            }
                        }
                    }
                }
                done |= finished(&r);
                if i > 0 && ui.small_button("✖").on_hover_text("Remove this layer").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            let gone = c.layers.remove(i);
            c.ignored_pairs.retain(|[a, b]| *a != gone && *b != gone);
            done = true;
        }
        if ui
            .add_enabled(count < editor_runtime::project::PhysicsSettings::MAX_LAYERS, egui::Button::new("+ Layer"))
            .clicked()
        {
            let mut n = count;
            while c.layers.iter().any(|l| *l == format!("Layer {n}")) {
                n += 1;
            }
            c.layers.push(format!("Layer {n}"));
            done = true;
        }
    });
    ui.add_space(8.0);
    ui.strong("Layer Collision Matrix")
        .on_hover_text("Which layers collide with which (Unity's matrix): untick a box and those two layers pass through each other");
    done |= collision_matrix(ui, c);
    done
}
