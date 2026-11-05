// Simple player controller: WASD / arrow keys to move, Space to jump.
// Collect objects whose name starts with "Coin" by touching them.

fn start() {
    this.speed = 5.0;
    this.vy = 0.0;
    this.score = 0;
}

fn update(dt) {
    let x = axis("A", "D") + axis("Left", "Right");
    let z = axis("W", "S") + axis("Up", "Down");
    let dir = vec3(x, 0.0, z);
    if dir.length() > 0.01 {
        dir = dir.normalized();
        this.position += dir * this.speed * dt;
        this.look_at(this.position + dir);
    }

    // Jump + gravity (ground at y = 0.5).
    if key_just_pressed("Space") && this.position.y <= 0.51 {
        this.vy = 6.0;
    }
    this.vy -= 15.0 * dt;
    let p = this.position;
    p.y = max(0.5, p.y + this.vy * dt);
    if p.y <= 0.5 { this.vy = 0.0; }
    this.position = p;

    for coin in find_all("Coin") {
        if coin.exists && this.distance_to(coin) < 1.0 {
            coin.destroy();
            this.score += 1;
            print(`Coin collected! Score: ${this.score}`);
        }
    }
}
