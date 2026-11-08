//! The Rig tab of a model's Inspector, like Unity's: Animation Type (None /
//! Generic / Humanoid), the Root node for Generic, the Avatar Definition
//! for Humanoid with a Configure… view that maps every human bone to a node
//! (green: mapped, red: a required bone is missing), Revert / Apply. The
//! settings are saved in `<model>.rig.ron` next to the model and ship with
//! the game (`editor_runtime::retarget`); edits are a draft until Apply.

use std::collections::BTreeMap;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::retarget::{self, AnimationType, AvatarSource, HumanBone, RetargetWait, Skeleton};

use super::EditorUiState;
use crate::rig_ops::{RigDraft, RigDrafts};

const GOOD: egui::Color32 = egui::Color32::from_rgb(110, 200, 120);
const ERROR: egui::Color32 = egui::Color32::from_rgb(230, 110, 110);
const UNUSED: egui::Color32 = egui::Color32::from_gray(110);

/// The human bones' groups, in the order the Configure… view lists them.
const GROUPS: &[&str] = &["Body", "Head", "Left Arm", "Right Arm", "Left Leg", "Right Leg", "Left Hand", "Right Hand"];

/// A small coloured dot (drawn, so no font glyph is needed).
fn mark(ui: &mut egui::Ui, color: egui::Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, color);
    response
}

/// The Rig tab of the model `rel` (relative to assets/; an FBX or a GLB).
pub(super) fn rig_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    let model = crate::rig_ops::source_path(world, rel);
    world.init_resource::<RigDrafts>();
    let mut draft = match world.resource::<RigDrafts>().0.get(&model).cloned() {
        Some(d) => d,
        None => match crate::rig_ops::read(world, &model) {
            Ok(saved) => RigDraft { edit: saved.clone(), saved, configure: false },
            Err(e) => {
                ui.colored_label(ERROR, e);
                return;
            }
        },
    };
    let skeleton = match retarget::model_skeleton(world, &model) {
        Ok(sk) => Some(sk),
        Err(RetargetWait::Loading(_)) => {
            ui.weak("Loading the model…");
            None
        }
        Err(RetargetWait::Failed(e)) => {
            ui.colored_label(ERROR, e);
            None
        }
    };

    egui::Grid::new(("rig_settings", &model)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label("Animation Type").on_hover_text(
            "None: the model plays no animation. Generic: clips play by node names (other models' clips where the names match). \
             Humanoid: clips play through human bones, so any humanoid's clips fit.",
        );
        egui::ComboBox::from_id_salt(("rig_type", &model)).selected_text(draft.edit.animation_type.label()).show_ui(ui, |ui| {
            for t in AnimationType::ALL {
                ui.selectable_value(&mut draft.edit.animation_type, t, t.label());
            }
        });
        ui.end_row();
        match draft.edit.animation_type {
            AnimationType::None => {}
            AnimationType::Generic => {
                ui.label("Root node").on_hover_text(
                    "The node the skeleton hangs from (e.g. the armature). Other models' clips match the node names below it, \
                     whatever it is called. Automatic: the levels where the most names match.",
                );
                root_node_combo(ui, &model, &mut draft.edit.root_node, skeleton.as_ref());
                ui.end_row();
            }
            AnimationType::Humanoid => {
                ui.label("Avatar Definition").on_hover_text("Where the map from human bones to this model's nodes comes from");
                let copying = matches!(draft.edit.avatar, AvatarSource::CopyFromOther(_));
                let text = if copying { "Copy From Other Avatar" } else { "Create From This Model" };
                egui::ComboBox::from_id_salt(("rig_avatar", &model)).selected_text(text).show_ui(ui, |ui| {
                    if ui.selectable_label(!copying, "Create From This Model").clicked() && copying {
                        draft.edit.avatar = AvatarSource::CreateFromThisModel;
                    }
                    if ui.selectable_label(copying, "Copy From Other Avatar").clicked() && !copying {
                        draft.edit.avatar = AvatarSource::CopyFromOther(String::new());
                    }
                });
                ui.end_row();
                if let AvatarSource::CopyFromOther(other) = &mut draft.edit.avatar {
                    ui.label("Source");
                    ui.add(egui::TextEdit::singleline(other).hint_text("models/other_humanoid.fbx").desired_width(220.0))
                        .on_hover_text("The model whose avatar this one uses (it must be Humanoid with an applied avatar)");
                    ui.end_row();
                }
            }
        }
    });

    match draft.edit.animation_type {
        AnimationType::None => {
            ui.weak("This model plays no animation.");
        }
        AnimationType::Generic => {
            if let Some(sk) = &skeleton {
                ui.weak(format!(
                    "{} nodes. Clips of other models play on it where the node names match below the root (\"model.fbx#clip\" in a clip field).",
                    sk.len()
                ));
            }
        }
        AnimationType::Humanoid => {
            if let Some(sk) = &skeleton {
                humanoid_section(ui, world, &model, &mut draft, sk);
            }
        }
    }

    ui.add_space(6.0);
    let changed = draft.edit != draft.saved;
    ui.horizontal(|ui| {
        if ui.add_enabled(changed, egui::Button::new("Revert")).on_hover_text("Drop the changes not applied").clicked() {
            match crate::rig_ops::read(world, &model) {
                Ok(saved) => {
                    draft.edit = saved.clone();
                    draft.saved = saved;
                }
                Err(_) => draft.edit = draft.saved.clone(),
            }
        }
        if ui.add_enabled(changed, egui::Button::new("Apply")).on_hover_text(format!("Save to {}", retarget::rig_file_of(&model))).clicked() {
            let (m, settings) = (model.clone(), draft.edit.clone());
            s.queue(move |w| {
                if let Err(e) = crate::rig_ops::apply(w, &m, &settings) {
                    crate::state::set_status(w, e);
                }
            });
            draft.saved = draft.edit.clone();
        }
        if changed {
            ui.weak("Not applied");
        }
    });
    world.resource_mut::<RigDrafts>().0.insert(model, draft);
}

fn root_node_combo(ui: &mut egui::Ui, model: &str, root: &mut String, skeleton: Option<&Skeleton>) {
    let text = if root.is_empty() { "(automatic)".to_string() } else { root.clone() };
    egui::ComboBox::from_id_salt(("rig_root", model)).selected_text(text).width(220.0).show_ui(ui, |ui| {
        ui.selectable_value(root, String::new(), "(automatic)");
        for n in skeleton.map(|sk| sk.nodes.as_slice()).unwrap_or_default() {
            ui.selectable_value(root, n.name.clone(), format!("{}{}", "  ".repeat(n.depth), n.name));
        }
    });
}

/// The avatar's state and the Configure… view.
fn humanoid_section(ui: &mut egui::Ui, world: &World, model: &str, draft: &mut RigDraft, sk: &Skeleton) {
    let bones: BTreeMap<HumanBone, String> = match crate::rig_ops::effective_avatar(world, &draft.edit, sk) {
        Ok(b) => b,
        Err(e) => {
            ui.colored_label(ERROR, e);
            return;
        }
    };
    let (nodes, missing) = retarget::resolve_avatar(sk, &bones);
    let required = HumanBone::ALL.iter().filter(|b| b.required()).count();
    let optional_mapped = nodes.keys().filter(|b| !b.required()).count();
    ui.horizontal_wrapped(|ui| {
        mark(ui, if missing.is_empty() { GOOD } else { ERROR });
        ui.label(format!("{}/{required} required bones · {optional_mapped} optional", required - missing.len()));
        if !missing.is_empty() {
            ui.colored_label(ERROR, format!("missing: {}", missing.iter().map(|b| b.label()).collect::<Vec<_>>().join(", ")));
        }
    });
    let copying = matches!(draft.edit.avatar, AvatarSource::CopyFromOther(_));
    if copying {
        ui.weak("The other model's avatar, by node names: its nodes must have the same names as this model's.");
        return;
    }
    if draft.edit.human_bones.is_empty() {
        ui.weak("Mapped from the node names (Mixamo, Blender, Unreal conventions). Configure… to check or change it.");
    }
    ui.horizontal(|ui| {
        let label = if draft.configure { "Done" } else { "Configure…" };
        if ui.button(label).on_hover_text("Map each human bone to a node of this model").clicked() {
            draft.configure = !draft.configure;
            if draft.configure && draft.edit.human_bones.is_empty() {
                draft.edit.human_bones = bones.clone();
            }
        }
        if draft.configure {
            if ui.button("Auto-map").on_hover_text("Map the bones from the node names again").clicked() {
                draft.edit.human_bones = retarget::auto_avatar(sk);
            }
            if ui.button("Clear").clicked() {
                draft.edit.human_bones.clear();
            }
        }
    });
    if !draft.configure {
        return;
    }
    let names: Vec<String> = sk.nodes.iter().map(|n| n.name.clone()).collect();
    egui::ScrollArea::vertical().max_height(380.0).id_salt(("rig_bones_scroll", model)).show(ui, |ui| {
        for group in GROUPS {
            let in_group: Vec<HumanBone> = HumanBone::ALL.iter().copied().filter(|b| b.group() == *group).collect();
            let mapped = in_group.iter().filter(|b| nodes.contains_key(*b)).count();
            let fingers = group.ends_with("Hand");
            egui::CollapsingHeader::new(format!("{group} ({mapped}/{})", in_group.len()))
                .id_salt(("rig_group", model, *group))
                .default_open(!fingers)
                .show(ui, |ui| {
                    egui::Grid::new(("rig_group_grid", model, *group)).num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
                        for bone in in_group {
                            bone_row(ui, model, bone, &mut draft.edit.human_bones, &names, &nodes);
                            ui.end_row();
                        }
                    });
                });
        }
    });
}

/// One human bone: its mark, its name and the node it maps to.
fn bone_row(
    ui: &mut egui::Ui,
    model: &str,
    bone: HumanBone,
    map: &mut BTreeMap<HumanBone, String>,
    names: &[String],
    nodes: &BTreeMap<HumanBone, usize>,
) {
    let current = map.get(&bone).cloned().unwrap_or_default();
    let (color, tip) = match (nodes.contains_key(&bone), current.is_empty(), bone.required()) {
        (true, ..) => (GOOD, "Mapped"),
        (false, false, _) => (ERROR, "This model has no node with that name"),
        (false, true, true) => (ERROR, "Required: map it to a node"),
        (false, true, false) => (UNUSED, "Optional"),
    };
    mark(ui, color).on_hover_text(tip);
    if bone.required() {
        ui.label(egui::RichText::new(bone.label()).strong());
    } else {
        ui.label(bone.label());
    }
    let mut chosen = current.clone();
    let text = if chosen.is_empty() { "(none)".to_string() } else { chosen.clone() };
    egui::ComboBox::from_id_salt(("rig_bone", model, bone)).selected_text(text).width(200.0).show_ui(ui, |ui| {
        ui.selectable_value(&mut chosen, String::new(), "(none)");
        for n in names {
            ui.selectable_value(&mut chosen, n.clone(), n.as_str());
        }
    });
    if chosen != current {
        if chosen.is_empty() {
            map.remove(&bone);
        } else {
            map.insert(bone, chosen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_human_bone_has_a_group_the_view_lists() {
        for b in HumanBone::ALL {
            assert!(GROUPS.contains(&b.group()), "{b:?} is in group {}", b.group());
        }
    }
}
