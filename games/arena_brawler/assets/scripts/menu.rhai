// The Hall of Choosing: pick a hero, then enter the Cinder Pit.
//   1 / 2 / 3 or Left / Right (A / D) choose, Enter / Space start.
// Statues "Statue Warden", "Statue Hexblade", "Statue Thornseer" are lifted
// and spun when chosen; "Selector" (a glowing ring) slides under the choice.
// Each class has its own arena scene (scenes/arena_<class>.scn.ron), because a
// script cannot hand data to the next scene.

fn start() {
    this.choice = 0;
    this.classes = ["warden", "hexblade", "thornseer"];
    this.titles = ["WARDEN", "HEXBLADE", "THORNSEER"];
    this.blurbs = [
        "Iron-shod guardian. 170 HP.\n[Space] Cleave - wide hammer arc\n[Q] Ram Charge - dash through foes\n[E] Bulwark - ward bubble, shove, -70% damage",
        "Ember-bound duelist. 100 HP, deep mana.\n[Space] Ember Bolt - homing-less fire bolt\n[Q] Frost Nova - burst that chills nearby foes\n[E] Blink - leap ahead through the fray",
        "Briar archer and mender. 120 HP, fastest.\n[Space] Thorn Shot - rapid thorns\n[Q] Bramble Volley - fan of five thorns\n[E] Mending Bloom - heal 45 and toughen",
    ];
    this.xs = [-3.5, 0.0, 3.5];
    this.t = 0.0;
    this.leaving = -1.0;
    this.refresh();
}

fn refresh() {
    set_text("Menu Class", `< ${this.titles[this.choice]} >`);
    set_text("Menu Blurb", this.blurbs[this.choice]);
}

fn update(dt) {
    this.t += dt;
    if this.leaving >= 0.0 {
        this.leaving += dt;
        if this.leaving > 0.6 { load_scene(`scenes/arena_${this.classes[this.choice]}.scn.ron`); }
        return;
    }
    let old = this.choice;
    if key_just_pressed("1") { this.choice = 0; }
    if key_just_pressed("2") { this.choice = 1; }
    if key_just_pressed("3") { this.choice = 2; }
    if key_just_pressed("Left") || key_just_pressed("A") { this.choice = (this.choice + 2) % 3; }
    if key_just_pressed("Right") || key_just_pressed("D") { this.choice = (this.choice + 1) % 3; }
    if old != this.choice { play_sound("audio/ui_click.ogg"); this.refresh(); }

    let names = ["Statue Warden", "Statue Hexblade", "Statue Thornseer"];
    for i in 0..3 {
        let s = find(names[i]);
        if s == () { continue; }
        let p = s.position;
        let target_y = if i == this.choice { 0.6 + 0.12 * sin(this.t * 3.0) } else { 0.0 };
        p.y = lerp(p.y, target_y, min(1.0, dt * 8.0));
        s.position = p;
        if i == this.choice { s.rotate_y(50.0 * dt); }
    }
    let sel = find("Selector");
    if sel != () {
        let p = sel.position;
        p.x = lerp(p.x, this.xs[this.choice], min(1.0, dt * 10.0));
        sel.position = p;
    }

    if key_just_pressed("Enter") || key_just_pressed("Space") {
        play_sound("audio/summon.ogg");
        set_text("Menu Hint", "Entering the Cinder Pit...");
        this.leaving = 0.0;
    }
}
