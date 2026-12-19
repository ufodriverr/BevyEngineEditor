//! Loading Screen without the editor (the packaged game). Next to a `project.ron` it
//! plays that project; otherwise the `games/loading_screen` folder.

fn main() {
    let packaged = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("project.ron").exists())).unwrap_or(false);
    let project = (!packaged).then(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    player::run(project, loading_screen::add_game);
}
