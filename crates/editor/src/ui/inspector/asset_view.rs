//! The Inspector for an asset file picked in the Assets panel: material fields,
//! image preview, script / shader info.

use super::*;

/// The fields of a material file. Edits apply to every object using it at once
/// and are written to the file when the user pauses.
pub(super) fn material_editor(ui: &mut egui::Ui, world: &mut World, rel: &str) {
    let Some(mut spec) = crate::material_ops::current(world, rel) else {
        match crate::material_ops::load_error(world, rel) {
            Some(err) => {
                ui.colored_label(egui::Color32::from_rgb(230, 110, 110), err);
            }
            None => {
                ui.weak("Loading…");
            }
        }
        return;
    };
    let users = crate::material_ops::users(world, rel);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("🎨 {rel}")).strong())
            .on_hover_text("A shared material file: these values change every object that uses it");
        if !users.is_empty()
            && ui
                .small_button(format!("{} user{}", users.len(), if users.len() == 1 { "" } else { "s" }))
                .on_hover_text("Select every object in the scene that uses this material")
                .clicked()
        {
            world.resource_mut::<Selection>().entities = users.clone();
        }
    });
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let changed = {
        let registry = registry.read();
        ui.push_id(("material_file", rel), |ui| bevy_inspector_egui::reflect_inspector::ui_for_value(&mut spec, ui, &registry))
            .inner
    };
    if changed {
        crate::material_ops::edit(world, rel, spec);
    }
}

/// The fields of a physics material file, written to the file on each
/// change; Bevy's asset hot reload then updates every collider using it
/// (also while playing).
fn physics_material_editor(ui: &mut egui::Ui, world: &mut World, path: &std::path::Path) {
    use editor_runtime::physics_material::PhysicsMaterial;
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut m = match PhysicsMaterial::from_ron(&text) {
        Ok(m) => m,
        Err(e) => {
            ui.colored_label(egui::Color32::from_rgb(230, 110, 110), format!("Can't read it: {e}"));
            return;
        }
    };
    ui.label(egui::RichText::new("◎ Physics Material").strong())
        .on_hover_text("Shared by every Collider3d that names this file; it replaces their own friction and bounciness");
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let changed = {
        let registry = registry.read();
        ui.push_id(("physics_material", path), |ui| bevy_inspector_egui::reflect_inspector::ui_for_value(&mut m, ui, &registry)).inner
    };
    if changed && let Err(e) = std::fs::write(path, m.to_ron()) {
        crate::state::set_status(world, format!("Could not save {}: {e}", path.display()));
    }
    ui.weak("Friction: 0 = ice, 1 = rubber. Combine: how two touching colliders' values mix (Maximum wins over Multiply, Minimum, Average).");
}

/// Inspector for an asset file clicked in the Assets panel.
pub(super) fn asset_inspector(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    let Some(root) = world.resource::<EditorState>().mode.assets_dir() else { return };
    let path = root.join(rel);
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if !path.exists() {
        world.resource_mut::<InspectedAsset>().0 = None;
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("asset_inspector_scroll").show(ui, |ui| {
        ui.label(egui::RichText::new(format!("{} {name}", crate::ui::assets::file_icon(&name, false))).strong().size(15.0));
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        ui.weak(format!("{rel} · {} KB", size / 1024 + 1));
        ui.separator();
        let text_file = editor_runtime::material_asset::is_material_file(&name)
            || crate::presets::is_preset_file(&name)
            || crate::ui::assets::is_script(&name)
            || editor_shaders::is_shader_file(&name)
            || name.ends_with(".ron")
            || name.ends_with(".json")
            || name.ends_with(".toml");
        if editor_runtime::material_asset::is_material_file(&name) {
            crate::asset_preview::preview_ui(ui, world, crate::asset_preview::PreviewKind::Material(rel.to_string()));
            ui.separator();
            material_editor(ui, world, rel);
            ui.add_space(6.0);
            if ui.button("Assign to selection").on_hover_text("Or drag the file onto an object").clicked() {
                let r = rel.to_string();
                s.queue(move |w| crate::material_ops::assign_to_selection(w, &r));
            }
        } else if crate::presets::is_preset_file(&name) {
            ui.label(egui::RichText::new("Preset").strong())
                .on_hover_text("A component's values (Unity's Preset). Applying copies them; nothing links back to the file.");
            ui.weak("Apply it to the selected objects that have its component, from a component's menu › Presets, or drop the file on an object.");
            if ui.button("Apply to selection").clicked() {
                let r = rel.to_string();
                s.queue(move |w| {
                    let targets = w.resource::<Selection>().entities.clone();
                    let status = match crate::presets::apply_preset(w, &targets, &r) {
                        Ok((n, short)) => format!("Applied {r} to {n} {short}"),
                        Err(err) => err,
                    };
                    crate::state::set_status(w, status);
                });
            }
        } else if editor_runtime::physics_material::is_physics_material_file(&name) {
            physics_material_editor(ui, world, &path);
            ui.add_space(6.0);
            ui.weak("Drag it onto an object with a Collider3d, or pick it in the collider's Material field.");
        } else if editor_runtime::animator::is_animator_file(&name) {
            super::animator_view::controller_editor(ui, world, rel);
        } else if crate::model_import::is_fbx(&name) {
            fbx_inspector(ui, world, s, rel);
        } else if crate::ui::assets::is_image(&name) {
            image_preview(ui, world, s, rel);
        } else if crate::ui::assets::is_script(&name) {
            if let Some(err) = world.get_resource::<crate::code_errors::CodeErrors>().and_then(|e| e.by_file.get(rel)).cloned() {
                code_error_line(ui, s, &path, &err);
            }
            ui.weak("A Rhai script. Drag it onto an object to attach it.");
        } else if editor_shaders::is_shader_file(&name) {
            if let Some(err) = world.get_resource::<crate::code_errors::CodeErrors>().and_then(|e| e.by_file.get(rel)).cloned() {
                code_error_line(ui, s, &path, &err);
            }
            crate::asset_preview::preview_ui(ui, world, crate::asset_preview::PreviewKind::Shader(rel.to_string()));
            if crate::asset_preview::shows_effect(world, rel) {
                ui.weak("A full-screen effect, shown on the preview camera. Drag it onto a camera to give it a PostProcessShader using it.");
            } else {
                ui.weak("A WGSL shader, shown with default parameters. Drag it onto an object to give it a ShaderMaterial using it.");
            }
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if text_file && ui.button("Open in Code tab").clicked() {
                let p = path.clone();
                s.queue(move |w| crate::ui::code::request_open(w, p, 1));
            }
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(rel.to_string());
            }
            if ui.button("Show in file manager").clicked() {
                crate::project_ops::open_in_file_manager(path.parent().unwrap_or(&path));
            }
        });
    });
}

/// An FBX model, like Unity's model import settings: what the import found,
/// its clips (the names `ModelAnimation` plays), warnings, the settings and Reimport.
fn fbx_inspector(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    use crate::model_import::{FbxImports, ImportStatus};
    ui.label(egui::RichText::new("FBX Model").strong())
        .on_hover_text("Imported into a GLB that scenes, play mode and builds use (like Unity's model importer)");
    let status = world.get_resource::<FbxImports>().and_then(|i| i.status.get(rel)).cloned();
    match status {
        None => {
            ui.weak("Not imported yet: it imports when you add it to the scene or press Reimport.");
        }
        Some(ImportStatus::Failed { error, last_good }) => {
            ui.colored_label(egui::Color32::from_rgb(230, 110, 110), format!("Import failed: {error}"));
            if last_good.is_some() {
                ui.weak("The last good import is still used.");
            }
        }
        Some(ImportStatus::Ready { glb, settings, report }) => {
            ui.weak(report.source.as_str());
            ui.label(format!(
                "{} meshes · {} triangles · {} materials · {} textures · {} bones · {} blend shapes",
                report.meshes, report.triangles, report.materials, report.textures, report.joints, report.morph_targets
            ));
            if report.clips.is_empty() {
                ui.weak("No animation clips");
            } else {
                ui.label("Animation clips (ModelAnimation's Clip):");
                for (name, seconds) in &report.clips {
                    ui.horizontal(|ui| {
                        ui.monospace(name.as_str());
                        ui.weak(format!("{seconds:.2} s"));
                    });
                }
            }
            if !report.warnings.is_empty() {
                egui::CollapsingHeader::new(format!("⚠ {} warnings", report.warnings.len())).id_salt(("fbx_warnings", rel)).show(ui, |ui| {
                    for w in &report.warnings {
                        ui.label(w.as_str());
                    }
                });
            }
            let mut edited = settings;
            let animation = ui.checkbox(&mut edited.import_animation, "Import Animation").on_hover_text("Each take becomes a clip");
            let shapes = ui.checkbox(&mut edited.import_blend_shapes, "Import Blend Shapes").on_hover_text("Blend shapes become morph targets");
            if animation.changed() || shapes.changed() {
                let r = rel.to_string();
                s.queue(move |w| crate::model_import::apply_settings(w, &r, edited));
            }
            ui.weak(format!("Generated: {glb}")).on_hover_text("What objects made from this model load (scenes store this path)");
        }
    }
    ui.horizontal(|ui| {
        if ui.button("Add to scene").clicked() {
            let r = rel.to_string();
            s.queue(move |w| {
                crate::project_ops::spawn_asset(w, &r, None);
            });
        }
        if ui.button("Reimport").on_hover_text("Convert the FBX again").clicked() {
            let r = rel.to_string();
            s.queue(move |w| crate::model_import::reimport(w, &r));
        }
    });
}

pub(super) fn image_preview(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    if s.inspector.preview.as_ref().is_none_or(|(p, _, _)| p != rel) {
        if let Some((_, old, _)) = s.inspector.preview.take() {
            world.resource_mut::<bevy_egui::EguiUserTextures>().remove_image(old.id());
        }
        let handle: Handle<Image> = world.resource::<AssetServer>().load(rel.to_string());
        let tex = world
            .resource_mut::<bevy_egui::EguiUserTextures>()
            .add_image(bevy_egui::EguiTextureHandle::Weak(handle.id()));
        s.inspector.preview = Some((rel.to_string(), handle, tex));
    }
    let Some((_, handle, tex)) = &s.inspector.preview else { return };
    let Some(size) = world.resource::<Assets<Image>>().get(handle).map(|i| i.size()) else {
        ui.weak("Loading…");
        return;
    };
    ui.weak(format!("{} × {} px", size.x, size.y));
    let w = ui.available_width().min(320.0);
    let h = w * size.y as f32 / size.x.max(1) as f32;
    ui.image((*tex, egui::vec2(w, h)));
}

/// "⛔ Doesn't compile, line 25: …" with a button that opens the line.
pub(super) fn code_error_line(ui: &mut egui::Ui, s: &mut EditorUiState, file: &std::path::Path, err: &crate::code_errors::CodeError) {
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(egui::Color32::from_rgb(235, 100, 90), format!("⛔ {}, line {}: {}", err.kind.headline(), err.line, err.message))
            .on_hover_text(egui::RichText::new(&err.details).monospace());
        if ui.small_button("Open").on_hover_text("Open the line in the Code tab").clicked() {
            let (p, l) = (file.to_path_buf(), err.line as usize);
            s.queue(move |w| crate::ui::code::request_open(w, p, l));
        }
    });
}
