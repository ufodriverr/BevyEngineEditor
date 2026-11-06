// The capture orb: a dynamic rigid body reused for every throw (scripts cannot spawn, see FEEDBACK.md).
// Idle it rests on a hidden shelf under the island ("OrbShelf"). The player sends "throw" #{ from, vel };
// on hitting a wild creature it tells the creature "orb_hit"; the creature then sends "hold" (stay here),
// "shake" (wobble once) and "park" (back to the shelf).

fn start() {
    this.shelf = this.position;
    this.busy = false;
    this.state = "idle";
    this.wobble = 0.0;
}

fn park() {
    this.state = "idle";
    this.busy = false;
    this.position = this.shelf;
    this.velocity = vec3(0.0);
    this.angular_velocity = vec3(0.0);
    this.visible = false;
}

fn on_message(name, data, sender) {
    if name == "throw" {
        this.state = "flying";
        this.busy = true;
        this.visible = true;
        this.position = data.from;
        this.velocity = data.vel;
        this.angular_velocity = vec3(6.0, 0.0, 0.0);
        this.t = 0.0;
    } else if name == "hold" {
        this.state = "held";
        this.hold_at = data.at;
        this.position = data.at;
        this.velocity = vec3(0.0);
        this.angular_velocity = vec3(0.0);
    } else if name == "shake" {
        this.wobble = 0.5;
    } else if name == "park" {
        this.park();
    }
}

fn update(dt) {
    if this.state == "flying" {
        this.t += dt;
        if this.t > 4.0 || this.position.y < -5.0 {
            send("Player", "orb_lost", ());
            this.park();
        }
    } else if this.state == "landed" {
        this.t += dt;
        if this.t > 1.2 {
            send("Player", "orb_lost", ());
            this.park();
        }
    } else if this.state == "held" {
        // Hover in place (gravity keeps pulling, so hold the position every frame).
        this.position = this.hold_at;
        this.velocity = vec3(0.0);
        this.wobble -= dt;
        let w = if this.wobble > 0.0 { sin(this.wobble * 25.0) * 25.0 } else { 0.0 };
        this.rotation = vec3(0.0, 0.0, w);
    }
}

fn on_collision(other) {
    if this.state != "flying" { return; }
    if other.name.starts_with("Wild ") {
        send(other, "orb_hit", #{ orb_level: 8.0 });   // Capture Orb: orb_level 8
        this.state = "hit";
    } else {
        this.state = "landed";
        this.t = 0.0;
        play_sound("sfx/pickup.ogg");
    }
}
