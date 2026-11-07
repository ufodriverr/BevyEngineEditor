//! Loading Screen in the Bevy Engine Editor: the editor with this game's code built in.
//! `cargo run --bin loading-screen-editor` opens the `games/loading_screen` project.

use editor_runtime::GameAppExt;

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::run(Some(project), |app| {
        app.add_game_plugins(loading_screen::LoadingScreenPlugin)
            // Recompile Game Code rebuilds this binary; Build Game packages `loading-screen`.
            .insert_resource(editor_runtime::game_crate!("loading-screen"));
    });
}
