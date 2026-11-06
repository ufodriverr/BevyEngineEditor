//! `bevy-player`: runs a project without the editor (see the `player` library).

fn main() {
    player::run(None, |_| {});
}
