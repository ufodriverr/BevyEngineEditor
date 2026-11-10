//! The Animation demo's door (scenes/animation_demo.scn.ron). Its Animation
//! component plays animations/door_open.anim.ron when the game starts; the
//! clip fires the event "DoorOpened" at its end. Space plays it again.

use engine::prelude::*;
use engine::runtime::animator::AnimationEventFired;
use engine::runtime::property_clip::{PropertyClipCommand, PropertyClipRequest};

/// Put it on the object with the Animation component.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct DoorDemo;

/// Unity's AnimationEvent: the clip's events name a function.
#[system(Update)]
fn report_open(mut fired: MessageReader<AnimationEventFired>, doors: Query<(), With<DoorDemo>>) {
    for event in fired.read() {
        if event.function == "DoorOpened" && doors.contains(event.entity) {
            info!("The door is open");
        }
    }
}

/// Space plays the clip again (Unity's Animation.Play).
#[system(Update)]
fn replay_door(keys: Res<ButtonInput<KeyCode>>, doors: Query<Entity, With<DoorDemo>>, mut clips: MessageWriter<PropertyClipRequest>) {
    if keys.just_pressed(KeyCode::Space) {
        for door in &doors {
            clips.write(PropertyClipRequest { entity: door, command: PropertyClipCommand::Play("door_open".into()) });
        }
    }
}
