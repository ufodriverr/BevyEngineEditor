# The sample project's scripts in Rust

The twelve Rhai scripts in `assets/scripts/` ported to Rust scripts in
`src/` (one module each, same file stem). The `.rhai` files and the scenes
are unchanged: the scenes still name the Rhai scripts until their `Script`
components are swapped for the Rust components below.

Written by reading the engine's and Bevy 0.19.1's / avian 0.7's source; not
compiled yet.

| Rhai script | Rust file | Component (+ runtime state) | Status |
|---|---|---|---|
| spinner.rhai | src/spinner.rs | `Spinner` (+ `SpinnerStart`) | ported fully |
| player.rhai | src/player.rs | `Player` (+ `PlayerState`) | ported fully (`speed` became a field) |
| door_demo.rhai | src/door_demo.rs | `DoorDemo` | ported fully |
| trigger_zone.rhai | src/trigger_zone.rs | `TriggerZone` | ported fully |
| launcher.rhai | src/launcher.rs | `Launcher` (+ `LauncherState`) | ported fully |
| click_push.rhai | src/click_push.rs | `ClickPush` (+ `Flashing`) | ported with a difference: the impulse goes to the hit collider's rigid body (`hit.body`), Rhai pushed the collider's entity (the same object in the demo; a child collider of a body did not move in Rhai) |
| time_of_day.rhai | src/time_of_day.rs | `TimeOfDay` | ported fully |
| material_pulse.rhai | src/material_pulse.rs | `MaterialPulse` (+ `MaterialPulseState`), event `Greeting` | ported with differences: messages are a typed `EntityEvent` delivered at once (Rhai: next frame); `play_time()` is the object's own age since it started; the printed message shows `Hello { at: .. }` instead of the Rhai map |
| ui_demo.rhai | src/ui_demo.rs | `UiDemo` (+ `UiDemoStarted`) | ported with a difference: in the editor `fullscreen_changed` only sets the game window's mode, which the editor ignores with a warning (Rhai maximizes the Game view); the event lists' function names are matched as strings |
| character_animator.rhai | src/character_animator.rs | `CharacterAnimator` | ported with a difference: the parameters may reach the Animator one frame later (no public set to order before it); `animator_object` takes one name, not a `"A/B"` path |
| root_motion_walker.rhai | src/root_motion_walker.rs | `RootMotionWalker` (+ `WalkerPhase`) | ported fully (the Animator's Speed is set when the phase changes, not every frame) |
| gameplay_demo.rhai | src/gameplay_demo.rs | `GameplayDemo` (+ `GameplayDemoState`) | ported fully (the HUD timer ticks on a repeating `Timer` instead of comparing with last frame's second) |

To use them, replace each `Script` component with the component in the
table (same object; `params` become the component's fields: `walk_seconds`,
`strength`, `animator_object` = "Fox"...).

## Gaps

Where the Rust code is longer, uglier or impossible because the engine offers
the feature to Rhai only. Paths are in `crates/scripting/src` unless named.
Each ends with the proposed Rust API.

1. **Start (Unity's `Start`).** Rhai calls `fn start()` once per object
   (`runner.rs:340`, `ScriptInstance.started`). Rust has no such hook: every
   script with a start needs a runtime-state component (or a marker such as
   `UiDemoStarted`), a `Without<State>` start system, and `after = start_x`
   on its update systems (8 of 12 scripts). `Added<T>` is a trap in the
   editor (game systems are skipped while editing, so `Added` misses scene
   objects on the second Play) and `On<Add, T>` fires while editing.
   *Proposal:* the engine triggers an entity event `Started` (or `On<Start, T>`
   per game component) for every game component present when Play begins,
   after a scene switch, and when one is added while playing; or a
   `#[system(Start)]` schedule that runs with `Query<.., Starting>` once per
   object. Document the `Added` trap in GAME_CODE.md either way.
2. **`play_time()`** (`api.rs:399`, `runner.rs:191`). No "seconds since Play
   started" for Rust: `Time::elapsed_secs` also counts editing time.
   material_pulse keeps its own age. *Proposal:* a `PlayTime` resource (or
   `Time<Play>`) reset when Play starts and at a scene switch.
3. **Find objects by name: `find`, `find_all`, `child`** (`api.rs:889`,
   `api.rs:916`, `api.rs:774`). Rust iterates `Query<(Entity, &Name)>` each
   time (gameplay_demo, player, ui_demo, launcher, material_pulse,
   character_animator). Lost on the way: `find` takes the object nearest the
   top of the hierarchy, `find_all` skips prefab instance wrappers
   (`!d.instance_wrapper`, so Rust may count a prefab instance twice), `child`
   takes `"A/B"` paths. *Proposal:* a `SceneObjects` `SystemParam` with
   `find(name)`, `find_all(prefix)`, `child(root, "A/B")` on the same rules,
   exported in the prelude.
4. **Object references in components.** Scripts name objects with text; a
   Rust component can only do the same (`String` with
   `#[reflect(@AssetField::Object)]`, as `CharacterAnimator.animator_object`)
   because an `Entity` field has no `Default` and it is unverified whether an
   `Option<Entity>` field shows as an object field and is saved / remapped.
   *Proposal:* an `ObjectRef` type (`Option<Entity>` underneath, `Default`,
   object field in the Inspector, saved in scenes, remapped on Stop and
   instantiate), with `ObjectRef<T>` checking the target has `T`.
5. **Animator: `anim_set_float` / `anim_set_bool` / `anim_trigger` /
   `anim_state`** (`animator.rs:286`, `:305`, `:319`). Rust writes
   `AnimatorRequest { entity, command: AnimatorCommand::Set { parameter:
   String, value: AnimatorValue } }` (both animator scripts carry a `set`
   helper for it) and reads `AnimatorLive.state`. The Animator runs
   `.after(editor_scripting::RunScripts)` (`crates/gameplay/src/animator.rs:394`),
   a set Rust can't name (the `engine` crate doesn't export
   `editor_scripting`), so a request written after `run_animators` waits a
   frame. A wrong parameter name is a warning from the Animator later
   (Rhai: an error at the call naming the parameters). *Proposal:* an
   `Animators` `SystemParam` (`set_float(e, "Speed", v)`, `set_bool`,
   `trigger`, `play`, `state(e)`), and a public
   `AnimatorSystems::ApplyRequests` set for `#[system(Update, before = ..)]`.
6. **Collisions and triggers: `on_collision` / `on_trigger` / `_exit`**
   (`physics.rs:998` `collect_collisions`, `runner.rs:350`). Rust observes
   avian's `CollisionStart`, works out itself which side is "me"
   (`collider1`), maps colliders to bodies (`body2.unwrap_or(collider2)`) and
   tells triggers from collisions by looking for avian's `Sensor` on either
   collider (launcher, trigger_zone). *Proposal:* engine entity events
   targeted at the body and at the collider, `CollisionEnter` /
   `CollisionExit` / `TriggerEnter` / `TriggerExit { other, other_collider }`
   (Unity's names), so a script writes `#[observer] fn f(hit: On<TriggerEnter>, ..)`.
7. **Physics is ready** (launcher waits 0.25 s, as the Rhai script did).
   Colliders join the query tree with the first physics step; there is no
   signal for it (`PhysicsColliderApplied` is added before that step).
   *Proposal:* a `PhysicsReady` message / event once the first step after
   Play (or after a body's colliders were built) has run.
8. **Forces: `apply_impulse`, `apply_force`, `velocity`,
   `angular_velocity`** (`physics.rs:317`, `:323`, applied in `apply` at
   `physics.rs:906`). Rust uses avian's `Forces` query data, which needs
   three imports by path (`Forces`, `ReadRigidBodyForces`,
   `WriteRigidBodyForces`) and matches a body only once avian's components
   exist (a frame after Play). Unity's `AddForce(.., ForceMode)` family
   (`editor_physics::push_body`, `crates/physics/src/body.rs`) takes a
   `&mut World`, so a normal system can't use it. On a CharacterController3d
   Rhai's `apply_impulse` becomes `CharacterState::add_impulse` (fine in
   Rust already). *Proposal:* export `Forces` and the two traits in the
   prelude; a `Commands` extension `commands.entity(e).push(BodyPush::..)`
   (queued `push_body`), or a `BodyPushes` `SystemParam`.
9. **`mouse_ray()` / `screen_ray` / `world_to_screen` / `mouse_position`**
   (`api.rs:505`, `lib.rs:381`; the camera is chosen in `runner.rs:10`
   `screen_snapshot`: primary `GameCamera`, then active, then order). Rust
   repeats that choice and `viewport_to_world` (click_push `mouse_ray`, 8
   lines). *Proposal:* a `GameScreen` `SystemParam`: `camera()`,
   `mouse_ray()`, `screen_ray(p)`, `world_to_screen(p)`, `cursor()`, `size()`.
10. **UI event lists calling script functions** (`crates/game_ui/src/events.rs:121`
    writes `UiCall`; `crates/game_plugins/src/lib.rs:76` turns it into a
    `ScriptCall`). Rust reads `UiCall` and matches the function name as a
    string (ui_demo). The Inspector's function picker
    (`AssetField::ScriptFunction`) lists the Rhai script's functions, so a
    Rust project can't pick its own in the Inspector, and a typo is only a
    runtime warning. *Proposal:* `#[ui_callback] fn start_game(..)` that
    registers the name (inventory, like `#[system]`) so the picker lists it
    and the call reaches that function with the control's value typed; and
    typed entity events on the control itself (`On<UiClicked>`,
    `On<UiValueChanged>`) for code that wires controls without lists.
11. **`set_fullscreen`** (`api.rs:492`, applied `runner.rs:604` on the real
    window). In the editor the Rhai call maximizes the Game view; Rust code
    sees the game's own window, whose `mode` the editor ignores with a
    warning (docs/GAME_CODE.md). *Proposal:* the editor treats a game's
    `WindowMode` change as `set_fullscreen` (maximize the Game view, Stop
    restores), or a `FullscreenRequest` message both runtimes honour.
12. **`set_text` / `set_bar` / `play_sound` / `emit("burst")`**
    (`api.rs:982`-`1003` → `ScriptEvent`, handled in
    `crates/gameplay/src/hud/mod.rs:398`, `audio.rs:308`, `particles.rs:250`).
    Rust finds the `HudText` by name itself (gameplay_demo `set_text`),
    builds the one-shot sound's bundle by hand (`AudioPlayer`,
    `PlaybackSettings::DESPAWN`, `OneShotSound`, copied from `audio.rs:317`)
    and writes `ParticleControl`. *Proposal:*
    `engine::gameplay::play_sound(&mut commands, handle, volume)` beside
    `play_clip_at_point`; HUD access through the `SceneObjects` of gap 3.
13. **`reload_scene` / `load_scene(index)`** (`api.rs:1101`). Rust:
    `let current = switch.current.clone(); switch.request(&current);`.
    Loading by Build Settings index has no Rust helper
    (`GameSettings.scenes_in_build`). *Proposal:* `SceneSwitch::reload()`,
    `SceneSwitch::load_index(i)`; `SceneSwitch` in the prelude.
14. **Audio Mixer: `mixer_set` / `mixer_clear` / `mixer_transition`**
    (`mixer.rs:60`-`102`). Rust writes `MixerRequest { mixer: None, action:
    MixerAction::.. }`; an unknown parameter or snapshot is not reported
    (Rhai: `known_param`, `mixer.rs:50`, errors). *Proposal:* a `Mixer`
    `SystemParam` with `set(name, db)`, `clear(name)`, `transition_to(snapshot,
    seconds)` returning `Result`, and `get(name)`.
15. **Input by name** (`api.rs:410`-`460`, actions `api.rs:1146`). Keys are
    fine in Rust (`ButtonInput<KeyCode>`), but `axis("A", "D")` has no
    counterpart (player and launcher each carry a 3-line `axis`), and
    `InputActions::just_pressed("Jump")` returns false for an unknown name
    where Rhai errors naming the project's actions. *Proposal:* warn once on
    an unknown action name; `InputActions::axis(neg_key, pos_key)` or a
    plain `engine::input::axis(&keys, KeyCode::KeyA, KeyCode::KeyD)`.
16. **Messages between scripts: `send` / `broadcast` / `on_message`**
    (`api.rs:865`, delivered `runner.rs:333`). Not a gap: a typed
    `#[derive(EntityEvent)]` plus an `#[observer]` (material_pulse) is
    better than a map. But a buffered `Message` would need
    `app.add_message::<T>()` in `lib.rs`'s `plugin`: *proposal:* a
    `#[message]` attribute that registers it like `#[system]` does.
17. **Generic component access `get` / `set` / `add` / `has_component`**
    (`api.rs:804`-`835`). Not a gap: Rust uses the types (`Option<&mut
    MaterialSpec>`, `Has<Rotator>`, `commands.insert`).
18. **Timers `after` / `every` / `cancel`** (`api.rs:465`-`490`,
    `runner.rs:387`). Not a gap: a Bevy `Timer` in the runtime state, ticked
    by the system (click_push `Flashing`, gameplay_demo `clock`).

### What the prelude should export

Every one of these was imported by path, most by several scripts:

- `engine::runtime::{MaterialSpec, Rotator, GameCamera}`
- `engine::runtime::animator::{AnimatorRequest, AnimatorCommand, AnimatorValue, AnimatorLive, AnimationEventFired}` (better: gap 5's `Animators`)
- `engine::avian3d::prelude::{Forces, ReadRigidBodyForces, WriteRigidBodyForces, LinearVelocity, CollisionStart, Sensor}` (better: gap 6's events)
- `engine::gameplay::{HudText, OneShotSound, ParticleControl, ParticleAction, ParticleSystem}`
- `engine::runtime::property_clip::{PropertyClipRequest, PropertyClipCommand}`
- `engine::runtime::scene_switch::SceneSwitch`, `engine::runtime::audio_mixer::{MixerRequest, MixerAction}`
- `engine::ui::{UiCall, UiValue, UiText}`
- `bevy::window::PrimaryWindow` (Bevy's prelude lacks it; gap 9 would hide it)
