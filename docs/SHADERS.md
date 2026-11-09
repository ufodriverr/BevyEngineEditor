# Custom shaders (WGSL)

Give any object its own look with a **ShaderMaterial** component, like a custom
shader material in Unity. Each object can point at a different `.wgsl` file in
the project's `assets/` folder. When you save the file, the object updates
right away (hot reload).

Crate: `crates/shaders` (package `editor_shaders`, plugin `ShadersPlugin`,
registered in `crates/game_plugins`), so shaders work the same in the editor,
in Play mode and in a built game.

Prefer nodes to code? See [Shader Graph](#shader-graph-node-based-shaders):
the same ShaderMaterial takes a `.shadergraph.ron` file.

## Quick start

1. Assets panel ▸ **➕ Shader** creates a commented template file in the current
   folder (e.g. `assets/shaders/new_shader.wgsl`).
2. Select an object, right-click the `.wgsl` file ▸ **Apply shader to
   selection**. This adds a ShaderMaterial (starting from the object's
   MaterialSpec color/texture) or changes the shader of the one it has.
3. Double-click the `.wgsl` file (or right-click ▸ **Open in editor**) to open
   it in the program your OS uses for `.wgsl` files. Edit and save; the object
   recompiles in about a second.

Or add it by hand: Inspector ▸ Add Component ▸ Rendering ▸ ShaderMaterial, and
set `shader` to e.g. `shaders/hologram.wgsl`.

## The ShaderMaterial component

| Field | Type | In the shader | Meaning |
|---|---|---|---|
| `shader` | String | | WGSL file relative to `assets/`. Empty = built-in lit `color` x `texture`. |
| `color` | Color | `material.color` | Main color (linear RGBA in the shader). |
| `secondary_color` | Color | `material.secondary_color` | Second color: gradient end, rim, shadow tint, glow… |
| `params` | Vec4 | `material.params` | Four free numbers. Each shader documents what x/y/z/w mean. |
| `extra_params` | Vec4 | `material.extra_params` | Four more free numbers. |
| `property_block` | list of Vec4 | `material.property_block[0..15]` | Up to 16 more groups of four numbers (zeros past the list's end). Shader Graphs put the properties that don't fit `params` / `extra_params` here. Empty by default. |
| `texture` | String | `base_color()`, `sample_texture()` | Optional image, e.g. `textures/brick.png`. Empty = plain white. |
| `texture_2`, `texture_3`, `texture_4` | String | `sample_texture_2()` .. `sample_texture_4()` | Three more images (a Shader Graph's 2nd..4th Texture2D property). Empty = plain white. |
| `roughness` | f32 | `material.roughness` | Used by `shade()` (0 = mirror, 1 = rough). |
| `metallic` | f32 | `material.metallic` | Used by `shade()` (0 = plastic, 1 = metal). |
| `unlit` | bool | `is_unlit()` | `shade()` skips lighting. Shaders with their own lighting ignore it. |
| `transparent` | bool | `is_transparent()` | Alpha blending: the shader's output alpha makes the object see-through. |
| `double_sided` | bool | `is_double_sided()` | Render back faces too (planes, leaves, dissolving objects). |
| `cast_shadows` | bool | | Whether the object casts shadows (turn off for holograms). |

**Convention used by the sample shaders:** `params` are *multipliers of the
shader's tuned defaults*: `1.0` = the default look, `2.0` = twice as much,
`0.0` = off. So a freshly added ShaderMaterial (params = 1,1,1,1) already looks
right, and an LLM or artist can tweak "a bit more" without knowing the real
units. `extra_params` default to 0 and switch optional behaviour. Follow this in
your own shaders and document the meaning at the top of the file.

The component is pure authoring data (saved in the scene, undoable). At runtime
the plugin builds one `CustomShaderMaterial` asset per entity; nothing about it
is saved.

## Named properties in the Inspector

Document your shader's inputs in its comment header and the Inspector shows
them by name at the top of the ShaderMaterial card, like a Unity material:

```wgsl
//   secondary_color  color of the glowing burn edge, e.g. orange
//   params.x  speed           (default 1)
//   params.y  noise scale     (default 1; bigger = smaller holes)
//   extra_params.xy  flow direction (default 0,0 = diagonal)
```

Each line is `//`, a slot, spaces, a description. Slots: `color`,
`secondary_color`, `params.<x|y|z|w>`, `extra_params.<x|y|z|w>`,
`property_block[0..15].<x|y|z|w>`; several letters (`params.xy`) make one
row with several numbers; `texture`, `texture_2`, `texture_3`, `texture_4`
make a texture row (an object field: drop an image from Assets, or pick one
with ☉). The label is the
description up to the first `(`, `,` or `;`; the whole line is the tooltip.
All sample shaders use this format, and the rows follow the file when you
save it (hot reload). The raw fields stay editable below the rows.

Implementation: `crates/shaders/src/docs.rs` parses the header from the loaded
`Shader` asset; the Inspector finds the rows through the generic
`editor_runtime::ReflectNamedFields` type data, so any component can offer
named rows the same way.

## Writing a shader

A shader is a WGSL file with a `fragment` entry point. It runs for every pixel
of the object and returns its color. The vertex stage is Bevy's standard mesh
vertex shader, so `in` (a `VertexOutput`) has the world position, the world
normal, the UVs and (if the mesh has them) vertex colors.

```wgsl
#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, base_color, shade}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    var color = base_color(in);                                  // color x texture
    let pulse = 0.5 + 0.5 * sin(time() * 6.28 * material.params.x);
    color = vec4(mix(color.rgb, material.secondary_color.rgb, pulse), color.a);
    return shade(in, is_front, color);                           // lit like a StandardMaterial
}
```

Rules of thumb:

* Always import `VertexOutput` from `bevy_pbr::forward_io` and keep the
  `fragment(@builtin(front_facing) is_front: bool, in: VertexOutput)` signature
  (drop `is_front` if you don't need it).
* End with `shade(...)` for normal lighting, or with `finish(in, color)` for an
  unlit/custom-lit result. `finish` applies fog and tone mapping so your colors
  match the rest of the scene.
* Sample textures (`base_color`, `sample_texture`) before any `discard` or
  branch that depends on per-pixel values.
* Use `mesh_uv(in)` rather than `in.uv` (glTF meshes without UVs would not compile).
* Colors in the shader are linear. 0..1 is the normal range; > 1 is extra bright.

### Prelude reference: `editor::shader_material`

Import what you use: `#import editor::shader_material::{material, time, shade}`.

| Item | What it is |
|---|---|
| `material` | the uniform: `color`, `secondary_color`, `params`, `extra_params` (vec4), `roughness`, `metallic` (f32), `flags` (u32), `property_block` (array of 16 vec4) |
| `material_texture`, `material_sampler` | the component's texture (white 1x1 when none) |
| `material_texture_2` .. `_4`, `material_sampler_2` .. `_4`; `sample_texture_2(uv)` .. `sample_texture_4(uv)` | the component's `texture_2` .. `texture_4` |
| `time()`, `delta_time()` | seconds since start (wraps hourly; freezes while paused), frame time |
| `is_unlit()`, `has_texture()`, `is_double_sided()`, `is_transparent()` | the component's switches |
| `mesh_uv(in)` | UVs (world XZ if the mesh has none) |
| `world_position(in)` | pixel position in the world |
| `local_position(in)` | pixel position in the object's own space (follows move/rotate/scale; a default cube spans -0.5..0.5) |
| `object_position(in)` | the object's origin in the world |
| `world_normal(in, is_front)` | unit surface normal (flipped on back faces of double-sided objects) |
| `view_dir(in)` | unit vector from the pixel to the camera |
| `fresnel(in, is_front, power)` | 0 facing the camera, 1 at the silhouette |
| `sample_texture(uv)`, `base_color(in)` | texture lookup; `color` x texture x vertex color |
| `main_light_direction()`, `main_light_color()` | the first directional light ("sun"): direction towards it, and its color scaled like PBR (white 8000 lux ≈ 2.5) |
| `ambient_light()` | ambient light (Environment component), exposure-scaled |
| `sun_n_dot_l(in, is_front)`, `lambert(in, is_front)` | Lambert term; ambient + sun diffuse light (multiply by your albedo, then `finish`) |
| `shade(in, is_front, color)` | full Bevy PBR: all lights, shadows, ambient, environment map, fog, tone mapping |
| `shade_with_emission(in, is_front, color, emissive)` | same + an emissive rgb added on top (not affected by light) |
| `shade_custom(in, is_front, color, emissive, normal)` | same with your own world normal (bumpy/wavy surfaces) |
| `finish(in, color)` | fog + tone mapping only |
| `hash_2d(p)`, `value_noise(p)`, `fbm(p)` | random number / smooth noise / fractal noise in 0..1 for a vec2 |
| `hsv_to_rgb(h, s, v)` | color wheel helper |
| `vertex_color(in)`, `screen_position(in)` | the mesh's vertex color (white without); xy 0..1 on the screen |
| `perturb_normal(in, is_front, normal_ts)` | the world normal bent by a tangent-space normal (no mesh tangents needed) |
| `shade_graph(in, is_front, color, emissive, normal, metallic, roughness, occlusion)` | PBR lighting with every surface input given (Shader Graph's Output node) |
| `vertex_uv(v)`, `vertex_local_position(v)`, `vertex_world_normal(v)`, `vertex_color_of(v)`, `view_dir_from(p)`, `vertex_screen_position(p)` | the same inputs in a vertex stage |

You can also import anything from Bevy itself (`bevy_pbr::mesh_view_bindings::view`,
`bevy_pbr::pbr_functions`, `bevy_pbr::mesh_functions`…), as in Bevy's own
material examples. The material's bindings are at `@binding(100..108)` in
`@group(#{MATERIAL_BIND_GROUP})` (100 the uniform, 101/102 `texture`,
103/104 `texture_2`, 105/106 `texture_3`, 107/108 `texture_4`); don't
declare other material bindings.

### Alpha clipping and shadows

A shader that `discard`s pixels (leaves, a fence, a dissolve) cuts only the
main pass: the depth prepass and the shadow maps are drawn by Bevy's own
prepass shader, so the cut-out would still cast a solid shadow. To cut those
too, write a second small shader that repeats the alpha test and name it in
the main shader's header:

```wgsl
// alpha_clip_prepass: shaders/leaves_clip.wgsl
```

The material then uses alpha mode Mask (Bevy runs a fragment stage in the
prepass and the shadow pass) and that file's `fragment` entry point there.
It imports `editor::shader_material_prepass` (the same material data, plus
`clip_uv(in)`, `clip_sample_texture(uv)`, `clip_time()`, `clip_world_position(in)`,
`clip_local_position(in)`, `clip_world_normal(in, is_front)`,
`clip_view_dir(in)`, `clip_vertex_color(in)`, `clip_screen_position(in)` for
Bevy's prepass `VertexOutput`); the comment at the top of
`crates/shaders/src/shader_material_prepass.wgsl` has a complete example
(two `fragment` entry points: with the prepass's normal / motion vector
outputs and without, under `#ifdef PREPASS_FRAGMENT`). A Shader Graph with
Alpha Clipping gets this shader generated for it (see below).

## Sample shaders (`sample_project/assets/shaders/`)

Each file starts with a comment explaining the idea, which component settings
it expects and what every param does.

| File | Look | Suggested settings |
|---|---|---|
| `hologram.wgsl` | see-through cyan, scrolling scanlines, glowing rim, flicker | `transparent`, `cast_shadows` off, color cyan, secondary white |
| `toon.wgsl` | cel shading: 3 flat light bands, hard highlight, rim | secondary_color = shadow tint |
| `dissolve.wgsl` | burns away and re-forms with a glowing edge (`discard`) | `double_sided`, secondary orange; `extra_params.x` freezes the amount |
| `gradient.wgsl` | `color` at the bottom → `secondary_color` at the top, in object space | |
| `rainbow.wgsl` | scrolling hue bands | `unlit` for neon |
| `water.wgsl` | scrolling ripples, foam, sun glints (for a Plane) | roughness 0.1, `transparent` + color alpha 0.85 |
| `waves.wgsl` | the surface really moves (a **vertex** stage), lit along the slopes, light crests | a Plane; `cast_shadows` off, roughness 0.15 |

## Shader Graph (node-based shaders)

Unity's Shader Graph, basic but real: build a shader from nodes instead of
writing WGSL. A graph is a `*.shadergraph.ron` file; a ShaderMaterial uses it
exactly like a `.wgsl` file (`shader = "shaders/hologram.shadergraph.ron"`),
in the editor, in Play and in a built game, with hot reload.

### In the editor

* **Create:** Assets ▸ + ▸ **Shader Graph**, then *Shader Graph* (Lit: a
  *Base Color* property wired into Base Color) or *Unlit Graph*. The new graph
  opens in the **Shader Graph window** (also Window ▸ Shader Graph, a
  double-click on the file, or right-click ▸ Open in Shader Graph).
* **Canvas:** pan with the middle button (or Alt + drag), zoom with the wheel;
  the graph is framed when it first opens (**Frame All** or F / A again).
  Right-click empty space or press **Space** for the searchable **Create
  Node** menu (type to filter, Enter takes the first match). Drag from a port
  to another to wire them; ports and wires are colored by type (Float cyan,
  Vector2 green, Vector3 yellow, Vector4 pink, Texture red). Drop a wire on
  empty space and Create Node opens for it (the new node gets wired). Drag a
  wired input to move its wire, or drop it on nothing to remove it. Click a
  wire to select it; **Delete** removes the selected nodes / wires,
  **Ctrl+D** duplicates nodes, drag on empty space box-selects (Ctrl / Shift
  add). Inputs without a wire show their value on the node: edit it there
  (zoom in a little if the fields are text) or in the Graph Inspector.
* **Copy / Cut / Paste:** **Ctrl+C** / **Ctrl+X** put the selected nodes on
  the system clipboard as text (RON: the nodes, the wires between them and
  the properties their Property nodes read), **Ctrl+V** pastes them at the
  pointer (also *Paste* in the Create Node menu, *Copy* / *Cut* in a node's
  right-click menu). It works between graph windows and graphs, and the text
  can go through a text editor. Pasted nodes get new ids and keep their inner
  wires; a Property node whose property the graph lacks brings the property
  along (one of the same reference and type, or the same name and type, is
  reused; a clashing reference gets a number). One paste is one undo step.
* **Node previews:** right-click a node ▸ **Show Preview** draws a small
  preview of its output under it (Unity's node preview): a Float as grey,
  a Vector2 as red / green, a Vector3 / Vector4 as a color, a Texture2D
  property as its texture; on a sphere when the node reads the surface in 3D
  (Position, Normal Vector, View Direction, Fresnel), else on a quad, unlit,
  with the properties' defaults. They update when the graph changes; previews
  fed by a Time node animate while the window shows them; nodes off the canvas
  don't render. Up to 24 per graph; *Hide Preview* takes one away.
* **Blackboard** (left): the exposed properties. **+** adds one (Float,
  Range, Color, Vector2/3/4, Texture2D, Boolean); double-click renames;
  right-click moves or deletes it; **drag a property onto the canvas** for a
  Property node (they are also at the top of Create Node).
* **Graph Inspector** (right): *Node Settings* shows the selected node's
  settings and input values, a property's name, reference, type, range and
  default, or a wire; *Graph Settings* has **Surface Type** (Opaque /
  Transparent), **Lighting** (Lit / Unlit), **Two Sided** and **Alpha
  Clipping**. Under it the **Main Preview** (sphere / cube, drag to turn it)
  shows the graph with its properties' defaults.
* **Save** (Ctrl+S or the button; `name*` = unsaved). Objects using the graph
  show edits at once, before saving (the editor puts the new shader in the
  loaded asset); Save writes the file, which a built game uses. **Undo /
  Redo** (Ctrl+Z / Ctrl+Y, the buttons) are the graph's own; **Revert** goes
  back to the file.
* **Generated Code** shows the WGSL the graph becomes (read-only).
* **Errors** show in the window's toolbar and outline the node they come
  from: a graph problem (a loop, a Property node without a property, a
  missing port), the WGSL check (naga, run on every edit) and Bevy's compile
  error from the log (mapped back to the node through the generated line).

### Properties on objects

Each property lives in a slot of the object's ShaderMaterial, in Blackboard
order: Colors in `color`, then `secondary_color`; numbers and vectors in
`params` and `extra_params` (8 numbers: a Float takes one, a Vector3 three in
one vec4); what doesn't fit there (a third Color too, as a whole vec4) in
`property_block` (16 vec4s more); Texture2Ds in `texture`, `texture_2`,
`texture_3`, `texture_4` (up to 4). A graph that fitted before the property
block existed keeps its slots. The Graph Inspector shows a property's slot.
The generated shader documents them in its header, so the object's
Inspector shows them **by name** at the top of its ShaderMaterial card, like
a hand-written shader's named rows (textures as object fields with the
asset picker). Giving an object the graph (drop the file on it, Assets ▸
Apply shader to selection) writes the defaults into its slots; setting
`shader` by hand (`editor.add_component`) keeps the slots' values. Saving a
graph moves each object's values with their properties, textures too (new
properties, and values still at the old default, get the new default).

By name from the API: `editor.shadergraph_properties {entity, values:
{"Rim Color": "#00ffff", "_Speed": 2, "Detail": "textures/d.png"}}` (without
`values` it lists them), or `editor.set_component` / `add_component` on a
ShaderMaterial with `value.properties` holding the same map.

The graph's Surface Type / Lighting / Two Sided replace the component's
`transparent` / `unlit` / `double_sided` on every object using it. With
**Alpha Clipping** the shadows and the depth prepass are cut too: the graph
file also loads a second shader, `<graph>#prepass`, with only the nodes
Alpha and Alpha Clip Threshold read (`graph_clip`), which Bevy runs in the
prepass and the shadow pass (the material's alpha mode is Mask). Its inputs
come from Bevy's prepass vertex data: the same UV, positions, vertex color
and time; in a shadow map the normal is the triangle's own and the view is
the light's. Position Offset still doesn't move shadows.

### The Output node

| Port | Stage | Meaning |
|---|---|---|
| Position Offset | Vertex | Added to each vertex, in object space (moves vertices; shadows keep the mesh's shape) |
| Base Color | Fragment | Albedo (Lit) or the color (Unlit) |
| Alpha | Fragment | Opacity (Transparent), or tested by Alpha Clipping |
| Alpha Clip Threshold | Fragment | With Alpha Clipping: pixels with Alpha below it are not drawn |
| Emission | Fragment | Light the surface gives off (added on top, not lit) |
| Metallic | Fragment | 0 plastic .. 1 metal (Lit) |
| Smoothness | Fragment | 0 rough .. 1 mirror (Lit; `shade()`'s roughness = 1 - Smoothness) |
| Normal (Tangent Space) | Fragment | (0, 0, 1) = unchanged; the tangent frame comes from screen-space derivatives, so meshes without tangents work |
| Ambient Occlusion | Fragment | 1 = none (Lit) |

### Nodes

| Category | Nodes |
|---|---|
| Input | Time (Time, Sine Time, Cosine Time, Delta Time), UV, Position (Object / World), Normal Vector (world), View Direction, Vertex Color, Screen Position (xy 0..1), Property |
| Constant | Float, Vector 2, Vector 3, Vector 4, Color |
| Math | Add, Subtract, Multiply, Divide, Power, Minimum, Maximum, Modulo, Absolute, Negate, One Minus, Saturate, Fraction, Floor, Sine, Cosine, Clamp, Lerp, Step, Smoothstep, Remap, Dot Product, Cross Product, Normalize, Length, Distance |
| Channel | Split, Combine, Swizzle (mask like `xy`, `zyx`, `rrr`) |
| UV | Tiling And Offset, Rotate (radians) |
| Procedural | Simple Noise, Gradient Noise, Voronoi (Out, Cells), Checkerboard |
| Texture | Sample Texture 2D (the Texture2D property wired into Texture, else the object's `texture`; RGBA, R, G, B, A) |
| Artistic | Fresnel Effect |

**Types** convert like Unity's: a Float fills every component of a vector, a
longer vector is cut (`.xy`), a shorter one gets zeros. Math nodes are
*Dynamic*: they take the size of the widest wire into them (UV + Time is a
Vector2). Inputs named UV, Normal and View Dir use the mesh's own when they
have no wire. Colors picked on nodes are sRGB; the shader gets them linear.

Adding a node kind is one entry in `crates/shaders/src/graph/nodes.rs`
(`NODES`): its ports, defaults and the WGSL each output becomes (a template
such as `"pow({A}, {B})"`, or a function for nodes with settings), plus any
`sg_*` helper it calls (`codegen.rs`, `HELPERS`).

### How the WGSL maps to ShaderMaterial

The file loads through `editor_shaders::graph::ShaderGraphLoader`, an asset
loader whose asset is Bevy's `Shader` (Bevy picks the loader by asset type
and then the longest matching extension, so `.shadergraph.ron` doesn't clash
with `.wgsl` or other `.ron` files). The generated shader has:

1. a header: the properties as named rows (`//   params.x  Speed (Float
   property _Speed)`, `//   texture_2  Detail (Texture2D property
   _Detail)`) and `// shader_graph: transparent unlit two_sided alpha_clip`,
   which the material follows;
2. the graph, self-contained: `struct GraphInputs` / `GraphOutputs`, the
   helpers (one texture sampler per texture slot used, `sg_sample_texture_2`
   …), and `fn graph_surface(i: GraphInputs) -> GraphOutputs` (plus
   `graph_vertex` when Position Offset is used, `graph_clip` with Alpha
   Clipping) with **one `let` per node output under a comment naming the
   node**, e.g. `// Fresnel Effect (n2)` / `let v_n2_out = pow(1.0 -
   saturate(...), 3.0);`. Properties read `material.color`,
   `material.params.x`, `material.property_block[2].xy`…;
3. entry points: `fragment` fills `GraphInputs` with the prelude
   (`mesh_uv`, `world_normal`, `view_dir`, `time()`…), calls
   `graph_surface` and lights the result with `shade_graph` (Lit) or
   `finish` (Unlit); `vertex` (with Position Offset) calls `displaced`.

The `#prepass` shader (a labeled asset of the same file) is the same graph
part with prepass entry points: `fragment` fills `GraphInputs` from
`editor::shader_material_prepass` and discards where `graph_clip` says so
(`editor.shadergraph_info` with `wgsl: true` returns it as `prepass_wgsl`).
Node previews use `editor_shaders::graph::preview`: the graph with one node's
output wired into Base Color, unlit, drawn by the editor into one image.

Unit tests in `crates/shaders/src/graph/` check the generated code of every
node kind and of several whole graphs with naga (parse + validate, no GPU),
with stand-ins for the prelude; the prepass shader is checked the same way
for a shadow pass, a normal + motion vector prepass and emulated depth.

### From the API (LLM)

```sh
bevy-editor-mcp call shadergraph_create '{"path": "shaders/rim.shadergraph.ron", "template": "unlit"}'
bevy-editor-mcp call shadergraph_nodes '{"category": "Artistic"}'
bevy-editor-mcp call shadergraph_edit '{"path": "shaders/rim.shadergraph.ron", "ops": [
  {"op": "add_property", "name": "Rim Color", "type": "Color", "default": "#33e6ff"},
  {"op": "add_node", "kind": "FresnelEffect", "values": {"Power": 3}},
  {"op": "add_node", "kind": "Property", "property": "_RimColor"},
  {"op": "add_node", "kind": "Multiply"},
  {"op": "connect", "from": "$1", "to": "$3", "to_port": "A"},
  {"op": "connect", "from": "$2", "to": "$3", "to_port": "B"},
  {"op": "connect", "from": "$3", "to": "output", "to_port": "Emission"},
  {"op": "set_settings", "surface": "transparent"}]}'
bevy-editor-mcp call shadergraph_info '{"path": "shaders/rim.shadergraph.ron"}'
```

`editor.shadergraph_edit` applies its ops as one step (all or none; `$k` is
the node op *k* created) and saves (`save: false` keeps it unsaved).
`{"op": "copy", "ids": [...]}` returns the clipboard text (the result's
`clipboard`; `to_clipboard: true` also puts it on the system clipboard) and
`{"op": "paste", "text": ..., "at": [x, y]}` pastes it, into this graph or
another. `editor.shadergraph_info` returns nodes with their resolved port
types, edges, properties with their slots, the generated WGSL and any error;
`open: true` shows the graph in the window (then `window` has every node,
port and wire in screenshot pixels for `editor.ui_click` / `ui_drag`).
`editor.shadergraph_preview {path, node, on}` shows or hides a node's preview
in the window. `editor.shadergraph_properties` reads / sets an object's
property values by name.

Sample: `sample_project/assets/shaders/hologram.shadergraph.ron` (the
hologram as nodes: fresnel rim, scrolling lines, flicker; transparent, unlit).

## Full-screen effects (PostProcessShader)

(Bevy's built-in effects, such as vignette, depth of field and color
adjustments, are components too: docs/COMPONENTS.md, Post-processing.)

A `PostProcessShader` component on a camera runs a WGSL file over everything
that camera rendered: Unity's full-screen pass / custom post-process. It works
on 2D and 3D cameras (the scene's game camera, or a game's own), in the Game
view and in the packaged game, and reloads when the file is saved.

| Field | Type | In the shader | Meaning |
|---|---|---|---|
| `shader` | String | | WGSL file relative to `assets/`. Empty = no effect. |
| `color` | Color | `effect.color` | A color for the effect (vignette edge, tint…). Default black. |
| `params` | Vec4 | `effect.params` | Four free numbers; 1.0 = the shader's tuned default. |
| `extra_params` | Vec4 | `effect.extra_params` | Four more, 0 by default. |
| `intensity` | f32 | `effect.intensity`, `finish()` | 0 = off .. 1 = full: blends the result with the original. |

The shader imports the `editor::post_process` prelude: `screen(uv)` (what the
camera drew, linear color, before tonemapping), `pixel()` (one screen pixel
in uv units), `time()`, `effect.resolution` (the view's size in physical
pixels) and `finish(uv, result)` (blends by `intensity`):

```wgsl
// Grayscale.
//   params.x  amount   (default 1)
#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import editor::post_process::{effect, screen, finish}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let c = screen(in.uv);
    let gray = vec3(dot(c.rgb, vec3(0.2126, 0.7152, 0.0722)));
    return finish(in.uv, vec4(mix(c.rgb, gray, effect.params.x), c.a));
}
```

The header's `params.x  amount` lines become named rows in the Inspector, as
for object shaders. Drop an effect file on a camera (Hierarchy row or Scene
view) to put it in the camera's `PostProcessShader` (a file that imports
`editor::post_process` is an effect; dropped on anything else it says so).
Assets ▸ + Shader ▸ **Create effect** writes a commented template (grayscale)
to start from. Selecting an effect in Assets previews it in the Inspector on
the preview camera, over an orange sphere on a blue background. Errors are listed in `editor.code_errors` and marked on
their line in the Code tab. Samples in `sample_project/assets/shaders/post/`:

| File | Look | Params |
|---|---|---|
| `vignette.wgsl` | the edges fade to `color` | strength, size, softness |
| `pixelate.wgsl` | big square pixels | pixel size (1 = 6 screen pixels) |
| `crt.wgsl` | scanlines and color fringes, drifting | scanlines, color fringe, scroll speed |

```sh
bevy-editor-mcp call add_component '{"entity": "Main Camera", "component": "PostProcessShader",
  "value": {"shader": "shaders/post/vignette.wgsl", "params": [1.5, 1.2, 1, 1]}}'
```

How it works (`crates/shaders/src/post_process.rs`): a PostUpdate system keeps
the shader handle and the uniform data (with the time and view size) on the
camera; Bevy extracts them; the render world queues one pipeline per
(shader, target format) and runs a full-screen pass in the 2D and 3D render
schedules' post-process set, before tonemapping, like Bevy's
`FullscreenMaterial` but with the shader chosen per camera.

## Moving vertices (vertex stage)

A shader file can also have a vertex entry point: a function marked `@vertex`
(any name). The editor notices it when the file loads or is saved and uses it
for the object's main pass; remove it and the object goes back to the mesh's
own shape. Most vertex functions only move each vertex, so the prelude does the
rest of Bevy's mesh transform (normals, UVs, tangents, skinning):

```wgsl
#import bevy_pbr::forward_io::{Vertex, VertexOutput}
#import editor::shader_material::{material, time, vertex_world_position, displaced_world}

@vertex
fn vertex(v: Vertex) -> VertexOutput {
    let p = vertex_world_position(v);
    let wave = sin(p.x * 2.0 + time() * 3.0) * 0.1 * material.params.x;
    return displaced_world(v, vec3(0.0, wave, 0.0));
}
```

| Helper | Meaning |
|---|---|
| `displaced(v, offset)` | the standard transform, `offset` added in the object's own space (scales and rotates with it) |
| `displaced_world(v, offset)` | the same with `offset` in world space (wind, waves that line up across objects) |
| `vertex_world_position(v)` | where the vertex is before moving it (to make the offset depend on the place) |
| `vertex_world_from_local(v)` | the object-to-world matrix (skinned meshes: their skin) |

Things to know:
* **Vertices:** an effect can only move the vertices a mesh has. Planes get
  about 4 per unit (at most 128 per side), spheres 48 x 24; a cube only has its
  corners.
* **Lighting:** normals are not bent. Compute the real slope in the fragment
  stage from the same function when it matters (`waves.wgsl` does this with
  finite differences and sets `world_normal` before `shade()`).
* **Shadows and selection** use the mesh's own shape (the shadow pass has its
  own vertex inputs). For big offsets turn `cast_shadows` off, or the moved
  surface is shaded by its unmoved self. Clicking in the Scene view also hits
  the unmoved mesh.
* Morph targets are ignored by the helpers; skinned (animated) models work.

## Hot reload and errors

* The editor watches the assets folder. Saving a `.wgsl` file recompiles every
  pipeline that uses it (including files that `#import` it).
* A **compile error** shows where you work: the Code tab puts a banner over
  the shader (`⛔ Doesn't compile, line 25: expected ;` with *Go to line*)
  and marks the line red; the Inspector shows it on the shader file and on
  every object whose ShaderMaterial uses it (*Open* jumps to the line). The
  full message is in the Console and in `editor.code_errors`. Nothing
  crashes; the objects using that shader are drawn black until it compiles.
  Saving clears the error until the next compile, so a fix shows at once.
  Bevy compiles a shader when something using it is drawn (an object in view
  or the Inspector's preview), so that is when an error appears.
* A **missing file** (wrong path) shows the object with a magenta/black
  checkerboard and logs a warning. Fixing the path in the component retries.
  A file without a `@fragment` function shows the same checkerboard until it
  has one again.
* Saving a shader never closes the editor. Bevy rebuilds a changed shader's
  pipelines at once, so for one frame a pipeline can be built from the new file
  with the old settings (a vertex stage just removed or renamed). That makes
  wgpu report a validation error, and Bevy normally quits on any of them; the
  editor's render error handler (`editor/src/render_errors.rs`) logs such
  pipeline-creation errors as a warning and carries on. Other GPU errors still
  quit, as they would repeat every frame.
* Identifiers in *your* shader can be anything, but note that Bevy's shader
  composer rejects names ending in a digit (`color2`) inside importable
  modules (files with `#define_import_path`).

## Objects and models

* **MeshPrimitive objects:** ShaderMaterial replaces the MaterialSpec's
  StandardMaterial (it requires the runtime's `UsesCustomMaterial` marker, so
  the runtime stops managing a StandardMaterial for the entity). The
  MaterialSpec stays in the scene untouched; removing the ShaderMaterial
  (inspector, undo) brings the standard material back (a default MaterialSpec is
  added if there was none).
* **glTF models (GltfModel):** a ShaderMaterial on the model's root applies to
  every mesh of the model (they share one material). Removing it restores the
  model's own materials. `cast_shadows` only affects the root entity.

## How it works (for programmers)

`CustomShaderMaterial` is a normal Bevy `Material` (`AsBindGroup` with the
uniform at binding 100 and an optional texture at 101/102). Its
`#[bind_group_data(ShaderMaterialKey)]` key holds the entity's
`Handle<Shader>`, its `@vertex` entry point (if any) and `double_sided`, and
`Material::specialize` puts that handle into the main-pass fragment stage
(`descriptor.fragment.shader`) and, with an entry point, the vertex stage too.
The entry points come from the file's source (`docs.rs` parses it on load and
hot reload, next to the named properties); `refresh_vertex_stages` updates the
materials when they change. Because the
handle is part of the pipeline key, Bevy's pipeline cache builds one pipeline
per shader file and mesh layout, shares it between objects using the same file,
and re-queues it when the shader asset changes. Prepass/shadow pipelines keep
Bevy's default prepass shader (detected by the `PREPASS_PIPELINE` shader def),
so shadows use the mesh shape (a dissolving object still casts a full shadow).

Runtime components (not saved): `MeshMaterial3d<CustomShaderMaterial>`,
`PendingShaderAssets` (load check), `ShaderDisabledShadows` +
`NotShadowCaster`, `ReplacedModelMaterial` (on glTF meshes).

Public helpers for tools: `editor_shaders::apply_shader(world, entity, path)`,
`create_shader_file(dir, name)`, `SHADER_TEMPLATE`, `build_material(..)`.

## LLM / API usage

```sh
bevy-editor-mcp call spawn '{"kind":"sphere","name":"Holo","position":[0,1,0]}'
bevy-editor-mcp call world.insert_components '{"entity":<id>,"components":{"editor_shaders::ShaderMaterial":{
  "shader":"shaders/hologram.wgsl",
  "color":{"Srgba":{"red":0.2,"green":0.9,"blue":1.0,"alpha":1.0}},
  "secondary_color":{"Srgba":{"red":1.0,"green":1.0,"blue":1.0,"alpha":1.0}},
  "params":[1.0,1.0,1.0,1.0],"extra_params":[0.0,0.0,0.0,0.0],"texture":"",
  "roughness":0.5,"metallic":0.0,"unlit":false,"transparent":true,"double_sided":false,"cast_shadows":false}}}'
```

`editor.add_component` / `editor.set_component` take partial values (missing
fields keep their defaults / current values), e.g.
`{"entity": "Water", "component": "ShaderMaterial", "value": {"shader": "shaders/waves.wgsl"}}`.
With `world.insert_components` all fields must be given.
To write a new shader, an LLM can create the `.wgsl` file in `assets/shaders/`
and point the component at it; `editor.logs` shows compile errors.
