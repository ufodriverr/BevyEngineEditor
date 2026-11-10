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

/// A function an event list calls: a Rust `#[ui_callback]` of that name
/// ([`crate::callbacks`]) and the target's Rhai script's function (the
/// scripting bridge delivers that; the UI crate doesn't run scripts).
#[derive(Message, Clone, Debug, PartialEq)]
pub struct UiCall {
    /// The object the list entry names (its `target`; the control itself when empty).
    pub entity: Entity,
    /// The control whose list it is (the button clicked, the slider moved).
    pub control: Entity,
    pub function: String,
    /// The toggle's is_on or the slider's value, if any.
    pub value: Option<UiValue>,
}

/// A control's value: a toggle's is_on, a slider's or scrollbar's value,
/// an input field's text, a dropdown's option.
#[derive(Clone, Debug, PartialEq)]
pub enum UiValue {
    Bool(bool),
    Number(f32),
    Text(String),
    /// An index (a dropdown's option).
    Int(i64),
}

impl UiValue {
    /// A toggle's is_on.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            UiValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// A slider's or scrollbar's value.
    pub fn as_number(&self) -> Option<f32> {
        match self {
            UiValue::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// An input field's text.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            UiValue::Text(t) => Some(t.as_str()),
            _ => None,
        }
    }

    /// A dropdown's option index.
    pub fn as_index(&self) -> Option<usize> {
        match self {
            UiValue::Int(i) => usize::try_from(*i).ok(),
            _ => None,
        }
    }
}

/// A button was clicked while playing (Unity's `Button.onClick`), triggered
/// on the button: `#[observer] fn start(click: On<UiClicked>, menu: Query<&Name>) { .. click.entity .. }`.
/// The same click runs the button's On Click list.
#[derive(EntityEvent, Clone, Debug, PartialEq)]
pub struct UiClicked {
    /// The button.
    pub entity: Entity,
}

/// A control's value changed while playing (Unity's `onValueChanged`): a
/// toggle (`Bool`), a slider or scrollbar (`Number`), an input field's
/// typed text (`Text`), a dropdown's option (`Int`). Triggered on the
/// control; the same change runs its On Value Changed list.
#[derive(EntityEvent, Clone, Debug, PartialEq)]
pub struct UiValueChanged {
    /// The control.
    pub entity: Entity,
    pub value: UiValue,
}

/// An input field's editing ended (Unity's `InputField.onEndEdit`: Enter,
/// or the focus left it), with its text. Triggered on the field; the same
/// end runs its On End Edit list.
#[derive(EntityEvent, Clone, Debug, PartialEq)]
pub struct UiEndEdit {
    /// The input field.
    pub entity: Entity,
    pub text: String,
}

/// The typed entity event for a control's [`UiEvent`] (one to one; the
/// event is what the control's object observes).
pub(crate) enum TypedUiEvent {
    Clicked(UiClicked),
    ValueChanged(UiValueChanged),
    EndEdit(UiEndEdit),
}

impl TypedUiEvent {
    pub(crate) fn of(ev: &UiEvent) -> Self {
        match ev {
            UiEvent::Clicked { entity } => TypedUiEvent::Clicked(UiClicked { entity: *entity }),
            UiEvent::Toggled { entity, is_on } => {
                TypedUiEvent::ValueChanged(UiValueChanged { entity: *entity, value: UiValue::Bool(*is_on) })
            }
            UiEvent::ValueChanged { entity, value } => {
                TypedUiEvent::ValueChanged(UiValueChanged { entity: *entity, value: UiValue::Number(*value) })
            }
            UiEvent::TextChanged { entity, text } => {
                TypedUiEvent::ValueChanged(UiValueChanged { entity: *entity, value: UiValue::Text(text.clone()) })
            }
            UiEvent::EndEdit { entity, text } => TypedUiEvent::EndEdit(UiEndEdit { entity: *entity, text: text.clone() }),
            UiEvent::OptionChosen { entity, index } => {
                TypedUiEvent::ValueChanged(UiValueChanged { entity: *entity, value: UiValue::Int(*index as i64) })
            }
        }
    }
}

/// Every [`UiEvent`] of the frame as its typed entity event on the control
/// ([`UiClicked`], [`UiValueChanged`], [`UiEndEdit`]), for game code that
/// observes controls instead of naming functions in their lists. (Read
/// from the controls' events, as the lists are: nothing is detected twice.)
pub(crate) fn trigger_control_events(mut events: MessageReader<UiEvent>, mut commands: Commands) {
    for ev in events.read() {
        match TypedUiEvent::of(ev) {
            TypedUiEvent::Clicked(e) => commands.trigger(e),
            TypedUiEvent::ValueChanged(e) => commands.trigger(e),
            TypedUiEvent::EndEdit(e) => commands.trigger(e),
        }
    }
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
                    calls.write(UiCall {
                        entity: target,
                        control: source,
                        function: action.function.trim().to_string(),
                        value: value.clone(),
                    });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Heard(Vec<String>);

    #[test]
    fn control_events_reach_observers_as_typed_events() {
        let mut app = App::new();
        app.add_message::<UiEvent>().init_resource::<Heard>().add_systems(Update, trigger_control_events);
        app.add_observer(|click: On<UiClicked>, mut heard: ResMut<Heard>| heard.0.push(format!("click {}", click.entity)));
        app.add_observer(|change: On<UiValueChanged>, mut heard: ResMut<Heard>| heard.0.push(format!("value {:?}", change.value)));
        app.add_observer(|end: On<UiEndEdit>, mut heard: ResMut<Heard>| heard.0.push(format!("end {}", end.text)));
        let control = app.world_mut().spawn_empty().id();
        for ev in [
            UiEvent::Clicked { entity: control },
            UiEvent::Toggled { entity: control, is_on: true },
            UiEvent::ValueChanged { entity: control, value: 0.5 },
            UiEvent::TextChanged { entity: control, text: "Al".into() },
            UiEvent::EndEdit { entity: control, text: "Ann".into() },
            UiEvent::OptionChosen { entity: control, index: 2 },
        ] {
            app.world_mut().write_message(ev);
        }
        app.update();
        let heard = &app.world().resource::<Heard>().0;
        let expected = [
            format!("click {control}"),
            "value Bool(true)".to_string(),
            "value Number(0.5)".to_string(),
            "value Text(\"Al\")".to_string(),
            "end Ann".to_string(),
            "value Int(2)".to_string(),
        ];
        assert_eq!(heard.as_slice(), expected.as_slice());
    }

    #[test]
    fn values_read_as_their_type() {
        assert_eq!(UiValue::Bool(true).as_bool(), Some(true));
        assert_eq!(UiValue::Number(0.5).as_number(), Some(0.5));
        assert_eq!(UiValue::Text("Ann".into()).as_text(), Some("Ann"));
        assert_eq!(UiValue::Int(2).as_index(), Some(2));
        assert_eq!(UiValue::Int(-1).as_index(), None);
        assert_eq!(UiValue::Number(1.0).as_bool(), None);
    }
}
