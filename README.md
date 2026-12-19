# Bevy Engine Editor

A Unity-like editor for **Bevy 0.19** that you, and an LLM such as Claude, can drive.

> **Before you get your hopes up:** this is an engine slopped together in free time with AI. I will work on
> it from time to time, so don't get high hopes =)
> If you want a real engine that people work on, go to this one: **[jackdaw](https://github.com/jbuehler23/jackdaw)**.

## Why this might be useful

* **An AI can work in it.** The editor has a JSON-RPC API and an MCP server, so Claude or another agent can
  build scenes, write and recompile Rust scripts, press Play, take screenshots and read the logs, in the same
  editor you have open ([docs/LLM_CONTROL.md](docs/LLM_CONTROL.md)).
* **Make, edit and preview shaders**, your own or the ones an AI wrote: a WGSL file per object, reloaded when
  it is saved, with a live preview ([docs/SHADERS.md](docs/SHADERS.md)).
* **Make, edit and preview scenes**, your own or the ones an AI made: what the AI builds through the API you
  can move and tune in the Inspector, and it can pick up what you arranged by hand.
* **You can check and undo what the AI did.** Its scene changes are undo steps like yours, it can show you a
  screenshot of the result, and Play restores the scene on Stop.
* **Rust game code without restarting the editor.** Save, press Recompile, and a few seconds later the new
  code runs in the open editor ([docs/RUST_SCRIPTING.md](docs/RUST_SCRIPTING.md)).
* **Everything is a plain file.** Scenes, prefabs and materials are readable text (RON) that diffs in git and
  that an LLM can read and write; your game stays a normal Bevy crate and builds into its own executable.
* **Familiar if you come from Unity.** Hierarchy, Inspector, prefabs with overrides, Animator, Play mode, and
  a Unity → Rust table in the scripting guide.
* **A look inside an existing Bevy game.** Attach the editor to any Bevy 0.19 game to see its live entities,
  components, resources and every system in run order ([docs/ATTACH_YOUR_GAMES.md](docs/ATTACH_YOUR_GAMES.md)).

## What is in it

* **Rust game code that reloads while the editor runs** – a project's game is
  a normal Bevy crate (plugins, components, systems). Save a `.rs` file and
  press **⟳ Recompile** (Ctrl+R; or turn on Auto Recompile in Preferences):
  the running editor compiles it in the background and swaps it in, like
  Unity reloads scripts: the window, scene, selection, undo history and
  unsaved changes stay. Edits to function bodies take a few seconds, edits to
  types a full build of the game's crate; a compile error changes nothing
  and shows in the Console and the Code tab. Your reflected components show
  in the Inspector and are saved with scenes, so one person (or an LLM) can
  write the code while another places objects, tunes values and previews
  animations ([docs/GAME_CODE.md](docs/GAME_CODE.md)).
* **Scene editor** – dockable Scene / Hierarchy / Inspector / Assets / Console /
  Systems / Profiler / Code panels, a translate/rotate/scale gizmo,
  click and drag-rectangle selection, a picture-in-picture preview of the selected
  game camera, drag-and-drop reparenting and reordering, undo/redo, multi-object
  editing (an edited field changes on every selected object; a "mixed: N"
  badge lists the fields that differ between them), component
  copy / paste / reset (⚙ on each component), multi-object duplicate/delete,
  and reload of a scene file changed on disk. The editor reopens your last
  scene with the camera, the window and the panel layout where you left them
  (Window ▸ Reset Layout gives Unity's arrangement back).
* **Object fields like Unity's** – a field that names a file (a script, material,
  texture, model, prefab, shader, sound) or a scene object shows its icon, name
  and type ("📜 trigger_zone (Script)", "None (Texture)", "Missing (Model)").
  Drop a file from Assets (an object from the Hierarchy) onto it, click it to
  find it (the file in Assets, the object in the Hierarchy, highlighted), double-click
  to open it, ☉ to pick from the project's matching files or the scene's
  objects. Your own components get them with `#[reflect(@AssetField::Image)]` on
  a field ([docs/COMPONENTS.md](docs/COMPONENTS.md#object-fields)); `Entity` fields
  always do.
* **Data assets like Unity's ScriptableObject** – a game's own reflected type
  saved as a file (`*.asset.ron`): Assets ▸ Create ▸ Data Asset, edited in the
  Inspector, pointed at by `DataRef<T>` fields (an object field that only takes
  files of that type), live while playing; `editor.create_asset` /
  `editor.data_asset` for an LLM. Scenes open safely without the code that made
  them: a game's components the editor doesn't have are kept as "Missing"
  cards and saved back unchanged, a missing field takes its default, an
  unknown one is dropped. Runtime-only state (`#[reflect(LiveState)]`) shows in
  the Inspector but is never saved ([docs/DATA_ASSETS.md](docs/DATA_ASSETS.md)).
* **Scene view like Unity's** – its bar has Pivot / Center (Z) and Global / Local
  (X) for the handles, Snap with the move / rotate / scale increments, and 2D;
  the Select / Move / Rotate / Scale tools sit in its corner, and the
  orientation gizmo in the other: click an axis to look from that side (Top,
  Right, Front…), the centre or the label for Persp / Iso, Shift+click the
  centre for a free perspective view, right-click for the list of views.
  A click selects what is under it, Shift+click adds or removes, and
  Ctrl+click picks what has no mesh to click: trigger and other colliders,
  particle emitters. Its **UI** toggle shows the game's UI over the Scene
  view while editing, in the Game view's frame, where UI objects are
  selected, moved and resized as in the Game view.
  Right-click the Hierarchy to create objects (on a row: under it). The
  Hierarchy's top row is the open scene, like Unity's: its name (* when
  unsaved), its arrow folds the objects away, drop an object on it to make it
  a root, right-click for Save / Save As / Set as Startup Scene / Show in
  Assets.
* **Changes from other programs** – the editor watches the project folder
  (the OS reports each change, no timers): an edited `project.ron` is adopted,
  the open scene reloads (or asks first when it has unsaved edits), the Code
  tab reloads its file and the Assets panel its listing, also for files an
  LLM writes with its own tools. While playing they wait until Stop, like
  Unity. Loaded assets reload through Bevy's own watcher; `editor.refresh`
  re-reads everything by hand.
* **FBX models like Unity's** – drop an `.fbx` into assets/ and use it like a
  `.glb`: drag it into the Scene view or the Hierarchy, `editor.spawn` it,
  play its takes with `ModelAnimation` (pick the take in its clip field). The editor
  converts it (ufbx) into a GLB in Y-up metres with the hierarchy, materials
  and embedded or nearby PNG/JPEG textures, skinning, blend shapes and one
  clip per take; scenes store that GLB, so renaming the FBX keeps them
  working. A changed FBX reimports on its own. Builds ship the GLB, not the FBX.
* **Model Import Settings like Unity's** – select a `.fbx`, `.glb` or `.gltf`
  in the Assets panel: tabs Model (Scale Factor for FBX, blend shapes, mesh
  stats), Rig, Animation (every clip with its frames and length, Loop Time)
  and Materials, with Revert / Apply. A live preview at the bottom (drag the
  splitter) shows the model on a grid: drag to orbit, wheel to zoom. Pick a
  clip and it plays there, with play / pause, a timeline to scrub,
  "0:12 (50.4%) Frame 12" and a speed slider; drop another model on it to
  see the clip on that model.
* **Model sub-assets, extract and duplicate like Unity's** – a model's
  materials, embedded textures, meshes, skeleton root and clips are listed as
  its sub-assets (`editor.model_sub_assets`). The Materials tab's *Extract
  Textures...* writes the embedded textures out as images, *Extract
  Materials...* writes editable `.material.ron` files and remaps the model's
  slots to them (`<model>.materials.ron`, shipped with builds: every object
  showing the model and the built game use them); a slot takes any material
  file dropped on it, *Remove remap* goes back. *Duplicate (make editable)* on
  a clip writes `<clip>.anim.glb` (the skeleton and that clip, keys copied
  exactly), which every clip field, the Animator and retargeting take.
* **Texture Import Settings like Unity's** – select a `.png` / `.jpg`: Texture
  Type (Default, Normal map, Sprite (2D and UI)), sRGB, Alpha Source, Alpha Is
  Transparency, Read/Write, Generate Mip Maps, Wrap Mode (per axis), Filter
  Mode, Aniso Level and Max Size, with Revert / Apply. They live in Bevy's own
  `<image>.meta` file, so the editor and the built game load the image the
  same way; Apply reloads it everywhere it is used. Unity settings Bevy can't
  do (compression, mip streaming…) are greyed out with the reason. The preview
  at the bottom has RGB / R / G / B / A buttons, a checkerboard behind
  transparency and the loaded size line ("256x256 RGBA8 sRGB, 9 mips, 341.3
  KB"). For an LLM: `editor.texture_settings`, `editor.set_texture_settings`.
* **Play mode like Unity** – ▶ Play runs the scene through its game camera, with
  scripts, behaviours and physics; ⏸ pauses, ⏭ steps a frame, and ⏹ restores the
  scene exactly as it was before Play.
* **Scripts in Rust, like Unity's C#** – game code is plain Rust with Bevy's
  API in the project's `src/` folder (Assets ▸ ➕ ▸ Rust Script makes one).
  Save it in VS Code, press Recompile, and about 4 s later the new code is
  loaded into the running editor: your components are in Add Component and the Inspector, your
  `#[system(Update)]` functions run in Play, compile errors are in the Console
  with file and line. Only your crate compiles; the engine is in DLLs. The
  built game runs the same code. See [docs/RUST_SCRIPTING.md](docs/RUST_SCRIPTING.md)
  (with a Unity → Rust table).
* **Components** – primitives, PBR materials, glTF models, lights, cameras,
  environment, built-in behaviours (Rotator, Oscillator, Mover,
  KeyboardController, FollowTarget), your Rust scripts' components, and optional
  **Rhai scripts** (➕ ▸ Rhai Script creates one
  from a commented template, the Code tab completes the script API while you
  type and has breakpoints (also conditional ones and logpoints) with step
  over / into / out; drag it onto an object
  to attach it). Any reflected
  Bevy component can also be added from the inspector.
* **Project window like Unity's** – the Assets panel has the folder tree on the
  left and the folder's contents on the right (one column when the panel is
  narrow); showing a folder from anywhere (the path, a double-click, an object
  field's click) opens its parents in the tree. Rename (right-click), move
  (drag a file onto a folder in the tree or the listing) and delete like
  Unity: scenes, prefabs, materials, the startup scene and the open scene's
  objects that use the file are updated (scripts that name it are listed);
  Delete lists what uses it and keeps it in `.editor/deleted/`. For an LLM:
  `editor.move_asset`, `editor.asset_uses`, `editor.delete_asset`.
* **Multi-select in Assets** – click picks one file or folder, Ctrl+click adds
  or takes one out, Shift+click picks the range in the listing's order; the
  Inspector shows the last one clicked. Dragging one of them onto a folder
  moves them all, Delete… (or the Delete key) deletes them all after one
  confirmation, and a click on empty space (listing or tree) deselects.
  For an LLM: `editor.select_assets`, `editor.assets_rows`.
* **Models expand like Unity's** – the arrow on a `.fbx` / `.glb` / `.gltf`
  row lists its parts under it: materials, meshes, the skeleton's root and
  every clip. Click one to inspect the model, drag a clip onto a clip field,
  and Ctrl+D or right-click > Duplicate (make editable) copies it into a file
  of its own (a clip an animation file, a material a `.material.ron`, a
  texture an image) and selects it. For an LLM: `editor.expand_model`,
  `editor.duplicate_sub_asset`.
* **Drop a file on the Inspector** – with an object selected, drop an
  Animator Controller, script, material, physics material, sound, shader,
  effect (on a camera), image or model on its Inspector: the component the
  file belongs to is added and given the file (Animator, Script,
  AudioSource3d, ShaderMaterial, PostProcessShader, GltfModel...), or the one
  it has gets it; one undo step. While dragging, the panel's outline says
  whether it takes the file and what will happen.
* **Import by drag and drop** – drag files or folders from Explorer onto the
  editor: they are copied into the Assets panel folder under the mouse (a
  folder in the tree or in the listing, which lights up while you drag),
  anywhere else into the folder the panel shows. Folders copy with
  everything in them, a taken name gets Unity's number (`rock 1.glb`), FBX
  models are converted right away, and the first copy is selected.
  Right-click in the Assets panel (empty space, a folder or a file) for
  Unity's menu: Create (folder, scene, script, material, shader, Animator
  Controller, physics material…), **Import New Asset…** (the OS's file
  picker, several files at once), Show in Explorer, Refresh, and on an item
  Rename… / Delete…. For an LLM: `editor.import_files`, `editor.drop_files`.
* **F2 renames** in the panel you clicked last, like Unity: in the Hierarchy
  the selected object's row becomes a text field; in the Assets panel the
  selected file or folder gets the Rename row (what uses it is updated). Any
  rename (also an Animator state's) ends like Unity's: Enter or a mouse press
  anywhere else (another asset, the Scene view, the Hierarchy, the
  Inspector) keeps the name as one undo step, Escape cancels.
* **Align With View** – GameObject ▸ Align With View (Ctrl+Shift+F) puts the
  selected objects at the Scene view camera's position and rotation; Move To
  View (Ctrl+Alt+F) moves them to the point the view looks at. One undo step.
  For an LLM: `editor.align_with_view`.
* **Move To Ground and scene queries** – the End key drops the selected
  objects onto the surface below (their bounds' bottom on the highest collider
  or mesh under them; one undo step). For an LLM building a level:
  `editor.raycast`, `editor.overlap`, `editor.bounds`, `editor.drop_to_ground`
  (optionally tilted to the surface), `editor.place_between` (beams and ramps
  from two points), and `editor.spawn` with `components` and `from` / `to`.
* **Splines like Unity's Splines package** – GameObject ▸ Spline makes a
  curve (Draw Spline starts an empty one in the Spline tool). Edit Spline in
  its Inspector: click to add knots (on surfaces or the ground), drag knots
  (Ctrl: onto surfaces) and tangents, Alt+click the curve to insert, Delete
  to remove; Auto, Linear and Bezier (mirrored / continuous / broken) knots,
  open or closed. SplineAnimate moves objects along one (duration or speed,
  once / loop / ping-pong, aligned, with an Inspector preview),
  SplineInstantiate places weighted, seeded random copies of primitives,
  models or prefabs along it, and SplineExtrude sweeps a tube or a road mesh
  (with a collider) along it; all rebuild when the spline changes and run in
  built games. Scripts: `spline_point`, `spline_nearest`, `spline_play`...
  For an LLM: `editor.spline_create`, `editor.spline_set`,
  `editor.spline_add_knot`, `editor.spline_sample`. See
  [docs/SPLINES.md](docs/SPLINES.md).
* **Terrain like Unity's** – GameObject ▸ 3D Object ▸ Terrain makes a
  terrain with its own data file (`assets/terrains/*.terrain`) and a
  heightfield collider. Its Inspector card has Unity's tools: Raise / Lower
  (Shift lowers), Set Height (Ctrl+click picks a height), Smooth, Paint
  Texture (up to four layers; drop images on the layer list) and Settings
  (heightmap resolution, resampled). The brush circle lies on the ground in
  the Scene view; each stroke is one undo step. Scripts get
  `terrain_height(x, z)`. For an LLM: `editor.terrain_create`,
  `editor.terrain_generate` (noise hills in one call), `editor.terrain_brush`,
  `editor.terrain_height`, `editor.terrain_layers`. See
  [docs/TERRAIN.md](docs/TERRAIN.md).
* **Mesh Boolean** – ProBuilder's Boolean tool: GameObject ▸ ProBuilder ▸
  Boolean ▸ Union / Subtract / Intersect on the two selected objects (the
  first selected is A), or the Mesh Boolean window (drag objects in, Keep
  originals, Apply). The result is a new object with an editable mesh: cut
  faces merge back into whole polygons, materials, smoothing groups and UVs
  are kept, one undo step. Works on ProBuilder meshes, primitives and model
  parts (closed meshes). See [docs/MODELING.md](docs/MODELING.md#boolean-operations).
  For an LLM: `editor.mesh_boolean`.
- **UI like Unity's** (GameObject ▸ UI): Canvas (with its scaler; Screen
  Space or World Space, a clickable UI on a rectangle in 3D),
  RectTransform anchors / pivot, Image, Text, Button, Toggle, Slider,
  Scrollbar, Scroll View (Elastic / Clamped movement, inertia, scrollbars
  that hide), Mask and layout groups, saved as scene objects and shown in
  the Game view while editing; scripts get `on_click()` /
  `on_value_changed(value)`. `editor.ui_layout` gives every UI object's
  rectangle on screen. The Inspector shows Unity's Rect Transform card with
  anchor presets; in the Game view (and in the Scene view, with its UI
  toggle on) a click selects a UI object, dragging moves it (with the rest
  of the selection), its handles resize it, outside a corner rotates it and
  its pivot circle moves the pivot; Visualize draws the keyboard / gamepad
  navigation arrows.
* **Assets grid** – the Assets panel's **Grid** toggle shows tiles like Unity's
  Project window: image thumbnails (decoded at 128 px on a background thread),
  a shaded ball per material that follows live edits, and icons for the rest;
  the slider sets the tile size. Drag, click, double-click and the context menu
  work as in the list.
* **Material assets** – `.material.ron` files shared by every object that uses
  them, like Unity's `.mat`: ➕ Material in Assets, drag one onto an object,
  click it to edit it in the Inspector (all users update live; Ctrl+Z undoes
  it like any edit), with a live 3D preview (sphere or cube, drag to turn;
  `.wgsl` shaders get one too). See
  [docs/COMPONENTS.md](docs/COMPONENTS.md#sharedmaterial--editor_runtimematerial_assetsharedmaterial).
* **Custom shaders** – a ShaderMaterial component gives any object its own WGSL
  file, hot reloaded on save, with a small prelude and sample shaders
  (hologram, toon, dissolve, gradient, rainbow, water). See [docs/SHADERS.md](docs/SHADERS.md).
* **Standard component library** – audio sources, glTF animation playback,
  camera effects (HDR, bloom, tonemapping, fog), HUD text, CPU particles
  (Unity's Particle System modules, with trails, mesh particles, lights,
  sub emitters and force fields), line and trail renderers, object pools, lifetimes and spawners, all
  scriptable; instantiate and pools from Rust too ([docs/EFFECTS.md](docs/EFFECTS.md)).
  Every built-in component is listed in
  [docs/COMPONENTS.md](docs/COMPONENTS.md); try `scenes/gameplay_demo.scn.ron`,
  and `scenes/ui_demo.scn.ron` for the game UI (a settings menu),
  `scenes/UiWorldSpaceDemo.scn.ron` for a world-space canvas.
* **Rigs and retargeting like Unity's** – a model's Rig tab sets its Animation
  Type (None / Generic / Humanoid, with an auto-mapped, editable avatar). Any
  clip field can play another model's clip, `"models/wolf_corrupted.fbx#run"`:
  Generic matches node names below differently named roots, Humanoid plays
  through the avatars (other bone axes and proportions). Settings ship with
  the game in `<model>.rig.ron`. See
  [docs/COMPONENTS.md](docs/COMPONENTS.md#clip-references-and-rigs).
* **Animator like Unity's** – an Animator component plays a model through an
  Animator Controller file (Assets ▸ Create ▸ Animator Controller): Float /
  Int / Bool / Trigger parameters, states with clips, transitions from a state
  or Any State with conditions, crossfades and exit times. Edited in the
  **Animator window**, a node graph like Unity's (orange default state, Entry /
  Any State / Exit, transition arrows; create states from any model's clips
  or by dropping a clip on the graph, Make Transition, drag, pan, zoom; the running state and its progress show
  live with the parameters, which can be set while playing), or as lists in
  the Inspector; every edit is undoable. Scripts set the parameters
  (`anim_set_float("Speed", 3.0)`, `anim_trigger("Jump")`). **Blend trees**
  (1D, 2D Simple Directional, 2D Freeform Directional / Cartesian, nested,
  with Unity's weight algorithms and clips kept in sync, a line / plane
  preview in the window), **layers** (Override / Additive, weight, an
  **Avatar Mask** of ticked bones: legs run on the base, the head or upper
  body plays on a masked layer; `anim_set_layer_weight`) and **animation
  events** (a function name and argument at a time of a state, fired once per
  loop to `fn on_anim_event(name, arg)` and as a Bevy message). See
  [docs/COMPONENTS.md](docs/COMPONENTS.md#animator--editor_gameplayanimatoranimator).
* **Animation window like Unity's** – Window ▸ Animation (Ctrl+6) makes and
  edits **property clips** (`*.anim.ron`) that animate any field of an object
  and its children (a door's rotation, a light's intensity, a UI colour, a
  material parameter): Preview (scrub without Play; the scene goes back
  exactly), Record (Inspector or gizmo changes become keys), Add Property,
  a Dopesheet (select, box-select, drag, delete, copy / paste keys) and a
  Curves view with tangent handles (Auto, Free, Linear, Constant, Broken),
  animation events calling the object's script. An **Animation** component
  plays them (`anim_clip_play("door_open")`), and an Animator state can use
  one as its Motion (also on an object without a model). See
  [docs/ANIMATION_RIGGING.md](docs/ANIMATION_RIGGING.md#property-clips-and-the-animation-window).
* **Animation Rigging (IK) like Unity's** – constraints that adjust the
  animated pose every frame (also while editing, so dragging a target shows
  the result): **Two Bone IK** (a hand or foot reaches a target, the elbow or
  knee bends to a hint), **Chain IK** (FABRIK or CCD over any number of bones,
  cone and hinge joint limits for robots), **Look At** (one bone, or spine,
  neck and head sharing the turn, with angle limits) and **Foot Placement**
  (feet stand on the colliders under them, tilted to the slope, the pelvis
  lowers so the lower foot reaches; two legs or four). Bones are picked from
  the model's skeleton in the Inspector, with Auto buttons; the selected rig
  draws its chains, targets and foot rays in the Scene view. Scripts blend
  them (`ik_weight("LookAt", 0.5)`); `editor.ik_add` / `editor.ik_info` set
  them up over the API. See [docs/ANIMATION_RIGGING.md](docs/ANIMATION_RIGGING.md).
* **Hitboxes and ragdolls like Unity's Ragdoll Wizard** – Create Hitboxes on
  a model's Inspector card puts a capsule or box collider under each main
  bone (a humanoid's avatar bones, else the bones named like a head, spine,
  hips, arms and legs, or the ones you tick), sized from the bones and the
  mesh, with a name and damage multiplier that hits report (head 2x, torso,
  limb). In Play they follow the animated pose, never push the character
  controller, and raycasts report the hitbox, its bone and its character.
  Create Ragdoll ties them with joints (ball, hinge for elbows and knees, the
  mass shared out); `this.ragdoll(true)` turns it on. `editor.create_hitboxes`
  / `create_ragdoll` / `ragdoll` over the API. See
  [docs/PHYSICS.md](docs/PHYSICS.md#hitboxes-unitys-child-colliders-on-bones).
* **Clip fields like Unity's** – a state's Motion and `ModelAnimation.clip`
  are object fields for an animation clip: "idle  (creature_wolf.fbx)", drop a
  clip (or a model) from the Assets panel on it, or ☉ for a searchable picker
  with every clip in the project, the object's own model's first. Picked clips
  are stored as `"<model>#<clip>"`, so a controller plays on any model (other
  models' clips are retargeted); a plain clip name a model lacks gets a
  warning and a one-click Fix. See
  [docs/COMPONENTS.md](docs/COMPONENTS.md#the-clip-field).
* **Prefabs** – right-click ▸ Save as Prefab turns any object tree into a reusable
  scene file; instances update when the prefab changes, and can be unpacked.
  Changes made inside an instance are saved as overrides (like Unity), per
  property (moving an object overrides its position only, so the prefab's
  later rotation change still arrives), including objects added to it (a
  green "+" in the Hierarchy) or deleted from it. The instance header's
  Overrides dropdown lists every change with the prefab's value next to it,
  each with Revert and Apply, plus Revert All / Apply All; a component's
  overridden properties show in bold blue with Apply / Revert on right-click.
  A part of a nested prefab or of a variant's base can be applied to its own
  prefab or as an override into the outer prefab (the variant). Unpack,
  Unpack Completely, Select Prefab Asset and Replace Prefab Asset as in Unity.
* **Prefab Mode** – like Unity's: double-click a prefab in Assets to edit it
  by itself; Open on an instance's Inspector header (or Open Prefab in the
  Hierarchy's right-click menu) opens it **in context**: the rest of the scene
  stays visible around it (Context: Normal, Gray or Hidden), not editable.
  The Hierarchy shows a breadcrumb
  (Scene › Lamp › Bulb for a nested prefab) with a back arrow; the Scene view
  shows the prefab, with a bar for Save and Auto Save (on by default).
  Leaving returns to the scene exactly as it was (unsaved changes, selection,
  camera, undo history) and every instance updates, keeping its overrides.
  With Auto Save off, leaving asks Save / Don't Save / Cancel. Play leaves
  Prefab Mode first.
* **Prefab Variants** – Assets ▸ Create ▸ Prefab Variant (on a selected
  prefab), or drag a prefab instance from the Hierarchy into Assets and pick
  Prefab Variant: a prefab based on another plus its own overrides. Base
  changes reach every variant except the values it overrides; variants of
  variants chain; cycles are refused and reported. In Prefab Mode of a variant
  its overrides show in blue with Revert and Apply to base; objects added
  under the base's objects belong to the variant and follow the base's
  changes; deleted base objects stay deleted. Variants show
  "(variant of …)" in Assets and "Prefab Variant of <base>" in the Inspector.
* **Models are instances like Unity's** – a placed model shows the file's
  nodes directly under it (no extra "Scene0" level). Renaming a bone, moving or
  hiding a part, adding a collider or script to a part are saved with the scene
  as model overrides and survive reload, reimport and Play / Stop; each
  overridden component gets a blue bar and Revert, the model object Revert all.
  Renamed bones keep animating (animation binds by the file's names).
* **Game view** – like Unity's: aspect menu (Free, 16:9, 16:10, 4:3, 21:9,
  9:16, 1920x1080, 1280x720, 1080x1920; letterboxed, fixed sizes pixel-exact),
  Maximize, Maximize On Play and a Stats box (FPS, resolution, visible meshes,
  triangles, lights, entities). It shows the game camera while editing too.
* **Go to Definition / Find References** – Ctrl+hover a name in the Code tab
  for a card with its declaration and docs, Ctrl+click or F12 to jump there,
  right-click or Shift+F12 to list every use, Alt+Left to come back.
* **Search everything (Ctrl+K)** – one box for scene objects, asset files, code
  symbols and editor commands, ranked like an IDE's quick open (`>` commands,
  `o:` objects, `a:` assets, `c:` code); Enter selects the object, opens the
  scene or file, or runs the command. `editor.search` does the same for the LLM.
* **Console** – level filters with counts, search, Collapse (repeated messages
  counted), a detail pane for the selected message, Clear on Play and Error Pause
  (Play pauses at the first error, e.g. a script error), and 📄 links to the file
  and line a message names.
* **Profiler** – the most expensive systems (with jump-to-code), per-phase frame timings (First, PreUpdate, Update, PostUpdate,
  render wait), editor UI cost, entity/asset counts, CPU and memory.
* **Recorder** – Window ▸ General ▸ Start Recording (or `editor.record`): the editor window to an H.264 `.mp4`
  through ffmpeg, captured from the GPU, so it records while the window is in the background (like Unity's Recorder).
* **Presets** – save any component's values as a `.preset.ron` (a component's
  menu ▸ Presets) and apply them to other objects, like Unity's Presets.
* **Input Debugger** – keys held, mouse, each gamepad's sticks, triggers and
  buttons, and every input action's live value and bindings.
* **Physics Debugger** – collider filters (static / dynamic / kinematic /
  triggers / sleeping), contact points and normals, body and contact counts
  while playing, and the selected body's mass, velocities and contacts.
* **Physics** – Unity-style `RigidBody3d`, `Collider3d` and
  `CharacterController3d` powered by avian3d, collider gizmos, and physics in
  scripts (velocity, impulses, raycasts, collision callbacks). Unity's
  physics queries (`Physics.Raycast`, `SphereCast`, `CapsuleCast`, `BoxCast`,
  `OverlapSphere` / `Box` / `Capsule`, `Check...`) with the project's layers,
  Ignore Raycast and trigger rules, for Rust games (`PhysicsQueries`) and
  scripts alike; the End key (Move To Ground) drops selected objects onto the
  surface below them. The collider
  card's **Edit Collider** button puts Unity's dots on the shape in the Scene
  view: drag a box face, a radius or a capsule's end, and the opposite side
  stays put. The character controller moves like Unity's: by a velocity
  from code (`SimpleMove`), gravity per character, step offset and slope
  limit, knock-back pushes, collision flags and hits, and landed /
  left-ground / hit messages and script callbacks. See [docs/PHYSICS.md](docs/PHYSICS.md).
* **Modeling (ProBuilder)** – GameObject ▸ ProBuilder ▸ New Shape makes
  editable meshes (cube, plane, cylinder, cone, icosphere, torus, straight and
  curved stairs, arch, pipe, prism, door) whose parameters stay editable in the
  Inspector; ProBuilderize turns primitives, meshes and models into them. **Edit
  Mesh** selects vertices, edges or faces in the Scene view (hover, click,
  Shift+click, rectangle), moves / rotates / scales them with the gizmo
  (Shift+drag extrudes), and extrudes (as a group or per face), insets,
  bevels, subdivides, merges, triangulates, mirrors, connects, bridges,
  loop-cuts, fills holes, collapses, welds, flips, deletes or detaches them,
  sets material slots, smoothing groups, vertex colours and the pivot, each
  one undo step; Select Loop / Ring / Grow / Shrink / Hole help pick. Faces
  have ProBuilder's Auto UV settings (world space, fill, scale, offset,
  rotation) and a small **UV Editor** window drags their UVs over the
  texture. **Poly Shape** draws an outline on a surface and pulls it up into
  a prism (floors, walls, platforms). The meshes render and collide in built
  games and export to `.glb`; `editor.promesh_*` and `promesh_*` script
  functions let an LLM or a script model too. See [docs/MODELING.md](docs/MODELING.md).
* **Lighting** – Unity's Lighting window (Window ▸ Rendering ▸ Lighting):
  the scene's sky (Unity's procedural skybox following the sun, a cube map, a
  panorama or six images), its sun, ambient light from the sky, a gradient or
  a colour, and reflections from the sky (filtered by roughness) or a cube
  map; the sky lights the scene through Bevy's environment maps, made again
  only when settings change or the sun moves (a script turning the sun is a
  time of day). **Reflection probes** (GameObject ▸ Light ▸ Reflection Probe)
  bake what they see into `assets/lighting/<scene>/` (KTX2 files built games
  load) with Generate Lighting, or render while playing (Realtime: On Awake,
  Every Frame, `probe_render` from scripts). The Scene view shows the sky
  (its Skybox toggle) and the probes' boxes; `editor.lighting` /
  `editor.lighting_bake` for LLMs. See [docs/LIGHTING.md](docs/LIGHTING.md).
* **NavMesh** – Unity's AI Navigation: a `NavMeshSurface` (GameObject ▸ AI ▸
  NavMesh Surface) bakes the scene's meshes or colliders into a navigation
  mesh the Recast way (agent radius, height, max slope, step height; ramps,
  stairs, holes around obstacles, bridges over the ground; big convex
  polygons with detail heights over hills) saved as a `.navmesh` file that
  built games load; the Scene view draws it with each area's colour.
  Generate Links makes drop-down and jump-across links, `NavMeshLink`
  connects any two places (a ladder, a gap), `NavMeshObstacle` carves a hole
  where it stands (or is steered round), areas with costs come from
  `NavMeshModifier`s and `NavMeshModifierVolume`s (Project Settings ▸
  Navigation). A `NavMeshAgent` walks to `this.set_destination(v)` along the
  cheapest path, crossing links with an `OnLink` state and link events
  (`on_nav_link_start` / `on_nav_link_end`), or steers a
  `CharacterController3d`; `nav_path` / `nav_nearest` for scripts, and
  `editor.navmesh_bake` / `navmesh_path` (with the links on the way) /
  `navmesh_info` for LLMs. See [docs/NAVIGATION.md](docs/NAVIGATION.md).
* **Third-person player in one click** – GameObject ▸ Character ▸ Third Person
  Player (like Unity's Starter Assets): a character that walks where the
  camera looks and jumps, and a `ThirdPersonCamera` that orbits it with the
  mouse or right stick, zooms with the wheel and stays out of walls. Like
  Cinemachine's 3rd Person Follow it can sit over a shoulder (shoulder
  offset, camera side, vertical arm) and blend to an aim mode (field of view,
  distance, mouse sensitivity); game code and scripts turn it, aim it or cut
  it after a respawn (`CameraRigRequest`, `camera_aim` / `camera_look`).
  Camera shake is Cinemachine Impulse: `CameraImpulse` /
  `CameraImpulseSource` / `camera_impulse(strength, seconds)`, felt by any
  game camera with `CameraEffects`. Try
  `sample_project/assets/scenes/third_person_demo.scn.ron`.
* **Scatter brush (level design)** – Window ▸ Scatter Brush, like Unity's
  Prefab Brush: drop prefabs, models or scene files on its palette (or add
  primitives), give each a weight, press Paint and left-drag over terrain,
  floors or any mesh. Objects land on the surface with random scale, Y
  rotation and tilt, optionally aligned to the slope, at a density and a
  minimum spacing, skipping slopes steeper than a limit; Shift+drag erases
  only what the brush painted, Ctrl+drag re-randomizes it, each stroke is one
  undo step. `editor.scatter` does the same for an LLM (a stroke at a point or
  along points, with a seed). See [docs/LEVEL_DESIGN.md](docs/LEVEL_DESIGN.md#scatter-brush).
* **Understand existing games** – attach the editor to any Bevy 0.19 game and see
  its live entities, components, resources, states and every system of every
  schedule in run order, with a free camera and pause/step.
* **Code navigation** – a Code tab with a file tree, symbol search, syntax-highlighted
  source and in-place editing of scripts / shaders, plus 📄 jump-to-source buttons on
  components, systems and resources, and 🔗 "Used by" lists: which systems read, write or
  filter by a component or resource, each linked to its line. The **Code Map** tab shows a
  game's architecture: each plugin, the systems it registers per schedule, and the data
  each system reads / writes / filters by (click a type to see everything that uses it). See [docs/CODE_NAVIGATION.md](docs/CODE_NAVIGATION.md).
* **LLM control** – a JSON-RPC API (Bevy Remote Protocol plus `editor.*` methods)
  and an MCP server, so Claude can build scenes, take screenshots, play, read
  logs and inspect systems. It can also click, drag, scroll and type in the
  editor UI (`editor.ui_*`, synthetic input: the real mouse never moves; it
  finds buttons, rows and fields by their text with `editor.ui_find`), and
  `bevy-editor --background` keeps the window behind yours, so it can work while
  you use the PC. See [docs/LLM_CONTROL.md](docs/LLM_CONTROL.md). Regression test of every method:
  `python tools/api_smoke_test.py --url http://127.0.0.1:15702`.
* **Build** – File ▸ Build Settings (Ctrl+Shift+B: Scenes In Build, the startup scene as index 0) copies the player, `project.ron` and the assets
  into `<project>/build/<name>/`. Like Unity it ships only what the Scenes In Build use (Strip unused assets, on by default:
  references followed through prefabs, materials, controllers, scripts' string paths, shader imports, model textures),
  plus everything in `assets/resources/`; `build_report.txt` lists every file, its size and what uses it
  (`editor.build_dependencies` shows the list without building).
* **Audio Mixer like Unity's** – Window ▸ Audio ▸ Audio Mixer: `*.mixer.ron` files with a group tree (Master ▸ Music /
  SFX / UI / Voice ...), dB faders, mute / solo / bypass, snapshots with timed transitions and exposed parameters
  that scripts set (`mixer_set("MusicVolume", -12.0)`, `mixer_transition("Paused", 0.5)`); an AudioSource3d's
  Output picks a group. Editing while playing is heard at once. See [docs/AUDIO.md](docs/AUDIO.md).
* **Project Settings like Unity's** – Edit ▸ Project Settings opens a tab next
  to the Inspector (dock it anywhere) that edits `project.ron` by category, and
  like Unity's has no Save button: a change applies when you finish it (let go
  of a drag, leave a field, click): **Player** (name, startup scene, the game's window
  size, transparent window, VSync), **Quality** (shadow resolution, distance,
  cascades, soft shadows), **Input** (actions and bindings with Listen; Unity's
  interactions Press / Hold / Tap / Slow Tap / Multi Tap on an action or a binding,
  the mouse wheel as a button, per-direction presses of WASD),
  **Physics** (gravity, collision layers and the Layer Collision Matrix),
  **Tags**, **Time** (target frame rate and maximum allowed timestep for the
  regular frame, fixed timestep for physics, time scale while playing),
  **Audio** (global volume), **Editor** (code folders) and **Script Order**
  (Unity's Script Execution Order: which scripts' start() and update() run
  first). The editor uses a change at once, Play and the
  built game use the same values; `editor.set_project_settings` for an LLM
  (`{"physics": {"gravity": [0, -3, 0]}}`), and a hand edit of the file is
  picked up too. Project Settings ▸ Resources shows the world's other
  resources live (gravity, the timestep and the volume are on their own
  pages: one place each). The Systems panel lists the scene's scripts in the
  order they run, then every schedule's systems in run order.

## Quick start

You need the [Rust toolchain](https://rustup.rs) (the pinned Bevy 0.19.1 needs a recent stable) and, on Linux,
[Bevy's system packages](https://github.com/bevyengine/bevy/blob/main/docs/linux_dependencies.md). The first
build compiles Bevy and takes a while; later ones are quick. `.cargo/config.toml` limits cargo to 2 parallel
jobs: raise `jobs` there (or pass `--jobs <n>`) for a faster first build.

```sh
cargo run --bin bevy-editor                                  # the Project Hub (pick or make a project)
cargo run --bin bevy-editor -- --project sample_project      # the sample project (12 Rust scripts)
cargo run --bin bevy-editor -- --project games/arena_test    # a game in the engine's workspace
cargo run --bin bevy-player -- --project sample_project      # run a project without the editor
```

A project with Rust code of its own (the sample project, anything the Hub's
New Project makes) is compiled when it first opens: the editor builds that
project's own editor, restarts into it once, and from then on a changed script
is compiled and loaded in place when you press **⟳ Recompile** (Ctrl+R).
[docs/RUST_SCRIPTING.md](docs/RUST_SCRIPTING.md) is the guide;
[docs/FIRST_GAME.md](docs/FIRST_GAME.md) walks through a first game inside the
engine's workspace (`--new-game "My Game"` makes one in `games/my_game`).

**The Project Hub** (Unity Hub's start screen) shows when `bevy-editor` starts
without `--project`: the recent projects (most recently opened first, with a
Rust tag for projects with Rust code; a project whose folder is gone is dimmed
and can be removed from the list), the projects bundled with the editor
(`sample_project`, `rust_sample` in the packaged build), **Open**, **Open
Other…** (any folder with a `project.ron`) and **New Project…** (name,
location, template). Opening a project starts the editor on it and closes the
hub; File ▸ Open Project… / New Project… in the editor go back to it. The
recent list is yours, in `%APPDATA%/BevyEditor/projects.ron`
(`~/.config/BevyEditor/` elsewhere), next to `preferences.ron`; every editor
start on a project adds it, automated runs (`--background`, `--hidden`) don't.
Flags: `--hub` shows the hub even with `--project`, `--hub-new` opens it on the
New Project form, `--hub-screenshot <png>` saves a picture of it after 30
frames and quits (tests, with `--hidden`). `--new-project <dir> --template
third_person --name "My Game"` makes a project from a template and opens it
without the hub's window (the templates: docs/RUST_SCRIPTING.md, section 19).
`--background` / `--hidden` without
a hub flag still open `sample_project`, as automated runs always did, and so
does `--no-hub` (what `bevy-editor-mcp launch` passes without a project).

Always build through the whole workspace (`cargo run --bin …`, `cargo build --workspace`), never with `-p`: one
crate alone resolves other Bevy features, which rebuilds Bevy and no longer fits the game's code. The default
(dev) profile is already optimized and is the one to work in: it keeps the incremental builds that make code
reloads fast. On Windows start the dev editor with `cargo run` (or `bevy-editor-mcp launch`): they put Bevy's
shared library on the path, a double-click on `target/debug/bevy-editor.exe` does not
([docs/GAME_CODE.md](docs/GAME_CODE.md#platforms)).

A self-contained editor to copy to another machine is the build without the shared Bevy library:
`cargo build --workspace --release --no-default-features`, then `bevy-editor` and `bevy-player` from
`target/release/`. It needs no Rust for projects without Rust code; for a project with Rust code it needs the
engine's source next to it and a Rust toolchain ([docs/RUST_SCRIPTING.md](docs/RUST_SCRIPTING.md#1-what-you-need)).

Controls: right mouse + WASD to fly, Alt + left mouse to orbit, middle mouse to pan,
wheel to zoom, F to frame, Q/W/E/R for tools, Ctrl+Z/Y undo/redo, Ctrl+S save,
Ctrl+P play. The toolbar's 2D button switches the Scene view to 2D (sprites;
drag to pan, wheel zooms toward the cursor); a game whose cameras are all 2D
opens that way. Help ▸ Controls lists them all.

## A project

```
my_game/
  project.ron            Project Settings: name, startup scene, window, quality, input, physics, tags, time, volume
  Cargo.toml, src/       the game's Rust code (made by Create ▸ Rust Script; see docs/RUST_SCRIPTING.md)
    lib.rs               pub fn plugin(app), one `mod` line per script
    spinner.rs           a script: components and #[system] functions
  assets/
    scenes/main.scn.ron  scenes (Bevy dynamic-world RON, small and readable)
    models/*.glb, *.fbx  drag into the Scene view or double-click (an FBX gets
                         robot.fbx.import.ron beside it and a generated GLB in
                         assets/_imported/, both hidden in the editor)
    textures/*.png       right-click ▸ Apply as texture
    scripts/*.rhai       optional Rhai scripts: attach with a Script component
    shaders/*.wgsl       right-click ▸ Apply shader to selection
```

## Attach to an existing Bevy 0.19 game

```toml
# game Cargo.toml
[features]
editor = ["dep:editor"]
[dependencies]
editor = { path = "../BevyEngineEditor/crates/editor", optional = true }
```

```rust
// after DefaultPlugins
#[cfg(feature = "editor")]
if let Some(editor) = editor::EditorPlugin::attached_if_requested() {
    app.add_plugins(editor);
}
```

Run with `cargo run --features editor -- --editor` (or set `BEVY_EDITOR=1`).
The editor opens in its own window. On Windows a second window halves the frame
rate (both windows are paced by the compositor), so for full speed use
`--editor=overlay` (or `BEVY_EDITOR=overlay`, or `EditorPlugin::attached().overlay()`):
the editor is drawn inside the game's window, the game keeps input while the
Game view is under the mouse, and Ctrl+Shift+E hides the panels.
`cargo run -p attach_demo -- --editor` (or `--editor=overlay`) tries it on a tiny game. Without the flag or env var, nothing changes,
so automated runs stay untouched. Build editor-enabled games with their own
target dir (`--target-dir target-editor`), because the editor turns on
`bevy_remote` and `serialize`, which makes Cargo rebuild Bevy.
To capture logs in the Console, also set
`LogPlugin { custom_layer: editor::log_capture::capture_layer, .. }`.

Components only show editable fields if they `#[derive(Reflect)]` and
`#[reflect(Component)]`; others still appear with their name and size.

See [docs/ATTACH_YOUR_GAMES.md](docs/ATTACH_YOUR_GAMES.md) for where to insert
it in each of the games next to this repo and their known quirks. To only read a
game's code, `bevy-editor --source ../some-game` indexes it in the Code tab.

## Layout

What each folder in this repository is:

| Folder | What it is | In git |
|---|---|---|
| `crates/` | The source code of the editor and the engine (Rust). | yes |
| `docs/` | The guides. Start with [RUST_SCRIPTING.md](docs/RUST_SCRIPTING.md). | yes |
| `sample_project/` | The sample project: demo scenes and 12 Rust scripts. The packaged build's `rust_sample` is a copy of it. | yes |
| `games/` | Ten small Bevy games and examples ported into the editor. They are tests that real Bevy code runs in it, and examples of games that live in the engine's workspace ([docs/GAME_CODE.md](docs/GAME_CODE.md)). | yes |
| `tools/` | Python scripts: the API smoke test and the scripts that fill `dist/`. | yes |
| `vendor/` | A patched copy of one third-party crate (the Inspector's widgets). | yes |
| `dist/BevyEngineEditor/` | The build to test: the executables, the engine's source snapshot with its compiled cache, the samples, `README.txt` and `TEST_CHECKLIST.txt`. | no |
| `TestingFeedbackHistory/` | The owner's test notes, one folder per session. | no |
| `target/` | Build output: `target/release` has the executables cargo built; `target/mine` is test projects of automated checks. Can be deleted; cargo makes it again. | no |
| `target-physics/` | Build output too: the compiled crates (the name is historical). Deleting it means compiling Bevy again, about an hour. | no |
| `.cargo/`, `.claude/`, `.mcp.json` | Settings: cargo's, Claude Code's (its working copies while agents run), and the registration of the editor's MCP server. | partly |

`GOAL.md`, `TODO.md` and `DONE.md` are the project's goal, what is being
worked on, and what is finished.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the crate structure, the
scene format, and how undo and play mode work. Scripting in Rust is covered
in [docs/RUST_SCRIPTING.md](docs/RUST_SCRIPTING.md) (games inside the
engine's workspace: [docs/GAME_CODE.md](docs/GAME_CODE.md)); the optional
Rhai layer in [docs/SCRIPTING.md](docs/SCRIPTING.md).

## Status and license

This is a hobby project made in free time with AI (see the note at the top), shared as it is: it is developed on Windows against one pinned Bevy version, tested by
its own test suite (`cargo test --workspace`) and by the games under `games/`, and makes no promise of support.
In-editor code reload is tested on Windows 11 and on Linux, not on macOS (see
[docs/GAME_CODE.md](docs/GAME_CODE.md#platforms); `python tools/reload_smoke_test.py` checks it on a running
editor). [CHANGELOG.md](CHANGELOG.md) has the latest changes,
[CONTRIBUTING.md](CONTRIBUTING.md) how to work on it, [AGENTS.md](AGENTS.md) what a coding agent should know.

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your
option. Third-party code and assets keep their own licenses: `vendor/bevy-inspector-egui` (see its
`VENDORED.md`), the games ported from Bevy's examples and Capture Kit (each game's `CREDITS.md`), and the
sample project's assets (`sample_project/CREDITS.md`).
