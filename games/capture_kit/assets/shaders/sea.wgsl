// Sea around the island: rolling waves (vertex stage), deep -> shallow colour by distance from the island,
// a foam band along the shore, sparkles and a fresnel sky reflection. Made for a big Plane centred on the island.
//
//   color            deep water colour
//   secondary_color  shallow water / foam tint
//   params.x  wave speed       (default 1)
//   params.y  wave height      (default 1 = 0.18 units)
//   params.z  wavelength       (default 1 = 5 units)
//   params.w  foam amount      (default 1; 0 = no foam)
//   extra_params.x  shore radius  (island radius in units where the foam sits, e.g. 46)
//   extra_params.y  shallow width (units of shallow water outside the shore, e.g. 14)

#import bevy_pbr::forward_io::{Vertex, VertexOutput}
#import editor::shader_material::{material, time, world_position, vertex_world_position, displaced_world, shade_custom, fresnel, fbm, value_noise}

fn wave_height(p: vec3<f32>) -> f32 {
    let k = 6.2831853 / (5.0 * max(material.params.z, 0.05));
    let t = time() * 1.2 * material.params.x;
    let a = sin(p.x * k + t);
    let b = sin((p.x * 0.5 + p.z * 0.87) * k * 1.7 - t * 1.3);
    let c = sin((p.z * 0.9 - p.x * 0.4) * k * 2.9 + t * 0.7);
    return (a * 0.5 + b * 0.35 + c * 0.15) * 0.18 * material.params.y;
}

@vertex
fn vertex(v: Vertex) -> VertexOutput {
    return displaced_world(v, vec3<f32>(0.0, wave_height(vertex_world_position(v)), 0.0));
}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let p = world_position(in);
    let r = length(p.xz);
    let shore = max(material.extra_params.x, 1.0);
    let width = max(material.extra_params.y, 1.0);
    // 0 at the shore, 1 out in deep water.
    let depth = clamp((r - shore) / width, 0.0, 1.0);
    var col = mix(material.secondary_color.rgb, material.color.rgb, smoothstep(0.0, 1.0, depth));

    // Foam: a noisy band at the shore that breathes with time, plus white crests.
    let n = fbm(p.xz * 0.35 + vec2<f32>(time() * 0.15, time() * 0.1));
    let band = (1.0 - smoothstep(0.0, 0.12 + 0.05 * sin(time() * 0.8), depth + (n - 0.5) * 0.12)) * 0.85;
    let crest = smoothstep(0.12, 0.18, wave_height(p) / max(material.params.y, 0.01)) * (0.4 + 0.6 * n);
    let foam = clamp(band + crest * 0.5, 0.0, 1.0) * material.params.w;
    col = mix(col, vec3<f32>(0.92, 0.96, 0.98), foam * smoothstep(0.35, 0.65, n + band * 0.4));

    // Real slope for the light (the vertex stage moved the surface but not its normal).
    let e = 0.08;
    let dx = (wave_height(p + vec3<f32>(e, 0.0, 0.0)) - wave_height(p - vec3<f32>(e, 0.0, 0.0))) / (2.0 * e);
    let dz = (wave_height(p + vec3<f32>(0.0, 0.0, e)) - wave_height(p - vec3<f32>(0.0, 0.0, e))) / (2.0 * e);
    let nrm = normalize(vec3<f32>(-dx, 1.0, -dz));

    // Sky reflection at grazing angles + tiny sparkles.
    let f = fresnel(in, is_front, 4.0);
    col = mix(col, vec3<f32>(0.65, 0.8, 0.95), f * 0.5);
    let sparkle = step(0.985, value_noise(p.xz * 6.0 + vec2<f32>(time() * 2.0, -time() * 1.3))) * (1.0 - foam);

    let alpha = mix(0.75, material.color.a, depth);
    return shade_custom(in, is_front, vec4<f32>(col, alpha), vec3<f32>(sparkle * 2.0), nrm);
}
