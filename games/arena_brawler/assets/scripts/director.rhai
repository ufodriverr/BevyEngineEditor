// The Director: runs the waves of the Cinder Pit, the banner / wave / boss HUD,
// camera shake, the floor's rune surge, game over and victory.
//
// Scene objects it uses (by name): "Gate N", "Gate E", "Gate S", "Gate W"
// (Spawner components it feeds), "Rune Floor" (ShaderMaterial), "Main Camera"
// (FollowTarget), HudText "HUD Wave", "HUD Banner", "HUD Boss", "HUD Damage".
// Messages in: killed, player_died, player_hurt, boss_hp, boss_phase, summon,
// shake, banner.

// (Rhai functions cannot see top-level constants when the editor calls them, so the paths are inline.)

fn wave_list(n) {
    // [prefab, name] pairs, in spawn order
    let w = [];
    if n == 1 { for i in 0..5 { w.push(["prefabs/Enemy_Ashling.scn.ron", "Enemy Ashling"]); } }
    else if n == 2 { for i in 0..4 { w.push(["prefabs/Enemy_Ashling.scn.ron", "Enemy Ashling"]); } w.push(["prefabs/Enemy_Spitter.scn.ron", "Enemy Spitter"]); w.push(["prefabs/Enemy_Spitter.scn.ron", "Enemy Spitter"]); }
    else if n == 3 { w.push(["prefabs/Enemy_Brute.scn.ron", "Enemy Brute"]); for i in 0..4 { w.push(["prefabs/Enemy_Ashling.scn.ron", "Enemy Ashling"]); } }
    else if n == 4 { for i in 0..3 { w.push(["prefabs/Enemy_Spitter.scn.ron", "Enemy Spitter"]); w.push(["prefabs/Enemy_Ashling.scn.ron", "Enemy Ashling"]); w.push(["prefabs/Enemy_Ashling.scn.ron", "Enemy Ashling"]); } }
    else if n == 5 { w.push(["prefabs/Enemy_Tyrant.scn.ron", "Enemy Tyrant"]); w.push(["prefabs/Enemy_Ashling.scn.ron", "Enemy Ashling"]); w.push(["prefabs/Enemy_Ashling.scn.ron", "Enemy Ashling"]); }
    w
}

fn start() {
    this.waves = param("waves", 5);
    this.wave = 0;
    this.state = "intro";
    this.t = 2.5;
    this.queue = [];
    this.spawn_t = 0.0;
    this.gates = ["Gate N", "Gate E", "Gate S", "Gate W"];
    this.gate_counts = [0, 0, 0, 0];
    this.gate_i = 0;
    this.kills = 0;
    this.hp_scale = 1.0;
    this.banner_t = 0.0;
    this.damage_t = 0.0;
    this.shake = 0.0;
    this.surge = 0.0;
    this.red = 0.0;
    this.boss_show = false;
    this.cam_offset = param("camera_offset", vec3(0.0, 13.0, 9.0));
    for g in this.gates { let e = find(g); if e != () { e.set("Spawner", #{ count: 0, interval: 0.01, lifetime: 0.0, spawn_on_start: true }); } }
    this.banner("THE CINDER PIT\nsurvive five waves", 2.5);
    set_text("HUD Wave", "");
    set_text("HUD Boss", "");
    set_text("HUD Damage", "");
}

fn banner(text, seconds) {
    set_text("HUD Banner", text);
    this.banner_t = seconds;
}

fn alive() {
    let n = 0;
    for e in find_all("Enemy") { if e.exists { n += 1; } }
    n
}

fn start_wave() {
    this.wave += 1;
    this.hp_scale = 1.0 + 0.12 * (this.wave - 1).to_float();
    this.queue = wave_list(this.wave);
    this.state = "fight";
    this.surge = 1.0;
    play_sound("audio/summon.ogg");
    this.banner(if this.wave == this.waves { `FINAL WAVE${"\n"}The Ember Tyrant wakes` } else { `WAVE ${this.wave}` }, 2.0);
}

fn update(dt) {
    // ---- timers and juice
    if this.banner_t > 0.0 {
        this.banner_t -= dt;
        if this.banner_t <= 0.0 && this.state != "over" && this.state != "victory" { set_text("HUD Banner", ""); }
    }
    if this.damage_t > 0.0 {
        this.damage_t -= dt;
        if this.damage_t <= 0.0 { set_text("HUD Damage", ""); }
    }
    if this.surge > 0.0 || this.red > 0.0 {
        this.surge = max(0.0, this.surge - dt * 0.5);
        find("Rune Floor").set("ShaderMaterial", #{ extra_params: [this.surge, this.red, 0.0, 0.0] });
    }
    let cam = find("Main Camera");
    if this.shake > 0.0 {
        this.shake = max(0.0, this.shake - dt);
        let j = this.shake * 1.2;
        let o = this.cam_offset + vec3(random_range(-j, j), random_range(-j, j), random_range(-j, j));
        cam.set("FollowTarget", #{ offset: [o.x, o.y, o.z] });
        if this.shake <= 0.0 { cam.set("FollowTarget", #{ offset: [this.cam_offset.x, this.cam_offset.y, this.cam_offset.z] }); }
    }

    // ---- game over / victory screens
    if this.state == "over" || this.state == "victory" {
        if key_just_pressed("R") { reload_scene(); }
        if key_just_pressed("M") || key_just_pressed("Escape") { load_scene("scenes/menu.scn.ron"); }
        return;
    }
    if key_just_pressed("Escape") { load_scene("scenes/menu.scn.ron"); }

    // ---- wave flow
    if this.state == "intro" || this.state == "rest" {
        this.t -= dt;
        if this.t <= 0.0 { this.start_wave(); }
    } else if this.state == "fight" {
        // feed the gates, one foe every 0.45 s, round robin
        this.spawn_t -= dt;
        if this.queue.len() > 0 && this.spawn_t <= 0.0 {
            this.spawn_t = 0.45;
            let next = this.queue.shift();
            let gi = this.gate_i;
            this.gate_i = (this.gate_i + 1) % 4;
            let gate = find(this.gates[gi]);
            if gate != () {
                let c = this.gate_counts[gi] + 1;
                this.gate_counts[gi] = c;
                gate.set("Spawner", #{ prefab: next[0], name: next[1], count: c });
            }
        }
        let left = this.alive() + this.queue.len();
        set_text("HUD Wave", `Wave ${this.wave}/${this.waves}   foes left: ${left}   kills: ${this.kills}`);
        if left == 0 && this.queue.len() == 0 && this.spawn_t < -0.5 {
            set_text("HUD Boss", "");
            if this.wave >= this.waves {
                this.state = "victory";
                play_sound("audio/levelup.ogg");
                this.banner(`VICTORY${"\n"}The Ember Tyrant is ash.  kills: ${this.kills}${"\n"}[R] fight again   [M] back to the Hall`, 999.0);
                this.red = 0.0;
                this.surge = 1.0;
            } else {
                this.state = "rest";
                this.t = 3.0;
                this.banner(`Wave ${this.wave} cleared`, 2.0);
                // heal a bit between waves
                send("Player", "loot", "health");
            }
        }
    }
}

fn on_message(name, data, sender) {
    if name == "killed" {
        this.kills += 1;
    } else if name == "player_died" {
        this.state = "over";
        play_sound("audio/creature_cry.ogg");
        this.banner(`YOU FELL ON WAVE ${this.wave}${"\n"}kills: ${this.kills}${"\n"}[R] rise again   [M] back to the Hall`, 999.0);
        set_text("HUD Boss", "");
    } else if name == "player_hurt" {
        this.damage_t = 0.6;
        this.shake = max(this.shake, 0.15);
    } else if name == "shake" {
        this.shake = max(this.shake, data);
    } else if name == "boss_hp" {
        let n = 40;
        let filled = clamp((data.hp / data.max * n.to_float()).round(), 0.0, n.to_float()).to_int();
        let s = "";
        for i in 0..n { s += if i < filled { "|" } else { "." }; }
        set_text("HUD Boss", if data.hp > 0.0 { `${data.name}${"\n"}[${s}]` } else { "" });
    } else if name == "boss_phase" {
        this.shake = 0.8;
        this.red = if data >= 3 { 1.0 } else { 0.5 };
        find("Rune Floor").set("ShaderMaterial", #{ extra_params: [this.surge, this.red, 0.0, 0.0] });
        this.banner(if data == 2 { "The Tyrant calls its brood!" } else { "The Tyrant burns!" }, 2.0);
    } else if name == "summon" {
        for i in 0..data { this.queue.push(["prefabs/Enemy_Ashling.scn.ron", "Enemy Ashling"]); }
    } else if name == "banner" {
        this.banner_t = data;
    }
}
