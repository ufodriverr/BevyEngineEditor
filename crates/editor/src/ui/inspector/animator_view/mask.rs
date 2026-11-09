//! The Inspector page of an Avatar Mask file (`*.mask.ron`, Unity's Avatar
//! Mask): its model, and that model's nodes as a tree with a tick box each.
//! Ticking a bone ticks everything under it (as in Unity); the ticked bones
//! are the ones an Animator layer using the mask drives. Each click is one
//! undo step.

use std::collections::HashSet;

use bevy::prelude::*;
use bevy_egui::egui;

use crate::animator_ops::mask::{self, BoneRow};

/// The bones folded in the tree (egui memory, per mask file).
fn folded_id(rel: &str) -> egui::Id {
    egui::Id::new(("avatar_mask_folded", rel))
}

pub(crate) fn mask_editor(ui: &mut egui::Ui, world: &mut World, rel: &str) {
    ui.label(egui::RichText::new("Avatar Mask").strong())
        .on_hover_text("Unity's Avatar Mask: the bones an Animator layer drives (pick it in the Animator window's Layers panel)");
    let Some(mut m) = mask::current(world, rel) else {
        match mask::load_error(world, rel) {
            Some(err) => ui.colored_label(super::ERROR, format!("Can't read it: {err}")),
            None => ui.weak("Loading…"),
        };
        return;
    };
    // The model whose bones it shows.
    let models: Vec<String> = crate::animator_ops::all_models(world).iter().map(|m| m.path.clone()).collect();
    let mut new_model: Option<String> = None;
    ui.horizontal(|ui| {
        ui.label("Model").on_hover_text("The model whose bones the tree lists (the mask works on any model with the same bone names)");
        let text = if m.model.is_empty() { "(pick a model)".to_string() } else { m.model.clone() };
        egui::ComboBox::from_id_salt(("mask_model", rel)).selected_text(text).width(220.0).show_ui(ui, |ui| {
            for path in &models {
                if ui.selectable_label(m.model == *path, path.as_str()).clicked() && m.model != *path {
                    new_model = Some(path.clone());
                }
            }
        });
    });
    if let Some(model) = new_model {
        m.model = model;
        save(world, rel, m, "Set Mask Model");
        return;
    }
    if m.model.is_empty() {
        ui.weak("Pick the model whose bones to tick.");
        return;
    }
    let rows = match mask::cached_bones(world, &m.model) {
        Ok(rows) => rows,
        Err(e) => {
            ui.colored_label(super::WARNING, e);
            return;
        }
    };
    let all = mask::paths(&rows);
    let included = rows.iter().filter(|r| m.includes(&r.path)).count();
    ui.horizontal(|ui| {
        ui.weak(format!("{included} of {} nodes", rows.len()));
        if ui.small_button("All").on_hover_text("Tick every node").clicked() {
            m.bones = all.clone();
            let m = m.clone();
            save(world, rel, m, "Edit Avatar Mask");
        } else if ui.small_button("None").on_hover_text("Untick every node").clicked() {
            m.bones.clear();
            let m = m.clone();
            save(world, rel, m, "Edit Avatar Mask");
        }
    });
    let mut folded: HashSet<String> = ui.data_mut(|d| d.get_temp::<HashSet<String>>(folded_id(rel))).unwrap_or_default();
    let mut toggle: Option<(String, bool)> = None;
    let mut fold: Option<String> = None;
    egui::ScrollArea::vertical().id_salt(("mask_tree", rel)).max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
        for row in visible(&rows, &folded) {
            ui.horizontal(|ui| {
                ui.add_space(row.depth as f32 * 14.0);
                if row.has_children {
                    let sign = if folded.contains(&row.path) { "+" } else { "-" };
                    if ui.small_button(sign).on_hover_text("Fold / unfold").clicked() {
                        fold = Some(row.path.clone());
                    }
                } else {
                    ui.add_space(18.0);
                }
                let mut on = m.includes(&row.path);
                let r = ui.checkbox(&mut on, row.name.as_str()).on_hover_text(row.path.as_str());
                if r.clicked() {
                    toggle = Some((row.path.clone(), on));
                }
            });
        }
    });
    if let Some(path) = fold {
        if !folded.remove(&path) {
            folded.insert(path);
        }
    }
    ui.data_mut(|d| d.insert_temp(folded_id(rel), folded));
    if let Some((path, on)) = toggle {
        m.set_subtree(&path, on, &all);
        save(world, rel, m, if on { "Tick Bones" } else { "Untick Bones" });
    }
}

/// The rows not under a folded one.
fn visible<'a>(rows: &'a [BoneRow], folded: &HashSet<String>) -> Vec<&'a BoneRow> {
    rows.iter().filter(|r| !folded.iter().any(|f| r.path.starts_with(&format!("{f}/")))).collect()
}

fn save(world: &mut World, rel: &str, m: editor_runtime::animator::AvatarMask, label: &str) {
    if let Err(e) = mask::save(world, rel, m, label) {
        crate::state::set_status(world, e);
    }
}
