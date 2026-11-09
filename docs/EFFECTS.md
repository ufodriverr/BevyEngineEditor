# Effects: lines, trails, pools, sounds at a point

Unity's `LineRenderer`, `TrailRenderer`, `Object.Instantiate`, `ObjectPool<T>`
and `AudioSource.PlayClipAtPoint`, for scenes, scripts and Rust games.
Particles are in [COMPONENTS.md](COMPONENTS.md#particleemitter--editor_gameplayparticlesparticleemitter).

| What | Where |
|------|-------|
| `LineRenderer`, `TrailRenderer` | `editor_runtime::effects` (Add Component ▸ Effects; GameObject ▸ Effects ▸ Line / Trail) |
| Instantiate, `ObjectPool` | `editor_runtime::instantiate` (Add Component ▸ Gameplay ▸ ObjectPool) |
| `play_clip_at_point` | `editor_gameplay::play_clip_at_point` |
| Script functions | [SCRIPTING.md](SCRIPTING.md#lines-trails-pools-and-sounds-at-a-point) |
| Rust API | [GAME_CODE.md](GAME_CODE.md#instantiate-object-pools-lines-and-sounds-from-rust) |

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
