# Architecture

Bevy Engine Editor is a Unity-like editor for **Bevy 0.19.1** built with egui
(`bevy_egui` 0.40, `egui_dock` 0.19, `bevy-inspector-egui` 0.37,
`transform-gizmo-egui` 0.9). It runs in two modes:

| Mode | How | What it does |
|------|-----|--------------|
| **Standalone** | `bevy-editor --project <dir>` | Unity-style scene authoring for a project folder: hierarchy, inspector, gizmos, assets, prefabs, play mode, undo, build. |
| **Attached** | `app.add_plugins(editor::EditorPlugin::attached())` in any Bevy 0.19 game | Opens a second window with the editor UI over the game's live world: hierarchy, inspector, systems, resources, profiler, free camera, pause/step. `crates/attach_demo` is a tiny example game (`attach-demo --editor`). |

Starting `bevy-editor` without `--project` shows the **Project Hub**
(`editor::project_hub`, started from `editor_app::run_hub`): a separate small
Bevy app in the same executable, one window with egui only (no project
folder, no `EditorPlugin`, no remote API). A project folder is fixed for the
life of an editor process (it is the `AssetPlugin` folder), so opening a
project starts the executable again with `--project <dir>` and the hub exits;
File ▸ Open Project… in the editor starts the hub and exits the editor. The
stock `bevy-editor` is the launcher: a project with Rust code runs in its own
editor binary, which gets the launcher's path in `BEVY_EDITOR_LAUNCHER` and
never shows the hub itself. Recent projects: `%APPDATA%/BevyEditor/projects.ron`.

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
| `Environment` | `ClearColor` + `GlobalAmbientLight` resources; its sky becomes every game camera's `Skybox` + `EnvironmentMapLight` (made on a worker thread, [LIGHTING.md](LIGHTING.md)) |
| `ReflectionProbe` | a `LightProbe` child with the baked KTX2 files (or a realtime capture) |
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

### Reading and writing scene files

`runtime::scene_format` reads and writes the `.scn.ron` text (scene files,
prefab files through `LenientWorldLoader`, the undo and Play snapshots, which
are the same text). It reads the file's layout with each component's value kept
as RON text, then reads every component on its own: the strict way first
(exactly Bevy's reader, so scenes that loaded before load the same), and on a
failure with the fields the type no longer has dropped (a warning) and the
missing ones filled with their defaults. A component whose type isn't
registered, or whose value still can't be read, is kept as text in
`MissingComponents` (Unity's "Missing (Mono Script)": an Inspector warning
card, `missing` in `editor.entity`), and `write_world` writes it back under
its own type path, byte for byte, sorted among the others as Bevy sorts them.
So a scene made in a game's editor opens and saves safely in the stock editor.
Details and the data asset files (`*.asset.ron`, `runtime::data_asset`,
Unity's ScriptableObject) are in [DATA_ASSETS.md](DATA_ASSETS.md).

### Live state in the Inspector

The Inspector puts a component in its main list when it is saved with the scene
(registered with `register_scene_component`) **or** when its type carries the
`LiveState` type data (`#[reflect(Component, LiveState)]`,
`editor_runtime::ReflectLiveState`). Live-state components are drawn read-only
(multi-line strings as monospace text). `editor_scripting::ScriptState` uses
this to show a running script's variables, last error and cost, without the
editor depending on the scripting crate. A game marks its runtime-only state
the same way (`#[reflect(Component, LiveState)]`): `add_game_plugins` doesn't
make such types scene components, so they are never saved and never offered in
Add Component. Script parameters work the same way:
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
  index being crossfaded, from `AnimatorPhase::Crossfading`; per layer the
  state faded from, the crossfade's progress and the current state's clip
  weights; root motion), drawn as tables by `ui/inspector/animator_live.rs`;
  parameter edits while running go out as `AnimatorRequest`s like a script's.
* **Clip copies** (`gameplay::animator::ClipVariant`, made once per clip and
  kept in the `AnimatorRuntime` while the model is): an Additive layer plays
  each clip as its translation / scale differences from its first frame
  (`runtime::animator::additive`; its rotations are turned in each bone's
  own space by `apply_additive_rotations` in `PostUpdate`, after Bevy posed
  the bones and before the IK), and with root motion on the Base Layer
  plays each clip with the root bone's motion taken out
  (`root_motion::in_place_clip`, per state's Bake Into Pose). The graph's
  clip nodes play the copies; lengths and root motion are read from the
  originals.
* **Root motion** (`runtime::animator::root_motion`: plain math, tested):
  `run_animators` notes how far each Base Layer clip played this frame
  (`MotionPiece`, explicit data handed to the next system), and
  `move_by_root_motion` (chained right after) samples the root bone at both
  times (`RootBone::pose_at`, the bone's parent at rest), splits loop wraps
  (`loop_pieces`), weights the clips (`blend_deltas`) and sends one
  `AnimatorMove` per Animator. Who takes it is decided there once
  (`RootMotionReceiver`): the Animator's mode Handled by Script → the
  scripting crate calls `on_animator_move` (`scripting::animator::collect_moves`);
  the nearest object (itself or above) with `RootMotionBody` → the physics
  crate (`physics/src/root_motion.rs`; `CharacterController3d` and
  `RigidBody3d` require `RootMotionBody`) sets the controller's
  `CharacterState::motion` / the body's velocity; else gameplay moves the
  Animator's Transform. Only while playing.
* `editor::animator_ops::root_motion`: each clip's root motion for the model
  Inspector and `editor.root_motion` (`retarget::model_clips`, cached per
  model until files change), Compute Thresholds / Positions,
  `editor.animator_live`, `editor.anim_play`.
* **Moves keep references**: `asset_ops::move_asset` rewrites every data
  file that stores the moved path through one function, `rewrite_refs` (a
  quoted path, also escaped inside a RON string, and a clip reference
  `"model#clip"`; a folder by its quoted prefix): scenes, prefabs, materials,
  controllers (states, blend trees, layers' clips and masks), masks, material
  remaps, rig settings, data assets. What the editor holds follows in memory:
  `animator_ops::paths_moved` (drafts' text and keys, the Animator window's
  controller and views) and `file_rewritten` (the loaded controller / mask
  takes the new text at once and is recorded with `written_files::record`,
  so a reload that read the old file can't undo it).

### Shader Graph

`shaders::graph` is the graph without UI: the file (`ShaderGraph`, serde
RON, `*.shadergraph.ron`), the node library as one table (`nodes::NODES`:
ports, defaults, a WGSL template per output), the generator (`codegen`:
types resolved through the wires, properties given ShaderMaterial slots,
one `let` per node output in a self-contained `graph_surface` /
`graph_vertex`, entry points through the prelude; `validate` checks the
graph part with naga) and the edits (`ops::apply`). `ShaderGraphLoader`
loads the file as a Bevy `Shader`, so ShaderMaterial needs nothing new; the
generated header's `// shader_graph:` line is read by `docs.rs` and the
materials follow the graph's surface settings.

In the editor, `shadergraph_ops` keeps one `GraphDoc` per open file (the
graph as edited and as saved, its own undo, the generated WGSL). Every edit,
from `ui/shader_graph_window/` or `editor.shadergraph_edit`, goes through
`shadergraph_ops::edit`, which regenerates once and, when no mouse button is
held, puts the WGSL into the loaded `Shader` asset (objects and the preview
follow). An `AssetEvent<Shader>` for an open graph puts its unsaved WGSL
back after a reload of the file, or reads a file changed outside the
window. Save writes the file and moves the per-object property values of
objects using it to the new slots (one scene undo step).

### Audio Mixers

`runtime::audio_mixer` holds the file (`AudioMixer`, serde RON,
`*.mixer.ron`: a group tree under Master with mute / solo / bypass,
snapshots of every group's dB, exposed parameters), its edits (`MixerOp`,
also the API's JSON ops) and the running game's state: `AudioMixers` keeps
each loaded mixer's `MixerLive` (one `SnapshotState` enum: `At` a snapshot or
`Blending` towards one, the parameters scripts set, and the dB and gain per
group it gives). It changes only on explicit events: an
`AssetEvent<AudioMixerAsset>` (loaded, reloaded, edited in memory), a
`MixerRequest` message (scripts' `mixer_set` / `mixer_clear` /
`mixer_transition`, the editor's live ops), a transition ticking (a run
condition: only while one runs, while playing), Stop (back to the start
snapshot). Each change sends `MixerGainsChanged { mixer }`; the gameplay
crate then sets the sink volume of the sounds whose `AudioSource3d.output`
names that mixer, and an observer on `Add<AudioSink>` gives a sound that just
started its group's volume. No sink is touched per frame. The gameplay
plugin loads the project's mixers at startup (scripts find their
parameters before any sound used them). Effects are not there: bevy_audio
0.19 has no per-group signal path to put a filter on.

In the editor, `mixer_ops` edits a mixer like `animator_ops` edits a
controller: a fader drag is a draft that the loaded asset takes at once (the
running game hears it, Unity's Edit in Play Mode), letting go writes the
file as one undo step (`history::push_file_step`, `written_files`). The
window is `ui/audio_mixer_window.rs`; the Inspector's Output field
(`AssetField::MixerGroup`) lists the groups of the project's mixers, read
again only after a mixer file changed.

### Lean builds

`build_deps::plan` decides what a build ships (File > Build Settings >
Strip unused assets, `project.ron`'s `build`, on by default; Unity ships
what the build's scenes use plus `Resources/`). It starts from the Scenes
In Build, the files under the always-included folders (`resources/`) and
the project's own `.rs` code, and follows references breadth-first, file by
file: every piece of text between quotes (escaped quotes too, cut at `#`:
`asset_ops::stored_paths`, the reading side of the `rewrite_refs` that moves
use) that is a file's path, as written or relative to the file's folder,
case-insensitively; a WGSL `#import` to the shader that defines that
import path; a glTF's URIs (its JSON chunk). Side files ride along (`.meta`,
`.rig.ron`, `.materials.ron`); a named FBX ships its imported GLB and the
FBX index, never the FBX or its import settings. Images, sounds and fonts
are not read. The build copies the plan, removes files an earlier build left
in `<project>/build/<name>/assets/` that this one doesn't ship, and writes
`build_report.txt`; `editor.build_dependencies` returns the plan without
building.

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
the owner's FBX_Import_Details handoff; that folder was removed when the
importer worked, `git show c0bdc67` has it). `fbx.rs` decodes with ufbx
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
Loop Time, Duplicate (make editable)) and Materials (slots with their
remapped material files, Extract Textures... / Extract Materials...; see
*Model sub-assets* below). Edits are pending until Apply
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

**Model sub-assets** (`editor/src/model_extract.rs`): Unity's sub-assets of
a model, `sub_assets(world, model) -> Vec<SubAsset { model, kind, name }>`
(kinds Material, Texture (embedded images only), Mesh, Skeleton (each
skin's `skeleton`, else its top joint or the armature it hangs from), Clip),
sorted by name as Unity's Project window does; `SubAsset::clip_ref()` gives a
clip's `"model#clip"`. Read from the glTF JSON only and cached per model;
`info::forget` drops the cache too. Making them editable:
- `duplicate(world, sub)`: a **clip** becomes `<clip>.anim.glb` next to the
  model (Unity's numbered name when taken): every node of the model in the
  same order with its name, children and rest transform (no meshes, skins,
  cameras), the same scenes, and only that clip, renamed after the file.
  Key times and values are read from the model's accessors (normalized and
  sparse ones decoded, floats bit for bit) and written as float accessors
  with the same interpolation (`glb_writer::frame_glb` frames the GLB).
  Same node indices and names mean the same name paths, so the clip binds
  to the model as its own clips do, and retargeting (`retarget.rs` reads only
  the node tree) works on it like on any model. Morph-weight curves are left
  out (no meshes) and said so. The model's `.rig.ron` is copied to the new
  file's, and a looping clip gets Loop Time in the new file's sidecar. A
  **material** becomes a `.material.ron` (`MaterialSpec`: base color,
  metallic / roughness, emissive with KHR_materials_emissive_strength,
  unlit, double sided, BLEND or MASK as transparent, the base color texture:
  an embedded one written to `<model folder>/Textures`, an identical file
  reused). A **texture** becomes its image file. Meshes and the skeleton
  answer an `Err` (not extractable yet).
- `extract_textures` / `extract_materials` (the Materials tab's buttons,
  folder asked inline, default `<model folder>/Textures` / `Materials`):
  every embedded image / material written out; Extract Materials then
  remaps every slot to its file (a slot already remapped to an existing file
  keeps it, so running it again adds nothing).
- **Remap at runtime** (`editor_runtime::model_materials`): `<model>.materials.ron`
  next to the model (slot name -> material file) ships with builds like
  `.rig.ron` and is hidden in the Assets panel like the sidecars; a move or
  delete of the model takes it along. A `WorldInstanceReady` observer reads
  it (cached per model, found from the instance's `GltfModel` path through
  the FBX index) and gives each mesh entity of a remapped slot (its
  `GltfMaterialName`, else the `Material<n>/std` label of its material
  handle for unnamed materials, slot "Material <n>") the material file's
  shared `StandardMaterial` (`SharedMaterialCache::material_for`, the one
  `SharedMaterial` objects use, so editing the file updates the model), and
  remembers the embedded one in `RemappedMaterial`. The editor calls
  `model_materials::remap_changed` after writing a remap (and when the file
  watcher reports one), which applies it again to every spawned instance;
  a slot no longer remapped gets its own material back.
- API: `editor.model_sub_assets`, `editor.duplicate_sub_asset`,
  `editor.extract_materials`, `editor.extract_textures`.

### Texture import settings

Unity's texture Import Settings for PNG / JPEG images
(`editor_runtime::texture_import`, used by the editor and the player).

**Where they live: Bevy's own `.meta` file.** Bevy's `AssetServer` reads
`<asset>.meta` beside every asset it loads when `AssetPlugin::meta_check`
is `AssetMetaCheck::Always` (Bevy's default; the editor app and the player
set it explicitly), and the meta file names the loader and its settings.
An image's meta file names `editor_runtime::texture_import::TextureImportLoader`
with `TextureImportSettings` (texture_type, srgb, alpha_source,
alpha_is_transparency, read_write, generate_mip_maps, wrap_u / wrap_v,
filter_mode, aniso_level, max_size). This was chosen over a sidecar applied
with `load_with_settings` because every load goes through the meta file
without the loading code knowing: materials, sprites, UI images, glTF
references and a game's own `asset_server.load("x.png")`, in the editor and
in a built game. (A `.gltf`'s external texture is the one load that asks for
settings: Bevy's glTF loader requests it with `ImageLoaderSettings`, which
don't fit a meta file naming `TextureImportLoader`, and Bevy logged a
settings-type error. `texture_import::ImportedGltfTextures`, a glTF
extension handler the gameplay plugin adds, loads such textures plainly as
the glTF starts loading, before the glTF loader asks; that request then
finds them loading and changes nothing, so the texture keeps its Import
Settings, as in Unity. Textures without Import Settings still get the
glTF's sRGB and sampler.) Build copies the `.meta` files with the assets they belong
to (only FBX sources and their sidecars never ship; with Strip Unused
Assets, see [Lean builds](#lean-builds), only the files the Scenes In
Build use). The loader claims no file
extensions, so an image without a meta file keeps Bevy's `ImageLoader`;
`TextureImportSettings::default()` describes exactly that (sRGB, Bevy's
default linear clamped sampler = Trilinear / Clamp, no mip maps, Read/Write
on, Max Size 16384 = no downscale), so the Inspector shows what is really
used and Apply without changes changes nothing. A meta file written for
Bevy's `ImageLoader` is read and converted (Apply rewrites it for ours).
Consequence: code that loads such an image with
`load_with_settings::<ImageLoaderSettings>` gets a Bevy error that the
settings type does not match, and the import settings win (as in Unity).
The loader is registered by `RuntimePlugin`: a game that loads such an
image without it (an attached game that doesn't use the runtime) can't load
it.

**What the loader does**: `Image::from_buffer` with Bevy's own
`ImageLoaderSettings` part (`is_srgb` = sRGB and not a normal map; an
explicit sampler: Point = all nearest, Bilinear = linear with nearest
between mips, Trilinear = all linear; Repeat / Clamp / Mirror per axis;
anisotropy only with Trilinear, because wgpu rejects it with any nearest
filter; `RenderAssetUsages` from Read/Write), then on 8-bit RGBA pixels
(`apply_to_image`): Alpha Source (None = opaque, From Gray Scale), Alpha Is
Transparency (a breadth-first fill gives every fully transparent pixel the
colour of its nearest visible one, so filtering and mips don't bleed dark
edges), Max Size (area-average downscale, in linear light for sRGB) and
Generate Mip Maps (Bevy has no runtime mip generation: a box-filtered chain
down to 1x1, each level from the one before, normal maps renormalised,
uploaded as the image's levels; such images drop `COPY_DST` so that a
reload creates a new texture, because Bevy's re-upload into an unchanged
texture writes level 0 only). A 16-bit PNG decodes to a 16-bit format; the
pixel settings are skipped for it with a warning in the log and the
Inspector. Unity settings Bevy can't do are shown greyed out with the
reason on hover (`texture_settings::NOT_SUPPORTED`, also returned by the
API): Texture Shape other than 2D, Non Power of 2, Streaming Mip Maps, mip
filtering other than box, Border / Preserve Coverage / Fadeout mips, Mirror
Once (no wgpu address mode), Resize Algorithm, Format, Compression and
Crunch (no compressor at load time; use KTX2 files), and Unity's other
texture types (Single Channel would sample red only: no swizzle in wgpu).

Texture types: Normal map forces linear (the sRGB box is greyed) and turns
mip maps on; Sprite (2D and UI) takes Unity's sprite defaults (alpha is
transparency, Clamp, no mip maps). `SpriteRenderer` draws any type; pixel
art wants Filter Mode Point. A sprite with size [0, 0] is the image's
pixel size, so Max Size makes it smaller on screen. A reloaded image sends
`AssetEvent::Modified`; `texture_import::refresh_sprite_sheets` marks the
sheets using it so their frame grid is cut again from the new size.

**Texture Inspector** (`ui::inspector::texture_view`): Unity's layout
(Texture Type, sRGB, Alpha Source, Alpha Is Transparency, Advanced,
Wrap Mode with Per-axis rows, Filter Mode, Aniso Level, the Default platform
box with Max Size); edits are pending in `texture_settings::TexturePage`
until Apply (`texture_settings::apply`: writes the meta file and calls
`AssetServer::reload`, so every material, sprite and UI image using it
updates; Bevy's watcher also sees the meta change) and Revert drops them.
The page holds a handle to the image while it is shown, for the info line.
**Preview** (`editor/src/texture_preview.rs`): the pane at the bottom (a
splitter sets its height) decodes the file on one worker thread, applies
the same pixel functions as the loader (alpha, Max Size, at most 512 px)
and shows it fitted to the pane over a checkerboard; RGB / R / G / B / A
rebuild the shown texture from the kept pixels (`channel_view`, one channel
as grey). Only the inspected image is kept; a new file, a change on disk or
newly applied settings decode it again. The line under it is the image as
Bevy loaded it: size, GPU format, mip levels and GPU memory.

The Assets panel, its search, pickers and `editor.list_assets` hide `.meta`
files (`model_import::is_hidden_entry`); moving, renaming and deleting an
image take its meta file along (`asset_ops`). API: `editor.texture_settings`
/ `editor.set_texture_settings`.

### Prefabs

A prefab is any scene file, by convention under `assets/prefabs/`. Hierarchy ▸
right-click ▸ *Save as Prefab* writes the subtree (root at identity transform)
and replaces it with an instance; so does dragging an object onto the Assets
panel's empty space (an instance asks "Original Prefab or Prefab Variant?");
dropping a `.scn.ron` from the Assets panel into the Scene view instances it.
Editing the prefab file (in Prefab Mode, below) updates every instance through
Bevy's asset hot reload. *Unpack* turns an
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
Unity. `editor.scene_tree` still reports the real entity tree for prefabs.

**Model instances.** A `GltfModel` object is Unity's model prefab instance.
Bevy spawns the glTF scene as one root entity (named after the scene,
"Scene0", carrying the file's coordinate conversion) holding the file's top
nodes. The file has no such node, so `prefab_overrides::on_instance_ready`
(Bevy's `WorldInstanceReady`, with `WorldInstanceSpawner::iter_instance_entities`
for the instance's entities) marks it `ModelSceneRoot`, and gives every part a
`ModelNodeName` (its name in the file). Everything that shows the tree skips
the marked entity: the Hierarchy and its search, `editor.scene_tree`,
`editor.find`, `editor.entity`'s parent / children, entity paths and
`resolve_entity` ("Wolf/Armature/Hips"), the Inspector's parent label and the
scripts' snapshot (`find("Armature/Hips")`, `parent`), all through
`prefab_overrides::shown_parent` / `shown_children`. Dropping or spawning an
object onto the model object puts it under the scene root (`content_root`),
next to the top nodes. Picking in the Scene view selects the model object, as
before. Parts can't be reparented (`ops::reparent` refuses, as Unity does): a
moved part would be saved twice.

Model parts get overrides exactly like prefab instances (below): the model
object's `PrefabOverrides` (paths start below the scene root,
`Armature/Hips`), the baseline taken on `WorldInstanceReady`, re-applied on
every spawn: scene load, the file reimported (`protect_added_on_reload` also
watches `AssetEvent<WorldAsset>`), Stop (`respawn_instances` sets
`WorldAssetRoot` changed; the overrides come back from the Play snapshot like
any component). Animation binds by the file's names: Bevy's
`AnimationTargetId` is set at spawn, and retargeting matches the model files'
names and finds parts by `ModelNodeName` (`retarget::ensure_targets`), so a
renamed bone keeps animating. A part whose animation player is playing (an
edit-mode preview) is *driven* (`prefab_overrides::is_driven`): its
Transform is neither recorded, nor taken into the baseline while settling,
nor written by `apply`. The Inspector marks each overridden component of a
part with a blue bar and a Revert (`revert_component`, one undo step; a
banner lists the overrides without a card, such as Name), the model object
shows the count and **Revert all overrides**; the Hierarchy shows model
objects in blue and overridden parts in bold. Apply does not exist for models
(the model file is the importer's).

**Overrides** (`runtime/src/prefab_overrides.rs`): edits to the objects inside
an instance (a prefab instance or a model) are saved with the scene, like
Unity's prefab overrides. Nothing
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

*Per property* (`prefab_overrides/properties.rs`, Unity's per-property
overrides). An entry has a `field`: the reflect path of one property
(`.translation`, `.settings.radius`) whose `value` is that property's RON. A
property is a value serialized as one piece (vectors, quaternions, colors,
names, handles: their parts never mix between prefab and instance) or
anything that isn't a struct or tuple (enums, lists, numbers); structs and
tuples are split into their fields (the component itself always, even
Transform, which serializes as one piece). Components that are one value
(Name), switch enum variant, are added or are removed are stored whole (an
empty `field`). `refresh` reads the baseline's and the current value of each
changed component and stores one entry per differing property (cached per
object and component until either value changes); `apply` starts from the
baseline (or a whole entry) and patches the property entries in. So a
prefab's later change to another field of the same component arrives (moved
in the instance, rotated in the prefab: both show). Scenes saved before load
their whole entries as before and are split on the next `refresh`. Revert and
Apply work on one property (`revert_property`, `rebase_property`) or the
whole component. The instance header's **Overrides** dropdown
(`ui/prefab_overrides_ui.rs`) lists each changed property / component (with
the prefab's value next to the instance's, Unity's diff), deleted and added
objects, each with Revert and Apply, plus Revert All / Apply All; a
component's card lists its overridden properties in bold blue above its
fields (right-click: Apply / Revert); the reflection UI that draws the fields
has no per-field hook, so the labels themselves are not bold as in Unity.

*Apply targets.* A part of an instance nested in another (a prefab placed in
a prefab, a variant's base inside a variant instance) can be applied to its
own prefab (`ApplyTarget::Prefab`, "Apply to Prefab 'Lamp'": `set_in_file` /
`set_property_in_file` on that file, then `rebase_component` /
`rebase_property`) or, as Unity's "Apply as Override in Prefab 'Lamp
Variant'" (`ApplyTarget::Outer`), into the outer instance's file as an entry
of the nested instance's `PrefabOverrides` there (`rebase_nested_override`
makes the outer baseline agree). Deeper chains offer these two (the part's
file and the one directly around it). Apply All on an instance of a variant
writes the base instance's overrides (and the variant's own objects'
overrides) into the variant file instead of rewriting it from the instance
(`prefab_variants::apply_all_to_variant`), so the variant stays a variant.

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
the instance means it was dragged out, and it is dropped. An object put under
the objects of an instance *nested* in this one (a variant's base, a prefab
placed in the prefab) is an added object of the outermost instance, the one
saved in the scene, with the path through the nested one ("Lamp
Variant/Lamp/Bulb"; `attach_parents`); going back it waits until that nested
instance has spawned (`attach_target`: found / waiting / gone), and a
respawn of the nested instance parks it too (`detach_added` takes every
attached object below the respawning one). The Hierarchy marks added objects
with a green "+".

*Restoring lists.* Writing a snapshot onto existing components uses
reflection's `apply`, which leaves the extra elements of a list that was
shorter in the snapshot. `replace_shrunk_components` (scene.rs) re-inserts the
components that still differ after the write, so undo is exact for `Vec`
fields too (one comparison per written component; Stop / undo on 2000 objects
stay around 50 ms).

**Prefab Mode** (`editor/src/prefab_mode.rs`, UI in `ui/prefab_stage.rs`;
Unity's prefab editing in isolation). Where edits go is one enum,
`EditContext`: `Scene`, or `Prefab { stack }` (a nested prefab opened from
inside Prefab Mode pushes a level; the Hierarchy's breadcrumb, Scene › Lamp ›
Bulb, shows the stack and goes back to any level). Entering and leaving are
requests (`prefab_mode::open` / `close`: the Assets double-click on a file in
a `prefabs` folder or a variant, Open on the Inspector's instance header,
Open Prefab in the Hierarchy menu, `editor.prefab_open` / `prefab_close`),
never inferred from what is loaded.

*Entering* commits a pending edit, then puts what is open away
(`put_away`): the undo snapshot's text (unsaved edits included) is kept, the
objects' generated contents (prefab and model children, helper children) are
despawned and every object becomes an empty `EditorOnly` entity that keeps
its id (`PutAwayForPrefabMode`); the History resource (undo stack and its
snapshot cache), the selection, the editor camera, the scene path, the 2D
flag and `SceneWatch` are moved into the stack level. The prefab file is then
loaded with the scene loader (`runtime::scene::load_scene_file`), the scene
path becomes the prefab's, and a fresh History starts. So everything that
works on "the scene" works on the prefab: the Hierarchy, the Inspector, undo,
every `editor.*` object method, Ctrl+S / `save_scene` (they write the prefab
file), the file watcher (the prefab changed on disk reloads). An
`EditorOnly` directional light lights the prefab (the scene's lights are put
away). A spawn still on its way into a put-away object (a model loading) is
despawned when it lands (`drop_spawns_into_put_away`, on Bevy's
`WorldInstanceReady`). What a ported game's code built (`GameSpawned`) is left
as it is.

*Leaving* (`close(Save | Discard)`) clears the prefab's objects and writes the
kept text back onto the same entities (`bring_back`: `write_to_world_with`
with an identity entity map, then `rebuild_children` and the root order), and
puts the History, selection, camera, scene path and watch back. Entity ids,
unsaved changes and the undo history are therefore exactly as before; every
prefab instance and model spawns again from its (saved) file, the normal
load path, so it shows the prefab's new contents with its own overrides.

*Auto Save* (`PrefabStage::auto_save`, on by default as in Unity):
`history::commit`, undo and redo call `prefab_mode::after_commit`, which
writes the prefab while Prefab Mode is on. With it off, the Scene view bar's
Save writes it, and leaving with unsaved changes asks Save / Don't Save /
Cancel (`ui::prefab_stage::request_leave`, one dialog per dirty level);
`editor.prefab_close` then needs `save: true|false`. *Play* leaves Prefab Mode
first (`playmode::play` → `prefab_mode::leave_before`): with Auto Save it
saves and goes back to the scene, with unsaved changes and Auto Save off Play
is refused with a message (Unity 2018's behaviour, the simple one). Opening
or making a scene and exiting go through the same exit (the UI asks; the API
refuses with unsaved changes). The session stores the scene, not the prefab.

*In Context* (Unity's Prefab Mode opened from an instance: the Inspector's
instance header Open, the part banner's Open prefab, the Hierarchy's Open
Prefab; `prefab_mode::open_in_context`, `editor.prefab_open {instance}`;
Assets and "Open in Isolation" stay in isolation). Instead of `put_away`,
`keep_as_context` keeps what is open drawn: its objects and everything they
hold get `EditorOnly` + `PrefabContextObject` (so they are not saved with the
prefab, not in the Hierarchy, not pickable) and its roots go under one
holder whose transform is the inverse of the instance's, so the prefab (at
the origin) shows exactly where the instance is; the instance itself is
hidden. Prefab or model instances in the context that spawn again meanwhile
(the edited prefab was saved) are marked the same way when they land
(`mark_spawns_into_context`), and `refresh` skips editor-only instances.
Leaving empties those objects exactly as `put_away` would have
(`empty_objects`) and `bring_back` restores them from the kept text, so ids,
unsaved edits and undo are as in isolation. The bar's Context dropdown
(`ContextMode`: Normal, Gray: the context's meshes in one gray material,
their own kept in `ContextMaterial`; Hidden) is applied by `show_context`
on every open, close and mode change; only the shown level's context is
drawn, and Prefab Mode's own light shows only when no context does. Not
done: Gray doesn't reach meshes that spawn into the context after the mode
was set (a respawned instance), and a nested level shows only its own
context (the outer level's is hidden).

**Prefab Variants** (`editor/src/prefab_variants.rs`). A variant file is a
prefab file whose only root object is an instance of its base, carrying the
variant's overrides in the instance format above:

```ron
4294967296: (components: {
  "bevy_ecs::name::Name": "Lamp Variant",
  "editor_runtime::components::Prefab": (path: "prefabs/Lamp.scn.ron"),
  "editor_runtime::prefab_overrides::PrefabOverrides": (entries: [
    (object: "Lamp/Bulb", component: "editor_runtime::components::MaterialSpec", value: "(...)"),
  ], removed: []),
  ...
}),
```

Nothing new loads it: an instance of the variant spawns the variant file,
whose root spawns the base and applies the variant's overrides; then the
instance's own overrides are applied. The instance sees the variant's root as
one of its objects whose `PrefabOverrides` is a component, so an instance's
own edits inside it would replace the variant's whole list; instead such an
override is stored as a delta against the file's value
(`prefab_overrides::overrides_delta` / `overrides_merge`: changed or new
entries, `#inherit` for a file entry dropped here, `!path` for a deleted
object brought back), so a later change of the variant's overrides still
reaches instances that changed something else, and a variant of a variant
chains the same way. Changes to the base respawn every variant built on it
(its overridden values stay: they are overrides). The Inspector and the
Hierarchy mark only an instance's own overrides (`inherited_overrides` is
what the file gave, read from the outer instance's baseline), and Revert on
a part of a variant instance goes back to the variant's value, not the
base's. The Hierarchy and Inspector already merge chains of single roots
(`merged_root` recursion), so a variant instance shows as one object.

Creating: `create_variant` (Assets ▸ Create ▸ Prefab Variant on the selected
prefab, the asset Inspector's Create Variant, `editor.prefab_create_variant`)
writes the one-root file next to the base ("Lamp Variant.scn.ron"); dropping
an instance on the Assets panel and choosing Prefab Variant
(`variant_from_instance`) takes the instance's overrides into the variant and
switches the instance to it (an instance with added objects keeps them and
stays on its prefab; only the file is made). Cycles: `base_chain` follows the
bases and returns the files that lead back; `create_variant` refuses them,
`editor.prefab_variant_info` and the asset Inspector report them, and the
spawn itself never loops (`sync_prefabs` skips a prefab inside itself).
Opened in Prefab Mode, a variant's root is the base's instance, so the
Inspector's override bars, Revert and Revert all work unchanged; **Apply to
base** (`apply_override_to_base`, `editor.prefab_apply_override`) writes one
component into the file the part comes from (`set_in_file` loads it into a
scratch world under a holder, finds the object by its override path, writes
the component and serializes it back), records the file edit as an undo step
and drops the override (`rebase_component`). The Assets list shows prefab
files with 🔷 and variants with "(variant of …)" (read once per file change,
`VariantBadges`); the asset Inspector shows "Prefab Variant of <base>" (a
link), the chain, a cycle warning and the overrides.

*Objects added in a variant.* In a variant's Prefab Mode its root is a
scene-level instance of the base, so an object put under a base object is an
ordinary added object: the variant file holds it as a second root entity
with `PrefabAttach` (its instance = the variant's root, the base object's
path), which `outline` does not count as a root. In an instance of the
variant the spawner puts it directly under the instance;
`prefab_override_system` marks it waiting (its `PrefabAttach` names the nested base instance)
and it goes under the base object once the base has spawned, and again
after every base change (by path, so it follows the right parent). It is a
part of the outer (variant) instance like its other objects, named
"<variant root>/<parent path>/+<name>" (`objects` takes the objects attached
to a nested instance by its file), so its edits are overrides of the
instance and Apply writes them into the variant file. Deleting a base object
in the variant is its `removed` list, as before; Unpack Completely also
unpacks the base instance.

*Instance menu* (Unity's): the Inspector's instance header has Open (in
context), Select (the prefab file in the Assets panel), Overrides and a ☰
menu (Open in Isolation, Unpack Prefab, Unpack Prefab Completely); the
Hierarchy's right-click adds Open Prefab in Isolation, Select Prefab Asset,
Unpack Prefab Completely and Replace Prefab Asset (a list of the project's
prefab files; `prefab_ops::replace_prefab_asset`, `editor.prefab_replace`:
the path changes, added objects wait for the new objects, overrides whose
paths exist apply).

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
* **Game code reload** (`editor/src/hot_reload/`, docs/GAME_CODE.md): the
  editor is linked against Bevy as a shared library (`editor_app` feature
  `hot_reload`) and loads a project's game crate as a `cdylib`. A project
  that is its own package is loaded the same way by its own editor
  (`engine::run_editor!` → `engine::editor::run_loading`), which shares the
  engine through `engine_bevy.dll` / `engine_dylib.dll` instead; whether an
  editor can load libraries is the `SharesEngine` resource, not a compile
  flag (cargo unifies features across the workspace).
  - `build.rs`: `cargo build --workspace --bin <the game's player>` on a
    thread, through a rustc wrapper (`rustc_wrapper.rs`, compiled into the
    target folder on first use) that gives the game's crates
    `-C metadata=<build id>` and the flags that keep these builds short and
    the library small (no ThinLTO between codegen units, no debug info;
    unoptimized with the project's `fast_code_builds`). The library is handed over as soon as cargo
    reports it, before the player links. A record next to the library copies
    (`<project>/.editor/hot/built-<profile>.json`) says which id the files in
    the target folder were built under; crates built outside the editor are
    cleaned and rebuilt. A compiled crate that the editor itself is made of
    means "restart".
  - `signature.rs`: the build id is a hash of the sources with what only
    decides behaviour taken out (plain function bodies, float constants,
    comments); what the code the engine keeps pointers to names is put back
    (functions one step, constants all the way). Same id: same types,
    incremental build, the library takes the previous one's place. New id:
    new types, full build of the game's crates.
  - `generation.rs`: loading runs the library's `add(&mut App)` on a
    temporary `App` holding the editor's world, and notes what it added by
    comparing before and after (systems and sets per schedule, new
    schedules, resources, reflected types, entities, registries, messages);
    the start-up schedules are run for the game alone. The temporary app is
    given what the editor's has and the world lacks at that moment: Bevy's
    `MainScheduleOrder` (taken out of the world while a frame runs; the
    editor keeps a copy, `ScheduleOrder`) and the names of the engine's
    plugins (`EnginePlugins`, so `is_plugin_added` answers as in a built
    game). Registries outside the world that scripts fill by attribute are
    kept apart per library: a library's own `#[system]` registrations are
    the ones that appeared while it was loaded (`LoadingGameLibrary`), and
    registries declared with `register_game_registry` (the UI callbacks) are
    put back to what they were before the library added to them. Unloading
    takes all of it out again; the library itself is never
    unloaded. Around both,
    `mod.rs` writes the scene's objects down as scene text and gives them
    their components back by type name.
  - Bevy 0.19.1 details it works around: resources are entities that must
    not be despawned; the type registry has no remove (it is rebuilt);
    automatic type registration lists the types of every library loaded so
    far; a system set removed from a schedule can't be added again (sets
    that may return are emptied and kept); a built schedule holds its sets'
    conditions where only a build pass can reach them.
* **Recompile by restart** (`editor/src/game_build.rs`): an editor built
  without hot reload links a game's code in (`GameCrate`, `game_crate!`,
  `editor_app::game_editor!`). The stock editor on a project that is its own
  package is also this case, once: it builds that project's editor and hands
  over to it (`hand_over_to_project_editor`). `game_build` also owns the one
  state the UI shows for both ways (`CodeState`; with a loaded library
  `hot_reload::code_state` fills it). cargo builds the binary on a thread
  (`--message-format json`: progress, rustc diagnostics, the executable);
  success writes the scene's unsaved changes
  (`.editor/recompile_scene.json`) and the session, starts the new binary
  with the same arguments (`BEVY_EDITOR_RESTARTED`: it waits for the port)
  and quits; the new one reloads the changes as an undo step. On Windows the
  running binary is renamed aside so cargo can write it. Build Game builds
  the game's player the same way, blocking; in an editor with hot reload it
  builds the player on its own (`standalone_player`: `cargo build -p`, a
  statically linked Bevy), in the background when that takes long.
  `editor.open_project` and `editor.new_game` restart the same way onto
  another project (`project_ops::switch_project`,
  `BEVY_EDITOR_SWITCHED_PROJECT`; `editor/src/new_game.rs` writes the new
  game); File > Open Project and New Project open the Project Hub.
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
code naming the path is only listed. A move (or one drag of several
assets, `move_assets`) with all its rewrites is one undo step, a
`history::UndoAction` (`AssetMoves`): undo moves it back through the same
code, which rewrites the references back (nothing named the new path before
the move), redo moves it again. Delete moves into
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
the Hierarchy. Every rename (that row, the Hierarchy's field, an Animator
state's field) ends the same way (`ui/rename.rs`): each field records where
it was drawn in this UI pass, and after the dock pass `end_renames` looks at
this frame's events once: Escape cancels, a mouse press outside the field
keeps the name (a field not drawn this pass, its panel behind another tab,
counts every press as outside). Enter and the fields' own buttons still end
them where they are drawn.

The Assets panel's selection (`AssetBrowserState::selection`) is the files
and folders picked by clicks (Ctrl toggles, Shift takes the range from the
anchor in listing order, `assets::picked`), the active one last; it holds
while that active one is still what the Inspector shows (`InspectedAsset`)
or the selected folder, else the selection is just that one (an import, a
search result or a ping chose it). Dragging one selected file onto a folder
moves the outermost selected paths; Delete… / the Delete key opens one
`Dialog::DeleteAsset { rels }`. Ctrl+D and Delete go to the Assets panel
when it is `key_focus`. A model row's arrow lists its parts
(`model_extract::sub_assets`, kept until files change; an empty answer is
asked again while the model loads) as rows that carry `SubAssetPayload` when
dragged and `model_extract::duplicate` on Ctrl+D / Duplicate (make editable).

A file dropped on the Inspector while it shows an object
(`ui/inspector/drop_target.rs`) goes through
`project_ops::drop_asset_on_inspector`: `project_ops::drop_kind` is the one
classification the Hierarchy, the Scene view and the Inspector share
(`drop_asset_on` does the rest), `inspector_drop` says what will happen or
why not (drawn on the panel while dragging); there a model becomes the
object's own GltfModel instead of a child. Object fields inside the
Inspector take a file they accept first (they draw before the panel's
check, which only sees a payload no field took).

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
