//! The Shader Graph window's canvas: the grid, nodes with their ports and
//! inline values, wires, pan / zoom, selection, wiring, the Create Node menu.

use std::collections::HashMap;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_shaders::graph::codegen::{self, NodeTypes};
use editor_shaders::graph::nodes::{self, Category, NodeDef, OptionDef, OutputDef, PortDef, PortDefault, PortType};
use editor_shaders::graph::{GraphEdge, GraphNode, GraphOp, Lighting, OUTPUT_ID, PropertyType, ShaderGraph, SurfaceType};

use super::previews::{self, PreviewView};
use super::{CreateMenu, Drawn, DrawnPort, Edit, Gesture, Selected, ShaderGraphWindow, Shown, View};

const BACKGROUND: egui::Color32 = egui::Color32::from_gray(32);
const GRID: egui::Color32 = egui::Color32::from_gray(38);
const GRID_MAJOR: egui::Color32 = egui::Color32::from_gray(46);
const NODE_FILL: egui::Color32 = egui::Color32::from_gray(52);
const NODE_SHADOW: egui::Color32 = egui::Color32::from_black_alpha(90);
const SECTION_FILL: egui::Color32 = egui::Color32::from_gray(42);
const TEXT: egui::Color32 = egui::Color32::from_gray(232);
const DIM_TEXT: egui::Color32 = egui::Color32::from_gray(130);
const SELECTED: egui::Color32 = egui::Color32::from_rgb(95, 170, 255);
const ERROR: egui::Color32 = egui::Color32::from_rgb(235, 90, 80);
const DROP: egui::Color32 = egui::Color32::from_rgb(110, 200, 120);
const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 2.0;
const HEADER_H: f32 = 26.0;
const ROW_H: f32 = 22.0;
const PORT_R: f32 = 5.0;
/// How close (points) a click must be to a wire to hit it.
const WIRE_HIT: f32 = 6.0;
/// Inline value fields are drawn as widgets from this zoom up (painted text below).
const WIDGET_ZOOM: f32 = 0.8;
/// Height a node's preview adds under its rows (graph units).
const PREVIEW_H: f32 = 124.0;

/// Drag payload of a Blackboard property (dropped on the canvas: a Property node).
pub(super) struct PropertyPayload(pub String);

/// The color of a port / wire by its size (Unity's: Float cyan, Vector2
/// green, Vector3 yellow, Vector4 pink, Texture red).
pub(super) fn type_color(dims: u8) -> egui::Color32 {
    match dims {
        0 => egui::Color32::from_rgb(255, 139, 139),
        1 => egui::Color32::from_rgb(132, 228, 231),
        2 => egui::Color32::from_rgb(154, 239, 146),
        3 => egui::Color32::from_rgb(246, 255, 154),
        _ => egui::Color32::from_rgb(251, 203, 244),
    }
}

fn category_color(c: Category) -> egui::Color32 {
    let [r, g, b] = c.color();
    egui::Color32::from_rgb(r, g, b)
}

/// One row of a node, top to bottom.
#[derive(Clone, Copy)]
enum Row {
    Section(&'static str),
    Option(&'static OptionDef),
    Output(&'static OutputDef),
    Input(&'static PortDef),
}

fn rows(def: &'static NodeDef) -> Vec<Row> {
    let mut rows = Vec::new();
    if def.kind == nodes::OUTPUT_KIND {
        rows.push(Row::Section("Vertex"));
        rows.extend(def.inputs.iter().filter(|p| p.vertex).map(Row::Input));
        rows.push(Row::Section("Fragment"));
        rows.extend(def.inputs.iter().filter(|p| !p.vertex).map(Row::Input));
        return rows;
    }
    // (A Property node's property is picked in the Graph Inspector; its title names it.)
    rows.extend(def.options.iter().filter(|o| o.id != "property").map(Row::Option));
    rows.extend(def.visible_outputs().map(Row::Output));
    rows.extend(def.inputs.iter().map(Row::Input));
    rows
}

pub(super) fn input_dims(types: &HashMap<String, NodeTypes>, node: &GraphNode, p: &PortDef) -> u8 {
    types
        .get(&node.id)
        .and_then(|t| t.inputs.get(p.id).copied())
        .unwrap_or_else(|| if p.ty == PortType::Texture { 0 } else { p.ty.dims().unwrap_or(1) })
}

fn output_dims(types: &HashMap<String, NodeTypes>, node: &GraphNode, o: &OutputDef) -> u8 {
    types.get(&node.id).and_then(|t| t.outputs.get(o.id).copied()).unwrap_or_else(|| o.ty.dims().unwrap_or(1))
}

fn node_size(node: &GraphNode, def: &'static NodeDef, types: &HashMap<String, NodeTypes>, preview: bool) -> Vec2 {
    let widest =
        def.inputs.iter().filter(|p| matches!(p.default, PortDefault::Value(_))).map(|p| input_dims(types, node, p)).max().unwrap_or(0);
    let width = if def.kind == nodes::OUTPUT_KIND { 250.0 } else { (118.0 + widest as f32 * 38.0).max(150.0) };
    let extra = if preview { PREVIEW_H } else { 0.0 };
    Vec2::new(width, HEADER_H + rows(def).len() as f32 * ROW_H + 6.0 + extra)
}

/// A node's preview under its rows: its cell of the preview image (or why
/// there is none). Returns where it was drawn.
fn paint_preview(painter: &egui::Painter, rect: egui::Rect, rows: usize, zoom: f32, view: &PreviewView, node: &str) -> Option<egui::Rect> {
    let cell = view.cells.get(node)?;
    let top = rect.top() + (HEADER_H + rows as f32 * ROW_H + 4.0) * zoom;
    let area = egui::Rect::from_min_max(egui::pos2(rect.left() + 6.0 * zoom, top), egui::pos2(rect.right() - 6.0 * zoom, rect.bottom() - 6.0 * zoom));
    if !area.is_positive() {
        return None;
    }
    let side = area.width().min(area.height());
    let square = egui::Rect::from_center_size(area.center(), egui::vec2(side, side));
    painter.rect_filled(square, 3.0, SECTION_FILL);
    match (&cell.error, view.texture) {
        (Some(e), _) => {
            if 10.0 * zoom >= 4.0 {
                let galley = painter.layout(e.clone(), egui::FontId::proportional(10.0 * zoom), DIM_TEXT, square.width() - 8.0);
                painter.galley(square.left_top() + egui::vec2(4.0, 4.0), galley, DIM_TEXT);
            }
        }
        (None, Some(texture)) => {
            painter.image(texture, square, cell.uv, egui::Color32::WHITE);
        }
        (None, None) => {}
    }
    Some(square)
}

/// The node's title: a Property node shows its property's name.
fn title(node: &GraphNode, def: &NodeDef, graph: &ShaderGraph) -> String {
    if def.kind == "Property" {
        return graph.property(&node.option("property")).map_or_else(|| "Property (none)".to_string(), |p| p.name.clone());
    }
    if def.kind == nodes::OUTPUT_KIND {
        let lit = if graph.settings.lighting == Lighting::Lit { "Lit" } else { "Unlit" };
        return format!("Output ({lit})");
    }
    def.name.to_string()
}

/// Why an Output port does nothing with these settings (dimmed on the node).
fn unused_reason(graph: &ShaderGraph, port: &str) -> Option<&'static str> {
    let unlit = graph.settings.lighting == Lighting::Unlit;
    match port {
        "Metallic" | "Smoothness" | "NormalTS" | "Occlusion" if unlit => Some("Unlit: no lighting, so this is not used"),
        "AlphaClipThreshold" if !graph.settings.alpha_clip => Some("Alpha Clipping is off (Graph Settings)"),
        "Alpha" if graph.settings.surface == SurfaceType::Opaque && !graph.settings.alpha_clip => {
            Some("Opaque: alpha is not used (Graph Settings: Transparent, or Alpha Clipping)")
        }
        _ => None,
    }
}

/// A point on a cubic Bézier.
fn bezier(p: [egui::Pos2; 4], t: f32) -> egui::Pos2 {
    let u = 1.0 - t;
    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    egui::pos2(
        p.iter().zip(w).map(|(q, k)| q.x * k).sum(),
        p.iter().zip(w).map(|(q, k)| q.y * k).sum(),
    )
}

/// The control points of a wire from an output (left end) to an input.
fn wire_points(from: egui::Pos2, to: egui::Pos2, zoom: f32) -> [egui::Pos2; 4] {
    let reach = ((to.x - from.x).abs() * 0.5).max(40.0 * zoom);
    [from, from + egui::vec2(reach, 0.0), to - egui::vec2(reach, 0.0), to]
}

fn distance_to_polyline(p: egui::Pos2, points: &[egui::Pos2]) -> f32 {
    points
        .windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let ab = b - a;
            let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
            p.distance(a + ab * t)
        })
        .fold(f32::MAX, f32::min)
}

fn paint_wire(painter: &egui::Painter, points: [egui::Pos2; 4], color: egui::Color32, width: f32) {
    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(points, false, egui::Color32::TRANSPARENT, egui::Stroke::new(width, color)));
}

/// Open the Create Node menu at a screen point (a wire may wait for the new node).
pub(super) fn open_create_menu(win: &mut ShaderGraphWindow, rel: &str, screen: egui::Pos2, wire: Option<(String, String, bool)>) {
    let at = match (win.views.get(rel), win.drawn.as_ref()) {
        (Some(v), Some(d)) => v.pan + Vec2::new(screen.x - d.canvas.center().x, screen.y - d.canvas.center().y) / v.zoom,
        _ => Vec2::ZERO,
    };
    win.create = Some(CreateMenu { screen, at, search: String::new(), wire, focus: true });
}

/// The view showing every node (zoomed out to fit, never in).
fn framed(boxes: &[(Vec2, Vec2)], canvas: egui::Rect) -> View {
    let Some((min, max)) = boxes.iter().map(|(p, s)| (*p, *p + *s)).reduce(|(a, b), (c, d)| (a.min(c), b.max(d))) else {
        return View { pan: Vec2::ZERO, zoom: 1.0 };
    };
    const MARGIN: f32 = 40.0;
    let size = max - min;
    let fit = (canvas.width() / (size.x + 2.0 * MARGIN)).min(canvas.height() / (size.y + 2.0 * MARGIN));
    View { pan: (min + max) / 2.0, zoom: fit.clamp(MIN_ZOOM, 1.0) }
}

/// The first view of a graph: all of it when that is still readable; a big
/// graph opens readable at its Output node instead (placed three quarters
/// across, so what feeds it shows), and Frame All (F) shows everything.
fn first_view(boxes: &[(Vec2, Vec2)], output: Option<(Vec2, Vec2)>, canvas: egui::Rect) -> View {
    const READABLE: f32 = 0.6;
    let all = framed(boxes, canvas);
    match output {
        Some((p, s)) if all.zoom < READABLE => {
            let center = p + s / 2.0;
            View { pan: Vec2::new(center.x - canvas.width() * 0.25 / READABLE, center.y), zoom: READABLE }
        }
        _ => all,
    }
}

pub(super) fn canvas(ui: &mut egui::Ui, world: &mut World, win: &mut ShaderGraphWindow, shown: &Shown, edits: &mut Vec<Edit>) {
    let graph = &shown.graph;
    let types = &shown.types;
    let rel = shown.rel.clone();
    let preview_view = previews::view(world, &rel);
    let mut preview_rects: Vec<(String, egui::Rect)> = Vec::new();
    let (canvas, bg) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let modifiers = ui.input(|i| i.modifiers);
    let toggle = modifiers.ctrl || modifiers.shift || modifiers.command;
    if ui.input(|i| i.pointer.any_pressed()) {
        win.canvas_focused = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| canvas.contains(p));
    }

    // Where the nodes are (graph units; the dragged ones moved).
    let moving: Option<(Vec<String>, Vec2)> = match &win.gesture {
        Gesture::Drag { ids, moved } => Some((ids.clone(), *moved)),
        _ => None,
    };
    let boxes: Vec<(usize, &'static NodeDef, Vec2, Vec2)> = graph
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(k, n)| {
            let def = n.def()?;
            let mut p = Vec2::from(n.position);
            if let Some((ids, moved)) = &moving
                && ids.contains(&n.id)
            {
                p += *moved;
            }
            Some((k, def, p, node_size(n, def, types, preview_view.cells.contains_key(&n.id))))
        })
        .collect();

    // Pan and zoom (one view per graph; framed when first shown).
    let frame_boxes: Vec<(Vec2, Vec2)> = boxes.iter().map(|(_, _, p, s)| (*p, *s)).collect();
    if std::mem::take(&mut win.frame) {
        win.views.insert(rel.clone(), framed(&frame_boxes, canvas));
    }
    let output_box = boxes.iter().find(|(k, ..)| graph.nodes[*k].id == OUTPUT_ID).map(|(_, _, p, s)| (*p, *s));
    let view = *win.views.entry(rel.clone()).or_insert_with(|| first_view(&frame_boxes, output_box, canvas));
    let mut new_view = view;
    if bg.contains_pointer() && win.create.is_none() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = pinch * (scroll * 0.0015).exp();
        if (factor - 1.0).abs() > 1e-4
            && let Some(p) = ui.ctx().pointer_hover_pos()
        {
            let zoom = (view.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            let offset = Vec2::new(p.x - canvas.center().x, p.y - canvas.center().y);
            let under = view.pan + offset / view.zoom;
            new_view.zoom = zoom;
            new_view.pan = under - offset / zoom;
        }
    }
    let panning = |r: &egui::Response| r.dragged_by(egui::PointerButton::Middle) || (r.dragged_by(egui::PointerButton::Primary) && modifiers.alt);
    if panning(&bg) {
        new_view.pan -= Vec2::new(bg.drag_delta().x, bg.drag_delta().y) / view.zoom;
    }
    let zoom = view.zoom;
    let to_screen = |p: Vec2| canvas.center() + egui::vec2(p.x - view.pan.x, p.y - view.pan.y) * zoom;
    let to_graph = |p: egui::Pos2| view.pan + Vec2::new(p.x - canvas.center().x, p.y - canvas.center().y) / zoom;

    // Node rectangles and port positions (screen).
    let mut node_rects: Vec<(usize, &'static NodeDef, egui::Rect)> = Vec::new();
    let mut ports: Vec<DrawnPort> = Vec::new();
    for &(k, def, p, size) in &boxes {
        let node = &graph.nodes[k];
        let rect = egui::Rect::from_min_size(to_screen(p), egui::vec2(size.x, size.y) * zoom);
        for (row, r) in rows(def).into_iter().enumerate() {
            let y = rect.top() + (HEADER_H + (row as f32 + 0.5) * ROW_H) * zoom;
            match r {
                Row::Input(pd) => ports.push(DrawnPort {
                    node: node.id.clone(),
                    port: pd.id,
                    output: false,
                    center: egui::pos2(rect.left(), y),
                    dims: input_dims(types, node, pd),
                }),
                Row::Output(o) => ports.push(DrawnPort {
                    node: node.id.clone(),
                    port: o.id,
                    output: true,
                    center: egui::pos2(rect.right(), y),
                    dims: output_dims(types, node, o),
                }),
                _ => {}
            }
        }
        node_rects.push((k, def, rect));
    }
    let port_at = |node: &str, port: &str, output: bool| ports.iter().find(|p| p.node == node && p.port == port && p.output == output);

    // Wires (screen geometry).
    let wires: Vec<(GraphEdge, [egui::Pos2; 4], Vec<egui::Pos2>, u8)> = graph
        .edges
        .iter()
        .filter_map(|e| {
            let (a, b) = (port_at(&e.from, &e.from_port, true)?, port_at(&e.to, &e.to_port, false)?);
            let points = wire_points(a.center, b.center, zoom);
            let samples: Vec<egui::Pos2> = (0..=24).map(|k| bezier(points, k as f32 / 24.0)).collect();
            Some((e.clone(), points, samples, a.dims))
        })
        .collect();
    let wire_at = |p: egui::Pos2| wires.iter().rev().find(|w| distance_to_polyline(p, &w.2) < WIRE_HIT).map(|w| w.0.clone());

    // Empty space: select, box select, Create Node, property drops.
    if bg.clicked() && !panning(&bg) {
        match bg.interact_pointer_pos().and_then(wire_at) {
            Some(e) if toggle => edits.push(Edit::Toggle(Selected::Edge { to: e.to, to_port: e.to_port })),
            Some(e) => edits.push(Edit::Select(vec![Selected::Edge { to: e.to, to_port: e.to_port }])),
            None if !toggle => edits.push(Edit::Select(Vec::new())),
            None => {}
        }
        win.create = None;
    }
    // Right-click: a wire's menu, or Create Node (what was clicked is kept while its menu is open).
    let wire_menu_id = egui::Id::new("sg_wire_menu");
    if bg.secondary_clicked() {
        let p = bg.interact_pointer_pos().unwrap_or(canvas.center());
        let wire = wire_at(p);
        match &wire {
            Some(e) => edits.push(Edit::Select(vec![Selected::Edge { to: e.to.clone(), to_port: e.to_port.clone() }])),
            None => open_create_menu(win, &rel, p, None),
        }
        ui.data_mut(|d| d.insert_temp(wire_menu_id, wire));
    }
    let wire_menu: Option<GraphEdge> = ui.data(|d| d.get_temp::<Option<GraphEdge>>(wire_menu_id)).flatten();
    bg.context_menu(|ui| match &wire_menu {
        Some(e) => {
            ui.weak(format!("{}.{} -> {}.{}", e.from, e.from_port, e.to, e.to_port));
            if ui.button("Delete Wire").clicked() {
                edits.push(Edit::Ops(vec![GraphOp::Disconnect { node: e.to.clone(), port: e.to_port.clone() }]));
                ui.close();
            }
        }
        None => ui.close(),
    });
    if bg.drag_started_by(egui::PointerButton::Primary) && !modifiers.alt && matches!(win.gesture, Gesture::Idle) {
        win.gesture = Gesture::BoxSelect { from: ui.input(|i| i.pointer.press_origin()).unwrap_or(canvas.center()) };
    }
    let dropping = bg.dnd_hover_payload::<PropertyPayload>().is_some();
    if let Some(payload) = bg.dnd_release_payload::<PropertyPayload>() {
        let at = ui.input(|i| i.pointer.latest_pos()).map(to_graph).unwrap_or(view.pan) - Vec2::new(60.0, 13.0);
        edits.push(Edit::Ops(vec![GraphOp::AddNode {
            kind: "Property".into(),
            id: None,
            position: at.to_array(),
            values: Vec::new(),
            options: vec![("property".into(), payload.0.clone())],
        }]));
    }

    // Paint: background, grid, wires.
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 0.0, BACKGROUND);
    for (step, color) in [(20.0, GRID), (100.0, GRID_MAJOR)] {
        let s = step * zoom;
        if s < 6.0 {
            continue;
        }
        let origin = to_screen(Vec2::ZERO);
        let mut x = canvas.left() + (origin.x - canvas.left()).rem_euclid(s);
        while x < canvas.right() {
            painter.line_segment([egui::pos2(x, canvas.top()), egui::pos2(x, canvas.bottom())], egui::Stroke::new(1.0f32, color));
            x += s;
        }
        let mut y = canvas.top() + (origin.y - canvas.top()).rem_euclid(s);
        while y < canvas.bottom() {
            painter.line_segment([egui::pos2(canvas.left(), y), egui::pos2(canvas.right(), y)], egui::Stroke::new(1.0f32, color));
            y += s;
        }
    }
    let edge_selected = |e: &GraphEdge| win.selection.contains(&Selected::Edge { to: e.to.clone(), to_port: e.to_port.clone() });
    let hovered_wire = ui.ctx().pointer_hover_pos().filter(|p| canvas.contains(*p) && matches!(win.gesture, Gesture::Idle)).and_then(wire_at);
    for (e, points, _, dims) in &wires {
        let selected = edge_selected(e);
        let hovered = hovered_wire.as_ref() == Some(e);
        let width = if selected { 3.5 } else if hovered { 3.0 } else { 2.0 } * zoom.max(0.5);
        let color = if selected { SELECTED } else { type_color(*dims) };
        paint_wire(&painter, *points, color, width);
    }

    // Nodes.
    let error_node = shown.error.as_ref().and_then(|(_, n)| n.clone());
    let text_size = 13.0 * zoom;
    let small = 11.5 * zoom;
    for &(k, def, rect) in &node_rects {
        let node = &graph.nodes[k];
        let Some(hit) = Some(rect.intersect(canvas)).filter(|r| r.is_positive()) else { continue };
        let item = Selected::Node(node.id.clone());
        let selected = win.selection.contains(&item);
        let resp = ui.interact(hit, ui.id().with(("sg_node", &node.id)), egui::Sense::click_and_drag());
        let label = title(node, def, graph);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
        let radius = (6.0 * zoom).clamp(2.0, 8.0);
        painter.rect_filled(rect.translate(egui::vec2(3.0, 4.0) * zoom), radius, NODE_SHADOW);
        painter.rect_filled(rect, radius, NODE_FILL);
        let header = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), HEADER_H * zoom));
        let accent = category_color(def.category);
        painter.rect_filled(header, egui::CornerRadius { nw: radius as u8, ne: radius as u8, sw: 0, se: 0 }, accent.gamma_multiply(if resp.hovered() { 1.0 } else { 0.85 }));
        if text_size >= 4.0 {
            painter.text(
                header.left_center() + egui::vec2(8.0 * zoom, 0.0),
                egui::Align2::LEFT_CENTER,
                &label,
                egui::FontId::proportional(text_size),
                TEXT,
            );
        }
        let is_error = error_node.as_deref() == Some(node.id.as_str());
        if is_error {
            painter.rect_stroke(rect, radius, egui::Stroke::new(2.5f32, ERROR), egui::StrokeKind::Outside);
            painter.text(header.right_center() - egui::vec2(8.0 * zoom, 0.0), egui::Align2::RIGHT_CENTER, "⚠", egui::FontId::proportional(text_size), ERROR);
        }
        if selected {
            painter.rect_stroke(rect.expand(if is_error { 3.0 } else { 0.0 }), radius, egui::Stroke::new(2.0f32, SELECTED), egui::StrokeKind::Outside);
        }

        // The node's preview under its rows.
        if let Some(r) = paint_preview(&painter, rect, rows(def).len(), zoom, &preview_view, &node.id) {
            preview_rects.push((node.id.clone(), r));
        }

        // Rows: sections, settings, outputs, inputs with their inline values.
        for (row, r) in rows(def).into_iter().enumerate() {
            let row_rect = egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.top() + (HEADER_H + row as f32 * ROW_H) * zoom),
                egui::vec2(rect.width(), ROW_H * zoom),
            );
            let y = row_rect.center().y;
            match r {
                Row::Section(name) => {
                    painter.rect_filled(row_rect.shrink2(egui::vec2(2.0, 1.0) * zoom), 2.0, SECTION_FILL);
                    if small >= 4.0 {
                        painter.text(egui::pos2(rect.center().x, y), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(small), DIM_TEXT);
                    }
                }
                Row::Option(o) => option_row(ui, &painter, node, o, row_rect, zoom, edits),
                Row::Output(o) => {
                    if small >= 4.0 {
                        painter.text(egui::pos2(rect.right() - 12.0 * zoom, y), egui::Align2::RIGHT_CENTER, o.label, egui::FontId::proportional(small), TEXT);
                    }
                }
                Row::Input(p) => {
                    let wired = graph.edge_into(&node.id, p.id).is_some();
                    let unused = if def.kind == nodes::OUTPUT_KIND { unused_reason(graph, p.id) } else { None };
                    if small >= 4.0 {
                        let galley_color = if unused.is_some() { DIM_TEXT } else { TEXT };
                        painter.text(egui::pos2(rect.left() + 12.0 * zoom, y), egui::Align2::LEFT_CENTER, p.label, egui::FontId::proportional(small), galley_color);
                    }
                    if let Some(why) = unused {
                        ui.interact(row_rect.intersect(canvas), ui.id().with(("sg_unused", &node.id, p.id)), egui::Sense::hover()).on_hover_text(why);
                    }
                    if !wired {
                        inline_value(ui, &painter, node, p, input_dims(types, node, p), row_rect.intersect(canvas), zoom, edits);
                    }
                }
            }
        }

        // What the node does with the pointer.
        if panning(&resp) {
            new_view.pan -= Vec2::new(resp.drag_delta().x, resp.drag_delta().y) / zoom;
        } else if resp.clicked() {
            win.create = None;
            edits.push(if toggle { Edit::Toggle(item.clone()) } else { Edit::Select(vec![item.clone()]) });
        } else if resp.secondary_clicked() && !selected {
            edits.push(Edit::Select(vec![item.clone()]));
        }
        if resp.drag_started_by(egui::PointerButton::Primary) && !modifiers.alt && matches!(win.gesture, Gesture::Idle) {
            let mut ids: Vec<String> = win
                .selection
                .iter()
                .filter_map(|s| match s {
                    Selected::Node(n) => Some(n.clone()),
                    _ => None,
                })
                .collect();
            if !ids.contains(&node.id) {
                ids = vec![node.id.clone()];
                edits.push(Edit::Select(vec![item.clone()]));
            }
            win.gesture = Gesture::Drag { ids, moved: Vec2::ZERO };
        }
        if let Gesture::Drag { ids, moved } = &mut win.gesture
            && ids.contains(&node.id)
            && resp.dragged_by(egui::PointerButton::Primary)
        {
            *moved += Vec2::new(resp.drag_delta().x, resp.drag_delta().y) / zoom;
            ui.ctx().request_repaint();
        }
        if node.id != OUTPUT_ID {
            let id = node.id.clone();
            let selection = win.selection.clone();
            let previewed = preview_view.cells.contains_key(&node.id);
            resp.context_menu(|ui| {
                let mut ids: Vec<String> = selection
                    .iter()
                    .filter_map(|s| match s {
                        Selected::Node(n) if n != OUTPUT_ID => Some(n.clone()),
                        _ => None,
                    })
                    .collect();
                if !ids.contains(&id) {
                    ids = vec![id.clone()];
                }
                let preview_label = if previewed { "Hide Preview" } else { "Show Preview" };
                if ui.button(preview_label).on_hover_text("A small preview of this node's output under it").clicked() {
                    edits.push(Edit::Preview(id.clone(), !previewed));
                    ui.close();
                }
                ui.separator();
                if ui.button("Copy").on_hover_text("Ctrl+C").clicked() {
                    edits.push(Edit::Copy { ids: ids.clone(), cut: false });
                    ui.close();
                }
                if ui.button("Cut").on_hover_text("Ctrl+X").clicked() {
                    edits.push(Edit::Copy { ids: ids.clone(), cut: true });
                    ui.close();
                }
                if ui.button("Duplicate").on_hover_text("Ctrl+D").clicked() {
                    edits.push(Edit::Ops(vec![GraphOp::DuplicateNodes { ids: ids.clone(), offset: [30.0, 30.0] }]));
                    ui.close();
                }
                if ui.button("Disconnect All").clicked() {
                    let ops = graph
                        .edges
                        .iter()
                        .filter(|e| ids.contains(&e.to) || ids.contains(&e.from))
                        .map(|e| GraphOp::Disconnect { node: e.to.clone(), port: e.to_port.clone() })
                        .collect::<Vec<_>>();
                    if !ops.is_empty() {
                        edits.push(Edit::Ops(ops));
                    }
                    ui.close();
                }
                ui.separator();
                if ui.button("Delete").on_hover_text("Delete").clicked() {
                    edits.push(Edit::Ops(vec![GraphOp::RemoveNodes { ids }]));
                    edits.push(Edit::Select(Vec::new()));
                    ui.close();
                }
            });
        }
    }

    // Ports (over the nodes): drag from one to wire it.
    let pointer = ui.ctx().pointer_hover_pos();
    for p in &ports {
        let hit = egui::Rect::from_center_size(p.center, egui::vec2(16.0, 16.0) * zoom.max(0.7));
        if !canvas.intersects(hit) {
            continue;
        }
        let r = ui.interact(hit, ui.id().with(("sg_port", &p.node, p.port, p.output)), egui::Sense::drag());
        let wired = if p.output { graph.edges.iter().any(|e| e.from == p.node && e.from_port == p.port) } else { graph.edge_into(&p.node, p.port).is_some() };
        let color = type_color(p.dims);
        let radius = PORT_R * zoom.max(0.5);
        if wired {
            painter.circle_filled(p.center, radius, color);
        } else {
            painter.circle_filled(p.center, radius, NODE_FILL);
            painter.circle_stroke(p.center, radius, egui::Stroke::new(1.5f32, color));
        }
        if r.hovered() || pointer.is_some_and(|q| q.distance(p.center) < 10.0 * zoom.max(0.7) && matches!(win.gesture, Gesture::Wire { .. })) {
            painter.circle_stroke(p.center, radius + 3.0, egui::Stroke::new(1.5f32, egui::Color32::WHITE));
        }
        let r = r.on_hover_text(format!("{} ({})", p.port, nodes::type_name(p.dims)));
        if r.drag_started_by(egui::PointerButton::Primary) && matches!(win.gesture, Gesture::Idle) {
            win.create = None;
            match graph.edge_into(&p.node, p.port).filter(|_| !p.output) {
                // A wired input: pick its wire up (drop it on another input, or on nothing to remove it).
                Some(e) => {
                    edits.push(Edit::Ops(vec![GraphOp::Disconnect { node: p.node.clone(), port: p.port.to_string() }]));
                    win.gesture = Gesture::Wire { node: e.from.clone(), port: e.from_port.clone(), output: true };
                }
                None => win.gesture = Gesture::Wire { node: p.node.clone(), port: p.port.to_string(), output: p.output },
            }
        }
    }

    // A wire being drawn follows the pointer.
    if let Gesture::Wire { node, port, output } = &win.gesture
        && let Some(start) = ports.iter().find(|q| q.node == *node && q.port == port.as_str() && q.output == *output)
        && let Some(end) = pointer
    {
        let points = if *output { wire_points(start.center, end, zoom) } else { wire_points(end, start.center, zoom) };
        paint_wire(&painter, points, type_color(start.dims), 2.5 * zoom.max(0.5));
        ui.ctx().request_repaint();
    }
    // The selection rectangle.
    if let Gesture::BoxSelect { from } = win.gesture
        && let Some(to) = pointer
    {
        let r = egui::Rect::from_two_pos(from, to);
        painter.rect_filled(r, 0.0, SELECTED.gamma_multiply(0.12));
        painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0f32, SELECTED), egui::StrokeKind::Inside);
    }
    if dropping {
        painter.rect_stroke(canvas.shrink(1.0), 0.0, egui::Stroke::new(1.5f32, DROP), egui::StrokeKind::Inside);
    }

    // The button was let go: a move, a wire or a selection rectangle ends.
    if ui.input(|i| i.pointer.primary_released()) {
        match std::mem::take(&mut win.gesture) {
            Gesture::Drag { ids, moved } if moved.length_squared() > 0.0 => {
                let moves = ids
                    .iter()
                    .filter_map(|id| graph.node(id).map(|n| (id.clone(), (Vec2::from(n.position) + moved).round().to_array())))
                    .collect();
                edits.push(Edit::Ops(vec![GraphOp::MoveNodes { moves }]));
            }
            Gesture::Wire { node, port, output } => {
                let reach = 12.0 * zoom.max(0.7);
                let target = pointer.and_then(|q| {
                    ports
                        .iter()
                        .filter(|t| t.output != output && t.node != node && t.center.distance(q) < reach)
                        .min_by(|a, b| a.center.distance(q).total_cmp(&b.center.distance(q)))
                });
                match target {
                    Some(t) => {
                        let op = if output {
                            GraphOp::Connect { from: node, from_port: port, to: t.node.clone(), to_port: t.port.to_string() }
                        } else {
                            GraphOp::Connect { from: t.node.clone(), from_port: t.port.to_string(), to: node, to_port: port }
                        };
                        edits.push(Edit::Ops(vec![op]));
                    }
                    // Dropped on empty canvas: Create Node for it (as Unity does).
                    None if pointer.is_some_and(|q| canvas.contains(q) && !node_rects.iter().any(|(_, _, r)| r.contains(q))) => {
                        if let Some(q) = pointer {
                            open_create_menu(win, &rel, q, Some((node, port, output)));
                        }
                    }
                    None => {}
                }
            }
            Gesture::BoxSelect { from } => {
                let to = pointer.unwrap_or(from);
                let area = egui::Rect::from_two_pos(from, to);
                let picked: Vec<Selected> =
                    node_rects.iter().filter(|(_, _, r)| r.intersects(area)).map(|(k, _, _)| Selected::Node(graph.nodes[*k].id.clone())).collect();
                if toggle {
                    for p in picked {
                        edits.push(Edit::Toggle(p));
                    }
                } else {
                    edits.push(Edit::Select(picked));
                }
            }
            _ => {}
        }
    }

    let menu_rect = create_menu(ui, win, graph, edits);
    win.views.insert(rel.clone(), new_view);
    win.drawn = Some(Drawn {
        rel,
        canvas,
        zoom,
        nodes: node_rects.iter().map(|(k, _, r)| (graph.nodes[*k].id.clone(), *r)).collect(),
        wires: wires.iter().map(|(e, points, _, _)| (e.clone(), bezier(*points, 0.5))).collect(),
        ports,
        blackboard: Vec::new(),
        create_menu: menu_rect,
        previews: preview_rects,
    });
}

/// A node setting on the node: a dropdown, or a text field (Swizzle's mask,
/// applied when the field is let go).
fn option_row(ui: &mut egui::Ui, painter: &egui::Painter, node: &GraphNode, o: &'static OptionDef, row: egui::Rect, zoom: f32, edits: &mut Vec<Edit>) {
    let current = node.option(o.id);
    let label_w = 52.0 * zoom;
    if 11.5 * zoom >= 4.0 {
        painter.text(row.left_center() + egui::vec2(10.0 * zoom, 0.0), egui::Align2::LEFT_CENTER, o.label, egui::FontId::proportional(11.5 * zoom), DIM_TEXT);
    }
    let field = egui::Rect::from_min_max(egui::pos2(row.left() + label_w + 10.0 * zoom, row.top() + 2.0), egui::pos2(row.right() - 10.0 * zoom, row.bottom() - 2.0));
    if zoom < WIDGET_ZOOM || !field.is_positive() {
        painter.text(field.left_center(), egui::Align2::LEFT_CENTER, &current, egui::FontId::proportional(11.5 * zoom), TEXT);
        return;
    }
    if o.choices.is_empty() {
        let id = ui.id().with(("sg_option_text", &node.id, o.id));
        let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| current.clone());
        let r = ui.put(field, egui::TextEdit::singleline(&mut text));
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
        let mut chosen: Option<&'static str> = None;
        ui.put(field, |ui: &mut egui::Ui| {
            egui::ComboBox::from_id_salt(("sg_option", &node.id, o.id))
                .selected_text(current.clone())
                .width(field.width())
                .show_ui(ui, |ui| {
                    for c in o.choices {
                        if ui.selectable_label(current == *c, *c).clicked() {
                            chosen = Some(c);
                        }
                    }
                })
                .response
        });
        if let Some(c) = chosen.filter(|c| *c != current) {
            edits.push(Edit::Ops(vec![GraphOp::SetOption { node: node.id.clone(), option: o.id.into(), value: c.into() }]));
        }
    }
}

/// The inline value of an input without a wire, at the right of its row.
#[allow(clippy::too_many_arguments)]
fn inline_value(ui: &mut egui::Ui, painter: &egui::Painter, node: &GraphNode, p: &'static PortDef, dims: u8, row: egui::Rect, zoom: f32, edits: &mut Vec<Edit>) {
    let PortDefault::Value(_) = p.default else {
        // A graph input (the mesh's UVs, normal…) or the object's texture.
        let text = match p.default {
            PortDefault::Input(expr, _) => expr.trim_start_matches("i.").replace('_', " "),
            _ => "object's".to_string(),
        };
        if 10.5 * zoom >= 4.0 {
            painter.text(row.right_center() - egui::vec2(10.0 * zoom, 0.0), egui::Align2::RIGHT_CENTER, text, egui::FontId::proportional(10.5 * zoom), DIM_TEXT);
        }
        return;
    };
    if !row.is_positive() || dims == 0 {
        return;
    }
    let mut v = codegen::inline_value(node, p);
    let key = format!("value:{}:{}", node.id, p.id);
    let set = |v: [f32; 4]| GraphOp::SetValue { node: node.id.clone(), port: p.id.to_string(), value: v };
    let field_w = 36.0 * zoom;
    let gap = 2.0 * zoom;
    let right = row.right() - 10.0 * zoom;
    let (top, bottom) = (row.top() + 2.0 * zoom, row.bottom() - 2.0 * zoom);
    if p.color {
        let r = egui::Rect::from_min_max(egui::pos2(right - 40.0 * zoom, top), egui::pos2(right, bottom));
        let to_u8 = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut c = [to_u8(v[0]), to_u8(v[1]), to_u8(v[2]), to_u8(if dims >= 4 { v[3] } else { 1.0 })];
        if zoom < WIDGET_ZOOM {
            painter.rect_filled(r, 2.0, egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 255));
            return;
        }
        let resp = ui.put(r, |ui: &mut egui::Ui| ui.color_edit_button_srgba_unmultiplied(&mut c));
        if resp.changed() {
            for k in 0..4 {
                v[k] = c[k] as f32 / 255.0;
            }
            edits.push(Edit::Ongoing(set(v), key));
        }
        return;
    }
    let shown = dims.clamp(1, 4) as usize;
    for k in 0..shown {
        let x1 = right - (shown - k - 1) as f32 * (field_w + gap);
        let r = egui::Rect::from_min_max(egui::pos2(x1 - field_w, top), egui::pos2(x1, bottom));
        if zoom < WIDGET_ZOOM {
            painter.text(r.right_center(), egui::Align2::RIGHT_CENTER, format!("{:.2}", v[k]), egui::FontId::proportional(10.5 * zoom), TEXT);
            continue;
        }
        let resp = ui.put(r, egui::DragValue::new(&mut v[k]).speed(0.01).max_decimals(3));
        if resp.changed() {
            edits.push(Edit::Ongoing(set(v), key.clone()));
        }
        if resp.drag_stopped() || resp.lost_focus() {
            edits.push(Edit::EndOngoing);
        }
    }
}

/// Node kinds (and Blackboard properties) matching a search: every word in
/// the name, kind or category.
fn matches<'a>(search: &str, defs: &'a [NodeDef]) -> Vec<&'a NodeDef> {
    let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
    defs.iter()
        .filter(|d| {
            let hay = format!("{} {} {}", d.name, d.kind, d.category.name()).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// Whether a node made of `def` can take the waiting wire, and on which port.
fn wire_port(def: &NodeDef, graph: &ShaderGraph, wire: &(String, String, bool)) -> Option<&'static str> {
    let (node, port, output) = wire;
    let source = graph.node(node)?;
    if *output {
        // The new node's first input of the same kind (texture or value).
        let texture = source.def().and_then(|d| d.output(port)).is_some_and(|o| {
            o.ty == PortType::Texture
                || (o.ty == PortType::FromProperty && graph.property(&source.option("property")).is_some_and(|p| p.kind == PropertyType::Texture2D))
        });
        def.inputs.iter().find(|p| (p.ty == PortType::Texture) == texture).map(|p| p.id)
    } else {
        let texture = source.def().and_then(|d| d.input(port)).is_some_and(|p| p.ty == PortType::Texture);
        if texture {
            return None;
        }
        def.visible_outputs().find(|o| o.ty != PortType::Texture && o.ty != PortType::FromProperty).map(|o| o.id)
    }
}

/// The Create Node menu (Unity's node searcher). Returns where it was drawn.
fn create_menu(ui: &mut egui::Ui, win: &mut ShaderGraphWindow, graph: &ShaderGraph, edits: &mut Vec<Edit>) -> Option<egui::Rect> {
    let menu = win.create.as_mut()?;
    let mut picked: Option<(&'static str, Option<String>)> = None;
    let mut close = false;
    let wire = menu.wire.clone();
    let area = egui::Area::new(egui::Id::new("shader_graph_create_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(menu.screen)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(270.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(if wire.is_some() { "Create Node (and wire it)" } else { "Create Node" }).strong());
                    if wire.is_none() && ui.small_button("Paste").on_hover_text("Paste the copied nodes here (Ctrl+V)").clicked() {
                        edits.push(Edit::Paste(menu.at.round().to_array()));
                        close = true;
                    }
                });
                let r = ui.add(egui::TextEdit::singleline(&mut menu.search).hint_text("Search nodes").desired_width(f32::INFINITY));
                if std::mem::take(&mut menu.focus) {
                    r.request_focus();
                }
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
                let found: Vec<&'static NodeDef> = matches(&menu.search, nodes::NODES)
                    .into_iter()
                    .filter(|d| wire.as_ref().is_none_or(|w| wire_port(d, graph, w).is_some()))
                    .collect();
                let props: Vec<(String, String)> = graph
                    .properties
                    .iter()
                    .filter(|p| {
                        let hay = format!("{} {} property", p.name, p.reference).to_lowercase();
                        menu.search.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
                    })
                    .map(|p| (p.name.clone(), p.reference.clone()))
                    .collect();
                egui::ScrollArea::vertical().max_height(340.0).auto_shrink([false, true]).show(ui, |ui| {
                    if menu.search.trim().is_empty() {
                        if !props.is_empty() {
                            egui::CollapsingHeader::new("Properties").default_open(true).show(ui, |ui| {
                                for (name, reference) in &props {
                                    if ui.button(name.as_str()).on_hover_text(format!("A Property node reading {reference}")).clicked() {
                                        picked = Some(("Property", Some(reference.clone())));
                                    }
                                }
                            });
                        }
                        for cat in Category::ALL {
                            let in_cat: Vec<&&NodeDef> = found.iter().filter(|d| d.category == cat).collect();
                            if in_cat.is_empty() {
                                continue;
                            }
                            egui::CollapsingHeader::new(cat.name()).default_open(wire.is_some()).show(ui, |ui| {
                                for d in in_cat {
                                    if ui.button(d.name).on_hover_text(d.description).clicked() {
                                        picked = Some((d.kind, None));
                                    }
                                }
                            });
                        }
                    } else {
                        for (name, reference) in &props {
                            if ui.selectable_label(false, format!("{name}  (Property)")).clicked() {
                                picked = Some(("Property", Some(reference.clone())));
                            }
                        }
                        for d in &found {
                            if ui.selectable_label(false, format!("{}  ({})", d.name, d.category.name())).on_hover_text(d.description).clicked() {
                                picked = Some((d.kind, None));
                            }
                        }
                        if found.is_empty() && props.is_empty() {
                            ui.weak("No node matches.");
                        }
                    }
                });
                if enter && picked.is_none() {
                    picked = props.first().map(|(_, r)| ("Property", Some(r.clone()))).or_else(|| found.first().map(|d| (d.kind, None)));
                }
            });
        });
    let rect = area.response.rect;
    // A press outside the menu closes it (not the right-click that opened it).
    if ui.input(|i| i.pointer.any_pressed())
        && ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| !rect.contains(p))
        && !ui.input(|i| i.pointer.secondary_pressed())
    {
        close = true;
    }
    if let Some((kind, property)) = picked {
        let at = menu.at;
        let id = graph.next_node_id();
        let mut ops = vec![GraphOp::AddNode {
            kind: kind.to_string(),
            id: Some(id.clone()),
            position: at.round().to_array(),
            values: Vec::new(),
            options: property.map(|r| vec![("property".to_string(), r)]).unwrap_or_default(),
        }];
        if let Some(w) = &wire
            && let Some(def) = nodes::find(kind)
            && let Some(port) = wire_port(def, graph, w)
        {
            let (node, wport, output) = w.clone();
            ops.push(if output {
                GraphOp::Connect { from: node, from_port: wport, to: id.clone(), to_port: port.to_string() }
            } else {
                GraphOp::Connect { from: id.clone(), from_port: port.to_string(), to: node, to_port: wport }
            });
        }
        edits.push(Edit::Ops(ops));
        close = true;
    }
    if close {
        win.create = None;
    }
    Some(rect)
}
