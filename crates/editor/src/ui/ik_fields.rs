//! Animation Rigging in the Inspector (`editor_runtime::ik`):
//!
//! - bone fields (`#[reflect(@AssetField::Bone)]`): a dropdown of the
//!   model's bone paths with a search, the bone's name shown, its path on
//!   hover; a path the model lacks shows in red;
//! - above each IK component's fields: whether it is set up (or what is
//!   missing) and its Auto buttons: fill a limb or a chain up from the tip,
//!   a look-at's spine-neck-head from the head, detect a creature's legs,
//!   create a target at the tip, measure a look-at's aim axis.

use std::any::TypeId;
use std::sync::Arc;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::ik::{self, ChainIk, FootPlacement, IkKind, LookAtIk, TwoBoneIk};

use super::EditorUiState;
use crate::history::History;

/// The inspected object's model's bone paths (set by [`begin`]).
const BONES_ID: &str = "ik_fields_bone_paths";

/// Before the Inspector draws: the bones of the inspected object's model,
/// when it has an IK component (bone fields list them).
pub(super) fn begin(ctx: &egui::Context, world: &mut World) {
    let inspected = world.resource::<crate::state::Selection>().primary().filter(|e| world.get_entity(*e).is_ok());
    let paths: Vec<String> = match inspected {
        Some(e) if !ik::kinds_on(world, e).is_empty() => ik::bones::model_of(world, e)
            .map(|m| ik::bones::bone_paths(world, m).into_iter().map(|(p, _)| p).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(BONES_ID), Arc::new(paths)));
}

fn bone_list(ctx: &egui::Context) -> Arc<Vec<String>> {
    ctx.data(|d| d.get_temp::<Arc<Vec<String>>>(egui::Id::new(BONES_ID))).unwrap_or_default()
}

/// A reflected `String` field marked `AssetField::Bone`.
pub(super) fn bone_field(ui: &mut egui::Ui, value: &mut String, id: egui::Id) -> bool {
    let bones = bone_list(ui.ctx());
    if bones.is_empty() {
        // No model (or not loaded): the path as text.
        return ui.add(egui::TextEdit::singleline(value).hint_text("Armature/Hips/...")).changed();
    }
    let known = value.is_empty() || bones.iter().any(|b| b.as_str() == value.as_str());
    let shown = if value.is_empty() {
        egui::RichText::new("None (Bone)").weak()
    } else if known {
        egui::RichText::new(ik::bones::bone_name(value))
    } else {
        egui::RichText::new(format!("{} (missing)", ik::bones::bone_name(value))).color(ui.visuals().error_fg_color)
    };
    let search_id = id.with("bone_search");
    let mut search: String = ui.ctx().data(|d| d.get_temp(search_id)).unwrap_or_default();
    let mut changed = false;
    let combo = egui::ComboBox::from_id_salt(id.with("bone")).selected_text(shown).width(180.0).height(320.0).show_ui(ui, |ui| {
        ui.add(egui::TextEdit::singleline(&mut search).hint_text("Search bones").desired_width(260.0));
        let needle = search.to_lowercase();
        if ui.selectable_label(value.is_empty(), "None").clicked() && !value.is_empty() {
            value.clear();
            changed = true;
        }
        for b in bones.iter().filter(|b| needle.is_empty() || b.to_lowercase().contains(&needle)).take(400) {
            let depth = b.matches('/').count();
            let label = format!("{}{}", "  ".repeat(depth.min(12)), ik::bones::bone_name(b));
            let selected = b.as_str() == value.as_str();
            if ui.selectable_label(selected, label).on_hover_text(b.as_str()).clicked() && !selected {
                *value = b.clone();
                changed = true;
            }
        }
    });
    if !value.is_empty() {
        combo.response.on_hover_text(value.as_str());
    }
    ui.ctx().data_mut(|d| d.insert_temp(search_id, search));
    changed
}

/// The same field, read-only.
pub(super) fn bone_text(value: &str) -> String {
    if value.is_empty() { "None (Bone)".into() } else { ik::bones::bone_name(value).to_string() }
}

/// Which IK component a card shows.
fn kind_of(t: TypeId) -> Option<IkKind> {
    if t == TypeId::of::<TwoBoneIk>() {
        Some(IkKind::TwoBone)
    } else if t == TypeId::of::<ChainIk>() {
        Some(IkKind::Chain)
    } else if t == TypeId::of::<LookAtIk>() {
        Some(IkKind::LookAt)
    } else if t == TypeId::of::<FootPlacement>() {
        Some(IkKind::FootPlacement)
    } else {
        None
    }
}

/// What a constraint's state says: its problem, or a short summary.
fn status(world: &World, e: Entity, kind: IkKind) -> Result<String, String> {
    let (problem, summary) = match kind {
        IkKind::TwoBone => {
            let Some(s) = world.get::<ik::TwoBoneIkState>(e) else { return Ok("Setting up...".into()) };
            (s.binding.problem.clone(), describe_binding(&s.binding))
        }
        IkKind::Chain => {
            let Some(s) = world.get::<ik::ChainIkState>(e) else { return Ok("Setting up...".into()) };
            (s.binding.problem.clone(), describe_binding(&s.binding))
        }
        IkKind::LookAt => {
            let Some(s) = world.get::<ik::LookAtIkState>(e) else { return Ok("Setting up...".into()) };
            (s.binding.problem.clone(), describe_binding(&s.binding))
        }
        IkKind::FootPlacement => {
            let Some(s) = world.get::<ik::FootPlacementState>(e) else { return Ok("Setting up...".into()) };
            let planted = s.legs.iter().filter(|l| l.planted).count();
            (s.problem.clone(), format!("{} legs, {planted} on the ground, pelvis {:+.3}", s.legs.len(), s.pelvis_offset))
        }
    };
    match problem {
        Some(p) => Err(p),
        None => Ok(summary),
    }
}

fn describe_binding(b: &ik::IkBinding) -> String {
    let target = match (b.target_name.trim().is_empty(), b.target) {
        (true, _) => "no target".to_string(),
        (false, Some(_)) => format!("target '{}'", b.target_name.trim()),
        (false, None) => format!("no object named '{}'", b.target_name.trim()),
    };
    match b.reach_error() {
        Some(err) => format!("{} bones, {target}, {err:.4} from it", b.chain.len()),
        None => format!("{} bones, {target}", b.chain.len()),
    }
}

/// Above an IK component's fields: its status and Auto buttons. Returns
/// true when it changed the component (an undo step is requested).
pub(super) fn card_tools(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, t: TypeId) -> bool {
    let Some(kind) = kind_of(t) else { return false };
    match status(world, e, kind) {
        Ok(text) => {
            ui.weak(text);
        }
        Err(problem) => {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }
    }
    let mut changed: Option<String> = None;
    ui.horizontal_wrapped(|ui| match kind {
        IkKind::TwoBone => {
            if ui.button("Auto from tip").on_hover_text("Fill Mid and Root with the tip bone's parent and grandparent").clicked() {
                match crate::ik_editor::auto_two_bone(world, e) {
                    Ok(()) => changed = Some("Auto Two Bone IK".into()),
                    Err(err) => warn!("Two Bone IK: {err}"),
                }
            }
            target_button(ui, s, e);
        }
        IkKind::Chain => {
            let id = egui::Id::new(("ik_chain_length", e));
            let mut length: usize = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(3);
            if ui.button("Auto root").on_hover_text("Set Root this many bones above the tip").clicked() {
                match crate::ik_editor::auto_chain_root(world, e, length) {
                    Ok(()) => changed = Some("Auto Chain IK".into()),
                    Err(err) => warn!("Chain IK: {err}"),
                }
            }
            ui.add(egui::DragValue::new(&mut length).range(1..=64).suffix(" bones"));
            ui.ctx().data_mut(|d| d.insert_temp(id, length));
            target_button(ui, s, e);
        }
        IkKind::LookAt => {
            if ui.button("Auto from head").on_hover_text("Spine, neck and head from the last bone listed (or a bone named Head)").clicked() {
                match crate::ik_editor::auto_look_at(world, e, 3) {
                    Ok(()) => changed = Some("Auto Look At".into()),
                    Err(err) => warn!("Look At: {err}"),
                }
            }
            if ui.button("Aim axis from target").on_hover_text("Put the target where the head looks in the animation, then press: the head's axis that points at it").clicked() {
                match crate::ik_editor::aim_axis_from_target(world, e) {
                    Ok(()) => changed = Some("Look At aim axis".into()),
                    Err(err) => warn!("Look At: {err}"),
                }
            }
            target_button(ui, s, e);
        }
        IkKind::FootPlacement => {
            if ui.button("Detect legs").on_hover_text("One leg per bone named like a foot or paw (thigh and knee above it); the pelvis is their common parent").clicked() {
                match crate::ik_editor::detect_legs(world, e) {
                    Ok(_) => changed = Some("Detect legs".into()),
                    Err(err) => warn!("Foot Placement: {err}"),
                }
            }
        }
    });
    match changed {
        Some(label) => {
            world.resource_mut::<History>().request_commit(label);
            true
        }
        None => false,
    }
}

/// GameObject > Animation Rigging > IK Target for this constraint: an empty
/// at its tip, set as its target.
fn target_button(ui: &mut egui::Ui, s: &mut EditorUiState, e: Entity) {
    if ui.button("Create target").on_hover_text("An empty object at the tip, set as the target (when none is set)").clicked() {
        s.queue(move |w| {
            if let Some(target) = crate::ik_editor::create_target(w, e) {
                w.resource_mut::<crate::state::Selection>().set(target);
                crate::history::commit(w, "Create IK Target");
            }
        });
    }
}
