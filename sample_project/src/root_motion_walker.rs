//! The root-motion demo's walker (`scripts/root_motion_walker.rhai` in Rust):
//! walks for a while, turns left, walks again, so the dummy goes round a
//! square. It only sets the Animator's parameters; the Animator (Root Motion:
//! Apply) moves the object as far as the Walk clip's root bone goes and turns
//! it as far as TurnLeft turns it (90 degrees).
//!
//! Put it on the object with the Animator (animators/root_motion_dummy.animator.ron).

use engine::prelude::*;
use engine::runtime::animator::{AnimatorCommand, AnimatorLive, AnimatorRequest, AnimatorValue};

/// Walks a square with the Animator's Walk and TurnLeft.
#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct RootMotionWalker {
    /// How long each side of the square is walked, in seconds.
    pub walk_seconds: f32,
}

impl Default for RootMotionWalker {
    fn default() -> Self {
        Self { walk_seconds: 3.0 }
    }
}

/// Where the walker is on its square (runtime only). One explicit state:
/// each phase holds its own timer.
#[derive(Component, Reflect)]
#[reflect(Component, LiveState)]
pub enum WalkerPhase {
    /// Walking a side; done when the timer runs out.
    Walking(Timer),
    /// Turning left; done once the timer has run out and the Animator is back in Idle.
    Turning(Timer),
}

/// The Animator's Speed while walking: the Walk clip's root bone speed (m/s).
const WALK_SPEED: f32 = 1.4;
/// The turn takes at least this long (the Animator needs a frame to take the trigger and leave Idle).
const MIN_TURN_SECONDS: f32 = 0.5;
/// The controller's state it stands in between the moves.
const IDLE_STATE: &str = "Idle";

/// Start: see spinner.rs. It starts walking.
#[system(Update)]
fn start_walkers(
    mut commands: Commands,
    new: Query<(Entity, &RootMotionWalker), Without<WalkerPhase>>,
    mut animator: MessageWriter<AnimatorRequest>,
) {
    for (me, walker) in &new {
        commands.entity(me).insert(WalkerPhase::Walking(Timer::from_seconds(walker.walk_seconds, TimerMode::Once)));
        animator.write(set(me, "Speed", AnimatorValue::Float(WALK_SPEED)));
    }
}

/// The Animator's parameters change only when the phase does.
#[system(Update, after = start_walkers)]
fn walk_square(
    time: Res<Time>,
    mut walkers: Query<(Entity, &RootMotionWalker, &mut WalkerPhase, &AnimatorLive)>,
    mut animator: MessageWriter<AnimatorRequest>,
) {
    for (me, walker, mut phase, live) in &mut walkers {
        let done = match &mut *phase {
            WalkerPhase::Walking(left) => left.tick(time.delta()).just_finished(),
            WalkerPhase::Turning(left) => left.tick(time.delta()).is_finished() && live.state == IDLE_STATE,
        };
        if !done {
            continue;
        }
        let next = match *phase {
            WalkerPhase::Walking(_) => {
                animator.write(set(me, "Speed", AnimatorValue::Float(0.0)));
                animator.write(set(me, "TurnLeft", AnimatorValue::Trigger(true)));
                WalkerPhase::Turning(Timer::from_seconds(MIN_TURN_SECONDS, TimerMode::Once))
            }
            WalkerPhase::Turning(_) => {
                animator.write(set(me, "Speed", AnimatorValue::Float(WALK_SPEED)));
                WalkerPhase::Walking(Timer::from_seconds(walker.walk_seconds, TimerMode::Once))
            }
        };
        *phase = next;
    }
}

/// A request to set one of the Animator's parameters (the Rhai
/// `anim_set_float` / `anim_trigger`).
fn set(animator: Entity, parameter: &str, value: AnimatorValue) -> AnimatorRequest {
    AnimatorRequest { entity: animator, command: AnimatorCommand::Set { parameter: parameter.to_string(), value } }
}
