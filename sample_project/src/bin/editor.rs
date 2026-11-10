//! The editor with this project's code built in. The Bevy Editor starts it by
//! itself; by hand: `cargo run --release --bin editor`.

fn main() {
    engine::run_editor!(sample_project::plugin);
}
