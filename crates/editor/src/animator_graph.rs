//! The Animator window's graph, without the UI: where each node is (the
//! positions saved in the controller file, and a layout for nodes that have
//! none yet), which arrows to draw between them, the geometry of an arrow,
//! and the edits the window makes (add / delete states, make transitions,
//! move nodes). The window (`ui/animator_window.rs`) draws this and writes
//! every edit through `animator_ops`.

use bevy::math::{Rect, Vec2};
use editor_runtime::animator::{AnimatorController, AnimatorTransition, ControllerState, TransitionFrom};

/// A state node's size (graph units; at zoom 1 one unit is one point).
pub const STATE_SIZE: Vec2 = Vec2::new(170.0, 44.0);
/// Entry, Any State and Exit.
pub const SPECIAL_SIZE: Vec2 = Vec2::new(120.0, 32.0);
/// The layout's grid: one cell per node.
const CELL: Vec2 = Vec2::new(230.0, 90.0);
/// Space kept between laid-out nodes.
const GAP: f32 = 16.0;
/// How far apart the two arrows of states linked both ways run.
pub const TWO_WAY_OFFSET: f32 = 7.0;

/// A node of the graph.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum GraphNode {
    State(String),
    Entry,
    AnyState,
    Exit,
}

impl GraphNode {
    pub fn size(&self) -> Vec2 {
        match self {
            GraphNode::State(_) => STATE_SIZE,
            _ => SPECIAL_SIZE,
        }
    }

    /// Its text in the graph ("Idle", "Any State").
    pub fn label(&self) -> &str {
        match self {
            GraphNode::State(name) => name.as_str(),
            GraphNode::Entry => "Entry",
            GraphNode::AnyState => "Any State",
            GraphNode::Exit => "Exit",
        }
    }

    /// Its name in the API (`state`, `entry`, `any_state`, `exit`).
    pub fn kind(&self) -> &'static str {
        match self {
            GraphNode::State(_) => "state",
            GraphNode::Entry => "entry",
            GraphNode::AnyState => "any_state",
            GraphNode::Exit => "exit",
        }
    }

    /// Where a transition from this node starts (states and Any State).
    pub fn transition_from(&self) -> Option<TransitionFrom> {
        match self {
            GraphNode::State(name) => Some(TransitionFrom::State(name.clone())),
            GraphNode::AnyState => Some(TransitionFrom::AnyState),
            GraphNode::Entry | GraphNode::Exit => None,
        }
    }
}

/// The node a transition starts at.
pub fn from_node(from: &TransitionFrom) -> GraphNode {
    match from {
        TransitionFrom::AnyState => GraphNode::AnyState,
        TransitionFrom::State(s) => GraphNode::State(s.clone()),
    }
}

/// What can be selected in the graph: a node, or the arrow from a node to
/// a state (all the transitions between the two, like Unity's).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum GraphItem {
    Node(GraphNode),
    Arrow { from: TransitionFrom, to: String },
}

/// Where every node is (centers, graph units).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// One per state, in the controller's order.
    pub states: Vec<Vec2>,
    pub entry: Vec2,
    pub any_state: Vec2,
    pub exit: Vec2,
}

impl Layout {
    pub fn position(&self, c: &AnimatorController, node: &GraphNode) -> Option<Vec2> {
        match node {
            GraphNode::State(name) => c.state_index(name).and_then(|i| self.states.get(i).copied()),
            GraphNode::Entry => Some(self.entry),
            GraphNode::AnyState => Some(self.any_state),
            GraphNode::Exit => Some(self.exit),
        }
    }

    /// Every node with its center, states first.
    pub fn nodes(&self, c: &AnimatorController) -> Vec<(GraphNode, Vec2)> {
        let mut out: Vec<(GraphNode, Vec2)> =
            c.states.iter().zip(&self.states).map(|(s, p)| (GraphNode::State(s.name.clone()), *p)).collect();
        out.push((GraphNode::Entry, self.entry));
        out.push((GraphNode::AnyState, self.any_state));
        out.push((GraphNode::Exit, self.exit));
        out
    }

    /// The node under `p` (graph units), the topmost (last drawn) first.
    pub fn node_at(&self, c: &AnimatorController, p: Vec2) -> Option<GraphNode> {
        self.nodes(c).into_iter().rev().find(|(n, center)| node_rect(*center, n.size()).contains(p)).map(|(n, _)| n)
    }
}

pub fn node_rect(center: Vec2, size: Vec2) -> Rect {
    Rect::from_center_size(center, size)
}

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.min.x < b.max.x && b.min.x < a.max.x && a.min.y < b.max.y && b.min.y < a.max.y
}

/// The grid cells around a start, nearest first; `right` prefers the
/// columns on the start's right (states grow to the right of the default
/// state, away from Entry / Any State / Exit on its left).
fn cells(right: bool) -> impl Iterator<Item = (i32, i32)> {
    (0..64).flat_map(move |r: i32| {
        let mut ring: Vec<(i32, i32)> = (-r..=r).flat_map(|i| (-r..=r).map(move |j| (i, j))).filter(|(i, j)| i.abs().max(j.abs()) == r).collect();
        ring.sort_by_key(|(i, j)| (right && *i < 0, i.abs() + j.abs(), j.abs(), *i, *j));
        ring.into_iter()
    })
}

/// The first spot near `start` where a node of `size` overlaps none of
/// `occupied` (keeping [`GAP`] between them).
fn free_spot(start: Vec2, size: Vec2, occupied: &[Rect], right: bool) -> Vec2 {
    for (i, j) in cells(right) {
        let p = start + Vec2::new(i as f32 * CELL.x, j as f32 * CELL.y);
        let r = node_rect(p, size + Vec2::splat(GAP));
        if !occupied.iter().any(|o| overlaps(&r, o)) {
            return p;
        }
    }
    start + Vec2::new(0.0, CELL.y * 65.0)
}

/// Where every node is: its saved position, else a free spot (the default
/// state in the middle, the other states around it on its right, Any State,
/// Entry and Exit in a column on its left). Laid-out nodes never overlap
/// each other or a placed node.
pub fn layout(c: &AnimatorController) -> Layout {
    let mut occupied: Vec<Rect> = Vec::new();
    let mut states: Vec<Option<Vec2>> = c.states.iter().map(|s| s.position).collect();
    for p in states.iter().flatten() {
        occupied.push(node_rect(*p, STATE_SIZE));
    }
    let specials = [c.graph.any_state, c.graph.entry, c.graph.exit];
    for p in specials.iter().flatten() {
        occupied.push(node_rect(*p, SPECIAL_SIZE));
    }
    let default = c.state_index(&c.default_state);
    let center = default.and_then(|i| c.states[i].position).unwrap_or(Vec2::ZERO);
    /// A node's saved position, else a free spot near `start` (then taken).
    fn place(slot: &mut Option<Vec2>, start: Vec2, size: Vec2, right: bool, occupied: &mut Vec<Rect>) -> Vec2 {
        if let Some(p) = *slot {
            return p;
        }
        let p = free_spot(start, size, occupied, right);
        occupied.push(node_rect(p, size));
        *slot = Some(p);
        p
    }
    // The default state first (it is the middle), then the special nodes on its left.
    if let Some(i) = default {
        place(&mut states[i], center, STATE_SIZE, true, &mut occupied);
    }
    let left = center.x - CELL.x * 1.2;
    let mut any_state = c.graph.any_state;
    let mut entry = c.graph.entry;
    let mut exit = c.graph.exit;
    let any_state = place(&mut any_state, Vec2::new(left, center.y - CELL.y), SPECIAL_SIZE, false, &mut occupied);
    let entry = place(&mut entry, Vec2::new(left, center.y), SPECIAL_SIZE, false, &mut occupied);
    let exit = place(&mut exit, Vec2::new(left, center.y + CELL.y), SPECIAL_SIZE, false, &mut occupied);
    for slot in states.iter_mut() {
        place(slot, center, STATE_SIZE, true, &mut occupied);
    }
    Layout { states: states.into_iter().map(|p| p.unwrap_or(center)).collect(), entry, any_state, exit }
}

/// Write every node's position into the controller (the laid-out ones
/// too), so moving one node doesn't move the others.
pub fn pin_layout(c: &mut AnimatorController) {
    let l = layout(c);
    for (s, p) in c.states.iter_mut().zip(&l.states) {
        s.position = Some(*p);
    }
    c.graph.entry = Some(l.entry);
    c.graph.any_state = Some(l.any_state);
    c.graph.exit = Some(l.exit);
}

/// Move nodes by `delta` (graph units) from where they are in `c`.
pub fn move_nodes(c: &mut AnimatorController, nodes: &[GraphNode], delta: Vec2) {
    pin_layout(c);
    for n in nodes {
        match n {
            GraphNode::State(name) => {
                if let Some(s) = c.states.iter_mut().find(|s| s.name == *name) {
                    s.position = s.position.map(|p| p + delta);
                }
            }
            GraphNode::Entry => c.graph.entry = c.graph.entry.map(|p| p + delta),
            GraphNode::AnyState => c.graph.any_state = c.graph.any_state.map(|p| p + delta),
            GraphNode::Exit => c.graph.exit = c.graph.exit.map(|p| p + delta),
        }
    }
}

/// The arrow from one node to a state and the transitions it stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrow {
    pub from: TransitionFrom,
    pub to: String,
    /// Indices into the controller's transitions, in file order.
    pub transitions: Vec<usize>,
}

impl Arrow {
    pub fn item(&self) -> GraphItem {
        GraphItem::Arrow { from: self.from.clone(), to: self.to.clone() }
    }
}

/// One arrow per (from, to) pair whose nodes exist, in the order of their
/// first transition.
pub fn arrows(c: &AnimatorController) -> Vec<Arrow> {
    let mut out: Vec<Arrow> = Vec::new();
    for (i, t) in c.transitions.iter().enumerate() {
        let from_ok = match &t.from {
            TransitionFrom::AnyState => true,
            TransitionFrom::State(s) => c.state_index(s).is_some(),
        };
        if !from_ok || c.state_index(&t.to).is_none() {
            continue;
        }
        match out.iter_mut().find(|a| a.from == t.from && a.to == t.to) {
            Some(a) => a.transitions.push(i),
            None => out.push(Arrow { from: t.from.clone(), to: t.to.clone(), transitions: vec![i] }),
        }
    }
    out
}

/// Whether the arrow has a partner going the other way (then the two are
/// drawn side by side).
pub fn is_two_way(arrows: &[Arrow], a: &Arrow) -> bool {
    match &a.from {
        TransitionFrom::State(from) => arrows.iter().any(|b| b.from == TransitionFrom::State(a.to.clone()) && b.to == *from && b.to != a.to),
        TransitionFrom::AnyState => false,
    }
}

/// Where a ray from `p` (inside the rect around `center`) along `dir`
/// leaves the rect.
fn exit_point(center: Vec2, half: Vec2, p: Vec2, dir: Vec2) -> Vec2 {
    let axis = |d: f32, c: f32, h: f32, p: f32| {
        if d > 1e-6 {
            (c + h - p) / d
        } else if d < -1e-6 {
            (c - h - p) / d
        } else {
            f32::INFINITY
        }
    };
    let t = axis(dir.x, center.x, half.x, p.x).min(axis(dir.y, center.y, half.y, p.y)).max(0.0);
    p + dir * t
}

/// Where an arrow between two nodes starts and ends: on the edges of the
/// node rects, along the line between their centers; `two_way` shifts it
/// to its right side, so the arrow back runs beside it.
pub fn arrow_ends(from: Vec2, from_size: Vec2, to: Vec2, to_size: Vec2, two_way: bool) -> (Vec2, Vec2) {
    let d = (to - from).normalize_or_zero();
    if d == Vec2::ZERO {
        return (from, to);
    }
    let side = if two_way { Vec2::new(-d.y, d.x) * TWO_WAY_OFFSET } else { Vec2::ZERO };
    let a = exit_point(from, from_size / 2.0, from + side, d);
    let b = exit_point(to, to_size / 2.0, to + side, -d);
    (a, b)
}

/// How far `p` is from the segment `a`-`b`.
pub fn distance_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 < 1e-9 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// A state name not taken yet: `base`, else `base 2`, `base 3`…
pub fn free_state_name(c: &AnimatorController, base: &str) -> String {
    let base = if base.trim().is_empty() { "New State" } else { base.trim() };
    if c.state_index(base).is_none() {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} {n}")).find(|n| c.state_index(n).is_none()).unwrap_or_default()
}

/// Add a state playing `clip` at `at` (graph units); the first state
/// becomes the default one. Returns its name.
pub fn add_state(c: &mut AnimatorController, base_name: &str, clip: &str, at: Vec2) -> String {
    pin_layout(c);
    let name = free_state_name(c, base_name);
    if c.states.is_empty() || c.state_index(&c.default_state).is_none() {
        c.default_state = name.clone();
    }
    let size = STATE_SIZE + Vec2::splat(GAP);
    let occupied: Vec<Rect> = layout(c).nodes(c).iter().map(|(n, p)| node_rect(*p, n.size())).collect();
    // Where it was asked for, unless a node is there.
    let spot = if occupied.iter().any(|o| overlaps(&node_rect(at, size), o)) { free_spot(at, STATE_SIZE, &occupied, true) } else { at };
    c.states.push(ControllerState { name: name.clone(), clip: clip.to_string(), position: Some(spot), ..Default::default() });
    name
}

/// A new transition from `from` to the state `to`, like Unity's Make
/// Transition: it waits for the end of the clip (Has Exit Time, 0.75)
/// until conditions are added. Returns its index.
pub fn add_transition(c: &mut AnimatorController, from: TransitionFrom, to: &str) -> usize {
    c.transitions.push(AnimatorTransition { from, to: to.to_string(), exit_time: Some(0.75), ..Default::default() });
    c.transitions.len() - 1
}

/// Delete states (with their transitions) and arrows (their transitions).
/// Entry, Any State and Exit stay. When the default state goes, the first
/// state left becomes the default one (as in Unity).
pub fn delete(c: &mut AnimatorController, items: &[GraphItem]) {
    for item in items {
        match item {
            GraphItem::Arrow { from, to } => c.transitions.retain(|t| !(t.from == *from && t.to == *to)),
            GraphItem::Node(GraphNode::State(name)) => {
                c.states.retain(|s| s.name != *name);
                c.transitions.retain(|t| t.to != *name && t.from != TransitionFrom::State(name.clone()));
            }
            GraphItem::Node(_) => {}
        }
    }
    if c.state_index(&c.default_state).is_none() {
        c.default_state = c.states.first().map(|s| s.name.clone()).unwrap_or_default();
    }
}

/// Whether `item` can be deleted (states and arrows can, the other nodes not).
pub fn deletable(item: &GraphItem) -> bool {
    matches!(item, GraphItem::Arrow { .. } | GraphItem::Node(GraphNode::State(_)))
}

/// The nodes whose rects touch `area` (graph units), for box selection.
pub fn nodes_in(c: &AnimatorController, l: &Layout, area: Rect) -> Vec<GraphNode> {
    l.nodes(c).into_iter().filter(|(n, p)| overlaps(&node_rect(*p, n.size()), &area)).map(|(n, _)| n).collect()
}

/// The middle of all nodes (where a new view looks first).
pub fn bounds(c: &AnimatorController, l: &Layout) -> Rect {
    let mut r = Rect::EMPTY;
    for (n, p) in l.nodes(c) {
        r = r.union(node_rect(p, n.size()));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str) -> ControllerState {
        ControllerState { name: name.into(), clip: name.into(), ..Default::default() }
    }

    fn all_rects(c: &AnimatorController, l: &Layout) -> Vec<(GraphNode, Rect)> {
        l.nodes(c).into_iter().map(|(n, p)| (n.clone(), node_rect(p, n.size()))).collect()
    }

    fn assert_no_overlap(c: &AnimatorController, l: &Layout) {
        let rects = all_rects(c, l);
        for (i, (a, ra)) in rects.iter().enumerate() {
            for (b, rb) in &rects[i + 1..] {
                assert!(!overlaps(ra, rb), "{a:?} at {ra:?} overlaps {b:?} at {rb:?}");
            }
        }
    }

    #[test]
    fn old_files_get_a_layout_without_overlaps() {
        let c = AnimatorController::starter();
        let l = layout(&c);
        assert_eq!(l.states[0], Vec2::ZERO, "the default state is in the middle");
        assert!(l.entry.x < 0.0 && l.any_state.x < 0.0 && l.exit.x < 0.0, "Entry, Any State and Exit on its left");
        assert!(l.states[1..].iter().all(|p| p.x >= 0.0), "the other states on its right: {:?}", l.states);
        assert_no_overlap(&c, &l);
        assert_eq!(layout(&c), l, "the same every time");

        // Many states, some placed where the layout would put others.
        let mut c = AnimatorController::starter();
        for i in 0..30 {
            c.states.push(state(&format!("S{i}")));
        }
        c.states[3].position = Some(Vec2::new(0.0, 90.0));
        c.states[7].position = Some(Vec2::new(230.0, 0.0));
        c.graph.entry = Some(Vec2::new(10.0, -20.0));
        let l = layout(&c);
        assert_eq!(l.states[3], Vec2::new(0.0, 90.0), "placed nodes stay");
        assert_eq!(l.entry, Vec2::new(10.0, -20.0));
        assert_no_overlap(&c, &l);
    }

    #[test]
    fn layout_centers_on_a_placed_default_state() {
        let mut c = AnimatorController::starter();
        c.states[0].position = Some(Vec2::new(500.0, 300.0));
        let l = layout(&c);
        assert!(l.entry.x < 500.0 && (l.entry.y - 300.0).abs() < 1.0, "{:?}", l.entry);
        assert!(l.states[1].distance(Vec2::new(500.0, 300.0)) < 300.0);
        assert_no_overlap(&c, &l);
    }

    #[test]
    fn moving_pins_every_node_once() {
        let mut c = AnimatorController::starter();
        let before = layout(&c);
        move_nodes(&mut c, &[GraphNode::State("Run".into())], Vec2::new(40.0, 10.0));
        assert!(c.states.iter().all(|s| s.position.is_some()) && !c.graph.is_unset());
        let after = layout(&c);
        assert_eq!(after.states[1], before.states[1] + Vec2::new(40.0, 10.0));
        assert_eq!(after.states[0], before.states[0], "the others stay where they were");
        assert_eq!(after.states[2], before.states[2]);
        move_nodes(&mut c, &[GraphNode::Entry, GraphNode::AnyState], Vec2::new(-5.0, 0.0));
        assert_eq!(layout(&c).entry, before.entry + Vec2::new(-5.0, 0.0));
    }

    #[test]
    fn arrows_group_transitions_and_know_their_partner() {
        let mut c = AnimatorController::starter();
        // A second Idle -> Run transition shares the arrow (Unity's triple head).
        add_transition(&mut c, TransitionFrom::State("Idle".into()), "Run");
        c.transitions.push(AnimatorTransition { from: TransitionFrom::State("Gone".into()), to: "Idle".into(), ..Default::default() });
        let a = arrows(&c);
        assert_eq!(a.len(), 4, "{a:?}");
        assert_eq!(a[0].transitions, vec![0, 4]);
        assert!(is_two_way(&a, &a[0]) && is_two_way(&a, &a[1]), "Idle <-> Run");
        assert!(!is_two_way(&a, &a[2]), "Any State -> Jump");
        assert!(!is_two_way(&a, &a[3]), "Jump -> Idle has no Idle -> Jump");
        assert_eq!(c.transitions[4].exit_time, Some(0.75), "a new transition waits for its exit time");
    }

    #[test]
    fn arrow_ends_sit_on_the_node_edges() {
        let (a, b) = arrow_ends(Vec2::ZERO, STATE_SIZE, Vec2::new(400.0, 0.0), STATE_SIZE, false);
        assert_eq!(a, Vec2::new(85.0, 0.0));
        assert_eq!(b, Vec2::new(315.0, 0.0));
        // Both ways: the two arrows run on different sides.
        let (a1, _) = arrow_ends(Vec2::ZERO, STATE_SIZE, Vec2::new(400.0, 0.0), STATE_SIZE, true);
        let (_, b2) = arrow_ends(Vec2::new(400.0, 0.0), STATE_SIZE, Vec2::ZERO, STATE_SIZE, true);
        assert!(a1.y > 0.0 && b2.y < 0.0, "{a1:?} {b2:?}");
        assert!((distance_to_segment(Vec2::new(200.0, 5.0), a, b) - 5.0).abs() < 1e-4);
        assert!((distance_to_segment(Vec2::new(0.0, 0.0), a, b) - 85.0).abs() < 1e-4);
    }

    #[test]
    fn add_and_delete_keep_the_controller_whole() {
        let mut c = AnimatorController::starter();
        let name = add_state(&mut c, "Run", "Sprint", Vec2::new(0.0, 0.0));
        assert_eq!(name, "Run 2");
        let added = c.states.last().unwrap();
        assert_eq!(added.clip, "Sprint");
        let l = layout(&c);
        assert_no_overlap(&c, &l);
        assert_ne!(added.position, Some(Vec2::ZERO), "Idle is there: it went next to it");
        add_transition(&mut c, TransitionFrom::State("Run 2".into()), "Idle");
        // Deleting the default state takes its transitions; the first state left is the default.
        delete(&mut c, &[GraphItem::Node(GraphNode::State("Idle".into())), GraphItem::Node(GraphNode::Entry)]);
        assert_eq!(c.default_state, "Run");
        assert!(c.transitions.iter().all(|t| t.to != "Idle" && t.from != TransitionFrom::State("Idle".into())));
        assert_eq!(c.transitions.len(), 1, "Any State -> Jump stays: {:?}", c.transitions);
        delete(&mut c, &[GraphItem::Arrow { from: TransitionFrom::AnyState, to: "Jump".into() }]);
        assert!(c.transitions.is_empty());
        let mut empty = AnimatorController::default();
        add_state(&mut empty, "", "", Vec2::new(10.0, 10.0));
        assert_eq!(empty.default_state, "New State", "the first state is the default one");
        assert!(deletable(&GraphItem::Node(GraphNode::State("x".into()))) && !deletable(&GraphItem::Node(GraphNode::AnyState)));
    }

    #[test]
    fn box_selection_and_hits() {
        let c = AnimatorController::starter();
        let l = layout(&c);
        let around_idle = Rect::from_center_size(Vec2::ZERO, Vec2::splat(20.0));
        assert_eq!(nodes_in(&c, &l, around_idle), vec![GraphNode::State("Idle".into())]);
        assert_eq!(l.node_at(&c, l.entry), Some(GraphNode::Entry));
        assert_eq!(l.node_at(&c, Vec2::new(5000.0, 5000.0)), None);
        assert!(bounds(&c, &l).contains(l.any_state));
    }
}
