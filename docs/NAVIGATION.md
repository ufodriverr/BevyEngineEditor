# Navigation (NavMesh)

The editor's version of Unity's **AI Navigation** package: bake a navigation
mesh from the scene, and let agents walk on it.

| Unity | Here | Crate |
|-------|------|-------|
| NavMeshSurface | `NavMeshSurface` | `editor_runtime::navmesh` |
| NavMeshModifier | `NavMeshModifier` | `editor_runtime::navmesh` |
| NavMeshAgent | `NavMeshAgent` (moved by the physics crate) | `editor_runtime::navmesh`, `editor_physics` |
| NavMesh.CalculatePath / SamplePosition / Raycast | `NavMeshData::find_path` / `nearest_point` / `raycast` | `editor_runtime::navmesh::query` |
| Window > AI > Navigation | Window > AI > Show NavMesh, Bake All NavMeshes | editor |

## Baking

1. **GameObject > AI > NavMesh Surface** (or Add Component > Navigation >
   NavMeshSurface on any object).
2. Select it and press **Bake** at the top of its Inspector card. The bake runs
   on a worker thread (a status line counts the seconds); the result shows
   under the buttons: polygons, regions, objects baked, milliseconds.
3. The mesh is saved to the file in the surface's **Data** field, by default
   `<scene folder>/<scene>.navmesh` next to the scene (`NavMesh.navmesh` for a
   scene that was never saved; a second surface in the same scene gets
   `<scene>-<surface name>.navmesh`). Save the scene so it keeps the file name.
   A built game copies `assets/` and loads the file when the scene loads.
4. While the surface is selected (or Window > AI > **Show NavMesh** is on), the
   Scene view draws the mesh as Unity's blue overlay with its polygon edges.

**Clear** forgets the mesh (the surface's Data field is emptied); the file
stays in the assets folder until you delete it.

Bake in Edit mode (the button asks you to stop Play otherwise). Bake again
after moving level geometry: nothing re-bakes on its own.

A game can also bake while it runs: `editor_runtime::navmesh::collect::collect_geometry(world, surface)`
then `bake::bake(&collected.input, &surface.build_settings())`, and put the result in
`NavMeshes::insert(surface, path, Arc::new(data))`. The arena test does this when Play starts with a
surface that was never baked (`games/arena_test`, `bot::bake_missing_navmesh`); its bot then walks
the paths from `NavMeshes::find_path`.

### Surface settings

| Field | Default | |
|-------|---------|--|
| `agent_radius` | 0.5 | How close agents' centers come to walls: the mesh is shrunk by it |
| `agent_height` | 2 | Places with less free space above them (under tables, low ceilings) are left out |
| `max_slope` | 45 | Steepest walkable slope, degrees |
| `step_height` | 0.4 | Highest step (stairs, curbs) an agent walks up |
| `cell_size` | 0.1667 | Horizontal voxel size (Unity's Voxel Size, a third of the radius): smaller is more exact and slower |
| `cell_height` | 0.0833 | Vertical voxel size |
| `min_region_area` | 2 | Islands smaller than this (square meters) are dropped |
| `collect` | All | `All` objects, or `Children` of the surface only |
| `use_geometry` | RenderMeshes | `RenderMeshes` (what is drawn) or `PhysicsColliders` (`Collider3d` shapes; triggers are left out) |
| `include_layers` | empty | Only objects on these layers (an object's layer is its collider's; without one it is `Default`). Empty: every layer |
| `data` | empty | The baked file, relative to assets (filled in by Bake) |

What is never baked: objects with a non-Static `RigidBody3d`, a
`CharacterController3d` or a `NavMeshAgent` (on themselves or a parent: they
move in Play), hidden objects, skinned meshes (animated characters) and the
editor's own helpers.

### NavMeshModifier

Put it on an object to change how it is baked (and its children's, with
`apply_to_children`):

- `ignore_from_build`: leave it out (it neither carries nor blocks agents).
- `override_area` + `area: NotWalkable`: its surfaces are never walkable (it
  still blocks). This is the default of a new modifier, as most modifiers mark
  props agents must not stand on.

## How the bake works

The bake is pure Rust in `editor_runtime::navmesh::bake` (no ECS, unit-tested).
Its first half is Recast's (the library Unity's NavMesh is built on):

1. **Voxelize**: every triangle is clipped against a grid of `cell_size`
   columns; each column keeps the solid spans its triangles cover in
   `cell_height` steps. A span's top is walkable when the triangle on top faces
   up no steeper than `max_slope` (and no modifier forbids it). A low wall over
   the floor, at most a step high, counts as a step.
2. **Filter**: a non-walkable top right above a walkable one within the step
   height becomes walkable (curbs, stair edges); tops next to a drop deeper than
   the step (ledges) or between neighbours more than a step apart (too steep)
   stop being walkable; so do tops with less than `agent_height` of room above.
3. **Compact** the walkable tops into cells with their 4 neighbours: reachable
   when the height difference is within the step and the opening between them
   fits the agent. A column can hold several cells, so a bridge over the ground
   gives two levels.
4. **Erode** by the agent radius: a chamfer distance transform from the
   walkable area's border.
5. **Regions**: connected islands; ones under `min_region_area` are dropped.

The second half is simpler than Recast's contour tracing and triangulation:
the walkable cells are merged greedily into **rectangles**, which are convex.
Cells within one cell height of each other merge freely; uneven ones (ramps)
only while they lie on one plane (in rectangles of at most 32 cells a side),
so a step's edge never blends into a slope. Each rectangle is a polygon; where
two rectangles' cells connect, the shared edge piece is a **portal** between
them. Polygon corners take the real height of the surface under them. Edges
around obstacles are therefore stair-stepped at the cell size (lower the cell
size for smoother edges).

The data (`NavMeshData`, saved as RON): the bake settings, bounds, vertices,
and the polygons, each with its vertex indices, its links (the polygon on the
other side and the portal's two ends) and its region.

## Queries

`editor_runtime::navmesh::NavMeshData` (one mesh) and `NavMeshes` (the loaded
ones, a resource):

- `find_path(from, to) -> Option<Vec<Vec3>>`: both ends snap to the nearest
  point on the mesh; A* over the polygons (costs through the portals'
  midpoints), then the **funnel algorithm** (string pulling) gives the
  straightest path through the portals: the start, the corners it bends
  around, the end. `None` when the end can't be reached (another island).
- `nearest_point(p, extent)`: the nearest point on the mesh among the polygons
  in the box `p ± extent` (Unity's `SamplePosition`).
- `raycast(from, to)`: walks the mesh from `from` toward `to` (seen from
  above) and stops at the first edge without a neighbour (Unity's
  `NavMesh.Raycast`): `blocked`, `point`, `normal`, `distance`.
- `is_on_mesh(p)`: inside a polygon seen from above, within half an agent
  height of it.
- `move_along(start, target)`: the reachable point nearest the target around
  the start (Detour's moveAlongSurface): agents slide along edges with it.

## NavMeshAgent

| Field | Default | |
|-------|---------|--|
| `speed` | 3.5 | Top speed (units/second) |
| `angular_speed` | 120 | Turning speed (degrees/second) |
| `acceleration` | 8 | Speeding up and braking (units/second²) |
| `stopping_distance` | 0 | It stops this close to the destination |
| `auto_braking` | on | Slow down before the destination (off: arrive at full speed and coast) |
| `radius`, `height` | 0.5, 2 | Its size, for keeping apart from other agents |
| `update_rotation` | on | Turn to face where it walks |
| `avoidance` | on | Push apart from agents closer than both radii (simple separation, not Unity's full obstacle avoidance) |

Tell it where to go with `this.set_destination(v)` (scripts), a
`NavAgentRequest { entity, command: NavAgentCommand::SetDestination(v) }`
message (Rust), or `Stop` / `Resume` / `ResetPath` / `Warp(p)`. It plans the
path the same frame and walks it in Play mode.

How it moves:

- **On its own** (no `CharacterController3d`): it moves its transform
  directly, its feet on the mesh. Each step goes through `move_along`, so it
  never leaves the mesh and slides along walls. It turns toward its velocity
  at `angular_speed`.
- **With a `CharacterController3d`** on the same object: the agent steers the
  controller (its move input) instead of moving the transform, so the
  character collides, falls, climbs steps and turns (`face_movement`) like any
  character. The controller's `speed` caps the agent's; turn its `keyboard`
  input off.

Its live state, `NavAgentState`, shows in the Inspector while playing:
`status` (one of `Idle`, `Pending` (a destination but no mesh loaded yet; the
path is made when one loads), `Following`, `Arrived`, `Unreachable`),
`destination`, `path`, `remaining_distance`, `stopped`, `velocity`. Scripts
read `this.has_path` and `this.remaining_distance` (see
[SCRIPTING.md](SCRIPTING.md#navigation-navmesh)). Selected agents draw their
path in the Scene view while playing.

When a mesh is baked again while agents walk, they plan their paths again on it.

## API (LLM control)

| Method | |
|--------|--|
| `editor.navmesh_bake {entity?}` | Bake one surface, or all; returns the stats per surface (file, polygons, regions, area, milliseconds...) |
| `editor.navmesh_path {from, to}` | A path between two points or objects: `{found, path, corners, length, from_on_mesh, to_on_mesh}` |
| `editor.navmesh_info {show?, point?}` | The surfaces and their meshes, the agents' live state, Show NavMesh; with `point`, whether it is on the mesh and the nearest point |

A surface is made with `editor.spawn {kind: "navmesh_surface"}` and set up
with `editor.set_component {component: "NavMeshSurface", value: {...}}`, e.g.
`{"collect": "Children", "agent_radius": 0.3}`.
