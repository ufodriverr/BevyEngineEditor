//! [`UiDropdown`]: pick one option from a list (Unity's Dropdown). The
//! caption shows the chosen option; while playing a click opens the list
//! below it, a click on an option picks it, and a click anywhere else lands
//! on a full-screen "Blocker" under the list and closes it (as in Unity).

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::FontSize;
use bevy::ui::UiTransform;
use bevy::ui_widgets::{Activate, Button as ButtonWidget};
use editor_runtime::{EditorOnly, SimulationState};

use crate::canvas::{CanvasScale, UiCanvas};
use crate::controls::UiEvent;
use crate::events::UiAction;
use crate::rect::RectTransform;

/// A list to pick one option from (Unity's Dropdown). Picking one while
/// playing sets `value` and runs `on_value_changed` (scripts on the object
/// get `on_value_changed(index)`).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiDropdown {
    pub options: Vec<String>,
    /// The chosen option, from 0.
    pub value: usize,
    pub interactable: bool,
    /// Canvas pixels.
    pub font_size: f32,
    pub text_color: Color,
    /// The open list's background.
    pub list_color: Color,
    /// An option under the pointer (the chosen one gets it at half strength).
    pub item_highlight_color: Color,
    /// Each option's height in canvas pixels.
    pub item_height: f32,
    /// What picking an option does, in order; a called function gets its index.
    pub on_value_changed: Vec<UiAction>,
}

impl Default for UiDropdown {
    fn default() -> Self {
        Self {
            options: vec!["Option A".into(), "Option B".into(), "Option C".into()],
            value: 0,
            interactable: true,
            font_size: 32.0,
            text_color: Color::srgb(0.2, 0.2, 0.2),
            list_color: Color::WHITE,
            item_highlight_color: Color::srgb(0.8, 0.88, 1.0),
            item_height: 56.0,
            on_value_changed: Vec::new(),
        }
    }
}

/// Runtime: a dropdown's caption, arrow and list (editor-only children).
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component, Debug)]
pub struct UiDropdownParts {
    pub caption: Entity,
    pub arrow: Entity,
    pub list: Entity,
}

/// Runtime: one option in an open list.
#[derive(Component, Clone, Copy, Debug)]
pub struct UiDropdownItem {
    pub owner: Entity,
    pub index: usize,
}

/// Runtime: the dropdown's list is open; `blocker` closes it.
#[derive(Component, Clone, Copy, Debug)]
pub struct UiDropdownOpen {
    pub blocker: Entity,
}

#[derive(Component, Clone, Copy, Debug)]
struct DropdownBlocker {
    owner: Entity,
}

/// Above every canvas: the open list, and just under it its blocker.
const LIST_Z: i32 = i32::MAX / 2;
const PADDING: f32 = 14.0;
const ARROW: f32 = 14.0;

pub(crate) fn build(app: &mut App) {
    app.register_type::<UiDropdownParts>()
        .add_observer(spawn_parts)
        .add_observer(despawn_parts)
        .add_observer(on_activate)
        .add_systems(OnEnter(SimulationState::Editing), close_all);
}

fn spawn_parts(add: On<Add, UiDropdown>, mut commands: Commands) {
    let owner = add.entity;
    let caption_box = commands
        .spawn((
            Name::new("Label (content)"),
            EditorOnly,
            Node {
                position_type: PositionType::Absolute,
                top: px(0.0),
                bottom: px(0.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                overflow: Overflow::clip(),
                ..default()
            },
            Pickable::IGNORE,
            ChildOf(owner),
        ))
        .id();
    let caption = commands.spawn((EditorOnly, Text::default(), Pickable::IGNORE, ChildOf(caption_box))).id();
    // A chevron: a square's right and bottom edges, turned 45°.
    let arrow = commands
        .spawn((
            Name::new("Arrow (content)"),
            EditorOnly,
            Node { position_type: PositionType::Absolute, ..default() },
            UiTransform { rotation: Rot2::degrees(45.0), ..default() },
            Pickable::IGNORE,
            ChildOf(owner),
        ))
        .id();
    let list = commands
        .spawn((
            Name::new("Template (content)"),
            EditorOnly,
            Node {
                position_type: PositionType::Absolute,
                top: percent(100.0),
                left: px(0.0),
                right: px(0.0),
                flex_direction: FlexDirection::Column,
                display: Display::None,
                ..default()
            },
            GlobalZIndex(LIST_Z),
            ChildOf(owner),
        ))
        .id();
    commands.entity(owner).insert((UiDropdownParts { caption, arrow, list }, ButtonWidget, Hovered::default()));
}

fn despawn_parts(remove: On<Remove, UiDropdown>, parts: Query<(&UiDropdownParts, Option<&UiDropdownOpen>)>, mut commands: Commands) {
    let Ok((parts, open)) = parts.get(remove.entity) else { return };
    // (Gone already when the owner was despawned with its children.)
    for e in [parts.arrow, parts.list].into_iter().chain(open.map(|o| o.blocker)) {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.try_despawn();
        }
    }
    if let Ok(mut ec) = commands.get_entity(parts.caption) {
        ec.try_despawn();
    }
    if let Ok(mut ec) = commands.get_entity(remove.entity) {
        ec.try_remove::<(UiDropdownParts, UiDropdownOpen, ButtonWidget)>();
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

fn canvas_of(e: Entity, parents: &Query<&ChildOf>, canvases: &Query<&CanvasScale, With<UiCanvas>>) -> Option<Entity> {
    let mut at = Some(e);
    while let Some(x) = at {
        if canvases.contains(x) {
            return Some(x);
        }
        at = parents.get(x).ok().map(|c| c.parent());
    }
    None
}

/// Bring the parts in line with the dropdown when it changed (the
/// Inspector, a pick), when its parts were made, or when a canvas's scale
/// changed. The options are rebuilt then, not per frame.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn sync_dropdowns(
    mut commands: Commands,
    changed: Query<Entity, Or<(Changed<UiDropdown>, Added<UiDropdownParts>)>>,
    rescaled: Query<(), (With<UiCanvas>, Changed<CanvasScale>)>,
    all: Query<Entity, With<UiDropdown>>,
    dropdowns: Query<(&UiDropdown, &UiDropdownParts)>,
    parents: Query<&ChildOf>,
    canvases: Query<&CanvasScale, With<UiCanvas>>,
    mut texts: Query<(&mut Text, &mut TextFont, &mut TextColor)>,
    mut nodes: Query<&mut Node>,
    mut colors: Query<&mut BackgroundColor>,
    mut borders: Query<&mut BorderColor>,
    children: Query<&Children>,
) {
    let dirty: Vec<Entity> = if rescaled.is_empty() { changed.iter().collect() } else { all.iter().collect() };
    for e in dirty {
        let Ok((dd, parts)) = dropdowns.get(e) else { continue };
        let scale = scale_of(e, &parents, &canvases);
        let font = TextFont { font_size: FontSize::Px((dd.font_size * scale).max(1.0)), ..default() };
        if let Ok((mut text, mut tf, mut color)) = texts.get_mut(parts.caption) {
            let shown = dd.options.get(dd.value).cloned().unwrap_or_default();
            if text.0 != shown {
                text.0 = shown;
            }
            tf.set_if_neq(font.clone());
            color.set_if_neq(TextColor(dd.text_color));
        }
        if let Some(caption_box) = parents.get(parts.caption).ok().map(|c| c.parent())
            && let Ok(mut n) = nodes.get_mut(caption_box)
        {
            n.left = px(PADDING * scale);
            n.right = px((PADDING * 2.0 + ARROW) * scale);
        }
        if let Ok(mut n) = nodes.get_mut(parts.arrow) {
            let size = ARROW * 0.7 * scale;
            n.width = px(size);
            n.height = px(size);
            n.right = px((PADDING + ARROW * 0.15) * scale);
            n.top = percent(50.0);
            n.margin.top = px(-size * 0.75);
            n.border = UiRect { right: px(3.0 * scale), bottom: px(3.0 * scale), ..default() };
        }
        match borders.get_mut(parts.arrow) {
            Ok(mut b) => {
                b.set_if_neq(BorderColor::all(dd.text_color));
            }
            Err(_) => {
                commands.entity(parts.arrow).insert(BorderColor::all(dd.text_color));
            }
        }
        match colors.get_mut(parts.list) {
            Ok(mut c) => {
                c.set_if_neq(BackgroundColor(dd.list_color));
            }
            Err(_) => {
                commands.entity(parts.list).insert(BackgroundColor(dd.list_color));
            }
        }
        // The options, rebuilt.
        for item in children.get(parts.list).into_iter().flatten() {
            commands.entity(*item).try_despawn();
        }
        for (index, label) in dd.options.iter().enumerate() {
            let tint = if index == dd.value { dd.item_highlight_color.with_alpha(0.5) } else { Color::NONE };
            commands
                .spawn((
                    EditorOnly,
                    UiDropdownItem { owner: e, index },
                    ButtonWidget,
                    Hovered::default(),
                    Node {
                        height: px(dd.item_height * scale),
                        padding: UiRect::horizontal(px(PADDING * scale)),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::Center,
                        flex_shrink: 0.0,
                        ..default()
                    },
                    BackgroundColor(tint),
                    ChildOf(parts.list),
                ))
                .with_child((Text::new(label.clone()), font.clone(), TextColor(dd.text_color), Pickable::IGNORE));
        }
    }
}

/// An option under the pointer is highlighted (Bevy's `Hovered` changes
/// only when the pointer enters or leaves).
pub(crate) fn highlight_items(
    mut items: Query<(&UiDropdownItem, &Hovered, &mut BackgroundColor), Changed<Hovered>>,
    dropdowns: Query<&UiDropdown>,
) {
    for (item, hovered, mut bg) in &mut items {
        let Ok(dd) = dropdowns.get(item.owner) else { continue };
        let color = if hovered.get() {
            dd.item_highlight_color
        } else if item.index == dd.value {
            dd.item_highlight_color.with_alpha(0.5)
        } else {
            Color::NONE
        };
        bg.set_if_neq(BackgroundColor(color));
    }
}

/// A click on a dropdown opens its list; a click on an option picks it.
#[allow(clippy::too_many_arguments)]
fn on_activate(
    activate: On<Activate>,
    mut commands: Commands,
    mut dropdowns: Query<(&mut UiDropdown, &UiDropdownParts, Option<&UiDropdownOpen>)>,
    items: Query<&UiDropdownItem>,
    parents: Query<&ChildOf>,
    canvases: Query<&CanvasScale, With<UiCanvas>>,
    mut nodes: Query<&mut Node>,
    state: Res<State<SimulationState>>,
    mut events: MessageWriter<UiEvent>,
) {
    if *state.get() == SimulationState::Editing {
        return;
    }
    let e = activate.entity;
    if let Ok(item) = items.get(e) {
        if let Ok((mut dd, parts, open)) = dropdowns.get_mut(item.owner) {
            if dd.value != item.index {
                dd.value = item.index;
                events.write(UiEvent::OptionChosen { entity: item.owner, index: item.index });
            }
            close(&mut commands, item.owner, parts, open, &mut nodes);
        }
        return;
    }
    let Ok((dd, parts, open)) = dropdowns.get(e) else { return };
    if !dd.interactable || open.is_some() || dd.options.is_empty() {
        return;
    }
    let Some(canvas) = canvas_of(e, &parents, &canvases) else { return };
    let blocker = commands
        .spawn((
            Name::new("Blocker (content)"),
            EditorOnly,
            DropdownBlocker { owner: e },
            Node { position_type: PositionType::Absolute, left: px(0.0), right: px(0.0), top: px(0.0), bottom: px(0.0), ..default() },
            BackgroundColor(Color::NONE),
            GlobalZIndex(LIST_Z - 1),
            ChildOf(canvas),
        ))
        .observe(on_blocker_press)
        .id();
    if let Ok(mut n) = nodes.get_mut(parts.list) {
        n.display = Display::Flex;
    }
    commands.entity(e).insert(UiDropdownOpen { blocker });
}

fn on_blocker_press(
    press: On<Pointer<Press>>,
    blockers: Query<&DropdownBlocker>,
    dropdowns: Query<(&UiDropdownParts, Option<&UiDropdownOpen>)>,
    mut nodes: Query<&mut Node>,
    mut commands: Commands,
) {
    if let Ok(b) = blockers.get(press.entity)
        && let Ok((parts, open)) = dropdowns.get(b.owner)
    {
        close(&mut commands, b.owner, parts, open, &mut nodes);
    }
}

fn close(commands: &mut Commands, owner: Entity, parts: &UiDropdownParts, open: Option<&UiDropdownOpen>, nodes: &mut Query<&mut Node>) {
    if let Some(open) = open
        && let Ok(mut ec) = commands.get_entity(open.blocker)
    {
        ec.try_despawn();
    }
    if let Ok(mut n) = nodes.get_mut(parts.list) {
        n.display = Display::None;
    }
    if let Ok(mut ec) = commands.get_entity(owner) {
        ec.try_remove::<UiDropdownOpen>();
    }
}

/// Stop: lists left open while playing close (the blockers aren't scene
/// objects, so Stop's restore doesn't take them).
fn close_all(
    mut commands: Commands,
    blockers: Query<Entity, With<DropdownBlocker>>,
    dropdowns: Query<(Entity, &UiDropdownParts)>,
    mut nodes: Query<&mut Node>,
) {
    for b in &blockers {
        commands.entity(b).try_despawn();
    }
    for (e, parts) in &dropdowns {
        if let Ok(mut n) = nodes.get_mut(parts.list) {
            n.display = Display::None;
        }
        commands.entity(e).try_remove::<UiDropdownOpen>();
    }
}
