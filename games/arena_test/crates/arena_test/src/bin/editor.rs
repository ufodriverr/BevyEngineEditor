//! Arena Test in the Bevy Engine Editor: the editor with this game's code built in.
//! `cargo run --bin arena-test-editor` opens the `games/arena_test` project.

use editor_runtime::GameAppExt;

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::run(Some(project), |app| {
        app.add_game_plugins(arena_test::ArenaTestPlugin)
            // Recompile Game Code rebuilds this binary; Build Game packages `arena-test`.
            .insert_resource(editor_runtime::game_crate!("arena-test"));
    });
}
