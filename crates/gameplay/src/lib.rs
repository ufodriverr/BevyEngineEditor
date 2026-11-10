//! The standard component library: the components that make an editor scene
//! feel like a game engine scene.
//!
//! | Category  | Component          | What it does                                             |
//! |-----------|--------------------|----------------------------------------------------------|
//! | Audio     | [`AudioSource3d`]  | plays an `.ogg` sound (looped / one-shot, 2D or spatial) |
//! | Animation | [`ModelAnimation`] | plays a clip of the entity's glTF model                  |
//! | Animation | [`Animator`]       | runs an Animator Controller (states, transitions) on it  |
//! | Rendering | [`CameraEffects`]  | HDR, bloom, tonemapping, exposure, MSAA, distance fog; camera shake listener |
//! | Rendering | [`CameraImpulseSource`] | makes camera shakes ([`CameraImpulse`], Cinemachine Impulse) |
//! | Post-processing | [`ColorAdjustments`] | exposure, contrast, saturation, hue, white balance |
//! | Post-processing | Bevy's `Vignette`, `ChromaticAberration`, `DepthOfField`, `MotionBlur`, `Fxaa`, `Smaa`, `ContrastAdaptiveSharpening` | as they are |
//! | UI        | [`HudText`]        | screen-space text on the game camera's view              |
//! | UI        | [`HudBar`]         | a health / progress bar on the screen                    |
//! | UI        | [`HudImage`]       | an icon / crosshair / portrait on the screen             |
//! | UI        | [`HudHitMarker`]   | an X that flashes round the crosshair on a hit           |
//! | UI        | [`FloatingText`]   | (a message) a damage number rising and fading at a world point |
//! | Effects   | [`ParticleSystem`] | Unity's Particle System: CPU particles, one mesh per system (runtime crate) |
//! | Effects   | [`LineRenderer`], [`TrailRenderer`] | ribbons through points / behind a moving object (runtime crate) |
//! | Audio     | [`play_clip_at_point`] | a one-shot sound at a point (Unity's PlayClipAtPoint) |
//! | Gameplay  | [`Lifetime`]       | despawns the entity after N seconds (releases a pooled one) |
//! | Gameplay  | [`Spawner`]        | spawns primitives or prefab scenes on an interval        |
//! | Gameplay  | [`ObjectPool`]     | reusable objects: get / release instead of spawn / despawn (runtime crate) |
//!
//! All of them are plain scene data (`Default + Reflect`, saved in `.scn.ron`
//! files). They act while the game is playing and are harmless while editing
//! (a few have an opt-in `preview` flag). Everything they create at runtime is
//! cleaned up when Play stops.
//!
//! Scripts drive them through `editor_scripting::ScriptEvent`s: `set_text`,
//! `play_sound`, and `emit(..)` events such as `play_audio`, `burst` or
//! `play_animation` (see `docs/COMPONENTS.md`).

mod animation;
mod animator;
mod animators;
mod audio;
mod camera_fx;
mod post_fx;
mod hud;
mod lighting;
mod particles;
mod spawning;
mod sprite_animation;

use std::path::PathBuf;

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::scene::SceneAppExt;
use editor_scripting::ScriptEvent;

pub use animation::{ModelAnimation, ModelAnimationState};
pub use animator::{Animator, AnimatorRuntime};
pub use animators::Animators;
pub use audio::{AudioSource3d, CLIP_AT_POINT_SPATIAL_SCALE, GameplayAudio, OneShotSound, Sounds, play_clip_at_point, play_sound};
pub use camera_fx::{
    ActiveImpulse, CameraEffects, CameraImpulse, CameraImpulseSource, CameraMsaa, CameraShake, CameraTonemapping, FogMode,
};
pub use post_fx::ColorAdjustments;
pub use hud::{
    FloatingText, FloatingTextUi, Hud, HudAnchor, HudBar, HudElement, HudFollow, HudHitMarker, HudImage, HudRoot, HudText, HudTextUi,
    HudUi, ShowHitMarker,
};
// The old emitter (loads, becomes a ParticleSystem); the Particle System is the runtime's.
pub use particles::{EmitterBlend, EmitterShape, ParticleEmitter};
// `Particles`: game code's Play / Stop / Emit (the Rhai `emit("burst", ..)` is `particles.emit(e, n)`).
pub use editor_runtime::particles::{
    ParticleAction, ParticleBlend, ParticleCollision, ParticleControl, ParticleRenderMesh, ParticleSystem, ParticleSystemState,
    ParticleSystemStopped, Particles,
};
pub use spawning::{Lifetime, Spawner};
// Lines, trails, instantiate and pools live in the runtime (the editor and scripts use them too).
pub use editor_runtime::effects::{LineRenderer, TrailRenderer};
pub use editor_runtime::instantiate::{Instantiate, InstantiateCommandsExt, ObjectPool, ObjectPools, PoolFactory};
pub use sprite_animation::{SpriteAnimation, SpriteAnimationClock};

/// System sets of the gameplay plugin.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum GameplaySystems {
    /// Reacts to `ScriptEvent`s sent by scripts this frame.
    ScriptEvents,
}

/// Where the [`Animator`]s run in `Update` (after the Rhai scripts).
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimatorSystems {
    /// The frame's `AnimatorRequest`s ([`Animators`]' sets and plays) are
    /// applied, then every Animator steps (transitions, crossfades, events,
    /// root motion). Game code that sets parameters runs before it to be
    /// seen this frame: `#[system(Update, before = AnimatorSystems::Apply)]`;
    /// code that reads the new state runs after it.
    Apply,
}

pub struct GameplayPlugin {
    /// The project's assets folder (prefab scenes for [`Spawner`] are read from here).
    pub assets_dir: PathBuf,
}

/// Project Settings ▸ Audio ▸ Volume (`project.ron`): Bevy's global volume,
/// which sounds take when they start.
fn apply_volume(settings: Option<Res<editor_runtime::project::GameSettings>>, volume: Option<ResMut<GlobalVolume>>) {
    if let (Some(s), Some(mut volume)) = (settings, volume)
        && s.is_changed()
    {
        volume.volume = bevy::audio::Volume::Linear(s.audio.volume.clamp(0.0, 1.0) as f32);
    }
}

impl Plugin for GameplayPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreUpdate, apply_volume)
            // Rig settings and the FBX index are read from here (other models' clips).
            .insert_resource(editor_runtime::retarget::ModelAssetsDir(self.assets_dir.clone()));
        // A .gltf's external textures keep their Import Settings (texture_import).
        editor_runtime::texture_import::load_gltf_textures_with_import_settings(app, self.assets_dir.clone());
        if !app.world().contains_resource::<Messages<ScriptEvent>>() {
            app.add_message::<ScriptEvent>();
        }
        app.register_scene_component::<AudioSource3d>("Audio")
            .register_scene_component::<ModelAnimation>("Animation")
            .register_scene_component::<Animator>("Animation")
            .register_scene_component::<SpriteAnimation>("Animation")
            .register_scene_component::<CameraEffects>("Rendering")
            .register_scene_component::<CameraImpulseSource>("Rendering")
            .register_scene_component::<HudText>("UI")
            .register_scene_component::<HudBar>("UI")
            .register_scene_component::<HudImage>("UI")
            .register_scene_component::<HudHitMarker>("UI")
            // Older scenes' emitters still load (each becomes a ParticleSystem).
            .register_hidden_scene_component::<ParticleEmitter>("Effects")
            .register_scene_component::<Lifetime>("Gameplay")
            .register_scene_component::<Spawner>("Gameplay");

        app.configure_sets(
            Update,
            GameplaySystems::ScriptEvents
                .run_if(in_state(SimulationState::Playing))
                .after(editor_scripting::run_scripts),
        );

        audio::build(app);
        animation::build(app);
        animator::build(app);
        camera_fx::build(app);
        post_fx::build(app);
        hud::build(app);
        lighting::build(app);
        particles::build(app);
        spawning::build(app);
        sprite_animation::build(app);
    }
}

// ---------------------------------------------------------------------------
// Small helpers shared by the modules
// ---------------------------------------------------------------------------

/// Which objects a script event (or a [`Hud`] call) is for: every object
/// with a name, or one entity (a script passed `this` or a `find(..)`
/// result). Made from a `&str` / `&String` (a name) or an `Entity`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EventTarget<'a> {
    Name(&'a str),
    Entity(Entity),
}

impl<'a> From<&'a str> for EventTarget<'a> {
    fn from(name: &'a str) -> Self {
        EventTarget::Name(name)
    }
}

impl<'a> From<&'a String> for EventTarget<'a> {
    fn from(name: &'a String) -> Self {
        EventTarget::Name(name.as_str())
    }
}

impl From<Entity> for EventTarget<'_> {
    fn from(entity: Entity) -> Self {
        EventTarget::Entity(entity)
    }
}

impl EventTarget<'_> {
    pub fn matches(&self, entity: Entity, name: Option<&Name>) -> bool {
        match self {
            EventTarget::Name(n) => name.is_some_and(|x| x.as_str() == *n),
            EventTarget::Entity(e) => *e == entity,
        }
    }
}

impl std::fmt::Display for EventTarget<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EventTarget::Name(n) => write!(f, "named '{n}'"),
            EventTarget::Entity(e) => write!(f, "{e}"),
        }
    }
}

/// A name, or a script entity (`{"entity": id}` in event data).
fn target_value(v: &serde_json::Value) -> Option<EventTarget<'_>> {
    match v {
        serde_json::Value::String(s) => Some(EventTarget::Name(s.as_str())),
        serde_json::Value::Object(m) => {
            m.get("entity").and_then(|id| id.as_u64()).and_then(Entity::try_from_bits).map(EventTarget::Entity)
        }
        _ => None,
    }
}

/// Target of a script event: the data itself (`emit("play_audio", "Music")`,
/// `emit("burst", this)`), else its `"target"` field (`#{ target: this, count: 5 }`).
pub(crate) fn event_target(data: &serde_json::Value) -> Option<EventTarget<'_>> {
    match data.as_object().and_then(|m| m.get("target")) {
        Some(t) => target_value(t),
        None => target_value(data),
    }
}

pub(crate) fn event_f32(data: &serde_json::Value, key: &str) -> Option<f32> {
    data.as_object().and_then(|m| m.get(key)).and_then(|v| v.as_f64()).map(|v| v as f32)
}

/// A point or direction in event data: `[x, y, z]` or `{x, y, z}`.
pub(crate) fn event_vec3(data: &serde_json::Value, key: &str) -> Option<Vec3> {
    let v = data.as_object().and_then(|m| m.get(key))?;
    let f = |x: Option<&serde_json::Value>| x.and_then(|x| x.as_f64()).map(|x| x as f32);
    match v {
        serde_json::Value::Array(a) if a.len() == 3 => Some(Vec3::new(f(a.first())?, f(a.get(1))?, f(a.get(2))?)),
        serde_json::Value::Object(m) => Some(Vec3::new(f(m.get("x"))?, f(m.get("y"))?, f(m.get("z"))?)),
        _ => None,
    }
}

pub(crate) fn event_str<'a>(data: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    data.as_object().and_then(|m| m.get(key)).and_then(|v| v.as_str())
}

/// Tiny xorshift RNG (deterministic, no dependency).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Uniform in [0, 1).
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Uniform in [-1, 1).
    pub fn signed(&mut self) -> f32 {
        self.f32() * 2.0 - 1.0
    }

    /// Uniform point inside the unit sphere.
    pub fn in_unit_sphere(&mut self) -> Vec3 {
        loop {
            let v = Vec3::new(self.signed(), self.signed(), self.signed());
            if v.length_squared() <= 1.0 {
                return v;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_target_a_name_or_one_entity() {
        let e = Entity::from_raw_u32(7).unwrap();
        let other = Entity::from_raw_u32(8).unwrap();
        let name = Name::new("Goblin");
        assert_eq!(event_target(&json!("Goblin")), Some(EventTarget::Name("Goblin")));
        assert_eq!(event_target(&json!({ "target": "Goblin", "count": 5 })), Some(EventTarget::Name("Goblin")));
        let data = json!({ "target": { "entity": e.to_bits() }, "count": 5 });
        let by_entity = event_target(&data).unwrap();
        assert_eq!(by_entity, EventTarget::Entity(e));
        assert_eq!(event_target(&json!({ "entity": e.to_bits() })), Some(EventTarget::Entity(e)));
        // A bare number is data, not an entity.
        assert_eq!(event_target(&json!(7)), None);
        assert!(by_entity.matches(e, Some(&name)) && !by_entity.matches(other, Some(&name)));
        assert!(EventTarget::Name("Goblin").matches(other, Some(&name)));
        assert!(!EventTarget::Name("Goblin").matches(e, None));
    }

    #[test]
    fn event_points_are_arrays_or_xyz_maps() {
        let v = Vec3::new(1.0, 2.5, -3.0);
        assert_eq!(event_vec3(&json!({ "p": [1.0, 2.5, -3.0] }), "p"), Some(v));
        assert_eq!(event_vec3(&json!({ "p": { "x": 1.0, "y": 2.5, "z": -3.0 } }), "p"), Some(v));
        assert_eq!(event_vec3(&json!({ "p": [1.0, 2.5] }), "p"), None);
        assert_eq!(event_vec3(&json!({ "q": [1.0, 2.5, 3.0] }), "p"), None);
    }
}
