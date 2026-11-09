//! What a UI object shows: [`UiImage`] (a sprite or a coloured rectangle)
//! and [`UiText`].

use bevy::prelude::*;
use bevy::sprite::{BorderRect, SliceScaleMode, TextureSlicer};
use bevy::text::{FontSize, FontSource, LineBreak};
use bevy::ui::{InteractionDisabled, Pressed};
use bevy::picking::hover::Hovered;
use editor_runtime::EditorOnly;

use crate::controls::{UiButton, UiSlider, UiToggle};
use crate::dropdown::UiDropdown;
use crate::input::UiInputField;
use crate::mask::UiMask;
use crate::rect::{RectTransform, UiAlignment};
use crate::scrollbar::UiScrollbar;

/// A sprite or a plain coloured rectangle filling the object's rectangle
/// (Unity's Image). A [`UiButton`] on the same object tints it by state.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiImage {
    /// Image asset, e.g. "ui/panel.png". Empty = a rectangle of `color`.
    #[reflect(@editor_runtime::AssetField::Image)]
    pub sprite: String,
    /// The rectangle's colour, or the sprite's tint.
    pub color: Color,
    /// 9-slice: pixels of the sprite at each edge that keep their size when
    /// it stretches (rounded panels and buttons). 0 = the whole sprite
    /// stretches.
    pub slice_border: f32,
    /// Clicks stop here (and don't reach what is behind it).
    pub raycast_target: bool,
}

impl Default for UiImage {
    fn default() -> Self {
        Self { sprite: String::new(), color: Color::WHITE, slice_border: 0.0, raycast_target: true }
    }
}

/// Text in the object's rectangle (Unity's Text / TextMeshPro).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(RectTransform)]
pub struct UiText {
    pub text: String,
    /// Font asset (.ttf / .otf). Empty = Bevy's default font.
    #[reflect(@editor_runtime::AssetField::Font)]
    pub font: String,
    /// Canvas pixels (scaled with the canvas).
    pub font_size: f32,
    pub color: Color,
    /// Where the text sits in the rectangle.
    pub alignment: UiAlignment,
    /// Wrap at the rectangle's width (off = one line per line break).
    pub wrap: bool,
}

impl Default for UiText {
    fn default() -> Self {
        Self {
            text: "New Text".into(),
            font: String::new(),
            font_size: 36.0,
            color: Color::srgb(0.2, 0.2, 0.2),
            alignment: UiAlignment::MiddleCenter,
            wrap: true,
        }
    }
}

/// Runtime: the text node under a [`UiText`] object (an editor-only child,
/// not saved): the object's own node lines it up per the alignment.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component, Debug)]
pub struct UiTextParts {
    pub content: Entity,
}

/// Runtime marker on a [`UiTextParts`] content node.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component, Debug)]
pub struct UiTextContent {
    pub owner: Entity,
}

/// Runtime: the object's colours must be worked out again (its button state
/// changed). Inserted by the state observers, removed by [`paint`].
#[derive(Component, Default)]
pub(crate) struct Repaint;

pub(crate) fn build(app: &mut App) {
    app.register_type::<UiTextParts>()
        .register_type::<UiTextContent>()
        .add_observer(spawn_text_content)
        .add_observer(despawn_text_content)
        .add_observer(|e: On<Insert, Hovered>, mut c: Commands| repaint(&mut c, e.entity))
        .add_observer(|e: On<Add, Pressed>, mut c: Commands| repaint(&mut c, e.entity))
        .add_observer(|e: On<Remove, Pressed>, mut c: Commands| repaint(&mut c, e.entity))
        .add_observer(|e: On<Add, InteractionDisabled>, mut c: Commands| repaint(&mut c, e.entity))
        .add_observer(|e: On<Remove, InteractionDisabled>, mut c: Commands| repaint(&mut c, e.entity))
        .add_observer(|e: On<Remove, UiMask>, mut c: Commands| repaint(&mut c, e.entity));
}

fn repaint(commands: &mut Commands, e: Entity) {
    if let Ok(mut ec) = commands.get_entity(e) {
        ec.try_insert(Repaint);
    }
}

fn spawn_text_content(add: On<Add, UiText>, mut commands: Commands) {
    let owner = add.entity;
    let content = commands
        .spawn((
            Name::new("Text (content)"),
            EditorOnly,
            UiTextContent { owner },
            Node::default(),
            Text::default(),
            Pickable::IGNORE,
            ChildOf(owner),
        ))
        .id();
    commands.entity(owner).insert(UiTextParts { content });
}

fn despawn_text_content(remove: On<Remove, UiText>, parts: Query<&UiTextParts>, mut commands: Commands) {
    if let Ok(parts) = parts.get(remove.entity) {
        if let Ok(mut ec) = commands.get_entity(parts.content) {
            // Gone already when the owner was despawned with its children.
            ec.try_despawn();
        }
        if let Ok(mut ec) = commands.get_entity(remove.entity) {
            ec.try_remove::<UiTextParts>();
        }
    }
}

/// Write a text's look onto its content node (`scale`: its canvas's).
pub(crate) fn apply_text(
    text: &UiText,
    scale: f32,
    assets: &AssetServer,
    content: (&mut Text, &mut TextFont, &mut TextColor, &mut TextLayout),
) {
    let (t, font, color, layout) = content;
    if t.0 != text.text {
        t.0 = text.text.clone();
    }
    let source = if text.font.trim().is_empty() {
        FontSource::default()
    } else {
        FontSource::Handle(assets.load(text.font.trim().to_string()))
    };
    *font = TextFont { font: source, font_size: FontSize::Px((text.font_size * scale).max(1.0)), ..default() };
    color.0 = text.color;
    let (h, _) = text.alignment.edges();
    *layout = TextLayout {
        justify: match h {
            crate::rect::Edge::Start => Justify::Left,
            crate::rect::Edge::Middle => Justify::Center,
            crate::rect::Edge::End => Justify::Right,
        },
        linebreak: if text.wrap { LineBreak::WordBoundary } else { LineBreak::NoWrap },
    };
}

/// Component-wise product (Unity tints colours this way, in sRGB).
fn tinted(color: Color, tint: Color) -> Color {
    let (a, b) = (color.to_srgba(), tint.to_srgba());
    Color::srgba(a.red * b.red, a.green * b.green, a.blue * b.blue, a.alpha * b.alpha)
}

/// The image's colour and sprite, tinted by its button's state (not drawn
/// under a mask that hides its graphic).
#[allow(clippy::type_complexity)]
pub(crate) fn paint(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut q: Query<
        (
            Entity,
            &UiImage,
            (Option<&UiButton>, Option<&UiMask>),
            Has<Pressed>,
            Option<&Hovered>,
            Has<InteractionDisabled>,
            &mut BackgroundColor,
            Option<&mut ImageNode>,
        ),
        Or<(Changed<UiImage>, Changed<UiButton>, Changed<UiMask>, With<Repaint>)>,
    >,
    marked: Query<Entity, With<Repaint>>,
) {
    for (e, image, (button, mask), pressed, hovered, disabled, mut background, node_image) in &mut q {
        let tint = match button {
            None => Color::WHITE,
            Some(b) if disabled || !b.interactable => b.disabled_color,
            Some(b) if pressed => b.pressed_color,
            Some(b) if hovered.is_some_and(|h| h.0) => b.highlighted_color,
            Some(b) => b.normal_color,
        };
        let color = UiMask::graphic_color(mask, tinted(image.color, tint));
        let sprite = image.sprite.trim();
        if sprite.is_empty() {
            background.set_if_neq(BackgroundColor(color));
            if node_image.is_some() {
                commands.entity(e).remove::<ImageNode>();
            }
            continue;
        }
        background.set_if_neq(BackgroundColor(Color::NONE));
        let mode = if image.slice_border > 0.0 {
            NodeImageMode::Sliced(TextureSlicer {
                border: BorderRect::all(image.slice_border),
                center_scale_mode: SliceScaleMode::Stretch,
                sides_scale_mode: SliceScaleMode::Stretch,
                max_corner_scale: 1.0,
            })
        } else {
            NodeImageMode::Stretch
        };
        let handle: Handle<Image> = assets.load(sprite.to_string());
        match node_image {
            Some(mut n) if n.image == handle => {
                if n.color != color {
                    n.color = color;
                }
                if n.image_mode != mode {
                    n.image_mode = mode;
                }
            }
            _ => {
                commands.entity(e).insert(ImageNode { image: handle, color, image_mode: mode, ..default() });
            }
        }
    }
    for e in &marked {
        commands.entity(e).remove::<Repaint>();
    }
}

/// An image that lost its `UiImage` stops drawing.
pub(crate) fn unpaint(mut removed: RemovedComponents<UiImage>, mut q: Query<&mut BackgroundColor>, mut commands: Commands) {
    for e in removed.read() {
        if let Ok(mut bg) = q.get_mut(e) {
            bg.set_if_neq(BackgroundColor(Color::NONE));
            commands.entity(e).try_remove::<ImageNode>();
        }
    }
}

/// Clicks stop at images marked `raycast_target` and at controls; plain
/// containers and text let them through (as in Unity, where only graphics
/// that are raycast targets are hit).
#[allow(clippy::type_complexity)]
pub(crate) fn sync_pickable(
    mut commands: Commands,
    changed: Query<
        (Entity, Option<&UiImage>, Has<UiButton>, Has<UiToggle>, (Has<UiSlider>, Has<UiScrollbar>), Has<UiInputField>, Has<UiDropdown>),
        (
            With<RectTransform>,
            Or<(
                Added<RectTransform>,
                Changed<UiImage>,
                Added<UiButton>,
                Added<UiToggle>,
                Added<UiSlider>,
                Added<UiScrollbar>,
                Added<UiInputField>,
                Added<UiDropdown>,
            )>,
        ),
    >,
    mut removed_image: RemovedComponents<UiImage>,
    mut removed_button: RemovedComponents<UiButton>,
    mut removed_toggle: RemovedComponents<UiToggle>,
    mut removed_slider: RemovedComponents<UiSlider>,
    mut removed_scrollbar: RemovedComponents<UiScrollbar>,
    mut removed_input: RemovedComponents<UiInputField>,
    mut removed_dropdown: RemovedComponents<UiDropdown>,
    all: Query<
        (Entity, Option<&UiImage>, Has<UiButton>, Has<UiToggle>, (Has<UiSlider>, Has<UiScrollbar>), Has<UiInputField>, Has<UiDropdown>),
        With<RectTransform>,
    >,
) {
    let removed: Vec<Entity> = removed_image
        .read()
        .chain(removed_button.read())
        .chain(removed_toggle.read())
        .chain(removed_slider.read())
        .chain(removed_scrollbar.read())
        .chain(removed_input.read())
        .chain(removed_dropdown.read())
        .collect();
    for (e, image, button, toggle, (slider, scrollbar), input, dropdown) in changed.iter().chain(all.iter_many(removed)) {
        let blocks = button || toggle || slider || scrollbar || input || dropdown || image.is_some_and(|i| i.raycast_target);
        commands.entity(e).try_insert(if blocks { Pickable::default() } else { Pickable::IGNORE });
    }
}
