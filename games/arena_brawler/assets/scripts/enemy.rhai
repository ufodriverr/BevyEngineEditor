// Enemies of the Cinder Pit. One script, `kind` param:
//   ashling  - fast chaser, bites
//   spitter  - keeps its distance and lobs cinder spit
//   brute    - mini-boss: slow, telegraphed ground slam
//   tyrant   - boss with three phases (slams + spit, then summons, then fire rings)
//
// Needs on the same entity: RigidBody3d (Dynamic, rotation locked), Collider3d,
// ShaderMaterial with shaders/enemy.wgsl (hit flash, dissolve, enrage),
// a ParticleEmitter (emitting off: hit sparks / slam telegraph) and a Spawner
// (count 0: spit projectiles, then the loot drop on death).
// Messages in:  hit #{dmg, knock, slow?}
// Messages out: Player <- hurt, Director <- killed / boss_hp / summon

fn stats(kind) {
    switch kind {
        "spitter" => #{ hp: 34.0, speed: 2.8, dmg: 10.0, range: 9.0, cd: 2.2, mass: 1.5, xp: 2 },
        "brute" => #{ hp: 320.0, speed: 2.3, dmg: 26.0, range: 3.4, cd: 3.2, mass: 8.0, xp: 10 },
        "tyrant" => #{ hp: 1100.0, speed: 2.0, dmg: 30.0, range: 4.2, cd: 2.6, mass: 25.0, xp: 50 },
        _ => #{ hp: 42.0, speed: 3.8, dmg: 8.0, range: 1.4, cd: 0.9, mass: 1.0, xp: 1 }
    }
}

fn start() {
    this.kind = param("kind", "ashling");
    this.s = stats(this.kind);
    // waves get tougher: the Director stores a multiplier on itself
    let dir = find("Director");
    let scale = if dir != () && dir.has("hp_scale") { dir.hp_scale } else { 1.0 };
    this.max_hp = this.s.hp * scale;
    this.hp = this.max_hp;
    this.atk_cd = 1.0 + random() * 1.0;
    this.stagger = 0.0;
    this.slow_t = 0.0;
    this.flash = 0.0;
    this.dying = -1.0;
    this.windup = 0.0;
    this.fx_t = 0.0;
    this.shots = 0;
    this.phase = 1;
    this.summon_t = 6.0;
    this.ring_t = 4.0;
    this.ring_left = 0;
    this.ring_ang = 0.0;
    this.strafe = if random() < 0.5 { 1.0 } else { -1.0 };
    this.enrage = 0.0;
    this.shader_dirty = true;
    this.set("Spawner", #{ count: 0, interval: 0.01, spawn_on_start: true, lifetime: 3.0, velocity: [0.0, 0.0, 0.0] });
    if this.kind == "tyrant" || this.kind == "brute" {
        send("Director", "boss_hp", #{ name: if this.kind == "tyrant" { "THE EMBER TYRANT" } else { "Slag Brute" }, hp: this.hp, max: this.max_hp });
    }
}

fn flat_to(target) {
    let d = target - this.world_position;
    d.y = 0.0;
    d
}

fn shoot(dir, speed, prefab) {
    this.shots += 1;
    let v = dir.normalized() * speed;
    this.set("Spawner", #{ prefab: prefab, name: "EShot " + this.kind, count: this.shots, velocity: [v.x, 0.0, v.z], lifetime: 3.0 });
}

fn rotate_flat(v, deg) {
    let r = rad(deg);
    vec3(v.x * cos(r) - v.z * sin(r), 0.0, v.x * sin(r) + v.z * cos(r))
}

fn spark(seconds) {
    this.set("ParticleEmitter", #{ emitting: true });
    this.fx_t = seconds;
}

fn walk(dir, speed) {
    let v = this.velocity;
    let s = if this.slow_t > 0.0 { speed * 0.5 } else { speed };
    let d = dir.normalized() * s;
    this.velocity = vec3(d.x, v.y, d.z);
    if dir.length() > 0.01 {
        this.look_at(this.world_position + vec3(dir.x, 0.0, dir.z));
    }
}

fn update(dt) {
    // ---- death: burn away, drop loot, go
    if this.dying >= 0.0 {
        this.dying += dt;
        let amount = clamp(this.dying / 0.7, 0.0, 1.0);
        this.set("ShaderMaterial", #{ extra_params: [amount, 0.0, this.enrage, 0.0] });
        this.velocity = vec3(0.0, this.velocity.y, 0.0);
        if this.dying > 0.75 { this.destroy(); }
        return;
    }

    // ---- timers
    if this.flash > 0.0 { this.flash = max(0.0, this.flash - dt * 6.0); this.shader_dirty = true; }
    if this.fx_t > 0.0 {
        this.fx_t -= dt;
        if this.fx_t <= 0.0 { this.set("ParticleEmitter", #{ emitting: false }); }
    }
    if this.slow_t > 0.0 { this.slow_t -= dt; }
    this.atk_cd -= dt;
    if this.shader_dirty {
        this.shader_dirty = this.flash > 0.0;
        this.set("ShaderMaterial", #{ extra_params: [0.0, this.flash, this.enrage, 0.0] });
    }

    if this.stagger > 0.0 { this.stagger -= dt; return; }   // knocked back: physics owns us

    let player = find("Player");
    if player == () || (player.has("dead") && player.dead) {
        this.walk(vec3(0.0), 0.0);
        return;
    }
    let to = this.flat_to(player.world_position);
    let dist = to.length();

    if this.kind == "ashling" {
        if dist > this.s.range * 0.8 { this.walk(to, this.s.speed); } else { this.walk(to, 0.3); }
        if dist < this.s.range && this.atk_cd <= 0.0 {
            this.atk_cd = this.s.cd;
            send(player, "hurt", #{ dmg: this.s.dmg, knock: to.normalized() * 6.0 });
        }
    } else if this.kind == "spitter" {
        // keep 6..10 m away, strafe around the player
        let side = vec3(-to.z, 0.0, to.x).normalized() * this.strafe;
        let mv = if dist < 6.0 { -to.normalized() + side * 0.5 } else if dist > 10.0 { to.normalized() } else { side };
        this.walk(mv, this.s.speed);
        if dist < 13.0 && this.atk_cd <= 0.0 {
            this.atk_cd = this.s.cd + random() * 0.6;
            this.look_at(player.world_position);
            this.shoot(to, 9.0, "prefabs/Shot_Spit.scn.ron");
            play_sound("audio/throw.ogg");
            if random() < 0.3 { this.strafe = -this.strafe; }
        }
    } else {
        this.big_update(dt, player, to, dist);
    }
}

// Brute and Tyrant: walk in, wind up a slam (sparks ring = telegraph), slam.
fn big_update(dt, player, to, dist) {
    if this.windup > 0.0 {
        this.windup -= dt;
        this.walk(vec3(0.0), 0.0);
        if this.windup <= 0.0 {
            this.set("ParticleEmitter", #{ emitting: false });
            play_sound("audio/node_break.ogg");
            send("Director", "shake", 0.4);
            if dist < this.s.range + 0.5 {
                send(player, "hurt", #{ dmg: this.s.dmg, knock: to.normalized() * 14.0 });
            }
            // knock nearby enemies? no - only the hero
        }
        return;
    }

    if this.kind == "tyrant" {
        let frac = this.hp / this.max_hp;
        let new_phase = if frac <= 0.25 { 3 } else if frac <= 0.6 { 2 } else { 1 };
        if new_phase != this.phase {
            this.phase = new_phase;
            this.enrage = if new_phase == 3 { 1.0 } else { 0.5 };
            this.shader_dirty = true;
            this.s.speed = if new_phase == 3 { 3.2 } else { 2.6 };
            send("Director", "boss_phase", new_phase);
            play_sound("audio/creature_cry.ogg");
        }
        if this.phase >= 2 {
            this.summon_t -= dt;
            if this.summon_t <= 0.0 {
                this.summon_t = 9.0;
                send("Director", "summon", 2);
            }
        }
        if this.phase == 3 {
            this.ring_t -= dt;
            if this.ring_t <= 0.0 && this.ring_left == 0 {
                this.ring_t = 4.0;
                this.ring_left = 12;
                this.ring_ang = random() * 30.0;
            }
        }
        if this.ring_left > 0 {
            // one shot per frame: a spiral of cinders
            this.shoot(this.rotate_flat(vec3(1.0, 0.0, 0.0), this.ring_ang), 7.0, "prefabs/Shot_Cinder.scn.ron");
            this.ring_ang += 30.0;
            this.ring_left -= 1;
        }
        // phase 1+: aimed spit triplets between slams
        if this.atk_cd <= 0.0 && dist > this.s.range + 1.0 && dist < 16.0 {
            this.atk_cd = 2.4;
            this.ring_left = 0;
            this.shoot(to, 10.0, "prefabs/Shot_Cinder.scn.ron");
            this.volley = 2;
            play_sound("audio/throw.ogg");
        }
        if this.has("volley") && this.volley > 0 {
            this.volley -= 1;
            this.shoot(this.rotate_flat(to, if this.volley == 1 { 18.0 } else { -18.0 }), 10.0, "prefabs/Shot_Cinder.scn.ron");
        }
    }

    if dist > this.s.range * 0.8 {
        this.walk(to, this.s.speed);
    } else {
        this.walk(to, 0.0);
    }
    if dist < this.s.range && this.atk_cd <= 0.0 {
        this.atk_cd = this.s.cd;
        this.windup = if this.kind == "tyrant" && this.phase == 3 { 0.6 } else { 0.9 };
        this.set("ParticleEmitter", #{ emitting: true });
        this.fx_t = 0.0;
        play_sound("audio/shake.ogg");
    }
}

fn on_message(name, data, sender) {
    if name != "hit" || this.dying >= 0.0 { return; }
    this.hp -= data.dmg;
    this.flash = 1.0;
    this.shader_dirty = true;
    this.spark(0.08);
    if data.slow != () { this.slow_t = data.slow; }
    let k = data.knock;
    if k != () && k.length() > 0.01 {
        // big ones barely budge
        let resist = if this.kind == "tyrant" { 0.12 } else if this.kind == "brute" { 0.3 } else { 1.0 };
        this.apply_impulse(vec3(k.x, 0.0, k.z) * this.s.mass * resist + vec3(0.0, 1.5 * this.s.mass * resist, 0.0));
        this.stagger = 0.25 * resist;
    }
    if this.kind == "tyrant" || this.kind == "brute" {
        send("Director", "boss_hp", #{ name: if this.kind == "tyrant" { "THE EMBER TYRANT" } else { "Slag Brute" }, hp: max(0.0, this.hp), max: this.max_hp });
    }
    if this.hp <= 0.0 {
        this.dying = 0.0;
        this.set("ParticleEmitter", #{ emitting: true, rate: 300.0 });
        play_sound("audio/node_break.ogg");
        send("Director", "killed", #{ kind: this.kind, xp: this.s.xp });
        send("Player", "kill", 1);
        this.drop_loot();
    }
}

fn drop_loot() {
    let r = random();
    let id = "";
    if this.kind == "tyrant" { id = "gear"; }
    else if this.kind == "brute" { id = "gear"; }
    else if r < 0.12 { id = "gear"; }
    else if r < 0.32 { id = "health"; }
    else if r < 0.45 { id = "mana"; }
    if id == "" { return; }
    if id == "gear" {
        let pool = ["ember_signet", "glass_focus", "cinderplate", "ashwalker_boots", "thirsting_thorn", "runed_edge"];
        let idx = (random() * pool.len().to_float()).floor().to_int();
        if idx >= pool.len() { idx = pool.len() - 1; }
        id = pool[idx];
    }
    let prefab = if id == "health" { "prefabs/Loot_Health.scn.ron" } else if id == "mana" { "prefabs/Loot_Mana.scn.ron" } else { "prefabs/Loot_Gear.scn.ron" };
    this.shots += 1;
    this.set("Spawner", #{ prefab: prefab, name: "Loot " + id, count: this.shots, velocity: [0.0, 0.0, 0.0], lifetime: 25.0 });
}
