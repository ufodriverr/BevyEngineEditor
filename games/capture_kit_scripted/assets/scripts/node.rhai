// Resource node (tree, rock, crystal), after the kit's world.ron `nodes`.
// The player's melee sends "hit" with #{ power }. Damage = power x node_weapon_rate (2) - defense, at least 1.
// Every hit drops one "batch" roll, breaking the node drops the "last" rolls. A broken node grows back
// after `respawn` seconds (it is moved under the island meanwhile, so its collider goes too).
// HP is lower than the kit's (600 / 1800 / 900) so a slice session doesn't need 30 swings per rock.

fn start() {
    this.kind = param("kind", "tree");
    this.max_hp = param("hp", 240.0);
    this.defense = param("defense", 2.0);
    this.respawn = param("respawn", 45.0);
    this.hp = this.max_hp;
    this.home = this.position;
    this.shake = 0.0;
    this.broken = false;
}

fn update(dt) {
    if this.shake > 0.0 {
        this.shake -= dt;
        let s = max(this.shake, 0.0) / 0.25;
        let t = play_time();
        this.position = this.home + vec3(sin(t * 70.0) * 0.07 * s, 0.0, cos(t * 61.0) * 0.07 * s);
        if this.shake <= 0.0 {
            this.position = this.home;
        }
    }
    if this.broken && play_time() > this.back_at {
        this.broken = false;
        this.hp = this.max_hp;
        this.position = this.home;
        this.visible = true;
    }
}

// One item roll for the player (Player script keeps the inventory).
fn give(item, count) {
    if count > 0 {
        send("Player", "add_item", #{ item: item, count: count });
    }
}

fn fx(name, at, count) {
    let e = find(name);
    if e != () {
        e.position = at;
        emit("burst", #{ target: name, count: count });
    }
}

fn on_message(name, data, sender) {
    if name != "hit" || this.broken {
        return;
    }
    let dmg = max(data.power * 2.0 - this.defense, 1.0).floor();
    this.hp -= dmg;
    this.shake = 0.25;
    let at = this.home + vec3(0.0, 1.0, 0.0);
    if this.kind == "tree" {
        this.give("wood", 1);
        if random() < 0.25 { this.give("fiber", 1); }
        play_sound("sfx/axe.ogg");
        this.fx("WoodFX", at, 14);
    } else if this.kind == "rock" {
        this.give("stone", 1);
        play_sound("sfx/pickaxe.ogg");
        this.fx("StoneFX", this.home + vec3(0.0, 0.6, 0.0), 14);
    } else {
        this.give("spark_shard", 1);
        if random() < 0.5 { this.give("stone", 1); }
        play_sound("sfx/pickaxe.ogg");
        this.fx("ShardFX", at, 18);
    }
    if this.hp <= 0.0 {
        if this.kind == "tree" {
            this.give("wood", 3);
            this.give("fiber", 1 + (random() * 2.0).floor().to_int());
        } else if this.kind == "rock" {
            this.give("stone", 3);
        } else {
            this.give("spark_shard", 2);
        }
        play_sound("sfx/node_break.ogg");
        send("Player", "say", `The ${this.kind} breaks apart.`);
        this.broken = true;
        this.back_at = play_time() + this.respawn;
        this.visible = false;
        this.position = this.home - vec3(0.0, 50.0, 0.0);
        this.shake = 0.0;
    }
}
