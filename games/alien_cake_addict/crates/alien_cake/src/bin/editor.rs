//! Alien Cake Addict in the Bevy Engine Editor: the editor with this game's code built in.
//! `cargo run --bin alien-cake-addict-editor` opens the `games/alien_cake_addict` project.

use editor_runtime::GameAppExt;

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::run(Some(project), |app| {
        app.add_game_plugins(alien_cake::AlienCakeAddictPlugin)
            // Recompile Game Code rebuilds this binary; Build Game packages `alien-cake-addict`.
            .insert_resource(editor_runtime::game_crate!("alien-cake-addict"));
    });
}
