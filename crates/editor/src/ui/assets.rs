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
    /// The shown folder and its entries. Read when another folder is shown,
    /// and after files changed ([`Self::invalidate`]: the file watcher, the
    /// editor's own file operations, ⟳), not on a timer.
    cache: Option<(PathBuf, Vec<FileEntry>)>,
    /// Every file and folder under the assets folder, for a search (read on
    /// the first search after a change).
    tree: Option<Vec<FileEntry>>,
    /// The folder tree (left column): each shown folder's subfolders, read
    /// when it opens and after files changed.
    folders: std::collections::HashMap<PathBuf, Vec<String>>,
    /// Folders open in the tree (relative to assets/).
    open_folders: std::collections::HashSet<PathBuf>,
    pub new_folder_name: Option<String>,
    pub new_shader_name: Option<String>,
    pub new_script_name: Option<String>,
    pub new_material_name: Option<String>,
    pub new_physics_material_name: Option<String>,
    pub new_animator_name: Option<String>,
    /// The file or folder being renamed (relative to assets/) and the name
    /// typed for it.
    pub renaming: Option<String>,
    pub rename_to: Option<String>,
    /// Tiles with thumbnails instead of a list (like Unity's Project window).
    pub grid: bool,
    /// Tile width in the grid view, in points.
    pub tile_size: f32,
    /// A file highlighted for a moment (an object field's click: Unity's ping).
    pub ping: Option<(String, f64)>,
    ping_scrolled: bool,
    /// The folder selected (clicked in the tree or the listing), relative to
    /// assets/: F2 renames it when no file is shown in the Inspector.
    pub selected_folder: Option<String>,
    /// Where each folder was drawn this UI pass (tree and listing), for files
    /// dropped from the OS (`asset_import`): (rectangle in points, folder).
    drop_targets: Vec<(egui::Rect, PathBuf)>,
}

impl AssetBrowserState {
    /// Files changed: read the folder (and a search's list, the tree) again.
    pub fn invalidate(&mut self) {
        self.cache = None;
        self.tree = None;
        self.folders.clear();
    }

    /// Show folder `rel` (relative to assets/), its parents open in the tree.
    pub fn show_folder(&mut self, rel: PathBuf) {
        let mut parent = rel.clone();
        while parent.pop() && !parent.as_os_str().is_empty() {
            self.open_folders.insert(parent.clone());
        }
        self.current = rel;
    }

    /// The subfolders of `rel` (read once, until files change).
    fn subfolders(&mut self, root: &Path, rel: &Path) -> &[String] {
        self.folders
            .entry(rel.to_path_buf())
            .or_insert_with(|| read_dir(&root.join(rel)).into_iter().filter(|e| e.is_dir).map(|e| e.name).collect())
    }

    /// A new ping scrolls its file into view once.
    pub fn reset_ping_scroll(&mut self) {
        self.ping_scrolled = false;
    }

    /// A new UI pass: the folders record where they are drawn again (so a
    /// hidden panel has none).
    pub fn begin_ui_pass(&mut self) {
        self.drop_targets.clear();
    }

    /// Folder `folder` (relative to assets/) was drawn at `rect`.
    fn add_drop_target(&mut self, ui: &egui::Ui, rect: egui::Rect, folder: PathBuf) {
        let shown = rect.intersect(ui.clip_rect());
        if shown.is_positive() {
            self.drop_targets.push((shown, folder));
        }
    }

    fn drop_target_at(&self, p: egui::Pos2) -> Option<&(egui::Rect, PathBuf)> {
        self.drop_targets.iter().rev().find(|(r, _)| r.contains(p))
    }

    /// Where files dropped at `p` (egui points) go, relative to assets/ with
    /// forward slashes: the folder drawn there, else the folder shown.
    pub fn drop_folder(&self, p: Option<egui::Pos2>) -> String {
        let folder = p.and_then(|p| self.drop_target_at(p)).map_or(&self.current, |(_, f)| f);
        folder.to_string_lossy().replace('\\', "/")
    }
}

#[derive(Clone, Debug)]
struct FileEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

pub fn file_icon(name: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "🗀";
    }
    let n = name.to_ascii_lowercase();
    if n.ends_with(".material.ron") {
        "🎨"
    } else if n.ends_with(".physics.ron") {
        "◎"
    } else if n.ends_with(".animator.ron") {
        "▶"
    } else if n.ends_with(".preset.ron") {
        "⚙"
    } else if n.ends_with(".scn.ron") || n.ends_with(".scn") {
        "🎬"
    } else if n.ends_with(".glb") || n.ends_with(".gltf") || n.ends_with(".fbx") {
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
            // Generated FBX imports and their settings stay out of sight, like Unity's Library and .meta files.
            if name.starts_with('.') || name.ends_with(".meta") || crate::model_import::is_hidden_entry(&name, meta.is_dir()) {
                return None;
            }
            Some(FileEntry { name, path: e.path(), is_dir: meta.is_dir(), size: meta.len(), modified: meta.modified().ok() })
        })
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    entries
}

/// Every folder and file under `root` (not hidden ones), for the search.
fn read_tree(root: &Path) -> Vec<FileEntry> {
    const MAX: usize = 50_000;
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in read_dir(&dir) {
            if e.is_dir {
                stack.push(e.path.clone());
            }
            out.push(e);
            if out.len() >= MAX {
                return out;
            }
        }
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.path.cmp(&b.path)));
    out
}

pub fn assets_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let Some(assets_root) = world.resource::<EditorState>().mode.assets_dir() else {
        loaded_assets_ui(ui, world);
        return;
    };
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let dir = assets_root.join(&s.assets.current);
    if s.assets.cache.as_ref().is_none_or(|(shown, _)| *shown != dir) {
        s.assets.cache = Some((dir.clone(), read_dir(&dir)));
    }
    if s.assets.tile_size < 40.0 {
        s.assets.tile_size = 80.0;
    }
    // Files the OS drags over the editor: where they are (to light up the folder that takes them).
    let os_hover = crate::asset_import::hover_point(world, s.pixels_per_point);
    let panel_rect = ui.clip_rect();

    // As Unity's Project window: Create (+) and the search on top, the folder
    // path under them (it wraps instead of running under the buttons when the
    // panel is narrow).
    ui.horizontal(|ui| {
        ui.menu_button("➕", |ui| create_menu(ui, s)).response.on_hover_text("Create a folder, script, material or shader here");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("⟳").on_hover_text("Refresh").clicked() {
                s.assets.invalidate();
            }
            if ui.button("📂").on_hover_text("Show in file manager").clicked() {
                crate::project_ops::open_in_file_manager(&dir);
            }
            ui.toggle_value(&mut s.assets.grid, "Grid")
                .on_hover_text("Show the folder as tiles with thumbnails (images, materials)");
            if s.assets.grid && ui.available_width() > 180.0 {
                ui.add(egui::Slider::new(&mut s.assets.tile_size, 48.0..=160.0).show_value(false)).on_hover_text("Tile size");
            }
            let width = ui.available_width().clamp(40.0, 220.0);
            ui.add(egui::TextEdit::singleline(&mut s.assets.search).hint_text("🔍 Search").desired_width(width));
        });
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button("assets").clicked() {
            s.assets.show_folder(PathBuf::new());
        }
        let mut acc = PathBuf::new();
        for comp in s.assets.current.clone().components() {
            acc.push(comp);
            ui.label("›");
            if ui.button(comp.as_os_str().to_string_lossy()).clicked() {
                s.assets.show_folder(acc.clone());
            }
        }
    });
    if let Some((name, _)) = prompt_row(ui, "New folder:", &mut s.assets.new_folder_name, &[("Create", "")]) {
        let _ = std::fs::create_dir_all(dir.join(name.trim()));
        s.assets.invalidate();
    }
    let create_shader = prompt_row(
        ui,
        "New shader:",
        &mut s.assets.new_shader_name,
        &[
            ("Create", "An object shader (ShaderMaterial)"),
            ("Create effect", "A full-screen effect for a camera (PostProcessShader): drop the file on a camera"),
        ],
    );
    if let Some((name, button)) = create_shader {
        let dir2 = dir.clone();
        s.queue(move |w| crate::project_ops::new_shader_file(w, &dir2, &name, button == 1));
        s.assets.invalidate();
    }
    let create_script = prompt_row(ui, "New script:", &mut s.assets.new_script_name, &[("Create", "")]).map(|(n, _)| n);
    let rename_label = format!("Rename {}:", s.assets.renaming.as_deref().unwrap_or(""));
    if let Some((name, _)) = prompt_row(ui, &rename_label, &mut s.assets.rename_to, &[("Rename", "")])
        && let Some(from) = s.assets.renaming.take()
    {
        let to = match from.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{}", name.trim()),
            None => name.trim().to_string(),
        };
        queue_move(s, from, to);
    }
    let create_material = prompt_row(ui, "New material:", &mut s.assets.new_material_name, &[("Create", "")]).map(|(n, _)| n);
    if let Some((name, _)) = prompt_row(ui, "New physics material:", &mut s.assets.new_physics_material_name, &[("Create", "")]) {
        let dir2 = dir.clone();
        s.queue(move |w| {
            if let Some(path) = crate::project_ops::new_physics_material_file(w, &dir2, &name)
                && let Some(rel) = crate::project_ops::assets_relative(w, &path)
            {
                w.resource_mut::<crate::state::Selection>().clear();
                w.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel);
            }
        });
        s.assets.invalidate();
    }
    if let Some((name, _)) = prompt_row(ui, "New Animator Controller:", &mut s.assets.new_animator_name, &[("Create", "")]) {
        let dir2 = dir.clone();
        s.queue(move |w| {
            if let Some(path) = crate::animator_ops::new_controller_file(w, &dir2, &name)
                && let Some(rel) = crate::project_ops::assets_relative(w, &path)
            {
                w.resource_mut::<crate::state::Selection>().clear();
                w.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel);
            }
        });
        s.assets.invalidate();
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
        s.assets.invalidate();
    }
    if let Some(name) = create_script {
        let dir2 = dir.clone();
        s.queue(move |w| {
            crate::project_ops::new_script_file(w, &dir2, &name);
        });
        s.assets.invalidate();
    }
    ui.separator();

    // A search covers the whole project (like Unity's Project search) and
    // lists its results with their folders, without thumbnails.
    let search = s.assets.search.to_lowercase();
    let searching = !search.trim().is_empty();
    if searching && s.assets.tree.is_none() {
        s.assets.tree = Some(read_tree(&assets_root));
    } else if !searching {
        s.assets.tree = None;
    }
    let source: &[FileEntry] =
        if searching { s.assets.tree.as_deref().unwrap_or_default() } else { s.assets.cache.as_ref().map_or(&[], |(_, v)| v.as_slice()) };
    let entries: Vec<FileEntry> = source
        .iter()
        .filter(|e| search.is_empty() || e.name.to_lowercase().contains(search.trim()))
        .cloned()
        .collect();
    let grid = s.assets.grid && !searching;
    let tile = s.assets.tile_size;
    if grid {
        crate::thumbnails::begin_frame(world, &dir);
    }
    // Unity's two-column Project window: the folder tree on the left when the
    // panel is wide enough (one column when narrow, as Unity does).
    if ui.available_width() >= TWO_COLUMNS_MIN {
        let side = (ui.available_width() * 0.3).clamp(140.0, 260.0);
        egui::Panel::left("assets_folder_tree").resizable(false).exact_size(side).show_inside(ui, |ui| {
            // Empty space (behind the folders, which are drawn after it and take their own clicks).
            let background = ui.interact(ui.max_rect(), ui.id().with("assets_tree_background"), egui::Sense::click());
            egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("assets_tree_scroll").show(ui, |ui| {
                folder_node(ui, world, s, &assets_root, PathBuf::new(), "Assets", 0);
            });
            background.context_menu(|ui| background_menu(ui, s, &dir));
        });
    }
    // The listing's empty space: right-click for Create / Import (like Unity's Project window).
    let files_rect = ui.available_rect_before_wrap();
    let background = ui.interact(files_rect, ui.id().with("assets_files_background"), egui::Sense::click());
    background.context_menu(|ui| background_menu(ui, s, &dir));
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("assets_scroll").show(ui, |ui| {
        if !s.assets.current.as_os_str().is_empty() {
            let mut up = s.assets.current.clone();
            up.pop();
            let resp = ui.selectable_label(false, "🗀 ..");
            s.assets.add_drop_target(ui, resp.rect, up.clone());
            if resp.double_clicked() {
                s.assets.show_folder(up);
            }
        }
        if entries.is_empty() && searching {
            ui.weak(format!("Nothing in the project's assets matches \"{}\".", s.assets.search.trim()));
        } else if entries.is_empty() {
            ui.weak("Empty folder. Drag models, textures and other files here from the file manager, or right-click > Import New Asset…");
        }
        let layout = if grid { egui::Layout::left_to_right(egui::Align::TOP).with_main_wrap(true) } else { *ui.layout() };
        ui.with_layout(layout, |ui| {
        if grid {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        }
            for entry in entries {
                let rel = entry
                    .path
                    .strip_prefix(&assets_root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| entry.name.clone());
                let inspected = if entry.is_dir {
                    s.assets.selected_folder.as_deref() == Some(rel.as_str())
                } else {
                    world.resource::<super::inspector::InspectedAsset>().0.as_deref() == Some(rel.as_str())
                };
                let resp = if grid {
                    asset_tile(ui, world, &entry, &rel, inspected, tile)
                } else {
                    let shown = if searching { rel.as_str() } else { entry.name.as_str() };
                    let label = format!("{} {}", file_icon(&entry.name, entry.is_dir), shown);
                    ui.add(egui::Button::selectable(inspected, label).sense(egui::Sense::click_and_drag()))
                };
                // Click a file: show it in the Inspector (like Unity's Project window).
                if resp.clicked() && !entry.is_dir {
                    world.resource_mut::<crate::state::Selection>().clear();
                    world.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel.clone());
                    s.assets.selected_folder = None;
                } else if resp.clicked() {
                    select_folder(world, s, Some(rel.clone()));
                }
                let resp = match (entry.is_dir, grid) {
                    (true, false) => resp,
                    (true, true) => resp.on_hover_text(&entry.name),
                    (false, _) => resp.on_hover_text(format!("{rel}\n{} KB", entry.size / 1024 + 1)),
                };
                // Drop a file on a folder: move it there (references follow).
                if entry.is_dir {
                    s.assets.add_drop_target(ui, resp.rect, PathBuf::from(&rel));
                    if let Some(p) = resp.dnd_release_payload::<AssetPayload>() {
                        let name = p.relative.rsplit('/').next().unwrap_or(&p.relative).to_string();
                        queue_move(s, p.relative.clone(), format!("{rel}/{name}"));
                    } else if resp.dnd_hover_payload::<AssetPayload>().is_some() {
                        drop_highlight(ui, resp.rect);
                    }
                }
                if !entry.is_dir {
                    resp.dnd_set_drag_payload(AssetPayload { relative: rel.clone() });
                }
                if let Some((pinged, t)) = &s.assets.ping
                    && *pinged == rel
                    && now - t < 2.0
                {
                    ui.painter().rect_stroke(resp.rect.expand(1.0), 3.0, egui::Stroke::new(2.0f32, super::hierarchy::PING), egui::StrokeKind::Outside);
                    if !std::mem::replace(&mut s.assets.ping_scrolled, true) {
                        resp.scroll_to_me(Some(egui::Align::Center));
                    }
                    ui.ctx().request_repaint();
                }
                if resp.double_clicked() {
                    if entry.is_dir {
                        s.assets.show_folder(PathBuf::from(&rel));
                        s.assets.search.clear();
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
                    if !entry.is_dir {
                        ui.separator();
                    }
                    // Create / Import into the folder itself, or the file's folder.
                    let folder = if entry.is_dir { rel.clone() } else { rel.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_string()) };
                    folder_actions(ui, s, &folder);
                    ui.separator();
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(rel.clone());
                        ui.close();
                    }
                    if ui.button(crate::asset_import::SHOW_IN_FILE_MANAGER).clicked() {
                        crate::asset_import::show_in_file_manager(&entry.path);
                        ui.close();
                    }
                    ui.separator();
                    rename_delete_items(ui, world, s, &rel, &entry.name);
                });
            }
        });
    });
    // Files from the OS over the editor: light up where they would go (the
    // folder under the mouse, else the shown folder's listing) and say so.
    if let Some(p) = os_hover {
        let over_folder = s.assets.drop_target_at(p).filter(|_| panel_rect.contains(p)).map(|(r, _)| *r);
        drop_highlight(ui, over_folder.unwrap_or(files_rect));
        let folder = if over_folder.is_some() { s.assets.drop_folder(Some(p)) } else { s.assets.drop_folder(None) };
        let count = crate::asset_import::hover_count(world);
        let what = if count == 1 { "1 file".to_string() } else { format!("{count} files") };
        let into = if folder.is_empty() { "assets/".to_string() } else { format!("{folder}/") };
        ui.painter().text(
            files_rect.left_bottom() + egui::vec2(6.0, -6.0),
            egui::Align2::LEFT_BOTTOM,
            format!("Drop to import {what} into {into}"),
            egui::FontId::proportional(12.0),
            ui.visuals().strong_text_color(),
        );
    }
}

/// The Assets panel shows the folder tree beside the listing from this width on.
const TWO_COLUMNS_MIN: f32 = 420.0;

/// Move a file or folder (after the UI pass) and say what was updated.
fn queue_move(s: &mut EditorUiState, from: String, to: String) {
    s.queue(move |w| {
        let msg = match crate::asset_ops::move_asset(w, &from, &to) {
            Ok(m) => crate::asset_ops::summary(&from, &to, &m),
            Err(e) => e,
        };
        crate::state::set_status(w, msg);
    });
    s.assets.invalidate();
}

/// A folder that takes the file being dragged over it.
fn drop_highlight(ui: &egui::Ui, rect: egui::Rect) {
    ui.painter().rect_stroke(rect, 3.0, egui::Stroke::new(1.5f32, ui.visuals().selection.stroke.color), egui::StrokeKind::Inside);
}

/// One folder of the tree (and its open subfolders): click to show (and
/// select) it, the arrow opens it, right-click for its menu. The shown
/// folder is highlighted.
fn folder_node(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, root: &Path, rel: PathBuf, name: &str, depth: usize) {
    let subfolders = s.assets.subfolders(root, &rel).to_vec();
    let is_root = rel.as_os_str().is_empty();
    let open = is_root || s.assets.open_folders.contains(&rel);
    let folder = rel.to_string_lossy().replace('\\', "/");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.add_space(depth as f32 * 12.0);
        if subfolders.is_empty() || is_root {
            ui.add_space(16.0);
        } else if ui.add(egui::Button::new(if open { "⏷" } else { "⏵" }).frame(false).min_size(egui::vec2(14.0, 0.0))).clicked() {
            if open {
                s.assets.open_folders.remove(&rel);
            } else {
                s.assets.open_folders.insert(rel.clone());
            }
        }
        let icon = if open && !subfolders.is_empty() { "🗁" } else { "🗀" };
        let resp = ui.add(egui::Button::selectable(s.assets.current == rel, format!("{icon} {name}")));
        s.assets.add_drop_target(ui, resp.rect, rel.clone());
        if resp.clicked() {
            s.assets.search.clear();
            s.assets.show_folder(rel.clone());
            select_folder(world, s, (!is_root).then(|| folder.clone()));
        }
        // Drop a file on a folder: move it there (references follow).
        if let Some(p) = resp.dnd_release_payload::<AssetPayload>() {
            let file = p.relative.rsplit('/').next().unwrap_or(&p.relative).to_string();
            queue_move(s, p.relative.clone(), if is_root { file } else { format!("{folder}/{file}") });
        } else if resp.dnd_hover_payload::<AssetPayload>().is_some() {
            drop_highlight(ui, resp.rect);
        }
        if resp.double_clicked() && !subfolders.is_empty() && !is_root {
            if open {
                s.assets.open_folders.remove(&rel);
            } else {
                s.assets.open_folders.insert(rel.clone());
            }
        }
        resp.context_menu(|ui| {
            folder_actions(ui, s, &folder);
            ui.separator();
            if ui.button(crate::asset_import::SHOW_IN_FILE_MANAGER).clicked() {
                crate::asset_import::show_in_file_manager(&root.join(&rel));
                ui.close();
            }
            if !is_root {
                ui.separator();
                rename_delete_items(ui, world, s, &folder, name);
            }
        });
    });
    if open {
        for sub in subfolders {
            folder_node(ui, world, s, root, rel.join(&sub), &sub, depth + 1);
        }
    }
}

/// A folder clicked in the tree or the listing: selected, like Unity (F2
/// renames it; None for the assets folder itself). The Inspector lets go of
/// the file it showed.
fn select_folder(world: &mut World, s: &mut EditorUiState, folder: Option<String>) {
    s.assets.selected_folder = folder;
    world.resource_mut::<super::inspector::InspectedAsset>().0 = None;
}

/// Right-click on empty space (the listing or the tree): for the shown folder `dir`.
fn background_menu(ui: &mut egui::Ui, s: &mut EditorUiState, dir: &Path) {
    let folder = s.assets.current.to_string_lossy().replace('\\', "/");
    folder_actions(ui, s, &folder);
    ui.separator();
    if ui.button(crate::asset_import::SHOW_IN_FILE_MANAGER).clicked() {
        crate::project_ops::open_in_file_manager(dir);
        ui.close();
    }
}

/// The menu items for a folder (relative to assets/, "" = assets/ itself),
/// like Unity's Project window: Create (the ➕ menu's items, made in that
/// folder), Import New Asset… and Refresh.
fn folder_actions(ui: &mut egui::Ui, s: &mut EditorUiState, folder: &str) {
    ui.menu_button("Create", |ui| {
        create_menu(ui, s);
        // An item was picked: its name row creates in the shown folder, so show this one.
        if ui.will_parent_close() {
            s.assets.search.clear();
            s.assets.show_folder(PathBuf::from(folder));
        }
    });
    if ui.button("Import New Asset…").on_hover_text("Copy files from anywhere on disk into this folder").clicked() {
        let folder = folder.to_string();
        s.queue(move |w| crate::asset_import::open_import_dialog(w, folder));
        ui.close();
    }
    if ui.button("Refresh").on_hover_text("Read the files again and import changed FBX models (Unity's Assets > Refresh)").clicked() {
        s.queue(|w| {
            crate::model_import::prepare_all(w);
            crate::refresh::refresh(w);
        });
        s.assets.invalidate();
        ui.close();
    }
}

/// Rename… and Delete… for a file or folder (`rel` relative to assets/).
fn rename_delete_items(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str, name: &str) {
    if ui.button("Rename…").on_hover_text("Scenes, prefabs and materials that use it are updated").clicked() {
        start_rename(s, rel, name);
        ui.close();
    }
    if ui.button("Delete…").clicked() {
        match crate::asset_ops::uses(world, rel) {
            Ok(u) => s.dialog = super::Dialog::DeleteAsset { rel: rel.to_string(), used_by: u.data, named_in: u.code },
            Err(e) => crate::state::set_status(world, e),
        }
        ui.close();
    }
}

/// Open the Rename row (under the toolbar) for `rel`, named `name` now.
fn start_rename(s: &mut EditorUiState, rel: &str, name: &str) {
    s.assets.renaming = Some(rel.to_string());
    s.assets.rename_to = Some(name.to_string());
}

/// F2 with the Assets panel last clicked: rename the file shown in the
/// Inspector, else the selected folder (the Rename row, as right-click >
/// Rename…; scenes, prefabs and materials that use it are updated).
pub(crate) fn start_rename_selected(world: &mut World, s: &mut EditorUiState) {
    let Some(root) = world.resource::<EditorState>().mode.assets_dir() else { return };
    let file = world.resource::<super::inspector::InspectedAsset>().0.clone();
    let target = file.or_else(|| s.assets.selected_folder.clone()).filter(|rel| !rel.is_empty() && root.join(rel).exists());
    let Some(rel) = target else { return };
    let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
    start_rename(s, &rel, &name);
    s.open_tab(super::EditorTab::Assets);
}

/// After an import (`UiRequest::ShowAsset`): show `rel`'s folder with it
/// selected and highlighted for a moment, like Unity selects what it imported.
pub(crate) fn reveal(world: &mut World, s: &mut EditorUiState, rel: &str) {
    let Some(root) = world.resource::<EditorState>().mode.assets_dir() else { return };
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    s.assets.search.clear();
    s.assets.show_folder(Path::new(rel).parent().map(Path::to_path_buf).unwrap_or_default());
    if root.join(rel).is_dir() {
        select_folder(world, s, Some(rel.to_string()));
    } else {
        s.assets.selected_folder = None;
        world.resource_mut::<crate::state::Selection>().clear();
        world.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel.to_string());
    }
    s.assets.ping = Some((rel.to_string(), now));
    s.assets.reset_ping_scroll();
    s.open_tab(super::EditorTab::Assets);
}

/// One tile of the grid view: thumbnail (image, material ball or icon) and name.
fn asset_tile(ui: &mut egui::Ui, world: &mut World, entry: &FileEntry, rel: &str, selected: bool, size: f32) -> egui::Response {
    const LABEL_H: f32 = 30.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size + LABEL_H), egui::Sense::click_and_drag());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals().clone();
    if selected {
        painter.rect_filled(rect, 4.0, visuals.selection.bg_fill);
    } else if resp.hovered() {
        painter.rect_filled(rect, 4.0, visuals.widgets.hovered.weak_bg_fill);
    }
    let pic = egui::Rect::from_min_size(rect.min + egui::vec2(4.0, 4.0), egui::vec2(size - 8.0, size - 8.0));
    let icon = |painter: &egui::Painter, dim: bool| {
        let color = if dim { visuals.weak_text_color() } else { visuals.text_color() };
        painter.text(pic.center(), egui::Align2::CENTER_CENTER, file_icon(&entry.name, entry.is_dir), egui::FontId::proportional(size * 0.42), color);
    };
    if entry.is_dir {
        icon(&painter, false);
    } else if is_image(&entry.name) {
        match crate::thumbnails::thumbnail(world, &entry.path, entry.modified) {
            crate::thumbnails::ThumbView::Ready(tex, px) => {
                let scale = (pic.width() / px.x).min(pic.height() / px.y);
                let r = egui::Rect::from_center_size(pic.center(), px * scale);
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(tex, r, uv, egui::Color32::WHITE);
            }
            crate::thumbnails::ThumbView::Pending => icon(&painter, true),
            crate::thumbnails::ThumbView::Unavailable => icon(&painter, false),
        }
    } else if editor_runtime::material_asset::is_material_file(&entry.name) {
        match crate::material_ops::current(world, rel) {
            Some(spec) => paint_material_ball(&painter, pic, &spec),
            None => icon(&painter, true),
        }
    } else {
        icon(&painter, false);
    }
    // Like Unity: names without the extension (the tooltip has the full path).
    let shown = if entry.is_dir { entry.name.as_str() } else { display_stem(&entry.name) };
    let mut job = egui::text::LayoutJob::simple(shown.to_string(), egui::FontId::proportional(11.0), visuals.text_color(), size - 4.0);
    job.wrap.max_rows = 2;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.min.y + size + 1.0);
    painter.galley(pos, galley, visuals.text_color());
    resp
}

/// `gold.material.ron` -> `gold`, `level.scn.ron` -> `level`, `brick.png` -> `brick`.
fn display_stem(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for double in [".material.ron", ".scn.ron"] {
        if lower.ends_with(double) {
            return &name[..name.len() - double.len()];
        }
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

/// A shaded ball in the material's colours: base colour with a light falloff,
/// a highlight that shrinks and sharpens as roughness goes down, metals tint
/// the highlight, emissive adds a glow ring.
fn paint_material_ball(painter: &egui::Painter, r: egui::Rect, m: &editor_runtime::MaterialSpec) {
    let c = r.center();
    let rad = r.width().min(r.height()) * 0.42;
    let base = m.base_color.to_srgba();
    let em = m.emissive.to_srgba();
    let glow = m.emissive_strength.max(0.0);
    let metal = m.metallic.clamp(0.0, 1.0);
    let rough = m.roughness.clamp(0.0, 1.0);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u8;
    // k: 0 at the rim (dark) .. 1 at the lit spot.
    let shade = |k: f32| {
        let d = (0.18 + 0.92 * k) * (1.0 - 0.3 * metal);
        egui::Color32::from_rgb(
            byte(base.red * d + em.red * glow * 0.8),
            byte(base.green * d + em.green * glow * 0.8),
            byte(base.blue * d + em.blue * glow * 0.8),
        )
    };
    // One vertex-coloured mesh: rings from the lit spot out to the rim, so the
    // shading is a smooth gradient (stacked circles show their AA edges).
    let light = egui::vec2(-0.32, -0.36) * rad;
    const SEGMENTS: usize = 48;
    const RINGS: usize = 6;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(c + light, shade(1.0));
    for ring in 1..=RINGS {
        let t = ring as f32 / RINGS as f32;
        let k = 1.0 - t * t;
        for s in 0..SEGMENTS {
            let a = s as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            let rim = c + egui::vec2(a.cos(), a.sin()) * rad;
            mesh.colored_vertex(c + light + (rim - (c + light)) * t, shade(k));
        }
    }
    let ring_start = |ring: usize| 1 + (ring - 1) * SEGMENTS;
    for s in 0..SEGMENTS {
        let n = (s + 1) % SEGMENTS;
        mesh.add_triangle(0, (ring_start(1) + s) as u32, (ring_start(1) + n) as u32);
        for ring in 1..RINGS {
            let (i0, i1) = (ring_start(ring), ring_start(ring + 1));
            mesh.add_triangle((i0 + s) as u32, (i1 + s) as u32, (i1 + n) as u32);
            mesh.add_triangle((i0 + s) as u32, (i1 + n) as u32, (i0 + n) as u32);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    // Anti-aliased silhouette (mesh edges are not).
    painter.circle_stroke(c, rad, egui::Stroke::new(1.0f32, shade(0.0)));
    let gloss = 1.0 - rough;
    if gloss > 0.02 {
        let (sr, sg, sb) = if metal > 0.5 {
            (byte(base.red * 0.5 + 0.5), byte(base.green * 0.5 + 0.5), byte(base.blue * 0.5 + 0.5))
        } else {
            (255, 255, 255)
        };
        // Soft highlight: a few stacked translucent discs, sharper when glossy.
        let size = rad * (0.08 + 0.22 * rough);
        for (scale, strength) in [(1.8, 0.15), (1.3, 0.3), (1.0, 0.6)] {
            let alpha = byte(gloss * gloss * strength);
            painter.circle_filled(c + light * 1.05, size * scale, egui::Color32::from_rgba_unmultiplied(sr, sg, sb, alpha));
        }
    }
    if glow * em.red.max(em.green).max(em.blue) > 0.05 {
        let ring = egui::Color32::from_rgba_unmultiplied(byte(em.red), byte(em.green), byte(em.blue), 170);
        painter.circle_stroke(c, rad + 1.5, egui::Stroke::new(2.5f32, ring));
    }
    if !m.texture.is_empty() {
        painter.text(r.right_bottom(), egui::Align2::RIGHT_BOTTOM, "🖼", egui::FontId::proportional(12.0), egui::Color32::WHITE);
    }
}

/// A model file: glTF / GLB, or FBX (placed as its generated GLB).
pub fn is_model(name: &str) -> bool {
    crate::model_import::is_model_file(name)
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
    } else if editor_runtime::animator::is_animator_file(&name) {
        // Unity: it opens in the Animator window (the Inspector shows its lists).
        world.resource_mut::<crate::state::Selection>().clear();
        world.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel.to_string());
        super::animator_window::open(world, rel, None);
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

/// A "New …:" row under the Assets toolbar while `slot` holds a name: the
/// name field (focused with its text selected when the row opens, so typing
/// replaces the default, like Unity), one button per `creates` entry (text,
/// hover; Enter is the first) and Cancel. Returns the name and the button
/// pressed; Create and Cancel close the row.
/// The Assets tab's Create menu (its ➕, and a right-click on empty space):
/// each item asks for a name in the current folder.
fn create_menu(ui: &mut egui::Ui, s: &mut EditorUiState) {
    if ui.button("📁 Folder").clicked() {
        s.assets.new_folder_name = Some("New Folder".into());
        ui.close();
    }
    ui.separator();
    if ui.button("📜 Script").on_hover_text("A commented .rhai template; drag it onto an object").clicked() {
        s.assets.new_script_name = Some("new_script".into());
        ui.close();
    }
    if ui.button("🎨 Material").on_hover_text("A material file, shared by every object you drop it on").clicked() {
        s.assets.new_material_name = Some("new_material".into());
        ui.close();
    }
    if ui.button("◎ Physics Material").on_hover_text("Friction and bounciness for colliders (Unity's Physic Material): drop it on an object with a Collider3d").clicked() {
        s.assets.new_physics_material_name = Some("new_physics_material".into());
        ui.close();
    }
    if ui
        .button("▶ Animator Controller")
        .on_hover_text("States, transitions and parameters that play a model's clips (Unity's Animator Controller): drop it on a model object")
        .clicked()
    {
        s.assets.new_animator_name = Some("new_animator".into());
        ui.close();
    }
    if ui.button("✨ Shader").on_hover_text("An object shader or a full-screen effect (commented .wgsl templates)").clicked() {
        s.assets.new_shader_name = Some("new_shader".into());
        ui.close();
    }
}

fn prompt_row(ui: &mut egui::Ui, label: &str, slot: &mut Option<String>, creates: &[(&str, &str)]) -> Option<(String, usize)> {
    let name = slot.as_mut()?;
    let id = egui::Id::new(("assets_name_prompt", label));
    let mut choice: Option<Option<usize>> = None;
    ui.horizontal(|ui| {
        ui.label(label);
        let mut field = egui::TextEdit::singleline(name).id(id).show(ui);
        let opened = ui.data_mut(|d| !std::mem::replace(d.get_temp_mut_or_default::<bool>(id), true));
        if opened {
            field.response.request_focus();
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(name.chars().count()));
            field.state.cursor.set_char_range(Some(all));
            field.state.store(ui.ctx(), id);
        }
        let enter = field.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        // Escape cancels (taken here, so it doesn't also clear the selection).
        if field.response.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            choice = Some(None);
        }
        for (i, (text, hover)) in creates.iter().enumerate() {
            let button = ui.button(*text);
            let button = if hover.is_empty() { button } else { button.on_hover_text(*hover) };
            if button.clicked() || (i == 0 && enter) {
                choice = Some(Some(i));
            }
        }
        if ui.button("Cancel").clicked() {
            choice = Some(None);
        }
    });
    let choice = choice?;
    ui.data_mut(|d| d.remove::<bool>(id));
    let name = slot.take()?;
    choice.map(|i| (name, i))
}
