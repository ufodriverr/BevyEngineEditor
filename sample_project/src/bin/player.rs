//! The game on its own. Build Game packages it; by hand:
//! `cargo run --release --bin player`.

fn main() {
    engine::run_player!(sample_project::plugin);
}
