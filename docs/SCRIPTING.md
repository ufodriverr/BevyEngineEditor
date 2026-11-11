# Scripting (Rhai)

**Game code is Rust now:** scripts are Rust files with Bevy's API, compiled
and reloaded by the editor when you save ([RUST_SCRIPTING.md](RUST_SCRIPTING.md)).
This page is the optional Rhai layer. It still works and needs no compiler,
but new game code should be Rust.

Give an entity behaviour without recompiling: add a **Script** component
(Inspector ▸ Add Component ▸ Scripting ▸ Script) and set its `path` to a `.rhai`
file in the project's `assets/` folder, e.g. `scripts/spinner.rhai`.

While the game is playing (▶ Play in the editor, or in a built game):

* `fn start()` runs once,
* `fn update(dt)` runs every frame (`dt` = seconds since the last frame),
* `fn on_message(name, data, sender)`, `fn on_collision(other)` /
  `on_trigger` and their `_exit` versions run when those happen,
* on a UI object (GameObject ▸ UI): `fn on_click()` when its button is
  clicked, `fn on_value_changed(value)` when its toggle (true / false),
  slider or scrollbar (a number), input field (the text) or dropdown (the
  option's index) changes, `fn on_end_edit(text)`
  when its input field loses the focus (an On Click / On Value Changed list in the
  Inspector can also call any function of a script by name),
* `fn on_joint_break(force)` when the object's `Joint3d` breaks, and
  functions named in `after(..)` / `every(..)` when they are due,
* on a `CharacterController3d`: `fn on_landed(fall_speed)`,
  `fn on_left_ground(jumped)` and `fn on_controller_hit(hit)` after the
  controller's move that saw it happen (see [Physics](#physics)),
* on a `NavMeshAgent`: `fn on_nav_link_start(link)` and
  `fn on_nav_link_end(link)` when it starts and finishes crossing an
  off-mesh link (see [Navigation](#navigation-navmesh)),
* `this` is the entity the script is attached to.

Scripts reload automatically when you save the file. Errors appear in the
Console (once per error).

## Creating and attaching scripts

* **New script:** Assets ▸ ➕ ▸ Rhai Script (in the current folder), or Inspector ▸
  Add Component ▸ 📜 New Rhai script (type a name in the search box first; the file
  goes to `assets/scripts/` and is attached to the selected objects; the entry
  above it, 📜 New Rust script, makes a Rust script instead, see
  [RUST_SCRIPTING.md](RUST_SCRIPTING.md)). Both
  write a commented template with `start`, `update`, `on_message` and the
  physics callbacks, and open it in the Code tab.
* **Attach:** drag a `.rhai` file from the Assets panel onto an object in the
  Hierarchy or in the Scene view, or right-click the file ▸ Attach to selection.
  An object has one Script component; attaching another file replaces its path.
* **Errors** show where you work: the Code tab puts a banner over the script
  (`⛔ Script error, line 12: update(): Variable not found: spead`, *Go to
  line*) and marks the line red, and the Inspector shows it on the object and
  on the script file. Saving the script or the next Play clears it (the run
  reports it again if it is still wrong); `editor.code_errors` lists them.
  A component change that fails after the scripts ran (a bad `set(..)` value)
  is a Console warning with the script line, object and component:
  `scripts/world.rhai:46: set("DirectionalLight") on 'Sun' (667v0) failed: ...`.
* **Two Rhai surprises:** code outside `fn`s never runs (the editor calls your
  functions, it does not run the file top to bottom), so a top-level
  `const SPEED = 5.0;` is not seen inside `fn update`; use `param(..)`,
  `this.speed` set in `start()`, or a small `fn speed() { 5.0 }`. Backtick
  strings are raw: `` `HP ${hp}\nSTA ${sta}` `` shows a literal `\n`; write
  `` `HP ${hp}${"\n"}STA ${sta}` ``, a real line break inside the backticks, or
  `"HP " + hp + "\nSTA " + sta`. The editor warns about both: the Code tab
  marks the line as you type, the Console shows `scripts/x.rhai:12:5: ...`
  when the script compiles, and `editor.code_errors` lists them as
  `warnings` (`editor_runtime::script_lint`).
* **Edit:** double-click a script (or a shader) to open it in the Code tab;
  right-click ▸ Open in external editor uses the program your OS associates.
* **Completion:** the Code tab completes what scripts can call (`this.` methods
  and properties, functions such as `vec3`, `find`, `send`), component names in
  `get("…")`, a component's fields after `this.get("PointLight").` (also on a
  variable assigned one, and on nested structs, with each field's type and doc
  line), keywords and words already in the file; Enter or Tab inserts. The
  selected entry's doc shows under the list, and **Ctrl+hover** on a built-in
  (`play_sound`, `this.look_at`…) shows its signatures and what it does. Inside a
  call's parentheses a hint shows its signatures with the current argument
  underlined. `editor.script_api` lists the same API (with signatures) for an
  LLM.

The editor attaches scripts through reflection (it looks up the registered
`Script` component), so it has no compile-time dependency on the scripting crate.

## Watching a script run

While playing, select the object: the Inspector shows a **ScriptState** card
under the Script, refreshed 4 times a second:

* `variables`: every `this.name = value` the script set (vectors as
  `vec3(..)`, entities by name),
* `last_error`: the latest error with line and column (cleared once the
  script runs a frame without errors),
* `cpu_ms`: how long the script takes per frame (smoothed).

It is not saved and disappears on Stop. The same data is readable through the
API: `editor.entity` lists `ScriptState` among the components.

## Breakpoints and stepping

* **Set one:** open the script in the Code tab and click a line number (a red
  dot appears), or put the cursor on the line and press **F9**. Breakpoints
  only act while playing. They are kept with the editor session (reopening
  the project restores them) and move with their lines when you add or
  remove lines above them.
* **Conditions and logpoints:** right-click a line number. *Stop only when*
  takes a Rhai expression that sees the line's local variables and `this`
  (`this.speed > 2.0 && dt > 0.01`); the breakpoint stops only when it is
  true (a dot with `=`). *Log instead of stopping* turns it into a logpoint
  (a diamond): every time the line runs, the message goes to the Console with
  each `{expr}` filled in (`bob at {this.position.y}`), and the game keeps
  playing. A condition that fails to evaluate is reported in the Console and
  doesn't stop. Hover a marker to see its condition / message.
* **When one is hit**, the script runs to the end of that call (`update`,
  `start`, `on_message` …) while the editor records every statement it runs:
  the line, the local variables, the object's `this.` variables and the call
  stack. Then the game pauses, the Code tab shows the script with a ▶ on the
  line, and the object is selected.
* **Step through the recording:** ➡ Over (F10) goes to the next statement in
  the same function, ⬇ Into (F11) also goes into the functions it calls,
  ⬆ Out (Shift+F11) jumps to after the function returns, ⬅ Back goes one step
  back. Return steps show the value the function returned.
* **▶ Continue (F5)** plays on until a breakpoint is hit again (a breakpoint in
  `update` stops on the next frame). Remove it (click the dot) to play freely;
  Stop ends the session.

Why recorded? A script reads the game world while it runs, so it can't be
frozen mid-frame while the editor keeps drawing. Recording one call (up to
2000 statements) gives real stepping with the editor live, and Back for free.
For the LLM: `editor.script_breakpoints` sets them (with `condition` / `log`)
and `editor.script_debug` reads and steps the recording.

## Parameters (Inspector fields)

Like Unity's serialized fields: call `param("name", default)` and the value
shows up in the Inspector under the Script component, can differ per object,
and is saved with the scene.

```rhai
fn update(dt) {
    this.rotate_y(param("degrees_per_second", 90.0) * dt);
    if param("bob", true) { /* ... */ }
}
```

* The default must be a literal: a number, `true`/`false`, `"text"` or
  `vec3(x, y, z)`. Its kind decides the widget (number field, checkbox, text,
  three numbers). An integer default (`param("lives", 3)`) gives the script an integer.
* The list follows the script: add a `param(...)` and it appears (with the
  default) as soon as you save; remove it and it disappears. Values you set are
  kept as long as the name and kind stay the same.
* Changes made in Play mode are undone by Stop, like everything else.
* From the API: `editor.set_component` on `Script` with
  `"params": [{"name": "degrees_per_second", "value": {"Number": 360.0}}]`.

```rhai
fn start() {
    this.speed = 90.0;              // your own variables, kept between frames
}

fn update(dt) {
    this.rotate_y(this.speed * dt); // degrees
    if key_pressed("Space") {
        this.position += vec3(0.0, 2.0 * dt, 0.0);
    }
}
```

## Entity (`this`, `find(..)`, `instantiate(..)`)

| Member | |
|--------|--|
| `position`, `scale` (Vec3, get/set) | Local transform |
| `rotation` (Vec3, get/set) | Local rotation, Euler degrees: x = pitch, y = yaw, z = roll |
| `world_position`, `world_rotation` (Vec3, get/set) | World space (the parent as of the last frame, this frame's own changes included). Setting them moves the local values to match, so they work for children of moved / turned objects (prefab instances) |
| `forward`, `right`, `up` (Vec3) | World-space direction vectors |
| `color` (Vec3 rgb 0..1, get/set) | Material base color (needs a MaterialSpec) |
| `visible` (bool, get/set) | |
| `name`, `id`, `exists` | |
| `translate(v)`, `translate_local(v)` | Move (world / local axes) |
| `rotate_x(deg)`, `rotate_y(deg)`, `rotate_z(deg)` | Rotate |
| `look_at(point)` | Face a world-space point |
| `distance_to(other)` | World distance |
| `parent`, `children` | The parent entity (or `()`), the direct children (an array). Set `e.parent = other` to move an object under another (it keeps its local position, Unity's `SetParent(p, false)`), `e.parent = ()` for the top; putting it under itself or a child is an error. A UI prefab goes under a canvas: `let m = instantiate("prefabs/Menu.scn.ron"); m.parent = find("Canvas");` |
| `child("Eye")`, `child("Arm/Hand")` | The nearest entity below with that name, or that path of child names (Unity's `transform.Find`); `()` when missing. Every enemy can have its own "Eye" |
| `destroy()` | Despawn at the end of the frame |
| `this.anything = value` | Custom per-entity variables (`has("anything")` checks) |
| `get("Component")` | Any reflected component as a map (or `()` if missing), e.g. `this.get("PointLight").intensity` |
| `set("Component", #{ field: value })` | Merge fields into the component (inserted from its default if missing) |
| `add("Component")`, `remove("Component")`, `has_component("Component")` | Add with default values / remove / check |

Component names can be short (`MaterialSpec`, `PointLight`, `HudText`) or full
type paths. Reads see the world as it was when the frame's scripts started
(plus this frame's own `set` calls); writes are applied after all scripts ran.
`set` follows the component's type: fields merge one by one, and an enum value
in another variant replaces the old one (a `LinearRgba` color set on a light
whose color is `Srgba`). Colors take Bevy's reflected form, e.g.
`#{ Srgba: #{ red: 1.0, green: 0.2, blue: 0.2, alpha: 1.0 } }`, or a shorthand:
`"#ff3333"`, a CSS name (`"red"`) or `[r, g, b]` / `[r, g, b, a]` (the same rules
as `editor.set_component`; both use `editor_runtime::reflect_json`).
An entity (`this`, `find(..)`, a value from `find_all`) fills an `Entity`
field with its id and a text field with the id as text, so a HUD plate can
follow one object of many with the same name:
`find("TargetPlate").set("HudText", #{ follow: creature })`. An object
spawned this frame gets its real id there too.
`this.color = vec3(..)` is the shortcut for a MaterialSpec base color. See
`material_pulse.rhai` in `crates/scripting/tests/sample_scripts/` (the Rhai scripts the sample
project used before its scenes moved to Rust).

## Globals

| Function | |
|----------|--|
| `vec3(x, y, z)`, `vec3(s)` | Vectors: `+ - * /`, `.x .y .z`, `length()`, `normalized()`, `dot`, `cross`, `lerp`, `distance` |
| `time()`, `delta_time()` | Seconds since start / this frame |
| `play_time()` | Seconds since Play started |
| `after(2.0, "explode")`, `every(1.0, "tick")`, `cancel("tick")` | Call one of this script's functions (no arguments) once after a delay / repeatedly (Unity's `Invoke`, `InvokeRepeating`, `CancelInvoke`). Timers belong to the object: they go with it, with a scene switch and with Stop |
| `send(entity_or_name, "msg", data)`, `broadcast("msg", data)` | Message other scripts; they receive it next frame in `fn on_message(name, data, sender)` |
| `action_pressed("Jump")`, `action_just_pressed("Jump")`, `action_just_released("Jump")` | Input actions (Unity's Input System), defined in Edit ▸ Project Settings ▸ Input: Move, Look, Attack, Jump, Interact, Crouch, Sprint, Previous, Next by default, each bound to keys, mouse and gamepad. Prefer them to keys: rebinding and gamepads need no script change. A Button can also be one way of the mouse wheel (binding `MouseWheel(Down)`: pressed on the frame it turns), e.g. `action_just_pressed("NextWeapon")` for Q or the wheel. An unknown name is an error listing the project's actions |
| `action_vector("Move")`, `action_value("Attack")` | A Vector2 action's direction as `vec3(x, y, 0)` (x right, y up, -1..1; WASD, arrows or the left stick; `"Look"` gives the mouse movement in pixels, y up, or the right stick); a Button's (0..1, triggers are analog) or Axis's (-1..1) value |
| `action_performed("Sprint")`, `action_started("Charge")`, `action_canceled("Charge")`, `action_phase("Charge")`, `action_performed_by("Slash")` | Interactions (Unity's): an action's Press, Hold, Tap, Slow Tap or Multi Tap (Project Settings ▸ Input, on the action or one binding) decide when it is started / performed / canceled, true on that frame. Without interactions a button performs when pressed and cancels when let go. `action_phase` is `"Waiting"`, `"Started"` or `"Performed"`; `action_performed_by` names the interaction (`"Tap"`, `"Hold"`, `"MultiTap"`...; `""` when it didn't perform), so one action with Tap and Hold tells a click from a held press. See [INPUT_SYSTEM.md](INPUT_SYSTEM.md) |
| `action_direction_just_pressed("Move", "left")`, `action_direction_pressed("Move", "up")`, `action_direction_just_released("Move", "right")` | One direction of a Vector2 (or Axis) action: `"up"`, `"down"`, `"left"`, `"right"` (an Axis: `"negative"`, `"positive"`). A of WASD just pressed while W stays held, a stick pushed past half way that side, the wheel |
| `key_pressed("W")`, `key_just_pressed("Space")` | Keys: letters, digits, `Space`, `Enter`, `Escape`, `Up/Down/Left/Right`, `Shift`, `Ctrl`, `Alt`, or Bevy `KeyCode` names (`ArrowUp`, `F1`…) |
| `axis("A", "D")` | -1 / 0 / +1 from two keys |
| `mouse_pressed("Left")`, `mouse_just_pressed("Right")` | Mouse buttons |
| `mouse_position()`, `screen_size()` | The cursor in the game's window as `vec3(x, y, 0)`, pixels from the top left (Bevy's convention; Unity counts from the bottom), or `()` outside it; the window's size. In the editor that is the Game view in the game's own pixels: `screen_size()` has the project's window height, and with Free Aspect the width of the Game view's shape |
| `mouse_ray()`, `screen_ray(p)` | The ray from the game camera through the cursor / a screen point as `#{ origin, direction }` (Unity's `ScreenPointToRay`), or `()`. Click objects with `let r = mouse_ray(); let hit = raycast(r.origin, r.direction, 100.0);` |
| `world_to_screen(p)` | Where a world point is on the screen (`vec3(x, y, 0)` from the top left), or `()` behind the camera |
| `mouse_delta()`, `lock_cursor(true)` | Mouse-look: this frame's mouse movement in pixels as `vec3(x, y, 0)` (y down), and locking / hiding the cursor. In the editor the game gets the mouse only with the Game view focus: Escape frees the cursor and `mouse_delta()` is zero until you click the game again |
| `global_set("class", "warden")`, `global_get("class")`, `global_get("score", 0)`, `global_has("class")` | Data for every script that survives `load_scene` / `reload_scene` (a class picked in a menu, a score), like Unity's `DontDestroyOnLoad` state; cleared when Play stops |
| `prefs_set("volume", 0.5)`, `prefs_get("volume", 1.0)`, `prefs_has(k)`, `prefs_delete(k)`, `prefs_delete_all()`, `prefs_save()` | Player prefs (Unity's `PlayerPrefs`): numbers, text and true / false kept between runs, written by `prefs_save()` and when the game closes. The editor keeps its own in `<project>/.editor/player_prefs.ron` (Edit ▸ Clear All PlayerPrefs empties them), a built game in the user's data folder (`%APPDATA%\<project name>` on Windows) |
| `start_rebind("Jump", 0)`, `start_rebind("Move", 0, "up")`, `is_rebinding()`, `cancel_rebind()`, `binding_name("Jump", 0)`, `binding_count("Jump")`, `reset_binding("Jump", 0)`, `reset_bindings()` | Controls the player rebinds (Unity's interactive rebinding): the next key or mouse button (a gamepad binding: gamepad button) replaces the binding, Escape cancels, one key of WASD with a part. Kept in the player prefs and used whenever the game plays; the project's own bindings stay. See [INPUT_SYSTEM.md](INPUT_SYSTEM.md) |
| `find_with_tag("Enemy")`, `this.tag`, `other.tag == "Player"` | Tags (Unity's): the Inspector's Tag under an object's name, from the project's list (Edit ▸ Project Settings ▸ Tags). `find_with_tag` is an array (Unity's FindGameObjectsWithTag); `tag` reads `"Untagged"` without one and can be set |
| `find("Name")` | The entity with that name nearest the top of the hierarchy, or `()`. For a prefab instance it is the prefab's own root (where its scripts run), not the instance wrapper of the same name |
| `find_all("Prefix")` | Array of entities whose name starts with the prefix (each prefab instance once, as its prefab's root) |
| `instantiate("cube", pos)` | Create (Unity's Instantiate; `spawn` is a reserved word in Rhai) a primitive (`cube sphere plane cylinder capsule cone torus`), a model (`"models/tree.glb"`) or a prefab (`"prefabs/Lamp.scn.ron"`). A prefab is copied, as Unity's Instantiate does while playing: the result is the copy of the file's root object (its scripts start next frame), at `pos`, with its own rotation and scale. The same code as Rust games' `commands.instantiate` and the `Spawner` ([EFFECTS.md](EFFECTS.md#instantiate-from-rust-and-scripts)) |
| `load_scene(1)`, `scene_count()`, `scene_index()` | Scenes by their index in File ▸ Build Settings (Unity's build index): 0 is the startup scene, then the Scenes In Build list; `scene_index()` is -1 for a scene not listed. A wrong index is an error naming the list |
| `load_scene("scenes/level2.scn.ron")`, `reload_scene()`, `current_scene()` | Switch scenes like Unity's `SceneManager.LoadScene`: the new scene replaces the current one at the start of the next frame (once its file is loaded). `reload_scene()` starts the current scene over; in the editor that is the scene as it was when you pressed Play, unsaved edits included. Stop returns to the scene you were editing; `editor.info` shows `running_scene` while playing |
| `quit()` | Quit the game at the end of the frame (Unity's `Application.Quit`). In the editor it stops Play instead, as any game quitting does |
| `terrain_height(x, z)`, `terrain_height(pos)`, `terrain_normal(x, z)` | The ground under a point (Unity's `Terrain.SampleHeight`, but in world units): the world height of the terrain surface (the highest terrain where several overlap) and its normal, or `()` where there is no terrain. Keep something on the ground: `let p = this.position; this.position = vec3(p.x, terrain_height(p.x, p.z), p.z);`. See [TERRAIN.md](TERRAIN.md) |
| `destroy(entity)` | |
| `random()`, `random_range(a, b)` | |
| `lerp(a, b, t)`, `clamp(v, lo, hi)`, `min`, `max`, `deg(rad)`, `rad(deg)`, `sin`, `cos`, `abs`, `sqrt`… | Math (Rhai's own functions, including string / array / map methods, are in `editor.script_api` and the Code tab's completion with a "Rhai:" doc) |
| `print(x)` | Write to the Console |

## Animator

Scripts drive an `Animator` (Unity's `Animator.SetFloat` / `SetBool` /
`SetTrigger` / `Play`) by its controller's parameter names. Each call works on
the script's own object, or as a method on another one:
`find("Door").anim_trigger("Open")`, `this.child("Model").anim_set_float(..)`.

| Function | |
|----------|--|
| `anim_set_float("Speed", 3.0)`, `anim_set_int("Combo", 2)`, `anim_set_bool("Grounded", true)` | Set a parameter. A name the controller doesn't have, or a value of another type, is an error naming its parameters |
| `anim_trigger("Jump")`, `anim_reset_trigger("Jump")` | Set / clear a Trigger: it stays set until a transition that tests it is taken |
| `anim_get("Speed")` | A parameter's value (a Trigger: whether it is set) |
| `anim_state()`, `anim_state_time()` | The current state's name (while crossfading, the one it blends into) and how far its clip has played (0 start, 1 end, 2.5 halfway through the third loop) |
| `anim_play("Hit")`, `anim_play("Hit", 0.1)` | Go to a state of the Base Layer now, skipping the transitions, or crossfade into it over 0.1 s (a number of seconds) |
| `anim_play("Wave", "Upper Body")`, `anim_play("Wave", 1)` | The same on another layer, by name or index (a whole number is a layer, a number with a point is seconds) |
| `anim_crossfade("Run", 0.25)`, `anim_crossfade("Wave", 0.2, "Upper Body")` | Crossfade into a state over some seconds (Unity's `CrossFadeInFixedTime`), on the Base Layer or a layer by name or index |
| `anim_set_layer_weight("Upper Body", 1.0)`, `anim_set_layer_weight(1, 0.5)` (also `set_anim_layer_weight`) | Set a layer's weight, 0..1 (Unity's `SetLayerWeight`), by name or index (0 = the Base Layer, whose weight is always 1). Until the controller is set up again (an edit of its file) it keeps this weight |
| `anim_layer_weight("Upper Body")`, `anim_state(1)` / `anim_layer_state(1)`, `anim_layer_time(1)` | A layer's weight now, the name of the state it plays and how far it has played (`anim_state(0)` is `anim_state()`); `()` until the Animator has loaded |

Blend tree parameters are ordinary Float parameters: `anim_set_float("Speed", 2.0)`.

From Rust: the `Animators` system parameter does the same with the same
checks ([COMPONENTS.md](COMPONENTS.md#animator--editor_gameplayanimatoranimator)).

**Animation events**: when the Animator passes an event of the state it
plays (set in the state's Inspector: a time, a function name, an optional
argument), the object's script gets it next frame:

```rhai
fn on_anim_event(name, arg) {
    if name == "Footstep" { print(`step: ${arg}`); }   // arg: the event's number or text, () without one
}
```

Only the script on the object with the Animator gets it (Unity sends it to
the Animator's GameObject); one on a parent can listen with `send` from there.

**Root motion by script** (Unity's OnAnimatorMove): with the Animator's Root
Motion set to *Handled by Script*, nothing moves the object by itself; its
script gets each frame's root motion (the move in world space, the turn as
Euler degrees, `y` = yaw) and applies it as it likes:

```rhai
fn on_animator_move(delta_pos, delta_rot) {
    this.position += delta_pos * 1.5;   // e.g. a faster walk
    this.rotate_y(delta_rot.y);
}
```

Sets take effect the same frame (the Animator checks its transitions after the
scripts ran); `anim_state()` is the state as of the start of the frame. Until
the model and its controller have loaded, `anim_state()` is `""` and
parameters set are kept for its start.

```rhai
fn update(dt) {
    let v = this.velocity;                 // CharacterController3d (physics)
    anim_set_float("Speed", vec3(v.x, 0.0, v.z).length());
    anim_set_bool("Grounded", this.grounded);
    if this.grounded && action_just_pressed("Jump") { anim_trigger("Jump"); }
}
```

That is `character_animator.rhai` in `crates/scripting/tests/sample_scripts/`; the
controller is [COMPONENTS.md](COMPONENTS.md#animator--editor_gameplayanimatoranimator).

**The Animation component** (property clips made in the Animation window,
`*.anim.ron`; Unity's legacy `Animation`), on the script's own object or as
a method on another one:

| Function | |
|----------|--|
| `anim_clip_play("door_open")`, `anim_clip_play()` | Play a clip of the object's Animation from its start (its name, file name or path; no name: the default clip) |
| `anim_clip_stop()` | Stop it; the animated values stay where they are |
| `anim_clip_sample(0.5)` | Jump the playing clip to 0.5 s; a stopped Animation shows its default clip at that time once |
| `anim_clip_is_playing()` | Whether it plays a clip now |

A clip's events reach the object's `fn on_anim_event(name, arg)` like the
Animator's. See [ANIMATION_RIGGING.md](ANIMATION_RIGGING.md#property-clips-and-the-animation-window);
`door_demo.rhai` in `crates/scripting/tests/sample_scripts/`.

## Splines

Scripts read any object's `Spline` and drive its `SplineAnimate` (Unity's
`SplineContainer.EvaluatePosition` / `EvaluateTangent` / `CalculateLength`,
`SplineUtility.GetNearestPoint`, `SplineAnimate.Play` / `Pause` /
`NormalizedTime`). Each call works on the script's own object, as a method on
another one (`find("Road").spline_point(0.5)`) or as a function taking it
(`spline_point(road, 0.5)`). `t` is the fraction of the length: 0 = the start,
1 = the end. Results are in world space. See [SPLINES.md](SPLINES.md).

| Function | |
|----------|--|
| `spline_point(t)` | The point at `t` |
| `spline_tangent(t)` | The unit direction of travel at `t` |
| `spline_length()` | The length in world units |
| `spline_nearest(p)` | The nearest point to `p`: a map `#{ point, t, distance }` |
| `spline_play()`, `spline_pause()`, `spline_restart()` | The object's SplineAnimate: resume, stop where it is, back to its start offset and play |
| `spline_seek(t)` | Put the SplineAnimate at `t` along its path (it keeps playing or stays paused) |
| `spline_progress()`, `spline_playing()` | Where the SplineAnimate is (0..1) and whether it moves |

Play / pause / seek take effect the same frame (after the scripts ran).

```rhai
fn update(dt) {
    let road = find("Road");
    let near = road.spline_nearest(this.position);
    if near.distance > 4.0 { print("off the road"); }
    // A train stops at the halfway station.
    let train = find("Train");
    if train.spline_progress() > 0.5 && train.spline_playing() { train.spline_pause(); }
## Navigation (NavMesh)

An object with a `NavMeshAgent` walks along the baked NavMesh (see
[NAVIGATION.md](NAVIGATION.md)); scripts tell it where to go and read how far
it has left. The queries work from any script once a NavMesh is baked.

| Function | |
|----------|--|
| `this.set_destination(v)` | Walk to `v` along the shortest path (Unity's `SetDestination`); also on another agent: `find("Guard").set_destination(p)`. An object without a `NavMeshAgent` is an error |
| `this.nav_stop()`, `this.nav_resume()` | Brake and wait / walk on (Unity's `isStopped`) |
| `this.remaining_distance` | Distance left along the path (0 without one) |
| `this.has_path` | True while it has a path (walking it, crossing a link of it, or arrived at its end) |
| `this.is_on_link()` | True while it crosses an off-mesh link: a drop or jump the bake generated, or a `NavMeshLink` (Unity's `isOnOffMeshLink`) |
| `fn on_nav_link_start(link)`, `fn on_nav_link_end(link)` | Called on the agent's own script when it starts / finishes a link: `link.start`, `link.end` (points), `link.jump` (true for an arc, false for a straight link such as a ladder), `link.object` (the `NavMeshLink` object, or `()` for a generated link). Play the jump or climb animation here |
| `nav_path(from, to)` | The path's corners as an array of points from `from` to `to`, or `()` when `to` can't be reached |
| `nav_nearest(p)`, `nav_nearest(p, max_distance)` | The nearest point on the NavMesh within 5 (or `max_distance`) units (Unity's `NavMesh.SamplePosition`), or `()` |

`set_destination` takes effect the same frame (the agents move after the
scripts ran); `has_path`, `remaining_distance` and `is_on_link()` are as of
the start of the frame. `nav_path` goes over the off-mesh links too (their
ends are corners of the path).

```rhai
// A guard that walks between two waypoints.
fn start() {
    this.set_destination(find("PointA").position);
}

fn update(dt) {
    if this.has_path && this.remaining_distance < 0.2 {
        let a = find("PointA").position;
        let next = if (this.position - a).length() < 1.0 { find("PointB").position } else { a };
        this.set_destination(next);
    }
}

// Jumping down a ledge on the way (the surface's Generate Links, or a NavMeshLink).
fn on_nav_link_start(link) {
    if link.jump { print("jumping down"); }
}
```

## Lines, trails, pools and sounds at a point

`LineRenderer`, `TrailRenderer` and `ObjectPool` objects, and one-shot
sounds (see [EFFECTS.md](EFFECTS.md)). An object without the component is an
error naming it.

| Function | |
|----------|--|
| `e.set_line_points([a, b, c])` | Replace a LineRenderer's points (world or local positions, as its `use_world_space` says) |
| `e.set_line_point(i, p)` | Move one point (Unity's `SetPosition`); an index past the end is an error |
| `e.trail_clear()` | Forget a TrailRenderer's trail (Unity's `Clear`), e.g. after a teleport |
| `e.set_trail_emitting(on)` | Add to the trail while moving (`true`), or stop and let it fade (`false`) |
| `pool.pool_get(pos)` | An object from an ObjectPool at `pos`: the last released one, or a new one (Unity's `ObjectPool.Get`). Its rotation is reset |
| `e.pool_release()` | Give it back: hidden and kept for reuse (Unity's `ObjectPool.Release`); twice is an error. A `Lifetime` on the pool's objects releases them by itself |
| `play_clip_at_point(path, pos)`, `play_clip_at_point(path, pos, volume)` | Play a sound file once at a point in the world (Unity's `AudioSource.PlayClipAtPoint`) |
| `mixer_set(name, db)`, `mixer_get(name)`, `mixer_clear(name)` | An Audio Mixer's exposed parameter (a group's volume) in dB, -80 (silent) to 20: set it, read it, let the snapshots drive it again (Unity's `SetFloat` / `GetFloat` / `ClearFloat`; see [AUDIO.md](AUDIO.md)) |
| `mixer_transition(snapshot, seconds)` | Blend the Audio Mixer to a snapshot (Unity's `TransitionTo`) |

The requests take effect at the end of the frame, after the scripts ran; an
object made this frame (`instantiate`, `pool_get`) is known to these
functions from the next frame, except that `pool_release()` works on a
`pool_get` result at once.

```rhai
// A laser from this object to whatever is in front of it, and a shot from a pool.
fn update(dt) {
    let ahead = this.position + this.forward * 20.0;
    find("Laser").set_line_points([this.position, ahead]);
    if action_just_pressed("Attack") {
        let b = find("Bullet Pool").pool_get(this.position + this.forward);
        b.rotation = this.rotation;
        play_clip_at_point("audio/shot.ogg", this.position, 0.7);
    }
}
```

## Particle systems

Objects with a `ParticleSystem` (Unity's Particle System, see
[EFFECTS.md](EFFECTS.md#particle-system)). An object without one is an error
naming it.

| Function | |
|----------|--|
| `e.particles_play()` | Start from the beginning, or resume a paused system (Unity's `Play`) |
| `e.particles_pause()` | Freeze its particles (Unity's `Pause`) |
| `e.particles_stop()`, `e.particles_stop(true)` | Stop emitting; the live particles finish, or with `true` vanish at once (Unity's `Stop`) |
| `e.particles_emit(n)` | Emit `n` particles now, playing or not (Unity's `Emit`) |
| `e.particles_clear()` | Remove its live particles (Unity's `Clear`) |
| `e.particle_count()` | Live particles, as of the start of this frame |
| `e.particles_is_playing()` | Emitting, or its last particles still live (Unity's `isPlaying`) |

| Callback | When |
|----------|------|
| `fn on_particle_collision(other, point)` | One of its particles hit `other` at `point` (Collision ▸ Send Collision Messages). The object hit gets it too, with the particle system as `other`. At most 64 a frame per system |
| `fn on_particle_system_stopped()` | It stopped (a non-looping system finished, or a stop and the last particle died), with Main ▸ Stop Action ▸ Callback |

The requests take effect at the end of the frame, after the scripts ran.
The older `emit("burst", #{ target: "Name", count: 40 })` and
`emit("set_emitting", ..)` events still work.

```rhai
// A muzzle flash on each shot (its Play On Awake is off), sparks where they land.
fn update(dt) {
    if action_just_pressed("Attack") { find("Muzzle Flash").particles_play(); }
}
fn on_particle_collision(other, point) {
    log(`hit ${other.name} at ${point}`);
}
```

## ProBuilder meshes

Scripts can make and edit ProBuilder meshes (see [MODELING.md](MODELING.md)),
e.g. to build a level piece. Faces are given as an array of indices, one
index, or a direction in the object's own space: `"top"`, `"bottom"`,
`"left"`, `"right"`, `"forward"` (-Z), `"back"` (+Z) or a `vec3` (faces
within about 25 degrees of it).

| Function | |
|----------|--|
| `promesh_create(shape, pos)`, `promesh_create(shape, params, pos)` | A new shape object (cube, plane, cylinder, cone, sphere, torus, stairs, curved_stairs, arch, pipe, prism, door), parameters by name as in the editor (`#{ size: vec3(4.0, 1.0, 4.0) }`, `#{ steps: 8 }`) |
| `e.promesh_face_count()`, `e.promesh_vertex_count()` | Its counts |
| `e.promesh_faces(direction)` | The indices of the faces pointing that way |
| `e.promesh_face_center(i)` | A face's center (object space) |
| `e.promesh_op(op, faces)`, `e.promesh_op(op, faces, amount)` | `extrude` (0.5), `extrude_individual`, `inset` (0.1), `bevel` (0.1, the faces' outline), `subdivide`, `triangulate`, `merge_faces`, `flip`, `delete`; returns the faces selected afterwards (the extruded faces, the bevel's strips...) |
| `e.promesh_set_material(faces, slot)`, `e.promesh_set_material(faces, slot, file)` | Give the faces a material slot (and name the slot's material file) |

A script's edits are kept for the frame, so counts and faces read back at
once (also on a shape made this frame), and are written to the objects after
the scripts ran: one mesh rebuild per frame. An edited mesh loses its shape
(baked), as in the editor. A mesh changed every frame rebuilds every frame,
so build pieces in `start()`.

```rhai
// A basin: a block, its top inset and pushed down, grass on what faces up (the rim and the floor).
fn start() {
    let block = promesh_create("cube", #{ size: vec3(4.0, 1.0, 4.0) }, this.position);
    let inner = block.promesh_op("inset", "top", 0.4);
    block.promesh_op("extrude", inner, -0.8);
    block.promesh_set_material("top", 1, "materials/grass.material.ron");
}
```

## IK (Animation Rigging)

Scripts set an IK constraint's weight and target (Unity's
`constraint.weight` and its source object). A constraint is named by the
name of the object it is on ("LeftHand", when it sits on its own object under
the model) or by its kind: `TwoBoneIK`, `ChainIK`, `LookAt`, `FootPlacement`.
The constraints on the script's object and on every object below it are
searched, so a script on the character's root reaches its model's rig. As a
method it works on another object: `find("Robot").ik_weight("ChainIK", 1.0)`.

| Function | |
|----------|--|
| `ik_weight("LookAt", 0.5)` | Blend a constraint: 0 = off (the animation untouched), 1 = full |
| `ik_target("LeftHand", find("Cup"))` | Point a constraint at another object (its name is written into the component) |

Calls take effect the same frame (the IK runs after the animation, in
`PostUpdate`). A name no constraint has is a warning in the Console.

```rhai
fn update(dt) {
    // Feet planted only while standing on something.
    ik_weight("FootPlacement", if this.grounded { 1.0 } else { 0.0 });
    // Look at the player when near.
    let near = (find("Player").position - this.position).length() < 6.0;
    ik_weight("LookAt", if near { 1.0 } else { 0.0 });
}
```

The constraints themselves: [ANIMATION_RIGGING.md](ANIMATION_RIGGING.md).

## Camera

The `ThirdPersonCamera` (aim mode, turning it) and camera shake (Cinemachine
Impulse). The camera calls steer every `ThirdPersonCamera` in the scene; they
take effect when the camera next updates (this frame or the next).

| Function | |
|----------|--|
| `camera_aim(true)`, `camera_aim(false)` | Aim mode on / off: the camera blends to its `aim_fov_degrees`, `aim_distance`, `aim_shoulder_offset` and `aim_mouse_sensitivity` over `aim_blend_seconds` |
| `camera_look(dir)` | Look along a world direction (yaw and pitch, within the pitch limits), e.g. `camera_look(this.forward)` |
| `camera_face(dir)` | Face a world direction on the ground (yaw only; the pitch stays): after a respawn, `camera_face(find("Spawn").forward)` |
| `camera_reset()` | Back to how Play started it: behind its target, start pitch and distance, no aim, no glide |
| `camera_impulse(strength, seconds)` | Shake the game camera: 1.0 is a firm hit. The camera needs `CameraEffects` (its `impulse_gain` scales the shake) |
| `camera_impulse(strength, seconds, position)` | A shake from a point: full within 4 units, fading to nothing 20 units further |
| `generate_impulse(this)`, `generate_impulse("Name")` | Fire the `CameraImpulseSource` on that object (its strength, duration and radii) at its position |
| `probe_render("Name")`, `probe_render(entity)` | Render a Realtime `ReflectionProbe` now (Refresh Mode Via Scripting; [LIGHTING.md](LIGHTING.md)) |

A time of day needs no function: turn the sun (`find("Sun").rotate_x(..)`)
and the procedural sky and its light follow (they are made again when the sun
moves, on a worker thread).

The HUD's hit feedback:

| Function | |
|----------|--|
| `floating_text(position, text)` | A damage number: text at a world point that rises and fades (0.8 s), e.g. `floating_text(other.position + vec3(0.0, 2.0, 0.0), 25)` |
| `floating_text(position, text, #{ color: vec3(1.0, 0.4, 0.1), size: 32.0, duration: 0.8, rise: 50.0 })` | The same with options (any of them; `rise` is in pixels) |
| `hit_marker()`, `hit_marker("Name")`, `hit_marker(entity)` | Flash the `HudHitMarker`s (every one, or the one on that object) |

```rhai
fn on_message(name, data, sender) {
    if name == "hit" {
        floating_text(this.position + vec3(0.0, 2.2, 0.0), data.damage);
        hit_marker();
        if data.crit { camera_impulse(0.6, 0.2); }
    }
}
```

Game code (Rust) has the same as messages: `CameraRigRequest`
([PHYSICS.md](PHYSICS.md)), `CameraImpulse`, `FloatingText` and
`ShowHitMarker` ([COMPONENTS.md](COMPONENTS.md#hud)).

## Physics

With physics enabled (the default in this editor), scripts on entities with a
`RigidBody3d` / `Collider3d` can use `this.velocity`, `this.angular_velocity`,
`this.apply_impulse(v)`, `this.apply_force(v)`, `raycast(origin, dir, max)` and
the callbacks `fn on_collision(other)` / `fn on_trigger(other)`. The queries are
Unity's: `raycast` / `raycast_all`, `sphere_cast(origin, radius, dir, max)`,
`capsule_cast(p1, p2, radius, dir, max)`, `box_cast(center, half_extents, dir, max)`
(each with an optional last argument: an object to ignore, e.g. `this`),
`overlap_sphere` / `overlap_box` / `overlap_capsule`, `check_sphere` /
`check_box` / `check_capsule`, and `_layers` forms that take layer names. They
skip the Ignore Raycast layer and hit triggers, as Unity's do; the same rules
as Rust games' `PhysicsQueries` ([PHYSICS.md](PHYSICS.md#queries-unitys-physicsraycast-spherecast-overlapsphere)). See
[PHYSICS.md](PHYSICS.md#scripting), `launcher.rhai` and
`click_push.rhai` in `crates/scripting/tests/sample_scripts/` (click objects to push them: `mouse_ray()` + `raycast`).

More of Unity's `Physics` and `Rigidbody`:

| | |
|--|--|
| `sphere_cast_all(o, r, dir, max)`, `capsule_cast_all(p1, p2, r, dir, max)`, `box_cast_all(center, half, rotation, dir, max)`, `raycast_all(o, dir, max, layers)` | Every hit, nearest first (`SphereCastAll`...); optional `layers` then a trigger rule |
| `sphere_cast(o, r, dir, max, layers, triggers)`, `box_cast(center, half, rotation, dir, max, layers_or_ignore)` | A layer list in place of the object to ignore (`[]` = all but Ignore Raycast), a turned box (Euler degrees, as `this.rotation`), and a trigger rule: `"use_global"` (Project Settings ▸ Physics ▸ Queries Hit Triggers), `"ignore"` or `"collide"` (Unity's `QueryTriggerInteraction`) |
| `overlap_box(center, half, rotation)`, `check_box(center, half, rotation)` | Turned boxes |
| `this.add_force(v, mode)`, `this.add_relative_force(v, mode)`, `this.add_torque(v, mode)`, `this.add_relative_torque(v, mode)` | Unity's `ForceMode`: `"force"` (default; this frame, mass counts), `"acceleration"` (this frame, mass ignored), `"impulse"` (at once, mass counts), `"velocity_change"` (at once, mass ignored) |
| `this.add_force_at_position(force, point, mode)` | A push at a world point (it also turns the body) |
| `this.add_explosion_force(force, center, radius, upwards_modifier, mode)` | Away from `center`, fading to nothing at `radius` (0 = everywhere); `upwards_modifier` lifts things |
| `this.sleep()`, `this.wake_up()`, `this.is_sleeping()` | Unity's `Sleep` / `WakeUp` / `IsSleeping` |
| `this.move_position(p)`, `this.move_rotation(degrees)` | Unity's `MovePosition` / `MoveRotation`: a kinematic body travels there in the next physics step (pushing what is in the way), a dynamic one is put there |
| `this.closest_point(p)` | The nearest point on this object's colliders (`p` when inside; `()` without a collider) |

While the Physics Debugger's **Show script queries** is on, every query a
script makes is drawn in the Scene view for a few frames
([PHYSICS.md](PHYSICS.md#physics-debugger-unitys-window--analysis--physics-debugger)).

A hit on a hitbox (a collider on a bone, [PHYSICS.md](PHYSICS.md#hitboxes-unitys-child-colliders-on-bones))
has `hit.hitbox`: `#{ name, multiplier, bone, character }` (else `()`), e.g.

```rhai
let hit = raycast_layers(eye, aim, 100.0, ["Default", "Hitbox"], this);
if hit.hit && hit.hitbox != () {
    send(hit.hitbox.character, "damage", 10.0 * hit.hitbox.multiplier);
}
```

`this.ragdoll(true)` turns the ragdoll of this character's model on (its
`Ragdoll`, made by Create Ragdoll), `this.ragdoll(true, impulse, point)` with
a hit, `this.ragdoll(false)` off ([PHYSICS.md](PHYSICS.md#ragdoll-unitys-ragdoll-wizard)).

On a `CharacterController3d` (Unity's CharacterController):

| | |
|--|--|
| `this.move(dir)`, `this.jump()` | Walk in a world direction at the controller's `speed` this frame; jump when grounded |
| `this.move_velocity(v)` | Move at this world velocity this frame (Unity's `SimpleMove`: `y` is ignored, gravity and jumps still apply); replaces `move` and the built-in input |
| `this.set_gravity_scale(s)` | Gravity multiplier, kept until changed (1 = normal, 0 = hang in the air) |
| `this.apply_impulse(v)` | A push (knock-back): the sideways part slides the character and slows down at the controller's `push_deceleration`, stopping at walls; the upward part launches it |
| `this.grounded`, `this.is_grounded()` | Standing on something after the last move |
| `this.collision_flags()` | `#{ below, sides, above }`: where the last move touched something (Unity's `collisionFlags`) |
| `this.velocity` | The last move's velocity (set it to change the vertical speed) |
| `fn on_landed(fall_speed)` | The move touched down (`fall_speed` in units/second) |
| `fn on_left_ground(jumped)` | The move left the ground; `jumped` is false when it walked off a ledge |
| `fn on_controller_hit(hit)` | The move pushed into a collider (Unity's `OnControllerColliderHit`), every frame it does, the ground too: `hit.other`, `hit.point`, `hit.normal`, `hit.move_direction` |

```rhai
// A wall jump: jump off the wall the character is pressed against.
fn on_controller_hit(hit) {
    if !this.grounded && hit.normal.y.abs() < 0.3 && action_just_pressed("Jump") {
        this.velocity = vec3(0, 7, 0);
        this.apply_impulse(hit.normal * 6.0);
    }
}
```

Changes made while playing are discarded when you press Stop, like in Unity.
