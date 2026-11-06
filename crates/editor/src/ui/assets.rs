//! Assets panel. Standalone: browse the project's assets folder (open scenes,
//! drag models into the scene). Attached: list the assets loaded in memory.

use std::path::{Path, PathBuf};

use bevy::asset::UntypedAssetId;
use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;
use crate::state::EditorState;

/// Drag payload for files dragged out of the Assets panel.
#[derive(Clone, Debug)]
pub struct AssetPayload {
    /// Path relative to the assets folder, with forward slashes.
    pub relative: String,
}

#[derive(Default)]
pub struct AssetBrowserState {
    /// Current folder, relative to the assets folder.
    pub current: PathBuf,
    pub search: String,
    cache: Vec<FileEntry>,
    cache_dir: Option<PathBuf>,
    cache_time: f64,
    pub new_folder_name: Option<String>,
    pub new_shader_name: Option<String>,
    pub new_script_name: Option<String>,
    pub new_material_name: Option<String>,
    pub confirm_delete: Option<PathBuf>,
}

#[derive(Clone, Debug)]
struct FileEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
}

pub fn file_icon(name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "🗀";
    }
    let n = name.to_ascii_lowercase();
    if n.ends_with(".material.ron") {
        "🎨"
    } else if n.ends_with(".scn.ron") || n.ends_with(".scn") {
        "🎬"
    } else if n.ends_with(".glb") || n.ends_with(".gltf") {
        "📦"
    } else if n.ends_with(".png") || n.ends_with(".jpg") || n.ends_with(".jpeg") || n.ends_with(".ktx2") || n.ends_with(".hdr") {
        "🖼"
    } else if n.ends_with(".ogg") || n.ends_with(".wav") || n.ends_with(".mp3") || n.ends_with(".flac") {
        "🔊"
    } else if n.ends_with(".rhai") || n.ends_with(".lua") || n.ends_with(".rs") || n.ends_with(".wgsl") {
        "📜"
    } else if n.ends_with(".ron") || n.ends_with(".json") || n.ends_with(".toml") {
        "📄"
    } else {
        "🗋"
    }
}

fn read_dir(dir: &Path) -> Vec<FileEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<FileEntry> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name.ends_with(".meta") {
                return None;
            }
            Some(FileEntry { name, path: e.path(), is_dir: meta.is_dir(), size: meta.len() })
        })
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    entries
}

pub fn assets_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let Some(assets_root) = world.resource::<EditorState>().mode.assets_dir() else {
        loaded_assets_ui(ui, world);
        return;
    };
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let dir = assets_root.join(&s.assets.current);
    if s.assets.cache_dir.as_ref() != Some(&dir) || now - s.assets.cache_time > 2.0 {
        s.assets.cache = read_dir(&dir);
        s.assets.cache_dir = Some(dir.clone());
        s.assets.cache_time = now;
    }

    // Breadcrumbs + tools.
    ui.horizontal(|ui| {
        if ui.button("assets").clicked() {
            s.assets.current = PathBuf::new();
        }
        let mut acc = PathBuf::new();
        for comp in s.assets.current.clone().components() {
            acc.push(comp);
            ui.label("›");
            if ui.button(comp.as_os_str().to_string_lossy()).clicked() {
                s.assets.current = acc.clone();
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("⟳").on_hover_text("Refresh").clicked() {
                s.assets.cache_time = -10.0;
            }
            if ui.button("📂").on_hover_text("Show in file manager").clicked() {
                crate::project_ops::open_in_file_manager(&dir);
            }
            if ui.button("➕ Folder").clicked() {
                s.assets.new_folder_name = Some("New Folder".into());
            }
            if ui.button("➕ Shader").on_hover_text("New shader… (commented .wgsl template)").clicked() {
                s.assets.new_shader_name = Some("new_shader".into());
            }
            if ui.button("➕ Script").on_hover_text("New script… (commented .rhai template)").clicked() {
                s.assets.new_script_name = Some("new_script".into());
            }
            if ui.button("➕ Material").on_hover_text("New material file (shared by every object you drop it on)").clicked() {
                s.assets.new_material_name = Some("new_material".into());
            }
            ui.add(egui::TextEdit::singleline(&mut s.assets.search).hint_text("🔍").desired_width(120.0));
        });
    });
    if let Some(name) = &mut s.assets.new_folder_name {
        let mut done = false;
        ui.horizontal(|ui| {
            ui.label("New folder:");
            let r = ui.text_edit_singleline(name);
            if ui.button("Create").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                let _ = std::fs::create_dir_all(dir.join(name.trim()));
                s.assets.cache_time = -10.0;
                done = true;
            }
            if ui.button("Cancel").clicked() {
                done = true;
            }
        });
        if done {
            s.assets.new_folder_name = None;
        }
    }
    let mut create_shader = None;
    if let Some(name) = &mut s.assets.new_shader_name {
        let mut done = false;
        ui.horizontal(|ui| {
            ui.label("New shader:");
            let r = ui.text_edit_singleline(name);
            if ui.button("Create").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                create_shader = Some(name.clone());
                done = true;
            }
            if ui.button("Cancel").clicked() {
                done = true;
            }
        });
        if done {
            s.assets.new_shader_name = None;
        }
    }
    if let Some(name) = create_shader {
        let dir2 = dir.clone();
        s.queue(move |w| crate::project_ops::new_shader_file(w, &dir2, &name));
        s.assets.cache_time = -10.0;
    }
    let mut create_script = None;
    if let Some(name) = &mut s.assets.new_script_name {
        let mut done = false;
        ui.horizontal(|ui| {
            ui.label("New script:");
            let r = ui.text_edit_singleline(name);
            if ui.button("Create").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                create_script = Some(name.clone());
                done = true;
            }
            if ui.button("Cancel").clicked() {
                done = true;
            }
        });
        if done {
            s.assets.new_script_name = None;
        }
    }
    let mut create_material = None;
    if let Some(name) = &mut s.assets.new_material_name {
        let mut done = false;
        ui.horizontal(|ui| {
            ui.label("New material:");
            let r = ui.text_edit_singleline(name);
            if ui.button("Create").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                create_material = Some(name.clone());
                done = true;
            }
            if ui.button("Cancel").clicked() {
                done = true;
            }
        });
        if done {
            s.assets.new_material_name = None;
        }
    }
    if let Some(name) = create_material {
        let dir2 = dir.clone();
        s.queue(move |w| {
            if let Some(path) = crate::material_ops::new_material_file(w, &dir2, &name, &editor_runtime::MaterialSpec::default())
                && let Some(rel) = crate::project_ops::assets_relative(w, &path)
            {
                w.resource_mut::<crate::state::Selection>().clear();
                w.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel);
            }
        });
        s.assets.cache_time = -10.0;
    }
    if let Some(name) = create_script {
        let dir2 = dir.clone();
        s.queue(move |w| {
            crate::project_ops::new_script_file(w, &dir2, &name);
        });
        s.assets.cache_time = -10.0;
    }
    ui.separator();

    let search = s.assets.search.to_lowercase();
    let entries: Vec<FileEntry> = s
        .assets
        .cache
        .iter()
        .filter(|e| search.is_empty() || e.name.to_lowercase().contains(&search))
        .cloned()
        .collect();
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("assets_scroll").show(ui, |ui| {
        if !s.assets.current.as_os_str().is_empty() && ui.selectable_label(false, "🗀 ..").double_clicked() {
            s.assets.current.pop();
        }
        if entries.is_empty() {
            ui.weak("Empty folder. Drop .glb/.gltf models, textures and scenes into the project's assets folder.");
        }
        for entry in entries {
            let rel = entry
                .path
                .strip_prefix(&assets_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| entry.name.clone());
            let label = format!("{} {}", file_icon(&entry.name, entry.is_dir), entry.name);
            let inspected = !entry.is_dir && world.resource::<super::inspector::InspectedAsset>().0.as_deref() == Some(rel.as_str());
            let resp = ui.add(egui::Button::selectable(inspected, label).sense(egui::Sense::click_and_drag()));
            // Click a file: show it in the Inspector (like Unity's Project window).
            if resp.clicked() && !entry.is_dir {
                world.resource_mut::<crate::state::Selection>().clear();
                world.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel.clone());
            }
            let resp = if entry.is_dir { resp } else { resp.on_hover_text(format!("{rel}\n{} KB", entry.size / 1024 + 1)) };
            if !entry.is_dir {
                resp.dnd_set_drag_payload(AssetPayload { relative: rel.clone() });
            }
            if resp.double_clicked() {
                if entry.is_dir {
                    s.assets.current = PathBuf::from(&rel);
                } else {
                    let path = entry.path.clone();
                    let rel2 = rel.clone();
                    s.queue(move |w| open_asset(w, &path, &rel2));
                }
            }
            resp.context_menu(|ui| {
                if !entry.is_dir {
                    if is_model(&entry.name) && ui.button("Add to scene").clicked() {
                        let rel2 = rel.clone();
                        s.queue(move |w| {
                            crate::project_ops::spawn_asset(w, &rel2, None);
                        });
                        ui.close();
                    }
                    if is_scene(&entry.name) && ui.button("Add to scene as prefab").clicked() {
                        let rel2 = rel.clone();
                        s.queue(move |w| {
                            crate::project_ops::spawn_asset(w, &rel2, None);
                        });
                        ui.close();
                    }
                    if is_scene(&entry.name) && ui.button("Open scene").clicked() {
                        let p = entry.path.clone();
                        s.queue(move |w| super::request_open_scene(w, p));
                        ui.close();
                    }
                    if editor_runtime::material_asset::is_material_file(&entry.name) && ui.button("Assign to selection").clicked() {
                        let rel2 = rel.clone();
                        s.queue(move |w| crate::material_ops::assign_to_selection(w, &rel2));
                        ui.close();
                    }
                    if is_script(&entry.name) && ui.button("Attach to selection").clicked() {
                        let rel2 = rel.clone();
                        s.queue(move |w| crate::project_ops::attach_script_to_selection(w, &rel2));
                        ui.close();
                    }
                    if editor_shaders::is_shader_file(&entry.name) && ui.button("Apply shader to selection").clicked() {
                        let rel2 = rel.clone();
                        s.queue(move |w| crate::project_ops::apply_shader_to_selection(w, &rel2));
                        ui.close();
                    }
                    if is_script(&entry.name) || editor_shaders::is_shader_file(&entry.name) {
                        if ui.button("Open in Code tab").clicked() {
                            let p = entry.path.clone();
                            s.queue(move |w| super::code::request_open(w, p, 1));
                            ui.close();
                        }
                        if ui.button("Open in external editor").clicked() {
                            crate::project_ops::open_with_default_app(&entry.path);
                            ui.close();
                        }
                    }
                    if is_image(&entry.name) && ui.button("Apply as texture to selection").clicked() {
                        let rel2 = rel.clone();
                        s.queue(move |w| crate::project_ops::apply_texture_to_selection(w, &rel2));
                        ui.close();
                    }
                }
                if ui.button("Copy path").clicked() {
                    ui.ctx().copy_text(rel.clone());
                    ui.close();
                }
                if ui.button("Show in file manager").clicked() {
                    crate::project_ops::open_in_file_manager(entry.path.parent().unwrap_or(&entry.path));
                    ui.close();
                }
            });
        }
    });
}

pub fn is_model(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".glb") || n.ends_with(".gltf")
}

pub fn is_scene(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".scn.ron")
}

pub fn is_script(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".rhai")
}

pub fn is_image(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".png") || n.ends_with(".jpg") || n.ends_with(".jpeg") || n.ends_with(".ktx2")
}

fn open_asset(world: &mut World, path: &Path, rel: &str) {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if is_scene(&name) {
        super::request_open_scene(world, path.to_path_buf());
    } else if is_model(&name) {
        crate::project_ops::spawn_asset(world, rel, None);
    } else if is_image(&name) {
        crate::project_ops::apply_texture_to_selection(world, rel);
    } else if editor_shaders::is_shader_file(&name) || is_script(&name) || editor_runtime::material_asset::is_material_file(&name) {
        super::code::request_open(world, path.to_path_buf(), 1);
    } else {
        crate::project_ops::open_in_file_manager(path);
    }
}

/// Attached mode: what's loaded in memory, per asset type.
fn loaded_assets_ui(ui: &mut egui::Ui, world: &mut World) {
    ui.weak("Assets currently in memory (including ones the game created at runtime).");
    ui.separator();
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("loaded_assets").show(ui, |ui| {
        let mut rows: Vec<(String, Vec<(UntypedAssetId, Option<String>)>)> = Vec::new();
        macro_rules! collect {
            ($t:ty, $label:expr) => {
                if let Some(assets) = world.get_resource::<Assets<$t>>() {
                    let server = world.resource::<AssetServer>();
                    let ids: Vec<(UntypedAssetId, Option<String>)> = assets
                        .ids()
                        .map(|id| (id.untyped(), server.get_path(id).map(|p| p.to_string())))
                        .collect();
                    rows.push(($label.to_string(), ids));
                }
            };
        }
        collect!(Image, "Images");
        collect!(Mesh, "Meshes");
        collect!(StandardMaterial, "Standard materials");
        collect!(bevy::world_serialization::WorldAsset, "Scenes / glTF");
        collect!(AnimationClip, "Animation clips");
        collect!(Font, "Fonts");
        for (label, ids) in rows {
            egui::CollapsingHeader::new(format!("{label} ({})", ids.len())).id_salt(&label).show(ui, |ui| {
                for (id, path) in ids.iter().take(500) {
                    match path {
                        Some(p) => ui.label(p),
                        None => ui.weak(format!("{id:?}")),
                    };
                }
                if ids.len() > 500 {
                    ui.weak(format!("… and {} more", ids.len() - 500));
                }
            });
        }
    });
}
