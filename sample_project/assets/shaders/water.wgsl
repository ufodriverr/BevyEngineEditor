// =============================================================================
//  Water: rolling waves, foam and sun glints on a flat surface
// =============================================================================
//
// Made for a Plane (MeshPrimitive::Plane) lying flat. Nothing moves the mesh
// itself: the waves are faked by tilting the lighting normal and by scrolling
// patterns, which is cheap and works on any mesh.
//
// Set on the ShaderMaterial:
//   color            deep water color, e.g. (0.02, 0.15, 0.3)
//   secondary_color  wave-crest color, e.g. (0.3, 0.8, 0.9)
//   roughness        ~0.1 for sharp sun glints
//   transparent = true + color.a < 1 for see-through water (optional)
//
// Params (1.0 = the tuned default):
//   params.x  flow speed     (default 1)
//   params.y  wave size      (default 1 = longest waves ~1.6 units apart; 2 = bigger)
//   params.z  foam amount    (default 1; 0 = no foam)
//   params.w  wave strength  (default 1; how much the waves bend the light)
//   extra_params.xy  flow direction (default 0,0 = diagonal; e.g. 1,0 = along +X)
//
// How it works:
//   * The water "height" is a sum of a few sine waves travelling in slightly
//     different directions, with different lengths and speeds (a classic
//     trick from games: each wave alone looks fake, together they look like
//     water). We use the WORLD XZ position, so neighbouring water planes join
//     seamlessly.
//   * The slope of each sine is its cosine, so we get the exact slope for
//     free and tilt the surface normal with it; PBR lighting then draws the
//     moving highlights and reflections.
//   * Crests (high points) blend to secondary_color; foam appears on the
//     highest crests, broken up by scrolling noise.

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, world_position, world_normal, fbm, fresnel, shade_custom}

// Rotate a 2D direction by `angle` radians.
fn rotate(v: vec2<f32>, angle: f32) -> vec2<f32> {
    let c = cos(angle);
    let s = sin(angle);
    return vec2(c * v.x - s * v.y, s * v.x + c * v.y);
}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let t = time() * material.params.x;
    let p = world_position(in).xz / max(material.params.y, 0.01);
    var flow = material.extra_params.xy;
    if dot(flow, flow) < 0.0001 {
        flow = vec2(0.7, 0.7);
    }
    flow = normalize(flow);

    // Sum of 5 waves: (direction offset in radians, wavelength, speed, height).
    var height = 0.0;
    var slope = vec2(0.0);
    var total = 0.0;
    for (var i = 0; i < 5; i++) {
        let fi = f32(i);
        let angle = (fi - 2.0) * 0.45 + sin(fi * 7.1) * 0.2;
        let wavelength = 1.6 / (1.0 + fi * 0.8);
        let amplitude = 1.0 / (1.0 + fi * 0.9);
        let k = 6.2831853 / wavelength;           // waves per unit
        let speed = sqrt(9.8 / k);                // deep-water wave speed
        let d = rotate(flow, angle);
        let phase = dot(d, p) * k - t * speed * k + fi * 1.7;
        height += amplitude * sin(phase);
        slope += amplitude * k * cos(phase) * d;   // derivative of sin = cos
        total += amplitude;
    }
    height = 0.5 + 0.5 * height / total;           // 0..1
    slope = slope / total;

    // Tilt the surface normal by the slope.
    let n0 = world_normal(in, is_front);
    let strength = 0.12 * material.params.w;
    let n = normalize(n0 - vec3(slope.x, 0.0, slope.y) * strength);

    // Crest color, then foam on the highest crests broken up by noise.
    let crest = smoothstep(0.55, 0.85, height);
    var rgb = mix(material.color.rgb, material.secondary_color.rgb, crest * 0.7);
    let breakup = fbm(p * 2.5 + flow * t * 0.6);
    let foam = smoothstep(0.78, 0.9, height + (breakup - 0.5) * 0.35) * material.params.z;
    rgb = mix(rgb, vec3(0.95), foam * 0.85);

    // Water is more opaque at grazing angles (fresnel) and where it foams.
    let alpha = clamp(material.color.a + fresnel(in, is_front, 4.0) * 0.5 + foam, 0.0, 1.0);

    return shade_custom(in, is_front, vec4(rgb, alpha), vec3(0.0), n);
}
