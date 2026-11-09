//! Animation events (Unity's AnimationEvent): a function name and an
//! optional argument at a point of a state's motion. They are kept in the
//! controller, per state (like Unity's events in a model's Animation import
//! settings, so a clip from a read-only model can have them), at a
//! normalized time (0 = the motion's start, 1 = its end).
//!
//! The Animator fires each one once per loop when playback passes its time
//! ([`events_passed`]) and sends an [`AnimationEventFired`] message; the
//! scripting crate calls the object's `fn on_anim_event(name, arg)`.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// An event's argument (Unity's float / int / string parameter).
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Debug, PartialEq, Clone, Default)]
pub enum EventArgument {
    #[default]
    None,
    Float(f32),
    Int(i32),
    String(String),
}

impl EventArgument {
    /// "None", "Float", "Int", "String".
    pub fn kind_name(&self) -> &'static str {
        match self {
            EventArgument::None => "None",
            EventArgument::Float(_) => "Float",
            EventArgument::Int(_) => "Int",
            EventArgument::String(_) => "String",
        }
    }
}

fn is_none_arg(a: &EventArgument) -> bool {
    *a == EventArgument::None
}

/// One event on a state.
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq, Default)]
#[serde(default)]
#[reflect(Debug, PartialEq, Clone, Default)]
pub struct StateEvent {
    /// Where it fires: 0 = the start of the state's motion, 1 = its end.
    pub time: f32,
    /// The name scripts get (Unity's Function).
    pub function: String,
    #[serde(skip_serializing_if = "is_none_arg")]
    pub argument: EventArgument,
}

/// Sent by the Animator when playback passes an event's time.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct AnimationEventFired {
    /// The object with the Animator.
    pub entity: Entity,
    /// The layer (0 = Base Layer) and the state the event is on.
    pub layer: usize,
    pub state: String,
    pub function: String,
    pub argument: EventArgument,
}

/// The most loops one frame fires events for (a huge frame time).
const MAX_LOOPS: i64 = 64;

/// The events whose time playback passed going from normalized time `from`
/// to `to` (`from < time <= to`), in the order they happened, once per loop
/// on a looping motion. A motion that doesn't loop passes each event once
/// (its time stays in 0..=1). Backwards playback fires nothing. Events at
/// time 0 of a state just entered are fired by the caller
/// ([`events_at_start`]): the lower end is open.
pub fn events_passed(events: &[StateEvent], from: f32, to: f32, looped: bool) -> Vec<usize> {
    if events.is_empty() || !from.is_finite() || !to.is_finite() || to <= from {
        return Vec::new();
    }
    let mut hits: Vec<(f32, usize)> = Vec::new();
    if looped {
        let first = (from.floor() as i64 - 1).max(to.floor() as i64 - MAX_LOOPS);
        for k in first..=to.floor() as i64 {
            for (i, e) in events.iter().enumerate() {
                let t = k as f32 + e.time.clamp(0.0, 1.0);
                if t > from && t <= to {
                    hits.push((t, i));
                }
            }
        }
    } else {
        for (i, e) in events.iter().enumerate() {
            let t = e.time.clamp(0.0, 1.0);
            if t > from && t <= to {
                hits.push((t, i));
            }
        }
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, i)| i).collect()
}

/// The events at time 0 (or before), fired when the state is entered.
pub fn events_at_start(events: &[StateEvent]) -> Vec<usize> {
    events.iter().enumerate().filter(|(_, e)| e.time <= 0.0).map(|(i, _)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(time: f32, name: &str) -> StateEvent {
        StateEvent { time, function: name.into(), argument: EventArgument::None }
    }

    #[test]
    fn events_fire_once_per_loop_across_the_wrap() {
        let events = vec![ev(0.25, "LeftFoot"), ev(0.75, "RightFoot")];
        assert_eq!(events_passed(&events, 0.0, 0.2, true), Vec::<usize>::new());
        assert_eq!(events_passed(&events, 0.2, 0.25, true), vec![0], "the end of the step is closed");
        assert_eq!(events_passed(&events, 0.25, 0.3, true), Vec::<usize>::new(), "not twice");
        // Across the loop's end: 0.75 of this loop, then 0.25 of the next.
        assert_eq!(events_passed(&events, 0.7, 1.3, true), vec![1, 0]);
        // A long frame: every pass, in order.
        assert_eq!(events_passed(&events, 0.1, 2.1, true), vec![0, 1, 0, 1]);
        // An event at 1 and one at 0 of a loop: the wrap fires both.
        let ends = vec![ev(0.0, "Start"), ev(1.0, "End")];
        assert_eq!(events_passed(&ends, 0.9, 1.1, true), vec![0, 1]);
        assert_eq!(events_passed(&ends, 1.5, 1.9, true), Vec::<usize>::new());
        assert_eq!(events_at_start(&ends), vec![0]);
        // Not looping: each once; the time going on past 1 fires nothing more.
        assert_eq!(events_passed(&events, 0.5, 1.4, false), vec![1]);
        assert_eq!(events_passed(&events, 1.4, 2.4, false), Vec::<usize>::new());
        // Backwards or standing still: nothing.
        assert!(events_passed(&events, 0.8, 0.1, true).is_empty());
        assert!(events_passed(&events, 0.25, 0.25, true).is_empty());
        assert!(events_passed(&[], 0.0, 5.0, true).is_empty());
    }

    #[test]
    fn events_round_trip() {
        let e = StateEvent { time: 0.5, function: "Footstep".into(), argument: EventArgument::String("grass".into()) };
        let text = ron::ser::to_string(&e).unwrap();
        assert_eq!(ron::from_str::<StateEvent>(&text).unwrap(), e);
        let plain: StateEvent = ron::from_str(r#"(time: 0.1, function: "Hit")"#).unwrap();
        assert_eq!(plain.argument, EventArgument::None);
        assert!(!ron::ser::to_string(&plain).unwrap().contains("argument"));
    }
}
