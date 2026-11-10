# The sample project's scripts in Rust

The twelve Rhai scripts in `assets/scripts/` as Rust scripts in `src/` (one
module each, same file stem), rewritten on the engine API that closed the
first port's gaps (`Added<T>` as Start, `PlayTime`, `SceneObjects`,
`Option<Entity>` object fields, contact events, `PhysicsReady`, `BodyPush`,
`GameScreen`, `Animators`, `#[ui_callback]`, `Hud`, `Particles`,
`play_sound`, `Mixer`, `FullscreenRequest`, `keys.axis`). The `.rhai` files
and the scenes are unchanged: the scenes still name the Rhai scripts until
their `Script` components are swapped (see "For the lead").

Written by reading the engine's and Bevy 0.19.1's / avian 0.7's source; not
compiled yet.

**Conventions** (explained once, in `spinner.rs`'s header): Start is a
system over `Added<MyScript>`, update systems run `after` it; runtime state
is a private `#[reflect(ignore)]` field of the script's own component
(hidden in the Inspector, never saved); Stop doesn't reset such a field, so
Start sets it at every Play. No second `LiveState` component, no
`Without<State>` marker.

| Rhai script | Lines Rhai / Rust | Rust file, component | Status |
|---|---|---|---|
| spinner.rhai | 17 / 55 | spinner.rs, `Spinner` | full (header explains scripts) |
| time_of_day.rhai | 7 / 25 | time_of_day.rs, `TimeOfDay` | full |
| trigger_zone.rhai | 5 / 17 | trigger_zone.rs, `TriggerZone` | full (`On<TriggerEnter>`) |
| door_demo.rhai | 15 / 32 | door_demo.rs, `DoorDemo` | full |
| player.rhai | 37 / 76 | player.rs, `Player` | full (`speed` is a field) |
| launcher.rhai | 46 / 74 | launcher.rs, `Launcher` | full; the ground report waits for `physics_ready` instead of 0.25 s |
| click_push.rhai | 42 / 90 | click_push.rs, `ClickPush` | full (`GameScreen::mouse_ray`, `push_body` on the hit collider as Rhai did) |
| material_pulse.rhai | 35 / 83 | material_pulse.rs, `MaterialPulse`, event `Greeting` | full; a message is a typed entity event delivered at once (Rhai: next frame); the hello comes 1 s after the object's Start (Rhai: once `play_time() > 1`, the same for scene objects) |
| ui_demo.rhai | 47 / 103 | ui_demo.rs, `UiDemo` | full: the event lists' functions are `#[ui_callback]`s; `difficulty_changed` reads the calling dropdown (`call.control`) instead of finding "Difficulty" |
| character_animator.rhai | 28 / 38 | character_animator.rs, `CharacterAnimator` | full; `animator: Option<Entity>` object field replaces the `animator_object` name |
| root_motion_walker.rhai | 32 / 80 | root_motion_walker.rs, `RootMotionWalker` | full; Speed is set when the phase changes, not every frame |
| gameplay_demo.rhai | 67 / 95 | gameplay_demo.rs, `GameplayDemo` | full; the HUD timer is set every frame (`Hud` skips an unchanged text) instead of comparing with last frame's second |

`src/lib.rs`'s `plugin` stays empty: every script registers itself by
attribute and all ordering fits in `after` / `before`.

## Still clumsy

What would make which script shorter, with the proposed engine API.

1. **Runtime state survives Stop.** A `#[reflect(ignore)]` field keeps its
   play value after Stop (the restore re-applies only the scene's saved
   fields: `runtime/src/snapshot.rs` `restore_changed` →
   `runtime/src/scene.rs:536` `apply_or_insert_mapped`), so every script
   resets it in Start; click_push has a Start (`start_click_push`) only for
   that, player resets two fields. *Proposal:* at Play (or Stop) the editor
   sets the game components' ignored fields back to `Default` (re-create
   the component with `FromReflect` from its saved fields), as Unity's
   private fields start fresh. Start would then only hold scene-dependent
   values (`base_y`, `home`).
2. **`after = start_x` on every update system** (8 scripts) so an object
   that starts this frame also updates this frame. *Proposal:* an engine
   system set `GameSystems::Start` that runs before the rest of `Update`
   (`#[system(Start)]` sugar for `Update, in_set = GameSystems::Start`).
3. **Name lookup plus component**: `objects.find("Player Name").and_then(|e|
   inputs.get(e).ok())` (ui_demo ×3, launcher). *Proposal:*
   `SceneObjects::get(&query, "Player Name") -> Option<QueryItem>`.
4. **Every object with exactly a name** (Rhai `send("Ball", ..)`): no
   `SceneObjects` method (`find` is one object, `find_all` a prefix), so
   material_pulse filters a `Query<(Entity, &Name)>`. *Proposal:*
   `SceneObjects::named(name) -> Vec<Entity>`.
5. **UI text by name.** ui_demo carries a 16-line `Status` `SystemParam`
   for Rhai's 3-line `status()` (find "Status", set its `UiText`).
   *Proposal:* a `UiTexts` param like `Hud` (`ui.set_text("Status", text)`).
6. **`#[ui_callback]` is global by name**, not a method of the target's
   component as in Unity's UnityEvent: the callbacks don't see that the
   Menu has a `UiDemo` (it only serves Start). *Proposal:*
   `#[ui_callback(UiDemo)]` that runs only when `call.target` has a
   `UiDemo` and passes it (`fn start_game(call: In<UiCallArgs>, menu: &UiDemo, ..)`).
7. **Animator state changes are polled.** root_motion_walker compares
   `animators.state(me) == Some("Idle")` each frame of the turn and keeps a
   0.5 s minimum turn so the trigger has left Idle first. *Proposal:* an
   entity event `AnimatorStateEntered { entity, layer, state }` (Unity's
   `StateMachineBehaviour.OnStateEnter`); the walker's turn would end in an
   observer, without the timer or the `Turning` poll.
8. **Animation (property clip) component.** door_demo writes
   `PropertyClipRequest { entity, command: PropertyClipCommand::Play(..) }`
   and filters `AnimationEventFired` messages by object and function name.
   *Proposal:* a `Clips` param (`clips.play(door, "door_open")`) and an
   entity event `AnimationEvent { entity, function, argument }` targeted at
   the object (an observer then needs no `doors.contains`). Also in the
   prelude: `AnimationEventFired`, `PropertyClipRequest`, and
   `MaterialSpec` / `Rotator` (imported by path in click_push,
   material_pulse, ui_demo).
9. **A one-shot sound needs the asset server**:
   `play_sound(&mut commands, assets.load("audio/coin.ogg"), 1.0)`.
   *Proposal:* a `Sounds` param, `sounds.play("audio/coin.ogg")`.
10. **"Once physics is ready" per object** (launcher `report_ground`) is
    `run_if = physics_ready` plus `Added<Launcher>`, which relies on a
    skipped system keeping its last run: correct, but not obvious. A
    sentence for it in docs/PHYSICS.md ("Ready") would help.

Not gaps any more: Start, play time, finding objects, object references,
the Animator, contacts, physics ready, forces, the mouse ray, UI callbacks,
fullscreen, HUD / particles / sounds, scene reload, the mixer, key axes.

## For the lead

### Swapping the scenes' `Script` components

Remove each `editor_scripting::Script` and add the component below on the
same object. Type paths are `sample_project::<file>::<Component>`. Fields
not listed are runtime state (not saved).

| Scene | Object (entity) | Component and fields |
|---|---|---|
| main.scn.ron | "Ball" (4294966806) | `spinner::Spinner (degrees_per_second: 90.0, bob: true, bob_speed: 2.0, bob_height: 0.25)` (Rhai defaults; the Script had no params) |
| LightingDemo.scn.ron | "Sun" (4294965001) | `time_of_day::TimeOfDay (degrees_per_second: 6.0)` |
| animation_demo.scn.ron | "Door Hinge" (4294967096) | `door_demo::DoorDemo` |
| physics_demo.scn.ron | "Main Camera" (4294966550) | `click_push::ClickPush (strength: 14.0)` |
| physics_demo.scn.ron | "Launcher Ball" (4294966532) | `launcher::Launcher` |
| physics_demo.scn.ron | "Trigger Zone" (4294966531) | `trigger_zone::TriggerZone` |
| prototype_demo.scn.ron | "Player" (4294966375) | `character_animator::CharacterAnimator (animator: Some(4294966458))`: **the object field to fill**, the child "Fox" (was `animator_object: "Fox"`) |
| RootMotionDemo.scn.ron | "Root Motion Dummy" (4294967005) | `root_motion_walker::RootMotionWalker (walk_seconds: 3.0)` |
| gameplay_demo.scn.ron | "Game Manager" (4294966711) | `gameplay_demo::GameplayDemo` |
| ui_demo.scn.ron | "Menu" (8589933779, child of "Canvas") | `ui_demo::UiDemo`; the controls' event lists keep their function names (`name_entered`, `difficulty_changed`, `volume_changed`, `fullscreen_changed`, `start_game`), which now reach the `#[ui_callback]`s |

`player.rhai` and `material_pulse.rhai` are on no scene object.

Objects found by name (kept as in Rhai, so these names must stay):
"Crate 1-1" (launcher), "Coin*" (player), "Ball" (material_pulse),
"Gold Coin*", "Sparkle", HudTexts "Score" / "Timer" (gameplay_demo),
"Status", "Player Name", "Difficulty", "Volume", "Spinner" (ui_demo).

### Calls I could not fully verify by reading

- `report_ground` (launcher.rs): `run_if = physics_ready` with
  `Added<Launcher>` relies on a system skipped by its run condition keeping
  its last-run tick (both `bevy_ecs` 0.19.1 executors only mark it
  completed: `single_threaded.rs:125`, `multi_threaded.rs:761`) and on the
  restart pass (`runtime/src/game_code.rs:240`) resetting it at each Play
  like any game system, which I read but did not run. In the player `PhysicsWarmup` needs `OnEnter(Playing)` at start-up
  (`physics/src/contacts.rs:60`; the player `insert_state(Playing)`,
  `player/src/lib.rs:88`), else the ground is never reported there.
- `#[reflect(ignore)]` values after Stop (item 1 above): reasoned from
  `runtime/src/snapshot.rs:302` and `runtime/src/scene.rs:536`, not run.
  Inspector edits while playing go through `reflect_mut`
  (`editor/src/ui/inspector/fields.rs:95`), which leaves ignored fields
  alone.
- `#[entities] pub animator: Option<Entity>` (character_animator.rs): Bevy's
  `Component` derive accepts `entities` (`bevy_ecs_macros` 0.19.1
  `lib.rs:826`) and `Option<T>: MapEntities`; that the Inspector shows it
  as an object field and scenes save / remap it is from docs/GAME_CODE.md.
- `Status` (ui_demo.rs): a `#[derive(SystemParam)]` in the game crate
  holding `SceneObjects`; `start_game` then has two `SceneObjects` (both
  read-only; `PerRun` registers no access, `runtime/src/scene_objects.rs:192`).
- `fullscreen_changed`: the `FullscreenRequest` is written from a one-shot
  callback system (`game_ui/src/callbacks.rs:139`); whether that runs
  before the editor's reader (`editor/src/game_screen.rs:130`) in the same
  frame or the next one.
- `particles.emit` right after moving "Sparkle" (gameplay_demo.rs): the burst
  is spawned at the simulation step (`runtime/src/particles/mod.rs:944`);
  whether that step sees this frame's `Transform` or last frame's
  `GlobalTransform` (the first port had the same order).
- `match self.phase` with a guard calling `animators.state(..)` and then
  `self.walk(.., animators)` (root_motion_walker.rs `next_phase`): borrow
  order reasoned, not compiled.
