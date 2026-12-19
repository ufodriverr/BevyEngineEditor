# Done

Grouped by area; `git log` has the details. All of it is covered by the unit
tests (`cargo test --workspace`) and the API smoke test
(`tools/api_smoke_test.py`, every `editor.*` method).

## Editor and scene editing
- Dockable Scene / Hierarchy / Inspector / Assets / Console / Systems /
  Profiler / Code / Code Map panels; Reset Layout. (Resources is a Project
  Settings page.)
- Owner's test session 2: Ctrl+click picks trigger colliders, mesh-less
  colliders and particle emitters (Shift+click adds); Edit Collider dots
  (box faces, radius, capsule / cylinder ends; the opposite side stays);
  the game's UI shown and edited in the Scene view (UI toggle, the Game
  view's frame); the Code tab's divider drags; Project Settings ▸ Time has
  Target Frame Rate and Maximum Allowed Timestep; Script Order (Unity's
  Script Execution Order) orders scripts' start() / update(); the Systems
  tab explains itself and lists the scene's scripts in run order; every UI
  symbol is drawable (a test checks) and means one thing (☉ pick, ☰ menu);
  ui_demo's toggle tick, input caret and Fullscreen (maximizes the Game
  view, Stop restores it).
- Prototype checkpoint (three parallel agents, merged and tested live):
  FBX import (ufbx to GLB, skins, blend shapes, takes as clips, reimport on
  change, FBX Inspector); the Animator (Unity's Animator Controller as a
  `.animator.ron` file with an Inspector editor, crossfades, script
  parameters); the third-person player (ThirdPersonCamera, camera-relative
  CharacterController3d, GameObject > Character > Third Person Player,
  third_person_demo and prototype_demo with the Fox).
- Owner's test session 3 (four parallel agents, merged and tested live):
  OS drag-and-drop import into the Assets panel, its right-click menus,
  F2 rename; Unity's model Import Settings (Model / Rig / Animation /
  Materials) with a 3D preview and a clip preview (drop another model on
  it); rig types and retargeting (Generic by bone names below the armature,
  Humanoid through an auto-mapped avatar, "models/x.fbx#clip" references);
  the Animator window (node graph). Fixed: a crash opening a scene with
  unsaved changes (UI actions ran with the UI state checked out), the
  FBX + Animator respawn loop; a crash now leaves .editor/crash.log.
- Owner's test session 4 (five parallel agents, merged and tested live):
  Assets multi-select and deselect on empty space; renames end on Escape or
  a click elsewhere (name selected without its extension); a file dropped
  on the Inspector adds its component; Align With View (Ctrl+Shift+F);
  Create > Scene; model parts as rows in Assets, Duplicate (make editable)
  of a clip / material / texture, Extract Materials / Textures with Unity's
  material remap; Texture Import Settings in Bevy's `.meta` files; Unity
  clip object fields with a picker (own model's clips first) storing
  "model#clip"; model instance overrides (renames, transforms, added
  components on a model's parts survive Play / Stop and reload), no
  "Scene0" node. Fixed: a playing game's UI lost held clicks to the editor
  (egui's pointer capture), so the UI demo's controls didn't react.
- Owner's final-test toolset, session 5 (eight parallel agents, merged and
  tested live through the API): Terrain (TerrainData file, chunked mesh,
  splat layers, heightfield collider, Raise / Lower / Set Height / Smooth /
  Paint brushes, noise generator; TERRAIN.md); Splines (knots, SplineAnimate,
  SplineInstantiate, SplineExtrude, Scene-view knot editing; SPLINES.md); the
  Scatter brush (paint models / prefabs on surfaces with random scale and
  rotation, Shift erases; LEVEL_DESIGN.md); ProBuilder-like modeling
  (ProMesh shapes, vertex / edge / face editing, extrude, inset,
  ProBuilderize, GLB export) and mesh booleans (union / subtract /
  intersect; MODELING.md); NavMesh (NavMeshSurface bake over render meshes,
  terrain and ProBuilder meshes, NavMeshAgent, path queries, script
  functions; NAVIGATION.md); Animation Rigging IK (two-bone, FABRIK / CCD
  chains with cone and hinge limits, look-at / multi-aim, foot placement on
  the ground; ANIMATION_RIGGING.md); `games/arena_test`, a third-person
  arena with the base mechanics of a shooter (own level, one bot) whose
  GAPS.md ranks the tools still missing.
- The arena port's gaps, session 6 (six parallel agents, merged and tested
  live, the arena game moved onto each): CharacterController3d like Unity's
  (Move by velocity, gravity scale, collision flags and hits, Landed /
  LeftGround / ControllerColliderHit messages, step offset, slope limit,
  pushes); physics queries for Rust games and scripts (layers, Ignore
  Raycast, casts, overlaps) and `editor.raycast / overlap / bounds /
  drop_to_ground / place_between`, spawn with components, End = Move To
  Ground; the bot follows NavMesh paths; scenes keep unknown components as
  "Missing" and save them back, missing fields take defaults, data assets
  (ScriptableObject), runtime-only components; LineRenderer, TrailRenderer,
  instantiate from Rust, ObjectPool, play_clip_at_point, GameObject >
  Effects; third-person camera shoulder offset, aim mode, impulse shake,
  orbit requests; HUD centred offsets, world follow offsets, damage numbers,
  hit marker; input interactions (Press / Hold / Tap / SlowTap / MultiTap
  with phases), the wheel as a button, per-direction presses.
- Characters, level building and AI, session 7 (four parallel agents,
  merged, gated and checked live with synthetic input): hitboxes on bones
  and a Ragdoll Wizard (kinematic hitboxes following the pose, a Hitbox
  layer, hit part and damage multiplier in raycast hits, joints and masses,
  one RagdollState enum, `this.ragdoll(on, impulse, point)`); Animator blend
  trees (1D, 2D simple / freeform directional / freeform cartesian, nested),
  layers with Avatar Masks (Override / Additive), animation events
  (`on_anim_event`, AnimationEventFired), a Layers panel and a blend-tree
  view in the Animator window; ProBuilder bevel, bridge, insert edge loop,
  fill hole, merge, triangulate, mirror, pivot, loop / ring / grow / shrink
  selection, Auto UV settings per face, vertex colours, a UV Editor window,
  the Poly Shape tool, promesh_* script functions; NavMesh with Recast-style
  regions (a few big convex polygons), detail heights, off-mesh links
  (NavMeshLink objects and generated drops / jumps), carving obstacles,
  areas with costs (Project Settings > Navigation, modifier volumes,
  avoid_areas), agents crossing links. Lead fixes: `editor.spawn` applies
  parent / position / rotation / scale to Create-menu kinds; the editor
  keeps what it last wrote to a controller or mask file (`written_files`),
  so a file-watcher reload that read the file before an edit can't bring
  the old content back; the Animator window frames a graph when it first
  shows it; the UV Editor opens inside the Scene view's corner.
- Engine parity, session 8 (five parallel agents while the owner's round-3
  test was pending; merged, gated, checked live with synthetic input):
  **Shader Graph** (`*.shadergraph.ron` loaded as a Bevy `Shader`, ~49
  nodes in one data table, Unity-like type coercion, properties in the
  ShaderMaterial's slots, readable generated WGSL with node comments, naga
  checks on every edit, a window with Blackboard / Graph Inspector / Main
  Preview / generated code, its own undo, `editor.shadergraph_*`, a hologram
  demo graph); **Particle System part 2** (`ParticleSystem` in the runtime
  with Unity's modules: bursts, shapes, over-lifetime curves and gradients,
  noise, plane / world collision, sub-emitters, texture sheets, four render
  and sort modes; MinMaxCurve / Gradient editors; the selected system
  previews in the Scene view with Unity's overlay; eight presets; old
  `ParticleEmitter`s convert; `editor.particles*`, script functions);
  **physics** (sphere / capsule / box casts and their `_all` variants,
  QueryTriggerInteraction, a Queries section in the Physics Debugger that
  casts from the Scene view and draws script queries, Rigidbody Info and
  an Apply row while playing, ForceMode / explosion / sleep / kinematic
  moves for scripts, body interpolation); **animation** (moving or renaming
  a model, mask, controller or folder rewrites every reference to it, also
  in open documents; root motion with Bake Into Pose and
  `on_animator_move`; Compute Thresholds; additive layers relative to the
  clip's first frame; `anim_play` / `anim_crossfade` on any layer; the
  Ragdoll card as a table of bone names; the AnimatorLive card as tables);
  **Prefab Mode** (isolation, breadcrumbs, Auto Save, the scene comes back
  exactly as it was) and **Prefab Variants** (base + overrides, chains,
  cycle checks, Apply to base). Lead fixes: a particle system's two queries
  on one component (Bevy refused the system at start-up); naga rejected
  an unwired Lerp (scalar literals get `f`) and a zero Normalize; the
  generated shader's input fields shared names with imported prelude
  functions, which naga_oil renames everywhere (fields renamed, a test
  guards it); Bevy's spawner kept prefab instances nested in a respawned
  instance with a dead parent and panicked when their file reloaded next
  (a variant and its base saved together): they are unregistered before
  the respawn; a Shader Graph given through the API or the Inspector takes
  the graph's property defaults; big graphs open readable at their Output
  node; bevel caps at vertices with five or more edges are tested.
- What wasn't done yet, session 9 (eight parallel agents before the owner's
  manual test; merged, gated): **Shader Graph part 2** (up to 4 textures and
  a 16-slot property block per graph, alpha clip in shadows and the depth
  prepass, copy / paste between graphs, per-node previews in one atlas that
  renders only after edits); **Particles part 3** (Trails, mesh particles,
  Birth sub-emitters over the parent's life, Inherit Velocity, Lights,
  External Forces + Particle System Force Field, shape gizmos; Firework,
  Torch and Debris presets); **follow-ups** (the game's screen in Startup /
  PostUpdate / Last through a schedule build pass, pointer drags in game
  pixels, Unity's explosion force at the closest surface point, Apply with
  a duration, additive layers in bone-local space, a Blender-made
  root-motion dummy with a demo scene, `.gltf` external textures keep their
  Import Settings without errors, asset moves are undo steps);
  **Prefabs part 3** (overrides per property with Apply / Revert and the
  Overrides dropdown, apply targets for nested prefabs, variants add and
  remove objects, Prefab Mode In Context with Normal / Gray / Hidden, Unpack
  Completely, Replace Prefab Asset); **Animation window** (property clips
  `*.anim.ron` for any field, the Animation component and Animator states
  playing them, dopesheet, curves, Record, events, a door / lamp demo);
  **UI** (scrollbars, Unity's elastic Scroll Rect, masks, world-space
  canvases with clicks, rotate / pivot / canvas outline / multi-move in the
  Game view, Visualize navigation); **Audio Mixer** (groups, snapshots,
  exposed parameters, the mixer window, AudioSource Output) and **lean
  builds** (only what the build's scenes use, `build_report.txt`);
  **Lighting window** (procedural / cubemap / panoramic / six-sided sky,
  ambient and reflections from the sky, Reflection Probes baked to KTX2 or
  realtime). Lead: the **Recorder** (`editor.record`, Window > General >
  Recorder: the window to an H.264 .mp4 through ffmpeg, real time kept by
  repeating missed frames); the merge (shared files, slider / scrollbar /
  scroll-drag pointer maths unified for game pixels); leaving Prefab Mode
  In Context emptied and refilled a light in one frame and Bevy's shadow
  pass panicked: lights are made again instead; test fixes. Found while
  recording the promo video: new sky maps went into new images, so for a
  frame the views had no environment map and reflections flashed black
  while the sun moved (they now replace the pixels of the images the
  cameras use); the Lighting demo scene had entity ids Bevy rejects; files
  in the project show relative to it (Opened / Saved / Build Settings),
  not as full paths with the user's name.
- Scene view: translate / rotate / scale gizmo, snapping, click and rectangle
  selection, F to frame, retained grid and axes, picture-in-picture preview of a
  selected game camera.
- Hierarchy: drag to reparent and to reorder (root order is saved), search,
  rename, context menu; prefab instances shown as one object.
- Inspector: every reflected component, Add Component with search, multi-object
  editing with "mixed" badges, component copy / paste / reset, named shader
  properties, value ranges, live script state, full-width text fields that take
  a dropped asset file, warnings on parts of prefabs and models.
- Undo / redo with cached per-entity snapshots (fast on 20 000 objects).
- Scene files reload when changed on disk; session remembers the last scene,
  camera, window and Console / Game view options.

## Game code reload

- **Merged with scripting in Rust (2026-12-19): a project that is its own
  cargo package reloads in place too.** The pull request was written on an
  older `master` and knew only games inside the engine's workspace; the
  scripting branch had projects anywhere on disk, which restarted the
  editor on every Recompile (the owner's first note: "Unity doesnt have
  whole Editor close and reopen"). Now a project's own editor
  (`engine::run_editor!`) no longer links the project's code: it loads the
  project's library (`[lib] crate-type = ["rlib", "cdylib"]`,
  `engine::export_game!(plugin);`, both written into older projects when
  they open) through the same `hot_reload` module, sharing the engine
  through `engine_bevy.dll` / `engine_dylib.dll`. The stock editor still
  builds that editor and hands over once. One state for the UI
  (`game_build::CodeState`, filled by `hot_reload::code_state`), so the
  Recompile button, the status bar, `editor.game_code` and Play's refusal
  are the same for both kinds; Auto Recompile is the Preference for both
  (off by default). Scripts registered by attribute are told apart per
  loaded library (`LoadingGameLibrary`), and registries outside the world
  go back to what they were before a library added to them
  (`register_game_registry`, used by the UI callbacks). Whether an editor
  may load libraries is the `SharesEngine` resource (a cargo feature would
  be switched on for every editor in the workspace). Dropped from the pull
  request: its New Game Project and Open Project dialogs and the File menu's
  Auto Recompile (the Project Hub and Preferences do those); kept: its API
  methods and `--new-game`. Player binaries are `<game>-player` (a `.pdb`
  name clash on Windows).
  Checked on Windows 11, hidden editors, through the API:
  `tools/reload_smoke_test.py` 8/8 on `games/arena_test` (body edit 6 s,
  type edit 20 to 24 s at 2 cargo jobs), on `sample_project` (4 s, 20 s;
  12 s at 8 jobs; swap 14 to 50 ms) and on a new project from the Third
  Person template (5.5 s, 10.6 s at 8 jobs); a script saved →
  `changed` → Recompile → the edited system runs in Play, objects and
  values kept, a new field takes its default, a new script's component can
  be added; an older project without the two lines gets them and loads;
  Build Game makes a player that runs without the engine's DLLs on `PATH`;
  `tools/api_smoke_test.py` 178/178; `cargo test --workspace --lib` 1038
  passed.

- **A project's Rust game code reloads inside the running editor** (was: a
  rebuild of the game's own editor binary and a restart). The editor links
  Bevy as a shared library (`editor_app` feature `hot_reload`, default) and
  loads the game's crate as a `cdylib` (`crate-type = ["rlib", "cdylib"]`,
  `editor_runtime::export_game!(Plugin)`); the stock `bevy-editor --project`
  opens every game. Saving a `.rs` file builds in the background and swaps
  between two frames: the scene goes through scene text, the old code's
  systems, resources, observers, types and start-up objects are taken out,
  the new library's plugins are built and its start-up runs. A build id
  hashed from what decides the game's types makes body-only edits
  incremental and same-typed (about 2 s for Arena Test and 13 s for
  Capture Kit on 4 cores under software rendering, swap 0.05 to 0.4 s) and
  type edits a full build of the game's crates under new types (about 12 s
  and 100 s there). Checked live on Linux
  (Xvfb + lavapipe) through the API: first load, body edits, a new field
  (default shown on the Player's `Fighter`, values set in the editor kept),
  a compile error (reported, old code keeps running), reverting a type
  change (a retired identity is not reused), Play after reloads (the bot's
  game systems run), an edit while playing (loads on Stop), unsaved scene
  changes and the selection kept throughout. Windows and macOS: untested.
- The eight games under `games/` use it; their own editor binaries moved
  behind the `own_editor` feature (the workspace linked nine 900 MB editors
  before). `bevy-editor --new-game "My Game"` makes a game project.
- Build Game in such an editor builds the player on its own (static, in
  `target/standalone`); checked end to end for Arena Test and a new game
  (the packaged game runs without the editor's libraries).
- What the first review and the first big game (Capture Kit: 125 systems,
  1,710 objects built at start-up) turned up, all fixed: Bevy takes
  `MainScheduleOrder` out of the world while a frame runs, so a library
  loaded then got no "only while playing" gate on its per-frame systems
  and its `Startup` systems never ran (the loader lends the world a copy,
  `generation::ScheduleOrder`); following "what the kept code names"
  through every call made 95 in 100 functions of Capture Kit count as
  data (now one step for functions, all the way for constants, by real
  uses instead of bare identifiers); rustc's ThinLTO between codegen units
  was 16 of 29 s of an incremental build, and debug info nine tenths of
  the loaded library (both off for the builds the editor loads; 490 MB →
  46 MB per copy, old copies are removed as they are replaced).
- Project Settings ▸ Fast code builds: the game's crates unoptimized for
  the editor (Capture Kit: 13 s → 7 s per edit, 100 s → 40 s in full).
- The status bar says which files made a build a full one.
- `tools/reload_smoke_test.py` drives one running editor through a body
  edit, a type edit, a compile error, an edit during Play and back; all
  eight games under `games/` pass it (Linux, software rendering), Capture
  Kit and the ported Bevy examples with their states, 2D cameras and UI
  included. A game's plugins see the editor's Bevy plugins as added
  (`generation::EnginePlugins`), so `init_state` no longer warns and a
  guarded `add_plugins` does not add a second copy.
- A second independent review of the reload, all of it fixed: a type edit
  saved while its build runs could be compiled under the identity of the
  old types (the sources are read again when the library is there; a
  library of other code is refused and the build starts over, checked live);
  layouts decided out of the hash's sight now count (a file named in
  `include_bytes!`, a procedural-macro package, a float constant sizing a
  type inside a function or under a `use … as` name, a type made by a
  macro inside a function, the workspace's manifest and cargo config); the
  stand-in plugins are only those the game's player has too; the first
  state is entered before `PreStartup`, as Bevy does; a game's schedule in
  the fixed time step's order leaves with it; Open Project from Prefab
  Mode no longer just quits.
- The whole workspace type-checks for a Windows target from Linux
  (`cargo check --workspace --target x86_64-pc-windows-gnu`): the
  Windows-only code compiles. Running it there is still to do.
- File ▸ New Game Project… and File ▸ Open Project… (`editor.new_game`,
  `editor.open_project`, `editor.projects`): the editor asks about unsaved
  changes, then starts itself again on the chosen project (same window
  arguments and port). Checked through the menu and the API: switching
  between games, and a new game made from the menu with unsaved changes
  in the open scene (its code was built and loaded in the new editor).
- The MCP tool `editor_recompile` waits for the build and answers with the
  outcome; saving and asking for a recompile at once no longer queues a
  second build (`written_after`).

## Play mode
- Play / Pause / Step / Stop; Stop restores the scene exactly and does not mark
  it modified.
- Colliders while playing are drawn by the editor (only near the Scene
  camera; heightfields and big meshes only their nearby cells; a line
  budget) instead of avian's PhysicsDebugPlugin, which spent 36 ms a frame
  on Capture Kit's terrain (Play in the Scene view: ~30 FPS, now 75) and
  reset hidden rigid-body meshes to visible when a gizmo setting changed.
- A game's quit (AppExit) while playing stops Play; the system is ordered
  before bevy's ExitSystems (bevy_winit drops every window on an AppExit, and
  the editor stopped updating when the schedule happened to run it later).
- Game view: shows the game camera while editing too, aspect / resolution menu
  (letterboxed), Maximize, Maximize On Play, Stats box.

## Assets, prefabs, materials
- Assets panel: list and grid view (image thumbnails decoded in the
  background, material balls), New Folder / Shader / Script / Material, drag
  onto objects or into the scene, context menus.
- Prefabs: save a subtree as prefab, instances, unpack, open, respawn on Stop.
- Prefab overrides like Unity's: component changes inside an instance are
  saved with the scene and re-applied on load / Stop / prefab change (also in
  built games), with Revert / Apply in the Inspector and
  `editor.prefab_overrides`; undoable.
- Material assets (`.material.ron`, like Unity's `.mat`): shared by every user,
  edited live, saved to the file.
- Live 3D preview of a selected material or shader in the Inspector (sphere or
  cube, drag to turn), rendered off to the side and free when not shown.
- Material file edits are undoable (same undo stack as scene edits; the
  original file text comes back exactly); `editor.edit_material_file` lets the
  LLM change a shared material. Saving keeps the file's comments and layout
  (only changed values are rewritten).

## Scripting in Rust (session 10, guide: docs/RUST_SCRIPTING.md)
Game code is real Rust with Bevy's API; Rhai stays as an optional extra.
Checked live in hidden editors with synthetic input unless a line says
otherwise.
- A project is a cargo package (`Cargo.toml`, `src/lib.rs`, one `.rs` per
  script, `src/bin/editor.rs`, `src/bin/player.rs`); `crates/engine` is its
  one dependency (`use engine::prelude::*`). Assets ▸ Create ▸ Rust Script
  / `editor.create_script` makes the package when the project has none:
  on a new empty project the component was in Add Component 16.7 s later.
- A script is a reflected component plus functions marked `#[system(Start)]`
  / `#[system(Update, after = .., run_if = ..)]` / `#[observer]` /
  `#[scene_gizmos]` / `#[ui_callback]` (`crates/engine_macros`; registered
  with `inventory`, no plugin code). Public fields are Inspector fields
  with their doc comments as tooltips.
- Compile on save, reload on focus: one `CodeState` in
  `editor/src/game_build.rs` (no code / up to date / changed / compiling /
  checking / compiled / failed). Saving a script, the new code runs 5.5 to
  6.4 s later (0.3 s notice, 3 to 4.6 s cargo, 1.3 s restart); before, one
  changed game file cost 44.6 s of build. Unsaved scene changes, camera,
  window and API port survive the reload. A compile error shows after 2 to
  3 s (Console, red count in the status bar, `editor.code_errors` with
  file, line, column), Play is refused with the reason, the fix reloads by
  itself. (Reload-on-focus was only exercised through background runs,
  which reload at once.)
- Why it is fast: only the project's crate compiles (opt-level 1,
  incremental, a per-package profile override so Bevy's build is reused);
  the engine is two DLLs (`engine_bevy.dll` 41,185 exports, `engine_dylib.dll`
  16,708; one DLL would be at 90% of Windows' 65,535), so the project's
  `editor.exe` is 0.5 MB; the editor restarts in 1.3 to 1.9 s. The first
  build for an engine folder compiles the engine's own crates once (13 min
  here), shared by all projects after.
- The stock `bevy-editor.exe` is the launcher: on a project with built code
  it hands over to the project's own editor (API up after 1.9 s); without a
  build it opens, builds and restarts. `--hidden` (no window at all, still
  renders and screenshots) for automated runs.
- Editor updates: a build's record (`.editor/game_code.json`) holds the
  engine's source stamp and the DLLs the editor loads; the launcher hands
  over only when the stamp matches the engine now and the DLLs exist, else
  the stock editor rebuilds the project. Seen on the real case: after the
  engine snapshot in `dist` changed, the launcher opened `rust_sample`
  itself and compiled (15.2 min, the engine's own crates) instead of
  starting the stale editor, which could not have replaced the DLLs it had
  loaded; the next start handed over again (API up after 2.2 s).
- In the editor: a Scripts root in the Assets panel (⚠ on a file `lib.rs`
  doesn't declare), a script row dragged on an object adds its component
  (one undo step), Delete keeps the file in `.editor/deleted/`, a script
  button on game component cards, the status bar's compile indicator,
  Edit ▸ Preferences (External Script Editor, Auto Recompile), Assets ▸
  Open Rust Project; `editor.scripts`, `editor.game_code`,
  `editor.preferences`. (Opening VS Code / Cursor was never triggered in
  tests: nothing may pop up on the owner's screen.)
- The scripting API for Rust (`engine::prelude`): `Start` schedule and
  `Added<T>` right on every Play (Unity's Start; fired once on each of two
  Plays); `PlayTime`; `SceneObjects` (find / find_all / with_tag / child);
  `#[entities] Option<Entity>` fields as object fields (follows its object
  through save and reload); `CollisionEnter` / `CollisionExit` /
  `TriggerEnter` / `TriggerExit` entity events on the object (seen on both
  sides, both Plays; Rhai reads the same contacts now), `PhysicsReady`,
  `commands.entity(e).push_body(..)`, `GameScreen`; `Animators`, UI events
  and `#[ui_callback]` (a synthetic click on the UI demo's Start reached
  it), `play_sound`, `Hud`, `Mixer`, `FullscreenRequest`, input helpers.
- Private state like Unity's private fields: a game component's
  `#[reflect(ignore)]` fields start at the component's `Default` at every
  Play (`reset_private_fields` in `runtime/src/game_code.rs`; before, a
  timer or a score kept the last Play's value). `SceneObjects::named`, the
  `Sounds` parameter (`sounds.play("audio/coin.ogg")`), `MaterialSpec` and
  `Rotator` in the prelude; the sample scripts dropped their own resets.
- A script's mistake doesn't end the editor (`runtime/src/script_guard.rs`):
  every function registered by attribute runs inside a guard. Parameters
  that conflict (Bevy's B0001, which compiles and used to panic on the
  reloaded editor's first frame, leaving a crash loop through the
  launcher) are one error in the Console with a plain-words hint, and that
  function never runs; a panic while running (`unwrap()` on nothing) is one
  error with message, file and line, and the function is off until Play
  starts again. The editor's crash report ignores such panics. The guide
  has section 18 "New to Rust: the first hour" (the owner never wrote Rust).
- The start screen (owner's first look: "Add ability to select project 1st
  OR make new empty one"): `bevy-editor` without `--project` shows the
  Project Hub (`editor/src/project_hub.rs`, written by an agent, compiled
  first try): recent projects (`%APPDATA%/BevyEditor/projects.ron`), the
  projects bundled with the editor, Open, Open Other..., New Project...
  (name, location, template). File > Open Project... / New Project... go
  back to it from any editor (the launcher's path travels in
  `BEVY_EDITOR_LAUNCHER`). `--new-project <dir> --template <id>` does the
  same without the window. Seen as hidden screenshots only.
- Project templates (`runtime/src/project_templates.rs`, `templates/`):
  Empty, and "Third Person (Rust)", the demo the owner asked for: walk
  where the camera looks, sprint, jump and double jump on the engine's
  Character Controller and third-person camera, eight coins (sensor
  colliders, `TriggerEnter`), score on the HUD, R restarts; three scripts
  (`player.rs`, `coin.rs`, `game.rs`). Played with synthetic keys: the
  step stops walking, one jump 0.77, the double jump 1.49, sprint, coin
  pick-up and score text, no warnings. A new project from the template
  gets its own package name in its code, manifest and scenes; on the
  packaged build it was open with its scripts loaded 25.5 s after
  `--new-project`, and played the same.
- Clean-up of the repository's folders (owner: "it has so many different
  folders now which im not sure what for"): 21 GB of generated leftovers
  deleted (the stale `target/debug`, old test exes, screenshots, built
  test games, ten finished agent worktrees and their branches), the MCP
  server registration moved to the release exe, `FBX_Import_Details/`
  removed by the owner, README.md "Layout" says what each folder is, and
  the packaged build's README.txt starts with what each file is.
  `tools/dist_refresh.py` does a whole dist refresh in one command.
- Scripts compile when Recompile is pressed; the Scripts folder shows no
  `bin` (2026-11-11, the owner after the first edit in their own project:
  "instead of HotReload on Focus we should make it a Button in the center
  of the screen or something, aka I go back and forth created scripts /
  write code, then i click Recompile and then i can play around with
  values / scenes ... Cos otherwise, i will add new script, open it, go
  back to add new script and BOOM failed to compile"; about `src/bin`:
  "What are those 2 scripts in bin folder?", then "maybe we should Hide
  them").
  - The toolbar has **⟳ Recompile** right of Scene view / Game view
    (`bars::recompile_button`; Unreal's Compile): yellow with "scripts
    changed" when a code file changed since the editor loaded its code,
    "Compiling 0:03" with a spinner while cargo runs, red with the error
    count after a failed build (a click on the count opens the Console),
    disabled while playing. Ctrl+R and File > Recompile Game Code as
    before.
  - Auto Recompile (Edit > Preferences) is off by default
    (`Preferences::default`, `GameCode::default`): a changed or a new
    script only makes the state `changed`. Two builds don't wait: a
    project's first one in the stock editor (`check_on_start` starts it
    itself) and the check when a project's editor opens.
  - What counts as a change is no longer a guess: `files_changed` takes a
    code file only when it was written after the last build started
    (`GameCode::last_build_started`, `written_after`). The watcher's late
    reports of files the build had already read used to set "changed
    while compiling": a new project's first build ran twice, and with
    Auto Recompile off a build asked for right after a save left the
    state at `changed`.
  - The recompile card over the Scene toolbar is gone (the button shows
    the progress); a project's first build still covers the window
    (`compile_overlay`, `game_build::first_build_progress`).
  - Texts: Create > Rust Script and Add Component > New Rust script say
    "press Recompile in the toolbar (Ctrl+R) when its code is ready"
    (`game_build::next_step_text`); a component to come is "Name (not
    compiled yet)"; the API's help for `recompile`, `create_script`,
    `game_code`, `preferences`; RUST_SCRIPTING.md sections 2, 8, 9, 15.
  - `project_code::is_start_files_folder`: the Assets panel's Scripts
    folder (tree and listing) leaves out `src/bin` while it holds only
    `editor.rs` and `player.rs`.
  - A package name last built in another folder (a project moved, copied,
    or made again elsewhere): `game_build::clean_package` removes only
    that package's fingerprint folders in the shared build folder.
    `cargo clean -p` also removed the dep-info of the engine's `editor`
    and `player` crates (a project's programs have those names), which
    cost a 5 minute rebuild; now 24 s.
  Gate 1010 passed. Live, hidden (`t_manual_recompile.py` in the session's
  scratch folder): the first build runs by itself, once; a changed script
  and a new script leave `changed` for as long as watched; a click on the
  button compiles and reloads (19 s with a new script, 6 s after that);
  nothing is `changed` after a reload; a broken script fails, the fix
  compiles; no `bin` in the Scripts folder; the same project name in
  another folder is cleaned and builds in 24 s.
- A project on another drive than the editor compiles, and compiling shows
  on screen (2026-11-11, the owner's first own project, Third Person
  template in `E:\BEE_Test`: "we dont need to show in logs Compiling. put
  it on screen as loading screen or something" and "it failed": "the
  engine itself changed and a running editor still uses its libraries").
  The failure: cargo puts the engine's two DLLs next to a project's editor
  as hard links to the shared build folder and leaves a link alone that is
  already that file; across drives it cannot link, so it copies, and it
  replaces the copies on every build (the start-up check too), which
  Windows refuses while that editor has them loaded. Nothing in the engine
  had changed: the message was a guess from "Access is denied". Reproduced
  with the owner's build (a new project on `E:` failed 1 s after its own
  editor started; the libraries next to it had 1 name each, the sample's
  on `C:` 2). Fix (`game_build.rs`): before a build the running editor
  renames its copies of the engine's libraries out of cargo's way, as it
  already did with its own program (`step_aside`: `engine_bevy.old.dll`,
  or the next free name when an editor that is closing still has that one
  loaded; a later start removes them), and only a file with one name
  (`hard_links`). The message no longer says the engine changed and ends
  with cargo's own line naming the file. On screen
  (`ui/compile_overlay.rs`): a project's first build covers the window
  ("Building your project", a clock, the crates compiled), a recompile is
  a card at the top ("Compiling your scripts") with the editor usable
  behind it; the Console gets one "Compiling game code…" line instead of
  one per second (`state::show_status`), the cargo command line is debug
  level. Also: a new project has no empty `assets/scripts` folder (the
  Rhai one; a Rhai script makes it when created), and the API smoke test
  makes that folder for its run. Checked hidden on `E:`
  (`t_other_drive.py` in the session's scratch folder: New Project from
  the Third Person template, the first build, the start-up check, a
  changed script twice, Play, File > Exit): all passed, a recompile took
  7 and 8 s.
- The samples are Rust only (2026-11-11, the owner after opening the Rust
  sample: "in scripts folder i see only rhai scripts ... I need RUST demo
  project to have only Rust things. and rhai demo we can remove
  completely for now"). The sample project's twelve `.rhai` files (unused
  since its scenes moved to Rust scripts) are the scripting crate's test
  scripts now (`crates/scripting/tests/sample_scripts/`, read by
  `sample_scripts_and_template_compile`); its port notes moved to
  `docs/SAMPLE_RUST_PORT_NOTES.md`; the docs about the sample name its
  Rust scripts. In the owner's build folder: `rust_sample` synced (no
  `assets/scripts`, no notes file), the old Rhai `sample_project` and
  `PROTOTYPE_GUIDE.txt` moved to the trash (`~/.claude-trash`, entries
  `20261111-150615_sample_project`, `20261111-150621_PROTOTYPE_GUIDE.txt`),
  README.txt and TEST_CHECKLIST.txt updated. Checked with the build's own
  editor: the sample compiles (26 s), all ten scenes open with nothing
  Missing, Play, Build Game, File > Exit. The engine still has Rhai; two
  Rhai-scripted games stay in `games/` (arena_brawler,
  capture_kit_scripted).
- A Shader Graph or an Audio Mixer made anew is the new file (2026-11-11,
  found by running the API smoke test twice): deleted and created again
  under the same name, a graph still showed the old nodes (its document
  stayed open by path: `GraphDocs::close_replaced`, test
  `a_graph_made_anew_replaces_the_open_document`), a mixer the old groups
  (the asset still loaded from the deleted file: `mixer_ops::create` now
  records what it wrote, as a save does). The smoke test checks both
  cases in every run now, fails when a scenario that is not an API method
  fails, makes its scratch folder itself, and removes its scratch files
  through one function (`discard`: the checked trash tool where the
  machine has it).
- Add Component has two New script entries (2026-11-11, the owner's
  word): `New Rust script "Name"` first, `New Rhai script "Name"` under
  it (before: one `New script`, always Rhai). The Rust one makes
  `src/name.rs` as Create > Rust Script does, opens it in the Code tab
  and puts the component on the selected objects at once: until the code
  has compiled the object holds it as a component to come
  (`MissingReason::NotCompiledYet`, the Inspector card says "Name
  (compiling)"), and the editor that reloads with the new code reads it
  as the real component with its default values. Disabled with the
  reason for a game whose code is a crate of the engine's workspace.
  Tests `a_component_to_come_loads_as_its_default`,
  `a_scripts_type_path_is_crate_module_type`; checked live (a script
  made on an object: compiling, then the real component after 25 s).
- The second promo video (2026-11-11): `Films/0006_BevyEngineEditor_Promo2/
  06_edit/promo2.mp4`, 4 min 11 s. One world ("Goblin Valley", a Rust
  project made with the editor) and each feature used on camera with a
  visible cursor: a terrain from the menu sculpted and painted with
  brushes; a forest painted with the Scatter Brush; a spline drawn knot
  by knot, rails instantiated along it, a cart that rides it; a hologram
  Shader Graph built from a new graph (12 nodes, 13 wires dragged, values
  typed) and shown on the ore crystals; the Boss FBX dropped in, its
  clips, an Animator Controller built by dragging clips and Make
  Transition, previewed live with its blend tree and triggers; a Rust
  script created, typed, compiled and used; modeling, physics, particles,
  prefabs and the API as short shots; a sunset; the game played with the
  third-person controller. How it is made (scripts, layouts, marks, the
  compositor) is in TODO.md.
- Recordings show a cursor (2026-11-11): while the Recorder records,
  synthetic input (`editor.ui_*`) has a drawn arrow, a disc while a
  button is down and a ring from each press
  (`synthetic_input::draw_cursor`; the API help had promised it, nothing
  drew it). Screenshots stay without it. Test
  `the_drawn_cursor_follows_presses`.
- Points placed in the Scene view land on terrains (2026-11-11): a
  spline knot or a Line Renderer point clicked on a terrain went through
  it to the plane y = 0 (the tools skipped every generated object, a
  terrain's chunks among them); `scene_tools::surface_under` uses
  click-picking's filter. Test `a_terrain_is_a_surface_for_point_tools`.
- A model dragged into the Scene view lands on the surface under the
  cursor (Unity's behaviour), not on y = 0: on a terrain it was under
  the ground (`project_ops::drop_point`). Test
  `a_drop_lands_on_the_surface_under_the_cursor`.
- Terrains collide with everything (2026-11-11, found while building the
  promo's world): a terrain's collider was parry's heightfield inside a
  compound, which only gave balls contacts. A dynamic box or capsule
  dropped on a terrain fell through it, and each sensor sphere near a
  terrain cost about 3 ms per physics step (Play at 12 to 30 FPS with
  five pick-ups). It is now the terrain mesh's own triangles
  (`physics/src/shapes.rs` `terrain_collider`, FIX_INTERNAL_EDGES); test
  `shapes_resting_on_a_terrain_touch_it`. Not in the owner's build yet.
- The Recorder takes `ui_scale` (`editor.record {window_size: [3840,
  2160], ui_scale: 2}`): the 1080p layout with twice the pixels, for
  zoom-ins in a video. Recording a hidden editor at 4K gives about 21 new
  frames a second on this machine.
- Build Game with a project's code: `editor.build` compiles the project's
  `player` (engine linked in, the project's crate fully optimized) in 33 to
  38 s for the sample (155 MB exe); the built game runs the scripts
  (`--hidden` for checks). A pre-existing bug fell out: every built game
  had a second, default camera.
- The owner's build (`dist/BevyEngineEditor`): the four exes, `engine/`
  (source snapshot plus its own compiled cache: 56 min once, from nothing),
  `rust_sample/` with "Open Rust Sample.bat", the checklist's parts A to D.
  API smoke test 175 of 175 on a project's own editor. Checked on the
  packaged build itself: a new empty project's first script was in Add
  Component 17.8 s after Create and turned its object in Play; the
  sample's launcher counts its hits from 1 at each of two Plays (the
  private-field reset); Build Game 36 s. The engine folder is 5.9 GB.
- The sample project is a Rust project: its 12 Rhai scripts are Rust
  scripts in `sample_project/src` (they compiled on the first try, 38 s
  first build), and its eight scripted scenes use the Rust components
  (each played without a warning). What is still clumsy is listed in
  `docs/SAMPLE_RUST_PORT_NOTES.md`.

## Scripting, shaders, components
- Rhai scripts: callbacks, component get / set / add / remove, messages,
  `param()` fields in the Inspector, templates, errors linked to their line.
- WGSL `ShaderMaterial` with hot reload and sample shaders.
- Physics (avian3d): rigid bodies, colliders, character controller.
- Gameplay components: audio, animation, camera effects, HUD text, particles,
  spawners.

## Code understanding
- Source index of the project and any `--source` folder; Code tab with search,
  outline, editing of scripts and shaders; jump-to-source buttons everywhere.
- "Used by" (🔗): which systems read / write / filter by a component.
- Search everything (Ctrl+K, `editor.search`): scene objects, assets, code
  symbols and commands in one ranked list.
- Rhai completion in the Code tab (script API from the engine itself, component
  names in `get("`, keywords, callbacks, words in the file) and
  `editor.script_api` for the LLM.
- Script breakpoints and stepping (gutter / F9, F10 / F11 / Shift+F11 / F5):
  the hit call is recorded statement by statement (locals, this., call stack,
  return values), the game pauses, Over / Into / Out / Back walk the recording;
  `editor.script_breakpoints` / `editor.script_debug`. Breakpoints are kept in
  the session file and move with their lines while the script is edited.
- Prefab overrides for added and deleted objects inside an instance (saved,
  re-attached after load / undo / Stop / prefab reload, reverted, applied into
  the prefab file); undo restores shortened lists exactly.
- One command table (`ui/commands.rs`): menus, toolbar tooltips, keyboard
  shortcuts, the Ctrl+K command list and the Help window read the same rows
  (title, keys, when they act, enabled-when, action); ~280 lines of repeated
  handlers removed.
- Split the four 1000+ line files by concern: `ui/mod.rs` → bars / dialogs /
  actions; `ui/code.rs` → `ui/code/` (browser, text view, debugger view,
  links); `ui/inspector.rs` → `ui/inspector/` (fields, add component, asset
  view); scripting `lib.rs` → `api.rs` + `runner.rs`; `remote_world.rs` →
  one file per API topic; `source_index.rs` → types / index / parse / indexer.
  No file is over 860 lines now (the largest is the API spec table, 856).
- Rhai completion of component fields: `this.get("PointLight").` lists the
  fields (type + first doc line, from reflection), also on a variable assigned
  a component and on nested structs; a call hint shows the signatures with the
  current argument underlined.
- Conditional breakpoints and logpoints for Rhai scripts: right-click a line
  number; conditions see the line's locals and `this`, logpoints log with
  `{expr}` filled in and never stop; failing conditions are reported; markers
  (dot, dot with "=", diamond), API `condition` / `log`, kept in the session.
- Script signatures with argument names (`rotate_y(degrees: f64)`,
  `raycast(origin: Vec3, direction: Vec3, max_distance: f64)`) in completion,
  the call hint and `editor.script_api`: a names table next to the
  registrations (`api.rs`, `physics.rs`); a test fails when a function with
  arguments has no names or a row matches no function.
- Code Map: big groups (a game's main plugin: dungeonborne 160 systems,
  s4league 212, dmon 104) are split by the module each system is defined in,
  biggest first; `editor.code_map` systems carry their `module`.
- A game's own Rust code in the editor (docs/GAME_CODE.md), like Unity
  compiling scripts: a project can hold its game crates (workspace member
  games/*/crates/*, sharing the editor's Bevy build) with its own editor and
  player binaries (editor_app::run / player::run are libraries now).
  add_game_plugins gates every per-frame system the game adds to Play mode
  (a run condition attached after the plugins build, the game's ordering
  untouched), registers its reflected components as scene components,
  restores its reflected resources on Stop (lists the unreflected ones),
  marks its start-up world GameSpawned (kept by scene opening, never saved
  into scene files, put back on Stop), adopts its 3D cameras as game cameras
  and routes its Bevy UI into the Game view.
- Scene gizmos for game code (Unity's OnDrawGizmos): systems added with
  `add_scene_gizmos` run while editing (also when a game plugin adds them
  inside add_game_plugins) and draw `Gizmos<SceneGizmos>` on the editor's
  camera only (off in the player and the Game view). The group is
  registered before the game's plugins, or Bevy's own gizmo systems for it
  would wait for Play. Capture Kit draws its herds as rings on the terrain.
- Capture Kit's packaged build (Build Game) runs anywhere: its content tables
  moved to assets/content (packaged, in the Assets tab); the player loads the
  startup scene after the game's Startup world is marked GameSpawned (it
  crashed at start before); `--background` for the player, so a package can
  be checked through `--remote` without taking the screen. Checked: Player
  and 17 creatures in the packaged game, no errors.
- Capture Kit's 106 components and 51 of its 52 resources are reflected (derive
  Reflect, field types too; ck_core behind a `reflect` feature): the
  Inspector shows and edits Health, Stamina, Combatant, Inventory, Brain…
  live while playing, and Stop puts them back. Stop no longer serializes
  what the game spawned while playing (snapshot restore_changed despawns
  entities the target lacks first). GameSpawned is reflected.
- Rust in the Code tab: the project's own .rs / .toml files are editable
  (other indexed sources stay read-only); Ctrl+R works while typing and
  saves the open file first; a Recompile's rustc errors (paths made
  absolute) become code errors (kind rust): the Code tab marks the line and
  editor.code_errors lists them. Tested: typed a line into Capture Kit's
  log.rs with synthetic input, Ctrl+R, saved + rebuilt + restarted in 15 s.
- Recompile Game Code (File menu, Ctrl+R, editor.recompile; editor.info
  game_code): for a game's own editor binary (GameCrate, game_crate!), cargo
  builds it in the background (--workspace --bin, so only changed crates;
  status-bar seconds, rustc errors in the Console), then the editor restarts
  into it where it was: window, camera, scene, unsaved changes as one undo
  step, same API port. On Windows the running exe is renamed aside and put
  back if the build fails. Tested on Capture Kit: 13 s round trip, a compile
  error leaves the editor running with "1 compile error (see the Console)".
  Build Game for such a project packages the game's own player (capture-kit),
  built first. Smoke step recompile (62/62).
- Game view focus like Unity's (EditorState::game_focus, editor.info
  game_focus): Play / Resume / a click on the game give it the input; Escape
  or a click elsewhere takes it back (the click is hit-tested where it
  happens). Without focus the game's input is cleared, single-key shortcuts
  work and a cursor lock is undone before winit applies it. A game quitting
  while playing (AppExit, Capture Kit's "Quit Game", the new Rhai quit())
  stops Play; the editor's own exits go through playmode::exit_editor.
  Smoke step game_quit.
- Play / Stop for a game's own Rust state (editor game_state.rs): at Play
  every object the game built and every game resource is copied into a
  disabled backup with Bevy's EntityCloner (each type's Clone or Reflect;
  resources via a placeholder IsResource, since Bevy keeps one entity per
  resource). Stop copies back only what changed, re-creates despawned
  objects, despawns what play spawned (objects, UI, sounds), removes
  inserted resources and lists the game types it couldn't copy. Engine
  bookkeeping is never copied (only a body's motion of avian's components:
  copying its collider-tree keys corrupted the tree). Camera adoption is
  derived data (no undo step). BEVY_EDITOR_DEBUG_HISTORY=1 logs what an undo
  step changed. Capture Kit: Clone on 23 types; Play/Stop/Play gives the
  same world every time.
- Capture Kit ported with its real code (games/capture_kit, PORTING.md):
  main() became CaptureKitPlugin, two small bins; 14k lines and its tests
  unchanged. Plays in the Game view with its HUD, Stop puts the player back.
- Alien Cake Addict (Bevy's showcase example) ported with its real code
  (games/alien_cake_addict, PORTING.md); the editor gaps it found are fixed:
  a game's states make their first entry at start-up (StateTransition is not
  gated), so a world built in OnEnter shows while editing; `State<S>` /
  `NextState<S>` of a game's state go back on Stop; a game's glTF scenes
  (`WorldAssetRoot`) are one object named after their file whose parts are
  not scene data (no doubled models after Stop); Stop remaps entity ids in
  the game's reflected components and resources to re-created objects (no
  crash on the next Play) and rebases the undo history (no "modified").
- 2D (found by porting Bevy's Breakout, games/breakout, PORTING.md): the
  toolbar's 2D button turns the Scene view into Unity's 2D mode (the editor
  camera entity becomes a `Camera2d`; drag pans, wheel zooms toward the
  cursor, XY grid scaled to the zoom, X/Y move handles and Z rotation, F
  frames the XY extent, the session remembers it); a scene whose cameras are
  all 2D opens in it. Clicks pick sprites by their bounds (topmost z). A
  game's `Camera2d` becomes a 2D game camera sized against the project's
  window, so the Game view shows what the game's window would. Unnamed
  objects are named after their most specific game component ("Brick", not
  the "Collider" every brick and wall has). The Game view's play state and
  focus hint moved into its bar, off the game's own UI.
  `editor.camera` takes `two_d`, `center`, `height`.
- 2D authoring: `SpriteRenderer` (image path, tint, size, flips; saved in
  scenes, synced to Bevy's `Sprite`); GameObject ▸ 2D Object ▸ Sprite /
  Camera 2D (sized to the 2D view); an image dropped into the 2D Scene view
  becomes a sprite at the cursor, dropped on a sprite sets its image;
  `editor.spawn` kinds `sprite` (path, color, size) and `camera_2d`. A scene
  with sprites and no cameras or 3D content opens in 2D; an empty one keeps
  the mode.
- The Assets search covers the whole project (a flat list with folders).
- Scripts: `this.parent`, `this.children`, `this.child("Eye")` /
  `child("Arm/Hand")` (Unity's transform.Find); `global_set` / `global_get` /
  `global_has` keep data across `load_scene` (cleared at Stop);
  `mouse_delta()` and `lock_cursor(..)` for mouse-look (the Game view focus
  still frees the cursor). Gaps logged by the script-built games.
- `editor.camera`: 3D-only parameters switch the Scene view back to 3D.
- `editor.create_prefab` takes a `path` (inside assets only, never over an
  existing file).
- HUD: `HudBar` (health / progress, `set_bar("Name", 0..1)`) and `HudImage`
  (icon, crosshair) next to `HudText`; all three can `follow` a world object by
  name (name plates, health bars over heads). One shared placement core
  (`crates/gameplay/src/hud/mod.rs`, `HudElement` trait) with a small module
  per kind; saved scenes keep their type paths.
- Fixed: scripts' `set("Component", ..)` merged enums blindly, so setting a
  color in another color space than the stored one failed with "expected map
  with a single key" (the Capture Kit day cycle's Sun tint and hurt flash
  never applied). The editor API's reflect-aware merge moved to
  `editor_runtime::reflect_json` and scripts use it too (they also get color
  shorthands: "#ff8800", "red", [r, g, b]).
- A failed script `set` / `add` / `remove` warns with the script line, the
  object's name and the component (`scripts/world.rhai:46: set("Environment")
  on 'Environment' (661v0) failed: ...`) instead of a bare entity index.
- SCRIPTING.md: Rhai's two surprises (top-level code never runs, backtick
  strings are raw).
- World space for children (prefab instance contents): scripts'
  `forward` / `right` / `up` and `look_at` were computed from the local
  transform; they now use the world rotation. New `world_rotation` (get / set)
  and a `world_position` setter. CharacterController3d cast from its local
  translation as if it were world space (a controller under a raised parent
  floated); it now casts in world space and writes back local values.
- `editor.spawn`'s schema lists `kind: "prefab"` (it worked, but an LLM
  reading the schema could not know).
- Script events target one entity as well as a name: `emit("burst",
  #{ target: this })`, `set_text(this, ..)`, `set_bar(enemy, ..)`,
  `emit("play_audio", this)`. Before, all enemies of a kind (one name)
  sparked together. Entities travel as `{"entity": id}` in event data, and
  every gameplay handler resolves targets through one `EventTarget`.
- A bad component value (API or script `set`) lists the type's enum fields
  with every variant in JSON form (`shape: "Point" | {"Sphere": {"radius":
  f32}} | ...`); before, only the default variant was shown, so the other
  variants' fields had to be read from the Rust source. PHYSICS.md and
  COMPONENTS.md write enum shapes in the same JSON form.
- Fixed: after Play → Stop, the children inside prefab instances came back in
  scrambled order (the arena's Props: Brazier 0, Column 6, Ring Stone 8, 7,
  6…). Re-linking spawned children sorted them by entity index, which Bevy
  hands out in reverse after a respawn; an observer now notes the order the
  links were written in (the file's order) and the repair follows it.
- Names of prefab instances: an instance and its prefab's own root share a
  name, and models often repeat it in a node ("Rock" > "Rock" > Scene >
  "Rock"). The API now takes a bare name as the outermost instance (a path
  reaches the inner objects) instead of warning and picking by entity index,
  which made a batch `delete` remove only the prefab's root. Scripts' `find`
  returns the prefab's own root (the shallowest non-wrapper match, where the
  scripts run) and `find_all` lists each instance once.
- `editor.script_api` and the Code tab's completion / hover list Rhai's own
  functions worth knowing (sin, sqrt, floor, min / max, parse_int; string
  contains / split / sub_string / to_upper; array push / filter / map /
  sort; map keys / values) with Rhai's signatures, only the overloads
  scripts meet (no i8..u128 / f32 / blob) and a one-line doc each.
- 2D Scene view: the grid and the X (red) / Y (green) axes draw behind the
  sprites. A 2D camera draws gizmos after everything else, so they are
  line-list meshes at the far end of the 2D view instead (the 3D view keeps
  its retained gizmo grid).
- Sprite sheets: `SpriteRenderer.sheet` (columns x rows) and `frame`; the
  frame grid is built when the image has loaded and shared per image size
  and grid. `SpriteAnimation` (fps, first, count, looping) plays a clip of
  frames while the game plays; it moves only the drawn frame, so the scene
  is unchanged after Stop, and a script switches clips with
  `set("SpriteAnimation", #{ first, count })`.
- 2D physics on sprites, on the 3D engine: an `Auto` Collider3d on a sprite
  is a box of its drawn rectangle, deep enough that sprites on different z
  layers touch, with density 1 / depth (mass = area); a RigidBody3d on a
  sprite is locked to its plane (z movement, x / y rotation). The collider
  gizmo draws the rectangle. Checked: a tilted crate sprite at z = 5 falls,
  lands flat on a floor sprite at z = 0 and resets on Stop.
- Scripts' frame cost split (snapshot / run / apply) in `editor.profiler`
  and the Profiler tab. Measured on the arena and trimmed: variables move
  instead of being deep-copied each frame, foldhash maps, and the write-back
  skips untouched objects (run_scripts 1.21 → 1.12 ms there; the rest is
  the Rhai calls themselves).
- Fixed: HUD text a script set in the first frame of Play, and never changed
  after, stayed blank (the arena showed no MP, class, gear, bag or ability
  lines; its port screenshot had the same gaps). The HUD update skipped
  elements that counted as "added", which on its first run of a Play
  session is every element. The arena now draws HP / MP as HudBars under
  short numbers, and its backtick strings use real line breaks.
  The smoke test checks a text set in `start()`.
- Entity references in data: a script's `set(..)` takes entities (an id
  for an `Entity` field, its text for a `String` one), and a HUD's
  `follow` takes an id or "12v0" as well as a name, so a plate can follow
  one creature of a herd that shares a name. One parser
  (`reflect_json::parse_entity_ref`) serves the editor API and the HUD.
  capture_kit_scripted uses it: HP / stamina / EXP bars, and the target
  readout floats over the aimed creature instead of overlapping the top
  row.
- Script lint (`editor_runtime::script_lint`) for Rhai mistakes that
  compile: a `\n` in a backtick string (shown as two characters; the arena
  had ten) and code outside a `fn` (never runs). The Code tab marks the
  line as you type, the Console warns when a script compiles, and
  `editor.code_errors` returns `warnings` without playing. A test keeps the
  template, sample and game scripts clean.
- Profiler: shadow maps per frame and the lights that cast them (Profiler
  tab, `editor.profiler` `shadows`). The arena renders 46: 7 point lights
  at 6 each plus 4 cascades, about what Bevy's shadow pass ran (44).
- The HUD's generated UI can be inspected while playing: `HudRoot` (on each
  UI root, `owner` = the HUD object), `HudFollow` and `HudUi<T>` are
  reflected, and `editor.find` with a component (or `all: true`, like the
  Hierarchy's All) includes entities without a Transform.
- Port #4: Bevy's `game_menu` (games/game_menu). It found three gaps:
  synthetic clicks never reached a game's bevy_ui buttons (bevy_picking
  reads `WindowEvent`s, `Interaction` reads the `Window` cursor; synthetic
  input now provides both without moving the OS cursor); start-up UI lost
  its `DespawnOnExit` on Stop (state-scoped markers over a game's state are
  game data now); and Bevy's despawn-on-exit (which allows `Disabled`)
  despawned the editor's Play backups (`PlayBackup` is a disabling
  component of its own).
- A game's bevy_ui nodes (menus, HUD) are Hierarchy rows like Unity's
  Canvas objects, not only under All; `editor.tree` and `editor.find` use
  the same rule (`ops::is_scene_object`: a Transform or a UI `Node`).
- Port #5: Bevy's `loading_screen` (games/loading_screen): one-shot level
  systems, glTF loaded while playing, a 2D loading camera over the 3D level
  camera, a render sub-app system; all worked. It found that every game
  camera's `Camera` (it has a viewport in the Game view) could not be
  written as JSON (`Range<f32>` lacked serde type data): now registered
  (`reflect_json::register_serde_gaps`).
- The game's screen is the Game view (`game_screen.rs`, Unity's `Screen`):
  while the game's per-frame code runs, its `Window` reports the Game view's
  size and a cursor relative to it, and its cameras' viewports start at the
  window's corner; everything is put back before `PostUpdate`. Capture
  Kit's HUD scale (0.83 -> 0.48, from the view), nameplates and tooltips now
  sit where they do in its own window; Game Menu clicks and Loading Screen
  are unchanged.
- The Game view shows the game's window scaled (Unity's fixed-resolution
  Game view): the project's window height at the view's aspect. The game's
  `Window` reports it with a scale factor and the game cameras' targets get
  the same scale for its code and for bevy_ui's layout, so Game Menu's
  fixed-pixel menu has the proportions of its 1280x720 window (it was 1.4x
  too big) and 2D bounds from `window.size()` match the 2D camera.
- `editor.ui_find` lists the game's own Bevy UI in the Game view
  (`game_button`, named by the text under it, and `game_text`), so
  `ui_click {target: "Settings"}` plays a game's menus by their text; smoke
  checks a script's HUD text.
- Port #6: Bevy's `contributors` (games/contributors): 1000 bouncing
  sprites stay inside the game's window bounds in the Game view, Stop puts
  them all back (and names the RNG it cannot); 5.4 ms main world a frame
  in the debug build. No new gaps.
- Game code can't take over the editor's window: after the game's code the
  editor's whole `Window` is put back, keeping only a cursor warp and IME;
  fullscreen (Dungeonborne's borderless setting runs on Play's first frame),
  resolution, title, decorations and minimize requests are dropped with one
  warning per field (reflected-field diff).
- Port #7: Bevy's `desk_toy` (games/desk_toy). It found that game code saw
  the editor's cameras: its `Single<(&Camera, &GlobalTransform)>` matched
  several, so the cursor never reached the world and the logo could not be
  dragged, and Alien Cake Addict's camera system turned the Scene camera.
  The editor's own entities (`EditorView`) carry a disabling component
  (`HiddenFromGame`) while game code runs, also on Play's first frame, and
  the editor's per-frame systems moved to `EditorUpdate` after it. Also: a
  game can't make the editor click-through (`hit_test`), and
  `project.ron`'s `transparent_window` makes the player's window
  transparent.
- Full-screen effects: `PostProcessShader` on a camera runs a WGSL file over
  what it rendered (Unity's full-screen pass), on 2D and 3D cameras, with
  the `editor::post_process` prelude (`screen`, `pixel`, `time`, `finish`),
  named params in the Inspector, hot reload and errors on their line.
  Samples: vignette, pixelate, CRT. Smoke compiles all three and lists a
  broken one with its line. An effect file dropped on a camera becomes its
  `PostProcessShader` (dropped on another object it says it belongs on a
  camera); Assets ▸ + Shader has **Create effect** (a grayscale template).
  Selecting an effect in Assets previews it on the Inspector's preview
  camera (it used to be drawn as an object shader, which can't compile).
- The Assets "New folder / shader / script / material" rows are one helper
  that focuses the name with its text selected when the row opens, so
  typing replaces the default name (it went nowhere before).
- Fixed: a new prefab instance could stop tracking overrides for good. When
  the prefab file's reload landed in the frame the instance first spawned,
  Bevy (rightly) did not respawn it, but the editor kept waiting for a
  respawn. The reload watcher now runs right before Bevy's spawner, and by
  `Last` an instance that did not respawn stops waiting. Showed up at low
  frame rates (the smoke test's prefab_overrides step).
- Importer for Bevy games made outside the editor: attach the editor and
  call editor.import_project; the live world becomes an editor project (names,
  transforms, hierarchy, lights, cameras, environment; code-built meshes
  written as GLB via a new MeshAsset component; glTF scenes copied; materials
  as MaterialSpec; the game's own components kept as ImportedData) with an
  IMPORT.md that lists each game component with the game functions using it.
  project.ron source_dirs keeps the game's code in the Code tab.
  BEVY_EDITOR_PORT moves an attached editor's API port. Tested on attach_demo.
- Fixes from the first dogfooding agents' reports: Stop with a model inside a
  prefab crashed the editor (Bevy spawner parented a nested instance to an
  entity it had just despawned; only outermost instances are respawned now);
  scripts' spawn() was uncallable because spawn is a reserved word in Rhai
  (now instantiate(), and a test parses every API name in a script);
  editor.ui_key hold_frames holds a key for games; a material switch that
  rejected one shadow-pass frame no longer quits the editor (validation errors
  skip the frame, repeated ones pause drawing for 2 s instead of flickering).
  "Used by" ignores mentions inside strings and comments.
- Scene switching from scripts (Unity's LoadScene): load_scene(path),
  reload_scene(), current_scene() (runtime scene_switch: loads through the
  asset server, swaps every scene entity at the start of a frame; same code in
  the editor and the player). In the editor the open scene restarts as it was
  at Play (unsaved edits included) and Stop returns to it; editor.info has
  running_scene. spawn() also takes prefabs. The gameplay demo restarts on R.
  Smoke step scene_switch (reload loop + load + Stop).
- Script API docs: every function / method / property scripts can use has a
  one-line doc next to its registration (scripting DOCS tables; a test fails
  when one is missing or a row matches nothing). Ctrl+hover a built-in in a
  .rhai file for a card (signatures + doc), completion shows the selected
  entry's doc under the list, editor.script_api returns `doc`. Completion also
  stopped offering words from comments / strings and ranks API names before
  the file's own words. Tested + screenshots.
- The source index honours .gitignore (the ignore crate, ripgrep's walker;
  also nested files and copies outside git): jade-cocoon-bevy-public-v1 went
  from 112 509 files / 12.3M symbols / 325 s to 207 files / 0.85 s (its
  release-review folders vendor every dependency), dmon public 21 268 -> 138
  files; s4league matches git's 64 tracked files exactly. Tested.
- Vertex shaders: a ShaderMaterial file with a `@vertex` function moves its
  vertices (main pass); the prelude has `displaced` / `displaced_world` /
  `vertex_world_position` (Bevy's mesh transform incl. skinning); entry points
  parsed on load and hot reload, materials follow. New sample `waves.wgsl`
  (slope lighting from the same height function); planes get ~4 vertices per
  unit. Saving a shader can no longer quit the editor: a render error handler
  ignores stale pipeline-creation errors (others still quit); a file without
  `@fragment` shows the missing-shader checkerboard. Checked live: add / remove
  `@vertex`, remove / restore `@fragment`; smoke compiles waves.wgsl.
- Scene -> code: the Inspector's 🔗 "Used by" list has "Find all references"
  (opens the Code tab's list for the component type); `editor.find_references`
  takes `show`. The Code tab's requests are one `CodeNav` enum (open a file /
  list references). Find References now skips Rust raw strings (`r#"…"#`).
- Performance pass (measured on a release build, 3 700 objects):
  - the undo history shares the text of unchanged objects between steps
    (`editor_runtime::snapshot::Snapshot`, pieces per entity): 30 edits now
    add 3 MB instead of 85 MB (2.8 MB per step before; 200 steps would have
    been ~570 MB). Scene comparisons (the unsaved-changes marker) are pointer
    checks. The Profiler and `editor.profiler` show the history's size.
  - edit mode no longer runs the fixed loop (FixedUpdate, avian's physics
    sets), like Unity: it ran five schedules ~3 times per frame for nothing
    (RunFixedMainLoop 1.4 ms -> 0.2 ms idle; transforms propagated once per
    frame instead of 4 times). Attached games keep their own loop.
- Find References: right-click a name (or Shift+F12) to list every use in the
  side panel, grouped by file, declarations marked, click to open; a whole-word
  scan outside comments / strings on a background thread (tested);
  `editor.find_references` for the LLM. The editor crate now declares bevy's
  `ui` feature it uses (it only built inside the workspace before).
- Go to Definition in the Code tab: Ctrl+hover card (kind, file:line,
  declaration, docs), Ctrl+click / F12 to jump, a pick list when several
  declarations share the name (same file, then crate, then others), Alt+Left /
  ◀ back. `editor.ui_hover` lets tests (and the LLM) hover with keys held.
- Shader and script errors where you work: a banner and a red line in the
  Code tab, the error on the file and on objects using it in the Inspector,
  `editor.code_errors` for the LLM (read from the log; saving clears it until
  the next compile / run, Play clears script errors).
- Code Map: plugins → systems per schedule → the data each one touches, plus
  every script's data, actions and messages (tested on dmon: 125 systems).
  Messages are linked from `send` to the `on_message` that handles them,
  checked against the objects in the open scene (warns when nobody does).

## Console and profiling
- Console: level filters with counts, search, Collapse, detail pane, Clear on
  Play, Error Pause, links to file and line.
- Profiler: per-phase frame times, per-system timings, render passes, editor
  UI cost, world and asset counts. While it measures (Profiler tab shown, or
  10 s after editor.profiler) an unfocused editor runs at full speed instead
  of its ~20 FPS background cap, so the numbers are the real ones
  (window_focused in the result). Capture Kit, release: 75 FPS (the monitor's
  refresh rate) and ~7 ms main-world CPU while editing and playing.

## LLM control
- 57 `editor.*` methods over BRP (port 15702), MCP server and CLI
  (`bevy-editor-mcp`); `docs/LLM_CONTROL.md` lists them (generated, tested).
- Synthetic UI input (`editor.ui_click` / `ui_drag` / `ui_scroll` / `ui_type` /
  `ui_key`): the LLM clicks and types in the editor without moving the real
  mouse; `bevy-editor --background` keeps the window behind the user's.
- `editor.ui_find`: every visible widget with its text and position (egui's
  AccessKit tree); `ui_click` / `ui_drag` take a widget's text instead of
  pixels, e.g. drag "gold.material.ron" onto "Ball".
- Undo back to the saved state (e.g. undoing a delete) no longer leaves the
  scene marked modified.

## Attached mode and shipping
- Attach the editor to a running game (overlay or second window); guide for
  the neighbouring games in `docs/ATTACH_YOUR_GAMES.md`.
- Build Game (File menu / `editor.build`); release package in
  `dist/BevyEngineEditor/` refreshed after each feature.
- Project Settings (Edit menu): `project.ron` in a window (name, startup
  scene from the project's scenes, window size with presets, transparent
  window, source folders), checked before Save (the scene exists, the size
  is 16..16384, folders exist), with Revert and "Edit project.ron".
  `project_settings::apply` is the one path (the dialog, Set as Startup
  Scene, `editor.set_project_settings`): it saves and updates what the
  editor derived from the file (the Game view's resolution, the window
  title, the code index's folders). A `project.ron` saved in the Code tab or
  another program is adopted within a second. `editor.project_settings`
  reads it; smoke covers both.
- Owner's test session 1 (TestingFeedbackHistory/FeedbackSession1), made
  like Unity:
  - Layout: their arrangement is the default (Hierarchy left; Scene,
    Profiler, Code, Code Map with Assets | Console below; Inspector, Systems,
    Resources right) and the layout is kept in the session (`ui/layout.rs`,
    round-trip test); Window ▸ Reset Layout.
  - Scene view bar: Pivot / Center (Z, the gizmo's pivot point) and Global /
    Local (X) as dropdowns, Snap with the move / rotate / scale increments,
    2D; the tools as an overlay in the view's corner; kept in the session.
  - Hierarchy right-click: the empty space under the rows was 4 px tall, so
    right-click there did nothing; now it opens Create, and a row's menu ends
    with the create items ("Create under X").
  - Assets toolbar: ➕ Create menu and search on top, the folder path on its
    own wrapping row (it ran under the buttons when narrow).
  - Object fields like Unity's for every field naming a file or a scene
    object (`#[reflect(@AssetField::…)]`) and every `Entity`: name and type,
    None / Missing, drag and drop with type check, click pings it in Assets
    or the Hierarchy, double-click opens it, ⊙ picker with Assets / Scene
    tabs and search. Checked live: ping highlights `trigger_zone.rhai` in
    scripts/, the picker sets and resets the script, dropping `spinner.rhai`
    sets it (undo restores), double-click opens it in the Code tab.
  - Project Settings like Unity's: categories Player / Physics / Time /
    Audio / Editor; `project.ron` gained `vsync`, `physics.gravity`,
    `time.fixed_timestep`, `time.time_scale` (while playing only) and
    `audio.volume`, applied in the editor and the player through the
    `GameSettings` resource (systems in the physics, runtime and gameplay
    crates). `editor.set_project_settings` takes sections and changes only
    what they name. Checked live: gravity (0, -3, 0) reaches avian, time
    scale 0.5 in Play and 1 after Stop, a bad key names the right ones.
  - Scene view orientation gizmo like Unity's (top right): the axes turn
    with the camera, click an arm to ease to that side's view (Top, Right,
    Front…), the centre / label toggles Persp / Iso (orthographic 3D, as tall
    as the perspective view at the pivot, so zoom and frame still work),
    Shift+click the centre for a free view, right-click lists the views;
    kept in the session; `editor.camera {view, ortho}`. Checked live.
  - UI system, phases 1 and 2 (roadmap M1, crates/game_ui, docs/UI_SYSTEM.md):
    UiCanvas (Canvas Scaler: scale with screen size / constant pixels),
    RectTransform (anchors, pivot, offsets mapped exactly onto Bevy UI
    insets + margins; rotation / scale around the pivot), UiImage (sprite,
    9-slice, tint), UiText (9-way alignment), UiButton (colour tint),
    UiToggle, UiSlider (follows the pointer position), UiLayoutGroup
    (horizontal / vertical / grid). Shown in the Game view while editing;
    controls react while playing and call on_click() / on_value_changed().
    GameObject > UI and editor.spawn ui_* kinds come from a create-menu
    registry the runtime crates fill (the editor doesn't depend on them);
    editor.ui_layout lists every UI rectangle on screen. The Inspector's
    Rect Transform card (Pos / Width or Left / Right / Top / Bottom, anchors,
    pivot, Unity's anchor presets with Shift / Alt; edits keep the rect in
    place); no 3D gizmo on UI objects. Editing UI in the Game view while
    not playing (ui/ui_edit.rs): click selects the topmost, drag moves,
    eight handles resize, whole canvas pixels, one undo step per drag.
    Inspector object fields no longer slide sideways (they sized themselves
    from last frame's grid column, which they widened). Event lists like
    Unity's On Click (): UiButton.on_click and UiToggle / UiSlider
    .on_value_changed run CallFunction / SetActive / SetInactive /
    ToggleActive / LoadScene entries while playing (ui/events.rs; script
    calls go through UiCall -> ScriptCall). Checked live.
  - Inspector field and enum names like Unity's ("Normal Color", "Toggle
    Active"; the code name on hover): bevy-inspector-egui 0.37.0 vendored
    with that one patch (vendor/bevy-inspector-egui/VENDORED.md,
    [patch.crates-io]). UI objects get no 3D selection outline.
  - UI Input Field (GameObject > UI > Input Field, ui/input.rs) on Bevy's
    EditableText: placeholder, character limit, content types (integer,
    decimal, alphanumeric filters), on_value_changed / on_end_edit lists
    and script hooks; typed text flows back on EditableTextGeneration
    changes, end edit on FocusLost. Checked live (typing, filter, Stop).
  - UI Scroll View (GameObject > UI > Scroll View, ui/scroll.rs): clips and
    scrolls its Content child, which grows with its items; mouse wheel
    (Bevy's ScrollArea) and drag-to-scroll, the drag converted with the
    node's own layout scale so content stays under the pointer in the
    editor's scaled Game view. Checked live.
  - Snapping while moving / resizing UI in the Game view: edges and centres
    snap to the parent's and siblings' within 6 points, a guide line shows
    it, Alt places freely. Checked live (snaps to the canvas centre).
  - Input actions like Unity's Input System (runtime/input_actions.rs):
    project.ron `input` with Unity's default actions, keys / mouse / gamepad
    bindings, composites, dead zone; InputActions resource for game code;
    script functions action_pressed / just_pressed / just_released / value /
    vector; Project Settings ▸ Input page (ui/input_settings.rs) with Listen
    and live values while playing.
  - Fixed: a second Play crashed the debug editor in avian's CCD ("collider
    AABB cannot intersect itself"; sensors reported themselves). Stop
    stripped ColliderOf before Collider, leaving a stale broad-phase proxy.
    runtime::play::StopCleanup lets physics remove its colliders first; the
    API smoke test now plays a CCD ball through a sensor three times.
  - editor.input_actions (bindings and live values for an LLM).
    KeyboardController and CharacterController3d read the Move / Jump /
    Crouch actions (gamepad sticks, rebinding; a half-tilted stick walks at
    half speed). Checked live (W walks both, Space jumps, C lowers).
  - UI Dropdown (GameObject > UI > Dropdown, ui/dropdown.rs): caption and
    chevron, a list over every canvas, a full-screen Blocker that closes it
    like Unity's, option highlight on hover, on_value_changed(index) list
    and script hook; Stop closes an open list. Checked live.
  - Input fields end their edit on a click anywhere else (Unity's
    deselect; Bevy kept the focus until another text box took it).
  - Sample scene scenes/ui_demo.scn.ron: a settings menu with every control
    (name, difficulty, volume, fullscreen, Start / Back) wired by event
    lists to one script. Played through live.
  - Physics joints (physics/joints.rs): Joint3d with Unity's Fixed, Hinge,
    Slider, Ball (Character) and Spring kinds on avian's joints; connected
    body by name or a world point; limits, motors, break force with
    on_joint_break(force); Stop removes them; Scene view gizmos in front of
    meshes. Checked live: a hinge keeps its edge (to 0.01) while turning, a
    pendulum keeps its length, a spring holds, a 10 kg weight breaks a 1 N
    joint at 98.1 N.
  - dist/ refreshed (release build with input actions, Dropdown, ui_demo,
    the second-Play crash fix).
  - Collision layers like Unity's: project.ron physics.layers (Default,
    Ignore Raycast, Water, UI) and ignored_pairs; Project Settings ▸ Physics
    lists the layers and draws the Layer Collision Matrix triangle;
    Collider3d / CharacterController3d `layer` (a dropdown of the layers in
    the Inspector, AssetField::Layer); avian CollisionLayers kept in step,
    also when the settings change while playing; raycast skips Ignore
    Raycast, raycast_layers picks layers. Checked live (a Ghost ball falls
    through the Default ground, rays skip / pick the Ignore Raycast cube).
  - Tags like Unity's: project.ron `tags` (Untagged, Respawn, Finish,
    MainCamera, Player, GameController), Project Settings ▸ Tags, the Tag
    component set from the Inspector header (all selected objects; Add
    Tag… opens the settings), scripts' find_with_tag / this.tag (get and
    set), editor.find {tag}. Checked live (API, find, script retag, Stop
    restores).
  - UI keyboard / gamepad navigation (Unity's EventSystem): Navigate /
    Submit / Cancel input actions (D-pad as a 2D binding), Bevy's automatic
    directional navigation on every control, slider steps, dropdown lists
    taking and returning the focus on open / close, Enter starts typing in
    an input field, Cancel ends it, a yellow focus outline, cleared on Stop.
    Checked live: ui_demo played with keys only (name field → Difficulty →
    Hard → Volume +20% → Fullscreen → Start).
  - A canvas with no camera named draws with the primary camera Bevy
    renders last (highest order), so a later camera can't cover the UI; a
    tie of primary cameras is warned about by name.
  - Project Settings ▸ Quality (Unity's Quality page): shadow resolution
    (Low 512 … Very High 4096; point / spot lights half), shadow distance,
    cascades (1 / 2 / 4) and soft shadows, in project.ron `quality`;
    runtime/src/quality.rs applies them to the shadow maps, every
    directional light's cascades and the game / editor cameras' filtering
    when the settings change, and to a light or camera when it appears.
    Defaults equal Unity's High level and Bevy's own defaults.
  - The owner's "code knows, it doesn't guess" audit finished: the source
    index, the Hierarchy roots and search, the scripts' entity snapshot,
    script hot reload (AST and params) and code-error staleness all react to
    events (OS file watches, observers, change ticks) instead of timers; the
    Systems list keeps its 2 s capture with the reason in a comment.
  - File ▸ Build Settings (Ctrl+Shift+B, Unity's window): Scenes In Build
    with the startup scene as index 0 and project.ron `build_scenes` after
    it (Up / Down / Make First / remove, Add Open Scene), Build / Build and
    Run; scripts' load_scene(index), scene_count(), scene_index();
    "Set as Startup Scene" keeps the old one in the build. Checked live.
  - Physics materials like Unity's Physic Material: *.physics.ron assets
    (dynamic / static friction, bounciness, friction / bounce combine),
    Collider3d.material (a Physics Material field), Assets ▸ Create, the
    Inspector edits the file, dropping it on an object sets the collider;
    applied on collider (re)build and on the file's asset events. Checked
    live: a 0.95 / Maximum ball rebounded 3.5 m of a 4 m drop (a plain one
    didn't), an edit while playing reached the collider in 0.37 s.
  - Physics Debugger (Window ▸ Physics Debugger, Unity's): collider
    filters by body kind / triggers / sleeping, contact points and normals,
    the simulation's counts, the selected body's mass, velocities, sleep
    and contacts; editor.physics_debug. The settings and one-shot query
    systems moved to runtime::physics_debug (the editor no longer reaches
    the physics crate's settings by reflection type path).
  - Script overlap queries (Unity's OverlapSphere / OverlapBox /
    CheckSphere, plus _layers forms; bounds first, then parry's exact
    test). The character controller moves only against the layers its
    layer collides with (checked live: a Default character fell through a
    Water floor the matrix ignores, a UI one stood on it). Scripts get the
    project's layers when the settings change, not by comparing them with
    their last copy every frame.
  - Player prefs (Unity's PlayerPrefs): runtime::player_prefs, a RON file
    (the editor's in <project>/.editor, a built game's in the user's data
    folder), saved by prefs_save() and on exit; scripts' prefs_* functions;
    Edit ▸ Clear All PlayerPrefs; editor.player_prefs.
  - Rebinding while playing (Unity's interactive rebinding / binding
    overrides): an explicit Rebinding state (Idle / Listening) in
    InputActions, overrides over the project's bindings kept in the player
    prefs, applied on entering Play, cleared on Stop; the ActionRebound
    message; scripts' start_rebind / binding_name / reset_bindings…
    Checked live with synthetic keys: K replaced Space without the
    rebinding press jumping, the override came back on the next Play.
  - Input Debugger (Window ▸ Input Debugger, Unity's): game input focus,
    keys held, mouse, each gamepad's sticks / triggers / buttons, the
    actions' values and bindings (rebound marked); the same devices in
    editor.input_actions. Checked live: Shift+W held showed KeyW and
    ShiftLeft, Move (0, 1) and Sprint pressed.
  - UI prefabs: a prefab instance holding UI is a Bevy GhostNode (the
    ghost_nodes feature, game_ui), so Create Prefab on a UI panel or a
    whole Canvas keeps the layout (it collapsed to 0×0 before) and a
    script's copy lays out under the canvas. Scripts set `parent` (Unity's
    SetParent; loops refused); a script's prefab instance is named after
    its file, as in the editor. Checked live: the Menu kept 219,44
    449×633 as an instance, in Play and spawned by a script.
  - Presets (Unity's): a component's menu ▸ Presets ▸ Save as Preset /
    Apply <name>, *.preset.ron (untyped reflect RON), drop on an object,
    the asset Inspector's Apply to selection, editor.save_preset /
    apply_preset; PresetIndex and the quick search's asset list rebuilt on
    file events (no 3 s walk). Checked live: Title's UiText applied to
    Status (font 36 → 56), undone in one step; the submenu screenshot.
  - Unity's compact event rows: UiAction carries
    InspectorLayout::EventAction (a type attribute) and its `function`
    AssetField::ScriptFunction; the Inspector draws action + function on one
    line (stacked when narrow), the object under it; the function dropdown
    lists the target's script functions (read when the pointer comes onto
    it), No Function, a red line for a name gone from the script. Checked
    live: Start's On Click shows start_game among the 7 functions of
    ui_demo.rhai; picking name_entered changed it, one undo restored it.
  - UI navigation, Unity's rest: a held direction repeats (0.5 s, then
    0.1 s; NavHold, one enum), a control is a target only while
    interactable and not mode None (synced on the control's and its
    UiNavigation's changes), UiNavigation (Automatic / Horizontal /
    Vertical / None / Explicit with named neighbours).
  - Assets rename / move / delete like Unity's Project window
    (`asset_ops.rs`): right-click Rename…, drag a file onto a folder (tree or
    listing), Delete… with a dialog listing what uses it (kept in
    `.editor/deleted/`). A move rewrites the references in scene, prefab and
    material files, project.ron's startup scene and the open scene's objects;
    scripts naming the path are listed. API: editor.move_asset /
    asset_uses / delete_asset (smoke-tested). Checked live through the UI.
  - Unity's scene row on top of the Hierarchy: the scene's name (* when
    unsaved), its arrow folds the objects away, an object dropped on it
    becomes a root, right-click: Save, Save As, Set as Startup Scene, Show
    in Assets, Create. Checked live.
  - Unity's two-column Project window: the Assets panel shows the folder
    tree on the left (from 420 px wide; one column when narrower), the
    shown folder highlighted; every way of showing a folder goes through
    `show_folder`, which opens its parents. The tree's subfolders are read
    when a folder opens and after files change (the file watcher).
  - The editor knows which files changed: one OS watch on the project folder
    (`file_watch.rs`, notify-debouncer-full as Bevy builds it) replaces the
    Assets panel's 2 s folder re-read, scene_watch's twice-a-second check and
    the window-focus re-read; changes wait during Play and Stop re-reads them.
    Checked live: project.ron adopted in 0.25-0.5 s, the Code tab reloads its
    script, the Assets listing gains and drops a new file, the open scene
    reloads from an edited file and back, a change during Play is adopted on
    Stop.
  - Project Settings is a dock tab next to the Inspector (as the owner keeps
    Unity's), not a modal; no Save button: an edit applies when finished (a
    drag let go, a field left, a click), one with a problem stays with the
    problem in red until fixed or reverted; between edits the tab shows the
    saved settings (an API change shows at once). Checked live.
  - Fixed: a tab asking for another tab (the Resources panel's Project
    Settings link, an object field's ping) changed egui_dock's placeholder
    while the dock was drawing; open_tab is now queued and applied around the
    dock pass.
  - Owner's rule "code knows, it doesn't guess": Play / Stop / view switches
    send `ui::UiRequests` (no more `was_playing` / last-view comparisons;
    code_errors learns Play started from `playmode::play`). project.ron and
    the Code tab's open file are re-read on window focus, on Stop and on
    `editor.refresh`, not every second. Checked live: an outside edit isn't
    picked up by a timer, refresh adopts it, the Code tab reloads its file.
  - Resources and Systems panels say what they are; avian, parry and rhai
    count as engine (hidden by default) except settings resources, which
    stay with a link to their Project Settings category.
- A game's own 2D camera follows the game's screen: picking 1920x1080 or
  640x360 in the aspect menu shows the area the game's window of that size
  would (Breakout: 720 → 1080 → 360 world units tall), and the player's
  window when resized; the scene stays unmodified (`GameScreenSize`,
  `WindowSizedCamera`, test `window_sized_cameras_follow_the_screen`).
- Performance pass with 3000 objects (dev build numbers): the scripts' world
  snapshot is kept between frames and only changed entities are refreshed
  (0.70 ms → 0.30 ms a frame; test `kept_snapshot_sees_changes_made_between_frames`);
  the Hierarchy caches its flattened rows too (0.55 → 0.36 ms; 0.24 ms with 25
  objects), checked live: reparent, root and child reorder, delete + spawn,
  rename and undo show within 30 ms. The Profiler splits the editor UI's cost by
  panel (`editor_ui_parts` in `editor.profiler`).
  Fixed on the way: `editor.reparent {parent: null, index}` ignored the index
  for an object that was already a root (now reorders the roots, returns its
  root index); moving the selected object under another parent now expands
  the Hierarchy to it again.
- Sample: `scripts/click_push.rhai` on physics_demo's camera: clicking an
  object in the Game view knocks it away (`mouse_ray()` + `raycast`) and
  flashes it (`after(..)`). The Inspector's Transform card got 📄 / 🔗 too.
- Any component's source from the Inspector: 📄 opens a type outside the
  index from its crate's folder, read-only: Bevy's (Cargo's registry, the
  locked version) and the editor's own components (its workspace).
  `editor.type_source {type}` gives the same for the LLM, and
  `editor.read_source` reads those files. Checked: Vignette, Transform,
  Handle<Image>, GameCamera, ColorAdjustments, PostProcessShader resolve;
  GameCamera's 📄 opens components.rs at its definition.
- Scripts: `after(2.0, "explode")`, `every(1.0, "tick")`, `cancel("tick")`
  (Unity's Invoke / InvokeRepeating / CancelInvoke; timers live on the
  object's `ScriptInstance`, so they go with it, a scene switch and Stop)
  and `on_collision_exit` / `on_trigger_exit` (an exit stays a trigger
  exit when its sensor is already gone). The runner's hook calls are one
  `call_hook` (four copies before). Checked live: a ball falling through a
  sensor box logs enter 0.67 s / exit 0.97 s, `after(0.5)` at 0.52 s, four
  `every(0.25)` ticks then `cancel`, and a timer naming a missing function
  says so.
- Scripts: `mouse_position()`, `screen_size()`, `mouse_ray()`,
  `screen_ray(p)` (Unity's `ScreenPointToRay`) and `world_to_screen(p)`,
  from a per-frame snapshot of the game's window and main camera (scripts
  run inside the game's screen, so in the editor it is the Game view in the
  game's pixels). Checked live: a click placed with `world_to_screen` on
  the Red Cube reads back the same `mouse_position()` and its ray passes
  0.00001 from the cube's center.
- Post-processing components (Add Component ▸ Post-processing, like Unity's
  stack): `ColorAdjustments` (exposure, contrast, saturation, hue, white
  balance; written into Bevy's `ColorGrading`, with HDR turned on while
  hue / white balance / contrast need Bevy's tonemapping pass and given back
  on removal) and Bevy's own `Vignette`, `ChromaticAberration`,
  `DepthOfField`, `MotionBlur`, `Fxaa`, `Smaa`, `ContrastAdaptiveSharpening`
  as scene components; `PostProcessShader` moved to the same category.
  Checked live: each renders in the Game view without errors, a scene with
  them saves and loads. The API's JSON now writes floats JSON can't hold as
  "inf" / "-inf" / "NaN" and reads them back (`reflect_json`'s processors,
  used by every JSON path: API, multi-edit, scripts); `DepthOfField` could
  not be added through the API before (its `max_depth` is infinite).
- The Scene view keeps the scene's sky (its `Environment`) when game code
  sets `ClearColor` (Breakout's light grey shows only in the Game view), and
  game cameras no longer render under the Scene view during Play: they
  were blended through it (faint doubled bricks) and cost a full extra
  render of the game.
