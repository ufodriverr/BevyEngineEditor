// =============================================================================
//  Gradient: color at the bottom of the object, secondary_color at the top
// =============================================================================
//
// Set on the ShaderMaterial:
//   color            bottom color
//   secondary_color  top color
//   roughness / metallic / unlit   as usual (the result is lit with shade())
//
// Params (1.0 = the tuned default):
//   params.x  gradient height  (default 1 = blends over 1 unit of the object's
//                               own height, i.e. a default-size cube or sphere)
//   params.y  hardness         (default 1 = soft; 10 = almost a hard split)
//   params.z  vertical offset  (default 1 = centred; 0.5 moves the blend down)
//   extra_params.x  0 = vertical; 1 = horizontal (along the object's X axis)
//
// How it works: `local_position()` is the pixel's position in the object's
// own space, so the gradient follows the object when it moves, rotates or is
// scaled. We turn the height into a 0..1 blend factor and `mix()` the colors.

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, local_position, sample_texture, mesh_uv, shade}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let p = local_position(in);
    let axis_value = mix(p.y, p.x, clamp(material.extra_params.x, 0.0, 1.0));

    // 0 at the bottom, 1 at the top (for the default height of 1 unit).
    let height = max(material.params.x, 0.001);
    let offset = (material.params.z - 1.0) * 0.5;
    var t = (axis_value - offset) / height + 0.5;

    // Hardness: squeeze the blend around the middle.
    let hardness = max(material.params.y, 0.001);
    t = clamp((t - 0.5) * hardness + 0.5, 0.0, 1.0);
    t = smoothstep(0.0, 1.0, t);

    let color = mix(material.color, material.secondary_color, t) * sample_texture(mesh_uv(in));
    return shade(in, is_front, color);
}
