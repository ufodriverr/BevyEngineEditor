// =============================================================================
//  Rune floor: ash flagstones with a glowing summoning circle in the middle
// =============================================================================
// For a big Plane at the arena's center. Works in world space (XZ), so the
// circle is centered on the world origin whatever the plane's size.
//
//   color            flagstone color
//   secondary_color  rune glow color (e.g. ember orange)
//   params.x  pulse speed      (default 1)
//   params.y  tile size        (default 1 = 2 m stones)
//   params.z  glow brightness  (default 1)
//   params.w  circle radius    (default 1 = 6 m)
//   extra_params.x  surge 0..1 (scripts raise it when a wave starts: brighter, faster spin)
//   extra_params.y  hue shift towards red 0..1 (boss phase)

#import bevy_pbr::forward_io::VertexOutput
#import editor::shader_material::{material, time, world_position, hash_2d, value_noise, fbm, shade_with_emission}

const PI: f32 = 3.14159265;

fn ring(r: f32, center: f32, width: f32) -> f32 {
    return 1.0 - smoothstep(0.0, width, abs(r - center));
}

@fragment
fn fragment(@builtin(front_facing) is_front: bool, in: VertexOutput) -> @location(0) vec4<f32> {
    let p = world_position(in).xz;
    let surge = clamp(material.extra_params.x, 0.0, 1.0);

    // ---- flagstones -------------------------------------------------------
    let tile = 2.0 * material.params.y;
    let q = p / tile;
    let row = floor(q.y);
    let qq = vec2(q.x + 0.5 * (row % 2.0), q.y);    // running bond
    let cell = floor(qq);
    let f = fract(qq);
    let edge = min(min(f.x, 1.0 - f.x), min(f.y, 1.0 - f.y));
    let grout = smoothstep(0.015, 0.05, edge);
    let tint = 0.75 + 0.35 * hash_2d(cell);
    let grain = 0.85 + 0.3 * fbm(p * 1.7);
    var albedo = material.color.rgb * tint * grain;
    albedo = mix(albedo * 0.35, albedo, grout);
    // soot stains
    albedo *= 0.7 + 0.3 * smoothstep(0.25, 0.7, fbm(p * 0.21 + vec2(3.1, 7.7)));

    // ---- summoning circle -------------------------------------------------
    let R = 6.0 * material.params.w;
    let r = length(p);
    let spin = time() * (0.15 + 0.6 * surge) * material.params.x;
    let a = atan2(p.y, p.x) + spin;
    var rune = 0.0;
    rune += ring(r, R, 0.08);
    rune += ring(r, R * 0.92, 0.04);
    rune += ring(r, R * 0.55, 0.05);
    // glyph band between the outer rings: dashes of varying length
    let seg = 36.0;
    let sid = floor((a + PI) / (2.0 * PI) * seg);
    let sf = fract((a + PI) / (2.0 * PI) * seg);
    let band = step(R * 0.93, r) * step(r, R * 0.99);
    let glyph = step(0.2, sf) * step(sf, 0.2 + 0.6 * hash_2d(vec2(sid, 1.0))) * step(0.35, hash_2d(vec2(sid, 9.0)));
    rune += band * glyph * 0.9;
    // six spokes joining the inner and outer rings (counter-rotating)
    let a2 = atan2(p.y, p.x) - spin * 0.5;
    let spoke_d = r * abs(sin(3.0 * a2)) / 3.0;   // distance to the nearest of 6 spokes
    rune += (1.0 - smoothstep(0.0, 0.05, spoke_d)) * step(R * 0.55, r) * step(r, R * 0.92) * 0.6;
    // hexagram: two triangles = six lines at distance R*0.46 from the center
    for (var i = 0; i < 6; i++) {
        let ang = f32(i) * PI / 3.0 + spin * 0.3;
        let n = vec2(cos(ang), sin(ang));
        rune += (1.0 - smoothstep(0.0, 0.05, abs(dot(p, n) - R * 0.275))) * step(r, R * 0.55);
    }
    rune = clamp(rune, 0.0, 1.0);

    let pulse = 0.65 + 0.35 * sin(time() * 2.0 * material.params.x + r * 0.8);
    let glow_col = mix(material.secondary_color.rgb, vec3(1.0, 0.08, 0.05), clamp(material.extra_params.y, 0.0, 1.0));
    let strength = 3.0 * material.params.z * (pulse + surge * 2.5);
    let emission = glow_col * rune * strength;
    // runes are carved: darker under the glow
    albedo = mix(albedo, albedo * 0.2, rune);

    // faint ember sparkle across the whole floor
    let sp = value_noise(p * 6.0 + vec2(time() * 0.3, 0.0));
    let sparkle = smoothstep(0.93, 1.0, sp) * 0.6 * (0.5 + surge);

    return shade_with_emission(in, is_front, vec4(albedo, 1.0), emission + glow_col * sparkle);
}
