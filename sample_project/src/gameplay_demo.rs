//! Gameplay demo manager: catches the coins that fall from the "Coin Rain"
//! spawner, counts them on the HUD, plays a chime and a sparkle burst.
//!   R  start the scene over (Unity's SceneManager.LoadScene)
//!   M  mute the music (the exposed MusicVolume of audio/main.mixer.ron; the
//!      ambience plays through its Music group)
//!   Q  blend to the mixer's Quiet snapshot and back

use engine::prelude::*;

/// One per scene (the Game Manager).
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct GameplayDemo {
    #[reflect(ignore)]
    score: u32,
    /// The PlayTime it started at: the HUD's timer counts from here.
    #[reflect(ignore)]
    started_at: f32,
    #[reflect(ignore)]
    music_muted: bool,
    #[reflect(ignore)]
    quiet: bool,
}

#[system(Update)]
fn start_demo(play: Res<PlayTime>, mut demos: Query<&mut GameplayDemo, Added<GameplayDemo>>, mut hud: Hud) {
    for mut demo in &mut demos {
        *demo = GameplayDemo { started_at: play.elapsed_secs(), ..default() };
        hud.set_text("Score", "Coins: 0");
    }
}

/// Coins that landed: a chime and sparkles where they landed, a point each.
#[system(Update, after = start_demo)]
fn catch_coins(
    mut commands: Commands,
    assets: Res<AssetServer>,
    objects: SceneObjects,
    mut transforms: Query<&mut Transform>,
    mut particles: Particles,
    mut hud: Hud,
    mut demo: Single<&mut GameplayDemo>,
) {
    let sparkle = objects.find("Sparkle");
    let mut caught = 0;
    for coin in objects.find_all("Gold Coin") {
        let Ok(at) = transforms.get(coin).map(|t| t.translation) else { continue };
        if at.y >= 0.3 {
            continue;
        }
        play_sound(&mut commands, assets.load("audio/coin.ogg"), 1.0);
        if let Some(fx) = sparkle
            && let Ok(mut fx_at) = transforms.get_mut(fx)
        {
            fx_at.translation = Vec3::new(at.x, 0.3, at.z);
            particles.emit(fx, 40);
        }
        commands.entity(coin).despawn();
        caught += 1;
    }
    if caught > 0 {
        demo.score += caught;
        hud.set_text("Score", format!("Coins: {}", demo.score));
    }
}

/// The HUD's timer and the keys.
#[system(Update, after = start_demo)]
fn run_demo(
    keys: Res<ButtonInput<KeyCode>>,
    play: Res<PlayTime>,
    mut hud: Hud,
    mut scenes: ResMut<SceneSwitch>,
    mut mixer: Mixer,
    mut demo: Single<&mut GameplayDemo>,
) {
    // Every frame, as Unity UI code does: Hud changes nothing when the text is the same.
    hud.set_text("Timer", format!("Time: {} s", (play.elapsed_secs() - demo.started_at) as u32));
    if keys.just_pressed(KeyCode::KeyR) {
        scenes.reload();
    }
    if keys.just_pressed(KeyCode::KeyM) {
        demo.music_muted = !demo.music_muted;
        if demo.music_muted {
            mixer.set("MusicVolume", MIN_DB);
        } else {
            // The snapshots drive it again.
            mixer.clear("MusicVolume");
        }
    }
    if keys.just_pressed(KeyCode::KeyQ) {
        demo.quiet = !demo.quiet;
        mixer.transition_to(if demo.quiet { "Quiet" } else { "Normal" }, 1.0);
    }
}
