# Splines

Curves and things that follow them, like Unity's Splines package. Everything
here runs in built games too (`editor_runtime::spline`, `crates/runtime/src/spline.rs`).

| Component | Unity | What it does |
|-----------|-------|--------------|
| `Spline` | Spline Container | A curve through knots, in the object's local space |
| `SplineAnimate` | Spline Animate | Moves its object along a spline |
| `SplineInstantiate` | Spline Instantiate | Copies of primitives / models / prefabs along the spline |
| `SplineExtrude` | Spline Extrude | A tube or road mesh along the spline, optionally with a collider |

## Making one

* **GameObject ▸ Spline ▸ Spline**: an object with a three-knot curve, in
  front of the Scene camera.
* **GameObject ▸ Spline ▸ Draw Spline**: an empty spline with the Spline
  tool on: click in the Scene view to add knots.
* Add Component ▸ Spline ▸ Spline on any object.
* An LLM: `editor.spline_create {points: [[x, y, z], ...]}` or
  `editor.spawn {kind: "spline"}`.

## Knots

Each knot has a `position`, a `tangent_in` and a `tangent_out` (offsets from
the knot), a `rotation` (its up tilts the path: banking) and a `mode`:

| Mode | Tangents |
|------|----------|
| **Auto** (default) | Smooth, computed from the neighbouring knots (Unity's Auto Smooth, centripetal Catmull-Rom) |
| **Linear** | Straight lines to the neighbours: a corner |
| **Mirrored** | Bezier: in = out reversed |
| **Continuous** | Bezier: opposite directions, each its own length |
| **Broken** | Bezier: free (a sharp corner is possible) |

`closed` joins the last knot to the first.

## The Inspector and the Spline tool

The Spline card lists the knots (position, mode, ✖ to remove), shows the
length and **Closed**, and for the selected knot its tangents and rotation.
**✏ Edit Spline** turns on the Spline tool in the Scene view:

* click a knot to select it; drag it on the plane through it facing the
  camera, or hold **Ctrl** to put it on the surface under the mouse;
* the selected knot shows its tangent handles: drag them (an Auto knot
  becomes Continuous, like Unity);
* click empty space to add a knot at the end, on the surface under the mouse
  or else on the ground plane; keep dragging to pull its tangents out;
* **Alt+click** the curve to insert a knot there (between Bezier knots the
  curve keeps its shape);
* **Delete** removes the selected knot; **Escape** or **Done** ends the tool.

Every edit is one undo step (a drag commits when the button is let go).

Every spline is drawn faintly in the Scene view, brighter when selected (with
its knots), brightest while edited.

## SplineAnimate

On the object that moves. `spline` names the object with the Spline; empty
means the nearest parent that has one.

| Field | Default | |
|-------|---------|--|
| `method` | Duration | Duration: the whole path takes `duration` seconds. Speed: `speed` m/s |
| `loop_mode` | Loop | Once (stops at the end), Loop, PingPong |
| `align` | ForwardAndUp | None (keeps its rotation), Forward (upright), ForwardAndUp (banks with the knots' rotation) |
| `forward_axis` | NegZ | The object's axis along the path: NegZ (Bevy's forward), PosZ (glTF / Unity), PosX, NegX |
| `start_offset` | 0 | Where it starts, 0..1 along the path |
| `play_on_start` | true | Else a script starts it with `spline_play()` |

While playing its live state (`SplineAnimateState`: playing, elapsed,
progress) shows in the Inspector. **▶ Preview** in the Inspector runs a
stand-in copy along the path while editing (the slider scrubs it); the object
itself, and so the scene and its undo history, stay as they are. The preview
ends when another object is selected or Play starts.

## SplineInstantiate

On the spline object. `items` is a weighted list of what to place: a
primitive name (`cube`, `sphere`, `cylinder`...), a model (`models/tree.glb`)
or a prefab (`prefabs/post.scn.ron`).

* `spacing` Distance (one every `distance` m, both ends included on an open
  spline) or Count (`count` copies spread evenly).
* `offset_min` / `offset_max`: random offset, x to the right of the path, y
  up, z along it (the object's own axes when `align` is off).
* `rotation_min` / `rotation_max` (degrees, after the alignment) and
  `scale_min` / `scale_max` (`uniform_scale`: one number for all axes).
* `align` turns the copies along the path (`forward_axis` as above).
* `seed`: the same seed always places the same way.

**How the copies stay out of the saved scene:** they are children of the
spline object marked `EditorOnly` (like particle meshes and other generated
parts): the Hierarchy doesn't list them, scene files and prefabs don't save
them, and click-select passes through them. A model's or prefab's own parts
get `EditorOnly` too when they spawn. The copies are made again whenever the
spline or the settings change (a change that keeps the same items only moves
them) and when a scene loads, so a built game has them. Since physics and
scripts skip `EditorOnly` objects, copies are scenery: a prefab's colliders
and scripts don't run on them.

## SplineExtrude

On the spline object; drawn with its material (MaterialSpec, a shared
material or a shader).

* `shape`: Tube {radius, sides} or Road {width, thickness}; a road's top is
  on the path, thickness 0 makes a flat ribbon.
* `segments_per_meter`: rings along the path (more = smoother curves).
* `uv_tiling`: texture repeats per metre along the path (u goes across).
* `caps` closes the ends of an open spline.
* `collider`: a static triangle-mesh collider while playing (needs the
  physics plugin; a `Collider3d` on the object takes precedence).

The mesh is rebuilt only when the spline or these settings change.

## Scripts

`spline_point(t)`, `spline_tangent(t)`, `spline_length()`,
`spline_nearest(p)`, and for SplineAnimate `spline_play()`,
`spline_pause()`, `spline_restart()`, `spline_seek(t)`,
`spline_progress()`, `spline_playing()`; on another object as methods
(`find("Road").spline_point(0.5)`). `t` is the fraction of the length. See
[SCRIPTING.md](SCRIPTING.md#splines).

## The API

| Method | |
|--------|--|
| `editor.spline_create {points?, closed?, mode?, space?, name?, position?, parent?, draw?}` | A new spline object (default: the three-knot curve) |
| `editor.spline_set {entity, knots, closed?, mode?, space?}` | Replace the knots |
| `editor.spline_add_knot {entity, position, index?, tangent_in?, tangent_out?, mode?, rotation?, space?}` | One more knot |
| `editor.spline_sample {entity, count? or t?, space?}` | Points, unit tangents and ups along it, plus the knots and length |
| `editor.spawn {kind: "spline"}` | The default curve |

Knots are `[x, y, z]` or `{position, tangent_in?, tangent_out?, mode?,
rotation?}`; positions and tangents are in world space unless
`space: "local"`. SplineAnimate / SplineInstantiate / SplineExtrude are
added and edited like any component (`editor.add_component`,
`editor.set_component`), e.g.:

```json
{"method": "editor.spline_create", "params": {"name": "Road", "points": [[0,0,0],[10,0,5],[20,0,0]]}}
{"method": "editor.add_component", "params": {"entity": "Road", "component": "SplineExtrude",
  "value": {"shape": {"Road": {"width": 4.0, "thickness": 0.2}}, "collider": true}}}
{"method": "editor.add_component", "params": {"entity": "Car", "component": "SplineAnimate",
  "value": {"spline": "Road", "method": "Speed", "speed": 8.0, "loop_mode": "PingPong"}}}
```

## The math

Pure functions with unit tests in `crates/runtime/src/spline.rs`:
`Spline::position / tangent / direction / up / frame (t)` take the curve
parameter `t` (every segment the same share); `SplineLut` (32 samples per
segment, kept in the `SplineCache` component and rebuilt only when the spline
changes) gives the length and `t_at_distance(d)` for even speed and spacing;
`Spline::nearest(lut, p)` refines the nearest sample with a golden-section
search; `placements(..)` and `extrude(..)` compute SplineInstantiate's copies
and SplineExtrude's mesh.
