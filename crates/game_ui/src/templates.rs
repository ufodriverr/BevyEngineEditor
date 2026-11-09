//! GameObject ▸ UI: ready-made UI objects, as Unity's GameObject ▸ UI menu
//! makes them (a Canvas first when there is none).

use bevy::prelude::*;
use editor_runtime::create_menu::{CreateMenuAppExt, CreateMenuItem};

use crate::canvas::UiCanvas;
use crate::controls::{UiButton, UiSlider, UiToggle};
use crate::graphic::{UiImage, UiText};
use crate::dropdown::UiDropdown;
use crate::input::UiInputField;
use crate::layout::{LayoutKind, UiLayoutGroup, UiPadding};
use crate::rect::{RectTransform, UiAlignment};
use crate::scroll::UiScrollView;
use crate::scrollbar::{UiScrollbar, UiScrollbarDirection};

pub(crate) fn build(app: &mut App) {
    let items: [(&str, &str, fn(&mut World, Option<Entity>) -> Entity); 11] = [
        ("Canvas", "ui_canvas", |w, _| spawn_canvas(w)),
        ("Panel", "ui_panel", panel),
        ("Image", "ui_image", image),
        ("Text", "ui_text", text),
        ("Button", "ui_button", button),
        ("Toggle", "ui_toggle", toggle),
        ("Slider", "ui_slider", slider),
        ("Input Field", "ui_input_field", input_field),
        ("Scrollbar", "ui_scrollbar", scrollbar),
        ("Scroll View", "ui_scroll_view", scroll_view),
        ("Dropdown", "ui_dropdown", dropdown),
    ];
    for (label, kind, spawn) in items {
        app.add_create_menu_item(CreateMenuItem { menu: "UI", label, kind, spawn });
    }
}

fn object(world: &mut World, name: &str, parent: Option<Entity>, bundle: impl Bundle) -> Entity {
    let mut e = world.spawn((Name::new(name.to_string()), Transform::default(), Visibility::default(), bundle));
    if let Some(p) = parent {
        e.insert(ChildOf(p));
    }
    e.id()
}

fn spawn_canvas(world: &mut World) -> Entity {
    object(world, "Canvas", None, UiCanvas::default())
}

/// Where a new UI object goes: under `context` when that is a canvas or
/// inside one, else under the first canvas, else under a new canvas.
fn ui_parent(world: &mut World, context: Option<Entity>) -> Entity {
    let mut at = context;
    while let Some(e) = at {
        if world.get::<UiCanvas>(e).is_some() {
            return context.unwrap_or(e);
        }
        at = world.get::<ChildOf>(e).map(|c| c.parent());
    }
    let mut canvases = world.query_filtered::<Entity, (With<UiCanvas>, Without<ChildOf>)>();
    if let Some(c) = canvases.iter(world).min_by_key(|e| e.index()) {
        return c;
    }
    spawn_canvas(world)
}

const DARK_TEXT: Color = Color::srgb(0.2, 0.2, 0.2);

fn panel(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    object(
        world,
        "Panel",
        Some(parent),
        (RectTransform::stretch(), UiImage { color: Color::srgba(1.0, 1.0, 1.0, 0.39), ..default() }),
    )
}

fn image(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    object(world, "Image", Some(parent), (RectTransform::at(Vec2::splat(0.5), Vec2::splat(200.0)), UiImage::default()))
}

fn text(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    object(world, "Text", Some(parent), (RectTransform::at(Vec2::splat(0.5), Vec2::new(400.0, 100.0)), UiText::default()))
}

fn button(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    let root = object(
        world,
        "Button",
        Some(parent),
        (RectTransform::at(Vec2::splat(0.5), Vec2::new(320.0, 80.0)), UiImage::default(), UiButton::default()),
    );
    object(
        world,
        "Text",
        Some(root),
        (RectTransform::stretch(), UiText { text: "Button".into(), font_size: 32.0, color: DARK_TEXT, ..default() }),
    );
    root
}

/// Anchors at the parent's corners with these pixel insets (Unity's
/// Left / Right / Top / Bottom for a stretched rect).
fn inset(left: f32, right: f32, top: f32, bottom: f32) -> RectTransform {
    let offset_min = Vec2::new(left, bottom);
    let offset_max = Vec2::new(-right, -top);
    let size_delta = offset_max - offset_min;
    RectTransform {
        anchor_min: Vec2::ZERO,
        anchor_max: Vec2::ONE,
        size_delta,
        anchored_position: offset_min + Vec2::splat(0.5) * size_delta,
        ..default()
    }
}

fn toggle(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    let root = object(
        world,
        "Toggle",
        Some(parent),
        (RectTransform::at(Vec2::splat(0.5), Vec2::new(320.0, 60.0)), UiToggle::default()),
    );
    let left_middle = Vec2::new(0.0, 0.5);
    let background = object(
        world,
        "Background",
        Some(root),
        (
            RectTransform { anchor_min: left_middle, anchor_max: left_middle, pivot: left_middle, size_delta: Vec2::splat(48.0), ..default() },
            UiImage::default(),
        ),
    );
    object(
        world,
        "Checkmark",
        Some(background),
        (
            RectTransform::at(Vec2::splat(0.5), Vec2::splat(36.0)),
            UiImage { sprite: crate::CHECKMARK_SPRITE.into(), color: DARK_TEXT, raycast_target: false, ..default() },
        ),
    );
    object(
        world,
        "Label",
        Some(root),
        (inset(64.0, 0.0, 0.0, 0.0), UiText { text: "Toggle".into(), font_size: 32.0, alignment: UiAlignment::MiddleLeft, ..default() }),
    );
    root
}

fn slider(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    let handle = 40.0;
    let root = object(
        world,
        "Slider",
        Some(parent),
        (RectTransform::at(Vec2::splat(0.5), Vec2::new(400.0, handle)), UiSlider::default()),
    );
    let bar = |r: RectTransform| RectTransform { anchor_min: Vec2::new(0.0, 0.25), anchor_max: Vec2::new(1.0, 0.75), ..r };
    object(world, "Background", Some(root), (bar(inset(0.0, 0.0, 0.0, 0.0)), UiImage { color: Color::srgb(0.6, 0.6, 0.6), ..default() }));
    // The fill and the handle travel between half a handle in from each
    // end, as Bevy's slider measures its thumb (Unity's slide areas).
    let fill_area = object(world, "Fill Area", Some(root), bar(inset(handle / 2.0, handle / 2.0, 0.0, 0.0)));
    let mut fill = inset(-handle / 2.0, 0.0, 0.0, 0.0);
    fill.anchor_max.x = 0.5;
    object(world, "Fill", Some(fill_area), (fill, UiImage { color: Color::srgb(0.25, 0.55, 0.95), raycast_target: false, ..default() }));
    let slide_area = object(world, "Handle Slide Area", Some(root), inset(handle / 2.0, handle / 2.0, 0.0, 0.0));
    object(
        world,
        "Handle",
        Some(slide_area),
        (
            RectTransform { anchor_min: Vec2::new(0.5, 0.0), anchor_max: Vec2::new(0.5, 1.0), size_delta: Vec2::new(handle, 0.0), ..default() },
            UiImage::default(),
        ),
    );
    root
}

fn input_field(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    object(
        world,
        "Input Field",
        Some(parent),
        (RectTransform::at(Vec2::splat(0.5), Vec2::new(480.0, 72.0)), UiImage::default(), UiInputField::default()),
    )
}

fn dropdown(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    object(
        world,
        "Dropdown",
        Some(parent),
        (RectTransform::at(Vec2::splat(0.5), Vec2::new(400.0, 64.0)), UiImage::default(), UiDropdown::default()),
    )
}

/// Unity's Scrollbar (twice Unity's pixel sizes, like the other
/// templates): a bar, its Sliding Area inset half a bar's thickness, and a
/// Handle reaching half a thickness past the area's ends.
fn scrollbar_object(world: &mut World, name: &str, parent: Entity, rect: RectTransform, bar: UiScrollbar) -> Entity {
    const THICK: f32 = 40.0;
    let root = object(world, name, Some(parent), (rect, UiImage { color: Color::srgb(0.85, 0.85, 0.85), ..default() }, bar));
    let half = THICK / 2.0;
    let area = object(world, "Sliding Area", Some(root), inset(half, half, half, half));
    object(
        world,
        "Handle",
        Some(area),
        (RectTransform { size_delta: Vec2::splat(THICK), ..RectTransform::stretch() }, UiImage { color: Color::srgb(0.55, 0.55, 0.55), ..default() }),
    );
    root
}

fn scrollbar(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    scrollbar_object(world, "Scrollbar", parent, RectTransform::at(Vec2::splat(0.5), Vec2::new(320.0, 40.0)), UiScrollbar::default())
}

fn scroll_view(world: &mut World, context: Option<Entity>) -> Entity {
    let parent = ui_parent(world, context);
    let root = object(
        world,
        "Scroll View",
        Some(parent),
        (
            RectTransform::at(Vec2::splat(0.5), Vec2::new(600.0, 400.0)),
            UiImage { color: Color::srgba(1.0, 1.0, 1.0, 0.39), ..default() },
            UiScrollView {
                horizontal_scrollbar: "Scrollbar Horizontal".into(),
                vertical_scrollbar: "Scrollbar Vertical".into(),
                ..default()
            },
        ),
    );
    // What scrolls: a column that grows with its children (add yours here).
    object(
        world,
        "Content",
        Some(root),
        (
            RectTransform { size_delta: Vec2::new(0.0, 400.0), ..default() },
            UiLayoutGroup {
                kind: LayoutKind::Vertical,
                padding: UiPadding { left: 12.0, right: 12.0, top: 12.0, bottom: 12.0 },
                spacing: Vec2::splat(12.0),
                child_force_expand: BVec2::new(true, false),
                ..default()
            },
        ),
    );
    // Unity's two scrollbars: shown only while there is something to
    // scroll that way (the view's Visibility), the vertical one taking the
    // right edge, the horizontal one the bottom (short of the corner).
    scrollbar_object(
        world,
        "Scrollbar Horizontal",
        root,
        RectTransform {
            anchor_min: Vec2::ZERO,
            anchor_max: Vec2::new(1.0, 0.0),
            pivot: Vec2::ZERO,
            size_delta: Vec2::new(-40.0, 40.0),
            ..default()
        },
        UiScrollbar { direction: UiScrollbarDirection::LeftToRight, size: 1.0, ..default() },
    );
    scrollbar_object(
        world,
        "Scrollbar Vertical",
        root,
        RectTransform {
            anchor_min: Vec2::new(1.0, 0.0),
            anchor_max: Vec2::ONE,
            pivot: Vec2::ONE,
            size_delta: Vec2::new(40.0, 0.0),
            ..default()
        },
        UiScrollbar { direction: UiScrollbarDirection::BottomToTop, value: 1.0, size: 1.0, ..default() },
    );
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scroll_view_names_its_two_scrollbars() {
        let mut world = World::new();
        let view = scroll_view(&mut world, None);
        let names: Vec<(String, Option<UiScrollbarDirection>)> = world
            .query::<(&Name, &ChildOf, Option<&UiScrollbar>)>()
            .iter(&world)
            .filter(|(_, c, _)| c.parent() == view)
            .map(|(n, _, b)| (n.as_str().to_string(), b.map(|b| b.direction)))
            .collect();
        assert!(names.contains(&("Content".to_string(), None)), "{names:?}");
        assert!(names.contains(&("Scrollbar Vertical".to_string(), Some(UiScrollbarDirection::BottomToTop))), "{names:?}");
        assert!(names.contains(&("Scrollbar Horizontal".to_string(), Some(UiScrollbarDirection::LeftToRight))), "{names:?}");
        let v = world.get::<UiScrollView>(view).expect("a scroll view");
        assert_eq!((v.vertical_scrollbar.as_str(), v.horizontal_scrollbar.as_str()), ("Scrollbar Vertical", "Scrollbar Horizontal"));
    }

    #[test]
    fn inset_gives_unity_offsets() {
        let r = inset(64.0, 10.0, 5.0, 2.0);
        assert_eq!(r.offset_min(), Vec2::new(64.0, 2.0));
        assert_eq!(r.offset_max(), Vec2::new(-10.0, -5.0));
    }
}
