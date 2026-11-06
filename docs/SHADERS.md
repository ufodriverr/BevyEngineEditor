# Custom shaders (WGSL)

Give any object its own look with a **ShaderMaterial** component, like a custom
shader material in Unity. Each object can point at a different `.wgsl` file in
the project's `assets/` folder. When you save the file, the object updates
right away (hot reload).

Crate: `crates/shaders` (package `editor_shaders`, plugin `ShadersPlugin`,
registered in `crates/game_plugins`), so shaders work the same in the editor,
in Play mode and in a built game.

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
| `texture` | String | `base_color()`, `sample_texture()` | Optional image, e.g. `textures/brick.png`. Empty = plain white. |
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
`secondary_color`, `params.<x|y|z|w>`, `extra_params.<x|y|z|w>`; several
letters (`params.xy`) make one row with several numbers. The label is the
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
| `material` | the uniform: `color`, `secondary_color`, `params`, `extra_params` (vec4), `roughness`, `metallic` (f32), `flags` (u32) |
| `material_texture`, `material_sampler` | the component's texture (white 1x1 when none) |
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

You can also import anything from Bevy itself (`bevy_pbr::mesh_view_bindings::view`,
`bevy_pbr::pbr_functions`, `bevy_pbr::mesh_functions`…), as in Bevy's own
material examples. The material's bindings are at `@binding(100..102)` in
`@group(#{MATERIAL_BIND_GROUP})`; don't declare other material bindings.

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

## Hot reload and errors

* The editor watches the assets folder. Saving a `.wgsl` file recompiles every
  pipeline that uses it (including files that `#import` it).
* A **compile error** shows where you work: the Code tab puts a banner over
  the shader (`⛔ Doesn't compile, line 25: expected ;` with *Go to line*)
  and marks the line red; the Inspector shows it on the shader file and on
  every object whose ShaderMaterial uses it (*Open* jumps to the line). The
  full message is in the Console and in `editor.shader_errors`. Nothing
  crashes; the objects using that shader are drawn black until it compiles.
  Saving clears the error until the next compile, so a fix shows at once.
  Bevy compiles a shader when something using it is drawn (an object in view
  or the Inspector's preview), so that is when an error appears.
* A **missing file** (wrong path) shows the object with a magenta/black
  checkerboard and logs a warning. Fixing the path in the component retries.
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
`Handle<Shader>` and `double_sided`, and `Material::specialize` puts that handle
into the main-pass fragment stage (`descriptor.fragment.shader`). Because the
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

All fields must be given with `world.insert_components` (no partial structs);
use `world.mutate_components` with a `path` (e.g. `.params.x`) to change one.
To write a new shader, an LLM can create the `.wgsl` file in `assets/shaders/`
and point the component at it; `editor.logs` shows compile errors.
