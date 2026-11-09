# UI system (roadmap M1): design

Unity-like UI (uGUI) on top of Bevy UI (`bevy_ui`) and Bevy's headless
widgets (`bevy_ui_widgets`: button, checkbox, radio, slider, text input,
scroll area, menu, popover), edited visually in the editor. The owner's
reason: "making UI via code is a huge pain".

Status: phases 1 and 2 done (the runtime components, GameObject ▸ UI and
the Inspector's Rect Transform card, see COMPONENTS.md "UI objects") and
phase 3's editing in the Game view (select, move, resize; snapping to the
parent's and siblings' edges and centres), event lists (phase 4), Input
Field, Scroll View and Dropdown; next: scrollbars, a world-space canvas, UI
keyboard / gamepad navigation. `RectTransform` and `CanvasScale` are plain data in
`editor_runtime::ui_rect` (the editor's card and Game view tools use them);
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
| `UiCanvas` | Canvas + Canvas Scaler | reference resolution, scale mode (constant pixels / scale with screen, match width-height), game camera (by name; empty = the primary), sort order |
| `RectTransform` | RectTransform | anchor min / max (0..1 of the parent, y up), pivot, anchored position, size delta |
| `UiImage` | Image | sprite (an image asset, object field), color, 9-slice border, raycast target |
| `UiText` | Text (TMP) | text, font (asset), size, color, alignment (9 ways), wrapping |
| `UiButton` | Button | interactable, colors (normal / highlighted / pressed / disabled), On Click |
| `UiToggle` | Toggle | is on, On Value Changed |
| `UiSlider` | Slider | min, max, value, whole numbers, direction, On Value Changed |
| `UiInputField` | Input Field | text, placeholder, character limit, content type, On End Edit |
| `UiScrollView` | Scroll Rect | horizontal, vertical |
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
- `UiButton` / `UiToggle` / `UiSlider` / `UiInputField` / `UiScrollView` /
  `UiDropdown` → the matching `bevy_ui_widgets` widget plus its look, and
  `Interaction` for the colour states.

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
Explicit (Select On Up / Down / Left / Right name the controls to move to). **Submit** (gamepad South) and Enter / Space press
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
  Input Field, Scroll View, Dropdown (a Canvas is created first when there
  is none, as in Unity).
- Inspector: a Rect Transform card instead of Transform for UI objects, with
  Unity's anchor presets (the 4×4 grid; Shift sets the pivot, Alt the
  position too).
- Editing in the Game view, where the UI renders at the game's resolution:
  click selects the topmost UI object under the pointer, drag moves it,
  eight handles resize it (the Rect tool, T), snapping to the parent's edges
  and centre and to siblings. While editing, widgets don't react; in Play
  they do.
- `editor.ui_layout` for an LLM: every UI object's rectangle in Game view
  pixels, so a layout can be checked without a screenshot.

## Phases

1. Runtime: the data components, the sync to Bevy UI, Canvas scaling,
   Image / Text / Button / Toggle / Slider / Input Field / Scroll View /
   Dropdown, layout groups; tests for the anchor mapping.
2. Editor: the UI menu, the Rect Transform card with anchor presets, UI
   objects without a 3D gizmo.
3. Editor: selecting, moving and resizing UI in the Game view, snapping.
4. Events: On Click lists in the Inspector, script callbacks, UI prefabs,
   fonts as assets, a style asset.
5. Keyboard / gamepad navigation (done); to do: holding a direction
   repeats (Unity's move repeat delay / rate), skipping non-interactable
   controls, explicit per-control neighbours (Unity's Navigation: Explicit).
