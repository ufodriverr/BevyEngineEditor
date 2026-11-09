//! [`UiScrollbar`]: Unity's Scrollbar. A handle (a child named by
//! `handle`, inside a sliding area) whose length is `size` and whose place is
//! `value`. While playing: dragging the handle moves it, a press on the
//! track pages it one handle length toward the pointer, keys / a gamepad
//! step it along its axis. A [`crate::UiScrollView`] that names it keeps it
//! in step with its content both ways (see `scroll.rs`).

use bevy::ecs::system::SystemParam;
use bevy::picking::pointer::{Location, PointerButton};
use bevy::prelude::*;
use bevy::ui::{ComputedUiRenderTargetInfo, ComputedUiTargetCamera, IgnoreScroll, UiGlobalTransform};
use editor_runtime::game_code::GameWindowOrigin;
use editor_runtime::SimulationState;

use crate::controls::{UiEvent, named_descendant, ui_target_point};
use crate::events::UiAction;
use crate::rect::RectTransform;

/// Which way a scrollbar's value grows (Unity's Scrollbar ▸ Direction).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum UiScrollbarDirection {
    #[default]
    LeftToRight,
    RightToLeft,
    BottomToTop,
    TopToBottom,
}

impl UiScrollbarDirection {
    /// 0 = x, 1 = y.
    pub fn axis(self) -> usize {
        match self {
            UiScrollbarDirection::LeftToRight | UiScrollbarDirection::RightToLeft => 0,
            UiScrollbarDirection::BottomToTop | UiScrollbarDirection::TopToBottom => 1,
        }
    }

    /// The value grows toward the left or the top (the axis's other way in
    /// Unity's y-up space).
    pub fn reversed(self) -> bool {
        matches!(self, UiScrollbarDirection::RightToLeft | UiScrollbarDirection::TopToBottom)
    }
}

/// A bar with a handle that shows and sets how far something is scrolled
/// (Unity's Scrollbar). `size` is the handle's length as a share of the bar;
/// `value` (0..1) is where it is. A user's change while playing sends
/// [`UiEvent::ValueChanged`] (scripts get `on_value_changed(value)`) and runs
/// `on_value_changed`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiScrollbar {
    pub direction: UiScrollbarDirection,
    /// Where the handle is, 0..1.
    pub value: f32,
    /// The handle's length as a share of the bar, 0..1 (a scroll view sets
    /// it to the part of its content that shows).
    pub size: f32,
    /// 0: any value; 2 or more: only that many evenly spaced values (Unity's
    /// Number Of Steps).
    pub number_of_steps: u32,
    pub interactable: bool,
    /// `Name` of the object under the scrollbar that is dragged (its anchors
    /// along the bar follow value and size; Unity's Handle Rect). Its parent
    /// is the area it slides in.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub handle: String,
    /// What a change does, in order (Unity's On Value Changed); a called
    /// function gets the value.
    pub on_value_changed: Vec<UiAction>,
}

impl Default for UiScrollbar {
    fn default() -> Self {
        Self {
            direction: UiScrollbarDirection::LeftToRight,
            value: 0.0,
            size: 0.2,
            number_of_steps: 0,
            interactable: true,
            handle: "Handle".into(),
            on_value_changed: Vec::new(),
        }
    }
}

impl UiScrollbar {
    /// `v` inside 0..1, on a step when the bar has steps.
    pub fn stepped(&self, v: f32) -> f32 {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        if self.number_of_steps > 1 {
            let n = (self.number_of_steps - 1) as f32;
            (v * n).round() / n
        } else {
            v
        }
    }

    fn handle_size(&self) -> f32 {
        if self.size.is_finite() { self.size.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// Where the handle's start is, as a share of the sliding area measured
    /// from the value's 0 end (left for LeftToRight, the bottom for
    /// BottomToTop).
    fn start(&self) -> f32 {
        self.stepped(self.value) * (1.0 - self.handle_size())
    }

    /// The handle's anchors along the bar's axis (min, max; shares of the
    /// sliding area in Unity's x-right, y-up space).
    pub fn handle_span(&self) -> (f32, f32) {
        let (start, size) = (self.start(), self.handle_size());
        if self.direction.reversed() { (1.0 - start - size, 1.0 - start) } else { (start, start + size) }
    }

    /// A share of the sliding area (x right, y up) measured from the value's
    /// 0 end instead.
    pub fn along(&self, share: f32) -> f32 {
        if self.direction.reversed() { 1.0 - share } else { share }
    }

    /// The value that puts the handle's centre at `along` (a share from the
    /// value's 0 end), less the grab `offset` (where on the handle it was
    /// taken, from its centre). `None` when the handle fills the bar.
    pub fn value_for_center(&self, along: f32, offset: f32) -> Option<f32> {
        let travel = 1.0 - self.handle_size();
        (travel > 1e-6).then(|| self.stepped((along - offset - self.handle_size() / 2.0) / travel))
    }

    /// A press on the track at `along` (outside the handle): one handle
    /// length toward it (Unity's page step).
    pub fn paged(&self, along: f32) -> f32 {
        let center = self.start() + self.handle_size() / 2.0;
        let page = if along < center { -self.handle_size() } else { self.handle_size() };
        self.stepped(self.value + page)
    }

    /// One key / gamepad step (Unity's: a step when the bar has steps, else
    /// a tenth).
    pub fn step_size(&self) -> f32 {
        if self.number_of_steps > 1 { 1.0 / (self.number_of_steps - 1) as f32 } else { 0.1 }
    }
}

/// Runtime: a drag on the handle in progress; `offset` is where on the
/// handle it was taken (a share of the sliding area from the handle's
/// centre, along the value). Added at the drag's start, removed at its end.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScrollbarGrab {
    offset: f32,
}

pub(crate) fn build(app: &mut App) {
    app.add_observer(|add: On<Add, UiScrollbar>, mut c: Commands| {
        // Inside a scroll view it stays put while the content scrolls.
        c.entity(add.entity).insert(IgnoreScroll(BVec2::TRUE));
    })
    .add_observer(|r: On<Remove, UiScrollbar>, mut c: Commands| {
        if let Ok(mut ec) = c.get_entity(r.entity) {
            ec.try_remove::<(IgnoreScroll, ScrollbarGrab, bevy::ui::InteractionDisabled)>();
        }
    })
    .add_observer(|mut ev: On<Pointer<Press>>, mut bars: BarPointer| {
        if ev.event.button == PointerButton::Primary && bars.press(ev.entity, &ev.pointer_location) {
            ev.propagate(false);
        }
    })
    .add_observer(|mut ev: On<Pointer<DragStart>>, mut bars: BarPointer| {
        if ev.event.button == PointerButton::Primary && bars.drag_start(ev.entity, &ev.pointer_location) {
            ev.propagate(false);
        }
    })
    .add_observer(|mut ev: On<Pointer<Drag>>, mut bars: BarPointer| {
        if ev.event.button == PointerButton::Primary && bars.drag(ev.entity, &ev.pointer_location) {
            ev.propagate(false);
        }
    })
    .add_observer(|mut ev: On<Pointer<DragEnd>>, bars: Query<(), With<UiScrollbar>>, mut c: Commands| {
        if bars.contains(ev.entity) {
            ev.propagate(false);
            c.entity(ev.entity).try_remove::<ScrollbarGrab>();
        }
    });
}

/// Where a pointer is in the physical pixels of the bar's render target
/// (the sliders' mapping, [`ui_target_point`]).
fn target_point(
    location: &Location,
    target: &ComputedUiTargetCamera,
    render: Option<&ComputedUiRenderTargetInfo>,
    cameras: &Query<&Camera>,
    ui_scale: f32,
    origin: Option<&GameWindowOrigin>,
) -> Option<Vec2> {
    let camera = target.get().and_then(|c| cameras.get(c).ok())?;
    Some(ui_target_point(location, camera, render, ui_scale, origin))
}

/// A point in a node's rectangle as shares of it: x right, y up, 0..1
/// inside (Unity's normalized rect position).
fn share_in(node: &ComputedNode, transform: &UiGlobalTransform, point: Vec2) -> Option<Vec2> {
    let n = node.normalize_point(*transform, point)?;
    Some(Vec2::new(n.x + 0.5, 0.5 - n.y))
}

/// The pointer on scrollbars while playing.
#[derive(SystemParam)]
pub(crate) struct BarPointer<'w, 's> {
    bars: Query<'w, 's, (&'static mut UiScrollbar, &'static ComputedUiTargetCamera, Option<&'static ScrollbarGrab>)>,
    nodes: Query<'w, 's, (&'static ComputedNode, &'static UiGlobalTransform)>,
    cameras: Query<'w, 's, &'static Camera>,
    render_info: Query<'w, 's, &'static ComputedUiRenderTargetInfo>,
    ui_scale: Res<'w, UiScale>,
    origin: Option<Res<'w, GameWindowOrigin>>,
    children: Query<'w, 's, &'static Children>,
    parents: Query<'w, 's, &'static ChildOf>,
    names: Query<'w, 's, &'static Name>,
    state: Res<'w, State<SimulationState>>,
    events: MessageWriter<'w, UiEvent>,
    commands: Commands<'w, 's>,
}

/// Where the pointer is on a bar: along it (a share of the sliding area
/// from the value's 0 end) and whether it is over the handle.
struct BarHit {
    along: f32,
    on_handle: bool,
}

impl BarPointer<'_, '_> {
    fn hit(&self, entity: Entity, location: &Location) -> Option<BarHit> {
        let (bar, target, _) = self.bars.get(entity).ok()?;
        let render = self.render_info.get(entity).ok();
        let point = target_point(location, target, render, &self.cameras, self.ui_scale.0, self.origin.as_deref())?;
        let handle = named_descendant(entity, &bar.handle, &self.children, &self.names)?;
        // The handle slides in its parent (Unity's Sliding Area).
        let area = self.parents.get(handle).map_or(entity, |p| p.parent());
        let (area_node, area_t) = self.nodes.get(area).ok()?;
        let share = share_in(area_node, area_t, point)?;
        let on_handle = self.nodes.get(handle).ok().and_then(|(n, t)| share_in(n, t, point)).is_some_and(|s| {
            (0.0..=1.0).contains(&s.x) && (0.0..=1.0).contains(&s.y)
        });
        Some(BarHit { along: bar.along(share[bar.direction.axis()]), on_handle })
    }

    /// True when `entity` is a scrollbar (the event stops there).
    fn usable(&self, entity: Entity) -> Option<bool> {
        let (bar, ..) = self.bars.get(entity).ok()?;
        Some(*self.state.get() != SimulationState::Editing && bar.interactable)
    }

    fn set(&mut self, entity: Entity, value: f32) {
        let Ok((mut bar, ..)) = self.bars.get_mut(entity) else { return };
        if (bar.value - value).abs() > f32::EPSILON {
            bar.value = value;
            self.events.write(UiEvent::ValueChanged { entity, value });
        }
    }

    /// A press on the track pages toward the pointer; on the handle it
    /// waits for a drag.
    fn press(&mut self, entity: Entity, location: &Location) -> bool {
        match self.usable(entity) {
            None => false,
            Some(false) => true,
            Some(true) => {
                if let Some(hit) = self.hit(entity, location)
                    && !hit.on_handle
                    && let Ok((bar, ..)) = self.bars.get(entity)
                {
                    let value = bar.paged(hit.along);
                    self.set(entity, value);
                }
                true
            }
        }
    }

    /// A drag that starts on the handle keeps where it was taken; one that
    /// starts on the track centres the handle on the pointer (Unity's).
    fn drag_start(&mut self, entity: Entity, location: &Location) -> bool {
        match self.usable(entity) {
            None => false,
            Some(false) => true,
            Some(true) => {
                let Some(hit) = self.hit(entity, location) else { return true };
                let Ok((bar, ..)) = self.bars.get(entity) else { return true };
                let center = bar.start() + bar.handle_size() / 2.0;
                let offset = if hit.on_handle { hit.along - center } else { 0.0 };
                let value = bar.value_for_center(hit.along, offset);
                self.commands.entity(entity).try_insert(ScrollbarGrab { offset });
                if let Some(value) = value {
                    self.set(entity, value);
                }
                true
            }
        }
    }

    fn drag(&mut self, entity: Entity, location: &Location) -> bool {
        match self.usable(entity) {
            None => false,
            Some(false) => true,
            Some(true) => {
                let Some(hit) = self.hit(entity, location) else { return true };
                let Ok((bar, _, grab)) = self.bars.get(entity) else { return true };
                // (Taken at the centre when the drag started off the bar.)
                let offset = grab.map_or(0.0, |g| g.offset);
                if let Some(value) = bar.value_for_center(hit.along, offset) {
                    self.set(entity, value);
                }
                true
            }
        }
    }
}

/// The handles follow their bars' value and size, and `interactable` greys
/// a bar out (on a change of the bar).
pub(crate) fn sync_scrollbars(
    mut commands: Commands,
    bars: Query<(Entity, &UiScrollbar), Changed<UiScrollbar>>,
    children: Query<&Children>,
    names: Query<&Name>,
    mut rects: Query<&mut RectTransform>,
) {
    for (e, bar) in &bars {
        if bar.interactable {
            commands.entity(e).remove::<bevy::ui::InteractionDisabled>();
        } else {
            commands.entity(e).insert(bevy::ui::InteractionDisabled);
        }
        let axis = bar.direction.axis();
        let (min, max) = bar.handle_span();
        if let Some(handle) = named_descendant(e, &bar.handle, &children, &names)
            && let Ok(mut r) = rects.get_mut(handle)
            && (r.anchor_min[axis] != min || r.anchor_max[axis] != max)
        {
            r.anchor_min[axis] = min;
            r.anchor_max[axis] = max;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn the_handle_spans_its_size_at_its_value() {
        let bar = UiScrollbar { value: 0.5, size: 0.2, ..default() };
        let (min, max) = bar.handle_span();
        assert!(close(min, 0.4) && close(max, 0.6), "{min} {max}");
        // Value 1 puts it at the far end; reversed it starts from the other side.
        let end = UiScrollbar { value: 1.0, ..bar.clone() };
        let (min, max) = end.handle_span();
        assert!(close(min, 0.8) && close(max, 1.0), "{min} {max}");
        let reversed = UiScrollbar { direction: UiScrollbarDirection::TopToBottom, value: 1.0, ..bar.clone() };
        let (min, max) = reversed.handle_span();
        assert!(close(min, 0.0) && close(max, 0.2), "{min} {max}");
        assert_eq!(reversed.direction.axis(), 1);
        // A handle that fills the bar.
        let full = UiScrollbar { size: 1.0, value: 0.3, ..default() };
        assert_eq!(full.handle_span(), (0.0, 1.0));
    }

    #[test]
    fn pointer_shares_map_back_to_the_value() {
        let bar = UiScrollbar { value: 0.25, size: 0.2, ..default() };
        // The handle's centre for value 0.25: start 0.2, centre 0.3.
        let v = bar.value_for_center(0.3, 0.0).expect("travels");
        assert!(close(v, 0.25), "{v}");
        // Grabbed 0.05 right of the centre, dragged to 0.75: centre at 0.7.
        let v = bar.value_for_center(0.75, 0.05).expect("travels");
        assert!(close(v, 0.75), "{v}");
        // Off the end clamps; a full handle doesn't move.
        assert_eq!(bar.value_for_center(5.0, 0.0), Some(1.0));
        assert_eq!(UiScrollbar { size: 1.0, ..default() }.value_for_center(0.5, 0.0), None);
        // Reversed bars measure from the other end.
        let reversed = UiScrollbar { direction: UiScrollbarDirection::RightToLeft, ..bar.clone() };
        assert!(close(reversed.along(0.9), 0.1));
    }

    #[test]
    fn pages_and_steps_like_unity() {
        let bar = UiScrollbar { value: 0.5, size: 0.25, ..default() };
        // Handle centre 0.5: a press before it pages back, after it forward.
        assert!(close(bar.paged(0.1), 0.25));
        assert!(close(bar.paged(0.9), 0.75));
        let at_end = UiScrollbar { value: 0.9, ..bar.clone() };
        assert_eq!(at_end.paged(0.99), 1.0);
        let stepped = UiScrollbar { number_of_steps: 5, ..bar.clone() };
        assert_eq!(stepped.stepped(0.3), 0.25);
        assert_eq!(stepped.step_size(), 0.25);
        assert!(close(bar.step_size(), 0.1));
        assert_eq!(bar.stepped(f32::NAN), 0.0);
    }
}
