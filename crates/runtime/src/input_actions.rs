//! Input actions (Unity's Input System): named actions (Move, Look, Jump…)
//! bound to keys, mouse and gamepad in Project Settings ▸ Input
//! (`project.ron`'s `input`), read by name by scripts (`action_pressed`) and
//! game code ([`InputActions`]). Rebinding or adding a gamepad needs no
//! script change. See `docs/INPUT_SYSTEM.md`.

use std::collections::HashMap;

use bevy::input::InputSystems;
use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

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
    settings: InputSettings,
    /// One per action, in the settings' order (always rebuilt with them).
    states: Vec<ActionState>,
    by_name: HashMap<String, usize>,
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
        let mut a = Self { settings: InputSettings { actions: Vec::new(), dead_zone: 0.0 }, states: Vec::new(), by_name: HashMap::new() };
        a.set_settings(settings);
        a
    }

    /// New bindings; actions that keep their name keep their state.
    pub fn set_settings(&mut self, settings: InputSettings) {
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

    /// Set every action from this frame's devices.
    pub fn update(&mut self, devices: &Devices) {
        let dead_zone = self.settings.dead_zone as f32;
        for (action, state) in self.settings.actions.iter().zip(self.states.iter_mut()) {
            let value = action_value(action, devices, dead_zone);
            let pressed = match action.kind {
                ActionKind::Button => value.x >= PRESS_POINT,
                ActionKind::Axis | ActionKind::Vector2 => value != Vec2::ZERO,
            };
            // An action is a device of its own: like Bevy's ButtonInput, its
            // edges are where its own state changes this update. (Polled:
            // sticks and triggers report levels, not events.)
            state.just_pressed = pressed && !state.pressed;
            state.just_released = !pressed && state.pressed;
            state.pressed = pressed;
            state.value = value;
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

/// The strongest binding wins (Unity's default for several bindings).
fn action_value(action: &InputAction, d: &Devices, dead_zone: f32) -> Vec2 {
    let strongest = action
        .bindings
        .iter()
        .map(|b| binding_value(b, d, dead_zone))
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .unwrap_or(Vec2::ZERO);
    match action.kind {
        // A direction bound to a Button or Axis action gives its x (a stick
        // or the mouse as a button gives its length).
        ActionKind::Button => Vec2::new(strongest.length().min(1.0), 0.0),
        ActionKind::Axis => Vec2::new(strongest.x, 0.0),
        ActionKind::Vector2 => strongest,
    }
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
) {
    if let Some(s) = settings
        && s.is_changed()
        && actions.settings != s.input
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
    actions.update(&devices);
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<InputActions>()
        .configure_sets(PreUpdate, InputActionSystems.after(InputSystems))
        .add_systems(PreUpdate, update_input_actions.in_set(InputActionSystems));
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
    fn settings_read_back_from_ron() {
        let text = ron::ser::to_string(&InputSettings::default()).unwrap();
        assert!(text.contains("Composite2d(up:KeyW"), "{text}");
        let back: InputSettings = ron::from_str(&text).unwrap();
        assert_eq!(back, InputSettings::default());
    }
}
