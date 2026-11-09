//! The Animator window (Unity's): an Animator Controller as a graph. States
//! are rounded boxes (the default one orange), with Entry (green), Any State
//! (cyan) and Exit (red); transitions are arrows, one per pair of nodes and
//! direction (a triple head when it stands for several). The Layers /
//! Parameters panel is on the left.
//!
//! Pan with the middle button or Alt + left drag, zoom with the wheel (about
//! the pointer), drag nodes, drag on empty space to box-select. Right-click
//! empty space: Create State (Empty, or From Clip…: the clip picker);
//! right-click a state: Make Transition, Set as Layer Default State, Rename,
//! Delete. Delete deletes the selection, F2 renames, Esc cancels Make
//! Transition. A clip dropped from the Assets panel (a model's clip, or a
//! model: its first clip) makes a state that plays it, as in Unity.
//!
//! Which controller it shows: the selected object's Animator's, else the one
//! opened last ([`open`]: Window > Animator, a double-click in Assets, the
//! Open Animator buttons, a click in the graph). A selected state or
//! transition shows in the Inspector (`inspector/animator_view.rs`). Every
//! edit goes through `animator_ops` (one undo step each; a node drag is one).
//! While an Animator runs the controller (Play, or its preview), its state,
//! progress, transition and parameters show live.
//!
//! Layers (Unity's): the Layers panel lists the Base Layer and the layers
//! over it (+ adds one; each has its weight, Override / Additive blending and
//! Avatar Mask); clicking one shows its state machine in the graph (every
//! edit then goes to that layer). A state whose Motion is a blend tree reads
//! "Blend Tree"; double-click it for the tree view (`tree_view.rs`).

use std::collections::HashMap;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::animator::{AnimatorController, AnimatorLive, TransitionFrom, is_animator_file};
use serde_json::{Value, json};

use super::{EditorTab, EditorUiState};
use crate::animator_graph::{self as graph, GraphItem, GraphNode};
use crate::state::Selection;

mod tree_view;

pub use tree_view::{DrawnTree, TreeView};

const BACKGROUND: egui::Color32 = egui::Color32::from_gray(34);
const GRID: egui::Color32 = egui::Color32::from_gray(40);
const GRID_MAJOR: egui::Color32 = egui::Color32::from_gray(47);
const STATE_FILL: egui::Color32 = egui::Color32::from_gray(78);
const DEFAULT_FILL: egui::Color32 = egui::Color32::from_rgb(196, 106, 30);
const ENTRY_FILL: egui::Color32 = egui::Color32::from_rgb(46, 130, 62);
const ANY_FILL: egui::Color32 = egui::Color32::from_rgb(40, 138, 156);
const EXIT_FILL: egui::Color32 = egui::Color32::from_rgb(160, 52, 52);
const TEXT: egui::Color32 = egui::Color32::from_gray(235);
const CLIP_TEXT: egui::Color32 = egui::Color32::from_gray(200);
const ARROW: egui::Color32 = egui::Color32::from_gray(205);
const SELECTED: egui::Color32 = egui::Color32::from_rgb(95, 170, 255);
/// The running state, its progress bar and the transition being taken.
const LIVE: egui::Color32 = egui::Color32::from_rgb(60, 140, 235);
const RUBBER_BAND: egui::Color32 = egui::Color32::from_rgb(240, 240, 240);
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 2.5;
/// How close (points) a click must be to an arrow to hit it.
const ARROW_HIT: f32 = 6.0;

/// Pan and zoom of one controller's graph.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    /// The graph point at the middle of the canvas.
    pan: Vec2,
    zoom: f32,
}

/// What the pointer is doing in the graph (one at a time).
#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    /// Nodes being dragged: the controller when the drag began and how far
    /// they moved (graph units). Written as a draft each frame, saved (one
    /// undo step) when the button is let go.
    Drag { rel: String, layer: usize, base: AnimatorController, nodes: Vec<GraphNode>, moved: Vec2 },
    /// A selection rectangle from this point (screen).
    BoxSelect { from: egui::Pos2 },
    /// Make Transition: from this node to the state clicked next (Esc or a
    /// click on empty space cancels).
    MakeTransition { from: TransitionFrom },
}

impl Gesture {
    fn name(&self) -> &'static str {
        match self {
            Gesture::Idle => "idle",
            Gesture::Drag { .. } => "drag",
            Gesture::BoxSelect { .. } => "box_select",
            Gesture::MakeTransition { .. } => "make_transition",
        }
    }
}

/// What the graph's context menu (right-click on empty space or an arrow) is for.
#[derive(Clone, Debug)]
enum MenuTarget {
    /// Empty space at this graph point: Create State.
    Background(Vec2),
    Arrow(GraphItem),
}

/// The left panel's page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LeftPage {
    Layers,
    #[default]
    Parameters,
}

/// One node as drawn last (screen points).
#[derive(Clone, Debug)]
pub struct DrawnNode {
    pub node: GraphNode,
    pub rect: egui::Rect,
    /// Its center in graph units.
    pub position: Vec2,
}

/// One arrow as drawn last (screen points).
#[derive(Clone, Debug)]
pub struct DrawnArrow {
    pub from: TransitionFrom,
    pub to: String,
    pub transitions: Vec<usize>,
    pub start: egui::Pos2,
    pub end: egui::Pos2,
    /// A point on it to click (its arrowhead).
    pub point: egui::Pos2,
    /// A transition of a state to itself: drawn as a loop around `point`.
    pub self_loop: bool,
}

impl DrawnArrow {
    fn item(&self) -> GraphItem {
        GraphItem::Arrow { from: self.from.clone(), to: self.to.clone() }
    }

    fn hit(&self, p: egui::Pos2) -> bool {
        if self.self_loop {
            return (p.distance(self.point) - LOOP_RADIUS).abs() < ARROW_HIT || p.distance(self.point) < ARROW_HIT;
        }
        graph::distance_to_segment(v2(p), v2(self.start), v2(self.end)) < ARROW_HIT
    }
}

const LOOP_RADIUS: f32 = 12.0;

/// The graph as drawn last, for `editor.animator_graph`.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub controller: String,
    pub object: Option<Entity>,
    /// `Time<Real>` seconds when it was drawn.
    pub at: f64,
    pub canvas: egui::Rect,
    pub zoom: f32,
    pub nodes: Vec<DrawnNode>,
    pub arrows: Vec<DrawnArrow>,
}

/// The Animator window's state.
#[derive(Resource, Default)]
pub struct AnimatorWindow {
    /// The controller opened last ([`open`], a click in its graph): shown
    /// while the selection has no Animator.
    pub controller: Option<String>,
    /// The object it was opened for (its Animator's live view while the
    /// selection has none).
    pub object: Option<Entity>,
    /// Selected nodes and arrows of `controller` (the Inspector shows the last).
    pub selection: Vec<GraphItem>,
    views: HashMap<String, View>,
    gesture: Gesture,
    /// A state being renamed in the graph: (its name, the text typed).
    renaming: Option<(String, String)>,
    /// Where the rename field was drawn this UI pass (a press outside it
    /// keeps the name: `ui::rename`).
    pub(crate) rename_rect: Option<egui::Rect>,
    menu: Option<MenuTarget>,
    /// The graph was clicked last: Delete, F2 and Esc go to it (a click
    /// anywhere else ends it).
    focused: bool,
    left_page: LeftPage,
    pub drawn: Option<Drawn>,
    /// The layer shown (0 = the Base Layer) of `controller`.
    pub layer: usize,
    /// A blend tree view open instead of the layer's graph.
    pub tree: Option<TreeView>,
    /// Parameter values the tree view's point shows while no Animator runs
    /// (Unity's preview point), by parameter name.
    preview: HashMap<String, f32>,
    /// The Layers panel's rows as drawn last: (layer, rect).
    drawn_layers: Vec<(usize, egui::Rect)>,
    /// The tree view as drawn last, with `Time<Real>` seconds when it was.
    pub drawn_tree: Option<(f64, DrawnTree)>,
}

impl AnimatorWindow {
    /// The layer shown for the controller `rel` with `count` layers: the one
    /// picked when the window is on that controller, else the Base Layer.
    fn layer_for(&self, rel: &str, count: usize) -> usize {
        if self.controller.as_deref() == Some(rel) && self.layer < count { self.layer } else { 0 }
    }

    /// The blend tree view open for the controller `rel`, if any.
    fn tree_for(&self, rel: &str) -> Option<&TreeView> {
        self.tree.as_ref().filter(|_| self.controller.as_deref() == Some(rel))
    }
}

/// The live view of one layer, in the shape the graph reads (its state,
/// time and transition in the top-level fields).
fn live_for_layer(live: &AnimatorLive, layer: usize) -> AnimatorLive {
    let mut l = live.clone();
    if let Some(ll) = live.layer(layer) {
        l.state = ll.state.clone();
        l.state_time = ll.state_time;
        l.crossfading = ll.crossfading;
        l.transition = ll.transition;
    } else if layer > 0 {
        l.state.clear();
        l.transition = None;
    }
    l
}

fn v2(p: egui::Pos2) -> Vec2 {
    Vec2::new(p.x, p.y)
}

fn normalize(rel: &str) -> String {
    rel.trim().replace('\\', "/")
}

/// Show the controller `rel` in the Animator window (bring it to front),
/// for `object`'s Animator when given.
pub fn open(world: &mut World, rel: &str, object: Option<Entity>) {
    let rel = normalize(rel);
    {
        let mut win = world.get_resource_or_insert_with(AnimatorWindow::default);
        if win.controller.as_deref() != Some(rel.as_str()) {
            win.selection.clear();
            win.gesture = Gesture::Idle;
            win.renaming = None;
            win.layer = 0;
            win.tree = None;
        }
        win.controller = Some(rel);
        win.object = object;
    }
    super::request(world, super::UiRequest::ShowTab(EditorTab::Animator));
}

/// Files moved (`asset_ops::move_asset`): the controller shown, and the
/// pan / zoom kept per controller, follow a moved controller file.
/// `moved(path)` is the new path of a moved one, None for the others.
pub fn paths_moved(world: &mut World, moved: &dyn Fn(&str) -> Option<String>) {
    let Some(mut win) = world.get_resource_mut::<AnimatorWindow>() else { return };
    let new = win.controller.as_deref().and_then(moved);
    if new.is_some() {
        win.controller = new;
    }
    let views: Vec<(String, View)> = win.views.drain().collect();
    for (rel, view) in views {
        let key = moved(rel.as_str()).unwrap_or(rel);
        win.views.insert(key, view);
    }
}

/// [`open`] on layer `layer` of the controller (its state machine).
pub fn open_layer(world: &mut World, rel: &str, object: Option<Entity>, layer: usize) {
    open(world, rel, object);
    let mut win = world.resource_mut::<AnimatorWindow>();
    if win.layer != layer {
        win.selection.clear();
        win.layer = layer;
    }
    win.tree = None;
}

/// The controller the window shows and the object whose Animator runs it:
/// the selected object's Animator, else the controller opened last.
pub fn shown(world: &World) -> Option<(String, Option<Entity>)> {
    if let Some(e) = world.resource::<Selection>().primary()
        && world.get_entity(e).is_ok()
        && let Some(rel) = crate::animator_ops::animator_controller_of(world, e).filter(|r| !r.is_empty())
    {
        return Some((rel, Some(e)));
    }
    let win = world.get_resource::<AnimatorWindow>()?;
    let rel = win.controller.clone()?;
    let object = win
        .object
        .filter(|o| world.get_entity(*o).is_ok() && crate::animator_ops::animator_controller_of(world, *o).as_deref() == Some(rel.as_str()));
    Some((rel, object))
}

/// Select one node or arrow of the shown controller (from the Inspector's
/// lists): the Inspector shows it.
pub fn select(world: &mut World, item: GraphItem) {
    if let Some(mut win) = world.get_resource_mut::<AnimatorWindow>() {
        win.selection = vec![item];
    }
}

/// A state was renamed (in the Inspector): the selection follows it.
pub fn state_renamed(world: &mut World, old: &str, new: &str) {
    let Some(mut win) = world.get_resource_mut::<AnimatorWindow>() else { return };
    for item in win.selection.iter_mut() {
        match item {
            GraphItem::Node(GraphNode::State(s)) if s == old => *s = new.to_string(),
            GraphItem::Arrow { from, to } => {
                if *to == old {
                    *to = new.to_string();
                }
                if *from == TransitionFrom::State(old.to_string()) {
                    *from = TransitionFrom::State(new.to_string());
                }
            }
            _ => {}
        }
    }
}

/// Whether a state is being renamed in the graph.
pub(crate) fn rename_open(world: &World) -> bool {
    world.get_resource::<AnimatorWindow>().is_some_and(|w| w.renaming.is_some())
}

/// End the graph's state rename (`ui::rename`: a press outside its field
/// keeps the typed name, Escape the old one).
pub(crate) fn end_rename(world: &mut World, end: super::rename::RenameEnd) {
    let Some((old, text)) = world.get_resource_mut::<AnimatorWindow>().and_then(|mut w| w.renaming.take()) else { return };
    if end == super::rename::RenameEnd::Cancel {
        return;
    }
    let Some((rel, object)) = shown(world) else { return };
    let Some(full) = crate::animator_ops::current(world, &rel) else { return };
    world.resource_scope::<AnimatorWindow, _>(|world, mut win| {
        let layer = win.layer_for(&rel, full.layer_count());
        let Some(c) = full.layer_controller(layer) else { return };
        apply(world, &mut win, &rel, object, &c, layer, vec![Action::Rename(old, text)]);
    });
}

/// The Inspector shows something else (an object, an asset): the graph's
/// selection ends, like Unity's.
pub fn clear_selection(world: &mut World) {
    if let Some(mut win) = world.get_resource_mut::<AnimatorWindow>()
        && !win.selection.is_empty()
    {
        win.selection.clear();
    }
}

/// The Inspector for what is selected in the graph. False when nothing is.
pub fn inspector(ui: &mut egui::Ui, world: &mut World) -> bool {
    let Some(win) = world.get_resource::<AnimatorWindow>() else { return false };
    let (Some(item), Some(rel)) = (win.selection.last().cloned(), win.controller.clone()) else { return false };
    let layer = win.layer;
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("animator_item_scroll").show(ui, |ui| match &item {
        GraphItem::Node(GraphNode::State(name)) => super::inspector::animator_view::state_page(ui, world, &rel, layer, name),
        GraphItem::Node(node) => super::inspector::animator_view::special_node_page(ui, node),
        GraphItem::Arrow { from, to } => super::inspector::animator_view::arrow_page(ui, world, &rel, layer, from, to),
    });
    true
}

/// A state that plays `clip` (a reference), made at graph point `at` of the
/// controller `rel` (the clip picker's Create State > From Clip…): one undo
/// step; it becomes the selection.
pub(crate) fn create_state_from_clip(world: &mut World, rel: &str, clip: &str, at: Vec2) {
    let rel = normalize(rel);
    let Some(full) = crate::animator_ops::current(world, &rel) else { return };
    world.get_resource_or_insert_with(AnimatorWindow::default);
    world.resource_scope::<AnimatorWindow, _>(|world, mut win| {
        let object = win.object;
        let layer = win.layer_for(&rel, full.layer_count());
        let Some(c) = full.layer_controller(layer) else { return };
        let create = Action::CreateState { name: crate::animator_ops::state_name_for_clip(clip), clip: clip.to_string(), at };
        apply(world, &mut win, &rel, object, &c, layer, vec![create]);
    });
}

/// The clip a payload dropped on the graph gives: a model's clip row, or a
/// model file's first clip. Only looks (a drop takes the payload).
fn dropped_clip(ctx: &egui::Context, world: &mut World) -> Option<String> {
    if let Some(sub) = egui::DragAndDrop::payload::<super::assets::SubAssetPayload>(ctx) {
        return sub.0.clip_ref();
    }
    let file = egui::DragAndDrop::payload::<super::assets::AssetPayload>(ctx)?;
    if !crate::model_import::is_model_file(&file.relative) {
        return None;
    }
    let all = crate::animator_ops::all_models(world);
    crate::animator_ops::first_clip_ref(&file.relative, &all)
}

/// A graph edit asked for while drawing, done after.
enum Action {
    /// Select this item (`toggle`: Ctrl / Shift held).
    Select(GraphItem, bool),
    SelectAll(Vec<GraphItem>, bool),
    ClearSelection,
    StartTransition(TransitionFrom),
    AddTransition(TransitionFrom, String),
    SetDefault(String),
    StartRename(String),
    Rename(String, String),
    Delete(Vec<GraphItem>),
    CreateState { name: String, clip: String, at: Vec2 },
    /// Open the blend tree view of this state.
    OpenTree(String),
}

pub fn animator_tab(ui: &mut egui::Ui, world: &mut World, _s: &mut EditorUiState) {
    world.get_resource_or_insert_with(AnimatorWindow::default);
    let Some((rel, object)) = shown(world) else {
        world.resource_mut::<AnimatorWindow>().drawn = None;
        ui.centered_and_justified(|ui| {
            ui.weak(
                "No Animator Controller open.\nSelect an object with an Animator, double-click an .animator.ron file in Assets, \
                 or press Open Animator in the Inspector.",
            )
        });
        return;
    };
    let Some(c) = crate::animator_ops::current(world, &rel) else {
        world.resource_mut::<AnimatorWindow>().drawn = None;
        match crate::animator_ops::load_error(world, &rel) {
            Some(err) => ui.colored_label(egui::Color32::from_rgb(230, 110, 110), format!("Can't read {rel}: {err}")),
            None => ui.weak(format!("Loading {rel}…")),
        };
        return;
    };
    let full_live = object.and_then(|e| world.get::<AnimatorLive>(e).filter(|l| l.ready).cloned());
    let layer = world.resource::<AnimatorWindow>().layer_for(&rel, c.layer_count());
    let live = full_live.as_ref().map(|l| live_for_layer(l, layer));
    let full = c;
    let Some(c) = full.layer_controller(layer) else { return };

    let mut page = world.resource::<AnimatorWindow>().left_page;
    let mut layer_actions: Vec<LayerAction> = Vec::new();
    egui::Panel::left("animator_left_panel").resizable(true).default_size(240.0).size_range(150.0..=480.0).show_inside(ui, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut page, LeftPage::Layers, "Layers");
            ui.selectable_value(&mut page, LeftPage::Parameters, "Parameters");
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("animator_left_scroll").show(ui, |ui| match page {
            LeftPage::Layers => {
                let rows = layers_panel(ui, world, &rel, &full, layer, full_live.as_ref(), &mut layer_actions);
                world.resource_mut::<AnimatorWindow>().drawn_layers = rows;
            }
            LeftPage::Parameters => {
                super::inspector::animator_view::parameters_panel(ui, world, &rel, object.filter(|_| live.is_some()));
            }
        });
    });
    world.resource_mut::<AnimatorWindow>().left_page = page;
    if page != LeftPage::Layers {
        world.resource_mut::<AnimatorWindow>().drawn_layers.clear();
    }
    // (The graph below still shows this frame's layer; the next frame shows the change.)
    apply_layer_actions(world, &rel, object, &full, layer_actions);

    // A blend tree view instead of the graph.
    let tree = world.resource::<AnimatorWindow>().tree_for(&rel).cloned();
    if let Some(view) = tree {
        if tree_tab(ui, world, object, &full, layer, &view, live.as_ref()) {
            return;
        }
        world.resource_mut::<AnimatorWindow>().tree = None;
    }
    world.resource_mut::<AnimatorWindow>().drawn_tree = None;

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(full.layer_name(layer).unwrap_or(editor_runtime::animator::BASE_LAYER)).strong());
        ui.weak(rel.as_str()).on_hover_text("The Animator Controller file");
        if let Some(e) = object {
            ui.weak(format!("· {}", crate::ops::entity_label(world, e))).on_hover_text("The object whose Animator plays it");
        }
        if live.is_some() {
            ui.colored_label(LIVE, "Live").on_hover_text("Its Animator runs (Play, or its preview): the blue state plays now");
        }
        let problems = full.problems();
        if !problems.is_empty() {
            ui.colored_label(egui::Color32::from_rgb(230, 180, 90), format!("⚠ {}", problems.len())).on_hover_text(problems.join("\n"));
        }
    });
    world.resource_scope::<AnimatorWindow, _>(|world, mut win| {
        canvas(ui, world, &mut win, &rel, object, &c, layer, live.as_ref());
    });
}

/// What the Layers panel asked for, done after it was drawn.
enum LayerAction {
    Select(usize),
    Add,
    Remove(usize),
    /// A layer's settings edited (`finished`: written as one undo step).
    Edit { layer: usize, value: editor_runtime::animator::AnimatorLayer, finished: bool },
}

/// The Layers panel: the Base Layer and the layers over it (click one to
/// show it), each layer's weight, blending and mask; + adds a layer.
/// Returns where each row was drawn.
#[allow(clippy::too_many_arguments)]
fn layers_panel(
    ui: &mut egui::Ui,
    world: &mut World,
    rel: &str,
    c: &AnimatorController,
    shown: usize,
    live: Option<&AnimatorLive>,
    actions: &mut Vec<LayerAction>,
) -> Vec<(usize, egui::Rect)> {
    let mut rows = Vec::new();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Layers").strong())
            .on_hover_text("Unity's Animator layers: each runs its own states; a layer goes over the ones above it in this list by its weight, on its mask's bones");
        if ui.small_button("+").on_hover_text("Add a layer (its own state machine over the ones above)").clicked() {
            actions.push(LayerAction::Add);
        }
    });
    for k in 0..c.layer_count() {
        let name = c.layer_name(k).unwrap_or("?").to_string();
        ui.push_id(("animator_layer", k), |ui| {
            let frame = egui::Frame::group(ui.style()).fill(if k == shown { ui.visuals().selection.bg_fill.gamma_multiply(0.35) } else { egui::Color32::TRANSPARENT });
            let r = frame
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if ui.selectable_label(k == shown, egui::RichText::new(&name).strong()).on_hover_text("Show its state machine").clicked() && k != shown {
                            actions.push(LayerAction::Select(k));
                        }
                        if let Some(l) = live.and_then(|l| l.layer(k)) {
                            ui.weak(format!("{} {:.2}", l.state, l.state_time));
                        }
                        if k > 0 && ui.small_button("✖").on_hover_text("Remove this layer").clicked() {
                            actions.push(LayerAction::Remove(k));
                        }
                    });
                    let Some(layer) = k.checked_sub(1).and_then(|i| c.layers.get(i)) else {
                        ui.weak("Weight 1 (the base)");
                        return;
                    };
                    let mut edited = layer.clone();
                    let mut finished = false;
                    let mut changed = false;
                    ui.horizontal(|ui| {
                        ui.label("Weight");
                        let r = ui.add(egui::Slider::new(&mut edited.weight, 0.0..=1.0).max_decimals(2));
                        changed |= r.changed();
                        finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                    });
                    ui.horizontal(|ui| {
                        ui.label("Blending");
                        egui::ComboBox::from_id_salt("blending").selected_text(format!("{:?}", edited.blending)).width(90.0).show_ui(ui, |ui| {
                            for b in [editor_runtime::animator::LayerBlending::Override, editor_runtime::animator::LayerBlending::Additive] {
                                if ui.selectable_label(edited.blending == b, format!("{b:?}")).clicked() && edited.blending != b {
                                    edited.blending = b;
                                    changed = true;
                                    finished = true;
                                }
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Mask").on_hover_text("An Avatar Mask (Assets > Create > Avatar Mask): the bones this layer drives; None: all");
                        let text = if edited.mask.is_empty() { "None".to_string() } else { edited.mask.rsplit('/').next().unwrap_or(&edited.mask).to_string() };
                        egui::ComboBox::from_id_salt("mask").selected_text(text).width(130.0).show_ui(ui, |ui| {
                            if ui.selectable_label(edited.mask.is_empty(), "None").clicked() && !edited.mask.is_empty() {
                                edited.mask.clear();
                                changed = true;
                                finished = true;
                            }
                            // (The project's masks, listed while the list is open.)
                            let (_, files) = crate::quick_search::asset_files(world);
                            let masks: Vec<String> = files.into_iter().filter(|f| editor_runtime::animator::is_mask_file(f)).collect();
                            if masks.is_empty() {
                                ui.weak("No Avatar Mask yet: Assets > Create > Avatar Mask");
                            }
                            for m in &masks {
                                if ui.selectable_label(edited.mask == *m, m.as_str()).clicked() && edited.mask != *m {
                                    edited.mask = m.clone();
                                    changed = true;
                                    finished = true;
                                }
                            }
                        });
                    });
                    // The name is applied when its field is left.
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        let id = ui.id().with(("layer_name", rel, k));
                        let mut text = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| edited.name.clone());
                        let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(120.0));
                        if r.has_focus() {
                            ui.data_mut(|d| d.insert_temp(id, text.clone()));
                        }
                        if r.lost_focus() {
                            ui.data_mut(|d| d.remove::<String>(id));
                            let text = text.trim().to_string();
                            if !text.is_empty() && text != edited.name && c.layer_index(&text).is_none() {
                                edited.name = text;
                                changed = true;
                                finished = true;
                            }
                        }
                    });
                    if changed || finished {
                        actions.push(LayerAction::Edit { layer: k, value: edited, finished });
                    }
                })
                .response;
            rows.push((k, r.rect));
        });
    }
    rows
}

/// Do what the Layers panel asked for: show a layer, or edit the layers
/// (each finished edit one undo step).
fn apply_layer_actions(world: &mut World, rel: &str, object: Option<Entity>, c: &AnimatorController, actions: Vec<LayerAction>) {
    for action in actions {
        match action {
            LayerAction::Select(k) => {
                let mut win = world.resource_mut::<AnimatorWindow>();
                win.controller = Some(rel.to_string());
                win.object = object;
                win.layer = k;
                win.tree = None;
                win.selection.clear();
                win.gesture = Gesture::Idle;
            }
            LayerAction::Add => {
                let mut edited = c.clone();
                let base = "New Layer";
                let name = if c.layer_index(base).is_none() {
                    base.to_string()
                } else {
                    (2..).map(|n| format!("{base} {n}")).find(|n| c.layer_index(n).is_none()).unwrap_or_default()
                };
                edited.layers.push(editor_runtime::animator::AnimatorLayer { name, ..default() });
                let k = edited.layer_count() - 1;
                crate::animator_ops::edit_as(world, rel, edited, true, "Add Layer");
                let mut win = world.resource_mut::<AnimatorWindow>();
                win.controller = Some(rel.to_string());
                win.object = object;
                win.layer = k;
                win.tree = None;
                win.selection.clear();
            }
            LayerAction::Remove(k) => {
                let mut edited = c.clone();
                if k >= 1 && k <= edited.layers.len() {
                    edited.layers.remove(k - 1);
                    crate::animator_ops::edit_as(world, rel, edited, true, "Remove Layer");
                }
                let mut win = world.resource_mut::<AnimatorWindow>();
                if win.layer >= k {
                    win.layer = win.layer.saturating_sub(1);
                    win.selection.clear();
                    win.tree = None;
                }
            }
            LayerAction::Edit { layer, value, finished } => {
                let mut edited = c.clone();
                if let Some(l) = layer.checked_sub(1).and_then(|i| edited.layers.get_mut(i)) {
                    *l = value;
                    crate::animator_ops::edit_as(world, rel, edited, finished, "Edit Layer");
                }
            }
        }
    }
}

/// The blend tree view for `view` (a state of layer `layer`). False when
/// it can't show (the state or its tree is gone): the graph shows instead.
#[allow(clippy::too_many_arguments)]
fn tree_tab(
    ui: &mut egui::Ui,
    world: &mut World,
    object: Option<Entity>,
    full: &AnimatorController,
    layer: usize,
    view: &TreeView,
    live: Option<&AnimatorLive>,
) -> bool {
    let Some(layer_view) = full.layer_view(layer) else { return false };
    let Some(state) = layer_view.state_index(&view.state).map(|i| &layer_view.states[i]) else { return false };
    let Some(tree) = state.blend_tree.as_ref().and_then(|t| t.at(&view.path)) else { return false };
    // The point: the running Animator's parameters, else the preview's (the defaults until dragged).
    let defaults = editor_runtime::animator::AnimatorParams::for_controller(full, &Default::default());
    let preview = &world.resource::<AnimatorWindow>().preview;
    let value = |name: &str| -> f32 {
        match live {
            Some(l) => l.parameters.float(name),
            None => preview.get(name).copied().unwrap_or_else(|| defaults.float(name)),
        }
    };
    let point = Vec2::new(value(&tree.parameter), if tree.kind.is_2d() { value(&tree.parameter_y) } else { 0.0 });
    let mut crumbs = vec![full.layer_name(layer).unwrap_or("?").to_string(), view.state.clone()];
    crumbs.extend(view.path.iter().map(|i| format!("Blend Tree {}", i + 1)));
    let (action, drawn) = tree_view::draw(ui, tree, view, &crumbs, point);
    let tree_kind_2d = tree.kind.is_2d();
    let (px, py) = (tree.parameter.clone(), tree.parameter_y.clone());
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    world.resource_mut::<AnimatorWindow>().drawn_tree = Some((now, drawn));
    match action {
        Some(tree_view::TreeAction::Back) => world.resource_mut::<AnimatorWindow>().tree = None,
        Some(tree_view::TreeAction::Up(depth)) => {
            if let Some(t) = world.resource_mut::<AnimatorWindow>().tree.as_mut() {
                t.path.truncate(depth);
            }
        }
        Some(tree_view::TreeAction::Open(i)) => {
            if let Some(t) = world.resource_mut::<AnimatorWindow>().tree.as_mut() {
                t.path.push(i);
            }
        }
        Some(tree_view::TreeAction::Point(p)) => {
            let set = [(px, p.x), (py, p.y)];
            for (name, v) in set.into_iter().take(if tree_kind_2d { 2 } else { 1 }) {
                if name.is_empty() {
                    continue;
                }
                match (live, object) {
                    (Some(_), Some(e)) => {
                        let value = match full.parameter(&name).map(|p| p.default) {
                            Some(editor_runtime::animator::AnimatorValue::Int(_)) => editor_runtime::animator::AnimatorValue::Int(v.round() as i32),
                            _ => editor_runtime::animator::AnimatorValue::Float(v),
                        };
                        crate::animator_ops::set_live_parameter(world, e, &name, value);
                    }
                    _ => {
                        world.resource_mut::<AnimatorWindow>().preview.insert(name, v);
                    }
                }
            }
        }
        None => {}
    }
    true
}

/// Unity's arrowhead: a filled triangle in the middle of the line.
fn arrow_head(painter: &egui::Painter, at: egui::Pos2, dir: egui::Vec2, size: f32, color: egui::Color32) {
    let n = egui::vec2(-dir.y, dir.x);
    let tip = at + dir * size;
    let back = at - dir * size;
    painter.add(egui::Shape::convex_polygon(vec![tip, back + n * size, back - n * size], color, egui::Stroke::NONE));
}

/// One arrow: a line with one head, or three for several transitions.
fn paint_arrow(painter: &egui::Painter, a: &DrawnArrow, count: usize, zoom: f32, color: egui::Color32, width: f32) {
    let size = (5.0 * zoom).clamp(3.0, 9.0);
    if a.self_loop {
        painter.circle_stroke(a.point, LOOP_RADIUS, egui::Stroke::new(width, color));
        arrow_head(painter, a.point + egui::vec2(LOOP_RADIUS, 0.0), egui::vec2(0.0, 1.0), size, color);
        return;
    }
    painter.line_segment([a.start, a.end], egui::Stroke::new(width, color));
    let dir = (a.end - a.start).normalized();
    if count > 1 {
        for k in [-1.0, 0.0, 1.0] {
            arrow_head(painter, a.point + dir * (k * size * 1.7), dir, size, color);
        }
    } else {
        arrow_head(painter, a.point, dir, size, color);
    }
}

#[allow(clippy::too_many_arguments)]
fn canvas(
    ui: &mut egui::Ui,
    world: &mut World,
    win: &mut AnimatorWindow,
    rel: &str,
    object: Option<Entity>,
    c: &AnimatorController,
    layer: usize,
    live: Option<&AnimatorLive>,
) {
    let (canvas, bg) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let modifiers = ui.input(|i| i.modifiers);
    let toggle = modifiers.ctrl || modifiers.shift || modifiers.command;
    let layout = graph::layout(c);
    // The selection belongs to the controller opened last.
    if win.controller.as_deref() != Some(rel) {
        win.selection.clear();
        if !matches!(win.gesture, Gesture::Idle) {
            win.gesture = Gesture::Idle;
        }
    }

    // Pan and zoom (one view per controller and layer).
    let view_key = format!("{rel}#{layer}");
    // A graph seen first is framed: all of it in view (zoomed out if it is
    // bigger than the panel, never in), as Unity opens a state machine.
    let view = *win.views.entry(view_key.clone()).or_insert_with(|| {
        let b = graph::bounds(c, &layout);
        if b.is_empty() {
            return View { pan: Vec2::ZERO, zoom: 1.0 };
        }
        const MARGIN: f32 = 40.0;
        let fit = (canvas.width() / (b.width() + 2.0 * MARGIN)).min(canvas.height() / (b.height() + 2.0 * MARGIN));
        View { pan: b.center(), zoom: fit.clamp(MIN_ZOOM, 1.0) }
    });
    let mut new_view = view;
    if bg.contains_pointer() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = pinch * (scroll * 0.0015).exp();
        if (factor - 1.0).abs() > 1e-4
            && let Some(p) = ui.ctx().pointer_hover_pos()
        {
            let zoom = (view.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            // The graph point under the pointer stays there.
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
    let to_screen = |p: Vec2| canvas.center() + egui::vec2(p.x - view.pan.x, p.y - view.pan.y) * view.zoom;
    let to_graph = |p: egui::Pos2| view.pan + Vec2::new(p.x - canvas.center().x, p.y - canvas.center().y) / view.zoom;

    // Where everything is on screen.
    let nodes: Vec<DrawnNode> = layout
        .nodes(c)
        .into_iter()
        .map(|(node, p)| {
            let size = node.size() * view.zoom;
            DrawnNode { rect: egui::Rect::from_center_size(to_screen(p), egui::vec2(size.x, size.y)), node, position: p }
        })
        .collect();
    let arrows_data = graph::arrows(c);
    let mut arrows: Vec<DrawnArrow> = Vec::new();
    for a in &arrows_data {
        let from = graph::from_node(&a.from);
        let to = GraphNode::State(a.to.clone());
        let (Some(fp), Some(tp)) = (layout.position(c, &from), layout.position(c, &to)) else { continue };
        if from == to {
            let top = to_screen(fp) - egui::vec2(0.0, from.size().y * view.zoom / 2.0 + LOOP_RADIUS - 2.0);
            arrows.push(DrawnArrow { from: a.from.clone(), to: a.to.clone(), transitions: a.transitions.clone(), start: top, end: top, point: top, self_loop: true });
            continue;
        }
        let (s, e) = graph::arrow_ends(fp, from.size(), tp, to.size(), graph::is_two_way(&arrows_data, a));
        let (start, end) = (to_screen(s), to_screen(e));
        arrows.push(DrawnArrow {
            from: a.from.clone(),
            to: a.to.clone(),
            transitions: a.transitions.clone(),
            start,
            end,
            point: start + (end - start) / 2.0,
            self_loop: false,
        });
    }
    let arrow_at = |p: egui::Pos2| arrows.iter().rev().find(|a| a.hit(p));

    let mut actions: Vec<Action> = Vec::new();
    // Which part of the editor was clicked last (keys go there).
    if ui.input(|i| i.pointer.any_pressed()) {
        win.focused = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| canvas.contains(p));
    }

    // A clip dragged from the Assets panel: a state that plays it, where it is let go.
    if bg.contains_pointer()
        && egui::DragAndDrop::has_any_payload(ui.ctx())
        && let Some(clip) = dropped_clip(ui.ctx(), world)
    {
        ui.painter().rect_stroke(canvas.shrink(1.0), 0.0, egui::Stroke::new(1.5f32, egui::Color32::from_rgb(110, 200, 120)), egui::StrokeKind::Inside);
        if ui.input(|i| i.pointer.any_released()) {
            egui::DragAndDrop::clear_payload(ui.ctx());
            let at = ui.input(|i| i.pointer.latest_pos()).map(to_graph).unwrap_or(view.pan);
            actions.push(Action::CreateState { name: crate::animator_ops::state_name_for_clip(&clip), clip, at });
        }
    }
    // Empty space and arrows.
    if bg.clicked() {
        let making = matches!(win.gesture, Gesture::MakeTransition { .. });
        match bg.interact_pointer_pos().and_then(arrow_at) {
            _ if making => win.gesture = Gesture::Idle,
            Some(a) => actions.push(Action::Select(a.item(), toggle)),
            None if !toggle => actions.push(Action::ClearSelection),
            None => {}
        }
    }
    if bg.secondary_clicked() {
        if matches!(win.gesture, Gesture::MakeTransition { .. }) {
            win.gesture = Gesture::Idle;
        }
        let p = bg.interact_pointer_pos().unwrap_or(canvas.center());
        win.menu = Some(match arrow_at(p) {
            Some(a) => {
                actions.push(Action::Select(a.item(), false));
                MenuTarget::Arrow(a.item())
            }
            None => MenuTarget::Background(to_graph(p)),
        });
    }
    if bg.drag_started_by(egui::PointerButton::Primary) && !modifiers.alt && matches!(win.gesture, Gesture::Idle) {
        let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(canvas.center());
        win.gesture = Gesture::BoxSelect { from };
    }
    let mut box_rect = None;
    if let Gesture::BoxSelect { from } = win.gesture {
        let to = ui.ctx().pointer_hover_pos().unwrap_or(from);
        let r = egui::Rect::from_two_pos(from, to);
        if bg.drag_stopped() {
            let area = bevy::math::Rect::from_corners(to_graph(r.min), to_graph(r.max));
            let picked = graph::nodes_in(c, &layout, area).into_iter().map(GraphItem::Node).collect();
            actions.push(Action::SelectAll(picked, toggle));
            win.gesture = Gesture::Idle;
        } else {
            box_rect = Some(r);
        }
    }

    // Paint: background, grid, arrows.
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 0.0, BACKGROUND);
    for (step, color) in [(20.0, GRID), (100.0, GRID_MAJOR)] {
        let s = step * view.zoom;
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
    let selected_here = |item: &GraphItem| win.selection.contains(item);
    let live_transition = live.and_then(|l| l.transition);
    // Entry goes to the default state.
    if let (Some(entry), Some(default)) = (
        nodes.iter().find(|n| n.node == GraphNode::Entry),
        nodes.iter().find(|n| n.node == GraphNode::State(c.default_state.clone())),
    ) {
        let (s, e) = graph::arrow_ends(entry.position, GraphNode::Entry.size(), default.position, graph::STATE_SIZE, false);
        let entry_arrow = DrawnArrow {
            from: TransitionFrom::AnyState,
            to: String::new(),
            transitions: Vec::new(),
            start: to_screen(s),
            end: to_screen(e),
            point: to_screen((s + e) / 2.0),
            self_loop: false,
        };
        paint_arrow(&painter, &entry_arrow, 1, view.zoom, DEFAULT_FILL, 1.5);
    }
    for a in &arrows {
        let in_progress = live_transition.is_some_and(|t| a.transitions.contains(&t));
        let (color, width) = if in_progress {
            (LIVE, 3.0)
        } else if selected_here(&a.item()) {
            (SELECTED, 2.5)
        } else {
            (ARROW, 1.5)
        };
        paint_arrow(&painter, a, a.transitions.len(), view.zoom, color, width);
    }
    // Make Transition: a rubber band from the node to the pointer.
    if let Gesture::MakeTransition { from } = &win.gesture
        && let Some(n) = nodes.iter().find(|n| n.node == graph::from_node(from))
        && let Some(p) = ui.ctx().pointer_hover_pos()
    {
        let dir = (p - n.rect.center()).normalized();
        painter.line_segment([n.rect.center(), p], egui::Stroke::new(2.0f32, RUBBER_BAND));
        arrow_head(&painter, n.rect.center() + (p - n.rect.center()) / 2.0, dir, 6.0, RUBBER_BAND);
        ui.ctx().request_repaint();
    }

    // Nodes.
    let text_size = 13.0 * view.zoom;
    for (k, n) in nodes.iter().enumerate() {
        let Some(hit) = Some(n.rect.intersect(canvas)).filter(|r| r.is_positive()) else { continue };
        let resp = ui.interact(hit, ui.id().with(("animator_node", rel, k, n.node.label())), egui::Sense::click_and_drag());
        let label = n.node.label().to_string();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
        let item = GraphItem::Node(n.node.clone());
        let is_default = matches!(&n.node, GraphNode::State(s) if *s == c.default_state);
        let fill = match &n.node {
            GraphNode::State(_) if is_default => DEFAULT_FILL,
            GraphNode::State(_) => STATE_FILL,
            GraphNode::Entry => ENTRY_FILL,
            GraphNode::AnyState => ANY_FILL,
            GraphNode::Exit => EXIT_FILL,
        };
        let radius = (6.0 * view.zoom).clamp(2.0, 10.0);
        let current = live.is_some_and(|l| matches!(&n.node, GraphNode::State(s) if *s == l.state));
        let fill = if resp.hovered() { fill.gamma_multiply(1.15) } else { fill };
        painter.rect_filled(n.rect, radius, fill);
        if current {
            painter.rect_stroke(n.rect, radius, egui::Stroke::new(3.0f32, LIVE), egui::StrokeKind::Outside);
        }
        if selected_here(&item) {
            painter.rect_stroke(n.rect.expand(if current { 3.0 } else { 0.0 }), radius, egui::Stroke::new(2.0f32, SELECTED), egui::StrokeKind::Outside);
        }
        let state = match &n.node {
            GraphNode::State(s) => c.state_index(s).map(|i| &c.states[i]),
            _ => None,
        };
        // Unity's blue bar: how far the running state's clip has played.
        if current && let (Some(l), Some(s)) = (live, state) {
            let f = if s.looped { l.state_time.fract() } else { l.state_time.clamp(0.0, 1.0) };
            let bar = egui::Rect::from_min_max(
                egui::pos2(n.rect.left() + 4.0, n.rect.bottom() - 6.0 * view.zoom.max(0.5)),
                egui::pos2(n.rect.right() - 4.0, n.rect.bottom() - 3.0),
            );
            painter.rect_filled(bar, 1.0, egui::Color32::from_black_alpha(90));
            painter.rect_filled(egui::Rect::from_min_max(bar.min, egui::pos2(bar.left() + bar.width() * f, bar.bottom())), 1.0, LIVE);
            ui.ctx().request_repaint();
        }
        let renaming = matches!((&win.renaming, &n.node), (Some((old, _)), GraphNode::State(s)) if old == s);
        if renaming {
            if let Some((old, text)) = win.renaming.as_mut() {
                let r = ui.put(n.rect.shrink(4.0), egui::TextEdit::singleline(text).font(egui::FontId::proportional(text_size.clamp(9.0, 20.0))));
                win.rename_rect = Some(r.rect);
                if r.lost_focus() {
                    // (Escape taken here, so it doesn't also clear the selection.)
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                        actions.push(Action::Rename(old.clone(), old.clone()));
                    } else {
                        actions.push(Action::Rename(old.clone(), text.clone()));
                    }
                } else if !r.has_focus() {
                    r.request_focus();
                }
            }
        } else if text_size >= 4.0 {
            let has_clip = state.is_some_and(|s| s.blend_tree.is_some() || !s.clip.is_empty()) && view.zoom >= 0.5;
            let name_at = if has_clip { n.rect.center() - egui::vec2(0.0, 6.0 * view.zoom) } else { n.rect.center() };
            painter.text(name_at, egui::Align2::CENTER_CENTER, n.node.label(), egui::FontId::proportional(text_size), TEXT);
            if let Some(s) = state.filter(|_| has_clip) {
                let clip = match &s.blend_tree {
                    Some(t) => format!("Blend Tree ({})", t.kind.label()),
                    None => crate::animator_ops::clip_label(&s.clip),
                };
                painter.text(
                    n.rect.center() + egui::vec2(0.0, 9.0 * view.zoom),
                    egui::Align2::CENTER_CENTER,
                    clip,
                    egui::FontId::proportional(10.0 * view.zoom),
                    CLIP_TEXT,
                );
            }
        }

        // What the node does with the pointer.
        if panning(&resp) {
            new_view.pan -= Vec2::new(resp.drag_delta().x, resp.drag_delta().y) / view.zoom;
        } else if resp.clicked() {
            let making = match &win.gesture {
                Gesture::MakeTransition { from } => Some(from.clone()),
                _ => None,
            };
            match (making, &n.node) {
                (Some(from), GraphNode::State(to)) => {
                    actions.push(Action::AddTransition(from, to.clone()));
                    win.gesture = Gesture::Idle;
                }
                (Some(_), _) => win.gesture = Gesture::Idle,
                (None, _) => actions.push(Action::Select(item.clone(), toggle)),
            }
        } else if resp.secondary_clicked() && !selected_here(&item) {
            actions.push(Action::Select(item.clone(), false));
        }
        // Unity: double-click a blend-tree state to open its tree.
        if resp.double_clicked()
            && let Some(s) = state.filter(|s| s.blend_tree.is_some())
        {
            actions.push(Action::OpenTree(s.name.clone()));
        }
        if resp.drag_started_by(egui::PointerButton::Primary) && !modifiers.alt && matches!(win.gesture, Gesture::Idle) {
            let mut moving: Vec<GraphNode> = win
                .selection
                .iter()
                .filter_map(|i| match i {
                    GraphItem::Node(node) => Some(node.clone()),
                    GraphItem::Arrow { .. } => None,
                })
                .collect();
            if !moving.contains(&n.node) {
                moving = vec![n.node.clone()];
                actions.push(Action::Select(item.clone(), false));
            }
            win.gesture = Gesture::Drag { rel: rel.to_string(), layer, base: c.clone(), nodes: moving, moved: Vec2::ZERO };
        }
        if let Gesture::Drag { rel: drag_rel, layer: drag_layer, base, nodes: moving, moved } = &mut win.gesture
            && moving.contains(&n.node)
            && (resp.dragged_by(egui::PointerButton::Primary) || resp.drag_stopped())
        {
            *moved += Vec2::new(resp.drag_delta().x, resp.drag_delta().y) / view.zoom;
            let mut edited = base.clone();
            graph::move_nodes(&mut edited, moving, *moved);
            let finished = resp.drag_stopped();
            let label = if moving.len() == 1 { "Move State" } else { "Move States" };
            let (drag_rel, drag_layer) = (drag_rel.clone(), *drag_layer);
            if finished {
                win.gesture = Gesture::Idle;
            }
            crate::animator_ops::edit_layer(world, &drag_rel, drag_layer, edited, finished, Some(label));
        }
        match &n.node {
            GraphNode::State(name) => {
                resp.context_menu(|ui| {
                    if ui.button("Make Transition").on_hover_text("Then click the state to go to (Esc cancels)").clicked() {
                        actions.push(Action::StartTransition(TransitionFrom::State(name.clone())));
                        ui.close();
                    }
                    if ui.add_enabled(!is_default, egui::Button::new("Set as Layer Default State")).clicked() {
                        actions.push(Action::SetDefault(name.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Rename").clicked() {
                        actions.push(Action::StartRename(name.clone()));
                        ui.close();
                    }
                    if ui.button("Delete").clicked() {
                        let mut items = win.selection.clone();
                        if !items.contains(&item) {
                            items = vec![item.clone()];
                        }
                        actions.push(Action::Delete(items));
                        ui.close();
                    }
                });
            }
            GraphNode::AnyState => {
                resp.context_menu(|ui| {
                    if ui.button("Make Transition").on_hover_text("Then click the state to go to (Esc cancels)").clicked() {
                        actions.push(Action::StartTransition(TransitionFrom::AnyState));
                        ui.close();
                    }
                });
            }
            GraphNode::Entry | GraphNode::Exit => {}
        }
    }
    if let Some(r) = box_rect {
        painter.rect_filled(r, 0.0, SELECTED.gamma_multiply(0.12));
        painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0f32, SELECTED), egui::StrokeKind::Inside);
    }
    // The button was let go where the dragged node or the canvas did not
    // see it (the node went away, the canvas shrank): the drag ends here,
    // its draft saved.
    if ui.input(|i| i.pointer.primary_released()) {
        match std::mem::take(&mut win.gesture) {
            Gesture::Drag { .. } => crate::animator_ops::flush_now(world),
            Gesture::BoxSelect { .. } => {}
            other => win.gesture = other,
        }
    }

    // Right-click on empty space or an arrow.
    let menu = win.menu.clone();
    bg.context_menu(|ui| match &menu {
        Some(MenuTarget::Background(at)) => {
            ui.menu_button("Create State", |ui| {
                if ui.button("Empty").clicked() {
                    actions.push(Action::CreateState { name: "New State".into(), clip: String::new(), at: *at });
                    ui.close();
                }
                if ui
                    .button("From Clip…")
                    .on_hover_text("Pick a clip of any model in the project (the ones of the objects using this controller first); or drop a clip from the Assets panel on the graph")
                    .clicked()
                {
                    super::clip_field::open_for_new_state(world, rel, *at);
                    ui.close();
                }
            });
        }
        Some(MenuTarget::Arrow(item)) => {
            if ui.button("Delete").clicked() {
                actions.push(Action::Delete(vec![item.clone()]));
                ui.close();
            }
        }
        None => {
            ui.close();
        }
    });

    // Keys, while the graph has the focus and no text field does.
    if win.focused && !ui.ctx().egui_wants_keyboard_input() {
        let deletable: Vec<GraphItem> = win.selection.iter().filter(|i| graph::deletable(i)).cloned().collect();
        if !deletable.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
            actions.push(Action::Delete(deletable));
        }
        if let [GraphItem::Node(GraphNode::State(name))] = win.selection.as_slice()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2))
        {
            actions.push(Action::StartRename(name.clone()));
        }
        if matches!(win.gesture, Gesture::MakeTransition { .. }) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            win.gesture = Gesture::Idle;
        }
    }

    win.views.insert(view_key, new_view);
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    win.drawn = Some(Drawn { controller: rel.to_string(), object, at: now, canvas, zoom: view.zoom, nodes, arrows });
    apply(world, win, rel, object, c, layer, actions);
}

/// Make a graph click the selection the Inspector shows (like Unity: the
/// object or asset shown before is let go; the window keeps its controller).
fn take_inspector(world: &mut World, win: &mut AnimatorWindow, rel: &str, object: Option<Entity>, layer: usize) {
    win.controller = Some(rel.to_string());
    win.object = object;
    win.layer = layer;
    if !world.resource::<Selection>().entities.is_empty() {
        world.resource_mut::<Selection>().clear();
    }
    if world.resource::<super::inspector::InspectedAsset>().0.is_some() {
        world.resource_mut::<super::inspector::InspectedAsset>().0 = None;
    }
}

/// The controller to edit, with every node's place written in, so an edit
/// (a new default state, a deleted one) doesn't move the laid-out nodes.
fn pinned(c: &AnimatorController) -> AnimatorController {
    let mut edited = c.clone();
    graph::pin_layout(&mut edited);
    edited
}

/// Do the graph's actions on layer `layer` (`c`: that layer as a controller
/// of its own); each edit goes back into the controller as one undo step.
#[allow(clippy::too_many_arguments)]
fn apply(
    world: &mut World,
    win: &mut AnimatorWindow,
    rel: &str,
    object: Option<Entity>,
    c: &AnimatorController,
    layer: usize,
    actions: Vec<Action>,
) {
    let edit = |world: &mut World, edited: AnimatorController, label: &str| crate::animator_ops::edit_layer(world, rel, layer, edited, true, Some(label));
    for action in actions {
        match action {
            Action::Select(item, toggle) => {
                take_inspector(world, win, rel, object, layer);
                if toggle {
                    match win.selection.iter().position(|i| *i == item) {
                        Some(k) => {
                            win.selection.remove(k);
                        }
                        None => win.selection.push(item),
                    }
                } else {
                    win.selection = vec![item];
                }
            }
            Action::SelectAll(items, add) => {
                take_inspector(world, win, rel, object, layer);
                if !add {
                    win.selection.clear();
                }
                for item in items {
                    if !win.selection.contains(&item) {
                        win.selection.push(item);
                    }
                }
            }
            Action::ClearSelection => win.selection.clear(),
            Action::StartTransition(from) => win.gesture = Gesture::MakeTransition { from },
            Action::AddTransition(from, to) => {
                let mut edited = pinned(c);
                graph::add_transition(&mut edited, from.clone(), &to);
                edit(world, edited, "Make Transition");
                take_inspector(world, win, rel, object, layer);
                win.selection = vec![GraphItem::Arrow { from, to }];
            }
            Action::SetDefault(name) => {
                let mut edited = pinned(c);
                edited.default_state = name;
                edit(world, edited, "Set Default State");
            }
            Action::StartRename(name) => win.renaming = Some((name.clone(), name)),
            Action::Rename(old, new) => {
                win.renaming = None;
                let new = new.trim().to_string();
                if new.is_empty() || new == old {
                    continue;
                }
                if c.state_index(&new).is_some() {
                    crate::state::set_status(world, format!("There is a state named '{new}' already"));
                    continue;
                }
                let mut edited = pinned(c);
                edited.rename_state(&old, &new);
                edit(world, edited, "Rename State");
                for item in win.selection.iter_mut() {
                    if *item == GraphItem::Node(GraphNode::State(old.clone())) {
                        *item = GraphItem::Node(GraphNode::State(new.clone()));
                    }
                }
            }
            Action::Delete(items) => {
                let items: Vec<GraphItem> = items.into_iter().filter(graph::deletable).collect();
                if items.is_empty() {
                    continue;
                }
                let mut edited = pinned(c);
                graph::delete(&mut edited, &items);
                let label = if items.len() == 1 { "Delete" } else { "Delete Selection" };
                edit(world, edited, label);
                win.selection.retain(|i| !items.contains(i));
            }
            Action::CreateState { name, clip, at } => {
                let mut edited = pinned(c);
                let name = graph::add_state(&mut edited, &name, &clip, at);
                edit(world, edited, "Create State");
                take_inspector(world, win, rel, object, layer);
                win.selection = vec![GraphItem::Node(GraphNode::State(name))];
            }
            Action::OpenTree(name) => {
                take_inspector(world, win, rel, object, layer);
                win.layer = layer;
                win.tree = Some(TreeView { state: name.clone(), path: Vec::new() });
                // The Inspector shows the state: its blend tree's motions are edited there.
                win.selection = vec![GraphItem::Node(GraphNode::State(name))];
            }
        }
    }
}

// --- API -----------------------------------------------------------------------

fn rect_json(r: egui::Rect, ppp: f32) -> Value {
    json!([r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp])
}

fn point_json(p: egui::Pos2, ppp: f32) -> Value {
    json!([p.x * ppp, p.y * ppp])
}

fn from_json(from: &TransitionFrom) -> Value {
    match from {
        TransitionFrom::AnyState => json!("Any State"),
        TransitionFrom::State(s) => json!(s),
    }
}

fn item_json(item: &GraphItem) -> Value {
    match item {
        GraphItem::Node(n) => json!({ "kind": n.kind(), "name": n.label() }),
        GraphItem::Arrow { from, to } => json!({ "kind": "transition", "from": from_json(from), "to": to }),
    }
}

/// `editor.open_animator`: show a controller (a file, or an object's Animator's).
pub fn m_open_animator(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use crate::remote::{p, p_str, resolve_entity};
    let (rel, object) = match (p_str(&params, "path"), p(&params, "entity").cloned()) {
        (Some(path), _) => {
            let rel = normalize(&path);
            if !is_animator_file(&rel) {
                return Err(format!("'{rel}' is not an Animator Controller (*.animator.ron)"));
            }
            let root = crate::project_ops::assets_dir(world)?;
            if !root.join(&rel).is_file() {
                return Err(format!("no file assets/{rel}"));
            }
            (rel, None)
        }
        (None, Some(v)) => {
            let e = resolve_entity(world, &v)?;
            let rel = crate::animator_ops::animator_controller_of(world, e)
                .filter(|r| !r.is_empty())
                .ok_or_else(|| format!("{} has no Animator with a controller", crate::ops::entity_label(world, e)))?;
            (rel, Some(e))
        }
        (None, None) => return Err("give 'path' (an .animator.ron under assets/) or 'entity' (an object with an Animator)".into()),
    };
    open(world, &rel, object);
    // A layer and a blend tree view (checked against the file when it has loaded).
    let c = crate::animator_ops::current(world, &rel);
    let mut layer = world.resource::<AnimatorWindow>().layer;
    if let Some(v) = crate::remote::p(&params, "layer").filter(|v| !v.is_null()) {
        let c = c.as_ref().ok_or_else(|| format!("{rel} has not loaded yet: call again"))?;
        layer = match v {
            Value::Number(n) => n.as_u64().map(|k| k as usize).filter(|k| *k < c.layer_count()),
            Value::String(s) => c.layer_index(s),
            _ => None,
        }
        .ok_or_else(|| format!("no layer {v}; it has {} layers (0 = {})", c.layer_count(), editor_runtime::animator::BASE_LAYER))?;
        open_layer(world, &rel, object, layer);
    }
    if let Some(state) = crate::remote::p_str(&params, "blend_tree") {
        let state = state.trim().to_string();
        if state.is_empty() {
            world.resource_mut::<AnimatorWindow>().tree = None;
        } else {
            let c = c.as_ref().ok_or_else(|| format!("{rel} has not loaded yet: call again"))?;
            let view = c.layer_view(layer).ok_or("no such layer")?;
            let s = view.state_index(&state).map(|i| &view.states[i]).ok_or_else(|| format!("no state '{state}' in layer {layer}"))?;
            if s.blend_tree.is_none() {
                return Err(format!("state '{state}' plays a clip, not a blend tree"));
            }
            let mut win = world.resource_mut::<AnimatorWindow>();
            win.layer = layer;
            win.tree = Some(TreeView { state: state.clone(), path: Vec::new() });
            win.selection = vec![GraphItem::Node(GraphNode::State(state))];
        }
    }
    Ok(json!({
        "controller": rel,
        "layer": layer,
        "object": object.map(|e| crate::remote::entity_ref_json(world, e)),
        "note": "The Animator tab shows it from the next frame; editor.animator_graph lists its nodes. The selected object's Animator wins while it has one.",
    }))
}

/// `editor.animator_graph`: the graph as drawn last, in window pixels.
pub fn m_animator_graph(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if let Some(path) = crate::remote::p_str(&params, "path") {
        let rel = normalize(&path);
        if shown(world).map(|(r, _)| r) != Some(rel.clone()) {
            m_open_animator(world, Some(json!({ "path": rel })))?;
            return Ok(json!({ "pending": true, "note": "Opened it in the Animator tab: call again after a frame for its nodes." }));
        }
    }
    let ppp = world.resource::<crate::state::EditorState>().pixels_per_point.max(0.1);
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let Some((rel, object)) = shown(world) else {
        return Err("The Animator window shows no controller: editor.open_animator {path} or select an object with an Animator".into());
    };
    let full = crate::animator_ops::current(world, &rel).ok_or_else(|| format!("{rel} has not loaded (or does not parse)"))?;
    let win = world.get_resource::<AnimatorWindow>().ok_or("the Animator window has not been opened")?;
    let layer = win.layer_for(&rel, full.layer_count());
    let c = full.layer_controller(layer).ok_or("no such layer")?;
    let full_live = object.and_then(|e| world.get::<AnimatorLive>(e).filter(|l| l.ready).cloned());
    let live = full_live.as_ref().map(|l| live_for_layer(l, layer));
    let drawn = win.drawn.as_ref().filter(|d| d.controller == rel);
    let tree = win.drawn_tree.as_ref().filter(|(at, _)| win.tree_for(&rel).is_some() && now - at < 0.5).map(|(_, t)| t);
    let visible = drawn.is_some_and(|d| now - d.at < 0.5) || tree.is_some();
    let layers: Vec<Value> = (0..full.layer_count())
        .map(|k| {
            let l = k.checked_sub(1).and_then(|i| full.layers.get(i));
            json!({
                "index": k,
                "name": full.layer_name(k),
                "weight": l.map_or(1.0, |l| l.weight),
                "blending": format!("{:?}", l.map_or(editor_runtime::animator::LayerBlending::Override, |l| l.blending)),
                "mask": l.map(|l| l.mask.clone()).unwrap_or_default(),
                "selected": k == layer,
                "rect": win.drawn_layers.iter().find(|(i, _)| *i == k).map(|(_, r)| rect_json(*r, ppp)),
            })
        })
        .collect();
    let tree_json = tree.map(|t| {
        json!({
            "state": t.state,
            "path": t.path,
            "kind": format!("{:?}", t.kind),
            "parameter": t.parameter,
            "parameter_y": t.parameter_y,
            "point": [t.point.x, t.point.y],
            "plane": rect_json(t.plane, ppp),
            "back": rect_json(t.back, ppp),
            "children": t.children.iter().map(|ch| json!({
                "label": ch.label,
                "clip": ch.clip,
                "threshold": ch.threshold,
                "position": [ch.position.x, ch.position.y],
                "weight": ch.weight,
                "rect": rect_json(ch.rect, ppp),
                "dot": point_json(ch.dot, ppp),
            })).collect::<Vec<_>>(),
        })
    });
    let nodes: Vec<Value> = drawn
        .map(|d| {
            d.nodes
                .iter()
                .map(|n| {
                    let state = match &n.node {
                        GraphNode::State(s) => c.state_index(s).map(|i| &c.states[i]),
                        _ => None,
                    };
                    json!({
                        "kind": n.node.kind(),
                        "name": n.node.label(),
                        "clip": state.map(|s| s.clip.clone()),
                        "clip_label": state.map(|s| match &s.blend_tree {
                            Some(t) => format!("Blend Tree ({})", t.kind.label()),
                            None => crate::animator_ops::clip_label(&s.clip),
                        }),
                        "motion": state.map(|s| if s.blend_tree.is_some() { "blend_tree" } else { "clip" }),
                        "default": matches!(&n.node, GraphNode::State(s) if *s == c.default_state),
                        "selected": win.selection.contains(&GraphItem::Node(n.node.clone())),
                        "current": live.as_ref().is_some_and(|l| matches!(&n.node, GraphNode::State(s) if *s == l.state)),
                        "rect": rect_json(n.rect, ppp),
                        "center": point_json(n.rect.center(), ppp),
                        "position": [n.position.x, n.position.y],
                        "saved_position": match &n.node {
                            GraphNode::State(_) => state.and_then(|s| s.position).is_some(),
                            GraphNode::Entry => c.graph.entry.is_some(),
                            GraphNode::AnyState => c.graph.any_state.is_some(),
                            GraphNode::Exit => c.graph.exit.is_some(),
                        },
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let arrows: Vec<Value> = drawn
        .map(|d| {
            d.arrows
                .iter()
                .map(|a| {
                    json!({
                        "from": from_json(&a.from),
                        "to": a.to,
                        "transitions": a.transitions,
                        "count": a.transitions.len(),
                        "selected": win.selection.contains(&a.item()),
                        "in_progress": live.as_ref().and_then(|l| l.transition).is_some_and(|t| a.transitions.contains(&t)),
                        "point": point_json(a.point, ppp),
                        "start": point_json(a.start, ppp),
                        "end": point_json(a.end, ppp),
                        "self_loop": a.self_loop,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut parameters = serde_json::Map::new();
    for p in &c.parameters {
        let value = live.as_ref().and_then(|l| l.parameters.get(&p.name)).unwrap_or(p.default);
        let v = match value {
            editor_runtime::animator::AnimatorValue::Float(x) => json!(x),
            editor_runtime::animator::AnimatorValue::Int(x) => json!(x),
            editor_runtime::animator::AnimatorValue::Bool(x) | editor_runtime::animator::AnimatorValue::Trigger(x) => json!(x),
        };
        parameters.insert(p.name.clone(), json!({ "type": p.default.kind_name(), "value": v }));
    }
    Ok(json!({
        "controller": rel,
        "object": object.map(|e| crate::remote::entity_ref_json(world, e)),
        "visible": visible,
        "note": if visible { Value::Null } else { json!("The Animator tab is not drawn now (closed or behind another tab): editor.show_tab {tab: 'animator'}; rects are from the last time it was.") },
        "canvas": drawn.map(|d| rect_json(d.canvas, ppp)),
        "zoom": drawn.map(|d| d.zoom),
        "nodes": nodes,
        "transitions": arrows,
        "selection": win.selection.iter().map(item_json).collect::<Vec<_>>(),
        "gesture": win.gesture.name(),
        "renaming": win.renaming.as_ref().map(|(old, _)| old.clone()),
        "default_state": c.default_state,
        "parameters": parameters,
        "live": live.as_ref().map(|l| json!({
            "state": l.state,
            "state_time": l.state_time,
            "crossfading": l.crossfading,
            "transition": l.transition,
            "layers": l.layers.iter().map(|ll| json!({
                "name": ll.name,
                "weight": ll.weight,
                "state": ll.state,
                "state_time": ll.state_time,
                "crossfading": ll.crossfading,
            })).collect::<Vec<_>>(),
        })),
        "layer": layer,
        "layers": layers,
        "tree": tree_json,
        "problems": full.problems(),
    }))
}
