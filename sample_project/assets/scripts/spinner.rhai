// Spins the object and makes it bob up and down.
// `this` is the entity the script is attached to.

fn start() {
    this.speed = 90.0;           // degrees per second (custom variable, kept between frames)
    this.base_y = this.position.y;
}

fn update(dt) {
    this.rotate_y(this.speed * dt);
    let p = this.position;
    p.y = this.base_y + sin(time() * 2.0) * 0.25;
    this.position = p;
}
