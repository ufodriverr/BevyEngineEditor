//! The ParticleSystem card in the Inspector, laid out as Unity's: one
//! foldout per module, with its enable checkbox in the header (Main,
//! Emission, Shape and Renderer open; the others folded). Fields that don't
//! apply are hidden (the Y / Z sizes without 3D Start Size, the cone's
//! fields for other shapes…). Curves and gradients use the curve and
//! gradient fields (`curve_field.rs`, `gradient_field.rs`); everything else
//! is the usual reflected field.

use std::any::{Any, TypeId};

use bevy::prelude::*;
use bevy::reflect::structs::Struct;
use bevy::reflect::{PartialReflect, ReflectMut, ReflectRef};
use bevy_egui::egui;
use bevy_inspector_egui::inspector_egui_impls::InspectorEguiImpl;
use bevy_inspector_egui::reflect_inspector::{InspectorUi, ProjectorReflect};
use editor_runtime::particles::{
    CollisionMode, InfluenceFilter, ParticleMeshKind, ParticleShape, ParticleSystem, RenderMode, SheetAnimation, TrailMode,
};

pub fn register(registry: &mut bevy::reflect::TypeRegistry) {
    registry.register::<ParticleSystem>();
    if let Some(reg) = registry.get_mut(TypeId::of::<ParticleSystem>()) {
        reg.insert(InspectorEguiImpl::new(system_mut, system_readonly, system_many));
    }
}

fn system_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, mut env: InspectorUi<'_, '_>) -> bool {
    let Some(ps) = value.downcast_mut::<ParticleSystem>() else { return false };
    modules_ui(ps, ui, id, &mut env)
}

fn system_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, mut env: InspectorUi<'_, '_>) {
    if let Some(ps) = value.downcast_ref::<ParticleSystem>() {
        let mut copy = ps.clone();
        ui.add_enabled_ui(false, |ui| modules_ui(&mut copy, ui, id, &mut env));
    }
}

fn system_many(ui: &mut egui::Ui, _: &dyn Any, _: egui::Id, _: InspectorUi<'_, '_>, _: &mut [&mut dyn PartialReflect], _: &dyn ProjectorReflect) -> bool {
    ui.weak("Select one object to edit its particle system.");
    false
}

/// "start_size_3d" -> "Start Size 3D" (Unity's names).
fn nice(code: &str) -> String {
    code.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            if w.chars().any(|ch| ch.is_ascii_digit()) {
                return w.to_uppercase();
            }
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The modules, in Unity's order: (field, title, open at first).
const MODULES: &[(&str, &str, bool)] = &[
    ("main", "Main", true),
    ("emission", "Emission", true),
    ("shape", "Shape", true),
    ("velocity_over_lifetime", "Velocity over Lifetime", false),
    ("limit_velocity_over_lifetime", "Limit Velocity over Lifetime", false),
    ("inherit_velocity", "Inherit Velocity", false),
    ("force_over_lifetime", "Force over Lifetime", false),
    ("color_over_lifetime", "Color over Lifetime", false),
    ("color_by_speed", "Color by Speed", false),
    ("size_over_lifetime", "Size over Lifetime", false),
    ("size_by_speed", "Size by Speed", false),
    ("rotation_over_lifetime", "Rotation over Lifetime", false),
    ("external_forces", "External Forces", false),
    ("noise", "Noise", false),
    ("collision", "Collision", false),
    ("sub_emitters", "Sub Emitters", false),
    ("texture_sheet_animation", "Texture Sheet Animation", false),
    ("lights", "Lights", false),
    ("trails", "Trails", false),
    ("renderer", "Renderer", true),
];

fn modules_ui(ps: &mut ParticleSystem, ui: &mut egui::Ui, id: egui::Id, env: &mut InspectorUi<'_, '_>) -> bool {
    let mut changed = false;
    let ReflectMut::Struct(system) = ps.reflect_mut() else { return false };
    for &(field, title, open) in MODULES {
        let Some(module) = system.field_mut(field) else { continue };
        changed |= module_ui(ui, env, id.with(field), title, open, module);
    }
    changed
}

fn flag(s: &dyn Struct, field: &str) -> bool {
    s.field(field).and_then(|f| f.try_downcast_ref::<bool>()).copied().unwrap_or(false)
}

fn value<T: Copy + 'static>(s: &dyn Struct, field: &str) -> Option<T> {
    s.field(field).and_then(|f| f.try_downcast_ref::<T>()).copied()
}

/// Fields that don't apply with the module's other settings.
fn hidden(module: &str, field: &str, s: &dyn Struct) -> bool {
    match module {
        "Main" => {
            (matches!(field, "start_size_y" | "start_size_z") && !flag(s, "start_size_3d"))
                || (matches!(field, "start_rotation_x" | "start_rotation_y") && !flag(s, "start_rotation_3d"))
        }
        "Shape" => {
            let Some(shape) = value::<ParticleShape>(s, "shape") else { return false };
            match field {
                "angle" | "length" | "cone_emit_from" => shape != ParticleShape::Cone,
                "box_emit_from" => shape != ParticleShape::Box,
                "radius" | "radius_thickness" => matches!(shape, ParticleShape::Box | ParticleShape::Rectangle),
                "arc" => matches!(shape, ParticleShape::Box | ParticleShape::Edge | ParticleShape::Rectangle),
                _ => false,
            }
        }
        "Size over Lifetime" => matches!(field, "y" | "z") && !flag(s, "separate_axes"),
        "Rotation over Lifetime" => matches!(field, "x" | "y") && !flag(s, "separate_axes"),
        "External Forces" => match value::<InfluenceFilter>(s, "influence_filter") {
            Some(InfluenceFilter::LayerMask) => field == "influence_list",
            Some(InfluenceFilter::List) => field == "influence_mask",
            _ => false,
        },
        "Trails" => {
            matches!(field, "lifetime" | "minimum_vertex_distance" | "world_space" | "die_with_particles")
                && value::<TrailMode>(s, "mode") == Some(TrailMode::Ribbon)
        }
        "Collision" => match value::<CollisionMode>(s, "mode") {
            Some(CollisionMode::Planes) => field == "collides_with",
            Some(CollisionMode::World) => field == "planes",
            None => false,
        },
        "Texture Sheet Animation" => matches!(field, "random_row" | "row_index") && value::<SheetAnimation>(s, "animation") != Some(SheetAnimation::SingleRow),
        "Renderer" => {
            let mode = value::<RenderMode>(s, "render_mode");
            match field {
                "speed_scale" | "length_scale" => mode != Some(RenderMode::StretchedBillboard),
                "mesh" => mode != Some(RenderMode::Mesh),
                "mesh_path" => mode != Some(RenderMode::Mesh) || value::<ParticleMeshKind>(s, "mesh") != Some(ParticleMeshKind::Asset),
                // Screen-size limits apply to billboards only.
                "min_particle_size" | "max_particle_size" => mode == Some(RenderMode::Mesh),
                _ => false,
            }
        }
        _ => false,
    }
}

/// One module's foldout: its switch and title in the header, its fields in a grid.
fn module_ui(ui: &mut egui::Ui, env: &mut InspectorUi<'_, '_>, id: egui::Id, title: &str, default_open: bool, module: &mut dyn PartialReflect) -> bool {
    let ReflectMut::Struct(s) = module.reflect_mut() else { return false };
    let mut changed = false;
    let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id.with("foldout"), default_open);
    let header = state.show_header(ui, |ui| {
        if let Some(on) = s.field_mut("enabled").and_then(|f| f.try_downcast_mut::<bool>()) {
            changed |= ui.checkbox(on, "").on_hover_text("Module on / off").changed();
        }
        ui.label(egui::RichText::new(title).strong());
    });
    header.body(|ui| {
        let on = s.field("enabled").and_then(|f| f.try_downcast_ref::<bool>()).copied().unwrap_or(true);
        if !on {
            ui.weak("Off: tick the box to use this module.");
        }
        egui::Grid::new(id.with("grid")).num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
            for i in 0..s.field_len() {
                let Some(name) = s.name_at(i).map(str::to_string) else { continue };
                if name == "enabled" || hidden(title, &name, &*s) {
                    continue;
                }
                ui.label(nice(&name)).on_hover_text(name.as_str());
                if let Some(field) = s.field_at_mut(i) {
                    changed |= env.ui_for_reflect_with_options(field, ui, id.with(("field", i)), &());
                }
                ui.end_row();
            }
        });
    });
    changed
}

/// The modules' switches and names, read through reflection (for tests).
#[allow(dead_code)]
fn module_switches(ps: &ParticleSystem) -> Vec<(&'static str, Option<bool>)> {
    let ReflectRef::Struct(system) = ps.reflect_ref() else { return Vec::new() };
    MODULES
        .iter()
        .map(|&(field, title, _)| {
            let on = system.field(field).and_then(|m| match m.reflect_ref() {
                ReflectRef::Struct(s) => s.field("enabled").and_then(|f| f.try_downcast_ref::<bool>()).copied(),
                _ => None,
            });
            (title, on)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_as_unity_shows_them() {
        assert_eq!(nice("start_size_3d"), "Start Size 3D");
        assert_eq!(nice("rate_over_time"), "Rate Over Time");
        assert_eq!(nice("x"), "X");
    }

    #[test]
    fn every_module_is_listed_with_its_switch() {
        let mut ps = ParticleSystem::default();
        ps.noise.enabled = true;
        let switches = module_switches(&ps);
        assert_eq!(switches.len(), 20);
        assert_eq!(switches.iter().find(|(t, _)| *t == "Trails").map(|s| s.1), Some(Some(false)));
        assert_eq!(switches.iter().find(|(t, _)| *t == "Noise").map(|s| s.1), Some(Some(true)));
        assert_eq!(switches.iter().find(|(t, _)| *t == "Main").map(|s| s.1), Some(None), "Main has no switch");
        // Hidden fields follow the settings.
        let ReflectRef::Struct(shape) = ps.shape.reflect_ref() else { panic!() };
        assert!(!hidden("Shape", "angle", shape) && hidden("Shape", "box_emit_from", shape));
        // The mesh fields show in Render Mode Mesh only; the path for a model's mesh only.
        ps.renderer.render_mode = RenderMode::Mesh;
        let ReflectRef::Struct(r) = ps.renderer.reflect_ref() else { panic!() };
        assert!(!hidden("Renderer", "mesh", r) && hidden("Renderer", "mesh_path", r) && hidden("Renderer", "length_scale", r));
        ps.renderer.mesh = ParticleMeshKind::Asset;
        let ReflectRef::Struct(r) = ps.renderer.reflect_ref() else { panic!() };
        assert!(!hidden("Renderer", "mesh_path", r));
        let ReflectRef::Struct(main) = ps.main.reflect_ref() else { panic!() };
        assert!(hidden("Main", "start_rotation_x", main) && !hidden("Main", "start_rotation", main));
    }
}
