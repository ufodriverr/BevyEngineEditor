// Built-in shader shown when a ShaderMaterial's .wgsl file can't be loaded
// (wrong path, missing file): a magenta/black checkerboard, like Unity's
// "missing shader" pink.

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{mesh_uv, finish}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let cell = floor(mesh_uv(in) * 8.0);
    let checker = (i32(cell.x) + i32(cell.y)) & 1;
    let color = select(vec3(1.0, 0.0, 1.0), vec3(0.05, 0.0, 0.05), checker == 1);
    return finish(in, vec4(color, 1.0));
}
