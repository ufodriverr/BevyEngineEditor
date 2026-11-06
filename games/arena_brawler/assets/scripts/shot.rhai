// A projectile. Spawned by a Spawner (which gives it a Mover velocity and a
// Lifetime). Its name says who fired it: "PShot ..." hits enemies,
// "EShot ..." hits the player. Damage / radius / knockback come from params.
// Dies on walls and pillars (short raycast ahead) and on the arena edge.

fn start() {
    this.dmg = param("damage", 15.0);
    this.radius = param("radius", 0.7);
    this.knock = param("knockback", 3.0);
    this.slow = param("slow", 0.0);
    this.player_shot = this.name.starts_with("PShot");
    let m = this.get("Mover");
    this.vel = if m == () { vec3(0.0) } else { vec3(m.velocity[0], m.velocity[1], m.velocity[2]) };
    this.age = 0.0;
    this.done = false;
}

fn update(dt) {
    if this.done { return; }
    this.age += dt;
    let p = this.world_position;
    let dir = this.vel.normalized();
    if this.player_shot {
        for e in find_all("Enemy") {
            if e.exists {
                let d = e.world_position - p; d.y = 0.0;
                let r = this.radius + if e.name.starts_with("Enemy Brute") { 0.8 } else if e.name.starts_with("Enemy Tyrant") { 1.4 } else { 0.0 };
                if d.length() < r {
                    let power = 1.0;
                    let pl = find("Player");
                    if pl != () && pl.has("power") { power = pl.power; }
                    let msg = #{ dmg: this.dmg * power, knock: dir * this.knock };
                    if this.slow > 0.0 { msg.slow = this.slow; }
                    send(e, "hit", msg);
                    play_sound("audio/hit.ogg");
                    this.finish();
                    return;
                }
            }
        }
    } else {
        let pl = find("Player");
        if pl != () {
            let d = pl.world_position + vec3(0.0, 0.9, 0.0) - p;
            d.y = 0.0;
            if d.length() < this.radius {
                send(pl, "hurt", #{ dmg: this.dmg, knock: dir * this.knock });
                this.finish();
                return;
            }
        }
    }
    // walls / pillars (anything with a collider that is not a character)
    if this.age > 0.05 {
        let hit = raycast(p, dir, this.vel.length() * dt + 0.25, this);
        if hit.hit && hit.entity != () {
            let n = hit.entity.name;
            if !n.starts_with("Enemy") && n != "Player" && !n.starts_with("PShot") && !n.starts_with("EShot") {
                this.finish();
                return;
            }
        }
    }
    if abs(p.x) > 16.0 || abs(p.z) > 16.0 { this.finish(); }
}

fn finish() {
    this.done = true;
    this.destroy();
}
