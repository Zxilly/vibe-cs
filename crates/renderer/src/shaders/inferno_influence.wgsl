// Official CS2 Early Inferno Influence & Upscale (`csgo/shaders_vulkan_dir.vpk` ->
// `shaders/vfx/inferno_vulkan_50_ps.vcs`, CRC32 `7acbf73d`, audit item #8).
//
// Pass A (`fs_inferno_influence_1x` / `fs_inferno_influence_msaa`): scheduled right after
// depth prepass and Hi-Z depth pyramid (CS2 slot #8), projecting up to 64 active flame sites
// per field into a half-resolution RGBA16F influence surface using prepass scene depth.
// Pass B (`fs_inferno_upscale`): upscales the half-res influence surface onto HDR color.

@group(0) @binding(1) var scene_depth_1x: texture_depth_2d;
@group(0) @binding(3) var linear_repeat: sampler;
@group(0) @binding(4) var scene_depth_msaa: texture_depth_multisampled_2d;

// Upscale pass bindings (separate pipeline layout, group 0).
@group(0) @binding(5) var inferno_influence_tex: texture_2d<f32>;
@group(0) @binding(6) var linear_clamp: sampler;

struct FullscreenOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> FullscreenOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = positions[idx];
    var out: FullscreenOut;
    out.clip_pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

@fragment
fn fs_inferno_influence_1x(in: FullscreenOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(scene_depth_1x, 0));
    let full_xy = frame.viewport_rect.xy + in.uv * frame.viewport_rect.zw;
    let pix = clamp(vec2<i32>(full_xy), vec2<i32>(0), dims - vec2<i32>(1));
    let depth = textureLoad(scene_depth_1x, pix, 0);
    return eval_inferno_at_depth(in.uv, depth);
}

@fragment
fn fs_inferno_influence_msaa(in: FullscreenOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(scene_depth_msaa));
    let full_xy = frame.viewport_rect.xy + in.uv * frame.viewport_rect.zw;
    let pix = clamp(vec2<i32>(full_xy), vec2<i32>(0), dims - vec2<i32>(1));
    let depth = textureLoad(scene_depth_msaa, pix, 0);
    return eval_inferno_at_depth(in.uv, depth);
}

@fragment
fn fs_inferno_upscale(in: FullscreenOut) -> @location(0) vec4<f32> {
    let sample = textureSampleLevel(inferno_influence_tex, linear_clamp, in.uv, 0.0);
    if (sample.a < 0.0001) {
        discard;
    }
    return sample;
}
