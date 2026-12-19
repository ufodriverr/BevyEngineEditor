//! Prefab Mode and Prefab Variants in the UI (Unity's): the Hierarchy's
//! breadcrumb with its back arrow, the Scene view's prefab bar (Save, Auto
//! Save), Save / Don't Save / Cancel when leaving with unsaved changes,
//! "Original Prefab or Prefab Variant?" when an instance is dropped on the
//! Assets panel, the Inspector's Apply for one override, and what a prefab
//! file is (a variant of what) in the asset Inspector and the Assets list.
//! Also the instance header (Open in context, Select, Overrides, unpack),
//! the bar's Context setting (Normal / Gray / Hidden) and Replace Prefab
//! Asset. The work itself is in `prefab_mode` and `prefab_variants`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;
use crate::prefab_mode::{self, PrefabStage, Unsaved};
use crate::state::set_status;

/// Unity's prefab blue.
const PREFAB_BLUE: egui::Color32 = egui::Color32::from_rgb(120, 175, 255);
/// The Scene view's prefab bar.
pub const BAR_H: f32 = 24.0;

/// What to do once Prefab Mode is left far enough.
#[derive(Clone, Debug)]
pub enum AfterLeave {
    /// Stop when this many prefab levels are open (0 = the scene).
    Depth(usize),
    /// Then open this scene (it asks about the scene's own unsaved changes).
    OpenScene(PathBuf),
    NewScene,
    /// Then open this project (it asks about the scene's unsaved changes).
    OpenProject(PathBuf),
    Exit,
    /// File > New Project… / Open Project… (the Project Hub replaces this editor).
    SwitchProject(crate::project_hub::HubPage),
}

impl AfterLeave {
    fn depth(&self) -> usize {
        match self {
            AfterLeave::Depth(d) => *d,
            _ => 0,
        }
    }
}

/// The prefab UI's open questions.
#[derive(Resource, Default)]
pub struct PrefabDialogs {
    /// Save / Don't Save / Cancel for the shown prefab, then this.
    leave: Option<AfterLeave>,
    /// An instance dropped on the Assets panel: (instance, folder relative to assets/).
    drop: Option<(Entity, String)>,
    /// The asset Inspector's prefab file info: (file, modified, info).
    info: Option<(String, Option<SystemTime>, serde_json::Value)>,
}

// ---- leaving --------------------------------------------------------------------

/// Leave Prefab Mode down to `then`'s level, asking Save / Don't Save /
/// Cancel for each level with unsaved changes when Auto Save is off; then do
/// what `then` says.
pub fn request_leave(world: &mut World, then: AfterLeave) {
    let depth = world.resource::<PrefabStage>().context.stack().len();
    if depth <= then.depth() {
        run_after(world, then);
        return;
    }
    let auto = world.resource::<PrefabStage>().auto_save;
    if !auto && prefab_mode::is_dirty(world) {
        world.resource_mut::<PrefabDialogs>().leave = Some(then);
        return;
    }
    leave_one(world, if auto { Unsaved::Save } else { Unsaved::Discard }, then);
}

fn leave_one(world: &mut World, unsaved: Unsaved, then: AfterLeave) {
    match prefab_mode::close(world, unsaved) {
        Ok(_) => request_leave(world, then),
        Err(e) => set_status(world, e),
    }
}

fn run_after(world: &mut World, then: AfterLeave) {
    match then {
        AfterLeave::Depth(_) => {}
        AfterLeave::OpenScene(p) => super::request_open_scene(world, p),
        AfterLeave::NewScene => super::request_new_scene(world),
        AfterLeave::OpenProject(dir) => {
            if let Err(e) = super::request_open_project(world, dir) {
                crate::state::set_status(world, format!("Open Project: {e}"));
            }
        }
        AfterLeave::Exit => super::request_exit(world),
        AfterLeave::SwitchProject(page) => super::request_switch_project(world, page),
    }
}

/// For scene commands (open, new, exit): with a prefab open, leave Prefab
/// Mode first (it may ask) and do `then` after. Returns whether it took over.
pub fn leave_first(world: &mut World, then: AfterLeave) -> bool {
    if !prefab_mode::is_open(world) {
        return false;
    }
    request_leave(world, then);
    true
}

/// Open a prefab in Prefab Mode from a button (errors go to the status bar).
pub fn open_from_ui(world: &mut World, rel: &str) {
    if let Err(e) = prefab_mode::open(world, rel) {
        set_status(world, format!("Could not open the prefab: {e}"));
    }
}

/// Is `rel` (a scene file) a prefab rather than a level? Prefabs live in a
/// `prefabs` folder, and every variant is one.
pub fn is_prefab_file(world: &mut World, abs: &Path, rel: &str) -> bool {
    rel.split('/').rev().skip(1).any(|d| d.eq_ignore_ascii_case("prefabs"))
        || crate::prefab_variants::cached_base(world, abs, std::fs::metadata(abs).and_then(|m| m.modified()).ok()).is_some()
}

// ---- Hierarchy: the breadcrumb -----------------------------------------------------

/// Unity's breadcrumb over the Hierarchy while a prefab is open: a back
/// arrow and Scene › Lamp › Bulb (a click goes back to that level).
pub fn breadcrumb_bar(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let crumbs = prefab_mode::breadcrumb(world);
    if crumbs.is_empty() {
        return;
    }
    let last = crumbs.len() - 1;
    ui.horizontal_wrapped(|ui| {
        if ui.button("◀").on_hover_text("Back: leave this prefab (Unity's arrow in the Hierarchy)").clicked() {
            s.queue(move |w| request_leave(w, AfterLeave::Depth(last - 1)));
        }
        for (i, name) in crumbs.iter().enumerate() {
            if i > 0 {
                ui.label("›");
            }
            let text = if i == 0 { format!("🎬 {name}") } else { format!("🔷 {name}") };
            if i == last {
                ui.label(egui::RichText::new(text).strong().color(PREFAB_BLUE));
            } else if ui.link(text).on_hover_text("Go back to this level").clicked() {
                s.queue(move |w| request_leave(w, AfterLeave::Depth(i)));
            }
        }
    });
    ui.separator();
}

// ---- Scene view: the prefab bar ------------------------------------------------------

/// Split the Scene view's 3D area: the prefab bar on top while a prefab is open.
pub fn split_header(world: &World, rect: egui::Rect, scene_view: bool) -> (Option<egui::Rect>, egui::Rect) {
    if !scene_view || !prefab_mode::is_open(world) {
        return (None, rect);
    }
    let bar = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.min.y + BAR_H));
    (Some(bar), egui::Rect::from_min_max(egui::pos2(rect.min.x, bar.max.y), rect.max))
}

/// Unity's Prefab Mode bar in the Scene view: which prefab is open, Save and Auto Save.
pub fn scene_header(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, bar: egui::Rect) {
    let Some(rel) = prefab_mode::current(world) else { return };
    ui.painter_at(bar).rect_filled(bar, 0.0, egui::Color32::from_rgb(38, 58, 82));
    let dirty = prefab_mode::is_dirty(world);
    // (Read again only when the file changes.)
    let base = crate::project_ops::assets_dir(world).ok().map(|a| a.join(&rel)).and_then(|abs| {
        let modified = std::fs::metadata(&abs).and_then(|m| m.modified()).ok();
        crate::prefab_variants::cached_base(world, &abs, modified)
    });
    let depth = world.resource::<PrefabStage>().context.stack().len();
    let mut auto = world.resource::<PrefabStage>().auto_save;
    let in_context = prefab_mode::in_context(world);
    let mode = world.resource::<PrefabStage>().context_mode;
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(6.0, 1.0))).layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            if ui.small_button("◀").on_hover_text("Leave Prefab Mode (one level)").clicked() {
                s.queue(move |w| request_leave(w, AfterLeave::Depth(depth - 1)));
            }
            let name = crate::prefab_variants::stem(&rel);
            let shown = if in_context {
                "the scene around it is shown, not editable"
            } else {
                "only the prefab's objects are shown"
            };
            ui.label(egui::RichText::new(format!("🔷 Prefab Mode: {name}{}", if dirty { " *" } else { "" })).strong().color(PREFAB_BLUE))
                .on_hover_text(format!("{rel}: {shown}; edits go to the prefab file"));
            if let Some(base) = base {
                ui.weak(format!("variant of {}", crate::prefab_variants::stem(&base)));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.checkbox(&mut auto, "Auto Save").on_hover_text("Write the prefab file after every change (Unity's default)").changed() {
                    s.queue(move |w| {
                        if let Err(e) = prefab_mode::set_auto_save(w, auto) {
                            set_status(w, e);
                        }
                    });
                }
                if ui.add_enabled(dirty, egui::Button::new("💾 Save")).on_hover_text("Write the prefab file").clicked() {
                    s.queue(|w| match prefab_mode::save(w) {
                        Ok(rel) => set_status(w, format!("Saved {rel}")),
                        Err(e) => set_status(w, e),
                    });
                }
                // Unity's Context setting: how the scene around the prefab is drawn.
                if in_context {
                    egui::ComboBox::from_id_salt("prefab_context_mode").selected_text(mode.label()).width(80.0).show_ui(ui, |ui| {
                        for m in prefab_mode::ContextMode::ALL {
                            if ui.selectable_label(m == mode, m.label()).clicked() && m != mode {
                                s.queue(move |w| prefab_mode::set_context_mode(w, m));
                            }
                        }
                    });
                    ui.weak("Context:");
                }
            });
        },
    );
}

// ---- dialogs ---------------------------------------------------------------------------

/// The questions Prefab Mode and prefab dropping ask (after the other dialogs).
pub fn dialogs(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    let (leave, dropped) = {
        let d = world.resource::<PrefabDialogs>();
        (d.leave.clone(), d.drop.clone())
    };
    if let Some(then) = leave {
        let name = prefab_mode::current(world).map(|r| crate::prefab_variants::stem(&r)).unwrap_or_default();
        let mut choice: Option<Option<Unsaved>> = None; // Some(None) = Cancel
        egui::Modal::new(egui::Id::new("prefab_unsaved")).show(ctx, |ui| {
            ui.heading("Prefab has been modified");
            ui.label(format!("Save the changes you made to {name}?"));
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(Some(Unsaved::Save));
                }
                if ui.button("Don't Save").clicked() {
                    choice = Some(Some(Unsaved::Discard));
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(None);
                }
            });
        });
        if let Some(choice) = choice {
            world.resource_mut::<PrefabDialogs>().leave = None;
            if let Some(unsaved) = choice {
                s.queue(move |w| leave_one(w, unsaved, then));
            }
        }
    }
    if let Some((instance, dir)) = dropped {
        let name = crate::ops::entity_label(world, instance);
        let prefab = world.get::<editor_runtime::Prefab>(instance).map(|p| p.path.clone()).unwrap_or_default();
        let mut choice: Option<Option<bool>> = None; // Some(Some(true)) = variant, Some(None) = cancel
        egui::Modal::new(egui::Id::new("prefab_or_variant")).show(ctx, |ui| {
            ui.heading("Create Prefab or Variant?");
            ui.label(format!("{name} is an instance of {prefab}. Make a new original prefab from it, or a variant of {prefab}?"));
            ui.horizontal(|ui| {
                if ui.button("Original Prefab").on_hover_text("A new prefab of its own; the instance becomes an instance of it").clicked() {
                    choice = Some(Some(false));
                }
                if ui
                    .button("Prefab Variant")
                    .on_hover_text("Based on the prefab, with this instance's overrides; the instance becomes an instance of it")
                    .clicked()
                {
                    choice = Some(Some(true));
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(None);
                }
            });
        });
        if let Some(choice) = choice {
            world.resource_mut::<PrefabDialogs>().drop = None;
            if let Some(variant) = choice {
                s.queue(move |w| {
                    let label = crate::ops::entity_label(w, instance);
                    let result = if variant {
                        let stem = format!("{} Variant", crate::prefab_variants::stem(&prefab));
                        free_path(w, &dir, &stem).and_then(|p| crate::prefab_variants::variant_from_instance(w, instance, Some(&p)))
                    } else {
                        free_path(w, &dir, &label).and_then(|p| crate::prefab_variants::original_from_instance(w, instance, Some(&p)))
                    };
                    match result {
                        Ok(rel) => show_new_file(w, rel),
                        Err(e) => set_status(w, e),
                    }
                });
            }
        }
    }
}

/// A file just made: the Assets panel reads its folder again and shows it, selected.
fn show_new_file(world: &mut World, rel: String) {
    if let Some(mut ui) = world.get_resource_mut::<EditorUiState>() {
        ui.assets.invalidate();
    }
    super::request(world, super::UiRequest::ShowAsset(rel));
}

/// `dir/<name>.scn.ron` (relative to assets/), numbered when taken.
fn free_path(world: &World, dir: &str, name: &str) -> Result<String, String> {
    let stem: String = name.trim().chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    let stem = if stem.trim().is_empty() { "Prefab".to_string() } else { stem.trim().to_string() };
    let assets = crate::project_ops::assets_dir(world)?;
    let join = |n: &str| if dir.is_empty() { format!("{n}.scn.ron") } else { format!("{dir}/{n}.scn.ron") };
    let mut rel = join(&stem);
    let mut i = 1;
    while assets.join(&rel).exists() {
        rel = join(&format!("{stem} {i}"));
        i += 1;
    }
    Ok(rel)
}

// ---- Assets panel ----------------------------------------------------------------------

/// An object dragged from the Hierarchy onto the Assets listing's empty
/// space: a prefab in the shown folder (Unity's Project window). An instance
/// asks "Original Prefab or Prefab Variant?".
pub fn hierarchy_drop(ui: &egui::Ui, world: &mut World, s: &mut EditorUiState, area: &egui::Response) {
    if !egui::DragAndDrop::has_payload_of_type::<super::hierarchy::DragEntity>(ui.ctx()) {
        return;
    }
    if area.dnd_hover_payload::<super::hierarchy::DragEntity>().is_some() {
        ui.painter().rect_stroke(area.rect.shrink(1.0), 2.0, egui::Stroke::new(1.5f32, PREFAB_BLUE), egui::StrokeKind::Inside);
    }
    let Some(payload) = area.dnd_release_payload::<super::hierarchy::DragEntity>() else { return };
    let e = payload.0;
    let dir = s.assets.current.to_string_lossy().replace('\\', "/");
    if world.get::<editor_runtime::Prefab>(e).is_some() {
        world.resource_mut::<PrefabDialogs>().drop = Some((e, dir));
        return;
    }
    s.queue(move |w| {
        let label = crate::ops::entity_label(w, e);
        match free_path(w, &dir, &label).and_then(|p| crate::prefab_ops::create_prefab(w, e, Some(&p)).map(|(_, rel)| rel)) {
            Ok(rel) => show_new_file(w, rel),
            Err(err) => set_status(w, err),
        }
    });
}

/// The icon and the badge of a scene file in the Assets list: prefabs 🔷,
/// variants 🔷 with "variant of <base>".
pub fn scene_file_label(world: &mut World, abs: &Path, rel: &str, modified: Option<SystemTime>) -> Option<(String, String)> {
    if !rel.to_ascii_lowercase().ends_with(".scn.ron") {
        return None;
    }
    if let Some(base) = crate::prefab_variants::cached_base(world, abs, modified) {
        return Some(("🔷".into(), format!("  (variant of {})", crate::prefab_variants::stem(&base))));
    }
    rel.split('/').rev().skip(1).any(|d| d.eq_ignore_ascii_case("prefabs")).then(|| ("🔷".into(), String::new()))
}

/// Assets ▸ Create ▸ Prefab Variant: a variant of the prefab shown in the
/// Inspector, made in the shown folder.
pub fn create_variant_of_selected(world: &mut World) {
    let Some(base) = world.resource::<super::inspector::InspectedAsset>().0.clone().filter(|r| r.ends_with(".scn.ron")) else {
        set_status(world, "Select a prefab (.scn.ron) in the Assets panel first: the variant is based on it");
        return;
    };
    let dir = world.resource::<EditorUiState>().assets.current.to_string_lossy().replace('\\', "/");
    let stem = format!("{} Variant", crate::prefab_variants::stem(&base));
    let result = free_path(world, &dir, &stem)
        .and_then(|p| crate::prefab_variants::create_variant(world, &base, Some(&p), Default::default()));
    match result {
        Ok(rel) => show_new_file(world, rel),
        Err(e) => set_status(world, e),
    }
}

// ---- Inspector ----------------------------------------------------------------------------

/// Next to an override's Revert: Apply (Unity's "Apply to Prefab '<name>'"
/// for one component; "Apply to Base Prefab" in Prefab Mode of a variant; a
/// nested prefab's part also offers "Apply as Override in Prefab '<outer>'",
/// then the button opens a menu). Not for models.
pub fn apply_override_button(ui: &mut egui::Ui, world: &World, s: &mut EditorUiState, e: Entity, type_path: &str) {
    let targets = crate::prefab_variants::apply_targets(world, e);
    let queue = |s: &mut EditorUiState, target: crate::prefab_variants::ApplyTarget| {
        let type_path = type_path.to_string();
        s.queue(move |w| {
            if let Err(err) = crate::prefab_variants::apply_override(w, e, &type_path, None, target) {
                set_status(w, err);
            }
        });
    };
    match targets.as_slice() {
        [] => {}
        [(target, file, label)] => {
            if ui
                .small_button("Apply")
                .on_hover_text(format!("{label}: write this component into {file}; every instance gets it and the override goes"))
                .clicked()
            {
                queue(s, *target);
            }
        }
        many => {
            ui.menu_button("Apply", |ui| {
                for (target, file, label) in many {
                    if ui.button(label.as_str()).on_hover_text(format!("Write this component into {file}")).clicked() {
                        queue(s, *target);
                        ui.close();
                    }
                }
            });
        }
    }
}

/// Open the prefab of `instance` In Context (errors go to the status bar).
pub fn open_in_context_from_ui(world: &mut World, instance: Entity) {
    if let Err(e) = prefab_mode::open_in_context(world, instance, None) {
        set_status(world, format!("Could not open the prefab: {e}"));
    }
}

/// Unity's prefab instance header in the Inspector: which prefab, Open (in
/// context), Select (the file in the Assets panel), the Overrides dropdown,
/// and the unpack commands.
pub fn instance_header(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, path: &str) {
    ui.horizontal_wrapped(|ui| {
        let base = crate::project_ops::assets_dir(world).ok().map(|a| a.join(path)).and_then(|abs| {
            let modified = std::fs::metadata(&abs).and_then(|m| m.modified()).ok();
            crate::prefab_variants::cached_base(world, &abs, modified)
        });
        let kind = if base.is_some() { "Prefab Variant" } else { "Prefab" };
        ui.colored_label(PREFAB_BLUE, format!("🔷 {kind}: {path}"))
            .on_hover_text(base.map(|b| format!("A variant of {b}")).unwrap_or_else(|| "A prefab instance".to_string()));
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .small_button("Open")
            .on_hover_text("Edit the prefab in Prefab Mode, in context: the scene stays visible around it (not editable); every instance updates")
            .clicked()
        {
            s.queue(move |w| open_in_context_from_ui(w, e));
        }
        if ui.small_button("Select").on_hover_text("Show the prefab file in the Assets panel").clicked() {
            let now = world.resource::<Time<Real>>().elapsed_secs_f64();
            super::object_field::ping_file(world, s, path, now);
        }
        super::prefab_overrides_ui::overrides_dropdown(ui, world, s, e);
        ui.menu_button("☰", |ui| {
            if ui.button("Open in Isolation").on_hover_text("Prefab Mode with only the prefab shown").clicked() {
                let rel = path.to_string();
                s.queue(move |w| open_from_ui(w, &rel));
                ui.close();
            }
            unpack_items(ui, s, e);
        });
    });
}

/// Unity's Unpack Prefab / Unpack Prefab Completely menu items.
pub fn unpack_items(ui: &mut egui::Ui, s: &mut EditorUiState, e: Entity) {
    if ui.button("Unpack Prefab").on_hover_text("Make its children ordinary objects of this scene (nested prefabs stay prefabs)").clicked() {
        s.queue(move |w| {
            if let Err(err) = crate::prefab_ops::unpack(w, e) {
                set_status(w, err);
            }
        });
        ui.close();
    }
    if ui.button("Unpack Prefab Completely").on_hover_text("Also unpack every prefab inside it: nothing stays linked to a prefab file").clicked() {
        s.queue(move |w| {
            if let Err(err) = crate::prefab_ops::unpack_completely(w, e) {
                set_status(w, err);
            }
        });
        ui.close();
    }
}

/// Unity's Replace Prefab Asset: a submenu of the project's prefab files.
pub fn replace_menu(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    let current = world.get::<editor_runtime::Prefab>(e).map(|p| crate::prefab_variants::normalize(&p.path)).unwrap_or_default();
    ui.menu_button("Replace Prefab Asset", |ui| {
        let files = prefab_files(world);
        if files.is_empty() {
            ui.weak("No prefab files in the project");
        }
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for rel in files {
                if rel == current {
                    continue;
                }
                if ui.button(&rel).on_hover_text("Spawn this prefab instead (overrides whose objects exist in it are kept)").clicked() {
                    s.queue(move |w| {
                        if let Err(err) = crate::prefab_ops::replace_prefab_asset(w, e, &rel) {
                            set_status(w, err);
                        }
                    });
                    ui.close();
                }
            }
        });
    });
}

/// The project's prefab files (relative to assets/): scene files in a
/// `prefabs` folder, and variants anywhere (from the editor's asset file
/// list, walked again only after files change).
fn prefab_files(world: &mut World) -> Vec<String> {
    let (Some(assets), files) = crate::quick_search::asset_files(world) else { return Vec::new() };
    files
        .into_iter()
        .filter(|rel| rel.to_ascii_lowercase().ends_with(".scn.ron"))
        .filter(|rel| {
            let abs = assets.join(rel);
            is_prefab_file(world, &abs, rel)
        })
        .collect()
}

/// The asset Inspector for a scene file: a prefab variant's base (a link),
/// its chain, a cycle warning, its overrides; open it in Prefab Mode, make a
/// variant of it.
pub fn scene_asset_inspector(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    let Ok(abs) = crate::project_ops::assets_dir(world).map(|a| a.join(rel)) else { return };
    let modified = std::fs::metadata(&abs).and_then(|m| m.modified()).ok();
    let cached = world.resource::<PrefabDialogs>().info.as_ref().filter(|(r, m, _)| r == rel && *m == modified).map(|(_, _, v)| v.clone());
    let info = match cached {
        Some(v) => v,
        None => {
            let v = crate::prefab_variants::variant_info(world, rel).unwrap_or_else(|e| serde_json::json!({ "error": e }));
            world.resource_mut::<PrefabDialogs>().info = Some((rel.to_string(), modified, v.clone()));
            v
        }
    };
    if let Some(err) = info["error"].as_str() {
        ui.colored_label(egui::Color32::from_rgb(235, 100, 90), format!("⚠ {err}"));
        return;
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    if let Some(base) = info["base"].as_str() {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("🔷 Prefab Variant of").strong().color(PREFAB_BLUE));
            if ui.link(base).on_hover_text("Show the base in the Assets panel").clicked() {
                super::object_field::ping_file(world, s, base, now);
            }
        });
        let chain: Vec<&str> = info["chain"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
        if chain.len() > 1 {
            ui.weak(format!("Chain: {}", chain.join(" › ")));
        }
        if let Some(cycle) = info["cycle"].as_array() {
            let list: Vec<&str> = cycle.iter().filter_map(|v| v.as_str()).collect();
            ui.colored_label(
                egui::Color32::from_rgb(230, 180, 90),
                format!("⚠ Cycle: {} (the nested copy is not spawned)", list.join(" › ")),
            );
        }
        let overrides = info["overrides"].as_array().cloned().unwrap_or_default();
        let removed = info["removed_objects"].as_array().map_or(0, |a| a.len());
        let added = info["added_objects"].as_u64().unwrap_or(0);
        let lines: Vec<String> = overrides
            .iter()
            .map(|o| {
                let field = o["field"].as_str().filter(|f| !f.is_empty()).map(|f| format!(".{f}")).unwrap_or_default();
                let removed = if o["removed"] == true { " (removed)" } else { "" };
                format!("{} · {}{field}{removed}", o["object"].as_str().unwrap_or(""), o["component"].as_str().unwrap_or(""))
            })
            .collect();
        let mut extra = String::new();
        if removed > 0 {
            extra.push_str(&format!(", {removed} deleted object(s)"));
        }
        if added > 0 {
            extra.push_str(&format!(", {added} added object(s)"));
        }
        ui.label(format!("{} override{}{extra}", lines.len(), if lines.len() == 1 { "" } else { "s" }))
            .on_hover_text(if lines.is_empty() { "Nothing changed from the base yet".to_string() } else { lines.join("\n") });
    } else {
        let roots = info["roots"].as_u64().unwrap_or(0);
        ui.label(egui::RichText::new(if roots == 1 { "🔷 Prefab (one root object)" } else { "🎬 Scene / prefab file" }).strong());
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button("Open Prefab").on_hover_text("Edit it by itself in Prefab Mode (the scene stays as it is)").clicked() {
            let r = rel.to_string();
            s.queue(move |w| open_from_ui(w, &r));
        }
        if ui.button("Create Variant").on_hover_text("A new prefab based on this one, next to it").clicked() {
            let r = rel.to_string();
            s.queue(move |w| match crate::prefab_variants::create_variant(w, &r, None, Default::default()) {
                Ok(new) => show_new_file(w, new),
                Err(e) => set_status(w, e),
            });
        }
        if ui.button("Add to scene").on_hover_text("Place an instance in the scene").clicked() {
            let r = rel.to_string();
            s.queue(move |w| {
                crate::project_ops::spawn_asset(w, &r, None);
            });
        }
    });
    ui.separator();
}
