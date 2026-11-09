# Controlling the editor from an LLM

The editor can be driven entirely by an LLM such as Claude: inspect the scene, spawn and edit entities, change
components and materials, take screenshots to check the result, play/stop, undo, and save.

```
Claude ──MCP (stdio)──> bevy-editor-mcp ──JSON-RPC over HTTP──> bevy-editor (Bevy Remote Protocol, :15702)
Shell  ──bevy-editor-mcp call / curl ──────────────────────────^
```

- The editor serves the **Bevy Remote Protocol** (BRP): JSON-RPC 2.0 over HTTP POST at `http://127.0.0.1:15702`.
  Besides Bevy's built-in `world.*`, `registry.*`, `schedule.*` and `rpc.discover` methods it adds the `editor.*`
  methods listed below.
- `bevy-editor-mcp` (crate `crates/mcp`) is a **Model Context Protocol** server that turns every `editor.*` method into
  a tool, plus a CLI for shells.
- The API is defined once in `crates/api_spec` (`editor_api_spec::METHODS`: name, help text, params JSON Schema,
  whether it mutates the scene). The MCP tool list and the table below are generated from it.

## 1. Start the editor

```sh
cargo run -p editor_app --release -- --project path/to/my_game   # or: bevy-editor --project <dir>
```

Flags: `--project <dir>` (created if missing; default: the bundled `sample_project`), `--port <n>` (default 15702),
`--no-remote` (disable LLM control), `--background` (the window opens without taking focus, stays behind other
windows and does not restore or save its position: for automated runs while someone uses the PC). Check it answers:

```sh
bevy-editor-mcp call info
```

If the port is already taken (another editor or game listens there), the editor logs a warning at startup and
`editor.info` reports `"port_in_use": true`: requests to that port reach the other process, so start with `--port <n>`.

**Attached mode** (`EditorPlugin::attached()` inside a game): there is no project, so `new_scene`, `open_scene`,
`save_scene`, `list_scenes`, `list_assets`, `build`, `undo` and `redo` return an error saying so. Everything that
inspects or edits the live world works (`scene_tree`, `find`, `entity`, `set_component`, `camera`, ...); on big
worlds use `scene_tree` with `max_entities` (the result has `count`, `total` and `truncated`).

From MCP, the `editor_launch` tool starts the editor (the `bevy-editor` executable next to `bevy-editor-mcp`, else from
`PATH`) if it is not answering, and waits up to 60 s for it. Its stdout/stderr go to
`%TEMP%/bevy-editor-mcp-launch.log`.

## 2. Register the MCP server with Claude Code

Build it:

```sh
cargo build -p editor_mcp            # -> target/debug/bevy-editor-mcp(.exe)
```

The workspace root has a `.mcp.json` that Claude Code picks up when started in this folder:

```json
{
  "mcpServers": {
    "bevy-editor": {
      "command": "C:/Users/ufodr/Desktop/Projects/Rust_Bevy/BevyEngineEditor/target/debug/bevy-editor-mcp.exe",
      "args": []
    }
  }
}
```

Options: `"args": ["--url", "http://127.0.0.1:15800"]` or the `BEVY_EDITOR_URL` environment variable for a different
port. Run `/mcp` in Claude Code to see the server and its tools.

Notes:

- While Claude Code is running the server, Windows locks the `.exe`, so `cargo build` of the workspace cannot replace
  it. Restart the MCP server (`/mcp`) or build it into another target dir / copy it elsewhere and point `.mcp.json`
  there.
- `editor_screenshot` returns the PNG inline. If your client rejects large tool results, pass `inline: false` and open
  the returned file instead (Claude Code: raise `MAX_MCP_OUTPUT_TOKENS`, or Read the PNG).

### MCP tools

- `editor_<name>` for every `editor.<name>` method (for example `editor_spawn`), with the method's help as description
  and its params schema as input schema.
- `editor_screenshot` additionally waits (up to 10 s) until the PNG is fully written and returns it as an `image` item,
  next to a text item with the path.
- `bevy_rpc {method, params}`: raw passthrough to any BRP method (`world.query`, `registry.schema`, ...).
  Changes made this way are not recorded for editor undo.
- `editor_launch {project}`: start the editor if needed, return `editor.info`.

If the editor is not running, every tool returns an error telling the model to call `editor_launch`.

## 3. Without MCP: the CLI and curl

`bevy-editor-mcp call <method> [params]` prints the result JSON (exit code 1 and the message on stderr on error).
The method can be `editor.spawn`, `editor_spawn` or just `spawn`; any BRP method works (`world.query`). Params are JSON
text, `@file.json`, or `-` for stdin (easiest on Windows, where quoting JSON on the command line is painful).
`call screenshot` waits for the file like the MCP tool does.

```sh
bevy-editor-mcp call info
bevy-editor-mcp call spawn '{"kind":"cube","name":"Box","position":[0,0.5,0],"color":"orange"}'
echo '{"entity":"Box","position":[2,0.5,0]}' | bevy-editor-mcp call set_transform -
bevy-editor-mcp tools        # the MCP tool list as JSON
bevy-editor-mcp docs         # the method table below as Markdown
bevy-editor-mcp launch --project sample_project
```

Raw HTTP (on Windows PowerShell use `curl.exe`, not the `curl` alias):

```sh
curl -s http://127.0.0.1:15702 -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"editor.spawn","params":{"kind":"sphere","position":[0,1,0]}}'
# -> {"jsonrpc":"2.0","id":1,"result":{"id":4294967310,"name":"Sphere"}}
# errors: {"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":"no entity named 'Foo'"}}
```

## 4. Conventions and value formats

Editing files directly works too: when the open `.scn.ron` changes on disk the
editor reloads it within half a second as one undoable step ("Reload from disk";
entities keep their ids, so the selection survives). With unsaved edits in the
editor it asks first. Scripts (`.rhai`) and shaders (`.wgsl`) hot-reload the same way.

Parameters of `editor.*` methods:

| What | Format |
|---|---|
| Entity reference | numeric id (Bevy `Entity::to_bits`, a u64, as returned by `spawn`, `find`, `scene_tree`), a name `"Cube"`, or a path `"Parent/Child"`. A prefab instance and its prefab's own root share a name (`"Rock"` > `"Rock"`): the name means the instance; the path `"Rock/Rock"` reaches the root inside. Other same-named objects: the first is used, with a warning (use ids in batches) |
| Vector | `[x, y, z]` (`scale` also accepts one number for uniform scale) |
| Rotation | Euler degrees `[x, y, z]` = (pitch, yaw, roll), applied in YXZ order |
| Color | `"#rrggbb"`, a CSS name (`"red"`, `"skyblue"`), or `[r, g, b]` / `[r, g, b, a]` in 0..1 |
| Paths | assets: relative to the project's `assets/` folder (`models/tree.glb`, `scenes/main.scn.ron`); screenshots: relative to the project folder |

Component values (`editor.entity` output, `editor.set_component` / `add_component` input, `world.*` methods) use
**Bevy's reflect JSON**:

| Type | JSON |
|---|---|
| `Vec3` / `Vec2` | `[x, y, z]` / `[x, y]` |
| `Quat` | `[x, y, z, w]` |
| `Transform` | `{"translation": [0, 1, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}` |
| `Color` | `{"Srgba": {"red": 1.0, "green": 0.5, "blue": 0.0, "alpha": 1.0}}` (also `"LinearRgba"`, ...) |
| Enum | `{"Variant": {...fields}}`, `{"Variant": [tuple fields]}`, or `"Variant"` for unit variants |
| `Entity` | its u64 id |
| `Option<T>` | the value or `null` |

The easiest way to get a value right: read it with `editor.entity` (or a default from `editor.component_types`), change
what you need, and pass back only the changed fields (`set_component` deep-merges by default):

```json
{"entity": "Lamp", "component": "PointLight", "value": {"intensity": 200000, "color": {"Srgba": {"red": 1, "green": 0.8, "blue": 0.6, "alpha": 1}}}}
```

The merge follows the component's reflected type: struct fields merge one by one, an enum keeps its variant and merges
its fields (`{"radius": 0.8}` on `{"Sphere": {"radius": 0.5}}`), or switches variant when you name another one
(`{"Cube": {"size": [1, 2, 1]}}`), `Option` fields accept `null`, and `Color` fields also accept the friendly color
formats above (`"#ff8800"`, `"orange"`, `[1, 0.5, 0]`). With `merge: false` (or when the component is missing) the value
is merged over the type's default, so omitted fields get defaults. An unknown component name fails with close
matches ("Did you mean: PointLight, ..."); an invalid value fails with the expected format (the default value).

Errors are meant to be acted on: they name what is wrong and what to call instead (e.g. a missing scene lists the
scenes that exist, `set_material` on a model root says to edit its mesh children).

Every successful mutating call (marked "yes" below) is one undo step; `editor.batch` is a single step for all its
commands (even if some of them failed). `editor.undo` reverts. Inside a batch each command sees the previous ones'
results immediately (world transforms are computed on the fly, so `reparent`/`look_at` right after a `spawn` work).
Batch results are `{"ok": result}`, `{"error": "command i (method): message"}` or, after a failure without
`continue_on_error`, `{"skipped": ...}` for the commands that were not run.

`set_material` edits the entity's `MaterialSpec` (saved with the scene). Meshes without one (inside glTF models, or game
entities in attached mode) get their `StandardMaterial` edited directly (copied first when shared); that change is
runtime-only and the result says so in `warnings`. A color with alpha below 1 turns `transparent` on unless given.

**Driving the UI itself** (`editor.ui_click`, `ui_drag`, `ui_scroll`, `ui_type`, `ui_key`): synthetic mouse and
keyboard events written into the editor's own input stream (`editor/src/synthetic_input.rs`), so the real cursor never
moves and the window can stay in the background, unfocused. Coordinates are pixels of an
`editor.screenshot region=window` image; `editor.info` gives `scene_view_rect` ([x, y, w, h] of the 3D view in those
pixels). The events play one step per frame (a click is press, then release), so wait until `editor.info`
`ui_input_pending` is 0 before the next screenshot. Separate clicks are spaced so egui does not merge them into a double
or triple click. Scene-view picking and drops follow the synthetic pointer. Use the dedicated methods to edit the
scene; use these to test the UI or to reach something only the UI offers.

`editor.ui_find` lists what is on screen: every visible button, label, text field, checkbox, number, dock tab … with
its text and rect / center (same pixels), built from egui's AccessKit tree and clipped to what is actually visible.
`ui_click` takes `target` (a widget's text) instead of x/y, and `ui_drag` takes texts for `from` / `to`, so most UI
steps need no coordinates at all. Matching is case-insensitive: exact text first (icons in front are ignored, so
"Play" finds "▶ Play"), then prefix, then substring; buttons and other controls rank above text fields, and those
above plain labels. Several equally good matches are an error that lists them; add `role` or `index`. The tree is only
built while the API is in use (each call keeps it on for 30 s), so the first call after a pause may answer "call
again in a moment"; `bevy-editor-mcp` retries that by itself.

The game's own Bevy UI in the Game view is listed too, with role `game_button` (a `Button`, named by the text under
it) or `game_text`, so while playing, `ui_click '{"target": "Settings", "role": "game_button"}'` presses the game's
Settings button and `ui_find '{"role": "game_text"}'` reads its HUD. The Game view shows the game's window scaled
(see GAME_CODE.md), so its rects are where the scaled UI is drawn.

```sh
bevy-editor-mcp call ui_find '{"text": "Play"}'
bevy-editor-mcp call ui_click '{"target": "Console"}'                       # a dock tab
bevy-editor-mcp call ui_click '{"target": "materials", "double": true}'     # open a folder in Assets
bevy-editor-mcp call ui_drag '{"from": "gold.material.ron", "to": "Ball"}'  # drop a material on a Hierarchy row
bevy-editor-mcp call ui_key '{"key": "Z", "modifiers": ["ctrl"]}'           # undo
bevy-editor-mcp call ui_click '{"x": 53, "y": 236}'                         # or plain pixels
```

`editor.pause` is idempotent (it does not toggle). `editor.build` packages the game: it saves the scene and copies
`bevy-player` (built with the workspace), `project.ron` and `assets/` into `<project>/build/<name>/` (a project with
its own Rust code: its own player, built first). To check a package without disturbing whoever sits at the
computer, start it with `--background` (an unfocused window behind the others, no keyboard or cursor lock) and
`--remote <port>` (Bevy's remote API: `world.query`, `world.list_resources`, ...).

**Modeling.** `editor.promesh_create` makes ProBuilder shapes (cube, stairs, arch, door...), `editor.promesh_info`
lists their faces (index, center, normal), `editor.promesh_edit` extrudes / insets / subdivides / connects / welds
them by index and `editor.promesh_set` writes positions and polygons directly; see [MODELING.md](MODELING.md).

**Building a level.** Ask the scene before placing things: `editor.raycast {origin, direction?}` (where is the floor
under x, z? default straight down), `editor.overlap {shape, ...}` (is this spawn point inside a wall?),
`editor.bounds {entity}` (an object's world box with its children). `editor.drop_to_ground {entities}` puts objects
on the surface below (the End key), `editor.place_between {entity, from, to, thickness?, anchor?}` stretches a box
into a beam or ramp, and `editor.spawn` takes `components` (a fighter in one call) and the same `from` / `to`:

```
bevy-editor-mcp call spawn '{"kind": "cube", "name": "Ramp", "from": [0, 0, 12], "to": [0, 2, 4], "thickness": 0.4, "width": 3, "anchor": "top", "components": {"Collider3d": {}}}'
bevy-editor-mcp call raycast '{"origin": [5, 20, 5]}'                       # -> {hit, entity, point, normal, distance, source}
bevy-editor-mcp call drop_to_ground '{"entities": ["Crate 1", "Crate 2"], "align_to_normal": true}'
```

## 5. Methods

<!-- methods:start -->
| Method | Changes scene | Description |
|---|---|---|
| `editor.help` |  | List every editor.* method with its description and whether it changes the scene. |
| `editor.info` |  | Editor status: mode, project dir, open scene path, unsaved changes, play state, current view, selection, editor camera pose and undo/redo depth. While playing, `running_scene` is the scene the game runs (a script's load_scene switches it; Stop returns to the open scene). Call this first to orient yourself. |
| `editor.scene_tree` |  | The scene hierarchy as a nested tree: {entities: [{id, name, components?, children: [...]}], count, total, truncated}. By default only scene entities (what gets saved) are listed; all=true adds engine/editor entities (and the contents of loaded models). |
| `editor.find` |  | Find scene entities by name substring (case-insensitive) and/or by component type. Returns [{id, name, path}]. Without a component, only scene objects (a Transform or a bevy_ui node: what the Hierarchy shows) unless all is true; with one, any entity that has it (e.g. component 'HudRoot' while playing lists the HUD's UI nodes, whose HudRoot.owner is the HUD object). |
| `editor.entity` |  | Everything about one entity: id, name, parent, children and its components as [{type, short, reflected, value}]. value is the component in Bevy reflect JSON, the same format editor.set_component accepts (null if the type is not reflected). An object loaded from a file with components this editor can't make (a game's types, from a scene made in that game's editor) also lists them in missing: [{type, short, reason, note, ron}]; they are kept and saved back unchanged. |
| `editor.spawn` | yes | Spawn a new entity in the scene and select it. Mesh kinds (cube, sphere, plane, cylinder, capsule, cone, torus) get their own StandardMaterial; color sets its base color (or the light color for lights). kind=model loads a glTF scene from path (an .fbx loads the GLB it is imported to). environment adds sky/ambient lighting. kind=sprite is a 2D SpriteRenderer (path = its image, color = its tint, size in world units; drawn by 2D cameras), camera_2d a 2D game camera. kind=prefab places an instance of the prefab file at path (its overrides are tracked; see editor.prefab_overrides). UI kinds (GameObject ▸ UI) make ready-made UI objects: ui_canvas, ui_panel, ui_image, ui_text, ui_button, ui_toggle, ui_slider, ui_input_field, ui_scroll_view, ui_dropdown; they go under parent when it is a canvas or inside one, else under the first canvas (one is made when there is none). components ({ComponentName: value}, short names or type paths, values as editor.set_component takes them) are added or set in the same undo step, so one call makes a whole object (a fighter: controller, brain, collider...). from and to (points or objects) stretch the new object between them like editor.place_between (with thickness, width, anchor). When a component or the placement fails, the new object is removed again and the call fails. Returns {id, name} (plus components and placed when given). |
| `editor.delete` | yes | Delete entities together with all their children. Pass entity or entities. Returns {deleted: count}. |
| `editor.create_prefab` | yes | Save an entity and its children as a prefab file (path, or assets/prefabs/<Name>.scn.ron with a unique name) and replace it with an instance of that prefab, like dragging it into Unity's Project window. Undoable. Returns {path, instance: {id, name}}. Place more copies with editor.spawn kind=prefab path=<path>. |
| `editor.unpack_prefab` | yes | Turn a prefab instance into ordinary objects of the scene, saved with it (later prefab changes no longer reach them). The prefab's root object takes the instance's place, name and transform, so the id changes. Undoable. Returns {unpacked: {id, name}}. |
| `editor.prefab_overrides` |  | A prefab instance's overrides, like Unity's: changes made to the objects inside the instance (any edit: set_component, set_transform, set_material, the Inspector, the gizmo) are saved with the scene as overrides and re-applied whenever the prefab spawns. Objects added under the instance's objects (spawn with a parent inside it) and deleted prefab objects are overrides too. action=list (default) returns {instance, prefab, overrides: [{object, component, removed}], added_objects: [{entity, under}], removed_objects: [path]} (object / under = path below the instance, e.g. 'Lamp/Bulb'); revert drops them (back to the prefab: added objects go, deleted ones return); apply writes the instance, added objects included, into the prefab file so every instance gets the changes (prefabs with one root object). Revert and apply are undoable. Model instances (a GltfModel object, like Unity's model prefab instance) work the same way: renaming a node, moving it, hiding it, adding or removing components on it are overrides saved with the model object (paths start below the model, e.g. 'Armature/Hips'; the result's 'model' is its file); apply is not available for models. revert with 'component' (and 'object', or a part as 'entity') reverts just that component of that part. |
| `editor.duplicate` | yes | Duplicate entities including their children and components; the copies get the same parent and become the selection. Pass entity or entities. Returns {ids: [new ids]}. |
| `editor.rename` | yes | Rename an entity (sets its Name component). |
| `editor.reparent` | yes | Move an entity under a new parent (null = scene root), optionally at a sibling index. The world transform is kept, so the entity does not jump. |
| `editor.set_transform` | yes | Set an entity's local transform (relative to its parent). Any of position, rotation (Euler degrees, YXZ), scale; look_at turns it to face a point or entity. relative=true adds position/rotation to the current values and multiplies scale. Returns the new {position, rotation, scale}. |
| `editor.set_component` | yes | Set a component's value on an entity (inserted if missing). component is a short name ('PointLight') or full type path; value is Bevy reflect JSON. With merge=true (default) value is deep-merged into the current (or default) value, so you can pass only the fields to change, e.g. {"intensity": 2000}. Use editor.entity to see current values and formats. |
| `editor.add_component` | yes | Add a component to an entity. Without value it gets its default; a given value is merged over the default. Fails if the type is not a reflected component (see editor.component_types). |
| `editor.remove_component` | yes | Remove a component from an entity. |
| `editor.set_material` | yes | Edit the StandardMaterial of a mesh entity. Only the given properties change. If the material is shared with other entities (including a .material.ron file) it is copied first, so only this entity changes. Pass asset to use a shared material file instead: every object using that file changes when the file does. |
| `editor.edit_material_file` |  | Change a shared material file (*.material.ron, like Unity's .mat): every object using it updates. Only the given properties change. The file is written at once and the change is one undo step (editor.undo writes the old file back). Returns {path, material, objects_using_it}. To change one object only, use editor.set_material. |
| `editor.component_types` |  | Component types that can be added: [{name, type_path, category, default}] where default is the default value in reflect JSON (a template for set_component). By default only scene-friendly components; all=true lists every reflected component. |
| `editor.terrain_create` | yes | Create a terrain (GameObject > 3D Object > Terrain): an object with a Terrain component, a Collider3d (its Auto shape is the terrain's heightfield) and a new flat data file assets/<folder>/<name>.terrain with the heights and painted texture weights. The terrain spans size meters from its position along +X and +Z (default position: centered on the world origin). Shape it with editor.terrain_generate and editor.terrain_brush, texture it with editor.terrain_layers. Returns {id, name, data, size, max_height, resolution, position}. |
| `editor.terrain_brush` | yes | One brush stroke on a terrain (one undo step; the data file is saved): a dab of the tool at each point, in order. raise / lower: strength = meters added or removed at the brush center per point (default 1). set_height: moves the ground towards height (world Y) by strength 0..1 per point (default 1 = all the way). smooth: strength 0..1 per point (default 0.5). paint: moves the weights towards layer (an index into the terrain's layers) by strength 0..1 (default 1). The brush fades from its center (hardness 0 = soft, 1 = hard edge). For a line, pass points about radius / 2 apart. Returns {entity, dabs, changed (grid rectangle or null), height_range: [lowest, highest] world Y}. |
| `editor.terrain_generate` | yes | Shape a whole terrain in one call (one undo step; the data file is saved). kind=noise: rolling hills from fractal noise up to height meters (default half the max height), the largest hills about scale meters across (default a quarter of the terrain), octaves layers of detail (default 5; more = rougher), seed picks the landscape. kind=flat: every point at height meters above the terrain's origin. Refine afterwards with editor.terrain_brush. Returns {entity, kind, height_range}. |
| `editor.terrain_height` |  | The terrain surface under a world point: {entity, height (world Y), normal}. Without entity: the highest terrain at (x, z). Put objects on the ground with it (position y = height). Fails when no terrain is under the point. |
| `editor.terrain_layers` | yes | A terrain's texture layers (Unity's Terrain Layers: up to 4, blended by the painted weights; layer 0 covers a new terrain). Without set it returns them; set replaces the list, each layer a texture path or {texture, normal_map, tile_size (meters per repeat: a number or [x, z], default 8), tile_offset, metallic, smoothness}. Paint them with editor.terrain_brush tool=paint. Returns {entity, layers}. |
| `editor.promesh_create` | yes | Create a ProBuilder shape object (GameObject > ProBuilder > New Shape): an editable polygon mesh (ProMesh) plus the ProShape it came from, whose parameters stay editable (Inspector, or editor.set_component on ProShape) until the mesh is edited. Shapes: cube, plane, cylinder, cone, sphere (an icosphere), torus, stairs, curved_stairs, arch, pipe, prism, door. params overrides the defaults by name (cube: size; plane: size [w, d], subdivisions [x, z]; cylinder: radius, height, sides, height_segments, smooth; cone: radius, height, sides, smooth; sphere: radius, subdivisions 0-5, smooth; torus: major_radius, minor_radius, rows, columns, smooth; stairs: size [w, h, d], steps; curved_stairs: inner_radius, width, height, angle_degrees, steps; arch: radius, thickness, depth, angle_degrees, segments; pipe: radius, thickness, height, sides, smooth; prism: size; door: size [w, h, thickness], opening [w, h]); one number for a vector sets all its components. Shapes are centered on their bounds; without position the object sits on the ground in front of the Scene camera. Returns {id, name, vertices, faces, closed, shape, params, position}. |
| `editor.promesh_info` |  | A ProBuilder mesh (ProMesh) in numbers: vertex, face, edge and triangle counts, closed (watertight), volume (when closed), local bounds, material slots, the shape it was made from (null once edited), editing (the Scene view's Edit Mesh tool is on it), and face_list: each face's index, vertices (position indices, counter-clockwise seen from outside), center, normal, material slot and smoothing group, in local space. positions=true adds the vertex positions. Face and position indices are what editor.promesh_edit takes. |
| `editor.promesh_edit` | yes | Edit a ProBuilder mesh like ProBuilder's element tools (one undo step). op: extrude (faces move out by amount along their normals, default 0.5, with walls to where they were; given only edges, open border edges grow new faces), inset (each face gets a smaller copy amount inside it, default 0.1), delete (faces), flip (the faces' normals), subdivide (faces into quads around their centers), detach (faces to a new object), set_material (faces get material slot `slot`), set_smoothing (faces get smoothing group `group`; 0 = hard edges), connect (edges: new edges join the midpoints of two or more selected edges of a face), collapse (vertices merge into one at their center), weld (vertices closer than amount, default 0.01, merge; no vertices = all), move (faces / edges / vertices move by offset, local space). Faces are indices from editor.promesh_info, edges are [a, b] position index pairs, vertices are position indices. Editing bakes the shape (removes ProShape). Returns {id, name, vertices, faces, closed, op, selected (the elements selected afterwards, e.g. the extruded faces), new_object (detach)}. |
| `editor.promesh_set` | yes | Write a ProBuilder mesh's raw data, to model directly: positions [[x, y, z], ...] in the object's local space and faces as lists of position indices, counter-clockwise seen from outside (any number of corners, concave allowed, no holes), or {indices, material, smoothing_group, uvs}. materials lists material files by slot (slot 0 empty = the object's own material). Without entity a new object is made (name, position). Replaces a primitive or a ProShape on the object. Returns {id, name, vertices, faces, closed}. |
| `editor.probuilderize` | yes | Unity's ProBuilderize: turn an object's mesh (a primitive such as cube or sphere, a mesh file, or all meshes of a model) into an editable ProBuilder mesh. Positions are welded, coplanar triangles become polygons, smooth normals become smoothing groups and UVs are kept; the object keeps its material. Returns {id, name, vertices, faces, closed}. |
| `editor.promesh_export` |  | Export a ProBuilder mesh to a .glb file in the assets folder (the Inspector's Export to GLB): one primitive per material, with the object's material and the slot materials' colors (textures are not embedded). Returns {path, bytes}. |
| `editor.promesh_selection` |  | The Scene view's ProBuilder element tool (Edit Mesh): entity turns it on for that object (and selects it), edit=false turns it off; mode picks vertex, edge or face; faces / edges / vertices set the element selection (the tool's move / rotate / scale gizmo sits at its center). Returns {editing, mode, selected, pivot_screen, amounts}: pivot_screen is the selection's center in screenshot pixels as of the last frame the tool drew (drag the gizmo there with editor.ui_drag; Shift held extrudes), null when nothing is selected. |
| `editor.select` |  | Set the editor selection (what the inspector and gizmo show). An empty array clears it. |
| `editor.focus` |  | Frame an entity (default: the current selection) in the editor camera, like pressing F in the viewport. |
| `editor.align_with_view` | yes | Unity's GameObject > Align With View (Ctrl+Shift+F): put objects at the Scene view camera's position and rotation (their scale stays; a child keeps its parent). mode 'move' is Move To View (Ctrl+Alt+F): only to the point the Scene view looks at, rotation kept. In the 2D Scene view objects keep their z. Returns {placed, objects: [{entity, name, position, rotation}]} (world space, rotation in degrees). |
| `editor.camera` |  | Move the editor (scene view) camera and return its pose {position, pivot, distance, yaw, pitch, two_d, center_2d, height_2d}. In 3D it orbits a pivot: set position+look_at, or pivot/distance/yaw/pitch. two_d switches the Scene view to 2D (orthographic, looking down -Z, for sprites), where center and height (world units shown top to bottom) place it and look_at centres it; the 3D-only parameters (position, pivot, distance, yaw, pitch, view, ortho) switch back to 3D. view looks at the pivot from one side like the orientation gizmo's arms (top, right, front... ; free = perspective from above and aside); ortho is Unity's Iso (orthographic 3D). Call with no params to read it. |
| `editor.screenshot` |  | Save a PNG screenshot of the 3D viewport (or the whole editor window). Returns {path, pending: true}; the file is written 1-3 frames later. Through MCP the image is waited for and returned inline. |
| `editor.ui_find` |  | List the widgets visible in the editor UI: buttons, labels, text fields, checkboxes, numbers, combo boxes ... with their text and where they are (rect [x, y, w, h] and center [x, y] in pixels of an editor.screenshot region=window image), plus value, placeholder, checked and enabled=false where they apply. Filter by text (case-insensitive; exact matches first, then prefix, then substring) and role. Use it to find what to click instead of reading pixels off a screenshot; editor.ui_click / ui_drag also take a widget's text directly. The game's own Bevy UI in the Game view is listed too: role game_button (a Button, named by the text under it) and game_text, so a game's menus can be played by their text. The tree is only built while the API is in use: right after a quiet period the first call may ask to be repeated. |
| `editor.ui_click` |  | Click in the editor UI like a user: synthetic input (the real mouse never moves; works with the window in the background). x/y are pixels of an editor.screenshot region=window image. Returns {queued_frames, pending_frames}: the events play over the next frames (one press or release per frame); wait until editor.info ui_input_pending is 0 before the next screenshot. Prefer the dedicated editor.* methods; use this to test the UI itself. While playing, a click on the Game view reaches the game too: its bevy_ui buttons (Interaction), Bevy picking and mouse input, as a real click would. |
| `editor.ui_hover` |  | Rest the pointer over a point or widget of the editor UI for some frames, without pressing a button (synthetic input, like editor.ui_click), with modifier keys held meanwhile: tooltips, hover cards, and Ctrl+hover in the Code tab (underline + definition card). Take the screenshot while it is still pending (editor.info ui_input_pending > 0) to see what shows while the keys are held. |
| `editor.ui_drag` |  | Drag in the editor UI (synthetic input, like editor.ui_click): press at `from`, move to `to` over `steps` frames, release. Use it for sliders, dock tabs, drag-and-drop (an asset onto a field or the Scene view, a Hierarchy row onto another) and the Scene view's rectangle selection. |
| `editor.ui_scroll` |  | Scroll the mouse wheel over a point of the editor UI (synthetic input): lists, the Code tab, the Scene view (zoom). |
| `editor.ui_type` |  | Type text into the focused editor field (synthetic key presses; click the field with editor.ui_click first). '\n' presses Enter, '\t' Tab. Up to 2000 characters. |
| `editor.ui_key` |  | Press one key in the editor (synthetic input), optionally with modifiers: shortcuts like ctrl+Z, Delete, F (frame selection), W/E/R (tools), F2 (rename what is selected in the Hierarchy or the Assets panel, whichever was clicked last), Escape, Enter, arrow keys, F1-F12. While a text field has keyboard focus (editor.info ui_text_focus) keys go to it, Ctrl+Z included; press Escape first to leave it. While playing, the game sees the key too when it has the Game view focus (editor.info game_focus: Play gives it, Escape or a click outside the game takes it back, a click on the game returns it); hold_frames keeps it down that many frames, e.g. W with hold_frames 60 walks for about a second (with modifiers ['shift'] it sprints). |
| `editor.new_scene` | yes | Close the current scene and start an empty one. Unsaved changes are lost: check editor.info unsaved_changes and editor.save_scene first. |
| `editor.open_scene` | yes | Open a scene file (.scn.ron). Unsaved changes in the current scene are lost. |
| `editor.save_scene` |  | Save the scene. Without path it saves to the current file; with path it saves as a new file (relative to assets/, .scn.ron added) and makes that the current file. Not allowed during Play mode. Returns {path}. |
| `editor.list_scenes` |  | List the .scn.ron scene files in the project's assets/ folder (paths relative to assets/). |
| `editor.project_settings` |  | The project's settings (project.ron, Edit > Project Settings): name, startup_scene (opened by the built game and by the editor on start), window_width / window_height (the game's window: the Game view shows the game at this size), transparent_window and vsync (built game only), source_dirs (more code folders indexed with the project), and Unity's Project Settings sections: physics {gravity: [x, y, z] m/s², layers: collision layer names, ignored_pairs: [[a, b]] layer pairs that don't collide}, time {fixed_timestep: seconds per physics / FixedUpdate step, time_scale: game speed while playing, target_frame_rate: regular frames a second while playing (0 = no limit), maximum_delta: the longest a frame counts as, seconds}, audio {volume: 0..1}, quality {shadow_resolution, shadow_distance, shadow_cascades, soft_shadows} (Unity's Quality page), input {actions: [{name, kind: Button\|Axis\|Vector2, bindings: [{"Key": "Space"}, {"MouseButton": "Left"}, {"GamepadButton": "South"}, {"GamepadAxis": "LeftStickX"}, {"Axis1d": {negative, positive}}, {"Composite2d": {up, down, left, right}}, {"GamepadStick": "Left"}, "MouseDelta", "MouseScroll", {"MouseWheel": "Down"} (one way of the wheel as a button: Up, Down, Left, Right)], interactions (optional; Unity's Interactions on the action, in order): [{"Press": {press_point, behavior: PressOnly\|ReleaseOnly\|PressAndRelease}}, {"Hold": {duration, press_point}}, {"Tap": {duration, press_point}}, {"SlowTap": {duration, press_point}}, {"MultiTap": {tap_count, tap_time, tap_delay, press_point, hold_last_tap}}] (seconds; a missing parameter takes Unity's default), binding_interactions (optional; on one binding instead of the action's): [{binding: index, interactions: [...]}]}], dead_zone} (Unity's input actions: scripts read them with action_pressed / action_vector / action_performed, game code with Res<InputActions>; keys are Bevy KeyCode names). Also returns the file path and the scenes to pick from. |
| `editor.set_project_settings` |  | Change project settings (only the ones passed) and save project.ron; the editor uses them at once (the Game view's size, the window title, the code index, gravity, the fixed timestep, the time scale while playing, the volume). A section changes only what it names, e.g. {"time": {"time_scale": 0.5}}. Checked first: the startup scene must exist in assets/, the size be 16..16384, source folders exist, gravity within ±1000, fixed_timestep 0.001..0.5, time_scale 0..100, target_frame_rate 0..1000, maximum_delta 0.01..10, volume 0..1. Returns {changed, settings, notes}. |
| `editor.input_actions` |  | The project's input actions (Project Settings > Input; Unity's Input System) with their bindings and what each reads now: {actions: [{name, kind, bindings, interactions, binding_interactions, pressed, value: [x, y], phase: Waiting\|Started\|Performed, performed_by (the interaction that performed this frame, or null), history: {started, performed, canceled, last_performed_by} (counts so far: check a Tap, Hold or Multi Tap without catching its frame), directions: [the directions of a Vector2 or Axis held now: Up, Down, Left, Right]}], dead_zone, overrides (the player's rebound controls while playing: [{path: {action, index, part}, binding}]), rebinding (the binding a script's start_rebind waits a press for, or null), devices (what the keyboard, mouse and each gamepad report this frame, as Window > Input Debugger shows: {keyboard: [keys held], mouse: {buttons, cursor, motion, scroll}, gamepads: [{name, left_stick, right_stick, dpad, left_trigger, right_trigger, buttons}]}), playing, game_focus}. Values move while playing with the Game view focus: press keys with editor.ui_key (hold_frames) and read them here to check a game's controls without a screenshot. |
| `editor.list_assets` |  | List files and folders in the project's assets/ folder (or a subfolder) with their kind (model, texture, scene, material, audio, script, shader, ...). Paths are relative to assets/, ready for spawn kind=model or set_material texture. |
| `editor.inspect_asset` |  | Show a file of the assets/ folder in the Inspector, as a click on it in the Assets panel does (clears the object selection and brings the Inspector to front). A model (.fbx, .glb, .gltf) shows its Import Settings (tabs Model, Rig, Animation, Materials) and the live preview pane; click the tabs and clips with editor.ui_click, drag a model from the Assets panel onto the preview with editor.ui_drag, and read the preview with editor.preview_state. Returns {inspected, model}. |
| `editor.create_asset` |  | Create a data asset file (Unity's ScriptableObject): a value of a game's own Rust type (registered with app.register_data_asset::<T>()) saved at path (relative to assets/; '.asset.ron' is added when missing). type is the type's short name or full path (editor.data_asset without a path lists the types and their defaults); value (reflect JSON, as editor.set_component takes) is merged into the type's default. Components point at the file with a DataRef<T> field: set it with editor.set_component, e.g. value {"tuning": {"path": "data/arena_tuning.asset.ron"}}. Fails when the file exists. Returns {path, type, value}. |
| `editor.data_asset` |  | Read or change a data asset file (*.asset.ron, Unity's ScriptableObject). With path: {path, type, value (reflect JSON), notes (fields the file lacked or no longer has)}. With value too: it is merged into the file's value (as editor.set_component merges), the file is written at once and every component pointing at it gets the new values, also while playing (a file edit, not an undo step). Without path: {types: [{name, type_path, default}]}, the data asset types this editor knows (a game registers its own with app.register_data_asset::<T>()). |
| `editor.preview_state` |  | What the Inspector's model preview shows: {shown (rendering this frame), inspected (the model file the Inspector shows), model (the model in the preview: the inspected one or one dropped on the clip preview), ready, error, size, orbit: {yaw, pitch, zoom}, clip: null or {name, source_model, retargeted, bound, time, duration, playing, speed, looped, fps, readout (Unity's "0:12 (50.0%) Frame 12")}}. A clip plays while the Animation tab has one picked. |
| `editor.play` |  | Enter Play mode (run the game's systems on a copy of the scene) or resume when paused. Scene edits made during play are discarded by editor.stop. |
| `editor.pause` |  | Pause Play mode (time stops; use editor.step to advance frame by frame). |
| `editor.stop` |  | Leave Play mode and restore the scene as it was before editor.play. |
| `editor.step` |  | While paused in Play mode, advance the simulation by one frame. |
| `editor.undo` |  | Undo the last scene change (each mutating editor.* call, or a whole editor.batch, is one step). |
| `editor.redo` |  | Redo the last undone change. |
| `editor.logs` |  | Recent log lines from the editor and game: [{seq, level, target, message}] plus next_seq. Pass since = the previous next_seq to get only new lines. Check after play or when something fails. |
| `editor.systems` |  | List schedules and their systems (game systems by default). Useful to check that game code is registered and running. |
| `editor.resources` |  | List resources (game resources by default) and optionally their values in reflect JSON. Change one with the built-in world.mutate_resources through bevy_rpc. |
| `editor.set_view` |  | Switch the main view between the Scene view (editor camera, gizmos) and the Game view (the game's own camera, as the player sees it). aspect sets the Game view size like Unity's aspect menu; the game camera renders letterboxed into it and screenshot (region viewport) captures exactly that image. Returns {view, aspect}. |
| `editor.profiler` |  | Frame profiler: FPS, average / worst-1% / max frame time, main-world CPU time per schedule phase (First, PreUpdate, Update, PostUpdate, Last...) and the time spent waiting between frames (render world, GPU, vsync), GPU/CPU time per render pass, the 25 most expensive systems (systems: [{system, avg_ms, peak_ms, runs}], see systems_note; the first call switches per-system timing on for 10 s, so call twice), the editor UI's own cost and its split by panel (editor_ui_parts: [{part, ms}], e.g. Hierarchy, Inspector, 'Menu bar, toolbar', 'Status bar', Dialogs, Actions), the Rhai scripts' split while playing (scripts: {snapshot_ms, run_ms, apply_ms, snapshot_entities, scripted_entities}), the shadow-casting lights and the shadow maps they render per frame (shadows: {point_lights, spot_lights, directional_lights, shadow_maps}; a point light renders 6), window_focused (an unfocused editor normally runs at ~20 FPS; while timing is on it runs at full speed, so wait ~3 s after the first call before trusting fps), world/asset counts and the undo history's size (undo_history: {steps, bytes}). Use it to find what makes a game or the editor slow. |
| `editor.save_preset` | yes | Save a component's values as a preset (Unity's Presets): assets/presets/<Component>.preset.ron, or path. The file is untyped reflect RON naming its component. Returns {path, component}. |
| `editor.apply_preset` | yes | Apply a preset file to objects that have its component: their values become the preset's (one undo step; nothing links back to the file). Returns {applied, component}. |
| `editor.player_prefs` | yes | The editor's player prefs (Unity's PlayerPrefs; <project>/.editor/player_prefs.ron, apart from a built game's, which live in the user's data folder): what scripts keep with prefs_set, and the player's rebound controls under input.binding_overrides. Returns {file, values, unsaved}; clear=true empties them (Edit > Clear All PlayerPrefs). |
| `editor.physics_debug` |  | The Physics Debugger (Window > Physics Debugger, Unity's Physics Debugger): what the Scene view draws (settings: show_colliders and its filters show_static / show_dynamic / show_kinematic / show_triggers / show_sleeping, show_contacts for contact points and normals while playing), the simulation's size (stats: dynamic / kinematic / static / sleeping bodies, colliders, triggers, pairs with overlapping bounds, touching pairs, contact points, joints; zero while editing) and, with entity, that body's state (body: kind, mass, center_of_mass, linear_velocity, speed, angular_velocity, sleeping, colliders, contacts: [{other, points, impulse, penetration}] hardest push first; null when it has no simulated body). |
| `editor.navmesh_bake` | yes | Bake the NavMesh of a NavMeshSurface (Unity's AI Navigation Bake), or of every surface when entity is omitted, and save it to the surface's data file (default <scene folder>/<scene>.navmesh in assets/; built games load it). The surface's settings (agent_radius, agent_height, max_slope, step_height, cell_size, cell_height, min_region_area, collect All/Children, use_geometry RenderMeshes/PhysicsColliders, include_layers) are its component fields (editor.set_component NavMeshSurface). Objects with a non-Static RigidBody3d, a CharacterController3d or a NavMeshAgent are left out; a NavMeshModifier ignores an object or makes it not walkable. Make a surface with editor.spawn {kind: 'navmesh_surface'} (GameObject > AI > NavMesh Surface). Edit mode only. Returns {baked: [{entity, file, polygons, vertices, regions, walkable_cells, area, triangles, objects, moving_left_out, meshes_loading, grid, milliseconds}]}. |
| `editor.navmesh_path` |  | A path along the loaded NavMesh (Unity's NavMesh.CalculatePath): A* over its polygons, then the straightest line through them. from / to are points or objects (their position); each end snaps to the nearest point on the mesh. Returns {found, path: [[x, y, z]...] corners from start to end, corners, length, from_on_mesh, to_on_mesh} (found false and an empty path when the end can't be reached). |
| `editor.navmesh_info` |  | The scene's NavMeshSurfaces and their baked meshes (file, loaded, polygons, vertices, regions, area, bounds, settings, state: baking / baked / {failed}), the NavMeshAgents (status Idle / Pending / Following / Arrived / Unreachable, destination, remaining_distance, has_path, stopped, path; live while playing) and Window > AI > Show NavMesh (show: true draws every baked mesh in the Scene view, else only the selected surface's). With point: whether it is on the mesh and the nearest point on it. |
| `editor.raycast` |  | What a ray hits in the scene (Unity's Physics.Raycast, for placing things: where is the floor under x, z?). Colliders (Collider3d, character controllers; in Edit mode built from their components, in Play the live ones) and, with meshes (default true), the render meshes of objects without a collider (their layer counts as Default). Respects the project's layers: by default every layer but Ignore Raycast; triggers are passed through unless include_triggers. exclude passes through objects and everything below them. Returns {hit, entity {id, name}, body (its rigid body or null), point, normal, distance, source: collider or mesh}, or {hit: false}. An object moved in the same editor.batch is seen by its collider at once, by its mesh from the next frame. |
| `editor.overlap` |  | What is inside a shape (Unity's Physics.OverlapSphere / OverlapBox / OverlapCapsule): is this spawn point inside a wall, does this crate touch the ramp? shape sphere (center, radius), box (center, half_extents or size, rotation in Euler degrees) or capsule (point1, point2: its end spheres' centers, radius). Colliders are tested exactly; with meshes (default true) objects without a collider count when their mesh bounds touch the shape's bounds. Layers, include_triggers (default false) and exclude as editor.raycast. Returns {count, entities: [{id, name, by: collider or bounds}]}. |
| `editor.bounds` |  | An object's world-space bounding box with everything below it (Unity's Renderer.bounds and Collider.bounds together): {min, max, center, size, renderers {min, max, count} or null, colliders {min, max, count} or null}; {empty: true, position} when it has no mesh or collider. Worked out from the transforms as they are now (a move in the same editor.batch counts). |
| `editor.drop_to_ground` | yes | Move objects down (or up, when sunk in) onto the surface below them, like the Scene view's End key (Move To Ground in the Ctrl+K command list): the bottom of each object's bounds lands on the highest collider or mesh under its footprint; it passes through itself, its children and triggers. align_to_normal also tilts it so its up follows the surface (a crate on a ramp). Default: the selected objects. One undo step. Returns {moved, objects: [{entity, from, to, moved, ground, point, normal} or {..., reason}]}; it fails when nothing could move. |
| `editor.place_between` | yes | Stretch an object between two points (beams, ramps, rails, bridges): its forward (-Z) runs from from to to, its up stays as close to world up as the slope allows, and its Z scale makes it exactly as long (from its mesh's own size, so a 1 m cube gets scale.z = the distance). thickness / width set its size along its up / across in world units. anchor center puts its middle on the line, top its top face (walk up a ramp from from to to). Works for children too. Returns {entity, position, rotation, scale, length} (world space). editor.spawn takes the same from / to. |
| `editor.show_tab` |  | Open (or bring to front) an editor panel, e.g. before a window screenshot: the Profiler (frame timings per schedule, editor UI cost, entity and asset counts), the Code tab, the Systems list, the Console. |
| `editor.open_animator` |  | Open the Animator window (Unity's Animator: an Animator Controller as a node graph) on a controller file or on an object's Animator, and bring it to front. While an object with an Animator is selected the window shows that one's controller instead. Returns {controller, object}; the graph is drawn from the next frame (read it with editor.animator_graph). |
| `editor.animator_graph` |  | The Animator window's graph as drawn last, in pixels of an editor.screenshot region=window image (for editor.ui_click / ui_drag / ui_scroll): {controller, object, visible, canvas, zoom, nodes: [{kind: state\|entry\|any_state\|exit, name, clip (its Motion: a reference 'model path#clip name', or an older plain name of the object's own clip), clip_label, default, selected, current, rect [x, y, w, h], center [x, y], position (graph units), saved_position}], transitions: [{from, to, transitions (indices in the file), count, selected, in_progress, point (click here to select it), start, end, self_loop}], selection, gesture (idle\|drag\|box_select\|make_transition), renaming, default_state, parameters {name: {type, value}} (live values while its Animator runs), live {state, state_time, crossfading, transition} or null, problems}. Drive it like a user: click a node or a transition point to select it (the Inspector shows it), right-click a node (button right) for Make Transition / Set as Layer Default State / Rename / Delete then click the menu item by text, right-click empty canvas for Create State (Empty, or From Clip... which opens the clip picker), ui_drag a clip row (or a model) from the Assets panel onto the canvas to make a state that plays it, drag a node center to move it, middle-drag to pan, ui_scroll over it to zoom, ui_key Delete / F2 / Escape. |
| `editor.clip_choices` |  | The animation clip picker's list (the round button of a clip field: an Animator state's Motion, ModelAnimation.clip), in order: the clips of the models the clip plays on first (an object's own model, or the models of the objects using a controller), then every other model file in the project by path (clips-only files such as run.anim.glb too). Returns {own_models, groups: [{model, file, own, imported, clips: [{name, label, reference}]}], references (every pickable reference in list order), controller, states: [{state, motion: {clip, text (as the field shows it), warning, fix}}] for the controller, model_animation (the object's ModelAnimation clip, the same way) or null}. A warning's fix is the reference the field's Fix button sets. Drive the picker itself with editor.ui_click on the field's button, then the clip row (double: true) or ui_key Enter. |
| `editor.set_state_motion` |  | Set an Animator state's Motion (its clip) in a controller file, one undo step, as picking or dropping a clip on the field does. A clip is stored as a reference 'model path#clip name', e.g. 'models/creature_wolf_corrupted.fbx#WolfCorrupted_Rig\|idle': it plays on any model, retargeted when the object shows another model. Give clip as a full reference, or the clip's name with model; or fix: true to apply the field's suggested fix (a plain clip name the objects' models lack becomes the reference to the one model that has it). Returns {controller, state, motion: {clip, text, warning, fix}}. |
| `editor.ui_layout` |  | Where the game's UI is on screen: every laid-out UI object (GameObject > UI objects, and with all=true a game's own code-built bevy_ui nodes) back to front, as {id, name, rect: [x, y, w, h] in the game's pixels from its top-left, window_rect: the same in pixels of a window screenshot while the Game view shows (else null; editor.ui_click takes these), visible, stack, navigable: keys / a gamepad can move to it}, and focus: the control keys and a gamepad act on ({id, name, shown: its outline shows}, or null). Show the Game view first (editor.set_view {view: game}) to click UI. |
| `editor.move_asset` | yes | Move or rename a file or folder in assets/ (like dragging it in Unity's Project window) and update what refers to it by path: scene and prefab files, materials, project.ron's startup scene and the open scene's objects. Code that names the old path is listed, not changed. Returns {from, to, rewritten, objects, startup_scene, mentioned_in_code}. |
| `editor.asset_uses` |  | Where a file or folder in assets/ is used: scene, prefab and material files that store its path (used_by) and scripts or shaders whose code names it (named_in_code). |
| `editor.delete_asset` | yes | Delete a file or folder in assets/: it is moved to <project>/.editor/deleted/<time>/, from where it can be put back. Not the open scene. Returns {moved_to, was_used_by, named_in_code}: those now show it as Missing. |
| `editor.select_assets` |  | Select files and folders in the Assets panel, as Ctrl+clicks there would (Unity's Project window multi-selection): the last one is the active one the Inspector shows (a folder shows nothing), the panel comes to front and Delete / F2 / Ctrl+D act on it. Dragging one of them onto a folder then moves them all, Delete deletes them all after one confirmation. Without paths it only reports. Returns {selected (active last), active, sub_asset: the selected model part or null}. |
| `editor.assets_rows` |  | The Assets panel's listing as last drawn: {folder, grid, selected, active, sub_asset, rows: [{kind (folder, file, model, sub_asset), path (a part's model), selected, expanded (models), rect: [x, y, w, h] in window screenshot pixels, arrow_rect (a model's open/close arrow), sub_asset: {model, kind, name, clip_ref}, visible}]}. Click or drag rows with editor.ui_click / editor.ui_drag at these rects (with modifiers ['ctrl'] or ['shift'] to multi-select). |
| `editor.expand_model` |  | Show (or hide) a model's parts under its row in the Assets panel's list view, like the arrow on a model in Unity's Project window: its materials, meshes, skeleton root and every clip, each a row that can be clicked (shows the model), dragged (a clip onto a clip field) or duplicated into a file of its own. Shows the model's folder. Returns {path, expanded, sub_assets: [{model, kind, name, clip_ref}], list_view (false: the panel shows tiles, where parts are not listed)}. |
| `editor.import_files` |  | Import files or folders from anywhere on disk into assets/, like dropping them from the file manager onto a folder of Unity's Project window: they are copied (folders with everything in them; a taken name gets a number, 'rock 1.glb'), FBX models are converted right away, the Assets panel shows and selects the first copy and the status bar says what happened. Returns {folder, imported: the copies relative to assets/, files, fbx_imported, errors, status}. |
| `editor.drop_files` |  | Simulate dropping files from the OS's file manager onto the editor window at window pixels (x, y), as in a window screenshot: they go into the Assets panel folder drawn there (a folder in its tree, or a folder row / tile in its listing), anywhere else into the folder the panel shows; then as editor.import_files. Find a folder's position with editor.ui_find. Returns what editor.import_files does. |
| `editor.model_rig` |  | A model's rig settings (Unity's Rig tab), stored in <model>.rig.ron next to it and shipped with builds. Returns {path, rig_file, settings: {animation_type (None, Generic or Humanoid), root_node, avatar, human_bones}, nodes (every node name), clips, avatar (human bone -> node the Humanoid avatar uses now: the saved map, else auto-mapped from the names), avatar_mapped, missing_required}. Loads the model: right after a first call it may answer 'still loading', call again. |
| `editor.set_model_rig` |  | Change and save a model's rig settings (the Rig tab's Apply); only the given fields change. Clips retargeted to or from it are built again from now on. Returns what editor.model_rig returns. |
| `editor.retarget_check` |  | Which bones match when a clip of one model plays on another (a clip reference 'source#clip', as ModelAnimation.clip and Animator states store every picked clip; one of the object's own model plays directly): Generic by node names, Humanoid through the avatars, as the target's rig settings say. Returns {mode, matched_count, unmatched_count, matched: [[source node, target node]], unmatched (animated source nodes whose motion is dropped), reference}. With entity it retargets onto that spawned model object the way Play mode does. Answers 'still loading' while a model loads: call again. |
| `editor.model_sub_assets` |  | A model's sub-assets, as Unity's Project window lists them under a model: materials, embedded textures, meshes, the skeleton root and the clips, sorted by name. Returns {path, sub_assets: [{kind (Material, Texture, Mesh, Skeleton or Clip), name, clip_ref (clips: 'model#clip', what a clip field takes)}], remap (material slot -> material file the model uses instead of its own, after Extract Materials), remap_file}. |
| `editor.duplicate_sub_asset` |  | Unity's Duplicate of a model's sub-asset: a standalone, editable file next to the model. A Clip becomes '<clip>.anim.glb' (the model's node tree and only that clip, keys copied exactly; plays and retargets like any model clip, the model's rig settings and the clip's Loop Time go along), a Material a '.material.ron' (its embedded base color texture written to <model folder>/Textures), a Texture a .png / .jpg. Meshes and the skeleton can't be extracted yet. Returns {file, clip_ref}. |
| `editor.extract_materials` |  | Unity's Extract Materials... (model Import Settings, Materials tab): every material of the model becomes a '.material.ron' in a folder (embedded base color textures go to <model folder>/Textures) and the model's material slots are remapped to them (<model>.materials.ron, shipped with builds): every object showing the model, and the built game, use the files, so editing one changes the model. A slot already remapped to an existing file keeps it. Returns {folder, materials: [{slot, file}], remap_file}. |
| `editor.extract_textures` |  | Unity's Extract Textures... (model Import Settings, Materials tab): every texture embedded in the model is written out as a .png / .jpg (a file with the same name and bytes is reused). Returns {folder, textures: [{name, file}]}. |
| `editor.texture_settings` |  | An image's Texture Import Settings (Unity's texture Inspector), stored in Bevy's own <image>.meta file beside it, which the editor and the built game both load with (builds ship it). PNG and JPEG only. Returns {path, settings_file (null: none yet, Bevy's defaults apply), settings_error, settings: {texture_type, srgb, alpha_source, alpha_is_transparency, read_write, generate_mip_maps, wrap_u, wrap_v, filter_mode, aniso_level, max_size}, effective (Bevy's sampler and sRGB as used), loaded {width, height, format, mip_levels, bytes, line} as Bevy loaded it (null until loaded), inspector_pending (unapplied Inspector edits), not_supported (Unity settings shown greyed out, with why)}. |
| `editor.set_texture_settings` |  | Change and apply an image's Texture Import Settings (the Inspector's Apply): only the given fields change; texture_type first takes that type's defaults as in Unity (NormalMap: linear, mip maps; Sprite: alpha is transparency, clamp, no mip maps). Writes <image>.meta and reloads the image, so every material, sprite and UI image using it updates. Returns what editor.texture_settings returns. |
| `editor.refresh` |  | Re-read files changed outside the editor, like Unity's Assets > Refresh: project.ron (its changes are adopted), the open scene's file, the file open in the Code tab and the Assets listing. The editor watches the project folder itself (the OS reports changes, also files you write with your own tools; held while playing and read on Stop), so this is a fallback, e.g. for a folder the OS doesn't report. Returns {project_settings_changed}. |
| `editor.build` |  | Package the game into <project>/build/<name>/ (saves the scene, then copies the bevy-player executable, project.ron and assets/) and return {exe, dir}; run=true also starts it. A project with its own Rust code ships its own player binary instead, built first with cargo (this call blocks until it is built). Standalone editor only. |
| `editor.recompile` |  | Rebuild the project's Rust game code (Recompile Game Code, Ctrl+R) in a project with its own editor binary (docs/GAME_CODE.md; editor.info game_code is null otherwise). cargo builds in the background (editor.info game_code.compiling, progress in the status bar, compile errors in editor.logs); on success the editor restarts into the new binary where it was (scene with its unsaved changes, camera, window) and the API answers again on the same port after a few seconds. On failure game_code.last_error says why. Editing only. |
| `editor.batch` | yes | Run several editor.* calls in one request, in order, as ONE undo step. Returns [{ok: result} \| {error: message}] per command. Stops at the first error unless continue_on_error=true. Use it for multi-step edits like building a small scene. |
| `editor.find_symbol` |  | Search the project's / game's source code index for symbols by name: structs, enums, traits, fns (methods as Type::fn), plugins (impl Plugin), add_systems / add_plugins registrations, Rhai and WGSL fns. Ranking: exact > prefix > substring > fuzzy. Returns [{name, kind, file, rel, line, doc, detail, module, derives?, container?}]. Follow up with editor.read_source. |
| `editor.find_references` |  | Every place a name is used in the indexed source (Rust, Rhai, WGSL): whole-word matches outside comments and string literals, like the Code tab's Find References (right-click a name or Shift+F12). By name only, without type checking, so other items with the same name are listed too; declarations the index knows are marked. Returns {name, count, files, truncated, references: [{file, rel, line, column, text, declaration}]} in file order. Follow up with editor.read_source. |
| `editor.search` |  | Search everything at once, like the editor's Ctrl+K: scene objects (by name), asset files (by file name, or path when the query has '/') and code symbols (structs, fns, plugins, Rhai / WGSL fns), best match first (exact > prefix > word prefix > substring > fuzzy). Returns {results: [{kind, title, detail, entity \| path \| file+line}], count, code_index_ready}. Prefix the query with o: a: c: for one kind, or pass kinds. |
| `editor.script_breakpoints` |  | Rhai script breakpoints. With path + line: toggle it (or set: true / false); with condition and / or log it is set with those (a condition stops only when the Rhai expression is true, e.g. 'this.speed > 2.0'; a log message makes a logpoint that logs to the console instead of stopping, {expr} parts filled in, e.g. 'speed = {this.speed}'; an empty string clears one). path + clear: true removes the script's breakpoints; no params lists them. While playing, the first breakpoint hit records the rest of that call (each statement's line, locals, this. variables, call stack) and pauses the game at the end of the frame; read and step it with editor.script_debug. Returns the debugger state (as editor.script_debug). |
| `editor.script_debug` |  | Where a script breakpoint stopped: {stopped, script, entity, call, step, steps, line, function, locals, this, stack, returned, truncated, breakpoints}. action moves through the recorded steps: 'over' (next statement in this function), 'into' (next statement, into calls), 'out' (after this function returns), 'back', or 'continue' (play on until a breakpoint is hit again; the result is in a later call). The game stays paused while stopped. |
| `editor.code_errors` |  | Shaders and Rhai scripts in the assets folder that have an error, read from the log: the file, kind (shader / script), line, column and error, plus the full message (with the source excerpt for shaders). Bevy compiles a shader when something using it is drawn (an object in view, or its preview in the Inspector); script errors come while playing (compile errors included). An error stays until its file is saved again (the next compile / run reports it again if it is still wrong); script errors also go when Play starts. `warnings` lists scripts that compile but do something other than written (a `\n` in a backtick string stays two characters; code outside a fn never runs), checked now on every script, no Play needed. Returns {count, errors: [{path, kind, line, column, message, details}], warnings: [{path, kind, line, column, message}]}. |
| `editor.script_api` |  | What Rhai scripts can call, read from the script engine itself: functions (vec3, find, spawn, send, time…), methods and properties of entities (`this.rotate_y(..)`, `this.position`) and vectors, each with its signatures and a one-line doc of what it does, plus the callbacks a script can define, and Rhai's own math / string / array / map functions (sin, floor, parse_int, s.split, a.filter…; doc starts with 'Rhai:'). Use it before writing a script. Returns {entries: [{name, kind, on, signatures, doc}], count, callbacks}. |
| `editor.import_project` |  | Attached mode: turn the running game's live world into a new editor project (import a Bevy game made outside the editor). Names, transforms, hierarchy, lights, cameras, clear colour and ambient light become editor components; meshes built in code are written as GLB (MeshAsset), loaded glTF scenes are copied (GltfModel), StandardMaterials become MaterialSpecs; the game's own components are kept as data (ImportedData) and IMPORT.md lists which game functions use each one. The game's source folders go into project.ron so its code stays searchable. Returns counts, the game components with their users, what was not carried over, warnings and how to open the project. |
| `editor.code_map` |  | The game's architecture from its source: every plugin (impl Plugin, or a fn that calls add_systems / add_plugins), the systems it registers with their schedule (Update, FixedUpdate, OnEnter(..), observer), what each system's signature writes / reads / filters by, whether it takes Commands or the World, whether it runs now, and the plugins each one adds. Start here to understand an unfamiliar Bevy game, then follow defined_at with editor.read_source. Rhai scripts are listed too: their fns, the components they read / write, params, the messages they send and the scene objects that use them. Returns {groups: [{name, kind, at, doc, plugins_added, systems: [{name, module, schedule, writes, reads, filters, commands, exclusive, running, defined_at, registered_at}]}], scripts: [{rel, file, fns, writes, reads, params, does: [{what, line}], sends: [{to, message, line}], used_by}], group_count, system_count, build_ms}. |
| `editor.type_uses` |  | Which functions in the indexed source use a component, resource or message type, and how: writes (&mut T, Mut<T>, ResMut<T>, MessageWriter<T>), reads (&T, Res<T>, MessageReader<T>), filters by (With, Without, Changed, Added, Has) or creates / removes it in the body. Rhai scripts count through get / set / add / remove("T"). Static analysis of the signatures, so it also finds code that is not running. Returns {type, count, uses: [{function, access, file, rel, line, snippet}]}, strongest use first. Follow up with editor.read_source. |
| `editor.type_source` |  | Where a type is defined: a component / resource type path, or the short name of a registered type (e.g. 'Vignette', 'GameCamera'). The indexed code first (the project, a game's crates), else the crate's own folder: Bevy's and other dependencies' source in Cargo's registry, or the editor's workspace. Returns {type, path, line, origin: indexed\|crate}; read it with editor.read_source. |
| `editor.read_source` |  | Read a source file from the indexed folders (or a crate source file editor.type_source named) with line numbers ('>' marks the requested line). path can be absolute, relative to the project / workspace, a unique file name like 'player.rs', or 'file.rs:42'. Returns {path, start_line, end_line, total_lines, text}. |
| `editor.scatter` | yes | Scatter objects onto surfaces like the Scatter brush (Window > Scatter Brush; Unity's Prefab Brush): one stroke at center or one dab at each of points. Each dab picks random points in the disc of radius around it (min_spacing apart, jitter 0 = regular layout, 1 = random) and ray casts them straight down onto the meshes below (terrain, floors, objects; not objects scattered before unless on_scattered), starting ray_height above the point. Each object is a weighted random palette entry (a prefab or scene file, a model, or a primitive) with a random uniform scale in scale, a random Y rotation, a random tilt, optionally aligned to the surface normal and offset along it; surfaces steeper than slope_limit and points too close to objects of the same group are skipped. Objects go under a group object ('Scatter: <first entry>' by default, made when needed), are ordinary scene objects saved with the scene, and carry a ScatterInstance marker so editor.scatter_erase and the brush's eraser only remove scattered objects. One undo step. The same seed on the same scene gives the same result. Returns {count, objects: [{id, name, position, rotation, scale, surface}], group, rejected: {no_surface, too_steep, too_close}, seed, dry_run}. |
| `editor.scatter_erase` | yes | Delete scattered objects (made by editor.scatter or the Scatter brush; they carry a ScatterInstance marker) whose position is within radius of center. Hand-placed objects are never touched. group limits it to the children of one group object. One undo step. Returns {erased, objects: [{id, name}]}. |
| `editor.scatter_settings` |  | Read or change the Scatter Brush window's settings (what the brush paints in the Scene view): the same keys as editor.scatter (palette, radius, density, min_spacing, jitter, scale, rotate_y, tilt, align_to_normal, offset, slope_limit, surface, on_scattered, group, parent, seed) plus projection (normal: along the surface normal, down, view) and erase (palette: Shift / Ctrl strokes act on the palette's objects, any: on every scattered object). paint true turns the Scene-view brush on (as the window's Paint button), false off. Returns {settings, painting, last_stroke}. |
| `editor.spline_create` | yes | Make an object with a Spline (Unity's GameObject > Spline). points: knots as [x, y, z] (or {position, tangent_in?, tangent_out?, mode?, rotation?}), world space unless space='local'; without points it gets the default three-knot curve. Without position the object goes to the first point. mode sets every knot's tangent mode (auto = smooth, linear = corners, mirrored / continuous / broken = Bezier). closed joins the last knot to the first; draw=true turns on the Scene view's Spline tool. Add SplineExtrude (tube or road mesh), SplineInstantiate (copies along it) or SplineAnimate (on another object, to move along it) with editor.add_component. Returns {id, name, knots: [{index, position, tangent_in, tangent_out, mode}], count, closed, length}. |
| `editor.spline_set` | yes | Replace a Spline's knots (the object gets a Spline if it has none). knots: [x, y, z] or {position, tangent_in?, tangent_out?, mode?, rotation? (Euler degrees, the knot's roll)}; tangents are relative to the knot. Without a mode a knot is auto (no tangents), mirrored (one tangent) or broken (both). World space unless space='local' (the object's own). closed keeps its value when left out. Returns {knots, count, closed, length}. |
| `editor.spline_add_knot` | yes | Add a knot to a Spline: at the end, or before index (0 = the start). position in world space unless space='local'; tangent_in / tangent_out / mode / rotation as in editor.spline_set (default an auto knot). Returns {index, knots, count, closed, length}. |
| `editor.spline_sample` |  | Points along a Spline: count evenly spaced by length (default 16, both ends included), or t (a number or a list, 0..1 = the fraction of the length, like Unity's normalized t). Each point has position, unit tangent (the direction of travel) and up, in world space unless space='local'. Also returns the knots, count, closed and length. |
| `editor.mesh_boolean` | yes | ProBuilder's Boolean tool (GameObject > ProBuilder > Boolean, or its Mesh Boolean window): Union, Subtract or Intersect two objects' meshes into a new object with an editable mesh (ProMesh) at a's place, named 'Boolean (Union)' etc. and selected; one undo step. a and b are objects with a ProMesh, a primitive or any mesh (a model's part; an object without a mesh of its own uses its children's). Both must be closed, watertight meshes (a Plane is not). Faces keep their material (b's material file is added to the result's slots), smoothing group and UVs; cut faces merge back into whole polygons. keep_originals (default true) hides a and b, false deletes them. Returns {entity, op, faces, vertices, materials, a_faces, b_faces, originals: hidden\|deleted}. |
| `editor.ik_add` | yes | Add an IK constraint (Animation Rigging) to a model object, set up from its bones: kind two_bone (a limb: tip = the hand or foot; mid and root default to its parent and grandparent), chain (tip and root, or length bones up from the tip; FABRIK or CCD; optional cone_limit or hinge joint limits), look_at (bones root first, or tip = the head and length bones up; default a bone named like Head) or foot_placement (feet, default the bones named like foot, paw or hoof; the pelvis is their common parent). Bones are paths inside the model ('Armature/Hips/Spine') or unique bone names. With name the constraint goes on a new object under the model (for several of one kind). create_target makes an 'IK Target' object at the tip and targets it. The model must have spawned: right after spawning it answers 'still loading', call again. Returns the constraint as editor.ik_info lists it. |
| `editor.ik_info` |  | The IK constraints (Animation Rigging) on an object and the objects below it, and those working on it as their model: {entity, constraints: [{entity, name, kind (TwoBoneIK, ChainIK, LookAt or FootPlacement), weight, model, problem (null when set up), bones [{path, position}] root to tip, target {name, entity, position}, hint, tip_position, reach_error (tip to target now, world units), solver_error, aim_error_degrees (LookAt), legs [{foot, knee, thigh, planted, ground, normal, offset, target, foot_position}] and pelvis {path, offset} (FootPlacement)}]}. Positions are world space, after the IK ran this frame. |
| `editor.create_hitboxes` | yes | Hitboxes on a model's bones (Unity's Ragdoll Wizard bone mapping; Edit mode, one undo step): an object under each main bone with a Hitbox (name head, torso or limb that hits report, damage multiplier 2, 1 or 0.75) and a Collider3d (capsule, or box for a humanoid's pelvis and chest) sized from the bone lengths and the mesh bounds, on layer (default Hitbox, added to Project Settings > Physics when missing). Without bones: a humanoid's 11 wizard bones from its avatar (pelvis, chest, head, upper and lower arms and legs), else the bones named like a head, spine, hips, arms and legs. bones lists bone names or paths (or {bone, name, multiplier} objects); each runs to the next listed bone below it, else its child in line. In Play hitboxes follow the animated pose (after the IK), are their own kinematic bodies and never block or push character controllers; raycasts report them (hitbox {name, damage_multiplier, bone, bone_path, character}). Replaces the model's hitboxes. The model must have spawned: right after spawning it answers 'still loading', call again. Returns {model, humanoid, replaced, layer, layer_added, count, hitboxes: [{entity, bone, name, damage_multiplier, position}]}. |
| `editor.create_ragdoll` | yes | A ragdoll from a model's hitboxes (Unity's Ragdoll Wizard; Edit mode, one undo step): a Ragdoll component on the model listing each hitbox as a part with its parent part (the nearest hitbox above it), its mass (total_mass, default 70 kg, split by the parts' volumes) and its joint (ball with swing and twist limits for shoulders, hips, neck and spine; hinge for elbows and knees; none for the root). In Play it is off (the parts follow the animation) until a script calls this.ragdoll(true) or editor.ragdoll {on: true}. Needs editor.create_hitboxes first. Returns {model, total_mass, parts: [{bone, parent, mass, joint {kind, swing, twist or max_bend}}]}. |
| `editor.ragdoll` |  | A model's ragdoll: its parts and state (Animated or Ragdoll while playing, null while editing). While playing, on true turns it on (the parts become dynamic bodies tied by joints, the animation lets go of their bones; impulse hits the part nearest point) and on false off (the animation takes the bones back); the state changes on the next frame. Returns {model, total_mass, parts, state, playing, requested: on, off or null}. |
<!-- methods:end -->

## 6. Worked example session

What an LLM does to add a red cube, place it, check it visually and save. MCP tool calls first, the CLI equivalent
after.

1. Orient: `editor_info {}` -> `{"mode": "standalone", "scene_path": ".../assets/scenes/main.scn.ron", "unsaved_changes": false, "simulation": "Editing", ...}`
2. Look at the scene: `editor_scene_tree {}` -> `{"entities": [{"id": 4294966815, "name": "Ground", "children": []}, {"id": 4294966817, "name": "Sun", "children": []}, ...], "count": 7, "total": 7, "truncated": false}`
3. Spawn: `editor_spawn {"kind": "cube", "name": "RedCube", "position": [0, 0.5, 0]}` -> `{"id": 4294967305, "name": "RedCube"}`
4. Color it: `editor_set_material {"entity": "RedCube", "color": "#d02020", "roughness": 0.4, "metallic": 0.1}`
5. Move and turn it: `editor_set_transform {"entity": "RedCube", "position": [2, 0.5, -1], "rotation": [0, 30, 0]}`
6. Frame it and look: `editor_focus {"entity": "RedCube"}`, then `editor_screenshot {}` -> text `{"path": ".../screenshots/shot-1.png", ...}` plus the image. Inspect the image; fix and repeat if needed.
7. Save: `editor_save_scene {}` -> `{"path": ".../assets/scenes/main.scn.ron"}`

The same from a shell:

```sh
bevy-editor-mcp call info
bevy-editor-mcp call scene_tree
bevy-editor-mcp call spawn '{"kind":"cube","name":"RedCube","position":[0,0.5,0]}'
bevy-editor-mcp call set_material '{"entity":"RedCube","color":"#d02020","roughness":0.4,"metallic":0.1}'
bevy-editor-mcp call set_transform '{"entity":"RedCube","position":[2,0.5,-1],"rotation":[0,30,0]}'
bevy-editor-mcp call focus '{"entity":"RedCube"}'
bevy-editor-mcp call screenshot            # prints {"path": ..., "pending": false, "bytes": ...} once written
bevy-editor-mcp call save_scene
```

Or all edits in one request and one undo step:

```json
{"commands": [
  {"method": "editor.spawn", "params": {"kind": "cube", "name": "RedCube", "position": [2, 0.5, -1], "rotation": [0, 30, 0], "color": "#d02020"}},
  {"method": "editor.spawn", "params": {"kind": "point_light", "name": "Lamp", "position": [2, 3, 1]}},
  {"method": "editor.focus", "params": {"entity": "RedCube"}}
]}
```

## 7. Adding or changing a method

1. Add or edit its `MethodSpec` in `crates/api_spec/src/lib.rs` (name, help written for an LLM, params schema,
   `mutates`).
2. Implement it as `fn(&mut World, Option<Value>) -> Result<Value, String>` (simple methods in
   `crates/editor/src/remote_core.rs`, inspection/editing ones in `remote_world.rs`; shared helpers such as
   `resolve_entity`, `json_color`, `merge_json` are in `remote.rs`) and list it in `IMPLS` in `remote.rs`. Don't
   commit history yourself: `remote::call` records one undo step for methods with `mutates: true`.
3. Regenerate the table in section 5 with `bevy-editor-mcp docs` (`cargo test --workspace` fails while it is
   stale). The MCP tool list updates by itself after rebuilding `bevy-editor-mcp`.
4. Extend the regression test `tools/api_smoke_test.py` (Python stdlib only) and run it against a running editor:
   `python tools/api_smoke_test.py --url http://127.0.0.1:15702 [--skip-build]`. It exercises every method on a new
   scene, saves a scratch scene under `assets/scenes/_smoke/`, re-opens the original scene at the end and prints
   PASS/FAIL per method (exit code 1 on any failure).
