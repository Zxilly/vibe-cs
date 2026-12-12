// deferred_particle_shadows PS FE14E2E6, SID 0, dynamic 0 (single-sample depth).
struct Params {
    rays: array<vec4<f32>, 3>,
    eye: vec4<f32>,
    forward: vec4<f32>,
    depth: vec4<f32>,
    viewport: vec4<f32>,
    atlas_edge: vec4<f32>,
    distance_fade: vec2<f32>,
    count: u32,
    padding: u32,
    world_to_shadow: array<mat4x4<f32>, 4>,
    tiles: array<vec4<f32>, 4>,
};
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var gbuffer_depth: texture_depth_2d;
@group(0) @binding(2) var atlas: texture_depth_2d;
@group(0) @binding(3) var cmp: sampler_comparison;

struct Vertex {
    @builtin(position) pos: vec4<f32>,
    @location(0) ray: vec3<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> Vertex {
    let triangle = array(vec2<f32>(-1,-1), vec2<f32>(3,-1), vec2<f32>(-1,3));
    return Vertex(vec4<f32>(triangle[i], 0, 1), p.rays[i].xyz);
}

fn visibility(c: u32, q: vec3<f32>) -> f32 {
    let uv = q.xy * p.tiles[c].zw + p.tiles[c].xy + p.atlas_edge.xy;
    let weight = vec4<f32>(0.0625);
    return dot(textureGatherCompare(atlas, cmp, uv, q.z, vec2<i32>(-2, -2)), weight)
        + dot(textureGatherCompare(atlas, cmp, uv, q.z, vec2<i32>(0, -2)), weight)
        + dot(textureGatherCompare(atlas, cmp, uv, q.z, vec2<i32>(-2, 0)), weight)
        + dot(textureGatherCompare(atlas, cmp, uv, q.z, vec2<i32>(0, 0)), weight);
}

@fragment
fn fs_main(v: Vertex) -> @location(0) vec4<f32> {
    if (p.count == 0u) { return vec4<f32>(1); }
    let pixel = clamp((v.pos.xy * p.viewport.xy) * p.viewport.zw, vec2<f32>(0), p.viewport.zw - 1.0);
    let raw = textureLoad(gbuffer_depth, vec2<i32>(pixel), 0);
    let d = saturate((raw - p.depth.x) / (p.depth.y - p.depth.x));
    let t = 1.0 / ((d * p.depth.z + p.depth.w) * dot(p.forward.xyz, v.ray));
    let world = vec4<f32>(p.eye.xyz + v.ray * t, 1.0);
    var result = 1.0;
    for (var c = 0u; c < p.count; c++) {
        let q = (p.world_to_shadow[c] * world).xyz;
        // The native test sums the two clamp deltas, not a component-wise bounds test.
        if (dot(saturate(q.xy) - q.xy, vec2<f32>(1)) == 0.0) {
            result = visibility(c, q);
            if (p.count > 1u) {
                let edge = 1.0 - saturate((abs(q.xy - 0.5) - p.atlas_edge.zz) * p.atlas_edge.ww);
                let blend = 1.0 - edge.x * edge.y;
                if (blend > 0.0) {
                    var next = 1.0;
                    if (c + 1u < p.count) {
                        next = visibility(c + 1u, (p.world_to_shadow[c + 1u] * world).xyz);
                    }
                    result = mix(result, next, saturate(blend));
                }
            }
            break;
        }
    }
    let fade = saturate((distance(world.xyz, p.eye.xyz) - p.distance_fade.x) * p.distance_fade.y);
    return vec4<f32>(mix(result, 1.0, fade));
}
