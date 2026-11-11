// Physics demo: a ball you shoot at the pyramid.
//   Space      launch toward the pyramid (impulse)
//   W/A/S/D    roll the ball (force)
//   R          put the ball back
// Needs a RigidBody3d + Collider3d on the same entity.

fn start() {
    this.home = this.position;
    this.hits = 0;
    this.age = 0.0;
}

fn update(dt) {
    // Colliders exist from the first physics step on, so look around a moment after start:
    // raycast straight down to find the ground (ignoring our own collider).
    this.age += dt;
    if this.age > 0.25 && !this.has("ground_reported") {
        this.ground_reported = true;
        let hit = raycast(this.position, vec3(0.0, -1.0, 0.0), 10.0, this);
        if hit.hit {
            print(`ground '${hit.entity.name}' is ${hit.distance} below, normal ${hit.normal}`);
        }
    }
    if key_just_pressed("Space") {
        let target = find("Crate 1-1");
        let dir = if target != () { (target.position - this.position).normalized() } else { vec3(0.0, 0.0, -1.0) };
        this.apply_impulse(dir * 60.0 + vec3(0.0, 8.0, 0.0));
        print(`launch! velocity before: ${this.velocity}`);
    }
    let x = axis("A", "D");
    let z = axis("W", "S");
    if x != 0.0 || z != 0.0 {
        this.apply_force(vec3(x, 0.0, z) * 40.0);
    }
    if key_just_pressed("R") {
        this.position = this.home;
        this.velocity = vec3(0.0);
        this.angular_velocity = vec3(0.0);
    }
}

// Called when this body starts touching another collider.
fn on_collision(other) {
    this.hits += 1;
    print(`hit '${other.name}' (${this.hits} hits so far), speed ${this.velocity.length()}`);
}
