//! Capture Kit in the Bevy Engine Editor: the editor with this game's code built in.
//! `cargo run --bin capture-kit-editor` opens the `games/capture_kit` project.

use editor_runtime::GameAppExt;

fn main() {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    editor_app::run(Some(project), |app| {
        app.add_game_plugins(ck_game::CaptureKitPlugin::new())
            // Recompile Game Code rebuilds this binary; Build Game packages `capture-kit`.
            .insert_resource(editor_runtime::game_crate!("capture-kit"));
    });
}
