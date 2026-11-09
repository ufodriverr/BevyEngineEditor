//! Particle systems in the editor: the Scene view preview (Unity simulates
//! the selected Particle System in the Scene view), its overlay, and the
//! `editor.particles` / `editor.particles_info` methods.
//!
//! - **Which systems preview**: when the selection changes (Bevy's change
//!   detection on [`Selection`]: every change is a write to it), the
//!   selected particle systems, each with its whole effect (its topmost
//!   particle-system ancestor and every system below that), get a
//!   [`ParticlePreview`]; the others lose theirs. The runtime simulates
//!   exactly the systems with one while editing. Also when Play stops, and
//!   when a ParticleSystem is added while something is selected (Add
//!   Component, paste, undo). The runtime state is never saved, so a
//!   preview never marks the scene changed.
//! - **The overlay** (bottom right of the Scene view, Unity's "Particle
//!   Effect" overlay): Play / Pause, Restart, Stop, Playback Speed (editing
//!   only), Playback Time and the live Particles count of the selected effect.
//!   It also shows while playing, driving the running game's systems.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::SimulationState;
use editor_runtime::particles::{self, ParticleAction, ParticlePlayback, ParticlePreview, ParticleSystem, ParticleSystemState};
use serde_json::{Value, json};

use crate::remote::{entity_ref_json, p, p_bool, p_f32, p_str, resolve_entity};
use crate::state::Selection;

/// The preview's playback speed (the overlay's Playback Speed), kept across selections.
#[derive(Resource, Clone, Copy, Debug)]
pub struct ParticlePreviewSpeed(pub f32);

impl Default for ParticlePreviewSpeed {
    fn default() -> Self {
        Self(1.0)
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<ParticlePreviewSpeed>()
        .add_systems(Update, sync_preview.run_if(resource_changed::<Selection>).run_if(in_state(SimulationState::Editing)))
        .add_systems(OnEnter(SimulationState::Editing), sync_preview)
        .add_observer(preview_new_system)
        // The selected systems' emitter shapes and force fields' volumes (particle_gizmos.rs).
        .add_systems(crate::game_screen::EditorUpdate, crate::particle_gizmos::draw_particle_gizmos);
}

fn sync_preview(world: &mut World) {
    sync(world);
}

/// Preview the selected particle systems (each with its whole effect), and no others.
pub fn sync(world: &mut World) {
    let selected = world.resource::<Selection>().entities.clone();
    let mut want: Vec<Entity> = Vec::new();
    for e in selected {
        if world.get_entity(e).is_err() {
            continue;
        }
        let Some(root) = particles::system_root(world, e) else { continue };
        for s in particles::system_tree(world, root) {
            if !want.contains(&s) {
                want.push(s);
            }
        }
    }
    let mut q = world.query_filtered::<Entity, With<ParticlePreview>>();
    let have: Vec<Entity> = q.iter(world).collect();
    for e in have.iter().filter(|e| !want.contains(e)) {
        world.entity_mut(*e).remove::<ParticlePreview>();
    }
    let speed = world.resource::<ParticlePreviewSpeed>().0;
    for e in want {
        if world.get::<ParticlePreview>(e).is_none() {
            world.entity_mut(e).insert(ParticlePreview { speed });
        }
    }
}

/// A ParticleSystem was added while something is selected (Add Component,
/// paste, undo): it may belong to the selected effect.
fn preview_new_system(_ev: On<Add, ParticleSystem>, selection: Res<Selection>, sim: Res<State<SimulationState>>, mut commands: Commands) {
    if *sim.get() == SimulationState::Editing && !selection.entities.is_empty() {
        commands.queue(|world: &mut World| sync(world));
    }
}

fn set_speed(world: &mut World, systems: &[Entity], speed: f32) {
    let speed = speed.clamp(0.0, 10.0);
    world.resource_mut::<ParticlePreviewSpeed>().0 = speed;
    for e in systems {
        if let Some(mut preview) = world.get_mut::<ParticlePreview>(*e) {
            preview.speed = speed;
        }
    }
}

// ---- the Scene view overlay ---------------------------------------------------------------

/// The selected effect's root system (the primary selection's).
fn overlay_root(world: &World) -> Option<Entity> {
    let primary = world.get_resource::<Selection>()?.primary()?;
    world.get_entity(primary).ok()?;
    particles::system_root(world, primary)
}

const OVERLAY_SIZE: egui::Vec2 = egui::vec2(220.0, 112.0);

/// Where the overlay goes in the 3D view `view` (bottom right, above the
/// camera hint), when a particle system is selected.
pub fn overlay_rect(world: &World, view: egui::Rect) -> Option<egui::Rect> {
    overlay_root(world)?;
    let max = view.right_bottom() - egui::vec2(8.0, 24.0);
    Some(egui::Rect::from_min_max(max - OVERLAY_SIZE, max))
}

/// What the overlay shows of an effect: (live particles, the root's time, playing, paused).
fn effect_status(world: &World, tree: &[Entity]) -> (usize, f32, bool, bool) {
    let mut alive = 0;
    let (mut playing, mut paused) = (false, false);
    for e in tree {
        if let Some(s) = world.get::<ParticleSystemState>(*e) {
            alive += s.alive();
            playing |= s.is_playing();
            paused |= matches!(s.playback(), ParticlePlayback::Paused { .. });
        }
    }
    let time = tree.first().and_then(|e| world.get::<ParticleSystemState>(*e)).map_or(0.0, |s| s.time().max(0.0));
    (alive, time, playing, paused)
}

/// The Scene view's particle overlay for the selected effect.
pub fn scene_overlay(ui: &mut egui::Ui, world: &mut World, view: egui::Rect) {
    let (Some(at), Some(root)) = (overlay_rect(world, view), overlay_root(world)) else { return };
    let tree = particles::system_tree(world, root);
    let editing = *world.resource::<State<SimulationState>>().get() == SimulationState::Editing;
    let (alive, time, playing, paused) = effect_status(world, &tree);
    let name = crate::ops::entity_label(world, root);
    let mut speed = world.resource::<ParticlePreviewSpeed>().0;
    let mut speed_changed = false;
    let mut action: Option<ParticleAction> = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        egui::Frame::new()
            .fill(ui.visuals().panel_fill.gamma_multiply(0.94))
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.set_width(at.width() - 12.0);
                ui.label(egui::RichText::new(format!("✨ {name}")).strong()).on_hover_text(if tree.len() > 1 {
                    format!("{} particle systems in this effect", tree.len())
                } else {
                    "Particle system".to_string()
                });
                ui.horizontal(|ui| {
                    let running = playing && !paused;
                    if ui.button(if running { "⏸ Pause" } else { "▶ Play" }).clicked() {
                        action = Some(if running { ParticleAction::Pause } else { ParticleAction::Play });
                    }
                    if ui.button("⟲ Restart").clicked() {
                        action = Some(ParticleAction::Restart);
                    }
                    if ui.button("⏹ Stop").on_hover_text("Stop and clear").clicked() {
                        action = Some(ParticleAction::Stop { clear: true });
                    }
                });
                egui::Grid::new("particle_overlay_grid").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
                    if editing {
                        ui.label("Playback Speed");
                        speed_changed |= ui.add(egui::DragValue::new(&mut speed).speed(0.01).range(0.0..=10.0).max_decimals(2)).changed();
                        ui.end_row();
                    }
                    ui.label("Playback Time");
                    ui.label(format!("{time:.2}"));
                    ui.end_row();
                    ui.label("Particles");
                    ui.label(alive.to_string());
                    ui.end_row();
                });
            });
    });
    if speed_changed {
        set_speed(world, &tree, speed);
    }
    if let Some(action) = action {
        for e in &tree {
            if let Err(err) = particles::control(world, *e, action) {
                warn!("{err}");
            }
        }
    }
}

// ---- editor.particles / editor.particles_info ----------------------------------------------

fn particle_entity(world: &mut World, params: &Option<Value>) -> Result<Entity, String> {
    let v = p(params, "entity").or_else(|| p(params, "id")).cloned().ok_or("missing 'entity' (id or name of the object with the ParticleSystem)")?;
    let e = resolve_entity(world, &v)?;
    if world.get::<ParticleSystem>(e).is_none() {
        return Err(format!(
            "{} has no ParticleSystem (make one with editor.spawn {{kind: 'particle_system'}} or add the component)",
            crate::ops::entity_label(world, e)
        ));
    }
    Ok(e)
}

fn round3(x: f32) -> f64 {
    ((x as f64) * 1000.0).round() / 1000.0
}

fn system_json(world: &World, e: Entity) -> Value {
    let ps = world.get::<ParticleSystem>(e);
    let state = world.get::<ParticleSystemState>(e);
    let modules: serde_json::Map<String, Value> =
        ps.map(|ps| ps.modules_enabled().into_iter().map(|(n, on)| (n.to_string(), json!(on))).collect()).unwrap_or_default();
    json!({
        "entity": entity_ref_json(world, e),
        "simulating": state.is_some(),
        "state": state.map_or("stopped", |s| s.playback().name()),
        "alive": state.map_or(0, |s| s.alive()),
        "time": state.map_or(0.0, |s| round3(s.time())),
        "cycle_t": state.zip(ps).map_or(0.0, |(s, ps)| round3(s.sim.cycle_t(&ps.main))),
        "preview_speed": world.get::<ParticlePreview>(e).map(|p| p.speed),
        "modules": modules,
        // What the newer modules do this frame (Renderer, Trails, Lights, External Forces).
        "render_mode": ps.map(|ps| format!("{:?}", ps.renderer.render_mode)),
        "vertices": state.map_or(0, |s| s.vertex_count()),
        "mesh_ready": state.is_some_and(|s| s.mesh_ready()),
        "trail_vertices": state.map_or(0, |s| s.trail_vertex_count()),
        "trail_points": state.map_or(0, |s| s.sim.trails().point_count()),
        "lights": state.map_or(0, |s| s.lights_active()),
        "force_fields": state.map_or(0, |s| s.sim.force_fields_in_use()),
    })
}

fn info_json(world: &World, root: Entity) -> Value {
    let tree = particles::system_tree(world, root);
    let mut v = system_json(world, root);
    let children: Vec<Value> = tree.iter().filter(|e| **e != root).map(|e| system_json(world, *e)).collect();
    v["children"] = json!(children);
    v["alive_total"] = json!(effect_status(world, &tree).0);
    v
}

/// `editor.particles {entity, action, count?, clear?, children?, speed?}`.
pub fn m_particles(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let entity = particle_entity(world, &params)?;
    let action = match p_str(&params, "action").as_deref() {
        Some("play") => ParticleAction::Play,
        Some("pause") => ParticleAction::Pause,
        Some("stop") => ParticleAction::Stop { clear: p_bool(&params, "clear").unwrap_or(true) },
        Some("restart") => ParticleAction::Restart,
        Some("emit") => ParticleAction::Emit(p(&params, "count").and_then(|v| v.as_u64()).unwrap_or(10).min(1_000_000) as u32),
        Some("clear") => ParticleAction::Clear,
        Some(other) => return Err(format!("unknown action '{other}': play, pause, stop, restart, emit or clear")),
        None => return Err("missing 'action': play, pause, stop, restart, emit or clear".into()),
    };
    let targets = if p_bool(&params, "children").unwrap_or(true) { particles::system_tree(world, entity) } else { vec![entity] };
    for e in &targets {
        particles::control(world, *e, action)?;
    }
    if let Some(speed) = p_f32(&params, "speed") {
        set_speed(world, &targets, speed);
    }
    Ok(info_json(world, entity))
}

/// `editor.particles_info {entity}`.
pub fn m_particles_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let entity = particle_entity(world, &params)?;
    Ok(info_json(world, entity))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selected_effect_previews_and_nothing_else() {
        let mut world = World::new();
        world.init_resource::<Selection>();
        world.init_resource::<ParticlePreviewSpeed>();
        let root = world.spawn(ParticleSystem::default()).id();
        let child = world.spawn((ParticleSystem::default(), ChildOf(root))).id();
        let other = world.spawn(ParticleSystem::default()).id();
        let plain = world.spawn_empty().id();
        // Selecting the child previews its whole effect.
        world.resource_mut::<Selection>().set(child);
        sync(&mut world);
        let previewed = |w: &World| [root, child, other].map(|e| w.get::<ParticlePreview>(e).is_some());
        assert_eq!(previewed(&world), [true, true, false]);
        // Another selection: the first effect stops previewing.
        world.resource_mut::<Selection>().set(other);
        world.resource_mut::<ParticlePreviewSpeed>().0 = 0.5;
        sync(&mut world);
        assert_eq!(previewed(&world), [false, false, true]);
        assert_eq!(world.get::<ParticlePreview>(other).map(|p| p.speed), Some(0.5), "the overlay's speed carries over");
        world.resource_mut::<Selection>().set(plain);
        sync(&mut world);
        assert_eq!(previewed(&world), [false, false, false]);
    }
}
