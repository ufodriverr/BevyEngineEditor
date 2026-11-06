// =============================================================================
//  Ward bubble: a see-through hex-cell shield with a bright rim
// =============================================================================
// For a Sphere. Set transparent = true, double_sided = true, cast_shadows = false.
//
//   color            cell color (alpha = overall opacity)
//   secondary_color  rim color
//   params.x  cell density   (default 1)
//   params.y  flow speed     (default 1)
//   params.z  brightness     (default 1)
//   extra_params.x  fade 0..1 (1 = invisible; scripts fade it out)

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, local_position, fresnel, finish}

fn hex_dist(p: vec2<f32>) -> f32 {
    let s = vec2(1.0, 1.7320508);
    let a = (p - s * floor(p / s + 0.5));          // nearest center on grid A
    let b = (p - s * floor((p - s * 0.5) / s + 0.5) - s * 0.5);
    let d = select(b, a, dot(a, a) < dot(b, b));
    let q = abs(d);
    return max(dot(q, vec2(0.5, 0.8660254)), q.x);   // 0.5 at the cell border
}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let lp = normalize(local_position(in));
    // spherical coords -> hex grid
    let u = atan2(lp.z, lp.x) * 3.0 * material.params.x;
    let v = lp.y * 6.0 * material.params.x + time() * 0.5 * material.params.y;
    let h = hex_dist(vec2(u, v));
    let line = smoothstep(0.38, 0.5, h);
    let rim = fresnel(in, is_front, 2.5);
    let flicker = 0.85 + 0.15 * sin(time() * 13.0 + v * 2.0);
    let fade = 1.0 - clamp(material.extra_params.x, 0.0, 1.0);
    let rgb = (material.color.rgb * (0.3 + line * 2.0) + material.secondary_color.rgb * rim * 3.0) * material.params.z * flicker;
    let alpha = clamp((0.08 + line * 0.5 + rim * 0.8) * material.color.a * fade, 0.0, 1.0);
    return finish(in, vec4(rgb, alpha));
}
