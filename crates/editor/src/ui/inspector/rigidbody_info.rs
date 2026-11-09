//! The RigidBody3d card while playing: Unity's Rigidbody **Info** foldout
//! (speed, velocity, angular velocity, inertia tensor, centers of mass,
//! sleeping; read-only, refreshed every frame) and an **Apply** row that
//! pushes the body (Unity's AddForce / AddTorque with a ForceMode, at a point
//! or in the body's own space). The numbers and the push come from the
//! physics crate through `PhysicsDebugQueries` (`editor.body_info` and
//! `editor.physics_apply` do the same for the API).

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::SimulationState;
use editor_runtime::physics_debug::{BodyInfo, BodyPush, ForceMode, PhysicsDebugQueries};

/// The Apply row's fields, kept per object while the editor runs (egui memory).
#[derive(Clone, Debug)]
struct ApplyForm {
    force: Vec3,
    force_mode: ForceMode,
    /// In the body's own space (AddRelativeForce / AddRelativeTorque).
    relative: bool,
    /// At a world point (AddForceAtPosition).
    at_point: bool,
    point: Vec3,
    torque: Vec3,
    torque_mode: ForceMode,
    /// How long a Force / Acceleration acts (seconds of physics time; 0: one step).
    duration: f32,
}

impl Default for ApplyForm {
    fn default() -> Self {
        Self {
            force: Vec3::new(0.0, 5.0, 0.0),
            force_mode: ForceMode::Impulse,
            relative: false,
            at_point: false,
            point: Vec3::ZERO,
            torque: Vec3::new(0.0, 1.0, 0.0),
            torque_mode: ForceMode::Impulse,
            duration: 1.0,
        }
    }
}

fn v3(v: Vec3) -> String {
    format!("{:.3}, {:.3}, {:.3}", v.x, v.y, v.z)
}

fn vec3_row(ui: &mut egui::Ui, v: &mut Vec3) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (axis, x) in [("X", &mut v.x), ("Y", &mut v.y), ("Z", &mut v.z)] {
            ui.label(axis);
            ui.add(egui::DragValue::new(x).speed(0.05).max_decimals(3));
        }
    });
}

fn mode_combo(ui: &mut egui::Ui, id: impl std::hash::Hash, mode: &mut ForceMode) {
    egui::ComboBox::from_id_salt(id).selected_text(mode.label()).width(120.0).show_ui(ui, |ui| {
        for m in ForceMode::ALL {
            ui.selectable_value(mode, m, m.label());
        }
    });
}

/// Info and Apply under the RigidBody3d fields (only while playing).
pub(super) fn card(ui: &mut egui::Ui, world: &mut World, e: Entity) {
    if crate::playmode::sim_state(world) == SimulationState::Editing {
        return;
    }
    let Some(q) = world.get_resource::<PhysicsDebugQueries>().copied() else { return };
    let info = world.run_system_with(q.body, e).ok().flatten();
    // Live values: draw again next frame.
    ui.ctx().request_repaint();
    ui.add_space(4.0);
    egui::CollapsingHeader::new("Info").id_salt(("rigidbody_info", e)).default_open(true).show(ui, |ui| match &info {
        Some(b) => info_ui(ui, b),
        None => {
            ui.weak("Not simulated yet (its colliders are built on the first frames of Play).");
        }
    });
    if info.is_none() {
        return;
    }
    egui::CollapsingHeader::new("Apply").id_salt(("rigidbody_apply", e)).default_open(false).show(ui, |ui| apply_ui(ui, world, q, e));
}

fn info_ui(ui: &mut egui::Ui, b: &BodyInfo) {
    egui::Grid::new(("rigidbody_info_grid", b.body)).num_columns(2).striped(true).show(ui, |ui| {
        let mut row = |name: &str, value: String| {
            ui.label(name);
            ui.label(value);
            ui.end_row();
        };
        row("Speed", format!("{:.3} m/s", b.linear_velocity.length()));
        row("Velocity", v3(b.linear_velocity));
        row("Angular Velocity", format!("{} rad/s", v3(b.angular_velocity)));
        row("Inertia Tensor", format!("{} kg·m²", v3(b.inertia)));
        let (y, x, z) = b.inertia_rotation.to_euler(EulerRot::YXZ);
        row("Inertia Tensor Rotation", v3(Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())));
        row("Local Center of Mass", v3(b.center_of_mass));
        row("World Center of Mass", v3(b.world_center_of_mass));
        row("Mass", format!("{:.3} kg", b.mass));
        row("Sleeping", if b.sleeping { "yes".into() } else { "no".into() });
    });
}

fn apply_ui(ui: &mut egui::Ui, world: &mut World, q: PhysicsDebugQueries, e: Entity) {
    let id = egui::Id::new(("rigidbody_apply_form", e));
    let mut form: ApplyForm = ui.data_mut(|d| d.get_temp::<ApplyForm>(id)).unwrap_or_default();
    let mut pushes: Vec<BodyPush> = Vec::new();
    egui::Grid::new(("rigidbody_apply_grid", e)).num_columns(2).show(ui, |ui| {
        ui.label("Force");
        vec3_row(ui, &mut form.force);
        ui.end_row();
        ui.label("");
        ui.horizontal_wrapped(|ui| {
            mode_combo(ui, ("rigidbody_force_mode", e), &mut form.force_mode);
            ui.checkbox(&mut form.relative, "Relative").on_hover_text("In the body's own space (AddRelativeForce / AddRelativeTorque)");
            ui.checkbox(&mut form.at_point, "At point").on_hover_text("At a world point, so it also turns the body (AddForceAtPosition)");
            if ui
                .button("Apply")
                .on_hover_text("Force and Acceleration act for the Duration (at a point: one physics step); Impulse and VelocityChange at once")
                .clicked()
            {
                pushes.push(if form.at_point {
                    BodyPush::Force { vector: form.force, mode: form.force_mode, relative: form.relative, at_point: Some(form.point) }
                } else {
                    BodyPush::Held {
                        vector: form.force,
                        torque: false,
                        mode: form.force_mode,
                        relative: form.relative,
                        seconds: form.duration,
                    }
                });
            }
        });
        ui.end_row();
        if form.at_point {
            ui.label("Point");
            vec3_row(ui, &mut form.point);
            ui.end_row();
        }
        ui.label("Torque");
        vec3_row(ui, &mut form.torque);
        ui.end_row();
        ui.label("");
        ui.horizontal_wrapped(|ui| {
            mode_combo(ui, ("rigidbody_torque_mode", e), &mut form.torque_mode);
            if ui.button("Apply Torque").on_hover_text("Force and Acceleration act for the Duration").clicked() {
                pushes.push(BodyPush::Held {
                    vector: form.torque,
                    torque: true,
                    mode: form.torque_mode,
                    relative: form.relative,
                    seconds: form.duration,
                });
            }
        });
        ui.end_row();
        ui.label("Duration").on_hover_text("How long Force and Acceleration act, in seconds (0: one physics step, like one AddForce call)");
        ui.add(egui::DragValue::new(&mut form.duration).speed(0.05).range(0.0..=60.0).suffix(" s"));
        ui.end_row();
    });
    ui.data_mut(|d| d.insert_temp(id, form));
    for push in pushes {
        if let Err(err) = (q.push)(world, e, &push) {
            crate::state::set_status(world, format!("Apply: {err}"));
        }
    }
}
