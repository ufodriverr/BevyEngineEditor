//! Importing files into the project's assets folder, like Unity's Project
//! window: files and folders dropped on the editor window from the OS's file
//! manager, Assets ▸ Import New Asset… (the OS's file picker), and the API's
//! `editor.import_files` / `editor.drop_files`.
//!
//! - A drop lands in the Assets panel folder under the mouse (a folder in the
//!   tree, or a folder row / tile in the listing); anywhere else in the window
//!   it lands in the folder the panel shows. Bevy's `FileDragAndDrop` messages
//!   carry no position, and on Windows the window gets no cursor moves while
//!   the OS drags over it, so the position is asked from the OS when the drop
//!   arrives ([`cursor_in_window`]: `GetCursorPos` + `ScreenToClient`) and
//!   hit-tested against the folder rectangles the panel recorded while it drew
//!   (`AssetBrowserState::drop_folder`).
//! - Copies keep their names; a name already taken gets Unity's number
//!   (`rock 1.glb`, [`free_name`]). Folders copy with everything in them.
//! - FBX files among them are imported right away (`model_import::resolve_model`),
//!   not when the file watcher reports them; the Assets listing is read again,
//!   the first copy is selected and shown (`UiRequest::ShowAsset`) and the
//!   status bar says what happened ("Imported 2 files into models/").

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, mpsc};

use bevy::prelude::*;
use bevy::window::{FileDragAndDrop, RawHandleWrapper};
use bevy_egui::egui;
use serde_json::{Value, json};

use crate::state::EditorState;
use crate::ui::{EditorUiState, UiRequest};

/// Files the OS drags over the editor window, and the open Import dialog.
#[derive(Resource, Default)]
pub struct OsFileImport {
    /// From the first `HoveredFile` until `HoveredFileCanceled` or the drop.
    hovering: Option<HoveredFiles>,
    /// Import New Asset…, while its dialog is open.
    dialog: Option<ImportDialog>,
}

struct HoveredFiles {
    window: Entity,
    paths: Vec<PathBuf>,
}

/// The OS's file picker runs on its own thread (it blocks until closed) and
/// answers once on this channel: the picked files, or None when cancelled.
struct ImportDialog {
    /// Where the picked files go, relative to assets/.
    folder: String,
    answer: Mutex<mpsc::Receiver<Option<Vec<PathBuf>>>>,
}

/// Menu text for showing a file in the OS's file manager (Unity's wording).
#[cfg(windows)]
pub const SHOW_IN_FILE_MANAGER: &str = "Show in Explorer";
#[cfg(target_os = "macos")]
pub const SHOW_IN_FILE_MANAGER: &str = "Reveal in Finder";
#[cfg(not(any(windows, target_os = "macos")))]
pub const SHOW_IN_FILE_MANAGER: &str = "Show in File Manager";

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    /// The folder the files went into, relative to assets/ ("" = assets/ itself).
    pub folder: String,
    /// The copies of what was dropped or picked (files and folders), relative to assets/.
    pub items: Vec<String>,
    /// Files copied, counting those inside copied folders.
    pub files: usize,
    /// FBX models imported (converted to their GLB) right away.
    pub models: Vec<String>,
    /// What could not be copied or imported.
    pub errors: Vec<String>,
}

impl Imported {
    /// The status-bar line: "Imported 2 files into models/".
    pub fn summary(&self) -> String {
        let into = if self.folder.is_empty() { "assets/".to_string() } else { format!("{}/", self.folder) };
        let mut msg = match self.files {
            0 => format!("Imported nothing into {into}"),
            1 => format!("Imported 1 file into {into}"),
            n => format!("Imported {n} files into {into}"),
        };
        match self.models.len() {
            0 => {}
            1 => msg.push_str(" (1 FBX model converted)"),
            n => msg.push_str(&format!(" ({n} FBX models converted)")),
        }
        if let Some(first) = self.errors.first() {
            msg.push_str(&format!("; {first}"));
            if self.errors.len() > 1 {
                msg.push_str(&format!(" (and {} more problems, see the Console)", self.errors.len() - 1));
            }
        }
        msg
    }

    fn to_json(&self) -> Value {
        json!({
            "folder": self.folder,
            "imported": self.items,
            "files": self.files,
            "fbx_imported": self.models,
            "errors": self.errors,
            "status": self.summary(),
        })
    }
}

/// `rock.glb` -> (`rock`, `.glb`). The editor's two-part extensions stay
/// whole: `level.scn.ron` -> (`level`, `.scn.ron`).
fn split_extension(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for multi in [".fbx.import.ron", ".material.ron", ".physics.ron", ".animator.ron", ".preset.ron", ".scn.ron"] {
        if lower.ends_with(multi) && name.len() > multi.len() {
            return name.split_at(name.len() - multi.len());
        }
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// `name`, or Unity's numbered name when `taken` says it is in use:
/// `rock.glb` -> `rock 1.glb`, `rock 1.glb` -> `rock 2.glb`, `Models` -> `Models 1`.
fn numbered_name(name: &str, is_dir: bool, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    let (stem, ext) = if is_dir { (name, "") } else { split_extension(name) };
    let (base, mut n) = match stem.rsplit_once(' ') {
        Some((base, num)) if !base.is_empty() && !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) => {
            (base, num.parse::<u64>().map_or(1, |n| n + 1))
        }
        _ => (stem, 1),
    };
    loop {
        let candidate = format!("{base} {n}{ext}");
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// A free name for `name` in `dir` (Unity's numbering when it is taken).
pub fn free_name(dir: &Path, name: &str, is_dir: bool) -> String {
    numbered_name(name, is_dir, |n| dir.join(n).exists())
}

/// Copy `source` (a file, or a folder with everything in it) to `dest`;
/// every file copied is added to `files`.
fn copy_tree(source: &Path, dest: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let meta = std::fs::metadata(source).map_err(|e| format!("could not read {}: {e}", source.display()))?;
    if !meta.is_dir() {
        std::fs::copy(source, dest).map_err(|e| format!("could not copy {}: {e}", source.display()))?;
        files.push(dest.to_path_buf());
        return Ok(());
    }
    let mut stack = vec![(source.to_path_buf(), dest.to_path_buf())];
    while let Some((from, to)) = stack.pop() {
        std::fs::create_dir_all(&to).map_err(|e| format!("could not create {}: {e}", to.display()))?;
        let entries = std::fs::read_dir(&from).map_err(|e| format!("could not read {}: {e}", from.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("could not read {}: {e}", from.display()))?;
            let path = entry.path();
            let target = to.join(entry.file_name());
            if path.is_dir() {
                stack.push((path, target));
            } else {
                std::fs::copy(&path, &target).map_err(|e| format!("could not copy {}: {e}", path.display()))?;
                files.push(target);
            }
        }
    }
    Ok(())
}

/// What [`copy_into`] made.
#[derive(Default)]
struct Copied {
    /// One per source: the copy (a file or a folder).
    top: Vec<PathBuf>,
    /// Every file copied.
    files: Vec<PathBuf>,
    errors: Vec<String>,
}

/// Copy each source into `dest_dir`, under a free name.
fn copy_into(sources: &[PathBuf], dest_dir: &Path) -> Copied {
    let mut out = Copied::default();
    let dest_real = std::fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    for source in sources {
        let Some(name) = source.file_name().map(|n| n.to_string_lossy().to_string()) else {
            out.errors.push(format!("{} is not a file or folder", source.display()));
            continue;
        };
        let is_dir = source.is_dir();
        if !is_dir && !source.is_file() {
            out.errors.push(format!("{} does not exist", source.display()));
            continue;
        }
        // A folder dropped into itself (or a folder inside it) would copy forever.
        if is_dir && std::fs::canonicalize(source).is_ok_and(|real| dest_real.starts_with(real)) {
            out.errors.push(format!("{name} can't be copied into itself"));
            continue;
        }
        let dest = dest_dir.join(free_name(dest_dir, &name, is_dir));
        match copy_tree(source, &dest, &mut out.files) {
            Ok(()) => out.top.push(dest),
            Err(e) => {
                // A folder copied in part still shows up; say what went wrong.
                if dest.exists() {
                    out.top.push(dest);
                }
                out.errors.push(e);
            }
        }
    }
    out
}

/// `models/`, `/models`, `models\creatures` -> a path inside assets/; "" is assets/ itself.
fn clean_folder(folder: &str) -> Result<PathBuf, String> {
    let trimmed = folder.trim().trim_matches(|c: char| c == '/' || c == '\\');
    let path = PathBuf::from(trimmed.replace('\\', "/"));
    // (A drive letter is a prefix only on Windows; no folder inside assets/ has a colon anywhere.)
    if !trimmed.contains(':') && path.components().all(|c| matches!(c, Component::Normal(_))) {
        Ok(path)
    } else {
        Err(format!("'{folder}' is not a folder inside assets/"))
    }
}

/// Copy `sources` (absolute files or folders) into `folder` (relative to
/// assets/), import the FBX models among them now, re-read the Assets listing,
/// select the first copy and say what happened in the status bar. The one
/// path for an OS drop, Import New Asset… and the API.
pub fn import_files(world: &mut World, sources: &[PathBuf], folder: &str) -> Result<Imported, String> {
    if sources.is_empty() {
        return Err("no files to import".into());
    }
    let assets = crate::project_ops::assets_dir(world)?;
    let folder = clean_folder(folder)?;
    let dest = assets.join(&folder);
    std::fs::create_dir_all(&dest).map_err(|e| format!("could not create {}: {e}", dest.display()))?;
    let copied = copy_into(sources, &dest);
    let rel = |p: &Path| p.strip_prefix(&assets).ok().map(|r| r.to_string_lossy().replace('\\', "/"));
    let mut report = Imported {
        folder: folder.to_string_lossy().replace('\\', "/"),
        items: copied.top.iter().filter_map(|p| rel(p.as_path())).collect(),
        files: copied.files.len(),
        models: Vec::new(),
        errors: copied.errors,
    };
    // FBX models now, like Unity's import (the file watcher would only get to them later).
    for file in &copied.files {
        let Some(r) = rel(file.as_path()) else { continue };
        if !crate::model_import::is_fbx(&r) {
            continue;
        }
        match crate::model_import::resolve_model(world, &r) {
            Ok(_) => report.models.push(r),
            Err(e) => report.errors.push(e),
        }
    }
    for e in &report.errors {
        warn!("Import: {e}");
    }
    crate::state::set_status(world, report.summary());
    let mut changed = copied.files;
    changed.extend(copied.top);
    crate::ui::request(world, UiRequest::FilesChanged(changed));
    if let Some(first) = report.items.first() {
        crate::ui::request(world, UiRequest::ShowAsset(first.clone()));
    }
    Ok(report)
}

/// Import and put a failure in the status bar (a drop or the dialog has no
/// one to return an error to).
fn import_and_report(world: &mut World, sources: &[PathBuf], folder: &str) {
    if let Err(e) = import_files(world, sources, folder) {
        crate::state::set_status(world, format!("Could not import: {e}"));
    }
}

/// The mouse in `window`'s client area, in physical pixels (what the API's
/// x, y and a window screenshot use). Windows: asked from the OS, since the
/// window gets no cursor moves while the OS drags files over it; elsewhere
/// the window's last known cursor.
pub fn cursor_in_window(window: &Window, handle: Option<&RawHandleWrapper>) -> Option<Vec2> {
    #[cfg(windows)]
    {
        if let Some(p) = handle.and_then(win32_cursor) {
            return Some(p);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = handle;
    }
    window.physical_cursor_position()
}

#[cfg(windows)]
fn win32_cursor(handle: &RawHandleWrapper) -> Option<Vec2> {
    use raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::{HWND, POINT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let RawWindowHandle::Win32(h) = handle.get_window_handle() else { return None };
    let hwnd = h.hwnd.get() as HWND;
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: two plain user32 calls with a valid out pointer; `hwnd` is the
    // window Bevy created, kept alive by its RawHandleWrapper.
    let ok = unsafe { GetCursorPos(&mut p) != 0 && ScreenToClient(hwnd, &mut p) != 0 };
    ok.then(|| Vec2::new(p.x as f32, p.y as f32))
}

/// Physical window pixels -> egui points (the OS scale and the editor's zoom).
fn to_points(physical: Vec2, pixels_per_point: f32) -> egui::Pos2 {
    let ppp = pixels_per_point.max(0.01);
    egui::pos2(physical.x / ppp, physical.y / ppp)
}

/// The Assets folder (relative to assets/) that takes files dropped at
/// `physical` (window pixels): the folder drawn there, else the shown one.
fn drop_folder(ui: &EditorUiState, physical: Option<Vec2>) -> String {
    ui.assets.drop_folder(physical.map(|p| to_points(p, ui.pixels_per_point)))
}

/// Where the files the OS drags over the editor are, in egui points, while
/// they hover (None otherwise), so the Assets panel can light up the folder
/// that would take them. The OS sends no cursor moves during its drag (and no
/// event when the mouse moves), so this asks it every frame, but only while
/// files hover: the one exception to "react to events" here.
pub fn hover_point(world: &World, pixels_per_point: f32) -> Option<egui::Pos2> {
    let hovering = world.get_resource::<OsFileImport>()?.hovering.as_ref()?;
    let window = world.get::<Window>(hovering.window)?;
    let physical = cursor_in_window(window, world.get::<RawHandleWrapper>(hovering.window))?;
    Some(to_points(physical, pixels_per_point))
}

/// How many files hover over the editor (0 when none).
pub fn hover_count(world: &World) -> usize {
    world.get_resource::<OsFileImport>().and_then(|i| i.hovering.as_ref()).map_or(0, |h| h.paths.len())
}

/// EditorUpdate: files from the OS's file manager (hovering, dropped) and the
/// Import dialog's answer. Standalone only: an attached game keeps its drops.
pub fn handle_os_files(
    mut messages: MessageReader<FileDragAndDrop>,
    mut import: ResMut<OsFileImport>,
    ui: Res<EditorUiState>,
    state: Res<EditorState>,
    windows: Query<(&Window, Option<&RawHandleWrapper>)>,
    mut commands: Commands,
) {
    if state.mode.assets_dir().is_none() {
        return;
    }
    let mut dropped: Vec<PathBuf> = Vec::new();
    let mut drop_window = None;
    for message in messages.read() {
        match message {
            // One message per file, when the drag enters the window.
            FileDragAndDrop::HoveredFile { window, path_buf } => {
                let hovering = import.hovering.get_or_insert_with(|| HoveredFiles { window: *window, paths: Vec::new() });
                if hovering.window != *window {
                    *hovering = HoveredFiles { window: *window, paths: Vec::new() };
                }
                hovering.paths.push(path_buf.clone());
            }
            FileDragAndDrop::HoveredFileCanceled { .. } => import.hovering = None,
            // One message per file of the drop, all in the same frame.
            FileDragAndDrop::DroppedFile { window, path_buf } => {
                import.hovering = None;
                drop_window = Some(*window);
                dropped.push(path_buf.clone());
            }
        }
    }
    if let Some(window) = drop_window {
        let at = windows.get(window).ok().and_then(|(w, handle)| cursor_in_window(w, handle));
        let folder = drop_folder(&ui, at);
        commands.queue(move |w: &mut World| import_and_report(w, &dropped, &folder));
    }
    // The dialog's thread answers once (a channel message: an event, not a poll of state).
    let answer = import
        .dialog
        .as_mut()
        .map(|d| d.answer.get_mut().map_or(Err(mpsc::TryRecvError::Disconnected), |rx| rx.try_recv()));
    match answer {
        None | Some(Err(mpsc::TryRecvError::Empty)) => {}
        Some(Ok(Some(paths))) => {
            let folder = import.dialog.take().map(|d| d.folder).unwrap_or_default();
            if !paths.is_empty() {
                commands.queue(move |w: &mut World| import_and_report(w, &paths, &folder));
            }
        }
        // Cancelled, or the dialog's thread ended without answering.
        Some(Ok(None)) | Some(Err(mpsc::TryRecvError::Disconnected)) => import.dialog = None,
    }
}

/// Assets ▸ Import New Asset…: the OS's file picker (several files at once)
/// on its own thread; the picked files are imported into `folder` (relative
/// to assets/) like a drop when it answers.
pub fn open_import_dialog(world: &mut World, folder: String) {
    let already_open = world.get_resource::<OsFileImport>().is_none_or(|i| i.dialog.is_some());
    if already_open {
        crate::state::set_status(world, "The Import New Asset dialog is already open");
        return;
    }
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("import-new-asset".into()).spawn(move || {
        let picked = rfd::FileDialog::new().set_title("Import New Asset").pick_files();
        let _ = tx.send(picked);
    });
    match spawned {
        Ok(_) => world.resource_mut::<OsFileImport>().dialog = Some(ImportDialog { folder, answer: Mutex::new(rx) }),
        Err(e) => crate::state::set_status(world, format!("Could not open the Import dialog: {e}")),
    }
}

/// Show `path` in the OS's file manager, selected in its folder (Unity's
/// Show in Explorer). Elsewhere than Windows: its folder opens.
pub fn show_in_file_manager(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer wants `/select,"<path>"` exactly; std's quoting of a single argument would change it.
        let shown = path.display().to_string().replace('/', "\\");
        let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{shown}\"")).spawn();
    }
    #[cfg(not(windows))]
    {
        crate::project_ops::open_in_file_manager(path.parent().unwrap_or(path));
    }
}

// ---- API ---------------------------------------------------------------------

fn param_paths(params: &Option<Value>) -> Result<Vec<PathBuf>, String> {
    let list = params
        .as_ref()
        .and_then(|p| p.get("paths"))
        .and_then(Value::as_array)
        .ok_or("'paths' is required: absolute paths of files or folders")?;
    let mut out = Vec::new();
    for v in list {
        let path = PathBuf::from(v.as_str().ok_or("'paths' must hold strings")?);
        if !path.is_absolute() {
            return Err(format!("{} is not an absolute path", path.display()));
        }
        out.push(path);
    }
    Ok(out)
}

/// `editor.import_files`: what a drop on `folder` (default: the folder the
/// Assets panel shows) does.
pub fn m_import_files(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let paths = param_paths(&params)?;
    let folder = match crate::remote::p_str(&params, "folder") {
        Some(f) => f,
        None => world.get_resource::<EditorUiState>().map(|u| u.assets.drop_folder(None)).unwrap_or_default(),
    };
    Ok(import_files(world, &paths, &folder)?.to_json())
}

/// `editor.drop_files`: an OS drop at window pixels (x, y), through the same
/// hit-test as a real drop.
pub fn m_drop_files(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let paths = param_paths(&params)?;
    let x = crate::remote::p_f32(&params, "x").ok_or("'x' (window pixels) is required")?;
    let y = crate::remote::p_f32(&params, "y").ok_or("'y' (window pixels) is required")?;
    let folder = drop_folder(world.get_resource::<EditorUiState>().ok_or("the editor UI is not running")?, Some(Vec2::new(x, y)));
    Ok(import_files(world, &paths, &folder)?.to_json())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taken_names_get_unitys_number() {
        fn taken(set: &'static [&'static str]) -> impl Fn(&str) -> bool {
            move |n: &str| set.iter().any(|s| *s == n)
        }
        assert_eq!(numbered_name("rock.glb", false, taken(&[])), "rock.glb");
        assert_eq!(numbered_name("rock.glb", false, taken(&["rock.glb"])), "rock 1.glb");
        assert_eq!(numbered_name("rock.glb", false, taken(&["rock.glb", "rock 1.glb"])), "rock 2.glb");
        assert_eq!(numbered_name("rock 1.glb", false, taken(&["rock 1.glb"])), "rock 2.glb");
        assert_eq!(numbered_name("models", true, taken(&["models"])), "models 1");
        // A folder's dot is part of its name.
        assert_eq!(numbered_name("v1.2", true, taken(&["v1.2"])), "v1.2 1");
        assert_eq!(numbered_name("gold.material.ron", false, taken(&["gold.material.ron"])), "gold 1.material.ron");
        assert_eq!(numbered_name("level.scn.ron", false, taken(&["level.scn.ron"])), "level 1.scn.ron");
        assert_eq!(numbered_name("README", false, taken(&["README"])), "README 1");
        assert_eq!(numbered_name(".hidden", false, taken(&[".hidden"])), ".hidden 1");
    }

    #[test]
    fn extensions_split_like_the_assets_panel_shows_them() {
        assert_eq!(split_extension("wolf.fbx"), ("wolf", ".fbx"));
        assert_eq!(split_extension("wolf.fbx.import.ron"), ("wolf", ".fbx.import.ron"));
        assert_eq!(split_extension("a.b.png"), ("a.b", ".png"));
        assert_eq!(split_extension(".material.ron"), (".material", ".ron"));
    }

    #[test]
    fn folders_stay_inside_assets() {
        assert_eq!(clean_folder("").unwrap(), PathBuf::new());
        assert_eq!(clean_folder("/models/").unwrap(), PathBuf::from("models"));
        assert_eq!(clean_folder("models\\creatures").unwrap(), PathBuf::from("models/creatures"));
        for bad in ["../x", "a/../b", "C:/x", "./a"] {
            assert!(clean_folder(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_summary_says_what_happened() {
        let mut r = Imported { folder: "models".into(), files: 2, ..default() };
        assert_eq!(r.summary(), "Imported 2 files into models/");
        r.folder.clear();
        r.files = 1;
        r.models.push("wolf.fbx".into());
        assert_eq!(r.summary(), "Imported 1 file into assets/ (1 FBX model converted)");
        r.errors = vec!["could not copy a".into(), "could not copy b".into()];
        assert!(r.summary().ends_with("; could not copy a (and 1 more problems, see the Console)"));
    }

    /// A scratch folder under the system temp folder (removed by the test).
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!("bevy_editor_import_{tag}_{nanos}"));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn files_and_folders_copy_under_free_names() {
        let s = Scratch::new("copy");
        let src = s.0.join("src");
        std::fs::create_dir_all(src.join("pack/textures")).unwrap();
        std::fs::write(src.join("rock.glb"), b"glb").unwrap();
        std::fs::write(src.join("pack/a.png"), b"a").unwrap();
        std::fs::write(src.join("pack/textures/b.png"), b"b").unwrap();
        let dest = s.0.join("assets/models");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("rock.glb"), b"old").unwrap();

        let copied = copy_into(&[src.join("rock.glb"), src.join("pack"), src.join("missing.png")], &dest);
        assert_eq!(copied.top, vec![dest.join("rock 1.glb"), dest.join("pack")]);
        assert_eq!(copied.files.len(), 3);
        assert_eq!(copied.errors.len(), 1, "{:?}", copied.errors);
        assert_eq!(std::fs::read(dest.join("rock.glb")).unwrap(), b"old", "the old file stays");
        assert_eq!(std::fs::read(dest.join("rock 1.glb")).unwrap(), b"glb");
        assert_eq!(std::fs::read(dest.join("pack/textures/b.png")).unwrap(), b"b");

        // Again: the folder gets a number too.
        let again = copy_into(&[src.join("pack")], &dest);
        assert_eq!(again.top, vec![dest.join("pack 1")]);
    }

    #[test]
    fn a_folder_is_not_copied_into_itself() {
        let s = Scratch::new("self");
        let folder = s.0.join("models");
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        let copied = copy_into(std::slice::from_ref(&folder), &folder.join("inner"));
        assert!(copied.top.is_empty());
        assert_eq!(copied.errors.len(), 1);
    }
}
