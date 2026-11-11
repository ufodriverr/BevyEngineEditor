// Physics demo: a sensor (Collider3d with `sensor: true`) that reports what passes through it.

fn on_trigger(other) {
    print(`'${other.name}' entered the trigger zone`);
}
