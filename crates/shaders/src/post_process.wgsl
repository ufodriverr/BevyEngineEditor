// =============================================================================
//  editor::post_process: the prelude for full-screen effects
// =============================================================================
//
// A `PostProcessShader` component on a camera runs a `.wgsl` file over what
// the camera rendered. A typical effect is a few lines:
//
//     #import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput
//     #import editor::post_process::{effect, screen, finish}
//
//     @fragment
//     fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
//         let c = screen(in.uv);                                  // what the camera drew
//         let gray = dot(c.rgb, vec3(0.2126, 0.7152, 0.0722));
//         return finish(in.uv, vec4(vec3(gray), c.a));            // blended by `intensity`
//     }
//
// The screen is in linear color, before tonemapping. See docs/SHADERS.md.

#define_import_path editor::post_process

// The `PostProcessShader` component, as the GPU sees it.
struct PostProcess {
    // `color` (linear RGBA).
    color: vec4<f32>,
    // `params`: four free numbers, 1.0 = each shader's tuned default.
    params: vec4<f32>,
    // `extra_params`: four more, 0 by default.
    extra_params: vec4<f32>,
    // The view's size in physical pixels.
    resolution: vec2<f32>,
    // Seconds on the game's clock (stops with Pause).
    time: f32,
    // 0 = off .. 1 = full; `finish()` blends with it.
    intensity: f32,
}

@group(0) @binding(0) var screen_texture: texture_2d<f32>;
@group(0) @binding(1) var screen_sampler: sampler;
@group(0) @binding(2) var<uniform> effect: PostProcess;

// What the camera rendered at `uv` (0,0 = top left, 1,1 = bottom right).
fn screen(uv: vec2<f32>) -> vec4<f32> {
    return textureSample(screen_texture, screen_sampler, uv);
}

// One screen pixel in uv units.
fn pixel() -> vec2<f32> {
    return 1.0 / max(effect.resolution, vec2(1.0));
}

fn time() -> f32 {
    return effect.time;
}

// The effect's result blended with the original by `intensity`.
fn finish(uv: vec2<f32>, result: vec4<f32>) -> vec4<f32> {
    return mix(screen(uv), result, clamp(effect.intensity, 0.0, 1.0));
}
