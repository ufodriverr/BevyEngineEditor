//! Desk Toy in the Bevy Engine Editor: the editor with this game's code built in.
//! `cargo run --bin desk-toy-editor` opens the `games/desk_toy` project.

use editor_runtime::GameAppExt;

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::run(Some(project), |app| {
        app.add_game_plugins(desk_toy::DeskToyPlugin)
            // Recompile Game Code rebuilds this binary; Build Game packages `desk-toy`.
            .insert_resource(editor_runtime::game_crate!("desk-toy"));
    });
}
