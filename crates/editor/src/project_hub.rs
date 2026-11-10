//! The Project Hub (Unity Hub's start screen): pick a project or make a new
//! one, before an editor opens.
//!
//! `bevy-editor` started without `--project` (or with `--hub`) runs the hub
//! instead of the editor: a small app of its own in the same program, one
//! window with egui only (no project folder, no editor, no remote API), see
//! `editor_app::run_hub` and [`ProjectHubPlugin`]. A project folder is fixed
//! for the life of an editor process (the asset folder), so opening a
//! project starts this program again with `--project <dir>` and the hub
//! quits. The editor's File > New Project… / Open Project… go the other way:
//! they start the hub and the editor quits ([`switch_to_hub`]).
//!
//! **The launcher.** The stock `bevy-editor` is the launcher: it shows the
//! hub. A project with Rust code runs in its own editor binary (its code is
//! compiled in), which must never show the hub for another project. So the
//! launcher's path travels to every editor it starts in the environment
//! variable [`LAUNCHER_ENV`] ([`launcher`], [`start_launcher`]); a project's
//! editor started by hand (cargo) has none and says so in the status bar.
//!
//! **Recent projects** are the user's, not a project's:
//! `%APPDATA%/BevyEditor/projects.ron` ([`store_file`], next to the
//! preferences). Every start of a standalone editor on a project records it
//! ([`record_this_project`]); automated runs (`--background`, `--hidden`)
//! write nothing there.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy_egui::{EguiContext, EguiContexts, EguiPlugin, EguiPrimaryContextPass, egui};
use editor_runtime::project::{self, PROJECT_FILE};
use editor_runtime::project_code;
use editor_runtime::project_templates::{self, ProjectTemplate};
use serde::{Deserialize, Serialize};

use crate::state::{EditorMode, EditorState, set_status};

/// The environment variable that holds the launcher's path (the stock
/// `bevy-editor` that shows the hub) for the editors it starts.
pub const LAUNCHER_ENV: &str = "BEVY_EDITOR_LAUNCHER";
/// Show the hub (also with `--project`, and in automated runs).
pub const HUB_FLAG: &str = "--hub";
/// Show the hub on its New Project form.
pub const HUB_NEW_FLAG: &str = "--hub-new";
/// `--hub-screenshot <png>`: show the hub, save a picture of its window after
/// [`SCREENSHOT_AFTER_FRAMES`] frames, then quit (tests, with `--hidden`).
pub const HUB_SCREENSHOT_FLAG: &str = "--hub-screenshot";
/// Open the bundled sample project instead of the hub when no `--project`
/// is given (the MCP server's `launch`, which needs the editor's API).
pub const NO_HUB_FLAG: &str = "--no-hub";
/// `--new-project <dir> [--template <id>] [--name <name>]`: the hub's New
/// Project without its window (scripts, tests): make the project from the
/// template (default: the empty one; the name defaults to the folder's),
/// then open it ([`new_project_from_args`]).
pub const NEW_PROJECT_FLAG: &str = "--new-project";
pub const TEMPLATE_FLAG: &str = "--template";
pub const NAME_FLAG: &str = "--name";
/// Flags followed by a value that belong to starting the hub or making a
/// project: never passed on to the editor that opens the project.
const START_FLAGS_WITH_VALUE: [&str; 5] = [HUB_SCREENSHOT_FLAG, "--project", NEW_PROJECT_FLAG, TEMPLATE_FLAG, NAME_FLAG];
/// Frames the hub draws before `--hub-screenshot` takes its picture (egui
/// needs a few passes to lay out, the window a few to appear).
pub const SCREENSHOT_AFTER_FRAMES: u32 = 30;
/// The longest the recent projects list gets.
pub const MAX_RECENT: usize = 20;
/// The name a project gets when its name has nothing a folder can be called.
pub const DEFAULT_PROJECT_NAME: &str = "New Project";
/// What File > New Project… / Open Project… say when there is no launcher.
pub const NO_LAUNCHER: &str = "Switching projects needs bevy-editor: start bevy-editor (it shows the Project Hub). \
                               This editor was started without it, so it doesn't know where it is.";

const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
const ERROR_RED: egui::Color32 = egui::Color32::from_rgb(230, 110, 100);
const WARN_YELLOW: egui::Color32 = egui::Color32::from_rgb(220, 180, 90);
const RUST_TAG: egui::Color32 = egui::Color32::from_rgb(170, 75, 30);
const MISSING_TAG: egui::Color32 = egui::Color32::from_rgb(140, 60, 55);
const ROW_HEIGHT: f32 = 46.0;

/// Which page of the hub shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubPage {
    /// The recent and bundled projects with Open, Open Other…, New Project….
    Projects,
    /// The New Project form.
    NewProject,
}

// ---------------------------------------------------------------------------
// The recent projects store
// ---------------------------------------------------------------------------

/// One project in the recent list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecentProject {
    pub path: PathBuf,
    /// Its name from project.ron when it was last opened (shown when the
    /// file is gone).
    pub name: String,
    /// When it was last opened, in seconds since 1970-01-01 (UTC).
    pub last_opened: u64,
}

/// `projects.ron`: the recent projects, most recently opened first, and
/// where the last new project was made.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectStore {
    pub recent: Vec<RecentProject>,
    /// The New Project form's last Location (the folder new projects go in).
    pub last_location: Option<PathBuf>,
}

/// `%APPDATA%/BevyEditor/projects.ron` on Windows,
/// `~/.config/BevyEditor/projects.ron` elsewhere.
pub fn store_file() -> Option<PathBuf> {
    Some(crate::external_editor::user_config_dir()?.join("projects.ron"))
}

impl ProjectStore {
    /// The store in `file`; an empty one when the file is missing or can't
    /// be read (the log says why).
    pub fn load_from(file: &Path) -> Self {
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                info!("No recent projects yet ({} does not exist)", file.display());
                return Self::default();
            }
            Err(e) => {
                warn!("Could not read the recent projects {}: {e}", file.display());
                return Self::default();
            }
        };
        ron::from_str(&text).unwrap_or_else(|e| {
            warn!("Ignoring the unreadable recent projects {}: {e}", file.display());
            Self::default()
        })
    }

    pub fn save_to(&self, file: &Path) -> Result<(), String> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(file, text).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// `path` was opened at `now`: it goes to the top of the list (once),
    /// with this name; the list keeps at most [`MAX_RECENT`].
    pub fn add(&mut self, path: &Path, name: &str, now: u64) {
        self.remove(path);
        self.recent.insert(0, RecentProject { path: project::absolute(path), name: name.to_string(), last_opened: now });
        self.recent.truncate(MAX_RECENT);
    }

    /// Take `path` off the list.
    pub fn remove(&mut self, path: &Path) {
        self.recent.retain(|r| !same_project(&r.path, path));
    }
}

/// Whether two paths name the same project folder: compared as absolute
/// paths, and without regard to case on Windows (its file names don't).
pub fn same_project(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

fn path_key(path: &Path) -> String {
    let text = project::absolute(path).to_string_lossy().to_string();
    if cfg!(windows) { text.to_lowercase() } else { text }
}

/// Seconds since 1970-01-01 (UTC) now.
pub fn now_secs() -> u64 {
    // A clock set before 1970 counts as 1970 (the "ago" texts then say "today").
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// When a project was last opened, as the list shows it: "today",
/// "yesterday", "5 days ago", and the date (2026-10-01) after 30 days.
/// Days are counted in UTC.
pub fn ago_text(then: u64, now: u64) -> String {
    match (now / SECONDS_PER_DAY).saturating_sub(then / SECONDS_PER_DAY) {
        0 => "today".into(),
        1 => "yesterday".into(),
        days @ 2..=30 => format!("{days} days ago"),
        _ => date_text(then),
    }
}

/// "2026-10-01" for seconds since 1970-01-01 (UTC).
fn date_text(secs: u64) -> String {
    // Howard Hinnant's days-to-civil-date algorithm (proleptic Gregorian).
    let z = (secs / SECONDS_PER_DAY) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The folder a new project called `name` gets: letters, digits, spaces,
/// '-' and '_' are kept, the rest is left out; [`DEFAULT_PROJECT_NAME`]
/// when nothing is left.
pub fn folder_name_for(name: &str) -> String {
    let kept: String = name.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect();
    let kept = kept.trim();
    if kept.is_empty() { DEFAULT_PROJECT_NAME.to_string() } else { kept.to_string() }
}

/// The project's name from its project.ron (its folder's name when the
/// file has none).
pub fn project_name(dir: &Path) -> String {
    let name = project::load_project(dir).name;
    if !name.trim().is_empty() {
        return name;
    }
    dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| DEFAULT_PROJECT_NAME.to_string())
}

/// Put `dir` at the top of the user's recent projects (the real store file).
pub fn record_open(dir: &Path, name: &str) -> Result<(), String> {
    let file = store_file().ok_or("no folder for the recent projects (neither APPDATA nor HOME is set)")?;
    let mut store = ProjectStore::load_from(&file);
    store.add(dir, name, now_secs());
    store.save_to(&file)
}

/// PostStartup (standalone): this editor's project goes to the top of the
/// recent projects. Not in automated runs: they write no per-user files.
pub fn record_this_project(world: &mut World) {
    if world.contains_resource::<crate::BackgroundWindow>() {
        return;
    }
    let EditorMode::Standalone { project_dir, config } = &world.resource::<EditorState>().mode else { return };
    let name = if config.name.trim().is_empty() { project_name(project_dir) } else { config.name.clone() };
    if let Err(e) = record_open(project_dir, &name) {
        warn!("Could not record {} in the recent projects: {e}", project_dir.display());
    }
}

// ---------------------------------------------------------------------------
// Arguments and the launcher
// ---------------------------------------------------------------------------

/// `args` (without the program) without the flags in `alone` and without
/// the flags in `with_value` together with the value after each.
fn without_flags(args: &[String], alone: &[&str], with_value: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if with_value.contains(&arg.as_str()) {
            rest.next();
        } else if !alone.contains(&arg.as_str()) {
            out.push(arg.clone());
        }
    }
    out
}

/// Whether the arguments (without the program) ask for the hub by name.
pub fn hub_asked_for(args: &[String]) -> bool {
    args.iter().any(|a| a == HUB_FLAG || a == HUB_NEW_FLAG || a == HUB_SCREENSHOT_FLAG)
}

/// Whether the stock editor shows the hub: asked for by a hub flag, or no
/// `--project` was given. `automated` (`--background` / `--hidden`) or
/// [`NO_HUB_FLAG`] without a hub flag keeps the old start on the bundled
/// sample project, so automated runs don't change.
pub fn should_show_hub(args: &[String], automated: bool) -> bool {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    hub_asked_for(args) || (!automated && !has(NO_HUB_FLAG) && !has("--project"))
}

/// The arguments for the editor that opens `project` from the hub: the
/// hub's own (without the hub flags and any `--project`) and `--project <dir>`.
pub fn project_editor_args(hub_args: &[String], project: &Path) -> Vec<OsString> {
    let mut out: Vec<OsString> =
        without_flags(hub_args, &[HUB_FLAG, HUB_NEW_FLAG, NO_HUB_FLAG], &START_FLAGS_WITH_VALUE)
        .into_iter()
        .map(OsString::from)
        .collect();
    out.push("--project".into());
    out.push(project.as_os_str().to_os_string());
    out
}

/// The arguments for the hub started from an editor (File > New Project… /
/// Open Project…): the editor's own without what belongs to its project
/// (`--project`, `--source`, `--no-game-code`), then the hub flags.
pub fn hub_args(editor_args: &[String], page: HubPage) -> Vec<OsString> {
    let mut out: Vec<OsString> = without_flags(
        editor_args,
        &[HUB_FLAG, HUB_NEW_FLAG, NO_HUB_FLAG, crate::game_build::NO_GAME_CODE_FLAG],
        &[HUB_SCREENSHOT_FLAG, "--project", "--source"],
    )
    .into_iter()
    .map(OsString::from)
    .collect();
    out.push(HUB_FLAG.into());
    if page == HubPage::NewProject {
        out.push(HUB_NEW_FLAG.into());
    }
    out
}

/// [`NEW_PROJECT_FLAG`]: make the project the arguments (without the
/// program) describe, then start this program on it with the remaining
/// arguments. Returns the new project's folder and the editor's process id.
pub fn new_project_from_args(args: &[String]) -> Result<(PathBuf, u32), String> {
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let dir = value(NEW_PROJECT_FLAG).ok_or_else(|| format!("{NEW_PROJECT_FLAG} needs the new project's folder"))?;
    let dir = project::absolute(Path::new(&dir));
    let template = value(TEMPLATE_FLAG).unwrap_or_else(|| project_templates::EMPTY.to_string());
    let name = value(NAME_FLAG).unwrap_or_else(|| {
        dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| DEFAULT_PROJECT_NAME.to_string())
    });
    project_templates::create(&template, &dir, &name)?;
    let exe = std::env::current_exe().map_err(|e| format!("could not find this program: {e}"))?;
    let pid = start_launcher(&exe, &project_editor_args(args, &dir)).map_err(|e| format!("could not start {}: {e}", exe.display()))?;
    Ok((dir, pid))
}

/// Set by `editor_app` in the stock `bevy-editor` (no game code built in):
/// this program is the launcher itself.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct StockEditor;

/// Whether this editor is the stock `bevy-editor`.
pub fn is_stock(world: &World) -> bool {
    world.contains_resource::<StockEditor>()
}

/// The launcher (the stock `bevy-editor`, which shows the hub): the path in
/// [`LAUNCHER_ENV`] when it is set, else this program when it is the stock
/// editor (`stock`). None for a project's own editor started without it.
pub fn launcher(stock: bool) -> Option<PathBuf> {
    let from_env = std::env::var_os(LAUNCHER_ENV).filter(|v| !v.is_empty()).map(PathBuf::from);
    let own = || if stock { std::env::current_exe().ok() } else { None };
    from_env.or_else(own).filter(|p| p.is_file())
}

/// Start the launcher with `args`; it learns its own path through
/// [`LAUNCHER_ENV`] and passes it on. Returns the new process's id.
pub fn start_launcher(launcher: &Path, args: &[OsString]) -> Result<u32, String> {
    let mut cmd = Command::new(launcher);
    cmd.args(args).env(LAUNCHER_ENV, launcher);
    // An editor restarted after a recompile has this set; the next one is
    // no such restart.
    cmd.env_remove(crate::game_build::RESTARTED_ENV);
    if let Ok(dir) = std::env::current_dir() {
        cmd.current_dir(dir);
    }
    cmd.spawn().map(|child| child.id()).map_err(|e| e.to_string())
}

/// File > New Project… / Open Project… (after the scene's unsaved changes
/// were dealt with, `ui::request_switch_project`): the hub starts and this
/// editor quits.
pub fn switch_to_hub(world: &mut World, page: HubPage) {
    let Some(launcher) = launcher(is_stock(world)) else {
        set_status(world, NO_LAUNCHER);
        return;
    };
    crate::session::save_now(world);
    let editor_args: Vec<String> = std::env::args().skip(1).collect();
    match start_launcher(&launcher, &hub_args(&editor_args, page)) {
        Ok(pid) => {
            info!("Started the Project Hub {} (pid {pid}); this editor closes", launcher.display());
            crate::playmode::exit_editor(world, AppExit::Success);
        }
        Err(e) => set_status(world, format!("Could not start the Project Hub {}: {e}", launcher.display())),
    }
}

// ---------------------------------------------------------------------------
// The hub app
// ---------------------------------------------------------------------------

/// How the hub was started.
#[derive(Clone, Debug)]
pub struct HubOptions {
    /// The hub's arguments (without the program); the editor it starts gets them.
    pub args: Vec<String>,
    pub start_page: HubPage,
    /// `--hub-screenshot <png>`.
    pub screenshot: Option<PathBuf>,
    /// `--background` / `--hidden`: write nothing to the user's files.
    pub automated: bool,
    /// The bundled project to list when no folder next to the program has
    /// one (a developer build: the repository's sample_project).
    pub fallback_bundled: Option<PathBuf>,
}

impl HubOptions {
    /// From the hub's arguments (without the program).
    pub fn from_args(args: &[String], automated: bool, fallback_bundled: Option<PathBuf>) -> Self {
        let screenshot =
            args.iter().position(|a| a == HUB_SCREENSHOT_FLAG).and_then(|i| args.get(i + 1)).map(|p| project::absolute(Path::new(p)));
        let start_page = if args.iter().any(|a| a == HUB_NEW_FLAG) { HubPage::NewProject } else { HubPage::Projects };
        Self { args: args.to_vec(), start_page, screenshot, automated, fallback_bundled }
    }
}

/// The hub: its window's contents and what it does. `editor_app::run_hub`
/// adds it after Bevy's default plugins.
pub struct ProjectHubPlugin(pub HubOptions);

impl Plugin for ProjectHubPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<EguiPlugin>() {
            app.add_plugins(EguiPlugin::default());
        }
        app.insert_resource(ProjectHub::new(&self.0))
            .add_systems(Startup, spawn_camera)
            .add_systems(EguiPrimaryContextPass, (theme_new_contexts, hub_ui).chain());
        if let Some(path) = &self.0.screenshot {
            app.insert_resource(HubScreenshot::Waiting { path: path.clone(), frames_left: SCREENSHOT_AFTER_FRAMES })
                .add_systems(Last, take_screenshot);
        }
    }
}

/// The camera bevy_egui draws the hub with (it becomes the primary egui context).
fn spawn_camera(mut commands: Commands) {
    commands.spawn(Camera2d);
}

/// The editor's own look, as soon as the context exists.
fn theme_new_contexts(mut contexts: Query<&mut EguiContext, Added<EguiContext>>) {
    for mut context in &mut contexts {
        crate::ui::apply_theme(context.get_mut());
    }
}

/// One project in the hub's lists.
#[derive(Clone, Debug)]
struct ProjectRow {
    path: PathBuf,
    name: String,
    has_code: bool,
    /// Its folder or project.ron is gone.
    missing: bool,
    /// "yesterday" (recent projects only).
    opened: Option<String>,
}

/// What a folder picker is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FolderPurpose {
    /// Open Other…: a project's folder to open.
    OpenOther,
    /// The New Project form's Browse…: where the new project goes.
    Location,
}

/// The OS's folder picker, open on its own thread.
struct FolderDialog {
    purpose: FolderPurpose,
    answer: Mutex<Receiver<Option<PathBuf>>>,
}

/// The New Project form.
#[derive(Clone, Debug)]
struct NewProjectForm {
    name: String,
    /// The folder the project's folder goes in.
    location: String,
    /// The chosen template's id.
    template: String,
    /// Why the last Create failed.
    error: Option<String>,
}

impl NewProjectForm {
    /// `<location>/<folder name>`.
    fn project_dir(&self) -> PathBuf {
        PathBuf::from(self.location.trim()).join(folder_name_for(&self.name))
    }

    /// Why Create can't run now (None: it can).
    fn blocker(&self) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("Type a name for the project".into());
        }
        if self.location.trim().is_empty() {
            return Some("Choose a location: the folder the project's folder goes in".into());
        }
        let dir = self.project_dir();
        if dir.is_file() {
            return Some(format!("{} is a file", dir.display()));
        }
        let not_empty = std::fs::read_dir(&dir).is_ok_and(|mut entries| entries.next().is_some());
        if not_empty {
            return Some(format!("The folder {} already exists and is not empty: choose another name", dir.display()));
        }
        None
    }
}

/// Something the user did in the hub, done after its UI pass ([`apply`]).
#[derive(Clone, Debug)]
enum HubAction {
    Select(PathBuf),
    Open(PathBuf),
    Remove(PathBuf),
    PickFolder(FolderPurpose),
    ShowPage(HubPage),
    Create,
}

/// The hub's state.
#[derive(Resource)]
struct ProjectHub {
    page: HubPage,
    options: HubOptions,
    /// None when there is no folder for it (no APPDATA / HOME).
    store_file: Option<PathBuf>,
    store: ProjectStore,
    recent: Vec<ProjectRow>,
    bundled: Vec<ProjectRow>,
    selected: Option<PathBuf>,
    /// Why the last Open / Open Other… failed (the red line).
    error: Option<String>,
    form: NewProjectForm,
    templates: Vec<ProjectTemplate>,
    dialog: Option<FolderDialog>,
}

impl ProjectHub {
    fn new(options: &HubOptions) -> Self {
        let store_file = store_file();
        let store = store_file.as_deref().map(ProjectStore::load_from).unwrap_or_default();
        let templates = project_templates::list();
        let location = store.last_location.clone().unwrap_or_else(default_location);
        let form = NewProjectForm {
            name: DEFAULT_PROJECT_NAME.to_string(),
            location: location.display().to_string(),
            template: templates.first().map(|t| t.id.clone()).unwrap_or_default(),
            error: None,
        };
        let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
        let bundled = bundled_projects(exe_dir.as_deref(), options.fallback_bundled.as_deref())
            .into_iter()
            .map(|path| ProjectRow {
                name: project_name(&path),
                has_code: project_code::has_code(&path),
                missing: false,
                opened: None,
                path,
            })
            .collect();
        let mut hub = Self {
            page: options.start_page,
            options: options.clone(),
            store_file,
            store,
            recent: Vec::new(),
            bundled,
            selected: None,
            error: None,
            form,
            templates,
            dialog: None,
        };
        hub.refresh_recent();
        hub.selected = hub.recent.iter().chain(&hub.bundled).find(|r| !r.missing).map(|r| r.path.clone());
        hub
    }

    /// The recent rows again from the store (after it changed).
    fn refresh_recent(&mut self) {
        let now = now_secs();
        self.recent = self
            .store
            .recent
            .iter()
            .map(|r| {
                let missing = !r.path.join(PROJECT_FILE).is_file();
                ProjectRow {
                    path: r.path.clone(),
                    name: if missing { r.name.clone() } else { project_name(&r.path) },
                    has_code: !missing && project_code::has_code(&r.path),
                    missing,
                    opened: Some(ago_text(r.last_opened, now)),
                }
            })
            .collect();
    }

    fn selected_row(&self) -> Option<&ProjectRow> {
        let selected = self.selected.as_deref()?;
        self.recent.iter().chain(&self.bundled).find(|r| same_project(&r.path, selected))
    }

    /// Write the store (not in automated runs).
    fn save_store(&self) {
        if self.options.automated {
            return;
        }
        let Some(file) = &self.store_file else { return };
        if let Err(e) = self.store.save_to(file) {
            warn!("Could not save the recent projects: {e}");
        }
    }

    /// Open `dir`: record it, start the editor on it. The hub quits when this succeeds.
    fn open(&mut self, dir: &Path) -> Result<(), String> {
        let dir = project::absolute(dir);
        if !dir.join(PROJECT_FILE).is_file() {
            return Err(format!("{} has no {PROJECT_FILE}: it is not a project folder", dir.display()));
        }
        self.store.add(&dir, &project_name(&dir), now_secs());
        self.save_store();
        let exe = std::env::current_exe().map_err(|e| format!("could not find this program: {e}"))?;
        let pid = start_launcher(&exe, &project_editor_args(&self.options.args, &dir))
            .map_err(|e| format!("Could not start {}: {e}", exe.display()))?;
        info!("Opening the project {}: started {} (pid {pid})", dir.display(), exe.display());
        Ok(())
    }

    fn remove(&mut self, dir: &Path) {
        self.store.remove(dir);
        self.save_store();
        self.refresh_recent();
        if self.selected.as_deref().is_some_and(|s| same_project(s, dir)) {
            self.selected = None;
        }
    }

    /// Open the OS's folder picker on its own thread.
    fn pick_folder(&mut self, purpose: FolderPurpose) {
        if self.dialog.is_some() {
            return;
        }
        let (title, start) = match purpose {
            FolderPurpose::OpenOther => ("Open a project's folder", None),
            FolderPurpose::Location => {
                ("Where new projects go", Some(PathBuf::from(self.form.location.trim())).filter(|p| p.is_dir()))
            }
        };
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("hub-folder-dialog".into()).spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title(title);
            if let Some(start) = start {
                dialog = dialog.set_directory(start);
            }
            let _ = tx.send(dialog.pick_folder());
        });
        match spawned {
            Ok(_) => self.dialog = Some(FolderDialog { purpose, answer: Mutex::new(rx) }),
            Err(e) => self.error = Some(format!("Could not open the folder picker: {e}")),
        }
    }

    /// The folder picker's answer, once it has one. The picker runs on its
    /// own thread and answers through a channel, which sends Bevy no event,
    /// so the hub looks each frame while it is open (as Import New Asset does).
    fn take_dialog_answer(&mut self) -> Option<HubAction> {
        let dialog = self.dialog.as_ref()?;
        let answer = dialog.answer.lock().ok()?.try_recv();
        let picked = match answer {
            Ok(picked) => picked,
            Err(mpsc::TryRecvError::Empty) => return None,
            // The picker's thread ended without an answer: as cancelled.
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let purpose = dialog.purpose;
        self.dialog = None;
        let folder = picked?;
        match purpose {
            FolderPurpose::OpenOther if folder.join(PROJECT_FILE).is_file() => Some(HubAction::Open(folder)),
            FolderPurpose::OpenOther => {
                self.error = Some(format!(
                    "{} has no {PROJECT_FILE}: pick a project's folder, or make one with New Project…",
                    folder.display()
                ));
                None
            }
            FolderPurpose::Location => {
                self.form.location = folder.display().to_string();
                None
            }
        }
    }

    /// Create: make the project from its template. Returns its folder.
    fn create(&mut self) -> Result<PathBuf, String> {
        if let Some(reason) = self.form.blocker() {
            return Err(reason);
        }
        let location = PathBuf::from(self.form.location.trim());
        std::fs::create_dir_all(&location).map_err(|e| format!("Could not make the folder {}: {e}", location.display()))?;
        let dir = project::absolute(&self.form.project_dir());
        project_templates::create(&self.form.template, &dir, self.form.name.trim())?;
        info!("Created the project {} from the template '{}'", dir.display(), self.form.template);
        self.store.last_location = Some(project::absolute(&location));
        self.save_store();
        Ok(dir)
    }
}

/// `<Documents>/Bevy Projects`: where new projects go until another location is used.
fn default_location() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from);
    let base = home.map(|h| h.join("Documents")).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    base.join("Bevy Projects")
}

/// The projects that come with the editor: every folder next to the
/// program with a project.ron (the packaged build's rust_sample and
/// sample_project), sorted by name; `fallback` when there is none.
fn bundled_projects(exe_dir: Option<&Path>, fallback: Option<&Path>) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = exe_dir
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.join(PROJECT_FILE).is_file())
        .collect();
    found.sort();
    if found.is_empty()
        && let Some(fallback) = fallback.filter(|f| f.join(PROJECT_FILE).is_file())
    {
        found.push(project::absolute(fallback));
    }
    found
}

/// EguiPrimaryContextPass: the hub's window.
fn hub_ui(mut contexts: EguiContexts, mut hub: ResMut<ProjectHub>, mut commands: Commands) -> Result {
    let ctx = contexts.ctx_mut()?.clone();
    let hub = &mut *hub;
    let mut actions: Vec<HubAction> = hub.take_dialog_answer().into_iter().collect();
    let mut root = egui::Ui::new(
        ctx.clone(),
        "project_hub_root".into(),
        egui::UiBuilder::new().layer_id(egui::LayerId::background()).max_rect(ctx.viewport_rect()),
    );
    let action = match hub.page {
        HubPage::Projects => projects_page(&mut root, hub),
        HubPage::NewProject => new_project_page(&mut root, hub),
    };
    actions.extend(action);
    for action in actions {
        apply(hub, action, &mut commands);
    }
    Ok(())
}

/// Do what the user asked for.
fn apply(hub: &mut ProjectHub, action: HubAction, commands: &mut Commands) {
    match action {
        HubAction::Select(dir) => hub.selected = Some(dir),
        HubAction::Open(dir) => match hub.open(&dir) {
            Ok(()) => {
                commands.write_message(AppExit::Success);
            }
            Err(e) => {
                hub.error = Some(e.clone());
                hub.form.error = Some(e);
            }
        },
        HubAction::Remove(dir) => hub.remove(&dir),
        HubAction::PickFolder(purpose) => hub.pick_folder(purpose),
        HubAction::ShowPage(page) => {
            hub.page = page;
            hub.error = None;
            hub.form.error = None;
        }
        HubAction::Create => match hub.create() {
            Ok(dir) => apply(hub, HubAction::Open(dir), commands),
            Err(e) => hub.form.error = Some(e),
        },
    }
}

/// The Projects page: the lists on the left, the buttons on the right.
fn projects_page(root: &mut egui::Ui, hub: &ProjectHub) -> Option<HubAction> {
    let mut action = None;
    let picking = hub.dialog.is_some();
    egui::Panel::right("project_hub_buttons").resizable(false).exact_size(240.0).show_inside(root, |ui| {
        ui.add_space(12.0);
        ui.heading("Bevy Editor");
        ui.weak("Open a project, or make a new one.");
        ui.add_space(16.0);
        let size = egui::vec2(ui.available_width(), 30.0);
        let selected = hub.selected_row().filter(|r| !r.missing);
        let open = ui.add_enabled(selected.is_some() && !picking, egui::Button::new("Open").min_size(size));
        let open = match selected {
            Some(row) => open.on_hover_text(format!("Open {} ({})", row.name, row.path.display())),
            None => open.on_disabled_hover_text("Select a project in the list first"),
        };
        if open.clicked()
            && let Some(row) = selected
        {
            action = Some(HubAction::Open(row.path.clone()));
        }
        ui.add_space(4.0);
        let other = ui
            .add_enabled(!picking, egui::Button::new("Open Other…").min_size(size))
            .on_hover_text("Pick a project's folder (the one with project.ron in it)");
        if other.clicked() {
            action = Some(HubAction::PickFolder(FolderPurpose::OpenOther));
        }
        ui.add_space(4.0);
        let new = ui
            .add_enabled(!picking, egui::Button::new("New Project…").min_size(size))
            .on_hover_text("Make a new project from a template");
        if new.clicked() {
            action = Some(HubAction::ShowPage(HubPage::NewProject));
        }
        if picking {
            ui.add_space(8.0);
            ui.weak("Waiting for the folder picker…");
        }
        if let Some(file) = &hub.store_file {
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.add_space(8.0);
                ui.weak("The list is yours, on this computer").on_hover_text(file.display().to_string());
            });
        }
    });
    egui::CentralPanel::default_margins().show_inside(root, |ui| {
        if let Some(e) = &hub.error {
            ui.colored_label(ERROR_RED, e);
            ui.add_space(4.0);
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading("Projects");
            ui.add_space(4.0);
            if hub.recent.is_empty() {
                ui.weak("No projects opened yet: open one below, use Open Other…, or make a New Project….");
            }
            for row in &hub.recent {
                let selected = hub.selected.as_deref().is_some_and(|s| same_project(s, &row.path));
                if let Some(a) = project_row(ui, row, selected) {
                    action = Some(a);
                }
            }
            ui.add_space(16.0);
            ui.heading("Bundled with the editor");
            ui.add_space(4.0);
            if hub.bundled.is_empty() {
                ui.weak("None found next to the editor.");
            }
            for row in &hub.bundled {
                let selected = hub.selected.as_deref().is_some_and(|s| same_project(s, &row.path));
                if let Some(a) = project_row(ui, row, selected) {
                    action = Some(a);
                }
            }
        });
    });
    action
}

/// One project in a list: a click selects it, a double-click opens it. A
/// missing one is dimmed and offers "Remove from list".
fn project_row(ui: &mut egui::Ui, row: &ProjectRow, selected: bool) -> Option<HubAction> {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), egui::Sense::click());
    let visuals = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    let fill = if selected {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.faint_bg_color
    } else {
        egui::Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 4.0, fill);
    let (name_color, detail_color) = if row.missing {
        (visuals.weak_text_color(), visuals.weak_text_color())
    } else if selected {
        // On the selection colour the dimmed text would not be readable.
        (visuals.strong_text_color(), visuals.text_color())
    } else {
        (visuals.strong_text_color(), visuals.weak_text_color())
    };
    let left = rect.left() + 10.0;
    let name =
        painter.text(egui::pos2(left, rect.top() + 6.0), egui::Align2::LEFT_TOP, &row.name, egui::FontId::proportional(15.0), name_color);
    let mut x = name.right() + 8.0;
    if row.has_code {
        x = tag(&painter, egui::pos2(x, name.center().y), "Rust", RUST_TAG).right() + 6.0;
    }
    if row.missing {
        tag(&painter, egui::pos2(x, name.center().y), "missing", MISSING_TAG);
    }
    painter.text(
        egui::pos2(left, rect.top() + 27.0),
        egui::Align2::LEFT_TOP,
        row.path.display().to_string(),
        egui::FontId::proportional(12.0),
        detail_color,
    );
    let mut action = None;
    if row.missing {
        let button = egui::Rect::from_min_size(egui::pos2(rect.right() - 140.0, rect.center().y - 11.0), egui::vec2(130.0, 22.0));
        let remove = ui.put(button, egui::Button::new("Remove from list"));
        if remove.on_hover_text("This project's folder or its project.ron is gone").clicked() {
            action = Some(HubAction::Remove(row.path.clone()));
        }
    } else if let Some(opened) = &row.opened {
        painter.text(
            egui::pos2(rect.right() - 10.0, rect.top() + 8.0),
            egui::Align2::RIGHT_TOP,
            format!("opened {opened}"),
            egui::FontId::proportional(12.0),
            detail_color,
        );
    }
    let response = response.on_hover_text(row.path.display().to_string());
    if action.is_some() {
        return action;
    }
    if response.double_clicked() && !row.missing {
        Some(HubAction::Open(row.path.clone()))
    } else if response.clicked() {
        Some(HubAction::Select(row.path.clone()))
    } else {
        None
    }
}

/// A small coloured label (Rust, missing) painted with its left edge's
/// middle at `left_center`; returns its rectangle.
fn tag(painter: &egui::Painter, left_center: egui::Pos2, text: &str, fill: egui::Color32) -> egui::Rect {
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(11.0), egui::Color32::WHITE);
    let size = galley.size() + egui::vec2(10.0, 2.0);
    let rect = egui::Rect::from_min_size(egui::pos2(left_center.x, left_center.y - size.y / 2.0), size);
    painter.rect_filled(rect, 3.0, fill);
    painter.galley(rect.min + egui::vec2(5.0, 1.0), galley, egui::Color32::WHITE);
    rect
}

/// The New Project page: name, location, template, Create.
fn new_project_page(root: &mut egui::Ui, hub: &mut ProjectHub) -> Option<HubAction> {
    let mut action = None;
    let picking = hub.dialog.is_some();
    egui::CentralPanel::default_margins().show_inside(root, |ui| {
        ui.add_space(4.0);
        ui.heading("New Project");
        ui.add_space(8.0);
        let form = &mut hub.form;
        egui::Grid::new("project_hub_new_project").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut form.name).desired_width(380.0).hint_text("My Game"));
            ui.end_row();

            ui.label("Location").on_hover_text("The folder the project's own folder is made in");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut form.location).desired_width(380.0));
                if ui.add_enabled(!picking, egui::Button::new("Browse…")).clicked() {
                    action = Some(HubAction::PickFolder(FolderPurpose::Location));
                }
            });
            ui.end_row();

            ui.label("Folder").on_hover_text("Where the project will be: the location and a folder named after the project");
            let shown = form.project_dir().display().to_string();
            let mut shown = shown.as_str();
            ui.add(egui::TextEdit::singleline(&mut shown).desired_width(470.0));
            ui.end_row();
        });

        ui.add_space(10.0);
        ui.strong("Template");
        ui.add_space(2.0);
        let list_height = (ui.available_height() - 80.0).max(80.0);
        egui::ScrollArea::vertical().max_height(list_height).auto_shrink([false, true]).show(ui, |ui| {
            for template in &hub.templates {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut form.template, template.id.clone(), egui::RichText::new(&template.name).strong());
                    if template.has_code {
                        ui.label(egui::RichText::new(" Rust ").small().color(egui::Color32::WHITE).background_color(RUST_TAG))
                            .on_hover_text("Has Rust scripts: the first open compiles them (Rust has to be installed, https://rustup.rs)");
                    }
                });
                ui.indent(("project_hub_template", &template.id), |ui| {
                    ui.weak(&template.description);
                });
                ui.add_space(4.0);
            }
        });

        ui.separator();
        let blocker = form.blocker();
        if let Some(e) = &form.error {
            ui.colored_label(ERROR_RED, e);
        } else if let Some(reason) = &blocker {
            ui.colored_label(WARN_YELLOW, reason);
        }
        ui.horizontal(|ui| {
            let create = ui.add_enabled(blocker.is_none() && !picking, egui::Button::new("Create").min_size(egui::vec2(100.0, 28.0)));
            if create.clicked() {
                action = Some(HubAction::Create);
            }
            if ui.add_enabled(!picking, egui::Button::new("Back").min_size(egui::vec2(100.0, 28.0))).clicked() {
                action = Some(HubAction::ShowPage(HubPage::Projects));
            }
        });
    });
    action
}

// ---------------------------------------------------------------------------
// --hub-screenshot
// ---------------------------------------------------------------------------

/// `--hub-screenshot`: where the picture stands.
#[derive(Resource, Clone, Debug)]
enum HubScreenshot {
    /// Drawing frames until it is time.
    Waiting { path: PathBuf, frames_left: u32 },
    /// Asked for; [`save_screenshot`] saves it and quits.
    Taken,
}

/// The screenshot's entity: where to save it.
#[derive(Component)]
struct HubShot(PathBuf);

/// Last: count the frames down, then ask for a picture of the window.
fn take_screenshot(mut shot: ResMut<HubScreenshot>, mut commands: Commands) {
    let next = match &*shot {
        HubScreenshot::Waiting { path, frames_left: 0 } => {
            commands.spawn((Screenshot::primary_window(), HubShot(path.clone()))).observe(save_screenshot);
            HubScreenshot::Taken
        }
        HubScreenshot::Waiting { path, frames_left } => {
            HubScreenshot::Waiting { path: path.clone(), frames_left: frames_left - 1 }
        }
        HubScreenshot::Taken => return,
    };
    *shot = next;
}

/// The window's picture is ready: save it as PNG and quit (an error exit
/// when it could not be saved).
fn save_screenshot(ev: On<ScreenshotCaptured>, shots: Query<&HubShot>, mut commands: Commands) {
    let Ok(shot) = shots.get(ev.entity) else { return };
    let saved = ev
        .image
        .clone()
        .try_into_dynamic()
        .map_err(|e| format!("{e:?}"))
        .and_then(|image| {
            if let Some(dir) = shot.0.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            // Without alpha, as editor.screenshot saves them.
            image.to_rgb8().save(&shot.0).map_err(|e| e.to_string())
        });
    let exit = match saved {
        Ok(()) => {
            info!("Project Hub screenshot saved to {}", shot.0.display());
            AppExit::Success
        }
        Err(e) => {
            error!("Could not save the Project Hub screenshot {}: {e}", shot.0.display());
            AppExit::error()
        }
    };
    commands.write_message(exit);
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = SECONDS_PER_DAY;
    /// 2026-11-10 00:00 UTC.
    const NOV_10: u64 = 1_794_268_800;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bevy_editor_hub_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn adding_moves_to_the_top_without_duplicates() {
        let mut store = ProjectStore::default();
        store.add(Path::new("C:/games/a"), "A", 10);
        store.add(Path::new("C:/games/b"), "B", 20);
        store.add(Path::new("C:/games/./a/"), "A renamed", 30);
        let names: Vec<&str> = store.recent.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["A renamed", "B"]);
        assert_eq!(store.recent[0].last_opened, 30);
        assert_eq!(store.recent[0].path, project::absolute(Path::new("C:/games/a")));
        for i in 0..30 {
            store.add(&PathBuf::from(format!("C:/games/p{i}")), "P", 100 + i);
        }
        assert_eq!(store.recent.len(), MAX_RECENT);
        assert_eq!(store.recent[0].path, project::absolute(Path::new("C:/games/p29")));
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_compare_without_case() {
        let mut store = ProjectStore::default();
        store.add(Path::new("C:/Games/MyGame"), "My Game", 1);
        store.add(Path::new(r"c:\games\mygame"), "My Game", 2);
        assert_eq!(store.recent.len(), 1);
        assert!(same_project(Path::new("C:/Games/MyGame"), Path::new(r"C:\GAMES\MYGAME\")));
    }

    #[test]
    fn removing_an_entry() {
        let mut store = ProjectStore::default();
        store.add(Path::new("C:/games/a"), "A", 1);
        store.add(Path::new("C:/games/b"), "B", 2);
        store.remove(Path::new("C:/games/a"));
        assert_eq!(store.recent.len(), 1);
        assert_eq!(store.recent[0].name, "B");
        store.remove(Path::new("C:/games/none"));
        assert_eq!(store.recent.len(), 1);
    }

    #[test]
    fn how_long_ago() {
        assert_eq!(ago_text(NOV_10 + 60, NOV_10 + 3600), "today");
        assert_eq!(ago_text(NOV_10 - 60, NOV_10 + 60), "yesterday");
        assert_eq!(ago_text(NOV_10 - 5 * DAY, NOV_10 + 10), "5 days ago");
        assert_eq!(ago_text(NOV_10 - 30 * DAY, NOV_10), "30 days ago");
        assert_eq!(ago_text(NOV_10 - 40 * DAY, NOV_10), "2026-10-01");
        // A time after now (another computer's clock) is today.
        assert_eq!(ago_text(NOV_10 + 5 * DAY, NOV_10), "today");
    }

    #[test]
    fn dates() {
        assert_eq!(date_text(0), "1970-01-01");
        assert_eq!(date_text(NOV_10 + 86_399), "2026-11-10");
        assert_eq!(date_text(951_782_400), "2000-02-29");
        assert_eq!(date_text(1_709_251_200), "2024-03-01");
    }

    #[test]
    fn folder_names() {
        assert_eq!(folder_name_for("My Game"), "My Game");
        assert_eq!(folder_name_for("  Space: The Game!  "), "Space The Game");
        assert_eq!(folder_name_for("a/b\\c*?"), "abc");
        assert_eq!(folder_name_for("my-game_2"), "my-game_2");
        // Letters of any language stay ("Cafe" with an e acute).
        assert_eq!(folder_name_for("Caf\u{e9}"), "Caf\u{e9}");
        assert_eq!(folder_name_for("?!/"), DEFAULT_PROJECT_NAME);
        assert_eq!(folder_name_for(""), DEFAULT_PROJECT_NAME);
    }

    #[test]
    fn store_round_trip_and_bad_files() {
        let dir = temp_dir("store");
        let file = dir.join("BevyEditor").join("projects.ron");
        let mut store = ProjectStore { last_location: Some(PathBuf::from("C:/Projects")), ..Default::default() };
        store.add(Path::new("C:/Projects/Game"), "Game", 1_000);
        store.save_to(&file).unwrap();
        assert_eq!(ProjectStore::load_from(&file), store);
        assert_eq!(ProjectStore::load_from(&dir.join("none.ron")), ProjectStore::default());
        std::fs::write(&file, "not ron at all {").unwrap();
        assert_eq!(ProjectStore::load_from(&file), ProjectStore::default());
        std::fs::write(&file, "(last_location: Some(\"D:/x\"))").unwrap();
        assert_eq!(ProjectStore::load_from(&file).last_location, Some(PathBuf::from("D:/x")));
    }

    #[test]
    fn when_the_hub_shows() {
        assert!(should_show_hub(&[], false));
        assert!(!should_show_hub(&args(&["--project", "p"]), false));
        assert!(should_show_hub(&args(&["--project", "p", "--hub"]), false));
        // Automated runs keep opening the bundled sample unless they ask.
        assert!(!should_show_hub(&args(&["--hidden"]), true));
        assert!(should_show_hub(&args(&["--hidden", "--hub-screenshot", "a.png"]), true));
        assert!(should_show_hub(&args(&["--background", "--hub-new"]), true));
        // The MCP server's launch without a project.
        assert!(!should_show_hub(&args(&["--no-hub"]), false));
    }

    #[test]
    fn arguments_for_the_project_editor() {
        let hub = args(&["--hub", "--port", "15799", "--hub-new", "--hub-screenshot", "x.png", "--project", "old", "--hidden"]);
        let out = project_editor_args(&hub, Path::new("C:/games/new"));
        let want: Vec<OsString> =
            ["--port", "15799", "--hidden", "--project", "C:/games/new"].iter().map(OsString::from).collect();
        assert_eq!(out, want);
        // --new-project: what described the new project is not for the editor that opens it.
        let made = args(&["--hidden", "--new-project", "C:/games/new", "--template", "third_person", "--name", "My Game", "--port", "15799"]);
        assert_eq!(project_editor_args(&made, Path::new("C:/games/new")), want);
    }

    #[test]
    fn arguments_for_the_hub() {
        let editor = args(&["--project", "p", "--source", "s", "--port", "15703", "--no-game-code", "--background"]);
        let to_os = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(hub_args(&editor, HubPage::Projects), to_os(&["--port", "15703", "--background", "--hub"]));
        assert_eq!(hub_args(&editor, HubPage::NewProject), to_os(&["--port", "15703", "--background", "--hub", "--hub-new"]));
        assert_eq!(hub_args(&args(&["--hub"]), HubPage::Projects), to_os(&["--hub"]));
    }

    #[test]
    fn hub_options() {
        let o = HubOptions::from_args(&args(&["--hub-new", "--hub-screenshot", "shots/hub.png"]), true, None);
        assert_eq!(o.start_page, HubPage::NewProject);
        assert_eq!(o.screenshot, Some(project::absolute(Path::new("shots/hub.png"))));
        let o = HubOptions::from_args(&args(&["--hub"]), false, None);
        assert_eq!((o.start_page, o.screenshot), (HubPage::Projects, None));
    }

    #[test]
    fn bundled_projects_next_to_the_program() {
        let exe_dir = temp_dir("bundled");
        for name in ["sample_project", "rust_sample", "not_a_project"] {
            std::fs::create_dir_all(exe_dir.join(name)).unwrap();
        }
        std::fs::write(exe_dir.join("sample_project").join(PROJECT_FILE), "()").unwrap();
        std::fs::write(exe_dir.join("rust_sample").join(PROJECT_FILE), "()").unwrap();
        let fallback = temp_dir("bundled_fallback");
        std::fs::write(fallback.join(PROJECT_FILE), "()").unwrap();
        assert_eq!(
            bundled_projects(Some(&exe_dir), Some(&fallback)),
            vec![exe_dir.join("rust_sample"), exe_dir.join("sample_project")]
        );
        // A developer build: nothing next to the program, the repository's sample.
        let empty = temp_dir("bundled_empty");
        assert_eq!(bundled_projects(Some(&empty), Some(&fallback)), vec![project::absolute(&fallback)]);
        assert_eq!(bundled_projects(Some(&empty), Some(&empty)), Vec::<PathBuf>::new());
    }

    #[test]
    fn create_needs_a_name_and_a_free_folder() {
        let location = temp_dir("create");
        let mut form = NewProjectForm {
            name: "  ".into(),
            location: location.display().to_string(),
            template: "empty".into(),
            error: None,
        };
        assert!(form.blocker().is_some_and(|r| r.contains("name")));
        form.name = "Fresh Game".into();
        assert_eq!(form.project_dir(), location.join("Fresh Game"));
        assert_eq!(form.blocker(), None);
        // An empty folder is fine, one with files in it is not.
        std::fs::create_dir_all(location.join("Fresh Game")).unwrap();
        assert_eq!(form.blocker(), None);
        std::fs::write(location.join("Fresh Game").join("notes.txt"), "x").unwrap();
        assert!(form.blocker().is_some_and(|r| r.contains("not empty")));
    }
}
