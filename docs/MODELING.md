# Modeling in the editor (ProBuilder)

The editor has a small mesh modeler in the spirit of Unity's ProBuilder: make
shapes, edit their vertices, edges and faces in the Scene view, give faces
materials, and use the result as level geometry (it renders, collides and ships
with the game) or export it as a `.glb`. Everything the mouse does is also an
`editor.promesh_*` API call, so an LLM can model too.

## The data: `ProMesh` and `ProShape`

* **`ProMesh`** (`editor_runtime::pro_mesh::ProMesh`) is an editable polygon
  mesh stored in the scene like any component (saved in `.scn.ron`, undoable):
  * `positions`: vertex positions in the object's local space;
  * `faces`: polygons (`ProFace`) as lists of position indices,
    **counter-clockwise seen from outside**, any number of corners, concave
    allowed, no holes. Each face has a material **slot**, a **smoothing group**
    (faces sharing a non-zero group share normals where they meet; 0 = flat,
    hard edges), optional per-corner UVs (manual UVs; empty = automatic,
    projected as the face's `uv` settings say, by default 1 unit = 1 UV, see
    [UVs](#uvs-auto-uv-and-the-uv-editor)) and optional per-corner vertex
    `colors`;
  * `materials`: material files (`*.material.ron`) by slot. Slot 0 empty (or
    any empty / missing slot) = the object's own material (its `MaterialSpec`
    or `SharedMaterial`).
* **`ProShape`** is the shape an object was made from, with its parameters
  (size, sides, steps...). While it is there, editing its parameters in the
  Inspector rebuilds the mesh. The first element edit removes it (the shape is
  "baked", as in ProBuilder); undo brings it back.

The render mesh is built from the `ProMesh` when it changes (Bevy's change
detection is the trigger; nothing runs while it stays the same): polygons are
triangulated by ear clipping, normals come from the smoothing groups and UVs
from the faces. Faces whose slot names a material file are drawn by hidden
child objects (editor-only, never saved) with that file's shared material; the
object itself draws the faces that use its own material. All of this is in the
runtime crate, so built games show ProBuilder meshes exactly as the editor does.

**Colliders.** A `Collider3d` on a ProBuilder object with shape **Auto** uses
the mesh: an exact triangle mesh for static colliders, a convex hull for
dynamic bodies. `TrimeshFromMesh` / `ConvexFromMesh` pick one explicitly.

## Shapes (GameObject ▸ ProBuilder ▸ New Shape)

| Shape | Parameters |
|---|---|
| Cube | `size` |
| Plane | `size` [w, d], `subdivisions` [x, z] (one-sided, faces +Y) |
| Cylinder | `radius`, `height`, `sides`, `height_segments`, `smooth` |
| Cone | `radius`, `height`, `sides`, `smooth` |
| Sphere | `radius`, `subdivisions` (0-5, an icosphere), `smooth` |
| Torus | `major_radius`, `minor_radius`, `rows` (around the tube), `columns` (around the ring), `smooth` |
| Stairs | `size` [width, height, depth], `steps` (climb towards +Z) |
| Curved Stairs | `inner_radius`, `width`, `height`, `angle_degrees` (negative turns the other way), `steps` |
| Arch | `radius`, `thickness`, `depth`, `angle_degrees` (180 = a classic arch), `segments` |
| Pipe | `radius`, `thickness`, `height`, `sides`, `smooth` |
| Prism | `size` (a triangular roof piece) |
| Door | `size` [width, height, thickness], `opening` [width, height] |
| Poly Shape | `points` (the outline in the object's X / Z plane), `height` (drawn with the [Poly Shape](#poly-shape) tool; not centered) |

A new shape is created with ProBuilder-like defaults, sitting on the ground in
front of the Scene camera, and selected; its parameters are in the Inspector's
**ProShape** card (the mesh follows as you drag the values). Every shape is
centered on its bounds, made of planar polygons and closed (watertight), except
the plane.

**GameObject ▸ ProBuilder ▸ ProBuilderize** turns the selected primitive (cube,
sphere...), mesh file or model into a `ProMesh`: positions are welded,
coplanar triangles become polygons (a cube becomes 6 quads, a subdivided plane
one quad), smooth normals become smoothing groups and UVs are kept. The object
keeps its material. (A model's meshes are merged into one; its own materials
are not carried over.)

## Editing elements (the Edit Mesh tool)

Select a ProBuilder object and press **✏ Edit Mesh** on its Inspector card
(or GameObject ▸ ProBuilder ▸ Edit Mesh). A toolbar appears at the top of the
Scene view:

* **Object / Vertex / Edge / Face** (keys **1-4**): Object (1) or **Esc**
  leaves the tool; the others pick what clicks select. Switching modes carries
  the selection over (a face's edges, the faces fully covered by vertices...).
* Hovered elements light up in blue; **click** selects, **Shift+click** adds or
  removes, **drag** on the view draws a rectangle (Shift adds). Only elements
  facing the camera and not hidden behind the mesh are picked. **Ctrl+A**
  selects all.
* The selection gets the transform gizmo at its center: **W / E / R** move,
  rotate and scale (Local / Global and snapping as for objects, Ctrl inverts
  snapping). **Shift+drag** on the gizmo **extrudes** first (faces in Face
  mode, open edges in Edge mode) and moves the new elements, like ProBuilder.
* The camera keeps its controls (right mouse fly, Alt orbit, middle pan, wheel).

Operations (toolbar buttons, keys in brackets); each is one undo step:

| Mode | Operation | What it does |
|---|---|---|
| Face | Extrude (Ctrl+E) | the faces move out by the amount along their normals, with walls back to where they were. The list next to it picks how: **Group (vertex normals)** (neighbouring faces move together, each vertex along the average of its faces' normals), **Group (face normal)** (neighbouring faces move together along their average normal: the group keeps its shape) or **Individual faces** (each face on its own, with walls of its own) |
| Face | Inset (I) | each face gets a smaller copy the amount inside it, joined by a ring of quads |
| Face | Bevel (Shift+B) | the edges around the selected faces become chamfers the width wide (see Edge) |
| Face | Subdivide (Alt+S) | each face becomes quads around a new center; neighbours get the edge midpoints, so nothing cracks |
| Face | Merge (Alt+M) | neighbouring faces become one polygon (their outline; a group whose outline would have a hole stays as it is) |
| Face | Triangulate (Alt+T) | each face becomes triangles (material, smoothing, UVs and colours kept) |
| Face | Flip (Alt+N) | reverses the faces (their normals point the other way) |
| Face | Delete (Delete) | removes the faces (in Vertex / Edge mode: the faces those elements touch) |
| Face | Detach (Alt+D) | moves the faces to a new object with the same transform and material |
| Face | Mirror (Alt+X) | copies of the faces (all of them when none are selected) mirrored across the object's own plane through its origin, normal to the axis picked (X / Y / Z). **Weld** shares the vertices on that plane and drops faces lying in it: model one half of something, Mirror, and it is one closed mesh |
| Face | Material slot: Set | gives the faces a slot; the files are listed in the Inspector card's **Material slots** |
| Face | Smoothing: Smooth / Hard | puts the faces in a smoothing group (soft edges between them) or in group 0 (hard edges) |
| Edge | Extrude (Ctrl+E) | open (border) edges grow new faces, outwards in their face's plane |
| Edge | Bevel (Shift+B) | each edge shared by two faces becomes a strip face the width wide (a chamfer, like Blender's): both faces give up that much along their other edges; where bevelled edges meet or end, the corner is closed by a cap face. A cube edge bevelled by 0.1 gives 7 faces, still closed |
| Edge | Connect (Alt+E) | joins the midpoints of two or more selected edges of a face (two: the face is cut in two; more: they meet at a new center) |
| Edge | Bridge (Alt+B) | faces between two open (border) edges, or two chains / loops of open edges with the same number of edges (e.g. two holes facing each other become a tunnel) |
| Edge | Insert Edge Loop (Alt+U) | a loop cut: a new loop of edges across the ring of quads through the edge, at the position (0..1) on the slider; it stops at faces that are not quads, which get the new vertex on their edge |
| Vertex | Collapse (Alt+C) | the vertices become one at their center; faces that lose their area go |
| Vertex | Weld (Alt+V) | vertices closer than the distance become one |
| Any | Fill Hole (Alt+F) | a face closes each open border the selection touches (nothing selected: every hole) |
| Any | Vertex color: Apply (Alt+K) / Clear | paints the colour on the selected faces (or on the selected vertices: every corner there); Clear takes the faces' colours off |
| Any | Pivot: Center (Alt+P) / To Selection (Alt+Shift+P) | moves the object's origin to the middle of its mesh / to the selection's center; the mesh (and the object's children) stay where they are in the world |

**Selection commands** (the toolbar's Select row; they change only what is
selected, no undo step):

| Command | Key | Selects |
|---|---|---|
| Loop | Alt+L | Edges: the line of edges each one continues in, through vertices where four edges meet (along the border for a border edge). Faces: the strip of quads through two neighbouring selected faces (a face alone: along its first edge) |
| Ring | Alt+R | Edges: the parallel edges across the quads ("rungs of the ladder"). Faces: the strip across |
| Grow / Shrink | Alt+G / Alt+Shift+G | adds the neighbouring elements / drops the ones on the selection's rim |
| Hole | Alt+H | the edges of the open borders the selection touches (nothing selected: all of them) |
| Same Material / Same Smoothing | | every face with a selected face's material slot / smoothing group |

A gizmo drag is one undo step, recorded when the mouse is released. All
operations are pure functions in `editor_runtime::pro_mesh::ops` (with unit
tests; the newer ones are in `pro_mesh::modeling` and the selection helpers
in `pro_mesh::select`, both re-exported by `ops`), so games and scripts can
use them too. The keys are also in Help > Controls & Shortcuts.

## UVs (Auto UV and the UV Editor)

Every face either projects its UVs automatically or keeps manual UVs.

**Automatic UVs** (ProBuilder's Auto UV) project the face onto its own
plane (u to the right, v up as seen from outside; a face that faces an axis
gets the same UVs as the old box projection, a sloped roof is no longer
stretched). With faces selected in Edit Mesh, the ProMesh Inspector card
shows their settings:

| Setting | |
|---|---|
| World space | project world positions: textures line up across faces *and* objects, and stay put when the object moves (the mesh is rebuilt when its object moves) |
| Fill | **Tile** (1 unit = 1 UV, before the scale: tiling textures line up across faces), **Fit** (the face fits in 0..1, keeping its proportions), **Stretch** (the face fills 0..1) |
| Scale | the UVs are multiplied by it: 2 = the texture repeats twice as often |
| Offset | added last |
| Rotation | degrees (Tile turns around the UV origin, so neighbours keep lining up; Fit / Stretch turn the face before fitting it) |
| Flip U / V | mirror |

Changing a setting makes the faces automatic again (one undo step per
change or field drag). **Reset UVs** goes back to the defaults.

**The UV Editor** (Window > UV Editor, or the Edit Mesh toolbar's UV
Editor) shows the selected faces' UVs as outlines over their material's
texture (the 0..1 tile, its neighbours dimmed). Drag inside them to move
them, the white square at the corner to scale them, the round handle above
them to rotate them; right / middle drag pans, the wheel zooms. Each drag is
one undo step and makes the faces **manual** (their automatic UVs are baked
first, so nothing jumps). Buttons: Reset UVs, Make Manual, Rotate -90 / +90,
Flip U / V. UVs are saved in the ProMesh (`ProFace::uvs` for manual UVs,
`ProFace::uv` for the settings; older scenes read with the defaults).

## Vertex colours

Each face can have a colour per corner (`ProFace::colors`, linear RGBA;
none = white). The Edit Mesh toolbar's **Vertex color** picker and Apply
paint the selected faces, or the selected vertices (every face corner at
them, so neighbouring faces blend towards them). The render mesh gets a
colour attribute only when some face has colours; Bevy's standard material
(the editor's `MaterialSpec` and material files) multiplies its base colour
and texture by it. Extrude, inset, subdivide, connect, loop cuts and the
rest carry the colours along; a Boolean does not (its result is uncoloured).

## Poly Shape

ProBuilder's Poly Shape, for level blocking: **GameObject > ProBuilder >
New Poly Shape**, then in the Scene view:

1. click points on a surface (the first click picks the plane: the surface
   under the mouse, else the ground; with snapping on, points on a level
   plane snap to the grid). Backspace removes the last point;
2. click the first point again (or press Enter) to close the outline;
3. move the mouse to set the height (or type it in the bar; 0 = a flat
   face), and click (or Enter) to make the object.

The result is a prism (a bottom and a top face, walls between them; the
outline may be concave and run either way) whose origin is the outline's
center on the surface. It keeps a `ProShape::PolyShape { points, height }`
until its mesh is edited: change the height or the points in the ProShape
card, or press **Edit Poly Shape** on the ProMesh card to drag the points
in the Scene view (click the dot in the middle of a side to add a point,
Ctrl+click a point to remove it).

## Scripts

`promesh_create`, `promesh_face_count`, `promesh_vertex_count`,
`promesh_faces("top")`, `promesh_face_center`, `promesh_op` (extrude,
extrude_individual, inset, bevel, subdivide, triangulate, merge_faces,
flip, delete) and `promesh_set_material` let a Rhai script build and edit
ProBuilder meshes; see [SCRIPTING.md](SCRIPTING.md#probuilder-meshes).

**Export to GLB** (Inspector card, or GameObject ▸ ProBuilder) writes
`models/<name>.glb` (numbered when taken): one primitive per material, with
the object's material and each slot material's colors (textures are not
embedded).

## For LLMs (the API)

| Method | Use |
|---|---|
| `editor.promesh_create {shape, params, name, position, rotation}` | a new shape object; `params` overrides the defaults by name, e.g. `{"size": [4, 3, 0.2]}` or `{"radius": 1, "sides": 24}` |
| `editor.promesh_info {entity, positions?}` | counts, closed, volume, bounds, material slots, the shape, and every face's index, corners, center, normal, slot and smoothing group |
| `editor.promesh_edit {entity, op, faces? / edges? / vertices?, amount?, method?, slot?, group?, offset?, axis?, weld?, color?}` | `extrude` (method `vertex_normal` / `face_normal` / `individual`), `inset`, `bevel`, `delete`, `flip`, `subdivide`, `merge_faces`, `triangulate`, `mirror`, `detach`, `set_material`, `set_smoothing`, `connect`, `bridge`, `insert_edge_loop`, `fill_hole`, `collapse`, `weld`, `move`, `center_pivot`, `set_pivot`, `set_color`, `clear_color`, and the selection commands `select_loop`, `select_ring`, `grow`, `shrink`, `select_hole`, `select_material`, `select_smoothing`; returns what is selected afterwards (e.g. the extruded faces, to extrude again) |
| `editor.promesh_polyshape {points, height?, entity?, draw?}` | a Poly Shape from world points `[[x, y, z], ...]` (or local `[[x, z], ...]` at `position`); `entity` changes an existing one; `draw` turns the Scene view tool on / off |
| `editor.promesh_uv {entity, faces?, op?, ...}` | `info`, `auto` (`world_space`, `fill`, `scale`, `offset`, `rotation`, `flip_u`, `flip_v`), `reset`, `manual`, `move` (`offset`), `scale`, `rotate` (`degrees`); returns each face's mode, settings and UVs |
| `editor.promesh_set {entity?, positions, faces, materials?}` | write the raw data (model directly); without `entity` a new object is made |
| `editor.probuilderize {entity}` | primitive / mesh / model to ProMesh |
| `editor.promesh_export {entity, path?}` | the `.glb` export |
| `editor.promesh_selection {entity?, edit?, mode?, faces?/edges?/vertices?}` | drive the Scene view's Edit Mesh tool; returns where the selection's gizmo is on screen (`pivot_screen`, screenshot pixels) for `editor.ui_drag` |

A typical session: `promesh_create {"shape": "cube", "params": {"size": [4, 3, 4]}}`,
`promesh_info` to find the face whose normal is `[0, 1, 0]`, `promesh_edit`
`inset` it by 0.3, `extrude` it by -2.5 (a hollow box: the walls of the hole
face inwards), `set_material` on the inner faces with slot 1 after naming slot
1's file (`editor.set_component` on `ProMesh` with
`{"materials": ["", "materials/stone.material.ron"]}`, or the Inspector's
Material slots), then `promesh_export`.

Faces are indices into `faces`, edges are `[a, b]` pairs of position indices,
vertices are position indices; operations that add or remove faces renumber
them, so read `promesh_info` (or use the returned `selected`) before the next
call.

<!-- Boolean operations: kept as its own section so it merges cleanly with the rest of this file. -->

## Boolean operations

Like ProBuilder's Boolean tool: two objects' meshes become one new object with
an editable mesh (`ProMesh`), so the result can be modelled further.

| Operation | Result |
|---|---|
| **Union** | A and B together as one mesh. |
| **Subtract** | A with B cut out of it (B is the cutter). |
| **Intersect** | Only where A and B overlap. |

### In the editor

- **GameObject > ProBuilder > Boolean > Union / Subtract / Intersect** works on
  the two selected objects; the first one you selected is A (Unity style:
  click A, then Ctrl+click B).
- **GameObject > ProBuilder > Boolean > Boolean Window...** opens the Mesh
  Boolean window: the **A** and **B** fields (drag an object from the
  Hierarchy onto a field, pick one from the ☉ list of objects with a mesh, or
  **Use Selection**), the **Operation**, **Keep originals (hidden)** and
  **Apply**. **Swap A and B** swaps the fields. After Apply the result is the
  new A, so operations chain (pick the next B, Apply again).

Apply makes a new top-level object named `Boolean (Union)` (`Boolean
(Subtract)`, `Boolean (Intersect)`) at A's place in the world, selects it, and
hides A and B (Visibility Hidden, the Inspector's active box) or, with Keep
originals off, deletes them. The whole change is one undo step.

### What can be used

- objects with a `ProMesh` (ProBuilder shapes, earlier Boolean results);
- primitives (Cube, Sphere, Cylinder, Capsule, Cone, Torus);
- any object with a mesh, such as a model's part;
- an object without a mesh of its own (a model's root, a group): its
  children's meshes, together as one mesh.

Both meshes must be **closed** (watertight: every edge has a face on each
side). A Plane, or a model with holes, has no inside, so there is nothing to
add, cut or keep: the operation stops with an error that says which object it
is. A result with nothing left (an Intersect of objects that don't touch)
is an error too, and nothing is created.

### Materials, smoothing and UVs

- Every face keeps its material. A's material slots stay as they are; B's
  material files are added to the result's slot list (a file A already uses
  keeps its slot). The result object's own (default) material is A's.
- When B uses a material file (a `SharedMaterial`), its faces keep that file.
  B's own per-object colour (a `MaterialSpec` that is not a file) cannot be
  carried over: those faces get the result's default material. Give B a
  material file first to keep its look.
- Smoothing groups are kept. UVs are kept and interpolated where a face is
  cut; faces with automatic UVs stay automatic.

### What the result looks like

The result is cleaned so it stays editable, not a triangle soup:

- coincident vertices are welded;
- a vertex lying on another face's edge is put into that edge, so every edge
  is shared by exactly two faces (no cracks, no T-junctions);
- the pieces the operation cut a face into are merged back into one polygon
  when they are on one plane with the same material, smoothing group and UV
  mapping (merged faces may be concave, never with holes); vertices left in
  the middle of a straight edge go away;
- zero-area slivers and zero-thickness walls (where two solids only touch)
  are removed.

Two touching boxes give one box with 6 faces; a cube with a corner cut out has
9 faces (3 whole, 3 L-shaped, 3 walls of the cut).

### For an LLM

`editor.mesh_boolean {a, b, op, keep_originals?, name?}`, with `op` one of
`union`, `subtract`, `intersect` and `keep_originals` true by default (hide
A and B; false deletes them). It returns the new object and its counts:
`{entity, op, faces, vertices, materials, a_faces, b_faces, originals}`.

```json
{"method": "editor.mesh_boolean", "params": {"a": "Wall", "b": "DoorCutter", "op": "subtract"}}
```

### How it works

`editor_runtime::csg::boolean(a, a_to_world, b, b_to_world, op)` (pure code,
also usable from a game): both meshes go into A's local space in f64; concave
and non-planar faces are cut into triangles; then csg.js's BSP algorithm
(split polygons by planes, clip each solid by the other's tree, invert)
with tolerances relative to the meshes' size (1e-5 of their bounding box's
diagonal); then the clean-up above. A mirrored B (negative scale) is handled.
