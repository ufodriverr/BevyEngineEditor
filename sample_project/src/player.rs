//! Simple player controller: WASD / arrow keys to move, Space to jump.
//! Collect objects whose name starts with "Coin" by touching them.

use engine::prelude::*;

#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct Player {
    /// Walking speed, units per second.
    pub speed: f32,
    /// Up (+) or down (-), units per second.
    #[reflect(ignore)]
    vertical_speed: f32,
    #[reflect(ignore)]
    score: u32,
}

impl Default for Player {
    fn default() -> Self {
        Self { speed: 5.0, vertical_speed: 0.0, score: 0 }
    }
}

const JUMP_SPEED: f32 = 6.0;
const GRAVITY: f32 = 15.0;
/// The player's height when standing (the ground is y = 0, the player 1 unit tall).
const STANDING_Y: f32 = 0.5;

#[system(Update)]
fn start_player(mut players: Query<&mut Player, Added<Player>>) {
    for mut player in &mut players {
        player.vertical_speed = 0.0;
        player.score = 0;
    }
}

#[system(Update, after = start_player)]
fn move_player(
    mut commands: Commands,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    objects: SceneObjects,
    coins: Query<&GlobalTransform>,
    mut players: Query<(&mut Player, &mut Transform)>,
) {
    let dt = time.delta_secs();
    for (mut player, mut transform) in &mut players {
        let x = keys.axis(KeyCode::KeyA, KeyCode::KeyD) + keys.axis(KeyCode::ArrowLeft, KeyCode::ArrowRight);
        let z = keys.axis(KeyCode::KeyW, KeyCode::KeyS) + keys.axis(KeyCode::ArrowUp, KeyCode::ArrowDown);
        let dir = Vec3::new(x, 0.0, z);
        if dir.length() > 0.01 {
            let dir = dir.normalize();
            transform.translation += dir * player.speed * dt;
            let ahead = transform.translation + dir;
            transform.look_at(ahead, Vec3::Y);
        }

        // Jump and gravity, the ground at STANDING_Y.
        if keys.just_pressed(KeyCode::Space) && transform.translation.y <= STANDING_Y + 0.01 {
            player.vertical_speed = JUMP_SPEED;
        }
        player.vertical_speed -= GRAVITY * dt;
        transform.translation.y = (transform.translation.y + player.vertical_speed * dt).max(STANDING_Y);
        if transform.translation.y <= STANDING_Y {
            player.vertical_speed = 0.0;
        }

        for coin in objects.find_all("Coin") {
            if coins.get(coin).is_ok_and(|at| at.translation().distance(transform.translation) < 1.0) {
                commands.entity(coin).despawn();
                player.score += 1;
                info!("Coin collected! Score: {}", player.score);
            }
        }
    }
}
