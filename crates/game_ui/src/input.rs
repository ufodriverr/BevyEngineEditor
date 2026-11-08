//! [`UiInputField`]: a text box the player types into (Unity's Input
//! Field), on Bevy's `EditableText` (typing, selection, clipboard, IME,
//! limits and character filters).

use bevy::input_focus::{FocusLost, InputFocus};
use bevy::prelude::*;
use bevy::text::{EditableText, EditableTextFilter, EditableTextGeneration, FontSize, TextCursorStyle};
use editor_runtime::{EditorOnly, SimulationState};

use crate::canvas::{CanvasScale, UiCanvas};
use crate::controls::UiEvent;
use crate::events::UiAction;
use crate::rect::RectTransform;

/// What may be typed (Unity's Content Type).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum InputContentType {
    #[default]
    Standard,
    /// Digits and a leading minus.
    IntegerNumber,
    /// Digits, one point, a leading minus.
    DecimalNumber,
    /// Letters and digits.
    Alphanumeric,
}

impl InputContentType {
    fn allows(self, c: char) -> bool {
        match self {
            InputContentType::Standard => true,
            InputContentType::IntegerNumber => c.is_ascii_digit() || c == '-',
            InputContentType::DecimalNumber => c.is_ascii_digit() || c == '-' || c == '.',
            InputContentType::Alphanumeric => c.is_alphanumeric(),
        }
    }
}

/// A text box the player types into (Unity's Input Field). Put it on an
/// object with a [`crate::UiImage`] (its background). While playing, typing
/// sets `text` and runs `on_value_changed` (scripts get
/// `on_value_changed(text)`); leaving the field runs `on_end_edit` (and
/// `on_end_edit(text)`).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiInputField {
    pub text: String,
    /// Shown greyed out while the field is empty.
    pub placeholder: String,
    /// Most characters allowed; 0 = no limit.
    pub character_limit: u32,
    pub content_type: InputContentType,
    /// Canvas pixels.
    pub font_size: f32,
    pub text_color: Color,
    pub placeholder_color: Color,
    pub interactable: bool,
    /// What typing does, in order; a called function gets the text.
    pub on_value_changed: Vec<UiAction>,
    /// What leaving the field does, in order; a called function gets the text.
    pub on_end_edit: Vec<UiAction>,
}

impl Default for UiInputField {
    fn default() -> Self {
        Self {
            text: String::new(),
            placeholder: "Enter text...".into(),
            character_limit: 0,
            content_type: InputContentType::Standard,
            font_size: 32.0,
            text_color: Color::srgb(0.2, 0.2, 0.2),
            placeholder_color: Color::srgba(0.2, 0.2, 0.2, 0.5),
            interactable: true,
            on_value_changed: Vec::new(),
            on_end_edit: Vec::new(),
        }
    }
}

/// Runtime: the field's editable text and placeholder nodes (editor-only
/// children, not saved).
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component, Debug)]
pub struct UiInputParts {
    pub field: Entity,
    pub placeholder: Entity,
}

/// Runtime marker on the editable text node of a [`UiInputField`].
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component, Debug)]
pub struct UiInputText {
    pub owner: Entity,
}

/// Canvas pixels between the field's edges and its text.
const PADDING: f32 = 12.0;

pub(crate) fn build(app: &mut App) {
    app.register_type::<UiInputParts>()
        .register_type::<UiInputText>()
        .register_type::<InputContentType>()
        .add_observer(spawn_parts)
        .add_observer(despawn_parts)
        .add_observer(end_edit)
        .add_observer(blur_on_press);
}

/// A press anywhere outside the focused input field ends its edit, as in
/// Unity (Bevy's text box keeps the focus until another widget takes it).
/// Clearing the focus makes Bevy send `FocusLost`, which [`end_edit`] takes.
fn blur_on_press(
    press: On<Pointer<Press>>,
    focus: Option<ResMut<InputFocus>>,
    fields: Query<(), With<UiInputText>>,
    parents: Query<&ChildOf>,
) {
    // Once per press: the event also bubbles through the target's ancestors.
    if press.entity != press.original_event_target() {
        return;
    }
    let Some(mut focus) = focus else { return };
    let Some(field) = focus.get().filter(|f| fields.contains(*f)) else { return };
    let mut at = Some(press.entity);
    while let Some(x) = at {
        if x == field {
            return;
        }
        at = parents.get(x).ok().map(|c| c.parent());
    }
    focus.clear();
}

fn spawn_parts(add: On<Add, UiInputField>, mut commands: Commands) {
    let owner = add.entity;
    let fill = || Node { position_type: PositionType::Absolute, left: px(0.0), right: px(0.0), top: px(0.0), bottom: px(0.0), ..default() };
    let placeholder = commands
        .spawn((Name::new("Placeholder (content)"), EditorOnly, fill(), Text::default(), Pickable::IGNORE, ChildOf(owner)))
        .id();
    // On top of the placeholder, over the whole field, so a click anywhere
    // in the box focuses it.
    let field = commands
        .spawn((Name::new("Text (content)"), EditorOnly, UiInputText { owner }, fill(), EditableText::default(), ChildOf(owner)))
        .id();
    commands.entity(owner).insert(UiInputParts { field, placeholder });
}

fn despawn_parts(remove: On<Remove, UiInputField>, parts: Query<&UiInputParts>, mut commands: Commands) {
    if let Ok(parts) = parts.get(remove.entity) {
        for e in [parts.field, parts.placeholder] {
            if let Ok(mut ec) = commands.get_entity(e) {
                // Gone already when the owner was despawned with its children.
                ec.try_despawn();
            }
        }
        if let Ok(mut ec) = commands.get_entity(remove.entity) {
            ec.try_remove::<UiInputParts>();
        }
    }
}

fn scale_of(e: Entity, parents: &Query<&ChildOf>, canvases: &Query<&CanvasScale, With<UiCanvas>>) -> f32 {
    let mut at = Some(e);
    while let Some(x) = at {
        if let Ok(s) = canvases.get(x) {
            return s.0;
        }
        at = parents.get(x).ok().map(|c| c.parent());
    }
    1.0
}

/// Bring the parts in line with the field: when it changed (an Inspector or
/// script edit, the text typed while playing), when its parts were made, or
/// when a canvas's scale changed (font sizes and padding are scaled).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn sync_inputs(
    mut commands: Commands,
    changed: Query<Entity, Or<(Changed<UiInputField>, Added<UiInputParts>)>>,
    rescaled: Query<(), (With<UiCanvas>, Changed<CanvasScale>)>,
    all: Query<Entity, With<UiInputField>>,
    inputs: Query<(&UiInputField, &UiInputParts)>,
    parents: Query<&ChildOf>,
    canvases: Query<&CanvasScale, With<UiCanvas>>,
    mut fields: Query<(&mut EditableText, &mut TextFont, &mut TextColor, &mut Node), Without<Text>>,
    mut placeholders: Query<(&mut Text, &mut TextFont, &mut TextColor, &mut Node, &mut Visibility), Without<EditableText>>,
) {
    let dirty: Vec<Entity> = if rescaled.is_empty() { changed.iter().collect() } else { all.iter().collect() };
    for e in dirty {
        let Ok((input, parts)) = inputs.get(e) else { continue };
        let scale = scale_of(e, &parents, &canvases);
        let font = TextFont { font_size: FontSize::Px((input.font_size * scale).max(1.0)), ..default() };
        let pad = Val::Px(PADDING * scale);
        let padded = UiRect::all(pad);
        if let Ok((mut editable, mut tf, mut color, mut node)) = fields.get_mut(parts.field) {
            if editable.value().to_string() != input.text {
                editable.editor_mut().set_text(&input.text);
            }
            let limit = (input.character_limit > 0).then_some(input.character_limit as usize);
            if editable.max_characters != limit {
                editable.max_characters = limit;
            }
            tf.set_if_neq(font.clone());
            color.set_if_neq(TextColor(input.text_color));
            if node.padding != padded {
                node.padding = padded;
            }
            let kind = input.content_type;
            let mut ec = commands.entity(parts.field);
            // The blinking caret (Bevy draws it while the field has the
            // focus) in the text's color, and Unity's light-blue selection.
            ec.insert(TextCursorStyle {
                color: input.text_color,
                selection_color: Color::srgba(0.66, 0.81, 1.0, 0.75),
                unfocused_selection_color: Color::NONE,
                selected_text_color: None,
            });
            if kind == InputContentType::Standard {
                ec.remove::<EditableTextFilter>();
            } else {
                ec.insert(EditableTextFilter::new(move |c| kind.allows(c)));
            }
            if input.interactable {
                ec.remove::<Pickable>();
            } else {
                ec.insert(Pickable::IGNORE);
            }
        }
        if let Ok((mut text, mut tf, mut color, mut node, mut visible)) = placeholders.get_mut(parts.placeholder) {
            if text.0 != input.placeholder {
                text.0 = input.placeholder.clone();
            }
            tf.set_if_neq(font);
            color.set_if_neq(TextColor(input.placeholder_color));
            if node.padding != padded {
                node.padding = padded;
            }
            visible.set_if_neq(if input.text.is_empty() { Visibility::Inherited } else { Visibility::Hidden });
        }
    }
}

/// Typing changed a field's text (Bevy's editor bumps its generation on
/// every edit): the field takes it and, while playing, tells its lists.
pub(crate) fn read_inputs(
    edited: Query<(&UiInputText, &EditableText), Changed<EditableTextGeneration>>,
    mut inputs: Query<&mut UiInputField>,
    state: Res<State<SimulationState>>,
    mut events: MessageWriter<UiEvent>,
) {
    for (link, editable) in &edited {
        let Ok(mut input) = inputs.get_mut(link.owner) else { continue };
        let typed = editable.value().to_string();
        if input.text != typed {
            input.text = typed.clone();
            if *state.get() != SimulationState::Editing {
                events.write(UiEvent::TextChanged { entity: link.owner, text: typed });
            }
        }
    }
}

/// Leaving a field (a click elsewhere, Tab) ends the edit.
fn end_edit(
    lost: On<FocusLost>,
    links: Query<&UiInputText>,
    inputs: Query<&UiInputField>,
    state: Res<State<SimulationState>>,
    mut events: MessageWriter<UiEvent>,
) {
    if let Ok(link) = links.get(lost.entity)
        && let Ok(input) = inputs.get(link.owner)
        && *state.get() != SimulationState::Editing
    {
        events.write(UiEvent::EndEdit { entity: link.owner, text: input.text.clone() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_filter_characters() {
        assert!(InputContentType::IntegerNumber.allows('7') && !InputContentType::IntegerNumber.allows('.'));
        assert!(InputContentType::DecimalNumber.allows('.') && !InputContentType::DecimalNumber.allows('a'));
        assert!(InputContentType::Alphanumeric.allows('a') && !InputContentType::Alphanumeric.allows(' '));
        assert!(InputContentType::Standard.allows(' '));
    }
}
