//! The Shader Graph window's side panels: the Blackboard (properties), the
//! Graph Inspector (node / property / wire settings, Graph Settings) with the
//! Main Preview, and the Generated Code view.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_shaders::graph::nodes::{self, PortDefault};
use editor_shaders::graph::{GraphOp, GraphProperty, Lighting, PropertyType, ShaderGraph, SurfaceType, codegen};

use super::canvas::{PropertyPayload, input_dims, type_color};
use super::{Edit, InspectorPage, Selected, ShaderGraphWindow, Shown};

/// The Blackboard (left). Returns where each property row was drawn.
pub(super) fn blackboard(
    ui: &mut egui::Ui,
    _world: &mut World,
    win: &mut ShaderGraphWindow,
    shown: &Shown,
    edits: &mut Vec<Edit>,
) -> Vec<(String, egui::Rect)> {
    let mut rows = Vec::new();
    egui::Panel::left("shader_graph_blackboard").resizable(true).default_size(200.0).size_range(140.0..=360.0).show_inside(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Blackboard").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button("+", |ui| {
                    for kind in PropertyType::ALL {
                        if ui.button(kind.name()).clicked() {
                            edits.push(Edit::Ops(vec![GraphOp::AddProperty {
                                name: kind.name().to_string(),
                                reference: None,
                                kind,
                                default: None,
                                texture: None,
                            }]));
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("Add a property: a value each object sets on its ShaderMaterial");
            });
        });
        ui.weak("Exposed properties. Drag one onto the graph.");
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("shader_graph_blackboard_scroll").show(ui, |ui| {
            let count = shown.graph.properties.len();
            for (k, p) in shown.graph.properties.iter().enumerate() {
                let item = Selected::Property(p.reference.clone());
                let selected = win.selection.contains(&item);
                let renaming = win.renaming.as_ref().is_some_and(|(r, _)| *r == p.reference);
                if renaming {
                    if let Some((reference, text)) = win.renaming.as_mut() {
                        let r = ui.text_edit_singleline(text);
                        if r.lost_focus() {
                            if !ui.input(|i| i.key_pressed(egui::Key::Escape)) && text.trim() != p.name {
                                edits.push(Edit::Ops(vec![rename(reference, text)]));
                            }
                            win.renaming = None;
                        } else if !r.has_focus() {
                            r.request_focus();
                        }
                    }
                    continue;
                }
                let dims = p.kind.dims();
                let label = egui::RichText::new(format!("{}   {}", p.name, p.kind.name())).color(if selected { egui::Color32::WHITE } else { type_color(dims) });
                let id = ui.id().with(("sg_property", &p.reference));
                let inner = ui.dnd_drag_source(id, PropertyPayload(p.reference.clone()), |ui| ui.selectable_label(selected, label));
                let r = inner.inner;
                rows.push((p.reference.clone(), r.rect));
                if r.clicked() {
                    edits.push(Edit::Select(vec![item.clone()]));
                }
                if r.double_clicked() {
                    win.renaming = Some((p.reference.clone(), p.name.clone()));
                }
                r.on_hover_text(format!("{} ({}): drag it onto the graph", p.reference, p.kind.name())).context_menu(|ui| {
                    if ui.button("Rename").clicked() {
                        win.renaming = Some((p.reference.clone(), p.name.clone()));
                        ui.close();
                    }
                    if ui.add_enabled(k > 0, egui::Button::new("Move Up")).clicked() {
                        edits.push(Edit::Ops(vec![GraphOp::MoveProperty { reference: p.reference.clone(), index: k - 1 }]));
                        ui.close();
                    }
                    if ui.add_enabled(k + 1 < count, egui::Button::new("Move Down")).clicked() {
                        edits.push(Edit::Ops(vec![GraphOp::MoveProperty { reference: p.reference.clone(), index: k + 1 }]));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Delete").on_hover_text("Its Property nodes go too").clicked() {
                        edits.push(Edit::Ops(vec![GraphOp::RemoveProperty { reference: p.reference.clone() }]));
                        ui.close();
                    }
                });
            }
            if count == 0 {
                ui.weak("No properties yet: + adds one.");
            }
        });
    });
    rows
}

fn rename(reference: &str, text: &str) -> GraphOp {
    GraphOp::SetProperty {
        reference: reference.to_string(),
        name: Some(text.trim().to_string()),
        new_reference: None,
        kind: None,
        default: None,
        texture: None,
    }
}

/// The Graph Inspector and the Main Preview (right).
pub(super) fn inspector(ui: &mut egui::Ui, world: &mut World, win: &mut ShaderGraphWindow, shown: &Shown, edits: &mut Vec<Edit>) {
    egui::Panel::right("shader_graph_inspector").resizable(true).default_size(270.0).size_range(200.0..=460.0).show_inside(ui, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut win.page, InspectorPage::Node, "Node Settings");
            ui.selectable_value(&mut win.page, InspectorPage::Graph, "Graph Settings");
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, true]).max_height((ui.available_height() - 300.0).max(160.0)).id_salt("shader_graph_inspector_scroll").show(
            ui,
            |ui| match win.page {
                InspectorPage::Graph => graph_settings(ui, &shown.graph, edits),
                InspectorPage::Node => match win.selection.last() {
                    Some(Selected::Node(id)) => match shown.graph.node(id) {
                        Some(node) => node_settings(ui, shown, node, edits),
                        None => {
                            ui.weak("Nothing selected.");
                        }
                    },
                    Some(Selected::Property(r)) => match shown.graph.property(r) {
                        Some(p) => property_settings(ui, &shown.graph, p, edits),
                        None => {
                            ui.weak("Nothing selected.");
                        }
                    },
                    Some(Selected::Edge { to, to_port }) => {
                        if let Some(e) = shown.graph.edge_into(to, to_port) {
                            ui.label(egui::RichText::new("Wire").strong());
                            ui.label(format!("{}.{}  ->  {}.{}", e.from, e.from_port, e.to, e.to_port));
                            if ui.button("Delete Wire").clicked() {
                                edits.push(Edit::Ops(vec![GraphOp::Disconnect { node: to.clone(), port: to_port.clone() }]));
                                edits.push(Edit::Select(Vec::new()));
                            }
                        }
                    }
                    None => {
                        ui.weak("Select a node, a wire or a property to see its settings here.");
                        ui.add_space(6.0);
                        ui.weak("Right-click the graph or press Space to create a node; drag between ports to wire them.");
                    }
                },
            },
        );
        ui.separator();
        ui.label(egui::RichText::new("Main Preview").strong()).on_hover_text("The graph on a sphere or cube, with the properties' defaults (drag to turn it)");
        crate::asset_preview::preview_ui(ui, world, crate::asset_preview::PreviewKind::Shader(shown.rel.clone()));
    });
}

fn graph_settings(ui: &mut egui::Ui, graph: &ShaderGraph, edits: &mut Vec<Edit>) {
    let s = graph.settings;
    let settings = |surface, lighting, two_sided, alpha_clip| GraphOp::SetSettings { surface, lighting, two_sided, alpha_clip };
    egui::Grid::new("shader_graph_settings").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label("Surface Type").on_hover_text("Transparent: Alpha makes it see-through (blended)");
        let mut surface = s.surface;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut surface, SurfaceType::Opaque, "Opaque");
            ui.selectable_value(&mut surface, SurfaceType::Transparent, "Transparent");
        });
        if surface != s.surface {
            edits.push(Edit::Ops(vec![settings(Some(surface), None, None, None)]));
        }
        ui.end_row();
        ui.label("Lighting").on_hover_text("Lit: Bevy's PBR lighting and shadows. Unlit: the color as it is (plus fog)");
        let mut lighting = s.lighting;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut lighting, Lighting::Lit, "Lit");
            ui.selectable_value(&mut lighting, Lighting::Unlit, "Unlit");
        });
        if lighting != s.lighting {
            edits.push(Edit::Ops(vec![settings(None, Some(lighting), None, None)]));
        }
        ui.end_row();
        ui.label("Two Sided").on_hover_text("Draw the back faces too (planes, leaves, the inside of spheres)");
        let mut two = s.two_sided;
        if ui.checkbox(&mut two, "").changed() {
            edits.push(Edit::Ops(vec![settings(None, None, Some(two), None)]));
        }
        ui.end_row();
        ui.label("Alpha Clipping").on_hover_text("Pixels with Alpha below Alpha Clip Threshold are not drawn (cut-outs)");
        let mut clip = s.alpha_clip;
        if ui.checkbox(&mut clip, "").changed() {
            edits.push(Edit::Ops(vec![settings(None, None, None, Some(clip))]));
        }
        ui.end_row();
    });
    ui.add_space(8.0);
    ui.weak("These replace the ShaderMaterial's transparent / unlit / double_sided switches on every object using the graph.");
}

fn node_settings(ui: &mut egui::Ui, shown: &Shown, node: &editor_shaders::graph::GraphNode, edits: &mut Vec<Edit>) {
    let Some(def) = node.def() else {
        ui.colored_label(egui::Color32::from_rgb(230, 110, 110), format!("Unknown node kind '{}'", node.kind));
        return;
    };
    let graph = &shown.graph;
    ui.label(egui::RichText::new(def.name).strong().size(15.0));
    ui.weak(format!("{} · {}", def.category.name(), node.id));
    ui.label(def.description);
    ui.separator();
    for o in def.options {
        let current = node.option(o.id);
        ui.horizontal(|ui| {
            ui.label(o.label);
            if o.id == "property" {
                egui::ComboBox::from_id_salt(("sg_inspector_property", &node.id)).selected_text(current.clone()).show_ui(ui, |ui| {
                    for p in &graph.properties {
                        if ui.selectable_label(current == p.reference, format!("{} ({})", p.name, p.reference)).clicked() && current != p.reference {
                            edits.push(Edit::Ops(vec![GraphOp::SetOption { node: node.id.clone(), option: o.id.into(), value: p.reference.clone() }]));
                        }
                    }
                });
            } else if o.choices.is_empty() {
                let id = ui.id().with(("sg_inspector_option", &node.id, o.id));
                let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| current.clone());
                let r = ui.text_edit_singleline(&mut text);
                if r.changed() {
                    ui.data_mut(|d| d.insert_temp(id, text.clone()));
                }
                if r.lost_focus() {
                    ui.data_mut(|d| d.remove::<String>(id));
                    if text.trim() != current {
                        edits.push(Edit::Ops(vec![GraphOp::SetOption { node: node.id.clone(), option: o.id.into(), value: text.trim().to_string() }]));
                    }
                }
            } else {
                for c in o.choices {
                    if ui.selectable_label(current == *c, *c).clicked() && current != *c {
                        edits.push(Edit::Ops(vec![GraphOp::SetOption { node: node.id.clone(), option: o.id.into(), value: c.to_string() }]));
                    }
                }
            }
        });
    }
    if !def.inputs.is_empty() {
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Inputs").strong());
    }
    egui::Grid::new(("sg_inspector_inputs", &node.id)).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        for p in def.inputs {
            let dims = input_dims(&shown.types, node, p);
            ui.label(egui::RichText::new(p.label).color(type_color(dims))).on_hover_text(format!("{} ({})", p.id, nodes::type_name(dims)));
            match graph.edge_into(&node.id, p.id) {
                Some(e) => {
                    ui.horizontal(|ui| {
                        ui.weak(format!("from {}.{}", e.from, e.from_port));
                        if ui.small_button("x").on_hover_text("Disconnect").clicked() {
                            edits.push(Edit::Ops(vec![GraphOp::Disconnect { node: node.id.clone(), port: p.id.to_string() }]));
                        }
                    });
                }
                None => match p.default {
                    PortDefault::Value(_) => {
                        let mut v = codegen::inline_value(node, p);
                        let key = format!("value:{}:{}", node.id, p.id);
                        let set = |v: [f32; 4]| GraphOp::SetValue { node: node.id.clone(), port: p.id.to_string(), value: v };
                        ui.horizontal(|ui| {
                            if p.color {
                                let mut c = [v[0], v[1], v[2], if dims >= 4 { v[3] } else { 1.0 }].map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8);
                                if ui.color_edit_button_srgba_unmultiplied(&mut c).changed() {
                                    edits.push(Edit::Ongoing(set(c.map(|x| x as f32 / 255.0)), key.clone()));
                                }
                            } else {
                                // (A drag on one field is one undo step: its edits share a key.)
                                for k in 0..dims.clamp(1, 4) as usize {
                                    let r = ui.add(egui::DragValue::new(&mut v[k]).speed(0.01).max_decimals(3));
                                    if r.changed() {
                                        edits.push(Edit::Ongoing(set(v), key.clone()));
                                    }
                                    if r.drag_stopped() || r.lost_focus() {
                                        edits.push(Edit::EndOngoing);
                                    }
                                }
                            }
                        });
                    }
                    PortDefault::Input(expr, _) => {
                        ui.weak(format!("the mesh's {}", expr.trim_start_matches("i.").replace('_', " ")));
                    }
                    PortDefault::None => {
                        ui.weak("the object's texture");
                    }
                },
            }
            ui.end_row();
        }
    });
    if def.kind == "SampleTexture2D" {
        ui.add_space(6.0);
        ui.weak("Samples the Texture2D property wired into Texture (up to 4 per graph: the ShaderMaterial's texture, texture_2, texture_3, texture_4); without a wire, the object's texture.");
    }
}

fn property_settings(ui: &mut egui::Ui, graph: &ShaderGraph, p: &GraphProperty, edits: &mut Vec<Edit>) {
    let set = |kind: Option<PropertyType>, default: Option<[f32; 4]>, texture: Option<String>| GraphOp::SetProperty {
        reference: p.reference.clone(),
        name: None,
        new_reference: None,
        kind,
        default,
        texture,
    };
    ui.label(egui::RichText::new(&p.name).strong().size(15.0));
    ui.weak("A value each object sets on its ShaderMaterial (Inspector).");
    ui.separator();
    let slot = codegen::allocate_slots(&graph.properties)
        .ok()
        .and_then(|s| s.into_iter().find(|s| s.reference == p.reference))
        .map(|s| s.slot.field());
    egui::Grid::new(("sg_property", &p.reference)).num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
        ui.label("Name");
        let id = ui.id().with(("sg_property_name", &p.reference));
        let mut name = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| p.name.clone());
        let r = ui.text_edit_singleline(&mut name);
        if r.changed() {
            ui.data_mut(|d| d.insert_temp(id, name.clone()));
        }
        if r.lost_focus() {
            ui.data_mut(|d| d.remove::<String>(id));
            if name.trim() != p.name && !name.trim().is_empty() {
                edits.push(Edit::Ops(vec![rename(&p.reference, &name)]));
            }
        }
        ui.end_row();
        ui.label("Reference").on_hover_text("What Property nodes and the API call it (Unity's Reference)");
        let id = ui.id().with(("sg_property_ref", &p.reference));
        let mut reference = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| p.reference.clone());
        let r = ui.text_edit_singleline(&mut reference);
        if r.changed() {
            ui.data_mut(|d| d.insert_temp(id, reference.clone()));
        }
        if r.lost_focus() {
            ui.data_mut(|d| d.remove::<String>(id));
            if reference.trim() != p.reference && !reference.trim().is_empty() {
                edits.push(Edit::Ops(vec![GraphOp::SetProperty {
                    reference: p.reference.clone(),
                    name: None,
                    new_reference: Some(reference.trim().to_string()),
                    kind: None,
                    default: None,
                    texture: None,
                }]));
                edits.push(Edit::Select(vec![Selected::Property(reference.trim().to_string())]));
            }
        }
        ui.end_row();
        ui.label("Type");
        egui::ComboBox::from_id_salt(("sg_property_type", &p.reference)).selected_text(p.kind.name()).show_ui(ui, |ui| {
            for kind in PropertyType::ALL {
                if ui.selectable_label(kind.name() == p.kind.name(), kind.name()).clicked() && kind.name() != p.kind.name() {
                    edits.push(Edit::Ops(vec![set(Some(kind), None, None)]));
                }
            }
        });
        ui.end_row();
        if let PropertyType::Range { min, max } = p.kind {
            let (mut lo, mut hi) = (min, max);
            ui.label("Min / Max");
            ui.horizontal(|ui| {
                let a = ui.add(egui::DragValue::new(&mut lo).speed(0.05));
                let b = ui.add(egui::DragValue::new(&mut hi).speed(0.05));
                if (a.changed() || b.changed()) && hi > lo {
                    edits.push(Edit::Ongoing(set(Some(PropertyType::Range { min: lo, max: hi }), None, None), format!("range:{}", p.reference)));
                }
                if a.drag_stopped() || b.drag_stopped() || a.lost_focus() || b.lost_focus() {
                    edits.push(Edit::EndOngoing);
                }
            });
            ui.end_row();
        }
        ui.label("Default");
        let key = format!("default:{}", p.reference);
        let mut v = p.default;
        match p.kind {
            PropertyType::Color => {
                let mut c = v.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8);
                if ui.color_edit_button_srgba_unmultiplied(&mut c).changed() {
                    edits.push(Edit::Ongoing(set(None, Some(c.map(|x| x as f32 / 255.0)), None), key));
                }
            }
            PropertyType::Range { min, max } => {
                let r = ui.add(egui::Slider::new(&mut v[0], min..=max));
                if r.changed() {
                    edits.push(Edit::Ongoing(set(None, Some(v), None), key));
                }
                if r.drag_stopped() || r.lost_focus() {
                    edits.push(Edit::EndOngoing);
                }
            }
            PropertyType::Boolean => {
                let mut on = v[0] > 0.5;
                if ui.checkbox(&mut on, "").changed() {
                    edits.push(Edit::Ops(vec![set(None, Some([if on { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0]), None)]));
                }
            }
            PropertyType::Texture2D => {
                let id = ui.id().with(("sg_property_texture", &p.reference));
                let mut path = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| p.texture.clone());
                let r = ui.add(egui::TextEdit::singleline(&mut path).hint_text("textures/x.png"));
                if r.changed() {
                    ui.data_mut(|d| d.insert_temp(id, path.clone()));
                }
                if r.lost_focus() {
                    ui.data_mut(|d| d.remove::<String>(id));
                    if path.trim() != p.texture {
                        edits.push(Edit::Ops(vec![set(None, None, Some(path.trim().to_string()))]));
                    }
                }
            }
            kind => {
                ui.horizontal(|ui| {
                    for k in 0..kind.dims() as usize {
                        let r = ui.add(egui::DragValue::new(&mut v[k]).speed(0.01).max_decimals(3));
                        if r.changed() {
                            edits.push(Edit::Ongoing(set(None, Some(v), None), key.clone()));
                        }
                        if r.drag_stopped() || r.lost_focus() {
                            edits.push(Edit::EndOngoing);
                        }
                    }
                });
            }
        }
        ui.end_row();
        ui.label("Slot").on_hover_text("Where the value lives on the ShaderMaterial (its Inspector shows it by this property's name)");
        ui.weak(slot.unwrap_or_else(|| "doesn't fit".into()));
        ui.end_row();
    });
    ui.add_space(6.0);
    ui.weak("Save to give objects using the graph a new property or default.");
}

/// The generated WGSL (bottom), the problem line marked.
pub(super) fn code(ui: &mut egui::Ui, shown: &Shown) {
    egui::Panel::bottom("shader_graph_code").resizable(true).default_size(220.0).size_range(80.0..=600.0).show_inside(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Generated WGSL").strong());
            ui.weak("(read-only: what the graph becomes; one `let` per node output)");
            if let Some(code) = &shown.wgsl
                && ui.small_button("Copy").clicked()
            {
                ui.ctx().copy_text(code.clone());
            }
        });
        egui::ScrollArea::both().auto_shrink([false, false]).id_salt("shader_graph_code_scroll").show(ui, |ui| match &shown.wgsl {
            Some(code) => {
                let tokens = crate::ui::highlight::tokenize_text(code, crate::source_index::Lang::Wgsl);
                let marks: Vec<(std::ops::Range<usize>, egui::Color32)> = shown
                    .error_line
                    .and_then(|line| {
                        let start: usize = code.split('\n').take(line.saturating_sub(1) as usize).map(|l| l.len() + 1).sum();
                        let len = code.split('\n').nth(line.saturating_sub(1) as usize)?.len();
                        Some(vec![(start..start + len, egui::Color32::from_rgba_unmultiplied(200, 50, 40, 90))])
                    })
                    .unwrap_or_default();
                let job = crate::ui::highlight::layout_job(code, &tokens, &egui::FontId::monospace(12.0), &marks);
                ui.label(job);
            }
            None => {
                ui.weak(shown.error.as_ref().map_or("No code (the graph has a problem).".to_string(), |(m, _)| format!("No code: {m}")));
            }
        });
    });
}
