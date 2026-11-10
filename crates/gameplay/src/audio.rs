//! [`AudioSource3d`]: sounds that play while the game runs.

use bevy::audio::{AudioSinkPlayback, PlaybackMode, SpatialScale, Volume};
use bevy::prelude::*;
use editor_runtime::audio_mixer::{AudioMixers, MixerGainsChanged, MixerSystems, OutputGain, normalize_path, split_output};
use editor_runtime::retarget::ModelAssetsDir;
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
    /// The Audio Mixer group it plays through (Unity's Output):
    /// `"audio/main.mixer.ron#SFX"`. Empty: no mixer, it plays as it is.
    #[reflect(@editor_runtime::AssetField::MixerGroup)]
    pub output: String,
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
            output: String::new(),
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
    /// `volume`: the source's own times its mixer group's ([`source_volume`]).
    fn settings(&self, volume: Volume) -> PlaybackSettings {
        PlaybackSettings {
            mode: if self.looped { PlaybackMode::Loop } else { PlaybackMode::Remove },
            volume,
            speed: self.speed.max(0.01),
            spatial: self.spatial,
            spatial_scale: self.spatial.then(|| SpatialScale::new(self.spatial_scale.max(0.0001))),
            ..PlaybackSettings::ONCE
        }
    }
}

/// A source's volume: its own times its Audio Mixer group's gain (Bevy
/// multiplies a new sound by the global volume itself).
fn source_volume(src: &AudioSource3d, mixers: &AudioMixers) -> Volume {
    let group = match mixers.output_gain(&src.output) {
        OutputGain::NoMixer => 1.0,
        // Set when the mixer arrives (MixerGainsChanged).
        OutputGain::Loading => 0.0,
        OutputGain::Missing => {
            warn_once!("AudioSource3d output '{}': no such mixer group; playing without the mixer", src.output);
            1.0
        }
        OutputGain::Gain(g) => g,
    };
    Volume::Linear(src.volume.max(0.0) * group)
}

/// What a playing sink's volume is set to: the source's volume times the
/// global volume (what Bevy gave it when it started).
fn sink_volume(src: &AudioSource3d, mixers: &AudioMixers, global: Option<&GlobalVolume>) -> Volume {
    source_volume(src, mixers) * global.map_or(Volume::Linear(1.0), |g| g.volume)
}

fn set_sink_volume(sink: Option<Mut<AudioSink>>, spatial: Option<Mut<SpatialAudioSink>>, volume: Volume) {
    if let Some(mut s) = sink {
        s.set_volume(volume);
    }
    if let Some(mut s) = spatial {
        s.set_volume(volume);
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

/// Play a sound once, not in the world (Unity's `AudioSource.PlayOneShot`
/// on a 2D source; the Rhai `play_sound(path, volume)`): a temporary object
/// with the sound, despawned when it ends (and when Play stops). `volume`:
/// linear, 1 = as recorded. Returns the sound's object.
///
/// ```ignore
/// fn chime(mut commands: Commands, assets: Res<AssetServer>) {
///     play_sound(&mut commands, assets.load("audio/coin.ogg"), 1.0);
/// }
/// ```
pub fn play_sound(commands: &mut Commands, clip: Handle<AudioSource>, volume: f32) -> Entity {
    let name = match clip.path() {
        Some(path) => format!("Sound: {path}"),
        None => "Sound".to_string(),
    };
    commands
        .spawn((
            Name::new(name),
            AudioPlayer::new(clip),
            PlaybackSettings { volume: Volume::Linear(volume.max(0.0)), ..PlaybackSettings::DESPAWN },
            OneShotSound,
        ))
        .id()
}

/// One-shot sounds by file path (Unity's `PlayOneShot` / `PlayClipAtPoint`
/// with the clip loaded for you; the Rhai `play_sound(path)`):
///
/// ```ignore
/// fn collect(mut sounds: Sounds) {
///     sounds.play("audio/coin.ogg");
///     sounds.play_at("audio/boom.ogg", Vec3::new(0.0, 1.0, 5.0));
/// }
/// ```
///
/// The path is relative to the assets folder (a file that is loaded already
/// isn't loaded again). Each method returns the sound's temporary object.
/// With a `Handle<AudioSource>` at hand use [`play_sound`] /
/// [`play_clip_at_point`].
#[derive(bevy::ecs::system::SystemParam)]
pub struct Sounds<'w, 's> {
    commands: Commands<'w, 's>,
    assets: Res<'w, AssetServer>,
}

impl Sounds<'_, '_> {
    /// Play the file once as recorded, heard the same everywhere.
    pub fn play(&mut self, path: &str) -> Entity {
        self.play_with_volume(path, 1.0)
    }

    /// [`play`](Self::play) at a linear `volume` (1 = as recorded).
    pub fn play_with_volume(&mut self, path: &str, volume: f32) -> Entity {
        let clip = self.assets.load(path.to_string());
        play_sound(&mut self.commands, clip, volume)
    }

    /// Play the file once as recorded at a point in the world.
    pub fn play_at(&mut self, path: &str, position: Vec3) -> Entity {
        self.play_at_with_volume(path, position, 1.0)
    }

    /// [`play_at`](Self::play_at) at a linear `volume` (1 = as recorded).
    pub fn play_at_with_volume(&mut self, path: &str, position: Vec3, volume: f32) -> Entity {
        let clip = self.assets.load(path.to_string());
        play_clip_at_point(&mut self.commands, clip, position, volume)
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_systems(Startup, load_project_mixers)
        .add_systems(
            Update,
            (auto_start_sources, ensure_listener, apply_source_edits).run_if(in_state(SimulationState::Playing)),
        )
        // A mixer's gains changed (loaded, edited, a script's mixer_set, a transition): its sounds follow.
        .add_systems(PostUpdate, apply_mixer_gains.after(MixerSystems))
        // A sound started: its sink takes its mixer group's volume (the mixer may have arrived meanwhile).
        .add_observer(mixer_volume_on_start)
        .add_observer(mixer_volume_on_start_spatial)
        .add_systems(Update, handle_audio_events.in_set(GameplaySystems::ScriptEvents))
        .add_systems(OnEnter(SimulationState::Paused), pause_all_audio)
        .add_systems(
            OnTransition { exited: SimulationState::Paused, entered: SimulationState::Playing },
            resume_all_audio,
        )
        .add_systems(OnEnter(SimulationState::Editing), stop_all_audio);
}

/// The project's mixers load when the game starts, so scripts' `mixer_set`
/// find their parameters and sources start at their group's volume.
fn load_project_mixers(dir: Option<Res<ModelAssetsDir>>, server: Res<AssetServer>, mut mixers: ResMut<AudioMixers>) {
    let Some(dir) = dir else { return };
    for rel in editor_runtime::audio_mixer::mixer_files(&dir.0) {
        mixers.load(&server, &rel);
    }
}

fn start_source(commands: &mut Commands, asset_server: &AssetServer, mixers: &mut AudioMixers, entity: Entity, src: &AudioSource3d) {
    let path = src.path.trim();
    if path.is_empty() {
        return;
    }
    // A mixer nobody loaded yet (a file made while the game runs).
    if let Some((mixer, _)) = split_output(&src.output)
        && mixers.handle(mixer).is_none()
    {
        mixers.load(asset_server, mixer);
    }
    // Re-inserting restarts the sound: remove the old sink first.
    commands
        .entity(entity)
        .remove::<(AudioPlayer, PlaybackSettings, AudioSink, SpatialAudioSink)>()
        .insert((AudioPlayer::new(asset_server.load(path.to_string())), src.settings(source_volume(src, mixers)), GameplayAudio));
}

fn auto_start_sources(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut mixers: ResMut<AudioMixers>,
    q: Query<(Entity, &AudioSource3d), Without<AudioAutoStarted>>,
) {
    for (entity, src) in &q {
        commands.entity(entity).insert(AudioAutoStarted);
        if src.play_on_start {
            start_source(&mut commands, &asset_server, &mut mixers, entity, src);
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

/// Volume / speed / output edits (inspector or scripts) apply to the playing sound.
fn apply_source_edits(
    mixers: Res<AudioMixers>,
    global: Option<Res<GlobalVolume>>,
    mut q: Query<
        (&AudioSource3d, Option<&mut AudioSink>, Option<&mut SpatialAudioSink>),
        (Changed<AudioSource3d>, With<GameplayAudio>),
    >,
) {
    for (src, sink, spatial_sink) in &mut q {
        let volume = sink_volume(src, &mixers, global.as_deref());
        if let Some(s) = &sink {
            s.set_speed(src.speed.max(0.01));
        }
        if let Some(s) = &spatial_sink {
            s.set_speed(src.speed.max(0.01));
        }
        set_sink_volume(sink, spatial_sink, volume);
    }
}

/// [`MixerGainsChanged`]: the playing sounds routed to those mixers take
/// their groups' new volume.
fn apply_mixer_gains(
    mut changed: MessageReader<MixerGainsChanged>,
    mixers: Res<AudioMixers>,
    global: Option<Res<GlobalVolume>>,
    mut q: Query<(&AudioSource3d, Option<&mut AudioSink>, Option<&mut SpatialAudioSink>), With<GameplayAudio>>,
) {
    let paths: Vec<String> = changed.read().map(|c| c.mixer.clone()).collect();
    if paths.is_empty() {
        return;
    }
    for (src, sink, spatial_sink) in &mut q {
        let Some((mixer, _)) = split_output(&src.output) else { continue };
        if paths.contains(&normalize_path(mixer)) {
            set_sink_volume(sink, spatial_sink, sink_volume(src, &mixers, global.as_deref()));
        }
    }
}

/// Bevy added a sound's sink (it started playing): routed to a mixer, it
/// takes its group's volume now (the mixer may have loaded since it was asked to play).
fn mixer_volume_on_start(
    ev: On<Add, AudioSink>,
    mixers: Res<AudioMixers>,
    global: Option<Res<GlobalVolume>>,
    mut q: Query<(&AudioSource3d, &mut AudioSink), With<GameplayAudio>>,
) {
    if let Ok((src, mut sink)) = q.get_mut(ev.entity)
        && split_output(&src.output).is_some()
    {
        sink.set_volume(sink_volume(src, &mixers, global.as_deref()));
    }
}

fn mixer_volume_on_start_spatial(
    ev: On<Add, SpatialAudioSink>,
    mixers: Res<AudioMixers>,
    global: Option<Res<GlobalVolume>>,
    mut q: Query<(&AudioSource3d, &mut SpatialAudioSink), With<GameplayAudio>>,
) {
    if let Ok((src, mut sink)) = q.get_mut(ev.entity)
        && split_output(&src.output).is_some()
    {
        sink.set_volume(sink_volume(src, &mixers, global.as_deref()));
    }
}

/// Script events: `play_sound(path)`, `play_clip_at_point(path, position, volume)`,
/// `emit("play_audio", "Name")`, `emit("stop_audio", "Name")`.
fn handle_audio_events(
    mut commands: Commands,
    mut events: MessageReader<ScriptEvent>,
    asset_server: Res<AssetServer>,
    mut mixers: ResMut<AudioMixers>,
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
                play_sound(&mut commands, asset_server.load(path.to_string()), volume);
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
                        start_source(&mut commands, &asset_server, &mut mixers, entity, src);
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
    fn a_sound_is_a_flat_one_shot() {
        let mut world = World::new();
        let mut queue = CommandQueue::default();
        let mut commands = Commands::new(&mut queue, &world);
        let e = play_sound(&mut commands, Handle::default(), 0.25);
        queue.apply(&mut world);
        let settings = world.get::<PlaybackSettings>(e).unwrap();
        assert!(!settings.spatial, "heard the same everywhere");
        assert!(matches!(settings.mode, PlaybackMode::Despawn));
        assert_eq!(settings.volume, Volume::Linear(0.25));
        assert!(world.get::<OneShotSound>(e).is_some(), "despawned when Play stops");
        assert_eq!(world.get::<Name>(e).map(Name::as_str), Some("Sound"), "a handle without a path");
    }

    /// `Sounds` loads the file by its path and plays it as a one-shot.
    #[test]
    fn sounds_play_a_file_by_path() {
        use bevy::ecs::system::RunSystemOnce;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<AudioSource>();
        let (flat, placed) = app
            .world_mut()
            .run_system_once(|mut sounds: Sounds| {
                (sounds.play("audio/coin.ogg"), sounds.play_at_with_volume("audio/boom.ogg", Vec3::new(0.0, 1.0, 5.0), 0.5))
            })
            .unwrap();
        let world = app.world();
        let path = |e: Entity| world.get::<AudioPlayer>(e).and_then(|p| p.0.path().map(|p| p.to_string()));
        assert_eq!(path(flat).as_deref(), Some("audio/coin.ogg"));
        assert_eq!(world.get::<PlaybackSettings>(flat).map(|s| (s.spatial, s.volume)), Some((false, Volume::Linear(1.0))));
        assert_eq!(path(placed).as_deref(), Some("audio/boom.ogg"));
        assert_eq!(world.get::<PlaybackSettings>(placed).map(|s| (s.spatial, s.volume)), Some((true, Volume::Linear(0.5))));
        assert_eq!(world.get::<Transform>(placed).map(|t| t.translation), Some(Vec3::new(0.0, 1.0, 5.0)));
    }

    #[test]
    fn a_source_plays_at_its_mixer_groups_volume() {
        use editor_runtime::audio_mixer::{AudioMixer, MixerOp};
        let mut m = AudioMixer::starter();
        m.apply(&MixerOp::SetVolume { group: "Music".into(), db: -6.0206, snapshot: None }).unwrap();
        let mut mixers = AudioMixers::default();
        mixers.adopt("audio/main.mixer.ron", m);
        let mut src = AudioSource3d { volume: 0.5, output: "audio/main.mixer.ron#Music".into(), ..default() };
        assert!((source_volume(&src, &mixers).to_linear() - 0.25).abs() < 1e-4);
        let global = GlobalVolume::new(Volume::Linear(0.5));
        assert!((sink_volume(&src, &mixers, Some(&global)).to_linear() - 0.125).abs() < 1e-4);
        // No output: as recorded; an unknown group: without the mixer.
        src.output.clear();
        assert!((source_volume(&src, &mixers).to_linear() - 0.5).abs() < 1e-6);
        src.output = "audio/main.mixer.ron#Nope".into();
        assert!((source_volume(&src, &mixers).to_linear() - 0.5).abs() < 1e-6);
        assert_eq!(src.settings(Volume::Linear(0.2)).volume, Volume::Linear(0.2));
    }

    #[test]
    fn event_positions_are_three_numbers() {
        assert_eq!(json_vec3(&serde_json::json!([1.0, 2, -3.5])), Some(Vec3::new(1.0, 2.0, -3.5)));
        assert_eq!(json_vec3(&serde_json::json!([1.0, 2.0])), None);
        assert_eq!(json_vec3(&serde_json::json!("x")), None);
    }
}
