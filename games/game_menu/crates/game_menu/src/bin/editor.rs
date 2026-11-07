//! Game Menu in the Bevy Engine Editor: the editor with this game's code built in.
//! `cargo run --bin game-menu-editor` opens the `games/game_menu` project.

use editor_runtime::GameAppExt;

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::run(Some(project), |app| {
        app.add_game_plugins(game_menu::GameMenuPlugin)
            // Recompile Game Code rebuilds this binary; Build Game packages `game-menu`.
            .insert_resource(editor_runtime::game_crate!("game-menu"));
    });
}
