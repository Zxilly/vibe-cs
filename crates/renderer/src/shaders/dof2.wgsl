// csgo dof2 PS 1d1d7cab: S0 D1 (write CoC) and D2 (separate CoC).
struct Lens {
    inverse_view_projection: mat4x4f,
    plane: vec4f,
    ramps: vec4f,
    uv_scale: vec2f,
    depth_range: vec2f,
    radius: f32,
    count: u32,
    taps: array<vec4f, 256>,
}
@group(0) @binding(0) var<uniform> lens: Lens;
// Binding 1 is supplied by prepend_depth_helpers.
@group(0) @binding(2) var scene: texture_2d<f32>;
@group(0) @binding(3) var coc: texture_2d<f32>;
@group(0) @binding(4) var linear_clamp: sampler;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
    return vec4f(p[i], 0, 1);
}

@fragment
fn dof_coc(@builtin(position) p: vec4f) -> @location(0) f32 {
    let uv = p.xy / vec2f(depth_dims()) * lens.uv_scale;
    let z = saturate((load_depth_texel(vec2i(p.xy)) - lens.depth_range.x)
        / (lens.depth_range.y - lens.depth_range.x));
    let h = lens.inverse_view_projection * vec4f(2.0 * uv.x - 1.0, 2.0 * (1.0 - uv.y) - 1.0, z, 1.0);
    let distance = dot(lens.plane, vec4f(h.xyz / h.w, 1.0));
    let blur = saturate(distance * lens.ramps.xz + lens.ramps.yw);
    return max(blur.x, blur.y);
}

@fragment
fn dof_final(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = p.xy / vec2f(textureDimensions(scene));
    let cap = 2.0 * textureSampleLevel(coc, linear_clamp, uv, 0.0).r;
    var sum = textureSampleLevel(scene, linear_clamp, uv, 0.0).rgb;
    var count = 1.0;
    for (var i = 0u; i < lens.count; i++) {
        let tap = lens.taps[i];
        let c = textureSampleLevel(coc, linear_clamp, uv + tap.xy, 0.0).r;
        let color = textureSampleLevel(scene, linear_clamp, uv + tap.xy, 0.0).rgb;
        let weight = smoothstep(tap.z, tap.w, min(c, cap) * lens.radius);
        // Rejected taps contribute the running mean, not black or the center.
        sum += mix(sum / count, color, weight);
        count += 1.0;
    }
    return vec4f(sum / count, 1.0);
}
