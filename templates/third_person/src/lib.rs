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
