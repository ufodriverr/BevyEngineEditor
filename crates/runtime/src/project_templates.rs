//! Starting points for a new project (the project hub's New Project form).
//!
//! "Empty" is built in: a `project.ron` with the default settings (input
//! actions, layers, tags) and the asset folders; the editor gives it the
//! default scene. Every other template is a folder with a complete project
//! under `templates/` (next to the editor's executable in a packaged build,
//! else in the engine's source tree): the folder you would get by making
//! that project by hand, plus a [`TEMPLATE_FILE`] with its name and
//! description. It can be opened and edited in the editor like any project.
//!
//! Making a project from a template copies its files (not build output or
//! the editor's per-project state) and gives them the new project's names:
//! scenes store a script's component as `package::file::Component`, so the
//! template's package name ([`TEMPLATE_PACKAGE`]) is replaced by the new
//! one in the code, the manifest and the scenes; its project name
//! ([`TEMPLATE_PROJECT_NAME`]) is replaced in the code's comments, and
//! `project.ron` gets the new name through its own writer.

use std::path::{Path, PathBuf};

use crate::project::{self, PROJECT_FILE};
use crate::project_code;

/// The id of the built-in empty project.
pub const EMPTY: &str = "empty";
/// A template folder's own file: `{ "name": "...", "description": "..." }`.
pub const TEMPLATE_FILE: &str = "template.json";
/// The cargo package name every template uses for its code. A word that
/// appears nowhere else in a project, so replacing it is safe.
pub const TEMPLATE_PACKAGE: &str = "template_game";
/// The project name every template has in its `project.ron` (its package
/// name is [`TEMPLATE_PACKAGE`], made from this by `package_name_for`).
pub const TEMPLATE_PROJECT_NAME: &str = "Template Game";

/// Folders of a template that are not copied: build output, the editor's
/// state for that folder, this computer's cargo settings, version control.
const SKIPPED_FOLDERS: [&str; 5] = ["target", "build", ".editor", ".cargo", ".git"];
/// Files of a template that are not copied: its description, and the lock
/// file (the editor takes the engine's for the new project).
const SKIPPED_FILES: [&str; 2] = [TEMPLATE_FILE, "Cargo.lock"];
/// Text files in which the template's package and project names are replaced.
const RENAMED_SUFFIXES: [&str; 3] = [".rs", ".ron", ".toml"];

/// One starting point, as the New Project form shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectTemplate {
    /// [`EMPTY`], or the template folder's name (`third_person`).
    pub id: String,
    pub name: String,
    /// One or two sentences.
    pub description: String,
    /// It has Rust scripts: the first open compiles them (Rust must be installed).
    pub has_code: bool,
}

#[derive(serde::Deserialize)]
struct TemplateInfo {
    name: String,
    description: String,
}

/// The folder with the template projects: `templates/` next to the running
/// program (a packaged editor ships them), else the one in the source tree
/// this program was compiled from.
pub fn templates_dir() -> Option<PathBuf> {
    let next_to_exe = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("templates")));
    let compiled_from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    next_to_exe.into_iter().chain([compiled_from]).map(|dir| project::absolute(&dir)).find(|dir| dir.is_dir())
}

/// The templates a new project can start from: the empty one first, then
/// the template folders by name.
pub fn list() -> Vec<ProjectTemplate> {
    list_in(templates_dir().as_deref())
}

/// [`list`] for a given templates folder.
pub fn list_in(templates: Option<&Path>) -> Vec<ProjectTemplate> {
    let mut out = vec![ProjectTemplate {
        id: EMPTY.into(),
        name: "Empty".into(),
        description: "A sky, a sun, a camera and a ground. The default input actions (Move, Look, Jump, Sprint and \
                      more) are set up in Project Settings."
            .into(),
        has_code: false,
    }];
    let Some(templates) = templates else { return out };
    let Ok(entries) = std::fs::read_dir(templates) else { return out };
    let mut folders: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.join(PROJECT_FILE).is_file()).collect();
    folders.sort();
    for folder in folders {
        let id = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        // A template without a readable description still works: it is shown by its folder name.
        let info = std::fs::read_to_string(folder.join(TEMPLATE_FILE)).ok().and_then(|t| serde_json::from_str::<TemplateInfo>(&t).ok());
        let (name, description) = match info {
            Some(info) => (info.name, info.description),
            None => (id.clone(), String::new()),
        };
        out.push(ProjectTemplate { id, name, description, has_code: project_code::has_code(&folder) });
    }
    out
}

/// Make the project `name` in `project_dir` from the template `template_id`.
/// `project_dir` must not exist yet, or be an empty folder.
pub fn create(template_id: &str, project_dir: &Path, name: &str) -> Result<(), String> {
    create_in(templates_dir().as_deref(), template_id, project_dir, name)
}

/// [`create`] for a given templates folder.
pub fn create_in(templates: Option<&Path>, template_id: &str, project_dir: &Path, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("the project needs a name".into());
    }
    if project_dir.is_file() {
        return Err(format!("{} is a file", project_dir.display()));
    }
    let taken = std::fs::read_dir(project_dir).is_ok_and(|mut entries| entries.next().is_some());
    if taken {
        return Err(format!("{} is not empty: pick another name or folder", project_dir.display()));
    }
    if template_id == EMPTY {
        return project::create_project(project_dir, name).map(|_| ());
    }
    let source = templates
        .map(|t| t.join(template_id))
        .filter(|folder| folder.join(PROJECT_FILE).is_file())
        .ok_or_else(|| format!("there is no project template '{template_id}'"))?;
    let package = project_code::package_name_for(name);
    copy_renamed(&source, project_dir, &package, name)?;
    // The name goes through the project file's own writer (quotes in a name are its business).
    let mut config = project::load_project(project_dir);
    config.name = name.to_string();
    project::save_project(project_dir, &config)
}

/// Copy the template folder `from` to `to`, with the new project's package
/// and project names in the text files that carry the template's.
fn copy_renamed(from: &Path, to: &Path, package: &str, name: &str) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let entries = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().to_string();
        let (source, target) = (entry.path(), to.join(&file_name));
        let is_dir = entry.file_type().map_err(|e| format!("{}: {e}", source.display()))?.is_dir();
        if is_dir {
            if !SKIPPED_FOLDERS.contains(&file_name.as_str()) {
                copy_renamed(&source, &target, package, name)?;
            }
            continue;
        }
        if SKIPPED_FILES.contains(&file_name.as_str()) {
            continue;
        }
        let renamed = RENAMED_SUFFIXES.iter().any(|suffix| file_name.ends_with(suffix));
        let written = match renamed.then(|| std::fs::read_to_string(&source)) {
            Some(Ok(text)) => {
                let text = text.replace(TEMPLATE_PACKAGE, package);
                // The project's name is free text (quotes…): it only goes into the code's
                // comments here; `project.ron` gets it through its own writer.
                let text = if file_name.ends_with(".rs") { text.replace(TEMPLATE_PROJECT_NAME, name) } else { text };
                std::fs::write(&target, text)
            }
            // (Any other file, and one of these kinds that isn't text, is copied as it is.)
            _ => std::fs::copy(&source, &target).map(|_| ()),
        };
        written.map_err(|e| format!("{}: {e}", target.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join("bevy_editor_templates").join(format!("{name}_{stamp}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A templates folder with one template that has code, a scene, and things that must not be copied.
    fn templates(base: &Path) -> PathBuf {
        let root = base.join("templates");
        let walker = root.join("walker");
        project::create_project(&walker, TEMPLATE_PROJECT_NAME).unwrap();
        write(&walker.join(TEMPLATE_FILE), r#"{ "name": "Walker", "description": "Walk around." }"#);
        write(&walker.join("Cargo.toml"), "[package]\nname = \"template_game\"\n\n[profile.release.package.template_game]\nopt-level = 1\n");
        write(&walker.join("Cargo.lock"), "# the template's own lock\n");
        write(&walker.join("src/lib.rs"), "//! Template Game: the game's code.\nmod player;\n");
        write(&walker.join("src/bin/editor.rs"), "fn main() { engine::run_editor!(template_game::plugin); }\n");
        write(&walker.join("assets/scenes/main.scn.ron"), "\"template_game::player::Player\": (speed: 5.0),\n\"editor_physics::third_person::ThirdPersonCamera\": (),\n");
        write(&walker.join("assets/audio/coin.ogg"), "not text \u{0}");
        write(&walker.join("target/release/editor.exe"), "built");
        write(&walker.join(".editor/session.ron"), "()");
        write(&walker.join(".cargo/config.toml"), "[build]\n");
        // Not a project: no project.ron.
        write(&root.join("notes/readme.txt"), "x");
        root
    }

    #[test]
    fn the_empty_template_is_always_first() {
        let base = scratch("list");
        assert_eq!(list_in(None).iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec![EMPTY]);
        let root = templates(&base);
        let all = list_in(Some(&root));
        assert_eq!(all.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec![EMPTY, "walker"]);
        assert_eq!((all[1].name.as_str(), all[1].description.as_str(), all[1].has_code), ("Walker", "Walk around.", true));
        assert!(!all[0].has_code);
    }

    #[test]
    fn a_project_from_a_template_has_its_own_names() {
        let base = scratch("create");
        let root = templates(&base);
        let dir = base.join("My Coin Game");
        create_in(Some(&root), "walker", &dir, "My \"Coin\" Game").unwrap();

        assert_eq!(project::load_project(&dir).name, "My \"Coin\" Game");
        let read = |rel: &str| std::fs::read_to_string(dir.join(rel)).unwrap();
        assert!(read("Cargo.toml").contains("name = \"my_coin_game\"") && read("Cargo.toml").contains("[profile.release.package.my_coin_game]"));
        assert_eq!(read("src/lib.rs"), "//! My \"Coin\" Game: the game's code.\nmod player;\n");
        assert!(read("src/bin/editor.rs").contains("my_coin_game::plugin"));
        let scene = read("assets/scenes/main.scn.ron");
        assert!(scene.contains("\"my_coin_game::player::Player\""), "{scene}");
        assert!(scene.contains("\"editor_physics::third_person::ThirdPersonCamera\""), "the engine's own paths stay: {scene}");
        assert_eq!(read("assets/audio/coin.ogg"), "not text \u{0}", "other files are copied as they are");
        for left_out in ["target", ".editor", ".cargo", "Cargo.lock", TEMPLATE_FILE] {
            assert!(!dir.join(left_out).exists(), "{left_out} is not part of a new project");
        }
        assert_eq!(project_code::package_name(&dir).as_deref(), Some("my_coin_game"));
    }

    #[test]
    fn create_refuses_what_it_cannot_do() {
        let base = scratch("refuse");
        let root = templates(&base);
        // A folder with something in it.
        let taken = base.join("taken");
        write(&taken.join("notes.txt"), "mine");
        assert!(create_in(Some(&root), EMPTY, &taken, "Game").unwrap_err().contains("not empty"));
        assert_eq!(std::fs::read_to_string(taken.join("notes.txt")).unwrap(), "mine");
        // No such template; no name.
        assert!(create_in(Some(&root), "flying", &base.join("a"), "Game").unwrap_err().contains("no project template"));
        assert!(create_in(Some(&root), EMPTY, &base.join("b"), "  ").is_err());
        // An empty folder that exists is fine, and the empty template needs no templates folder.
        let empty = base.join("empty folder");
        std::fs::create_dir_all(&empty).unwrap();
        create_in(None, EMPTY, &empty, "Plain").unwrap();
        assert_eq!(project::load_project(&empty).name, "Plain");
        assert!(!project_code::has_code(&empty));
    }
}
