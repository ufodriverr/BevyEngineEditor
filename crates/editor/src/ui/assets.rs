//! Assets panel. Standalone: browse the project's assets folder (open scenes,
//! drag models into the scene). Attached: list the assets loaded in memory.

use std::path::{Path, PathBuf};

use bevy::asset::UntypedAssetId;
use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;
use super::inspector::InspectedAsset;
use super::rename::RenameEnd;
use crate::model_extract::{SubAsset, SubAssetKind};
use crate::state::EditorState;

/// The Scripts root: the project's Rust code (`src/`) beside the assets folder.
pub(crate) mod scripts;
pub use scripts::ScriptPayload;

/// What the panel's listing shows: the assets folder, or the project's Rust
/// code (the Scripts root, `src/`; see [`scripts`]). Asset operations (moves,
/// thumbnails, reference rewrites, `.meta`, model parts) belong to the first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrowserRoot {
    #[default]
    Assets,
    Scripts,
}

/// Drag payload for files dragged out of the Assets panel. Dragging one file
/// of a multi-selection drags them all (Unity): a drop target that takes
/// several reads the panel's selection ([`AssetBrowserState::selection`]).
#[derive(Clone, Debug)]
pub struct AssetPayload {
    /// Path relative to the assets folder, with forward slashes.
    pub relative: String,
}

/// Create > Data Asset > <type>: the name row for a new data asset file.
#[derive(Clone, Debug)]
pub struct NewDataAsset {
    /// The type's full path (a registered data asset type).
    pub type_path: String,
    /// Its short name, for the row's label.
    pub short: String,
    /// The name typed (the row is open while it is Some).
    pub name: Option<String>,
}

/// Drag payload for a model's part (a clip, material, mesh, texture or its
/// skeleton) dragged from under its model in the Assets panel, as Unity
/// drags a model's clips out of the Project window: clip fields take it.
#[derive(Clone, Debug)]
pub struct SubAssetPayload(pub SubAsset);

#[derive(Default)]
pub struct AssetBrowserState {
    /// Which root the listing shows (the folder tree shows both).
    pub root: BrowserRoot,
    /// The Scripts root's folder, selection and listing.
    pub scripts: scripts::ScriptsState,
    /// Create > Rust Script: the name row (open while it is Some).
    pub new_rust_script_name: Option<String>,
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
    pub new_mask_name: Option<String>,
    pub new_mixer_name: Option<String>,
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
    /// The files and folders picked in the listing (relative to assets/), in
    /// the order they were picked: the last is the active one, the one the
    /// Inspector shows (Unity's active object). Read it through
    /// [`Self::selection`].
    selected: Vec<String>,
    /// Where a Shift+click range starts: the row last clicked without Shift.
    range_anchor: Option<String>,
    /// A model's part clicked in the listing (the Inspector shows its model).
    selected_sub: Option<SubAsset>,
    /// Models shown expanded in the listing (their parts as rows under
    /// them, like Unity's Project window); not saved.
    expanded_models: std::collections::HashSet<String>,
    /// The parts of the expanded models (read once, until files change).
    sub_assets: std::collections::HashMap<String, Vec<SubAsset>>,
    /// Where the Rename row was drawn this UI pass (a press outside it keeps
    /// the name: `ui::rename`).
    pub(crate) rename_rect: Option<egui::Rect>,
    pub new_scene_name: Option<String>,
    /// Create > Data Asset: the open name row, with its type.
    pub new_data_asset: Option<NewDataAsset>,
    /// The data asset types the game registered (type path, short name), for
    /// Create > Data Asset: read on the first draw (they are registered at
    /// start-up and don't change while the editor runs).
    data_types: Option<Vec<(String, String)>>,
    /// The listing's rows as drawn this UI pass (`editor.assets_rows`).
    drawn_rows: Vec<DrawnRow>,
}

/// A row of the listing as drawn (for `editor.assets_rows`).
#[derive(Clone, Debug)]
struct DrawnRow {
    rect: egui::Rect,
    /// The file or folder (for a part: its model), relative to assets/.
    path: String,
    is_dir: bool,
    selected: bool,
    /// A model: whether its parts are shown (None: not a model).
    expanded: Option<bool>,
    /// A model's open / close arrow.
    arrow: Option<egui::Rect>,
    /// A model's part.
    sub: Option<SubAsset>,
    /// Inside the panel's visible area (a click there reaches it).
    visible: bool,
}

/// How a click picks rows (Unity's Project window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickPick {
    /// A plain click: that row alone.
    Only,
    /// Ctrl+click: add it, or take it out.
    Toggle,
    /// Shift+click: the rows from the range anchor to it, in listing order.
    Range,
}

impl ClickPick {
    pub fn from_modifiers(m: egui::Modifiers) -> Self {
        if m.shift {
            ClickPick::Range
        } else if m.command || m.ctrl {
            ClickPick::Toggle
        } else {
            ClickPick::Only
        }
    }
}

/// The selection after a click on `clicked` (`current`: the selection, the
/// active one last; `order`: the listing's rows in order; `anchor`: where a
/// Shift range starts). The clicked row ends up last (active), except when
/// Ctrl+click takes it out.
pub fn picked(current: &[String], order: &[String], anchor: Option<&str>, clicked: &str, pick: ClickPick) -> Vec<String> {
    match pick {
        ClickPick::Only => vec![clicked.to_string()],
        ClickPick::Toggle => {
            let mut rows: Vec<String> = current.iter().filter(|r| *r != clicked).cloned().collect();
            if rows.len() == current.len() {
                rows.push(clicked.to_string());
            }
            rows
        }
        ClickPick::Range => {
            let at = |r: &str| order.iter().position(|o| o == r);
            let (Some(a), Some(b)) = (anchor.and_then(at), at(clicked)) else { return vec![clicked.to_string()] };
            let (lo, hi) = (a.min(b), a.max(b));
            let mut rows: Vec<String> = order[lo..=hi].iter().filter(|r| *r != clicked).cloned().collect();
            rows.push(clicked.to_string());
            rows
        }
    }
}

/// `paths` without those inside another of them (a folder takes its files
/// along when it moves or is deleted), each once.
pub fn outermost(paths: &[String]) -> Vec<String> {
    let inside = |p: &str, folder: &str| p.len() > folder.len() && p.starts_with(folder) && p.as_bytes()[folder.len()] == b'/';
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        if !out.contains(p) && !paths.iter().any(|q| inside(p, q)) {
            out.push(p.clone());
        }
    }
    out
}

/// Where `from` goes when dropped on `folder` ("" = assets/ itself), or None
/// when it is there already or would go into itself.
pub fn move_target(from: &str, folder: &str) -> Option<String> {
    let name = from.rsplit('/').next().unwrap_or(from);
    let to = if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") };
    let into_itself = folder == from || folder.starts_with(&format!("{from}/"));
    (to != from && !into_itself).then_some(to)
}

impl AssetBrowserState {
    /// Files changed: read the folder (and a search's list, the tree) again.
    pub fn invalidate(&mut self) {
        self.cache = None;
        self.tree = None;
        self.folders.clear();
        self.sub_assets.clear();
        self.scripts.invalidate();
    }

    /// What is selected in the panel: the files and folders picked (the
    /// active one last) while the active one is still the file the Inspector
    /// shows (`inspected`) or the selected folder; else just that one
    /// (something else chose it: an import, a search, a ping). Empty while a
    /// model's part is selected.
    pub fn selection(&self, inspected: Option<&str>) -> Vec<String> {
        if self.sub_selected(inspected).is_some() {
            return Vec::new();
        }
        let Some(active) = inspected.or(self.selected_folder.as_deref()) else { return Vec::new() };
        if self.selected.last().is_some_and(|last| last == active) { self.selected.clone() } else { vec![active.to_string()] }
    }

    /// The model part selected in the listing, while the Inspector shows its model.
    pub fn sub_selected(&self, inspected: Option<&str>) -> Option<&SubAsset> {
        self.selected_sub.as_ref().filter(|sub| self.selected.is_empty() && inspected == Some(sub.model.as_str()))
    }

    /// The Rename row is open.
    pub(crate) fn rename_open(&self) -> bool {
        self.rename_to.is_some()
    }

    /// The parts of model `model` (read once, until files change). An empty
    /// list is not kept: the model may still be being read.
    fn sub_assets_of(&mut self, world: &mut World, model: &str) -> Vec<SubAsset> {
        if let Some(list) = self.sub_assets.get(model) {
            return list.clone();
        }
        let list = crate::model_extract::sub_assets(world, model);
        if !list.is_empty() {
            self.sub_assets.insert(model.to_string(), list.clone());
        }
        list
    }

    /// Show folder `rel` (relative to assets/), its parents open in the tree.
    pub fn show_folder(&mut self, rel: PathBuf) {
        let mut parent = rel.clone();
        while parent.pop() && !parent.as_os_str().is_empty() {
            self.open_folders.insert(parent.clone());
        }
        self.root = BrowserRoot::Assets;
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
        self.drawn_rows.clear();
        self.scripts.begin_ui_pass();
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
    } else if n.ends_with(".shadergraph.ron") {
        "✨"
    } else if n.ends_with(".physics.ron") {
        "◎"
    } else if n.ends_with(".animator.ron") {
        "▶"
    } else if n.ends_with(".anim.ron") {
        "⏵"
    } else if n.ends_with(".mask.ron") {
        "☰"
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
    if s.assets.data_types.is_none() {
        let types = world.get_resource::<editor_runtime::data_asset::DataAssetTypes>();
        s.assets.data_types =
            Some(types.map(|t| t.entries.iter().map(|e| (e.type_path.clone(), e.name.clone())).collect()).unwrap_or_default());
    }
    // Files the OS drags over the editor: where they are (to light up the folder that takes them).
    let os_hover = crate::asset_import::hover_point(world, s.pixels_per_point);
    let panel_rect = ui.clip_rect();
    // The project's Rust code: the Scripts root beside the assets folder.
    let project_dir = world.resource::<EditorState>().mode.project_dir().cloned().unwrap_or_default();
    let has_code = s.assets.scripts.has_code(&project_dir);
    let scripts_shown = s.assets.root == BrowserRoot::Scripts;
    let shown_dir = if scripts_shown { s.assets.scripts.shown_dir(&project_dir) } else { dir.clone() };

    // As Unity's Project window: Create (+) and the search on top, the folder
    // path under them (it wraps instead of running under the buttons when the
    // panel is narrow).
    ui.horizontal(|ui| {
        ui.menu_button("➕", |ui| {
            create_menu(ui, s);
            // An asset item picked while the Scripts root is shown: it is made in the assets folder, so show that.
            if ui.will_parent_close() && s.assets.root == BrowserRoot::Scripts && s.assets.new_rust_script_name.is_none() {
                s.assets.root = BrowserRoot::Assets;
            }
        })
        .response
        .on_hover_text("Create a Rust script, folder, material, shader … here");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("⟳").on_hover_text("Refresh").clicked() {
                s.assets.invalidate();
            }
            if ui.button("📂").on_hover_text("Show in file manager").clicked() {
                crate::project_ops::open_in_file_manager(&shown_dir);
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
        if scripts_shown {
            // The Scripts root's path instead (`src › bin`).
            scripts::breadcrumbs(ui, s);
            return;
        }
        let mut acc = PathBuf::new();
        for comp in s.assets.current.clone().components() {
            acc.push(comp);
            ui.label("›");
            if ui.button(comp.as_os_str().to_string_lossy()).clicked() {
                s.assets.show_folder(acc.clone());
            }
        }
        if has_code {
            ui.separator();
            scripts::root_button(ui, s);
        }
    });
    let create_rust_script = prompt_row(ui, "New Rust script:", &mut s.assets.new_rust_script_name, &[("Create", "")]);
    if let Some((name, _)) = create_rust_script {
        // Always src/<name>.rs, whichever folder is shown (the module's place in lib.rs).
        s.queue(move |w| scripts::create(w, &name));
        s.assets.invalidate();
    }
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
            ("Shader Graph", "A node graph (Lit: a Base Color property into Base Color); opens in the Shader Graph window"),
            ("Unlit Graph", "A node graph that is not lit (plus fog)"),
        ],
    );
    if let Some((name, button)) = create_shader {
        let dir2 = dir.clone();
        s.queue(move |w| match button {
            2 => crate::shadergraph_ops::new_graph_file(w, &dir2, &name, editor_shaders::graph::Lighting::Lit),
            3 => crate::shadergraph_ops::new_graph_file(w, &dir2, &name, editor_shaders::graph::Lighting::Unlit),
            _ => crate::project_ops::new_shader_file(w, &dir2, &name, button == 1),
        });
        s.assets.invalidate();
    }
    let create_script = prompt_row(ui, "New Rhai script:", &mut s.assets.new_script_name, &[("Create", "")]).map(|(n, _)| n);
    let label = rename_label(s.assets.renaming.as_deref().unwrap_or(""));
    let row = ui.scope(|ui| prompt_row(ui, &label, &mut s.assets.rename_to, &[("Rename", "")]));
    if s.assets.rename_to.is_some() {
        // A press outside the row keeps the name (`ui::rename`).
        s.assets.rename_rect = Some(row.response.rect);
    }
    if let Some((name, _)) = row.inner
        && let Some(from) = s.assets.renaming.take()
    {
        commit_rename(s, from, &name);
    }
    if s.assets.rename_to.is_none() {
        // Cancel closed the row.
        s.assets.renaming = None;
    }
    if let Some((name, _)) = prompt_row(ui, "New scene:", &mut s.assets.new_scene_name, &[("Create", "")]) {
        let dir2 = dir.clone();
        s.queue(move |w| {
            if let Some(path) = crate::project_ops::new_scene_file(w, &dir2, &name)
                && let Some(rel) = crate::project_ops::assets_relative(w, &path)
            {
                w.resource_mut::<crate::state::Selection>().clear();
                w.resource_mut::<InspectedAsset>().0 = Some(rel);
            }
        });
        s.assets.invalidate();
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
    if let Some(pending) = s.assets.new_data_asset.as_mut() {
        let label = format!("New {}:", pending.short);
        let created = prompt_row(ui, &label, &mut pending.name, &[("Create", "")]);
        // Create and Cancel close the row.
        if pending.name.is_none() {
            let type_path = pending.type_path.clone();
            s.assets.new_data_asset = None;
            if let Some((name, _)) = created {
                let dir2 = dir.clone();
                s.queue(move |w| match crate::data_asset_ops::create_file(w, &dir2, &type_path, &name, None) {
                    Ok(rel) => {
                        w.resource_mut::<crate::state::Selection>().clear();
                        w.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel);
                    }
                    Err(e) => crate::state::set_status(w, e),
                });
                s.assets.invalidate();
            }
        }
    }
    if let Some((name, _)) = prompt_row(ui, "New Audio Mixer:", &mut s.assets.new_mixer_name, &[("Create", "")]) {
        let dir2 = dir.clone();
        s.queue(move |w| crate::mixer_ops::new_mixer_file(w, &dir2, &name));
        s.assets.invalidate();
    }
    if let Some((name, _)) = prompt_row(ui, "New Avatar Mask:", &mut s.assets.new_mask_name, &[("Create", "")]) {
        let dir2 = dir.clone();
        s.queue(move |w| {
            if let Some(path) = crate::animator_ops::mask::new_mask_file(w, &dir2, &name, "")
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

    // Unity's two-column Project window: the folder tree on the left when the
    // panel is wide enough (one column when narrow, as Unity does). It holds
    // both roots: the assets folder and, for a project with Rust code, its
    // Scripts (src/).
    if ui.available_width() >= TWO_COLUMNS_MIN {
        let side = (ui.available_width() * 0.3).clamp(140.0, 260.0);
        egui::Panel::left("assets_folder_tree").resizable(false).exact_size(side).show_inside(ui, |ui| {
            // Empty space (behind the folders, which are drawn after it and take their own clicks).
            let background = ui.interact(ui.max_rect(), ui.id().with("assets_tree_background"), egui::Sense::click());
            egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("assets_tree_scroll").show(ui, |ui| {
                folder_node(ui, world, s, &assets_root, PathBuf::new(), "Assets", 0);
                if has_code {
                    scripts::tree(ui, world, s, &project_dir);
                }
            });
            // A click on empty space deselects (Unity).
            if background.clicked() {
                deselect(world, s);
            }
            background.context_menu(|ui| background_menu(ui, s, &dir));
        });
    }
    if s.assets.root == BrowserRoot::Scripts {
        // The Scripts root's listing: Rust files, none of the asset operations.
        scripts::listing(ui, world, s, &project_dir);
        return;
    }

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
    // The listing's empty space: a click deselects, right-click for Create /
    // Import (like Unity's Project window).
    let files_rect = ui.available_rect_before_wrap();
    let background = ui.interact(files_rect, ui.id().with("assets_files_background"), egui::Sense::click());
    if background.clicked() {
        deselect(world, s);
    }
    background.context_menu(|ui| background_menu(ui, s, &dir));
    // An object dragged in from the Hierarchy: a prefab here (Unity).
    super::prefab_stage::hierarchy_drop(ui, world, s, &background);
    let inspected = world.resource::<InspectedAsset>().0.clone();
    let selection = s.assets.selection(inspected.as_deref());
    let sub_selected = s.assets.sub_selected(inspected.as_deref()).cloned();
    let rel_of = |entry: &FileEntry| {
        entry.path.strip_prefix(&assets_root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| entry.name.clone())
    };
    // The rows in listing order (a Shift+click range follows it).
    let order: Vec<String> = entries.iter().map(rel_of).collect();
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
                let rel = rel_of(&entry);
                let selected = selection.contains(&rel);
                // A model shows its parts (clips, materials...) under it in the list (Unity).
                let model = !entry.is_dir && is_model(&entry.name);
                let expanded = model && s.assets.expanded_models.contains(&rel);
                let mut arrow = None;
                let resp = if grid {
                    asset_tile(ui, world, &entry, &rel, selected, tile)
                } else {
                    let shown = if searching { rel.as_str() } else { entry.name.as_str() };
                    // Prefabs 🔷; a variant also names its base.
                    let prefab = if entry.is_dir {
                        None
                    } else {
                        super::prefab_stage::scene_file_label(world, &entry.path, &rel, entry.modified)
                    };
                    let (icon, badge) = prefab.unwrap_or_else(|| (file_icon(&entry.name, entry.is_dir).to_string(), String::new()));
                    let label = format!("{icon} {shown}{badge}");
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if model {
                            let r = ui
                                .add(egui::Button::new(if expanded { "⏷" } else { "⏵" }).frame(false).min_size(egui::vec2(14.0, 0.0)))
                                .on_hover_text(if expanded {
                                    "Hide the model's parts"
                                } else {
                                    "Show the model's parts: materials, meshes, its skeleton and clips"
                                });
                            if r.clicked() {
                                set_expanded(s, &rel, !expanded);
                            }
                            arrow = Some(r.rect);
                        } else {
                            ui.add_space(16.0);
                        }
                        ui.add(egui::Button::selectable(selected, label).sense(egui::Sense::click_and_drag()))
                    })
                    .inner
                };
                // Click: show it in the Inspector (like Unity's Project window);
                // Ctrl+click adds or takes out, Shift+click picks a range.
                if resp.clicked() {
                    let pick = ui.input(|i| ClickPick::from_modifiers(i.modifiers));
                    let rows = picked(&selection, &order, s.assets.range_anchor.as_deref(), &rel, pick);
                    if pick != ClickPick::Range {
                        s.assets.range_anchor = Some(rel.clone());
                    }
                    select_rows(world, s, rows, &assets_root);
                }
                s.assets.drawn_rows.push(DrawnRow {
                    rect: resp.rect,
                    path: rel.clone(),
                    is_dir: entry.is_dir,
                    selected,
                    expanded: model.then_some(expanded),
                    arrow,
                    sub: None,
                    visible: ui.is_rect_visible(resp.rect),
                });
                let resp = match (entry.is_dir, grid) {
                    (true, false) => resp,
                    (true, true) => resp.on_hover_text(&entry.name),
                    (false, _) => resp.on_hover_text(format!("{rel}\n{} KB", entry.size / 1024 + 1)),
                };
                // Drop a file on a folder: move it there (references follow);
                // one of several selected files: all of them.
                if entry.is_dir {
                    s.assets.add_drop_target(ui, resp.rect, PathBuf::from(&rel));
                    if egui::DragAndDrop::has_payload_of_type::<AssetPayload>(ui.ctx())
                        && let Some(p) = resp.dnd_release_payload::<AssetPayload>()
                    {
                        drop_on_folder(s, &p.relative, &rel, &selection);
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
                        if is_scene(&entry.name)
                            && ui.button("🔷 Open Prefab").on_hover_text("Edit it by itself in Prefab Mode; the scene stays as it is").clicked()
                        {
                            let rel2 = rel.clone();
                            s.queue(move |w| super::prefab_stage::open_from_ui(w, &rel2));
                            ui.close();
                        }
                        if is_scene(&entry.name)
                            && ui.button("🔷 Create Prefab Variant").on_hover_text("A new prefab based on this one (Unity's Prefab Variant)").clicked()
                        {
                            let rel2 = rel.clone();
                            s.queue(move |w| {
                                w.resource_mut::<super::inspector::InspectedAsset>().0 = Some(rel2);
                                super::prefab_stage::create_variant_of_selected(w);
                            });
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
                        if editor_shaders::graph::is_graph_file(&entry.name) && ui.button("Open in Shader Graph").clicked() {
                            let rel2 = rel.clone();
                            s.queue(move |w| super::shader_graph_window::open(w, &rel2));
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
                    rename_delete_items(ui, world, s, &rel, &entry.name, &selection);
                });
                if expanded && !grid {
                    sub_asset_rows(ui, world, s, &rel, sub_selected.as_ref());
                }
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
    queue_moves(s, vec![(from, to)]);
}

/// Move files and folders (after the UI pass): one status line says what
/// moved and what was updated.
fn queue_moves(s: &mut EditorUiState, moves: Vec<(String, String)>) {
    if moves.is_empty() {
        return;
    }
    s.queue(move |w| {
        let mut done = Vec::new();
        let mut errors = Vec::new();
        // One undo step for the whole drag.
        for ((from, to), result) in moves.iter().zip(crate::asset_ops::move_assets(w, &moves)) {
            match result {
                Ok(m) => done.push(crate::asset_ops::summary(from, to, &m)),
                Err(e) => errors.push(e),
            }
        }
        let msg = if moves.len() == 1 {
            done.into_iter().chain(errors).next().unwrap_or_default()
        } else {
            let failed = errors.first().map(|e| format!("; {} failed: {e}", errors.len())).unwrap_or_default();
            format!("Moved {} of {} items{failed}", done.len(), moves.len())
        };
        crate::state::set_status(w, msg);
    });
    s.assets.invalidate();
}

/// A file dragged from the panel was dropped on folder `folder`: it moves
/// there; when it is one of several selected, they all do (Unity).
fn drop_on_folder(s: &mut EditorUiState, dragged: &str, folder: &str, selection: &[String]) {
    let group = if selection.len() > 1 && selection.iter().any(|r| r == dragged) { outermost(selection) } else { vec![dragged.to_string()] };
    let moves = group.into_iter().filter_map(|from| move_target(&from, folder).map(|to| (from, to))).collect();
    queue_moves(s, moves);
}

/// The Rename row's label for `rel` (also its name field's id).
fn rename_label(rel: &str) -> String {
    format!("Rename {rel}:")
}

/// Rename `from` (relative to assets/) to `name` in its folder, unless the
/// name is empty or the same.
fn commit_rename(s: &mut EditorUiState, from: String, name: &str) {
    let name = name.trim();
    let old = from.rsplit('/').next().unwrap_or(&from);
    if name.is_empty() || name == old {
        return;
    }
    let to = match from.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{name}"),
        None => name.to_string(),
    };
    queue_move(s, from, to);
}

/// End the Rename row (`ui::rename`: a press outside it keeps the typed
/// name, Escape the old one).
pub(crate) fn end_rename(ctx: &egui::Context, s: &mut EditorUiState, end: RenameEnd) {
    let (from, name) = (s.assets.renaming.take(), s.assets.rename_to.take());
    if let Some(from) = &from {
        // The next Rename row of this file selects its name again.
        ctx.data_mut(|d| d.remove::<bool>(prompt_id(&rename_label(from))));
    }
    if let (RenameEnd::Keep, Some(from), Some(name)) = (end, from, name) {
        commit_rename(s, from, &name);
    }
}

/// Pick these rows (files and folders relative to assets/, the active one
/// last): the Inspector shows the active file (a folder: nothing), like Unity.
fn select_rows(world: &mut World, s: &mut EditorUiState, rows: Vec<String>, root: &Path) {
    s.assets.selected_sub = None;
    match rows.last() {
        None => {
            s.assets.selected_folder = None;
            world.resource_mut::<InspectedAsset>().0 = None;
        }
        Some(active) if root.join(active).is_dir() => {
            s.assets.selected_folder = Some(active.clone());
            world.resource_mut::<InspectedAsset>().0 = None;
        }
        Some(active) => {
            world.resource_mut::<crate::state::Selection>().clear();
            world.resource_mut::<InspectedAsset>().0 = Some(active.clone());
            s.assets.selected_folder = None;
        }
    }
    s.assets.selected = rows;
}

/// A click on the panel's empty space: nothing selected in it (Unity).
fn deselect(world: &mut World, s: &mut EditorUiState) {
    s.assets.range_anchor = None;
    s.assets.selected_sub = None;
    s.assets.selected.clear();
    s.assets.selected_folder = None;
    world.resource_mut::<InspectedAsset>().0 = None;
}

/// Show or hide model `model`'s parts under it.
fn set_expanded(s: &mut EditorUiState, model: &str, open: bool) {
    if open {
        s.assets.expanded_models.insert(model.to_string());
    } else {
        s.assets.expanded_models.remove(model);
    }
}

/// The icon of a model's part (icons the panel already uses).
pub fn sub_asset_icon(kind: SubAssetKind) -> &'static str {
    match kind {
        SubAssetKind::Clip => "▶",
        SubAssetKind::Material => "🎨",
        SubAssetKind::Mesh => "◼",
        SubAssetKind::Texture => "🖼",
        SubAssetKind::Skeleton => "○",
    }
}

/// "clip", "material"... for messages.
pub fn sub_asset_kind_name(kind: SubAssetKind) -> &'static str {
    match kind {
        SubAssetKind::Clip => "clip",
        SubAssetKind::Material => "material",
        SubAssetKind::Mesh => "mesh",
        SubAssetKind::Texture => "texture",
        SubAssetKind::Skeleton => "skeleton",
    }
}

/// The rows of an expanded model's parts, under its row: click shows the
/// model in the Inspector, drag takes the part (a clip onto a clip field),
/// Ctrl+D / right-click > Duplicate (make editable) copies it into a file.
fn sub_asset_rows(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, model: &str, selected: Option<&SubAsset>) {
    let subs = s.assets.sub_assets_of(world, model);
    if subs.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(34.0);
            ui.weak("No parts yet (the model is still being read, or it has none)");
        });
        // Nothing tells the panel when a model has been read: look again shortly.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        return;
    }
    for sub in subs {
        let is_selected = selected == Some(&sub);
        let resp = ui
            .horizontal(|ui| {
                ui.add_space(34.0);
                let label = format!("{} {}", sub_asset_icon(sub.kind), sub.name);
                ui.add(egui::Button::selectable(is_selected, label).sense(egui::Sense::click_and_drag()))
            })
            .inner;
        if resp.clicked() {
            world.resource_mut::<crate::state::Selection>().clear();
            world.resource_mut::<InspectedAsset>().0 = Some(sub.model.clone());
            s.assets.selected_folder = None;
            s.assets.selected.clear();
            s.assets.selected_sub = Some(sub.clone());
        }
        resp.dnd_set_drag_payload(SubAssetPayload(sub.clone()));
        s.assets.drawn_rows.push(DrawnRow {
            rect: resp.rect,
            path: sub.model.clone(),
            is_dir: false,
            selected: is_selected,
            expanded: None,
            arrow: None,
            sub: Some(sub.clone()),
            visible: ui.is_rect_visible(resp.rect),
        });
        let kind = sub_asset_kind_name(sub.kind);
        let resp = resp.on_hover_text(format!(
            "The {kind} '{}' of {}: part of the model, read-only.\nDrag it onto a field, or Duplicate (make editable) for a file of its own.",
            sub.name, sub.model
        ));
        resp.context_menu(|ui| {
            let mut button = egui::Button::new("Duplicate (make editable)");
            if let Some(k) = super::commands::key_text(ui.ctx(), super::commands::Cmd::Duplicate) {
                button = button.shortcut_text(k);
            }
            if ui.add(button).on_hover_text("Copy it into a file of its own next to the model, to edit and reuse").clicked() {
                let sub2 = sub.clone();
                s.queue(move |w| {
                    let _ = duplicate_sub_asset(w, &sub2);
                });
                ui.close();
            }
            if let Some(reference) = sub.clip_ref()
                && ui.button("Copy clip reference").on_hover_text(format!("{reference}: what clip fields store")).clicked()
            {
                ui.ctx().copy_text(reference);
                ui.close();
            }
        });
    }
}

/// Copy a model's part into a file of its own (`model_extract::duplicate`),
/// select the new file and say so. Returns its path relative to assets/.
pub(crate) fn duplicate_sub_asset(world: &mut World, sub: &SubAsset) -> Result<String, String> {
    let kind = sub_asset_kind_name(sub.kind);
    match crate::model_extract::duplicate(world, sub) {
        Ok(rel) => {
            if let Some(mut ui) = world.get_resource_mut::<EditorUiState>() {
                ui.assets.invalidate();
            }
            super::request(world, super::UiRequest::ShowAsset(rel.clone()));
            crate::state::set_status(world, format!("Duplicated the {kind} '{}' of {} as {rel}: this copy can be edited", sub.name, sub.model));
            Ok(rel)
        }
        Err(e) => {
            crate::state::set_status(world, format!("Could not duplicate the {kind} '{}': {e}", sub.name));
            Err(e)
        }
    }
}

/// Ctrl+D with the Assets panel last clicked: duplicate the selected model
/// part. False when none is selected (Ctrl+D then duplicates objects).
pub(crate) fn duplicate_selected(world: &mut World, s: &mut EditorUiState) -> bool {
    let inspected = world.resource::<InspectedAsset>().0.clone();
    let Some(sub) = s.assets.sub_selected(inspected.as_deref()).cloned() else { return false };
    s.queue(move |w| {
        let _ = duplicate_sub_asset(w, &sub);
    });
    true
}

/// Delete with the Assets panel last clicked: ask to delete what is selected
/// there (one confirmation for all). False when nothing is.
pub(crate) fn delete_selected(world: &mut World, s: &mut EditorUiState) -> bool {
    // The Scripts root shown: its selected script.
    if s.assets.root == BrowserRoot::Scripts {
        return scripts::delete_selected(world, s);
    }
    let inspected = world.resource::<InspectedAsset>().0.clone();
    let selection = outermost(&s.assets.selection(inspected.as_deref()));
    if selection.is_empty() {
        return false;
    }
    open_delete_dialog(world, s, selection);
    true
}

/// The Delete dialog for `rels` (relative to assets/), with what uses them.
fn open_delete_dialog(world: &mut World, s: &mut EditorUiState, rels: Vec<String>) {
    let mut used_by: Vec<String> = Vec::new();
    let mut named_in: Vec<String> = Vec::new();
    for rel in &rels {
        match crate::asset_ops::uses(world, rel) {
            Ok(u) => {
                for x in u.data {
                    if !used_by.contains(&x) && !rels.contains(&x) {
                        used_by.push(x);
                    }
                }
                for x in u.code {
                    if !named_in.contains(&x) {
                        named_in.push(x);
                    }
                }
            }
            Err(e) => {
                crate::state::set_status(world, e);
                return;
            }
        }
    }
    s.dialog = super::Dialog::DeleteAsset { rels, used_by, named_in };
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
        let shown = s.assets.root == BrowserRoot::Assets && s.assets.current == rel;
        let resp = ui.add(egui::Button::selectable(shown, format!("{icon} {name}")));
        s.assets.add_drop_target(ui, resp.rect, rel.clone());
        if resp.clicked() {
            s.assets.search.clear();
            s.assets.show_folder(rel.clone());
            select_folder(world, s, (!is_root).then(|| folder.clone()));
        }
        // Drop a file on a folder: move it there (references follow); one of
        // several selected files: all of them.
        if egui::DragAndDrop::has_payload_of_type::<AssetPayload>(ui.ctx())
            && let Some(p) = resp.dnd_release_payload::<AssetPayload>()
        {
            let selection = s.assets.selection(world.resource::<InspectedAsset>().0.as_deref());
            drop_on_folder(s, &p.relative, &folder, &selection);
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
                let selection = s.assets.selection(world.resource::<InspectedAsset>().0.as_deref());
                rename_delete_items(ui, world, s, &folder, name, &selection);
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
    s.assets.selected = folder.iter().cloned().collect();
    s.assets.selected_sub = None;
    s.assets.selected_folder = folder;
    world.resource_mut::<InspectedAsset>().0 = None;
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
/// When it is one of several selected (`selection`), Delete… deletes them
/// all after one confirmation (Unity).
fn rename_delete_items(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str, name: &str, selection: &[String]) {
    if ui.button("Rename…").on_hover_text("Scenes, prefabs and materials that use it are updated").clicked() {
        start_rename(s, rel, name);
        ui.close();
    }
    let group = if selection.len() > 1 && selection.iter().any(|r| r == rel) { outermost(selection) } else { vec![rel.to_string()] };
    let label = if group.len() > 1 { format!("Delete {} items…", group.len()) } else { "Delete…".to_string() };
    if ui.button(label).clicked() {
        open_delete_dialog(world, s, group);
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
    let file = world.resource::<InspectedAsset>().0.clone();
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
        s.assets.selected_sub = None;
        s.assets.selected = vec![rel.to_string()];
        s.assets.range_anchor = Some(rel.to_string());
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
        // A prefab (in a prefabs folder, or a variant) opens in Prefab Mode, a level as the scene.
        if super::prefab_stage::is_prefab_file(world, path, rel) {
            super::prefab_stage::open_from_ui(world, rel);
        } else {
            super::request_open_scene(world, path.to_path_buf());
        }
    } else if is_model(&name) {
        crate::project_ops::spawn_asset(world, rel, None);
    } else if is_image(&name) {
        crate::project_ops::apply_texture_to_selection(world, rel);
    } else if editor_shaders::graph::is_graph_file(&name) {
        super::shader_graph_window::open(world, rel);
    } else if editor_runtime::audio_mixer::is_mixer_file(&name) {
        super::audio_mixer_window::open(world, rel);
    } else if editor_shaders::is_shader_file(&name)
        || is_script(&name)
        || editor_runtime::material_asset::is_material_file(&name)
        || editor_runtime::data_asset::is_data_asset_file(&name)
    {
        super::code::request_open(world, path.to_path_buf(), 1);
    } else if editor_runtime::property_clip::is_property_clip(&name) {
        // Unity: an animation clip opens in the Animation window (on the selected object).
        let root = world.resource::<crate::state::Selection>().primary();
        super::animation_window::open(world, root, Some(rel));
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
    if ui
        .button("🎬 Scene")
        .on_hover_text("A new scene file with a sun, a camera, the environment and a ground, like File > New Scene; double-click it to open it")
        .clicked()
    {
        s.assets.new_scene_name = Some("new_scene".into());
        ui.close();
    }
    if ui
        .button("🔷 Prefab Variant")
        .on_hover_text("A prefab based on the prefab selected in the Assets panel, plus its own overrides (Unity's Prefab Variant)")
        .clicked()
    {
        s.queue(super::prefab_stage::create_variant_of_selected);
        ui.close();
    }
    if ui
        .button("📜 Rust Script")
        .on_hover_text(
            "src/<name>.rs with a component and the system that drives it (Unity's C# Script): the code compiles by \
             itself, then drag the file onto an object. Made in src/ whichever folder is shown.",
        )
        .clicked()
    {
        s.assets.new_rust_script_name = Some("new_script".into());
        ui.close();
    }
    if ui
        .button("📜 Rhai Script")
        .on_hover_text("A commented .rhai template; drag it onto an object. Rust scripts are the main way to write game code now; Rhai stays as an optional extra.")
        .clicked()
    {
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
    if ui
        .button("☰ Avatar Mask")
        .on_hover_text("The bones an Animator layer drives (Unity's Avatar Mask): tick them in a model's bone tree")
        .clicked()
    {
        s.assets.new_mask_name = Some("new_mask".into());
        ui.close();
    }
    if ui
        .button("🔊 Audio Mixer")
        .on_hover_text("Groups (Music, SFX ...) with volumes, mute and solo, snapshots and exposed parameters (Unity's Audio Mixer): an AudioSource3d's Output picks a group")
        .clicked()
    {
        s.assets.new_mixer_name = Some("new_mixer".into());
        ui.close();
    }
    if ui.button("✨ Shader").on_hover_text("An object shader or a full-screen effect (commented .wgsl templates)").clicked() {
        s.assets.new_shader_name = Some("new_shader".into());
        ui.close();
    }
    if ui.button("✨ Shader Graph").on_hover_text("A node-based shader (Unity's Shader Graph): Lit or Unlit template").clicked() {
        s.assets.new_shader_name = Some("new_shader_graph".into());
        ui.close();
    }
    // A game's own types saved as files (Unity's ScriptableObject).
    let types = s.assets.data_types.clone().unwrap_or_default();
    ui.menu_button("📄 Data Asset", |ui| {
        if types.is_empty() {
            ui.weak("No data asset types: a game registers one with app.register_data_asset::<T>()");
        }
        for (type_path, short) in &types {
            if ui.button(short).on_hover_text(type_path).clicked() {
                s.assets.new_data_asset =
                    Some(NewDataAsset { type_path: type_path.clone(), short: short.clone(), name: Some(format!("new_{}", short.to_lowercase())) });
                ui.close();
            }
        }
    })
    .response
    .on_hover_text("A value of a game's own type saved as a file (Unity's ScriptableObject); components point at it with a DataRef field");
}

/// The project's file types whose extension has two parts.
const COMPOUND_EXTENSIONS: &[&str] =
    &[".shadergraph.ron", ".scn.ron", ".material.ron", ".preset.ron", ".physics.ron", ".animator.ron", ".mask.ron", ".asset.ron", ".anim.glb", ".anim.ron", ".rig.ron", ".materials.ron", ".import.ron", ".mixer.ron"];

/// Characters of a file name before its extension (all of it when it has
/// none): "wolf.animator.ron" -> 4, "idle 1.anim.glb" -> 6, "v1.2.png" -> 4.
pub(crate) fn name_part_len(name: &str) -> usize {
    let compound = COMPOUND_EXTENSIONS.iter().find_map(|ext| {
        let cut = name.len().checked_sub(ext.len()).filter(|&c| c > 0)?;
        name.get(cut..).is_some_and(|tail| tail.eq_ignore_ascii_case(ext)).then(|| &name[..cut])
    });
    let stem = match compound {
        Some(stem) => stem,
        None => match name.rfind('.') {
            Some(dot) if dot > 0 => &name[..dot],
            _ => name,
        },
    };
    stem.chars().count()
}

/// The name field of the row labelled `label` (it keeps whether the row just opened under this id).
fn prompt_id(label: &str) -> egui::Id {
    egui::Id::new(("assets_name_prompt", label))
}

fn prompt_row(ui: &mut egui::Ui, label: &str, slot: &mut Option<String>, creates: &[(&str, &str)]) -> Option<(String, usize)> {
    let name = slot.as_mut()?;
    let id = prompt_id(label);
    let mut choice: Option<Option<usize>> = None;
    ui.horizontal(|ui| {
        ui.label(label);
        let mut field = egui::TextEdit::singleline(name).id(id).show(ui);
        let opened = ui.data_mut(|d| !std::mem::replace(d.get_temp_mut_or_default::<bool>(id), true));
        if opened {
            field.response.request_focus();
            // Like Unity: the name is selected, not its extension, so typing keeps the file's type.
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(name_part_len(name)));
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

// --- Remote API ------------------------------------------------------------

fn clean_rel(v: &str) -> String {
    v.trim().trim_start_matches("assets/").replace('\\', "/").trim_end_matches('/').to_string()
}

fn sub_asset_json(sub: &SubAsset) -> serde_json::Value {
    serde_json::json!({
        "model": sub.model,
        // As editor.model_sub_assets names kinds ("Clip", "Material" ...).
        "kind": sub.kind.label(),
        "name": sub.name,
        "clip_ref": sub.clip_ref(),
    })
}

/// What the Assets panel has selected, for the API.
fn selection_json(world: &World) -> serde_json::Value {
    let inspected = world.resource::<InspectedAsset>().0.clone();
    let s = world.resource::<EditorUiState>();
    let selection = s.assets.selection(inspected.as_deref());
    serde_json::json!({
        "selected": selection,
        "active": selection.last(),
        "sub_asset": s.assets.sub_selected(inspected.as_deref()).map(sub_asset_json),
    })
}

/// `editor.select_assets`: select files and folders in the Assets panel (the
/// last one active, shown in the Inspector), as clicks with Ctrl would.
pub fn m_select_assets(world: &mut World, params: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let root = world.resource::<EditorState>().mode.assets_dir().ok_or("no project is open")?;
    if let Some(list) = crate::remote::p(&params, "paths") {
        let list = list.as_array().ok_or("'paths' must be an array of paths relative to assets/")?;
        let mut rows: Vec<String> = Vec::new();
        for v in list {
            let rel = clean_rel(v.as_str().ok_or("'paths' must hold strings")?);
            if rel.is_empty() || rel.split('/').any(|c| c == "..") || !root.join(&rel).exists() {
                return Err(format!("'{rel}' is not a file or folder under assets/ (see editor.list_assets)"));
            }
            if !rows.contains(&rel) {
                rows.push(rel);
            }
        }
        world.resource_scope::<EditorUiState, _>(|world, mut s| {
            s.assets.range_anchor = rows.last().cloned();
            select_rows(world, &mut s, rows, &root);
            // Delete / F2 / Ctrl+D act on the Assets panel now, as after a click there.
            s.key_focus = super::EditorTab::Assets;
            s.open_tab(super::EditorTab::Assets);
        });
    }
    Ok(selection_json(world))
}

/// `editor.assets_rows`: the Assets panel's listing as last drawn.
pub fn m_assets_rows(world: &mut World, _params: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let s = world.resource::<EditorUiState>();
    let ppp = s.pixels_per_point;
    let rect = |r: egui::Rect| serde_json::json!([r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp]);
    let rows: Vec<serde_json::Value> = s
        .assets
        .drawn_rows
        .iter()
        .map(|r| {
            let kind = match (&r.sub, r.is_dir, r.expanded) {
                (Some(_), _, _) => "sub_asset",
                (None, true, _) => "folder",
                (None, false, Some(_)) => "model",
                (None, false, None) => "file",
            };
            serde_json::json!({
                "kind": kind,
                "path": r.path,
                "selected": r.selected,
                "expanded": r.expanded,
                "rect": rect(r.rect),
                "arrow_rect": r.arrow.map(rect),
                "sub_asset": r.sub.as_ref().map(sub_asset_json),
                "visible": r.visible,
            })
        })
        .collect();
    let folder = s.assets.current.to_string_lossy().replace('\\', "/");
    let grid = s.assets.grid;
    let mut out = selection_json(world);
    out["folder"] = serde_json::json!(folder);
    out["grid"] = serde_json::json!(grid);
    out["rows"] = serde_json::json!(rows);
    Ok(out)
}

/// `editor.expand_model`: show (or hide) a model's parts under its row.
pub fn m_expand_model(world: &mut World, params: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let root = world.resource::<EditorState>().mode.assets_dir().ok_or("no project is open")?;
    let rel = clean_rel(&crate::remote::p_str(&params, "path").ok_or("missing 'path' (a model relative to assets/)")?);
    if !is_model(&rel) || !root.join(&rel).is_file() {
        return Err(format!("'{rel}' is not a model file under assets/"));
    }
    let open = crate::remote::p_bool(&params, "expanded").unwrap_or(true);
    {
        let mut s = world.resource_mut::<EditorUiState>();
        set_expanded(&mut s, &rel, open);
        if open {
            // Show the model's folder, where its row is.
            s.assets.search.clear();
            s.assets.show_folder(Path::new(&rel).parent().map(Path::to_path_buf).unwrap_or_default());
        }
        s.open_tab(super::EditorTab::Assets);
    }
    let parts: Vec<serde_json::Value> = crate::model_extract::sub_assets(world, &rel).iter().map(sub_asset_json).collect();
    let grid = world.resource::<EditorUiState>().assets.grid;
    Ok(serde_json::json!({ "path": rel, "expanded": open, "sub_assets": parts, "list_view": !grid }))
}


#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn rename_selects_the_name_not_the_extension() {
        assert_eq!(name_part_len("wolf.animator.ron"), 4);
        assert_eq!(name_part_len("idle 1.anim.glb"), 6);
        assert_eq!(name_part_len("v1.2.png"), 4);
        assert_eq!(name_part_len("new_animator"), 12);
        assert_eq!(name_part_len(".gitignore"), 10);
        assert_eq!(name_part_len("Wolf.FBX"), 4);
    }

    #[test]
    fn clicks_pick_like_unitys_project_window() {
        let order = v(&["a", "b", "c", "d", "e"]);
        // A plain click: that one.
        assert_eq!(picked(&v(&["a", "b"]), &order, Some("a"), "c", ClickPick::Only), v(&["c"]));
        // Ctrl+click adds (active last) and takes out.
        assert_eq!(picked(&v(&["a"]), &order, Some("a"), "c", ClickPick::Toggle), v(&["a", "c"]));
        assert_eq!(picked(&v(&["a", "c"]), &order, Some("c"), "a", ClickPick::Toggle), v(&["c"]));
        // Shift+click: the range from the anchor, in listing order, the clicked one active.
        assert_eq!(picked(&v(&["b"]), &order, Some("b"), "d", ClickPick::Range), v(&["b", "c", "d"]));
        assert_eq!(picked(&v(&["d"]), &order, Some("d"), "b", ClickPick::Range), v(&["c", "d", "b"]));
        // No anchor in this listing: just the clicked one.
        assert_eq!(picked(&[], &order, Some("zzz"), "b", ClickPick::Range), v(&["b"]));
    }

    #[test]
    fn modifiers_pick() {
        assert_eq!(ClickPick::from_modifiers(egui::Modifiers::NONE), ClickPick::Only);
        assert_eq!(ClickPick::from_modifiers(egui::Modifiers::CTRL), ClickPick::Toggle);
        assert_eq!(ClickPick::from_modifiers(egui::Modifiers::SHIFT), ClickPick::Range);
    }

    #[test]
    fn a_folder_takes_its_files_along() {
        assert_eq!(outermost(&v(&["models", "models/a.glb", "models2/b.glb", "x.png", "x.png"])), v(&["models", "models2/b.glb", "x.png"]));
    }

    #[test]
    fn moves_into_a_folder() {
        assert_eq!(move_target("models/a.glb", "props").as_deref(), Some("props/a.glb"));
        assert_eq!(move_target("models/a.glb", "").as_deref(), Some("a.glb"));
        // Already there, or a folder into itself: nothing.
        assert_eq!(move_target("models/a.glb", "models"), None);
        assert_eq!(move_target("models", "models"), None);
        assert_eq!(move_target("models", "models/sub"), None);
        // A sibling whose name starts the same is no "inside".
        assert_eq!(move_target("models", "models2").as_deref(), Some("models2/models"));
    }

    #[test]
    fn showing_an_asset_folder_leaves_the_scripts_root() {
        let mut s = AssetBrowserState { root: BrowserRoot::Scripts, ..Default::default() };
        s.show_folder(PathBuf::from("models/props"));
        assert_eq!(s.root, BrowserRoot::Assets);
        assert_eq!(s.current, PathBuf::from("models/props"));
        assert!(s.open_folders.contains(&PathBuf::from("models")), "its parents open in the tree");
    }

    #[test]
    fn the_selection_follows_the_active_asset() {
        let mut s = AssetBrowserState { selected: v(&["a.png", "b.png"]), ..Default::default() };
        assert_eq!(s.selection(Some("b.png")), v(&["a.png", "b.png"]));
        // Something else showed another file (an import, a search): just that one.
        assert_eq!(s.selection(Some("c.png")), v(&["c.png"]));
        assert!(s.selection(None).is_empty());
        // A folder active.
        s.selected = v(&["a.png", "dir"]);
        s.selected_folder = Some("dir".into());
        assert_eq!(s.selection(None), v(&["a.png", "dir"]));
        // A model's part: no file row is selected.
        s.selected.clear();
        s.selected_folder = None;
        s.selected_sub = Some(SubAsset { model: "m.fbx".into(), kind: SubAssetKind::Clip, name: "run".into() });
        assert!(s.selection(Some("m.fbx")).is_empty());
        assert!(s.sub_selected(Some("m.fbx")).is_some());
        assert!(s.sub_selected(Some("other.fbx")).is_none());
    }
}
