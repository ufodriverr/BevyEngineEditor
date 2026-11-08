# Level design tools

Tools that build levels in the Scene view with the mouse, each also driven
through the editor's JSON-RPC API so an LLM can build levels with it
([LLM_CONTROL.md](LLM_CONTROL.md)). While a tool is on it owns the left mouse
button in the Scene view (no click-select, selection rectangle or transform
gizmo); the camera keeps its controls (right mouse fly, Alt orbit, middle pan,
wheel) and Escape turns the tool off.

## Scatter brush

Paint objects onto surfaces with the mouse, like Unity's Prefab Brush,
Polybrush scatter or terrain tree painting.

**Window ▸ Scatter Brush** opens the brush's window (a dock tab; it opens next
to the Inspector so the Scene view stays visible).

### Palette

* Drop **prefabs, models or scene files** (`.scn.ron`, `.glb`, `.gltf`, `.fbx`)
  from the Assets panel onto the palette box. Dragging one of several selected
  files adds them all. **➕ Primitive** adds a cube, sphere, cylinder, capsule,
  cone or torus.
* Each entry has an **on / off** box and a **weight**: how often it is picked
  relative to the others (2 is picked twice as often as 1; 0 never).
* Primitives stand on the surface (their center is lifted by half their
  height); models and prefabs stand on their own pivot.

### Painting

Press **🎨 Paint** (the window) or call `editor.scatter_settings {paint: true}`.
The brush circle follows the surface under the cursor: its rim is projected
onto the ground the same way the objects are, and a short line shows the
surface normal.

| Input | Does |
|---|---|
| Left drag | Paint: a dab each time the brush moves a third of its radius. |
| Shift + left drag | Erase the brush's objects under the circle. |
| Ctrl + left drag | Re-randomize rotation and scale of the brush's objects under the circle (each once per stroke; they are put back on the surface). |
| Alt + drag, right / middle drag, wheel | Camera, as usual. |
| Escape, or the Paint button again | Stop. |

Each stroke (press to release) is **one undo step**. The window shows what the
last stroke did ("Placed 14 objects (skipped: 3 too close)").

### Settings

| Setting | Meaning |
|---|---|
| Radius | The circle's radius in meters. |
| Density | Objects per square meter. A dab fills its circle up to this, counting the group's objects already there, so painting over a full area adds nothing. |
| Min spacing | No two objects of the group closer than this (between their surface points). |
| Jitter | 0: a regular hexagonal layout (an orchard), 1: random positions. |
| Project | How each point finds the surface: along the surface normal under the cursor (walls and slopes too), straight down (like terrain tree painting), or along the view (from the camera). |
| Seed | The random numbers' start. A stroke uses seed + its number, so strokes differ; an API call with a seed is reproducible. |
| Scale | Uniform scale, random between the two values. |
| Random Y rotation | Turn each object about its up axis by a random angle within the range (360° = any direction). |
| Random tilt | Tip each object over by up to this many degrees in a random direction. |
| Align to surface | 0: upright (world up), 1: standing on the surface normal, in between: part way. |
| Offset | Move each object along the surface normal (negative sinks it in). |
| Slope limit | No objects on surfaces steeper than this (degrees from level ground; 90 allows walls). |
| Surface | Any mesh (default), the selected objects, or objects whose Collider3d is on ticked collision layers (Project Settings ▸ Physics ▸ Layers). |
| Paint on scattered objects | Off (default): the rays go through what the brush painted, so rocks don't land on rocks. On: moss on rocks. |
| Erase / re-randomize | Shift and Ctrl strokes act on the palette's objects (default) or on every scattered object. |
| Parent | A group object "Scatter: <first palette entry>" (default), a named group, the selected object, or the scene root. Groups are root objects, made on the first stroke and reused after. |

### What gets saved

Painted objects are ordinary scene objects: prefab instances, models or
primitives, saved with the scene like hand-placed ones. Each carries a small
`ScatterInstance` marker (`editor_runtime::scatter`, it records which palette
entry it came from) so the eraser and the re-randomizer never touch
hand-placed objects, also after the scene is reopened. A built game loads the
marker like any component and ignores it.

### Terrain and other surfaces

The brush ray casts against meshes (the same mesh ray casts as click-picking),
so it paints on anything with a mesh: imported models, primitives, terrain
chunks. Editor-only objects (gizmos, previews) and hidden objects are skipped.

### Performance

A stroke reads the brush's objects (only those with the marker) into a
spatial grid once, when it starts; every dab then looks up its neighbours in
the grid and updates it as it places, erases or re-randomizes. Nothing scans
the scene per frame, and the circle is recomputed only when the pointer
moves or a setting changes. Hundreds or thousands of scattered objects are
fine.

### API

* `editor.scatter {palette: [{path | primitive, weight}], center: [x, y, z] | points: [[x, y, z], ...], radius, count | density, seed, scale: [min, max], rotate_y, tilt, align_to_normal, offset, slope_limit, min_spacing, jitter, surface, on_scattered, group | parent, ray_height, dry_run}` —
  one stroke at `center` or one dab at each of `points`. Rays start
  `ray_height` (default radius + 1) above each point and go straight down.
  Unset values are the defaults (not the window's settings). Returns the
  created objects with their positions, rotations and scales, the group, and
  how many points were skipped and why. `dry_run: true` only reports.
* `editor.scatter_erase {center, radius, group?}` — delete scattered objects
  within the sphere (only objects with the marker).
* `editor.scatter_settings {set?, paint?}` — read or change the window's
  settings (the same keys, plus `projection` and `erase`); `paint` turns the
  Scene-view brush on or off.

Example: a rock field on a terrain, three rock prefabs and some grass.

```json
{"method": "editor.scatter", "params": {
  "palette": [{"path": "prefabs/Rock_A.scn.ron", "weight": 2}, {"path": "prefabs/Rock_B.scn.ron"}, {"path": "models/rock_c.glb"}],
  "points": [[0, 20, 0], [6, 20, 2], [12, 20, 5]], "radius": 5, "density": 0.15,
  "scale": [0.6, 1.8], "align_to_normal": 0.7, "offset": -0.1, "slope_limit": 40,
  "seed": 1, "group": "Rocks"}}
```

Implementation: `crates/editor/src/ui/scene_tools/scatter.rs` (the Scene-view
tool) and `scatter/` next to it: `math.rs` (seeded random numbers, disc
sampling with spacing, weighted choice, the random transform, the slope rule,
the spatial grid; unit-tested), `brush.rs` (settings, ray casts, dabs, erase,
re-randomize), `window.rs` (the dock tab), `api.rs` (the three methods).
