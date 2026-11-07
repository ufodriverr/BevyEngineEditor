// Vignette: the screen's edges fade to a color.
//
// Set on the PostProcessShader (on a camera):
//   color  the edge color (default black)
//
// Params (1.0 = the tuned default):
//   params.x  strength   (default 1; 0 = none)
//   params.y  size       (default 1; bigger = a smaller clear middle)
//   params.z  softness   (default 1; bigger = a longer fade)
#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import editor::post_process::{effect, screen, finish}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let c = screen(in.uv);
    // 0 in the middle, 1 in the corners (corrected for the aspect ratio).
    let aspect = effect.resolution.x / max(effect.resolution.y, 1.0);
    let d = length((in.uv - 0.5) * vec2(aspect, 1.0)) / length(vec2(aspect, 1.0) * 0.5);
    let start = 0.45 / max(effect.params.y, 0.01);
    let edge = smoothstep(start, start + 0.55 * max(effect.params.z, 0.01), d);
    let amount = clamp(edge * 0.9 * effect.params.x, 0.0, 1.0);
    return finish(in.uv, vec4(mix(c.rgb, effect.color.rgb, amount), c.a));
}
