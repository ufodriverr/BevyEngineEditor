// Click physics objects in the Game view to knock them away from the camera,
// like Unity's ScreenPointToRay + Physics.Raycast. A clicked object flashes
// for a moment (after(..), Unity's Invoke). Put it on any object, e.g. the
// camera; what you click needs a Collider3d (and a RigidBody3d to move).
//
// param("strength", 14.0)   how hard a click pushes

fn update(dt) {
    if !mouse_just_pressed("Left") {
        return;
    }
    let ray = mouse_ray();          // () when the cursor is outside the game
    if ray == () {
        return;
    }
    let hit = raycast(ray.origin, ray.direction, 200.0);
    if !hit.hit {
        return;
    }
    let target = hit.entity;
    target.apply_impulse(ray.direction * param("strength", 14.0) + vec3(0.0, 2.0, 0.0));
    print(`pushed '${target.name}' at ${hit.point}`);
    // Flash it (put the previous one back first if it is still flashing).
    cancel("unflash");
    restore(this);
    this.flashed = target;
    this.flashed_color = target.color;
    target.color = vec3(1.0, 0.85, 0.2);
    after(0.3, "unflash");
}

fn unflash() {
    restore(this);
}

// The flashed object's own color back.
fn restore(me) {
    if me.has("flashed") && me.flashed != () && me.flashed.exists {
        me.flashed.color = me.flashed_color;
    }
    me.flashed = ();
}
