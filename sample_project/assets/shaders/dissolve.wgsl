// =============================================================================
//  Dissolve: the object burns away and re-forms, with a glowing edge
// =============================================================================
//
// Set on the ShaderMaterial:
//   color            the object's color (x texture, if set), lit normally
//   secondary_color  color of the glowing burn edge, e.g. orange (1.0, 0.45, 0.05)
//   double_sided = true   looks best (you can see inside while it dissolves)
//
// Params (1.0 = the tuned default):
//   params.x  speed           (default 1 = one dissolve + re-form every ~6 s)
//   params.y  noise scale     (default 1; bigger = smaller holes)
//   params.z  edge width      (default 1; bigger = thicker glowing edge)
//   params.w  edge brightness (default 1)
//   extra_params.x  0 = animate with time; >0 = fixed amount (0.01 .. 1 = fully gone)
//
// How it works: every pixel gets a noise value (0..1) from its position on
// the object. A threshold sweeps from 0 to 1; pixels whose noise is below the
// threshold are thrown away with `discard`, and pixels just above it glow.
// The noise uses the object's LOCAL position, so the pattern sticks to the
// object when it moves. (Shadows still show the whole object.)

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, base_color, local_position, fbm, shade_with_emission}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    // Sample the texture before any `discard` (textures must be sampled in
    // uniform control flow).
    let albedo = base_color(in);

    // Threshold: a smooth back-and-forth 0..1 over time, or a fixed value.
    var amount = 0.5 - 0.5 * cos(time() * 1.0 * material.params.x);
    if material.extra_params.x > 0.0 {
        amount = material.extra_params.x;
    }
    // Stretch a little past 0..1 so the object is fully there / fully gone
    // at the ends of the cycle.
    let threshold = amount * 1.2 - 0.1;

    // Noise from the local position (two planes mixed, so every side of the
    // object gets a pattern).
    let p = local_position(in) * 4.0 * material.params.y;
    let noise = 0.5 * (fbm(p.xy + vec2(0.0, p.z)) + fbm(p.zy + vec2(p.x, 7.3)));

    if noise < threshold {
        discard;
    }

    // Glow where noise is just above the threshold.
    let edge_width = 0.05 * material.params.z;
    let edge = 1.0 - smoothstep(0.0, edge_width, noise - threshold);
    let glow = material.secondary_color.rgb * edge * 4.0 * material.params.w;

    return shade_with_emission(in, is_front, albedo, glow);
}
