// Waves: the surface really rises and falls (the vertex stage moves the
// vertices), and the crests get a lighter color. Made for a Plane (planes have
// about 4 vertices per unit); on other meshes it moves every vertex up and down.
// The waves follow world X/Z, so planes next to each other line up.
//
// Set on the ShaderMaterial:
//   color            the water color, e.g. deep blue (0.05, 0.25, 0.45)
//   secondary_color  color of the wave crests, e.g. foam white
//   roughness 0.15 looks wet; transparent + color alpha 0.85 for see-through water
//   cast_shadows off: shadows use the flat plane, so the troughs would shade themselves
//
// Params (1.0 = the tuned default):
//   params.x  speed           (default 1)
//   params.y  height          (default 1 = 0.15 units up and down)
//   params.z  wavelength      (default 1 = 2 units between crests)
//   params.w  crest color     (default 1; 0 = no crest color)

#import bevy_pbr::forward_io::{Vertex, VertexOutput}
#import editor::shader_material::{material, time, base_color, shade, world_position, vertex_world_position, displaced_world}

// Height of the waves at a world position (two crossing wave trains).
fn wave_height(p: vec3<f32>) -> f32 {
    let k = 6.2831853 / (2.0 * max(material.params.z, 0.05));
    let t = time() * 1.5 * material.params.x;
    let a = sin(p.x * k + t);
    let b = sin((p.x * 0.6 + p.z * 0.8) * k * 1.3 - t * 1.2);
    return (a * 0.6 + b * 0.4) * 0.15 * material.params.y;
}

@vertex
fn vertex(v: Vertex) -> VertexOutput {
    return displaced_world(v, vec3<f32>(0.0, wave_height(vertex_world_position(v)), 0.0));
}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let p = world_position(in);
    let top = max(0.15 * material.params.y, 0.001);
    let crest = clamp(wave_height(p) / top * 0.5 + 0.5, 0.0, 1.0);
    let base = base_color(in);
    let color = mix(base.rgb, material.secondary_color.rgb, pow(crest, 3.0) * material.params.w);
    // The vertex stage moved the surface but not its normal: light the real
    // slope, from the same height function (finite differences).
    let e = 0.05;
    let dx = (wave_height(p + vec3<f32>(e, 0.0, 0.0)) - wave_height(p - vec3<f32>(e, 0.0, 0.0))) / (2.0 * e);
    let dz = (wave_height(p + vec3<f32>(0.0, 0.0, e)) - wave_height(p - vec3<f32>(0.0, 0.0, e))) / (2.0 * e);
    var lit = in;
    lit.world_normal = normalize(vec3<f32>(-dx, 1.0, -dz));
    return shade(lit, is_front, vec4<f32>(color, base.a));
}
