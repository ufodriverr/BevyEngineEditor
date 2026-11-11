// Pulses this object's material and talks to other scripts.
// Shows generic component access: get / set / add / has_component,
// play_time() and messages (send / on_message).

fn start() {
    // Any reflected component can be read as a map...
    let m = this.get("MaterialSpec");
    print(`start: metallic ${m.metallic}, roughness ${m.roughness}`);
    // ...and components can be added by name (default values).
    if !this.has_component("Rotator") {
        this.add("Rotator");
    }
}

fn update(dt) {
    let t = play_time();
    let glow = (t * 3.0).sin() * 0.5 + 0.5;
    // set() merges the given fields into the current value.
    this.set("MaterialSpec", #{ metallic: glow, roughness: 1.0 - glow * 0.8 });
    this.set("Rotator", #{ degrees_per_second: 45.0 + glow * 180.0 });

    if t > 1.0 && !this.has("said_hello") {
        this.said_hello = true;
        // To every object named "Ball" (or pass an entity, or use broadcast()).
        send("Ball", "hello", #{ from: this.name, at: t });
    }
}

// Messages arrive one frame after they were sent.
fn on_message(name, data, sender) {
    print(`${this.name} got '${name}' from ${sender.name}: ${data}`);
    if name == "hello" {
        send(sender, "hi back", #{});
    }
}
