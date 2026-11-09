//! The Shader Graph window (Unity's Shader Graph): a `.shadergraph.ron` file
//! as a node graph.
//!
//! * Canvas (`canvas.rs`): pan with the middle button or Alt + left drag,
//!   zoom with the wheel, framed on first open (and Frame All / F). Drag
//!   from a port to another to wire them (a wire dropped on empty space opens
//!   Create Node for it; dragging a wired input moves its wire). Right-click
//!   or Space: the searchable Create Node menu. Delete removes the selected
//!   nodes and wires, Ctrl+D duplicates, drag on empty space box-selects.
//! * Blackboard (left, `panels.rs`): the exposed properties; + adds one, a
//!   click selects it (Graph Inspector), double-click renames, drag one onto
//!   the canvas for a Property node.
//! * Graph Inspector (right): the selected node's settings and values, a
//!   property's type and default, or Graph Settings (surface, lighting, two
//!   sided, alpha clipping); under it the Main Preview (the Inspector's
//!   material preview machinery, sphere / cube).
//! * Save (Ctrl+S, the button; `*` after the name = unsaved), Undo / Redo
//!   (Ctrl+Z / Ctrl+Y) for this graph's edits, Generated Code.
//! * Copy / Cut / Paste (Ctrl+C / Ctrl+X / Ctrl+V; Ctrl+D duplicates): the
//!   selected nodes as RON text on the system clipboard, so they paste into
//!   another graph (missing properties are added) or a text editor; a paste
//!   lands at the pointer and is one undo step.
//! * Node previews (`previews.rs`): a node's context menu shows a small
//!   preview of its output under it.
//!
//! Every edit goes through `shadergraph_ops::edit` (the same `graph::ops`
//! the API uses); edits collected while drawing are applied after.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use bevy_egui::egui;
use editor_shaders::graph::{GraphClipboard, GraphEdge, GraphOp, ShaderGraph, codegen::NodeTypes};
use serde_json::{Value, json};

use super::{EditorTab, EditorUiState};
use crate::shadergraph_ops as sg;

mod canvas;
mod panels;
mod previews;

pub use previews::update_node_previews;

/// Pan and zoom of one graph.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    /// The graph point at the middle of the canvas.
    pan: Vec2,
    zoom: f32,
}

/// What is selected in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selected {
    Node(String),
    /// A wire, by the input port it goes into.
    Edge { to: String, to_port: String },
    Property(String),
}

/// What the pointer is doing on the canvas (one at a time).
#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    /// Nodes being moved, by `moved` graph units so far: one Move edit when let go.
    Drag { ids: Vec<String>, moved: Vec2 },
    /// A wire being drawn from a port (an output, or an input).
    Wire { node: String, port: String, output: bool },
    /// A selection rectangle from this point (screen).
    BoxSelect { from: egui::Pos2 },
}

impl Gesture {
    fn name(&self) -> &'static str {
        match self {
            Gesture::Idle => "idle",
            Gesture::Drag { .. } => "drag",
            Gesture::Wire { .. } => "wire",
            Gesture::BoxSelect { .. } => "box_select",
        }
    }
}

/// The Create Node menu, open at a canvas point.
struct CreateMenu {
    screen: egui::Pos2,
    /// Where the node goes (graph units).
    at: Vec2,
    search: String,
    /// A wire waiting for the new node: (node, port, it is an output).
    wire: Option<(String, String, bool)>,
    /// The search field takes the keys on its first frame.
    focus: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum InspectorPage {
    #[default]
    Node,
    Graph,
}

/// A port as drawn last (screen points).
#[derive(Clone, Debug)]
pub struct DrawnPort {
    pub node: String,
    pub port: &'static str,
    pub output: bool,
    pub center: egui::Pos2,
    /// Its size (0 = texture), for the wire color.
    pub dims: u8,
}

/// The canvas as drawn last, for `editor.shadergraph_info` (window pixels).
#[derive(Clone, Debug)]
pub struct Drawn {
    pub rel: String,
    pub canvas: egui::Rect,
    pub zoom: f32,
    pub nodes: Vec<(String, egui::Rect)>,
    pub ports: Vec<DrawnPort>,
    /// Each wire with a point on it to click.
    pub wires: Vec<(GraphEdge, egui::Pos2)>,
    pub blackboard: Vec<(String, egui::Rect)>,
    pub create_menu: Option<egui::Rect>,
    /// Each node preview drawn on the canvas (screen rect).
    pub previews: Vec<(String, egui::Rect)>,
}

impl Default for Drawn {
    fn default() -> Self {
        Self {
            rel: String::new(),
            canvas: egui::Rect::NOTHING,
            zoom: 1.0,
            nodes: Vec::new(),
            ports: Vec::new(),
            wires: Vec::new(),
            blackboard: Vec::new(),
            create_menu: None,
            previews: Vec::new(),
        }
    }
}

#[derive(Resource, Default)]
pub struct ShaderGraphWindow {
    /// The graph shown (relative to assets/).
    pub path: Option<String>,
    views: HashMap<String, View>,
    pub selection: Vec<Selected>,
    gesture: Gesture,
    create: Option<CreateMenu>,
    /// The canvas was pressed last (Delete, Space, F, Ctrl+D go to it).
    canvas_focused: bool,
    /// The window was pressed last (Ctrl+S, Ctrl+Z, Ctrl+Y go to it).
    window_focused: bool,
    /// A property being renamed in the Blackboard: (reference, text).
    renaming: Option<(String, String)>,
    show_code: bool,
    page: InspectorPage,
    /// Frame the whole graph on the next draw.
    frame: bool,
    pub drawn: Option<Drawn>,
}

/// One change the window asks for while it draws (done after it drew).
enum Edit {
    /// Edits made as one undo step.
    Ops(Vec<GraphOp>),
    /// An edit that goes on over frames (a dragged value), joined into one undo step by its key.
    Ongoing(GraphOp, String),
    /// The ongoing edit ended (the field was let go).
    EndOngoing,
    Undo,
    Redo,
    Save,
    Revert,
    Select(Vec<Selected>),
    /// Add `Selected` to the selection, or take it out (Ctrl / Shift + click).
    Toggle(Selected),
    /// Put these nodes on the system clipboard (`cut`: and delete them).
    Copy { ids: Vec<String>, cut: bool },
    /// Paste the clipboard's nodes with their top-left at this graph point.
    Paste([f32; 2]),
    /// Show or hide a node's preview.
    Preview(String, bool),
}

/// Show `rel` in the Shader Graph window (bring it to front).
pub fn open(world: &mut World, rel: &str) {
    let rel = sg::normalize(rel);
    if let Err(e) = sg::ensure_open(world, &rel) {
        crate::state::set_status(world, e);
    }
    let mut win = world.get_resource_or_insert_with(ShaderGraphWindow::default);
    let switched = win.path.as_deref() != Some(rel.as_str());
    if switched {
        win.selection.clear();
        win.gesture = Gesture::Idle;
        win.create = None;
        win.renaming = None;
    }
    win.path = Some(rel);
    if switched {
        // Node previews belong to the graph shown.
        previews::clear(world);
    }
    super::request(world, super::UiRequest::ShowTab(EditorTab::ShaderGraph));
}

/// The graph point under a screen point of the canvas (the canvas middle
/// when the point is off it, or nothing was drawn yet).
fn graph_point(win: &ShaderGraphWindow, rel: &str, screen: Option<egui::Pos2>) -> Vec2 {
    match (win.views.get(rel), win.drawn.as_ref()) {
        (Some(v), Some(d)) => match screen.filter(|p| d.canvas.contains(*p)) {
            Some(p) => v.pan + Vec2::new(p.x - d.canvas.center().x, p.y - d.canvas.center().y) / v.zoom,
            None => v.pan,
        },
        (Some(v), None) => v.pan,
        _ => Vec2::ZERO,
    }
}

/// The graph's data the window draws from (copied once per frame).
pub(super) struct Shown {
    rel: String,
    graph: ShaderGraph,
    types: HashMap<String, NodeTypes>,
    dirty: bool,
    can_undo: bool,
    can_redo: bool,
    /// The first problem: (message, node), a generation / naga error or Bevy's compile error.
    error: Option<(String, Option<String>)>,
    wgsl: Option<String>,
    error_line: Option<u32>,
}

fn shown(world: &World, rel: &str, with_code: bool) -> Option<Shown> {
    let doc = world.get_resource::<sg::GraphDocs>()?.docs.get(rel)?;
    let generated = doc.compiled.as_ref().ok();
    let mut error = doc.error().map(|e| (e.message.clone(), e.node.clone()));
    let mut error_line = doc.error().and_then(|e| e.line);
    if error.is_none()
        && let Some(e) = world.get_resource::<crate::code_errors::CodeErrors>().and_then(|c| c.by_file.get(rel))
    {
        let node = generated.and_then(|g| g.node_at_line(e.line)).map(str::to_string);
        error = Some((format!("Doesn't compile (line {}): {}", e.line, e.message), node));
        error_line = Some(e.line);
    }
    Some(Shown {
        rel: rel.to_string(),
        graph: doc.graph.clone(),
        types: generated.map(|g| g.types.clone()).unwrap_or_default(),
        dirty: doc.dirty(),
        can_undo: doc.can_undo(),
        can_redo: doc.can_redo(),
        error,
        wgsl: generated.filter(|_| with_code).map(|g| g.wgsl.clone()),
        error_line,
    })
}

pub fn shader_graph_tab(ui: &mut egui::Ui, world: &mut World, _s: &mut EditorUiState) {
    world.get_resource_or_insert_with(ShaderGraphWindow::default);
    let Some(rel) = world.resource::<ShaderGraphWindow>().path.clone() else {
        world.resource_mut::<ShaderGraphWindow>().drawn = None;
        ui.centered_and_justified(|ui| {
            ui.weak("No Shader Graph open.\nDouble-click a .shadergraph.ron file in Assets, or create one: Assets > + > Shader Graph.")
        });
        return;
    };
    if let Err(e) = sg::ensure_open(world, &rel) {
        world.resource_mut::<ShaderGraphWindow>().drawn = None;
        ui.colored_label(egui::Color32::from_rgb(230, 110, 110), e);
        return;
    }
    let show_code = world.resource::<ShaderGraphWindow>().show_code;
    let Some(shown) = shown(world, &rel, show_code) else { return };
    let mut edits: Vec<Edit> = Vec::new();

    // Which part was pressed last (keys go there).
    if ui.input(|i| i.pointer.any_pressed()) {
        let inside = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| ui.max_rect().contains(p));
        world.resource_mut::<ShaderGraphWindow>().window_focused = inside;
    }

    toolbar(ui, world, &shown, &mut edits);
    world.resource_scope::<ShaderGraphWindow, _>(|world, mut win| {
        let blackboard = panels::blackboard(ui, world, &mut win, &shown, &mut edits);
        panels::inspector(ui, world, &mut win, &shown, &mut edits);
        if win.show_code {
            panels::code(ui, &shown);
        }
        canvas::canvas(ui, world, &mut win, &shown, &mut edits);
        if let Some(d) = win.drawn.as_mut() {
            d.blackboard = blackboard;
        }
        keys(ui, &mut win, &shown, &mut edits);
    });
    // The previews drawn this frame (on screen): they render while drawn.
    let visible: HashSet<String> =
        world.resource::<ShaderGraphWindow>().drawn.as_ref().map(|d| d.previews.iter().map(|(n, _)| n.clone()).collect()).unwrap_or_default();
    previews::request(world, &rel, &visible);
    apply(world, &rel, edits);
}

fn toolbar(ui: &mut egui::Ui, world: &mut World, shown: &Shown, edits: &mut Vec<Edit>) {
    ui.horizontal(|ui| {
        let name = shown.rel.rsplit('/').next().unwrap_or(&shown.rel).trim_end_matches(".shadergraph.ron");
        let title = if shown.dirty { format!("{name}*") } else { name.to_string() };
        ui.label(egui::RichText::new(title).strong()).on_hover_text(if shown.dirty {
            format!("{} (unsaved: Save writes the file; objects using it show the edits already)", shown.rel)
        } else {
            shown.rel.clone()
        });
        if ui.add_enabled(shown.dirty, egui::Button::new("Save")).on_hover_text("Write the file (Ctrl+S)").clicked() {
            edits.push(Edit::Save);
        }
        if ui.add_enabled(shown.can_undo, egui::Button::new("Undo")).on_hover_text("Ctrl+Z").clicked() {
            edits.push(Edit::Undo);
        }
        if ui.add_enabled(shown.can_redo, egui::Button::new("Redo")).on_hover_text("Ctrl+Y").clicked() {
            edits.push(Edit::Redo);
        }
        if ui.add_enabled(shown.dirty, egui::Button::new("Revert")).on_hover_text("Back to the saved file").clicked() {
            edits.push(Edit::Revert);
        }
        if ui.button("Frame All").on_hover_text("Show the whole graph (F)").clicked() {
            world.resource_mut::<ShaderGraphWindow>().frame = true;
        }
        let mut code = world.resource::<ShaderGraphWindow>().show_code;
        if ui.toggle_value(&mut code, "Generated Code").on_hover_text("The WGSL this graph becomes").changed() {
            world.resource_mut::<ShaderGraphWindow>().show_code = code;
        }
        if let Some((message, node)) = &shown.error {
            let text = match node {
                Some(n) => format!("⚠ {n}: {message}"),
                None => format!("⚠ {message}"),
            };
            let r = ui
                .add(egui::Label::new(egui::RichText::new(text).color(egui::Color32::from_rgb(235, 110, 100))).truncate().sense(egui::Sense::click()))
                .on_hover_text(format!("{message}\nClick to select the node."));
            if r.clicked()
                && let Some(n) = node
            {
                edits.push(Edit::Select(vec![Selected::Node(n.clone())]));
            }
        }
    });
}

/// The window's keys, while it (or its canvas) was pressed last.
fn keys(ui: &mut egui::Ui, win: &mut ShaderGraphWindow, shown: &Shown, edits: &mut Vec<Edit>) {
    use egui::{Key, Modifiers};
    if !win.window_focused {
        return;
    }
    // Before the editor's own Save / Undo / Redo take them.
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
        edits.push(Edit::Save);
    }
    let typing = ui.ctx().egui_wants_keyboard_input();
    if typing {
        return;
    }
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || i.consume_key(Modifiers::COMMAND, Key::Y)) {
        edits.push(Edit::Redo);
    }
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
        edits.push(Edit::Undo);
    }
    if !win.canvas_focused || win.create.is_some() {
        return;
    }
    let nodes: Vec<String> = win
        .selection
        .iter()
        .filter_map(|s| match s {
            Selected::Node(n) if n != editor_shaders::graph::OUTPUT_ID => Some(n.clone()),
            _ => None,
        })
        .collect();
    if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace)) {
        delete_selection(win, edits);
    }
    // (egui also turns Ctrl+C / X into copy / cut events for text fields;
    // none has the keyboard here: `typing` returned above.)
    if !nodes.is_empty() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::C)) {
        edits.push(Edit::Copy { ids: nodes.clone(), cut: false });
    }
    if !nodes.is_empty() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::X)) {
        edits.push(Edit::Copy { ids: nodes.clone(), cut: true });
    }
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::V)) {
        let at = graph_point(win, &shown.rel, ui.ctx().pointer_hover_pos());
        edits.push(Edit::Paste(at.round().to_array()));
    }
    if !nodes.is_empty() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::D)) {
        edits.push(Edit::Ops(vec![GraphOp::DuplicateNodes { ids: nodes, offset: [30.0, 30.0] }]));
    }
    if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F) || i.consume_key(Modifiers::NONE, Key::A)) {
        win.frame = true;
    }
    if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space))
        && let Some(p) = ui.ctx().pointer_hover_pos()
    {
        canvas::open_create_menu(win, &shown.rel, p, None);
    }
}

/// Delete what is selected: nodes (not the Output node), wires, properties.
fn delete_selection(win: &ShaderGraphWindow, edits: &mut Vec<Edit>) {
    let mut wires = Vec::new();
    let mut nodes = Vec::new();
    let mut properties = Vec::new();
    for s in &win.selection {
        match s {
            Selected::Node(n) if n != editor_shaders::graph::OUTPUT_ID => nodes.push(n.clone()),
            Selected::Node(_) => {}
            Selected::Edge { to, to_port } => wires.push(GraphOp::Disconnect { node: to.clone(), port: to_port.clone() }),
            Selected::Property(r) => properties.push(GraphOp::RemoveProperty { reference: r.clone() }),
        }
    }
    // Wires first, then nodes, then properties (which take their remaining Property nodes).
    let mut ops = wires;
    if !nodes.is_empty() {
        ops.push(GraphOp::RemoveNodes { ids: nodes });
    }
    ops.extend(properties);
    if !ops.is_empty() {
        edits.push(Edit::Ops(ops));
    }
    edits.push(Edit::Select(Vec::new()));
}

/// Do what the window asked for, in order.
fn apply(world: &mut World, rel: &str, edits: Vec<Edit>) {
    for e in edits {
        let result = match e {
            Edit::Ops(ops) => {
                sg::end_group(world, rel);
                let label = ops.first().map_or("", |o| o.label());
                sg::edit(world, rel, &ops, None).map(|created| {
                    // A node made from the menu or a property is selected.
                    if let Some(id) = created.first().and_then(|c| c.first()).cloned() {
                        let mut win = world.resource_mut::<ShaderGraphWindow>();
                        win.selection = vec![if label == "Add Property" { Selected::Property(id) } else { Selected::Node(id) }];
                    }
                })
            }
            Edit::Ongoing(op, key) => sg::edit(world, rel, &[op], Some(&key)).map(|_| ()),
            Edit::EndOngoing => {
                sg::end_group(world, rel);
                Ok(())
            }
            Edit::Undo => sg::undo(world, rel).map(|_| ()),
            Edit::Redo => sg::redo(world, rel).map(|_| ()),
            Edit::Save => sg::save(world, rel).map(|_| ()),
            Edit::Revert => sg::revert(world, rel),
            Edit::Select(items) => {
                world.resource_mut::<ShaderGraphWindow>().selection = items;
                Ok(())
            }
            Edit::Toggle(item) => {
                let mut win = world.resource_mut::<ShaderGraphWindow>();
                match win.selection.iter().position(|s| *s == item) {
                    Some(k) => {
                        win.selection.remove(k);
                    }
                    None => win.selection.push(item),
                }
                Ok(())
            }
            Edit::Copy { ids, cut } => copy(world, rel, &ids, cut),
            Edit::Paste(at) => paste(world, rel, at),
            Edit::Preview(node, on) => previews::set(world, rel, &node, on),
        };
        if let Err(e) = result {
            crate::state::set_status(world, format!("Shader Graph: {e}"));
        }
    }
}

/// Ctrl+C / Ctrl+X: the nodes as text on the system clipboard (cut: then
/// deleted, one undo step).
fn copy(world: &mut World, rel: &str, ids: &[String], cut: bool) -> Result<(), String> {
    let graph = sg::graph_now(world, rel).ok_or("the graph is not open")?;
    let clip = GraphClipboard::copy(&graph, ids).ok_or("nothing to copy (the Output node is never copied)")?;
    let count = clip.nodes.len();
    let mut clipboard = world.get_resource_mut::<bevy_egui::EguiClipboard>().ok_or("no clipboard")?;
    clipboard.set_text(&clip.to_text());
    if cut {
        let ids: Vec<String> = clip.nodes.iter().map(|n| n.id.clone()).collect();
        sg::end_group(world, rel);
        sg::edit_with(world, rel, "Cut", None, |g| editor_shaders::graph::ops::apply(g, &GraphOp::RemoveNodes { ids }))?;
        world.resource_mut::<ShaderGraphWindow>().selection.clear();
    }
    crate::state::set_status(world, format!("{} {count} node{}", if cut { "Cut" } else { "Copied" }, if count == 1 { "" } else { "s" }));
    Ok(())
}

/// Ctrl+V: the clipboard's nodes at `at` (graph units), selected; one undo step.
fn paste(world: &mut World, rel: &str, at: [f32; 2]) -> Result<(), String> {
    let text = world.get_resource_mut::<bevy_egui::EguiClipboard>().and_then(|mut c| c.get_text()).unwrap_or_default();
    let clipboard = GraphClipboard::from_text(&text)?;
    sg::end_group(world, rel);
    let created = sg::edit(world, rel, &[GraphOp::Paste { clipboard, at }], None)?;
    let ids = created.into_iter().next().unwrap_or_default();
    world.resource_mut::<ShaderGraphWindow>().selection = ids.into_iter().map(Selected::Node).collect();
    Ok(())
}

/// `editor.shadergraph_preview`: a node's preview on or off in the window.
pub fn m_shadergraph_preview(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = sg::graph_path(&crate::remote::p_str(&params, "path").unwrap_or_default())?;
    if world.get_resource::<ShaderGraphWindow>().and_then(|w| w.path.clone()).as_deref() != Some(rel.as_str()) {
        return Err(format!("the Shader Graph window doesn't show {rel}: open it first (editor.shadergraph_info with open: true)"));
    }
    if let Some(node) = crate::remote::p_str(&params, "node")
        && let Some(on) = crate::remote::p_bool(&params, "on")
    {
        previews::set(world, &rel, &node, on)?;
    }
    Ok(json!({ "path": rel, "previews": previews::status_json(world, &rel) }))
}

fn rect_json(r: egui::Rect, ppp: f32) -> Value {
    json!([r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp])
}

fn point_json(p: egui::Pos2, ppp: f32) -> Value {
    json!([p.x * ppp, p.y * ppp])
}

/// The window as drawn last, when it shows `rel` (window pixels, for
/// `editor.ui_click` / `ui_drag` on an `editor.screenshot region=window`).
pub fn drawn_json(world: &World, rel: &str) -> Option<Value> {
    let win = world.get_resource::<ShaderGraphWindow>()?;
    let d = win.drawn.as_ref().filter(|d| d.rel == rel)?;
    let ppp = world.resource::<crate::state::EditorState>().pixels_per_point.max(0.1);
    let selection: Vec<Value> = win
        .selection
        .iter()
        .map(|s| match s {
            Selected::Node(n) => json!({ "node": n }),
            Selected::Edge { to, to_port } => json!({ "edge": { "to": to, "to_port": to_port } }),
            Selected::Property(r) => json!({ "property": r }),
        })
        .collect();
    Some(json!({
        "canvas": rect_json(d.canvas, ppp),
        "zoom": d.zoom,
        "gesture": win.gesture.name(),
        "selection": selection,
        "nodes": d.nodes.iter().map(|(id, r)| {
            let mut v = json!({ "id": id, "rect": rect_json(*r, ppp), "header": point_json(egui::pos2(r.center().x, r.top() + 10.0 * d.zoom), ppp) });
            if let Some((_, p)) = d.previews.iter().find(|(n, _)| n == id) {
                v["preview"] = rect_json(*p, ppp);
            }
            v
        }).collect::<Vec<_>>(),
        "previews": previews::status_json(world, rel),
        "ports": d.ports.iter().map(|p| json!({ "node": p.node, "port": p.port, "output": p.output, "center": point_json(p.center, ppp) })).collect::<Vec<_>>(),
        "wires": d.wires.iter().map(|(e, p)| json!({ "from": e.from, "from_port": e.from_port, "to": e.to, "to_port": e.to_port, "point": point_json(*p, ppp) })).collect::<Vec<_>>(),
        "blackboard": d.blackboard.iter().map(|(r, rect)| json!({ "reference": r, "rect": rect_json(*rect, ppp) })).collect::<Vec<_>>(),
        "create_menu": d.create_menu.map(|r| rect_json(r, ppp)),
    }))
}
