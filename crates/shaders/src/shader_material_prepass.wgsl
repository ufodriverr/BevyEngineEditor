// =============================================================================
//  editor::shader_material_prepass: alpha clipping in the prepass and shadows
// =============================================================================
//
// A ShaderMaterial is drawn by its shader in the main pass only; the depth
// prepass and the shadow maps use Bevy's prepass shader, which knows nothing
// of the material, so a cut-out (leaves, a fence, a dissolve) would still
// cast a solid shadow. A shader that clips can name a small second shader for
// those passes: its `fragment` entry point repeats the alpha test and
// discards. Shader Graphs with Alpha Clipping get one generated (the
// `<graph>#prepass` shader); a hand-written `.wgsl` names its own with a
// header line:
//
//     // alpha_clip_prepass: shaders/leaves_clip.wgsl
//
// and that file looks like this (the two entry points: with and without the
// prepass's color targets):
//
//     #import bevy_pbr::prepass_io::VertexOutput
//     #import editor::shader_material_prepass::{material, clip_uv, clip_sample_texture}
//
//     fn keep(in: VertexOutput) -> bool {
//         return clip_sample_texture(clip_uv(in)).a * material.color.a >= 0.5;
//     }
//
//     #ifdef PREPASS_FRAGMENT
//     #import bevy_pbr::prepass_io::FragmentOutput
//     @fragment
//     fn fragment(in: VertexOutput) -> FragmentOutput {
//         if !keep(in) { discard; }
//         var out: FragmentOutput;
//     #ifdef NORMAL_PREPASS
//         out.normal = vec4(in.world_normal * 0.5 + vec3(0.5), 1.0);
//     #endif
//     #ifdef UNCLIPPED_DEPTH_ORTHO_EMULATION
//         out.frag_depth = in.unclipped_depth;
//     #endif
//         return out;
//     }
//     #else
//     @fragment
//     fn fragment(in: VertexOutput) {
//         if !keep(in) { discard; }
//     }
//     #endif
//
// Names start with `clip_` so they never equal a VertexOutput field (Bevy's
// shader imports rename every imported name in the text, field reads too).
// See docs/SHADERS.md ("Alpha clipping and shadows").

#define_import_path editor::shader_material_prepass

#import bevy_pbr::{
    prepass_io::VertexOutput,
    mesh_functions,
    mesh_view_bindings::view,
}
#import bevy_render::globals::Globals

// The same data as `editor::shader_material` (one bind group layout).
struct ShaderMaterial {
    color: vec4<f32>,
    secondary_color: vec4<f32>,
    params: vec4<f32>,
    extra_params: vec4<f32>,
    roughness: f32,
    metallic: f32,
    flags: u32,
    property_block: array<vec4<f32>, 16>,
};

const CLIP_FLAG_DOUBLE_SIDED: u32 = 4u;

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var<uniform> material: ShaderMaterial;
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var material_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(102) var material_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(103) var material_texture_2: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(104) var material_sampler_2: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(105) var material_texture_3: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(106) var material_sampler_3: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(107) var material_texture_4: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(108) var material_sampler_4: sampler;

// The prepass view layout has the globals at binding 1 (the main pass at 11).
@group(0) @binding(1) var<uniform> clip_globals: Globals;

// Seconds since the app started (as `time()` in the main pass).
fn clip_time() -> f32 {
    return clip_globals.time;
}

fn clip_delta_time() -> f32 {
    return clip_globals.delta_time;
}

// The component's `texture` (white when not set).
fn clip_sample_texture(uv: vec2<f32>) -> vec4<f32> {
    return textureSample(material_texture, material_sampler, uv);
}

// The mesh's UVs (world XZ when it has none), as `mesh_uv()`.
fn clip_uv(in: VertexOutput) -> vec2<f32> {
#ifdef VERTEX_UVS_A
    return in.uv;
#else
    return in.world_position.xz;
#endif
}

fn clip_world_position(in: VertexOutput) -> vec3<f32> {
    return in.world_position.xyz;
}

// Position in the object's own space, as `local_position()`.
fn clip_local_position(in: VertexOutput) -> vec3<f32> {
    return (mesh_functions::get_local_from_world(in.instance_index) * in.world_position).xyz;
}

// Unit vector from the pixel towards the view (a shadow map's view: the light).
fn clip_view_dir(in: VertexOutput) -> vec3<f32> {
    if view.clip_from_view[3].w == 1.0 {
        return normalize(vec3<f32>(view.clip_from_world[0].z, view.clip_from_world[1].z, view.clip_from_world[2].z));
    }
    return normalize(view.world_position.xyz - in.world_position.xyz);
}

// The world normal. A depth-only pass (shadows) has no vertex normals: the
// triangle's own normal then, facing the view.
fn clip_world_normal(in: VertexOutput, is_front: bool) -> vec3<f32> {
#ifdef NORMAL_PREPASS_OR_DEFERRED_PREPASS
    var n = normalize(in.world_normal);
    if !is_front && (material.flags & CLIP_FLAG_DOUBLE_SIDED) != 0u {
        n = -n;
    }
    return n;
#else
    let p = in.world_position.xyz;
    var n = normalize(cross(dpdx(p), dpdy(p)));
    if dot(n, clip_view_dir(in)) < 0.0 {
        n = -n;
    }
    return n;
#endif
}

// The vertex color (white when the mesh has none).
fn clip_vertex_color(in: VertexOutput) -> vec4<f32> {
#ifdef VERTEX_COLORS
    return in.color;
#else
    return vec4<f32>(1.0);
#endif
}

// Where the pixel is in the view: xy 0..1 from the top-left corner, z depth.
fn clip_screen_position(in: VertexOutput) -> vec4<f32> {
    let uv = (in.position.xy - view.viewport.xy) / view.viewport.zw;
    return vec4<f32>(uv, in.position.z, 1.0);
}
