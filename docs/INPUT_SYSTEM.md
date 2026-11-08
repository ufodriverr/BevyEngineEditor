# Input system (roadmap M2): design

Unity's Input System for editor projects: named **actions** (Move, Look,
Jump, Fire…) bound to keys, mouse and gamepad, edited in Project Settings ▸
Input, read by scripts and by the game's code by name. A script asks
"is Jump pressed?" instead of "is Space or the gamepad's A pressed?", so
rebinding and gamepads need no script changes.

Status: phases 1–3 done (runtime, scripts, the Project Settings ▸ Input page
with Listen and live values); `editor.input_actions` and phase 4 to do. Raw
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
- Rust game code: `Res<InputActions>` with the same methods.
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

## Editor

- Project Settings ▸ Input: the actions as a list (name, kind, bindings),
  add / remove / reorder; a binding is a picker of key / mouse / gamepad
  controls, with "Listen" to take the next key or button pressed.
- While playing, each action shows its live value.
- **Window ▸ Input Debugger** (Unity's Input Debugger; opens next to the
  Inspector): whether the game has the input, the keys held, the mouse's
  buttons, position, movement and wheel, each connected gamepad (name,
  vendor / product id, sticks, D-pad, triggers, buttons), and every action's
  value with its bindings (the player's rebound ones marked). Read as the
  panel draws (`editor::input_debug`); nothing is collected while closed.
- `editor.input_actions` (list with live values, the player's overrides,
  the rebind waiting for a press, the devices as the Input Debugger shows them), `editor.player_prefs` and the settings API
  (`editor.set_project_settings {input: ...}`) for an LLM.

## Phases

1. Runtime: the settings data, `InputActions` with all binding kinds,
   defaults, tests (composites, dead zones, just-pressed edges).
2. Scripts: the `action_*` functions, docs, completion.
3. Editor: Project Settings ▸ Input with Listen, the live values,
   `editor.input_actions`.
4. Rebinding at runtime, the KeyboardController component reading Move /
   Jump actions instead of fixed keys.
