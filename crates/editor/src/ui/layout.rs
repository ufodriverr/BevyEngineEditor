//! The panel layout kept in the editor session, like Unity remembering where
//! you put its windows. egui_dock's own serde support would change egui's
//! features (and rebuild Bevy), so the dock tree is described here instead:
//! side-by-side and stacked splits with their sizes, and the tabs of each
//! panel group. Floating windows are not kept.

use egui_dock::{DockState, Node, NodeIndex, TabIndex, Tree};
use serde::{Deserialize, Serialize};

use super::EditorTab;

/// A panel group or a split of two (the first one left / on top).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum LayoutNode {
    /// Panels shown as tabs; `active` is the open one.
    Tabs { tabs: Vec<String>, active: usize },
    /// Side by side: `fraction` is the left one's share of the width.
    Row { fraction: f32, left: Box<LayoutNode>, right: Box<LayoutNode> },
    /// Stacked: `fraction` is the top one's share of the height.
    Column { fraction: f32, top: Box<LayoutNode>, bottom: Box<LayoutNode> },
}

/// (A layout saved with the Resources tab, now a Project Settings page,
/// loses that tab: unknown names are skipped.)
const TABS: [(EditorTab, &str); 18] = [
    (EditorTab::Scene, "Scene"),
    (EditorTab::Hierarchy, "Hierarchy"),
    (EditorTab::Inspector, "Inspector"),
    (EditorTab::Assets, "Assets"),
    (EditorTab::Console, "Console"),
    (EditorTab::Systems, "Systems"),
    (EditorTab::Profiler, "Profiler"),
    (EditorTab::PhysicsDebugger, "PhysicsDebugger"),
    (EditorTab::InputDebugger, "InputDebugger"),
    (EditorTab::Code, "Code"),
    (EditorTab::CodeMap, "CodeMap"),
    (EditorTab::ProjectSettings, "ProjectSettings"),
    (EditorTab::Animator, "Animator"),
    (EditorTab::Animation, "Animation"),
    (EditorTab::ScatterBrush, "ScatterBrush"),
    (EditorTab::ShaderGraph, "ShaderGraph"),
    (EditorTab::AudioMixer, "AudioMixer"),
    (EditorTab::Lighting, "Lighting"),
];

fn key(tab: EditorTab) -> &'static str {
    TABS.iter().find(|(t, _)| *t == tab).map_or("Scene", |(_, k)| k)
}

fn tab(key: &str) -> Option<EditorTab> {
    TABS.iter().find(|(_, k)| *k == key).map(|(t, _)| *t)
}

/// Describe the main area of `dock` (None if it holds nothing).
pub fn capture(dock: &DockState<EditorTab>) -> Option<LayoutNode> {
    describe(dock.main_surface(), NodeIndex::root())
}

fn describe(tree: &Tree<EditorTab>, at: NodeIndex) -> Option<LayoutNode> {
    if at.0 >= tree.len() {
        return None;
    }
    match &tree[at] {
        Node::Empty => None,
        Node::Leaf(leaf) => Some(LayoutNode::Tabs { tabs: leaf.tabs.iter().map(|t| key(*t).to_string()).collect(), active: leaf.active.0 }),
        Node::Horizontal(split) => match (describe(tree, at.left()), describe(tree, at.right())) {
            (Some(left), Some(right)) => Some(LayoutNode::Row { fraction: split.fraction, left: Box::new(left), right: Box::new(right) }),
            (one, other) => one.or(other),
        },
        Node::Vertical(split) => match (describe(tree, at.left()), describe(tree, at.right())) {
            (Some(top), Some(bottom)) => Some(LayoutNode::Column { fraction: split.fraction, top: Box::new(top), bottom: Box::new(bottom) }),
            (one, other) => one.or(other),
        },
    }
}

impl LayoutNode {
    /// The known panels of the first (left / top) group.
    fn first_tabs(&self) -> Vec<EditorTab> {
        match self {
            LayoutNode::Tabs { tabs, .. } => tabs.iter().filter_map(|k| tab(k)).collect(),
            LayoutNode::Row { left, .. } => left.first_tabs(),
            LayoutNode::Column { top, .. } => top.first_tabs(),
        }
    }
}

/// The dock `layout` describes, or None if it can't be used (a group with no
/// known panel, a panel twice, or no Scene view): the caller keeps the default.
pub fn build(layout: &LayoutNode) -> Option<DockState<EditorTab>> {
    let first = layout.first_tabs();
    if first.is_empty() {
        return None;
    }
    let mut state = DockState::new(first);
    fill(state.main_surface_mut(), NodeIndex::root(), layout)?;
    let tabs: Vec<EditorTab> = state.main_surface().tabs().copied().collect();
    let unique = tabs.iter().enumerate().all(|(i, t)| !tabs[..i].contains(t));
    (unique && tabs.contains(&EditorTab::Scene)).then_some(state)
}

fn fill(tree: &mut Tree<EditorTab>, at: NodeIndex, layout: &LayoutNode) -> Option<()> {
    match layout {
        LayoutNode::Tabs { active, .. } => {
            let leaf = tree[at].get_leaf_mut()?;
            leaf.active = TabIndex((*active).min(leaf.tabs.len().saturating_sub(1)));
            Some(())
        }
        LayoutNode::Row { fraction, left, right } => {
            let new = right.first_tabs();
            if new.is_empty() {
                return None;
            }
            let [l, r] = tree.split_right(at, fraction.clamp(0.05, 0.95), new);
            fill(tree, l, left)?;
            fill(tree, r, right)
        }
        LayoutNode::Column { fraction, top, bottom } => {
            let new = bottom.first_tabs();
            if new.is_empty() {
                return None;
            }
            let [t, b] = tree.split_below(at, fraction.clamp(0.05, 0.95), new);
            fill(tree, t, top)?;
            fill(tree, b, bottom)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_round_trip() {
        for standalone in [true, false] {
            let mut dock = super::super::default_layout(standalone);
            // The open tab of a group is kept too.
            if let Some(found) = dock.find_tab(&EditorTab::Code) {
                let _ = dock.set_active_tab(found);
            }
            let described = capture(&dock).expect("described");
            let text = ron::ser::to_string(&described).unwrap();
            let back: LayoutNode = ron::from_str(&text).unwrap();
            let rebuilt = build(&back).expect("rebuilt");
            assert_eq!(capture(&rebuilt), Some(described), "standalone {standalone}");
        }
    }

    #[test]
    fn default_is_unity_like() {
        // Hierarchy | (Scene… over Assets | Console) | Inspector…
        let LayoutNode::Row { left: middle_and_hierarchy, right: inspector, .. } = capture(&super::super::default_layout(true)).unwrap() else {
            panic!("a row")
        };
        assert!(matches!(*inspector, LayoutNode::Tabs { ref tabs, .. } if tabs[0] == "Inspector"));
        let LayoutNode::Row { left: hierarchy, right: middle, .. } = *middle_and_hierarchy else { panic!("hierarchy left") };
        assert!(matches!(*hierarchy, LayoutNode::Tabs { ref tabs, .. } if tabs == &["Hierarchy"]));
        let LayoutNode::Column { top, bottom, .. } = *middle else { panic!("scene over the bottom row") };
        assert!(matches!(*top, LayoutNode::Tabs { ref tabs, .. } if tabs[0] == "Scene"));
        assert!(matches!(*bottom, LayoutNode::Row { .. }));
    }

    #[test]
    fn unusable_layouts_are_refused() {
        let no_scene = LayoutNode::Tabs { tabs: vec!["Console".into()], active: 0 };
        assert!(build(&no_scene).is_none());
        let unknown = LayoutNode::Row {
            fraction: 0.5,
            left: Box::new(LayoutNode::Tabs { tabs: vec!["Scene".into()], active: 0 }),
            right: Box::new(LayoutNode::Tabs { tabs: vec!["Gone".into()], active: 0 }),
        };
        assert!(build(&unknown).is_none());
        let twice = LayoutNode::Row {
            fraction: 0.5,
            left: Box::new(LayoutNode::Tabs { tabs: vec!["Scene".into()], active: 0 }),
            right: Box::new(LayoutNode::Tabs { tabs: vec!["Scene".into()], active: 0 }),
        };
        assert!(build(&twice).is_none());
    }
}
