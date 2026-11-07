//! The standard component library: the components that make an editor scene
//! feel like a game engine scene.
//!
//! | Category  | Component          | What it does                                             |
//! |-----------|--------------------|----------------------------------------------------------|
//! | Audio     | [`AudioSource3d`]  | plays an `.ogg` sound (looped / one-shot, 2D or spatial) |
//! | Animation | [`ModelAnimation`] | plays a clip of the entity's glTF model                  |
//! | Rendering | [`CameraEffects`]  | HDR, bloom, tonemapping, exposure, MSAA, distance fog    |
//! | UI        | [`HudText`]        | screen-space text on the game camera's view              |
//! | UI        | [`HudBar`]         | a health / progress bar on the screen                    |
//! | UI        | [`HudImage`]       | an icon / crosshair / portrait on the screen             |
//! | Effects   | [`ParticleEmitter`]| fast CPU billboard particles (one mesh per emitter)      |
//! | Gameplay  | [`Lifetime`]       | despawns the entity after N seconds                      |
//! | Gameplay  | [`Spawner`]        | spawns primitives or prefab scenes on an interval        |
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
mod audio;
mod camera_fx;
mod hud;
mod particles;
mod spawning;

use std::path::PathBuf;

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::scene::SceneAppExt;
use editor_scripting::ScriptEvent;

pub use animation::{ModelAnimation, ModelAnimationState};
pub use audio::{AudioSource3d, GameplayAudio, OneShotSound};
pub use camera_fx::{CameraEffects, CameraMsaa, CameraTonemapping, FogMode};
pub use hud::{HudAnchor, HudBar, HudElement, HudFollow, HudImage, HudRoot, HudText, HudTextUi, HudUi};
pub use particles::{EmitterShape, ParticleBlend, ParticleEmitter, ParticleEmitterState, ParticleRenderMesh};
pub use spawning::{Lifetime, Spawner};

/// System sets of the gameplay plugin.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum GameplaySystems {
    /// Reacts to `ScriptEvent`s sent by scripts this frame.
    ScriptEvents,
}

pub struct GameplayPlugin {
    /// The project's assets folder (prefab scenes for [`Spawner`] are read from here).
    pub assets_dir: PathBuf,
}

impl Plugin for GameplayPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<Messages<ScriptEvent>>() {
            app.add_message::<ScriptEvent>();
        }
        app.register_scene_component::<AudioSource3d>("Audio")
            .register_scene_component::<ModelAnimation>("Animation")
            .register_scene_component::<CameraEffects>("Rendering")
            .register_scene_component::<HudText>("UI")
            .register_scene_component::<HudBar>("UI")
            .register_scene_component::<HudImage>("UI")
            .register_scene_component::<ParticleEmitter>("Effects")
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
        camera_fx::build(app);
        hud::build(app);
        particles::build(app);
        spawning::build(app, self.assets_dir.clone());
    }
}

// ---------------------------------------------------------------------------
// Small helpers shared by the modules
// ---------------------------------------------------------------------------

/// Target name of a script event: the data itself if it is a string, else its `"target"` field.
pub(crate) fn event_target(data: &serde_json::Value) -> Option<&str> {
    match data {
        serde_json::Value::String(s) => Some(s.as_str()),
        serde_json::Value::Object(m) => m.get("target").and_then(|v| v.as_str()),
        _ => None,
    }
}

pub(crate) fn event_f32(data: &serde_json::Value, key: &str) -> Option<f32> {
    data.as_object().and_then(|m| m.get(key)).and_then(|v| v.as_f64()).map(|v| v as f32)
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
