//! The root-motion demo's walker: walks for a while, turns left, walks
//! again, so the dummy goes round a square. It only sets the Animator's
//! parameters; the Animator (Root Motion: Apply) moves the object as far as
//! the Walk clip's root bone goes (1.4 m/s) and turns it as far as TurnLeft
//! turns it (90 degrees).
//!
//! Put it on the object with the Animator (animators/root_motion_dummy.animator.ron).

use engine::prelude::*;

#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct RootMotionWalker {
    /// How long each side of the square is walked, in seconds.
    pub walk_seconds: f32,
    #[reflect(ignore)]
    phase: Phase,
    /// Until the phase may end.
    #[reflect(ignore)]
    left: Timer,
}

impl Default for RootMotionWalker {
    fn default() -> Self {
        Self { walk_seconds: 3.0, phase: Phase::Walking, left: Timer::default() }
    }
}

#[derive(Default)]
enum Phase {
    /// Done when `left` runs out.
    #[default]
    Walking,
    /// Done once `left` has run out and the Animator is back in Idle.
    Turning,
}

/// The Walk clip's root bone speed (m/s).
const WALK_SPEED: f32 = 1.4;

#[system(Update, before = AnimatorSystems::Apply)]
fn start_walker(mut walkers: Query<(Entity, &mut RootMotionWalker), Added<RootMotionWalker>>, mut animators: Animators) {
    for (me, mut walker) in &mut walkers {
        walker.walk(me, &mut animators);
    }
}

/// The Animator's parameters change only when the phase does.
#[system(Update, before = AnimatorSystems::Apply, after = start_walker)]
fn walk_square(time: Res<Time>, mut walkers: Query<(Entity, &mut RootMotionWalker)>, mut animators: Animators) {
    for (me, mut walker) in &mut walkers {
        if walker.left.tick(time.delta()).is_finished() {
            walker.next_phase(me, &mut animators);
        }
    }
}

impl RootMotionWalker {
    /// Walk a side of the square.
    fn walk(&mut self, me: Entity, animators: &mut Animators) {
        animators.set_float(me, "Speed", WALK_SPEED);
        self.phase = Phase::Walking;
        self.left = Timer::from_seconds(self.walk_seconds, TimerMode::Once);
    }

    /// `left` has run out: turn after a side, walk after a turn.
    fn next_phase(&mut self, me: Entity, animators: &mut Animators) {
        match self.phase {
            Phase::Walking => {
                animators.set_float(me, "Speed", 0.0);
                animators.trigger(me, "TurnLeft");
                self.phase = Phase::Turning;
                // The Animator needs a moment to take the trigger and leave Idle.
                self.left = Timer::from_seconds(0.5, TimerMode::Once);
            }
            Phase::Turning if animators.state(me) == Some("Idle") => self.walk(me, animators),
            Phase::Turning => {}
        }
    }
}
