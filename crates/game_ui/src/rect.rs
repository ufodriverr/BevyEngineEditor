//! How a [`RectTransform`] (Unity's RectTransform, in `editor_runtime`)
//! becomes a Bevy UI [`Node`], and the alignments UI content uses.

use bevy::prelude::*;
pub use editor_runtime::ui_rect::RectTransform;

use crate::layout::{LayoutKind, UiLayoutGroup};
use crate::scroll::UiScrollView;

/// Nine ways to line content up in a rectangle.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum UiAlignment {
    UpperLeft,
    UpperCenter,
    UpperRight,
    MiddleLeft,
    #[default]
    MiddleCenter,
    MiddleRight,
    LowerLeft,
    LowerCenter,
    LowerRight,
}

/// Where along an axis: the start (left / top), the middle or the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    Middle,
    End,
}

impl Edge {
    pub fn justify(self) -> JustifyContent {
        match self {
            Edge::Start => JustifyContent::FlexStart,
            Edge::Middle => JustifyContent::Center,
            Edge::End => JustifyContent::FlexEnd,
        }
    }

    pub fn align(self) -> AlignItems {
        match self {
            Edge::Start => AlignItems::FlexStart,
            Edge::Middle => AlignItems::Center,
            Edge::End => AlignItems::FlexEnd,
        }
    }
}

impl UiAlignment {
    /// (horizontal, vertical); vertical Start is the top.
    pub fn edges(self) -> (Edge, Edge) {
        use Edge::*;
        match self {
            UiAlignment::UpperLeft => (Start, Start),
            UiAlignment::UpperCenter => (Middle, Start),
            UiAlignment::UpperRight => (End, Start),
            UiAlignment::MiddleLeft => (Start, Middle),
            UiAlignment::MiddleCenter => (Middle, Middle),
            UiAlignment::MiddleRight => (End, Middle),
            UiAlignment::LowerLeft => (Start, End),
            UiAlignment::LowerCenter => (Middle, End),
            UiAlignment::LowerRight => (End, End),
        }
    }
}

/// How a UI object's own content is arranged: by a layout group, as text
/// (one child line up per the alignment), as a scroll view (with the room
/// it keeps for its scrollbars, logical pixels), or not at all.
pub enum Content<'a> {
    Free,
    Group(&'a UiLayoutGroup),
    Text(UiAlignment),
    Scroll(&'a UiScrollView, Vec2),
}

/// What places a UI object: its anchors, its parent's layout group, or its
/// parent scroll view (with how far it is scrolled, logical pixels).
pub enum Placement<'a> {
    Anchors,
    Group(&'a UiLayoutGroup),
    Scroll(&'a UiScrollView, Vec2),
}

/// The Bevy UI node for a UI object. `scale` is its canvas's scale (canvas
/// pixels → logical pixels).
pub fn node_for(rect: &RectTransform, placement: Placement, content: Content, scale: f32) -> Node {
    let mut node = Node::default();
    let px = |v: f32| Val::Px(v * scale);
    match placement {
        Placement::Scroll(view, offset) => view.child_node(rect, scale, offset, &mut node),
        Placement::Anchors => {
            // Absolute insets at the anchors (percent of the parent) plus
            // margins of the pixel offsets: CSS solves the width from
            // left + right + margins, the same sum as Unity's anchors plus
            // offsets, so both a fixed and a stretched axis need no
            // per-frame layout code.
            let (min, max) = (rect.offset_min(), rect.offset_max());
            node.position_type = PositionType::Absolute;
            node.left = Val::Percent(rect.anchor_min.x * 100.0);
            node.right = Val::Percent((1.0 - rect.anchor_max.x) * 100.0);
            node.bottom = Val::Percent(rect.anchor_min.y * 100.0);
            node.top = Val::Percent((1.0 - rect.anchor_max.y) * 100.0);
            node.margin = UiRect { left: px(min.x), right: px(-max.x), bottom: px(min.y), top: px(-max.y) };
        }
        Placement::Group(group) => {
            node.position_type = PositionType::Relative;
            match group.kind {
                // The cell decides the size.
                LayoutKind::Grid => {}
                LayoutKind::Horizontal => {
                    node.width = px(rect.size_delta.x);
                    node.height = if group.child_force_expand.y { Val::Auto } else { px(rect.size_delta.y) };
                    node.flex_grow = if group.child_force_expand.x { 1.0 } else { 0.0 };
                    node.flex_shrink = 0.0;
                    if group.child_force_expand.y {
                        node.align_self = AlignSelf::Stretch;
                    }
                }
                LayoutKind::Vertical => {
                    node.height = px(rect.size_delta.y);
                    node.width = if group.child_force_expand.x { Val::Auto } else { px(rect.size_delta.x) };
                    node.flex_grow = if group.child_force_expand.y { 1.0 } else { 0.0 };
                    node.flex_shrink = 0.0;
                    if group.child_force_expand.x {
                        node.align_self = AlignSelf::Stretch;
                    }
                }
            }
        }
    }
    apply_content(&mut node, content, scale);
    node
}

/// How the object lays out what is inside it.
pub fn apply_content(node: &mut Node, content: Content, scale: f32) {
    match content {
        Content::Free => {}
        Content::Group(group) => group.apply_to(node, scale),
        Content::Scroll(view, reserve) => view.apply_to(node, reserve),
        Content::Text(alignment) => {
            // The text's line box is the one flex child: vertical alignment
            // is the column's main axis; horizontal is the text's own
            // justification across the full width.
            let (_, v) = alignment.edges();
            node.display = Display::Flex;
            node.flex_direction = FlexDirection::Column;
            node.justify_content = v.justify();
            node.align_items = AlignItems::Stretch;
        }
    }
}

/// The translation that makes Bevy's rotation and scale (around the node's
/// centre) turn around the pivot instead, for a node `size` logical pixels
/// big.
pub fn pivot_translation(rect: &RectTransform, size: Vec2) -> Vec2 {
    // From the centre to the pivot, in Bevy's y-down pixels.
    let d = Vec2::new((rect.pivot.x - 0.5) * size.x, (0.5 - rect.pivot.y) * size.y);
    // Bevy's rotation is clockwise on screen for positive angles in y-down
    // space; Unity's z rotation is counter-clockwise.
    let turned = Vec2::from_angle(-rect.rotation.to_radians()).rotate(d * rect.scale);
    d - turned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insets(node: &Node) -> [Val; 8] {
        [node.left, node.right, node.top, node.bottom, node.margin.left, node.margin.right, node.margin.top, node.margin.bottom]
    }

    /// Solve one axis the way CSS does for an absolutely placed box with
    /// both insets and margins: (start, size) in a parent of `parent`.
    fn solve(parent: f32, start: Val, end: Val, m_start: Val, m_end: Val) -> (f32, f32) {
        let r = |v: Val| match v {
            Val::Percent(p) => parent * p / 100.0,
            Val::Px(p) => p,
            _ => 0.0,
        };
        let size = parent - r(start) - r(end) - r(m_start) - r(m_end);
        (r(start) + r(m_start), size)
    }

    fn placed(rect: &RectTransform, parent: Vec2) -> Rect {
        let n = node_for(rect, Placement::Anchors, Content::Free, 1.0);
        let (x, w) = solve(parent.x, n.left, n.right, n.margin.left, n.margin.right);
        let (y_bottom, h) = solve(parent.y, n.bottom, n.top, n.margin.bottom, n.margin.top);
        Rect::from_corners(Vec2::new(x, y_bottom), Vec2::new(x + w, y_bottom + h))
    }

    fn close(a: Rect, b: Rect) -> bool {
        (a.min - b.min).abs().max_element() < 1e-3 && (a.max - b.max).abs().max_element() < 1e-3
    }

    #[test]
    fn fixed_and_stretched_axes_match_unity() {
        let parent = Vec2::new(800.0, 600.0);
        let cases = [
            // Centred 100x50, moved 20 right and 10 up.
            RectTransform { anchored_position: Vec2::new(20.0, 10.0), size_delta: Vec2::new(100.0, 50.0), ..default() },
            // Top-left corner, pivot top-left, 10 px in.
            RectTransform {
                anchor_min: Vec2::new(0.0, 1.0),
                anchor_max: Vec2::new(0.0, 1.0),
                pivot: Vec2::new(0.0, 1.0),
                anchored_position: Vec2::new(10.0, -10.0),
                size_delta: Vec2::new(200.0, 40.0),
                ..default()
            },
            // Stretched with a 16 px inset on every side.
            RectTransform { anchor_min: Vec2::ZERO, anchor_max: Vec2::ONE, size_delta: Vec2::splat(-32.0), ..default() },
            // A bar along the bottom: stretched x, fixed height, pivot at the bottom.
            RectTransform {
                anchor_min: Vec2::new(0.0, 0.0),
                anchor_max: Vec2::new(1.0, 0.0),
                pivot: Vec2::new(0.5, 0.0),
                anchored_position: Vec2::new(0.0, 8.0),
                size_delta: Vec2::new(-20.0, 30.0),
                ..default()
            },
            // Odd anchors and pivot.
            RectTransform {
                anchor_min: Vec2::new(0.25, 0.1),
                anchor_max: Vec2::new(0.6, 0.1),
                pivot: Vec2::new(0.3, 0.8),
                anchored_position: Vec2::new(-12.0, 33.0),
                size_delta: Vec2::new(5.0, 70.0),
                ..default()
            },
        ];
        for rect in cases {
            assert!(close(placed(&rect, parent), rect.rect_in(parent)), "{rect:?}: {:?} vs {:?}", placed(&rect, parent), rect.rect_in(parent));
        }
        // Centred 100x50 at +20,+10 in 800x600: x 370..470, y 285..335.
        let r = RectTransform { anchored_position: Vec2::new(20.0, 10.0), size_delta: Vec2::new(100.0, 50.0), ..default() };
        assert!(close(r.rect_in(parent), Rect::new(370.0, 285.0, 470.0, 335.0)));
    }

    #[test]
    fn canvas_scale_multiplies_pixels_not_percentages() {
        let r = RectTransform::at(Vec2::new(0.5, 0.5), Vec2::new(100.0, 50.0));
        let a = insets(&node_for(&r, Placement::Anchors, Content::Free, 1.0));
        let b = insets(&node_for(&r, Placement::Anchors, Content::Free, 2.0));
        assert_eq!(a[..4], b[..4]);
        assert_eq!(b[4], Val::Px(-100.0));
        assert_eq!(a[4], Val::Px(-50.0));
    }

    #[test]
    fn pivot_turn_keeps_the_pivot_in_place() {
        let rect = RectTransform { pivot: Vec2::new(0.0, 1.0), rotation: 90.0, ..default() };
        let size = Vec2::new(100.0, 40.0);
        let t = pivot_translation(&rect, size);
        // The pivot (top-left, -50,-20 from the centre in y-down pixels)
        // must map onto itself: centre-relative p' = R p + t.
        let p = Vec2::new(-50.0, -20.0);
        let mapped = Vec2::from_angle(-rect.rotation.to_radians()).rotate(p) + t;
        assert!((mapped - p).length() < 1e-3, "{mapped:?}");
        assert_eq!(pivot_translation(&RectTransform::default(), size), Vec2::ZERO);
    }
}
