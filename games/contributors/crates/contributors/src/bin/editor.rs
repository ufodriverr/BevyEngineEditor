//! Contributors in the Bevy Engine Editor: the editor for this game's project.
//! `cargo run --bin contributors-editor` opens the `games/contributors` project. The game's code is
//! loaded from its library and loaded again when it changes; in a build without
//! hot reload (`--no-default-features`) it is linked in and Recompile restarts.

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::game_editor!(project, contributors::add_game, "contributors-player");
}
