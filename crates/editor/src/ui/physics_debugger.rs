//! Window ▸ Physics Debugger (Unity's Window ▸ Analysis ▸ Physics Debugger):
//! what the Scene view draws of the physics world, the simulation's size and
//! the selected body's state. The numbers come from the physics crate's
//! one-shot systems (`PhysicsDebugQueries`), run as the panel draws, so
//! nothing is measured while the panel is closed.

use editor_runtime::physics_debug::{BodyInfo, PhysicsDebugQueries, PhysicsDebugSettings, PhysicsStats};

use super::*;

mod queries;

pub(super) fn physics_debugger_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let Some(saved) = world.get_resource::<PhysicsDebugSettings>().cloned() else {
        ui.weak("This editor runs without the physics plugin.");
        return;
    };
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("physics_debugger").show(ui, |ui| {
        let mut settings = saved.clone();
        ui.label(egui::RichText::new("Scene view").strong());
        ui.checkbox(&mut settings.show_colliders, "Colliders");
        ui.add_enabled_ui(settings.show_colliders, |ui| {
            ui.indent("collider_filters", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut settings.show_static, "Static").on_hover_text("Colliders without a body, and Static bodies");
                    ui.checkbox(&mut settings.show_dynamic, "Dynamic");
                    ui.checkbox(&mut settings.show_kinematic, "Kinematic").on_hover_text("Kinematic bodies and character controllers");
                    ui.checkbox(&mut settings.show_triggers, "Triggers").on_hover_text("Sensor colliders");
                    ui.checkbox(&mut settings.show_sleeping, "Sleeping").on_hover_text("Bodies at rest (drawn dimmer)");
                });
            });
        });
        ui.checkbox(&mut settings.show_contacts, "Contacts")
            .on_hover_text("While playing: contact points (red) and their normals (yellow, longer for a harder push)");
        if settings != saved {
            *world.resource_mut::<PhysicsDebugSettings>() = settings;
        }
        ui.separator();
        // Queries work in Edit mode too (colliders built from their components).
        egui::CollapsingHeader::new(egui::RichText::new("Queries").strong()).id_salt("physics_queries").default_open(true).show(ui, |ui| {
            queries::queries_ui(ui, world, s);
        });
        ui.separator();
        let Some(q) = world.get_resource::<PhysicsDebugQueries>().copied() else { return };
        if *world.resource::<State<SimulationState>>().get() == SimulationState::Editing {
            ui.weak("Press Play to see the simulation: body and contact counts, and the selected body's velocity, mass and contacts.");
            return;
        }
        if let Ok(stats) = world.run_system(q.stats) {
            stats_ui(ui, &stats);
        }
        ui.separator();
        ui.label(egui::RichText::new("Selected body").strong());
        let Some(e) = world.resource::<Selection>().entities.first().copied() else {
            ui.weak("Select an object with a RigidBody3d or a Collider3d.");
            return;
        };
        match world.run_system_with(q.body, e) {
            Ok(Some(b)) => body_ui(ui, world, &b),
            _ => {
                ui.weak(format!("{} has no simulated body (no RigidBody3d or Collider3d).", ops::entity_label(world, e)));
            }
        }
    });
}

fn stats_ui(ui: &mut egui::Ui, s: &PhysicsStats) {
    ui.label(egui::RichText::new("Simulation").strong());
    egui::Grid::new("physics_stats").num_columns(2).striped(true).show(ui, |ui| {
        let mut row = |name: &str, value: String| {
            ui.label(name);
            ui.label(value);
            ui.end_row();
        };
        row("Dynamic bodies", format!("{} ({} asleep)", s.dynamic_bodies, s.sleeping_bodies));
        row("Kinematic bodies", s.kinematic_bodies.to_string());
        row("Static bodies", s.static_bodies.to_string());
        row("Colliders", format!("{} ({} triggers)", s.colliders, s.triggers));
        row("Pairs", format!("{} with overlapping bounds, {} touching", s.pairs, s.touching_pairs));
        row("Contact points", s.contact_points.to_string());
        row("Joints", s.joints.to_string());
    });
}

fn v3(v: Vec3) -> String {
    format!("{:.2}, {:.2}, {:.2}", v.x, v.y, v.z)
}

fn body_ui(ui: &mut egui::Ui, world: &mut World, b: &BodyInfo) {
    let name = ops::entity_label(world, b.body);
    let mut select = None;
    egui::Grid::new("physics_body").num_columns(2).striped(true).show(ui, |ui| {
        let row = |ui: &mut egui::Ui, name: &str, value: String| {
            ui.label(name);
            ui.label(value);
            ui.end_row();
        };
        row(ui, "Body", name);
        row(ui, "Kind", format!("{}{}", b.kind.label(), if b.sleeping { ", asleep" } else { "" }));
        row(ui, "Mass", format!("{:.3} kg", b.mass));
        row(ui, "Center of mass", format!("{} (world {})", v3(b.center_of_mass), v3(b.world_center_of_mass)));
        row(ui, "Inertia tensor", format!("{} kg·m²", v3(b.inertia)));
        row(ui, "Velocity", format!("{} ({:.2} m/s)", v3(b.linear_velocity), b.linear_velocity.length()));
        row(ui, "Angular velocity", format!("{} rad/s", v3(b.angular_velocity)));
        row(ui, "Colliders", b.colliders.to_string());
    });
    ui.add_space(4.0);
    if b.contacts.is_empty() {
        ui.weak("Touching nothing.");
    } else {
        ui.label(format!("Touching {}:", b.contacts.len()));
        egui::Grid::new("physics_contacts").num_columns(4).striped(true).show(ui, |ui| {
            ui.weak("Object");
            ui.weak("Points");
            ui.weak("Impulse");
            ui.weak("Overlap");
            ui.end_row();
            for c in &b.contacts {
                let other = c.other_body.unwrap_or(c.other);
                if ui.link(ops::entity_label(world, other)).on_hover_text("Select it").clicked() {
                    select = Some(other);
                }
                ui.label(c.points.to_string());
                ui.label(format!("{:.3} N·s", c.impulse));
                ui.label(format!("{:.1} mm", c.penetration * 1000.0));
                ui.end_row();
            }
        });
    }
    if let Some(e) = select {
        world.resource_mut::<Selection>().set(e);
    }
}
