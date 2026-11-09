// Time of day: turns the sun. The procedural sky (and the light and
// reflections it gives the scene) follows the sun on its own; see
// docs/LIGHTING.md. Put it on the scene's directional light.

fn update(dt) {
    this.rotate_x(param("degrees_per_second", 6.0) * dt);
}
