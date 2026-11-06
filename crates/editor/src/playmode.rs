//! Play / Pause / Stop.
//!
//! Standalone: Play snapshots the scene, runs the game systems and switches the
//! viewport to the game camera; Stop restores the snapshot (like Unity, changes
//! made while playing are discarded).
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
    /// A ported game's reflected resources as they were at Play (put back on Stop).
    resources: Vec<(ComponentId, std::any::TypeId, Box<dyn PartialReflect>)>,
    /// Game resources that can't be put back (not reflected), reported once.
    unreflected_reported: bool,
    /// Attached mode: unpause for this many frames, then pause again.
    pub step_frames: u32,
}

/// Copies of a ported game's reflected resources (see `editor_runtime::game_code`).
fn save_game_resources(world: &mut World) -> Vec<(ComponentId, std::any::TypeId, Box<dyn PartialReflect>)> {
    let Some(game) = world.get_resource::<editor_runtime::game_code::GameResources>().cloned() else { return Vec::new() };
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut saved = Vec::new();
    let mut unreflected = Vec::new();
    for (cid, type_id, name) in &game.resources {
        let from_ptr = type_id.and_then(|t| registry.get_type_data::<bevy::reflect::ReflectFromPtr>(t));
        match (from_ptr, world.get_resource_by_id(*cid)) {
            (Some(from_ptr), Some(ptr)) => {
                // SAFETY: the pointer is the resource of this type.
                let value = unsafe { from_ptr.as_reflect(ptr) };
                saved.push((*cid, type_id.unwrap(), value.to_dynamic()));
            }
            (None, Some(_)) => unreflected.push(name.rsplit("::").next().unwrap_or(name).to_string()),
            _ => {}
        }
    }
    let mut session = world.resource_mut::<PlaySession>();
    if !unreflected.is_empty() && !session.unreflected_reported {
        session.unreflected_reported = true;
        warn!(
            "These game resources are not reflected, so Stop can't put them back (derive Reflect and \
             register_type to fix): {}",
            unreflected.join(", ")
        );
    }
    saved
}

fn restore_game_resources(world: &mut World) {
    let saved = std::mem::take(&mut world.resource_mut::<PlaySession>().resources);
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    for (cid, type_id, value) in saved {
        let Some(from_ptr) = registry.get_type_data::<bevy::reflect::ReflectFromPtr>(type_id) else { continue };
        let Some(mut ptr) = world.get_resource_mut_by_id(cid) else { continue };
        // SAFETY: the pointer is the resource of this type.
        let target = unsafe { from_ptr.as_reflect_mut(ptr.as_mut()) };
        if let Err(e) = target.try_apply(value.as_ref()) {
            warn!("could not restore a game resource after Stop: {e}");
        }
    }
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
            set_status(world, "Resumed");
            return Ok(());
        }
        SimulationState::Editing => {}
    }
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
    let resources = save_game_resources(world);
    {
        let mut session = world.resource_mut::<PlaySession>();
        session.snapshot = Some(snapshot);
        session.components = components;
        session.resources = resources;
    }
    world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
    world.resource_mut::<EditorState>().view = ViewMode::Game;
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
            set_status(world, "Paused");
        }
        SimulationState::Paused => {
            world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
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
    let (snapshot, components) = {
        let mut session = world.resource_mut::<PlaySession>();
        (session.snapshot.take(), std::mem::take(&mut session.components))
    };
    world.resource_mut::<NextState<SimulationState>>().set(SimulationState::Editing);
    world.resource_mut::<EditorState>().view = ViewMode::Scene;
    if let Some(snapshot) = snapshot {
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
        restore_game_resources(world);
        let mut sel = world.resource::<Selection>().clone();
        sel.entities = sel.entities.iter().filter_map(|e| map.get(e).copied()).collect();
        *world.resource_mut::<Selection>() = sel;
    }
    set_status(world, "Stopped");
    Ok(())
}

pub fn is_running(world: &World) -> bool {
    if world.resource::<EditorState>().mode.is_standalone() {
        sim_state(world) != SimulationState::Editing
    } else {
        !attached_paused(world)
    }
}
