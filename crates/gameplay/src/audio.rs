//! [`AudioSource3d`]: sounds that play while the game runs.

use bevy::audio::{AudioSinkPlayback, PlaybackMode, SpatialScale, Volume};
use bevy::prelude::*;
use editor_runtime::{GameCamera, SimulationState};
use editor_scripting::ScriptEvent;

use crate::{GameplaySystems, event_f32, event_str, event_target};

/// Plays a sound file while the game is playing.
///
/// Sound files are Ogg Vorbis (`.ogg`), the format Bevy's default features
/// decode. Stopping Play stops the sound; pausing pauses it.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct AudioSource3d {
    /// Path relative to the assets folder, e.g. "audio/ambient.ogg".
    #[reflect(@editor_runtime::AssetField::Audio)]
    pub path: String,
    /// Linear volume (1 = as recorded, 0 = silent).
    pub volume: f32,
    /// Playback speed; also changes the pitch (1 = normal).
    pub speed: f32,
    /// Repeat forever instead of playing once.
    pub looped: bool,
    /// Start playing as soon as Play starts (or when the entity is spawned while playing).
    pub play_on_start: bool,
    /// Positional sound: panned and attenuated relative to the primary game camera.
    pub spatial: bool,
    /// Spatial only: world distances are multiplied by this before attenuation
    /// (smaller = audible from further away).
    pub spatial_scale: f32,
}

impl Default for AudioSource3d {
    fn default() -> Self {
        Self {
            path: String::new(),
            volume: 1.0,
            speed: 1.0,
            looped: false,
            play_on_start: true,
            spatial: false,
            spatial_scale: 0.25,
        }
    }
}

impl AudioSource3d {
    fn settings(&self) -> PlaybackSettings {
        PlaybackSettings {
            mode: if self.looped { PlaybackMode::Loop } else { PlaybackMode::Remove },
            volume: Volume::Linear(self.volume.max(0.0)),
            speed: self.speed.max(0.01),
            spatial: self.spatial,
            spatial_scale: self.spatial.then(|| SpatialScale::new(self.spatial_scale.max(0.0001))),
            ..PlaybackSettings::ONCE
        }
    }
}

/// Runtime marker: this entity's audio components were added by [`AudioSource3d`].
#[derive(Component, Default)]
pub struct GameplayAudio;

/// Runtime marker: `play_on_start` was handled for this entity in this play session.
#[derive(Component, Default)]
pub struct AudioAutoStarted;

/// Runtime marker: a fire-and-forget sound (e.g. from a script's `play_sound`).
/// Despawns itself when done; all are despawned when Play stops.
#[derive(Component, Default)]
pub struct OneShotSound;

/// Runtime marker: the `SpatialListener` was added by this plugin.
#[derive(Component, Default)]
pub struct GameplayListener;

/// How far a sound at a point carries: world distances are multiplied by
/// this before attenuation (the `AudioSource3d` default).
pub const CLIP_AT_POINT_SPATIAL_SCALE: f32 = 0.25;

/// Play a sound once at a point in the world (Unity's
/// `AudioSource.PlayClipAtPoint(clip, position, volume)`): a temporary object
/// with a positional sound, despawned when the sound ends (and when Play
/// stops). Heard through the listener on the primary game camera, which is
/// added when there is none. Returns the sound's object.
///
/// ```ignore
/// fn explode(mut commands: Commands, assets: Res<AssetServer>) {
///     play_clip_at_point(&mut commands, assets.load("audio/boom.ogg"), Vec3::new(0.0, 1.0, 5.0), 0.8);
/// }
/// ```
pub fn play_clip_at_point(commands: &mut Commands, clip: Handle<AudioSource>, position: Vec3, volume: f32) -> Entity {
    commands
        .spawn((
            Name::new("One shot audio"),
            Transform::from_translation(position),
            AudioPlayer::new(clip),
            PlaybackSettings {
                volume: Volume::Linear(volume.max(0.0)),
                spatial: true,
                spatial_scale: Some(SpatialScale::new(CLIP_AT_POINT_SPATIAL_SCALE)),
                ..PlaybackSettings::DESPAWN
            },
            OneShotSound,
        ))
        .id()
}

pub(crate) fn build(app: &mut App) {
    app.add_systems(
        Update,
        (auto_start_sources, ensure_listener, apply_source_edits).run_if(in_state(SimulationState::Playing)),
    )
    .add_systems(Update, handle_audio_events.in_set(GameplaySystems::ScriptEvents))
    .add_systems(OnEnter(SimulationState::Paused), pause_all_audio)
    .add_systems(
        OnTransition { exited: SimulationState::Paused, entered: SimulationState::Playing },
        resume_all_audio,
    )
    .add_systems(OnEnter(SimulationState::Editing), stop_all_audio);
}

fn start_source(commands: &mut Commands, asset_server: &AssetServer, entity: Entity, src: &AudioSource3d) {
    let path = src.path.trim();
    if path.is_empty() {
        return;
    }
    // Re-inserting restarts the sound: remove the old sink first.
    commands
        .entity(entity)
        .remove::<(AudioPlayer, PlaybackSettings, AudioSink, SpatialAudioSink)>()
        .insert((AudioPlayer::new(asset_server.load(path.to_string())), src.settings(), GameplayAudio));
}

fn auto_start_sources(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    q: Query<(Entity, &AudioSource3d), Without<AudioAutoStarted>>,
) {
    for (entity, src) in &q {
        commands.entity(entity).insert(AudioAutoStarted);
        if src.play_on_start {
            start_source(&mut commands, &asset_server, entity, src);
        }
    }
}

/// Spatial sounds need a listener: put it on the primary game camera.
fn ensure_listener(
    mut commands: Commands,
    spatial: Query<&AudioSource3d>,
    one_shots: Query<&PlaybackSettings, With<OneShotSound>>,
    listeners: Query<(), With<SpatialListener>>,
    cams: Query<(Entity, &GameCamera), With<Camera>>,
) {
    let wanted = spatial.iter().any(|s| s.spatial) || one_shots.iter().any(|s| s.spatial);
    if !listeners.is_empty() || !wanted {
        return;
    }
    if let Some((cam, _)) = cams.iter().find(|(_, c)| c.primary) {
        commands.entity(cam).insert((SpatialListener::new(0.3), GameplayListener));
    }
}

/// Volume / speed edits (inspector or scripts) apply to the playing sound.
fn apply_source_edits(
    mut q: Query<
        (&AudioSource3d, Option<&mut AudioSink>, Option<&mut SpatialAudioSink>),
        (Changed<AudioSource3d>, With<GameplayAudio>),
    >,
) {
    for (src, sink, spatial_sink) in &mut q {
        if let Some(mut s) = sink {
            s.set_volume(Volume::Linear(src.volume.max(0.0)));
            s.set_speed(src.speed.max(0.01));
        }
        if let Some(mut s) = spatial_sink {
            s.set_volume(Volume::Linear(src.volume.max(0.0)));
            s.set_speed(src.speed.max(0.01));
        }
    }
}

/// Script events: `play_sound(path)`, `play_clip_at_point(path, position, volume)`,
/// `emit("play_audio", "Name")`, `emit("stop_audio", "Name")`.
fn handle_audio_events(
    mut commands: Commands,
    mut events: MessageReader<ScriptEvent>,
    asset_server: Res<AssetServer>,
    sources: Query<(Entity, &Name, &AudioSource3d)>,
) {
    for ev in events.read() {
        match ev.name.as_str() {
            "play_sound" => {
                let (path, volume) = match &ev.data {
                    serde_json::Value::String(s) => (s.as_str(), 1.0),
                    other => (event_str(other, "path").unwrap_or(""), event_f32(other, "volume").unwrap_or(1.0)),
                };
                let path = path.trim();
                if path.is_empty() {
                    continue;
                }
                commands.spawn((
                    Name::new(format!("Sound: {path}")),
                    AudioPlayer::new(asset_server.load(path.to_string())),
                    PlaybackSettings { volume: Volume::Linear(volume.max(0.0)), ..PlaybackSettings::DESPAWN },
                    OneShotSound,
                ));
            }
            "play_clip_at_point" => {
                let path = event_str(&ev.data, "path").unwrap_or("").trim();
                let position = ev.data.get("position").and_then(json_vec3);
                let (false, Some(position)) = (path.is_empty(), position) else {
                    warn_once!("play_clip_at_point needs a path and a position: {}", ev.data);
                    continue;
                };
                let volume = event_f32(&ev.data, "volume").unwrap_or(1.0);
                play_clip_at_point(&mut commands, asset_server.load(path.to_string()), position, volume);
            }
            "play_audio" | "stop_audio" => {
                let Some(target) = event_target(&ev.data) else { continue };
                for (entity, _, src) in sources.iter().filter(|(e, n, _)| target.matches(*e, Some(*n))) {
                    if ev.name == "play_audio" {
                        start_source(&mut commands, &asset_server, entity, src);
                    } else {
                        commands
                            .entity(entity)
                            .remove::<(AudioPlayer, PlaybackSettings, AudioSink, SpatialAudioSink, GameplayAudio)>();
                    }
                }
            }
            _ => {}
        }
    }
}

/// `[x, y, z]` in event data.
fn json_vec3(v: &serde_json::Value) -> Option<Vec3> {
    let a = v.as_array()?;
    let n = |i: usize| a.get(i).and_then(|x| x.as_f64()).map(|x| x as f32);
    Some(Vec3::new(n(0)?, n(1)?, n(2)?))
}

fn pause_all_audio(sinks: Query<&AudioSink>, spatial: Query<&SpatialAudioSink>) {
    sinks.iter().for_each(|s| s.pause());
    spatial.iter().for_each(|s| s.pause());
}

fn resume_all_audio(sinks: Query<&AudioSink>, spatial: Query<&SpatialAudioSink>) {
    sinks.iter().for_each(|s| s.play());
    spatial.iter().for_each(|s| s.play());
}

/// Back to editing: silence everything this plugin started.
fn stop_all_audio(
    mut commands: Commands,
    sources: Query<Entity, Or<(With<GameplayAudio>, With<AudioAutoStarted>)>>,
    one_shots: Query<Entity, With<OneShotSound>>,
    listeners: Query<Entity, With<GameplayListener>>,
) {
    for e in &sources {
        commands
            .entity(e)
            .remove::<(AudioPlayer, PlaybackSettings, AudioSink, SpatialAudioSink, GameplayAudio, AudioAutoStarted)>();
    }
    for e in &one_shots {
        commands.entity(e).despawn();
    }
    for e in &listeners {
        commands.entity(e).remove::<(SpatialListener, GameplayListener)>();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::world::CommandQueue;

    #[test]
    fn a_clip_at_a_point_is_a_spatial_one_shot_there() {
        let mut world = World::new();
        let mut queue = CommandQueue::default();
        let mut commands = Commands::new(&mut queue, &world);
        let e = play_clip_at_point(&mut commands, Handle::default(), Vec3::new(1.0, 2.0, 3.0), 0.5);
        queue.apply(&mut world);
        assert_eq!(world.get::<Transform>(e).map(|t| t.translation), Some(Vec3::new(1.0, 2.0, 3.0)));
        let settings = world.get::<PlaybackSettings>(e).unwrap();
        assert!(settings.spatial);
        assert!(matches!(settings.mode, PlaybackMode::Despawn));
        assert_eq!(settings.volume, Volume::Linear(0.5));
        assert!(world.get::<OneShotSound>(e).is_some(), "despawned when Play stops");
    }

    #[test]
    fn event_positions_are_three_numbers() {
        assert_eq!(json_vec3(&serde_json::json!([1.0, 2, -3.5])), Some(Vec3::new(1.0, 2.0, -3.5)));
        assert_eq!(json_vec3(&serde_json::json!([1.0, 2.0])), None);
        assert_eq!(json_vec3(&serde_json::json!("x")), None);
    }
}
