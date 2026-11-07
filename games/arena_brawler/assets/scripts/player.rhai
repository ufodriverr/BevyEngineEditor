// Ashen Circle - the player hero. One script for all three classes; the
// `class` param picks the kit ("warden", "hexblade", "thornseer").
//
// Needs on the same entity: CharacterController3d (keyboard off), a Spawner
// (count 0; this script fires projectiles through it), a ParticleEmitter
// (emitting off; hurt sparks). Children with unique names are used as FX:
// "WardBubble" (shield sphere), "NovaFX", "HealFX", "SwingFX" emitters.
//
// Controls: WASD move, Space / J / left mouse = basic attack, Q / K = ability 1,
// E / L = ability 2, 1-4 equip from bag, I = inventory panel.
// Talks to: "Director" (player_died), enemies (hit), HUD texts.

fn kit(cls) {
    if cls == "hexblade" {
        return #{
            title: "Hexblade", hp: 100.0, mp: 140.0, speed: 5.6,
            a0: #{ name: "Ember Bolt", cd: 0.35, cost: 3.0 },
            a1: #{ name: "Frost Nova", cd: 7.0, cost: 30.0 },
            a2: #{ name: "Blink", cd: 4.0, cost: 20.0 },
        };
    }
    if cls == "thornseer" {
        return #{
            title: "Thornseer", hp: 120.0, mp: 100.0, speed: 6.0,
            a0: #{ name: "Thorn Shot", cd: 0.28, cost: 0.0 },
            a1: #{ name: "Bramble Volley", cd: 6.0, cost: 25.0 },
            a2: #{ name: "Mending Bloom", cd: 14.0, cost: 40.0 },
        };
    }
    #{
        title: "Warden", hp: 170.0, mp: 70.0, speed: 5.2,
        a0: #{ name: "Cleave", cd: 0.55, cost: 0.0 },
        a1: #{ name: "Ram Charge", cd: 5.0, cost: 20.0 },
        a2: #{ name: "Bulwark", cd: 12.0, cost: 35.0 },
    }
}

// Gear the enemies drop. slot -> what it does.
fn item_info(id) {
    switch id {
        "ember_signet" => #{ label: "Ember Signet", slot: "charm", desc: "+30% power" },
        "glass_focus" => #{ label: "Glass Focus", slot: "weapon", desc: "-25% cooldowns" },
        "cinderplate" => #{ label: "Cinderplate", slot: "armor", desc: "+50 max HP" },
        "ashwalker_boots" => #{ label: "Ashwalker Boots", slot: "boots", desc: "+20% speed" },
        "thirsting_thorn" => #{ label: "Thirsting Thorn", slot: "charm", desc: "+4 HP per kill" },
        "runed_edge" => #{ label: "Runed Edge", slot: "weapon", desc: "+20% power, +10% speed" },
        _ => #{ label: id, slot: "charm", desc: "?" }
    }
}

fn start() {
    this.cls = param("class", "warden");
    this.k = kit(this.cls);
    this.base_hp = this.k.hp;
    this.max_hp = this.k.hp;
    this.hp = this.k.hp;
    this.max_mp = this.k.mp;
    this.mp = this.k.mp;
    this.cd = [0.0, 0.0, 0.0];
    this.power = 1.0;
    this.cd_mult = 1.0;
    this.speed_mult = 1.0;
    this.lifesteal = 0.0;
    this.equip = #{ weapon: "", armor: "", boots: "", charm: "" };
    this.bag = [];
    this.show_bag = false;
    this.dead = false;
    this.kills = 0;
    // timed states
    this.dash_t = 0.0;
    this.dash_dir = vec3(0.0, 0.0, -1.0);
    this.dash_hit = [];
    this.ward_t = 0.0;
    this.knock_t = 0.0;
    this.knock_v = vec3(0.0);
    this.hurt_fx_t = 0.0;
    this.volley_left = 0;
    this.volley_t = 0.0;
    this.shots = 0;           // Spawner count so far
    this.facing = vec3(0.0, 0.0, -1.0);
    this.cur_speed = -1.0;
    this.hud_t = 0.0;
    this.set("Spawner", #{ count: 0, interval: 0.01, spawn_on_start: true, lifetime: 2.0, velocity: [0.0, 0.0, 0.0] });
    print(`${this.k.title} enters the Cinder Pit`);
    this.recalc();
    this.hud();
    set_text("HUD Class", this.k.title);
}

// ---------------------------------------------------------------- helpers

fn recalc() {
    let power = 1.0; let cdm = 1.0; let spd = 1.0; let hp = this.base_hp; let ls = 0.0;
    for slot in this.equip.keys() {
        let id = this.equip[slot];
        if id == "ember_signet" { power += 0.3; }
        if id == "glass_focus" { cdm *= 0.75; }
        if id == "cinderplate" { hp += 50.0; }
        if id == "ashwalker_boots" { spd += 0.2; }
        if id == "thirsting_thorn" { ls += 4.0; }
        if id == "runed_edge" { power += 0.2; spd += 0.1; }
    }
    let gain = hp - this.max_hp;
    this.power = power; this.cd_mult = cdm; this.speed_mult = spd; this.lifesteal = ls;
    this.max_hp = hp;
    if gain > 0.0 { this.hp += gain; }
    this.hp = min(this.hp, this.max_hp);
}

fn bar(v, maxv, n) {
    let filled = clamp((v / maxv * n).round(), 0.0, n).to_int();
    let s = "";
    for i in 0..n.to_int() { s += if i < filled { "|" } else { "." }; }
    s
}

fn hud() {
    // Numbers as text, the fill as a HudBar under them (one object each).
    set_text("HUD HP", `HP ${this.hp.round().to_int()}/${this.max_hp.to_int()}`);
    set_bar("HUD HP", this.hp / this.max_hp);
    set_text("HUD MP", `MP ${this.mp.round().to_int()}/${this.max_mp.to_int()}`);
    set_bar("HUD MP", this.mp / this.max_mp);
    let keys = ["Space", "Q", "E"];
    let names = [this.k.a0.name, this.k.a1.name, this.k.a2.name];
    let costs = [this.k.a0.cost, this.k.a1.cost, this.k.a2.cost];
    let line = "";
    for i in 0..3 {
        let state = if this.cd[i] > 0.05 { `${(this.cd[i] * 10.0).round() / 10.0}s` } else if this.mp < costs[i] { "no mana" } else { "READY" };
        line += `[${keys[i]}] ${names[i]}: ${state}     `;
    }
    set_text("HUD Abilities", line);
    let g = "GEAR\n";
    for slot in ["weapon", "armor", "boots", "charm"] {
        let id = this.equip[slot];
        g += if id == "" { `${slot}: -${"\n"}` } else { `${slot}: ${item_info(id).label} (${item_info(id).desc})${"\n"}` };
    }
    g += `power x${(this.power * 100.0).round() / 100.0}  cd x${(this.cd_mult * 100.0).round() / 100.0}  kills ${this.kills}`;
    set_text("HUD Gear", g);
    if this.show_bag {
        let b = "BAG (press 1-4 to equip)\n";
        if this.bag.len() == 0 { b += "(empty)"; }
        let i = 1;
        for id in this.bag { b += `${i}. ${item_info(id).label} [${item_info(id).slot}] ${item_info(id).desc}${"\n"}`; i += 1; }
        set_text("HUD Bag", b);
    } else {
        set_text("HUD Bag", `[I] bag (${this.bag.len()})`);
    }
}

fn enemies_in_radius(center, radius) {
    let out = [];
    for e in find_all("Enemy") {
        if e.exists {
            let d = e.world_position - center;
            d.y = 0.0;
            if d.length() <= radius { out.push(e); }
        }
    }
    out
}

fn hit_enemy(e, dmg, knock, extra) {
    let m = #{ dmg: dmg * this.power, knock: knock };
    if extra != () { for k in extra.keys() { m[k] = extra[k]; } }
    send(e, "hit", m);
}

fn fire(prefab, name, dir, speed, height) {
    this.shots += 1;
    let v = dir.normalized() * speed;
    this.set("Spawner", #{ prefab: prefab, name: name, count: this.shots, velocity: [v.x, v.y, v.z], lifetime: 1.6, interval: 0.01 });
}

fn rotate_flat(v, deg) {
    let r = rad(deg);
    vec3(v.x * cos(r) - v.z * sin(r), 0.0, v.x * sin(r) + v.z * cos(r))
}

fn try_cast(i) {
    let a = if i == 0 { this.k.a0 } else if i == 1 { this.k.a1 } else { this.k.a2 };
    if this.cd[i] > 0.0 || this.mp < a.cost { return false; }
    this.mp -= a.cost;
    this.cd[i] = a.cd * this.cd_mult;
    true
}

// ---------------------------------------------------------------- abilities

fn ability(i) {
    if !this.try_cast(i) { return; }
    let f = this.facing;
    let p = this.world_position;
    if this.cls == "warden" {
        if i == 0 {
            // Cleave: 130 degree arc in front
            play_sound("audio/swing.ogg");
            emit("burst", #{ target: "SwingFX", count: 40 });
            for e in this.enemies_in_radius(p, 2.6) {
                let d = (e.world_position - p); d.y = 0.0;
                if d.length() < 0.8 || dot(d.normalized(), f) > 0.42 {
                    this.hit_enemy(e, 22.0, d.normalized() * 6.0, ());
                }
            }
        } else if i == 1 {
            // Ram Charge: dash forward, hitting everything on the way once
            play_sound("audio/glide.ogg");
            this.dash_t = 0.3; this.dash_dir = f; this.dash_hit = [];
        } else {
            // Bulwark: damage shield + shove everyone nearby
            play_sound("audio/summon.ogg");
            this.ward_t = 4.0;
            let w = find("WardBubble");
            if w != () { w.visible = true; }
            for e in this.enemies_in_radius(p, 4.5) {
                let d = (e.world_position - p); d.y = 0.0;
                this.hit_enemy(e, 10.0, d.normalized() * 11.0, ());
            }
        }
    } else if this.cls == "hexblade" {
        if i == 0 {
            play_sound("audio/throw.ogg");
            this.fire("prefabs/Shot_Ember.scn.ron", "PShot Ember", f, 18.0, 1.0);
        } else if i == 1 {
            play_sound("audio/splash.ogg");
            emit("burst", #{ target: "NovaFX", count: 160 });
            for e in this.enemies_in_radius(p, 5.0) {
                let d = (e.world_position - p); d.y = 0.0;
                this.hit_enemy(e, 25.0, d.normalized() * 4.0, #{ slow: 3.0 });
            }
        } else {
            // Blink: jump ahead, stopping before walls and pillars
            play_sound("audio/glide.ogg");
            emit("burst", #{ target: "HealFX", count: 30 });
            let dist = 6.5;
            let hit = raycast(p + vec3(0.0, 1.0, 0.0), f, dist, this);
            if hit.hit { dist = max(0.0, hit.distance - 0.7); }
            this.position = this.position + f * dist;
            emit("burst", #{ target: "NovaFX", count: 40 });
        }
    } else {
        if i == 0 {
            play_sound("audio/throw.ogg");
            this.fire("prefabs/Shot_Thorn.scn.ron", "PShot Thorn", f, 24.0, 1.0);
        } else if i == 1 {
            play_sound("audio/shake.ogg");
            this.volley_left = 5; this.volley_t = 0.0;
        } else {
            play_sound("audio/levelup.ogg");
            emit("burst", #{ target: "HealFX", count: 120 });
            this.hp = min(this.max_hp, this.hp + 45.0);
            this.ward_t = 1.5;   // brief damage reduction while blooming
        }
    }
}

// ---------------------------------------------------------------- frame

fn update(dt) {
    if this.dead { return; }
    for i in 0..3 { this.cd[i] = max(0.0, this.cd[i] - dt); }
    this.mp = min(this.max_mp, this.mp + 6.0 * dt);

    // movement input (camera looks north = -Z)
    let x = axis("A", "D") + axis("Left", "Right");
    let z = axis("W", "S") + axis("Up", "Down");
    let dir = vec3(x, 0.0, z);
    let speed = this.k.speed * this.speed_mult;
    if this.dash_t > 0.0 {
        this.dash_t -= dt;
        dir = this.dash_dir;
        speed = 22.0;
        for e in this.enemies_in_radius(this.world_position, 1.7) {
            if !this.dash_hit.contains(e.id) {
                this.dash_hit.push(e.id);
                let side = (e.world_position - this.world_position); side.y = 0.0;
                this.hit_enemy(e, 30.0, (this.dash_dir * 1.0 + side.normalized() * 0.6).normalized() * 12.0, ());
                play_sound("audio/hit.ogg");
            }
        }
    } else if this.knock_t > 0.0 {
        this.knock_t -= dt;
        dir = this.knock_v.normalized();
        speed = this.knock_v.length();
    }
    if dir.length() > 0.01 {
        dir = dir.normalized();
        if this.dash_t <= 0.0 && this.knock_t <= 0.0 { this.facing = dir; }
        this.move(dir);
    }
    if speed != this.cur_speed {
        this.cur_speed = speed;
        this.set("CharacterController3d", #{ speed: speed });
    }

    // abilities
    if key_pressed("Space") || key_pressed("J") || mouse_pressed("Left") { this.ability(0); }
    if key_just_pressed("Q") || key_just_pressed("K") { this.ability(1); }
    if key_just_pressed("E") || key_just_pressed("L") { this.ability(2); }
    if this.volley_left > 0 {
        this.volley_t -= dt;
        if this.volley_t <= 0.0 {
            let ang = (this.volley_left - 3).to_float() * 12.0;
            this.fire("prefabs/Shot_Thorn.scn.ron", "PShot Thorn", this.rotate_flat(this.facing, ang), 22.0, 1.0);
            this.volley_left -= 1;
            this.volley_t = 0.04;
        }
    }

    // shield
    if this.ward_t > 0.0 {
        this.ward_t -= dt;
        if this.ward_t <= 0.0 {
            let w = find("WardBubble");
            if w != () { w.visible = false; }
        }
    }
    if this.hurt_fx_t > 0.0 {
        this.hurt_fx_t -= dt;
        if this.hurt_fx_t <= 0.0 { this.set("ParticleEmitter", #{ emitting: false }); }
    }

    // inventory
    if key_just_pressed("I") || key_just_pressed("Tab") { this.show_bag = !this.show_bag; }
    for n in 1..5 {
        if key_just_pressed(`${n}`) && n <= this.bag.len() {
            let id = this.bag[n - 1];
            let slot = item_info(id).slot;
            let old = this.equip[slot];
            this.equip[slot] = id;
            this.bag.remove(n - 1);
            if old != "" { this.bag.push(old); }
            this.recalc();
            play_sound("audio/ui_click.ogg");
        }
    }

    // keep inside the arena even if something pushes hard
    let pp = this.position;
    if pp.y < -5.0 { this.position = vec3(0.0, 0.5, 0.0); }

    this.hud_t -= dt;
    if this.hud_t <= 0.0 { this.hud_t = 0.1; this.hud(); }
}

fn on_message(name, data, sender) {
    if this.dead { return; }
    if name == "hurt" {
        let dmg = data.dmg;
        if this.ward_t > 0.0 { dmg *= 0.3; }
        this.hp -= dmg;
        play_sound("audio/hit.ogg");
        this.set("ParticleEmitter", #{ emitting: true });
        this.hurt_fx_t = 0.12;
        if data.knock != () && this.dash_t <= 0.0 {
            this.knock_v = data.knock;
            this.knock_t = 0.15;
        }
        set_text("HUD Damage", `-${dmg.round().to_int()}`);
        send("Director", "player_hurt", dmg);
        if this.hp <= 0.0 {
            this.hp = 0.0;
            this.dead = true;
            this.hud();
            this.visible = false;
            play_sound("audio/node_break.ogg");
            send("Director", "player_died", this.kills);
        }
    } else if name == "loot" {
        let id = data;
        if id == "health" {
            this.hp = min(this.max_hp, this.hp + 35.0);
            play_sound("audio/pickup.ogg");
            emit("burst", #{ target: "HealFX", count: 40 });
        } else if id == "mana" {
            this.mp = min(this.max_mp, this.mp + 45.0);
            play_sound("audio/pickup.ogg");
        } else {
            let slot = item_info(id).slot;
            if this.equip[slot] == "" {
                this.equip[slot] = id;
                this.recalc();
            } else {
                this.bag.push(id);
            }
            play_sound("audio/levelup.ogg");
            set_text("HUD Banner", `Found: ${item_info(id).label}${"\n"}${item_info(id).desc}`);
            send("Director", "banner", 2.0);
        }
    } else if name == "kill" {
        this.kills += 1;
        if this.lifesteal > 0.0 { this.hp = min(this.max_hp, this.hp + this.lifesteal); }
    }
}
