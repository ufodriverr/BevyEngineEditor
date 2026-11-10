//! The Animation demo's door (scenes/animation_demo.scn.ron;
//! `scripts/door_demo.rhai` in Rust). Its Animation component plays
//! animations/door_open.anim.ron when the game starts; the clip fires the
//! event "DoorOpened" at its end. Space plays it again.

use engine::prelude::*;
use engine::runtime::animator::AnimationEventFired;
use engine::runtime::property_clip::{PropertyClipCommand, PropertyClipRequest};

/// Put it on the object with the Animation component.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct DoorDemo;

/// The clip Space plays (its name, file name or path in the Animation component).
const OPEN_CLIP: &str = "door_open";
/// The event the clip fires at its end.
const OPENED_EVENT: &str = "DoorOpened";

/// Space plays the clip again (Unity's Animation.Play).
#[system(Update)]
fn replay_door(keys: Res<ButtonInput<KeyCode>>, doors: Query<Entity, With<DoorDemo>>, mut clips: MessageWriter<PropertyClipRequest>) {
    if !keys.just_pressed(KeyCode::Space) {
        return;
    }
    for door in &doors {
        clips.write(PropertyClipRequest { entity: door, command: PropertyClipCommand::Play(OPEN_CLIP.to_string()) });
    }
}

/// The clip's events (Unity's AnimationEvent), for the doors only.
#[system(Update)]
fn report_open(mut fired: MessageReader<AnimationEventFired>, doors: Query<(), With<DoorDemo>>) {
    for event in fired.read() {
        if event.function == OPENED_EVENT && doors.contains(event.entity) {
            info!("The door is open");
        }
    }
}
