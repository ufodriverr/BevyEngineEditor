// Gameplay demo manager: catches the coins that fall from the "Coin Rain"
// spawner, counts them on the HUD, plays a chime and a sparkle burst.
//
// Uses the gameplay components through script events:
//   set_text("Score", ..)                        -> HudText named "Score"
//   play_sound("audio/coin.ogg")                 -> one-shot sound
//   emit("burst", #{ target: "Sparkle", count }) -> ParticleEmitter named "Sparkle"
// Press R to start the scene over (reload_scene, like Unity's LoadScene).

fn start() {
    this.score = 0;
    this.last_second = -1;
    this.play_time = 0.0;
    set_text("Score", "Coins: 0");
}

// Sparkles + chime where a coin landed.
fn celebrate(p) {
    play_sound("audio/coin.ogg");
    let fx = find("Sparkle");
    if type_of(fx) != "()" {
        fx.position = vec3(p.x, 0.3, p.z);
    }
    emit("burst", #{ target: "Sparkle", count: 40 });
}

fn update(dt) {
    let caught = 0;
    for coin in find_all("Gold Coin") {
        if coin.exists && coin.position.y < 0.3 {
            celebrate(coin.position);
            coin.destroy();
            caught += 1;
        }
    }
    if caught > 0 {
        this.score += caught;
        set_text("Score", "Coins: " + this.score);
    }

    this.play_time += dt;
    let s = this.play_time.to_int();
    if s != this.last_second {
        this.last_second = s;
        set_text("Timer", "Time: " + s + " s");
    }
    if key_just_pressed("R") {
        reload_scene();
    }
}
