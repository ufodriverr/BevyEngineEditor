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
//!
//! Where a direction goes is [`nav_target`], used both by the navigation and
//! by the editor's Visualize arrows ([`UiNavArrows`], kept up to date when a
//! control moves or changes), so the arrows show what the keys do.

use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::input_focus::directional_navigation::{
    AutoNavigationConfig, DirectionalNavigationMap, DirectionalNavigationPlugin, FocusableArea, NavNeighbor,
};
use bevy::input_focus::navigator::find_best_candidate;
use bevy::input_focus::{FocusCause, FocusGained, FocusLost, FocusedInput, InputFocus, InputFocusVisible};
use bevy::math::CompassOctant;
use bevy::prelude::*;
use bevy::ui::auto_directional_navigation::{AutoDirectionalNavigation, AutoDirectionalNavigator};
use bevy::ui::{ComputedUiTargetCamera, Outline, UiGlobalTransform};
use bevy::ui_widgets::{Activate, ValueChange};
use editor_runtime::SimulationState;
use editor_runtime::input_actions::InputActions;
use editor_runtime::ui_rect::{NavArrow, NavDirection, UiNavArrows};

use crate::controls::{UiButton, UiEvent, UiSlider, UiToggle};
use crate::scrollbar::{UiScrollbar, UiScrollbarDirection};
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
impl Selectable for UiScrollbar {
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
        .init_resource::<UiNavArrows>()
        .add_systems(
            Update,
            (
                sync_navigable::<UiButton>,
                sync_navigable::<UiToggle>,
                sync_navigable::<UiSlider>,
                sync_navigable::<UiScrollbar>,
                sync_navigable::<UiDropdown>,
                sync_navigable::<UiInputField>,
            )
                .before(navigate_ui),
        )
        .add_systems(PostUpdate, update_nav_arrows.after(bevy::ui::UiSystems::Layout))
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

/// A scrollbar takes the directions along it as value steps: +1 toward its
/// value's 1 end, -1 back; `None` across it (the focus moves on).
fn scrollbar_key_step(direction: UiScrollbarDirection, dir: CompassOctant) -> Option<f32> {
    use CompassOctant::*;
    use UiScrollbarDirection::*;
    match (direction, dir) {
        (LeftToRight, East) | (RightToLeft, West) | (BottomToTop, North) | (TopToBottom, South) => Some(1.0),
        (LeftToRight, West) | (RightToLeft, East) | (BottomToTop, South) | (TopToBottom, North) => Some(-1.0),
        _ => None,
    }
}

/// A control as Bevy's automatic navigation sees it.
#[derive(Clone, Copy, Debug)]
pub struct NavNode<'a> {
    pub area: FocusableArea,
    /// The camera its UI draws on: navigation stays on one camera's UI.
    pub camera: Option<Entity>,
    pub name: Option<&'a str>,
    /// Shown and laid out: the focus can move to it.
    pub candidate: bool,
}

/// Bevy's rotated bounds (auto_directional_navigation.rs).
fn rotated_bounds(size: Vec2, rotation: f32) -> Vec2 {
    if rotation == 0.0 {
        return size;
    }
    let (sin, cos) = (rotation.sin().abs(), rotation.cos().abs());
    Vec2::new(size.x * cos + size.y * sin, size.x * sin + size.y * cos)
}

/// The area Bevy's `AutoDirectionalNavigator` scores a node by: its centre
/// and its turned, scaled size, in logical pixels.
pub fn focusable_area(entity: Entity, computed: &ComputedNode, transform: &UiGlobalTransform) -> FocusableArea {
    let (scale, rotation, translation) = transform.to_scale_angle_translation();
    let scaled = computed.size() * computed.inverse_scale_factor() * scale;
    FocusableArea { entity, position: translation * computed.inverse_scale_factor(), size: rotated_bounds(scaled, rotation) }
}

/// Where Navigate moves the focus from `from` one way: per its
/// [`UiNavigation`] mode (None and the other axis of Horizontal / Vertical
/// go nowhere, Explicit to the named control), else Bevy's manual edges,
/// else the best-scored control that way on the same camera (Bevy's
/// automatic navigation). The keys and the editor's Visualize arrows both
/// use this.
pub fn nav_target(
    from: Entity,
    nav: Option<&UiNavigation>,
    dir: CompassOctant,
    nodes: &[NavNode],
    manual: &DirectionalNavigationMap,
    config: &AutoNavigationConfig,
) -> Option<Entity> {
    let vertical = matches!(dir, CompassOctant::North | CompassOctant::South);
    match nav.map(|n| n.mode) {
        Some(UiNavigationMode::None) => return None,
        Some(UiNavigationMode::Horizontal) if vertical => return None,
        Some(UiNavigationMode::Vertical) if !vertical => return None,
        Some(UiNavigationMode::Explicit) => {
            let name = nav.map_or("", |n| n.neighbour(dir));
            if name.is_empty() {
                return None;
            }
            return nodes.iter().find(|n| n.candidate && n.name == Some(name)).map(|n| n.area.entity);
        }
        _ => {}
    }
    match manual.get_neighbor(from, dir) {
        NavNeighbor::Set(e) => return Some(e),
        NavNeighbor::Blocked => return None,
        NavNeighbor::Auto => {}
    }
    let origin = nodes.iter().find(|n| n.area.entity == from)?;
    let camera = origin.camera?;
    let candidates: Vec<FocusableArea> =
        nodes.iter().filter(|n| n.candidate && n.camera == Some(camera)).map(|n| n.area).collect();
    find_best_candidate(&origin.area, dir, &candidates, config)
}

/// The navigation targets' data (every control with Bevy's
/// `AutoDirectionalNavigation`).
type NavNodeData = (
    Entity,
    &'static ComputedUiTargetCamera,
    &'static ComputedNode,
    &'static UiGlobalTransform,
    &'static InheritedVisibility,
    Option<&'static Name>,
);

fn nav_nodes<'a>(q: &'a Query<NavNodeData, With<AutoDirectionalNavigation>>) -> Vec<NavNode<'a>> {
    q.iter()
        .map(|(e, camera, computed, transform, visible, name)| NavNode {
            area: focusable_area(e, computed, transform),
            camera: camera.get(),
            name: name.map(|n| n.as_str()),
            candidate: visible.get() && !computed.is_empty(),
        })
        .collect()
}

fn octant_of(d: NavDirection) -> CompassOctant {
    match d {
        NavDirection::Up => CompassOctant::North,
        NavDirection::Down => CompassOctant::South,
        NavDirection::Left => CompassOctant::West,
        NavDirection::Right => CompassOctant::East,
    }
}

/// Every navigation target's four ways, for the editor's Visualize arrows
/// and `editor.ui_layout`: worked out again when a target moves, resizes,
/// shows or hides, comes or goes, or changes its navigation (change
/// detection; nothing per frame otherwise).
#[allow(clippy::type_complexity)]
pub(crate) fn update_nav_arrows(
    changed: Query<
        (),
        (
            With<AutoDirectionalNavigation>,
            Or<(
                Added<AutoDirectionalNavigation>,
                Changed<UiGlobalTransform>,
                Changed<ComputedNode>,
                Changed<InheritedVisibility>,
                Changed<ComputedUiTargetCamera>,
                Changed<UiNavigation>,
                Changed<Name>,
            )>,
        ),
    >,
    mut removed: RemovedComponents<AutoDirectionalNavigation>,
    nodes: Query<NavNodeData, With<AutoDirectionalNavigation>>,
    modes: Query<&UiNavigation>,
    manual: Res<DirectionalNavigationMap>,
    config: Res<AutoNavigationConfig>,
    mut arrows: ResMut<UiNavArrows>,
) {
    let gone = removed.read().count() > 0;
    if changed.is_empty() && !gone && !manual.is_changed() && !config.is_changed() {
        return;
    }
    let list = nav_nodes(&nodes);
    let mut out = Vec::new();
    for node in list.iter().filter(|n| n.candidate) {
        let from = node.area.entity;
        for direction in NavDirection::ALL {
            if let Some(to) = nav_target(from, modes.get(from).ok(), octant_of(direction), &list, &manual, &config) {
                out.push(NavArrow { from, to, direction });
            }
        }
    }
    arrows.set_if_neq(UiNavArrows(out));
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
    controls: Query<NavNodeData, With<AutoDirectionalNavigation>>,
    modes: Query<&UiNavigation>,
    toggles: Query<&UiToggle>,
    (mut sliders, mut scrollbars): (Query<&mut UiSlider>, Query<&mut UiScrollbar>),
    dropdowns: Query<&UiDropdown>,
    items: Query<(Entity, &UiDropdownItem)>,
    inputs: Query<&UiInputParts>,
    editing: Query<&UiInputText>,
    mut events: MessageWriter<UiEvent>,
) {
    if *state.get() != SimulationState::Playing {
        return;
    }
    // The UI actions are optional (a project without them has no UI
    // navigation): read without reporting a missing one.
    let navigate = actions.get(NAVIGATE).map_or(Vec2::ZERO, |s| s.value);
    let step = hold.step(octant(navigate), time.elapsed_secs_f64());
    let pressed = |name: &str| actions.get(name).is_some_and(|s| s.just_pressed);
    let (submit, cancel) = (pressed(SUBMIT), pressed(CANCEL));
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
            Some(f) if scrollbars.get(f).is_ok_and(|b| scrollbar_key_step(b.direction, dir).is_some()) => {
                let mut b = scrollbars.get_mut(f).expect("a scrollbar");
                let sign = scrollbar_key_step(b.direction, dir).unwrap_or(0.0);
                let v = b.stepped(b.value + sign * b.step_size());
                if b.interactable && v != b.value {
                    b.value = v;
                    events.write(UiEvent::ValueChanged { entity: f, value: v });
                }
            }
            Some(f) => {
                // The same function as the Visualize arrows; nothing that
                // way: the focus stays.
                let target = {
                    let nodes = nav_nodes(&controls);
                    nav_target(f, modes.get(f).ok(), dir, &nodes, &nav.manual_directional_navigation.map, &nav.config)
                };
                if let Some(e) = target {
                    focus_on(&mut nav, e);
                }
            }
            // Nothing focused yet: the top-left visible control (Unity's first selected).
            None => {
                let first = controls
                    .iter()
                    .filter(|(.., v, _)| v.get())
                    .min_by(|a, b| {
                        let (pa, pb) = (a.3.translation, b.3.translation);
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
        } else if !sliders.contains(f) && !scrollbars.contains(f) {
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

    fn node(i: u32, x: f32, y: f32, name: &'static str) -> NavNode<'static> {
        NavNode {
            area: FocusableArea {
                entity: Entity::from_raw_u32(i).expect("an index"),
                position: Vec2::new(x, y),
                size: Vec2::new(100.0, 40.0),
            },
            camera: Some(Entity::from_raw_u32(99).expect("an index")),
            name: Some(name),
            candidate: true,
        }
    }

    #[test]
    fn visualize_arrows_follow_the_navigation_rules() {
        // A column: Play (top), Options, Quit; and Back to the right of Options.
        let nodes = [node(1, 200.0, 100.0, "Play"), node(2, 200.0, 200.0, "Options"), node(3, 200.0, 300.0, "Quit"), node(4, 400.0, 200.0, "Back")];
        let e = |i: u32| Entity::from_raw_u32(i).expect("an index");
        let (map, config) = (DirectionalNavigationMap::default(), AutoNavigationConfig::default());
        let to = |from: u32, nav: Option<&UiNavigation>, dir| nav_target(e(from), nav, dir, &nodes, &map, &config);
        // Automatic: the nearest that way on screen (y down).
        assert_eq!(to(2, None, CompassOctant::South), Some(e(3)));
        assert_eq!(to(2, None, CompassOctant::North), Some(e(1)));
        assert_eq!(to(2, None, CompassOctant::East), Some(e(4)));
        assert_eq!(to(1, None, CompassOctant::North), None, "nothing above the top one");
        // Modes.
        let horizontal = UiNavigation { mode: UiNavigationMode::Horizontal, ..default() };
        assert_eq!(to(2, Some(&horizontal), CompassOctant::South), None);
        assert_eq!(to(2, Some(&horizontal), CompassOctant::East), Some(e(4)));
        let none = UiNavigation { mode: UiNavigationMode::None, ..default() };
        assert_eq!(to(2, Some(&none), CompassOctant::East), None);
        let explicit = UiNavigation { mode: UiNavigationMode::Explicit, select_on_down: "Play".into(), ..default() };
        assert_eq!(to(2, Some(&explicit), CompassOctant::South), Some(e(1)), "named, wrapping to the top");
        assert_eq!(to(2, Some(&explicit), CompassOctant::East), None);
        // Another camera's UI is out of reach; a hidden control is no target.
        let mut other = nodes;
        other[3].camera = Some(e(98));
        other[2].candidate = false;
        assert_eq!(nav_target(e(2), None, CompassOctant::East, &other, &map, &config), None);
        assert_eq!(nav_target(e(2), None, CompassOctant::South, &other, &map, &config), None);
    }

    #[test]
    fn scrollbars_take_the_keys_along_them() {
        use UiScrollbarDirection::*;
        assert_eq!(scrollbar_key_step(LeftToRight, CompassOctant::East), Some(1.0));
        assert_eq!(scrollbar_key_step(RightToLeft, CompassOctant::East), Some(-1.0));
        assert_eq!(scrollbar_key_step(BottomToTop, CompassOctant::North), Some(1.0));
        assert_eq!(scrollbar_key_step(TopToBottom, CompassOctant::North), Some(-1.0));
        assert_eq!(scrollbar_key_step(BottomToTop, CompassOctant::East), None, "across: the focus moves on");
    }
}
