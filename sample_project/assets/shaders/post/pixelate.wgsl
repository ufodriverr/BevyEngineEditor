// Pixelate: the screen in big square pixels (retro look).
//
// Params (1.0 = the tuned default):
//   params.x  pixel size   (default 1 = 6 screen pixels)
#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import editor::post_process::{effect, screen, finish}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let size = max(6.0 * effect.params.x, 1.0);
    let cells = max(effect.resolution / size, vec2(1.0));
    let uv = (floor(in.uv * cells) + 0.5) / cells;
    return finish(in.uv, screen(uv));
}
