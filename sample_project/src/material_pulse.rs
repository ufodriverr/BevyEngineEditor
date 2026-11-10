//! Pulses this object's material and talks to other objects. Components are
//! types here (query them, change their fields, insert them; Rhai's get /
//! set / add / has_component by name), and a message between objects is an
//! event of its own type (Rhai's send / on_message).

use engine::prelude::*;
use engine::runtime::{MaterialSpec, Rotator};

/// Greets the objects named "Ball" a second after it starts.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct MaterialPulse {
    #[reflect(ignore)]
    hello: Timer,
}

/// What one object says to another: triggered at `entity`, observers get it at once.
#[derive(EntityEvent, Debug)]
pub struct Greeting {
    pub entity: Entity,
    pub sender: Entity,
    pub words: Words,
}

#[derive(Debug)]
pub enum Words {
    /// With the sender's play time, in seconds.
    Hello { at: f32 },
    HiBack,
}

/// Reads the material; adds a Rotator when there is none.
#[system(Start)]
fn start_pulse(
    mut commands: Commands,
    mut pulses: Query<(Entity, &mut MaterialPulse, Option<&MaterialSpec>, Has<Rotator>), Added<MaterialPulse>>,
) {
    for (me, mut pulse, material, has_rotator) in &mut pulses {
        pulse.hello = Timer::from_seconds(1.0, TimerMode::Once);
        if let Some(m) = material {
            info!("start: metallic {}, roughness {}", m.metallic, m.roughness);
        }
        if !has_rotator {
            commands.entity(me).insert(Rotator::default());
        }
    }
}

#[system(Update)]
fn pulse(
    mut commands: Commands,
    time: Res<Time>,
    play: Res<PlayTime>,
    names: Query<(Entity, &Name)>,
    mut pulses: Query<(Entity, &mut MaterialPulse, Option<&mut MaterialSpec>, Option<&mut Rotator>)>,
) {
    let t = play.elapsed_secs();
    let glow = (t * 3.0).sin() * 0.5 + 0.5;
    for (me, mut pulse, material, rotator) in &mut pulses {
        if let Some(mut m) = material {
            m.metallic = glow;
            m.roughness = 1.0 - glow * 0.8;
        }
        if let Some(mut r) = rotator {
            r.degrees_per_second = 45.0 + glow * 180.0;
        }
        if pulse.hello.tick(time.delta()).just_finished() {
            for (ball, _) in names.iter().filter(|(_, name)| name.as_str() == "Ball") {
                commands.trigger(Greeting { entity: ball, sender: me, words: Words::Hello { at: t } });
            }
        }
    }
}

/// A MaterialPulse that is greeted answers.
#[observer]
fn answer(greeting: On<Greeting>, pulses: Query<NameOrEntity, With<MaterialPulse>>, names: Query<NameOrEntity>, mut commands: Commands) {
    let (Ok(me), Ok(from)) = (pulses.get(greeting.entity), names.get(greeting.sender)) else { return };
    match greeting.words {
        Words::Hello { at } => {
            info!("{me} got a hello from {from}, sent {at:.1} s into the game");
            commands.trigger(Greeting { entity: greeting.sender, sender: greeting.entity, words: Words::HiBack });
        }
        Words::HiBack => info!("{me} got a hi back from {from}"),
    }
}
