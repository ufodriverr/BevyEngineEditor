fn start() { this.t = 0.0; print(`dummy start name=${this.name} pos=${this.position} wpos=${this.world_position} dx=${param("dx", 0.0)}`); }
fn update(dt) {
  this.t += dt;
  this.position += vec3(param("dx", 0.0), 0.0, 0.0) * dt;
  if this.t > 1.0 { this.t = 0.0; print(`dummy ${this.name} pos=${this.position} wpos=${this.world_position} fwd=${this.forward}`); }
}
fn on_message(n, d, s) { print(`dummy got message ${n} ${d}`); }
