//! [`UiLayoutGroup`]: Unity's Horizontal / Vertical / Grid Layout Group,
//! which places a UI object's children in a row, a column or a grid
//! (Bevy UI's flexbox and grid layout).

use bevy::prelude::*;

use crate::rect::UiAlignment;

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum LayoutKind {
    /// Children side by side, left to right.
    #[default]
    Horizontal,
    /// Children one under another, top to bottom.
    Vertical,
    /// Children in cells of `cell_size`, row by row.
    Grid,
}

/// Space inside the group's edges, in canvas pixels.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub struct UiPadding {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

/// Places this UI object's children in a row, a column or a grid, as
/// Unity's layout groups do. The children's RectTransform anchors and
/// positions are then unused; their `size_delta` is their size (in a grid,
/// `cell_size` is).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub struct UiLayoutGroup {
    pub kind: LayoutKind,
    pub padding: UiPadding,
    /// Pixels between children: x between columns, y between rows.
    pub spacing: Vec2,
    /// Where the children sit as a block when they don't fill the group.
    pub child_alignment: UiAlignment,
    /// Stretch the children to fill the group: x across, y down (Unity's
    /// "Child Force Expand").
    pub child_force_expand: BVec2,
    /// Grid: each cell's size in pixels.
    pub cell_size: Vec2,
    /// Grid: cells per row; 0 = as many as fit.
    pub columns: u32,
}

impl Default for UiLayoutGroup {
    fn default() -> Self {
        Self {
            kind: LayoutKind::Vertical,
            padding: UiPadding::default(),
            spacing: Vec2::splat(8.0),
            child_alignment: UiAlignment::UpperLeft,
            child_force_expand: BVec2::FALSE,
            cell_size: Vec2::new(100.0, 100.0),
            columns: 0,
        }
    }
}

impl UiLayoutGroup {
    /// Set the container half of `node` (`scale`: canvas → logical pixels).
    pub fn apply_to(&self, node: &mut Node, scale: f32) {
        let px = |v: f32| Val::Px(v * scale);
        node.padding = UiRect {
            left: px(self.padding.left),
            right: px(self.padding.right),
            top: px(self.padding.top),
            bottom: px(self.padding.bottom),
        };
        node.column_gap = px(self.spacing.x);
        node.row_gap = px(self.spacing.y);
        let (h, v) = self.child_alignment.edges();
        match self.kind {
            LayoutKind::Horizontal => {
                node.display = Display::Flex;
                node.flex_direction = FlexDirection::Row;
                node.justify_content = h.justify();
                node.align_items = v.align();
            }
            LayoutKind::Vertical => {
                node.display = Display::Flex;
                node.flex_direction = FlexDirection::Column;
                node.justify_content = v.justify();
                node.align_items = h.align();
            }
            LayoutKind::Grid => {
                node.display = Display::Grid;
                let repeat = match self.columns {
                    0 => GridTrackRepetition::AutoFill,
                    n => GridTrackRepetition::Count(n as u16),
                };
                node.grid_template_columns = vec![RepeatedGridTrack::px(repeat, self.cell_size.x * scale)];
                node.grid_auto_rows = vec![GridTrack::px(self.cell_size.y * scale)];
                node.justify_content = h.justify();
                node.align_content = match v.align() {
                    AlignItems::FlexStart => AlignContent::FlexStart,
                    AlignItems::Center => AlignContent::Center,
                    _ => AlignContent::FlexEnd,
                };
            }
        }
    }
}
