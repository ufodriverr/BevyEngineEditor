//! Gameplay demo manager (`scripts/gameplay_demo.rhai` in Rust): catches the
//! coins that fall from the "Coin Rain" spawner, counts them on the HUD,
//! plays a chime and a sparkle burst.
//!   R  start the scene over (Unity's SceneManager.LoadScene)
//!   M  mute the music (the exposed MusicVolume of audio/main.mixer.ron; the
//!      ambience plays through its Music group)
//!   Q  blend to the mixer's Quiet snapshot and back

use engine::gameplay::{HudText, OneShotSound, ParticleAction, ParticleControl, ParticleSystem};
use engine::prelude::*;
use engine::runtime::audio_mixer::{MIN_DB, MixerAction, MixerRequest};
use engine::runtime::scene_switch::SceneSwitch;

/// One per scene: the systems below act on the scene's only GameplayDemo.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct GameplayDemo;

/// Runtime only.
#[derive(Component, Reflect)]
#[reflect(Component, LiveState)]
pub struct GameplayDemoState {
    pub score: u32,
    /// Whole seconds played, shown by the HUD's timer.
    pub seconds: u32,
    /// Runs out every second.
    pub clock: Timer,
    pub music_muted: bool,
    pub quiet: bool,
}

impl Default for GameplayDemoState {
    fn default() -> Self {
        Self { score: 0, seconds: 0, clock: Timer::from_seconds(1.0, TimerMode::Repeating), music_muted: false, quiet: false }
    }
}

/// The spawner names what it drops so.
const COIN: &str = "Gold Coin";
/// A coin below this height has landed.
const CATCH_HEIGHT: f32 = 0.3;
/// The particle system that bursts where a coin lands, its height and how many sparks.
const SPARKLE: &str = "Sparkle";
const SPARKLE_HEIGHT: f32 = 0.3;
const SPARKS: u32 = 40;
const CHIME: &str = "audio/coin.ogg";
/// The HUD's texts (objects with a HudText).
const SCORE_TEXT: &str = "Score";
const TIMER_TEXT: &str = "Timer";
/// The mixer's exposed parameter and snapshots.
const MUSIC_VOLUME: &str = "MusicVolume";
const QUIET: &str = "Quiet";
const NORMAL: &str = "Normal";
const BLEND_SECONDS: f32 = 1.0;

/// Start: see spinner.rs.
#[system(Update)]
fn start_gameplay_demo(
    mut commands: Commands,
    new: Query<Entity, (With<GameplayDemo>, Without<GameplayDemoState>)>,
    mut huds: Query<(&Name, &mut HudText)>,
) {
    for demo in &new {
        commands.entity(demo).insert(GameplayDemoState::default());
        set_text(&mut huds, SCORE_TEXT, "Coins: 0".to_string());
        set_text(&mut huds, TIMER_TEXT, "Time: 0 s".to_string());
    }
}

/// Coins that landed: a chime, sparkles where they landed, a point each.
#[system(Update, after = start_gameplay_demo)]
fn catch_coins(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut demo: Single<&mut GameplayDemoState>,
    coins: Query<(Entity, &Name, &Transform), Without<ParticleSystem>>,
    mut sparkles: Query<(Entity, &Name, &mut Transform), With<ParticleSystem>>,
    mut particles: MessageWriter<ParticleControl>,
    mut huds: Query<(&Name, &mut HudText)>,
) {
    let mut caught = 0;
    for (coin, name, at) in &coins {
        if !name.as_str().starts_with(COIN) || at.translation.y >= CATCH_HEIGHT {
            continue;
        }
        commands.spawn((Name::new(format!("Sound: {CHIME}")), AudioPlayer::new(assets.load(CHIME)), PlaybackSettings::DESPAWN, OneShotSound));
        for (sparkle, _, mut fx) in sparkles.iter_mut().filter(|(_, name, _)| name.as_str() == SPARKLE) {
            fx.translation = Vec3::new(at.translation.x, SPARKLE_HEIGHT, at.translation.z);
            particles.write(ParticleControl { entity: sparkle, action: ParticleAction::Emit(SPARKS) });
        }
        commands.entity(coin).try_despawn();
        caught += 1;
    }
    if caught > 0 {
        demo.score += caught;
        set_text(&mut huds, SCORE_TEXT, format!("Coins: {}", demo.score));
    }
}

/// The HUD's timer, once a second.
#[system(Update, after = start_gameplay_demo)]
fn tick_clock(time: Res<Time>, mut demo: Single<&mut GameplayDemoState>, mut huds: Query<(&Name, &mut HudText)>) {
    let ticks = demo.clock.tick(time.delta()).times_finished_this_tick();
    if ticks > 0 {
        demo.seconds += ticks;
        set_text(&mut huds, TIMER_TEXT, format!("Time: {} s", demo.seconds));
    }
}

#[system(Update, after = start_gameplay_demo)]
fn demo_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut demo: Single<&mut GameplayDemoState>,
    mut scenes: ResMut<SceneSwitch>,
    mut mixer: MessageWriter<MixerRequest>,
) {
    if keys.just_pressed(KeyCode::KeyR) {
        let current = scenes.current.clone();
        scenes.request(&current);
    }
    if keys.just_pressed(KeyCode::KeyM) {
        demo.music_muted = !demo.music_muted;
        let action = if demo.music_muted {
            MixerAction::SetParam { name: MUSIC_VOLUME.to_string(), db: MIN_DB }
        } else {
            // The snapshots drive it again.
            MixerAction::ClearParam { name: MUSIC_VOLUME.to_string() }
        };
        mixer.write(MixerRequest { mixer: None, action });
    }
    if keys.just_pressed(KeyCode::KeyQ) {
        demo.quiet = !demo.quiet;
        let snapshot = if demo.quiet { QUIET } else { NORMAL };
        mixer.write(MixerRequest { mixer: None, action: MixerAction::TransitionTo { snapshot: snapshot.to_string(), seconds: BLEND_SECONDS } });
    }
}

/// The text of the HudText on the object with this name (the Rhai `set_text`).
fn set_text(huds: &mut Query<(&Name, &mut HudText)>, name: &str, text: String) {
    for (_, mut hud) in huds.iter_mut().filter(|(n, _)| n.as_str() == name) {
        hud.text = text.clone();
    }
}
