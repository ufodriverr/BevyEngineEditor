//! Capture Kit in the Bevy Engine Editor: the editor for this game's project.
//! `cargo run --bin capture-kit-editor` opens the `games/capture_kit` project. The game's code is
//! loaded from its library and loaded again when it changes; in a build without
//! hot reload (`--no-default-features`) it is linked in and Recompile restarts.

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::game_editor!(project, ck_game::add_game, "capture-kit-player");
}
