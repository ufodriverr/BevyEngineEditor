// {{NAME}}.rhai — a new script.
//
// Attach it: drag this file onto an object in the Hierarchy or the Scene view,
// or Inspector ▸ Add Component ▸ Script. It runs while the game plays (▶ Play).
// Save the file and the running game picks up the change immediately.
//
// `this` is the object the script is attached to. The whole API (transform,
// components, input, physics, messages…) is listed in docs/SCRIPTING.md.
//
// param("name", default) values appear in the Inspector under the Script
// component, can be changed per object, and are saved with the scene.

// Runs once when Play starts.
fn start() {
    this.start_position = this.position;   // custom variable, kept between frames
    print(`${this.name}: started`);
}

// Runs every frame; dt = seconds since the last frame.
fn update(dt) {
    let speed = param("speed", 2.0);

    // Move with WASD (try it: press Play and click into the Game view).
    let input = vec3(axis("A", "D"), 0.0, axis("W", "S"));
    if input.length() > 0.0 {
        this.translate(input.normalized() * speed * dt);
    }

    // Back to the start with R.
    if key_just_pressed("R") {
        this.position = this.start_position;
    }
}

// Messages from other scripts: send(entity_or_name, "name", data) or
// broadcast("name", data) arrive here the next frame.
fn on_message(name, data, sender) {
    print(`${this.name} got ${name} from ${sender.name}`);
}

// Physics callbacks (the object needs a RigidBody3d and a Collider3d):
// fn on_collision(other) { print(`hit ${other.name}`); }
// fn on_trigger(other) { }
