//! Controls: [`UiButton`] and [`UiToggle`] on Bevy's headless widgets
//! (`bevy_ui_widgets`), which turn pointer and keyboard input into explicit
//! events (`Activate`, `ValueChange`); [`UiSlider`] follows the pointer
//! itself (see [`SliderPointer`]). While the game plays these become
//! [`UiEvent`]s; while editing, controls don't react.

use bevy::ecs::system::SystemParam;
use bevy::picking::hover::Hovered;
use bevy::picking::pointer::{Location, PointerButton};
use bevy::prelude::*;
use bevy::ui::{Checked, ComputedUiRenderTargetInfo, ComputedUiTargetCamera, InteractionDisabled, UiGlobalTransform};
use bevy::ui_widgets::{Activate, Button as ButtonWidget, Checkbox, ValueChange};
use editor_runtime::SimulationState;
use editor_runtime::game_code::GameWindowOrigin;

use crate::events::UiAction;
use crate::rect::RectTransform;

/// A button (Unity's Button with a colour tint). With a [`crate::UiImage`]
/// on the same object the image is tinted by the button's state; a click
/// while playing sends a [`UiEvent::Clicked`] (scripts on the object get
/// `on_click()`).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiButton {
    /// Off = greyed out and not clickable.
    pub interactable: bool,
    pub normal_color: Color,
    /// Under the pointer.
    pub highlighted_color: Color,
    pub pressed_color: Color,
    pub disabled_color: Color,
    /// What a click does, in order (Unity's On Click ()): call a script
    /// function, show / hide an object, load a scene.
    pub on_click: Vec<UiAction>,
}

impl Default for UiButton {
    fn default() -> Self {
        Self {
            interactable: true,
            normal_color: Color::WHITE,
            highlighted_color: Color::srgb(0.96, 0.96, 0.96),
            pressed_color: Color::srgb(0.78, 0.78, 0.78),
            disabled_color: Color::srgba(0.78, 0.78, 0.78, 0.5),
            on_click: Vec::new(),
        }
    }
}

/// An on / off switch (Unity's Toggle). A click while playing flips
/// `is_on` and sends [`UiEvent::Toggled`].
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiToggle {
    pub is_on: bool,
    pub interactable: bool,
    /// `Name` of the object under the toggle shown while it is on (the
    /// checkmark; Unity's "Graphic").
    #[reflect(@editor_runtime::AssetField::Object)]
    pub checkmark: String,
    /// What a change does, in order (Unity's On Value Changed); a called
    /// function gets is_on.
    pub on_value_changed: Vec<UiAction>,
}

impl Default for UiToggle {
    fn default() -> Self {
        Self { is_on: true, interactable: true, checkmark: "Checkmark".into(), on_value_changed: Vec::new() }
    }
}

/// A value picked by dragging a handle along a bar (Unity's Slider,
/// left to right). Pressing or dragging on it while playing sets `value` to
/// the point under the pointer and sends [`UiEvent::ValueChanged`].
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiSlider {
    pub min: f32,
    pub max: f32,
    pub value: f32,
    /// Only whole numbers.
    pub whole_numbers: bool,
    pub interactable: bool,
    /// `Name` of the object under the slider that fills up to the value
    /// (its right anchor follows the value).
    #[reflect(@editor_runtime::AssetField::Object)]
    pub fill: String,
    /// `Name` of the object under the slider that is dragged (its anchors
    /// follow the value).
    #[reflect(@editor_runtime::AssetField::Object)]
    pub handle: String,
    /// What a change does, in order (Unity's On Value Changed); a called
    /// function gets the value.
    pub on_value_changed: Vec<UiAction>,
}

impl Default for UiSlider {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: 1.0,
            value: 0.5,
            whole_numbers: false,
            interactable: true,
            fill: "Fill".into(),
            handle: "Handle".into(),
            on_value_changed: Vec::new(),
        }
    }
}

impl UiSlider {
    /// Where the value is along the bar, 0..1.
    pub fn fraction(&self) -> f32 {
        let span = self.max - self.min;
        if span.abs() < f32::EPSILON { 0.0 } else { ((self.value - self.min) / span).clamp(0.0, 1.0) }
    }

    /// `v` inside the range (and whole, when asked).
    pub fn snap(&self, v: f32) -> f32 {
        let (lo, hi) = if self.min <= self.max { (self.min, self.max) } else { (self.max, self.min) };
        let v = v.clamp(lo, hi);
        if self.whole_numbers { v.round() } else { v }
    }
}

/// What a control did while the game was playing (the scripting bridge
/// turns these into `on_click` / `on_value_changed` calls).
#[derive(Message, Clone, Debug, PartialEq)]
pub enum UiEvent {
    Clicked { entity: Entity },
    Toggled { entity: Entity, is_on: bool },
    ValueChanged { entity: Entity, value: f32 },
    /// An input field's text changed by typing.
    TextChanged { entity: Entity, text: String },
    /// An input field lost the focus.
    EndEdit { entity: Entity, text: String },
    /// A dropdown's option was picked (a different one than before).
    OptionChosen { entity: Entity, index: usize },
}

pub(crate) fn build(app: &mut App) {
    app.add_message::<UiEvent>()
        .add_observer(|add: On<Add, UiButton>, mut c: Commands| {
            c.entity(add.entity).insert((ButtonWidget, Hovered::default()));
        })
        .add_observer(|add: On<Add, UiToggle>, mut c: Commands| {
            c.entity(add.entity).insert((Checkbox, Hovered::default()));
        })
        .add_observer(|add: On<Add, UiSlider>, mut c: Commands| {
            c.entity(add.entity).insert(Hovered::default());
        })
        .add_observer(|r: On<Remove, UiButton>, mut c: Commands| {
            if let Ok(mut ec) = c.get_entity(r.entity) {
                ec.try_remove::<(ButtonWidget, InteractionDisabled)>();
            }
        })
        .add_observer(|r: On<Remove, UiToggle>, mut c: Commands| {
            if let Ok(mut ec) = c.get_entity(r.entity) {
                ec.try_remove::<(Checkbox, Checked, InteractionDisabled)>();
            }
        })
        .add_observer(|r: On<Remove, UiSlider>, mut c: Commands| {
            if let Ok(mut ec) = c.get_entity(r.entity) {
                ec.try_remove::<InteractionDisabled>();
            }
        })
        .add_observer(on_activate)
        .add_observer(on_toggle_change)
        .add_observer(|mut ev: On<Pointer<Press>>, mut slider: SliderPointer| {
            if ev.event.button == PointerButton::Primary && slider.follow(ev.entity, &ev.pointer_location) {
                ev.propagate(false);
            }
        })
        .add_observer(|mut ev: On<Pointer<Drag>>, mut slider: SliderPointer| {
            if ev.event.button == PointerButton::Primary && slider.follow(ev.entity, &ev.pointer_location) {
                ev.propagate(false);
            }
        });
}

fn playing(state: &State<SimulationState>) -> bool {
    *state.get() != SimulationState::Editing
}

fn on_activate(
    activate: On<Activate>,
    buttons: Query<&UiButton>,
    state: Res<State<SimulationState>>,
    mut events: MessageWriter<UiEvent>,
) {
    if buttons.contains(activate.entity) && playing(&state) {
        events.write(UiEvent::Clicked { entity: activate.entity });
    }
}

fn on_toggle_change(
    change: On<ValueChange<bool>>,
    mut toggles: Query<&mut UiToggle>,
    state: Res<State<SimulationState>>,
    mut events: MessageWriter<UiEvent>,
) {
    if let Ok(mut toggle) = toggles.get_mut(change.source)
        && playing(&state)
        && toggle.interactable
    {
        toggle.is_on = change.value;
        events.write(UiEvent::Toggled { entity: change.source, is_on: change.value });
    }
}

/// A slider takes the value under the pointer when it is pressed or dragged
/// on it (Unity's slider follows the pointer's position). Pointer positions
/// are in the game's window (in the editor too, `editor::pointer_capture`),
/// the UI is laid out at its target's scale (with `UiScale`) relative to the
/// camera's viewport, whose corner [`GameWindowOrigin`] puts into the game's
/// window; a built game gets the same answer.
#[derive(SystemParam)]
pub(crate) struct SliderPointer<'w, 's> {
    sliders: Query<
        'w,
        's,
        (
            &'static mut UiSlider,
            &'static ComputedNode,
            &'static UiGlobalTransform,
            &'static ComputedUiTargetCamera,
            Option<&'static ComputedUiRenderTargetInfo>,
        ),
    >,
    ui_scale: Res<'w, UiScale>,
    origin: Option<Res<'w, GameWindowOrigin>>,
    nodes: Query<'w, 's, &'static ComputedNode>,
    cameras: Query<'w, 's, &'static Camera>,
    children: Query<'w, 's, &'static Children>,
    names: Query<'w, 's, &'static Name>,
    state: Res<'w, State<SimulationState>>,
    events: MessageWriter<'w, UiEvent>,
}

impl SliderPointer<'_, '_> {
    /// `entity` got a press or drag at `location`: true when it is a slider
    /// (the event stops there).
    fn follow(&mut self, entity: Entity, location: &Location) -> bool {
        let Ok((slider, node, transform, target, render)) = self.sliders.get(entity) else { return false };
        if !playing(&self.state) || !slider.interactable {
            return true;
        }
        let Some(camera) = target.get().and_then(|c| self.cameras.get(c).ok()) else { return true };
        let pos = ui_target_point(location, camera, render, self.ui_scale.0, self.origin.as_deref());
        let Some(local) = transform.try_inverse().map(|t| t.transform_point2(pos)) else { return true };
        // The handle's centre travels between half a handle in from each end.
        let thumb = named_descendant(entity, &slider.handle, &self.children, &self.names)
            .and_then(|h| self.nodes.get(h).ok())
            .map_or(0.0, |n| n.size().x);
        let width = node.size().x;
        let t = ((local.x + width / 2.0 - thumb / 2.0) / (width - thumb).max(1.0)).clamp(0.0, 1.0);
        let value = slider.snap(slider.min + t * (slider.max - slider.min));
        if slider.value != value {
            if let Ok((mut slider, ..)) = self.sliders.get_mut(entity) {
                slider.value = value;
            }
            self.events.write(UiEvent::ValueChanged { entity, value });
        }
        true
    }
}

/// Where a pointer is in the physical pixels of the UI's render target, to
/// compare with nodes' [`UiGlobalTransform`]s. A pointer on a window is in
/// the game's window pixels (in the editor too: `editor::pointer_capture`
/// maps it into the Game view's game window); the UI is laid out at its
/// target's scale (with `UiScale`) relative to the camera's viewport, whose
/// corner [`GameWindowOrigin`] puts into the game's window. A pointer on an
/// image (a world-space canvas's texture) is in that image's pixels.
pub(crate) fn ui_target_point(
    location: &Location,
    camera: &Camera,
    render: Option<&ComputedUiRenderTargetInfo>,
    ui_scale: f32,
    origin: Option<&GameWindowOrigin>,
) -> Vec2 {
    // The UI's physical pixels per pixel of the pointer's target.
    let scale = match render {
        Some(r) => r.scale_factor() / ui_scale,
        None => camera.target_scaling_factor().unwrap_or(1.0),
    };
    let mut pos = location.position * scale;
    if let Some(viewport) = camera.physical_viewport_rect() {
        let window_origin = match location.target {
            bevy::camera::NormalizedRenderTarget::Window(_) => origin.map_or(Vec2::ZERO, |o| o.0),
            _ => Vec2::ZERO,
        };
        pos -= viewport.min.as_vec2() - window_origin;
    }
    pos
}

/// The descendant of `root` called `name` (breadth first).
pub(crate) fn named_descendant(root: Entity, name: &str, children: &Query<&Children>, names: &Query<&Name>) -> Option<Entity> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut queue: std::collections::VecDeque<Entity> = children.get(root).into_iter().flatten().copied().collect();
    while let Some(e) = queue.pop_front() {
        if names.get(e).is_ok_and(|n| n.as_str() == name) {
            return Some(e);
        }
        queue.extend(children.get(e).into_iter().flatten().copied());
    }
    None
}

/// Bring the widgets in line with the controls' fields.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_controls(
    mut commands: Commands,
    buttons: Query<(Entity, &UiButton), Changed<UiButton>>,
    toggles: Query<(Entity, &UiToggle), Changed<UiToggle>>,
    sliders: Query<(Entity, &UiSlider), Changed<UiSlider>>,
    children: Query<&Children>,
    names: Query<&Name>,
    mut visibility: Query<&mut Visibility>,
    mut rects: Query<&mut RectTransform>,
) {
    let interactable = |commands: &mut Commands, e: Entity, on: bool| {
        if on {
            commands.entity(e).remove::<InteractionDisabled>();
        } else {
            commands.entity(e).insert(InteractionDisabled);
        }
    };
    for (e, button) in &buttons {
        interactable(&mut commands, e, button.interactable);
    }
    for (e, toggle) in &toggles {
        interactable(&mut commands, e, toggle.interactable);
        if toggle.is_on {
            commands.entity(e).insert(Checked);
        } else {
            commands.entity(e).remove::<Checked>();
        }
        if let Some(mark) = named_descendant(e, &toggle.checkmark, &children, &names)
            && let Ok(mut v) = visibility.get_mut(mark)
        {
            v.set_if_neq(if toggle.is_on { Visibility::Inherited } else { Visibility::Hidden });
        }
    }
    for (e, slider) in &sliders {
        interactable(&mut commands, e, slider.interactable);
        let t = slider.fraction();
        if let Some(fill) = named_descendant(e, &slider.fill, &children, &names)
            && let Ok(mut r) = rects.get_mut(fill)
            && r.anchor_max.x != t
        {
            r.anchor_max.x = t;
        }
        if let Some(handle) = named_descendant(e, &slider.handle, &children, &names)
            && let Ok(mut r) = rects.get_mut(handle)
            && (r.anchor_min.x != t || r.anchor_max.x != t)
        {
            r.anchor_min.x = t;
            r.anchor_max.x = t;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_fraction_and_snap() {
        let s = UiSlider { min: 0.0, max: 10.0, value: 2.5, whole_numbers: true, ..default() };
        assert_eq!(s.fraction(), 0.25);
        assert_eq!(s.snap(3.6), 4.0);
        assert_eq!(s.snap(12.0), 10.0);
        let flat = UiSlider { min: 1.0, max: 1.0, ..default() };
        assert_eq!(flat.fraction(), 0.0);
    }
}
