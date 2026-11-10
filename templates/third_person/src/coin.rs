//! A coin: it spins, and the player collects it by touching it.
//!
//! A coin object has a Collider with "Sensor" on (Unity's Is Trigger): things
//! pass through it, and the engine sends a TriggerEnter event when something
//! starts to overlap it (Unity's OnTriggerEnter).

use engine::prelude::*;

use crate::game::CoinGame;
use crate::player::Player;

#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct Coin {
    /// Turns per second.
    pub spin: f32,
}

impl Default for Coin {
    fn default() -> Self {
        Self { spin: 0.5 }
    }
}

/// Update: every coin turns.
#[system(Update)]
fn spin_coins(time: Res<Time>, mut coins: Query<(&Coin, &mut Transform)>) {
    for (coin, mut transform) in &mut coins {
        transform.rotate_y(coin.spin * std::f32::consts::TAU * time.delta_secs());
    }
}

/// Runs for every TriggerEnter in the game. `touch.entity` is the object the
/// event is about and `touch.other` what touched it: only a coin touched by
/// the player goes on.
#[observer]
fn collect_coin(
    touch: On<TriggerEnter>,
    coins: Query<(), With<Coin>>,
    players: Query<(), With<Player>>,
    mut games: Query<&mut CoinGame>,
    mut sounds: Sounds,
    mut commands: Commands,
) {
    if !coins.contains(touch.entity) || !players.contains(touch.other) {
        return;
    }
    for mut game in &mut games {
        game.coin_collected();
    }
    sounds.play("audio/coin.ogg");
    // Unity's Destroy(gameObject).
    commands.entity(touch.entity).despawn();
}
