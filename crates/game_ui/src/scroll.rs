//! [`UiScrollView`]: a view that scrolls its content (Unity's Scroll Rect
//! with its viewport): the mouse wheel (Bevy's `ScrollArea`) and dragging
//! the content scroll it.

use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::camera::NormalizedRenderTarget;
use bevy::ui::ScrollPosition;
use bevy::ui_widgets::ScrollArea;
use editor_runtime::SimulationState;

use crate::rect::RectTransform;

/// Scrolls what is inside it (Unity's Scroll View). Its child (usually
/// "Content", with a layout group) sits at the top, as wide as the view
/// when only vertical scrolling is on, and grows with what it holds (at
/// least its own RectTransform size, Unity's Content Size Fitter). While
/// playing, the mouse wheel and dragging scroll it.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiScrollView {
    pub horizontal: bool,
    pub vertical: bool,
    /// Dragging the content scrolls it (touch-style), besides the wheel.
    pub drag_to_scroll: bool,
}

impl Default for UiScrollView {
    fn default() -> Self {
        Self { horizontal: false, vertical: true, drag_to_scroll: true }
    }
}

impl UiScrollView {
    /// The view's own node: clips, scrolls the enabled axes, and stacks its
    /// child at the top.
    pub fn apply_to(&self, node: &mut Node) {
        let axis = |on: bool| if on { OverflowAxis::Scroll } else { OverflowAxis::Clip };
        node.overflow = Overflow { x: axis(self.horizontal), y: axis(self.vertical) };
        node.display = Display::Flex;
        node.flex_direction = FlexDirection::Column;
        node.align_items = AlignItems::FlexStart;
        node.justify_content = JustifyContent::FlexStart;
    }

    /// A child's node: at the top, full width / height on an axis that
    /// doesn't scroll, growing with its content (at least its own size) on
    /// one that does.
    pub fn child_node(&self, rect: &RectTransform, scale: f32, node: &mut Node) {
        let px = |v: f32| Val::Px(v * scale);
        node.position_type = PositionType::Relative;
        node.flex_shrink = 0.0;
        if self.horizontal {
            node.width = Val::Auto;
            node.min_width = px(rect.size_delta.x.max(0.0));
        } else {
            node.width = Val::Percent(100.0);
        }
        if self.vertical {
            node.height = Val::Auto;
            node.min_height = px(rect.size_delta.y.max(0.0));
        } else {
            node.height = Val::Percent(100.0);
        }
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_observer(|add: On<Add, UiScrollView>, mut c: Commands| {
        c.entity(add.entity).insert(ScrollArea);
    })
    .add_observer(|r: On<Remove, UiScrollView>, mut c: Commands| {
        if let Ok(mut ec) = c.get_entity(r.entity) {
            ec.try_remove::<ScrollArea>();
        }
    })
    .add_observer(drag_scroll);
}

/// Dragging inside a scroll view while playing scrolls it. The pointer moves
/// in window pixels; the UI is laid out at its own scale (in the editor the
/// game's UI is scaled to the Game view), which the node keeps: window
/// pixels -> physical -> the node's logical pixels (one factor cancels the
/// other in a built game).
fn drag_scroll(
    mut ev: On<Pointer<Drag>>,
    mut views: Query<(&UiScrollView, &mut ScrollPosition, &ComputedNode)>,
    windows: Query<&Window>,
    state: Res<State<SimulationState>>,
) {
    let Ok((view, mut pos, node)) = views.get_mut(ev.entity) else { return };
    ev.propagate(false);
    if *state.get() == SimulationState::Editing || !view.drag_to_scroll || ev.event.button != PointerButton::Primary {
        return;
    }
    let window_scale = match &ev.pointer_location.target {
        NormalizedRenderTarget::Window(w) => windows.get(w.entity()).map_or(1.0, |w| w.scale_factor()),
        _ => 1.0,
    };
    let delta = ev.event.delta * window_scale * node.inverse_scale_factor();
    let visible = node.size() * node.inverse_scale_factor();
    let content = node.content_size() * node.inverse_scale_factor();
    let max = (content - visible).max(Vec2::ZERO);
    if view.horizontal {
        pos.x = (pos.x - delta.x).clamp(0.0, max.x);
    }
    if view.vertical {
        pos.y = (pos.y - delta.y).clamp(0.0, max.y);
    }
}
