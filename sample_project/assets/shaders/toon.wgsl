// =============================================================================
//  Toon (cel) shading: flat bands of light instead of a smooth gradient
// =============================================================================
//
// Set on the ShaderMaterial:
//   color            the object's color (x texture, if set)
//   secondary_color  tint of the shadowed side, e.g. a dark blue (0.1, 0.4, 1.0)
//   unlit            ignored: this shader does its own lighting
//
// Params (1.0 = the tuned default, 0 = off):
//   params.x  number of light bands   (default 1 = 3 bands; 2 = 6 bands…)
//   params.y  rim light strength      (default 1)
//   params.z  specular highlight      (default 1 = small sharp highlight; 0 = none)
//
// How it works: Lambert lighting is dot(normal, light direction), a smooth
// 0..1 value. Toon shading rounds it DOWN to a few steps, so the object is
// painted in a few flat tones. The highlight and the rim are cut out with
// smoothstep() over a very narrow range, which gives hard comic-book edges.
// It only uses the scene's main (directional) light; no shadows.

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{
    material, base_color, world_normal, view_dir, fresnel,
    main_light_direction, main_light_color, ambient_light, finish,
}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let albedo = base_color(in);
    let n = world_normal(in, is_front);
    let l = main_light_direction();
    let v = view_dir(in);

    // 1. Quantize the diffuse light into bands: 3 bands -> 0, 0.5, 1.
    let bands = max(2.0, round(3.0 * material.params.x));
    let n_dot_l = max(dot(n, l), 0.0);
    let band = clamp(floor(n_dot_l * bands) / (bands - 1.0), 0.0, 1.0);

    // 2. Shadowed side is tinted by secondary_color, lit side by the light's color.
    let light = main_light_color() + ambient_light();
    let tone = mix(material.secondary_color.rgb * 0.35, vec3(1.0), band) * light;

    // 3. Hard specular highlight (Blinn-Phong cut off at a threshold).
    let h = normalize(l + v);
    let spec = smoothstep(0.985, 0.99, dot(n, h)) * step(0.001, n_dot_l) * material.params.z;

    // 4. Rim light on the lit side of the silhouette.
    let rim = smoothstep(0.6, 0.65, fresnel(in, is_front, 1.0)) * band * 0.4 * material.params.y;

    let rgb = albedo.rgb * tone + (spec + rim) * main_light_color();
    return finish(in, vec4(rgb, albedo.a));
}
