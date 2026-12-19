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
//! - [`scroll`]: scroll views (wheel and drag, Unity's movement types and
//!   inertia) and [`scrollbar`]: scrollbars (theirs or on their own).
//! - [`mask`]: masks (clip what is under an object to its rectangle).
//! - [`world_canvas`]: world-space canvases (UI on a rectangle in 3D,
//!   clickable through a virtual pointer).
//! - [`dropdown`]: dropdowns (a list that opens over everything).
//! - [`events`]: their `on_click` / `on_value_changed` lists (Unity's
//!   UnityEvent): call a script function, show / hide, load a scene; and
//!   each control event as a typed entity event on the control
//!   ([`UiClicked`], [`UiValueChanged`], [`UiEndEdit`]) for Rust observers.
//! - [`callbacks`]: Rust functions marked `#[ui_callback]` that the lists
//!   call by name.
//!
//! GameObject ▸ UI (and `editor.spawn` kinds `ui_canvas`, `ui_button`…)
//! make ready-made objects ([`templates`]).
//!
//! The same scene file shows the same UI in the editor's Game view (while
//! editing too) and in the built game.

pub mod callbacks;
pub mod canvas;
pub mod controls;
pub mod events;
pub mod dropdown;
pub mod graphic;
pub mod input;
pub mod navigation;
pub mod layout;
pub mod mask;
pub mod rect;
pub mod scroll;
pub mod scrollbar;
mod sync;
mod templates;
pub mod world_canvas;

use bevy::camera::CameraUpdateSystems;
use bevy::prelude::*;
use bevy::ui::UiSystems;
use editor_runtime::scene::SceneAppExt;

pub use callbacks::{UiCallArgs, UiCallbackAppExt, UiCallbackId, UiCallbacks};
pub use canvas::{CanvasRenderMode, CanvasScale, CanvasScaleMode, UiCanvas};
pub use controls::{UiButton, UiEvent, UiSlider, UiToggle};
pub use events::{UiAction, UiActionKind, UiCall, UiClicked, UiEndEdit, UiValue, UiValueChanged};
pub use graphic::{UiImage, UiText, UiTextContent, UiTextParts};
pub use dropdown::UiDropdown;
pub use input::{InputContentType, UiInputField};
pub use layout::{LayoutKind, UiLayoutGroup, UiPadding};
pub use mask::UiMask;
pub use navigation::{NavHold, UiNavigation, UiNavigationMode};
pub use rect::{RectTransform, UiAlignment};
pub use scroll::{UiMovementType, UiScrollState, UiScrollView, UiScrollbarVisibility};
pub use scrollbar::{UiScrollbar, UiScrollbarDirection};

/// Where the UI systems run in `PostUpdate`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameUiSystems {
    /// Canvases find their camera (before Bevy UI reads the targets).
    Canvas,
    /// Scales, nodes, text, images and controls (after Bevy UI knows each
    /// canvas's target size, before it measures text and lays out).
    Sync,
    /// `Update`: the controls' event lists run, their typed events are
    /// triggered and the `#[ui_callback]`s they name run (what they send as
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
            .register_scene_component::<UiScrollbar>(CATEGORY)
            .register_scene_component::<UiMask>(CATEGORY)
            .register_scene_component::<UiDropdown>(CATEGORY)
            .register_scene_component::<UiLayoutGroup>(CATEGORY)
            .register_scene_component::<UiNavigation>(CATEGORY)
            .register_type::<UiNavigationMode>()
            .register_type::<CanvasRenderMode>()
            .register_type::<UiMovementType>()
            .register_type::<UiScrollbarVisibility>()
            .register_type::<UiScrollbarDirection>()
            .register_type::<CanvasScale>()
            .register_type::<UiAction>()
            .register_type::<UiActionKind>()
            .add_message::<UiCall>()
            .init_resource::<UiCallbacks>()
            // The runtime's RectTransform doesn't know Bevy UI; a UI object
            // is a Bevy UI node.
            .register_required_components::<RectTransform, Node>();
        // Game code fills it by name (`#[ui_callback]`): a reloaded game
        // library must not find the functions of the one it replaces.
        editor_runtime::game_code::GameRegistryAppExt::register_game_registry::<UiCallbacks>(app);
        graphic::build(app);
        controls::build(app);
        input::build(app);
        scroll::build(app);
        scrollbar::build(app);
        world_canvas::build(app);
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
            (sync::ghost_ui_prefab_instances, world_canvas::sync_world_canvases, canvas::sync_canvases)
                .chain()
                .in_set(GameUiSystems::Canvas),
        )
        .add_systems(
            PostUpdate,
            (
                canvas::update_canvas_scale,
                controls::sync_controls,
                scroll::scroll_by_scrollbars,
                scroll::move_scroll_views,
                scroll::sync_scroll_bars,
                scrollbar::sync_scrollbars,
                sync::sync_nodes,
                scroll::apply_scroll_offsets,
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
            (
                navigation::navigate_ui,
                input::read_inputs,
                events::run_event_lists,
                events::trigger_control_events,
                callbacks::run_ui_callbacks,
            )
                .chain()
                .in_set(GameUiSystems::Events),
        );
    }
}
