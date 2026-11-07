// A full-screen effect: it runs over everything a camera drew. Drop this
// file on a camera (Hierarchy or Scene view) to put it in the camera's
// PostProcessShader, then tweak the rows in the Inspector. Docs: SHADERS.md.
//
// Document your inputs here; the Inspector shows them by name:
//   params.x  amount   (default 1 = full gray; 0 = the original colors)
#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
#import editor::post_process::{effect, screen, finish}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    // What the camera drew here (linear color, before tonemapping).
    let c = screen(in.uv);
    let gray = vec3(dot(c.rgb, vec3(0.2126, 0.7152, 0.0722)));
    let rgb = mix(c.rgb, gray, clamp(effect.params.x, 0.0, 1.0));
    // `finish` blends with the original by the component's `intensity`.
    return finish(in.uv, vec4(rgb, c.a));
}
