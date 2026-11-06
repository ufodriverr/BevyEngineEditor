// A wild creature (root of a creature prefab, with a CharacterController3d). Species numbers come from the
// kit's content/creatures.ron through the Script params; the formulas from ck_core (stats.rs, capture.rs).
//
// States: wander (walk around home), flee (run from the player), fight (chase and bite), in_orb (being
// captured: hidden while the orb shakes), gone (defeated or captured; the herd brings it back later).
// Temper: "timid" flees when it notices the player or gets hit, "neutral" ignores you until hit, then fights,
// "aggressive" fights as soon as it notices you.

fn start() {
    this.species = param("species", "fluffin");
    this.species_name = param("species_name", "Fluffin");
    this.element = param("element", "Neutral");
    this.base_hp = param("hp", 75.0);
    this.base_melee = param("melee", 65.0);
    this.base_defense = param("defense", 70.0);
    this.catch_rate = param("catch_rate", 1.2);
    this.exp_rate = param("exp_rate", 0.9);
    this.walk = param("walk_speed", 1.3);
    this.run = param("run_speed", 4.6);
    this.sight = param("sight", 15.0);
    this.sight_angle = param("sight_angle", 140.0);
    this.temper = param("temper", "timid");
    this.min_level = param("min_level", 1);
    this.max_level = param("max_level", 3);
    this.body_name = param("body_name", "FluffinBody");
    this.cry = param("cry", "sfx/cry_fluffin.ogg");
    this.drop_item = param("drop_item", "fluff");
    this.home = this.position;
    this.body = ();
    this.cur_speed = -1.0;
    this.roll_individual();
}

// A new individual: level and stats (stats.rs creature_stats, talents 0).
fn roll_individual() {
    let lv = this.min_level + (random() * (this.max_level - this.min_level + 1).to_float()).floor().to_int();
    lv = min(lv, this.max_level);
    this.level = lv;
    let l = lv.to_float();
    this.max_hp = (this.base_hp * (2.0 + 0.4 * l) + 200.0).floor();
    this.melee = (this.base_melee * (0.8 + 0.06 * l) + 40.0).floor();
    this.defense = (this.base_defense * (0.8 + 0.06 * l) + 30.0).floor();
    this.hp = this.max_hp;
    this.state = "wander";
    this.noticed = false;
    this.timer = random_range(0.5, 3.0);
    this.goal = this.home;
    this.flash = 0.0;
    this.bite_cd = 1.0;
    this.lunge = 0.0;
}

fn find_body() {
    // No access to children from a script: pick the nearest object named like this species' body part.
    let best = ();
    let bd = 1e9;
    for b in find_all(this.body_name) {
        let d = distance(b.world_position, this.world_position);
        if d < bd { bd = d; best = b; }
    }
    if best != () {
        this.body = best;
        this.body_color = best.color;
    }
}

fn set_speed(s) {
    if s != this.cur_speed {
        this.cur_speed = s;
        this.set("CharacterController3d", #{ speed: s });
    }
}

fn player_dir() {
    let p = find("Player");
    let d = p.position - this.position;
    d.y = 0.0;
    d
}

fn notices_player() {
    let d = this.player_dir();
    let dist = d.length();
    if dist > this.sight { return false; }
    if dist < 3.0 { return true; }   // heard
    let f = this.forward;
    let fwd = vec3(f.x, 0.0, f.z).normalized();
    dot(fwd, d.normalized()) > cos(rad(this.sight_angle * 0.5))
}

fn fx(name, at, count) {
    let e = find(name);
    if e != () {
        e.position = at;
        emit("burst", #{ target: name, count: count });
    }
}

fn hide_away() {
    this.visible = false;
    this.position = this.home - vec3(0.0, 40.0, 0.0);
    this.state = "gone";
    this.back_at = play_time() + 25.0;
}

fn update(dt) {
    if this.body == () { this.find_body(); }

    // Hit flash on the body part.
    if this.flash > 0.0 {
        this.flash -= dt;
        if this.body != () {
            this.body.color = if this.flash > 0.0 { vec3(1.0, 0.35, 0.3) } else { this.body_color };
        }
    }

    if this.state == "gone" {
        if play_time() > this.back_at {
            this.roll_individual();
            this.position = this.home + vec3(random_range(-3.0, 3.0), 0.5, random_range(-3.0, 3.0));
            this.visible = true;
        }
        return;
    }
    if this.state == "in_orb" {
        this.update_capture(dt);
        return;
    }

    if !this.noticed && this.notices_player() {
        this.noticed = true;
        if this.temper == "timid" {
            this.state = "flee";
            this.timer = 5.0;
            play_sound(this.cry);
        } else if this.temper == "aggressive" {
            this.state = "fight";
            play_sound(this.cry);
            send("Player", "say", `A wild ${this.species_name} Lv${this.level} attacks!`);
        }
    }

    let d = this.player_dir();
    let dist = d.length();
    this.timer -= dt;

    if this.state == "wander" {
        this.set_speed(this.walk);
        if this.timer <= 0.0 {
            this.timer = random_range(2.5, 6.0);
            if random() < 0.35 {
                this.goal = this.position;     // stand still for a while
            } else {
                let a = random_range(0.0, 6.283);
                let r = random_range(1.0, 8.0);
                this.goal = this.home + vec3(cos(a) * r, 0.0, sin(a) * r);
            }
        }
        let to = this.goal - this.position;
        to.y = 0.0;
        if to.length() > 0.4 { this.move(to.normalized()); }
        // A timid creature that noticed you calms down after a while.
        if this.noticed && dist > this.sight * 1.5 { this.noticed = false; }
    } else if this.state == "flee" {
        this.set_speed(this.run);
        if dist > 0.01 { this.move((d * -1.0).normalized()); }
        if this.timer <= 0.0 && dist > 12.0 {
            this.state = "wander";
            this.timer = 1.0;
            this.goal = this.position;
        }
    } else if this.state == "fight" {
        this.bite_cd -= dt;
        if dist > 30.0 {
            this.state = "wander";       // gave up
            this.noticed = false;
        } else if dist > 1.5 {
            this.set_speed(this.run);
            this.move(d.normalized());
        } else {
            let p = find("Player");
            this.look_at(vec3(p.position.x, this.position.y, p.position.z));
            if this.bite_cd <= 0.0 {
                this.bite_cd = 1.6;
                this.lunge = 0.25;
                // Skill power 30 with the creature's melee attack (combat.rs apply_hits).
                send("Player", "hurt", #{ power: 30.0, attack: this.melee });
                play_sound(this.cry);
            }
        }
        if this.lunge > 0.0 {
            this.lunge -= dt;
            this.move(d.normalized());
        }
    }
}

fn on_message(name, data, sender) {
    if name == "hit" {
        if this.state == "gone" || this.state == "in_orb" { return; }
        // stats.rs damage(): 1.2 x power x attack / (defense + 30), at least 1.
        let dmg = max((1.2 * data.power * data.attack / (this.defense + 30.0)).floor(), 1.0);
        this.hp = max(this.hp - dmg, 0.0);
        this.flash = 0.15;
        let at = this.world_position + vec3(0.0, 0.6, 0.0);
        this.fx("HitFX", at, 22);
        play_sound("sfx/hit.ogg");
        send("Player", "dealt", #{ amount: dmg.to_int() });
        // Knock back a little.
        let d = this.player_dir();
        if d.length() > 0.01 { this.position = this.position - d.normalized() * 0.25; }
        this.noticed = true;
        if this.hp <= 0.0 {
            // creature.rs defeat_exp: (10 + 6 x level) x exp_rate.
            let exp = ((10.0 + 6.0 * this.level.to_float()) * this.exp_rate).round().to_int();
            send("Player", "defeated", #{ name: this.species_name, exp: exp,
                drops: [#{ item: this.drop_item, count: 1 + (random() * 2.0).floor().to_int() }] });
            play_sound("sfx/node_break.ogg");
            this.fx("CaptureFX", at, 30);
            this.hide_away();
            return;
        }
        if this.temper == "timid" && this.hp > this.max_hp * 0.3 {
            this.state = "flee";
            this.timer = 4.0;
        } else {
            this.state = "fight";      // cornered or neutral / aggressive: fight back
        }
    } else if name == "orb_hit" {
        if this.state == "gone" || this.state == "in_orb" { return; }
        this.start_capture(data.orb_level);
    }
}

// ---------------------------------------------------------------- capture (ck_core capture.rs)

fn start_capture(orb_level) {
    let hp_factor = 1.0 - 0.8 * clamp(this.hp / this.max_hp, 0.0, 1.0);
    let level_factor = clamp((orb_level - this.level.to_float() + 12.0) / 24.0, 0.0, 1.0);
    let back = if this.noticed { 1.0 } else { 1.3 };
    let p = clamp(hp_factor * level_factor * this.catch_rate * back, 0.0, 1.0);
    // judge_shakes: shake k passes when roll < p ^ weight_k (weights 0.34, 0.33, 0.33).
    let passes = 0;
    for w in [0.34, 0.33, 0.33] {
        if random() < p ** w { passes += 1; } else { break; }
    }
    this.chance = p;
    this.passes = passes;
    this.shake_i = 0;
    this.shake_t = 0.7;
    this.state = "in_orb";
    this.visible = false;
    this.orb_at = this.world_position + vec3(0.0, 0.25, 0.0);
    send("Orb", "hold", #{ at: this.orb_at });
    this.fx("CaptureFX", this.orb_at, 25);
    print(`capture ${this.species_name} Lv${this.level} hp ${this.hp}/${this.max_hp} chance ${p} passes ${passes}`);
}

fn update_capture(dt) {
    this.shake_t -= dt;
    if this.shake_t > 0.0 { return; }
    if this.shake_i < this.passes && this.shake_i < 3 {
        // One more shake passed.
        this.shake_i += 1;
        this.shake_t = 0.9;
        send("Orb", "shake", ());
        play_sound("sfx/shake.ogg");
        return;
    }
    if this.passes >= 3 {
        // Caught.
        play_sound("sfx/capture.ogg");
        this.fx("CaptureFX", this.orb_at, 60);
        let exp = ((10.0 + 6.0 * this.level.to_float()) * this.exp_rate).round().to_int();
        send("Player", "captured", #{ name: this.species_name, level: this.level, hp: this.hp, max_hp: this.max_hp,
            element: this.element, exp: exp + 5 });
        send("Orb", "park", ());
        this.hide_away();
    } else {
        // Broke free: angry now.
        play_sound("sfx/breakfree.ogg");
        this.fx("HitFX", this.orb_at, 30);
        send("Orb", "park", ());
        send("Player", "broke_free", #{ name: this.species_name });
        this.visible = true;
        this.noticed = true;
        this.state = if this.temper == "timid" { "flee" } else { "fight" };
        this.timer = 4.0;
    }
}
