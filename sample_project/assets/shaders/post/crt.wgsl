// CRT: scanlines and color fringes, like an old monitor.
//
// Params (1.0 = the tuned default):
//   params.x  scanlines     (default 1; 0 = none)
//   params.y  color fringe  (default 1 = 2 screen pixels apart)
//   params.z  scroll speed  (default 1; 0 = still)
#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import editor::post_process::{effect, screen, finish, pixel, time}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let shift = vec2(2.0 * effect.params.y * pixel().x, 0.0);
    let rgb = vec3(screen(in.uv + shift).r, screen(in.uv).g, screen(in.uv - shift).b);
    // One dark line every 3 screen pixels, drifting down.
    let y = in.uv.y * effect.resolution.y - time() * 20.0 * effect.params.z;
    let line = 0.5 + 0.5 * cos(y * 2.0944);
    let dark = 1.0 - 0.4 * clamp(effect.params.x, 0.0, 2.5) * (1.0 - line);
    return finish(in.uv, vec4(rgb * dark, 1.0));
}
