// Spins the object and makes it bob up and down.
// `this` is the entity the script is attached to.
// param("name", default) values show up in the Inspector under the Script
// component, can be changed per object, and are saved with the scene.

fn start() {
    this.base_y = this.position.y;   // custom variable, kept between frames
}

fn update(dt) {
    this.rotate_y(param("degrees_per_second", 90.0) * dt);
    if param("bob", true) {
        let p = this.position;
        p.y = this.base_y + sin(time() * param("bob_speed", 2.0)) * param("bob_height", 0.25);
        this.position = p;
    }
}
