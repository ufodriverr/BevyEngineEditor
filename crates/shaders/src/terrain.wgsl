// =============================================================================
//  Terrain splat material (editor_shaders::terrain)
// =============================================================================
//
// Blends up to four texture layers (Terrain.layers) by the weights painted
// into the terrain's splat map (RGBA = layers 0..3), lit like a
// StandardMaterial: Bevy's PBR lighting, shadows, fog.
//
// The mesh's UV runs 0..1 across the whole terrain. Each layer repeats every
// `tile_size` meters; the textures are sampled with explicit gradients of the
// unwrapped coordinates, so they tile even when the image's sampler clamps
// (and the mip level has no seam where the repeat wraps).

#import bevy_pbr::{
    forward_io::VertexOutput,
    pbr_fragment::pbr_input_from_vertex_output,
    pbr_functions,
    pbr_types,
}

struct TerrainMaterial {
    // x = width, y = length (meters), z = grid points per side, w = number of layers
    size: vec4<f32>,
    // Per layer: xy = tile size, zw = tile offset (meters).
    tiling: array<vec4<f32>, 4>,
    // Per layer: x = metallic, y = smoothness, z = has a texture, w = has a normal map.
    surface: array<vec4<f32>, 4>,
};

// Bindings 100+ so they never clash with the StandardMaterial bindings the
// PBR helpers declare.
@group(#{MATERIAL_BIND_GROUP}) @binding(100) var<uniform> terrain: TerrainMaterial;
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var splat_map: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(102) var splat_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(103) var albedo_0: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(104) var layer_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(105) var albedo_1: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(106) var albedo_2: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(107) var albedo_3: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(108) var normal_0: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(109) var normal_1: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(110) var normal_2: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(111) var normal_3: texture_2d<f32>;

// A terrain without layers (or a layer without a texture): mid grey.
const GREY: vec3<f32> = vec3<f32>(0.32, 0.32, 0.32);

// Layer `i`'s texture coordinates at a terrain-space point (meters).
fn layer_uv(i: u32, local: vec2<f32>) -> vec2<f32> {
    let t = terrain.tiling[i];
    return (local + t.zw) / max(t.xy, vec2<f32>(0.001));
}

fn layer_scale(i: u32) -> vec2<f32> {
    return 1.0 / max(terrain.tiling[i].xy, vec2<f32>(0.001));
}

fn sample_albedo(tex: texture_2d<f32>, i: u32, local: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec3<f32> {
    if terrain.surface[i].z < 0.5 {
        return GREY;
    }
    let s = layer_scale(i);
    return textureSampleGrad(tex, layer_sampler, fract(layer_uv(i, local)), ddx * s, ddy * s).rgb;
}

// Tangent-space normal (OpenGL convention, green = up the image).
fn sample_normal(tex: texture_2d<f32>, i: u32, local: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec3<f32> {
    if terrain.surface[i].w < 0.5 {
        return vec3<f32>(0.0, 0.0, 1.0);
    }
    let s = layer_scale(i);
    let n = textureSampleGrad(tex, layer_sampler, fract(layer_uv(i, local)), ddx * s, ddy * s).rgb * 2.0 - 1.0;
    return normalize(n);
}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
#ifdef VERTEX_UVS_A
    let uv = in.uv;
#else
    let uv = vec2<f32>(0.0);
#endif
    // The splat map has one texel per grid point: texel centers on the points.
    let res = max(terrain.size.z, 2.0);
    var w = textureSample(splat_map, splat_sampler, (uv * (res - 1.0) + 0.5) / res);
    let local = uv * terrain.size.xy;
    let ddx = dpdx(local);
    let ddy = dpdy(local);

    let count = u32(terrain.size.w + 0.5);
    w = w * vec4<f32>(
        select(0.0, 1.0, count > 0u),
        select(0.0, 1.0, count > 1u),
        select(0.0, 1.0, count > 2u),
        select(0.0, 1.0, count > 3u),
    );
    let total = w.x + w.y + w.z + w.w;
    var color = GREY;
    var n_ts = vec3<f32>(0.0, 0.0, 1.0);
    var metallic = 0.0;
    var smoothness = 0.0;
    if total > 0.0001 {
        w = w / total;
        color = sample_albedo(albedo_0, 0u, local, ddx, ddy) * w.x
            + sample_albedo(albedo_1, 1u, local, ddx, ddy) * w.y
            + sample_albedo(albedo_2, 2u, local, ddx, ddy) * w.z
            + sample_albedo(albedo_3, 3u, local, ddx, ddy) * w.w;
        n_ts = normalize(
            sample_normal(normal_0, 0u, local, ddx, ddy) * w.x
                + sample_normal(normal_1, 1u, local, ddx, ddy) * w.y
                + sample_normal(normal_2, 2u, local, ddx, ddy) * w.z
                + sample_normal(normal_3, 3u, local, ddx, ddy) * w.w
        );
        metallic = dot(w, vec4<f32>(terrain.surface[0].x, terrain.surface[1].x, terrain.surface[2].x, terrain.surface[3].x));
        smoothness = dot(w, vec4<f32>(terrain.surface[0].y, terrain.surface[1].y, terrain.surface[2].y, terrain.surface[3].y));
    }

    // Tangent frame of a height field: tangent along +X, bitangent along -Z
    // (up the image, as the UV's v grows with +Z).
    let geometric = normalize(in.world_normal);
    let t = normalize(vec3<f32>(1.0, 0.0, 0.0) - geometric * geometric.x);
    let b = cross(geometric, t);
    let n = normalize(t * n_ts.x + b * n_ts.y + geometric * n_ts.z);

    var pbr_input = pbr_input_from_vertex_output(in, is_front, false);
    pbr_input.N = n;
    pbr_input.material.base_color = vec4<f32>(color, 1.0);
    pbr_input.material.perceptual_roughness = clamp(1.0 - smoothness, 0.089, 1.0);
    pbr_input.material.metallic = clamp(metallic, 0.0, 1.0);
    pbr_input.material.flags = pbr_types::STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT;
    let lit = pbr_functions::apply_pbr_lighting(pbr_input);
    return pbr_functions::main_pass_post_lighting_processing(pbr_input, lit);
}
