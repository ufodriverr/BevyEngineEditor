//! Unity-like UI (uGUI) for editor scenes, on top of Bevy UI and its
//! headless widgets. Design: `docs/UI_SYSTEM.md`.
//!
//! A UI is ordinary scene objects carrying plain data components, saved in
//! scene files like any other: a root object with a [`UiCanvas`], and under
//! it objects with a [`RectTransform`] plus what they show or do
//! ([`UiImage`], [`UiText`], [`UiButton`], [`UiToggle`], [`UiSlider`],
//! [`UiLayoutGroup`]). This crate puts the Bevy UI pieces (`Node`,
//! `ImageNode`, text, widgets) on the same entities, so the Hierarchy is the
//! UI's hierarchy, and keeps them in step with the data:
//!
//! - [`canvas`]: the canvas fills its game camera's view and works out its
//!   scale (Canvas Scaler).
//! - [`rect`]: RectTransform anchors / pivot / offsets → a Bevy `Node`
//!   (absolute insets plus margins add up like Unity's anchors plus
//!   offsets), all pixel values times the canvas scale.
//! - [`graphic`]: images (sprite, 9-slice, colour tinted by a button's
//!   state) and text (a runtime child lines it up in the rectangle).
//! - [`controls`]: buttons, toggles, sliders on `bevy_ui_widgets`; while
//!   playing they send [`UiEvent`]s.
//! - [`input`]: input fields on Bevy's `EditableText`.
//! - [`scroll`]: scroll views (wheel and drag).
//! - [`dropdown`]: dropdowns (a list that opens over everything).
//! - [`events`]: their `on_click` / `on_value_changed` lists (Unity's
//!   UnityEvent): call a script function, show / hide, load a scene.
//!
//! GameObject ▸ UI (and `editor.spawn` kinds `ui_canvas`, `ui_button`…)
//! make ready-made objects ([`templates`]).
//!
//! The same scene file shows the same UI in the editor's Game view (while
//! editing too) and in the built game.

pub mod canvas;
pub mod controls;
pub mod events;
pub mod dropdown;
pub mod graphic;
pub mod input;
pub mod navigation;
pub mod layout;
pub mod rect;
pub mod scroll;
mod sync;
mod templates;

use bevy::camera::CameraUpdateSystems;
use bevy::prelude::*;
use bevy::ui::UiSystems;
use editor_runtime::scene::SceneAppExt;

pub use canvas::{CanvasScale, CanvasScaleMode, UiCanvas};
pub use controls::{UiButton, UiEvent, UiSlider, UiToggle};
pub use events::{UiAction, UiActionKind, UiCall, UiValue};
pub use graphic::{UiImage, UiText, UiTextContent, UiTextParts};
pub use dropdown::UiDropdown;
pub use input::{InputContentType, UiInputField};
pub use layout::{LayoutKind, UiLayoutGroup, UiPadding};
pub use navigation::{NavHold, UiNavigation, UiNavigationMode};
pub use rect::{RectTransform, UiAlignment};
pub use scroll::UiScrollView;

/// Where the UI systems run in `PostUpdate`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameUiSystems {
    /// Canvases find their camera (before Bevy UI reads the targets).
    Canvas,
    /// Scales, nodes, text, images and controls (after Bevy UI knows each
    /// canvas's target size, before it measures text and lays out).
    Sync,
    /// `Update`: the controls' event lists run (what they send as
    /// [`UiCall`]s goes to scripts after this).
    Events,
}

/// Unity's built-in Checkmark sprite (a white tick, tinted by the image's
/// color): Toggles made with GameObject > UI > Toggle use it.
pub const CHECKMARK_SPRITE: &str = "embedded://editor_game_ui/checkmark.png";

pub struct GameUiPlugin;

impl Plugin for GameUiPlugin {
    fn build(&self, app: &mut App) {
        const CATEGORY: &str = "UI";
        bevy::asset::embedded_asset!(app, "checkmark.png");
        app.register_scene_component::<UiCanvas>(CATEGORY)
            .register_scene_component::<RectTransform>(CATEGORY)
            .register_scene_component::<UiImage>(CATEGORY)
            .register_scene_component::<UiText>(CATEGORY)
            .register_scene_component::<UiButton>(CATEGORY)
            .register_scene_component::<UiToggle>(CATEGORY)
            .register_scene_component::<UiSlider>(CATEGORY)
            .register_scene_component::<UiInputField>(CATEGORY)
            .register_scene_component::<UiScrollView>(CATEGORY)
            .register_scene_component::<UiDropdown>(CATEGORY)
            .register_scene_component::<UiLayoutGroup>(CATEGORY)
            .register_scene_component::<UiNavigation>(CATEGORY)
            .register_type::<UiNavigationMode>()
            .register_type::<CanvasScale>()
            .register_type::<UiAction>()
            .register_type::<UiActionKind>()
            .add_message::<UiCall>()
            // The runtime's RectTransform doesn't know Bevy UI; a UI object
            // is a Bevy UI node.
            .register_required_components::<RectTransform, Node>();
        graphic::build(app);
        controls::build(app);
        input::build(app);
        scroll::build(app);
        dropdown::build(app);
        navigation::build(app);
        templates::build(app);
        app.configure_sets(
            PostUpdate,
            (
                GameUiSystems::Canvas.after(CameraUpdateSystems).before(UiSystems::Prepare),
                GameUiSystems::Sync.after(UiSystems::Propagate).before(UiSystems::Content),
            ),
        )
        .add_systems(
            PostUpdate,
            (sync::ghost_ui_prefab_instances, canvas::sync_canvases).chain().in_set(GameUiSystems::Canvas),
        )
        .add_systems(
            PostUpdate,
            (
                canvas::update_canvas_scale,
                controls::sync_controls,
                sync::sync_nodes,
                input::sync_inputs,
                dropdown::sync_dropdowns,
                dropdown::highlight_items,
                graphic::sync_pickable,
                graphic::paint,
                graphic::unpaint,
            )
                .chain()
                .in_set(GameUiSystems::Sync),
        )
        .add_systems(PostUpdate, sync::pivot_transforms.in_set(UiSystems::PostLayout))
        .add_systems(
            Update,
            (navigation::navigate_ui, input::read_inputs, events::run_event_lists).chain().in_set(GameUiSystems::Events),
        );
    }
}
