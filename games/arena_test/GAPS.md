# Arena Test: what the engine lacked

Porting the shooter's base mechanics (movement feel, jump / dodge / sprint / wall jump, guns, a
blade, hit detection, damage, respawn, one bot) into the editor, as a Rust game crate on top of an
editor-made scene of engine components. Every item says what the port needed, what was missing or
awkward, and what the port did instead. The ranked list of tools to add is at the top; the details
follow.

## Ranked: tools to add

| # | Tool | Unity equivalent | Why (sections below) |
|---|---|---|---|
| 1 | **Done (session 6).** `CharacterController3d` motion API: move by a velocity / displacement this frame, per-frame gravity on/off, collision flags and hit list (normal, entity), landed / left-ground events, step offset | `CharacterController.Move(motion)`, `collisionFlags`, `OnControllerColliderHit`, `stepOffset` | A1, A2, A3, A4 |
| 2 | **Done (session 6)**: NavMesh + NavMeshAgent; the bot follows NavMesh paths | AI Navigation | the bot walks straight (B1) |
| 3 | **Done (session 6)**: physics query helpers for Rust games (`PhysicsQueries`: ray / sphere / capsule / box casts, overlaps, checks with the project's layers, Ignore Raycast, triggers, excluded hierarchies), the same for scripts, and `editor.raycast` / `editor.overlap` / `editor.bounds` / `editor.drop_to_ground` (End key) for an LLM building a level | `Physics.Raycast`, `SphereCast`, `OverlapSphere`; Scene view snapping to surfaces | A4, D2, D3 |
| 4 | **Done (session 6).** Third-person camera: shoulder offset and camera side, an aim mode (FOV, sensitivity), camera shake / impulse, set the orbit from code (respawn facing) | Cinemachine 3rd Person Follow (Shoulder Offset, Camera Side), Cinemachine Impulse | C1, C2 |
| 5 | ~~Scenes that keep components the running editor doesn't know (a placeholder that saves them back)~~ **Done** (session 6) | "Missing (Mono Script)" | E1 |
| 6 | **Done (session 6).** Instantiate a prefab / scene file from Rust code, and an object pool | `Object.Instantiate`, `ObjectPool<T>` | F1 |
| 7 | **Done (session 6).** Line / trail renderer | `LineRenderer`, `TrailRenderer` | F2 |
| 8 | **Done (session 5).** ProBuilder-style shapes (ramp / wedge, stairs, a wall with a doorway) and booleans | ProBuilder | D1 |
| 9 | **Done (session 6).** Input interactions: tap, multi-tap, hold on an action; the mouse wheel as a button; press events for one direction of a 2D action | Input System Interactions (`Tap`, `MultiTap`, `Hold`) | G1 |
| 10 | **Done (session 6).** HUD: offsets for centred anchors, a world-space offset for `follow`, floating text (damage numbers) | uGUI anchors + world-space Canvas | H1 |
| 11 | ~~Data assets a game's Rust types can be (shared weapon tables across scenes)~~ **Done** (session 6) | `ScriptableObject` | E3 |
| 12 | ~~Lenient scene loading: a missing field takes the type's default~~ **Done** (session 6) | Unity's serializer keeps going on missing fields | E2 |
| 13 | **Done (session 5).** IK: aim offset for the upper body, foot planting on ramps | Animation Rigging (Multi-Aim, Two Bone IK) | I1 |
| 14 | **Done (session 5).** Splines, terrain, scatter brush | Splines, Terrain, Prefab Brush | D4 |

## A. Character movement

**A1. Done (session 6):** `CharacterState::motion` (a horizontal world velocity for this frame,
Unity's `SimpleMove`; scripts: `this.move_velocity(v)`). The fighters now pass their velocity as
`motion` and the scene's controller `speed` is the walk speed, 6.5. What was missing:

**A1. The controller only walks at its own `speed`.** The mechanics set the horizontal speed
directly every frame from the state (run 6.5 m/s with direction rates, sprint x1.6, dodge 13 m/s,
a wall jump's launch, a blade lunge, a knock-back), the way the source moved its actors.
`CharacterController3d` takes a direction (`CharacterState::move_input`, length <= 1) times its
`speed`. Done instead: the fighters' `speed` is set to 20 (the fastest move any state asks for)
and the game passes the wanted velocity divided by it (`actor.rs`, end of `actor_update`; it warns
once if a state ever asks for more). A designer reading "speed: 20" in the Inspector would expect
walking speed, so this is a trap. The controller's `jump_speed` is unused for the same reason (the
game writes `velocity.y` itself). Wanted: `CharacterState::motion: Option<Vec3>` (a world velocity
for this frame that replaces input x speed), like Unity's `CharacterController.Move(motion)`.

**A2. Done (session 6):** `CharacterState::gravity_scale` (kept until changed; scripts:
`this.set_gravity_scale(s)`). A hang sets it to 0 instead of adding gravity back. What was missing:

**A2. No gravity switch.** A wall jump's cling and the blade's slam hang in the air for a moment
with no gravity. The controller always subtracts `gravity x dt` before moving, so the game adds it
back (`cs.velocity.y = ... + cc.gravity * dt` when hanging). Wanted: a per-frame `use_gravity` /
`gravity_scale` on `CharacterState`.

**A3. Done (session 6):** `CharacterState::collision_flags` (below / sides / above) and `hits`
(entity, point, normal), and the messages `CharacterLanded { entity, fall_speed }`,
`CharacterLeftGround { entity, jumped }`, `ControllerColliderHit { entity, other, point, normal,
move_direction }` sent by the controller's move (scripts: `this.collision_flags()`,
`on_landed`, `on_left_ground`, `on_controller_hit`). `after_move` reads the two ground messages
instead of comparing `grounded` with the frame before. The wall jump keeps `wall_ahead`: it takes
a wall up to `wall_reach` (0.35 m) ahead, and the side hits only report walls the fighter is
pressed against. What was missing:

**A3. No collision information.** The wall jump needs the normal of the wall the fighter is
pressed against; landing lag and the "walked off a ledge" fall start need to know the frame it
landed or left the ground. The controller exposes only `grounded`. Done instead:
- the wall: three horizontal raycasts ahead of the body when Jump is pressed in the air
  (`actor::wall_ahead`);
- landing / leaving the ground: `after_move` compares this frame's `grounded` with the one the
  actor kept from the frame before. That is the "remember the last value and compare" pattern the
  owner's code rule asks to avoid; it was the only way.
Wanted: collision flags (below / sides / above) and the hits of this move (normal, entity), plus
`Landed` / `LeftGround` messages from the controller (Unity: `collisionFlags`,
`OnControllerColliderHit`).

**A4. Done (session 6):** `CharacterController3d::step_offset` (default 0.3, Unity's; it also
keeps the character on the ground going down steps and slopes), a slope limit that stops walking
up slopes steeper than `max_slope_degrees`, `skin_width`, and `CharacterState::add_impulse(v)` /
`push` slowing down at `push_deceleration` (scripts: `this.apply_impulse(v)` on a character). The
game's own push (`PushRun`, the source's speed / deceleration / time) is unchanged. What was
missing:

**A4. No step offset; no knock-back / push API.** The controller slides over low edges only as
far as its capsule's round bottom allows; there is no `step_offset`. Pushes and knock-backs are
the game's own velocity (fine), but a "add impulse to a character" would help scripts too.

**A5. Hit boxes are the movement capsule.** Shots hit the controller's capsule; upper-body
crits are "the top 38 % of the capsule" (`combat::upper_body`). The source tested per-bone boxes.
Child colliders under a character would join its kinematic body and change how it moves, and
there is no "hitbox" layer convention. Wanted: hit-box colliders that ride on a character (or its
bones) without taking part in its movement (Unity: child colliders on a Hitbox layer excluded from
the controller by the collision matrix). Needs rigged models first.
*Now (session 7):* the engine has them (docs/PHYSICS.md, Hitboxes and Ragdoll). A model's
Inspector card (or `editor.create_hitboxes`) puts a `Hitbox` + `Collider3d` under each main bone
(a humanoid's avatar bones, else the bones named like head / spine / hips / arms / legs), on a
"Hitbox" layer; in Play each is its own kinematic body following the animated pose (after the IK),
never part of the character's body and never blocking a controller (move-and-slide skips hitboxes,
collision hooks drop their contacts with capsules). Queries report the hitbox (`PhysicsQueries::
hitbox`, `hit.hitbox` in scripts: name, multiplier, bone, character; `QueryHit::body` is the
character). `create_ragdoll` / `this.ragdoll(true)` adds Unity's ragdoll. The arena's fighters are
still capsules with no rig, so `combat::upper_body` stays. A rigged fighter would: put its controller
on a "Character" layer, create hitboxes on its model, shoot with `layers ["Default", "Hitbox"]`
excluding the shooter, take `hit.body` as the target and `hitbox.damage_multiplier` as the crit
(head 2x), and call the ragdoll on death.

## B. AI

**B1. No navigation.** The source's bots plan routes on a graph built from the map. Here
`bot::steer_to` walks straight at the goal and turns up to 100 degrees round what is in front of
it; ramps work, but it can't plan a way up to the deck or the ledge from the wrong side or round a
U-shaped obstacle. Every bot move goes through `steer_to(goal)`, so a NavMeshAgent plugs in there
(ask the agent for its next corner). The source's "no walking off a ledge" probe is ported
(`ground_ahead`); a NavMesh would make it unneeded.

**Done (session 6).** The scene has a "NavMesh Surface" (the engine's `NavMeshSurface` over the
level's colliders, sized for the fighters: radius 0.4, height 1.8). `steer_to` asks
`NavMeshes::find_path` for a path to its goal every frame and walks at the next corner
(`bot::next_corner`): round crates and low walls, up the right ramp to the deck or the ledge. With no
mesh, or a goal off the mesh (a cover point closer to a crate than the agent radius), it falls back
to the old straight steering. The bot is not a `NavMeshAgent`: its movement stays the fighters' state
machine (dodges, strafing, the ledge probe), so it only asks the mesh for directions. The surface's
`data` is empty in the committed scene, so the game bakes it in memory when Play starts
(`bot::bake_missing_navmesh`); pressing Bake on the NavMesh Surface in the editor saves
`arena.navmesh` next to the scene, which then loads instead. The bot's and the guns' rays are the
engine's `PhysicsQueries` now (`actor::wall_ahead` still calls avian's `SpatialQuery`: `actor.rs` was
another agent's this round).

**B2. No cover / tactical points.** Cover is the game's own `CoverPoint` marker plus a
line-of-sight test per point. Unity has no built-in either; a NavMesh "cover edge" query would
make the points unnecessary. Low priority.

## C. Camera

**C1. `ThirdPersonCamera` has no shoulder offset.** The source's camera sits over the right
shoulder, so the crosshair at the screen centre is clear of the body. `pivot_offset` is in world
axes, so it can't go "to the right of the player". Done instead: the pivot is 2 m up (above the
head), the camera 3.6 m back; the crosshair passes over the head. Wanted: Cinemachine's 3rd
Person Follow (shoulder offset in the target's space, camera side, vertical arm).
**Done (session 6):** `ThirdPersonCamera` has `shoulder_offset` (in the orbit's turned axes),
`camera_side` and `vertical_arm_length`, and its wall check now also runs from the pivot out to
the shoulder. The arena's camera sits over the right shoulder (pivot 1.55 m, shoulder
(0.55, 0.1, 0), arm 0.25 m, 3.2 m back); the crosshair ray clears the body.

**C2. No aim mode and no shake.** The Rail's zoom writes the camera's `Projection` field of view
from game code (`input::aim_zoom`); the mouse sensitivity stays the same while zoomed (the source
drops it to a third), because the camera has no "aim" settings. No camera shake / impulse
component for hits and the Rail's shot. Setting the orbit from code (face the spawn point's way
after a respawn) means writing the undocumented `ThirdPersonCameraState`.
**Done (session 6):** aim mode on the camera (`aim_fov_degrees`, `aim_distance`,
`aim_shoulder_offset`, `aim_mouse_sensitivity`, `aim_blend_seconds`, optional `aim_action`),
camera shake (`CameraImpulse` / `CameraImpulseSource`, listened to by `CameraEffects.impulse_gain`)
and an orbit API (`editor_runtime::camera_rig::CameraRigRequest`: `Aim`, `Look`, `Face`, `Reset`,
`Cut`); scripts get `camera_aim`, `camera_look`, `camera_face`, `camera_reset`,
`camera_impulse`, `generate_impulse`. The arena: `input::aim_zoom` sends `Aim` (the Rail's
`zoom_fov` becomes the aim field of view; the mouse drops to a third while zoomed, as in the
source), `input::face_spawn` sends `Cut` + `Face` on a new `combat::Respawned` message, and
`hud::hit_feedback` shakes the camera when the player is hit and on the Rail's shot (the camera
got a `CameraEffects` that only listens: no HDR or bloom).

## D. Building the level (and doing it through the `editor.*` API)

The agent that built this level could not run the editor (no cargo in this round), so the scene
was written by `_dev/build_level.py` in the editor's scene format. Building it through the API
instead, these were missing:

**D1. Ramps by hand.** There is no ramp / wedge / stairs primitive. Each ramp is a box turned by
a quaternion worked out from its two ends, moved down half its thickness along the slope's normal
(`build_level.py`, `ramp()`). `editor.spawn` takes Euler angles only, with no "from this point to
that point" placement. ProBuilder-style shapes (being built) solve it; a "place between two
points" option would help an LLM for beams and ramps.
**Done (session 6):** `editor.place_between {entity, from, to, thickness?, width?, anchor?}` and the
same `from` / `to` on `editor.spawn`; `anchor: "top"` puts the top face on the line, which is
`ramp()`'s "down half its thickness" (`{"kind": "cube", "from": [0, 0, 12], "to": [0, 2, 4],
"thickness": 0.4, "width": 3, "anchor": "top"}` is Ramp South).

**D2. No queries.** An LLM can't ask "where is the floor under x, z?", "does this crate overlap
the ramp?", "is this spawn point inside a wall?" or "what does a ray from here hit?". Wanted:
`editor.raycast {origin, dir, max}`, `editor.overlap {shape, at}`, `editor.bounds {entity}` (world
AABB), and a "drop to the surface below" option on `editor.spawn` / `editor.set_transform`.
**Done (session 6):** `editor.raycast` (colliders, and render meshes of objects without one),
`editor.overlap` (sphere / box / capsule), `editor.bounds`, and `editor.drop_to_ground {entities,
align_to_normal?}`, which is also the Scene view's End key (Move To Ground). They work in Edit mode
(colliders are built from `Collider3d` for the query) and respect the project's layers.

**D3. No movement reach check.** Whether a ledge is reachable (jump height 1.6 m, wall jump about
3.9 m with these numbers) was worked out on paper. A NavMesh bake with agent jump settings, or an
`editor.simulate_jump` helper, would let an LLM check a layout.
**Done (session 7):** the NavMesh Surface's Generate Links (Unity's, plus a jump-up height): the
arena's surface has `generate_links` on with `drop_height` 4, `jump_distance` 1.5 and
`jump_up_height` 1.5 (the fighters jump 1.6 m). The bake makes one-way drop links off the deck (2 m)
and the ledge (3.5 m); no jump-up links, as both are higher than a jump. `editor.navmesh_path
{from, to}` answers the question for any two points: `found`, and `links` lists each drop or jump
the way needs (its start, end, `drop`); from the floor to the deck the path goes up a ramp, from
the deck to the floor it drops off the side facing the goal. The bot follows these paths
(`bot::next_step`): at a link it walks off the edge (its "no walking off a ledge" probe lets it),
and it would jump for a link that goes up or over a gap. The wall jump (3.9 m) is the game's own
move and has no link: a NavMeshLink object placed up the east wall would give the bot that route.

**D4. Not needed for this flat level, would be for a real one:** terrain (hills, a sunken yard),
splines (bot patrol and roam routes, jump-pad arcs, rails), the scatter brush (debris, crates
round the edges). The source had jump pads; they were left out (a spline-driven launch arc would
be the natural tool).

**D5. Spawning objects with components.** `editor.spawn` takes a kind, transform and colour;
every other component is one `editor.add_component` / `editor.set_component` each (`editor.batch`
groups them). Spawning a fighter (controller, fighter, brain, body, visor, four weapon models)
is about 20 calls. Wanted: `components` in `editor.spawn` (a map of type path to value).
**Done (session 6):** `editor.spawn {..., components: {"CharacterController3d": {...}, "BotBrain":
{...}}}` sets them in the same undo step (short names or type paths, values as
`editor.set_component` takes them); if one fails the new object is removed and the call fails.
The fighter's child objects (body, visor, weapon models) are still one spawn each.

## E. Scenes and data

**E1. A scene with a game's components only opens in that game's editor.** `arena.scn.ron` holds
`arena_test::*` components; the stock `bevy-editor` can't open it at all (Bevy's scene
deserializer stops at the first unknown type). Unity keeps such data as "Missing Script" and
saves it back. Wanted: unknown components loaded as raw data (`ImportedData`-like) and written
back unchanged.
**Done (session 6):** `editor_runtime::scene_format` keeps each unknown component as its RON text
(`MissingComponents`): a "ArenaRules (Missing)" card in the Inspector, `missing` in
`editor.entity`, the count in the open message, and saving writes it back byte for byte (Play /
Stop, undo and prefab files too). `bevy-editor` opens `arena.scn.ron` with Missing cards on
"Game Rules", the fighters, the HUD objects and the cover points (docs/DATA_ASSETS.md).

**E2. Every field must be in the file.** Writing the scene by hand (or by an LLM), a single
missing field of any component (a new field added to `ArenaRules` later, say) makes the whole
scene fail to load. Wanted: missing fields take the type's default.
**Done (session 6):** each component is read on its own; a failure retries with the missing
fields filled from the type's (or the field type's) default and unknown fields dropped with a
warning; a value that still can't be read is kept as a Missing component instead of failing the
file.

**E3. No data assets for game types.** The weapons and the movement tempo live in a scene
component (`ArenaRules` on "Game Rules"). A second level would need its own copy. Wanted: a
reflected game type as an asset file (`weapons.asset.ron`) that components point at (Unity's
ScriptableObject).
**Done (session 6):** data assets (`register_data_asset::<T>()`, `*.asset.ron`, Assets > Create >
Data Asset, edited in the Inspector, `DataRef<T>` fields, `editor.create_asset` /
`editor.data_asset`). The port's movement tempo and weapon table are now the `ArenaTuning` data
asset `assets/data/arena_tuning.asset.ron`; `ArenaRules.tuning` points at it and the game copies
it into `ArenaRules.movement` / `weapons` (no longer saved in the scene) when it loads or changes,
also while playing (`rules.rs`: `on_rules_inserted`, `on_tuning_changed`). The file loads a few
frames after the scene; in the packaged game a fighter set up in those frames would use the
defaults (today the file's values are the defaults).

**E4. Runtime state is invisible.** The fighters' state machine (`Actor`) isn't reflected (it holds
`&'static` attack tables), so the Inspector shows its name only. The port mirrors the useful
numbers into a reflected `FighterStatus` (HP, SP, state, weapon, ammo, kills) so the Inspector and
`editor.entity` can read them while playing. Downside: `FighterStatus` also shows in Add Component.
Wanted: a "runtime only" marker for reflected components (shown, never offered in Add Component,
never saved), Unity's debug Inspector.
**Done (session 6):** `#[reflect(Component, LiveState)]` marks a game's runtime-only component:
`add_game_plugins` no longer makes it a scene component, the Inspector shows it read-only, Add
Component doesn't offer it, scenes never save it. `FighterStatus` is marked.

## F. Effects

**F1. No instantiate from Rust.** Tracers and hit sparks are spawned in code from engine
components (`MeshPrimitive` + unlit `MaterialSpec` + `Lifetime`, `fx.rs`). A prefab file can't be
instantiated from Rust (the `Spawner` component does it inside the gameplay crate, not as an API),
and there is no pool: every tracer is a new entity with a new material.
*Done (session 6):* `editor_runtime::instantiate`: `commands.instantiate(Instantiate::parse(kind)?.at(p))`
(a primitive, a model or a prefab copied whole, its root returned at once; `Instantiated` says
when a model's parts are in), and `ObjectPool` (`ObjectPools::get` / `release`, prewarm, max size;
released objects are hidden and marked `InPool`; a `Lifetime` on a pooled object releases it).
The `Spawner` and scripts' `instantiate` / `pool_get` use the same code. `fx.rs` now takes its
tracers and sparks from two pools (`PoolFactory` builds their objects), so nothing is made per
shot once the pools are warm.

**F2. No line or trail renderer.** A tracer is a unit cube stretched along the shot
(`fx::tracer_transform`). A rail beam, sword trails and bullet trails want Unity's
`LineRenderer` / `TrailRenderer`.
*Done (session 6):* `LineRenderer` and `TrailRenderer` (`editor_runtime::effects`, GameObject >
Effects > Line / Trail, Edit Points in the Scene view, `set_line_points` / `trail_clear` in
scripts). A tracer is a pooled `LineRenderer` from the muzzle to the hit; `fx::tracer_transform`
is gone.

**F3. No sound.** The game has none: no assets were copied, and generating sounds costs the
owner's credits (ask first). `AudioSource3d` exists; a "play a one-shot at a point" call from Rust
(`AudioSource.PlayClipAtPoint`) would be the piece used.
*The call is done (session 6):* `editor_gameplay::play_clip_at_point(&mut commands, clip,
position, volume)` and scripts' `play_clip_at_point(path, position, volume)`. The game still has no
sound files, so it plays none.

## G. Input

**G1. No tap / multi-tap / hold interactions.** The source sprints on a double tap of W and turns
A or D pressed just after Space into a dodge; the blade tells a tap from a hold. The input actions
give pressed / just pressed / just released only, and a Vector2 action has no per-direction press.
Done instead: Sprint is Shift (an action); the A/D-after-Space dodge grace is left out (A or D
held as Space goes down still dodges); the blade's tap / hold is the source's own timer. The mouse
wheel can't be a Button binding, so weapons are 1-4 and Q instead of the wheel (the wheel zooms the
camera).

**Done (session 6).** The input actions have Unity's interactions (Press, Hold, Tap, Slow Tap,
Multi Tap, on an action or on one binding) with Started / Performed / Canceled phases, the wheel as
a button (`MouseWheel(Up)` / `MouseWheel(Down)`), and per-direction presses of a Vector2
(`direction_just_pressed("Move", Left)`); see docs/INPUT_SYSTEM.md. The game now uses them:
- Sprint: the `Sprint` action's W binding has a Multi Tap (2 taps, 0.25 s each, 0.3 s apart, "hold
  last tap": performed on the second press and kept while W is held); Shift still sprints.
  `input::player_input` reads `performed("Sprint")`.
- The dodge grace: A or D pressed up to `input::DODGE_GRACE` (0.15 s) after Space, with only the
  sideways key held, sends a second Jump, which `actor_update` already turns into a dodge (in the
  air, the jump's arc going on). The grace timer starts on the Jump press (`player_input`).
- Weapons: the wheel down (`NextWeapon`, with Q) and up (`PrevWeapon`); the camera's `Zoom` is the
  D-pad now (the wheel no longer zooms).
- The blade's tap / hold stays the game's own timer (`actor_update`, `melee::HOLD_TIME`): the bot
  drives the same `Intent` with timed presses (`bot.rs`), so moving it to a Tap + Hold action would
  need two paths, not one. A `Slash` action with `Tap(0.2)` + `Hold(0.2)` and
  `performed_by("Slash")` gives the same split for a player-only game (unit test
  `tap_and_hold_tell_a_click_from_a_held_press`).

## H. HUD

**H1.** The HUD components did everything needed (HP / SP / charge bars, ammo, score, messages, a
crosshair, the bot's HP bar), driven from Rust through a `HudSlot` marker. Gaps:
- a `Center` anchor ignores `offset` (both axes centred), so the Rail's charge bar couldn't sit
  just under the crosshair; it sits at the bottom centre;
- `follow` offsets are screen pixels from the object's origin (its feet): a bar over a head needs a
  world offset, so the bot has a "Bot Head" empty child to follow;
- no floating text (damage numbers) or hit marker component; the hit marker is the crosshair's
  colour, set by the game for 0.15 s.

**Done (session 6):** a centred anchor axis takes `offset` from the centre (x right, y up, Unity's
anchored position): the Charge bar sits 40 px under the crosshair (`Center`, (0, -40)); HUD
elements have a `world_offset` for `follow`: the bot's HP bar follows "Bot" 2.3 m up and the
"Bot Head" empty is gone; `FloatingText` messages (scripts: `floating_text`) show the player's
damage numbers (orange and larger for a crit); a `HudHitMarker` ("Hit Marker" under the HUD,
`ShowHitMarker`, scripts: `hit_marker()`) flashes on the player's hits, red for a crit, instead
of the crosshair turning red (the `HitMarker` resource is gone).

## I. Animation

**I1.** The fighters are capsules; poses (dodge lean, knocked down, dead) turn the body child
(`actor::pose`). A rigged model needs an Animator state per `St` (the engine has one), an aim
offset for the upper body following the camera pitch, and foot planting on the ramps (IK, being
built).

## What was left out of the port, and why

- Skills, the guard / counter stance, stun, emotes, 20+ other weapons and their special moves:
  the owner asked for base mechanics; one weapon of each fire model (auto, pellets, charge) and
  one blade cover the code paths.
- Game modes, scoring rules, the scoreboard, chat, multiplayer, spectating: not wanted (one bot,
  no networking).
- The source's own world mover (ellipsoid collide-and-slide against its map triangles): replaced
  by the engine's `CharacterController3d`, which is what is under test.
- Per-bone hit boxes, animations, effects, sounds, the original HUD and maps: they are the
  original game's assets.
- Crouch (no use without low cover heights tuned for it), jump pads (see D4), the slow-frame
  sub-stepping (the controller moves once a frame).
- All numbers are this game's own; the source's came from the original game's data files.

## Editor changes

Session 6 (from this list): #2 / B1 (the bot on the NavMesh), #3 / D2 (physics queries for games,
scripts and the API; the End key), D1 (`editor.place_between`, `from` / `to` on spawn), D5
(`components` on spawn). See the **Done** notes above.

Session 7: D3 (NavMesh Generate Links: the reach check through `editor.navmesh_path`, and the bot
drops off the deck and the ledge instead of walking round to a ramp).
