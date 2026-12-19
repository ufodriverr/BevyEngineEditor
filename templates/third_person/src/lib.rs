//! Template Game: the game's code.
//!
//! Every file in this folder is a script: a module with components
//! (`#[derive(Component, Reflect)]`) and systems (`#[system(Update)]`). The
//! editor compiles this crate when you press Recompile (Ctrl+R); Create >
//! Rust Script adds the file and its `mod` line below.

use engine::prelude::*;

mod coin;
mod game;
mod player;

/// Runs once when the editor or the built game starts, before the scripts'
/// `#[system]` functions are added. Resources, states, system sets and plugins
/// of other crates go here.
pub fn plugin(_app: &mut App) {}

// The editor loads this crate as a library and loads it again when the code
// changes (Recompile): this names what the game starts with.
engine::export_game!(plugin);
