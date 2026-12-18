// aoproxy_splat SID 0/D0. Evaluate the VS box varyings at the reconstructed
// receiver, accumulating overlapping instances in the same four cone channels.
struct AoCamera { inv_view_proj: mat4x4<f32>, viewport: vec4<f32> };
struct AoBounds { lo: vec3<f32>, first: u32, hi: vec3<f32>, end: u32 };
struct AoResult { @location(0) visibility: vec4<f32>, @location(1) depth: f32 };
@group(0) @binding(0) var<uniform> camera: AoCamera;
@group(0) @binding(2) var cone: texture_3d<f32>;
@group(0) @binding(3) var linear_clamp: sampler;
@group(0) @binding(4) var<storage,read> objects: array<AoBounds>;
@group(0) @binding(5) var<storage,read> transforms: array<mat3x4<f32>>;

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let triangle = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(triangle[i], 0.0, 1.0);
}

fn sample_cone(m: mat3x4<f32>, direction: vec3<f32>, inv_dist: f32, k: u32) -> f32 {
    let light = normalize(vec4(normalize(AO_LIGHTS[k]), 0.0) * m);
    let cosine = dot(light, direction);
    let coord = vec3(fma(cosine, 0.5, 0.5), inv_dist, AO_ANGLES[k]);
    return textureSampleLevel(cone, linear_clamp, coord, 0.0).r;
}

@fragment fn fs_main(@builtin(position) pos: vec4<f32>) -> AoResult {
    let depth = load_depth_texel(vec2<i32>(pos.xy));
    let uv = (pos.xy - camera.viewport.xy) / camera.viewport.zw;
    let h = camera.inv_view_proj * vec4(uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0), depth, 1.0);
    let world = h.xyz / h.w;
    var visibility = vec4(1.0);
    for (var i = 0u; i < arrayLength(&objects); i++) {
        let obj = objects[i];
        let scale = 2.0 / (obj.hi - obj.lo);
        let box_pos = fma(world, scale, (obj.lo + obj.hi) * -0.5 * scale);
        let edge = vec3(1.0) - abs(box_pos);
        let fade = saturate(3.0 * min(edge.x, min(edge.y, edge.z))) * saturate(2.8 - 2.0 * length(box_pos));
        if (fade < 0.01) { continue; }
        var cones = vec4(1.0);
        for (var j = obj.first; j < obj.end; j++) {
            let m = transforms[j];
            let p = vec4(world, 1.0) * m;
            let inv_dist = inverseSqrt(dot(p, p));
            // FXC cannot address a vector component dynamically for writes inside
            // these variable-length loops. Accumulate all four channels together.
            let direction = -p * inv_dist;
            cones *= vec4(
                sample_cone(m, direction, inv_dist, 0u),
                sample_cone(m, direction, inv_dist, 1u),
                sample_cone(m, direction, inv_dist, 2u),
                sample_cone(m, direction, inv_dist, 3u),
            );
        }
        visibility *= mix(vec4(1.0), cones, fade);
    }
    return AoResult(visibility, depth);
}
