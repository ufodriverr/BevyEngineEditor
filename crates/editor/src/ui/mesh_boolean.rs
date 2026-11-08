//! The Mesh Boolean window and the GameObject > ProBuilder > Boolean menu
//! (Union / Subtract / Intersect on the two selected objects, the first
//! selected is A, like Unity). The work is [`crate::mesh_boolean`].

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::csg::CsgOp;
use editor_runtime::pro_mesh::ProMesh;
use editor_runtime::{EditorOnly, GltfModel, MeshPrimitive};

use super::EditorUiState;
use super::hierarchy::DragEntity;
use crate::mesh_boolean::{self, Originals};
use crate::ops;
use crate::state::{Selection, set_status};

/// The window's fields (a resource from the first time it opens).
#[derive(Resource)]
pub struct MeshBooleanWindow {
    pub open: bool,
    pub a: Option<Entity>,
    pub b: Option<Entity>,
    pub op: CsgOp,
    /// Keep A and B, hidden (else they are deleted). Also used by the menu items.
    pub keep_originals: bool,
    /// Why the last Apply made nothing.
    pub error: Option<String>,
}

impl Default for MeshBooleanWindow {
    fn default() -> Self {
        Self { open: false, a: None, b: None, op: CsgOp::Union, keep_originals: true, error: None }
    }
}

/// Open the window, with the selection as A and B (the first selected is A).
pub fn open(world: &mut World) {
    let selected = world.resource::<Selection>().entities.clone();
    let mut w = world.get_resource_or_insert_with(MeshBooleanWindow::default);
    w.open = true;
    w.error = None;
    match selected.as_slice() {
        [a, b, ..] => {
            w.a = Some(*a);
            w.b = Some(*b);
        }
        [a] if w.a.is_none() => w.a = Some(*a),
        [a] if w.b.is_none() && w.a != Some(*a) => w.b = Some(*a),
        _ => {}
    }
}

fn originals(world: &World) -> Originals {
    if world.get_resource::<MeshBooleanWindow>().is_none_or(|w| w.keep_originals) {
        Originals::Hide
    } else {
        Originals::Delete
    }
}

/// Do it as one undo step; a failure goes to the status bar (and the window).
fn run(world: &mut World, a: Entity, b: Entity, op: CsgOp) {
    let label = format!("Boolean ({})", op.label());
    let originals = originals(world);
    match mesh_boolean::apply(world, a, b, op, originals, None) {
        Ok(r) => {
            crate::history::commit(world, &label);
            set_status(world, format!("{label}: {} faces, {} vertices", r.faces, r.vertices));
            if let Some(mut w) = world.get_resource_mut::<MeshBooleanWindow>() {
                // The result is the next A (chain operations: pick a new B).
                w.a = Some(r.entity);
                w.b = None;
                w.error = None;
            }
        }
        Err(e) => {
            set_status(world, format!("Mesh Boolean: {e}"));
            if let Some(mut w) = world.get_resource_mut::<MeshBooleanWindow>() {
                w.error = Some(e);
            }
        }
    }
}

fn op_tip(op: CsgOp) -> &'static str {
    match op {
        CsgOp::Union => "A and B together as one mesh",
        CsgOp::Subtract => "A with B cut out of it",
        CsgOp::Intersect => "Only where A and B overlap",
    }
}

/// GameObject > ProBuilder > Boolean: the operations on the two selected
/// objects, and the window.
pub fn boolean_menu(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    ui.menu_button("Boolean", |ui| {
        let selected = world.resource::<Selection>().entities.clone();
        let pair = match selected.as_slice() {
            [a, b] => Some((*a, *b)),
            _ => None,
        };
        for op in CsgOp::ALL {
            let resp = ui
                .add_enabled(pair.is_some(), egui::Button::new(op.label()))
                .on_hover_text(format!("{} (the first selected object is A)", op_tip(op)))
                .on_disabled_hover_text("Select exactly two objects with meshes (the first selected is A)");
            if resp.clicked()
                && let Some((a, b)) = pair
            {
                s.queue(move |w| run(w, a, b, op));
            }
        }
        ui.separator();
        if ui.button("Boolean Window...").clicked() {
            s.queue(open);
        }
    });
}

/// The Mesh Boolean window (drawn while it is open).
pub fn window(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    if !world.get_resource::<MeshBooleanWindow>().is_some_and(|w| w.open) {
        return;
    }
    world.resource_scope::<MeshBooleanWindow, _>(|world, mut st| {
        let mut open = true;
        egui::Window::new("Mesh Boolean")
            .id(egui::Id::new("mesh_boolean_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                egui::Grid::new("mesh_boolean_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("A");
                    object_slot(ui, world, &mut st.a, "mesh_boolean_a");
                    ui.end_row();
                    ui.label("B");
                    object_slot(ui, world, &mut st.b, "mesh_boolean_b");
                    ui.end_row();
                    ui.label("Operation");
                    ui.horizontal(|ui| {
                        for op in CsgOp::ALL {
                            ui.selectable_value(&mut st.op, op, op.label()).on_hover_text(op_tip(op));
                        }
                    });
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut st.keep_originals, "Keep originals (hidden)")
                        .on_hover_text("Off: A and B are deleted");
                    if ui.button("Swap A and B").clicked() {
                        let st = &mut *st;
                        std::mem::swap(&mut st.a, &mut st.b);
                    }
                });
                ui.weak(op_tip(st.op));
                if let Some(e) = &st.error {
                    ui.colored_label(egui::Color32::from_rgb(235, 110, 100), e.as_str());
                }
                ui.separator();
                let alive = |e: Option<Entity>| e.filter(|e| world.get_entity(*e).is_ok());
                let ready = match (alive(st.a), alive(st.b)) {
                    (Some(a), Some(b)) if a != b => Some((a, b)),
                    _ => None,
                };
                let apply = ui
                    .add_enabled(ready.is_some(), egui::Button::new("Apply"))
                    .on_disabled_hover_text("Pick two different objects with meshes");
                if apply.clicked()
                    && let Some((a, b)) = ready
                {
                    let op = st.op;
                    s.queue(move |w| run(w, a, b, op));
                }
            });
        if !open {
            st.open = false;
        }
    });
}

/// An object field: drop an object from the Hierarchy on it, pick one with
/// the list (objects with a mesh) or take the selected one.
fn object_slot(ui: &mut egui::Ui, world: &mut World, slot: &mut Option<Entity>, id: &str) {
    let current = slot.filter(|e| world.get_entity(*e).is_ok());
    let text = match current {
        Some(e) => egui::RichText::new(format!("▣ {}", ops::entity_label(world, e))),
        None => egui::RichText::new("None (drag an object here)").weak(),
    };
    ui.horizontal(|ui| {
        let carrying = egui::DragAndDrop::has_payload_of_type::<DragEntity>(ui.ctx());
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(220.0, 20.0), egui::Sense::click_and_drag());
        // Named for the UI tree, so editor.ui_find / ui_click find it by its text.
        let label = text.text().to_string();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
        let visuals = ui.visuals();
        let stroke = if carrying && resp.contains_pointer() {
            egui::Stroke::new(1.5f32, egui::Color32::from_rgb(110, 200, 120))
        } else if resp.hovered() {
            visuals.widgets.hovered.bg_stroke
        } else {
            visuals.widgets.inactive.bg_stroke
        };
        ui.painter().rect(rect, 3.0, visuals.extreme_bg_color, stroke, egui::StrokeKind::Inside);
        let galley = egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            rect.width() - 10.0,
            egui::TextStyle::Body,
        );
        ui.painter().galley(egui::pos2(rect.left() + 5.0, rect.center().y - galley.size().y / 2.0), galley, ui.visuals().text_color());
        if let Some(dropped) = resp.dnd_release_payload::<DragEntity>() {
            *slot = Some(dropped.0);
        }
        resp.on_hover_text("Drag an object from the Hierarchy here, pick one with ☉, or use the selected one");
        egui::ComboBox::from_id_salt(id).selected_text("☉").width(36.0).show_ui(ui, |ui| {
            // (Listed only while the list is open.)
            for (e, name) in mesh_objects(world) {
                if ui.selectable_label(*slot == Some(e), name).clicked() {
                    *slot = Some(e);
                }
            }
        });
        let selected = world.resource::<Selection>().primary();
        if ui.add_enabled(selected.is_some(), egui::Button::new("Use Selection").small()).clicked() {
            *slot = selected;
        }
    });
}

/// Scene objects a Boolean can use: with a mesh, or a model.
fn mesh_objects(world: &mut World) -> Vec<(Entity, String)> {
    let mut q = world.query_filtered::<(
        Entity,
        Has<ProMesh>,
        Has<MeshPrimitive>,
        Has<Mesh3d>,
        Has<GltfModel>,
    ), (With<Name>, Without<EditorOnly>)>();
    let found: Vec<Entity> = q
        .iter(world)
        .filter(|(_, pro, primitive, mesh, model)| *pro || *primitive || *mesh || *model)
        .map(|(e, ..)| e)
        .collect();
    let mut out: Vec<(Entity, String)> = found.into_iter().map(|e| (e, ops::entity_label(world, e))).collect();
    out.sort_by(|x, y| x.1.to_lowercase().cmp(&y.1.to_lowercase()));
    out.truncate(500);
    out
}
