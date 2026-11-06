// =============================================================================
//  Enemy skin: lit body with a glowing rim, hit flash and a burn-away death
// =============================================================================
// Scripts drive it through extra_params (set("ShaderMaterial", #{ extra_params: [...] })).
//
//   color            body color
//   secondary_color  rim / burn edge color (ember orange)
//   params.x  rim strength   (default 1)
//   params.y  noise scale    (default 1)
//   params.z  edge width     (default 1)
//   params.w  vein glow      (default 1; cracks of glowing color on the body)
//   extra_params.x  dissolve 0..1 (0 = whole, 1 = gone)
//   extra_params.y  hit flash 0..1 (white)
//   extra_params.z  enrage 0..1 (tints the body towards the edge color and pulses)

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, base_color, local_position, fbm, fresnel, shade_with_emission}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let albedo_in = base_color(in);
    let lp = local_position(in);
    let p = lp * 3.0 * material.params.y;
    let noise = 0.5 * (fbm(p.xy + vec2(0.0, p.z)) + fbm(p.zy + vec2(p.x, 7.3)));

    let amount = clamp(material.extra_params.x, 0.0, 1.0);
    let threshold = amount * 1.2 - 0.1;
    if amount > 0.0 && noise < threshold {
        discard;
    }

    let enrage = clamp(material.extra_params.z, 0.0, 1.0);
    let edge_col = material.secondary_color.rgb;
    var albedo = mix(albedo_in.rgb, albedo_in.rgb * 0.5 + edge_col * 0.4, enrage);

    // glowing cracks: thin bands of the noise
    let veins = (1.0 - smoothstep(0.0, 0.025, abs(noise - 0.5))) * material.params.w;
    let pulse = 0.6 + 0.4 * sin(time() * (3.0 + 6.0 * enrage));
    var emission = edge_col * veins * pulse * (0.6 + 2.0 * enrage);

    // rim light
    emission += edge_col * fresnel(in, is_front, 3.0) * 0.8 * material.params.x;

    // burn edge while dissolving
    if amount > 0.0 {
        let edge = 1.0 - smoothstep(0.0, 0.06 * material.params.z, noise - threshold);
        emission += edge_col * edge * 6.0;
    }

    // hit flash
    let flash = clamp(material.extra_params.y, 0.0, 1.0);
    albedo = mix(albedo, vec3(1.0), flash);
    emission += vec3(1.0, 0.95, 0.9) * flash * 3.0;

    return shade_with_emission(in, is_front, vec4(albedo, 1.0), emission);
}
