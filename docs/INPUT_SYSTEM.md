# Input system (roadmap M2): design

Unity's Input System for editor projects: named **actions** (Move, Look,
Jump, Fire…) bound to keys, mouse and gamepad, edited in Project Settings ▸
Input, read by scripts and by the game's code by name. A script asks
"is Jump pressed?" instead of "is Space or the gamepad's A pressed?", so
rebinding and gamepads need no script changes.

Status: phases 1–4 done (runtime, scripts, the Project Settings ▸ Input page
with Listen and live values, rebinding), then interactions, the wheel as a
button and per-direction presses (session 6). Raw
keys and the mouse (`key_pressed`, `mouse_delta`, `mouse_ray`…) stay for
quick scripts.

## What is saved

Project-wide, in `project.ron`'s `input` section (like Unity's input
actions asset that a project uses), shown in Project Settings ▸ Input:

```ron
input: (
    actions: [
        (name: "Move", kind: Vector2, bindings: [
            Composite2d(up: "KeyW", down: "KeyS", left: "KeyA", right: "KeyD"),
            Composite2d(up: "ArrowUp", down: "ArrowDown", left: "ArrowLeft", right: "ArrowRight"),
            GamepadStick(Left),
        ]),
        (name: "Look", kind: Vector2, bindings: [MouseDelta, GamepadStick(Right)]),
        (name: "Jump", kind: Button, bindings: [Key("Space"), GamepadButton(South)]),
        (name: "Attack", kind: Button, bindings: [MouseButton(Left), GamepadButton(RightTrigger2)]),
    ],
    dead_zone: 0.15,
),
```

| Kind | Value | Unity |
|---|---|---|
| `Button` | pressed / just pressed / just released, value 0 or 1 | Button |
| `Axis` | -1..1 (`Axis1d(negative, positive)` keys, a gamepad axis, a trigger) | Value (float) |
| `Vector2` | x, y in -1..1 (`Composite2d` keys normalised, sticks with a dead zone, mouse delta in pixels) | Value (Vector2) |

Bindings: `Key`, `MouseButton`, `GamepadButton`, `GamepadAxis`, `Axis1d` (two keys),
`Composite2d` (four keys), `GamepadStick` (`Left`, `Right`, `DPad`), `MouseDelta`, `MouseScroll`
(the wheel as a value: a Vector2 gets x and y, an Axis the y, like Unity's `<Mouse>/scroll/y`) and
`MouseWheel(Up | Down | Left | Right)`: one way of the wheel as a **button** (Unity's
`<Mouse>/scroll/up`), pressed on a frame the wheel turns at least half a line that way, so
`NextWeapon` can be `[Key(KeyQ), MouseWheel(Down)]`. Players can rebind a key or mouse button to
the wheel too.

## Interactions (Unity's Input System Interactions)

An action can have **interactions**: they decide when it is *started*, *performed* and
*canceled*, Unity's three phases. `pressed` / `just_pressed` / `just_released` don't change
(they follow the press point as before); the phases are new:

| Interaction | Parameters (Unity's defaults) | Started | Performed | Canceled |
|---|---|---|---|---|
| (none: Default) | | pressed (a value: leaves 0) | pressed (a value: every change) | let go (back to 0) |
| `Press` | `press_point` 0.5, `behavior` PressOnly / ReleaseOnly / PressAndRelease | pressed | pressed / let go / both | let go (PressOnly) |
| `Hold` | `duration` 0.4 s, `press_point` | pressed | held for `duration` (stays performed while held) | let go (early, or after it performed) |
| `Tap` | `duration` 0.2 s, `press_point` | pressed | let go within `duration` | held longer than `duration` |
| `SlowTap` | `duration` 0.5 s, `press_point` | pressed | let go after at least `duration` | let go earlier |
| `MultiTap` | `tap_count` 2, `tap_time` 0.2 s, `tap_delay` 0.75 s, `press_point`, `hold_last_tap` false | first press | the last tap's release (`hold_last_tap`: its press, kept while held) | a tap held too long, the next too late |

`hold_last_tap` is ours, not Unity's: a double-tap-and-hold (double-tap W and keep it held to
sprint). A press point is how far a control must go to count (keys are 1, triggers and sticks in
between). A tap that runs out of time while still held waits for the release before it can start
again.

- **On the action** (`interactions: [...]`): they read every binding without its own, in order.
- **On a binding** (`binding_interactions: [(binding: 1, interactions: [...])]`): they read that
  binding only, instead of the action's (Unity's interactions on a binding). The arena game's
  Sprint is Shift (no interaction: performed on the press) or W with a Multi Tap.
- **Several on one action**: performed when any performs (`performed_by` names the first one, like
  Unity's `context.interaction`), started when one starts while the action was waiting, canceled
  when one cancels, none performed and none is still going. So `Tap` + `Hold` on one action tells
  a click (performed by Tap on the release) from a held press (performed by Hold at its time, while
  still held; canceled on the release).

```ron
(name: "Sprint", kind: Button, bindings: [Key(ShiftLeft), Key(KeyW)],
 binding_interactions: [(binding: 1, interactions: [MultiTap(tap_count: 2, tap_time: 0.25, tap_delay: 0.3, hold_last_tap: true)])]),
(name: "Slash", kind: Button, bindings: [MouseButton(Left)],
 interactions: [Tap(duration: 0.2), Hold(duration: 0.2)]),
(name: "NextWeapon", kind: Button, bindings: [Key(KeyQ), MouseWheel(Down)]),
```

Missing parameters take Unity's defaults (`{"Hold": {}}` through the API is a 0.4 s hold). Times are real seconds (they
run while the game is paused or slowed, as Unity's input does). Each running interaction is one
explicit state machine (`input_actions::interactions::InteractionProgress`: Waiting, Pressed,
TapDown, TapUp, PerformedHeld, AwaitRelease) moved by one function (`interactions::step`) from
the control's actuation and the time each frame; `interactions::resolve` combines an action's.
Both are pure and unit-tested over (time, pressed) samples. A release that comes on the same frame
as a hold's time is seen the frame after (performed, then canceled).

## Per-direction presses

A Vector2 (or Axis) action also reports each of its directions: `direction_pressed`,
`direction_just_pressed`, `direction_just_released` with `Up`, `Down`, `Left`, `Right` (an Axis:
Left is negative, Right positive). A composite's keys count one by one (W and S both held: Up and
Down pressed though the value's y is 0), a stick or axis past half way that side, the wheel. So a
game tells "A just pressed" from Move while W stays held: the arena game's dodge is A or D pressed
just after Space.

A project without an `input` section gets Unity's default "Player" actions:
Move, Look, Zoom (a Vector2 whose y is the mouse wheel or the D-pad's up /
down; the `ThirdPersonCamera` zooms with it), Attack, Jump, Interact,
Crouch, Sprint, Previous, Next, then the
UI ones UI navigation reads: Navigate (WASD, arrows, the left stick, the
D-pad as `GamepadStick(DPad)`), Submit (the gamepad's South button; Enter
and Space press a focused control by themselves, so Submit doesn't list
them or they would press twice) and Cancel (Esc, the gamepad's East
button). A project.ron written before these existed lists its own actions:
add them with Project Settings ▸ Input ▸ + Action, or Reset to Defaults.
The Game view bar's **Visualize** toggle draws where Navigate moves the
focus from each control (Unity's Navigation ▸ Visualize; the same function
the navigation uses, see UI_SYSTEM.md).

## Runtime (editor_runtime, so the built game behaves the same)

- `InputActions` resource, filled in `PreUpdate` after Bevy's input
  systems from the keyboard, mouse and gamepads (Bevy's gilrs) and the
  bindings: per action `pressed`, `just_pressed`, `just_released`, `value`,
  `vector`, and which device last drove it.
- In the editor the game's input passes the Game view focus first (as raw
  keys do now), so actions are idle while the editor has the keyboard.
- Bindings change only when project.ron does (the settings adoption the
  editor already does), not per frame.

## Scripts and game code

- Rhai: `action_pressed("Jump")`, `action_just_pressed("Jump")`,
  `action_just_released("Jump")`, `action_value("Throttle")`,
  `action_vector("Move")` (a vec3 with z = 0). An unknown name is an error
  naming the defined actions.
- Interactions: `action_started("Sprint")`, `action_performed("Sprint")`,
  `action_canceled("Sprint")` (this frame), `action_phase("Charge")` ("Waiting", "Started",
  "Performed"), `action_performed_by("Slash")` ("Tap", "Hold", "Press", "SlowTap", "MultiTap",
  "Default", or "" when it didn't perform).
- Directions: `action_direction_pressed("Move", "left")`,
  `action_direction_just_pressed("Move", "left")`, `action_direction_just_released(...)`
  ("up", "down", "left", "right"; an Axis's "negative", "positive").
- Rust game code: `Res<InputActions>` with the same methods (`performed`, `started`, `canceled`,
  `phase`, `performed_by`, `direction_pressed(name, InputDirection::Left)`, ...).
  See "From Rust" below.
- Rebinding while playing (Unity's interactive rebinding and binding
  overrides): `start_rebind("Jump", 0)` waits for the next key or mouse
  button (for a gamepad binding: gamepad button; Escape cancels) and binds
  it instead; `start_rebind("Move", 0, "up")` changes one key of a
  composite (parts up / down / left / right, negative / positive).
  `is_rebinding()`, `cancel_rebind()`, `binding_name("Jump", 0)` ("Space",
  "W/A/S/D", "Left Mouse", "Gamepad South"), `binding_count`,
  `reset_binding("Jump", 0)`, `reset_bindings()`. Sticks, axes and mouse
  movement aren't rebound.
- The project's bindings never change: the player's overrides sit on top,
  are kept in the player prefs (`input.binding_overrides`) and applied
  when Play starts (a built game: at start); Stop goes back to the
  project's (what Project Settings shows). While a rebind waits its action
  reads nothing, and the press that ends it starts no action.
- Rust: `InputActions::start_rebind`, `override_binding`, `reset_binding`,
  `reset_all`, `project_settings()` (without overrides); the
  `ActionRebound` message says when a rebind finished or was cancelled.

### From Rust

`Res<InputActions>` reads actions by name. A name the project doesn't have
(a typo, an action renamed in Project Settings ▸ Input) is an error naming
the project's actions, once per name, and the query answers as for an idle
action (false, 0). For an action that is optional, `get(name)` (an
`Option`, never reported) and `has(name)`. Raw keys stay Bevy's
`ButtonInput<KeyCode>`; `axis(negative, positive)` (the `ButtonInputAxis`
trait, in the prelude) gives -1, 0 or +1 like the Rhai `axis("A", "D")`.

```rust
use engine::prelude::*;

#[system(Update)]
fn walk(actions: Res<InputActions>, keys: Res<ButtonInput<KeyCode>>, mut players: Query<&mut Transform, With<Player>>, time: Res<Time>) {
    let turn = keys.axis(KeyCode::KeyQ, KeyCode::KeyE);          // raw keys
    let step = actions.vector("Move") * time.delta_secs();       // the action: every binding and the stick
    for mut t in &mut players {
        t.rotate_y(-turn * time.delta_secs());
        t.translation += Vec3::new(step.x, 0.0, -step.y);
        if actions.just_pressed("Jump") { /* .. */ }
    }
}
```

## Editor

- Project Settings ▸ Input: the actions as a list (name, kind, bindings),
  add / remove / reorder; a binding is a picker of key / mouse / gamepad
  controls, with "Listen" to take the next key or button pressed.
- Each action's **Interactions** list under its bindings ("+ Interaction": Press, Hold, Tap,
  Slow Tap, Multi Tap, with Unity's parameter names: Hold Time, Max Tap Duration, Min Tap
  Duration, Tap Count, Max Tap Spacing, Press Point, Trigger Behavior); a binding's own
  interactions from its ☰ menu, listed under it.
- While playing, each action shows its live value; the Input Debugger shows each action's phase
  (hover it for its started / performed / canceled counts).
- **Window ▸ Input Debugger** (Unity's Input Debugger; opens next to the
  Inspector): whether the game has the input, the keys held, the mouse's
  buttons, position, movement and wheel, each connected gamepad (name,
  vendor / product id, sticks, D-pad, triggers, buttons), and every action's
  value with its bindings (the player's rebound ones marked). Read as the
  panel draws (`editor::input_debug`); nothing is collected while closed.
- `editor.input_actions` (list with live values, the player's overrides,
  the rebind waiting for a press, the devices as the Input Debugger shows them), `editor.player_prefs` and the settings API
  (`editor.set_project_settings {input: ...}`) for an LLM. `editor.input_actions` also gives each
  action's interactions, `phase`, `performed_by`, `directions` held and `history` (how often it
  started / performed / canceled, and by which interaction last), so a Tap, Hold or double tap
  pressed with `editor.ui_key` can be checked without catching its frame.
  `editor.set_project_settings` refuses interactions that can't work (a time or press point not
  above 0, a binding index past the bindings).

## Phases

1. Runtime: the settings data, `InputActions` with all binding kinds,
   defaults, tests (composites, dead zones, just-pressed edges).
2. Scripts: the `action_*` functions, docs, completion.
3. Editor: Project Settings ▸ Input with Listen, the live values,
   `editor.input_actions`.
4. Rebinding at runtime, the KeyboardController component reading Move /
   Jump actions instead of fixed keys.
