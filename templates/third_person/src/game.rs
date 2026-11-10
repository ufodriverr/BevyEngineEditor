//! The game's rules: count the coins, show the score, start over with R.
//! Put a CoinGame on one object of the scene (here: "Game").

use engine::prelude::*;

use crate::coin::Coin;

/// The score. Both numbers are private fields: they start at 0 at every Play.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct CoinGame {
    /// Coins in the scene when Play started.
    #[reflect(ignore)]
    total: u32,
    #[reflect(ignore)]
    collected: u32,
}

impl CoinGame {
    /// Called by the coin script when the player takes a coin.
    pub fn coin_collected(&mut self) {
        self.collected += 1;
    }
}

/// Start: count the coins of the scene.
#[system(Start)]
fn start_game(mut games: Query<&mut CoinGame, Added<CoinGame>>, coins: Query<(), With<Coin>>) {
    for mut game in &mut games {
        game.total = coins.iter().count() as u32;
    }
}

/// Update: the text on screen follows the score. `Changed<CoinGame>` lets
/// this run its loop only in the frames where the score changed.
/// "Score" is the name of the object with the HUD Text.
#[system(Update)]
fn show_score(games: Query<&CoinGame, Changed<CoinGame>>, mut hud: Hud) {
    for game in &games {
        if game.total > 0 && game.collected >= game.total {
            hud.set_text("Score", format!("All {} coins! Press R to play again", game.total));
        } else {
            hud.set_text("Score", format!("Coins: {} / {}", game.collected, game.total));
        }
    }
}

/// Update: R loads the scene again (Unity's SceneManager.LoadScene).
#[system(Update)]
fn restart_on_r(keys: Res<ButtonInput<KeyCode>>, mut scenes: ResMut<SceneSwitch>) {
    if keys.just_pressed(KeyCode::KeyR) {
        scenes.reload();
    }
}
