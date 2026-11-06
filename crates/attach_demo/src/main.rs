//! A tiny "existing game" used to test attaching the editor.
//!
//! `cargo run -p attach_demo -- --editor` opens the editor in a second window,
//! showing the game's live entities, components, systems, resources and state.
//!
//! The integration is the three lines marked EDITOR below — the same lines you
//! add to any Bevy 0.19 game.

use bevy::prelude::*;

#[derive(States, Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect)]
enum GameState {
    #[default]
    Playing,
    GameOver,
}

/// The player cube. Move with WASD / arrows.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Player {
    speed: f32,
}

/// Enemies chase the player.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Enemy {
    speed: f32,
    /// Seconds until this enemy changes target offset.
    wobble: f32,
}

/// Not reflected on purpose: the editor shows it by name and size only.
#[derive(Component)]
#[allow(dead_code)]
struct Health(i32);

/// Points for staying alive.
#[derive(Resource, Reflect, Default)]
#[reflect(Resource)]
struct Score {
    value: f32,
    best: f32,
}

#[derive(Resource)]
#[allow(dead_code)]
struct EnemyMaterial(Handle<StandardMaterial>);

fn main() {
    let mut app = App::new();
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window { title: "Attach Demo (game)".into(), ..default() }),
        ..default()
    }))
    .init_state::<GameState>()
    .init_resource::<Score>()
    .register_type::<Score>()
    .add_systems(Startup, setup)
    .add_systems(Update, (move_player, chase_player, check_caught).run_if(in_state(GameState::Playing)))
    .add_systems(FixedUpdate, tick_score.run_if(in_state(GameState::Playing)))
    .add_systems(OnEnter(GameState::GameOver), game_over)
    .add_systems(Update, restart.run_if(in_state(GameState::GameOver)));

    // `--fps` logs the frame rate every second (to compare with and without the editor).
    if std::env::args().any(|a| a == "--fps") {
        app.add_plugins((
            bevy::diagnostic::FrameTimeDiagnosticsPlugin::default(),
            bevy::diagnostic::LogDiagnosticsPlugin::default(),
        ));
    }

    // EDITOR: only with `--editor` or BEVY_EDITOR=1, so normal runs are untouched.
    #[cfg(feature = "editor")]
    if let Some(editor) = editor::EditorPlugin::attached_if_requested() {
        app.add_plugins(editor);
    }

    app.run();
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((Camera3d::default(), Transform::from_xyz(0.0, 14.0, 12.0).looking_at(Vec3::ZERO, Vec3::Y)));
    commands.spawn((
        DirectionalLight { shadow_maps_enabled: true, illuminance: 9000.0, ..default() },
        Transform::from_xyz(3.0, 10.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Name::new("Arena"),
        Mesh3d(meshes.add(Plane3d::default().mesh().size(24.0, 24.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.25, 0.3, 0.35))),
    ));
    commands.spawn((
        Name::new("Player"),
        Player { speed: 7.0 },
        Health(3),
        Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.2, 0.7, 1.0))),
        Transform::from_xyz(0.0, 0.5, 0.0),
    ));
    let enemy_mat = materials.add(Color::srgb(0.9, 0.25, 0.2));
    let enemy_mesh = meshes.add(Sphere::new(0.45));
    for i in 0..6 {
        let a = i as f32 / 6.0 * std::f32::consts::TAU;
        commands.spawn((
            Enemy { speed: 2.0 + i as f32 * 0.3, wobble: 0.0 },
            Health(1),
            Mesh3d(enemy_mesh.clone()),
            MeshMaterial3d(enemy_mat.clone()),
            Transform::from_xyz(a.cos() * 10.0, 0.45, a.sin() * 10.0),
        ));
    }
    commands.insert_resource(EnemyMaterial(enemy_mat));
}

fn move_player(time: Res<Time>, keys: Res<ButtonInput<KeyCode>>, mut q: Query<(&Player, &mut Transform)>) {
    let mut dir = Vec3::ZERO;
    if keys.any_pressed([KeyCode::KeyW, KeyCode::ArrowUp]) {
        dir.z -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyS, KeyCode::ArrowDown]) {
        dir.z += 1.0;
    }
    if keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]) {
        dir.x -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]) {
        dir.x += 1.0;
    }
    for (p, mut t) in &mut q {
        t.translation += dir.normalize_or_zero() * p.speed * time.delta_secs();
        t.translation = t.translation.clamp(Vec3::new(-11.5, 0.5, -11.5), Vec3::new(11.5, 0.5, 11.5));
    }
}

fn chase_player(
    time: Res<Time>,
    player: Query<&Transform, (With<Player>, Without<Enemy>)>,
    mut enemies: Query<(&mut Enemy, &mut Transform)>,
) {
    let Ok(target) = player.single() else { return };
    for (mut e, mut t) in &mut enemies {
        e.wobble += time.delta_secs();
        let side = Vec3::new((e.wobble * 1.7).sin(), 0.0, (e.wobble * 1.3).cos()) * 0.4;
        let dir = (target.translation - t.translation + side).with_y(0.0).normalize_or_zero();
        t.translation += dir * e.speed * time.delta_secs();
    }
}

fn check_caught(
    player: Query<&Transform, With<Player>>,
    enemies: Query<&Transform, With<Enemy>>,
    mut next: ResMut<NextState<GameState>>,
) {
    let Ok(p) = player.single() else { return };
    if enemies.iter().any(|e| e.translation.distance(p.translation) < 0.9) {
        next.set(GameState::GameOver);
    }
}

fn tick_score(time: Res<Time>, mut score: ResMut<Score>) {
    score.value += time.delta_secs();
    score.best = score.best.max(score.value);
}

fn game_over(score: Res<Score>) {
    info!("Caught! Survived {:.1}s (best {:.1}s). Press R to restart.", score.value, score.best);
}

fn restart(
    keys: Res<ButtonInput<KeyCode>>,
    mut score: ResMut<Score>,
    mut next: ResMut<NextState<GameState>>,
    mut player: Query<&mut Transform, (With<Player>, Without<Enemy>)>,
    mut enemies: Query<&mut Transform, With<Enemy>>,
) {
    if !keys.just_pressed(KeyCode::KeyR) {
        return;
    }
    score.value = 0.0;
    for mut t in &mut player {
        t.translation = Vec3::new(0.0, 0.5, 0.0);
    }
    for (i, mut t) in enemies.iter_mut().enumerate() {
        let a = i as f32 / 6.0 * std::f32::consts::TAU;
        t.translation = Vec3::new(a.cos() * 10.0, 0.45, a.sin() * 10.0);
    }
    next.set(GameState::Playing);
}
