//! The Assets panel's Scripts root: the project's Rust code (`src/`, with
//! `src/bin/`) beside the assets folder, like the C# scripts in Unity's
//! Project window. Double-click opens a file in the external code editor,
//! dragging one onto an object adds the components it defines
//! (`script_files::add_script_components`), right-click has Open, Open in
//! Code Tab, Show in Explorer, Add to lib.rs (a file `lib.rs` doesn't
//! declare: marked ⚠) and Delete.
//!
//! None of the asset operations run here (moves into asset folders,
//! thumbnails, reference rewrites, `.meta`, model parts): the rows are files
//! of the cargo package, by absolute path, not paths relative to assets/.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::project_code;

use super::{BrowserRoot, FileEntry, read_dir};
use crate::state::{EditorState, set_status};
use crate::ui::{Dialog, EditorTab, EditorUiState};

/// The mark of a file `lib.rs` doesn't declare (cargo doesn't compile it).
const UNDECLARED: egui::Color32 = egui::Color32::from_rgb(230, 190, 80);

/// Drag payload for a script dragged out of the Scripts root: dropped on an
/// object (the Inspector, a Hierarchy row, the Scene view) it adds the
/// components the file defines.
#[derive(Clone, Debug)]
pub struct ScriptPayload {
    /// The `.rs` file (absolute).
    pub file: PathBuf,
}

/// The shown folder as read: its folders and `.rs` files, and the files of
/// `src/` that `lib.rs` doesn't declare.
#[derive(Clone)]
struct Listing {
    dir: PathBuf,
    entries: Vec<FileEntry>,
    undeclared: Vec<PathBuf>,
}

/// A row as drawn this UI pass (`editor.scripts`).
#[derive(Clone, Debug)]
struct DrawnScript {
    rect: egui::Rect,
    path: PathBuf,
    is_dir: bool,
    selected: bool,
    declared: bool,
    visible: bool,
}

#[derive(Default)]
pub struct ScriptsState {
    /// The shown folder, relative to `<project>/src` (empty: `src/` itself).
    pub folder: PathBuf,
    /// The script picked in the listing (absolute): Delete acts on it.
    pub selected: Option<PathBuf>,
    /// Read once, until files change ([`Self::invalidate`], the file
    /// watcher): whether the project has code, the shown folder's listing,
    /// the tree's subfolders (relative to `src/`).
    has_code: Option<bool>,
    listing: Option<Listing>,
    folders: HashMap<PathBuf, Vec<String>>,
    /// Folders open in the tree (relative to `src/`).
    open_folders: HashSet<PathBuf>,
    drawn: Vec<DrawnScript>,
}

impl ScriptsState {
    /// Files changed: read again.
    pub fn invalidate(&mut self) {
        self.has_code = None;
        self.listing = None;
        self.folders.clear();
    }

    /// A new UI pass: the rows record where they are drawn again.
    pub fn begin_ui_pass(&mut self) {
        self.drawn.clear();
    }

    /// Whether the project has Rust code (read once, until files change).
    pub fn has_code(&mut self, project: &Path) -> bool {
        *self.has_code.get_or_insert_with(|| project_code::has_code(project))
    }

    /// The shown folder on disk.
    pub fn shown_dir(&self, project: &Path) -> PathBuf {
        project.join("src").join(&self.folder)
    }

    fn subfolders(&mut self, src: &Path, rel: &Path) -> &[String] {
        self.folders.entry(rel.to_path_buf()).or_insert_with(|| {
            let dir = src.join(rel);
            read_dir(&dir).into_iter().filter(|e| e.is_dir && !project_code::is_start_files_folder(src, &dir.join(&e.name))).map(|e| e.name).collect()
        })
    }
}

/// Show the Scripts root at `folder` (relative to `src/`), its parents open in the tree.
fn show_folder(s: &mut EditorUiState, folder: PathBuf) {
    let mut parent = folder.clone();
    while parent.pop() && !parent.as_os_str().is_empty() {
        s.assets.scripts.open_folders.insert(parent.clone());
    }
    s.assets.root = BrowserRoot::Scripts;
    s.assets.scripts.folder = folder;
}

/// `editor.scripts {show}`: the Assets panel shows the Scripts root at
/// `folder` (true) or the assets folder again (false), and comes to front.
pub(crate) fn show_root(world: &mut World, show: bool, folder: PathBuf) {
    let Some(mut s) = world.get_resource_mut::<EditorUiState>() else { return };
    if show {
        show_folder(&mut s, folder);
    } else {
        s.assets.root = BrowserRoot::Assets;
    }
    s.open_tab(EditorTab::Assets);
}

/// The Scripts root in the folder tree, under the assets folder.
pub(super) fn tree(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, project: &Path) {
    tree_node(ui, world, s, &project.join("src"), PathBuf::new(), "Scripts", 0);
}

fn tree_node(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, src: &Path, rel: PathBuf, name: &str, depth: usize) {
    let subfolders = s.assets.scripts.subfolders(src, &rel).to_vec();
    let is_root = rel.as_os_str().is_empty();
    let open = is_root || s.assets.scripts.open_folders.contains(&rel);
    let shown = s.assets.root == BrowserRoot::Scripts && s.assets.scripts.folder == rel;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.add_space(depth as f32 * 12.0);
        if subfolders.is_empty() || is_root {
            ui.add_space(16.0);
        } else if ui.add(egui::Button::new(if open { "⏷" } else { "⏵" }).frame(false).min_size(egui::vec2(14.0, 0.0))).clicked() {
            if open {
                s.assets.scripts.open_folders.remove(&rel);
            } else {
                s.assets.scripts.open_folders.insert(rel.clone());
            }
        }
        let icon = if is_root {
            "📜"
        } else if open && !subfolders.is_empty() {
            "🗁"
        } else {
            "🗀"
        };
        let mut resp = ui.add(egui::Button::selectable(shown, format!("{icon} {name}")));
        if is_root {
            resp = resp.on_hover_text(
                "The project's Rust code (src/): one script per file. Create > Rust Script adds one; Recompile \
                 in the toolbar (Ctrl+R) compiles what you wrote and reloads the editor with it.",
            );
        }
        if resp.clicked() {
            s.assets.search.clear();
            show_folder(s, rel.clone());
        }
        let dir = src.join(&rel);
        resp.context_menu(|ui| folder_menu(ui, world, s, &dir));
    });
    if open {
        for sub in subfolders {
            tree_node(ui, world, s, src, rel.join(&sub), &sub, depth + 1);
        }
    }
}

/// The Scripts button on the path row while the assets are shown.
pub(super) fn root_button(ui: &mut egui::Ui, s: &mut EditorUiState) {
    if ui.button("📜 src").on_hover_text("Show the project's Rust scripts (src/)").clicked() {
        s.assets.search.clear();
        let folder = s.assets.scripts.folder.clone();
        show_folder(s, folder);
    }
}

/// The path row while the Scripts root is shown: `📜 src › bin`.
pub(super) fn breadcrumbs(ui: &mut egui::Ui, s: &mut EditorUiState) {
    ui.separator();
    if ui.selectable_label(true, "📜 src").clicked() {
        show_folder(s, PathBuf::new());
    }
    let mut acc = PathBuf::new();
    for comp in s.assets.scripts.folder.clone().components() {
        acc.push(comp);
        ui.label("›");
        if ui.button(comp.as_os_str().to_string_lossy()).clicked() {
            show_folder(s, acc.clone());
        }
    }
}

/// Right-click on a folder of the Scripts root (or its empty space).
fn folder_menu(ui: &mut egui::Ui, _world: &mut World, s: &mut EditorUiState, dir: &Path) {
    create_item(ui, s);
    ui.separator();
    if ui.button(crate::asset_import::SHOW_IN_FILE_MANAGER).clicked() {
        crate::project_ops::open_in_file_manager(dir);
        ui.close();
    }
    if ui.button("Refresh").on_hover_text("Read the files again").clicked() {
        s.assets.invalidate();
        ui.close();
    }
}

/// Create Rust Script…: the name row (the file goes to src/).
fn create_item(ui: &mut egui::Ui, s: &mut EditorUiState) {
    if ui.button("📜 Create Rust Script…").on_hover_text("src/<name>.rs with a component and the system that drives it").clicked() {
        s.assets.new_rust_script_name = Some("new_script".into());
        ui.close();
    }
}

/// A script `game_build::create_script` just made.
struct MadeScript {
    file: PathBuf,
    /// The file, relative to the project ("src/spin.rs").
    rel: String,
    module: String,
    component: String,
    /// Said after what happens next when the project got its cargo package with this script.
    package_note: &'static str,
}

/// Make the script (the status bar says why when it can't).
fn make_script(world: &mut World, name: &str) -> Option<MadeScript> {
    let made = match crate::game_build::create_script(world, name) {
        Ok(made) => made,
        Err(e) => {
            set_status(world, format!("Could not create the Rust script: {e}"));
            return None;
        }
    };
    let file = PathBuf::from(made["file"].as_str().unwrap_or_default());
    let project = world.resource::<EditorState>().mode.project_dir().cloned().unwrap_or_default();
    Some(MadeScript {
        rel: crate::script_files::project_relative(&project, &file),
        file,
        module: made["module"].as_str().unwrap_or_default().to_string(),
        component: made["component"].as_str().unwrap_or_default().to_string(),
        package_note: if made["package_created"] == true { " The project now has a Rust package (Cargo.toml, src/lib.rs)." } else { "" },
    })
}

/// The Scripts root shows the new file, selected.
fn show_made(world: &mut World, file: PathBuf) {
    if let Some(mut s) = world.get_resource_mut::<EditorUiState>() {
        s.assets.invalidate();
        show_folder(&mut s, PathBuf::new());
        s.assets.scripts.selected = Some(file);
    }
}

/// Create > Rust Script's name row was confirmed (queued): the script, then
/// the Scripts root shows it selected; the status bar says what happens next
/// (`game_build::next_step_text`) or why it failed.
pub(crate) fn create(world: &mut World, name: &str) {
    let Some(made) = make_script(world, name) else { return };
    let next = crate::game_build::next_step_text(world);
    set_status(
        world,
        format!(
            "Created {} with the component {}: {next}.{} Double-click it to open it in your code editor.",
            made.rel, made.component, made.package_note
        ),
    );
    show_made(world, made.file);
    if let Some(mut s) = world.get_resource_mut::<EditorUiState>() {
        s.open_tab(EditorTab::Assets);
    }
}

/// Add Component > New Rust script (queued; Unity's Add Component > New
/// script): the script as Create > Rust Script makes it, opened in the Code
/// tab, and its component on `targets` right away.
///
/// The component's type does not exist until the code has compiled, so each
/// object gets it as a component to come (`MissingReason::NotCompiledYet`).
/// The scene's text names it like any other component, and the editor that
/// restarts with the new code reads that text as the real component with
/// its default values; saved before the compile is through, the scene file
/// holds it the same way.
pub(crate) fn create_and_add(world: &mut World, name: &str, targets: &[Entity]) {
    use editor_runtime::scene_format::{MissingComponent, MissingComponents};
    let Some(made) = make_script(world, name) else { return };
    let project = world.resource::<EditorState>().mode.project_dir().cloned().unwrap_or_default();
    let added = match project_code::package_name(&project) {
        Some(package) => {
            let type_path = project_code::script_type_path(&package, &made.module);
            let mut added = 0;
            for &e in targets {
                let Ok(mut entity) = world.get_entity_mut(e) else { continue };
                let mut kept = entity.get::<MissingComponents>().cloned().unwrap_or_default();
                kept.entries.push(MissingComponent::not_compiled_yet(type_path.clone()));
                entity.insert(kept);
                added += 1;
            }
            if added > 0 {
                crate::history::commit(world, &format!("Add {}", made.component));
            }
            added
        }
        // No package name to build the type path from (a manifest that cannot be read).
        None => 0,
    };
    let on_objects = match added {
        0 => "add it from Add Component after the reload".to_string(),
        1 => "it is on the object already".to_string(),
        n => format!("it is on the {n} objects already"),
    };
    let next = crate::game_build::next_step_text(world);
    set_status(world, format!("Created {} with the component {}: {next} ({on_objects}).{}", made.rel, made.component, made.package_note));
    show_made(world, made.file.clone());
    crate::ui::code::request_open(world, made.file, 1);
}

/// The Scripts root's listing (instead of the assets listing).
pub(super) fn listing(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, project: &Path) {
    let has_code = s.assets.scripts.has_code(project);
    let src = project.join("src");
    let dir = s.assets.scripts.shown_dir(project);
    if s.assets.scripts.listing.as_ref().is_none_or(|l| l.dir != dir) {
        // (Not `src/bin` with the two start files: nothing in it is a script.)
        let entries = read_dir(&dir)
            .into_iter()
            .filter(|e| if e.is_dir { !project_code::is_start_files_folder(&src, &dir.join(&e.name)) } else { e.name.to_ascii_lowercase().ends_with(".rs") })
            .collect();
        let undeclared = project_code::undeclared_scripts(project);
        s.assets.scripts.listing = Some(Listing { dir: dir.clone(), entries, undeclared });
    }
    let listing = s.assets.scripts.listing.clone().expect("read above");
    let search = s.assets.search.trim().to_lowercase();
    // Empty space: a click deselects, right-click for Create Rust Script.
    let files_rect = ui.available_rect_before_wrap();
    let background = ui.interact(files_rect, ui.id().with("scripts_files_background"), egui::Sense::click());
    if background.clicked() {
        s.assets.scripts.selected = None;
    }
    background.context_menu(|ui| folder_menu(ui, world, s, &dir));
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("scripts_scroll").show(ui, |ui| {
        if !has_code {
            ui.weak(
                "This project has no Rust code yet. Create > Rust Script makes its cargo package (Cargo.toml, src/lib.rs) \
                 and the first script.",
            );
            return;
        }
        if !s.assets.scripts.folder.as_os_str().is_empty() {
            let mut up = s.assets.scripts.folder.clone();
            up.pop();
            if ui.selectable_label(false, "🗀 ..").double_clicked() {
                show_folder(s, up);
            }
        }
        let entries: Vec<&FileEntry> = listing.entries.iter().filter(|e| search.is_empty() || e.name.to_lowercase().contains(&search)).collect();
        if entries.is_empty() {
            ui.weak(if search.is_empty() { "Empty folder." } else { "No file here matches the search." });
        }
        for entry in entries {
            script_row(ui, world, s, project, &src, entry, &listing);
        }
    });
}

fn script_row(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, project: &Path, src: &Path, entry: &FileEntry, listing: &Listing) {
    let path = entry.path.clone();
    let declared = entry.is_dir || !listing.undeclared.contains(&path);
    let selected = !entry.is_dir && s.assets.scripts.selected.as_ref() == Some(&path);
    let rel = crate::script_files::project_relative(project, &path);
    let text = if declared {
        egui::RichText::new(format!("{} {}", if entry.is_dir { "🗀" } else { "📜" }, entry.name))
    } else {
        egui::RichText::new(format!("⚠ {}", entry.name)).color(UNDECLARED)
    };
    let resp = ui
        .horizontal(|ui| {
            ui.add_space(16.0);
            ui.add(egui::Button::selectable(selected, text).sense(egui::Sense::click_and_drag()))
        })
        .inner;
    s.assets.scripts.drawn.push(DrawnScript {
        rect: resp.rect,
        path: path.clone(),
        is_dir: entry.is_dir,
        selected,
        declared,
        visible: ui.is_rect_visible(resp.rect),
    });
    let resp = if entry.is_dir {
        resp
    } else if declared {
        resp.on_hover_text(format!(
            "{rel}\n{} KB\nDouble-click: open it in your code editor. Drag it onto an object: add its components.",
            entry.size / 1024 + 1
        ))
    } else {
        let module = entry.name.trim_end_matches(".rs");
        resp.on_hover_text(format!(
            "{rel}\nsrc/lib.rs has no `mod {module};` line: cargo doesn't compile this file. Right-click > Add to lib.rs."
        ))
    };
    if resp.clicked() {
        if entry.is_dir {
            s.assets.scripts.selected = None;
        } else {
            // Like a click on an asset: the panel's selection is this script alone.
            super::deselect(world, s);
            s.assets.scripts.selected = Some(path.clone());
        }
    }
    if !entry.is_dir {
        resp.dnd_set_drag_payload(ScriptPayload { file: path.clone() });
    }
    if resp.double_clicked() {
        if entry.is_dir {
            let folder = path.strip_prefix(src).map(Path::to_path_buf).unwrap_or_default();
            show_folder(s, folder);
            s.assets.search.clear();
        } else {
            let file = path.clone();
            s.queue(move |w| {
                let msg = crate::ui::code::open_in_external_editor(&file, 1);
                set_status(w, msg);
            });
        }
    }
    resp.context_menu(|ui| {
        if entry.is_dir {
            folder_menu(ui, world, s, &path);
            return;
        }
        if ui.button("Open").on_hover_text("In your code editor").clicked() {
            let file = path.clone();
            s.queue(move |w| {
                let msg = crate::ui::code::open_in_external_editor(&file, 1);
                set_status(w, msg);
            });
            ui.close();
        }
        if ui.button("Open in Code Tab").clicked() {
            let file = path.clone();
            s.queue(move |w| crate::ui::code::request_open(w, file, 1));
            ui.close();
        }
        if !declared
            && ui.button("Add to lib.rs").on_hover_text(format!("Add `mod {};` to src/lib.rs, so cargo compiles it", entry.name.trim_end_matches(".rs"))).clicked()
        {
            let file = path.clone();
            s.queue(move |w| {
                let msg = crate::script_files::declare_script(w, &file).unwrap_or_else(|e| e);
                set_status(w, msg);
                // lib.rs changed: the ⚠ mark goes.
                if let Some(mut s) = w.get_resource_mut::<EditorUiState>() {
                    s.assets.invalidate();
                }
            });
            ui.close();
        }
        ui.separator();
        create_item(ui, s);
        ui.separator();
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(rel.clone());
            ui.close();
        }
        if ui.button(crate::asset_import::SHOW_IN_FILE_MANAGER).clicked() {
            crate::asset_import::show_in_file_manager(&path);
            ui.close();
        }
        ui.separator();
        let needed = project_code::is_package_file(project, &path);
        let delete = ui.add_enabled(!needed, egui::Button::new("Delete…"));
        let delete = if needed { delete.on_disabled_hover_text("The project's package needs this file") } else { delete };
        if delete.clicked() {
            open_delete_dialog(world, s, path.clone());
            ui.close();
        }
    });
}

/// The Delete dialog for script `file`, naming the components it defines
/// (objects that have them show them as Missing once the code reloads).
fn open_delete_dialog(world: &mut World, s: &mut EditorUiState, file: PathBuf) {
    let components = crate::script_files::components_in_file(world, &file).into_iter().map(|(_, p)| p).collect();
    s.dialog = Dialog::DeleteScript { file, components };
}

/// Delete with the Scripts root shown: ask to delete the selected script.
/// False when none is selected.
pub(super) fn delete_selected(world: &mut World, s: &mut EditorUiState) -> bool {
    let Some(file) = s.assets.scripts.selected.clone().filter(|f| f.is_file()) else { return false };
    let project = world.resource::<EditorState>().mode.project_dir().cloned().unwrap_or_default();
    if project_code::is_package_file(&project, &file) {
        set_status(world, "The project's package needs this file: it can't be deleted");
        return true;
    }
    open_delete_dialog(world, s, file);
    true
}

/// The Scripts root as last drawn, for `editor.scripts`.
pub(crate) fn panel_json(world: &World) -> serde_json::Value {
    let Some(s) = world.get_resource::<EditorUiState>() else { return serde_json::Value::Null };
    let ppp = s.pixels_per_point;
    let rect = |r: egui::Rect| serde_json::json!([r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp]);
    let rows: Vec<serde_json::Value> = s
        .assets
        .scripts
        .drawn
        .iter()
        .map(|r| {
            serde_json::json!({
                "kind": if r.is_dir { "folder" } else { "file" },
                "path": r.path.display().to_string(),
                "selected": r.selected,
                "declared": r.declared,
                "rect": rect(r.rect),
                "visible": r.visible,
            })
        })
        .collect();
    serde_json::json!({
        "shown": s.assets.root == BrowserRoot::Scripts,
        "folder": s.assets.scripts.folder.to_string_lossy().replace('\\', "/"),
        "selected": s.assets.scripts.selected.as_ref().map(|p| p.display().to_string()),
        "rows": rows,
    })
}
