// Fullscreen HDR -> sRGB ACES Filmic tonemap + exposure + camera aperture letterbox pass.

struct PostUniforms {
    // x = exposure, y = aperture_x0, z = aperture_y0, w = aperture_x1
    params0: vec4<f32>,
    // x = aperture_y1, y = letterbox_enabled, z = unused, w = unused
    params1: vec4<f32>,
};

@group(0) @binding(0) var<uniform> post: PostUniforms;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var hdr_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VsOut;
    let p = positions[idx];
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn aces_filmic(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (post.params1.y > 0.5) {
        if (in.uv.x < post.params0.y || in.uv.x > post.params0.w || in.uv.y < post.params0.z || in.uv.y > post.params1.x) {
            return vec4<f32>(0.02, 0.02, 0.025, 1.0);
        }
    }
    let hdr = textureSample(hdr_tex, hdr_sampler, in.uv).rgb * post.params0.x;
    let mapped = aces_filmic(max(hdr, vec3<f32>(0.0)));
    return vec4<f32>(mapped, 1.0);
}
