# The sample project's scripts in Rust

(Notes for the engine's makers: how the sample's twelve scripts were ported
from Rhai, and what the port showed is still clumsy in the Rust API. The
sample project itself holds only Rust.)

The twelve Rhai scripts the sample had as Rust scripts in `src/` (one
module each, same file stem), rewritten on the engine API that closed the
first port's gaps (`Added<T>` as Start, `PlayTime`, `SceneObjects`,
`Option<Entity>` object fields, contact events, `PhysicsReady`, `BodyPush`,
`GameScreen`, `Animators`, `#[ui_callback]`, `Hud`, `Particles`,
`Sounds`, `Mixer`, `FullscreenRequest`, `keys.axis`). The scenes use these
components (the `Script` components were swapped, table under "The scenes'
components"). The sample is Rust only since 2026-11-11: the `.rhai` files
are the scripting crate's test scripts now (`crates/scripting/tests/sample_scripts/`),
there for comparison.

Compiled and played: all eight scenes run in the editor without warnings,
and the built game runs them too.

**Conventions** (explained once, in `spinner.rs`'s header): Start is a
`#[system(Start)]` over `Added<MyScript>` (it runs before every `Update`
system of the frame); runtime state is a private `#[reflect(ignore)]` field
of the script's own component (hidden in the Inspector, never saved, back
at its default at every Play). No second `LiveState` component, no
`Without<State>` marker.

| Rhai script | Lines Rhai / Rust | Rust file, component | Status |
|---|---|---|---|
| spinner.rhai | 17 / 55 | spinner.rs, `Spinner` | full (header explains scripts) |
| time_of_day.rhai | 7 / 25 | time_of_day.rs, `TimeOfDay` | full |
| trigger_zone.rhai | 5 / 17 | trigger_zone.rs, `TriggerZone` | full (`On<TriggerEnter>`) |
| door_demo.rhai | 15 / 32 | door_demo.rs, `DoorDemo` | full |
| player.rhai | 37 / 68 | player.rs, `Player` | full (`speed` is a field) |
| launcher.rhai | 46 / 74 | launcher.rs, `Launcher` | full; the ground report waits for `physics_ready` instead of 0.25 s |
| click_push.rhai | 42 / 83 | click_push.rs, `ClickPush` | full (`GameScreen::mouse_ray`, `push_body` on the hit collider as Rhai did) |
| material_pulse.rhai | 35 / 83 | material_pulse.rs, `MaterialPulse`, event `Greeting` | full; a message is a typed entity event delivered at once (Rhai: next frame); the hello comes 1 s after the object's Start (Rhai: once `play_time() > 1`, the same for scene objects) |
| ui_demo.rhai | 47 / 103 | ui_demo.rs, `UiDemo` | full: the event lists' functions are `#[ui_callback]`s; `difficulty_changed` reads the calling dropdown (`call.control`) instead of finding "Difficulty" |
| character_animator.rhai | 28 / 38 | character_animator.rs, `CharacterAnimator` | full; `animator: Option<Entity>` object field replaces the `animator_object` name |
| root_motion_walker.rhai | 32 / 80 | root_motion_walker.rs, `RootMotionWalker` | full; Speed is set when the phase changes, not every frame |
| gameplay_demo.rhai | 67 / 95 | gameplay_demo.rs, `GameplayDemo` | full; the HUD timer is set every frame (`Hud` skips an unchanged text) instead of comparing with last frame's second |

`src/lib.rs`'s `plugin` stays empty: every script registers itself by
attribute and all ordering fits in `after` / `before`.

## Still clumsy

What would make which script shorter, with the proposed engine API. (Done
since the first list: private fields start fresh at every Play, the `Start`
schedule, `SceneObjects::named`, the `Sounds` parameter, `MaterialSpec` and
`Rotator` in the prelude, the "physics ready with `Added`" note in
docs/PHYSICS.md.)

1. **Name lookup plus component**: `objects.find("Player Name").and_then(|e|
   inputs.get(e).ok())` (ui_demo ×3, launcher). *Proposal:*
   `SceneObjects::get(&query, "Player Name") -> Option<QueryItem>`.
2. **UI text by name.** ui_demo carries a 16-line `Status` `SystemParam`
   for Rhai's 3-line `status()` (find "Status", set its `UiText`).
   *Proposal:* a `UiTexts` param like `Hud` (`ui.set_text("Status", text)`).
3. **`#[ui_callback]` is global by name**, not a method of the target's
   component as in Unity's UnityEvent: the callbacks don't see that the
   Menu has a `UiDemo` (it only serves Start). *Proposal:*
   `#[ui_callback(UiDemo)]` that runs only when `call.target` has a
   `UiDemo` and passes it (`fn start_game(call: In<UiCallArgs>, menu: &UiDemo, ..)`).
4. **Animator state changes are polled.** root_motion_walker compares
   `animators.state(me) == Some("Idle")` each frame of the turn and keeps a
   0.5 s minimum turn so the trigger has left Idle first. *Proposal:* an
   entity event `AnimatorStateEntered { entity, layer, state }` (Unity's
   `StateMachineBehaviour.OnStateEnter`); the walker's turn would end in an
   observer, without the timer or the `Turning` poll.
5. **Animation (property clip) component.** door_demo writes
   `PropertyClipRequest { entity, command: PropertyClipCommand::Play(..) }`
   and filters `AnimationEventFired` messages by object and function name.
   *Proposal:* a `Clips` param (`clips.play(door, "door_open")`) and an
   entity event `AnimationEvent { entity, function, argument }` targeted at
   the object (an observer then needs no `doors.contains`). Also in the
   prelude: `AnimationEventFired`, `PropertyClipRequest`.

Not gaps any more: Start, play time, finding objects, object references,
the Animator, contacts, physics ready, forces, the mouse ray, UI callbacks,
fullscreen, HUD / particles / sounds, scene reload, the mixer, key axes.

## The scenes' components

Each scene object that had an `editor_scripting::Script` has the component
below instead. Type paths are `sample_project::<file>::<Component>`. Fields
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

### Not checked one by one

The scripts compile and every scene plays without warnings (seen working in
particular: the launcher's ground report, character_animator's object field
and ui_demo's callbacks). Two orders were only read, not measured:

- `fullscreen_changed`: the `FullscreenRequest` is written from a one-shot
  callback system (`game_ui/src/callbacks.rs`); whether the editor's reader
  (`editor/src/game_screen.rs`) sees it in the same frame or the next one.
- `particles.emit` right after moving "Sparkle" (gameplay_demo.rs): whether
  the burst uses this frame's `Transform` or last frame's `GlobalTransform`.
