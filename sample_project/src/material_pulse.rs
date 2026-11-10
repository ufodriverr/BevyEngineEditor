//! Pulses this object's material and talks to other objects
//! (`scripts/material_pulse.rhai` in Rust). The Rhai script showed component
//! access by name (get / set / add / has_component) and messages (send /
//! on_message); in Rust components are types (query them, change their
//! fields, insert them) and a message is an event with its own type.

use engine::prelude::*;
use engine::runtime::{MaterialSpec, Rotator};

/// Pulses the MaterialSpec's metallic / roughness and the Rotator's speed;
/// greets the objects named "Ball" a second after it starts.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct MaterialPulse;

/// Runtime only.
#[derive(Component, Reflect)]
#[reflect(Component, LiveState)]
pub struct MaterialPulseState {
    /// Seconds since it started (the Rhai script's `play_time()`).
    pub age: f32,
    /// Runs out once, when it is time to say hello.
    pub hello: Timer,
}

/// What one MaterialPulse says to another (the Rhai `send` / `on_message`).
/// An entity event: observers get it as soon as it is triggered.
#[derive(EntityEvent, Clone, Debug)]
pub struct Greeting {
    /// Who it is for.
    pub entity: Entity,
    /// Who says it.
    pub sender: Entity,
    pub words: Words,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Words {
    /// The first greeting, with the sender's age in seconds.
    Hello { at: f32 },
    /// The answer to a Hello.
    HiBack,
}

/// Who gets the hello.
const GREETED: &str = "Ball";
const HELLO_AFTER_SECONDS: f32 = 1.0;
/// The pulse: radians per second of its wave.
const PULSE_SPEED: f32 = 3.0;

/// Start: see spinner.rs. Reads the material and adds a Rotator when there is none.
#[system(Update)]
fn start_pulses(
    mut commands: Commands,
    new: Query<(Entity, Option<&MaterialSpec>, Has<Rotator>), (With<MaterialPulse>, Without<MaterialPulseState>)>,
) {
    for (me, material, has_rotator) in &new {
        if let Some(m) = material {
            info!("start: metallic {}, roughness {}", m.metallic, m.roughness);
        }
        let mut entity = commands.entity(me);
        if !has_rotator {
            entity.insert(Rotator::default());
        }
        entity.insert(MaterialPulseState { age: 0.0, hello: Timer::from_seconds(HELLO_AFTER_SECONDS, TimerMode::Once) });
    }
}

#[system(Update, after = start_pulses)]
fn pulse(
    mut commands: Commands,
    time: Res<Time>,
    mut pulses: Query<(Entity, &mut MaterialPulseState, Option<&mut MaterialSpec>, Option<&mut Rotator>), With<MaterialPulse>>,
    names: Query<(Entity, &Name)>,
) {
    for (me, mut state, material, rotator) in &mut pulses {
        state.age += time.delta_secs();
        // 0..1 and back.
        let glow = (state.age * PULSE_SPEED).sin() * 0.5 + 0.5;
        if let Some(mut m) = material {
            m.metallic = glow;
            m.roughness = 1.0 - glow * 0.8;
        }
        if let Some(mut r) = rotator {
            r.degrees_per_second = 45.0 + glow * 180.0;
        }
        if state.hello.tick(time.delta()).just_finished() {
            let at = state.age;
            for (ball, _) in names.iter().filter(|(_, name)| name.as_str() == GREETED) {
                commands.trigger(Greeting { entity: ball, sender: me, words: Words::Hello { at } });
            }
        }
    }
}

/// A MaterialPulse that is greeted answers (the Rhai `on_message`).
#[observer]
fn answer(
    greeting: On<Greeting>,
    pulses: Query<NameOrEntity, With<MaterialPulse>>,
    names: Query<NameOrEntity>,
    mut commands: Commands,
) {
    let Ok(me) = pulses.get(greeting.entity) else { return };
    let Ok(from) = names.get(greeting.sender) else { return };
    info!("{me} got {:?} from {from}", greeting.words);
    if let Words::Hello { .. } = greeting.words {
        commands.trigger(Greeting { entity: greeting.sender, sender: greeting.entity, words: Words::HiBack });
    }
}
