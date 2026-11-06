// =============================================================================
//  Rainbow: bands of every hue scrolling over the object
// =============================================================================
//
// Set on the ShaderMaterial:
//   color      multiplied with the rainbow (white = pure rainbow)
//   unlit = true gives a glowing, neon look; off = lit like plastic
//
// Params (1.0 = the tuned default):
//   params.x  scroll speed   (default 1 = one full cycle every 4 s; 0 = still)
//   params.y  band count     (default 1 = one rainbow per unit of height)
//   params.z  saturation     (default 1 = full color; 0 = grey)
//   params.w  tilt           (default 1 = diagonal; 0 = horizontal bands)
//
// How it works: HSV color has a "hue" from 0 to 1 that walks around the color
// wheel (red, yellow, green, cyan, blue, magenta, red). We pick the hue from
// the object's local position plus time, then convert HSV to RGB.

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, local_position, hsv_to_rgb, shade}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let p = local_position(in);
    let along = p.y + p.x * 0.5 * material.params.w;
    let hue = fract(along * material.params.y - time() * 0.25 * material.params.x);
    let rgb = hsv_to_rgb(hue, clamp(material.params.z, 0.0, 1.0), 1.0);
    return shade(in, is_front, vec4(rgb, 1.0) * material.color);
}
