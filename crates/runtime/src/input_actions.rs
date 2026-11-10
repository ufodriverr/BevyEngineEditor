//! Input actions (Unity's Input System): named actions (Move, Look, Jump…)
//! bound to keys, mouse and gamepad in Project Settings ▸ Input
//! (`project.ron`'s `input`), read by name by scripts (`action_pressed`) and
//! game code ([`InputActions`]). Rebinding or adding a gamepad needs no
//! script change. Players can rebind keys and buttons while playing
//! ([`InputActions::start_rebind`], scripts' `start_rebind`): the overrides
//! are kept in the player prefs and applied over the project's bindings.
//! Interactions (Press, Hold, Tap, Slow Tap, Multi Tap) on an action or a
//! binding give its Started / Performed / Canceled phases ([`interactions`]);
//! a Vector2 or Axis action also reports each direction's own press
//! ([`InputActions::direction_just_pressed`]).
//! See `docs/INPUT_SYSTEM.md`.

pub mod interactions;

use std::collections::HashMap;

use bevy::input::InputSystems;
use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::play::SimulationState;
use crate::player_prefs::{PlayerPrefs, PrefValue};
use crate::project::GameSettings;

pub use interactions::{ActionPhase, InputInteraction, InteractionKind, PressBehavior};
use interactions::{InteractionProgress, PhaseFrame};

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
    /// The mouse wheel this frame in lines (y up). An Axis action reads its
    /// y (Unity's `<Mouse>/scroll/y`).
    MouseScroll,
    /// One way of the mouse wheel as a button (Unity's `<Mouse>/scroll/up`,
    /// `scroll/down`): pressed on a frame the wheel turns at least half a
    /// line that way, e.g. the next weapon.
    MouseWheel(InputDirection),
}

/// One of four directions: a Vector2 action's per-direction presses, a mouse
/// wheel button. On an Axis action Left is its negative side, Right its positive.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputDirection {
    Up,
    Down,
    Left,
    Right,
}

impl InputDirection {
    pub const ALL: [InputDirection; 4] = [InputDirection::Up, InputDirection::Down, InputDirection::Left, InputDirection::Right];

    pub fn index(self) -> usize {
        self as usize
    }

    /// "up", "down", "left", "right" (an Axis's "negative" / "positive" are
    /// left / right); any case.
    pub fn parse(name: &str) -> Option<InputDirection> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "up" => InputDirection::Up,
            "down" => InputDirection::Down,
            "left" | "negative" => InputDirection::Left,
            "right" | "positive" => InputDirection::Right,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            InputDirection::Up => "Up",
            InputDirection::Down => "Down",
            InputDirection::Left => "Left",
            InputDirection::Right => "Right",
        }
    }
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
    /// The action's interactions (Unity's Interactions on an action), in
    /// order: they read every binding that has none of its own. None: the
    /// default interaction (a Button performs when pressed).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interactions: Vec<InputInteraction>,
    /// Interactions on single bindings (Unity's Interactions on a binding):
    /// they read only that binding, instead of the action's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binding_interactions: Vec<BindingInteractions>,
}

/// The interactions of one binding (by its index in the action's bindings).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BindingInteractions {
    pub binding: usize,
    pub interactions: Vec<InputInteraction>,
}

impl InputAction {
    pub fn new(name: &str, kind: ActionKind, bindings: impl IntoIterator<Item = Binding>) -> Self {
        Self { name: name.into(), kind, bindings: bindings.into_iter().collect(), interactions: Vec::new(), binding_interactions: Vec::new() }
    }

    /// With these interactions on the action.
    pub fn with_interactions(mut self, interactions: impl IntoIterator<Item = InputInteraction>) -> Self {
        self.interactions = interactions.into_iter().collect();
        self
    }

    /// Binding `index`'s own interactions (empty: it uses the action's).
    pub fn own_interactions(&self, index: usize) -> &[InputInteraction] {
        self.binding_interactions.iter().find(|b| b.binding == index).map(|b| b.interactions.as_slice()).unwrap_or(&[])
    }

    /// Give binding `index` its own interactions (empty: the action's again).
    pub fn set_own_interactions(&mut self, index: usize, interactions: Vec<InputInteraction>) {
        self.binding_interactions.retain(|b| b.binding != index);
        if !interactions.is_empty() {
            self.binding_interactions.push(BindingInteractions { binding: index, interactions });
            self.binding_interactions.sort_by_key(|b| b.binding);
        }
    }

    /// Remove binding `index` and its own interactions (the later bindings'
    /// interactions move with their bindings).
    pub fn remove_binding(&mut self, index: usize) {
        if index >= self.bindings.len() {
            return;
        }
        self.bindings.remove(index);
        self.binding_interactions.retain(|b| b.binding != index);
        for b in &mut self.binding_interactions {
            if b.binding > index {
                b.binding -= 1;
            }
        }
    }

    /// Whether binding `index` has interactions of its own.
    fn has_own(&self, index: usize) -> bool {
        !self.own_interactions(index).is_empty()
    }

    /// Why the interactions can't work, if they can't (a parameter out of
    /// range, a binding index past the bindings, a binding listed twice).
    pub fn check(&self) -> Result<(), String> {
        let name = &self.name;
        for i in &self.interactions {
            i.check().map_err(|e| format!("'{name}': {e}"))?;
        }
        let mut seen = std::collections::HashSet::new();
        for b in &self.binding_interactions {
            if b.binding >= self.bindings.len() {
                return Err(format!("'{name}': binding_interactions names binding {}, but it has {} binding(s)", b.binding, self.bindings.len()));
            }
            if !seen.insert(b.binding) {
                return Err(format!("'{name}': binding {} is listed twice in binding_interactions", b.binding));
            }
            for i in &b.interactions {
                i.check().map_err(|e| format!("'{name}' binding {}: {e}", b.binding))?;
            }
        }
        Ok(())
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
    /// The phase its interactions are in (Unity's `InputAction.phase`).
    pub phase: ActionPhase,
    /// This frame: an interaction started / performed / canceled (Unity's
    /// `started`, `performed`, `canceled` callbacks; `WasPerformedThisFrame`).
    pub started: bool,
    pub performed: bool,
    pub canceled: bool,
    /// The interaction that performed this frame (Unity's `context.interaction`):
    /// tells a Tap from a Hold on one action.
    pub performed_by: Option<InteractionKind>,
    /// A Vector2's or Axis's directions: which of its keys / stick sides are
    /// pressed, and which went down or up this frame ("A just pressed" out of
    /// Move). Indexed by [`InputDirection::index`].
    pub directions: DirectionStates,
    /// How often it started / performed / canceled so far, for checking a
    /// game's controls from outside (`editor.input_actions`) without
    /// catching the one frame.
    pub history: PhaseHistory,
}

/// A Vector2's or Axis's four directions this frame (see [`ActionState::directions`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DirectionStates {
    pub pressed: [bool; 4],
    pub just_pressed: [bool; 4],
    pub just_released: [bool; 4],
}

impl DirectionStates {
    /// The directions pressed now, with their edges against these (the
    /// action's own state, like its `just_pressed`). `hold_new`: a press
    /// this frame doesn't count as just pressed (the press that ended a rebind).
    fn next(self, now: [bool; 4], hold_new: bool) -> DirectionStates {
        let mut out = DirectionStates { pressed: now, ..DirectionStates::default() };
        for i in 0..4 {
            out.just_pressed[i] = now[i] && !self.pressed[i] && !hold_new;
            out.just_released[i] = !now[i] && self.pressed[i];
        }
        out
    }
}

/// Counts of an action's phase events (see [`ActionState::history`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize)]
pub struct PhaseHistory {
    pub started: u32,
    pub performed: u32,
    pub canceled: u32,
    /// The interaction that performed it last.
    pub last_performed_by: Option<InteractionKind>,
}

impl ActionState {
    /// This frame's phase change from its interactions.
    fn take_frame(&mut self, f: PhaseFrame) {
        self.phase = f.phase;
        self.started = f.started;
        self.performed = f.performed;
        self.canceled = f.canceled;
        self.performed_by = f.performed_by;
        let h = &mut self.history;
        h.started = h.started.wrapping_add(f.started as u32);
        h.performed = h.performed.wrapping_add(f.performed as u32);
        h.canceled = h.canceled.wrapping_add(f.canceled as u32);
        if f.performed_by.is_some() {
            h.last_performed_by = f.performed_by;
        }
    }
}

/// One interaction running on an action.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slot {
    rule: SlotRule,
    /// The binding it reads (a binding's own interaction), or `None`: the
    /// action's bindings without interactions of their own.
    binding: Option<usize>,
    progress: InteractionProgress,
    /// What it read on the frame before (the default interaction of an Axis
    /// or Vector2 performs when its value changes).
    value: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SlotRule {
    /// The built-in interaction of an action or binding group without any.
    Default,
    Interaction(InputInteraction),
}

impl SlotRule {
    fn kind(&self) -> InteractionKind {
        match self {
            SlotRule::Default => InteractionKind::Default,
            SlotRule::Interaction(i) => i.kind(),
        }
    }
}

/// An action's running interactions: the action's own (or the default) on
/// the bindings without their own first, then each binding's, in binding order.
#[derive(Clone, Debug, PartialEq, Default)]
struct ActionSlots {
    kind: ActionKind,
    slots: Vec<Slot>,
    /// Per binding: it has interactions of its own (the action's skip it).
    own: Vec<bool>,
}

impl ActionSlots {
    fn new(action: &InputAction) -> ActionSlots {
        let own: Vec<bool> = (0..action.bindings.len()).map(|i| action.has_own(i)).collect();
        let slot = |rule, binding| Slot { rule, binding, progress: InteractionProgress::Waiting, value: Vec2::ZERO };
        let mut slots = Vec::new();
        if own.iter().any(|o| !o) {
            if action.interactions.is_empty() {
                slots.push(slot(SlotRule::Default, None));
            } else {
                slots.extend(action.interactions.iter().map(|i| slot(SlotRule::Interaction(*i), None)));
            }
        }
        for (b, &has) in own.iter().enumerate() {
            if has {
                slots.extend(action.own_interactions(b).iter().map(|i| slot(SlotRule::Interaction(*i), Some(b))));
            }
        }
        ActionSlots { kind: action.kind, slots, own }
    }

    /// The same interactions on the same bindings (what they got to can carry over).
    fn same_rules(&self, other: &ActionSlots) -> bool {
        self.kind == other.kind
            && self.own == other.own
            && self.slots.len() == other.slots.len()
            && self.slots.iter().zip(&other.slots).all(|(a, b)| a.rule == b.rule && a.binding == b.binding)
    }

    /// Step every interaction over this frame's binding values and combine
    /// them into the action's phase. `hold_new`: nothing starts this frame
    /// (the press that ended a rebind); a control already down then waits
    /// for its release.
    fn run(&mut self, values: &[Vec2], now: f64, before: ActionPhase, hold_new: bool) -> PhaseFrame {
        let kind = self.kind;
        let own = &self.own;
        let group = strongest(values.iter().enumerate().filter(|(i, _)| !own.get(*i).copied().unwrap_or(false)).map(|(_, v)| *v));
        let steps = self.slots.iter_mut().map(|s| {
            let v = shaped(kind, s.binding.map_or(group, |i| values.get(i).copied().unwrap_or(Vec2::ZERO)));
            let (mut p, mut e) = match &s.rule {
                SlotRule::Default => interactions::step_default(kind != ActionKind::Button, s.progress, v, s.value),
                SlotRule::Interaction(i) => interactions::step(i, s.progress, v.length(), now),
            };
            if hold_new && e.started && s.progress.phase() == ActionPhase::Waiting {
                (p, e) = (InteractionProgress::AwaitRelease, interactions::PhaseEvents::default());
            }
            s.progress = p;
            s.value = v;
            (s.rule.kind(), p, e)
        });
        interactions::resolve(before, steps)
    }

    /// Everything back to waiting (the action stops reading: a rebind listens).
    fn reset(&mut self) {
        for s in &mut self.slots {
            s.progress = InteractionProgress::Waiting;
            s.value = Vec2::ZERO;
        }
    }
}

/// The strongest of some values (Unity's default for several bindings).
fn strongest(values: impl Iterator<Item = Vec2>) -> Vec2 {
    values.max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())).unwrap_or(Vec2::ZERO)
}

/// A binding's value as an action of `kind` reads it: a Button its length
/// (0..1), an Axis its x, a Vector2 both.
fn shaped(kind: ActionKind, v: Vec2) -> Vec2 {
    match kind {
        // A direction bound to a Button gives its length (a stick or the
        // mouse as a button).
        ActionKind::Button => Vec2::new(v.length().min(1.0), 0.0),
        ActionKind::Axis => Vec2::new(v.x, 0.0),
        ActionKind::Vector2 => v,
    }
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
    /// Each action's running interactions, in the settings' order (rebuilt with them).
    slots: Vec<ActionSlots>,
    by_name: HashMap<String, usize>,
    rebinding: Rebinding,
    /// Unknown action names asked for (reported once each; see [`Self::pressed`]).
    unknown: crate::report::ReportOnce,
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
            slots: Vec::new(),
            by_name: HashMap::new(),
            rebinding: Rebinding::Idle,
            unknown: crate::report::ReportOnce::default(),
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
                | (Accepts::KeyOrMouse, Binding::Key(_) | Binding::MouseButton(_) | Binding::MouseWheel(_))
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
        let mut old_slots: HashMap<String, ActionSlots> =
            self.states.iter().map(|s| s.name.clone()).zip(std::mem::take(&mut self.slots)).collect();
        let old: HashMap<String, ActionState> = self.states.drain(..).map(|s| (s.name.clone(), s)).collect();
        let (states, slots): (Vec<ActionState>, Vec<ActionSlots>) = settings
            .actions
            .iter()
            .map(|a| {
                let mut state = ActionState {
                    name: a.name.clone(),
                    kind: a.kind,
                    ..old.get(&a.name).filter(|s| s.kind == a.kind).cloned().unwrap_or_default()
                };
                // The same interactions keep what they got to; new ones start over.
                let fresh = ActionSlots::new(a);
                let slots = match old_slots.remove(&a.name) {
                    Some(kept) if kept.same_rules(&fresh) => kept,
                    _ => {
                        state.phase = ActionPhase::Waiting;
                        fresh
                    }
                };
                (state, slots)
            })
            .unzip();
        self.states = states;
        self.slots = slots;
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

    /// An action's state by name; None (not reported) when the project has
    /// no such action: for code where an action is optional.
    pub fn get(&self, name: &str) -> Option<&ActionState> {
        self.by_name.get(name).map(|&i| &self.states[i])
    }

    /// Whether the project has an action with this name.
    pub fn has(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.states.iter().map(|s| s.name.as_str())
    }

    /// An action the named-action queries below read. A name the project
    /// doesn't have is a mistake (a typo, an action renamed in Project
    /// Settings ▸ Input): logged as an error naming the project's actions,
    /// once per name (the Rhai `action_*` functions stop with the same
    /// message); the query then answers as for an idle action.
    fn action(&self, name: &str) -> Option<&ActionState> {
        let found = self.get(name);
        if found.is_none() {
            self.unknown.error(self.unknown_action(name));
        }
        found
    }

    /// "no input action named 'Jmp'; Project Settings > Input has: Move, Jump".
    fn unknown_action(&self, name: &str) -> String {
        let names: Vec<&str> = self.names().collect();
        let has = if names.is_empty() { "no actions".to_string() } else { names.join(", ") };
        format!("no input action named '{name}'; Project Settings > Input has: {has}")
    }

    pub fn pressed(&self, name: &str) -> bool {
        self.action(name).is_some_and(|s| s.pressed)
    }

    pub fn just_pressed(&self, name: &str) -> bool {
        self.action(name).is_some_and(|s| s.just_pressed)
    }

    pub fn just_released(&self, name: &str) -> bool {
        self.action(name).is_some_and(|s| s.just_released)
    }

    /// A Button's or Axis's value (a Vector2's x).
    pub fn value(&self, name: &str) -> f32 {
        self.action(name).map_or(0.0, |s| s.value.x)
    }

    /// A Vector2's value (x right, y up).
    pub fn vector(&self, name: &str) -> Vec2 {
        self.action(name).map_or(Vec2::ZERO, |s| s.value)
    }

    /// An interaction started this frame (Unity's `started`): a press began.
    pub fn started(&self, name: &str) -> bool {
        self.action(name).is_some_and(|s| s.started)
    }

    /// An interaction performed this frame (Unity's `WasPerformedThisFrame`):
    /// the tap, the hold's time, the double tap... Without interactions, a
    /// Button performs when pressed.
    pub fn performed(&self, name: &str) -> bool {
        self.action(name).is_some_and(|s| s.performed)
    }

    /// The action's interactions gave up this frame (Unity's `canceled`): a
    /// hold let go early or after it performed, a tap held too long.
    pub fn canceled(&self, name: &str) -> bool {
        self.action(name).is_some_and(|s| s.canceled)
    }

    /// Which interaction performed this frame (a Tap or a Hold on one action).
    pub fn performed_by(&self, name: &str) -> Option<InteractionKind> {
        self.action(name).and_then(|s| s.performed_by)
    }

    /// The action's phase (Unity's `InputAction.phase`).
    pub fn phase(&self, name: &str) -> ActionPhase {
        self.action(name).map_or(ActionPhase::Waiting, |s| s.phase)
    }

    /// A Vector2's or Axis's direction is held (W of WASD, the stick past
    /// half way that side).
    pub fn direction_pressed(&self, name: &str, dir: InputDirection) -> bool {
        self.action(name).is_some_and(|s| s.directions.pressed[dir.index()])
    }

    /// A Vector2's or Axis's direction went down this frame: "A just
    /// pressed" out of Move, while W may stay held.
    pub fn direction_just_pressed(&self, name: &str, dir: InputDirection) -> bool {
        self.action(name).is_some_and(|s| s.directions.just_pressed[dir.index()])
    }

    pub fn direction_just_released(&self, name: &str, dir: InputDirection) -> bool {
        self.action(name).is_some_and(|s| s.directions.just_released[dir.index()])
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
        let hold_new = finished.is_some();
        let mut values: Vec<Vec2> = Vec::new();
        for ((action, state), slots) in self.settings.actions.iter().zip(self.states.iter_mut()).zip(self.slots.iter_mut()) {
            if listening.as_deref() == Some(action.name.as_str()) {
                state.just_pressed = false;
                state.just_released = state.pressed;
                state.pressed = false;
                state.value = Vec2::ZERO;
                state.from_pointer = false;
                state.directions = state.directions.next([false; 4], true);
                // Unity disables the action while it listens: what was going cancels.
                let was_going = state.phase != ActionPhase::Waiting;
                slots.reset();
                state.take_frame(PhaseFrame { canceled: was_going, ..PhaseFrame::default() });
                continue;
            }
            values.clear();
            values.extend(action.bindings.iter().map(|b| binding_value_for(action.kind, b, devices, dead_zone)));
            let (value, from_pointer) = action_value(action, &values);
            let pressed = match action.kind {
                ActionKind::Button => value.x >= PRESS_POINT,
                ActionKind::Axis | ActionKind::Vector2 => value != Vec2::ZERO,
            };
            // An action is a device of its own: like Bevy's ButtonInput, its
            // edges are where its own state changes this update. (Polled:
            // sticks and triggers report levels, not events.)
            state.just_pressed = pressed && !state.pressed && !hold_new;
            state.just_released = !pressed && state.pressed;
            state.pressed = pressed;
            state.value = value;
            state.from_pointer = from_pointer;
            if action.kind != ActionKind::Button {
                let mut dirs = [false; 4];
                for (b, v) in action.bindings.iter().zip(&values) {
                    for (d, on) in dirs.iter_mut().zip(binding_directions(b, *v, devices)) {
                        *d |= on;
                    }
                }
                state.directions = state.directions.next(dirs, hold_new);
            }
            let frame = slots.run(&values, devices.time, state.phase, hold_new);
            state.take_frame(frame);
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
        (Binding::Key(_) | Binding::MouseButton(_) | Binding::MouseWheel(_), None) => Ok(Accepts::KeyOrMouse),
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
        (
            b @ (Binding::Key(_) | Binding::MouseButton(_) | Binding::MouseWheel(_)),
            None,
            new @ (Binding::Key(_) | Binding::MouseButton(_) | Binding::MouseWheel(_)),
        ) => *b = new.clone(),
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
        Binding::MouseWheel(dir) => format!("Wheel {}", dir.label()),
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

/// The way the wheel turned this frame (half a line at least), up / down first.
fn wheel_turn(scroll: Vec2) -> Option<InputDirection> {
    let p = PRESS_POINT;
    [(scroll.y, InputDirection::Up), (-scroll.y, InputDirection::Down), (-scroll.x, InputDirection::Left), (scroll.x, InputDirection::Right)]
        .into_iter()
        .find(|(v, _)| *v >= p)
        .map(|(_, d)| d)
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
            .or_else(|| d.mouse.get_just_pressed().next().map(|m| Some(Binding::MouseButton(*m))))
            .or_else(|| wheel_turn(d.scroll_lines).map(|w| Some(Binding::MouseWheel(w)))),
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
    /// Seconds now (real time, like Unity's input: holds and taps time
    /// against it, also while the game is paused or slowed).
    pub time: f64,
}

fn dead_zoned(v: f32, dead_zone: f32) -> f32 {
    let m = v.abs();
    if m <= dead_zone { 0.0 } else { v.signum() * ((m - dead_zone) / (1.0 - dead_zone).max(1e-6)).min(1.0) }
}

fn dead_zoned_2d(v: Vec2, dead_zone: f32) -> Vec2 {
    let m = v.length();
    if m <= dead_zone { Vec2::ZERO } else { v / m * ((m - dead_zone) / (1.0 - dead_zone).max(1e-6)).min(1.0) }
}

/// One binding's value as an action of `kind` reads it before combining: an
/// Axis bound to the mouse wheel takes its y (Unity's `<Mouse>/scroll/y`).
fn binding_value_for(kind: ActionKind, b: &Binding, d: &Devices, dead_zone: f32) -> Vec2 {
    let v = binding_value(b, d, dead_zone);
    match (kind, b) {
        (ActionKind::Axis, Binding::MouseScroll) => Vec2::new(v.y, 0.0),
        _ => v,
    }
}

/// Which of Up, Down, Left, Right a binding holds now (its value `v` as the
/// action reads it): a composite's keys, a stick or axis past the press
/// point that way, the wheel. Buttons and the mouse's movement have none.
fn binding_directions(b: &Binding, v: Vec2, d: &Devices) -> [bool; 4] {
    let key = |k: KeyCode| d.keys.pressed(k);
    let p = PRESS_POINT;
    match b {
        Binding::Composite2d { up, down, left, right } => [key(*up), key(*down), key(*left), key(*right)],
        Binding::Axis1d { negative, positive } => [false, false, key(*negative), key(*positive)],
        Binding::MouseWheel(dir) => {
            let mut out = [false; 4];
            out[dir.index()] = v.x >= p;
            out
        }
        Binding::GamepadStick(_) | Binding::GamepadAxis(_) | Binding::MouseScroll => [v.y >= p, v.y <= -p, v.x <= -p, v.x >= p],
        Binding::Key(_) | Binding::MouseButton(_) | Binding::GamepadButton(_) | Binding::MouseDelta => [false; 4],
    }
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
        // As a button: how far the wheel turned that way this frame (lines).
        Binding::MouseWheel(dir) => {
            let s = d.scroll_lines;
            let amount = match dir {
                InputDirection::Up => s.y,
                InputDirection::Down => -s.y,
                InputDirection::Left => -s.x,
                InputDirection::Right => s.x,
            };
            Vec2::new(amount.max(0.0), 0.0)
        }
    }
}

/// The strongest binding wins (Unity's default for several bindings), and
/// whether that one is the mouse's movement or wheel ([`ActionState::from_pointer`]).
/// `values`: each binding's ([`binding_value_for`]).
fn action_value(action: &InputAction, values: &[Vec2]) -> (Vec2, bool) {
    let (strongest, pointer) = action
        .bindings
        .iter()
        .zip(values)
        .map(|(b, v)| (*v, matches!(b, Binding::MouseDelta | Binding::MouseScroll | Binding::MouseWheel(_))))
        .max_by(|a, b| a.0.length_squared().total_cmp(&b.0.length_squared()))
        .unwrap_or((Vec2::ZERO, false));
    (shaped(action.kind, strongest), pointer && strongest != Vec2::ZERO)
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
    real_time: Option<Res<Time<Real>>>,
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
        time: real_time.map_or(0.0, |t| t.elapsed_secs_f64()),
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

/// -1, 0 or +1 from two raw buttons (the Rhai `axis("A", "D")`), on any
/// `ButtonInput` (keys, mouse buttons):
///
/// ```ignore
/// fn walk(keys: Res<ButtonInput<KeyCode>>, ..) {
///     let x = keys.axis(KeyCode::KeyA, KeyCode::KeyD);   // A: -1, D: +1, both or none: 0
/// }
/// ```
///
/// (A project's Move action does the same with every binding and the stick:
/// `actions.vector("Move")`.)
pub trait ButtonInputAxis<T> {
    fn axis(&self, negative: T, positive: T) -> f32;
}

impl<T> ButtonInputAxis<T> for ButtonInput<T>
where
    T: Clone + Eq + std::hash::Hash + Send + Sync + 'static,
{
    fn axis(&self, negative: T, positive: T) -> f32 {
        f32::from(i8::from(self.pressed(positive)) - i8::from(self.pressed(negative)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_keys_make_an_axis() {
        let mut keys = ButtonInput::<KeyCode>::default();
        assert_eq!(keys.axis(KeyCode::KeyA, KeyCode::KeyD), 0.0);
        keys.press(KeyCode::KeyA);
        assert_eq!(keys.axis(KeyCode::KeyA, KeyCode::KeyD), -1.0);
        keys.press(KeyCode::KeyD);
        assert_eq!(keys.axis(KeyCode::KeyA, KeyCode::KeyD), 0.0, "both held");
        keys.release(KeyCode::KeyA);
        assert_eq!(keys.axis(KeyCode::KeyA, KeyCode::KeyD), 1.0);
    }

    #[test]
    fn an_unknown_action_is_reported_once_with_the_known_ones() {
        let actions = InputActions::new(InputSettings::default());
        assert!(!actions.just_pressed("Jmp"));
        assert!(!actions.pressed("Jmp"));
        assert_eq!(actions.vector("Mvoe"), Vec2::ZERO);
        let reported = actions.unknown.reported();
        assert_eq!(reported.len(), 2, "one per name: {reported:?}");
        assert!(reported[0].starts_with("no input action named 'Jmp'; Project Settings > Input has: "), "{reported:?}");
        assert!(reported[0].contains("Jump") && reported[0].contains("Move"), "{reported:?}");
        // Optional actions are read without a report.
        assert!(actions.get("Nope").is_none() && !actions.has("Nope"));
        assert_eq!(actions.unknown.reported().len(), 2);
    }

    fn devices<'a>(keys: &'a ButtonInput<KeyCode>, mouse: &'a ButtonInput<MouseButton>) -> Devices<'a> {
        Devices { keys, mouse, mouse_motion: Vec2::new(3.0, 4.0), scroll_lines: Vec2::ZERO, gamepads: Vec::new(), time: 0.0 }
    }

    /// The devices at `time` seconds, the mouse still.
    fn at<'a>(keys: &'a ButtonInput<KeyCode>, mouse: &'a ButtonInput<MouseButton>, time: f64) -> Devices<'a> {
        Devices { keys, mouse, mouse_motion: Vec2::ZERO, scroll_lines: Vec2::ZERO, gamepads: Vec::new(), time }
    }

    #[test]
    fn default_interaction_gives_phases_like_unity() {
        let mut actions = InputActions::new(InputSettings::default());
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        keys.press(KeyCode::Space);
        actions.update(&at(&keys, &mouse, 0.0));
        assert!(actions.started("Jump") && actions.performed("Jump") && !actions.canceled("Jump"));
        assert_eq!((actions.phase("Jump"), actions.performed_by("Jump")), (ActionPhase::Performed, Some(InteractionKind::Default)));
        actions.update(&at(&keys, &mouse, 0.1));
        assert!(!actions.started("Jump") && !actions.performed("Jump"), "held: nothing new");
        keys.release(KeyCode::Space);
        actions.update(&at(&keys, &mouse, 0.2));
        assert!(actions.canceled("Jump") && actions.phase("Jump") == ActionPhase::Waiting);
        let h = actions.get("Jump").unwrap().history;
        assert_eq!((h.started, h.performed, h.canceled, h.last_performed_by), (1, 1, 1, Some(InteractionKind::Default)));
        // A Vector2 performs whenever its value changes.
        keys.press(KeyCode::KeyW);
        actions.update(&at(&keys, &mouse, 0.3));
        assert!(actions.performed("Move"));
        actions.update(&at(&keys, &mouse, 0.4));
        assert!(!actions.performed("Move"), "same value");
        keys.press(KeyCode::KeyD);
        actions.update(&at(&keys, &mouse, 0.5));
        assert!(actions.performed("Move") && !actions.started("Move"), "a new direction");
    }

    /// Sprint as the arena game binds it: a double tap of W held (the W binding's own Multi
    /// Tap), or Shift (the default interaction).
    #[test]
    fn binding_interactions_read_their_own_binding() {
        let double_tap = InputInteraction::MultiTap { tap_count: 2, tap_time: 0.25, tap_delay: 0.3, press_point: 0.5, hold_last_tap: true };
        let mut sprint = InputAction::new("Sprint", ActionKind::Button, [Binding::Key(KeyCode::ShiftLeft), Binding::Key(KeyCode::KeyW)]);
        sprint.set_own_interactions(1, vec![double_tap]);
        assert!(sprint.check().is_ok());
        let mut actions = InputActions::new(InputSettings { actions: vec![sprint], dead_zone: 0.15 });
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        let mut frame = |keys: &ButtonInput<KeyCode>, t: f64| {
            actions.update(&at(keys, &mouse, t));
            (actions.started("Sprint"), actions.performed("Sprint"), actions.canceled("Sprint"))
        };
        // W once: started (the first tap), nothing performed.
        keys.press(KeyCode::KeyW);
        assert_eq!(frame(&keys, 0.0), (true, false, false));
        keys.release(KeyCode::KeyW);
        assert_eq!(frame(&keys, 0.1), (false, false, false));
        // W again in time, held: performed (and pressed is about any binding, as before).
        keys.press(KeyCode::KeyW);
        assert_eq!(frame(&keys, 0.2), (false, true, false));
        assert_eq!(frame(&keys, 1.0), (false, false, false));
        keys.release(KeyCode::KeyW);
        assert_eq!(frame(&keys, 1.1), (false, false, true));
        // Shift performs at once (the default on the bindings without their own).
        keys.press(KeyCode::ShiftLeft);
        assert_eq!(frame(&keys, 2.0), (true, true, false));
        keys.release(KeyCode::ShiftLeft);
        assert_eq!(frame(&keys, 2.1), (false, false, true));
        // A single W press held: never a sprint.
        keys.press(KeyCode::KeyW);
        assert_eq!(frame(&keys, 3.0), (true, false, false));
        assert_eq!(frame(&keys, 3.5), (false, false, true), "the tap was held too long");
        assert_eq!(actions.performed_by("Sprint"), None);
        assert_eq!(actions.get("Sprint").unwrap().history.last_performed_by, Some(InteractionKind::Default));
    }

    #[test]
    fn tap_and_hold_tell_a_click_from_a_held_press() {
        let slash = InputAction::new("Slash", ActionKind::Button, [Binding::MouseButton(MouseButton::Left)]).with_interactions([
            InputInteraction::Tap { duration: 0.2, press_point: 0.5 },
            InputInteraction::Hold { duration: 0.2, press_point: 0.5 },
        ]);
        let mut actions = InputActions::new(InputSettings { actions: vec![slash], dead_zone: 0.15 });
        let keys = ButtonInput::<KeyCode>::default();
        let mut mouse = ButtonInput::<MouseButton>::default();
        mouse.press(MouseButton::Left);
        actions.update(&at(&keys, &mouse, 0.0));
        assert!(actions.started("Slash") && !actions.performed("Slash"));
        mouse.release(MouseButton::Left);
        actions.update(&at(&keys, &mouse, 0.1));
        assert_eq!(actions.performed_by("Slash"), Some(InteractionKind::Tap));
        mouse.press(MouseButton::Left);
        actions.update(&at(&keys, &mouse, 1.0));
        actions.update(&at(&keys, &mouse, 1.1));
        assert!(!actions.performed("Slash"));
        actions.update(&at(&keys, &mouse, 1.25));
        assert_eq!(actions.performed_by("Slash"), Some(InteractionKind::Hold), "held past 0.2 s: performed while still down");
        assert_eq!(actions.phase("Slash"), ActionPhase::Performed);
    }

    #[test]
    fn directions_of_a_composite_press_one_by_one() {
        let mut actions = InputActions::new(InputSettings::default());
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        keys.press(KeyCode::KeyW);
        actions.update(&at(&keys, &mouse, 0.0));
        assert!(actions.direction_just_pressed("Move", InputDirection::Up));
        keys.press(KeyCode::KeyA);
        actions.update(&at(&keys, &mouse, 0.1));
        assert!(actions.direction_just_pressed("Move", InputDirection::Left), "A just pressed out of Move");
        assert!(!actions.direction_just_pressed("Move", InputDirection::Up) && actions.direction_pressed("Move", InputDirection::Up));
        assert!(!actions.just_pressed("Move"), "the action itself was already pressed");
        keys.release(KeyCode::KeyA);
        actions.update(&at(&keys, &mouse, 0.2));
        assert!(actions.direction_just_released("Move", InputDirection::Left) && !actions.direction_pressed("Move", InputDirection::Left));
        // W and S together: both directions held though the value's y is 0.
        keys.press(KeyCode::KeyS);
        actions.update(&at(&keys, &mouse, 0.3));
        assert!(actions.direction_pressed("Move", InputDirection::Up) && actions.direction_just_pressed("Move", InputDirection::Down));
        assert_eq!(actions.vector("Move").y, 0.0);
        // The wheel as a direction of a Vector2 (Zoom).
        let mut d = at(&keys, &mouse, 0.4);
        d.scroll_lines = Vec2::new(0.0, -1.0);
        actions.update(&d);
        assert!(actions.direction_just_pressed("Zoom", InputDirection::Down));
        assert_eq!(InputDirection::parse("Negative"), Some(InputDirection::Left));
        assert_eq!(InputDirection::parse("sideways"), None);
    }

    #[test]
    fn the_wheel_is_a_button() {
        let next = InputAction::new("NextWeapon", ActionKind::Button, [Binding::Key(KeyCode::KeyQ), Binding::MouseWheel(InputDirection::Down)]);
        let zoom = InputAction::new("ZoomAxis", ActionKind::Axis, [Binding::MouseScroll]);
        let mut actions = InputActions::new(InputSettings { actions: vec![next, zoom], dead_zone: 0.15 });
        let keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        let mut d = at(&keys, &mouse, 0.0);
        d.scroll_lines = Vec2::new(0.0, -1.0);
        actions.update(&d);
        assert!(actions.just_pressed("NextWeapon") && actions.performed("NextWeapon"), "one notch down");
        assert!(actions.get("NextWeapon").unwrap().from_pointer);
        assert_eq!(actions.value("ZoomAxis"), -1.0, "an Axis reads the wheel's y");
        d.scroll_lines = Vec2::new(0.0, 1.0);
        actions.update(&d);
        assert!(actions.just_released("NextWeapon"), "the wheel turned the other way");
        d.scroll_lines = Vec2::new(0.0, -0.2);
        actions.update(&d);
        assert!(!actions.pressed("NextWeapon"), "less than half a line");
        assert_eq!(binding_label(&Binding::MouseWheel(InputDirection::Up)), "Wheel Up");
        // Rebinding takes a wheel turn too.
        actions.start_rebind(BindingPath { action: "NextWeapon".into(), index: 0, part: None }).unwrap();
        d.scroll_lines = Vec2::new(0.0, 2.0);
        let done = actions.update(&d).expect("the wheel finished the rebind");
        assert_eq!(done.binding, Some(Binding::MouseWheel(InputDirection::Up)));
    }

    #[test]
    fn interactions_carry_over_unchanged_rules_and_are_checked() {
        let hold = InputInteraction::Hold { duration: 0.4, press_point: 0.5 };
        let charge = InputAction::new("Charge", ActionKind::Button, [Binding::Key(KeyCode::KeyF)]).with_interactions([hold]);
        let mut actions = InputActions::new(InputSettings { actions: vec![charge.clone()], dead_zone: 0.15 });
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        keys.press(KeyCode::KeyF);
        actions.update(&at(&keys, &mouse, 0.0));
        // Another action added: the hold in progress goes on.
        actions.set_settings(InputSettings { actions: vec![charge.clone(), InputAction::new("Other", ActionKind::Button, [])], dead_zone: 0.15 });
        actions.update(&at(&keys, &mouse, 0.5));
        assert!(actions.performed("Charge"));
        // Bad settings are refused by check().
        let mut bad = charge.clone();
        bad.set_own_interactions(0, vec![InputInteraction::Tap { duration: -1.0, press_point: 0.5 }]);
        assert!(bad.check().unwrap_err().contains("duration"));
        let mut past = charge.clone();
        past.binding_interactions.push(BindingInteractions { binding: 3, interactions: vec![hold] });
        assert!(past.check().unwrap_err().contains("binding 3"));
        // Removing a binding moves the later bindings' interactions with them.
        let mut a = InputAction::new("A", ActionKind::Button, [Binding::Key(KeyCode::KeyA), Binding::Key(KeyCode::KeyB), Binding::Key(KeyCode::KeyC)]);
        a.set_own_interactions(2, vec![hold]);
        a.set_own_interactions(0, vec![hold]);
        a.remove_binding(0);
        assert_eq!(a.binding_interactions, vec![BindingInteractions { binding: 1, interactions: vec![hold] }]);
        assert_eq!(a.own_interactions(1), &[hold]);
        assert!(a.own_interactions(0).is_empty());
    }

    #[test]
    fn interactions_round_trip_and_old_files_still_load() {
        let mut s = InputSettings::default();
        s.actions[0] = s.actions[0].clone().with_interactions([InputInteraction::Tap { duration: 0.3, press_point: 0.5 }]);
        s.actions[1].set_own_interactions(0, vec![InputInteraction::Press { press_point: 0.5, behavior: PressBehavior::ReleaseOnly }]);
        let text = ron::ser::to_string(&s).unwrap();
        let back: InputSettings = ron::from_str(&text).unwrap();
        assert_eq!(back, s);
        // An action without interactions writes no interaction fields, and a file without them loads.
        let plain = ron::ser::to_string(&InputAction::new("Jump", ActionKind::Button, [Binding::Key(KeyCode::Space)])).unwrap();
        assert!(!plain.contains("interactions"), "{plain}");
        let old: InputAction = ron::from_str("(name: \"Jump\", kind: Button, bindings: [Key(Space), MouseWheel(Up)])").unwrap();
        assert!(old.interactions.is_empty() && old.binding_interactions.is_empty());
        // JSON (the editor's API) with Unity's defaults filled in.
        let json: InputAction = serde_json::from_value(serde_json::json!({
            "name": "Sprint", "kind": "Button", "bindings": [{"Key": "KeyW"}],
            "binding_interactions": [{"binding": 0, "interactions": [{"MultiTap": {"hold_last_tap": true}}]}]
        }))
        .unwrap();
        assert_eq!(
            json.own_interactions(0),
            &[InputInteraction::MultiTap { tap_count: 2, tap_time: 0.2, tap_delay: 0.75, press_point: 0.5, hold_last_tap: true }]
        );
    }

    #[test]
    fn a_rebind_cancels_what_was_going_and_its_press_starts_nothing() {
        let mut actions = InputActions::new(InputSettings::default());
        let mut keys = ButtonInput::<KeyCode>::default();
        let mouse = ButtonInput::<MouseButton>::default();
        keys.press(KeyCode::Space);
        actions.update(&at(&keys, &mouse, 0.0));
        actions.start_rebind(BindingPath { action: "Jump".into(), index: 0, part: None }).unwrap();
        keys.clear();
        actions.update(&at(&keys, &mouse, 0.1));
        assert!(actions.canceled("Jump"), "listening disables the action");
        keys.press(KeyCode::ShiftLeft);
        actions.update(&at(&keys, &mouse, 0.2)).expect("Shift is Jump's key now");
        assert!(!actions.performed("Sprint") && !actions.started("Sprint"), "the press that ended the rebind starts nothing");
        keys.clear();
        actions.update(&at(&keys, &mouse, 0.3));
        keys.release(KeyCode::ShiftLeft);
        actions.update(&at(&keys, &mouse, 0.4));
        keys.press(KeyCode::ShiftLeft);
        actions.update(&at(&keys, &mouse, 0.5));
        assert!(actions.performed("Sprint") && actions.performed("Jump"), "a new press does");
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
