// The Animation demo's door (scenes/animation_demo.scn.ron). Its Animation
// component plays animations/door_open.anim.ron when the game starts; the
// clip fires the event "DoorOpened" at its end. Space plays it again.

fn on_anim_event(name, arg) {
    if name == "DoorOpened" {
        print("The door is open");
    }
}

fn update(dt) {
    if key_just_pressed("Space") {
        anim_clip_play("door_open");
    }
}
