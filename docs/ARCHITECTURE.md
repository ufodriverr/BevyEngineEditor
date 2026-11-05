# Architecture

Bevy Engine Editor is a Unity-like editor for **Bevy 0.19.1** built with egui
(`bevy_egui` 0.40, `egui_dock` 0.19, `bevy-inspector-egui` 0.37,
`transform-gizmo-egui` 0.9). It runs in two modes:

| Mode | How | What it does |
|------|-----|--------------|
| **Standalone** | `bevy-editor --project <dir>` | Unity-style scene authoring for a project folder: hierarchy, inspector, gizmos, assets, play mode, undo, build. |
| **Attached** | `app.add_plugins(editor::EditorPlugin::attached())` in any Bevy 0.19 game | Opens a second window with the editor UI over the game's live world: hierarchy, inspector, systems, resources, free camera, pause/step. |

In both modes the editor serves a JSON-RPC API (Bevy Remote Protocol + `editor.*`
methods) on `http://127.0.0.1:15702`, so an LLM can drive it
(see [LLM_CONTROL.md](LLM_CONTROL.md)).

## Crates

```
crates/
  runtime/     editor_runtime   Scene components, sync systems, scene IO, play state, behaviours.
                                Used by the editor, the player and any game that loads editor scenes.
  editor/      editor           The editor library (EditorPlugin): UI, camera, picking, gizmos,
                                undo, play mode, remote API. Minimal Bevy features so it can be
                                added to games with a slimmed-down Bevy.
  editor_app/  bevy-editor      The standalone editor executable (full Bevy features).
  player/      bevy-player      Runs a project's startup scene without the editor (used by Build).
  api_spec/    editor_api_spec  The editor.* method list + JSON schemas (shared with the MCP server).
  mcp/         bevy-editor-mcp  MCP server (stdio) that exposes the editor API as tools for Claude.
```

## Scenes

A scene is plain entities. The editor saves only *scene components* (an
allow-list in `SceneComponentRegistry`): `Name`, `Transform`, `Visibility`,
`ChildOf`, the light components, and the editor's authoring components:

| Component | Becomes at runtime |
|-----------|--------------------|
| `MeshPrimitive` (Cube, Sphere, Plane, …) | `Mesh3d` (shared per shape) |
| `MaterialSpec` (color, metallic, roughness, emissive, texture…) | `MeshMaterial3d<StandardMaterial>` (one per entity) |
| `GltfModel { path, scene }` | `WorldAssetRoot` (glTF scene instance as children) |
| `GameCamera` | `Camera3d` + `Projection` (active only while playing) |
| `Environment` | `ClearColor` + `GlobalAmbientLight` resources |
| `Rotator`, `Oscillator`, `Mover`, `KeyboardController`, `FollowTarget` | Built-in behaviours, run in Play mode |

Runtime-only components are derived by the systems in `runtime/src/sync.rs`, so
scene files stay small and readable (Bevy's `.scn.ron` dynamic-world format).
Games add their own components with `app.register_scene_component::<T>("Category")`.

`Children` is not saved; `ChildOf` is, and children are rebuilt in file order.
Children of a `GltfModel` entity are generated, never saved.

## Undo, Play mode

* **Undo/redo** stores a full RON snapshot of the scene after every committed
  edit (`editor/src/history.rs`). Restoring keeps the ids of entities that still
  exist (`runtime/src/scene.rs::restore_snapshot`), so selections and the LLM's
  entity ids survive undo.
* **Play** snapshots the scene and switches `SimulationState` to `Playing`;
  **Stop** restores the snapshot and removes components that were added while
  playing (`editor/src/playmode.rs`). Attached mode only pauses virtual time.

## UI

`ui::editor_ui_system` is one exclusive system in `EguiPrimaryContextPass`.
The primary egui context lives on a dedicated full-window `Camera2d`
(`RenderLayers::none()`, order 1000); the editor's 3D camera renders into the
Scene tab's rect via `Camera::viewport` (`camera::update_viewports`, ordered
after egui's pass and before camera updates). UI code queues `UiAction`
closures that run after the UI pass with full world access; scene operations
live in `ops.rs` / `project_ops.rs` and are shared by the UI and the remote API.

Viewport helpers (grid, selection boxes, light/camera icons) are Bevy gizmos on
render layer 31, which only the editor camera sees.
