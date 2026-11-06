# Ashen Circle (arena_brawler) - editor gap log

Game: a class-based arena brawler built only through the editor API, Rhai scripts, WGSL shaders and
Blender-made GLBs. Editor exe: `target/agents/bevy-editor.exe` (build of 2026-11-06 19:43). Port 15802.

Ordered roughly by how much each one hurt. Newest findings are added at the end of their severity group.

---

## Blockers

### Script `spawn()` cannot be called: `spawn` is a reserved keyword in Rhai
- Severity: blocker
- Area: scripting
- What I tried: `let a = spawn("sphere", vec3(2.0, 1.0, 0.0));` in a script (as documented in SCRIPTING.md and `editor.script_api`). Also `Fn("spawn").call("sphere", pos)`.
- What happened / what is missing: the script does not compile: `scripts/_test/tester.rhai: 'spawn' is a reserved keyword (line 3, position 11)`. With `Fn("spawn").call(..)`: `start(): Syntax error: 'spawn' is a reserved keyword`. Rhai reserves `spawn` (with `go`, `thread`, `sync`, `async`, `await`...), so the documented function is unreachable from any script. No test calls it from Rhai source.
- Workaround: every runtime spawn in this game goes through **Spawner components driven by scripts**: `this.set("Spawner", #{ prefab, name, velocity, count: n + 1 })` makes the Spawner spawn exactly one more. Projectiles, enemy waves (4 gate spawners) and loot drops (each enemy's own Spawner fires its loot on death) all work this way. It works, but it is roundabout: one spawn per entity per frame, the spawner's GlobalTransform is last frame's, and the spawned thing can only be configured through its name and its prefab's params.
- Suggestion: rename to `spawn_object()` / `instantiate()` (Unity: `Instantiate`) and keep `spawn` out of docs, or register it through `Engine::register_custom_syntax`/disable the reserved symbol if Rhai allows. Add a test that compiles a script calling it.

### Editor crashes on Stop after a Play session where Spawners spawned prefabs
- Severity: blocker
- Area: scene/prefabs (play mode)
- What I tried: `scenes/arena_warden.scn.ron`, Play for ~60 s (the 4 gate Spawners spawned `prefabs/Enemy_Ashling.scn.ron` copies, enemies' own Spawners may have spawned loot / shot prefabs, the hero died), then `editor.stop`, then `editor.set_view {"view": "scene"}`.
- What happened / what is missing: `stop` answered and logged "Stopped", then the editor process died (the next request got a connection reset). `_editor.log`:
  `thread 'main' panicked at bevy_world_serialization-0.19.1/src/world_asset_spawner.rs:517:23: Entity despawned: The entity with ID 864v1 is invalid; its index now has generation 2.` in system `bevy_world_serialization::world_asset_spawner::world_instance_spawner_system`. Looks like Stop despawns play-time entities while a world/scene instance for one of them (a prefab spawn or the Hero/Arena prefab instances being re-spawned after the restore) is still queued in Bevy's instance spawner.
- Workaround: none; save before every Play. The scene was saved before Play, so nothing was lost.
- Suggestion: on Stop, drain / cancel pending `WorldInstance` spawns of despawned entities (or despawn with `try_despawn` and let the spawner skip missing parents); a regression test: Spawner with a prefab at interval 0.01, Play a few frames, Stop.

## Major

### `editor.ui_key` cannot hold a key: games that need held keys (WASD) cannot be play-tested
- Severity: major
- Area: API
- What I tried: `editor.ui_key {"key": "K"}` while playing reaches `key_just_pressed("K")` in a script (good). For movement I need `key_pressed("W")` true for many frames.
- What happened / what is missing: `ui_key` has only `key` and `modifiers`; it is a press then a release on the next frame. There is no `hold_frames` / `duration`, no `ui_key_down` / `ui_key_up`. So WASD movement, held attacks and charge abilities cannot be driven by an LLM tester.
- Workaround: an `autopilot` param in my player script that walks / attacks by itself, used only for tests.
- Suggestion: `ui_key {key, hold_frames}` or `ui_key_down` / `ui_key_up` (and the same for mouse buttons), like Unity's Input System test fixtures (`Press`, `Release`, `Set`).

### No way to hand data from one scene to the next (class choice in a menu)
- Severity: major
- Area: scripting
- What I tried: menu scene where the player picks a class, then `load_scene("scenes/arena.scn.ron")`. The arena must know which class was picked.
- What happened / what is missing: all script variables live on entities and die with the scene; there is no global store, no `DontDestroyOnLoad`, no `load_scene(path, data)`, no PlayerPrefs.
- Workaround: one arena scene **per class** (`arena_warden`, `arena_hexblade`, `arena_thornseer`), each = an instance of the shared `prefabs/Arena.scn.ron` + that class's hero prefab. The menu loads `scenes/arena_<class>.scn.ron`. Fine for 3 classes, does not scale (difficulty, unlocked gear, score...).
- Suggestion: a small persistent key/value store for scripts (`global_set("class", "warden")` / `global_get`), kept across `load_scene` / `reload_scene` (and optionally saved to disk like PlayerPrefs), or entities marked "keep on scene load".

### Scripts cannot reach their own children (or any entity by id path)
- Severity: major
- Area: scripting
- What I tried: an enemy prefab whose root has the script and the shader (hit flash, dissolve) and children for eyes, horns, arms. On death the body dissolves; the children should fade too. A spitter wanted a child "Muzzle" spawner.
- What happened / what is missing: no `this.children`, `this.find_child("Eye0")`, `this.parent`. `find("Eye0")` is global and every enemy has an "Eye0". So only the root can be driven: children keep their look while the body burns away, and every per-instance effect has to sit on the root (one Spawner, one ParticleEmitter per entity).
- Workaround: put Spawner + ParticleEmitter + ShaderMaterial + Script all on the root; shrink nothing else; accept glowing eyes floating for 0.7 s during the death dissolve.
- Suggestion: `this.children()` (array), `this.child("Name")` / `this.find("Path/Below")`, `this.parent` (Unity: `transform.Find`, `GetComponentInChildren`).

## Minor

### `create_prefab` has no file name parameter
- Severity: minor
- Area: scene/prefabs
- What I tried: three hero prefabs whose root must be named `Player` (camera FollowTarget, enemies and scripts find it by name).
- What happened / what is missing: the file is named after the entity, so all three became `prefabs/Player.scn.ron` (then `Player_1`...). No `path` / `name` param.
- Workaround: create, then move the file on disk to `prefabs/Hero_<class>.scn.ron`.
- Suggestion: optional `path` param on `editor.create_prefab`.

### `editor.spawn kind=prefab` works but is not in the params schema
- Severity: minor
- Area: API
- What I tried: `editor.spawn {"kind": "prefab", "path": "prefabs/Hero_Warden.scn.ron"}` as `create_prefab`'s help says.
- What happened / what is missing: it works, but the `kind` enum in the schema (MCP tool list) is `cube, sphere, ..., environment, model` without `prefab`, so an MCP client that validates input rejects it.
- Workaround: raw JSON-RPC.
- Suggestion: add `prefab` to the enum and mention `path` for it.

### No API to create a shared material file
- Severity: minor
- Area: API
- What I tried: `editor.edit_material_file {"path": "materials/ash_wall.material.ron", ...}` to create the wall material.
- What happened / what is missing: `'materials/ash_wall.material.ron' was not found under assets/`. Creating one is UI-only (Assets > + Material, or the MaterialSpec menu).
- Workaround: wrote the `.material.ron` by hand, then `set_material {asset: ...}` works fine.
- Suggestion: `edit_material_file` with `create: true`, or `set_material {save_as: "materials/x.material.ron"}`.

### Rhai top-level `const` is invisible inside functions
- Severity: minor
- Area: scripting / docs
- What I tried: `const ASH = "prefabs/Enemy_Ashling.scn.ron";` at the top of the director script, used inside `fn wave_list()`.
- What happened / what is missing: the editor calls functions with `eval_ast(false)`, so top-level statements (including `const`) never run; functions can't see them anyway in Rhai. Easy to fall into, not documented.
- Workaround: inline the strings.
- Suggestion: evaluate the top level once per script instance (or document "no top-level code; use start()").

### Rhai backtick strings do not process `\n`
- Severity: minor
- Area: docs
- What I tried: `set_text("HUD Banner", `YOU FELL ON WAVE ${w}\nkills: ${k}`)`.
- What happened / what is missing: shows a literal `\n` (Rhai's backtick literals are raw). HudText docs say "`\n` for new lines", which is true only for `"..."` strings.
- Workaround: `"...\n..." + x` or real line breaks inside the backticks.
- Suggestion: one line in SCRIPTING.md next to the HudText / set_text docs.

### Script-spawned entities could never be addressed again (if `spawn` compiled)
- Severity: minor (masked by the blocker above; found by reading `crates/scripting/src/runner.rs`)
- Area: scripting
- What I tried: planned `let p = spawn(..); p.dir = v; send(p, "init", data);`.
- What happened / what is missing: `spawn` returns a pending id (PENDING_BASE + n). Variables set on it (`p.x = ..`) and messages sent to it are keyed by that pending id and are dropped once the real entity exists, and the handle is not valid next frame. So a spawned object can't be given data except through components (`p.set("Script", #{ params: [...] })`).
- Workaround: none needed today (Spawner route).
- Suggestion: map pending ids to the real entity after spawning (vars, inbox, later lookups), or return the real entity.

### No per-entity particle burst; `emit("burst")` targets a name
- Severity: minor
- Area: scripting / components
- What I tried: every enemy has a ParticleEmitter for hit sparks; on a hit only that enemy should spark.
- What happened / what is missing: `emit("burst", #{ target: "Name" })` bursts every emitter with that name, and all enemies of a kind share a name.
- Workaround: `this.set("ParticleEmitter", #{ emitting: true })` for ~0.1 s, then off.
- Suggestion: `this.burst(count)` / `emit("burst", #{ entity: this, count })`.

### No world-space text and no world-to-screen for HUD
- Severity: minor
- Area: components / scripting
- What I tried: floating damage numbers and health bars over enemies.
- What happened / what is missing: HudText is screen-anchored only; scripts can't convert a world point to screen pixels.
- Workaround: one centered "-12" HudText for damage taken; boss bar as text at the top.
- Suggestion: a `WorldText` / billboard component, or `world_to_screen(pos)` + HudText `offset` in pixels from TopLeft.

### `this.forward` / `this.rotation` are local, there is no world rotation
- Severity: minor
- Area: scripting
- What I tried: aim from the hero's facing; the hero is a child of its prefab instance.
- What happened / what is missing: `forward` is computed from the local Transform. Works only because the instance root is unrotated.
- Workaround: keep prefab instance roots unrotated; I track facing in a script variable.
- Suggestion: `world_forward` / `world_rotation` (like `world_position`).

### CharacterController3d treats the local translation as world space
- Severity: minor (found in `crates/physics/src/character.rs`)
- Area: physics
- What I tried: hero = CharacterController3d on the prefab's root, which is a child of the prefab instance.
- What happened / what is missing: move-and-slide starts from `transform.translation` (local) and writes the result back to it as if it were world space, so a controller under a moved / rotated parent would cast from the wrong place.
- Workaround: hero prefab instances stay at the origin.
- Suggestion: use GlobalTransform for the cast and convert back to local.

### Prefab instance root and the prefab's own root share the same name
- Severity: minor
- Area: scene/prefabs
- What I tried: `create_prefab` on `Dummy`, then `find("Dummy")` / `find_all("Dummy")` from a script.
- What happened / what is missing: the instance root and its spawned child are both named `Dummy`; `find()` returns the lowest id, which may be the empty instance root instead of the scripted object.
- Workaround: rename instance roots (`Hero`, not `Player`).
- Suggestion: name instances e.g. `Dummy (instance)` or make `find` prefer the prefab's own root.

### Game view "Playing" label overlaps top-left HUD text
- Severity: polish
- Area: UI
- What I tried: HudText anchored TopLeft (HP bar) in the Game view.
- What happened / what is missing: the editor's "Playing" badge draws over the first HUD line (see `_shots/play1.png`).
- Suggestion: draw the badge outside the game image or fade it after a second.

### `editor.script_api` does not list Rhai's built-ins
- Severity: polish
- Area: docs
- What I tried: checking whether `sin`, `cos`, `abs`, `floor`, `sub_string`, `starts_with`, `contains` exist before using them.
- What happened / what is missing: script_api lists only the editor's functions (76 entries); SCRIPTING.md mentions `sin, cos, abs, sqrt...` but script_api has none of them.
- Suggestion: add Rhai's standard package functions (or a note + link) to script_api.

## Polish

### ParticleEmitter `shape` error does not show the variant's fields
- Severity: polish
- Area: API
- What I tried: `"shape": {"Disc": 3.4}` (COMPONENTS.md writes `Disc(radius)`, which reads like a tuple variant).
- What happened / what is missing: `invalid type: floating point 3.4, expected struct variant. Expected format (the default value): {... "shape":"Point" ...}`. The default is the unit variant, so the expected format does not show that `Disc` wants `{"radius": r}`.
- Workaround: guessed `{"Disc": {"radius": 3.4}}`.
- Suggestion: for enum errors list each variant's shape (`Point | Sphere{radius} | Box{size} | Disc{radius}`); write `Disc { radius }` in COMPONENTS.md.

### Prefab child order is scrambled after create_prefab
- Severity: polish
- Area: scene/prefabs
- What I tried: built `Arena` with children in a logical order (Environment, Sun, Camera, floor, walls...), then `create_prefab`.
- What happened / what is missing: in the instance (scene_tree) the children come back in a shuffled order (e.g. Props children: Brazier 2, Ring Stone 4, Ring Stone 3, ..., Column 0, Column 5 ...).
- Workaround: none needed for the game; the Hierarchy is just harder to read.
- Suggestion: keep sibling order when writing / spawning prefab files.

## Worked well

- `editor.batch` is fast: the whole arena (330 commands: walls, gates, columns, braziers, lights, crates, HUD) builds in ~0.15 s, and entity paths (`Arena/Walls/Wall Na`) make batches easy to write without ids.
- Error messages for wrong component values give the expected format right away.
- `rune_floor.wgsl` (procedural flagstones + animated summoning circle) compiled first time; the prelude helpers (`world_position`, `fbm`, `hash_2d`, `shade_with_emission`) cover what I needed.
- Shared `.material.ron` assignment through `set_material {asset}` just works, and logs nicely.
- Synthetic `ui_key` reaches `key_just_pressed` in game scripts while the editor window is in the background.
- First Play of the arena with ~1000 lines of new Rhai: zero script errors. Script-driven Spawners spawned the first wave from the gates, enemy prefabs (Dynamic RigidBody3d + enemy.wgsl ShaderMaterial + Script) chased and hurt the hero through messages, `set_text` HUD, game-over flow all worked (see `_shots/play1.png`).
- Nested prefabs: the whole arena is one prefab (`prefabs/Arena.scn.ron`) placed in three scenes next to a hero prefab instance; scripts inside the nested instance (Director) run normally.
- Blender headless GLBs (column, brazier, obelisk) load as `kind=model` with box / cylinder colliders without any fuss.

## Not reached before the pause

Not tested yet: abilities / projectiles / loot pickup in play (needs held keys or the planned autopilot), the menu scene, `reload_scene` / `load_scene` between menu and arenas, `editor.build` + the packaged player, hot reload while playing.
