//! Keyboard / gamepad UI navigation (Unity's EventSystem with its UI input
//! actions). The project's input actions drive it:
//!
//! - **Navigate** (arrows, WASD, the left stick, the D-pad) moves the focus
//!   to the nearest control that way on screen (Bevy's automatic directional
//!   navigation); a focused slider takes left / right as a value step.
//! - **Submit** (the gamepad's South button) presses the focused control.
//!   Enter and Space already press a focused button, toggle or option through
//!   Bevy's widgets, so Submit doesn't list them (it would press twice).
//! - **Cancel** (Esc, the gamepad's East button) closes an open dropdown list
//!   or ends typing in an input field.
//!
//! The focused control gets an outline (Unity's Selected state) while focus
//! comes from keys or a gamepad (Bevy's `InputFocusVisible`). An opened
//! dropdown's chosen option takes the focus, and the dropdown gets it back
//! when the list closes (both from the list's own open / close events).

use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::input_focus::directional_navigation::DirectionalNavigationPlugin;
use bevy::input_focus::{FocusCause, FocusGained, FocusLost, FocusedInput, InputFocus, InputFocusVisible};
use bevy::math::CompassOctant;
use bevy::prelude::*;
use bevy::ui::auto_directional_navigation::{AutoDirectionalNavigation, AutoDirectionalNavigator};
use bevy::ui::{Outline, UiGlobalTransform};
use bevy::ui_widgets::{Activate, ValueChange};
use editor_runtime::SimulationState;
use editor_runtime::input_actions::InputActions;

use crate::controls::{UiButton, UiEvent, UiSlider, UiToggle};
use crate::dropdown::{UiDropdown, UiDropdownItem, UiDropdownOpen};
use crate::input::{UiInputField, UiInputParts, UiInputText};

/// The input actions UI navigation reads (Unity's UI action map).
pub const NAVIGATE: &str = "Navigate";
pub const SUBMIT: &str = "Submit";
pub const CANCEL: &str = "Cancel";

/// The outline of the focused control.
const FOCUS_COLOR: Color = Color::srgb(1.0, 0.8, 0.25);

pub(crate) fn build(app: &mut App) {
    if !app.is_plugin_added::<DirectionalNavigationPlugin>() {
        app.add_plugins(DirectionalNavigationPlugin);
    }
    app.init_resource::<InputFocus>()
        .init_resource::<InputFocusVisible>()
        .add_observer(|add: On<Add, UiButton>, mut c: Commands| navigable(&mut c, add.entity))
        .add_observer(|add: On<Add, UiToggle>, mut c: Commands| navigable(&mut c, add.entity))
        .add_observer(|add: On<Add, UiSlider>, mut c: Commands| navigable(&mut c, add.entity))
        .add_observer(|add: On<Add, UiDropdown>, mut c: Commands| navigable(&mut c, add.entity))
        .add_observer(|add: On<Add, UiInputField>, mut c: Commands| navigable(&mut c, add.entity))
        .add_observer(outline_on_focus)
        .add_observer(unoutline_on_blur)
        .add_observer(focus_open_list)
        .add_observer(focus_closed_dropdown)
        .add_observer(edit_on_enter)
        .add_systems(OnEnter(SimulationState::Editing), clear_focus);
}

fn navigable(commands: &mut Commands, e: Entity) {
    commands.entity(e).try_insert(AutoDirectionalNavigation::default());
}

/// Which way a Navigate value points: four ways, like Unity's.
fn octant(v: Vec2) -> Option<CompassOctant> {
    if v.length_squared() < 0.25 {
        return None;
    }
    Some(if v.x.abs() > v.y.abs() {
        if v.x > 0.0 { CompassOctant::East } else { CompassOctant::West }
    } else if v.y > 0.0 {
        CompassOctant::North
    } else {
        CompassOctant::South
    })
}

/// A slider's keyboard step (Unity's): 1 for whole numbers, else a tenth of the range.
fn slider_step(s: &UiSlider) -> f32 {
    let span = (s.max - s.min).abs();
    if s.whole_numbers { (span / 10.0).round().max(1.0) } else { span / 10.0 }
}

/// While playing: Navigate / Submit / Cancel on the focused control.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn navigate_ui(
    mut commands: Commands,
    actions: Res<InputActions>,
    state: Res<State<SimulationState>>,
    mut nav: AutoDirectionalNavigator,
    mut visible: ResMut<InputFocusVisible>,
    controls: Query<(Entity, &UiGlobalTransform, &InheritedVisibility), With<AutoDirectionalNavigation>>,
    toggles: Query<&UiToggle>,
    mut sliders: Query<&mut UiSlider>,
    dropdowns: Query<&UiDropdown>,
    items: Query<(Entity, &UiDropdownItem)>,
    inputs: Query<&UiInputParts>,
    editing: Query<&UiInputText>,
    mut events: MessageWriter<UiEvent>,
) {
    if *state.get() != SimulationState::Playing {
        return;
    }
    let step = if actions.just_pressed(NAVIGATE) { octant(actions.vector(NAVIGATE)) } else { None };
    let (submit, cancel) = (actions.just_pressed(SUBMIT), actions.just_pressed(CANCEL));
    if step.is_none() && !submit && !cancel {
        return;
    }
    if !visible.0 {
        visible.0 = true;
    }
    let focus = nav.input_focus();

    // Typing in an input field: the keys are the text's (arrows move the
    // caret); Cancel ends the edit and leaves the field selected.
    if let Some(text) = focus.and_then(|f| editing.get(f).ok()) {
        if cancel {
            focus_on(&mut nav, text.owner);
        }
        return;
    }

    // An open dropdown list: up / down through its options.
    if let Some(f) = focus
        && let Ok((_, item)) = items.get(f)
    {
        let (owner, index) = (item.owner, item.index);
        let option = |i: usize| items.iter().find(|(_, it)| it.owner == owner && it.index == i).map(|(e, _)| e);
        let next = match step {
            Some(CompassOctant::North) => index.checked_sub(1).and_then(option),
            Some(CompassOctant::South) => option(index + 1),
            _ => None,
        };
        if let Some(e) = next {
            focus_on(&mut nav, e);
        }
        if submit {
            commands.trigger(Activate { entity: f });
        } else if cancel
            && let Ok(dd) = dropdowns.get(owner)
            && let Some(current) = option(dd.value)
        {
            // Closing keeps the chosen option: picking it again changes nothing.
            commands.trigger(Activate { entity: current });
        }
        return;
    }

    let focused = focus.filter(|f| controls.contains(*f));
    if let Some(dir) = step {
        match focused {
            Some(f) if matches!(dir, CompassOctant::East | CompassOctant::West) && sliders.contains(f) => {
                let mut s = sliders.get_mut(f).expect("a slider");
                let sign = if dir == CompassOctant::East { 1.0 } else { -1.0 };
                let v = (s.value + sign * slider_step(&s)).clamp(s.min.min(s.max), s.max.max(s.min));
                if s.interactable && v != s.value {
                    s.value = v;
                    events.write(UiEvent::ValueChanged { entity: f, value: v });
                }
            }
            // Nothing that way: the focus stays.
            Some(_) => {
                let _ = nav.navigate(dir);
            }
            // Nothing focused yet: the top-left visible control (Unity's first selected).
            None => {
                let first = controls
                    .iter()
                    .filter(|(_, _, v)| v.get())
                    .min_by(|a, b| {
                        let (pa, pb) = (a.1.translation, b.1.translation);
                        pa.y.total_cmp(&pb.y).then(pa.x.total_cmp(&pb.x))
                    })
                    .map(|(e, ..)| e);
                if let Some(e) = first {
                    focus_on(&mut nav, e);
                }
            }
        }
    }

    if submit && let Some(f) = focused {
        if let Ok(t) = toggles.get(f) {
            commands.trigger(ValueChange { source: f, value: !t.is_on, is_final: true });
        } else if let Ok(parts) = inputs.get(f) {
            // Start typing in it.
            focus_on(&mut nav, parts.field);
        } else if !sliders.contains(f) {
            // A button, or a dropdown (its list takes the focus: focus_open_list).
            commands.trigger(Activate { entity: f });
        }
    }
}

fn focus_on(nav: &mut AutoDirectionalNavigator, e: Entity) {
    nav.manual_directional_navigation.focus.set(e, FocusCause::Navigated);
}

/// Enter on a selected input field starts typing in it (Space is text).
fn edit_on_enter(mut key: On<FocusedInput<KeyboardInput>>, inputs: Query<&UiInputParts>, mut focus: ResMut<InputFocus>) {
    let Ok(parts) = inputs.get(key.focused_entity) else { return };
    if key.input.state == ButtonState::Pressed
        && !key.input.repeat
        && matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter)
    {
        focus.set(parts.field, FocusCause::Navigated);
        key.propagate(false);
    }
}

/// A list opened while its dropdown had the keyboard / gamepad focus: the
/// chosen option takes it (Unity's).
fn focus_open_list(
    add: On<Add, UiDropdownOpen>,
    mut focus: ResMut<InputFocus>,
    visible: Res<InputFocusVisible>,
    dropdowns: Query<&UiDropdown>,
    items: Query<(Entity, &UiDropdownItem)>,
) {
    let owner = add.entity;
    if !visible.0 || focus.get() != Some(owner) {
        return;
    }
    let Ok(dd) = dropdowns.get(owner) else { return };
    if let Some((e, _)) = items.iter().find(|(_, i)| i.owner == owner && i.index == dd.value) {
        focus.set(e, FocusCause::Navigated);
    }
}

/// A list closed while one of its options had the focus: back to the dropdown.
fn focus_closed_dropdown(remove: On<Remove, UiDropdownOpen>, mut focus: ResMut<InputFocus>, items: Query<&UiDropdownItem>) {
    if let Some(f) = focus.get()
        && items.get(f).is_ok_and(|i| i.owner == remove.entity)
    {
        focus.set(remove.entity, FocusCause::Navigated);
    }
}

type Focusable = Or<(With<AutoDirectionalNavigation>, With<UiDropdownItem>)>;

/// The focused control gets an outline while focus came from keys or a
/// gamepad; a mouse click doesn't show it. (Focus events bubble up to the
/// parents: an open list's option would outline its dropdown too.)
fn outline_on_focus(gained: On<FocusGained>, visible: Res<InputFocusVisible>, focusable: Query<(), Focusable>, mut commands: Commands) {
    if visible.0 && gained.entity == gained.original_event_target() && focusable.contains(gained.entity) {
        commands.entity(gained.entity).try_insert(Outline { width: Val::Px(3.0), offset: Val::Px(2.0), color: FOCUS_COLOR });
    }
}

fn unoutline_on_blur(lost: On<FocusLost>, focusable: Query<(), Focusable>, mut commands: Commands) {
    if lost.entity == lost.original_event_target() && focusable.contains(lost.entity) {
        commands.entity(lost.entity).try_remove::<Outline>();
    }
}

/// Stop: no control keeps the focus or its outline.
fn clear_focus(
    mut focus: ResMut<InputFocus>,
    mut visible: ResMut<InputFocusVisible>,
    outlined: Query<Entity, (With<Outline>, Focusable)>,
    mut commands: Commands,
) {
    focus.clear();
    if visible.0 {
        visible.0 = false;
    }
    for e in &outlined {
        commands.entity(e).try_remove::<Outline>();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_like_unity() {
        assert_eq!(octant(Vec2::new(1.0, 0.2)), Some(CompassOctant::East));
        assert_eq!(octant(Vec2::new(0.0, -1.0)), Some(CompassOctant::South));
        assert_eq!(octant(Vec2::new(0.2, 0.2)), None, "a light touch is no step");
        let s = UiSlider { min: 0.0, max: 100.0, whole_numbers: true, ..default() };
        assert_eq!(slider_step(&s), 10.0);
        let s = UiSlider { min: 0.0, max: 5.0, whole_numbers: true, ..default() };
        assert_eq!(slider_step(&s), 1.0);
        let s = UiSlider { min: 0.0, max: 1.0, ..default() };
        assert!((slider_step(&s) - 0.1).abs() < 1e-6);
    }
}
