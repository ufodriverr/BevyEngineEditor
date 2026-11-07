// The player: third-person movement relative to the camera, sprint (stamina), jump, melee, orb throwing,
// crafting, the inventory, the party and the whole HUD. Numbers from the kit's content/rules.ron.
//
//   W A S D     move (relative to the camera)        Shift   sprint (drains stamina)
//   Space       jump (costs stamina)                 Left mouse / F   attack, gather
//   Q           hold to aim an orb (shows the capture chance), release to throw
//   C           craft a Capture Orb (1 Spark Shard, 2 Stone, 1 Wood)
//   Arrow keys  turn / tilt the camera (no mouse look in scripts)
//   Debug: F6 auto-run, F7 auto-sprint, F8 face the nearest creature (synthetic input cannot hold keys)

fn start() {
    // rules.ron: player_hp 400, player_stamina 100, player_attack 100, player_defense 100.
    this.max_hp = 400.0;
    this.hp = this.max_hp;
    this.max_stamina = 100.0;
    this.stamina = this.max_stamina;
    this.attack = 100.0;
    this.defense = 100.0;
    this.weapon_power = 45.0;     // Wooden Club (items.ron attack 45)
    this.level = 1;
    this.exp = 0;
    this.stamina_wait = 0.0;
    this.exhausted = false;
    this.cam_yaw = 0.0;
    this.cam_pitch = 20.0;
    this.cam_dist = 6.5;
    this.attack_cd = 0.0;
    this.swing = 0.0;
    this.hurt_flash = 0.0;
    this.q_was_down = false;
    this.target_id = -1;          // the creature the HudTarget plate follows
    this.auto_run = false;
    this.auto_sprint = false;
    this.cur_speed = 0.0;
    this.items = #{ wood: 0, stone: 0, fiber: 0, spark_shard: 1, capture_orb: 3 };
    this.party = [];
    this.storage = 0;
    this.captures = 0;
    this.msgs = [];
    this.dmg_t = 0.0;
    this.spawn_point = this.position;
    this.hud_t = 0.0;
    this.say("Welcome to the island. Hit trees and rocks, weaken a creature, then throw an orb (Q).");
}

// ---------------------------------------------------------------- helpers

// Script set() takes Bevy's reflected colour form only (no "#rrggbb" like the API).
fn rgb(r, g, b) {
    #{ Srgba: #{ red: r, green: g, blue: b, alpha: 1.0 } }
}

fn say(text) {
    // Vars read through `this.x` are copies: change a local and write it back.
    let m = this.msgs;
    m.push(#{ text: text, t: 6.0 });
    while m.len() > 5 { m.remove(0); }
    this.msgs = m;
}

fn item_name(id) {
    switch id {
        "wood" => "Wood",
        "stone" => "Stone",
        "fiber" => "Fiber",
        "spark_shard" => "Spark Shard",
        "capture_orb" => "Capture Orb",
        "fluff" => "Fluff",
        "ember_sac" => "Ember Sac",
        "raw_meat" => "Raw Meat",
        "hide" => "Hide",
        _ => id,
    }
}

fn add_item(id, count) {
    let it = this.items;
    if id in it { it[id] += count; } else { it[id] = count; }
    this.items = it;
}

// Experience curve (creature.rs next_exp): exp_base 30 x level ^ 1.5.
fn gain_exp(amount) {
    this.exp += amount;
    let need = (30.0 * (this.level.to_float() ** 1.5)).round().to_int();
    while this.exp >= need {
        this.exp -= need;
        this.level += 1;
        this.max_hp += 80.0;     // point_hp per level (status point spent on HP)
        this.hp = this.max_hp;
        play_sound("sfx/levelup.ogg");
        this.say(`Level up! You are now level ${this.level}.`);
        need = (30.0 * (this.level.to_float() ** 1.5)).round().to_int();
    }
}

fn fx(name, at, count) {
    let e = find(name);
    if e != () {
        e.position = at;
        emit("burst", #{ target: name, count: count });
    }
}

// Camera-relative flat directions from the camera yaw (degrees).
fn cam_forward() {
    let y = rad(this.cam_yaw);
    vec3(-sin(y), 0.0, -cos(y))
}

fn cam_right() {
    let y = rad(this.cam_yaw);
    vec3(cos(y), 0.0, -sin(y))
}

fn flat_forward() {
    let f = this.forward;
    let v = vec3(f.x, 0.0, f.z);
    if v.length() < 0.01 { vec3(0.0, 0.0, -1.0) } else { v.normalized() }
}

// The wild creature the player aims at: in front, within range, the most centred one.
fn aim_target(range, min_dot) {
    let best = ();
    let best_score = -1.0;
    let fwd = this.flat_forward();
    for c in find_all("Wild ") {
        if !c.exists || !c.visible { continue; }
        let d = c.world_position - this.position;
        d.y = 0.0;
        let dist = d.length();
        if dist > range || dist < 0.01 { continue; }
        let facing = dot(d.normalized(), fwd);
        if facing < min_dot { continue; }
        let score = facing - dist / range * 0.5;
        if score > best_score { best_score = score; best = c; }
    }
    best
}

// Capture chance (ck_core capture.rs): hp_factor x level_factor x catch_rate x back bonus.
fn capture_chance(c, orb_level) {
    let hp_factor = 1.0 - 0.8 * clamp(c.hp / c.max_hp, 0.0, 1.0);
    let level_factor = clamp((orb_level - c.level.to_float() + 12.0) / 24.0, 0.0, 1.0);
    let back = if c.noticed { 1.0 } else { 1.3 };
    clamp(hp_factor * level_factor * c.catch_rate * back, 0.0, 1.0)
}

// ---------------------------------------------------------------- actions

fn do_attack() {
    this.attack_cd = 0.55;
    this.swing = 0.3;
    play_sound("sfx/swing.ogg");
    let fwd = this.flat_forward();
    // Creatures first: the most centred one within reach.
    let c = this.aim_target(2.4, 0.35);
    if c != () {
        send(c, "hit", #{ power: this.weapon_power, attack: this.attack });
        return;
    }
    // Resource nodes: a short ray at knee height, then waist height.
    for h in [0.45, 1.0] {
        let hit = raycast(this.position + vec3(0.0, h, 0.0), fwd, 2.2, this);
        if hit.hit && hit.entity != () {
            let n = hit.entity.name;
            if n.starts_with("Tree") || n.starts_with("Rock") || n.starts_with("Crystal") {
                send(hit.entity, "hit", #{ power: 30.0 });
                return;
            }
        }
    }
}

fn throw_orb() {
    let it = this.items;
    if it.capture_orb <= 0 {
        this.say("No Capture Orbs left. Craft one with C (1 Spark Shard, 2 Stone, 1 Wood).");
        play_sound("sfx/ui_click.ogg");
        return;
    }
    let orb = find("Orb");
    if orb == () || orb.busy {
        return;
    }
    it.capture_orb -= 1;
    this.items = it;
    // Aim at the targeted creature if there is one, else straight ahead.
    let fwd = this.flat_forward();
    let from = this.position + vec3(0.0, 1.5, 0.0) + fwd * 0.6;
    let c = this.aim_target(18.0, 0.6);
    let vel = fwd * 13.0 + vec3(0.0, 4.0, 0.0);
    if c != () {
        let to = c.world_position + vec3(0.0, 0.4, 0.0);
        let d = to - from;
        let flat = vec3(d.x, 0.0, d.z);
        let dist = flat.length();
        let speed = 13.0;
        let t = max(dist / speed, 0.15);
        // Ballistic: horizontal at `speed`, vertical solves for the drop under gravity 9.81.
        vel = flat.normalized() * speed + vec3(0.0, d.y / t + 0.5 * 9.81 * t, 0.0);
    }
    send(orb, "throw", #{ from: from, vel: vel });
    play_sound("sfx/throw.ogg");
}

fn craft_orb() {
    let it = this.items;
    if it.spark_shard >= 1 && it.stone >= 2 && it.wood >= 1 {
        it.spark_shard -= 1;
        it.stone -= 2;
        it.wood -= 1;
        it.capture_orb += 1;
        this.items = it;
        this.gain_exp(4);   // craft_exp
        play_sound("sfx/craft_done.ogg");
        this.say("Crafted a Capture Orb.");
    } else {
        play_sound("sfx/ui_click.ogg");
        this.say(`Capture Orb needs 1 Spark Shard, 2 Stone, 1 Wood (have ${it.spark_shard}, ${it.stone}, ${it.wood}).`);
    }
}

// ---------------------------------------------------------------- messages

fn on_message(name, data, sender) {
    if name == "add_item" {
        this.add_item(data.item, data.count);
        this.say(`+${data.count} ${this.item_name(data.item)}`);
        play_sound("sfx/pickup.ogg");
    } else if name == "say" {
        this.say(data);
    } else if name == "hurt" {
        // Creature hit on the player (stats.rs damage, creature_to_player_rate 0.6).
        let dmg = max((1.2 * data.power * data.attack / (this.defense + 30.0) * 0.6).floor(), 1.0);
        this.hp -= dmg;
        this.hurt_flash = 0.35;
        play_sound("sfx/hit.ogg");
        this.show_damage(`-${dmg.to_int()} HP`, rgb(1.0, 0.3, 0.3));
        if this.hp <= 0.0 {
            this.hp = this.max_hp;
            this.stamina = this.max_stamina;
            this.position = this.spawn_point;
            this.say("You fainted and woke up at camp.");
        }
    } else if name == "dealt" {
        // Damage number for a hit we dealt (no world-space text: shown at the screen centre).
        this.show_damage(`${data.amount}`, rgb(1.0, 0.89, 0.43));
    } else if name == "defeated" {
        let exp = data.exp;
        this.gain_exp(exp);
        this.say(`${data.name} is down. +${exp} EXP`);
        for d in data.drops { this.add_item(d.item, d.count); this.say(`+${d.count} ${this.item_name(d.item)}`); }
    } else if name == "captured" {
        this.captures += 1;
        this.gain_exp(data.exp);
        if this.party.len() < 5 {
            let party = this.party;
            party.push(#{ name: data.name, level: data.level, hp: data.hp, max_hp: data.max_hp, element: data.element });
            this.party = party;
            this.say(`Gotcha! ${data.name} Lv${data.level} joined your party. +${data.exp} EXP`);
        } else {
            this.storage += 1;
            this.say(`Gotcha! ${data.name} was sent to storage (party full).`);
        }
    } else if name == "broke_free" {
        this.say(`${data.name} broke free!`);
    } else if name == "orb_lost" {
        this.say("The orb missed.");
    }
}

fn show_damage(text, color) {
    set_text("HudDmg", text);
    find("HudDmg").set("HudText", #{ color: color });
    this.dmg_t = 0.7;
}

// ---------------------------------------------------------------- frame

fn update(dt) {
    // --- debug toggles (synthetic input can only tap keys) ---
    if key_just_pressed("F6") { this.auto_run = !this.auto_run; }
    if key_just_pressed("F7") { this.auto_sprint = !this.auto_sprint; }
    if key_just_pressed("F8") {
        let best = ();
        let bd = 1e9;
        for c in find_all("Wild ") {
            if c.exists && c.visible && this.distance_to(c) < bd { bd = this.distance_to(c); best = c; }
        }
        if best != () {
            let d = best.world_position - this.position;
            this.cam_yaw = deg(atan(-d.x, -d.z));
            this.look_at(vec3(best.world_position.x, this.position.y, best.world_position.z));
        }
    }

    // --- camera control ---
    this.cam_yaw -= axis("Left", "Right") * 110.0 * dt;
    this.cam_pitch = clamp(this.cam_pitch + axis("Down", "Up") * 60.0 * dt, 4.0, 65.0);

    // --- movement relative to the camera ---
    let z = axis("S", "W");
    let x = axis("A", "D");
    if this.auto_run { z = 1.0; }
    let dir = this.cam_forward() * z + this.cam_right() * x;
    let moving = dir.length() > 0.01;
    let wants_sprint = (key_pressed("Shift") || this.auto_sprint) && moving;
    let sprinting = wants_sprint && !this.exhausted && this.stamina > 0.0;
    if sprinting {
        this.stamina = max(this.stamina - 8.0 * dt, 0.0);   // sprint_stamina 8 / s
        this.stamina_wait = 1.0;
        if this.stamina <= 0.0 {
            this.exhausted = true;
            this.say("Out of breath!");
        }
    } else {
        this.stamina_wait -= dt;
        if this.stamina_wait <= 0.0 {
            this.stamina = min(this.stamina + 20.0 * dt, this.max_stamina);
        }
        if this.exhausted && this.stamina >= 30.0 { this.exhausted = false; }
    }
    let speed = if sprinting { 9.0 } else { 5.0 };
    if speed != this.cur_speed {
        this.cur_speed = speed;
        this.set("CharacterController3d", #{ speed: speed });
    }
    if moving { this.move(dir.normalized()); }
    if key_just_pressed("Space") && this.grounded && this.stamina >= 8.0 {
        this.jump();
        this.stamina -= 8.0;   // jump_stamina
        this.stamina_wait = 1.0;
    }

    // --- actions ---
    this.attack_cd -= dt;
    if (mouse_just_pressed("Left") || key_just_pressed("F")) && this.attack_cd <= 0.0 {
        this.do_attack();
    }
    let q = key_pressed("Q");
    if this.q_was_down && !q { this.throw_orb(); }
    this.q_was_down = q;
    if key_just_pressed("C") { this.craft_orb(); }

    // Club swing: the club child pitches forward and back.
    let club = find("PlayerClub");
    if club != () {
        if this.swing > 0.0 {
            this.swing -= dt;
            let k = 1.0 - max(this.swing, 0.0) / 0.3;
            club.rotation = vec3(-100.0 * sin(k * 3.14159), 0.0, 0.0);
        } else {
            club.rotation = vec3(-15.0, 0.0, 0.0);
        }
    }

    // --- camera follow (orbit around the player's head) ---
    let cam = find("Main Camera");
    if cam != () {
        let target = this.position + vec3(0.0, 1.6, 0.0);
        let yaw = rad(this.cam_yaw);
        let pitch = rad(this.cam_pitch);
        let back = vec3(sin(yaw) * cos(pitch), sin(pitch), cos(yaw) * cos(pitch));
        let dist = this.cam_dist;
        // Pull in when something is between the player and the camera.
        let hit = raycast(target, back, dist, this);
        if hit.hit { dist = max(hit.distance - 0.3, 1.2); }
        let want = target + back * dist;
        cam.position = lerp(cam.position, want, min(dt * 12.0, 1.0));
        cam.look_at(target);
    }

    // --- HUD ---
    this.hurt_flash -= dt;
    this.dmg_t -= dt;
    let dmg = find("HudDmg");
    if dmg != () { dmg.visible = this.dmg_t > 0.0; }
    let keep = [];
    for m in this.msgs {
        m.t -= dt;
        if m.t > 0.0 { keep.push(m); }
    }
    this.msgs = keep;
    this.hud_t -= dt;
    if this.hud_t <= 0.0 {
        this.hud_t = 0.1;
        this.draw_hud();
    }
}

fn draw_hud() {
    let need = (30.0 * (this.level.to_float() ** 1.5)).round().to_int();
    let hp_col = if this.hurt_flash > 0.0 { "!" } else { "" };
    let sta = if this.exhausted { " (tired)" } else { "" };
    // Each line is a HudText with a HudBar under it (same object).
    set_text("HudStatus", `HP ${this.hp.to_int()}/${this.max_hp.to_int()}${hp_col}`);
    set_bar("HudStatus", this.hp / this.max_hp);
    set_text("HudStamina", `STA ${this.stamina.to_int()}${sta}`);
    set_bar("HudStamina", this.stamina / this.max_stamina);
    set_text("HudLevel", `Lv ${this.level}   EXP ${this.exp}/${need}`);
    set_bar("HudLevel", this.exp * 1.0 / need);
    let st = find("HudStatus");
    if st != () {
        st.set("HudText", #{ color: if this.hurt_flash > 0.0 { rgb(1.0, 0.38, 0.38) } else { rgb(1.0, 1.0, 1.0) } });
    }

    let p = `Party ${this.party.len()}/5`;
    if this.storage > 0 { p += `  (+${this.storage} stored)`; }
    if this.party.len() == 0 { p += "\n  (empty: catch a creature!)"; }
    let i = 1;
    for c in this.party {
        p += "\n" + `${i}. ${c.name}  Lv${c.level}  ${c.element}  HP ${c.hp.to_int()}/${c.max_hp.to_int()}`;
        i += 1;
    }
    set_text("HudParty", p);

    let it = this.items;
    let inv = `Capture Orbs: ${it.capture_orb}      [Q] throw   [C] craft` + "\n" +
        `Wood ${it.wood}   Stone ${it.stone}   Fiber ${it.fiber}   Spark Shard ${it.spark_shard}`;
    for k in it.keys() {
        if !["wood", "stone", "fiber", "spark_shard", "capture_orb"].contains(k) && it[k] > 0 {
            inv += `   ${this.item_name(k)} ${it[k]}`;
        }
    }
    set_text("HudItems", inv);

    let t = "";
    for m in this.msgs { t += m.text + "\n"; }
    set_text("HudMsg", t);

    // Target readout: a plate over the aimed creature (HudTarget follows that
    // one entity; every creature of a herd has the same name), with the
    // capture chance while Q is held.
    let c = this.aim_target(18.0, 0.6);
    let plate = find("HudTarget");
    if c != () && c.has("max_hp") {
        let line = `${c.species_name} Lv${c.level}`;
        if c.state == "fight" { line += "  (angry)"; } else if c.state == "flee" { line += "  (fleeing)"; } else if !c.noticed { line += "  (unaware)"; }
        if key_pressed("Q") || this.q_was_down {
            line += "\n" + `Capture chance ${(this.capture_chance(c, 8.0) * 100.0).round().to_int()}%`;
        }
        set_text("HudTarget", line);
        set_bar("HudTarget", c.hp / c.max_hp);
        if this.target_id != c.id {
            this.target_id = c.id;
            plate.set("HudText", #{ follow: c });
            plate.set("HudBar", #{ follow: c });
        }
        plate.visible = true;
    } else if this.target_id != -1 {
        this.target_id = -1;
        plate.visible = false;
    }
}
