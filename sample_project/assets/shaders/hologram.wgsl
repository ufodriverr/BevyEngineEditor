// =============================================================================
//  Hologram: see-through, glowing, with moving scanlines and a bright rim
// =============================================================================
//
// Set on the ShaderMaterial:
//   transparent = true      (the shader outputs alpha < 1)
//   cast_shadows = false    (holograms don't block light)
//   unlit                   ignored: the hologram makes its own light
//   color                   main hologram tint, e.g. cyan (0.2, 0.9, 1.0)
//   color.a                 overall opacity of the faces (1 = default look)
//   secondary_color         rim color, e.g. white
//
// Params (1.0 = the tuned default, 2.0 = twice as much, 0 = off):
//   params.x  scanline density   (default 1 = 12 lines per world unit)
//   params.y  scroll speed       (default 1 = 0.5 units per second, upwards)
//   params.z  rim thickness      (default 1; bigger = thicker glowing edge)
//   params.w  flicker strength   (default 1; 0 = steady)
//
// Ideas used here:
//   * scanlines = a sine wave of the WORLD height, so lines stay level and
//     continuous across the object while it rotates;
//   * fresnel   = how much the surface faces away from the camera, which
//     makes the silhouette glow;
//   * flicker   = a random number that changes 20 times a second.

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, world_position, fresnel, finish, hash_2d}

const TAU: f32 = 6.2831853;

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let lines_per_unit = 12.0 * material.params.x;
    let speed = 0.5 * material.params.y;
    // A smaller fresnel power = a wider rim.
    let rim_power = 3.0 / max(material.params.z, 0.05);
    let flicker_strength = 0.25 * material.params.w;

    // Scanlines: 0..1 wave along the world height, scrolling up over time,
    // sharpened into crisp bands with smoothstep.
    let y = world_position(in).y;
    let wave = 0.5 + 0.5 * sin((y - time() * speed) * lines_per_unit * TAU);
    let scan = smoothstep(0.35, 0.65, wave);

    // A slow, wide bright band that sweeps upwards every few seconds.
    let sweep = smoothstep(0.9, 1.0, fract(y * 0.3 - time() * 0.25));

    // Rim glow: 0 facing the camera, 1 at the silhouette.
    let rim = fresnel(in, is_front, rim_power);

    // Flicker: now and then (8% of the time) the hologram dims.
    let glitch = step(0.92, hash_2d(vec2(floor(time() * 20.0), 3.7)));
    let flicker = 1.0 - flicker_strength * glitch;

    let rgb = (material.color.rgb * (0.6 + 0.9 * scan + 1.0 * sweep) + material.secondary_color.rgb * rim * 2.0) * flicker;
    let alpha = clamp(material.color.a * (0.3 + 0.4 * scan + 0.4 * sweep) + rim, 0.0, 1.0);

    // finish() = fog + tone mapping, without any lighting.
    return finish(in, vec4(rgb, alpha));
}
