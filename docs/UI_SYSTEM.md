# UI system (roadmap M1): design

Unity-like UI (uGUI) on top of Bevy UI (`bevy_ui`) and Bevy's headless
widgets (`bevy_ui_widgets`: button, checkbox, radio, slider, text input,
scroll area, menu, popover), edited visually in the editor. The owner's
reason: "making UI via code is a huge pain".

Status: phases 1 and 2 done (the runtime components, GameObject ▸ UI and
the Inspector's Rect Transform card, see COMPONENTS.md "UI objects") and
phase 3's editing in the Game view (select, move with every selected
object, resize, rotate, move the pivot; snapping to the parent's and
siblings' edges and centres; canvas outlines; Visualize navigation
arrows), event lists (phase 4), Input Field, Scroll View (Unity's Scroll
Rect: movement types, inertia, scrollbars), Scrollbar, Mask, Dropdown,
keyboard / gamepad navigation and world-space canvases. `RectTransform`,
`CanvasScale`, `WorldSpaceCanvas` and the navigation arrows (`UiNavArrows`)
are plain data in `editor_runtime::ui_rect` (the editor's card and Game
view tools use them);
everything that builds Bevy UI is in `crates/game_ui`. The
HUD components (`HudText`, `HudBar`, `HudImage`, `HudHitMarker`, and
`FloatingText` damage numbers, see COMPONENTS.md) stay as the quick way to
show a value on screen; the UI
system is for menus, panels and real interfaces.

## What is saved: plain data, like every scene component

Scene components are plain data; the engine builds the runtime pieces from
them (meshes, materials, HUD nodes work the same way). The UI objects are
ordinary scene objects (Hierarchy, prefabs, undo, the API) carrying:

| Component | Unity | Fields |
|---|---|---|
| `UiCanvas` | Canvas + Canvas Scaler | render mode (ScreenSpace / WorldSpace), reference resolution, scale mode (constant pixels / scale with screen, match width-height), game camera (by name; empty = the primary), sort order; World Space: size (canvas pixels) and pixels per unit |
| `RectTransform` | RectTransform | anchor min / max (0..1 of the parent, y up), pivot, anchored position, size delta |
| `UiImage` | Image | sprite (an image asset, object field), color, 9-slice border, raycast target |
| `UiText` | Text (TMP) | text, font (asset), size, color, alignment (9 ways), wrapping |
| `UiButton` | Button | interactable, colors (normal / highlighted / pressed / disabled), On Click |
| `UiToggle` | Toggle | is on, On Value Changed |
| `UiSlider` | Slider | min, max, value, whole numbers, direction, On Value Changed |
| `UiInputField` | Input Field | text, placeholder, character limit, content type, On End Edit |
| `UiScrollView` | Scroll Rect | horizontal, vertical, movement type (Unrestricted / Elastic / Clamped), elasticity, inertia, deceleration rate, scroll sensitivity, horizontal / vertical scrollbar (by name) with visibility (Permanent / AutoHide / AutoHideAndExpandViewport) and spacing |
| `UiScrollbar` | Scrollbar | direction, value, size, number of steps, handle (by name), On Value Changed |
| `UiMask` | Mask / RectMask2D | show mask graphic |
| `UiDropdown` | Dropdown | options, value, On Value Changed |
| `UiLayoutGroup` | Horizontal / Vertical / Grid Layout Group | kind, spacing, padding, child alignment, cell size (grid) |
| `UiNavigation` | Selectable ▸ Navigation | mode (Automatic, Horizontal, Vertical, None, Explicit), select on up / down / left / right |

Events without code: `On Click` and friends are lists of actions edited in
the Inspector, each a target object (an object field) and an action: call a
script function, set active, load a scene, send a message. Scripts also get
`on_click`, `on_value_changed`, `on_end_edit` callbacks.

The Inspector draws each entry like Unity's UnityEvent row: the action and
its function (or scene) on one line, the target object under it (stacked
when the Inspector is narrow). The function is a dropdown of the target's
script (`fn` lines of its `.rhai`, read when the pointer comes onto it, so a
script edited meanwhile is current), with No Function to clear it and a red
line when the saved name is no longer in the script. A struct gets this row
with `#[reflect(@editor_runtime::asset_field::InspectorLayout::EventAction)]`
and the fields `target`, `action`, `function`
(`AssetField::ScriptFunction`) and `scene`; `ui/object_field.rs` draws it.
The dropdown also lists the project's Rust `#[ui_callback]` functions
(marked "(Rust)"), whatever the target object.

### From Rust

Two ways, both from the same control events (`UiEvent`, nothing is
detected twice):

**A function the lists call by name**: `#[ui_callback]` (Unity's method
picked in a UnityEvent). It is a Bevy system whose first parameter is
`In<UiCallArgs>`: the control (`control`), the object the entry names
(`target`; the control when empty) and the control's value (`value`,
with `is_on()`, `number()`, `text()`, `index()`). It is registered as a
one-shot system at start-up, shows in the function dropdown, and runs
right after the lists (`GameUiSystems::Events`) when an entry names it.
The same entry still calls the target's Rhai function of that name.

```rust
use engine::prelude::*;

#[ui_callback]
fn volume_changed(call: In<UiCallArgs>, mut mixer: Mixer) {
    if let Some(v) = call.number() {
        mixer.set("MusicVolume", gain_to_db(v));
    }
}
```

An entry naming a function that neither a `#[ui_callback]` nor the
target's Rhai script has is an error naming the control, the object and
the project's callbacks, once.

**Observers on the controls**: every control event is also an entity
event on the control: `UiClicked` (a button), `UiValueChanged { value }`
(a toggle's `Bool`, a slider's or scrollbar's `Number`, an input field's
typed `Text`, a dropdown's `Int`) and `UiEndEdit { text }` (an input field
done). Check the control's name or a marker component:

```rust
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct QuitButton;

#[observer]
fn quit(click: On<UiClicked>, quit_buttons: Query<(), With<QuitButton>>, mut exit: MessageWriter<AppExit>) {
    if quit_buttons.contains(click.entity) {
        exit.write(AppExit::Success);
    }
}
```

**Fullscreen** (Unity's `Screen.fullScreen`): send a `FullscreenRequest`
(`MessageWriter<FullscreenRequest>`, `FullscreenRequest::new(on)`). The
built game switches its window; the editor maximizes the Game view, and
Stop restores the layout (what Rhai's `set_fullscreen` does: it sends the
same request). Whether it is fullscreen now: the `Window`'s `mode`.

```rust
#[ui_callback]
fn fullscreen_changed(call: In<UiCallArgs>, mut screen: MessageWriter<FullscreenRequest>) {
    if let Some(on) = call.is_on() {
        screen.write(FullscreenRequest::new(on));
    }
}
```

## How it becomes Bevy UI

Sync systems react to the components being added or changed (explicit
change events, no polling) and put the Bevy UI pieces on the same entity, so
the Hierarchy is the UI hierarchy:

- `UiCanvas` → a root `Node` filling the target camera's viewport,
  `UiTargetCamera` (the named game camera), scaling for the canvas.
- `RectTransform` → `Node` with `position_type: Absolute`, mapped exactly
  without per-frame layout code (Bevy UI has no `calc()`, but insets plus
  margins add up the same way Unity's anchors plus offsets do):
  - stretched axis (anchor min ≠ max): `left = anchor_min.x %`,
    `right = (1 - anchor_max.x) %`, margins = the pixel offsets;
  - fixed axis (anchor min = max): `left = anchor.x %`, `width = size px`,
    `margin.left = anchored position - pivot × size`;
  - vertical the same with `bottom` / `top` (Unity's y points up).
- A child of a `UiLayoutGroup` is placed by the group: the group's node gets
  flex (horizontal / vertical) or grid layout, the child is `Relative`
  with its size as the preferred size.
- `UiImage` → `ImageNode` (sprite, 9-slice) or `BackgroundColor`.
- `UiText` → `Text`, `TextFont`, `TextColor`, `TextLayout`.
- `UiButton` / `UiToggle` / `UiSlider` / `UiInputField` / `UiDropdown` →
  the matching `bevy_ui_widgets` widget plus its look, and `Interaction`
  for the colour states.
- `UiScrollView` → a clipping column whose content children are moved by
  the runtime `UiScrollState` (their `left` / `top`, as Unity moves the
  Content's RectTransform); `UiScrollbar` → its handle's anchors along the
  bar; `UiMask` → `Overflow::clip` (clicks respect the clip too).

## Scroll views and scrollbars (game_ui/src/scroll.rs, scrollbar.rs)

Unity's Scroll Rect. While playing the mouse wheel (times Scroll
Sensitivity) and dragging the content scroll it. Movement Type: Clamped
stops at the ends; Elastic lets a drag pull past them with Unity's rubber
band (`rubber`) and springs back when let go (Unity's SmoothDamp, about
Elasticity seconds); Unrestricted leaves the content where it is. With
Inertia a let-go drag coasts on, its speed times Deceleration Rate each
second. The state is one explicit enum (`ScrollMotion`: Resting, Dragging,
Moving); input events change it, and only a Moving or Dragging view is
stepped each frame (until it settles).

A view names its scrollbars (`horizontal_scrollbar`, `vertical_scrollbar`;
GameObject ▸ UI ▸ Scroll View makes both, under the view). The view sets a
bar's `size` (how much of the content shows) and `value` (Unity's
normalized position: vertical 1 = top) when it scrolls, resizes or its
content changes; a bar the user moves (dragging the handle, a press on the
track pages one handle length, keys along it) scrolls the view (the bar's
own `UiEvent::ValueChanged`, which also runs its `on_value_changed` list
and scripts' `on_value_changed(value)`). Visibility: Permanent always
shows it; Auto Hide shows it only while there is something to scroll;
Auto Hide And Expand Viewport also gives its room (thickness + spacing) to
the content while hidden. Scrollbars under a view keep their own anchors
and don't scroll with the content (`IgnoreScroll`).

GameObject ▸ UI ▸ Scrollbar makes a bar on its own (a Sliding Area with a
Handle, Unity's layout).

## World-space canvases (game_ui/src/world_canvas.rs)

`UiCanvas.render_mode = WorldSpace` puts the canvas in the 3D world
(Unity's World Space): a health bar over a character, a screen on a wall.
The canvas object's Transform places it (it can be a child of any
object); `world_size` is its size in canvas pixels and `pixels_per_unit`
how many make one world unit (800 x 600 at 100 = 8 x 6 units, facing the
object's +Z). Bevy's way (its `render_ui_to_texture` example): the
canvas's UI is drawn by its own camera (an editor-only child, `Camera2d`
on render layer 27, before the game cameras) into a texture shown on an
unlit rectangle (another editor-only child). The Canvas Scaler doesn't
apply (canvas pixels are texture pixels).

Clicks: while playing, the mouse's ray from the game camera (Bevy's
`RayMap`) is tested against each world-space canvas from the front (the
nearest hit wins; Unity's Graphic Raycaster ignores reversed graphics),
and a virtual pointer (`WORLD_POINTER`) moves to the texture pixel under
it; mouse buttons and the wheel go to it, so buttons, toggles, sliders,
scrollbars and scroll views on the canvas work as on screen, in the Game
view and through `editor.ui_click` (synthetic input reaches the same
messages). When the ray leaves the canvases the pointer is parked just off
the texture so hovered controls see it leave (`WorldPointer`, one enum).
What the ray passes through first (a wall in front) doesn't block it.

In the editor the canvas is a rectangle in the Scene view: a click on it
selects the canvas, and the transform gizmo moves, turns and scales it.
Its UI objects aren't on the Game view's picture, so Game view UI editing
leaves them out (edit them in the Inspector); `editor.ui_layout` reports
them with `world_canvas` and the box where the game camera shows them.

Runtime pieces are not saved (the scene allow-list keeps only the data
components), so files stay small and readable, and the same file runs in the
built game.

## Keyboard and gamepad navigation (game_ui/src/navigation.rs)

Unity's EventSystem, driven by the project's UI input actions. A Button,
Toggle, Slider, Dropdown or Input Field is a navigation target (Bevy's
`AutoDirectionalNavigation`) while it is interactable and its navigation
isn't None (kept in step when the control or its `UiNavigation` changes),
so **Navigate** moves the focus to the nearest enabled control that way on
screen (the first press, with nothing focused, picks the top-left one; a
focused control that gets disabled passes the focus on the same way).
Holding a direction repeats the step after 0.5 s, then every 0.1 s
(Unity's move repeat, in real time so a paused game's menu still moves).
A `UiNavigation` component on a control sets Unity's Navigation mode:
Automatic (the default), Horizontal or Vertical (only those ways), None
(the focus neither leaves nor reaches it; a click still selects it) and
Explicit (Select On Up / Down / Left / Right name the controls to move to). Where a direction goes is one function
(`navigation::nav_target`: the mode, Bevy's manual edges, then Bevy's
best-scored control that way on the same camera); the navigation and the
Visualize arrows (`UiNavArrows`, recomputed when a control moves or
changes) both use it, so the arrows show what the keys do. A Scrollbar is
a control too: the keys along it step its value (a step, or a tenth). **Submit** (gamepad South) and Enter / Space press
the focused control; a focused slider takes left / right as a step (1 for
whole numbers, else a tenth of the range); Enter on an input field starts
typing and **Cancel** (Esc, gamepad East) ends it. Opening a dropdown from
the keyboard puts the focus on its chosen option, up / down walk the list,
Submit picks, Cancel closes it, and the dropdown gets the focus back: both
from the list's own open / close (the `UiDropdownOpen` component added and
removed), not by watching the focus each frame. The focused control has a
yellow outline (Unity's Selected state) while focus came from keys or a
gamepad; Stop clears the focus. In the editor, Esc also hands the keyboard
back from the Game view (click the game to give it back), so the gamepad's
Cancel is the one to test with there.

## UI prefabs (a menu screen as a prefab)

A UI object (a panel, a whole menu, or a Canvas with everything in it) is
made a prefab like any object (drag it to the Assets panel, or
`editor.create_prefab`). A prefab instance is an object whose children are
the file's objects; for UI that object would break the layout (Bevy UI lays
out a node only under another node), so an instance that holds UI is a
Bevy `GhostNode` (the `ghost_nodes` feature, enabled by game_ui): UI
layout looks through it. A menu prefab lays out in the canvas its instance
sits under, a prefab that is a whole Canvas is a UI root, and 3D prefabs
are unchanged (`sync::ghost_ui_prefab_instances`, when a UI node arrives
under an instance).

Screens switched by scripts (Unity's Instantiate + SetParent / SetActive):

```rhai
let pause = instantiate("prefabs/PauseMenu.scn.ron");
pause.parent = find("Canvas");   // under the canvas, in the frame it was made
pause.visible = false;           // hide / show it later
destroy(pause);                  // or remove it
```

## Editing it (editor crate)

- GameObject ▸ UI ▸ Canvas, Panel, Text, Image, Button, Toggle, Slider,
  Input Field, Scrollbar, Scroll View, Dropdown (a Canvas is created first
  when there is none, as in Unity).
- Inspector: a Rect Transform card instead of Transform for UI objects, with
  Unity's anchor presets (the 4×4 grid; Shift sets the pivot, Alt the
  position too).
- Editing in the Game view, where the UI renders at the game's resolution:
  click selects the topmost UI object under the pointer, drag moves it
  (and every other selected UI object; one under another selected one
  moves with it), eight handles resize it along its own sides (the Rect
  tool, T), just outside a corner turns it around its pivot (Shift: 15
  degree steps), the pivot's blue circle moves the pivot (the rectangle
  stays; it snaps to the edges and the middle; with the Scene bar's handle
  position on Pivot, as Unity's), snapping to the parent's
  edges and centre and to siblings. Each canvas shows its outline. While
  editing, widgets don't react; in Play they do.
- The Game view bar's **Visualize** toggle (Unity's Navigation ▸
  Visualize) draws yellow arrows from each control to where Up / Down /
  Left / Right move the focus, editing or playing (and over the Scene
  view's UI frame).
- `editor.ui_layout` for an LLM: every UI object's rectangle in Game view
  pixels, so a layout can be checked without a screenshot, each control's
  `navigation` (the arrows' targets), `world_canvas` for UI on a
  world-space canvas; `visualize_navigation` turns the arrows on or off.

## Phases

1. Runtime: the data components, the sync to Bevy UI, Canvas scaling,
   Image / Text / Button / Toggle / Slider / Input Field / Scroll View /
   Dropdown, layout groups; tests for the anchor mapping.
2. Editor: the UI menu, the Rect Transform card with anchor presets, UI
   objects without a 3D gizmo.
3. Editor: selecting, moving and resizing UI in the Game view, snapping.
4. Events: On Click lists in the Inspector, script callbacks, UI prefabs,
   fonts as assets, a style asset.
5. Keyboard / gamepad navigation (done: move repeat, skipping
   non-interactable controls, Unity's Navigation modes, Visualize arrows).
6. Scrollbars, Scroll Rect movement (Elastic / Clamped / Unrestricted,
   inertia), masks, world-space canvases, rotating and pivot editing in
   the Game view (done). Not yet: Unity's Content Size Fitter / Aspect
   Ratio Fitter components, text overflow modes, Toggle Groups, Screen
   Space - Camera's plane distance (a named camera draws on top, as
   Overlay), scrolling a focused control into view, a wall in front of a
   world-space canvas blocking its clicks, editing a world-space canvas's
   objects with the Game view's handles.
