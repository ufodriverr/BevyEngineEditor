// A loot pickup. Spawned by a dying enemy's Spawner, named "Loot <id>"
// (id = health, mana or a gear id). The player walks over it to take it.
// Gear gems take the color of their slot.

fn start() {
    this.id = this.name.sub_string(5);
    this.age = 0.0;
    this.taken = false;
    let col = switch this.id {
        "health" => [0.9, 0.12, 0.15, 1.0],
        "mana" => [0.15, 0.4, 1.0, 1.0],
        "ember_signet" => [1.0, 0.45, 0.05, 1.0],
        "thirsting_thorn" => [0.7, 0.0, 0.25, 1.0],
        "glass_focus" => [0.6, 0.9, 1.0, 1.0],
        "runed_edge" => [0.8, 0.8, 1.0, 1.0],
        "cinderplate" => [0.55, 0.55, 0.6, 1.0],
        _ => [1.0, 0.85, 0.2, 1.0]
    };
    this.set("ShaderMaterial", #{ color: #{ LinearRgba: #{ red: col[0], green: col[1], blue: col[2], alpha: 1.0 } } });
}

fn update(dt) {
    if this.taken { return; }
    this.age += dt;
    this.rotate_y(90.0 * dt);
    let pl = find("Player");
    if pl == () || this.age < 0.4 { return; }
    let d = pl.world_position - this.world_position;
    d.y = 0.0;
    if d.length() < 1.3 && !(pl.has("dead") && pl.dead) {
        send(pl, "loot", this.id);
        this.taken = true;
        this.destroy();
    } else if d.length() < 3.0 {
        // drift towards the hero
        this.translate(d.normalized() * 3.0 * dt);
    }
}
