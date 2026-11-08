# Architecture

Bevy Engine Editor is a Unity-like editor for **Bevy 0.19.1** built with egui
(`bevy_egui` 0.40, `egui_dock` 0.19, `bevy-inspector-egui` 0.37,
`transform-gizmo-egui` 0.9). It runs in two modes:

| Mode | How | What it does |
|------|-----|--------------|
| **Standalone** | `bevy-editor --project <dir>` | Unity-style scene authoring for a project folder: hierarchy, inspector, gizmos, assets, prefabs, play mode, undo, build. |
| **Attached** | `app.add_plugins(editor::EditorPlugin::attached())` in any Bevy 0.19 game | Opens a second window with the editor UI over the game's live world: hierarchy, inspector, systems, resources, profiler, free camera, pause/step. `crates/attach_demo` is a tiny example game (`attach-demo --editor`). |

In both modes the editor serves a JSON-RPC API (Bevy Remote Protocol + `editor.*`
methods) on `http://127.0.0.1:15702`, so an LLM can drive it
(see [LLM_CONTROL.md](LLM_CONTROL.md)).

## Crates

```
crates/
  runtime/       editor_runtime    Scene components, sync systems, scene IO, prefabs, play state,
                                   built-in behaviours. Lean: no editor or UI code.
  scripting/     editor_scripting  Rhai scripts (Script component, hot reload, ScriptEvent messages).
  shaders/       editor_shaders    ShaderMaterial: per-entity WGSL files with hot reload.
  gameplay/      editor_gameplay   Audio, glTF and sprite animation, camera effects, HUD (text,
                                   bars, images), particles, lifetimes and spawners.
  physics/       editor_physics    avian3d rigid bodies and colliders (simulated only while playing).
  game_ui/       editor_game_ui    Unity-like UI on Bevy UI: Canvas, Image, Text, Button / Toggle /
                                   Slider (bevy_ui_widgets), layout groups, GameObject > UI
                                   templates; RectTransform (data in editor_runtime::ui_rect) ->
                                   Bevy nodes. Shown while editing too.
  game_plugins/  game_plugins      GamePlugins: every runtime feature plugin above, one line each.
                                   The editor app and the player both add it, so Play == built game.
  editor/        editor            The editor library (EditorPlugin): UI, camera, picking, gizmos,
                                   undo, play mode, prefabs, profiler, remote API. Minimal Bevy
                                   features so it can be attached to games.
  editor_app/    bevy-editor       The standalone editor executable (full Bevy features).
  player/        bevy-player       Runs a project's startup scene without the editor (used by Build).
  api_spec/      editor_api_spec   The editor.* method list + JSON schemas (shared with the MCP server).
  mcp/           bevy-editor-mcp   MCP server (stdio) + CLI that exposes the editor API to Claude.
  attach_demo/   attach-demo       Example "existing game" for attached mode.
```

`vendor/bevy-inspector-egui` is the crates.io release with one patch
(Unity-style field names, see its VENDORED.md), used through
`[patch.crates-io]` and excluded from the workspace members.

Dependency direction: feature crates depend on `editor_runtime` only;
`game_plugins` depends on the feature crates; the editor depends on the runtime
(and on feature crates only for small editor integrations such as "Apply
shader"). Nothing depends on the editor except the editor app, so games and the
player never pull in egui.

Shared rules live once, in the lowest crate that needs them: the
reflect-aware JSON merge for partial component values (`editor.set_component`
and a script's `set(..)`: enum variants switch, colors take "#rrggbb" / CSS
names, errors list each enum's variants) is `editor_runtime::reflect_json`;
the HUD's placement (anchor, `follow` a world object, camera, visibility,
Play lifecycle) is one generic core in `gameplay/src/hud/mod.rs` behind a
small `HudElement` trait, with one module per kind; script events name their
target by name or entity through one `gameplay::EventTarget`.

Adding a feature: make a crate with one `Plugin`, register its saved components
with `app.register_scene_component::<T>("Category")`, keep them pure data
(no handles), derive runtime components in sync systems, run gameplay systems
only in `SimulationState::Playing`, and add one line to `GamePlugins`.

## Scenes

A scene is plain entities. The editor saves only *scene components* (an
allow-list in `SceneComponentRegistry`): `Name`, `Transform`, `Visibility`,
`ChildOf`, the light components, and the authoring components:

| Component | Becomes at runtime |
|-----------|--------------------|
| `MeshPrimitive` (Cube, Sphere, Plane, …) | `Mesh3d` (shared per shape) |
| `MaterialSpec` (color, metallic, roughness, emissive, texture…) | `MeshMaterial3d<StandardMaterial>` (one per entity) |
| `ShaderMaterial` (WGSL file + parameters) | a custom `Material` specialized per shader file |
| `GltfModel { path, scene }` | `WorldAssetRoot` (glTF scene instance as children) |
| `Prefab { path }` | `DynamicWorldRoot` (another scene file instanced as children) |
| `GameCamera`, `CameraEffects` | `Camera3d` + `Projection` (+ HDR, bloom, fog…), active only while playing |
| `Environment` | `ClearColor` + `GlobalAmbientLight` resources |
| `Rotator`, `Oscillator`, `Mover`, `KeyboardController`, `FollowTarget`, `Script`, audio, particles, … | Behaviours that run in Play mode |

The full list with every field is in [COMPONENTS.md](COMPONENTS.md).
Runtime-only components are derived by sync systems, so scene files stay small
and readable (Bevy's `.scn.ron` dynamic-world format).

`Children` is not saved; `ChildOf` is, and children are rebuilt in file order.
Root objects keep their order in the `scene::RootOrder` resource (file order on
load, snapshot order on undo/Stop; the Hierarchy reorders by dragging onto the
top or bottom edge of a row).
Children of a `GltfModel` or `Prefab` entity are generated from their file and
never saved with the containing scene (`runtime::is_instance_root`).

### Live state in the Inspector

The Inspector puts a component in its main list when it is saved with the scene
(registered with `register_scene_component`) **or** when its type carries the
`LiveState` type data (`#[reflect(Component, LiveState)]`,
`editor_runtime::ReflectLiveState`). Live-state components are drawn read-only
(multi-line strings as monospace text). `editor_scripting::ScriptState` uses
this to show a running script's variables, last error and cost, without the
editor depending on the scripting crate. Script parameters work the same way:
the data types (`ScriptParams`) live in `editor_runtime`, the scripting crate
fills them from the script source, and the editor registers a widget for the type.
The script API itself is data too: the scripting plugin turns its Rhai engine's
function signatures into `editor_runtime::script_api::ScriptApi` at startup
(rhai's `metadata` feature), which the Code tab's completion and
`editor.script_api` read.

### Multi-object editing and component copy / paste

With several objects selected, the Inspector shows the components they all have
and edits the primary (last selected) one with the normal widgets. Before each
card is drawn it keeps a reflected copy of the component; when the widgets
report a change, `multi_edit::propagate` diffs the copy against the new value
(`changed_paths`: struct fields, tuple fields, list items and enum fields down to
the leaves) and applies only those paths to the other objects
(`apply_paths`, via `ReflectPath`). So dragging `Position.y` sets `y` on every
selected object and keeps their own `x` and `z`. An enum that switches variant
or a list that changes length is copied whole. The whole edit is one undo step.

Each card's ☰ button (or a right-click on its title) offers Copy Component,
Paste Component Values, Paste Component As New, Reset (needs `ReflectDefault`),
Remove Component and Copy type path. Copy keeps a reflected clone in
`InspectorState::clipboard` and also puts the values on the system clipboard as
RON; pastes and resets apply to every selected object.

**Presets** (Unity's Presets, `presets.rs`): the menu's Presets ▸ Save as
Preset writes the component's values to `assets/presets/<Component>.preset.ron`
(Bevy's untyped reflect RON, `{ "type::path": (values) }`, so the file names
its component); Presets ▸ Apply <name> lists the project's presets for that
component and copies one into every selected object that has it (one undo
step; nothing links back to the file). Dropping a preset file on an object,
the asset Inspector's Apply to selection and `editor.save_preset` /
`editor.apply_preset` do the same. `PresetIndex` (which presets fit which
component) is rebuilt when the project's file watch reports a preset
changed or one is saved; the quick search's asset list is refreshed the
same way (it used to be walked again every 3 seconds).

### Material assets

`runtime::material_asset` adds a `MaterialAsset` asset with a loader for
`*.material.ron` (serde RON of `MaterialSpec`, whose fields default) and the
`SharedMaterial { path }` scene component. `sync_shared_materials` keeps one
`StandardMaterial` per file in `SharedMaterialCache` and gives every user the
same handle; on `AssetEvent::{Added, Modified, LoadedWithDependencies}` it
rebuilds that one material, so a file change (hot reload) or an in-memory edit
updates every user in the same frame. `sync_materials` skips entities with a
`SharedMaterial` (and does not strip their material when a `MaterialSpec` is
removed); removing the `SharedMaterial` puts the object's own material back.

In the editor, `material_ops` creates, assigns and extracts material files.
Inspector edits go through `material_ops::edit`, which writes the loaded asset
(so users update at once) and queues the file write; `flush_material_edits`
(Last) writes it 0.4 s after the last change once no mouse button is held, so
a drag writes once. The Inspector shows an asset when no object is selected
and a file was clicked in the Assets panel (`ui::inspector::InspectedAsset`):
material files get the editor, images a preview (a weak `EguiUserTextures`
entry), other files their path and actions. Value ranges for runtime types
(e.g. metallic 0..1) are registered from the editor as bevy-inspector-egui
`InspectorOptions` (`ui::widgets::number_ranges`), so the runtime crate does
not depend on the inspector.

### Animator Controllers

`runtime::animator` holds what three crates share: the controller file's
types (`AnimatorController`, serde RON, `*.animator.ron`, with an asset
loader), the state machine's rules (`AnimatorMachine`: one struct with the
current state and an `AnimatorPhase` of Playing / Crossfading; transitions
are picked in `AnimatorController::pick_transition`, triggers used up in
`AnimatorParams::consume_triggers`), the live view `AnimatorLive` (a
`LiveState` component) and the `AnimatorRequest` message.

* `gameplay::animator` owns the `Animator` component. Its runtime finds the
  model's `AnimationPlayer`, builds an `AnimationGraph` of all the model's clips
  and plays states through Bevy's `AnimationTransitions` (crossfades). Its
  playback is one enum (Stopped / Starting / Running); Play, Stop, an
  Inspector change of the component and a controller's `AssetEvent::Modified`
  (hot reload, or the Inspector's in-memory edit) are the events that change it.
* `scripting::animator` copies every `AnimatorLive` before the scripts run and
  sends their `anim_*` calls as `AnimatorRequest`s after; `run_animators`
  (after `RunScripts`) applies them, then steps each machine.
* `editor::animator_ops` creates controller files, gives objects an Animator
  (through the type registry: the editor doesn't depend on the gameplay
  crate) and keeps the Inspector's draft; `ui::inspector::animator_view` is the
  list editor. A finished edit writes the file (`history::push_file_step`) and
  the loaded asset at once.
* `editor::animator_graph` is the Animator window's graph without UI: node
  positions (saved ones, else an automatic layout that never overlaps), arrows
  (one per node pair and direction) and their geometry, and the graph edits
  (add / delete states, make transitions, move nodes). `ui::animator_window`
  draws it (the `AnimatorWindow` resource: which controller, the selection, pan
  / zoom per controller, and one `Gesture` enum for drag / box select / Make
  Transition) and writes every edit through `animator_ops::edit_as`; a selected
  state or transition shows in the Inspector through `animator_view`'s
  `state_page` / `arrow_page`. Live view: `AnimatorLive` (with `transition`, the
  index being crossfaded, from `AnimatorPhase::Crossfading`); parameter edits
  while running go out as `AnimatorRequest`s like a script's.

### Rigs and retargeting

`runtime::retarget` lets a clip field name another model's clip
(`"models/wolf.fbx#run"`) and holds everything the editor and a built game
share: reference parsing, the rig settings (`<model>.rig.ron`: Animation
Type, Root node, avatar), Generic node matching (name paths below the
skeleton roots, then unique names), Humanoid avatars (auto-mapped from
naming conventions) and the rest-relative rotation retarget, the FBX index
(`_imported/fbx/index.ron`, written by `model_import` on every import, so a
build resolves FBX paths without sidecars) and a cache of built clips per
(source file, clip, target file). Skeletons come from the loaded `Gltf` /
`GltfNode` assets; target ids are the name-path hashes Bevy's glTF loader
uses, and nodes Bevy left without one (a model with no clips of its own) get
an `AnimationTargetId` + `AnimatedBy` when a retarget lands.

* Gameplay asks with a `RetargetRequest` message (ModelAnimation when it
  plays a reference, Animator for all its controller's references before it
  starts); the exclusive `process_retarget_requests` (PostUpdate) answers
  with `RetargetDone`, and requests whose models are still loading wait for
  the next glTF asset event. The answer's clip is added to the object's
  `AnimationGraph`. `RigSettingsChanged` (the Rig tab's Apply) makes objects
  playing retargeted clips set up again.
* The editor: `rig_ops` (read / apply rig settings, `editor.model_rig`,
  `editor.set_model_rig`, `editor.retarget_check`), the Rig tab
  `ui::inspector::model_rig`, and the clip preview through
  `retarget::clip_for_model`.

### FBX models

`editor::model_import` imports FBX files like Unity's model importer, as a
GLB that the existing `GltfModel` / `ModelAnimation` paths load (design:
the owner's FBX_Import_Details handoff). `fbx.rs` decodes with ufbx
(pinned 0.11.5) into Y-up metres (`AdjustTransforms`, helper nodes for
geometry transforms and scale inheritance) and builds a `ModelDoc`: one
root node named after the file, the hierarchy with names unique among
siblings (Bevy's animation targets are name paths), one primitive per
material slot, skins (inverse bind = `geometry_to_bone × inverse(geometry_to_node)`,
4 weights), blend shapes as morph targets, and each take baked
(`bake_anim`, start trimmed to 0 s) into one named clip. `glb_writer.rs`
validates the document and writes the GLB. Both are pure and tested on
Blender fixtures in `crates/editor/tests/fixtures/fbx/`.

Files: `robot.fbx.import.ron` beside the source holds a stable ID and the
settings; the GLB goes to `assets/_imported/fbx/<id>/model.glb` (what
scenes store, so a rename or move with the sidecar keeps them working);
`<project>/.cache/fbx/<id>/` holds the fingerprint (FBX, settings,
converter version and texture hashes), the report and import.log. Both the
generated folder and sidecars are hidden from the Assets panel, pickers and
`editor.list_assets`. Imports run on project open (missing or stale ones,
before the startup scene loads), on file-watcher events for an FBX, its
sidecar or a texture it read, on Reimport / settings in the Inspector, and
when a drop or `editor.spawn` needs one (`resolve_model`, the one resolver
for the Scene view, Hierarchy, Assets panel and API). The GLB is staged in
the cache and renamed into place; a failed import keeps the last good one.
`build_game` imports first and leaves `.fbx` and sidecars out.

The sidecar's `ImportSettings` also hold Unity's Scale Factor (FBX only:
the generated root node's scale, so meshes, skeletons and clips scale
together) and per-clip settings (`clips`: Loop Time by clip name). Clip
settings are left out of the fingerprint, so changing them never converts
again. A GLB / glTF gets a sidecar too (`fox.glb.import.ron`, hidden the
same way) on its first Apply, for clip settings only: it is loaded as it is.
`model_import::clip_loops(assets, model, clip)` reads a clip's Loop Time for
whatever picks a clip and wants Unity's default.

**Model Inspector** (`ui::inspector::model_view`): selecting a model file
shows Unity's "<name> Import Settings" with tabs Model (Scale Factor, Import
BlendShapes / Animation, read-only mesh stats), Rig (`model_rig.rs`),
Animation (the clip list with frames and seconds at the clip's frame rate,
Loop Time) and Materials (slots, read-only). Edits are pending until Apply
(`model_import::apply_settings`); Revert drops them. Stats, clips and
materials come from the glTF JSON (`model_import::info`: a GLB's header and
JSON chunk only, a `.gltf`, or an FBX's generated GLB), cached per file and
dropped when the file watcher reports a model or sidecar, or on Apply /
Reimport. The FBX's own frame rate is kept in its import report; for a glTF
it is measured from the densest key spacing (baked clips have a key per
frame), else 30 fps is assumed and said so.

**Model preview** (`editor/src/model_preview.rs`): the pane at the bottom
of the model Inspector (a splitter sets its height) renders the model on
render layer 28 (left out of the Scene view camera), 6 km below the scene,
with its own light and a retained-gizmo grid sized to the model, into an
image the size of the pane. Each frame the pane is drawn it calls
`model_preview::request`; `update_model_preview` (EditorUpdate) takes the
request, so the camera renders only in frames that asked. The stage is made
to match the request: another model file replaces the instance;
`on_instance_ready` (Bevy's `WorldInstanceReady`) puts the layer and
`EditorView` on every spawned entity (a glTF scene's children don't inherit
the root's) and then the requested clip is bound: a graph with that one clip
on the model's `AnimationPlayer`, paused, its time set by the preview each
frame (play / pause, scrub, 0.1x to 3x speed, looping by Loop Time). The
instance is despawned when `InspectedAsset` changes away from the model
(Bevy's change flag is the event). A model dropped on the clip preview gets
the clip through `editor_runtime::retarget::clip_for_model`.

### Prefabs

A prefab is any scene file, by convention under `assets/prefabs/`. Hierarchy ▸
right-click ▸ *Save as Prefab* writes the subtree (root at identity transform)
and replaces it with an instance; dropping a `.scn.ron` from the Assets panel
into the Scene view instances it. Editing the prefab file (open it like any
scene) updates every instance through Bevy's asset hot reload. *Unpack* turns an
instance's children into ordinary scene objects. A prefab that contains itself
is detected and not spawned. Bevy's scene spawner writes `ChildOf` without
relationship hooks, so `runtime::sync::repair_child_links` re-links newly
spawned children (it only looks at `Added<ChildOf>`). It re-links them in the
order the links were written (an `Insert` observer on `ChildOf` notes it;
observers run even with the hooks skipped), which is the file's sibling order:
entity indices are recycled in reverse after a respawn, so they are not.

Names: the instance and the prefab's own root share a name, and models often
repeat it in a node. A bare name in the API means the outermost instance
(`remote::resolve_entity` drops matches inside another matching instance; a
path reaches them), while a script's `find` returns the prefab's own root
(the shallowest non-wrapper match), where its scripts run.

The instance entity holds the transform and `Prefab { path }`; the file's own
root object is spawned as its child. When there is exactly one
(`prefab_ops::merged_root`), the Hierarchy shows its children directly under
the instance and the Inspector shows its components below the instance's
("From prefabs/Lamp.scn.ron"), so an instance looks like one object as in
Unity. Objects inside an imported model are spawned from the asset and not
saved (their Inspector says so). `editor.scene_tree` still reports the real
entity tree.

**Overrides** (`runtime/src/prefab_overrides.rs`): edits to the objects inside
an instance are saved with the scene, like Unity's prefab overrides. Nothing
records edits as they happen: when an instance has spawned
(`WorldInstanceReady`), the values the prefab produced become its
`PrefabBaseline` (runtime only; values that systems fill in during the next
three frames, such as script parameters, join it), and `refresh` (before every
undo snapshot and every save) compares the objects with it and writes the
differences into `PrefabOverrides` on the instance: (object path, component
type, RON value; empty = removed), e.g. `Lamp/Bulb` · `Transform`. So every way
of editing is covered, and undo, redo and Stop restore overrides like any
component: when they change, the objects are made to match (an override's
value, else the baseline's). Only objects whose components changed since the
last refresh are serialized again. On spawn (scene load, Stop, the prefab file
changing) the overrides are applied again, also in a built game. The
instance's Inspector shows *N overrides* with **Revert** (back to the prefab)
and **Apply** (write the instance into the prefab file: every instance gets the
change; the file edit is an undo step); `editor.prefab_overrides` does the
same for the LLM. Measured with 200 Lamp instances (debug build): `refresh`
1 ms per undo step, the per-frame system 0.04 ms.

*Added and deleted objects.* An object put under an instance's object is
marked by `refresh` with `PrefabAttach` (the instance and its parent's path);
an object put on the instance itself goes under the prefab's root object, as in
Unity. Scene collection saves marked objects after their instance and
serialization drops their `ChildOf` (the parent is spawned, not saved); after
the instance spawns they go back under that path. A respawn (prefab file
reloaded, Stop, a deleted object coming back) would despawn them with their
parent, so `detach_added` parks them on the instance first
(`PrefabRespawning` holds re-attaching and recomputing until the new objects
exist). Deleted prefab objects are listed in `PrefabOverrides::removed` and
despawned on every spawn. A marker written after the last refresh (loaded
scene, undo) means "waiting to go back"; an older marker on an object outside
the instance means it was dragged out, and it is dropped.

*Restoring lists.* Writing a snapshot onto existing components uses
reflection's `apply`, which leaves the extra elements of a list that was
shorter in the snapshot. `replace_shrunk_components` (scene.rs) re-inserts the
components that still differ after the write, so undo is exact for `Vec`
fields too (one comparison per written component; Stop / undo on 2000 objects
stay around 50 ms).

## Undo, Play mode

* **Undo/redo** stores a RON snapshot of the scene after every committed edit
  (`editor/src/history.rs`). Restoring keeps the ids of entities that still
  exist, so selections and the LLM's entity ids survive undo. Asset files the
  editor writes (material edits from the Inspector or `editor.edit_material_file`)
  are steps on the same stack, in order with scene edits: the file's text before
  and after, so undo writes the original back exactly (comments included) and
  the loaded material updates at once. Saving a material patches the file's own
  text (`material_asset::update_material_text`): only changed values are
  replaced and missing fields added, so comments and layout stay; the result is
  checked to read back as the new values, else the file is rewritten whole.
* **Snapshots scale with the edit, not the scene** (`runtime/src/snapshot.rs`):
  a cache keeps each entity's text and re-serializes only entities whose saved
  components changed (Bevy change ticks; the archetype catches added/removed
  components). Undo, redo and Stop re-apply only the entities whose text
  differs, re-create deleted ones and put them back in sibling order; they
  fall back to the full `scene.rs::restore_snapshot` when an entity that stays
  changes parent, the order of the others changed, or an untouched entity
  refers to a re-created one. `BEVY_EDITOR_VERIFY_SNAPSHOTS=1` checks every
  cached snapshot against a full serialization. Measured with 20 000 objects
  (debug build): an edit 360 → ~40 ms, undo 877 → ~95 ms, undoing a delete
  941 → ~100 ms, Stop ~100 ms; the idle editor then runs at 75 FPS (vsync) with
  ~10 ms of main-thread CPU, mostly Bevy's own PostUpdate. The "unsaved changes"
  flag is cached instead of comparing two whole-scene strings every frame.
* **Play** snapshots the scene and switches `SimulationState` to `Playing`;
  **Stop** restores the snapshot, removes components that were added while
  playing, and respawns glTF models and prefab instances from their files
  (`editor/src/playmode.rs`). Plugins whose Play-time components must go in a
  set order register a `runtime::play::StopCleanup`, run first: physics
  removes avian's `Collider` before the generic pass strips `ColliderOf`
  (the other order leaves a stale broad-phase proxy, and the next Play's
  collider pairs with itself). Runtime state can therefore live in components.
  A ported game's own Rust state is copied at Play and put back on Stop by
  `editor/src/game_state.rs` (see docs/GAME_CODE.md). A game that quits
  while playing (`AppExit`, a script's `quit()`) stops Play instead
  (`playmode::stop_on_game_exit`; the editor's own exits go through
  `exit_editor`). Attached mode only pauses virtual time.
* **Recompile Game Code** (`editor/src/game_build.rs`): for an editor
  binary with a game's code (`GameCrate`, `game_crate!`), cargo builds the
  binary on a thread (`--message-format json`: progress, rustc diagnostics,
  the executable); success writes the scene's unsaved changes
  (`.editor/recompile_scene.json`) and the session, starts the new binary
  with the same arguments (`BEVY_EDITOR_RESTARTED`: it waits for the port)
  and quits; the new one reloads the changes as an undo step. On Windows the
  running binary is renamed aside so cargo can write it. Build Game builds
  the game's player the same way, blocking.
* **Game view focus** (`EditorState::game_focus`, Unity's): Play, Resume and
  a click on the game give the game the keyboard and mouse; Escape (which
  the game still sees) or a click elsewhere takes them back. Without it
  `camera.rs::capture_editor_input` clears the game's input, single-key
  editor shortcuts work again, and `free_cursor_without_game_focus` undoes
  a cursor lock before winit applies it, so a mouse-look game can't trap the
  cursor. The click is hit-tested where it happens (`CursorMoved`), not where
  the pointer was last frame.
* **Game view** (`ui/viewport.rs::game_view_chrome`): a toolbar above the
  image with the aspect menu (`state.rs::GameAspect`: free, ratios, fixed
  resolutions shown 1:1 or scaled down), Maximize, Maximize On Play and Stats.
  The fitted rect is `EditorState::game_rect`; `camera.rs::update_viewports`
  renders the game camera into it (letterboxed) and `editor.screenshot`
  crops to it. Maximize swaps the dock for one holding only the view
  (`EditorUiState::toggle_maximize`, applied after the dock pass) and opening
  any other panel restores the layout. While editing, the game camera renders
  whenever the Game view is shown (`GameCamerasActive`), like Unity's.
* **The game's screen is the Game view, showing the game's window scaled**
  (`game_screen.rs`; Unity's `Screen` / `Input.mousePosition` and its Game
  view at a fixed resolution). The game's window is the project's window
  height (or the aspect menu's fixed resolution) at the view's aspect;
  `game_screen::game_scale` is view pixels per window pixel. Two one-system
  schedules around the game's per-frame code (`EnterGameScreen` after
  `PreUpdate`, `LeaveGameScreen` after `Update`, installed inside the
  profiler's phases) make the editor window's `Window` report that window
  (the Game view's pixels, `camera.rs::game_viewport`, with the scale as
  its scale factor) and a cursor relative to the view's corner, move the
  game cameras' viewports to the window's corner and give their targets the
  scale; `scale_game_view` (in `CameraUpdateSystems`, after Bevy's
  `camera_system`) gives the targets the scale again for bevy_ui's layout
  and the HUD, and `Last` puts it back. So a fixed-pixel UI, `UiScale` from
  the window, `world_to_viewport` / `viewport_to_world` and the 2D camera
  (measured against the same height) all agree, at any view size. Writes
  bypass change detection, so bevy_winit never sees them. `swap_out` puts
  the editor's whole `Window` back: a cursor warp and IME carry over, the
  rest the game changed (resolution, fullscreen, title, decorations,
  minimize requests; found by diffing the reflected fields) is dropped with
  one warning per field. bevy_ui focus and picking
  (`PreUpdate`), `camera_system`, rendering and the editor UI see the real
  values. The screen goes in on Play's first frame too
  (`game_runs_this_frame`: the state is playing or about to be).
* **Game code doesn't see the editor's own entities**: the editor's cameras,
  Scene view grid and axes, asset preview and attached window are
  `editor_runtime::EditorView` (which requires `EditorOnly`), and
  `game_screen::hide_editor_view` gives them `HiddenFromGame`, a disabling
  component the runtime registers at build (Bevy's default query filters),
  while the game's screen is in. A game's `Single<&Camera>`, its loop over
  `With<Camera3d>` (Alien Cake Addict turned the Scene camera) or its
  despawn of `With<Camera>` finds only its own. The editor's per-frame
  systems run in `game_screen::EditorUpdate`, right after
  `LeaveGameScreen`, where its window and entities are back; editor code
  that must run in `Update` asks with `Allow<HiddenFromGame>` (gameplay's
  `camera_fx::sync_editor_camera_look`). Particle meshes are plain
  `EditorOnly` (not saved) and stay visible: they are what the game shows.
* **One view renders at a time**: game cameras render only while the Game
  view shows, editing or playing (`GameCamerasActive`, set by
  `camera::editor_camera_activity`; the player leaves it on), the editor
  camera only in the Scene view. Bevy 0.19 alpha-blends every camera after
  the first one on a window over it, so a game camera left on under the
  Scene view showed through it, and drew the game for nothing. The Scene
  view clears with the scene's own sky (`camera::scene_view_background`:
  its `Environment`, opaque), so a `ClearColor` set by game code shows only
  in the Game view, as in Unity.
* **Derived data is not an edit**: systems that fill scene data from files
  (a Script's parameter list from its `param(..)` calls) bump
  `editor_runtime::DerivedDataChanges`; `history::absorb_derived_changes`
  folds the result into the current state without an undo step, so opening a
  scene or Play → Stop leaves it unmodified.
* Camera `is_active` changes only in `Update` or earlier: changing it in
  `PostUpdate` (after Bevy built the directional-light cascades) crashes the
  renderer.
* **2D** (`EditorState::scene_2d`, the toolbar's 2D button, Unity's 2D
  mode): sprites and 2D meshes only draw through Bevy's 2D render path, so
  `camera.rs::apply_scene_mode` turns the editor camera *entity* into a
  `Camera2d` (orthographic, looking down -Z, `EditorCamera::view_2d`) and
  back; every "the editor camera" query keeps working. `CameraRenderGraph`
  is set explicitly, since Bevy only adds it when missing. In 2D, picking
  tests the click point against each object's `Aabb` in its own space
  (`picking.rs::pick_by_bounds`, topmost z wins), the gizmo offers only the
  X/Y handles and Z rotation, the grid and axes are line meshes behind the
  sprites (a 2D camera draws gizmos last, over everything) with a step from
  the zoom, and F frames the XY extent. Sprites are `SpriteRenderer` (sheets:
  a shared `TextureAtlasLayout` per image size and grid, built once the image
  has loaded); 2D physics runs on the same avian3d world (sprite boxes are
  deep so z layers touch, bodies are locked to their plane; see PHYSICS.md). A game camera works the same way
  (`GameCamera::two_d`, `runtime/sync.rs::sync_game_cameras`); a game's own
  `Camera2d` is adopted with its window-dependent size (Bevy's one unit per
  pixel, `Auto*`, `FixedHorizontal`) measured against the game's screen
  (`GameScreenSize`: the Game view at the game's scale, so the aspect menu's
  resolution or the project's window height; the player's window), and
  measured again when that changes (`WindowSizedCamera`; an Inspector edit of
  its height holds until then), so the Game view shows what the game's window
  would. A scene whose primary
  cameras are all 2D opens in 2D; the session remembers the mode.

## Input actions

`runtime/src/input_actions.rs` (Unity's Input System; design in
docs/INPUT_SYSTEM.md): `project.ron`'s `input` (`InputSettings`: named actions
of kind Button / Axis / Vector2, each with bindings using Bevy's own `KeyCode`,
`MouseButton`, `GamepadButton`, `GamepadAxis` names, composites for WASD) reaches
the game through `GameSettings`. `InputActions` (a resource) is updated in
`PreUpdate` in `InputActionSystems`, after Bevy's input and after the editor's
`capture_editor_input`, which empties the game's input while the Game view lacks
the focus. Several bindings: the strongest wins; sticks and axes get the dead
zone; an action's just-pressed / just-released edges come from its own state
change in that update (like `ButtonInput`; sticks report levels, not events).
Settings changes rebuild the action list (states kept by name). Scripts get a
per-frame copy of the states (`action_pressed` …); game code reads
`Res<InputActions>`. The editor's page is `ui/input_settings.rs` (Listen takes
the next key from `EditorInput` while holding egui's keyboard focus, so the
editor's own shortcuts stay quiet).

## UI

`ui::editor_ui_system` is one exclusive system in `EguiPrimaryContextPass`.
The primary egui context lives on a dedicated full-window `Camera2d`
(`RenderLayers::none()`, order 1000); the editor's 3D camera renders into the
Scene tab's rect via `Camera::viewport` (`camera::update_viewports`, ordered
after egui's pass and before camera updates). UI code queues `UiAction`
closures that run after the UI pass with full world access; scene operations
live in `ops.rs` / `project_ops.rs` / `prefab_ops.rs` and are shared by the UI
and the remote API.

The other way round, code outside the UI asks the UI through
`ui::UiRequests` (`ui::request`, drained first thing in the UI pass, since the
UI state is checked out of the world while the UI runs): Play started / Play
stopped (`playmode::play` / `stop`: show the Game view, Maximize On Play),
show a tab (`ui::set_view` for every Scene / Game switch), re-check the Code
tab's open file. The rule (owner's): code knows that something happened, it
doesn't remember the last value and compare it each frame to guess.
`asset_ops.rs` renames, moves and deletes files under assets/. References
are paths relative to assets/ (Unity uses GUIDs), so a move rewrites the
quoted path (or a folder's quoted prefix) in `.scn.ron` / `.material.ron`
files, project.ron's startup scene, and the open scene's marked fields
(through reflection, then `history::rebase`, so a clean scene stays clean);
code naming the path is only listed. Delete moves into
`.editor/deleted/<time>/`.

`asset_import.rs` brings files from outside into assets/ (Unity's import):
files and folders dropped from the OS's file manager, Assets ▸ Import New
Asset… and `editor.import_files` / `editor.drop_files` all go through
`asset_import::import_files`: copy (folders recursively, a taken name gets
Unity's number, `rock 1.glb`), import the FBX models among them right away
(`model_import::resolve_model`), status line, and `UiRequest::FilesChanged`
+ `UiRequest::ShowAsset` (the Assets panel re-reads and selects the first
copy). Bevy's `FileDragAndDrop` messages (one per file) carry no position,
and on Windows the window gets no cursor moves during the OS's drag, so
`handle_os_files` (EditorUpdate) asks the OS where the mouse is when the drop
arrives (`GetCursorPos` + `ScreenToClient` on the window's HWND from Bevy's
`RawHandleWrapper`; the window's last cursor elsewhere), converts physical
pixels to egui points (`pixels_per_point`) and hit-tests the folder
rectangles the Assets panel recorded while it drew
(`AssetBrowserState::drop_folder`; cleared at the start of each UI pass, so
a hidden panel has none and the drop goes to the shown folder). While files
hover (`HoveredFile` until `HoveredFileCanceled` / the drop) the panel asks
the OS for the cursor each frame to light up the folder that would take
them: the OS sends no event for that, so it is the one allowed poll, and
only during the drag. Import New Asset… runs `rfd`'s blocking file picker on
its own thread, which answers once on a channel that `handle_os_files` reads.

F2 (`Cmd::Rename`) acts on `EditorUiState::key_focus`, the panel last pressed
in (set by the tab viewer when a press lands in a tab, Unity's focused
window): the Assets panel renames its selected file (`InspectedAsset`) or
folder (`AssetBrowserState::selected_folder`) through its Rename row and
`asset_ops::move_asset`; anything else renames the selected object inline in
the Hierarchy.

`file_watch.rs` watches the project folder through the OS (notify, the
watcher Bevy's asset hot reload uses; build output, `.git` and `.editor/` are
left out) and hands each change to what shows that file: project.ron
(`project_settings::files_changed`), the open scene (`scene_watch`), the
Code tab and the Assets listing (`UiRequest::FilesChanged`). No timers: the
Assets panel's listing is read when another folder is shown or after a
change. While the game plays the changes wait; Stop calls `refresh.rs`,
which re-reads all of them (also `editor.refresh`). Scripts have their own
watch (`scripting/src/watch.rs`, on in the editor through
`GamePlugins::hot_reload_scripts`, off in a built game) so they reload while
playing too: a changed `.rhai` file's compiled AST (or compile error) and
declared params are dropped and read again on next use. The source index
has its own watch on the index roots (`source_index/indexer.rs`).

`EditorUiState::open_tab` only queues the tab: it is applied just before and
just after the dock pass, because while egui_dock draws the tabs the dock is
checked out of the UI state (a placeholder is in its place), so a tab that
asked for another tab (an object field's ping) used to change the
placeholder. Where a closed tab opens is
decided there too (Project Settings next to the Inspector).
`ui/project_settings_tab.rs` is the Project Settings tab: it shows the saved
settings and keeps a copy only of an edit with a problem; a finished edit
goes through `project_settings::apply`.

Files: `ui/mod.rs` holds the UI state, dock layout and the UI system;
`bars.rs` (menu bar, toolbar, status bar), `dialogs.rs`, `actions.rs` (shared
selection / scene actions) and `commands.rs` sit next to one module per panel.
`ui/code/` splits the Code tab into `browser.rs` (symbol search, file tree),
`text_view.rs` (read-only and editable views), `goto.rs` (Go to Definition and
Find References: the name under the pointer, the hover card, the name menu, the
pick list and the references list; lookups ranked by `SourceIndex::definitions`,
uses found by `source_index::references` on a thread), `debugger_view.rs` and
`links.rs` (jump-to-source buttons for other panels); `ui/inspector/` into the
cards (`mod.rs`), `fields.rs`, `add_component.rs` and `asset_view.rs`.
`ui/object_field.rs` draws Unity-style object fields inside bevy-inspector-egui:
at Startup it gives every field marked `#[reflect(@AssetField::…)]`
(`runtime/src/asset_field.rs`, also the one list of file kinds) a per-field
inspector option and replaces the `String` and `Entity` drawers; what a field
asks for (ping, open, pick) is collected in egui's temp data and done after the
Inspector drew, with the whole world. `ui/layout.rs` describes the dock tree
(splits, sizes, tabs) for the session, since egui_dock's serde feature would
rebuild Bevy. In the
scripting crate, `lib.rs` has the components, the plugin and the script host,
`api.rs` everything a script can call, `runner.rs` the per-frame loop and
`debug.rs` the breakpoint hook. The API handlers in `remote_world/` are one
file per topic (`inspect`, `hierarchy`, `components`, `materials`, `camera`,
`assets`, `schedules`, plus `json_merge` for component JSON helpers), and
`source_index/` has the types in `mod.rs`, `index.rs` (walk, build, query),
`parse.rs` (the scanner) and `indexer.rs` (the background thread).

**Commands** (`ui/commands.rs`): every editor command (Save, Undo, Play,
tools, panels, debugger steps …) is one row of `COMMANDS`: a `Cmd`, a title,
its keys and when the keys act (`Always` — also while typing, `Editing`, or
`Plain` — single keys, not while flying the camera or while the game has the
keys). `available` / `enabled` / `label` / `run` are one `match` each. The
menus (`menu_item`), the toolbar's tooltips, the keyboard handler
(`handle_keys`, longer modifier combos first because egui matches Ctrl+S while
Shift is held too), the Ctrl+K command list (`palette`) and the Help window
(`help_lines`) all read the table, so a new command is added in one place and
its key shows up everywhere. Unit tests check that no key is bound twice.

Viewport helpers (grid, selection boxes, light/camera icons) are Bevy gizmos on
render layer 31, which only the editor camera sees. The ground grid and axis
lines are retained gizmos (`GizmoAsset`s built once per grid spacing,
`helpers::setup_grid` / `update_grid`); the rest are drawn each frame.

### Script debugging

Breakpoints live in `editor_runtime::script_debug` (`ScriptBreakpoints`, set by
the editor; `ScriptDebugSession`, filled by the scripting plugin), so neither
side depends on the other. A script reads the world through a pointer while it
runs, so it can't be suspended with the editor still drawing; instead Rhai's
debugger hook steps through the rest of the call that hit the breakpoint and
records each statement (`scripting/src/debug.rs`, at most 2000 steps), then the
plugin pauses the game. Stepping is a walk over the recorded call depths
(`ScriptDebugSession::step`). The hook costs 15-25% per statement and can't be
removed from an engine, so `ScriptHost` keeps two engines with the same
functions and runs the hooked one only while breakpoints are set.

## Performance

* The hierarchy is virtualized (only visible rows are drawn) and caches its
  flattened tree: the roots are re-sorted when `HierarchyShape` moves
  (observers on adding / removing `ChildOf`, `Transform`, `Node`, `Name`,
  `EditorOnly`, `IsResource`), the entity count, the scene's `RootOrder` or
  "All" changes, the rows when the roots do, the expanded set changes, a `Children`
  changed after the last build (by change tick, so the UI's own reparents count),
  or a row's entity is gone. Search results follow the same `HierarchyShape`
  and `Name` change ticks. With 3000 objects it stays near its 25-object cost.
  The console caches its filtered rows and only rebuilds when the log version
  changes; world statistics refresh twice a second.
* Sync systems use change detection (`Changed<T>`), meshes are shared per shape.
* Asset thumbnails (`editor/src/thumbnails.rs`): one worker thread decodes and
  downscales image files to 128 px; only tiles on screen request one, only the
  current folder's are kept (textures freed on folder change), queued jobs of a
  folder you left are skipped, and a file changed on disk is decoded again. A
  42 MB 4096² PNG decodes without a dropped frame.
* When the window is unfocused the editor redraws reactively (50 ms), so the API
  keeps answering without burning a core. Synthetic input (`editor.ui_*`) requests
  redraws while it plays, so it runs at full speed in the background too.
* UI tree for `editor.ui_find` (`editor/src/ui_tree.rs`): egui's AccessKit tree is
  only built while the API is in use (30 s after the last call), costing about
  0.1 ms per frame then; it is moved out of bevy_egui's output (no copy) and
  only turned into widgets when asked.
* Material / shader preview (`editor/src/asset_preview.rs`): a sphere or cube,
  light and camera on render layer 29 (left out of the editor camera's layers)
  5 km below the scene, rendering a 256² image. The Inspector only requests it
  while it shows a preview; the camera turns off within 0.25 s after and the
  object is despawned, so it costs nothing otherwise.
* **Profiler tab**: `editor/src/profiler.rs` inserts a marker schedule after
  every schedule in `MainScheduleOrder` and shows the CPU time of First,
  PreUpdate, Update, PostUpdate, … per frame, the "waiting" time (render
  back-pressure, vsync), the editor UI's own cost split by panel (each tab's
  `ui()` is timed, and the menu bar, status bar, dialogs, quick search,
  shortcuts and queued actions), entity/archetype/asset
  counts and process CPU and memory. Use it on attached games to see where frames go.
  Scripts report their own split (`script_debug::ScriptFrameTimes`): building
  the world snapshot they read, running the Rhai calls, applying their changes.
  On the arena (988 entities, 7 scripts) that is about 0.25 + 0.65 + 0.2 ms.
  Each script's variables move into the snapshot and back (no per-frame deep
  copy), the per-frame maps use Bevy's foldhash `HashMap`, and only objects a
  script changed are written back. The entity snapshot is kept between frames:
  rebuilt whole when marked stale (Stop, a run without scripts), otherwise only
  entities whose `Transform`, `GlobalTransform`, `Name`, `MaterialSpec`,
  `Visibility`, `ChildOf`, `Children` or `Tag` changed since the scripts last
  ran are refreshed (an exclusive system's `Changed` is relative to its own
  last run), plus those that lost one of them: change detection doesn't see a
  removal, so observers list them (`SnapshotRemovals`).
* Shadow maps: the Profiler counts the game's shadow-casting lights and the
  maps they render a frame (`profiler::shadow_casters`): 6 per point light,
  1 per spot light, one per cascade of a directional light. The arena's 7
  torches with shadows make 42 of its 46; it is the first thing to check
  when a lit scene renders slowly.
* A profile taken while the editor is in the background is distorted:
  Windows throttles its frames to ~4 FPS, so `prepare_windows` shows the wait,
  and the fixed-step systems (physics, `mark_dirty_trees`) run ~16 catch-up
  steps per frame. Compare per-step costs, or profile with the editor focused.

## Building

Always build the whole workspace (`cargo build --workspace`, alias `cargo b`):
building one package alone resolves a different Bevy feature set and rebuilds
Bevy. Dependencies are compiled at opt-level 3 even in dev builds; our crates at
opt-level 1 for fast iteration. Use `--release` for real performance numbers.
