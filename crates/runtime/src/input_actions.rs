//! Input actions (Unity's Input System): named actions (Move, Look, Jump…)
//! bound to keys, mouse and gamepad in Project Settings ▸ Input
//! (`project.ron`'s `input`), read by name by scripts (`action_pressed`) and
//! game code ([`InputActions`]). Rebinding or adding a gamepad needs no
//! script change. Players can rebind keys and buttons while playing
//! ([`InputActions::start_rebind`], scripts' `start_rebind`): the overrides
//! are kept in the player prefs and applied over the project's bindings.
//! See `docs/INPUT_SYSTEM.md`.

use std::collections::HashMap;

use bevy::input::InputSystems;
use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::play::SimulationState;
use crate::player_prefs::{PlayerPrefs, PrefValue};
use crate::project::GameSettings;

/// What an action reports (Unity's Action Type / Control Type).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ActionKind {
    /// Pressed or not (value 0 or 1; analog controls press at half way).
    #[default]
    Button,
    /// One number, -1 to 1.
    Axis,
    /// Two numbers (x right, y up), each -1 to 1; the mouse gives pixels.
    Vector2,
}

/// One way to drive an action. Keys, buttons and axes use Bevy's names
/// (`KeyW`, `Space`, `ArrowUp`, `ShiftLeft`; `South`, `RightTrigger2`;
/// `LeftStickX`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Binding {
    Key(KeyCode),
    MouseButton(MouseButton),
    GamepadButton(GamepadButton),
    /// A stick or trigger axis, with the dead zone.
    GamepadAxis(GamepadAxis),
    /// Two keys as an axis: `negative` gives -1, `positive` 1.
    Axis1d { negative: KeyCode, positive: KeyCode },
    /// Four keys as a 2D direction (diagonals normalised): WASD, arrows.
    Composite2d { up: KeyCode, down: KeyCode, left: KeyCode, right: KeyCode },
    /// A stick as a 2D direction, with the dead zone.
    GamepadStick(Stick),
    /// The mouse's movement this frame in pixels (y up).
    MouseDelta,
    /// The mouse wheel this frame in lines (y up).
    MouseScroll,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stick {
    Left,
    Right,
    /// The D-pad as a 2D control (Unity's `<Gamepad>/dpad`).
    DPad,
}

/// A named action and what drives it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct InputAction {
    pub name: String,
    pub kind: ActionKind,
    pub bindings: Vec<Binding>,
}

impl InputAction {
    pub fn new(name: &str, kind: ActionKind, bindings: impl IntoIterator<Item = Binding>) -> Self {
        Self { name: name.into(), kind, bindings: bindings.into_iter().collect() }
    }
}

/// Project Settings ▸ Input (`project.ron`'s `input`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct InputSettings {
    pub actions: Vec<InputAction>,
    /// Stick and axis values closer to 0 than this count as 0 (the rest is
    /// rescaled to 0..1). Settings are f64 so the file shows 0.15, not
    /// 0.15000000596.
    pub dead_zone: f64,
}

/// An analog control (trigger, stick as a button) presses an action at this value.
pub const PRESS_POINT: f32 = 0.5;

impl Default for InputSettings {
    /// Unity's default project-wide actions: its "Player" map, then the UI
    /// ones UI navigation reads (Navigate, Submit, Cancel; Enter and Space
    /// press a focused control by themselves, so Submit doesn't list them).
    fn default() -> Self {
        use ActionKind::{Button, Vector2};
        use Binding as B;
        use GamepadButton as Pad;
        let wasd = B::Composite2d { up: KeyCode::KeyW, down: KeyCode::KeyS, left: KeyCode::KeyA, right: KeyCode::KeyD };
        let arrows =
            B::Composite2d { up: KeyCode::ArrowUp, down: KeyCode::ArrowDown, left: KeyCode::ArrowLeft, right: KeyCode::ArrowRight };
        let button = |name: &str, key: B, pad: Pad| InputAction::new(name, Button, [key, B::GamepadButton(pad)]);
        Self {
            actions: vec![
                InputAction::new("Move", Vector2, [wasd.clone(), arrows.clone(), B::GamepadStick(Stick::Left)]),
                InputAction::new("Look", Vector2, [B::MouseDelta, B::GamepadStick(Stick::Right)]),
                // y: the mouse wheel or the D-pad's up / down (a camera's zoom).
                InputAction::new("Zoom", Vector2, [B::MouseScroll, B::GamepadStick(Stick::DPad)]),
                button("Attack", B::MouseButton(MouseButton::Left), Pad::RightTrigger2),
                button("Jump", B::Key(KeyCode::Space), Pad::South),
                button("Interact", B::Key(KeyCode::KeyE), Pad::West),
                button("Crouch", B::Key(KeyCode::KeyC), Pad::East),
                button("Sprint", B::Key(KeyCode::ShiftLeft), Pad::LeftThumb),
                button("Previous", B::Key(KeyCode::Digit1), Pad::DPadLeft),
                button("Next", B::Key(KeyCode::Digit2), Pad::DPadRight),
                InputAction::new("Navigate", Vector2, [wasd, arrows, B::GamepadStick(Stick::Left), B::GamepadStick(Stick::DPad)]),
                InputAction::new("Submit", Button, [B::GamepadButton(Pad::South)]),
                button("Cancel", B::Key(KeyCode::Escape), Pad::East),
            ],
            dead_zone: 0.15,
        }
    }
}

/// One action's state this frame.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ActionState {
    pub name: String,
    pub kind: ActionKind,
    /// x is a Button's or Axis's value; a Vector2 uses both.
    pub value: Vec2,
    /// A Button at or past [`PRESS_POINT`]; an Axis or Vector2 that isn't 0.
    pub pressed: bool,
    /// Pressed this frame / let go this frame.
    pub just_pressed: bool,
    pub just_released: bool,
    /// The value is the mouse's movement or wheel this frame (an amount per
    /// frame), not a held control such as a key or stick (a level, which a
    /// camera turns into a rate per second). Unity's `IsCurrentDeviceMouse`
    /// in its Starter Assets.
    pub from_pointer: bool,
}

/// The project's actions, updated in `PreUpdate` (after Bevy's input, in
/// [`InputActionSystems`]). Game code reads them by name:
///
/// ```ignore
/// fn jump(actions: Res<InputActions>, ...) {
///     if actions.just_pressed("Jump") { ... }
///     let move_dir = actions.vector("Move");
/// }
/// ```
///
/// In the editor the game's input passes the Game view's focus first, so
/// actions stay idle while the editor has the keyboard.
#[derive(Resource, Debug, Clone)]
pub struct InputActions {
    /// The project's bindings (Project Settings ▸ Input).
    base: InputSettings,
    /// The player's replacements (while playing; see [`OVERRIDES_PREF`]).
    overrides: Vec<BindingOverride>,
    /// `base` with the overrides: what the actions read.
    settings: InputSettings,
    /// One per action, in the settings' order (always rebuilt with them).
    states: Vec<ActionState>,
    by_name: HashMap<String, usize>,
    rebinding: Rebinding,
}

impl Default for InputActions {
    /// Unity's default actions, until the project's settings arrive.
    fn default() -> Self {
        Self::new(InputSettings::default())
    }
}

/// Where [`InputActions`] is updated (`PreUpdate`, after `InputSystems`).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct InputActionSystems;

impl InputActions {
    pub fn new(settings: InputSettings) -> Self {
        let empty = InputSettings { actions: Vec::new(), dead_zone: 0.0 };
        let mut a = Self {
            base: empty.clone(),
            overrides: Vec::new(),
            settings: empty,
            states: Vec::new(),
            by_name: HashMap::new(),
            rebinding: Rebinding::Idle,
        };
        a.set_settings(settings);
        a
    }

    /// The project's new bindings (the player's overrides stay on top);
    /// actions that keep their name keep their state.
    pub fn set_settings(&mut self, settings: InputSettings) {
        self.base = settings;
        self.rebuild();
    }

    /// The project's bindings, without the player's overrides.
    pub fn project_settings(&self) -> &InputSettings {
        &self.base
    }

    pub fn overrides(&self) -> &[BindingOverride] {
        &self.overrides
    }

    /// Replace every override (e.g. the saved ones when Play starts).
    pub fn set_overrides(&mut self, overrides: Vec<BindingOverride>) {
        self.overrides = overrides;
        self.rebuild();
    }

    /// Bind `binding` instead of the project's at `path` (a key or mouse
    /// button for a key / mouse binding, a key for a composite's part, a
    /// gamepad button for a gamepad button).
    pub fn override_binding(&mut self, path: BindingPath, binding: Binding) -> Result<(), String> {
        let fits = matches!(
            (rebindable(&self.base, &path)?, &binding),
            (Accepts::Key, Binding::Key(_))
                | (Accepts::KeyOrMouse, Binding::Key(_) | Binding::MouseButton(_))
                | (Accepts::GamepadButton, Binding::GamepadButton(_))
        );
        if !fits {
            return Err(format!("{} can't replace '{}' binding {}", binding_label(&binding), path.action, path.index));
        }
        self.overrides.retain(|o| o.path != path);
        self.overrides.push(BindingOverride { path, binding });
        self.rebuild();
        Ok(())
    }

    /// The project's own binding again (every part of a composite). Returns
    /// whether an override went.
    pub fn reset_binding(&mut self, action: &str, index: usize) -> bool {
        let before = self.overrides.len();
        self.overrides.retain(|o| !(o.path.action == action && o.path.index == index));
        let changed = self.overrides.len() != before;
        if changed {
            self.rebuild();
        }
        changed
    }

    /// Every binding back to the project's. Returns whether any changed.
    pub fn reset_all(&mut self) -> bool {
        let changed = !self.overrides.is_empty();
        if changed {
            self.overrides.clear();
            self.rebuild();
        }
        changed
    }

    /// Wait for the next press to bind at `path` ([`Rebinding::Listening`]);
    /// [`Self::update`] finishes it and reports an [`ActionRebound`].
    pub fn start_rebind(&mut self, path: BindingPath) -> Result<(), String> {
        rebindable(&self.base, &path)?;
        self.rebinding = Rebinding::Listening(path);
        Ok(())
    }

    /// Stop waiting; the cancelled rebind's report, if one was waiting.
    pub fn cancel_rebind(&mut self) -> Option<ActionRebound> {
        match std::mem::take(&mut self.rebinding) {
            Rebinding::Listening(path) => Some(ActionRebound { path, binding: None }),
            Rebinding::Idle => None,
        }
    }

    pub fn rebinding(&self) -> &Rebinding {
        &self.rebinding
    }

    /// `base` with the overrides, and the states to match.
    fn rebuild(&mut self) {
        let mut settings = self.base.clone();
        for o in &self.overrides {
            apply_override(&mut settings, o);
        }
        let old: HashMap<String, ActionState> = self.states.drain(..).map(|s| (s.name.clone(), s)).collect();
        self.states = settings
            .actions
            .iter()
            .map(|a| ActionState {
                name: a.name.clone(),
                kind: a.kind,
                ..old.get(&a.name).filter(|s| s.kind == a.kind).cloned().unwrap_or_default()
            })
            .collect();
        self.by_name = self.states.iter().enumerate().map(|(i, s)| (s.name.clone(), i)).collect();
        self.settings = settings;
    }

    pub fn settings(&self) -> &InputSettings {
        &self.settings
    }

    /// Every action's state, in the settings' order.
    pub fn states(&self) -> &[ActionState] {
        &self.states
    }

    pub fn get(&self, name: &str) -> Option<&ActionState> {
        self.by_name.get(name).map(|&i| &self.states[i])
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.states.iter().map(|s| s.name.as_str())
    }

    pub fn pressed(&self, name: &str) -> bool {
        self.get(name).is_some_and(|s| s.pressed)
    }

    pub fn just_pressed(&self, name: &str) -> bool {
        self.get(name).is_some_and(|s| s.just_pressed)
    }

    pub fn just_released(&self, name: &str) -> bool {
        self.get(name).is_some_and(|s| s.just_released)
    }

    /// A Button's or Axis's value (a Vector2's x).
    pub fn value(&self, name: &str) -> f32 {
        self.get(name).map_or(0.0, |s| s.value.x)
    }

    /// A Vector2's value (x right, y up).
    pub fn vector(&self, name: &str) -> Vec2 {
        self.get(name).map_or(Vec2::ZERO, |s| s.value)
    }

    /// Set every action from this frame's devices; a rebind that finished
    /// this frame is returned. The action being rebound reads nothing, and
    /// the press that ends a rebind starts no action (Unity disables the
    /// action while it listens).
    pub fn update(&mut self, devices: &Devices) -> Option<ActionRebound> {
        let mut finished = None;
        if let Rebinding::Listening(path) = &self.rebinding {
            match rebindable(&self.base, path) {
                // The project's bindings changed under it.
                Err(_) => finished = Some(ActionRebound { path: path.clone(), binding: None }),
                Ok(accepts) => {
                    if let Some(binding) = first_press(devices, accepts) {
                        finished = Some(ActionRebound { path: path.clone(), binding });
                    }
                }
            }
        }
        if let Some(done) = &finished {
            self.rebinding = Rebinding::Idle;
            if let Some(b) = &done.binding
                && let Err(e) = self.override_binding(done.path.clone(), b.clone())
            {
                warn!("rebind: {e}");
            }
        }
        let listening = match &self.rebinding {
            Rebinding::Listening(p) => Some(p.action.clone()),
            Rebinding::Idle => None,
        };
        let dead_zone = self.settings.dead_zone as f32;
        for (action, state) in self.settings.actions.iter().zip(self.states.iter_mut()) {
            if listening.as_deref() == Some(action.name.as_str()) {
                state.just_pressed = false;
                state.just_released = state.pressed;
                state.pressed = false;
                state.value = Vec2::ZERO;
                state.from_pointer = false;
                continue;
            }
            let (value, from_pointer) = action_value(action, devices, dead_zone);
            let pressed = match action.kind {
                ActionKind::Button => value.x >= PRESS_POINT,
                ActionKind::Axis | ActionKind::Vector2 => value != Vec2::ZERO,
            };
            // An action is a device of its own: like Bevy's ButtonInput, its
            // edges are where its own state changes this update. (Polled:
            // sticks and triggers report levels, not events.)
            state.just_pressed = pressed && !state.pressed && finished.is_none();
            state.just_released = !pressed && state.pressed;
            state.pressed = pressed;
            state.value = value;
            state.from_pointer = from_pointer;
        }
        finished
    }
}

/// Whether `path` names a binding a player can rebind (a key, mouse or
/// gamepad button, or one key of a composite).
pub fn check_rebind(settings: &InputSettings, path: &BindingPath) -> Result<(), String> {
    rebindable(settings, path).map(|_| ())
}

/// Keep the overrides in the player prefs ([`OVERRIDES_PREF`]; none: the key goes).
pub fn store_overrides(actions: &InputActions, prefs: &mut PlayerPrefs) {
    if actions.overrides.is_empty() {
        prefs.delete(OVERRIDES_PREF);
    } else {
        match ron::to_string(&actions.overrides) {
            Ok(text) => prefs.set(OVERRIDES_PREF, PrefValue::Text(text)),
            Err(e) => error!("input overrides: {e}"),
        }
    }
}

/// The overrides kept in the player prefs (none when missing or unreadable).
pub fn saved_overrides(prefs: &PlayerPrefs) -> Vec<BindingOverride> {
    match prefs.get(OVERRIDES_PREF) {
        Some(PrefValue::Text(text)) => ron::from_str(text).unwrap_or_else(|e| {
            warn!("{OVERRIDES_PREF}: {e}; using the project's bindings");
            Vec::new()
        }),
        _ => Vec::new(),
    }
}

/// Entering Play (a built game starts there): the player's saved overrides.
fn apply_saved_overrides(mut actions: ResMut<InputActions>, prefs: Option<Res<PlayerPrefs>>) {
    let saved = prefs.map(|p| saved_overrides(&p)).unwrap_or_default();
    actions.set_overrides(saved);
}

/// Back to editing: the project's own bindings (what Project Settings shows),
/// and no rebind left waiting.
fn clear_overrides(mut actions: ResMut<InputActions>, mut rebound: MessageWriter<ActionRebound>) {
    if let Some(m) = actions.cancel_rebind() {
        rebound.write(m);
    }
    actions.set_overrides(Vec::new());
}

// ---- Rebinding (Unity's binding overrides and interactive rebinding) ----------------

/// A part of a two- or four-key binding.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Up,
    Down,
    Left,
    Right,
    Negative,
    Positive,
}

impl Part {
    pub fn parse(name: &str) -> Option<Part> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "up" => Part::Up,
            "down" => Part::Down,
            "left" => Part::Left,
            "right" => Part::Right,
            "negative" => Part::Negative,
            "positive" => Part::Positive,
            _ => return None,
        })
    }
}

/// Which binding of which action (and which key of a composite).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct BindingPath {
    pub action: String,
    pub index: usize,
    pub part: Option<Part>,
}

/// A binding the player replaced (Unity's binding override). The project's
/// own bindings stay as they are; overrides are kept in the player prefs
/// (key [`OVERRIDES_PREF`]) and applied while playing.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BindingOverride {
    pub path: BindingPath,
    pub binding: Binding,
}

/// The player prefs key holding the overrides (RON).
pub const OVERRIDES_PREF: &str = "input.binding_overrides";

/// Interactive rebinding (Unity's PerformInteractiveRebinding).
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Rebinding {
    #[default]
    Idle,
    /// Waiting for the next key / button press for this binding (Escape cancels).
    Listening(BindingPath),
}

/// A rebind finished: the new binding, or `None` when it was cancelled.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct ActionRebound {
    pub path: BindingPath,
    pub binding: Option<Binding>,
}

/// What may replace a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accepts {
    /// A key (a composite's part).
    Key,
    /// A key or a mouse button (Unity's Keyboard&Mouse scheme).
    KeyOrMouse,
    GamepadButton,
}

/// Whether `path` names a binding the player can rebind, and with what.
fn rebindable(settings: &InputSettings, path: &BindingPath) -> Result<Accepts, String> {
    let action = settings
        .actions
        .iter()
        .find(|a| a.name == path.action)
        .ok_or_else(|| format!("no input action named '{}'", path.action))?;
    let binding = action
        .bindings
        .get(path.index)
        .ok_or_else(|| format!("'{}' has {} binding(s); index {} is past them", action.name, action.bindings.len(), path.index))?;
    match (binding, path.part) {
        (Binding::Key(_) | Binding::MouseButton(_), None) => Ok(Accepts::KeyOrMouse),
        (Binding::GamepadButton(_), None) => Ok(Accepts::GamepadButton),
        (Binding::Composite2d { .. }, Some(Part::Up | Part::Down | Part::Left | Part::Right)) => Ok(Accepts::Key),
        (Binding::Axis1d { .. }, Some(Part::Negative | Part::Positive)) => Ok(Accepts::Key),
        (Binding::Composite2d { .. }, _) => Err(format!("'{}' binding {} is four keys: name the part (up, down, left, right)", action.name, path.index)),
        (Binding::Axis1d { .. }, _) => Err(format!("'{}' binding {} is two keys: name the part (negative, positive)", action.name, path.index)),
        (_, Some(_)) => Err(format!("'{}' binding {} has no parts", action.name, path.index)),
        (other, None) => Err(format!("'{}' binding {} ({}) is a stick, axis or the mouse's movement: only keys and buttons are rebound", action.name, path.index, binding_label(other))),
    }
}

/// `settings` with `o` applied (unchanged when it no longer fits).
fn apply_override(settings: &mut InputSettings, o: &BindingOverride) {
    let Some(b) = settings.actions.iter_mut().find(|a| a.name == o.path.action).and_then(|a| a.bindings.get_mut(o.path.index)) else {
        return;
    };
    match (b, o.path.part, &o.binding) {
        (Binding::Composite2d { up, down, left, right }, Some(part), Binding::Key(k)) => match part {
            Part::Up => *up = *k,
            Part::Down => *down = *k,
            Part::Left => *left = *k,
            Part::Right => *right = *k,
            Part::Negative | Part::Positive => {}
        },
        (Binding::Axis1d { negative, positive }, Some(part), Binding::Key(k)) => match part {
            Part::Negative => *negative = *k,
            Part::Positive => *positive = *k,
            _ => {}
        },
        (b @ (Binding::Key(_) | Binding::MouseButton(_)), None, new @ (Binding::Key(_) | Binding::MouseButton(_))) => *b = new.clone(),
        (b @ Binding::GamepadButton(_), None, new @ Binding::GamepadButton(_)) => *b = new.clone(),
        _ => {}
    }
}

fn key_label(k: KeyCode) -> String {
    let s = format!("{k:?}");
    s.strip_prefix("Key").or_else(|| s.strip_prefix("Digit")).map(str::to_string).unwrap_or(s)
}

/// A binding as a player reads it: "Space", "W/A/S/D", "Left Mouse", "Gamepad South".
pub fn binding_label(b: &Binding) -> String {
    match b {
        Binding::Key(k) => key_label(*k),
        Binding::MouseButton(m) => format!("{m:?} Mouse"),
        Binding::GamepadButton(g) => format!("Gamepad {g:?}"),
        Binding::GamepadAxis(a) => format!("Gamepad {a:?}"),
        Binding::Axis1d { negative, positive } => format!("{}/{}", key_label(*negative), key_label(*positive)),
        Binding::Composite2d { up, down, left, right } => {
            format!("{}/{}/{}/{}", key_label(*up), key_label(*left), key_label(*down), key_label(*right))
        }
        Binding::GamepadStick(s) => format!("Gamepad {s:?} Stick"),
        Binding::MouseDelta => "Mouse Movement".into(),
        Binding::MouseScroll => "Mouse Wheel".into(),
    }
}

/// One key of a composite as a player reads it.
pub fn part_label(b: &Binding, part: Part) -> Option<String> {
    match (b, part) {
        (Binding::Composite2d { up, .. }, Part::Up) => Some(key_label(*up)),
        (Binding::Composite2d { down, .. }, Part::Down) => Some(key_label(*down)),
        (Binding::Composite2d { left, .. }, Part::Left) => Some(key_label(*left)),
        (Binding::Composite2d { right, .. }, Part::Right) => Some(key_label(*right)),
        (Binding::Axis1d { negative, .. }, Part::Negative) => Some(key_label(*negative)),
        (Binding::Axis1d { positive, .. }, Part::Positive) => Some(key_label(*positive)),
        _ => None,
    }
}

/// The first control pressed this frame that `accepts` takes (Escape: cancel).
fn first_press(d: &Devices, accepts: Accepts) -> Option<Option<Binding>> {
    if d.keys.just_pressed(KeyCode::Escape) {
        return Some(None);
    }
    match accepts {
        Accepts::Key => d.keys.get_just_pressed().next().map(|k| Some(Binding::Key(*k))),
        Accepts::KeyOrMouse => d
            .keys
            .get_just_pressed()
            .next()
            .map(|k| Some(Binding::Key(*k)))
            .or_else(|| d.mouse.get_just_pressed().next().map(|m| Some(Binding::MouseButton(*m)))),
        Accepts::GamepadButton => {
            d.gamepads.iter().find_map(|p| p.get_just_pressed().next().copied()).map(|g| Some(Binding::GamepadButton(g)))
        }
    }
}


/// This frame's input devices, as the actions read them.
pub struct Devices<'a> {
    pub keys: &'a ButtonInput<KeyCode>,
    pub mouse: &'a ButtonInput<MouseButton>,
    /// Pixels, y down (Bevy's).
    pub mouse_motion: Vec2,
    /// Lines, y up.
    pub scroll_lines: Vec2,
    pub gamepads: Vec<&'a Gamepad>,
}

fn dead_zoned(v: f32, dead_zone: f32) -> f32 {
    let m = v.abs();
    if m <= dead_zone { 0.0 } else { v.signum() * ((m - dead_zone) / (1.0 - dead_zone).max(1e-6)).min(1.0) }
}

fn dead_zoned_2d(v: Vec2, dead_zone: f32) -> Vec2 {
    let m = v.length();
    if m <= dead_zone { Vec2::ZERO } else { v / m * ((m - dead_zone) / (1.0 - dead_zone).max(1e-6)).min(1.0) }
}

/// One binding's value: x for a single number, (x, y) for a direction.
fn binding_value(b: &Binding, d: &Devices, dead_zone: f32) -> Vec2 {
    let key = |k: KeyCode| if d.keys.pressed(k) { 1.0 } else { 0.0 };
    match b {
        Binding::Key(k) => Vec2::new(key(*k), 0.0),
        Binding::MouseButton(m) => Vec2::new(if d.mouse.pressed(*m) { 1.0 } else { 0.0 }, 0.0),
        // Triggers are analog; other buttons 0 or 1.
        Binding::GamepadButton(g) => Vec2::new(d.gamepads.iter().filter_map(|p| p.get(*g)).fold(0.0, f32::max), 0.0),
        Binding::GamepadAxis(a) => {
            let v = d.gamepads.iter().filter_map(|p| p.get(*a)).max_by(|x, y| x.abs().total_cmp(&y.abs())).unwrap_or(0.0);
            Vec2::new(dead_zoned(v, dead_zone), 0.0)
        }
        Binding::Axis1d { negative, positive } => Vec2::new(key(*positive) - key(*negative), 0.0),
        Binding::Composite2d { up, down, left, right } => {
            Vec2::new(key(*right) - key(*left), key(*up) - key(*down)).normalize_or_zero()
        }
        Binding::GamepadStick(s) => {
            let v = d
                .gamepads
                .iter()
                .map(|p| match s {
                    Stick::Left => p.left_stick(),
                    Stick::Right => p.right_stick(),
                    Stick::DPad => p.dpad(),
                })
                .max_by(|x, y| x.length_squared().total_cmp(&y.length_squared()))
                .unwrap_or(Vec2::ZERO);
            dead_zoned_2d(v, dead_zone)
        }
        Binding::MouseDelta => Vec2::new(d.mouse_motion.x, -d.mouse_motion.y),
        Binding::MouseScroll => d.scroll_lines,
    }
}

/// The strongest binding wins (Unity's default for several bindings), and
/// whether that one is the mouse's movement or wheel ([`ActionState::from_pointer`]).
fn action_value(action: &InputAction, d: &Devices, dead_zone: f32) -> (Vec2, bool) {
    let (strongest, pointer) = action
        .bindings
        .iter()
        .map(|b| (binding_value(b, d, dead_zone), matches!(b, Binding::MouseDelta | Binding::MouseScroll)))
        .max_by(|a, b| a.0.length_squared().total_cmp(&b.0.length_squared()))
        .unwrap_or((Vec2::ZERO, false));
    let value = match action.kind {
        // A direction bound to a Button or Axis action gives its x (a stick
        // or the mouse as a button gives its length).
        ActionKind::Button => Vec2::new(strongest.length().min(1.0), 0.0),
        ActionKind::Axis => Vec2::new(strongest.x, 0.0),
        ActionKind::Vector2 => strongest,
    };
    (value, pointer && strongest != Vec2::ZERO)
}

/// `PreUpdate`: take new bindings when the project's settings change, then
/// read this frame's devices.
#[allow(clippy::too_many_arguments)]
pub fn update_input_actions(
    mut actions: ResMut<InputActions>,
    settings: Option<Res<GameSettings>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    motion: Option<Res<AccumulatedMouseMotion>>,
    scroll: Option<Res<AccumulatedMouseScroll>>,
    gamepads: Query<&Gamepad>,
    mut rebound: MessageWriter<ActionRebound>,
    prefs: Option<ResMut<PlayerPrefs>>,
) {
    if let Some(s) = settings
        && s.is_changed()
    {
        actions.set_settings(s.input.clone());
    }
    let scroll_lines = scroll.map_or(Vec2::ZERO, |s| match s.unit {
        MouseScrollUnit::Line => s.delta,
        // About 20 pixels per line (Bevy's ScrollArea uses the same factor).
        MouseScrollUnit::Pixel => s.delta / MouseScrollUnit::SCROLL_UNIT_CONVERSION_FACTOR,
    });
    // (A test app without Bevy's InputPlugin has no keyboard or mouse.)
    let (no_keys, no_mouse) = (ButtonInput::default(), ButtonInput::default());
    let devices = Devices {
        keys: keys.as_deref().unwrap_or(&no_keys),
        mouse: mouse.as_deref().unwrap_or(&no_mouse),
        mouse_motion: motion.map_or(Vec2::ZERO, |m| m.delta),
        scroll_lines,
        gamepads: gamepads.iter().collect(),
    };
    if let Some(done) = actions.update(&devices) {
        if done.binding.is_some()
            && let Some(mut prefs) = prefs
        {
            store_overrides(&actions, &mut prefs);
        }
        rebound.write(done);
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<InputActions>()
        .add_message::<ActionRebound>()
        .configure_sets(PreUpdate, InputActionSystems.after(InputSystems))
        .add_systems(PreUpdate, update_input_actions.in_set(InputActionSystems))
        .add_systems(OnEnter(SimulationState::Playing), apply_saved_overrides)
        .add_systems(OnEnter(SimulationState::Editing), clear_overrides);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn devices<'a>(keys: &'a ButtonInput<KeyCode>, mouse: &'a ButtonInput<MouseButton>) -> Devices<'a> {
        Devices { keys, mouse, mouse_motion: Vec2::new(3.0, 4.0), scroll_lines: Vec2::ZERO, gamepads: Vec::new() }
    }

    #[test]
    fn keys_drive_buttons_and_composites_with_edges() {
        let mut actions = InputActions::new(InputSettings::default());
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        keys.press(KeyCode::Space);
        keys.press(KeyCode::KeyW);
        keys.press(KeyCode::KeyD);
        actions.update(&devices(&keys, &mouse));
        assert!(actions.pressed("Jump") && actions.just_pressed("Jump"));
        let m = actions.vector("Move");
        assert!((m - Vec2::splat(std::f32::consts::FRAC_1_SQRT_2)).length() < 1e-5, "diagonal normalised: {m}");
        // The mouse moved down 4 px: Look's y is up.
        assert_eq!(actions.vector("Look"), Vec2::new(3.0, -4.0));
        actions.update(&devices(&keys, &mouse));
        assert!(actions.pressed("Jump") && !actions.just_pressed("Jump"), "held");
        keys.release(KeyCode::Space);
        actions.update(&devices(&keys, &mouse));
        assert!(!actions.pressed("Jump") && actions.just_released("Jump"));
        assert!(!actions.pressed("Nope") && actions.vector("Nope") == Vec2::ZERO);
    }

    #[test]
    fn pointer_values_are_marked_per_frame() {
        let mut actions = InputActions::new(InputSettings::default());
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        keys.press(KeyCode::KeyW);
        let mut d = devices(&keys, &mouse);
        d.scroll_lines = Vec2::new(0.0, 2.0);
        actions.update(&d);
        let look = actions.get("Look").unwrap();
        assert!(look.from_pointer, "the mouse's movement is an amount per frame");
        assert!(!actions.get("Move").unwrap().from_pointer, "keys are held levels");
        assert!(actions.get("Zoom").unwrap().from_pointer && actions.vector("Zoom").y == 2.0, "the wheel zooms");
        d.mouse_motion = Vec2::ZERO;
        d.scroll_lines = Vec2::ZERO;
        actions.update(&d);
        assert!(!actions.get("Look").unwrap().from_pointer && actions.vector("Look") == Vec2::ZERO, "still: nothing");
    }

    #[test]
    fn dead_zone_cuts_and_rescales() {
        assert_eq!(dead_zoned(0.1, 0.15), 0.0);
        assert!((dead_zoned(-0.575, 0.15) + 0.5).abs() < 1e-5);
        assert_eq!(dead_zoned_2d(Vec2::new(0.1, 0.1), 0.15), Vec2::ZERO);
        assert!((dead_zoned_2d(Vec2::new(1.0, 0.0), 0.15).x - 1.0).abs() < 1e-5);
    }

    #[test]
    fn new_settings_keep_states_by_name() {
        let mut actions = InputActions::new(InputSettings::default());
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        keys.press(KeyCode::Space);
        actions.update(&devices(&keys, &mouse));
        let mut s = InputSettings::default();
        s.actions.retain(|a| a.name != "Move");
        actions.set_settings(s);
        assert!(actions.pressed("Jump") && actions.get("Move").is_none());
    }

    #[test]
    fn rebinding_takes_the_next_press_and_overrides_the_project() {
        let mut actions = InputActions::new(InputSettings::default());
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        let jump = BindingPath { action: "Jump".into(), index: 0, part: None };
        assert!(actions.start_rebind(BindingPath { action: "Move".into(), index: 0, part: None }).is_err(), "a composite needs a part");
        assert!(actions.start_rebind(BindingPath { action: "Look".into(), index: 0, part: None }).is_err(), "mouse movement isn't rebound");
        actions.start_rebind(jump.clone()).unwrap();
        keys.press(KeyCode::KeyJ);
        let done = actions.update(&devices(&keys, &mouse)).expect("finished");
        assert_eq!(done.binding, Some(Binding::Key(KeyCode::KeyJ)));
        assert!(!actions.just_pressed("Jump"), "the rebinding press starts nothing");
        assert_eq!(actions.settings().actions.iter().find(|a| a.name == "Jump").unwrap().bindings[0], Binding::Key(KeyCode::KeyJ));
        assert_eq!(actions.project_settings(), &InputSettings::default(), "the project's bindings stay");
        keys.release(KeyCode::KeyJ);
        keys.clear();
        actions.update(&devices(&keys, &mouse));
        keys.press(KeyCode::KeyJ);
        actions.update(&devices(&keys, &mouse));
        assert!(actions.just_pressed("Jump"), "J jumps now");
        // One key of WASD; Escape cancels.
        let up = BindingPath { action: "Move".into(), index: 0, part: Some(Part::Up) };
        actions.override_binding(up.clone(), Binding::Key(KeyCode::KeyI)).unwrap();
        assert_eq!(actions.settings().actions[0].bindings[0], Binding::Composite2d { up: KeyCode::KeyI, down: KeyCode::KeyS, left: KeyCode::KeyA, right: KeyCode::KeyD });
        actions.start_rebind(up).unwrap();
        keys.clear();
        keys.press(KeyCode::Escape);
        assert_eq!(actions.update(&devices(&keys, &mouse)).unwrap().binding, None);
        assert!(actions.reset_binding("Jump", 0) && actions.reset_all() && !actions.reset_all());
        assert_eq!(actions.settings(), &InputSettings::default());
        assert_eq!(binding_label(&actions.settings().actions[0].bindings[0]), "W/A/S/D");
    }

    #[test]
    fn overrides_round_trip_through_the_prefs() {
        let mut actions = InputActions::new(InputSettings::default());
        actions.override_binding(BindingPath { action: "Jump".into(), index: 1, part: None }, Binding::GamepadButton(GamepadButton::North)).unwrap();
        assert!(actions.override_binding(BindingPath { action: "Jump".into(), index: 1, part: None }, Binding::Key(KeyCode::KeyK)).is_err());
        let mut prefs = PlayerPrefs::default();
        store_overrides(&actions, &mut prefs);
        assert_eq!(saved_overrides(&prefs), actions.overrides());
        actions.reset_all();
        store_overrides(&actions, &mut prefs);
        assert!(!prefs.has(OVERRIDES_PREF));
    }

    #[test]
    fn settings_read_back_from_ron() {
        let text = ron::ser::to_string(&InputSettings::default()).unwrap();
        assert!(text.contains("Composite2d(up:KeyW"), "{text}");
        let back: InputSettings = ron::from_str(&text).unwrap();
        assert_eq!(back, InputSettings::default());
    }
}
