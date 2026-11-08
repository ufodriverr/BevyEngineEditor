//! Window > Scatter Brush (a dock tab, like Unity's Prefab Brush window): the
//! palette (prefabs, models and scene files dropped from the Assets panel,
//! primitives; each with a weight and an on / off box), the brush (radius,
//! density, spacing, jitter), the random transform rules, which surfaces it
//! paints on, where the objects go, and the Paint button that turns the
//! Scene-view tool on.

use bevy::prelude::*;
use bevy_egui::egui;

use super::brush::{self, EraseFilter, PaletteItem, ParentChoice, Projection, ScatterSettings, SurfaceFilter};
use crate::ui::EditorUiState;
use crate::ui::assets::AssetPayload;
use crate::ui::scene_tools::SceneTool;

pub fn scatter_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let mut settings = brush::brush(world).settings.clone();
    let last = brush::brush(world).last_result.clone();
    let painting = s.scene_tool == SceneTool::Scatter;
    let mut changed = false;
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.horizontal(|ui| {
            let paint = ui
                .add(egui::Button::new(if painting { "🎨 Painting (Esc stops)" } else { "🎨 Paint" }).selected(painting))
                .on_hover_text("Paint in the Scene view: left drag paints, Shift + drag erases, Ctrl + drag re-randomizes rotation and scale");
            if paint.clicked() {
                s.scene_tool = if painting { SceneTool::None } else { SceneTool::Scatter };
                if !painting {
                    s.open_tab(crate::ui::EditorTab::Scene);
                }
            }
        });
        ui.weak("Left drag: paint · Shift + drag: erase · Ctrl + drag: re-randomize · Each stroke is one undo step.");
        if let Some(last) = &last {
            ui.label(last);
        }
        ui.separator();
        changed |= palette_section(ui, world, s, &mut settings);
        egui::CollapsingHeader::new("Brush").default_open(true).show(ui, |ui| changed |= brush_section(ui, &mut settings));
        egui::CollapsingHeader::new("Each object").default_open(true).show(ui, |ui| changed |= object_section(ui, &mut settings));
        egui::CollapsingHeader::new("Surface").default_open(true).show(ui, |ui| changed |= surface_section(ui, world, &mut settings));
        egui::CollapsingHeader::new("Parent").default_open(true).show(ui, |ui| changed |= parent_section(ui, world, &mut settings));
    });
    if changed {
        let mut b = brush::brush(world);
        b.settings = settings;
        b.outline = None;
    }
}

fn palette_section(ui: &mut egui::Ui, world: &mut World, s: &EditorUiState, settings: &mut ScatterSettings) -> bool {
    let mut changed = false;
    ui.strong("Palette");
    let mut remove = None;
    let (_, dropped) = ui.dnd_drop_zone::<AssetPayload, ()>(egui::Frame::group(ui.style()), |ui| {
        ui.set_min_width(ui.available_width());
        if settings.palette.is_empty() {
            ui.weak("Drop prefabs, models or scene files here from the Assets panel, or add a primitive below.");
        }
        for (i, entry) in settings.palette.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                changed |= ui.checkbox(&mut entry.enabled, "").on_hover_text("Paint this one").changed();
                let kind = match &entry.item {
                    PaletteItem::Prefab(_) => "Prefab",
                    PaletteItem::Model(_) => "Model",
                    PaletteItem::Primitive(_) => "Primitive",
                };
                let r = ui.label(entry.item.label());
                r.on_hover_text(format!("{kind}: {}", entry.item.key()));
                changed |= ui
                    .add(egui::DragValue::new(&mut entry.weight).range(0.0..=100.0).speed(0.05).max_decimals(2).prefix("weight "))
                    .on_hover_text("How often it is picked, relative to the others")
                    .changed();
                if ui.small_button("✖").on_hover_text("Remove from the palette").clicked() {
                    remove = Some(i);
                }
            });
        }
    });
    if let Some(i) = remove {
        settings.palette.remove(i);
        changed = true;
    }
    if let Some(p) = dropped {
        // One of several selected files: all of them (Unity drags the selection).
        let inspected = world.get_resource::<crate::ui::inspector::InspectedAsset>().and_then(|a| a.0.clone());
        let selection = s.assets.selection(inspected.as_deref());
        let files = if selection.contains(&p.relative) { selection } else { vec![p.relative.clone()] };
        let mut refused = Vec::new();
        for f in files {
            match PaletteItem::from_asset(&f) {
                Some(item) => {
                    settings.add(item);
                    changed = true;
                }
                None => refused.push(f),
            }
        }
        if !refused.is_empty() {
            crate::state::set_status(world, format!("Not a prefab or model: {}", refused.join(", ")));
        }
    }
    ui.horizontal(|ui| {
        ui.menu_button("➕ Primitive", |ui| {
            for name in brush::PRIMITIVES {
                if let Some(item) = PaletteItem::from_primitive_name(name)
                    && ui.button(item.label()).clicked()
                {
                    settings.add(item);
                    changed = true;
                    ui.close();
                }
            }
        });
        if !settings.palette.is_empty() && ui.button("Clear").clicked() {
            settings.palette.clear();
            changed = true;
        }
    });
    changed
}

fn row(ui: &mut egui::Ui, label: &str, hover: &str, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    ui.label(label).on_hover_text(hover);
    let changed = add(ui);
    ui.end_row();
    changed
}

fn brush_section(ui: &mut egui::Ui, s: &mut ScatterSettings) -> bool {
    let mut changed = false;
    egui::Grid::new("scatter_brush_grid").num_columns(2).show(ui, |ui| {
        changed |= row(ui, "Radius", "The brush circle's radius", |ui| {
            ui.add(egui::DragValue::new(&mut s.radius).range(0.05..=500.0).speed(0.05).suffix(" m")).changed()
        });
        changed |= row(ui, "Density", "Objects per square meter: each dab fills the circle up to this; painting over a full area adds nothing", |ui| {
            ui.add(egui::DragValue::new(&mut s.density).range(0.0..=100.0).speed(0.01).max_decimals(3)).changed()
        });
        changed |= row(ui, "Min spacing", "No two objects of the group closer than this", |ui| {
            ui.add(egui::DragValue::new(&mut s.min_spacing).range(0.0..=100.0).speed(0.02).suffix(" m")).changed()
        });
        changed |= row(ui, "Jitter", "0: a regular layout, 1: random positions", |ui| ui.add(egui::Slider::new(&mut s.jitter, 0.0..=1.0)).changed());
        changed |= row(ui, "Project", "How each point finds the surface", |ui| {
            let mut c = false;
            egui::ComboBox::from_id_salt("scatter_projection").selected_text(s.projection.label()).show_ui(ui, |ui| {
                for p in Projection::ALL {
                    c |= ui.selectable_value(&mut s.projection, p, p.label()).changed();
                }
            });
            c
        });
        changed |= row(ui, "Seed", "The random numbers' start (a stroke uses seed + its number)", |ui| {
            ui.add(egui::DragValue::new(&mut s.seed).speed(1.0)).changed()
        });
    });
    changed
}

fn object_section(ui: &mut egui::Ui, s: &mut ScatterSettings) -> bool {
    let mut changed = false;
    let r = &mut s.rules;
    egui::Grid::new("scatter_object_grid").num_columns(2).show(ui, |ui| {
        changed |= row(ui, "Scale", "Uniform scale, random between the two", |ui| {
            ui.horizontal(|ui| {
                let a = ui.add(egui::DragValue::new(&mut r.scale[0]).range(0.001..=1000.0).speed(0.01).max_decimals(3)).changed();
                ui.label("to");
                let b = ui.add(egui::DragValue::new(&mut r.scale[1]).range(0.001..=1000.0).speed(0.01).max_decimals(3)).changed();
                a | b
            })
            .inner
        });
        changed |= row(ui, "Random Y rotation", "Turn each object about its up axis, within this range", |ui| {
            ui.horizontal(|ui| {
                let a = ui.checkbox(&mut r.rotate_y, "").changed();
                let b = ui.add_enabled(r.rotate_y, egui::DragValue::new(&mut r.rotate_y_range).range(0.0..=360.0).speed(1.0).suffix("°")).changed();
                a | b
            })
            .inner
        });
        changed |= row(ui, "Random tilt", "Tip each object over by up to this much, in a random direction", |ui| {
            ui.add(egui::DragValue::new(&mut r.tilt).range(0.0..=180.0).speed(0.5).suffix("°")).changed()
        });
        changed |= row(ui, "Align to surface", "0: upright, 1: standing on the surface (its normal)", |ui| {
            ui.add(egui::Slider::new(&mut r.align_to_normal, 0.0..=1.0)).changed()
        });
        changed |= row(ui, "Offset", "Along the surface normal (negative sinks objects in)", |ui| {
            ui.add(egui::DragValue::new(&mut r.offset).speed(0.01).suffix(" m")).changed()
        });
        changed |= row(ui, "Slope limit", "No objects on surfaces steeper than this", |ui| {
            ui.add(egui::DragValue::new(&mut r.slope_limit).range(0.0..=180.0).speed(0.5).suffix("°")).changed()
        });
    });
    changed
}

fn surface_section(ui: &mut egui::Ui, world: &World, s: &mut ScatterSettings) -> bool {
    let mut changed = false;
    let shown = match &s.surface {
        SurfaceFilter::AnyMesh => "Any mesh".to_string(),
        SurfaceFilter::Selected => "Selected objects".to_string(),
        SurfaceFilter::Objects(list) => format!("{} objects (set by the API)", list.len()),
        SurfaceFilter::Layers(_) => "Collision layers".to_string(),
    };
    egui::ComboBox::from_id_salt("scatter_surface").selected_text(shown).show_ui(ui, |ui| {
        if ui.selectable_label(matches!(s.surface, SurfaceFilter::AnyMesh), "Any mesh").clicked() {
            s.surface = SurfaceFilter::AnyMesh;
            changed = true;
        }
        if ui.selectable_label(matches!(s.surface, SurfaceFilter::Selected), "Selected objects").clicked() {
            s.surface = SurfaceFilter::Selected;
            changed = true;
        }
        if ui.selectable_label(matches!(s.surface, SurfaceFilter::Layers(_)), "Collision layers").clicked()
            && !matches!(s.surface, SurfaceFilter::Layers(_))
        {
            s.surface = SurfaceFilter::Layers(vec!["Default".into()]);
            changed = true;
        }
    });
    if let SurfaceFilter::Layers(chosen) = &mut s.surface {
        let layers = world.get_resource::<editor_runtime::project::GameSettings>().map(|g| g.physics.layers.clone()).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            for l in layers {
                let mut on = chosen.contains(&l);
                if ui.checkbox(&mut on, l.as_str()).changed() {
                    if on {
                        chosen.push(l);
                    } else {
                        chosen.retain(|x| *x != l);
                    }
                    changed = true;
                }
            }
        });
        ui.weak("Objects whose Collider3d is on a ticked layer (Edit > Project Settings > Physics).");
    }
    changed |= ui
        .checkbox(&mut s.on_scattered, "Paint on scattered objects")
        .on_hover_text("Off: the rays go through what the brush painted (rocks don't get rocks on top)")
        .changed();
    ui.horizontal(|ui| {
        ui.label("Erase / re-randomize").on_hover_text("What Shift + drag and Ctrl + drag act on (never hand-placed objects)");
        egui::ComboBox::from_id_salt("scatter_erase").selected_text(erase_label(s.erase)).show_ui(ui, |ui| {
            for f in [EraseFilter::Palette, EraseFilter::AnyScattered] {
                changed |= ui.selectable_value(&mut s.erase, f, erase_label(f)).changed();
            }
        });
    });
    changed
}

fn erase_label(f: EraseFilter) -> &'static str {
    match f {
        EraseFilter::Palette => "Palette objects",
        EraseFilter::AnyScattered => "Any scattered object",
    }
}

fn parent_section(ui: &mut egui::Ui, world: &World, s: &mut ScatterSettings) -> bool {
    let mut changed = false;
    let auto = s.auto_group_name();
    let shown = match &s.parent {
        ParentChoice::AutoGroup => format!("Group \"{auto}\""),
        ParentChoice::Group(_) => "Named group".to_string(),
        ParentChoice::Object(e) if world.get_entity(*e).is_ok() => format!("Under {}", crate::ops::entity_label(world, *e)),
        ParentChoice::Object(_) => "Under (deleted object)".to_string(),
        ParentChoice::SceneRoot => "Scene root".to_string(),
    };
    let selected = world.resource::<crate::state::Selection>().primary();
    egui::ComboBox::from_id_salt("scatter_parent").selected_text(shown).width(220.0).show_ui(ui, |ui| {
        if ui.selectable_label(s.parent == ParentChoice::AutoGroup, format!("Group \"{auto}\"")).clicked() {
            s.parent = ParentChoice::AutoGroup;
            changed = true;
        }
        if ui.selectable_label(matches!(s.parent, ParentChoice::Group(_)), "Named group").clicked() && !matches!(s.parent, ParentChoice::Group(_)) {
            s.parent = ParentChoice::Group(auto.clone());
            changed = true;
        }
        let label = match selected {
            Some(e) => format!("Under the selected object ({})", crate::ops::entity_label(world, e)),
            None => "Under the selected object (select one)".to_string(),
        };
        if ui.add_enabled(selected.is_some(), egui::Button::selectable(matches!(s.parent, ParentChoice::Object(_)), label)).clicked()
            && let Some(e) = selected
        {
            s.parent = ParentChoice::Object(e);
            changed = true;
        }
        if ui.selectable_label(s.parent == ParentChoice::SceneRoot, "Scene root").clicked() {
            s.parent = ParentChoice::SceneRoot;
            changed = true;
        }
    });
    if let ParentChoice::Group(name) = &mut s.parent {
        ui.horizontal(|ui| {
            ui.label("Name");
            changed |= ui.text_edit_singleline(name).on_hover_text("A root object with this name; made on the first stroke").changed();
        });
    }
    ui.weak("Groups are root objects, made on the first stroke and reused after.");
    changed
}
