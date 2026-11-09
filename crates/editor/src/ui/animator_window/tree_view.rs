//! The Animator window's blend tree view (double-click a state whose Motion
//! is a blend tree), like Unity's: the tree's node with lines to its
//! motions (each with its weight now), and the blend's preview: a line (1D)
//! with the thresholds, or a plane (2D) with the motions' positions, and
//! the red point of the parameters now. Drag the point to try other values
//! (while its Animator runs, that sets the Animator's parameters, as the
//! Parameters panel does). The motions are edited in the Inspector.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::animator::{BlendMotion, BlendTree, BlendTreeKind};

/// Which blend tree the view shows: a state of the window's layer, and the
/// nested trees on the way down (child indices; empty: the state's own).
#[derive(Clone, Debug, PartialEq)]
pub struct TreeView {
    pub state: String,
    pub path: Vec<usize>,
}

/// One motion as drawn last (screen points).
#[derive(Clone, Debug)]
pub struct DrawnChild {
    pub label: String,
    pub clip: Option<String>,
    pub threshold: f32,
    pub position: Vec2,
    pub weight: f32,
    /// Its box in the node graph.
    pub rect: egui::Rect,
    /// Its mark on the line / plane.
    pub dot: egui::Pos2,
}

/// The tree view as drawn last, for `editor.animator_graph`.
#[derive(Clone, Debug)]
pub struct DrawnTree {
    pub state: String,
    pub path: Vec<usize>,
    pub kind: BlendTreeKind,
    pub parameter: String,
    pub parameter_y: String,
    pub point: Vec2,
    pub children: Vec<DrawnChild>,
    /// The 1D line's / 2D plane's area (drag in it to move the point).
    pub plane: egui::Rect,
    /// The layer link of the breadcrumb (back to the state machine).
    pub back: egui::Rect,
}

/// What the user did in the view.
pub(super) enum TreeAction {
    /// Back to the layer's state machine.
    Back,
    /// Up to the tree at this depth (0: the state's own tree).
    Up(usize),
    /// Into the nested tree of this motion.
    Open(usize),
    /// The point dragged to these parameter values.
    Point(Vec2),
}

const BACKGROUND: egui::Color32 = egui::Color32::from_gray(34);
const NODE: egui::Color32 = egui::Color32::from_gray(78);
const TREE_NODE: egui::Color32 = egui::Color32::from_rgb(70, 90, 120);
const TEXT: egui::Color32 = egui::Color32::from_gray(235);
const LINE: egui::Color32 = egui::Color32::from_gray(150);
const WEIGHT: egui::Color32 = egui::Color32::from_rgb(60, 140, 235);
const POINT: egui::Color32 = egui::Color32::from_rgb(230, 60, 60);
const DOT: egui::Color32 = egui::Color32::from_rgb(90, 160, 240);

fn child_label(motion: &BlendMotion, i: usize) -> (String, Option<String>) {
    match motion {
        BlendMotion::Clip(clip) if clip.trim().is_empty() => ("None (Motion)".into(), Some(clip.clone())),
        BlendMotion::Clip(clip) => (crate::animator_ops::clip_label(clip), Some(clip.clone())),
        BlendMotion::Tree(t) => (format!("Blend Tree {} ({})", i + 1, t.kind.label()), None),
    }
}

/// The range a 2D plane shows: the motions and the point, with a margin
/// (centered on 0 for the directional kinds).
fn plane_range(t: &BlendTree, point: Vec2) -> (Vec2, Vec2) {
    let mut min = point.min(Vec2::ZERO);
    let mut max = point.max(Vec2::ZERO);
    for c in &t.children {
        min = min.min(c.position);
        max = max.max(c.position);
    }
    if t.kind != BlendTreeKind::FreeformCartesian2D {
        let r = min.abs().max(max.abs()).max_element().max(0.5);
        min = Vec2::splat(-r);
        max = Vec2::splat(r);
    }
    let pad = ((max - min) * 0.12).max(Vec2::splat(0.1));
    (min - pad, max + pad)
}

/// Draw the view of `tree` (the one `view` points at) in the space left;
/// `crumbs`: the layer's name, the state's, then the nested trees'.
pub(super) fn draw(ui: &mut egui::Ui, tree: &BlendTree, view: &TreeView, crumbs: &[String], point: Vec2) -> (Option<TreeAction>, DrawnTree) {
    let mut action = None;
    // Breadcrumb: Base Layer > Move > Blend Tree 2
    let mut back = egui::Rect::NOTHING;
    ui.horizontal(|ui| {
        for (k, name) in crumbs.iter().enumerate() {
            if k > 0 {
                ui.weak(">");
            }
            let last = k + 1 == crumbs.len();
            if last {
                ui.strong(name.as_str());
            } else {
                let r = ui.link(name.as_str());
                if k == 0 {
                    back = r.rect;
                }
                if r.clicked() {
                    action = Some(if k == 0 { TreeAction::Back } else { TreeAction::Up(k - 1) });
                }
            }
        }
        ui.weak("(double-click a blend tree motion to open it; edit the motions in the Inspector)");
    });
    let (area, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, BACKGROUND);

    let weights = tree.child_weights(point.x, point.y);
    let split = area.left() + area.width() * 0.55;
    let graph = egui::Rect::from_min_max(area.min, egui::pos2(split, area.bottom())).shrink(12.0);
    let preview = egui::Rect::from_min_max(egui::pos2(split, area.top()), area.max).shrink(16.0);

    // The node graph: the tree on the left, its motions in a column on the right.
    let tree_rect = egui::Rect::from_center_size(egui::pos2(graph.left() + 80.0, graph.center().y), egui::vec2(150.0, 46.0));
    painter.rect_filled(tree_rect, 6.0, TREE_NODE);
    painter.text(tree_rect.center() - egui::vec2(0.0, 8.0), egui::Align2::CENTER_CENTER, "Blend Tree", egui::FontId::proportional(13.0), TEXT);
    let params = if tree.kind.is_2d() { format!("{}, {}", tree.parameter, tree.parameter_y) } else { tree.parameter.clone() };
    painter.text(tree_rect.center() + egui::vec2(0.0, 9.0), egui::Align2::CENTER_CENTER, params, egui::FontId::proportional(11.0), TEXT);
    let n = tree.children.len();
    let row = 40.0f32.min((graph.height() / n.max(1) as f32).max(22.0));
    let top = graph.center().y - row * n as f32 / 2.0;
    let child_w = (graph.right() - tree_rect.right() - 50.0).clamp(120.0, 240.0);
    let mut children: Vec<DrawnChild> = Vec::new();
    for (i, c) in tree.children.iter().enumerate() {
        let w = weights.get(i).copied().unwrap_or(0.0);
        let rect = egui::Rect::from_min_size(egui::pos2(graph.right() - child_w, top + row * i as f32 + 2.0), egui::vec2(child_w, row - 4.0));
        let (label, clip) = child_label(&c.motion, i);
        painter.line_segment([tree_rect.right_center(), rect.left_center()], egui::Stroke::new(1.0 + 2.0 * w, LINE.gamma_multiply(0.4 + 0.6 * w)));
        let fill = if matches!(c.motion, BlendMotion::Tree(_)) { TREE_NODE } else { NODE };
        painter.rect_filled(rect, 4.0, fill);
        // Its weight now: a bar along the bottom.
        let bar = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 4.0), egui::pos2(rect.left() + rect.width() * w, rect.bottom()));
        painter.rect_filled(bar, 1.0, WEIGHT);
        painter.text(rect.left_center() + egui::vec2(8.0, -2.0), egui::Align2::LEFT_CENTER, &label, egui::FontId::proportional(12.0), TEXT);
        painter.text(rect.right_center() - egui::vec2(6.0, 2.0), egui::Align2::RIGHT_CENTER, format!("{w:.2}"), egui::FontId::proportional(11.0), TEXT);
        let resp = ui.interact(rect, ui.id().with(("blend_child_node", i)), egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
        if resp.double_clicked() && matches!(c.motion, BlendMotion::Tree(_)) {
            action = Some(TreeAction::Open(i));
        }
        children.push(DrawnChild { label, clip, threshold: c.threshold, position: c.position, weight: w, rect, dot: egui::Pos2::ZERO });
    }

    // The preview: a line or a plane, the motions' marks and the red point.
    let plane;
    let resp;
    if tree.kind.is_2d() {
        let side = preview.width().min(preview.height()).max(60.0);
        plane = egui::Rect::from_center_size(preview.center(), egui::vec2(side, side));
        painter.rect_filled(plane, 2.0, egui::Color32::from_gray(26));
        let (min, max) = plane_range(tree, point);
        let to_screen = |p: Vec2| {
            let f = (p - min) / (max - min);
            egui::pos2(plane.left() + plane.width() * f.x, plane.bottom() - plane.height() * f.y)
        };
        let origin = to_screen(Vec2::ZERO);
        let axis = egui::Stroke::new(1.0f32, egui::Color32::from_gray(60));
        painter.line_segment([egui::pos2(plane.left(), origin.y), egui::pos2(plane.right(), origin.y)], axis);
        painter.line_segment([egui::pos2(origin.x, plane.top()), egui::pos2(origin.x, plane.bottom())], axis);
        for (i, c) in tree.children.iter().enumerate() {
            let at = to_screen(c.position);
            children[i].dot = at;
            let w = children[i].weight;
            painter.circle_filled(at, 4.0 + 6.0 * w, DOT.gamma_multiply(0.5 + 0.5 * w));
        }
        painter.circle_filled(to_screen(point), 5.0, POINT);
        resp = ui.interact(plane, ui.id().with("blend_plane"), egui::Sense::click_and_drag());
        if (resp.dragged() || resp.clicked())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let f = Vec2::new((p.x - plane.left()) / plane.width(), (plane.bottom() - p.y) / plane.height());
            action = Some(TreeAction::Point(min + (max - min) * f.clamp(Vec2::ZERO, Vec2::ONE)));
        }
        painter.text(plane.left_bottom() + egui::vec2(0.0, 4.0), egui::Align2::LEFT_TOP, &tree.parameter, egui::FontId::proportional(11.0), TEXT);
        painter.text(plane.left_top() - egui::vec2(0.0, 4.0), egui::Align2::LEFT_BOTTOM, &tree.parameter_y, egui::FontId::proportional(11.0), TEXT);
    } else {
        plane = egui::Rect::from_center_size(preview.center(), egui::vec2(preview.width(), 60.0));
        painter.rect_filled(plane, 2.0, egui::Color32::from_gray(26));
        let lo = tree.children.iter().map(|c| c.threshold).fold(point.x, f32::min);
        let hi = tree.children.iter().map(|c| c.threshold).fold(point.x, f32::max);
        let pad = ((hi - lo) * 0.08).max(0.05);
        let (lo, hi) = (lo - pad, hi + pad);
        let x_at = |v: f32| plane.left() + plane.width() * (v - lo) / (hi - lo);
        let y = plane.center().y;
        painter.line_segment([egui::pos2(plane.left(), y), egui::pos2(plane.right(), y)], egui::Stroke::new(1.5f32, LINE));
        for (i, c) in tree.children.iter().enumerate() {
            let at = egui::pos2(x_at(c.threshold), y);
            children[i].dot = at;
            let w = children[i].weight;
            painter.circle_filled(at, 4.0 + 6.0 * w, DOT.gamma_multiply(0.5 + 0.5 * w));
            painter.text(at + egui::vec2(0.0, 12.0), egui::Align2::CENTER_TOP, format!("{:.2}", c.threshold), egui::FontId::proportional(10.0), TEXT);
        }
        painter.circle_filled(egui::pos2(x_at(point.x), y), 5.0, POINT);
        resp = ui.interact(plane, ui.id().with("blend_line"), egui::Sense::click_and_drag());
        if (resp.dragged() || resp.clicked())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let f = ((p.x - plane.left()) / plane.width()).clamp(0.0, 1.0);
            action = Some(TreeAction::Point(Vec2::new(lo + (hi - lo) * f, 0.0)));
        }
        painter.text(plane.left_top() - egui::vec2(0.0, 4.0), egui::Align2::LEFT_BOTTOM, &tree.parameter, egui::FontId::proportional(11.0), TEXT);
    }
    let value = if tree.kind.is_2d() { format!("{:.2}, {:.2}", point.x, point.y) } else { format!("{:.2}", point.x) };
    painter.text(plane.right_bottom() + egui::vec2(0.0, 4.0), egui::Align2::RIGHT_TOP, value, egui::FontId::proportional(11.0), POINT);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Blend preview"));
    let drawn = DrawnTree {
        state: view.state.clone(),
        path: view.path.clone(),
        kind: tree.kind,
        parameter: tree.parameter.clone(),
        parameter_y: tree.parameter_y.clone(),
        point,
        children,
        plane,
        back,
    };
    (action, drawn)
}
