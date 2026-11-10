//! A script function that panics must not take the editor or the game down
//! with it: Unity logs a script's exception and goes on, and so does this.
//!
//! Every function a script registers by attribute (`#[system]`,
//! `#[observer]`, `#[scene_gizmos]`, `#[ui_callback]`) runs inside a
//! [`Guarded`] system. A panic in it is caught and reported once as an error
//! (the Console), with the message and the place:
//!
//! - **while it is set up** (`System::initialize`: parameters that conflict,
//!   Bevy's B0001 / B0002; the most common first mistake): the function never
//!   runs, everything else does;
//! - **while it runs** (an `unwrap()` on nothing, an index out of range…): the
//!   function is switched off until Play starts again ([`play_started`]), the
//!   rest of the frame goes on. The world keeps what the function changed
//!   before it panicked, as with a C# exception;
//! - **while its commands apply**: the function's remaining commands of that
//!   frame are dropped.
//!
//! The program's panic hook asks [`note_guarded_panic`] first, so such a panic
//! is no crash report and no noise on the terminal; the hook is also where
//! the panic's place (file and line) comes from.
//!
//! Systems a project adds by hand in its `plugin` function are plain Bevy
//! systems without the guard, unless they are wrapped with [`guarded`].

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, PanicHookInfo, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};

use bevy::ecs::change_detection::{CheckChangeTicks, Tick};
use bevy::ecs::query::FilteredAccessSet;
use bevy::ecs::schedule::InternedSystemSet;
use bevy::ecs::system::{
    IntoObserverSystem, RunSystemError, System, SystemIn, SystemInput, SystemParamValidationError, SystemStateFlags,
};
use bevy::ecs::world::DeferredWorld;
use bevy::ecs::world::unsafe_world_cell::UnsafeWorldCell;
use bevy::prelude::*;
use bevy::utils::prelude::DebugName;

thread_local! {
    /// How many guarded functions are running on this thread, one inside
    /// the other (an observer triggered from an exclusive system).
    static RUNNING: Cell<u32> = const { Cell::new(0) };
    /// The panic the hook saw while one was running: message and place.
    static CAUGHT: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// How many times Play started in this program (the editor's Editing ->
/// Playing; a game that just runs stays at 0).
static PLAYS: AtomicU64 = AtomicU64::new(0);

/// `OnTransition { Editing -> Playing }`: Play starts, so the functions that
/// panicked in the last Play get to run again.
pub fn play_started() {
    PLAYS.fetch_add(1, Ordering::Relaxed);
}

/// For the program's panic hook, first thing: true when the panic happened
/// inside a guarded script function on this thread. It is then noted for the
/// guard (which reports it) and the hook should do nothing more.
pub fn note_guarded_panic(info: &PanicHookInfo) -> bool {
    if RUNNING.with(Cell::get) == 0 {
        return false;
    }
    let message = info.payload_as_str().unwrap_or("(no message)");
    let text = match info.location() {
        Some(at) => format!("{message} ({}:{}:{})", at.file(), at.line(), at.column()),
        None => message.to_string(),
    };
    CAUGHT.with(|caught| *caught.borrow_mut() = Some(text));
    true
}

/// A panic hook for a program without one of its own (the player): panics
/// inside guarded script functions stay quiet, every other panic goes to the
/// hook that was there.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !note_guarded_panic(info) {
            previous(info);
        }
    }));
}

/// Run `call`; a panic inside comes back as its message and place.
fn catching<T>(call: impl FnOnce() -> T) -> Result<T, String> {
    RUNNING.with(|running| running.set(running.get() + 1));
    let result = catch_unwind(AssertUnwindSafe(call));
    RUNNING.with(|running| running.set(running.get() - 1));
    result.map_err(|payload| CAUGHT.with(|caught| caught.borrow_mut().take()).unwrap_or_else(|| payload_text(&*payload)))
}

/// A panic's message when no hook noted it (a program without the hook).
fn payload_text(payload: &(dyn Any + Send)) -> String {
    match (payload.downcast_ref::<&str>(), payload.downcast_ref::<String>()) {
        (Some(text), _) => (*text).to_string(),
        (_, Some(text)) => text.clone(),
        _ => "(no message)".to_string(),
    }
}

/// Bevy's errors for parameters that can't be in one function, in plain words.
fn setup_hint(panic: &str) -> &'static str {
    if panic.contains("B0001") {
        " In plain words: two parameters of this function reach the same component and at least one changes it \
         (`&mut`). Use one query for both, or add `Without<..>` to one so they can never meet on the same object."
    } else if panic.contains("B0002") {
        " In plain words: the function asks for the same resource twice, once to change it (`ResMut`). Keep one."
    } else {
        ""
    }
}

/// Whether a guarded function runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GuardState {
    Working,
    /// Setting it up panicked: it never runs.
    Unusable,
    /// It panicked in the Play with this number ([`PLAYS`]): skipped until
    /// another Play starts.
    PanickedInPlay(u64),
}

impl GuardState {
    /// May the function run in the Play numbered `play`? A function that
    /// panicked in an earlier Play is `Working` again.
    fn may_run(&mut self, play: u64) -> bool {
        match *self {
            GuardState::Working => true,
            GuardState::Unusable => false,
            GuardState::PanickedInPlay(then) if then == play => false,
            GuardState::PanickedInPlay(_) => {
                *self = GuardState::Working;
                true
            }
        }
    }
}

/// A system with the guard around it (see the module docs). To the schedule
/// it is the system inside: same name, same sets (so `after = other_function`
/// still orders), same data access.
pub struct Guarded<S: System> {
    system: S,
    state: GuardState,
}

impl<S: System> Guarded<S> {
    fn new(system: S) -> Self {
        Self { system, state: GuardState::Working }
    }

    /// What the caller gets instead of a result: "did not run", which
    /// schedules, observers and one-shot calls take without an error.
    fn skipped() -> RunSystemError {
        RunSystemError::Skipped(SystemParamValidationError::skipped::<S>(
            "this script function panicked earlier and is switched off",
        ))
    }
}

/// A script's system (`#[system(..)]`, `#[scene_gizmos]`) with the guard.
pub fn guarded<M, F: IntoSystem<(), (), M>>(function: F) -> Guarded<F::System> {
    Guarded::new(IntoSystem::into_system(function))
}

/// A script's function with an input (`#[ui_callback]`: `In<UiCallArgs>`)
/// with the guard.
pub fn guarded_with_input<I: SystemInput + 'static, M, F: IntoSystem<I, (), M>>(function: F) -> Guarded<F::System> {
    Guarded::new(IntoSystem::into_system(function))
}

/// A script's observer (`#[observer]`) with the guard.
pub fn guarded_observer<E: Event, B: Bundle, M, F: IntoObserverSystem<E, B, M>>(
    function: F,
) -> Guarded<<F as IntoObserverSystem<E, B, M>>::System> {
    Guarded::new(IntoObserverSystem::into_system(function))
}

impl<S: System> System for Guarded<S> {
    type In = S::In;
    type Out = S::Out;

    fn name(&self) -> DebugName {
        self.system.name()
    }

    fn system_type(&self) -> TypeId {
        self.system.system_type()
    }

    fn flags(&self) -> SystemStateFlags {
        self.system.flags()
    }

    unsafe fn run_unsafe(&mut self, input: SystemIn<'_, Self>, world: UnsafeWorldCell) -> Result<Self::Out, RunSystemError> {
        let play = PLAYS.load(Ordering::Relaxed);
        if !self.state.may_run(play) {
            return Err(Self::skipped());
        }
        let system = &mut self.system;
        // SAFETY: the caller's guarantees for this system are those of the system inside.
        match catching(move || unsafe { system.run_unsafe(input, world) }) {
            Ok(result) => result,
            Err(panic) => {
                self.state = GuardState::PanickedInPlay(play);
                error!(
                    "{} panicked: {panic}. This function is switched off until Play starts again; the rest goes on.",
                    self.system.name()
                );
                Err(Self::skipped())
            }
        }
    }

    fn apply_deferred(&mut self, world: &mut World) {
        // Set-up failed: the system inside has no state to apply.
        if self.state == GuardState::Unusable {
            return;
        }
        let system = &mut self.system;
        if let Err(panic) = catching(|| system.apply_deferred(world)) {
            error!(
                "{}: one of its commands panicked: {panic}. Its remaining commands of this frame were dropped.",
                self.system.name()
            );
        }
    }

    fn queue_deferred(&mut self, world: DeferredWorld) {
        if self.state != GuardState::Unusable {
            self.system.queue_deferred(world);
        }
    }

    fn initialize(&mut self, world: &mut World) -> FilteredAccessSet {
        if self.state == GuardState::Unusable {
            return FilteredAccessSet::new();
        }
        let system = &mut self.system;
        match catching(|| system.initialize(world)) {
            Ok(access) => access,
            Err(panic) => {
                self.state = GuardState::Unusable;
                error!("{} can't run: {panic}{}", self.system.name(), setup_hint(&panic));
                // It never runs, so it reaches nothing.
                FilteredAccessSet::new()
            }
        }
    }

    fn check_change_tick(&mut self, check: CheckChangeTicks) {
        self.system.check_change_tick(check);
    }

    fn default_system_sets(&self) -> Vec<InternedSystemSet> {
        self.system.default_system_sets()
    }

    fn get_last_run(&self) -> Tick {
        self.system.get_last_run()
    }

    fn set_last_run(&mut self, last_run: Tick) {
        self.system.set_last_run(last_run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Ran {
        fine: u32,
        ordered: Vec<&'static str>,
        risky: u32,
        observed: u32,
    }

    #[derive(Component)]
    struct Marker;

    /// Bevy's B0001: two queries that can meet on one object's Transform.
    fn conflicting(_all: Query<&mut Transform>, _marked: Query<&Transform, With<Marker>>) {}

    fn fine(mut ran: ResMut<Ran>) {
        ran.fine += 1;
    }

    /// The set-up panic of a broken function is caught: the app runs, the
    /// other functions run, the broken one never does.
    #[test]
    fn a_function_with_conflicting_parameters_does_not_stop_the_app() {
        let mut app = App::new();
        app.init_resource::<Ran>().add_systems(Update, (guarded(conflicting), guarded(fine)));
        app.update();
        app.update();
        assert_eq!(app.world().resource::<Ran>().fine, 2);
    }

    fn first(mut ran: ResMut<Ran>) {
        ran.ordered.push("first");
    }

    fn second(mut ran: ResMut<Ran>) {
        ran.ordered.push("second");
    }

    /// `after = first` names the function: the guarded system is in the
    /// function's own set, so the order holds.
    #[test]
    fn guarded_systems_keep_their_order() {
        let mut app = App::new();
        app.init_resource::<Ran>().add_systems(Update, (guarded(second).after(first), guarded(first)));
        app.update();
        assert_eq!(app.world().resource::<Ran>().ordered, vec!["first", "second"]);
    }

    /// Counts its runs, then panics (always: whether it runs again after a
    /// Play start is `GuardState::may_run`, tested below with numbers).
    fn risky(mut ran: ResMut<Ran>, mut commands: Commands) {
        ran.risky += 1;
        commands.spawn(Marker);
        let nothing: Option<u32> = None;
        nothing.expect("there is nothing here");
    }

    #[test]
    fn a_panicking_function_is_reported_and_the_frame_goes_on() {
        let mut app = App::new();
        app.init_resource::<Ran>().add_systems(Update, (guarded(risky), guarded(fine)));
        app.update();
        app.update();
        let ran = app.world().resource::<Ran>();
        assert_eq!(ran.fine, 2, "the other function ran in both frames");
        assert!(ran.risky >= 1);
    }

    #[test]
    fn a_function_that_panicked_runs_again_in_the_next_play() {
        let mut state = GuardState::Working;
        assert!(state.may_run(3));
        state = GuardState::PanickedInPlay(3);
        assert!(!state.may_run(3), "switched off for the rest of that Play");
        assert!(state.may_run(4), "the next Play");
        assert_eq!(state, GuardState::Working);
        let mut broken = GuardState::Unusable;
        assert!(!broken.may_run(4) && !broken.may_run(5), "set-up failed: never");
    }

    #[derive(Event)]
    struct Hit;

    fn on_hit(_hit: On<Hit>, mut ran: ResMut<Ran>) {
        ran.observed += 1;
        panic!("the observer broke");
    }

    fn broken_observer(_hit: On<Hit>, _a: Query<&mut Transform>, _b: Query<&mut Transform>) {}

    /// Observers: one whose parameters conflict is refused when it is added,
    /// one that panics is caught when it runs.
    #[test]
    fn observers_are_guarded() {
        let mut app = App::new();
        app.init_resource::<Ran>();
        app.add_observer(guarded_observer(broken_observer));
        app.add_observer(guarded_observer(on_hit));
        app.world_mut().trigger(Hit);
        app.world_mut().trigger(Hit);
        assert!(app.world().resource::<Ran>().observed >= 1);
    }

    fn with_input(input: In<u32>, mut ran: ResMut<Ran>) {
        ran.fine += input.0;
        panic!("the callback broke");
    }

    /// A one-shot function (a UI callback): the call comes back as "did not
    /// run" instead of a panic.
    #[test]
    fn one_shot_functions_are_guarded() {
        let mut world = World::new();
        world.init_resource::<Ran>();
        let id = world.register_system(guarded_with_input::<In<u32>, _, _>(with_input));
        assert!(world.run_system_with(id, 5).is_err());
        assert_eq!(world.resource::<Ran>().fine, 5);
    }

    #[test]
    fn hints_for_bevys_parameter_errors() {
        assert!(setup_hint("error[B0001]: Query<&mut Transform> in system x conflicts").contains("Without"));
        assert!(setup_hint("error[B0002]: ResMut<Score> in system x conflicts").contains("ResMut"));
        assert_eq!(setup_hint("something else"), "");
        assert_eq!(payload_text(&"text"), "text");
        assert_eq!(payload_text(&String::from("owned")), "owned");
    }
}
