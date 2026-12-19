//! Sample Project: the game's code.
//!
//! Every file in this folder is a script: a module with components
//! (`#[derive(Component, Reflect)]`) and systems (`#[system(Update)]`). The
//! editor compiles this crate when you press Recompile (Ctrl+R); Create >
//! Rust Script adds the file and its `mod` line below.

use engine::prelude::*;

mod character_animator;
mod click_push;
mod door_demo;
mod gameplay_demo;
mod launcher;
mod material_pulse;
mod player;
mod root_motion_walker;
mod spinner;
mod time_of_day;
mod trigger_zone;
mod ui_demo;

/// Runs once when the editor or the built game starts, before the scripts'
/// `#[system]` functions are added. Resources, states, system sets and plugins
/// of other crates go here. The sample needs none: every script registers
/// itself by attribute, and their ordering (`after` / `before`) fits there too.
pub fn plugin(_app: &mut App) {}

// The editor loads this crate as a library and loads it again when the code
// changes (Recompile): this names what the game starts with.
engine::export_game!(plugin);
