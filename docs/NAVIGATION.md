# Navigation (NavMesh)

The editor's version of Unity's **AI Navigation** package: bake a navigation
mesh from the scene, connect what it doesn't with links, put obstacles in
the way, give areas costs, and let agents walk on it.

| Unity | Here | Crate |
|-------|------|-------|
| NavMeshSurface (Generate Links) | `NavMeshSurface` | `editor_runtime::navmesh` |
| NavMeshModifier | `NavMeshModifier` | `editor_runtime::navmesh` |
| NavMeshModifierVolume | `NavMeshModifierVolume` | `editor_runtime::navmesh` |
| NavMeshLink / Off Mesh Link | `NavMeshLink` (and the bake's generated links) | `editor_runtime::navmesh` |
| NavMeshObstacle (Carve) | `NavMeshObstacle` | `editor_runtime::navmesh` (carving), `editor_physics` (steering round) |
| NavMeshAgent | `NavMeshAgent` (moved by the physics crate) | `editor_runtime::navmesh`, `editor_physics` |
| Navigation window > Areas | Project Settings > Navigation | `editor_runtime::navmesh::NavigationSettings` |
| NavMesh.CalculatePath / SamplePosition / Raycast | `NavMeshes::find_path_detailed` / `NavMeshData::nearest_point` / `raycast` | `editor_runtime::navmesh::query` |
| Window > AI > Navigation | Window > AI > Show NavMesh, Bake All NavMeshes | editor |

GameObject > AI has **NavMesh Surface**, **NavMesh Link**, **NavMesh
Obstacle** and **NavMesh Modifier Volume** (`editor.spawn` kinds
`navmesh_surface`, `navmesh_link`, `navmesh_obstacle`,
`navmesh_modifier_volume`); the components are also in Add Component >
Navigation.

## Baking

1. **GameObject > AI > NavMesh Surface** (or Add Component > Navigation >
   NavMeshSurface on any object).
2. Select it and press **Bake** at the top of its Inspector card. The bake runs
   on a worker thread (a status line counts the seconds); the result shows
   under the buttons: polygons, links, regions, objects baked, milliseconds.
3. The mesh is saved to the file in the surface's **Data** field, by default
   `<scene folder>/<scene>.navmesh` next to the scene (`NavMesh.navmesh` for a
   scene that was never saved; a second surface in the same scene gets
   `<scene>-<surface name>.navmesh`). Save the scene so it keeps the file name.
   A built game copies `assets/` and loads the file when the scene loads.
4. While the surface is selected (or Window > AI > **Show NavMesh** is on), the
   Scene view draws the mesh: each area in its colour (Walkable is Unity's
   blue, Jump purple), the polygon edges, the off-mesh links as arcs (an
   arrow head on one-way ones), obstacles (orange outlines), modifier volumes
   (boxes in their area's colour) and NavMeshLink objects.

**Clear** forgets the mesh (the surface's Data field is emptied); the file
stays in the assets folder until you delete it.

Bake in Edit mode (the button asks you to stop Play otherwise). Bake again
after moving level geometry: nothing re-bakes on its own. Files baked before
this version (format version 1: rectangles) still load and work; the card
says to bake again for the better polygons and the links.

A game can also bake while it runs: `editor_runtime::navmesh::collect::collect_geometry(world, surface)`
then `bake::bake(&collected.input, &surface.build_settings())`, and put the result in
`NavMeshes::insert(surface, path, Arc::new(data))`. The arena test does this when Play starts with a
surface that was never baked (`games/arena_test`, `bot::bake_missing_navmesh`); its bot then walks
the paths from `NavMeshes::find_path_detailed`, links included.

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
| `generate_links` | off | Unity's Generate Links: drops and jumps become off-mesh links (area Jump) |
| `drop_height` | 2 | Highest ledge agents drop down (Generate Links) |
| `jump_distance` | 1 | Widest gap agents jump across (Generate Links) |
| `jump_up_height` | 0 | Not in Unity: drops no higher than this get links both ways (agents jump up them). 0: drops are one-way |
| `data` | empty | The baked file, relative to assets (filled in by Bake) |

What is never baked: objects with a non-Static `RigidBody3d`, a
`CharacterController3d`, a `NavMeshAgent` or a `NavMeshObstacle` (on
themselves or a parent: they move in Play), hidden objects, skinned meshes
(animated characters) and the editor's own helpers.

### NavMeshModifier

Put it on an object to change how it is baked (and its children's, with
`apply_to_children`):

- `ignore_from_build`: leave it out (it neither carries nor blocks agents).
- `override_area` + `area`: its surfaces get that area. `Not Walkable` (the
  default of a new modifier, as most modifiers mark props agents must not
  stand on) is never walkable but still blocks; `Walkable`, `Jump` or one of
  the project's areas (below) are walkable where the slope allows, with that
  area's cost. The field is a dropdown of the project's areas.

### NavMeshModifierVolume

A box (`size`, `center`, local to its object; turned and scaled with it)
whose `area` the mesh inside it gets. `Not Walkable` cuts a hole and agents
keep their radius away from it (it is applied before the mesh is shrunk);
other areas paint the cells inside (after). Its Inspector card has **Edit
Volume**: dots in the Scene view to drag its faces. With `collect: Children`
only volumes under the surface count.

## Areas and costs

Project Settings > **Navigation** lists the areas (Unity's Navigation window
> Areas): `Walkable` (cost 1), `Not Walkable`, `Jump` (cost 2, the generated
links' area) and your own, up to 32, each with a **cost** per meter (at least
1). Paths cost each meter times its area's cost, so they go round an
expensive area (mud, water, a danger zone) unless going round is longer than
the cost saves. An agent's `avoid_areas` (Unity's Area Mask, the unticked
ones) are never crossed: paths go round them and a destination inside one is
reached at its edge. Saved in `project.ron` (`navigation: (areas: [...])`);
`editor.set_project_settings {navigation: {areas: [{name, cost}, ...]}}` sets
them. Renaming an area that objects use: bake again (unknown names bake as
Walkable, and the bake says which).

## Off-mesh links

Places the mesh doesn't connect: a ledge to drop off, a gap, a ladder.

**Generate Links** (on the surface) makes them while baking. Every outer edge
of the mesh is checked in steps (about two agent radii) looking straight out:

- **Drop**: mesh lower by more than a step and no more than `drop_height`,
  just past where the agent lands, with nothing solid in the way (checked in
  the voxels at the agent's height): a one-way link down (both ways when the
  drop is no higher than `jump_up_height`).
- **Jump**: else, mesh at about the same height (up to a step higher, down to
  the drop height) across a gap no wider than `jump_distance`, with no
  walkable ground in the gap and nothing solid in the way: a link both ways.

Neighbouring steps of one edge that land on the same polygon become one link
as wide as they span; a gap jumped from both sides keeps one link. Generated
links are in the baked file (area Jump, crossed as an arc).

**NavMeshLink** (GameObject > AI > NavMesh Link, Unity's NavMesh Link):

| Field | Default | |
|-------|---------|--|
| `start`, `end` | (0, 0, -2.5), (0, 0, 2.5) | Its ends, local to the object. Each snaps to the nearest mesh (within two agent radii plus half its width); a link whose ends aren't near a mesh, or on the same polygon, is not used |
| `width` | 0 | Agents may cross anywhere this wide across it (0: at its middle); a path crosses where it comes from |
| `bidirectional` | on | Usable from the end back to the start too |
| `override_cost`, `cost_modifier` | off, 1 | Cost per meter of crossing it instead of its area's (Unity's Cost Modifier) |
| `area` | Walkable | Its area (agents avoiding it don't use the link) |
| `motion` | Jump | How agents cross it: `Jump` (an arc) or `Straight` (a ladder, a door) |
| `activated` | on | Off: not used (a closed door) |

Links are snapped onto the meshes when one is added, edited, moved or
removed, and when a mesh is loaded, baked or cut (also in Edit mode, so
`editor.navmesh_path` and the Scene view show them). Paths treat a link like
a portal: A* reaches its start, pays its length times its cost, and goes on
from its end; the funnel runs to the link's start and on from its end.

## NavMeshObstacle

Something agents go round that may move (Unity's NavMeshObstacle): a crate
that gets pushed, a door.

| Field | Default | |
|-------|---------|--|
| `shape` | Box | `Box` (`center`, `size`, turned and scaled with the object) or `Capsule` (upright, `center`, `radius`, `height`) |
| `carve` | off | Cut a hole in the mesh where it stands |
| `move_threshold` | 0.1 | Cut again after moving this far (meters) |
| `time_to_stationary` | 0.5 | Seconds it must stand still before it cuts (with `carve_only_stationary`) |
| `carve_only_stationary` | on | Cut only once it stands still; while it moves agents steer round it |

Its Inspector card has **Edit Obstacle** (Scene view dots for its box or
capsule). GameObject > AI > NavMesh Obstacle makes a carving 1 m box.

- **Without carving** (or while it moves), agents steer round it as they
  walk: the part of their velocity heading into its outline (grown by the
  agent's radius) turns along its edge, and they are pushed out of it.
- **Carving** (Play only, also in built games): each obstacle runs its own
  state (`NavObstacleState.carving`: `NotCarving`, `Waiting { still_for }`,
  `Carved { position, rotation }`). Its move (its transform changing) is the
  event: moved past `move_threshold` (or turned), it lifts its hole and waits
  to stand still for `time_to_stationary`, then cuts where it is (without
  `carve_only_stationary` it cuts again at once). Only those moments cut the
  meshes again, and only the polygons it overlaps change: each is split into
  the convex pieces outside its outline (grown by the mesh's agent radius),
  and portals are found again between the pieces and their neighbours. The
  baked mesh is kept: carving starts from it each time, so holes close when
  obstacles move on or stop carving. Agents plan their paths again on the
  cut mesh. Back in Edit mode the holes go.

## How the bake works

The bake is pure Rust in `editor_runtime::navmesh::bake` (no ECS,
unit-tested) and follows Recast (the library Unity's NavMesh is built on):

1. **Voxelize**: every triangle is clipped against a grid of `cell_size`
   columns; each column keeps the solid spans its triangles cover in
   `cell_height` steps. A span's top gets its triangle's area when it faces
   up no steeper than `max_slope` (a modifier's Not Walkable never is). A low
   wall over the floor, at most a step high, counts as a step.
2. **Filter**: a non-walkable top right above a walkable one within the step
   height becomes walkable (curbs, stair edges); tops next to a drop deeper than
   the step (ledges) or between neighbours more than a step apart (too steep)
   stop being walkable; so do tops with less than `agent_height` of room above.
3. **Compact** the walkable tops into cells with their 4 neighbours:
   reachable when the height difference is within the step and the opening
   between them fits the agent. A column can hold several cells, so a bridge
   over the ground gives two levels.
4. **Modifier volumes**: Not Walkable ones take their cells out; then
   **erode** by the agent radius (a chamfer distance transform from the
   walkable area's border); then the other volumes paint their areas.
5. **Islands** under `min_region_area` are dropped.
6. **Regions** (`polymesh.rs`, Recast's monotone partitioning): the cells are
   swept row by row; a row's run of cells joins the region below when it
   touches only that region and is the only run that does. A region is one
   area and never has holes.
7. **Contours**: each region's outline is walked along its cells' edges and
   simplified: corners where the region across changes stay; wall and area
   edges get points back until no cell edge is more than 1.3 cells from the
   line (Recast's max edge error); wall edges longer than 12 m are split
   (max edge length). Edges between two regions are the same straight line
   seen from both, so they match.
8. **Polygons**: each outline is cut into triangles (ear clipping, shortest
   diagonal first) and triangles are merged into **convex polygons of up to 6
   corners**, longest shared edge first. Unlike Recast this also merges
   across regions of the same area (corners left on a straight line go when
   no other polygon uses them), so open ground is a few big polygons
   (not strips) and a floor with a hole is a ring of them. Shared
   edges are the **portals** between polygons.
9. **Detail heights** (`detail.rs`): where a polygon's corners don't give the
   ground's height (a hill under a big polygon, the fold where a ramp meets
   the floor), it gets triangles through height samples: along its edges
   (taken the same way from both sides) and inside it, added where the
   triangles so far are more than a cell height off (a Delaunay
   triangulation). Flat polygons need none. Queries and agents use these
   heights.
10. **Generate Links** (`links.rs`), above.

The bake card and `editor.navmesh_bake` report how long a bake took.

The data (`NavMeshData`, saved as RON, `version: 2`): the bake settings,
bounds, vertices, the polygons (each with its vertex indices, its portals:
the polygon on the other side and the portal's two ends, its island, its
area, its detail triangles), the detail vertices and the generated
off-mesh links.

## Queries

`editor_runtime::navmesh::NavMeshData` (one mesh) and `NavMeshes` (the loaded
ones, a resource; `filter` holds the project's area costs):

- `NavMeshes::find_path_detailed(from, to, avoid_areas) -> Option<NavPath>`:
  both ends snap to the nearest point on the mesh (on an area the agent may
  cross); A* over the polygons and the off-mesh links (each piece of the way
  times its area's cost), then the **funnel algorithm** (string pulling) gives
  the straightest path through the portals, the links in between. `NavPath`
  has `points` (the start, the corners it bends around, each link's start
  and end, the end) and `links` (`NavPathLink { index, link }`:
  `points[index]` is the link's start). `None` when the end can't be reached.
  `find_path(from, to)` returns the points only.
- `NavMeshData::find_path_with(from, to, extra_links, filter)`: the same on
  one mesh.
- `nearest_point(p, extent)`: the nearest point on the mesh among the polygons in the box
  `p ± extent` (Unity's `SamplePosition`).
- `raycast(from, to)`: walks the mesh from `from` toward `to` (seen from
  above) and stops at the first edge without a neighbour (Unity's
  `NavMesh.Raycast`): `blocked`, `point`, `normal`, `distance`.
- `is_on_mesh(p)`: inside a polygon seen from above, within half an agent
  height of it.
- `move_along(start, target)`: the reachable point nearest the target around
  the start (Detour's moveAlongSurface): agents slide along edges with it.
- `carve(base, outlines)` and `NavObstacleOutline::of(obstacle, transform)`:
  the carving itself, for games that cut meshes their own way.

## NavMeshAgent

| Field | Default | |
|-------|---------|--|
| `speed` | 3.5 | Top speed (units/second) |
| `angular_speed` | 120 | Turning speed (degrees/second) |
| `acceleration` | 8 | Speeding up and braking (units/second²) |
| `stopping_distance` | 0 | It stops this close to the destination |
| `auto_braking` | on | Slow down before the destination (off: arrive at full speed and coast) |
| `radius`, `height` | 0.5, 2 | Its size, for keeping apart from other agents and obstacles |
| `update_rotation` | on | Turn to face where it walks |
| `avoidance` | on | Push apart from agents closer than both radii and steer round obstacles that don't carve (simple steering, not Unity's full obstacle avoidance) |
| `auto_traverse_links` | on | Cross off-mesh links on its own (Unity's Auto Traverse Off Mesh Link); off: it waits at a link's start until told `CompleteLink` |
| `avoid_areas` | empty | Areas it never walks on (Unity's Area Mask, the unticked ones) |

Tell it where to go with `this.set_destination(v)` (scripts), a
`NavAgentRequest { entity, command: NavAgentCommand::SetDestination(v) }`
message (Rust), or `Stop` / `Resume` / `ResetPath` / `Warp(p)` /
`CompleteLink`. It plans the path the same frame and walks it in Play mode.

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
- **Links**: reaching the start of a link on its path, its state becomes
  `OnLink` and it sends a `NavLinkEvent { entity, phase: Started, start, end,
  motion, link }` (a game plays its jump animation; scripts get
  `on_nav_link_start(link)`). It crosses in the link's time (a straight link
  at its speed; a jump at least as long as falling its drop takes): on its
  own along the line or an arc; a character jumps (unless it only steps off
  a ledge) and steers to the link's end, done when it lands there. Then it
  sends `phase: Finished` (`on_nav_link_end(link)`) and walks on. A new
  destination (or a re-baked or cut mesh) while on a link is planned once it
  is across. With `auto_traverse_links` off it waits at the start in `OnLink`
  until a `CompleteLink` request puts it at the end.

Its live state, `NavAgentState`, shows in the Inspector while playing:
`status` (one of `Idle`, `Pending` (a destination but no mesh loaded yet; the
path is made when one loads), `Following`, `OnLink` (with the crossing: start,
end, elapsed, duration), `Arrived`, `Unreachable`), `destination`, `path`,
`remaining_distance`, `stopped`, `velocity`. Scripts read `this.has_path`,
`this.remaining_distance` and `this.is_on_link()` (see
[SCRIPTING.md](SCRIPTING.md#navigation-navmesh)). Selected agents draw their
path (and its links) in the Scene view while playing.

When a mesh is baked again (or cut by an obstacle, or the area costs change)
while agents walk, they plan their paths again on it.

## API (LLM control)

| Method | |
|--------|--|
| `editor.navmesh_bake {entity?}` | Bake one surface, or all; returns the stats per surface (file, polygons, regions, links, area, volumes, unknown areas, milliseconds...) |
| `editor.navmesh_path {from, to, avoid_areas?}` | A path between two points or objects: `{found, path, corners, length, links: [{index, start, end, kind, object, area, bidirectional, motion, drop}], from_on_mesh, to_on_mesh}`: is B reachable from A, and which drops or jumps the way needs |
| `editor.navmesh_info {show?, point?}` | The surfaces and their meshes (with every link, `carved`, `outdated`), the agents' live state (`on_link`), the obstacles, the NavMeshLink objects (`connected_surfaces`), the areas, Show NavMesh; with `point`, whether it is on the mesh and the nearest point |

A surface is made with `editor.spawn {kind: "navmesh_surface"}` and set up
with `editor.set_component {component: "NavMeshSurface", value: {...}}`, e.g.
`{"collect": "Children", "agent_radius": 0.3, "generate_links": true}`.
Links, obstacles and volumes the same way (`navmesh_link`,
`navmesh_obstacle`, `navmesh_modifier_volume`, or `editor.add_component`),
e.g. `{"start": [0, 2, 0], "end": [0, 0, 3], "motion": "Jump"}` on a
NavMeshLink. Areas: `editor.set_project_settings {navigation: {areas:
[{name: "Walkable", cost: 1}, {name: "Not Walkable", cost: 1}, {name:
"Jump", cost: 2}, {name: "Mud", cost: 5}]}}`.
