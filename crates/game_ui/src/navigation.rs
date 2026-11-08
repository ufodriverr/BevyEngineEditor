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
//!
//! Like Unity's: holding a direction repeats the step (after
//! [`REPEAT_DELAY`], then every [`REPEAT_RATE`], in real time so a paused
//! game's menu still moves); a control that isn't interactable is skipped
//! (it is a target only while [`navigable`]); [`UiNavigation`] on a control
//! sets its mode (Automatic, Horizontal, Vertical, None, Explicit with named
//! neighbours).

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
use editor_runtime::AssetField;
use crate::dropdown::{UiDropdown, UiDropdownItem, UiDropdownOpen};
use crate::input::{UiInputField, UiInputParts, UiInputText};

/// The input actions UI navigation reads (Unity's UI action map).
pub const NAVIGATE: &str = "Navigate";
pub const SUBMIT: &str = "Submit";
pub const CANCEL: &str = "Cancel";

/// The outline of the focused control.
const FOCUS_COLOR: Color = Color::srgb(1.0, 0.8, 0.25);

/// A held direction repeats its step after this long (seconds, Unity's
/// move repeat delay) ...
pub const REPEAT_DELAY: f64 = 0.5;
/// ... and then this often (Unity's move repeat rate).
pub const REPEAT_RATE: f64 = 0.1;

/// How keys and a gamepad move the focus from a control (Unity's
/// Selectable ▸ Navigation). A control without it is Automatic.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub struct UiNavigation {
    pub mode: UiNavigationMode,
    /// Explicit: the control Up moves to (its name; empty: none).
    #[reflect(@AssetField::Object)]
    pub select_on_up: String,
    /// Explicit: the control Down moves to.
    #[reflect(@AssetField::Object)]
    pub select_on_down: String,
    /// Explicit: the control Left moves to.
    #[reflect(@AssetField::Object)]
    pub select_on_left: String,
    /// Explicit: the control Right moves to.
    #[reflect(@AssetField::Object)]
    pub select_on_right: String,
}

impl UiNavigation {
    /// The Explicit neighbour that way.
    fn neighbour(&self, dir: CompassOctant) -> &str {
        match dir {
            CompassOctant::North => &self.select_on_up,
            CompassOctant::South => &self.select_on_down,
            CompassOctant::West => &self.select_on_left,
            CompassOctant::East => &self.select_on_right,
            _ => "",
        }
    }
}

/// Unity's Navigation modes.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum UiNavigationMode {
    /// To the nearest control that way on screen.
    #[default]
    Automatic,
    /// Automatic, left and right only.
    Horizontal,
    /// Automatic, up and down only.
    Vertical,
    /// Never: the focus doesn't move from it, and others don't move to it
    /// (a click still selects it).
    None,
    /// To the named control set for each way (`select_on_up` ...).
    Explicit,
}

/// A control navigation can select (Unity's Selectable).
pub(crate) trait Selectable: Component {
    fn interactable(&self) -> bool;
}

impl Selectable for UiButton {
    fn interactable(&self) -> bool {
        self.interactable
    }
}
impl Selectable for UiToggle {
    fn interactable(&self) -> bool {
        self.interactable
    }
}
impl Selectable for UiSlider {
    fn interactable(&self) -> bool {
        self.interactable
    }
}
impl Selectable for UiDropdown {
    fn interactable(&self) -> bool {
        self.interactable
    }
}
impl Selectable for UiInputField {
    fn interactable(&self) -> bool {
        self.interactable
    }
}

/// Whether the focus can move to a control: interactable, and its
/// navigation isn't None (Unity's FindSelectable skips both).
pub fn navigable(interactable: bool, nav: Option<&UiNavigation>) -> bool {
    interactable && nav.is_none_or(|n| n.mode != UiNavigationMode::None)
}

/// A held Navigate direction (Unity's move repeat). There is no event for
/// "held this long", so time decides; one enum, its transitions in
/// [`NavHold::step`].
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub enum NavHold {
    /// No direction held.
    #[default]
    Idle,
    /// `dir` held; the next repeat step is due at `next_at` (real seconds).
    Held { dir: CompassOctant, next_at: f64 },
}

impl NavHold {
    /// The step to take this frame for the direction now held (`None`:
    /// released). A new direction steps at once; the same one again after
    /// the delay, then at the rate.
    pub fn step(&mut self, held: Option<CompassOctant>, now: f64) -> Option<CompassOctant> {
        match (*self, held) {
            (_, None) => {
                *self = NavHold::Idle;
                None
            }
            (NavHold::Held { dir, next_at }, Some(d)) if dir == d => {
                if now < next_at {
                    return None;
                }
                // Timed from this step (Unity's): a long frame makes one
                // step, not several to catch up.
                *self = NavHold::Held { dir, next_at: now + REPEAT_RATE };
                Some(d)
            }
            (_, Some(d)) => {
                *self = NavHold::Held { dir: d, next_at: now + REPEAT_DELAY };
                Some(d)
            }
        }
    }
}

pub(crate) fn build(app: &mut App) {
    if !app.is_plugin_added::<DirectionalNavigationPlugin>() {
        app.add_plugins(DirectionalNavigationPlugin);
    }
    app.init_resource::<InputFocus>()
        .init_resource::<InputFocusVisible>()
        .init_resource::<NavHold>()
        .add_systems(
            Update,
            (
                sync_navigable::<UiButton>,
                sync_navigable::<UiToggle>,
                sync_navigable::<UiSlider>,
                sync_navigable::<UiDropdown>,
                sync_navigable::<UiInputField>,
            )
                .before(navigate_ui),
        )
        .add_observer(outline_on_focus)
        .add_observer(unoutline_on_blur)
        .add_observer(focus_open_list)
        .add_observer(focus_closed_dropdown)
        .add_observer(edit_on_enter)
        .add_systems(OnEnter(SimulationState::Editing), clear_focus);
}

/// A control is a navigation target (Bevy's `AutoDirectionalNavigation`)
/// while [`navigable`]: on its own and its UiNavigation's changes.
#[allow(clippy::type_complexity)]
fn sync_navigable<T: Selectable>(
    mut commands: Commands,
    changed: Query<(Entity, &T, Option<&UiNavigation>, Has<AutoDirectionalNavigation>), Or<(Changed<T>, Changed<UiNavigation>)>>,
    mut removed: RemovedComponents<UiNavigation>,
    controls: Query<(&T, Has<AutoDirectionalNavigation>)>,
) {
    let mut set = |e: Entity, wanted: bool, has: bool| {
        if wanted && !has {
            commands.entity(e).try_insert(AutoDirectionalNavigation::default());
        } else if !wanted && has {
            commands.entity(e).try_remove::<AutoDirectionalNavigation>();
        }
    };
    for (e, control, nav, has) in &changed {
        set(e, navigable(control.interactable(), nav), has);
    }
    for e in removed.read() {
        if let Ok((control, has)) = controls.get(e) {
            set(e, navigable(control.interactable(), None), has);
        }
    }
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
    (time, mut hold): (Res<Time<Real>>, ResMut<NavHold>),
    mut nav: AutoDirectionalNavigator,
    mut visible: ResMut<InputFocusVisible>,
    controls: Query<(Entity, &UiGlobalTransform, &InheritedVisibility, Option<&Name>), With<AutoDirectionalNavigation>>,
    modes: Query<&UiNavigation>,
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
    let step = hold.step(octant(actions.vector(NAVIGATE)), time.elapsed_secs_f64());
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

    // A control the focus doesn't move from (None) keeps it; one that is no
    // longer a target (disabled) passes it on as if nothing were focused.
    let focused = focus.filter(|f| controls.contains(*f) || modes.get(*f).is_ok_and(|m| m.mode == UiNavigationMode::None));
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
            Some(f) => {
                let vertical = matches!(dir, CompassOctant::North | CompassOctant::South);
                match modes.get(f).map(|m| (m.mode, m)) {
                    Ok((UiNavigationMode::None, _)) => {}
                    Ok((UiNavigationMode::Horizontal, _)) if vertical => {}
                    Ok((UiNavigationMode::Vertical, _)) if !vertical => {}
                    Ok((UiNavigationMode::Explicit, m)) => {
                        let name = m.neighbour(dir);
                        let target = controls
                            .iter()
                            .find(|(_, _, v, n)| v.get() && !name.is_empty() && n.is_some_and(|n| n.as_str() == name))
                            .map(|(e, ..)| e);
                        if let Some(e) = target {
                            focus_on(&mut nav, e);
                        }
                    }
                    // Nothing that way: the focus stays.
                    _ => {
                        let _ = nav.navigate(dir);
                    }
                }
            }
            // Nothing focused yet: the top-left visible control (Unity's first selected).
            None => {
                let first = controls
                    .iter()
                    .filter(|(_, _, v, _)| v.get())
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

/// Stop: no control keeps the focus or its outline; no direction is held.
fn clear_focus(
    mut focus: ResMut<InputFocus>,
    mut visible: ResMut<InputFocusVisible>,
    mut hold: ResMut<NavHold>,
    outlined: Query<Entity, (With<Outline>, Focusable)>,
    mut commands: Commands,
) {
    focus.clear();
    *hold = NavHold::Idle;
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

    #[test]
    fn a_held_direction_repeats_like_unity() {
        let mut hold = NavHold::default();
        let (e, n) = (Some(CompassOctant::East), Some(CompassOctant::North));
        assert_eq!(hold.step(e, 0.0), e, "the press steps at once");
        assert_eq!(hold.step(e, 0.3), None, "then waits the delay");
        assert_eq!(hold.step(e, 0.5), e, "repeats after it");
        assert_eq!(hold.step(e, 0.55), None);
        assert_eq!(hold.step(e, 0.6), e, "then at the rate");
        assert_eq!(hold.step(e, 5.0), e, "a long frame makes one step");
        assert_eq!(hold.step(e, 5.01), None, "and the next comes a rate later");
        assert_eq!(hold.step(n, 5.02), n, "a new direction steps at once");
        assert_eq!(hold.step(None, 5.03), None);
        assert_eq!(hold, NavHold::Idle);
        assert_eq!(hold.step(n, 5.04), n, "pressed again: at once");
    }

    #[test]
    fn disabled_and_none_controls_are_no_targets() {
        let none = UiNavigation { mode: UiNavigationMode::None, ..default() };
        let explicit = UiNavigation { mode: UiNavigationMode::Explicit, select_on_up: "Start".into(), ..default() };
        assert!(navigable(true, None));
        assert!(!navigable(false, None));
        assert!(!navigable(true, Some(&none)));
        assert!(navigable(true, Some(&explicit)), "others still reach an explicit one");
        assert_eq!(explicit.neighbour(CompassOctant::North), "Start");
        assert_eq!(explicit.neighbour(CompassOctant::East), "");
    }
}
