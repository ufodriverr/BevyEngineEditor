//! Interactions (Unity's Input System Interactions: Press, Hold, Tap, Slow
//! Tap, Multi Tap) and the phases an action goes through: Started,
//! Performed, Canceled. An interaction sits on an action (it reads every
//! binding without its own) or on one binding (it reads that binding only).
//!
//! Each running interaction is one explicit state machine,
//! [`InteractionProgress`], moved by one function, [`step`], from the
//! control's actuation this frame and the time. [`resolve`] combines an
//! action's interactions into its phase. Both are pure, so the timings are
//! unit-tested over sequences of (time, pressed) samples.
//!
//! Without any interaction an action uses the default one (Unity's): a
//! Button starts and performs when it is pressed and cancels when let go; an
//! Axis or Vector2 starts when it leaves 0, performs whenever its value
//! changes and cancels back at 0.

use bevy::math::Vec2;
use serde::{Deserialize, Serialize};

/// Unity's `InputSettings.defaultHoldTime`.
pub const DEFAULT_HOLD_TIME: f64 = 0.4;
/// Unity's `InputSettings.defaultTapTime`.
pub const DEFAULT_TAP_TIME: f64 = 0.2;
/// Unity's `InputSettings.defaultSlowTapTime`.
pub const DEFAULT_SLOW_TAP_TIME: f64 = 0.5;
/// Unity's `InputSettings.multiTapDelayTime`.
pub const DEFAULT_TAP_DELAY: f64 = 0.75;
/// Unity's `InputSettings.defaultButtonPressPoint`.
pub const DEFAULT_PRESS_POINT: f64 = 0.5;
/// A Multi Tap's default number of taps (a double tap).
pub const DEFAULT_TAP_COUNT: u32 = 2;

fn hold_time() -> f64 {
    DEFAULT_HOLD_TIME
}
fn tap_time() -> f64 {
    DEFAULT_TAP_TIME
}
fn slow_tap_time() -> f64 {
    DEFAULT_SLOW_TAP_TIME
}
fn tap_delay() -> f64 {
    DEFAULT_TAP_DELAY
}
fn press_point() -> f64 {
    DEFAULT_PRESS_POINT
}
fn tap_count() -> u32 {
    DEFAULT_TAP_COUNT
}

/// When a Press interaction performs (Unity's `PressBehavior`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PressBehavior {
    /// Performs when pressed, cancels when let go.
    #[default]
    PressOnly,
    /// Starts when pressed, performs when let go.
    ReleaseOnly,
    /// Performs when pressed and again when let go.
    PressAndRelease,
}

/// One interaction with its parameters (seconds; a press point is the value
/// a control must reach to count as pressed, 0..1 for buttons and sticks).
/// Missing parameters take Unity's defaults, so `{"Hold": {}}` is a 0.4 s hold.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum InputInteraction {
    /// Performs on the press (or the release: `behavior`).
    Press {
        #[serde(default = "press_point")]
        press_point: f64,
        #[serde(default)]
        behavior: PressBehavior,
    },
    /// Starts on the press; performs once held for `duration` and stays
    /// performed until let go (then cancels); cancels when let go earlier.
    Hold {
        #[serde(default = "hold_time")]
        duration: f64,
        #[serde(default = "press_point")]
        press_point: f64,
    },
    /// Starts on the press; performs when let go within `duration`; cancels
    /// once held longer.
    Tap {
        #[serde(default = "tap_time")]
        duration: f64,
        #[serde(default = "press_point")]
        press_point: f64,
    },
    /// Starts on the press; performs when let go after at least `duration`;
    /// cancels when let go earlier.
    SlowTap {
        #[serde(default = "slow_tap_time")]
        duration: f64,
        #[serde(default = "press_point")]
        press_point: f64,
    },
    /// `tap_count` taps, each let go within `tap_time` of its press, each
    /// next one pressed within `tap_delay` of the last release. Unity's
    /// performs on the last tap's release. `hold_last_tap` (not in Unity)
    /// performs on the last tap's press instead and stays performed while it
    /// is held, then cancels: a double-tap-and-hold, such as double-tap W to
    /// sprint.
    MultiTap {
        #[serde(default = "tap_count")]
        tap_count: u32,
        #[serde(default = "tap_time")]
        tap_time: f64,
        #[serde(default = "tap_delay")]
        tap_delay: f64,
        #[serde(default = "press_point")]
        press_point: f64,
        #[serde(default)]
        hold_last_tap: bool,
    },
}

impl InputInteraction {
    /// Every interaction with Unity's default parameters, in the order the
    /// editor's "+ Interaction" menu lists them.
    pub fn all_defaults() -> [InputInteraction; 5] {
        [
            InputInteraction::Press { press_point: DEFAULT_PRESS_POINT, behavior: PressBehavior::PressOnly },
            InputInteraction::Hold { duration: DEFAULT_HOLD_TIME, press_point: DEFAULT_PRESS_POINT },
            InputInteraction::Tap { duration: DEFAULT_TAP_TIME, press_point: DEFAULT_PRESS_POINT },
            InputInteraction::SlowTap { duration: DEFAULT_SLOW_TAP_TIME, press_point: DEFAULT_PRESS_POINT },
            InputInteraction::MultiTap {
                tap_count: DEFAULT_TAP_COUNT,
                tap_time: DEFAULT_TAP_TIME,
                tap_delay: DEFAULT_TAP_DELAY,
                press_point: DEFAULT_PRESS_POINT,
                hold_last_tap: false,
            },
        ]
    }

    pub fn kind(&self) -> InteractionKind {
        match self {
            InputInteraction::Press { .. } => InteractionKind::Press,
            InputInteraction::Hold { .. } => InteractionKind::Hold,
            InputInteraction::Tap { .. } => InteractionKind::Tap,
            InputInteraction::SlowTap { .. } => InteractionKind::SlowTap,
            InputInteraction::MultiTap { .. } => InteractionKind::MultiTap,
        }
    }

    pub fn press_point(&self) -> f64 {
        match *self {
            InputInteraction::Press { press_point, .. }
            | InputInteraction::Hold { press_point, .. }
            | InputInteraction::Tap { press_point, .. }
            | InputInteraction::SlowTap { press_point, .. }
            | InputInteraction::MultiTap { press_point, .. } => press_point,
        }
    }

    /// Why these parameters can't work, if they can't.
    pub fn check(&self) -> Result<(), String> {
        let name = self.kind().label();
        let positive = |what: &str, v: f64| {
            if v.is_finite() && v > 0.0 { Ok(()) } else { Err(format!("{name}: {what} must be more than 0 (got {v})")) }
        };
        positive("press_point", self.press_point())?;
        match *self {
            InputInteraction::Press { .. } => Ok(()),
            InputInteraction::Hold { duration, .. } | InputInteraction::Tap { duration, .. } | InputInteraction::SlowTap { duration, .. } => {
                positive("duration", duration)
            }
            InputInteraction::MultiTap { tap_count, tap_time, tap_delay, .. } => {
                if tap_count == 0 {
                    return Err(format!("{name}: tap_count must be at least 1"));
                }
                positive("tap_time", tap_time)?;
                positive("tap_delay", tap_delay)
            }
        }
    }
}

/// Which interaction performed an action ([`super::ActionState::performed_by`];
/// Unity's `context.interaction`). `Default` is the built-in one of an action
/// (or binding group) without interactions.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionKind {
    Default,
    Press,
    Hold,
    Tap,
    SlowTap,
    MultiTap,
}

impl InteractionKind {
    /// As the editor and scripts name it: "Press", "Slow Tap"...
    pub fn label(self) -> &'static str {
        match self {
            InteractionKind::Default => "Default",
            InteractionKind::Press => "Press",
            InteractionKind::Hold => "Hold",
            InteractionKind::Tap => "Tap",
            InteractionKind::SlowTap => "Slow Tap",
            InteractionKind::MultiTap => "Multi Tap",
        }
    }
}

/// An action's phase (Unity's `InputActionPhase`, without Disabled; Canceled
/// is a one-frame event, after which the action is Waiting again).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ActionPhase {
    /// Nothing in progress.
    #[default]
    Waiting,
    /// An interaction began (a press went down) and waits for its time or release.
    Started,
    /// Performed and staying performed while the control is held (Hold, Press).
    Performed,
}

/// How far one running interaction got: the one state machine per interaction.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum InteractionProgress {
    /// Waiting for the control to go past the press point.
    #[default]
    Waiting,
    /// Pressed at `since`; waiting for the release or the interaction's time
    /// (Hold, Tap, Slow Tap; Press with ReleaseOnly).
    Pressed { since: f64 },
    /// Multi Tap: the tap after `done` finished taps went down at `since`.
    TapDown { done: u32, since: f64 },
    /// Multi Tap: `done` taps finished, the last let go at `at`.
    TapUp { done: u32, at: f64 },
    /// Performed and staying performed until the control is let go.
    PerformedHeld,
    /// Finished (canceled by its time) while the control is still held: a
    /// new press is needed before it can start again.
    AwaitRelease,
}

impl InteractionProgress {
    pub fn phase(self) -> ActionPhase {
        match self {
            InteractionProgress::Waiting | InteractionProgress::AwaitRelease => ActionPhase::Waiting,
            InteractionProgress::Pressed { .. } | InteractionProgress::TapDown { .. } | InteractionProgress::TapUp { .. } => ActionPhase::Started,
            InteractionProgress::PerformedHeld => ActionPhase::Performed,
        }
    }
}

/// What one interaction did this frame (several can happen in one frame).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PhaseEvents {
    pub started: bool,
    pub performed: bool,
    pub canceled: bool,
}

const NONE: PhaseEvents = PhaseEvents { started: false, performed: false, canceled: false };
const STARTED: PhaseEvents = PhaseEvents { started: true, performed: false, canceled: false };
const PERFORMED: PhaseEvents = PhaseEvents { started: false, performed: true, canceled: false };
const CANCELED: PhaseEvents = PhaseEvents { started: false, performed: false, canceled: true };
const STARTED_PERFORMED: PhaseEvents = PhaseEvents { started: true, performed: true, canceled: false };

/// One interaction's transitions: its progress, the control's actuation
/// this frame (a value's length; pressed at the interaction's press point)
/// and the time now (seconds) give the new progress and what happened.
///
/// Called every frame for every interaction: the input devices report
/// levels, and a hold or a tap ends by time with no input event at all.
/// A release that comes on the same frame as a hold's time is seen on the
/// next frame (performed, then canceled), so a game always gets both.
pub fn step(i: &InputInteraction, progress: InteractionProgress, actuation: f32, now: f64) -> (InteractionProgress, PhaseEvents) {
    use InputInteraction as I;
    use InteractionProgress as P;
    let down = f64::from(actuation) >= i.press_point();
    match (*i, progress) {
        // A finished interaction needs a new press.
        (_, P::AwaitRelease) => (if down { P::AwaitRelease } else { P::Waiting }, NONE),

        // Press
        (I::Press { behavior: PressBehavior::ReleaseOnly, .. }, P::Waiting) if down => (P::Pressed { since: now }, STARTED),
        (I::Press { behavior: PressBehavior::ReleaseOnly, .. }, P::Pressed { .. }) if !down => (P::Waiting, PERFORMED),
        (I::Press { .. }, P::Waiting) if down => (P::PerformedHeld, STARTED_PERFORMED),
        (I::Press { behavior: PressBehavior::PressAndRelease, .. }, P::PerformedHeld) if !down => (P::Waiting, PERFORMED),
        (I::Press { .. }, P::PerformedHeld) if !down => (P::Waiting, CANCELED),

        // Hold
        (I::Hold { .. }, P::Waiting) if down => (P::Pressed { since: now }, STARTED),
        (I::Hold { duration, .. }, P::Pressed { since }) if now - since >= duration => (P::PerformedHeld, PERFORMED),
        (I::Hold { .. }, P::Pressed { .. }) if !down => (P::Waiting, CANCELED),
        (I::Hold { .. }, P::PerformedHeld) if !down => (P::Waiting, CANCELED),

        // Tap
        (I::Tap { .. }, P::Waiting) if down => (P::Pressed { since: now }, STARTED),
        (I::Tap { duration, .. }, P::Pressed { since }) if !down => {
            (P::Waiting, if now - since <= duration { PERFORMED } else { CANCELED })
        }
        (I::Tap { duration, .. }, P::Pressed { since }) if now - since > duration => (P::AwaitRelease, CANCELED),

        // Slow Tap
        (I::SlowTap { .. }, P::Waiting) if down => (P::Pressed { since: now }, STARTED),
        (I::SlowTap { duration, .. }, P::Pressed { since }) if !down => {
            (P::Waiting, if now - since >= duration { PERFORMED } else { CANCELED })
        }

        // Multi Tap
        (I::MultiTap { tap_count, hold_last_tap: true, .. }, P::Waiting) if down && tap_count <= 1 => (P::PerformedHeld, STARTED_PERFORMED),
        (I::MultiTap { .. }, P::Waiting) if down => (P::TapDown { done: 0, since: now }, STARTED),
        (I::MultiTap { tap_count, tap_time, .. }, P::TapDown { done, since }) if !down => {
            if now - since > tap_time {
                (P::Waiting, CANCELED)
            } else if done + 1 >= tap_count {
                (P::Waiting, PERFORMED)
            } else {
                (P::TapUp { done: done + 1, at: now }, NONE)
            }
        }
        (I::MultiTap { tap_time, .. }, P::TapDown { since, .. }) if now - since > tap_time => (P::AwaitRelease, CANCELED),
        // Too long between taps: canceled; a press on that frame starts a new series.
        (I::MultiTap { tap_delay, .. }, P::TapUp { at, .. }) if now - at > tap_delay => {
            if down { (P::TapDown { done: 0, since: now }, PhaseEvents { started: true, performed: false, canceled: true }) } else { (P::Waiting, CANCELED) }
        }
        (I::MultiTap { tap_count, hold_last_tap, .. }, P::TapUp { done, .. }) if down => {
            if hold_last_tap && done + 1 >= tap_count { (P::PerformedHeld, PERFORMED) } else { (P::TapDown { done, since: now }, NONE) }
        }
        (I::MultiTap { .. }, P::PerformedHeld) if !down => (P::Waiting, CANCELED),

        // Nothing changed.
        (_, p) => (p, NONE),
    }
}

/// The default interaction (an action or binding group without
/// interactions). A Button: pressed at [`super::PRESS_POINT`], performs on
/// the press, cancels on the release. An Axis / Vector2 (`value_kind`):
/// starts when it leaves 0, performs on every change of its value (sticks
/// report levels, so the change is found against the value it had on the
/// frame before), cancels back at 0.
pub fn step_default(value_kind: bool, progress: InteractionProgress, value: Vec2, before: Vec2) -> (InteractionProgress, PhaseEvents) {
    use InteractionProgress as P;
    let down = if value_kind { value != Vec2::ZERO } else { value.length() >= super::PRESS_POINT };
    match progress {
        // Held through the press that ended a rebind: needs a new press.
        P::AwaitRelease => (if down { P::AwaitRelease } else { P::Waiting }, NONE),
        P::PerformedHeld if !down => (P::Waiting, CANCELED),
        P::PerformedHeld if value_kind && value != before => (P::PerformedHeld, PERFORMED),
        P::PerformedHeld => (P::PerformedHeld, NONE),
        _ if down => (P::PerformedHeld, STARTED_PERFORMED),
        _ => (P::Waiting, NONE),
    }
}

/// An action's phase change this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PhaseFrame {
    pub phase: ActionPhase,
    pub started: bool,
    pub performed: bool,
    pub canceled: bool,
    /// The first interaction (in the action's order) that performed.
    pub performed_by: Option<InteractionKind>,
}

/// Combine an action's interactions (in order: each with its kind, new
/// progress and this frame's events) into the action's phase, the way Unity
/// drives an action from several interactions:
/// - performed when any interaction performed (the first one names it);
/// - started when one starts (or performs) while the action was Waiting;
/// - canceled when one canceled, none performed, and none is still going
///   (a Tap canceled by its time while a Hold still waits is no cancel);
/// - the phase: Performed while one stays performed, Started while one is
///   going, else Waiting.
pub fn resolve(before: ActionPhase, slots: impl IntoIterator<Item = (InteractionKind, InteractionProgress, PhaseEvents)>) -> PhaseFrame {
    let mut performed_by = None;
    let (mut any_start, mut any_cancel) = (false, false);
    let mut phase = ActionPhase::Waiting;
    for (kind, progress, events) in slots {
        if events.performed && performed_by.is_none() {
            performed_by = Some(kind);
        }
        any_start |= events.started || events.performed;
        any_cancel |= events.canceled;
        phase = match (phase, progress.phase()) {
            (ActionPhase::Performed, _) | (_, ActionPhase::Performed) => ActionPhase::Performed,
            (ActionPhase::Started, _) | (_, ActionPhase::Started) => ActionPhase::Started,
            _ => ActionPhase::Waiting,
        };
    }
    let performed = performed_by.is_some();
    PhaseFrame {
        phase,
        started: before == ActionPhase::Waiting && any_start,
        performed,
        canceled: any_cancel && !performed && phase == ActionPhase::Waiting,
        performed_by,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `i` over (time, pressed) samples, one per frame: what happened on each.
    fn run(i: InputInteraction, samples: &[(f64, bool)]) -> Vec<PhaseEvents> {
        let mut p = InteractionProgress::Waiting;
        samples
            .iter()
            .map(|&(t, down)| {
                let (next, e) = step(&i, p, if down { 1.0 } else { 0.0 }, t);
                p = next;
                e
            })
            .collect()
    }

    /// The frames (indices) on which something happened, as "s" / "p" / "c" letters.
    fn marks(events: &[PhaseEvents]) -> Vec<(usize, String)> {
        events
            .iter()
            .enumerate()
            .filter(|(_, e)| **e != NONE)
            .map(|(n, e)| {
                let mut s = String::new();
                if e.started {
                    s.push('s');
                }
                if e.performed {
                    s.push('p');
                }
                if e.canceled {
                    s.push('c');
                }
                (n, s)
            })
            .collect()
    }

    fn m(list: &[(usize, &str)]) -> Vec<(usize, String)> {
        list.iter().map(|(n, s)| (*n, s.to_string())).collect()
    }

    const HOLD: InputInteraction = InputInteraction::Hold { duration: 0.4, press_point: 0.5 };
    const TAP: InputInteraction = InputInteraction::Tap { duration: 0.2, press_point: 0.5 };
    const SLOW: InputInteraction = InputInteraction::SlowTap { duration: 0.5, press_point: 0.5 };
    const DOUBLE: InputInteraction =
        InputInteraction::MultiTap { tap_count: 2, tap_time: 0.2, tap_delay: 0.75, press_point: 0.5, hold_last_tap: false };

    #[test]
    fn press_behaviours() {
        let press = |behavior| InputInteraction::Press { press_point: 0.5, behavior };
        let samples = [(0.0, false), (0.1, true), (0.2, true), (0.3, false), (0.4, false)];
        assert_eq!(marks(&run(press(PressBehavior::PressOnly), &samples)), m(&[(1, "sp"), (3, "c")]));
        assert_eq!(marks(&run(press(PressBehavior::ReleaseOnly), &samples)), m(&[(1, "s"), (3, "p")]));
        assert_eq!(marks(&run(press(PressBehavior::PressAndRelease), &samples)), m(&[(1, "sp"), (3, "p")]));
    }

    #[test]
    fn hold_performs_at_its_time_and_cancels_on_release() {
        // Held 0.5 s: started, performed at 0.4 s, canceled on the release.
        let long = [(0.0, true), (0.2, true), (0.39, true), (0.41, true), (0.5, true), (0.6, false)];
        assert_eq!(marks(&run(HOLD, &long)), m(&[(0, "s"), (3, "p"), (5, "c")]));
        // Let go after 0.3 s: started, canceled.
        let short = [(0.0, true), (0.1, true), (0.3, false), (0.5, false)];
        assert_eq!(marks(&run(HOLD, &short)), m(&[(0, "s"), (2, "c")]));
        // Exactly at the time counts.
        assert_eq!(marks(&run(HOLD, &[(0.0, true), (0.4, true)])), m(&[(0, "s"), (1, "p")]));
    }

    #[test]
    fn tap_performs_on_a_quick_release_and_cancels_when_held() {
        assert_eq!(marks(&run(TAP, &[(0.0, true), (0.1, true), (0.15, false)])), m(&[(0, "s"), (2, "p")]));
        // Held past 0.2 s: canceled while still held, and nothing more until a new press.
        let held = [(0.0, true), (0.1, true), (0.25, true), (0.3, true), (0.35, false), (0.4, true), (0.45, false)];
        assert_eq!(marks(&run(TAP, &held)), m(&[(0, "s"), (2, "c"), (5, "s"), (6, "p")]));
        // Let go late within one frame: a cancel, not a tap.
        assert_eq!(marks(&run(TAP, &[(0.0, true), (0.3, false)])), m(&[(0, "s"), (1, "c")]));
    }

    #[test]
    fn slow_tap_needs_its_time_before_the_release() {
        assert_eq!(marks(&run(SLOW, &[(0.0, true), (0.3, true), (0.6, false)])), m(&[(0, "s"), (2, "p")]));
        assert_eq!(marks(&run(SLOW, &[(0.0, true), (0.3, false)])), m(&[(0, "s"), (1, "c")]));
        // Held for a long time: still a slow tap (no timeout).
        assert_eq!(marks(&run(SLOW, &[(0.0, true), (5.0, true), (5.1, false)])), m(&[(0, "s"), (2, "p")]));
    }

    #[test]
    fn multi_tap_counts_taps_within_their_times() {
        // Two quick taps: performed on the second release (Unity).
        let double = [(0.0, true), (0.1, false), (0.3, true), (0.4, false), (0.5, false)];
        assert_eq!(marks(&run(DOUBLE, &double)), m(&[(0, "s"), (3, "p")]));
        // The second press comes too late: canceled at the delay; that press starts a new series.
        let slow = [(0.0, true), (0.1, false), (0.5, false), (0.9, true), (1.0, false), (1.1, true), (1.2, false)];
        assert_eq!(marks(&run(DOUBLE, &slow)), m(&[(0, "s"), (3, "sc"), (6, "p")]));
        // A tap held too long: canceled, needs a new press.
        let held = [(0.0, true), (0.3, true), (0.4, false), (0.5, true), (0.6, false)];
        assert_eq!(marks(&run(DOUBLE, &held)), m(&[(0, "s"), (1, "c"), (3, "s")]));
        // Time runs out with no press at all.
        assert_eq!(marks(&run(DOUBLE, &[(0.0, true), (0.1, false), (0.5, false), (0.9, false)])), m(&[(0, "s"), (3, "c")]));
        // Three taps.
        let triple = InputInteraction::MultiTap { tap_count: 3, tap_time: 0.2, tap_delay: 0.75, press_point: 0.5, hold_last_tap: false };
        let three = [(0.0, true), (0.1, false), (0.2, true), (0.3, false), (0.4, true), (0.5, false)];
        assert_eq!(marks(&run(triple, &three)), m(&[(0, "s"), (5, "p")]));
    }

    #[test]
    fn multi_tap_hold_last_tap_performs_on_the_last_press() {
        let dash = InputInteraction::MultiTap { tap_count: 2, tap_time: 0.2, tap_delay: 0.3, press_point: 0.5, hold_last_tap: true };
        // Tap, then press and hold: performed on the second press, canceled on its release.
        let s = [(0.0, true), (0.1, false), (0.25, true), (1.0, true), (1.5, false)];
        assert_eq!(marks(&run(dash, &s)), m(&[(0, "s"), (2, "p"), (4, "c")]));
        // The second press too late: no sprint.
        let late = [(0.0, true), (0.1, false), (0.5, true), (0.6, true)];
        assert_eq!(marks(&run(dash, &late)), m(&[(0, "s"), (2, "sc")]));
    }

    #[test]
    fn press_point_reads_analog_values() {
        let trigger = InputInteraction::Press { press_point: 0.8, behavior: PressBehavior::PressOnly };
        let (p, e) = step(&trigger, InteractionProgress::Waiting, 0.6, 0.0);
        assert_eq!((p, e), (InteractionProgress::Waiting, NONE), "0.6 is under the press point");
        let (p, e) = step(&trigger, p, 0.9, 0.1);
        assert_eq!((p, e), (InteractionProgress::PerformedHeld, STARTED_PERFORMED));
    }

    #[test]
    fn default_interaction_for_buttons_and_values() {
        use InteractionProgress as P;
        let (p, e) = step_default(false, P::Waiting, Vec2::X, Vec2::ZERO);
        assert_eq!((p, e), (P::PerformedHeld, STARTED_PERFORMED));
        assert_eq!(step_default(false, p, Vec2::X, Vec2::X), (P::PerformedHeld, NONE));
        assert_eq!(step_default(false, p, Vec2::ZERO, Vec2::X), (P::Waiting, CANCELED));
        // A stick: performs on every change while it is off centre.
        let (p, e) = step_default(true, P::Waiting, Vec2::new(0.2, 0.0), Vec2::ZERO);
        assert_eq!(e, STARTED_PERFORMED);
        assert_eq!(step_default(true, p, Vec2::new(0.3, 0.0), Vec2::new(0.2, 0.0)).1, PERFORMED);
        assert_eq!(step_default(true, p, Vec2::new(0.3, 0.0), Vec2::new(0.3, 0.0)).1, NONE);
        assert_eq!(step_default(true, p, Vec2::ZERO, Vec2::new(0.3, 0.0)), (P::Waiting, CANCELED));
    }

    /// Tap and Hold on one action (the blade: a click or a held slash).
    #[test]
    fn tap_and_hold_on_one_action() {
        let list = [InputInteraction::Tap { duration: 0.2, press_point: 0.5 }, InputInteraction::Hold { duration: 0.2, press_point: 0.5 }];
        let drive = |samples: &[(f64, bool)]| -> Vec<PhaseFrame> {
            let mut progress = [InteractionProgress::Waiting; 2];
            let mut phase = ActionPhase::Waiting;
            samples
                .iter()
                .map(|&(t, down)| {
                    let mut slots = Vec::new();
                    for (k, i) in list.iter().enumerate() {
                        let (p, e) = step(i, progress[k], if down { 1.0 } else { 0.0 }, t);
                        progress[k] = p;
                        slots.push((i.kind(), p, e));
                    }
                    let f = resolve(phase, slots);
                    phase = f.phase;
                    f
                })
                .collect()
        };
        // A click: started, then performed by the Tap (the Hold's cancel is swallowed).
        let click = drive(&[(0.0, true), (0.1, false), (0.2, false)]);
        assert!(click[0].started && !click[0].performed && click[0].phase == ActionPhase::Started);
        assert_eq!((click[1].performed_by, click[1].canceled, click[1].phase), (Some(InteractionKind::Tap), false, ActionPhase::Waiting));
        assert_eq!(click[2], PhaseFrame::default());
        // A hold: performed by the Hold at 0.2 s (the Tap's cancel is swallowed), canceled on the release.
        let hold = drive(&[(0.0, true), (0.1, true), (0.25, true), (0.5, true), (0.6, false)]);
        assert!(!hold[1].started && !hold[1].performed);
        assert_eq!((hold[2].performed_by, hold[2].canceled, hold[2].phase), (Some(InteractionKind::Hold), false, ActionPhase::Performed));
        assert_eq!(hold[3], PhaseFrame { phase: ActionPhase::Performed, ..PhaseFrame::default() });
        assert!(hold[4].canceled && hold[4].phase == ActionPhase::Waiting && !hold[4].performed);
    }

    #[test]
    fn a_cancel_waits_for_the_other_interactions() {
        use InteractionProgress as P;
        // A Tap timed out while a Hold still waits: no cancel yet.
        let f = resolve(ActionPhase::Started, [(InteractionKind::Tap, P::AwaitRelease, CANCELED), (InteractionKind::Hold, P::Pressed { since: 0.0 }, NONE)]);
        assert_eq!(f, PhaseFrame { phase: ActionPhase::Started, ..PhaseFrame::default() });
        // Both done: canceled.
        let f = resolve(ActionPhase::Started, [(InteractionKind::Tap, P::Waiting, NONE), (InteractionKind::Hold, P::Waiting, CANCELED)]);
        assert!(f.canceled && f.phase == ActionPhase::Waiting);
    }

    #[test]
    fn parameters_are_checked_and_default_when_missing() {
        assert!(HOLD.check().is_ok());
        assert!(InputInteraction::Tap { duration: 0.0, press_point: 0.5 }.check().is_err());
        assert!(InputInteraction::MultiTap { tap_count: 0, tap_time: 0.2, tap_delay: 0.5, press_point: 0.5, hold_last_tap: false }.check().is_err());
        assert!(InputInteraction::Press { press_point: f64::NAN, behavior: PressBehavior::PressOnly }.check().is_err());
        let hold: InputInteraction = ron::from_str("Hold(duration: 0.3)").unwrap();
        assert_eq!(hold, InputInteraction::Hold { duration: 0.3, press_point: DEFAULT_PRESS_POINT });
        let multi: InputInteraction = ron::from_str("MultiTap(tap_count: 3, hold_last_tap: true)").unwrap();
        assert_eq!(
            multi,
            InputInteraction::MultiTap { tap_count: 3, tap_time: DEFAULT_TAP_TIME, tap_delay: DEFAULT_TAP_DELAY, press_point: DEFAULT_PRESS_POINT, hold_last_tap: true }
        );
        for i in InputInteraction::all_defaults() {
            assert!(i.check().is_ok(), "{i:?}");
            let back: InputInteraction = ron::from_str(&ron::to_string(&i).unwrap()).unwrap();
            assert_eq!(back, i);
        }
    }
}
