# Effects: particles, lines, trails, pools, sounds at a point

Unity's Particle System, `LineRenderer`, `TrailRenderer`, `Object.Instantiate`,
`ObjectPool<T>` and `AudioSource.PlayClipAtPoint`, for scenes, scripts and
Rust games.

| What | Where |
|------|-------|
| `ParticleSystem` | `editor_runtime::particles` (Add Component ▸ Effects; GameObject ▸ Effects ▸ Particle System / Particle Presets) |
| `ParticleSystemForceField` | `editor_runtime::particles` (Add Component ▸ Effects; GameObject ▸ Effects ▸ Particle System Force Field) |
| Curves and gradients (`MinMaxCurve`, `AnimCurve`, `Gradient`, `MinMaxGradient`) | `editor_runtime::curves` (any component can use them; the Inspector edits them) |
| `LineRenderer`, `TrailRenderer` | `editor_runtime::effects` (Add Component ▸ Effects; GameObject ▸ Effects ▸ Line / Trail) |
| Instantiate, `ObjectPool` | `editor_runtime::instantiate` (Add Component ▸ Gameplay ▸ ObjectPool) |
| `play_clip_at_point` | `editor_gameplay::play_clip_at_point` |
| Script functions | [SCRIPTING.md](SCRIPTING.md#particle-systems), [SCRIPTING.md](SCRIPTING.md#lines-trails-pools-and-sounds-at-a-point) |
| Rust API | [below](#from-rust), [GAME_CODE.md](GAME_CODE.md#instantiate-object-pools-lines-and-sounds-from-rust) |

## Particle System

Unity's Particle System ("Shuriken"): particles simulated on the CPU and
drawn as quads (or meshes) in **one mesh with one material per system** (one
draw call, no entity per particle; trails are a second mesh). The mesh's
buffers are reused frame to frame: nothing is allocated per frame once they
have grown.

### Making one

- **GameObject ▸ Effects ▸ Particle System**: Unity's defaults (a 25° cone
  of radius 1, 10 particles a second, 5 s life, speed 5, size 1, white soft
  dots). Shapes open along the object's local **+Y** (Unity's open along +Z
  on an object turned -90° on X: same look, no turn needed).
- **GameObject ▸ Effects ▸ Particle Presets ▸** Fire, Smoke, Sparks,
  Explosion (a fireball with an "Explosion Sparks" child system), Muzzle
  Flash (plays when told: Play On Awake off), Dust Impact, Magic Swirl,
  **Firework** (rockets with trails; a Birth sub emitter, the "Firework
  Sparkle" child, sprinkles sparks along each rocket and a Death one, the
  "Firework Burst" child, bursts it into coloured stars with trails),
  **Torch** (a flame whose particles carry up to 3 flickering point lights:
  Lights module), **Debris** (lit tumbling cubes: Render Mode Mesh, 3D
  rotation, per-axis spin).
  `editor.spawn {kind}`: `particle_system`, `particle_fire`,
  `particle_smoke`, `particle_sparks`, `particle_explosion`,
  `particle_muzzle_flash`, `particle_dust_impact`, `particle_magic_swirl`,
  `particle_firework`, `particle_torch`, `particle_debris`.
  Rust: `editor_runtime::particles::presets::preset("particle_fire")`.
- **GameObject ▸ Effects ▸ Particle System Force Field** (`editor.spawn
  {kind: 'particle_force_field'}`): see [External Forces](#external-forces-and-force-fields).
- **Add Component ▸ Effects ▸ ParticleSystem** on any object.

### The Inspector

Like Unity's: one foldout per module, its on / off box in the header (Main,
Emission, Shape and Renderer open, the others folded). Fields that don't
apply are hidden (the Y / Z sizes without 3D Start Size, the X / Y
rotations without 3D Start Rotation, the cone's angle for a sphere, Planes
in World collision mode, the mesh outside Render Mode Mesh, Trails' point
settings in Ribbon mode…).

**Curve fields** (`MinMaxCurve`, everywhere a value can vary): ▾ picks the
mode, Constant, Random Between Two Constants, Curve or Random Between Two
Curves, keeping the value where it can. A curve shows as a small picture
next to its multiplier; a click opens the **Curve Editor**: drag a key,
double-click empty space to add one, right-click a key for Delete / Smooth /
Linear / Flat; the selected key's time, value and tangents are numbers under
the graph; presets (Constant, Linear up / down, Ease In-Out, Ease In, Ease
Out, Bell) and All Smooth / All Linear. With two curves, Min / Max picks the
one to edit. Curves run over 0..1: a particle's life (over-lifetime
modules) or the system's duration (Main module, Emission's rate).

**Gradient fields** (`MinMaxGradient`: Color, Random Between Two Colors,
Gradient, Random Between Two Gradients, Random Color): a gradient shows as
a bar over a checkerboard (alpha shows); a click opens the **Gradient
Editor**: alpha keys above the bar, colour keys below, drag to move, click
to edit (colour picker or alpha slider, location in %), double-click beside
the bar to add one, Delete removes it (one of each kind stays), Mode Blend
/ Fixed, presets. Colours blend in linear space.

Both editors work for any component field of these types.

### The Scene view preview

As in Unity, **the selected particle system plays in the Scene view while
editing**, with every particle system of its effect (its topmost
particle-system parent and all systems below it). It starts and stops when
the selection changes, never while nothing changed; the simulation is
never saved and doesn't mark the scene changed.

The **overlay** at the bottom right of the Scene view (Unity's Particle
Effect overlay) drives the selected effect: **Play / Pause, Restart,
Stop**, **Playback Speed** (editing only; kept across selections),
**Playback Time** and the live **Particles** count. While playing it drives
the running game's systems.

World collisions preview against the colliders built from their components
(made once a frame, only while a previewed system needs them). Stop actions
(Disable, Destroy, Callback) only happen while playing.

**Gizmos**: the selected system's emitter shape is outlined in light blue
like Unity's (the cone with its angle, radius and length, sphere,
hemisphere, box, circle with its arc, edge, rectangle), with the Shape
module's position / rotation / scale and the object's transform; a
selected force field shows its End Range (and Start Range) in green.
(Unity's drag handles on the shape are not in yet: edit the numbers.)

### Modules

Every field name below is the component's (and the API's); the Inspector
shows them as Unity does ("start_lifetime" → Start Lifetime).

**Main**: `duration` (5 s; the curves of this module run over it),
`looping`, `prewarm` (start as if one cycle had run; looping only),
`start_delay`, `start_lifetime`, `start_speed`, `start_size` (or
`start_size_3d` with `start_size_y` / `_z`), `start_rotation` (degrees
around the view direction; a mesh particle's Z), `start_rotation_3d` with
`start_rotation_x` / `_y` (mesh particles: applied Z, X, then Y as Unity),
`start_color` (gradient: over the duration), `gravity_modifier` (times
the project's gravity, Project Settings ▸ Physics), `simulation_space`
(Local: particles move with the object; World: they stay where born),
`simulation_speed`, `scaling_mode` (Hierarchy: the whole hierarchy's scale
scales sizes; Local: only the object's own; Shape: sizes never scale; the
shape always follows the object), `play_on_awake`, `max_particles`,
`stop_action` (None, Disable: hide the object, Destroy: despawn it and its
children, Callback: the script's `on_particle_system_stopped()`),
`random_seed` (0: new each play).

**Emission**: `rate_over_time` (per second), `rate_over_distance` (per unit
the object moves; World space spreads them along the path), `bursts`: each
`time` (into the cycle), `count` (constant or random between two),
`cycles` (0 = forever), `interval`, `probability` (0..1). Bursts fire again
every loop.

**Shape**: `shape` Sphere / Hemisphere (outwards), Cone (up from a disc,
spreading by `angle`; `cone_emit_from` Base or Volume up to `length`), Box
(up from a box of size `scale`; `box_emit_from` Volume / Shell / Edge),
Circle (outwards in the XZ disc), Edge (up from a line along X, `radius`
each way), Rectangle (up from a flat 1 × 1 square, sized by `scale`); `radius`, `radius_thickness` (0 = the rim / surface, 1 = all
of it), `arc` (degrees around the Y axis), `position` / `rotation` /
`scale` (the shape's own transform), `randomize_direction` and
`spherize_direction` (0..1 blends). Off: from the origin, straight up.

**Velocity over Lifetime**: `linear` (X / Y / Z, in `space` Local or World),
`orbital` (degrees per second around X / Y / Z through `offset`), `radial`
(away from that centre), `speed_modifier` (times the whole velocity). This
motion is added on top, not accumulated.

**Limit Velocity over Lifetime**: `speed` (the limit), `dampen` (0..1 of the
excess taken away, per 1/30 s), `drag` (fraction of velocity lost per
second), `multiply_drag_by_size`, `multiply_drag_by_velocity`.

**Inherit Velocity**: particles take the object's velocity, `mode`
Initial (once, when born) or Current (every frame, the object's velocity
now, not kept), times `multiplier` (over the particle's life). As in Unity
it only acts in World simulation space (Local particles already move with
the object). The object's velocity is how far it moved since the last
step (the same for an object moved by a Rigidbody).

**Force over Lifetime**: `force` X / Y / Z (an acceleration, units/s²) in
`space` Local or World.

**Color over Lifetime**: `color` multiplies the start colour over the life.
**Color by Speed**: `color` by speed, `range` (speeds at the gradient's
ends).

**Size over Lifetime**: `size` multiplies the start size over the life
(`separate_axes`: `size`, `y`, `z`). **Size by Speed**: `size` over
`range` of speeds.

**Rotation over Lifetime**: `angular_velocity`, degrees per second (a
mesh particle's Z); `separate_axes` adds `x` and `y` (mesh particles).

**Noise**: `strength` (units per second of drift), `frequency`,
`scroll_speed` (the noise field moves), `damping` (strength in proportion to
frequency), `octaves` (1..4, each finer by `octave_scale` and weaker by
`octave_multiplier`), `position_amount`. Smooth 3D value noise.

**Collision**: `mode` Planes (the objects named in `planes`: each one's
local XZ plane, facing +Y; cheap) or World (a ray from each particle's last
position to its new one against the colliders on `collides_with`'s layers,
every layer but Ignore Raycast when empty; triggers are passed through),
`dampen` (speed lost along the surface), `bounce` (speed kept off it),
`lifetime_loss` (part of the life lost per hit; 1 = dies), `min_kill_speed`
/ `max_kill_speed` (after a hit), `radius_scale` (times half the particle's
size), `send_collision_messages` (scripts' `on_particle_collision(other,
point)` on both objects and Rust's `ParticleCollision` messages, at most 64
a frame per system).

**Sub Emitters**: `emitters`, each an `emitter` (another system's object
name: its children are looked at first), `trigger` Birth / Collision / Death,
`emit_count`, `probability`, `inherit_color`, `inherit_size`,
`inherit_rotation`, `inherit_lifetime` (its particles' lifetime times the
particle's), `inherit_duration`, `inherit_velocity` (0..1). The other
system emits from its own shape around the particle. A system named as a
sub emitter doesn't emit by itself.

- **Birth** (as Unity): the other system follows **each live particle for
  its whole life** and emits by its own Emission module along it: Rate
  over Time (spread evenly along each particle), Rate over Distance (per
  unit the particle moves) and Bursts (at their times into the particle's
  life), over its own Duration (looping or not) or, with
  `inherit_duration`, over the particle's life. That is how firework
  trails are made (the Firework preset). `emit_count` is not used;
  `probability` is rolled once per particle.
- **Collision** / **Death**: `emit_count` particles where the particle hit
  something or died, `probability` rolled each time.

**Texture Sheet Animation**: the Renderer's texture is a grid of `tiles_x`
× `tiles_y` frames; `animation` Whole Sheet or Single Row (`random_row`, or
`row_index`; row 0 is the top), `frame_over_time` (0..1 over the frames),
`start_frame`, `cycles` per life.

**External Forces**: Particle System Force Fields act on these particles
(see [below](#external-forces-and-force-fields)): `multiplier` (times every
field's forces), `influence_filter` Layer Mask (the fields whose Layer is
in `influence_mask`; empty: every field), List (the fields named in
`influence_list`) or Layer Mask and List (both).

**Lights**: a real point light on some particles (sparks lighting the
walls, a torch's flicker): `ratio` (0..1 of the particles; with
`random_distribution` by chance per particle, else every 1 / ratio-th),
the template light `light_color`, `light_intensity` (lumens, as a Point
Light's), `light_range`, `light_shadows`; `use_particle_color`,
`size_affects_range`, `alpha_affects_intensity` (lights fade with their
particle), `range_multiplier` and `intensity_multiplier` (over the
particle's life), `max_lights` (20). The lights are pooled helper
entities (never saved): the pool grows up to Max Lights and lights not
needed this frame hide. Each costs as much as any point light; keep Max
Lights small.

**Trails**: ribbons left by the particles, drawn as one more mesh per
system (unlit, the Renderer's blend). `mode` Particles (each particle
leaves a trail) or Ribbon (one ribbon through the particles, oldest to
youngest); `ratio` (0..1 of the particles have one); Particles mode:
`lifetime` (how long a point lives, a fraction of the particle's lifetime),
`minimum_vertex_distance` (a new point once the particle moved this far),
`world_space` (points stay put even in Local simulation space),
`die_with_particles` (off: a dead particle's trail fades out on its own);
`texture_mode` Stretch / Tile, `size_affects_width`,
`inherit_particle_color`, `color_over_lifetime` (the whole trail, over the
particle's life), `width_over_trail` and `color_over_trail` (0 at the
particle, 1 at the trail's end), `texture` (Unity's Renderer ▸ Trail
Material; empty: plain). A trail keeps at most 256 points.

**Renderer**: `render_mode` Billboard (faces the camera), Stretched
Billboard (along the motion: `length_scale` times the size plus
`speed_scale` per unit of speed), Horizontal Billboard (flat, facing up),
Vertical Billboard (upright, turned to the camera), **Mesh** (a copy of
`mesh` per particle, sized by its 3D size, turned by its 3D rotation and
**lit**: Cube, Sphere, Quad, Capsule, or Asset with `mesh_path`, a model
file's first mesh or a glTF label such as `models/rock.glb#Mesh0/Primitive0`;
all copies go into the system's one mesh, rebuilt each simulated frame; a
model's mesh is read once when it loads, up to 20 000 vertices; until then
the particles show as billboards); `texture` (an image;
empty: a soft round dot, Mesh: none), `blend` Additive (order doesn't matter),
Alpha or Premultiplied; `sort_mode` None (birth order, the youngest on
top: free), By Distance (back to front, sorted each frame; never with
Additive), Oldest in Front, Youngest in Front (free); `min_particle_size` /
`max_particle_size` (on screen, a fraction of the view's height; 0.5 by
default as Unity); `intensity` (brightness; above 1 glows with bloom).

Quads face the highest-order active 3D camera (the Scene view's camera
while editing, the game camera while playing).

### External Forces and force fields

**Particle System Force Field** (Unity's `ParticleSystemForceField`; Add
Component ▸ Effects, or GameObject ▸ Effects ▸ Particle System Force
Field) pushes, pulls, swirls and slows the particles of every system whose
**External Forces** module is on and lets it in. Its fields: `shape`
Sphere, Hemisphere (+Y half), Cylinder (around Y, `length` tall) or Box
(reaching End Range along each axis); `start_range` (nothing inside it)
and `end_range` (its edge; both scale with the object); `direction` X / Y
/ Z (a push along its axes, units/s², like wind); `gravity` (a pull to the
centre, negative pushes out) with `gravity_focus` (0 = the centre or axis,
1 = the End Range shell); `rotation_speed` (a swirl around its Y axis,
units/s), `rotation_attraction` (0..1: how hard particles are dragged into
the swirl), `rotation_randomness` (tilts each particle's swirl axis);
`drag` (fraction of velocity lost per second, `multiply_drag_by_size` /
`_by_velocity`); `layer` (for Influence Filter ▸ Layer Mask: objects have
no layer here, so the field carries its own). Curves run over each
particle's life. A system takes the first 64 fields it lets in.

The fields are gathered once a frame, only while a running system has
External Forces on.

### Scripts

`this.particles_play()`, `particles_pause()`, `particles_stop()` /
`particles_stop(true)`, `particles_emit(n)`, `particles_clear()`,
`particle_count()`, `particles_is_playing()`; callbacks
`fn on_particle_collision(other, point)` and `fn on_particle_system_stopped()`.
See [SCRIPTING.md](SCRIPTING.md#particle-systems). The older events
`emit("burst", #{ target, count })` and `emit("set_emitting", #{ target, on })`
still work.

### From Rust

```rust
use editor_runtime::particles::{ParticleAction, ParticleCollision, ParticleControl, ParticleSystemState, ParticleSystemStopped};

fn shoot(mut control: MessageWriter<ParticleControl>, flash: Single<Entity, With<MuzzleFlash>>) {
    control.write(ParticleControl { entity: *flash, action: ParticleAction::Restart });
}

fn sparks_hit(mut hits: MessageReader<ParticleCollision>) {
    for hit in hits.read() {
        info!("{} hit {} at {}", hit.system, hit.other, hit.point);
    }
}

fn count(q: Query<&ParticleSystemState>) {
    for state in &q {
        info!("{} alive, {:?}", state.alive(), state.playback());
    }
}
```

- The `Particles` system parameter: `particles.play(e)`, `pause`, `stop(e,
  clear)`, `restart`, `emit(e, n)`, `clear`, `alive(e)`, `is_playing(e)`
  (applied at once to a running system, else as a `ParticleControl`).
- `ParticleControl { entity, action }` (Play, Pause, Stop { clear },
  Restart, Emit(n), Clear), applied in `ParticleSystems::Simulate` the
  same frame. With `&mut World`: `editor_runtime::particles::control(world,
  entity, action)` (applies at once; makes the runtime state if needed).
- `ParticleSystemState` (runtime only, not saved): `alive()`, `playback()`,
  `is_playing()`, `time()`, `vertex_count()`, `trail_vertex_count()`,
  `lights_active()`, `mesh_ready()`, and `sim` (the simulation: `apply(..)`,
  `particles()`, `trails()`, `emitter_velocity()`, `force_fields_in_use()`).
- Pure parts for tests and tools: `sim::birth_emission_count`,
  `force_field::field_velocity_change`, `lights::particle_lights`,
  `trails::build_trail_mesh`, `mesh_particles::build_mesh_particles`.
- `ParticleLight` marks the pooled point lights (children of the system's
  render entity).
- Messages: `ParticleCollision { system, other, point, normal, velocity }`,
  `ParticleSystemStopped { entity, action }` (while playing).
- System sets (PostUpdate, after transforms): `ParticleSystems::Simulate`,
  `Collide` (the physics crate's world rays), `Finish` (deaths, sub
  emitters, messages, stop actions), `Render`.
- A pooled system (`ObjectPool`) is hidden while in the pool and starts
  afresh when taken (plays again if it plays on awake).

### For an LLM

- `editor.particles {entity, action: play|pause|stop|restart|emit|clear,
  count?, clear?, children?, speed?}`: while editing it is the Scene view
  preview (until the selection changes; never saved), while playing it
  drives the game. Acts on the systems below it too unless `children:
  false`.
- `editor.particles_info {entity}`: simulating, state
  (playing / paused / stopping / stopped), alive, time, cycle_t,
  preview_speed, which modules are on, render_mode, vertices, mesh_ready,
  trail_vertices, trail_points, lights (showing now), force_fields (acting
  on it), the same for child systems, and alive_total.
- A force field: `editor.spawn {kind: "particle_force_field", components:
  {ParticleSystemForceField: {gravity: {Constant: 5}}}}`; turn External
  Forces on with `editor.set_component {component: "ParticleSystem",
  value: {external_forces: {enabled: true}}}`.
- Edit modules with `editor.set_component {component: "ParticleSystem",
  value: {...}}` (a partial value is merged). Curves are `{"Constant": 5}`,
  `{"RandomBetweenTwoConstants": {"min": 1, "max": 2}}`, `{"Curve":
  {"multiplier": 1, "curve": {"keys": [{"time": 0, "value": 0,
  "in_tangent": 1, "out_tangent": 1}, …]}}}`; colours `{"Color": {"Srgba":
  {…}}}` or `{"Gradient": {"mode": "Blend", "color_keys": [{"time": 0,
  "color": …}], "alpha_keys": [{"time": 0, "alpha": 1}]}}`.

### Cost

Measured cost is not in yet; estimates for a release build on one core:
about 10 ns a particle a frame to simulate with no optional module, 25 ns to
build its quad, a few ns per enabled over-lifetime module, ~30 ns per Noise
octave, ~1 µs per particle for World collisions (a ray cast each); Planes
are a dot product per plane. So 10 000 particles in one system with a
couple of modules cost about 0.5 ms a frame on the CPU, plus the upload of
a 40 000-vertex mesh. Disabled modules are skipped by one check per system
per frame; only By Distance sorting sorts (an unstable sort of 10 000 keys:
~0.3 ms); gradients are baked into 64-entry tables when the component
changes, so a colour lookup is a lerp. The newer modules (estimates too):
a trail costs about 30 ns per point to build, a mesh particle about 5 ns
per vertex of its mesh, a force field ~40 ns per particle, a Birth sub
emitter ~30 ns per parent particle; lights cost what point lights cost on
the GPU.

### The old ParticleEmitter

Scenes and prefabs made before the Particle System have
`editor_gameplay::particles::ParticleEmitter`. They still load: the emitter
turns into the equivalent `ParticleSystem` the moment it is added (World
space; spread as a cone; gravity as Force over Lifetime; drag as Limit
Velocity's drag; start / end size and colour as Size / Color over
Lifetime; `intensity` and `blend` on the Renderer), and saving writes the
new component. Its `preview` flag is gone: the selected system previews.

### Not done (yet)

Custom Data, Triggers, Rotation by Speed and Collision's quality settings
and dynamic-collider forces; Trails' Ribbon Count, Split Sub Emitter
Ribbons and Generate Lighting Data; mesh particles' multiple meshes and
GPU instancing (they are one CPU-built mesh); a Light object as the
Lights template (its settings are fields); Inherit Velocity reading a
Rigidbody's velocity directly (it uses the object's motion, which is the
same); Shape's Mesh / Sprite / Donut shapes; drag handles on the shape
gizmos; the curve editor's tangent handles are numbers, not draggable;
wind zones.

## LineRenderer

A ribbon through a list of points: laser beams, tracers, ropes, outlines,
range circles. It shows while editing and while playing.

| Field | Default | Meaning |
|-------|---------|---------|
| `points` | (0,0,0), (0,0,1) | The points, in order. |
| `use_world_space` | true | The points are world positions; off: relative to the object (they move, turn and scale with it). GameObject ▸ Effects ▸ Line makes a local one. |
| `looped` | false | Join the last point to the first (three points or more). |
| `width` | `StartEnd { start: 0.1, end: 0.1 }` | World units along the line: `StartEnd { start, end }`, or `Curve { multiplier, keys: [(time, value)…] }` (Unity's Width curve; time 0 = first point, 1 = last, by distance along the line). |
| `color` | white | `StartEnd { start, end }` or `Gradient { keys: [(time, color)…] }`. It multiplies the material's colour; alpha fades with the default material; values above 1 glow with bloom. |
| `alignment` | `View` | `View`: the ribbon turns to face the camera (a billboard). `TransformZ`: it lies flat, facing the object's local Z axis. |
| `texture_mode` | `Stretch` | Texture U once over the length (`Stretch`) or once per world unit (`Tile`). |
| `material` | "" | A material file (`materials/laser.material.ron`); empty: the built-in unlit, alpha-blended white (Unity's Default-Line). |

**Editing the points**: the Inspector lists them (add, remove, type values),
and **✏ Edit Points** on the card turns on the Scene-view tool: drag a point
on the plane facing the camera (Ctrl: onto the surface under the mouse),
click empty space to add a point at the end (on a surface or the ground),
Delete removes the selected point, Escape or Done ends it. Every drag is one
undo step. Ctrl+click in the Scene view selects a line by its ribbon.

## TrailRenderer

A ribbon left behind a moving object: sword swings, bullets, dashes.

| Field | Default | Meaning |
|-------|---------|---------|
| `time` | 0.5 | Seconds each point of the trail lives. |
| `min_vertex_distance` | 0.1 | A new point once the object is this far from the last one. |
| `width` | 0.2 → 0 | As the line's; 0 is at the object, 1 the end of the trail (by age). |
| `color` | white → transparent | As the line's, along the trail. |
| `emitting` | true | Add points while moving; off: the trail fades away behind it. |
| `alignment`, `texture_mode`, `material` | | As the line's. |

As in Unity it also draws while editing when you move the object in the
Scene view. It starts afresh when Play starts and stops, and when its object
is taken from an object pool. `trail_clear()` in scripts (Rust:
`TrailRendererState::clear` or `effects::clear_trail(world, e)`) forgets it,
e.g. after a teleport.

### How they are drawn

Each renderer owns one mesh, drawn by a helper object (never saved, not in
the Hierarchy, like the particle meshes) with one material: one draw call per
line or trail. The mesh's buffers are swapped in place, so a rebuild
allocates nothing once they have grown to the line's size. A line's mesh is
rebuilt only when something it depends on changed (Bevy's change detection):
the component; the object's transform, for local points or `TransformZ`;
the camera, for `View` lines. A trail is rebuilt every frame while it has a
trail to draw (its points age), and costs nothing while it has none. The
helper follows its object's visibility: hiding the object (or releasing it to
a pool) hides the line. `View` ribbons face one camera: the highest-order
active 3D camera, as particles do.

## Instantiate (from Rust and scripts)

One code path (`editor_runtime::instantiate`) makes what a kind names:
`"empty"`, a primitive (`cube sphere plane cylinder capsule cone torus`), a
model (`models/tree.glb`) or a prefab (`prefabs/spark.scn.ron`). Rust games,
the `Spawner` component, scripts' `instantiate(..)` and object pools all use
it.

A **prefab is copied**, as Unity's Instantiate does in a running game: its
objects are spawned at once (the file is read and parsed once per Play
session) and the result is the file's root object itself, with its
components, scripts and children; position and rotation are the ones asked
for, the scale multiplies the prefab root's. (A prefab instance placed in the
editor stays linked to its file instead.) A model's parts load in the
background; the `Instantiated { root }` message says when an object is
complete (at once for everything else).

## ObjectPool

Put an `ObjectPool` on an object (a "Bullet Pool") to reuse objects instead
of instantiating and destroying them (Unity's `ObjectPool<T>`):

| Field | Default | Meaning |
|-------|---------|---------|
| `prefab` | "" | What the pool makes: a primitive, a model or a prefab. |
| `prewarm` | 10 | Objects made (hidden, ready) when Play starts. |
| `max_size` | 100 | Released objects kept; more are despawned. |

- **Get** takes the last released object (or makes a new one) and shows it at
  the position and rotation asked for.
- **Release** hides it (`Visibility::Hidden`) and marks it `InPool`; it is
  not despawned. Releasing it twice is an error. When the pool is full the
  object is despawned.
- A `Lifetime` on a pooled object releases it instead of despawning it, and
  counts from zero again when it is taken: give the pool's objects a
  `Lifetime` and they come back by themselves.
- A trail on a pooled object restarts when it is taken. Other systems keep
  running on a released object; a game filters `Without<InPool>` where that
  matters (Unity deactivates it).
- Despawning a pooled object (by anyone) removes it from its pool's counts;
  removing the pool despawns its released objects (the ones in use stay).
- Rust games can build the objects in code: a `PoolFactory` on the pool
  object (Unity's `createFunc`) replaces `prefab`.

## A sound at a point

`play_clip_at_point` (Unity's `AudioSource.PlayClipAtPoint`) plays a sound
file once at a position: a temporary object with a positional sound (spatial
scale 0.25, as `AudioSource3d`'s default), heard through the listener on the
primary game camera (added when there is none), despawned when the sound ends
and when Play stops.

## The arena test

`games/arena_test` takes its tracers (a pooled `LineRenderer` from the muzzle
to the hit) and hit sparks (a pooled glowing sphere) from two pools built by
`PoolFactory`s, each object with a `Lifetime` that gives it back
(`games/arena_test/crates/arena_test/src/fx.rs`).
