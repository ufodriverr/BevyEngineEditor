//! [`UiScrollView`]: a view that scrolls its content (Unity's Scroll Rect
//! with its viewport). While playing the mouse wheel and dragging the
//! content scroll it, with Unity's Movement Type (Unrestricted / Elastic /
//! Clamped), Inertia and Deceleration Rate; scrollbars it names
//! ([`crate::UiScrollbar`]) show and set where it is, hide when there is
//! nothing to scroll (Visibility) and make room for themselves.
//!
//! Where the content is lives in the runtime [`UiScrollState`] (an offset
//! that may leave the range while it overshoots); the content children are
//! moved by it (their `left` / `top`), as Unity moves the Content's
//! RectTransform. The state changes only on explicit input (wheel, drag, a
//! scrollbar) and, while it moves after a drag, each frame until it settles
//! (`ScrollMotion::Moving`).

use bevy::ecs::entity::EntityHashSet;
use bevy::ecs::system::SystemParam;
use bevy::input::mouse::MouseScrollUnit;
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use editor_runtime::SimulationState;

use crate::canvas::{CanvasScale, UiCanvas};
use crate::controls::{UiEvent, named_descendant};
use crate::rect::RectTransform;
use crate::scrollbar::UiScrollbar;

/// How far the content may go past its ends (Unity's Scroll Rect ▸ Movement
/// Type).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum UiMovementType {
    /// Anywhere: it stays where it is left.
    Unrestricted,
    /// Past the ends with a rubber band, springing back when let go.
    #[default]
    Elastic,
    /// Never past the ends.
    Clamped,
}

impl UiMovementType {
    /// Where a drag to `raw` puts the content on an axis that scrolls
    /// `0..=max`, in a view `view` long.
    pub fn dragged(self, raw: f32, max: f32, view: f32) -> f32 {
        let clamped = raw.clamp(0.0, max.max(0.0));
        match self {
            UiMovementType::Unrestricted => raw,
            UiMovementType::Clamped => clamped,
            UiMovementType::Elastic => clamped + rubber(raw - clamped, view),
        }
    }
}

/// When a scroll view's scrollbar shows (Unity's Scrollbar Visibility).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum UiScrollbarVisibility {
    /// Always, with room kept for it.
    Permanent,
    /// Only while there is something to scroll; its room stays kept.
    AutoHide,
    /// Only while there is something to scroll; the view takes its room
    /// while it is hidden.
    #[default]
    AutoHideAndExpandViewport,
}

/// Scrolls what is inside it (Unity's Scroll View). Its child (usually
/// "Content", with a layout group) sits at the top, as wide as the view
/// when only vertical scrolling is on, and grows with what it holds (at
/// least its own RectTransform size, Unity's Content Size Fitter). While
/// playing, the mouse wheel and dragging scroll it. Scrollbars under it are
/// placed by their own anchors and don't scroll.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiScrollView {
    pub horizontal: bool,
    pub vertical: bool,
    /// How far the content may go past its ends.
    pub movement_type: UiMovementType,
    /// Elastic: about how long (seconds) the content takes to spring back.
    pub elasticity: f32,
    /// After a drag is let go the content keeps moving, slowing down.
    pub inertia: bool,
    /// Inertia: the share of its speed the content keeps each second (0
    /// stops at once, 1 never slows; Unity's 0.135).
    pub deceleration_rate: f32,
    /// Mouse-wheel speed (1 = Bevy's line height per wheel step).
    pub scroll_sensitivity: f32,
    /// Dragging the content scrolls it (touch-style), besides the wheel.
    pub drag_to_scroll: bool,
    /// `Name` of the horizontal [`UiScrollbar`] (under the view, or anywhere).
    #[reflect(@editor_runtime::AssetField::Object)]
    pub horizontal_scrollbar: String,
    pub horizontal_scrollbar_visibility: UiScrollbarVisibility,
    /// Canvas pixels between the content and the horizontal scrollbar
    /// (negative overlaps them, Unity's -3).
    pub horizontal_scrollbar_spacing: f32,
    /// `Name` of the vertical [`UiScrollbar`].
    #[reflect(@editor_runtime::AssetField::Object)]
    pub vertical_scrollbar: String,
    pub vertical_scrollbar_visibility: UiScrollbarVisibility,
    pub vertical_scrollbar_spacing: f32,
}

impl Default for UiScrollView {
    fn default() -> Self {
        Self {
            horizontal: false,
            vertical: true,
            movement_type: UiMovementType::Elastic,
            elasticity: 0.1,
            inertia: true,
            deceleration_rate: 0.135,
            scroll_sensitivity: 1.0,
            drag_to_scroll: true,
            horizontal_scrollbar: String::new(),
            horizontal_scrollbar_visibility: UiScrollbarVisibility::AutoHideAndExpandViewport,
            horizontal_scrollbar_spacing: -3.0,
            vertical_scrollbar: String::new(),
            vertical_scrollbar_visibility: UiScrollbarVisibility::AutoHideAndExpandViewport,
            vertical_scrollbar_spacing: -3.0,
        }
    }
}

impl UiScrollView {
    /// Does it scroll along `axis` (0 = x, 1 = y)?
    pub fn scrolls(&self, axis: usize) -> bool {
        if axis == 0 { self.horizontal } else { self.vertical }
    }

    /// The view's own node: clips, stacks its child at the top, and keeps
    /// `reserve` free for its scrollbars (x at the right for the vertical
    /// one, y at the bottom for the horizontal one; logical pixels).
    pub fn apply_to(&self, node: &mut Node, reserve: Vec2) {
        node.overflow = Overflow::clip();
        node.display = Display::Flex;
        node.flex_direction = FlexDirection::Column;
        node.align_items = AlignItems::FlexStart;
        node.justify_content = JustifyContent::FlexStart;
        node.padding = reserve_padding(reserve);
    }

    /// A child's node: at the top, full width / height on an axis that
    /// doesn't scroll, growing with its content (at least its own size) on
    /// one that does, moved by the view's scroll `offset` (logical pixels).
    pub fn child_node(&self, rect: &RectTransform, scale: f32, offset: Vec2, node: &mut Node) {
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
        (node.left, node.top) = offset_insets(offset);
    }
}

fn reserve_padding(reserve: Vec2) -> UiRect {
    UiRect { right: Val::Px(reserve.x.max(0.0)), bottom: Val::Px(reserve.y.max(0.0)), ..default() }
}

/// The content's `left` / `top` for a scroll offset (Auto at rest, like
/// any node).
fn offset_insets(offset: Vec2) -> (Val, Val) {
    let inset = |o: f32| if o == 0.0 { Val::Auto } else { Val::Px(-o) };
    (inset(offset.x), inset(offset.y))
}

/// Unity's rubber band: how far content dragged `over` past its end shows
/// past it, in a view `view` long.
pub fn rubber(over: f32, view: f32) -> f32 {
    if view <= 0.0 || over == 0.0 {
        return 0.0;
    }
    (1.0 - 1.0 / (over.abs() * 0.55 / view + 1.0)) * view * over.signum()
}

/// Unity's Mathf.SmoothDamp (no speed limit): `current` toward `target`,
/// taking about `smooth_time` seconds; `velocity` is kept between calls.
pub fn smooth_damp(current: f32, target: f32, velocity: &mut f32, smooth_time: f32, dt: f32) -> f32 {
    let smooth_time = smooth_time.max(0.0001);
    let omega = 2.0 / smooth_time;
    let x = omega * dt;
    let exp = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
    let change = current - target;
    let temp = (*velocity + omega * change) * dt;
    *velocity = (*velocity - omega * temp) * exp;
    let mut output = target + (change + temp) * exp;
    // Never past the target.
    if (target - current > 0.0) == (output > target) {
        output = target;
        *velocity = 0.0;
    }
    output
}

/// How a scroll view's content moves now. One enum, its transitions in
/// [`UiScrollState`]'s methods.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ScrollMotion {
    /// Still.
    #[default]
    Resting,
    /// Following a drag: the offset when it started, and the offset the
    /// last frame (the speed is measured from it, for inertia).
    Dragging { start: Vec2, previous: Vec2 },
    /// Let go (or wheeled past an end): coasting and / or springing back,
    /// each frame until it is still and in range.
    Moving,
}

/// Runtime: where a scroll view's content is (not saved).
#[derive(Component, Clone, Copy, Debug, PartialEq, Default)]
pub struct UiScrollState {
    /// How far the content is scrolled from its rest at the top-left, in
    /// logical pixels (+x right, +y down). Outside 0..=max while it
    /// overshoots (Elastic) or is left there (Unrestricted).
    pub offset: Vec2,
    /// Pixels per second.
    pub velocity: Vec2,
    pub motion: ScrollMotion,
    /// Room kept for the scrollbars (logical pixels): x at the right (the
    /// vertical one), y at the bottom (the horizontal one).
    pub reserve: Vec2,
}

impl UiScrollState {
    /// A drag starts: content the layout shrank under it starts from where
    /// it shows.
    pub fn begin_drag(&mut self, view: &UiScrollView, max: Vec2) {
        if self.motion == ScrollMotion::Resting && view.movement_type != UiMovementType::Unrestricted {
            self.offset = self.offset.clamp(Vec2::ZERO, max.max(Vec2::ZERO));
        }
        self.velocity = Vec2::ZERO;
        self.motion = ScrollMotion::Dragging { start: self.offset, previous: self.offset };
    }

    /// The pointer has moved `moved` logical pixels since the drag started
    /// (dragging down shows what is above). `visible` is the view's size.
    pub fn drag_to(&mut self, moved: Vec2, view: &UiScrollView, max: Vec2, visible: Vec2) {
        let ScrollMotion::Dragging { start, .. } = self.motion else { return };
        let raw = start - moved;
        for axis in 0..2 {
            if view.scrolls(axis) {
                self.offset[axis] = view.movement_type.dragged(raw[axis], max[axis], visible[axis]);
            }
        }
    }

    /// The drag ends: it coasts on (Inertia) and / or springs back.
    pub fn end_drag(&mut self, view: &UiScrollView) {
        if matches!(self.motion, ScrollMotion::Dragging { .. }) {
            if !view.inertia {
                self.velocity = Vec2::ZERO;
            }
            self.motion = ScrollMotion::Moving;
        }
    }

    /// A wheel turn of `delta` logical pixels (+y: wheel up, shows what is
    /// above). Ignored during a drag.
    pub fn wheel(&mut self, delta: Vec2, view: &UiScrollView, max: Vec2) {
        if matches!(self.motion, ScrollMotion::Dragging { .. }) {
            return;
        }
        let mut d = delta * view.scroll_sensitivity;
        // One scrolling axis takes the wheel's larger one (Unity's).
        if view.vertical && !view.horizontal {
            if d.x.abs() > d.y.abs() {
                d.y = d.x;
            }
            d.x = 0.0;
        } else if view.horizontal && !view.vertical {
            if d.y.abs() > d.x.abs() {
                d.x = d.y;
            }
            d.y = 0.0;
        }
        for axis in 0..2 {
            if !view.scrolls(axis) {
                continue;
            }
            let o = self.offset[axis] - d[axis];
            self.offset[axis] = match view.movement_type {
                UiMovementType::Clamped => o.clamp(0.0, max[axis].max(0.0)),
                _ => o,
            };
        }
        // Springs back from past an end (Elastic) or finishes a coast.
        self.motion = ScrollMotion::Moving;
    }

    /// A scrollbar was moved to `value` on `axis` (Unity's normalized
    /// position: x 0 = left; y 1 = top).
    pub fn set_normalized(&mut self, axis: usize, value: f32, max: Vec2) {
        let value = value.clamp(0.0, 1.0);
        self.offset[axis] = max[axis].max(0.0) * if axis == 0 { value } else { 1.0 - value };
        self.velocity[axis] = 0.0;
        if self.motion == ScrollMotion::Moving && self.velocity == Vec2::ZERO {
            self.motion = ScrollMotion::Resting;
        }
    }

    /// Unity's normalized position on `axis` for a scrollbar (x 0 = left,
    /// y 1 = top), and the visible share of the content (the handle's size).
    pub fn normalized(&self, axis: usize, max: Vec2, visible: Vec2) -> (f32, f32) {
        let max_a = max[axis].max(0.0);
        let content = max_a + visible[axis];
        let o = self.offset[axis];
        let over = o - o.clamp(0.0, max_a);
        let size = if content > 0.0 { ((visible[axis] - over.abs()) / content).clamp(0.0, 1.0) } else { 1.0 };
        let share = if max_a > 0.0 { (o / max_a).clamp(0.0, 1.0) } else { 0.0 };
        (if axis == 0 { share } else { 1.0 - share }, size)
    }

    /// One frame of `dt` seconds: the speed while dragging; coasting and
    /// springing back after. Settles to Resting.
    pub fn tick(&mut self, dt: f32, view: &UiScrollView, max: Vec2) {
        if dt <= 0.0 {
            return;
        }
        match self.motion {
            ScrollMotion::Resting => {}
            ScrollMotion::Dragging { start, previous } => {
                let speed = (self.offset - previous) / dt;
                self.velocity = self.velocity.lerp(speed, (dt * 10.0).min(1.0));
                self.motion = ScrollMotion::Dragging { start, previous: self.offset };
            }
            ScrollMotion::Moving => {
                let mut still = true;
                for axis in 0..2 {
                    if !view.scrolls(axis) {
                        self.velocity[axis] = 0.0;
                        continue;
                    }
                    let max = max[axis].max(0.0);
                    let o = self.offset[axis];
                    let back = o.clamp(0.0, max) - o;
                    let mut v = self.velocity[axis];
                    let mut next = o;
                    if view.movement_type == UiMovementType::Elastic && back != 0.0 {
                        next = smooth_damp(o, o + back, &mut v, view.elasticity, dt);
                        if v.abs() < 1.0 {
                            v = 0.0;
                        }
                        // Within half a pixel: there.
                        if (o + back - next).abs() < 0.5 {
                            next = o + back;
                            v = 0.0;
                        }
                    } else if view.inertia {
                        v *= view.deceleration_rate.clamp(0.0, 1.0).powf(dt);
                        if v.abs() < 1.0 {
                            v = 0.0;
                        }
                        next = o + v * dt;
                    } else {
                        v = 0.0;
                    }
                    if view.movement_type == UiMovementType::Clamped {
                        let c = next.clamp(0.0, max);
                        if c != next {
                            next = c;
                            v = 0.0;
                        }
                    }
                    self.offset[axis] = next;
                    self.velocity[axis] = v;
                    let past_end = view.movement_type == UiMovementType::Elastic && next.clamp(0.0, max) != next;
                    still &= v == 0.0 && !past_end;
                }
                if still {
                    self.motion = ScrollMotion::Resting;
                }
            }
        }
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_observer(|add: On<Add, UiScrollView>, mut c: Commands| {
        c.entity(add.entity).insert(UiScrollState::default());
    })
    .add_observer(|r: On<Remove, UiScrollView>, mut c: Commands| {
        if let Ok(mut ec) = c.get_entity(r.entity) {
            ec.try_remove::<UiScrollState>();
        }
    })
    .add_observer(wheel_scroll)
    .add_observer(drag_start)
    .add_observer(drag_scroll)
    .add_observer(drag_end);
}

/// A scroll view's sizes for scrolling it, in logical pixels.
#[derive(SystemParam)]
pub(crate) struct ScrollMeasure<'w, 's> {
    nodes: Query<'w, 's, &'static ComputedNode>,
    children: Query<'w, 's, &'static Children>,
    bars: Query<'w, 's, (), With<UiScrollbar>>,
}

impl ScrollMeasure<'_, '_> {
    /// (visible, max): the part of the view the content shows in (its size
    /// less the room kept for scrollbars), and how far it scrolls on each
    /// axis.
    fn measure(&self, view: Entity, reserve: Vec2) -> Option<(Vec2, Vec2)> {
        let node = self.nodes.get(view).ok()?;
        let visible = (node.size() * node.inverse_scale_factor() - reserve).max(Vec2::ZERO);
        // The children stack in a column (see `UiScrollView::apply_to`).
        let mut content = Vec2::ZERO;
        for c in self.children.get(view).into_iter().flatten() {
            if self.bars.contains(*c) {
                continue;
            }
            if let Ok(n) = self.nodes.get(*c) {
                let size = n.size() * n.inverse_scale_factor();
                content = Vec2::new(content.x.max(size.x), content.y + size.y);
            }
        }
        Some((visible, (content - visible).max(Vec2::ZERO)))
    }
}

fn playing(state: &State<SimulationState>) -> bool {
    *state.get() != SimulationState::Editing
}

/// The wheel over a scroll view while playing (Unity's OnScroll).
fn wheel_scroll(
    mut ev: On<Pointer<Scroll>>,
    mut views: Query<(&UiScrollView, &mut UiScrollState)>,
    measure: ScrollMeasure,
    state: Res<State<SimulationState>>,
) {
    let Ok((view, mut scroll)) = views.get_mut(ev.entity) else { return };
    ev.propagate(false);
    if !playing(&state) {
        return;
    }
    let Some((_, max)) = measure.measure(ev.entity, scroll.reserve) else { return };
    let per_step = match ev.event.unit {
        MouseScrollUnit::Line => MouseScrollUnit::SCROLL_UNIT_CONVERSION_FACTOR,
        MouseScrollUnit::Pixel => 1.0,
    };
    scroll.wheel(Vec2::new(ev.event.x, ev.event.y) * per_step, view, max);
}

/// A pointer distance to the UI's logical pixels. The pointer moves in the
/// game's window pixels (in the editor too: the Game view maps pointer
/// events into the game's window, `editor::pointer_capture`) or in a
/// world-space canvas's texture pixels; either way the UI's logical pixels
/// are those divided by `UiScale`.
fn to_node_pixels(v: Vec2, ui_scale: f32) -> Vec2 {
    v / ui_scale.max(f32::EPSILON)
}

fn drag_start(
    mut ev: On<Pointer<DragStart>>,
    mut views: Query<(&UiScrollView, &mut UiScrollState)>,
    measure: ScrollMeasure,
    state: Res<State<SimulationState>>,
) {
    let Ok((view, mut scroll)) = views.get_mut(ev.entity) else { return };
    ev.propagate(false);
    if !playing(&state) || !view.drag_to_scroll || ev.event.button != PointerButton::Primary {
        return;
    }
    let Some((_, max)) = measure.measure(ev.entity, scroll.reserve) else { return };
    scroll.begin_drag(view, max);
}

/// Dragging inside a scroll view while playing scrolls it.
fn drag_scroll(
    mut ev: On<Pointer<Drag>>,
    mut views: Query<(&UiScrollView, &mut UiScrollState)>,
    measure: ScrollMeasure,
    ui_scale: Res<UiScale>,
    state: Res<State<SimulationState>>,
) {
    let Ok((view, mut scroll)) = views.get_mut(ev.entity) else { return };
    ev.propagate(false);
    if !playing(&state) || !view.drag_to_scroll || ev.event.button != PointerButton::Primary {
        return;
    }
    let moved = to_node_pixels(ev.event.distance, ui_scale.0);
    let Some((visible, max)) = measure.measure(ev.entity, scroll.reserve) else { return };
    scroll.drag_to(moved, view, max, visible);
}

fn drag_end(mut ev: On<Pointer<DragEnd>>, mut views: Query<(&UiScrollView, &mut UiScrollState)>) {
    let Ok((view, mut scroll)) = views.get_mut(ev.entity) else { return };
    ev.propagate(false);
    scroll.end_drag(view);
}

/// A scrollbar the user moved scrolls the views that name it (the bar's
/// own [`UiEvent::ValueChanged`]).
pub(crate) fn scroll_by_scrollbars(
    mut events: MessageReader<UiEvent>,
    bars: Query<(&UiScrollbar, &Name)>,
    mut views: Query<(Entity, &UiScrollView, &mut UiScrollState)>,
    measure: ScrollMeasure,
) {
    for ev in events.read() {
        let UiEvent::ValueChanged { entity, value } = ev else { continue };
        let Ok((_, name)) = bars.get(*entity) else { continue };
        for (view_entity, view, mut scroll) in &mut views {
            let axis = if view.vertical_scrollbar.trim() == name.as_str() {
                1
            } else if view.horizontal_scrollbar.trim() == name.as_str() {
                0
            } else {
                continue;
            };
            if let Some((_, max)) = measure.measure(view_entity, scroll.reserve) {
                scroll.set_normalized(axis, *value, max);
            }
        }
    }
}

/// While a view's content moves (a drag, coasting, springing back): one
/// step a frame. There is no event for "a frame passed while it moves";
/// views at rest cost a match each.
pub(crate) fn move_scroll_views(
    time: Res<Time<Real>>,
    mut views: Query<(Entity, &UiScrollView, &mut UiScrollState)>,
    measure: ScrollMeasure,
) {
    let dt = time.delta_secs();
    for (e, view, mut scroll) in &mut views {
        if scroll.motion == ScrollMotion::Resting {
            continue;
        }
        let Some((_, max)) = measure.measure(e, scroll.reserve) else { continue };
        let mut next = *scroll;
        next.tick(dt, view, max);
        scroll.set_if_neq(next);
    }
}

/// The bar named `name` for `view`: under the view first, else any object.
fn find_bar(
    view: Entity,
    name: &str,
    children: &Query<&Children>,
    names: &Query<&Name>,
    bars: &Query<(Entity, &Name), With<UiScrollbar>>,
) -> Option<Entity> {
    if name.trim().is_empty() {
        return None;
    }
    named_descendant(view, name, children, names)
        .or_else(|| bars.iter().find(|(_, n)| n.as_str() == name.trim()).map(|(e, _)| e))
}

/// The scrollbars of views whose size, content or scroll changed: their
/// value and handle size, shown or hidden (Visibility), and the room the
/// view keeps for them.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn sync_scroll_bars(
    changed_children: Query<&ChildOf, (Changed<ComputedNode>, With<RectTransform>)>,
    mut views: Query<(Entity, Ref<UiScrollView>, &mut UiScrollState, Ref<ComputedNode>, &mut Node)>,
    measure: ScrollMeasure,
    children: Query<&Children>,
    names: Query<&Name>,
    named_bars: Query<(Entity, &Name), With<UiScrollbar>>,
    mut bars: Query<(&mut UiScrollbar, Option<&mut Visibility>), Without<UiScrollView>>,
    parents: Query<&ChildOf>,
    canvases: Query<&CanvasScale, With<UiCanvas>>,
) {
    let resized: EntityHashSet = changed_children.iter().map(ChildOf::parent).collect();
    for (e, view, mut scroll, computed, mut node) in &mut views {
        // Change detection only: a view whose settings, size, content or
        // scroll changed since the last run.
        if !(view.is_changed() || scroll.is_changed() || computed.is_changed() || resized.contains(&e)) {
            continue;
        }
        let scale = crate::sync::scale_of(e, &parents, &canvases);
        let Some((visible_now, max_now)) = measure.measure(e, scroll.reserve) else { continue };
        let content = visible_now + max_now;
        let mut reserve = Vec2::ZERO;
        // Axis 1 (the vertical bar) keeps room at the right (reserve.x),
        // axis 0 (the horizontal one) at the bottom (reserve.y).
        for axis in 0..2 {
            let (name, visibility, spacing) = if axis == 1 {
                (&view.vertical_scrollbar, view.vertical_scrollbar_visibility, view.vertical_scrollbar_spacing)
            } else {
                (&view.horizontal_scrollbar, view.horizontal_scrollbar_visibility, view.horizontal_scrollbar_spacing)
            };
            let Some(bar) = find_bar(e, name, &children, &names, &named_bars) else { continue };
            // Measured as if the bar's room were the view's (Unity's
            // "is scrolling needed" before expanding the viewport).
            let room = if axis == 1 { scroll.reserve.x } else { scroll.reserve.y };
            let needed = view.scrolls(axis) && content[axis] > visible_now[axis] + room + 0.01;
            let show = match visibility {
                UiScrollbarVisibility::Permanent => true,
                UiScrollbarVisibility::AutoHide | UiScrollbarVisibility::AutoHideAndExpandViewport => needed,
            };
            let keeps_room = match visibility {
                UiScrollbarVisibility::Permanent | UiScrollbarVisibility::AutoHide => true,
                UiScrollbarVisibility::AutoHideAndExpandViewport => show,
            };
            if keeps_room {
                let thickness = measure.nodes.get(bar).map_or(0.0, |n| {
                    let size = n.size() * n.inverse_scale_factor();
                    if axis == 1 { size.x } else { size.y }
                });
                let room = (thickness + spacing * scale).max(0.0);
                if axis == 1 {
                    reserve.x = room;
                } else {
                    reserve.y = room;
                }
            }
            if let Ok((_, Some(mut v))) = bars.get_mut(bar) {
                v.set_if_neq(if show { Visibility::Inherited } else { Visibility::Hidden });
            }
        }
        if (reserve - scroll.reserve).abs().max_element() > 0.01 {
            scroll.reserve = reserve;
            let padding = reserve_padding(reserve);
            if node.padding != padding {
                node.padding = padding;
            }
        }
        // The handles: where the content is and how much of it shows.
        let Some((visible, max)) = measure.measure(e, scroll.reserve) else { continue };
        for axis in 0..2 {
            let name = if axis == 1 { &view.vertical_scrollbar } else { &view.horizontal_scrollbar };
            let Some(bar_e) = find_bar(e, name, &children, &names, &named_bars) else { continue };
            let (value, size) = scroll.normalized(axis, max, visible);
            if let Ok((mut bar, _)) = bars.get_mut(bar_e)
                && ((bar.value - value).abs() > 1e-4 || (bar.size - size).abs() > 1e-4)
            {
                bar.value = value;
                bar.size = size;
            }
        }
    }
}

/// The content follows the scroll offset (on a change of it).
pub(crate) fn apply_scroll_offsets(
    views: Query<(&UiScrollState, &Children), Changed<UiScrollState>>,
    bars: Query<(), With<UiScrollbar>>,
    mut nodes: Query<&mut Node, With<RectTransform>>,
) {
    for (scroll, children) in &views {
        let (left, top) = offset_insets(scroll.offset);
        for c in children {
            if bars.contains(*c) {
                continue;
            }
            if let Ok(mut n) = nodes.get_mut(*c)
                && (n.left != left || n.top != top)
            {
                n.left = left;
                n.top = top;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(movement_type: UiMovementType) -> UiScrollView {
        UiScrollView { movement_type, ..default() }
    }

    #[test]
    fn elastic_drags_stretch_past_the_ends_and_clamped_ones_stop() {
        let (max, visible) = (500.0, 400.0);
        assert_eq!(UiMovementType::Clamped.dragged(-80.0, max, visible), 0.0);
        assert_eq!(UiMovementType::Unrestricted.dragged(-80.0, max, visible), -80.0);
        let e = UiMovementType::Elastic.dragged(-80.0, max, visible);
        assert!(e < 0.0 && e > -80.0, "a rubber band shows less than the drag: {e}");
        assert_eq!(UiMovementType::Elastic.dragged(250.0, max, visible), 250.0, "in range as dragged");
        let past = UiMovementType::Elastic.dragged(max + 4000.0, max, visible);
        assert!(past > max && past < max + visible, "never more than a view past: {past}");
        assert_eq!(rubber(0.0, visible), 0.0);
    }

    #[test]
    fn elastic_content_springs_back_and_settles() {
        let v = view(UiMovementType::Elastic);
        let max = Vec2::new(0.0, 500.0);
        let mut s = UiScrollState::default();
        s.begin_drag(&v, max);
        s.drag_to(Vec2::new(0.0, 100.0), &v, max, Vec2::new(300.0, 400.0));
        assert!(s.offset.y < 0.0, "dragged down past the top: {:?}", s.offset);
        s.end_drag(&v);
        for _ in 0..240 {
            s.tick(1.0 / 60.0, &v, max);
        }
        assert_eq!(s.motion, ScrollMotion::Resting);
        assert_eq!(s.offset.y, 0.0, "back at the top");
    }

    #[test]
    fn inertia_coasts_and_slows_to_a_stop() {
        let v = view(UiMovementType::Clamped);
        let max = Vec2::new(0.0, 5000.0);
        let mut s = UiScrollState { offset: Vec2::new(0.0, 1000.0), velocity: Vec2::new(0.0, 800.0), motion: ScrollMotion::Moving, ..default() };
        s.tick(0.1, &v, max);
        assert!(s.offset.y > 1000.0 && s.velocity.y < 800.0, "{s:?}");
        for _ in 0..600 {
            s.tick(1.0 / 60.0, &v, max);
        }
        assert_eq!(s.motion, ScrollMotion::Resting);
        assert_eq!(s.velocity, Vec2::ZERO);
        // Without inertia a let-go drag stops where it is.
        let still = UiScrollView { inertia: false, ..v.clone() };
        let mut s = UiScrollState::default();
        s.begin_drag(&still, max);
        s.drag_to(Vec2::new(0.0, -50.0), &still, max, Vec2::splat(400.0));
        s.tick(1.0 / 60.0, &still, max);
        s.end_drag(&still);
        s.tick(1.0 / 60.0, &still, max);
        assert_eq!((s.offset.y, s.motion), (50.0, ScrollMotion::Resting));
    }

    #[test]
    fn scrollbar_values_map_to_offsets_both_ways() {
        let max = Vec2::new(200.0, 600.0);
        let visible = Vec2::new(400.0, 300.0);
        let mut s = UiScrollState::default();
        // At the top: a vertical bar is at 1 (Unity's), its handle a third long.
        let (value, size) = s.normalized(1, max, visible);
        assert_eq!(value, 1.0);
        assert!((size - 300.0 / 900.0).abs() < 1e-5);
        s.set_normalized(1, 0.25, max);
        assert_eq!(s.offset.y, 450.0);
        assert!((s.normalized(1, max, visible).0 - 0.25).abs() < 1e-5);
        s.set_normalized(0, 0.5, max);
        assert_eq!(s.offset.x, 100.0);
        // Overshooting shrinks the handle.
        let over = UiScrollState { offset: Vec2::new(0.0, -100.0), ..default() };
        let (value, size) = over.normalized(1, max, visible);
        assert_eq!(value, 1.0);
        assert!((size - 200.0 / 900.0).abs() < 1e-5);
    }

    #[test]
    fn the_wheel_scrolls_the_one_axis_and_clamps_when_asked() {
        let v = view(UiMovementType::Clamped);
        let max = Vec2::new(0.0, 300.0);
        let mut s = UiScrollState::default();
        s.wheel(Vec2::new(0.0, -100.0), &v, max);
        assert_eq!(s.offset.y, 100.0, "wheel down scrolls down");
        s.wheel(Vec2::new(-500.0, 0.0), &v, max);
        assert_eq!(s.offset.y, 300.0, "a sideways wheel scrolls a vertical view, clamped");
        let smooth = UiScrollView { scroll_sensitivity: 0.5, ..v };
        s.wheel(Vec2::new(0.0, 100.0), &smooth, max);
        assert_eq!(s.offset.y, 250.0);
    }

    #[test]
    fn smooth_damp_reaches_without_passing() {
        let mut v = 0.0;
        let mut x = -100.0;
        for _ in 0..120 {
            let next = smooth_damp(x, 0.0, &mut v, 0.1, 1.0 / 60.0);
            assert!(next <= 0.0 && next >= x);
            x = next;
        }
        assert!(x.abs() < 0.5, "{x}");
    }
}
