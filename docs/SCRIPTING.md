# Scripting (Rhai)

Give an entity behaviour without recompiling: add a **Script** component
(Inspector ▸ Add Component ▸ Scripting ▸ Script) and set its `path` to a `.rhai`
file in the project's `assets/` folder, e.g. `scripts/spinner.rhai`.

While the game is playing (▶ Play in the editor, or in a built game):

* `fn start()` runs once,
* `fn update(dt)` runs every frame (`dt` = seconds since the last frame),
* `this` is the entity the script is attached to.

Scripts reload automatically when you save the file. Errors appear in the
Console (once per error).

```rhai
fn start() {
    this.speed = 90.0;              // your own variables, kept between frames
}

fn update(dt) {
    this.rotate_y(this.speed * dt); // degrees
    if key_pressed("Space") {
        this.position += vec3(0.0, 2.0 * dt, 0.0);
    }
}
```

## Entity (`this`, `find(..)`, `spawn(..)`)

| Member | |
|--------|--|
| `position`, `scale` (Vec3, get/set) | Local transform |
| `rotation` (Vec3, get/set) | Euler degrees: x = pitch, y = yaw, z = roll |
| `world_position` (Vec3) | World-space position (last frame) |
| `forward`, `right`, `up` (Vec3) | Direction vectors |
| `color` (Vec3 rgb 0..1, get/set) | Material base color (needs a MaterialSpec) |
| `visible` (bool, get/set) | |
| `name`, `id`, `exists` | |
| `translate(v)`, `translate_local(v)` | Move (world / local axes) |
| `rotate_x(deg)`, `rotate_y(deg)`, `rotate_z(deg)` | Rotate |
| `look_at(point)` | Face a point |
| `distance_to(other)` | World distance |
| `destroy()` | Despawn at the end of the frame |
| `this.anything = value` | Custom per-entity variables (`has("anything")` checks) |

## Globals

| Function | |
|----------|--|
| `vec3(x, y, z)`, `vec3(s)` | Vectors: `+ - * /`, `.x .y .z`, `length()`, `normalized()`, `dot`, `cross`, `lerp`, `distance` |
| `time()`, `delta_time()` | Seconds since start / this frame |
| `key_pressed("W")`, `key_just_pressed("Space")` | Keys: letters, digits, `Space`, `Enter`, `Escape`, `Up/Down/Left/Right`, `Shift`, `Ctrl`, `Alt`, or Bevy `KeyCode` names (`ArrowUp`, `F1`…) |
| `axis("A", "D")` | -1 / 0 / +1 from two keys |
| `mouse_pressed("Left")`, `mouse_just_pressed("Right")` | Mouse buttons |
| `find("Name")` | First entity with that name, or `()` |
| `find_all("Prefix")` | Array of entities whose name starts with the prefix |
| `spawn("cube", pos)` | Spawn a primitive (`cube sphere plane cylinder capsule cone torus`) or a model path (`"models/tree.glb"`) |
| `destroy(entity)` | |
| `random()`, `random_range(a, b)` | |
| `lerp(a, b, t)`, `clamp(v, lo, hi)`, `min`, `max`, `deg(rad)`, `rad(deg)`, `sin`, `cos`, `abs`, `sqrt`… | Math |
| `print(x)` | Write to the Console |

## Physics

With physics enabled (the default in this editor), scripts on entities with a
`RigidBody3d` / `Collider3d` can use `this.velocity`, `this.angular_velocity`,
`this.apply_impulse(v)`, `this.apply_force(v)`, `raycast(origin, dir, max)` and
the callbacks `fn on_collision(other)` / `fn on_trigger(other)`. See
[PHYSICS.md](PHYSICS.md#scripting) and `scripts/launcher.rhai`.

Changes made while playing are discarded when you press Stop, like in Unity.
