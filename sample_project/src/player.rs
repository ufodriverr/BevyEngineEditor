//! Simple player controller (`scripts/player.rhai` in Rust): WASD / arrow
//! keys to move, Space to jump. Touch objects whose name starts with "Coin"
//! to collect them. (A physics-based character uses CharacterController3d.)

use engine::prelude::*;

/// Walks with the keys, jumps with Space, collects coins.
#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct Player {
    /// Walking speed, units per second.
    pub speed: f32,
}

impl Default for Player {
    fn default() -> Self {
        Self { speed: 5.0 }
    }
}

/// The jump and the score (runtime only).
#[derive(Component, Reflect, Default)]
#[reflect(Component, LiveState)]
pub struct PlayerState {
    /// Up (+) or down (-), units per second.
    pub vertical_speed: f32,
    pub score: u32,
}

/// Speed at the start of a jump, units per second.
const JUMP_SPEED: f32 = 6.0;
/// Pull down, units per second squared.
const GRAVITY: f32 = 15.0;
/// The player's height when standing (the ground is y = 0, the player 1 unit tall).
const STANDING_Y: f32 = 0.5;
/// How far above STANDING_Y still counts as standing (a jump can start).
const STANDING_TOLERANCE: f32 = 0.01;
/// Objects whose name starts with this are coins.
const COIN_PREFIX: &str = "Coin";
/// A coin this close (world units) is collected.
const PICKUP_DISTANCE: f32 = 1.0;

/// Start: see spinner.rs.
#[system(Update)]
fn start_players(mut commands: Commands, new: Query<Entity, (With<Player>, Without<PlayerState>)>) {
    for player in &new {
        commands.entity(player).insert(PlayerState::default());
    }
}

#[system(Update, after = start_players)]
fn move_player(
    mut commands: Commands,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut players: Query<(&Player, &mut PlayerState, &mut Transform)>,
    coins: Query<(Entity, &Name, &GlobalTransform)>,
) {
    let dt = time.delta_secs();
    for (player, mut state, mut transform) in &mut players {
        let x = axis(&keys, KeyCode::KeyA, KeyCode::KeyD) + axis(&keys, KeyCode::ArrowLeft, KeyCode::ArrowRight);
        let z = axis(&keys, KeyCode::KeyW, KeyCode::KeyS) + axis(&keys, KeyCode::ArrowUp, KeyCode::ArrowDown);
        let dir = Vec3::new(x, 0.0, z);
        if dir.length() > 0.01 {
            let dir = dir.normalize();
            transform.translation += dir * player.speed * dt;
            let ahead = transform.translation + dir;
            transform.look_at(ahead, Vec3::Y);
        }

        // Jump and gravity, the ground at STANDING_Y.
        if keys.just_pressed(KeyCode::Space) && transform.translation.y <= STANDING_Y + STANDING_TOLERANCE {
            state.vertical_speed = JUMP_SPEED;
        }
        state.vertical_speed -= GRAVITY * dt;
        transform.translation.y = (transform.translation.y + state.vertical_speed * dt).max(STANDING_Y);
        if transform.translation.y <= STANDING_Y {
            state.vertical_speed = 0.0;
        }

        for (coin, name, at) in &coins {
            if name.as_str().starts_with(COIN_PREFIX) && transform.translation.distance(at.translation()) < PICKUP_DISTANCE {
                commands.entity(coin).try_despawn();
                state.score += 1;
                info!("Coin collected! Score: {}", state.score);
            }
        }
    }
}

/// -1, 0 or +1 from two keys (the Rhai `axis("A", "D")`).
fn axis(keys: &ButtonInput<KeyCode>, negative: KeyCode, positive: KeyCode) -> f32 {
    (keys.pressed(positive) as i8 - keys.pressed(negative) as i8) as f32
}
