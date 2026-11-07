//! Contributors in the Bevy Engine Editor: the editor with this game's code built in.
//! `cargo run --bin contributors-editor` opens the `games/contributors` project.

use editor_runtime::GameAppExt;

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::run(Some(project), |app| {
        app.add_game_plugins(contributors::ContributorsPlugin)
            // Recompile Game Code rebuilds this binary; Build Game packages `contributors`.
            .insert_resource(editor_runtime::game_crate!("contributors"));
    });
}
