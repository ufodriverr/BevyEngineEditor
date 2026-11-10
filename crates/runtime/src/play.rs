//! Simulation state and the built-in behaviours that run while playing.

use bevy::prelude::*;

use crate::components::*;

/// Whether the game simulation is running.
///
/// The editor starts in `Editing`; a standalone game (the player) goes straight to `Playing`.
#[derive(States, Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect)]
pub enum SimulationState {
    #[default]
    Editing,
    Playing,
    Paused,
}

/// What plugins take apart when the editor's Stop puts the scene back, before
/// it removes the rest of what Play added component by component (in no
/// particular order). A plugin whose components must go in a set order
/// registers it here: physics removes its colliders before their links to
/// the bodies (see `editor_physics`).
#[derive(Resource, Default)]
pub struct StopCleanup(Vec<fn(&mut World)>);

impl StopCleanup {
    /// Register a cleanup (in `Plugin::build`).
    pub fn add(app: &mut App, cleanup: fn(&mut World)) {
        app.world_mut().get_resource_or_init::<StopCleanup>().0.push(cleanup);
    }

    /// Run every cleanup (the editor's Stop, before restoring the scene).
    pub fn run(world: &mut World) {
        let all = world.get_resource::<StopCleanup>().map(|c| c.0.clone()).unwrap_or_default();
        for cleanup in all {
            cleanup(world);
        }
    }
}

/// Run condition: the simulation is running (not editing, not paused).
pub fn is_playing(state: Res<State<SimulationState>>) -> bool {
    *state.get() == SimulationState::Playing
}

/// How long the game has been playing (Rhai's `play_time()`): the game's
/// time (`Time<Virtual>`: Project Settings ▸ Time's time scale applies,
/// Paused doesn't count) since Play started. Zero at the first frame of a
/// Play; a scene switch while playing doesn't reset it (as Rhai's doesn't).
/// In the player it counts from the start. Set in `First`, so every game
/// schedule of a frame reads that frame's value.
///
/// ```ignore
/// fn blink(play: Res<PlayTime>, mut lights: Query<&mut PointLight>) {
///     let on = play.elapsed_secs() % 1.0 < 0.5;
///     for mut l in &mut lights { l.intensity = if on { 1000.0 } else { 0.0 }; }
/// }
/// ```
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq)]
pub struct PlayTime {
    elapsed: std::time::Duration,
}

impl PlayTime {
    /// Time played since Play started.
    pub fn elapsed(&self) -> std::time::Duration {
        self.elapsed
    }

    /// Seconds played since Play started.
    pub fn elapsed_secs(&self) -> f32 {
        self.elapsed.as_secs_f32()
    }

    /// Seconds played since Play started, as `f64` (for long sessions).
    pub fn elapsed_secs_f64(&self) -> f64 {
        self.elapsed.as_secs_f64()
    }
}

/// `First`, after Bevy's clocks, while playing: this frame's game time.
pub fn advance_play_time(time: Res<Time<Virtual>>, mut play: ResMut<PlayTime>) {
    play.elapsed += time.delta();
}

/// `OnTransition { Editing -> Playing }`: a new Play starts at zero (a
/// resume from Paused keeps counting).
pub fn restart_play_time(mut play: ResMut<PlayTime>) {
    *play = PlayTime::default();
}

/// [`PlayTime`] and its two systems (part of `RuntimePlugin`).
pub fn build_play_time(app: &mut App) {
    app.init_resource::<PlayTime>()
        .add_systems(First, advance_play_time.after(bevy::time::TimeSystems).run_if(is_playing))
        .add_systems(OnTransition { exited: SimulationState::Editing, entered: SimulationState::Playing }, restart_play_time);
}

/// Unity's `Start` for game code: a schedule of the main loop that runs
/// after input and state transitions and before the fixed steps and
/// `Update`. A script's start system goes here with an `Added<T>` filter
/// (`#[system(Start)] fn start(new: Query<&mut Spinner, Added<Spinner>>)`):
/// it sees every object once at each Play, and an object spawned while
/// playing on the next frame, before that object's first `FixedUpdate` or
/// `Update`. Commands apply when the schedule ends, so what a start system
/// inserts is there for `Update` in the same frame.
///
/// Like every schedule of the main loop, game systems in it run only while
/// playing. (Bevy's `Startup` is something else: it runs once when the app
/// starts, which in the editor is when the editor opens.)
#[derive(bevy::ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Start;

/// [`Start`] in the main loop (part of `RuntimePlugin`, which is added
/// before a game's plugins: its systems are then the game's like any other
/// frame schedule's). Without a main loop (a bare test app) nothing is done.
pub fn build_start_schedule(app: &mut App) {
    app.init_schedule(Start);
    if let Some(mut order) = app.world_mut().get_resource_mut::<bevy::app::MainScheduleOrder>() {
        order.insert_before(bevy::app::RunFixedMainLoop, Start);
    }
}

/// Project Settings ▸ Time: the fixed timestep always, the time scale only
/// while playing (the editor itself runs at real speed).
pub fn apply_time_settings(
    settings: Option<Res<crate::project::GameSettings>>,
    state: Option<Res<State<SimulationState>>>,
    mut fixed: ResMut<Time<Fixed>>,
    mut virt: ResMut<Time<Virtual>>,
) {
    let Some(settings) = settings else { return };
    if !settings.is_changed() && !state.as_ref().is_some_and(|s| s.is_changed()) {
        return;
    }
    let step = settings.time.fixed_timestep.clamp(0.0005, 1.0);
    if (fixed.timestep().as_secs_f64() - step).abs() > 1e-9 {
        fixed.set_timestep_seconds(step);
    }
    let playing = state.is_none_or(|s| *s.get() == SimulationState::Playing);
    let speed = if playing { settings.time.time_scale.clamp(0.0, 100.0) as f32 } else { 1.0 };
    if virt.relative_speed() != speed {
        virt.set_relative_speed(speed);
    }
    let max_delta = std::time::Duration::from_secs_f64(settings.time.maximum_delta.clamp(0.01, 10.0));
    if virt.max_delta() != max_delta {
        virt.set_max_delta(max_delta);
    }
}

/// Project Settings > Time > Target Frame Rate, while playing (Unity's
/// targetFrameRate): the frame waits out what is left of its share of a
/// second. Frame pacing is about time itself, so the end of the last frame
/// is kept (no event says "a frame's worth of time has passed").
pub fn limit_frame_rate(
    settings: Option<Res<crate::project::GameSettings>>,
    state: Option<Res<State<SimulationState>>>,
    mut last_end: Local<Option<std::time::Instant>>,
) {
    let target = settings.map_or(0, |s| s.time.target_frame_rate);
    let playing = state.is_none_or(|s| *s.get() == SimulationState::Playing);
    if target > 0
        && playing
        && let Some(prev) = *last_end
    {
        let frame = std::time::Duration::from_secs_f64(1.0 / f64::from(target));
        let until = prev + frame;
        // Sleep most of it (Windows sleeps in ~1 ms steps), spin the rest.
        let now = std::time::Instant::now();
        if until > now + std::time::Duration::from_millis(2) {
            std::thread::sleep(until - now - std::time::Duration::from_millis(1));
        }
        while std::time::Instant::now() < until {
            std::hint::spin_loop();
        }
    }
    *last_end = Some(std::time::Instant::now());
}

pub fn pause_virtual_time_on_pause(mut time: ResMut<Time<Virtual>>) {
    time.pause();
}

pub fn unpause_virtual_time(mut time: ResMut<Time<Virtual>>) {
    time.unpause();
}

pub fn record_oscillator_origins(
    mut commands: Commands,
    q: Query<(Entity, &Transform), (With<Oscillator>, Without<OscillatorOrigin>)>,
) {
    for (e, t) in &q {
        commands.entity(e).insert(OscillatorOrigin(t.translation));
    }
}

pub fn clear_oscillator_origins(mut commands: Commands, q: Query<Entity, With<OscillatorOrigin>>) {
    for e in &q {
        commands.entity(e).remove::<OscillatorOrigin>();
    }
}

pub fn run_rotators(time: Res<Time>, mut q: Query<(&Rotator, &mut Transform)>) {
    for (r, mut t) in &mut q {
        let axis = r.axis.try_normalize().unwrap_or(Vec3::Y);
        t.rotate(Quat::from_axis_angle(axis, r.degrees_per_second.to_radians() * time.delta_secs()));
    }
}

pub fn run_oscillators(time: Res<Time>, mut q: Query<(&Oscillator, &OscillatorOrigin, &mut Transform)>) {
    let t_now = time.elapsed_secs();
    for (o, origin, mut t) in &mut q {
        let axis = o.axis.try_normalize().unwrap_or(Vec3::Y);
        let offset = (t_now * o.frequency_hz * std::f32::consts::TAU).sin() * o.amplitude;
        t.translation = origin.0 + axis * offset;
    }
}

pub fn run_movers(time: Res<Time>, mut q: Query<(&Mover, &mut Transform)>) {
    for (m, mut t) in &mut q {
        t.translation += m.velocity * time.delta_secs();
    }
}

/// The project's Move action (WASD, arrows, the left stick) on the XZ plane;
/// Jump / Crouch up and down.
pub fn run_keyboard_controllers(
    time: Res<Time>,
    actions: Res<crate::input_actions::InputActions>,
    mut q: Query<(&KeyboardController, &mut Transform)>,
) {
    // The built-in controller's actions are optional (a project without
    // Crouch just doesn't go down): read without reporting a missing one.
    let value = |name: &str| actions.get(name).map_or(Vec2::ZERO, |s| s.value);
    let m = value("Move");
    // The action's y is forward: -Z.
    let dir = Vec3::new(m.x, 0.0, -m.y);
    let vertical = value("Jump").x - value("Crouch").x;
    for (c, mut t) in &mut q {
        let mut d = dir;
        if c.allow_vertical {
            d.y = vertical;
        }
        if d == Vec3::ZERO {
            continue;
        }
        // Keys give full speed, a half-tilted stick half.
        let d = d.clamp_length_max(1.0);
        t.translation += d * c.speed * time.delta_secs();
        let flat = Vec3::new(d.x, 0.0, d.z);
        if c.face_movement && flat.length_squared() > 1e-4 {
            let target = t.translation + flat;
            t.look_at(target, Vec3::Y);
        }
    }
}

pub fn run_follow_targets(
    time: Res<Time>,
    targets: Query<(&Name, &GlobalTransform)>,
    mut q: Query<(&FollowTarget, &mut Transform)>,
) {
    for (f, mut t) in &mut q {
        if f.target.is_empty() {
            continue;
        }
        let Some((_, target)) = targets.iter().find(|(n, _)| n.as_str() == f.target) else {
            continue;
        };
        let target_pos = target.translation();
        let desired = target_pos + f.offset;
        if f.smoothing > 0.0 {
            let k = 1.0 - (-f.smoothing * time.delta_secs()).exp();
            t.translation = t.translation.lerp(desired, k);
        } else {
            t.translation = desired;
        }
        if f.look_at && (target_pos - t.translation).length_squared() > 1e-6 {
            t.look_at(target_pos, Vec3::Y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// 100 ms of game time per frame.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(Duration::from_millis(100)))
            .insert_state(SimulationState::Editing);
        build_play_time(&mut app);
        app
    }

    fn switch_to(app: &mut App, state: SimulationState) {
        app.world_mut().resource_mut::<NextState<SimulationState>>().set(state);
        app.update();
    }

    fn played(app: &App) -> f64 {
        app.world().resource::<PlayTime>().elapsed_secs_f64()
    }

    fn assert_played(app: &App, secs: f64, why: &str) {
        assert!((played(app) - secs).abs() < 1e-6, "{why}: {} s, expected {secs} s", played(app));
    }

    #[test]
    fn play_time_counts_play_only() {
        let mut app = app();
        app.update();
        app.update();
        assert_played(&app, 0.0, "editing doesn't count");
        switch_to(&mut app, SimulationState::Playing);
        assert_played(&app, 0.0, "zero at the first frame of Play");
        app.update();
        app.update();
        assert_played(&app, 0.2, "two frames later");
        // The frame Pause is pressed still played (its clock ran before the
        // state changed); paused frames don't count, nor does a resume restart.
        switch_to(&mut app, SimulationState::Paused);
        assert_played(&app, 0.3, "the pausing frame");
        app.update();
        app.update();
        assert_played(&app, 0.3, "paused");
        switch_to(&mut app, SimulationState::Playing);
        assert_played(&app, 0.3, "the resuming frame");
        app.update();
        assert_played(&app, 0.4, "playing again");
        // Stop, then a new Play starts at zero.
        switch_to(&mut app, SimulationState::Editing);
        app.update();
        switch_to(&mut app, SimulationState::Playing);
        assert_played(&app, 0.0, "a new Play");
        app.update();
        assert_played(&app, 0.1, "a frame into the new Play");
    }

    #[test]
    fn play_time_follows_the_game_clock() {
        let mut world = World::new();
        world.init_resource::<Time<Virtual>>();
        world.init_resource::<PlayTime>();
        let mut frame = Schedule::default();
        frame.add_systems(advance_play_time);
        world.resource_mut::<Time<Virtual>>().advance_by(Duration::from_millis(250));
        frame.run(&mut world);
        world.resource_mut::<Time<Virtual>>().advance_by(Duration::from_millis(500));
        frame.run(&mut world);
        assert_eq!(world.resource::<PlayTime>().elapsed(), Duration::from_millis(750));
        assert_eq!(world.resource::<PlayTime>().elapsed_secs(), 0.75);
        let mut restart = Schedule::default();
        restart.add_systems(restart_play_time);
        restart.run(&mut world);
        assert_eq!(world.resource::<PlayTime>().elapsed(), Duration::ZERO);
    }

    /// Start runs before the fixed steps and Update of the same frame, and
    /// what it spawns or inserts is there when they run.
    #[test]
    fn start_comes_before_fixed_update_and_update() {
        #[derive(Component)]
        struct Started;
        #[derive(Resource, Default)]
        struct Seen(Vec<&'static str>);

        let mut app = App::new();
        build_start_schedule(&mut app);
        app.init_resource::<Seen>()
            .add_systems(Start, |mut commands: Commands, mut seen: ResMut<Seen>| {
                commands.spawn(Started);
                seen.0.push("start");
            })
            .add_systems(Update, |started: Query<&Started>, mut seen: ResMut<Seen>| {
                seen.0.push(if started.is_empty() { "update, nothing started" } else { "update, started" });
            });
        let order = app.world().resource::<bevy::app::MainScheduleOrder>();
        let at = |label: bevy::ecs::schedule::InternedScheduleLabel| order.labels.iter().position(|l| *l == label).unwrap();
        use bevy::ecs::schedule::ScheduleLabel;
        assert!(at(Start.intern()) < at(bevy::app::RunFixedMainLoop.intern()), "before the fixed steps");
        assert!(at(PreUpdate.intern()) < at(Start.intern()), "after input (and after state transitions, which sit before the fixed steps too)");
        app.update();
        assert_eq!(app.world().resource::<Seen>().0, ["start", "update, started"]);
    }
}
