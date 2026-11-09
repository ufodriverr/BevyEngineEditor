//! Physics Debugger ▸ Queries (Unity's): cast a ray, sphere, box or capsule
//! from the Scene view (click, or press on a surface and drag) or from the
//! numbers here, see what it hit (click one to select it), and record the
//! queries scripts and game code make so the Scene view draws them.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::physics_debug::{DebugCastShape, PhysicsDebugCast, PhysicsQueryLog, QueryRecord};
use editor_runtime::physics_query::{QueryLayers, QueryTriggers};
use editor_runtime::project::GameSettings;

use crate::ops;
use crate::physics_query_debug::{run_cast, set_recording, triggers_label};
use crate::state::Selection;
use crate::ui::EditorUiState;
use crate::ui::scene_tools::SceneTool;

fn vec3_row(ui: &mut egui::Ui, v: &mut Vec3, speed: f64) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (axis, x) in [("X", &mut v.x), ("Y", &mut v.y), ("Z", &mut v.z)] {
            ui.label(axis);
            changed |= ui.add(egui::DragValue::new(x).speed(speed).max_decimals(3)).changed();
        }
    });
    changed
}

fn layers_label(layers: QueryLayers, names: &[String]) -> String {
    match layers {
        QueryLayers::Default => "Default (all but Ignore Raycast)".into(),
        QueryLayers::All => "Everything".into(),
        QueryLayers::Mask(m) => {
            let on: Vec<&str> = names.iter().enumerate().filter(|(i, _)| *i < 32 && m & (1 << i) != 0).map(|(_, n)| n.as_str()).collect();
            if on.is_empty() { "Nothing".into() } else { on.join(", ") }
        }
    }
}

pub(super) fn queries_ui(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let Some(saved) = world.get_resource::<PhysicsDebugCast>().cloned() else {
        ui.weak("This editor runs without the physics plugin.");
        return;
    };
    let mut c = saved.clone();
    let layer_names: Vec<String> = world.get_resource::<GameSettings>().map(|g| g.physics.layers.clone()).unwrap_or_default();

    // The shape and its size.
    ui.horizontal_wrapped(|ui| {
        ui.label("Cast");
        for shape in DebugCastShape::ALL {
            let label = match shape {
                DebugCastShape::Ray => "Ray",
                DebugCastShape::Sphere => "Sphere",
                DebugCastShape::Box => "Box",
                DebugCastShape::Capsule => "Capsule",
            };
            ui.selectable_value(&mut c.shape, shape, label);
        }
    });
    egui::Grid::new("physics_query_settings").num_columns(2).show(ui, |ui| {
        match c.shape {
            DebugCastShape::Ray => {}
            DebugCastShape::Sphere => {
                ui.label("Radius");
                ui.add(egui::DragValue::new(&mut c.radius).speed(0.01).range(0.001..=100.0));
                ui.end_row();
            }
            DebugCastShape::Box => {
                ui.label("Half extents");
                vec3_row(ui, &mut c.half_extents, 0.01);
                ui.end_row();
                ui.label("Rotation").on_hover_text("Euler degrees (pitch, yaw, roll)");
                vec3_row(ui, &mut c.rotation, 1.0);
                ui.end_row();
            }
            DebugCastShape::Capsule => {
                ui.label("Radius");
                ui.add(egui::DragValue::new(&mut c.radius).speed(0.01).range(0.001..=100.0));
                ui.end_row();
                ui.label("Height").on_hover_text("Between its end spheres' centers; it stands upright on the origin");
                ui.add(egui::DragValue::new(&mut c.height).speed(0.01).range(0.0..=100.0));
                ui.end_row();
            }
        }
        ui.label("Max distance");
        ui.add(egui::DragValue::new(&mut c.max_distance).speed(0.1).range(0.0..=100_000.0));
        ui.end_row();
        ui.label("Origin");
        vec3_row(ui, &mut c.origin, 0.05);
        ui.end_row();
        ui.label("Direction");
        vec3_row(ui, &mut c.direction, 0.01);
        ui.end_row();
        ui.label("Layers");
        egui::ComboBox::from_id_salt("physics_query_layers").selected_text(layers_label(c.layers, &layer_names)).show_ui(ui, |ui| {
            ui.selectable_value(&mut c.layers, QueryLayers::Default, "Default (all but Ignore Raycast)");
            ui.selectable_value(&mut c.layers, QueryLayers::All, "Everything");
            for (i, name) in layer_names.iter().enumerate().take(32) {
                ui.selectable_value(&mut c.layers, QueryLayers::Mask(1 << i), format!("Only {name}"));
            }
        });
        ui.end_row();
        ui.label("Triggers").on_hover_text("Unity's QueryTriggerInteraction: Use Global follows Project Settings > Physics > Queries Hit Triggers");
        egui::ComboBox::from_id_salt("physics_query_triggers").selected_text(triggers_label(c.triggers)).show_ui(ui, |ui| {
            for t in [QueryTriggers::UseGlobal, QueryTriggers::Ignore, QueryTriggers::Collide] {
                ui.selectable_value(&mut c.triggers, t, triggers_label(t));
            }
        });
        ui.end_row();
    });
    ui.checkbox(&mut c.all, "All hits").on_hover_text("Every collider along the way (Unity's RaycastAll / SphereCastAll ...), not just the nearest");
    if c != saved {
        *world.resource_mut::<PhysicsDebugCast>() = c.clone();
    }

    // Cast from the Scene view, from the numbers, or clear.
    let mut cast_now = false;
    ui.horizontal_wrapped(|ui| {
        let on = s.scene_tool == SceneTool::PhysicsQuery;
        if ui
            .add(egui::Button::new("◎ Cast in Scene view").selected(on))
            .on_hover_text("Click in the Scene view: cast from the camera through the cursor. Press on a surface and drag: cast from there toward the release. Esc ends.")
            .clicked()
        {
            s.scene_tool = if on { SceneTool::None } else { SceneTool::PhysicsQuery };
        }
        cast_now = ui.button("Cast").on_hover_text("Cast from Origin along Direction").clicked();
        if ui.add_enabled(c.result.is_some(), egui::Button::new("Clear")).clicked() {
            world.resource_mut::<PhysicsDebugCast>().result = None;
        }
    });
    if cast_now && let Err(e) = run_cast(world) {
        crate::state::set_status(world, e);
    }
    if let Some(r) = world.resource::<PhysicsDebugCast>().result.clone() {
        result_ui(ui, world, &r);
    }

    // Script and game queries.
    ui.add_space(6.0);
    let Some((on, frames, shown, dropped)) =
        world.get_resource::<PhysicsQueryLog>().map(|l| (l.enabled(), l.frames, l.shown_count(), l.dropped))
    else {
        return;
    };
    let mut record = on;
    let mut keep = frames;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut record, "Show script queries").on_hover_text(
            "Draw the raycasts, shape casts and overlaps scripts and game code make (hits orange, misses blue) in the Scene view",
        );
        ui.add_enabled(record, egui::DragValue::new(&mut keep).range(1..=600).suffix(" frames"))
            .on_hover_text("How long each query stays drawn");
    });
    if record != on {
        set_recording(world, record);
    }
    if keep != frames
        && let Some(mut log) = world.get_resource_mut::<PhysicsQueryLog>()
    {
        log.frames = keep;
    }
    if record {
        ui.weak(format!("{shown} drawn{}", if dropped > 0 { format!(", {dropped} left out (too many at once)") } else { String::new() }));
        let recent: Vec<(u64, QueryRecord)> = world
            .resource::<PhysicsQueryLog>()
            .shown()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .take(8)
            .map(|(age, r)| (age, r.clone()))
            .collect();
        for (age, r) in recent {
            let what = if r.hit() { format!("{} hit", r.hits.len() + r.overlapped.len()) } else { "miss".into() };
            ui.weak(format!("{} ({}) {what}, {age} frames ago", r.kind(), r.source.label()));
        }
    }
}

/// The debugger's last cast and its hits (click one to select it).
fn result_ui(ui: &mut egui::Ui, world: &mut World, r: &QueryRecord) {
    if r.hits.is_empty() {
        ui.weak(format!("{}: nothing hit.", r.kind()));
        return;
    }
    ui.label(format!("{}: {} hit{}", r.kind(), r.hits.len(), if r.hits.len() == 1 { "" } else { "s" }));
    let mut select = None;
    egui::Grid::new("physics_query_hits").num_columns(3).striped(true).show(ui, |ui| {
        ui.weak("Object");
        ui.weak("Distance");
        ui.weak("Point");
        ui.end_row();
        for h in &r.hits {
            if ui.link(ops::entity_label(world, h.entity)).on_hover_text("Select it").clicked() {
                select = Some(h.entity);
            }
            ui.label(format!("{:.3}", h.distance));
            ui.label(format!("{:.2}, {:.2}, {:.2}", h.point.x, h.point.y, h.point.z));
            ui.end_row();
        }
    });
    if let Some(e) = select
        && world.get_entity(e).is_ok()
    {
        world.resource_mut::<Selection>().set(e);
    }
}
