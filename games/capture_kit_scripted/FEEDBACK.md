# Capture Kit slice: editor feedback

Game: a slice of the owner's Capture Kit (island, third-person player, creatures from primitives, melee, orb capture,
gathering, crafting, HUD) rebuilt inside BevyEngineEditor. Editor exe: `target/agents/bevy-editor.exe` (built
2026-11-06 19:43), port 15801. Newest entries at the bottom of each section.

## Gaps and bugs

### `spawn()` cannot be called from a script: `spawn` is a reserved Rhai keyword
- Severity: blocker
- Area: scripting
- What I tried: `let b = spawn("sphere", vec3(0.0, 3.0, 0.0));` in `start()` (SCRIPTING.md and `editor.script_api` both
  document `spawn(kind_or_model, position) -> Entity`). Also `Fn("spawn").call("sphere", ...)`.
- What happened: compile error `scripts/probe.rhai: 'spawn' is a reserved keyword (line 5, position 13)`; the
  `Fn("spawn")` form fails at run time with `start(): Syntax error: 'spawn' is a reserved keyword`. Rhai reserves
  `spawn` (with `go`, `thread`, `async`, `await`, `yield`...), so the registered function can never be reached. No
  sample script calls it, so nothing caught it.
- Workaround: object pools placed in the scene at edit time (the orb, hit effects) and moved / shown by scripts.
- Suggestion: register it under another name (`spawn_object`, `instantiate` like Unity's `Instantiate`) and keep a
  test that compiles every documented call. Also check the other names in `DOCS` against Rhai's reserved list.

### `editor.ui_key` cannot hold a key, so movement cannot be play-tested with synthetic input
- Severity: major
- Area: API
- What I tried: `ui_key {"key":"W"}` while playing. A probe script logged `key_just_pressed("W")` and
  `key_pressed("W")` both true on one frame (good: game scripts do see synthetic keys and `ui_click` in the view
  gives `mouse_just_pressed("Left")`). But there is no `hold_frames` / `duration` parameter, no key-down / key-up
  pair, and `modifiers` only covers ctrl / shift / alt. Walking, sprinting (Shift + W held), a hold-to-aim throw or a
  charged attack cannot be tested.
- Workaround: debug keys in my player script (F6 toggles auto-run forward, F7 toggles sprint) so a single key press
  drives movement during tests.
- Suggestion: `ui_key {"key":"W","hold_frames":60}` or `ui_key_down` / `ui_key_up`, plus several keys at once
  (`keys: ["W","Shift"]`).

### No mouse movement in scripts: no mouse-look camera
- Severity: major
- Area: scripting
- What I tried: a third-person camera orbiting with the mouse, as in the kit (`Mouse: Look`).
- What is missing: scripts get mouse buttons only. No `mouse_delta()`, `mouse_position()`, wheel, or cursor
  grab / lock. (`editor.ui_drag` exists, but a game script cannot read the motion.)
- Workaround: the camera orbits with the arrow keys (Left / Right yaw, Up / Down pitch).
- Suggestion: `mouse_delta() -> Vec3/Vec2`, `mouse_position()`, `mouse_wheel()`, `lock_cursor(bool)` (Unity's
  `Input.GetAxis("Mouse X")` + `Cursor.lockState`).

### Editor crashes on Stop: panic in `world_instance_spawner_system` (despawned entity)
- Severity: blocker
- Area: scene/prefabs
- What I tried: Play on `scenes/island.scn.ron` (6 prefab instances: Tree x2, Rock, Crystal, three creature
  prefabs; scripts running), then, while playing, `editor.spawn` an empty "Probe" + `add_component Script`, let it
  run ~10 s, then `editor.stop`.
- What happened: the editor process died right after `editor::state: Stopped`:
  `panicked at bevy_world_serialization-0.19.1\src\world_asset_spawner.rs:517:23: Entity despawned: The entity with
  ID 762v0 is invalid; its index now has generation 1` in system
  `bevy_world_serialization::world_asset_spawner::world_instance_spawner_system`. Looks like a prefab (world asset)
  instance spawn still pending for an entity that Stop's snapshot restore despawned. Full stderr kept in
  `games/capture_kit/_shots/crash1_stderr.log` (panic at line 1743). Unsaved edits are lost (I had saved just
  before Play).
- Workaround: save before every Play.
- Suggestion: make the restore cancel pending instance spawns, or spawn with `queue_handled` / check the entity
  still exists; a crash on Stop should never lose the user's session.

### HudText set on the first frame of Play is lost if the text never changes again
- Severity: major
- Area: components
- What I tried: `set_text("HudItems", ...)` / `set_text("HudParty", ...)` from a script every 0.1 s (same text each
  time, the inventory had not changed yet).
- What happened: the screen kept showing the edit-time text ("Items", "Party") although `editor.entity` showed the
  component's `text` updated. In `gameplay/src/hud.rs`, `spawn_hud_ui` builds the UI with the old text, the
  `set_text` handler changes the component in the same frame, and `update_hud_ui` skips changes while
  `hud.is_added()`; later `set_text` calls with the same text don't mark it changed (`if hud.text != text`). Texts
  that change every frame (my HP line) looked fine, which hides the bug.
- Workaround: none clean (make the text differ, e.g. a hidden counter).
- Suggestion: in `update_hud_ui` copy `hud.text` whenever it differs from the UI `Text`, not only on change.

### Script `set()` merges enum values key by key: re-setting a colour can fail every frame
- Severity: major
- Area: scripting
- What I tried: from a script, `find("Environment").set("Environment", #{ clear_color: #{ Srgba: #{...} },
  ambient_brightness: ... })` for a day/night cycle; also a probe with only a literal `clear_color`. The same change
  through `editor.set_component` works.
- What happened: `component change on 661v0 failed: invalid value: map, expected map with a single key`, every
  frame. `scripting/src/components.rs::merge` deep-merges JSON objects blindly, so an enum (Color) patch whose
  variant differs from the stored one ends up with two keys (`{"Srgba":..,"LinearRgba":..}`). (I could not pin
  down which Environment field was the mixed one before the crash above.) The API's `set_component` does the
  variant-aware merge described in LLM_CONTROL.md; scripts don't. DirectionalLight and CameraEffects colour
  changes from the same script did work.
- Also: the warning names the entity only by index (`661v0`), not by name, component or script:line, so finding
  the failing call took a probe script, and it is not in `editor.code_errors`.
- Workaround: none found for Environment.
- Suggestion: share the API's reflect-aware merge with scripts; put entity name, component and script:line in the
  message and in `editor.code_errors`.

### Script `set()` does not accept "#rrggbb" colours (the API does)
- Severity: minor
- Area: scripting
- What I tried: `this.set("HudText", #{ color: "#ff5050" })`.
- What happened: `component change on 730v0 failed: unknown variant '#ff5050', expected one of 'Srgba', ...` every
  frame, as a log warning only.
- Workaround: a helper `fn rgb(r, g, b) { #{ Srgba: #{ red: r, green: g, blue: b, alpha: 1.0 } } }`.
- Suggestion: accept the same friendly colour formats as `editor.set_component`, plus an `rgb()` / `hex()` builtin.

### No way to reach an entity's children or parent from a script
- Severity: major
- Area: scripting
- What I tried: flash a creature's body part when hit (the kit flashes the "body" primitive), swing the player's
  club child.
- What is missing: no `this.children`, `this.parent`, `find_child("Body")`, or `find` relative to an entity.
  `find()` is global and every prefab instance has the same child names.
- Workaround: each creature picks the nearest object named `<Species>Body` (`find_all` + distance); the club has a
  unique name.
- Suggestion: `this.children`, `this.parent`, `this.find("Path/Child")` (Unity `transform.Find`).

### Prefab instance wrapper has the same name as the prefab root, so names are ambiguous
- Severity: major
- Area: scene/prefabs
- What I tried: `create_prefab` on "Wild Kindlet", later `delete {"entities":["Wild Fluffin","Wild Mossnut","Wild Kindlet"]}`
  and `spawn ... parent: "Wild Kindlet"` in a batch.
- What happened: an instance is a wrapper entity named like the prefab, with the prefab root as a child of the
  same name ("Rock" > "Rock"). Name lookups log `2 entities are named 'Wild Kindlet'; using the first` and can hit
  the wrong one: my delete removed the inner root of one instance (recorded as a prefab override
  `removed: ["Wild Kindlet"]`) and left the wrapper; a new root got auto-renamed "Wild Kindlet (1)" and its parts
  were parented to the old leftover. Scripts using `find_all("Wild ")` also get the wrappers, which carry no script
  variables. In Unity the instance root is the prefab root (no extra level).
- Workaround: rename every wrapper ("Herd Fluffin"); use ids instead of names in batches.
- Suggestion: drop the wrapper level or give it a distinct name, and make an ambiguous name in a mutating call an
  error rather than a warning.

### `editor.spawn` schema has no `prefab` kind although it works
- Severity: minor
- Area: docs
- What I tried: `spawn {"kind":"prefab","path":"prefabs/Tree.scn.ron"}` (as `create_prefab`'s help says).
- What happened: it works, but the `kind` enum in the schema (`bevy-editor-mcp tools`) lacks `prefab`, so a strict
  MCP client would refuse the call.
- Suggestion: add `prefab` to the enum and the help text.

### Enum docs and errors don't show struct-variant fields
- Severity: minor
- Area: docs
- What I tried: `Collider3d.shape: {"Cylinder": [0.3, 3.0]}` (PHYSICS.md says `Cylinder(radius, height)`) and
  `ParticleEmitter.shape: {"Sphere": 0.2}` (COMPONENTS.md says `Sphere(radius)`).
- What happened: `invalid type: sequence, expected struct variant. Expected format (the default value): {..."shape":"Auto"}`.
  The error shows only the default variant, so the field names (`{"Cylinder":{"radius":..,"height":..}}`) had to
  be read from the Rust source. Script params: `{"Integer": 3}` fails (variants are listed, good), but
  SCRIPTING.md says integer defaults work without saying they are stored as `Number`.
- Suggestion: list every variant with its fields in the error (or in `component_types`), and write the docs in
  JSON form: `{"Cylinder": {"radius": 0.3, "height": 3.0}}`.

### Rhai backtick strings don't process `\n`
- Severity: polish
- Area: docs
- What I tried: `` set_text("HudStatus", `HP ${hp}\nSTA ${sta}`) ``.
- What happened: the HUD shows a literal `\n` (Rhai backtick strings are raw). SCRIPTING.md uses backticks for
  interpolation, so this is easy to trip over.
- Suggestion: a note in SCRIPTING.md (maybe a Code tab hint).

### No HUD images or bars; no world-space text
- Severity: major
- Area: components
- What I tried: the kit's HUD (item icons from `assets/ui/icons`, HP / stamina bars) and floating damage numbers.
- What is missing: `HudText` is the only UI component: no image, no filled bar, no panel / background, no layout.
  No way to put text at a world position (no world-to-screen in scripts, no 3D text component).
- Workaround: bars drawn with `|` and `.` characters; damage numbers in one HudText near the screen centre; the
  copied icons are unused.
- Suggestion: `HudImage` (path, size, tint, fill amount for bars), `HudPanel`, and either `world_to_screen(pos)` for
  scripts or a `WorldText` / billboard component (Unity: filled UI Image, world-space Canvas).

### No persistent state across `load_scene`, no shared globals
- Severity: major (design; not reached at run time)
- Area: scripting
- What I tried: planning a second scene reached with `load_scene` that keeps the inventory and party.
- What is missing: script variables live on entities, and `load_scene` replaces all of them. No
  `DontDestroyOnLoad`, no global store, no save-data API. (Reading another entity's vars, e.g.
  `find("Player").items`, does work within one scene.)
- Suggestion: a `globals` map that survives scene loads (or a "persistent" flag on an entity), plus
  `save_data(key, value)` / `load_data(key)`.

### Small gaps met while writing the slice
- Severity: minor
- Area: scripting / API
- `key_just_released()` is missing (the kit throws on Q release; I track the previous key state by hand).
- Entities cannot be renamed from a script (`name` is read-only).
- `MeshPrimitive` cylinders / spheres have no segment count (the 44 m island cylinder is visibly polygonal).
- No project-settings method: I edited `project.ron` (`startup_scene`) by hand.

## Not tested (the run was stopped before)
Walking / sprinting / jumping in play, melee hits on creatures and nodes, the orb throw (dynamic body moved by a
script, `on_collision` against a CharacterController3d), shakes and capture, crafting, day/night, `editor.build`
and the packaged player. Scripts for all of these are written (see README.md) but unverified. In the one short
Play run: creatures wandered, a Kindlet noticed and attacked the player (HP went 400 -> 40, damage numbers
showed), the camera followed, the HUD status line updated.

## What worked well
- Building the island, props and 3 creature prefabs (from the kit's primitive body data, ~10 parts each) through
  `editor.batch`: fast (10-60 ms per batch), and every error said which command failed and why.
- `create_prefab`, `spawn kind=prefab`, and `prefab_overrides` list / apply: per-prefab Script params set on an
  instance and applied to the prefab file worked first time.
- Script params (`param()`) appear from the source and are settable through the API: one creature script drives
  all species.
- WGSL ShaderMaterial with a vertex stage: the sea shader (waves, shore foam band by distance from the island,
  fresnel, sparkles, `shade_custom` with the slope normal) compiled first try and hot-reloaded on save.
- Game scripts do receive `editor.ui_key` taps and `editor.ui_click` (as `mouse_just_pressed("Left")`).
- Reading another entity's script variables (`c.hp`, `c.state`) made the target readout and the capture-chance
  preview easy.
- `ScriptState` in `editor.entity` (every `this.` variable while playing) is a great debugging aid.
- Blender-made glTF models (tree, rock) loaded with `kind=model`; `ConvexFromMesh` collider on the rock.
