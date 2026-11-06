// =============================================================================
//  Pickup: a loot gem that bobs, breathes and glows
// =============================================================================
// Vertex stage moves the mesh up and down and pulses its size; the fragment
// stage is a bright core with a fresnel halo and a sweeping shine band.
//
//   color            gem color
//   secondary_color  halo color
//   params.x  bob height   (default 1 = 0.15 m)
//   params.y  pulse speed  (default 1)
//   params.z  glow         (default 1)
//   params.w  shine speed  (default 1)

#import bevy_pbr::forward_io::{Vertex, VertexOutput}
#import editor::shader_material::{material, time, vertex_world_position, displaced, fresnel, local_position, shade_with_emission}

@vertex
fn vertex(v: Vertex) -> VertexOutput {
    let wp = vertex_world_position(v);
    let phase = wp.x * 0.7 + wp.z * 1.3;        // objects don't bob in sync
    let t = time() * 2.5 * material.params.y + phase;
    let breathe = 1.0 + 0.08 * sin(t * 2.0);
    let bob = vec3(0.0, sin(t) * 0.15 * material.params.x, 0.0);
    // offset in object space: scale around the origin + bob
    return displaced(v, v.position * (breathe - 1.0) + bob);
}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let lp = local_position(in);
    let rim = fresnel(in, is_front, 2.0);
    let shine_pos = fract(time() * 0.6 * material.params.w) * 3.0 - 1.5;
    let shine = 1.0 - smoothstep(0.0, 0.12, abs(lp.y + lp.x * 0.5 - shine_pos));
    let pulse = 0.75 + 0.25 * sin(time() * 5.0 * material.params.y);
    let glow = material.params.z;
    let emission = material.color.rgb * 1.5 * pulse * glow
        + material.secondary_color.rgb * rim * 4.0 * glow
        + vec3(1.0) * shine * 2.0 * glow;
    return shade_with_emission(in, is_front, vec4(material.color.rgb, 1.0), emission);
}
