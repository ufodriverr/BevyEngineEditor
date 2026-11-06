// Built-in shader used when a ShaderMaterial's `shader` path is empty:
// `color` x `texture`, lit like a StandardMaterial (or unlit if `unlit` is on).

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{base_color, shade}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    return shade(in, is_front, base_color(in));
}
