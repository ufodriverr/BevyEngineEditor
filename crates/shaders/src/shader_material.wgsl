// =============================================================================
//  editor::shader_material: the prelude for custom object shaders
// =============================================================================
//
// Every `.wgsl` file used by a `ShaderMaterial` component can import this
// module. It gives you the material's data (colors, params, texture), the
// time, and helpers for lighting, so a typical shader is 10-20 lines:
//
//     #import bevy_pbr::forward_io::VertexOutput
//     #import editor::shader_material::{material, time, base_color, shade}
//
//     @fragment
//     fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
//         var color = base_color(in);                       // color * texture
//         color = vec4(color.rgb * (0.5 + 0.5 * sin(time())), color.a);
//         return shade(in, is_front, color);                // PBR lighting (or unlit)
//     }
//
// See docs/SHADERS.md for the full reference.

#define_import_path editor::shader_material

#import bevy_pbr::{
    forward_io::VertexOutput,
    mesh_functions,
    mesh_view_bindings::{view, lights, globals},
    pbr_fragment::pbr_input_from_vertex_output,
    pbr_functions,
    pbr_types,
}
#import bevy_render::maths::PI

// -----------------------------------------------------------------------------
// Material data (the `ShaderMaterial` component, as the GPU sees it)
// -----------------------------------------------------------------------------

struct ShaderMaterial {
    // `color` (linear RGBA). Main tint.
    color: vec4<f32>,
    // `secondary_color` (linear RGBA). Secondary color: gradients, rim, shadow tint…
    secondary_color: vec4<f32>,
    // `params` / `extra_params`: eight free numbers. Each shader documents what
    // its x / y / z / w mean (speed, scale, strength, …).
    params: vec4<f32>,
    extra_params: vec4<f32>,
    // Used by `shade()` for PBR lighting.
    roughness: f32,
    metallic: f32,
    // Bit set, see the FLAG_* constants below.
    flags: u32,
};

const FLAG_UNLIT: u32 = 1u;
const FLAG_HAS_TEXTURE: u32 = 2u;
const FLAG_DOUBLE_SIDED: u32 = 4u;
const FLAG_TRANSPARENT: u32 = 8u;

// Bindings 100+ so they never clash with Bevy's own StandardMaterial bindings
// (which the PBR helpers below pull in).
@group(#{MATERIAL_BIND_GROUP}) @binding(100) var<uniform> material: ShaderMaterial;
// The component's `texture` (a plain white 1x1 image when none is set).
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var material_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(102) var material_sampler: sampler;

// -----------------------------------------------------------------------------
// Time
// -----------------------------------------------------------------------------

// Seconds since the app started (wraps every hour). Freezes while the game is paused.
fn time() -> f32 {
    return globals.time;
}

// Seconds since the previous frame.
fn delta_time() -> f32 {
    return globals.delta_time;
}

// -----------------------------------------------------------------------------
// Flags
// -----------------------------------------------------------------------------

fn is_unlit() -> bool {
    return (material.flags & FLAG_UNLIT) != 0u;
}

fn has_texture() -> bool {
    return (material.flags & FLAG_HAS_TEXTURE) != 0u;
}

fn is_double_sided() -> bool {
    return (material.flags & FLAG_DOUBLE_SIDED) != 0u;
}

fn is_transparent() -> bool {
    return (material.flags & FLAG_TRANSPARENT) != 0u;
}

// -----------------------------------------------------------------------------
// Geometry
// -----------------------------------------------------------------------------

// The mesh's texture coordinates (0..1 across each face of a cube, around a
// sphere…). Meshes without UVs fall back to the world XZ position.
fn mesh_uv(in: VertexOutput) -> vec2<f32> {
#ifdef VERTEX_UVS_A
    return in.uv;
#else
    return in.world_position.xz;
#endif
}

// World-space position of the pixel.
fn world_position(in: VertexOutput) -> vec3<f32> {
    return in.world_position.xyz;
}

// Position of the pixel in the object's own space: independent of where the
// object is, how it is rotated and scaled (a 1x1x1 cube spans -0.5..0.5).
fn local_position(in: VertexOutput) -> vec3<f32> {
    return (mesh_functions::get_local_from_world(in.instance_index) * in.world_position).xyz;
}

// World-space position of the object's origin (its Transform translation).
fn object_position(in: VertexOutput) -> vec3<f32> {
    return mesh_functions::get_world_from_local(in.instance_index)[3].xyz;
}

// World-space surface normal (unit length). For double-sided materials the
// back faces get a flipped normal.
fn world_normal(in: VertexOutput, is_front: bool) -> vec3<f32> {
    return normalize(pbr_functions::prepare_world_normal(in.world_normal, is_double_sided(), is_front));
}

// Unit vector from the pixel towards the camera.
fn view_dir(in: VertexOutput) -> vec3<f32> {
    let is_orthographic = view.clip_from_view[3].w == 1.0;
    return pbr_functions::calculate_view(in.world_position, is_orthographic);
}

// Fresnel / rim term: 0 where the surface faces the camera, 1 at the silhouette.
// Higher `power` = thinner rim (try 2..5).
fn fresnel(in: VertexOutput, is_front: bool, power: f32) -> f32 {
    let n_dot_v = clamp(dot(world_normal(in, is_front), view_dir(in)), 0.0, 1.0);
    return pow(1.0 - n_dot_v, power);
}

// -----------------------------------------------------------------------------
// Color & texture
// -----------------------------------------------------------------------------

fn sample_texture(uv: vec2<f32>) -> vec4<f32> {
    return textureSample(material_texture, material_sampler, uv);
}

// `color` x texture (x vertex colors, if the mesh has them).
fn base_color(in: VertexOutput) -> vec4<f32> {
    var c = material.color * sample_texture(mesh_uv(in));
#ifdef VERTEX_COLORS
    c = c * in.color;
#endif
    return c;
}

// -----------------------------------------------------------------------------
// Simple lighting (for stylised shaders: toon, cel, custom ramps…)
// -----------------------------------------------------------------------------

// Direction towards the scene's first directional light (the "sun").
fn main_light_direction() -> vec3<f32> {
    if lights.n_directional_lights == 0u {
        return normalize(vec3(0.3, 1.0, 0.2));
    }
    return lights.directional_lights[0].direction_to_light;
}

// Brightness/color of the sun, scaled like Bevy's PBR does (a white 8000 lux
// sun gives ~2.5). Black when the scene has no directional light.
fn main_light_color() -> vec3<f32> {
    if lights.n_directional_lights == 0u {
        return vec3(0.0);
    }
    return lights.directional_lights[0].color.rgb * view.exposure / PI;
}

// Ambient light of the scene (the Environment component), exposure-scaled.
fn ambient_light() -> vec3<f32> {
    return lights.ambient_color.rgb * view.exposure;
}

// Lambert term max(N.L, 0) for the sun: 1 = facing the sun, 0 = facing away.
fn sun_n_dot_l(in: VertexOutput, is_front: bool) -> f32 {
    return max(dot(world_normal(in, is_front), main_light_direction()), 0.0);
}

// Diffuse light arriving at the pixel: ambient + sun (no shadows). Multiply
// your albedo by this and pass the result to `finish()`.
fn lambert(in: VertexOutput, is_front: bool) -> vec3<f32> {
    return ambient_light() + main_light_color() * sun_n_dot_l(in, is_front);
}

// -----------------------------------------------------------------------------
// Output
// -----------------------------------------------------------------------------

// Final touches every shader should apply to its output color: fog and
// tone mapping (when the camera does them in the shader). Use it for unlit /
// custom-lit results. `shade()` already calls it.
fn finish(in: VertexOutput, color: vec4<f32>) -> vec4<f32> {
    var pbr_input = pbr_types::pbr_input_new();
    pbr_input.frag_coord = in.position;
    pbr_input.world_position = in.world_position;
    pbr_input.material.flags = pbr_types::STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT;
    return pbr_functions::main_pass_post_lighting_processing(pbr_input, color);
}

// Full Bevy PBR lighting (sun + point/spot lights, shadows, ambient,
// environment map) for `color`, using the component's roughness / metallic,
// plus `emissive` added on top (0..1 range, not affected by light), with a
// custom world-space `normal` (e.g. a wavy water surface; unit length).
// When the component's `unlit` is on, returns `color + emissive` unlit.
fn shade_custom(in: VertexOutput, is_front: bool, color: vec4<f32>, emissive: vec3<f32>, normal: vec3<f32>) -> vec4<f32> {
    if is_unlit() {
        return finish(in, vec4(color.rgb + emissive, color.a));
    }
    var pbr_input = pbr_input_from_vertex_output(in, is_front, is_double_sided());
    pbr_input.N = normal;
    pbr_input.world_normal = normal;
    pbr_input.material.base_color = color;
    pbr_input.material.perceptual_roughness = material.roughness;
    pbr_input.material.metallic = material.metallic;
    // alpha 0 = emissive is not scaled by the camera exposure.
    pbr_input.material.emissive = vec4(emissive, 0.0);
    pbr_input.material.flags = pbr_types::STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT;
    if is_transparent() {
        pbr_input.material.flags |= pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_BLEND;
    }
    let lit = pbr_functions::apply_pbr_lighting(pbr_input);
    return pbr_functions::main_pass_post_lighting_processing(pbr_input, lit);
}

// `shade_custom` with the mesh's own normal.
fn shade_with_emission(in: VertexOutput, is_front: bool, color: vec4<f32>, emissive: vec3<f32>) -> vec4<f32> {
    return shade_custom(in, is_front, color, emissive, world_normal(in, is_front));
}

// Like `shade_with_emission` without emission. The usual last line of a shader:
//     return shade(in, is_front, color);
fn shade(in: VertexOutput, is_front: bool, color: vec4<f32>) -> vec4<f32> {
    return shade_with_emission(in, is_front, color, vec3(0.0));
}

// -----------------------------------------------------------------------------
// Small math helpers
// -----------------------------------------------------------------------------

// Cheap hash: a pseudo-random number in 0..1 for a 2D point.
fn hash_2d(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

// Smooth value noise in 0..1.
fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash_2d(i);
    let b = hash_2d(i + vec2(1.0, 0.0));
    let c = hash_2d(i + vec2(0.0, 1.0));
    let d = hash_2d(i + vec2(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Fractal noise (4 octaves of value noise) in ~0..1.
fn fbm(p: vec2<f32>) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var q = p;
    for (var i = 0; i < 4; i++) {
        sum += amp * value_noise(q);
        // Rotate each octave so the square grid of the noise doesn't show.
        q = mat2x2(0.8, -0.6, 0.6, 0.8) * q * 2.03 + vec2(17.0, 9.0);
        amp *= 0.5;
    }
    return sum;
}

// HSV (all 0..1) to RGB.
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> vec3<f32> {
    let k = vec3(1.0, 2.0 / 3.0, 1.0 / 3.0);
    let p = abs(fract(vec3(h) + k) * 6.0 - 3.0);
    return v * mix(vec3(1.0), clamp(p - 1.0, vec3(0.0), vec3(1.0)), s);
}
