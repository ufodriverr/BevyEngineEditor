# Terrain

Unity-style terrain: a heightmap you sculpt and paint with brushes in the
Scene view, textured with up to four layers, with a heightfield collider.
It works the same in the editor and in a built game.

- **Create one:** GameObject ▸ 3D Object ▸ Terrain. The new object gets a
  `Terrain` component, a `Collider3d` (its Auto shape is the terrain's
  heightfield) and a flat data file `assets/terrains/<name>.terrain`.
  It is 200 x 200 m with a max height of 60 m and 257 x 257 heights,
  centered on the world origin. For an LLM: `editor.terrain_create`.
- **Sculpt and paint:** select it, and in its Inspector card pick a tool
  (the Edit Terrain button turns the Scene-view brush on and off; Escape
  stops it).
- **Scripts:** `terrain_height(x, z)` / `terrain_normal(x, z)` (see
  [SCRIPTING.md](SCRIPTING.md#globals)).

Like Unity's, a terrain extends from its object's position along +X (width)
and +Z (length). Keep its rotation at zero and its scale at one: the
height queries follow the transform, but the brush spacing and the texture
tiling assume meters.

## The Terrain component — `editor_runtime::terrain::Terrain`

| Field | Default | Meaning |
|-------|---------|---------|
| `data` | "" | The terrain data file, relative to `assets/` (`terrains/Hills.terrain`). Two terrains naming the same file share it (Unity's TerrainData). |
| `size` | [200, 200] | Width (X) and length (Z) in meters. |
| `max_height` | 60 | The height of the highest possible point. Heights are stored as 0..1 of it, so changing it scales every hill. |
| `layers` | [] | Up to four texture layers (below). Without layers the terrain is plain grey. |

The heightmap resolution is a property of the data file; change it in the
card's Settings tool (the data is resampled).

### Terrain layers — `editor_runtime::terrain::TerrainLayer`

| Field | Default | Meaning |
|-------|---------|---------|
| `texture` | "" | The color texture (an image in `assets/`). Empty = mid grey. |
| `normal_map` | "" | An optional tangent-space normal map (OpenGL convention, green up). Set its Texture Type to Normal Map in its Import Settings so it loads linear. |
| `tile_size` | [8, 8] | Meters one repeat of the texture covers along X and Z (Unity's Tile Size). |
| `tile_offset` | [0, 0] | Shift of the texture in meters. |
| `metallic` | 0 | 0 = dielectric, 1 = metal. |
| `smoothness` | 0 | 0 = rough, 1 = mirror. |

Layer 0 covers a new terrain. Painting moves weight from the other layers to
the painted one; each point's four weights always add up to one. Textures
repeat whatever their own wrap mode is (the shader wraps them itself).

## Tools (the Terrain card)

The card above the component's fields has Unity's tool row:

| Tool | Scene view |
|------|-----------|
| **Raise / Lower** | Left-drag raises the ground; Shift+drag lowers it. Full opacity raises a tenth of the max height per second. |
| **Set Height** | Moves the ground towards the Height (meters above the terrain's origin). Ctrl+click picks the height under the cursor. **Flatten All** sets the whole terrain to it. |
| **Smooth** | Softens bumps and edges (each point moves towards the average of its neighbours). |
| **Paint Texture** | Paints the selected layer. Drop image files from the Assets panel on the layer list to add layers (or **+ Add Layer** and set its texture in the fields below); **Remove** takes the selected layer out (the other layers keep their paint). |
| **Settings** | The data file, the heightmap resolution (33 to 1025 per side; changing it resamples the data), and **Generate Hills** (fractal noise). Size, max height and the layers are the component fields below. |

Every brush has **Brush Size** (diameter in meters), **Opacity** and
**Falloff** (0 = soft, fading from the center; 1 = a hard edge). The Scene
view draws the brush as a circle lying on the ground under the cursor (and
an inner ring where the falloff starts). Along a drag the brush is applied
every quarter of its radius; the frame's time is shared among those dabs, so
holding still keeps working and a fast drag leaves a thinner trail, as in
Unity.

**Undo:** each stroke (mouse down to mouse up) is one undo step that keeps
the changed rectangle before and after. Generate, Flatten All and a
resolution change keep the whole data.

**Saving:** the data file is written when a stroke ends (and by every undo
and redo), not when the scene is saved: the file on disk always matches what
the Scene view shows, and Ctrl+S has nothing to add. (Like Unity's
TerrainData asset, terrain edits are not scene edits: they don't mark the
scene modified.)

## For an LLM

| Method | |
|--------|--|
| `editor.terrain_create {name, size, max_height, resolution, position, folder}` | A terrain object and a new flat data file. |
| `editor.terrain_generate {entity, kind: noise\|flat, seed, scale, octaves, height}` | A whole landscape in one call: fractal noise hills up to `height` meters, the largest about `scale` meters across. |
| `editor.terrain_brush {entity, tool, points: [[x, z], ...], radius, strength, height?, layer?, hardness?}` | One stroke: a dab at each world point. `raise` / `lower`: `strength` meters per point at the center; `set_height`: towards `height` (world Y); `smooth`, `paint` (`layer`): `strength` 0..1 per point. |
| `editor.terrain_height {x, z, entity?}` | `{entity, height, normal}` of the ground under a point. |
| `editor.terrain_layers {entity, set?}` | Read or replace the layers (texture paths or `{texture, normal_map, tile_size, tile_offset, metallic, smoothness}`). |

A level in four calls:

```json
{"method": "editor.terrain_create", "params": {"name": "Island", "size": [300, 300], "max_height": 80}}
{"method": "editor.terrain_generate", "params": {"entity": "Island", "kind": "noise", "seed": 7, "height": 40, "scale": 120}}
{"method": "editor.terrain_layers", "params": {"entity": "Island", "set": ["textures/grass.png", {"texture": "textures/rock.png", "tile_size": 6}]}}
{"method": "editor.terrain_brush", "params": {"entity": "Island", "tool": "paint", "layer": 1, "points": [[0, 0], [10, 0], [20, 0]], "radius": 12}}
```

Then place objects on the ground with `editor.terrain_height`.

## The data file (`.terrain`, version 1)

Binary, little endian, no compression:

| Offset | Size | Value |
|--------|------|-------|
| 0 | 4 | magic `BTRN` |
| 4 | 4 | format version, `u32` = 1 |
| 8 | 4 | resolution `n`, `u32`: grid points per side (33, 65, 129, 257, 513 or 1025) |
| 12 | 4 | layer channels, `u32` = 4 |
| 16 | 2·n·n | heights, `u16`, row by row (row = z, column = x): 0 = the terrain's origin, 65535 = its max height |
| 16 + 2·n·n | 4·n·n | splat weights: 4 × `u8` per point (layers 0..3, adding up to about 255), same order |

Point (x, z) sits at `(x / (n - 1) · width, z / (n - 1) · length)` from the
terrain's origin. A 257 x 257 terrain is 387 KB, 513 x 513 is 1.5 MB. The
editor reads newer versions as an error naming the version; older ones will
be converted when there are any.

## How it works

- `editor_runtime::terrain` (in built games too): the component, the data
  (`TerrainStore`: each file loaded once, as `f32` so soft strokes add up),
  the brush math and noise, the chunked mesh, and the queries
  (`height_at`, `normal_at`, `ray_hit`, `sample_world`, `raycast_world`).
- The mesh is built in chunks of 32 x 32 cells: child entities with
  `TerrainChunk` and `EditorOnly` (not in the Hierarchy, not saved; a click
  on one selects the terrain). Nothing runs per frame: an edit sends a
  `TerrainEdited` message (`Region { rect, channels }` or `All`) and only
  the chunks it touched are rebuilt, the splat map's changed texels updated.
- `editor_shaders::terrain`: the splat material (`terrain.wgsl`), one per
  terrain, with Bevy's PBR lighting, shadows and fog.
- `editor_physics`: a `Collider3d` with the Auto shape on a terrain is an
  avian heightfield, rebuilt when a `TerrainEdited` message changes the
  heights.
- The editor (`terrain_ops.rs`, `ui/scene_tools/terrain.rs`): creation,
  strokes, undo, the card and the Scene-view brush.

## Not there yet

- Trees and detail objects (grass): the scatter brush (painting prefabs on
  any surface) covers placing objects on a terrain.
- Holes, neighbouring terrains (stitching edges, Unity's Create Neighbor
  Terrains), stamps and custom brush shapes, terrain LOD.
