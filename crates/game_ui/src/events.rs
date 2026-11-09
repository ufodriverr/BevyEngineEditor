//! Event lists without code (Unity's UnityEvent): a button's `on_click` and
//! a toggle's or slider's `on_value_changed` are lists of [`UiAction`]s,
//! each an object and what to do to it. Run while playing, after the
//! control's [`UiEvent`].

use bevy::prelude::*;
use editor_runtime::EditorOnly;
use editor_runtime::scene_switch::SceneSwitch;

use crate::controls::{UiButton, UiEvent, UiSlider, UiToggle};
use crate::dropdown::UiDropdown;
use crate::input::UiInputField;
use crate::scrollbar::UiScrollbar;

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum UiActionKind {
    /// Call `function` of the target's script; a toggle passes its is_on, a
    /// slider its value.
    #[default]
    CallFunction,
    /// Show the target and what is under it (Unity's SetActive(true)).
    SetActive,
    /// Hide the target and what is under it (SetActive(false)).
    SetInactive,
    /// Show it when hidden, hide it when shown.
    ToggleActive,
    /// Switch to `scene`.
    LoadScene,
}

/// One entry of an event list: what happens to which object. The editor's
/// Inspector draws it as Unity's compact event row.
#[derive(Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone)]
#[reflect(@editor_runtime::asset_field::InspectorLayout::EventAction)]
#[type_path = "editor_game_ui"]
pub struct UiAction {
    /// `Name` of the object it acts on. Empty = the control itself.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub target: String,
    pub action: UiActionKind,
    /// CallFunction: the function's name in the target's script.
    #[reflect(@editor_runtime::AssetField::ScriptFunction)]
    pub function: String,
    /// LoadScene: the scene file.
    #[reflect(@editor_runtime::AssetField::Scene)]
    pub scene: String,
}

/// A script function an event list calls (the scripting bridge delivers
/// it; the UI crate doesn't run scripts).
#[derive(Message, Clone, Debug, PartialEq)]
pub struct UiCall {
    pub entity: Entity,
    pub function: String,
    /// The toggle's is_on or the slider's value, if any.
    pub value: Option<UiValue>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiValue {
    Bool(bool),
    Number(f32),
    Text(String),
    /// An index (a dropdown's option).
    Int(i64),
}

/// Run the event lists of the controls that sent events this frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_event_lists(
    mut events: MessageReader<UiEvent>,
    buttons: Query<&UiButton>,
    toggles: Query<&UiToggle>,
    sliders: Query<&UiSlider>,
    scrollbars: Query<&UiScrollbar>,
    inputs: Query<&UiInputField>,
    dropdowns: Query<&UiDropdown>,
    names: Query<(Entity, &Name), Without<EditorOnly>>,
    mut visibility: Query<&mut Visibility>,
    mut calls: MessageWriter<UiCall>,
    switch: Option<ResMut<SceneSwitch>>,
) {
    let mut switch = switch;
    for ev in events.read() {
        let (source, list, value) = match ev {
            UiEvent::Clicked { entity } => (*entity, buttons.get(*entity).map(|b| b.on_click.clone()), None),
            UiEvent::Toggled { entity, is_on } => {
                (*entity, toggles.get(*entity).map(|t| t.on_value_changed.clone()), Some(UiValue::Bool(*is_on)))
            }
            UiEvent::ValueChanged { entity, value } => {
                let list = sliders
                    .get(*entity)
                    .map(|s| s.on_value_changed.clone())
                    .or_else(|_| scrollbars.get(*entity).map(|b| b.on_value_changed.clone()));
                (*entity, list, Some(UiValue::Number(*value)))
            }
            UiEvent::TextChanged { entity, text } => {
                (*entity, inputs.get(*entity).map(|i| i.on_value_changed.clone()), Some(UiValue::Text(text.clone())))
            }
            UiEvent::EndEdit { entity, text } => {
                (*entity, inputs.get(*entity).map(|i| i.on_end_edit.clone()), Some(UiValue::Text(text.clone())))
            }
            UiEvent::OptionChosen { entity, index } => {
                (*entity, dropdowns.get(*entity).map(|d| d.on_value_changed.clone()), Some(UiValue::Int(*index as i64)))
            }
        };
        for action in list.into_iter().flatten() {
            let wanted = action.target.trim();
            let target = if wanted.is_empty() {
                Some(source)
            } else {
                names.iter().find(|(_, n)| n.as_str() == wanted).map(|(e, _)| e)
            };
            let Some(target) = target else {
                warn!("UI event list: no object named '{wanted}'");
                continue;
            };
            match action.action {
                UiActionKind::CallFunction if !action.function.trim().is_empty() => {
                    calls.write(UiCall { entity: target, function: action.function.trim().to_string(), value: value.clone() });
                }
                UiActionKind::CallFunction => warn!("UI event list: CallFunction without a function name"),
                UiActionKind::SetActive | UiActionKind::SetInactive | UiActionKind::ToggleActive => {
                    if let Ok(mut v) = visibility.get_mut(target) {
                        let show = match action.action {
                            UiActionKind::SetActive => true,
                            UiActionKind::SetInactive => false,
                            _ => *v == Visibility::Hidden,
                        };
                        v.set_if_neq(if show { Visibility::Inherited } else { Visibility::Hidden });
                    }
                }
                UiActionKind::LoadScene => match switch.as_mut() {
                    Some(s) if !action.scene.trim().is_empty() => s.request(action.scene.trim()),
                    _ => warn!("UI event list: LoadScene without a scene"),
                },
            }
        }
    }
}
