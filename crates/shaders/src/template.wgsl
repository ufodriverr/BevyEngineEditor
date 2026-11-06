// =============================================================================
//  New shader
// =============================================================================
//
// Use it: select an object, right-click this file in the Assets panel and pick
// "Apply shader to selection" (or set ShaderMaterial.shader to this file's path).
// Save this file and the object updates immediately (hot reload). Compile errors
// show up in the Console; the object disappears until the shader compiles again.
//
// What you get from the ShaderMaterial component (see docs/SHADERS.md):
//   material.color, material.secondary_color   colors (linear RGBA)
//   material.params, material.extra_params     eight free numbers (vec4 x/y/z/w
//                                     each); document below what yours mean
//   material.roughness / metallic     used by shade()
//   time()                            seconds, animates the shader
//   base_color(in)                    color x texture
//   mesh_uv(in), world_position(in), world_normal(in, is_front), view_dir(in)
//   fresnel(in, is_front, power)      rim term, 0 facing the camera, 1 at edges
//   lambert(in, is_front)             simple sun + ambient light
//   shade(in, is_front, color)        full PBR lighting (honours `unlit`)
//   finish(in, color)                 fog + tone mapping for custom-lit colors
//   value_noise(p), fbm(p), hash_2d(p), hsv_to_rgb(h, s, v)
//
// To move vertices too (waves, wind, wobble), add a `@vertex` function that
// returns displaced(v, offset) / displaced_world(v, offset); see
// shaders/waves.wgsl in the sample project and docs/SHADERS.md.
//
// Inputs of this shader. Lines like these become named rows ("pulse speed")
// at the top of the ShaderMaterial in the Inspector: a slot (color,
// secondary_color, params.x..w, extra_params.x..w, or several letters such as
// params.xy for one row of two numbers), spaces, then a description.
//   secondary_color  color to pulse towards
//   params.x  pulse speed (cycles per second)

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, base_color, shade}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    // Start from the component's color (x texture, if one is set).
    var color = base_color(in);

    // Example effect: fade towards `secondary_color` and back over time.
    let t = 0.5 + 0.5 * sin(time() * material.params.x * 6.2831853);
    color = vec4(mix(color.rgb, material.secondary_color.rgb, t), color.a);

    // Light it like a normal Bevy material (or use finish(in, color) for unlit).
    return shade(in, is_front, color);
}
