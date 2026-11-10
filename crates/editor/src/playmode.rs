//! Play / Pause / Stop.
//!
//! Standalone: Play snapshots the scene, runs the game systems and switches the
//! viewport to the game camera; Stop restores the snapshot (like Unity, changes
//! made while playing are discarded). A ported game's own Rust state (its
//! objects' components, its resources) is copied and put back by
//! [`crate::game_state`].
//!
//! Attached: the game is always "playing"; Pause freezes virtual time and Step
//! advances one frame.

use std::collections::HashSet;

use bevy::ecs::component::ComponentId;
use bevy::ecs::entity::EntityHashMap;
use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::scene::collect_scene_entities;

use crate::state::{EditorState, Selection, ViewMode, set_status};

#[derive(Resource, Default)]
pub struct PlaySession {
    snapshot: Option<editor_runtime::snapshot::Snapshot>,
    components: EntityHashMap<HashSet<ComponentId>>,
    /// A ported game's own objects and resources as they were at Play.
    game: Option<crate::game_state::GameBackup>,
    /// Attached mode: unpause for this many frames, then pause again.
    pub step_frames: u32,
}

pub fn sim_state(world: &World) -> SimulationState {
    *world.resource::<State<SimulationState>>().get()
}

fn attached_paused(world: &World) -> bool {
    world.resource::<Time<Virtual>>().is_paused()
}

pub fn play(world: &mut World) -> Result<(), String> {
    if !world.resource::<EditorState>().mode.is_standalone() {
        world.resource_mut::<Time<Virtual>>().unpause();
        set_status(world, "Resumed");
        return Ok(());
    }
    match sim_state(world) {
        SimulationState::Playing => return Ok(()),
        SimulationState::Paused => {
            world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
            give_game_focus(world);
            set_status(world, "Resumed");
            return Ok(());
        }
        SimulationState::Editing => {}
    }
    // Like Unity: no Play while the project's code doesn't compile.
    crate::game_build::can_play(world)?;
    // Play runs the scene: Prefab Mode closes first (saving with Auto Save;
    // with unsaved prefab changes and Auto Save off, Play waits).
    crate::prefab_mode::leave_before(world, "Play")?;
    // The Animation window's preview ends: the scene plays as it is.
    crate::anim_preview::stop(world);
    crate::history::commit(world, "edit");
    if world.get_resource::<crate::log_capture::ConsolePrefs>().is_some_and(|p| p.clear_on_play) {
        crate::log_capture::clear();
    }
    let snapshot = crate::history::snapshot(world)?;
    let mut components = EntityHashMap::default();
    for e in collect_scene_entities(world) {
        if let Ok(ec) = world.get_entity(e) {
            components.insert(e, ec.archetype().components().iter().copied().collect());
        }
    }
    {
        // `reload_scene()` / `load_scene` of the open scene restart it as it is
        // on screen (unsaved edits included), not as saved on disk.
        let path = world.resource::<EditorState>().scene_asset_path().unwrap_or_default();
        let mut switch = world.resource_mut::<editor_runtime::scene_switch::SceneSwitch>();
        switch.reset();
        switch.inline.insert(path.clone(), snapshot.clone());
        switch.current = path;
    }
    let game = crate::game_state::save(world);
    {
        let mut session = world.resource_mut::<PlaySession>();
        session.snapshot = Some(snapshot);
        session.components = components;
        session.game = game;
    }
    world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
    world.resource_mut::<EditorState>().view = ViewMode::Game;
    // The run reports its script errors again.
    crate::code_errors::forget_script_errors(world);
    crate::ui::request(world, crate::ui::UiRequest::PlayStarted);
    give_game_focus(world);
    set_status(world, "Playing");
    Ok(())
}

pub fn pause(world: &mut World) -> Result<(), String> {
    if !world.resource::<EditorState>().mode.is_standalone() {
        let paused = attached_paused(world);
        let mut t = world.resource_mut::<Time<Virtual>>();
        if paused {
            t.unpause();
        } else {
            t.pause();
        }
        set_status(world, if paused { "Resumed" } else { "Paused" });
        return Ok(());
    }
    match sim_state(world) {
        SimulationState::Playing => {
            world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Paused);
            world.resource_mut::<EditorState>().game_focus = false;
            set_status(world, "Paused");
        }
        SimulationState::Paused => {
            world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
            give_game_focus(world);
            set_status(world, "Resumed");
        }
        SimulationState::Editing => return Err("not playing".into()),
    }
    Ok(())
}

/// Advance a single frame while paused.
pub fn step(world: &mut World) -> Result<(), String> {
    if world.resource::<EditorState>().mode.is_standalone() {
        if sim_state(world) != SimulationState::Paused {
            return Err("step only works while paused".into());
        }
        world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
        // Virtual time is unpaused by OnEnter(Playing), i.e. after `First` updated the clock,
        // so the first Playing frame has a zero delta; run two frames to advance one real one.
        world.resource_mut::<PlaySession>().step_frames = 2;
    } else {
        world.resource_mut::<Time<Virtual>>().unpause();
        world.resource_mut::<PlaySession>().step_frames = 1;
    }
    Ok(())
}

/// Exclusive system: re-pause after a single-frame step.
pub fn handle_step(world: &mut World) {
    let frames = world.resource::<PlaySession>().step_frames;
    if frames == 0 {
        return;
    }
    // Wait one frame after the state change took effect.
    let running = if world.resource::<EditorState>().mode.is_standalone() {
        sim_state(world) == SimulationState::Playing
    } else {
        !attached_paused(world)
    };
    if !running {
        return;
    }
    let mut session = world.resource_mut::<PlaySession>();
    session.step_frames -= 1;
    if session.step_frames == 0 {
        if world.resource::<EditorState>().mode.is_standalone() {
            world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Paused);
        } else {
            world.resource_mut::<Time<Virtual>>().pause();
        }
    }
}

pub fn stop(world: &mut World) -> Result<(), String> {
    if !world.resource::<EditorState>().mode.is_standalone() {
        return Err("stop is not available when attached to a game".into());
    }
    if sim_state(world) == SimulationState::Editing {
        return Ok(());
    }
    let (snapshot, components, game) = {
        let mut session = world.resource_mut::<PlaySession>();
        (session.snapshot.take(), std::mem::take(&mut session.components), session.game.take())
    };
    let mut status = "Stopped".to_string();
    world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Editing);
    world.resource_mut::<EditorState>().view = ViewMode::Scene;
    crate::ui::request(world, crate::ui::UiRequest::PlayStopped);
    world.resource_mut::<EditorState>().game_focus = false;
    if let Some(snapshot) = snapshot {
        // Plugins first take apart what must go in order (physics).
        editor_runtime::play::StopCleanup::run(world);
        let map = crate::history::restore(world, &snapshot.text())?;
        // Remove components that were added while playing (runtime state, physics…).
        for (old, before) in &components {
            let Some(&e) = map.get(old) else { continue };
            let Ok(ec) = world.get_entity(e) else { continue };
            let extra: Vec<ComponentId> =
                ec.archetype().components().iter().copied().filter(|c| !before.contains(c)).collect();
            if !extra.is_empty() {
                let mut ec = world.entity_mut(e);
                for c in extra {
                    ec.remove_by_id(c);
                }
            }
        }
        // Models and prefab instances respawn from their files (animated or
        // moved parts snap back; they are not part of the snapshot).
        editor_runtime::sync::respawn_instances(world);
        // A ported game's own state (its objects' components, its resources).
        if let Some(game) = game {
            let not_reset = crate::game_state::restore(world, game, &map);
            if !not_reset.is_empty() {
                let list: Vec<String> =
                    not_reset.iter().map(|(n, count)| if *count > 1 { format!("{n} ({count}×)") } else { n.clone() }).collect();
                warn!(
                    "Stop could not put back these game types, which changed while playing (they have \
                     neither Clone nor Reflect; derive Clone to fix): {}",
                    list.join(", ")
                );
                status = format!("Stopped; {} game types kept their play values (see Console)", not_reset.len());
            }
        }
        let mut sel = world.resource::<Selection>().clone();
        sel.entities = sel.entities.iter().filter_map(|e| map.get(e).copied()).collect();
        *world.resource_mut::<Selection>() = sel;
        // Objects the game despawned came back with new ids: the same scene,
        // so no undo step and no "modified" marker on the next commit.
        if map.iter().any(|(old, new)| old != new) {
            crate::history::rebase(world);
        }
    }
    // Files other programs changed while the game ran (held until now).
    crate::refresh::refresh(world);
    set_status(world, status);
    Ok(())
}

/// The editor itself is quitting (File > Exit, closing the window, a fatal
/// GPU error), as opposed to the game asking to quit while playing.
#[derive(Resource, Default)]
pub struct EditorExiting;

/// Quit the editor (see [`stop_on_game_exit`]).
pub fn exit_editor(world: &mut World, exit: AppExit) {
    world.insert_resource(EditorExiting);
    world.write_message(exit);
}

/// Last: a game that quits while playing ("Quit Game", `AppExit`) stops Play
/// instead of closing the editor, like Unity ignores `Application.Quit` in
/// the editor. It must run before `bevy::window::ExitSystems`: bevy_winit's
/// `despawn_windows` takes every window away when it sees an `AppExit`, and
/// the editor then stops updating (it hung when another `Last` system moved
/// this one to the end of the schedule).
pub fn stop_on_game_exit(world: &mut World) {
    if world.contains_resource::<EditorExiting>()
        || !world.resource::<EditorState>().mode.is_standalone()
        || sim_state(world) == SimulationState::Editing
    {
        return;
    }
    let mut exits = world.resource_mut::<Messages<AppExit>>();
    if exits.is_empty() {
        return;
    }
    exits.clear();
    info!("The game asked to quit: Play stopped (the editor stays open).");
    if let Err(e) = stop(world) {
        warn!("could not stop after the game quit: {e}");
    }
}

/// Play and Resume give the game the input when the Game view shows it (like Unity).
fn give_game_focus(world: &mut World) {
    let mut st = world.resource_mut::<EditorState>();
    st.game_focus = st.view == ViewMode::Game;
}

pub fn is_running(world: &World) -> bool {
    if world.resource::<EditorState>().mode.is_standalone() {
        sim_state(world) != SimulationState::Editing
    } else {
        !attached_paused(world)
    }
}
